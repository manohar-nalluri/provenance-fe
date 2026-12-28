// ADR: Sam-ADR-012
//! Sync: one cycle that fetches git, marks merged ADRs accepted, pushes unsent Local DB records
//! to the hub, then pulls what changed on the hub. The shipped app uses the real hub, Local DB
//! and git; the traits exist so the cycle's ordering and failures are unit-testable.

pub(crate) mod via_server;
pub mod position;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use adrhub_git::{GitRunner, SystemGit};
use adrhub_mcp::{
    AdrBrief, ApplyOutcome, Choice, HubAdrRecord, HubConceptRecord, HubSpecRecord, LocalDb,
    ObjectId, UnsentAdr, UnsentConcept, UnsentSpec,
    conflict::ConflictDoc,
    rule_check::{CheckStatus, RuleCheck},
};
use adrhub_sync_client::{
    AdrInput, AdrSummary, CallError, ConceptInput, HubAdr, HubConcept, HubRuleCheck, HubSpec,
    RejectReason, SpecInput, SyncPage, TokenProvider, pull_changes, push_adr, push_concept,
    push_spec,
};

use crate::features::{
    conflicts::{ADR_FOLDER, ConflictResolver, Verdict},
    home::{ConflictRowModel, conflict_row},
    saved_repositories::SavedRepository,
};

/// Time between automatic Syncs.
pub const SYNC_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Shown when part of a Sync failed; fixed so repeated failures show one notice.
pub const FAILURE_NOTICE: &str = "Sync could not finish for some repositories";

/// The most time one Sync cycle spends asking the Agent about conflicts.
pub const AGENT_BUDGET: Duration = Duration::from_secs(300);
/// Saved on a conflict the Agent was not asked about because the cycle's budget was spent.
pub const BUDGET_USED_UP_REASON: &str = "Agent time budget used up; decide manually";
/// Shown when a conflict could not be settled or noted; fixed so repeats show one notice.
pub const CONFLICT_NOTICE: &str = "Sync could not record the outcome for some conflicts";

/// What one Sync cycle found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CycleReport {
    /// `(remote_url, ADRs now in the Local DB)` for each repository that could be read.
    pub summaries: Vec<(String, Vec<AdrSummary>)>,
    pub failures: usize,
    /// Set when the backend rejected the Session; the cycle stops there.
    pub rejected: Option<RejectReason>,
    /// The hub position to store; set only when the pull succeeded.
    pub synced_at: Option<String>,
    /// Messages for the User, each shown once per cycle.
    pub notices: Vec<String>,
    /// `(remote_url, open conflicts now in the Local DB)` for each repository that could be read.
    pub conflicts: Vec<(String, Vec<ConflictRowModel>)>,
    /// `(remote_url, Specs and Glossary now in the Local DB)` for each repository that could be
    /// read.
    pub knowledge: Vec<(String, crate::features::knowledge::Knowledge)>,
}

pub trait Hub: Send + Sync {
    fn pull(&self, since: Option<&str>) -> Result<SyncPage, CallError>;
    fn push(&self, project_id: &str, adr_id: &str, adr: &AdrInput) -> Result<(), CallError>;
    fn push_spec(&self, project_id: &str, spec_id: &str, spec: &SpecInput)
    -> Result<(), CallError>;
    fn push_concept(
        &self,
        project_id: &str,
        concept: &str,
        input: &ConceptInput,
    ) -> Result<(), CallError>;
}

pub trait Store: Send + Sync {
    fn link(&self, identifier: &str) -> Result<(), String>;
    fn unsent(&self, identifier: &str) -> Result<Vec<UnsentAdr>, String>;
    fn mark_pushed(
        &self,
        identifier: &str,
        adr_id: &str,
        updated_at_millis: i64,
    ) -> Result<bool, String>;
    fn unsent_specs(&self, identifier: &str) -> Result<Vec<UnsentSpec>, String>;
    fn mark_spec_pushed(&self, identifier: &str, spec_id: &str) -> Result<bool, String>;
    fn unsent_concepts(&self, identifier: &str) -> Result<Vec<UnsentConcept>, String>;
    fn mark_concept_pushed(
        &self,
        identifier: &str,
        concept: &str,
        updated_at_millis: i64,
    ) -> Result<bool, String>;
    fn apply(&self, identifier: &str, records: &[HubAdrRecord]) -> Result<ApplyOutcome, String>;
    fn apply_specs(&self, identifier: &str, records: &[HubSpecRecord]) -> Result<usize, String>;
    fn apply_concepts(
        &self,
        identifier: &str,
        records: &[HubConceptRecord],
    ) -> Result<usize, String>;
    fn open_conflicts(&self, identifier: &str) -> Result<Vec<ConflictDoc>, String>;
    fn resolve_conflict(
        &self,
        identifier: &str,
        conflict_id: ObjectId,
        choice: Choice,
        reason: Option<&str>,
    ) -> Result<(), String>;
    /// Keeps an unresolved conflict open and saves why the Agent could not decide.
    fn note_conflict_reason(
        &self,
        identifier: &str,
        conflict_id: ObjectId,
        reason: &str,
    ) -> Result<(), String>;
    fn pending_ids(&self, identifier: &str) -> Result<Vec<String>, String>;
    fn accept(&self, identifier: &str, adr_id: &str) -> Result<(), String>;
    fn briefs(&self, identifier: &str) -> Result<Vec<AdrBrief>, String>;
    /// The Project's Specs and Glossary, for the Main window's read-only lists.
    fn knowledge(&self, _identifier: &str) -> Result<crate::features::knowledge::Knowledge, String> {
        Ok(Default::default())
    }
}

pub trait RepoGit: Send + Sync {
    fn fetch(&self, repository: &Path) -> Result<(), String>;
    /// ADR IDs declared by the ADR files on origin's default branch.
    fn merged_adr_ids(&self, repository: &Path) -> Result<Vec<String>, String>;
}

/// Runs one Sync cycle; a trait so the app can be tested without a network.
pub trait Syncer: Send + Sync {
    /// `held` lists remote URLs whose Initial Upload is held by a reconciliation Task: they are
    /// fetched and pulled but nothing is pushed for them.
    fn run(
        &self,
        repositories: &[SavedRepository],
        since: Option<&str>,
        held: &[String],
    ) -> CycleReport;

    /// Settles one conflict of the Project `identifier` as the User chose.
    ///
    /// Args:
    ///     identifier: The Project's identifier.
    ///     conflict_id: The conflict's id as hex text.
    ///     choice: Which side the User keeps.
    ///
    /// Returns:
    ///     The Project's conflicts that are still open, or why it could not be settled.
    // ADR: Sam-ADR-014
    fn resolve_conflict(
        &self,
        identifier: &str,
        conflict_id: &str,
        choice: Choice,
    ) -> Result<Vec<ConflictRowModel>, String>;
    /// Accepts the Pending Rule Checks of record `adr_id` in the Project `identifier`, once the
    /// User has reviewed them. Returns whether there were any.
    fn accept_rule_checks(&self, _identifier: &str, _adr_id: &str) -> Result<bool, String> {
        Ok(false)
    }
}

/// Reads the open conflicts of a Project as rows.
// ADR: Sam-ADR-014
fn open_conflict_rows(
    store: &dyn Store,
    identifier: &str,
) -> Result<Vec<ConflictRowModel>, String> {
    store
        .open_conflicts(identifier)
        .map(|conflicts| conflicts.iter().map(conflict_row).collect())
}

/// Settles one conflict, then reads the conflicts still open.
// ADR: Sam-ADR-014
fn settle_conflict(
    store: &dyn Store,
    identifier: &str,
    conflict_id: &str,
    choice: Choice,
) -> Result<Vec<ConflictRowModel>, String> {
    let conflict_id = ObjectId::parse_str(conflict_id).map_err(|error| error.to_string())?;
    store.resolve_conflict(identifier, conflict_id, choice, None)?;
    open_conflict_rows(store, identifier)
}

pub struct HubSyncer {
    pub hub: Arc<dyn Hub>,
    pub store: Arc<dyn Store>,
    pub git: Arc<dyn RepoGit>,
    pub resolver: Arc<dyn ConflictResolver>,
}

impl Syncer for HubSyncer {
    fn run(
        &self,
        repositories: &[SavedRepository],
        since: Option<&str>,
        held: &[String],
    ) -> CycleReport {
        run_cycle(
            self.hub.as_ref(),
            self.store.as_ref(),
            self.git.as_ref(),
            self.resolver.as_ref(),
            repositories,
            since,
            held,
        )
    }

    fn resolve_conflict(
        &self,
        identifier: &str,
        conflict_id: &str,
        choice: Choice,
    ) -> Result<Vec<ConflictRowModel>, String> {
        settle_conflict(self.store.as_ref(), identifier, conflict_id, choice)
    }
}

fn input_of(adr: &UnsentAdr) -> AdrInput {
    AdrInput {
        status: adr.status.clone(),
        title: adr.title.clone(),
        problem_statement: adr.problem_statement.clone(),
        decisions_taken: adr.decisions_taken.clone(),
        alternate_decisions: adr.alternate_decisions.clone(),
        consequences: adr.consequences.clone(),
        affects: adr.affects.clone(),
        concepts: adr.concepts.clone(),
        rules: adr.rules.clone(),
        rule_checks: adr.rule_checks.iter().map(hub_rule_check).collect(),
        spec: adr.spec.clone(),
        supersedes: adr.supersedes.clone(),
        superseded_by: adr.superseded_by.clone(),
    }
}

fn hub_rule_check(check: &RuleCheck) -> HubRuleCheck {
    HubRuleCheck {
        rule: check.rule,
        language: check.language.clone(),
        pattern: check.pattern.clone(),
        message: check.message.clone(),
        status: check.status.as_str().to_owned(),
    }
}

/// A Rule Check from the hub; an unknown status is treated as Pending, so it never blocks.
fn local_rule_check(check: &HubRuleCheck) -> RuleCheck {
    RuleCheck {
        rule: check.rule,
        language: check.language.clone(),
        pattern: check.pattern.clone(),
        message: check.message.clone(),
        status: if check.status.eq_ignore_ascii_case("accepted") {
            CheckStatus::Accepted
        } else {
            CheckStatus::Pending
        },
    }
}

fn record_of(adr: &HubAdr) -> HubAdrRecord {
    HubAdrRecord {
        adr_id: adr.adr_id.clone(),
        status: adr.status.clone(),
        title: adr.title.clone(),
        problem_statement: adr.problem_statement.clone(),
        decisions_taken: adr.decisions_taken.clone(),
        alternate_decisions: adr.alternate_decisions.clone(),
        consequences: adr.consequences.clone(),
        affects: adr.affects.clone(),
        concepts: adr.concepts.clone(),
        rules: adr.rules.clone(),
        rule_checks: adr
            .rule_checks
            .as_ref()
            .map(|checks| checks.iter().map(local_rule_check).collect()),
        spec: adr.spec.clone(),
        supersedes: adr.supersedes.clone(),
        superseded_by: adr.superseded_by.clone(),
        created_by: adr.created_by.clone(),
        updated_by: adr.updated_by.clone(),
        created_at: adr.created_at.clone(),
        updated_at: adr.updated_at.clone(),
    }
}

fn spec_record_of(spec: &HubSpec) -> HubSpecRecord {
    HubSpecRecord {
        spec_id: spec.spec_id.clone(),
        title: spec.title.clone(),
        content: spec.content.clone(),
        created_by: spec.created_by.clone(),
        created_at: spec.created_at.clone(),
        updated_at: spec.updated_at.clone(),
    }
}

fn concept_record_of(concept: &HubConcept) -> HubConceptRecord {
    HubConceptRecord {
        concept: concept.concept.clone(),
        aliases: concept.aliases.clone(),
        created_by: concept.created_by.clone(),
        updated_by: concept.updated_by.clone(),
        created_at: concept.created_at.clone(),
        updated_at: concept.updated_at.clone(),
    }
}

/// Asks the resolver about each newly recorded conflict until `deadline`; later ones are left
/// open with a note. A conflict whose outcome cannot be stored stays open and only adds a
/// notice; the others are still settled.
///
/// Returns: whether any outcome could not be stored.
// ADR: Sam-ADR-014
fn settle_conflicts(
    store: &dyn Store,
    resolver: &dyn ConflictResolver,
    identifier: &str,
    new_conflicts: &[ObjectId],
    deadline: Instant,
) -> bool {
    if new_conflicts.is_empty() {
        return false;
    }
    let Ok(open) = store.open_conflicts(identifier) else {
        return true;
    };
    let mut failed = false;
    for conflict in open.iter().filter(|c| new_conflicts.contains(&c.id)) {
        let verdict = if Instant::now() >= deadline {
            Verdict::Unresolved {
                reason: BUDGET_USED_UP_REASON.to_owned(),
            }
        } else {
            resolver.decide(conflict)
        };
        let stored = match verdict {
            Verdict::Resolve { choice, reason } => {
                store.resolve_conflict(identifier, conflict.id, choice, Some(&reason))
            }
            Verdict::Unresolved { reason } => {
                store.note_conflict_reason(identifier, conflict.id, &reason)
            }
        };
        failed |= stored.is_err();
    }
    failed
}

/// Applies what the pull returned for one repository: Specs and Concepts first, then ADRs,
/// then settles the conflicts the ADRs raised.
// ADR: Sam-ADR-014
fn apply_page(
    store: &dyn Store,
    resolver: &dyn ConflictResolver,
    repository: &SavedRepository,
    page: &SyncPage,
    deadline: Instant,
    report: &mut CycleReport,
) {
    let identifier = repository.identifier.as_str();
    let specs: Vec<HubSpecRecord> = page
        .specs
        .iter()
        .filter(|spec| spec.project_id == repository.project_id)
        .map(spec_record_of)
        .collect();
    if !specs.is_empty() && store.apply_specs(identifier, &specs).is_err() {
        report.failures += 1;
    }
    let concepts: Vec<HubConceptRecord> = page
        .concepts
        .iter()
        .filter(|concept| concept.project_id == repository.project_id)
        .map(concept_record_of)
        .collect();
    if !concepts.is_empty() && store.apply_concepts(identifier, &concepts).is_err() {
        report.failures += 1;
    }
    let records: Vec<HubAdrRecord> = page
        .adrs
        .iter()
        .filter(|adr| adr.project_id == repository.project_id)
        .map(record_of)
        .collect();
    if records.is_empty() {
        return;
    }
    match store.apply(identifier, &records) {
        Ok(outcome) => {
            if settle_conflicts(store, resolver, identifier, &outcome.conflicts, deadline)
                && !report.notices.iter().any(|n| n == CONFLICT_NOTICE)
            {
                report.notices.push(CONFLICT_NOTICE.to_owned());
            }
        }
        Err(_) => report.failures += 1,
    }
}

/// Fetch, accept merged ADRs, then push the repository's unsent records.
///
/// Returns: the number of failed steps, or the Session rejection that stops the cycle.
fn push_repository(
    hub: &dyn Hub,
    store: &dyn Store,
    git: &dyn RepoGit,
    repository: &SavedRepository,
    push_allowed: bool,
) -> Result<usize, RejectReason> {
    let identifier = repository.identifier.as_str();
    if store.link(identifier).is_err() {
        return Ok(1);
    }
    let mut failures = 0;
    // A failed fetch (offline, no access) must not stop the push and pull.
    if git.fetch(&repository.path).is_ok()
        && let (Ok(merged), Ok(pending)) = (
            git.merged_adr_ids(&repository.path),
            store.pending_ids(identifier),
        )
    {
        for adr_id in pending.iter().filter(|id| merged.contains(id)) {
            if store.accept(identifier, adr_id).is_err() {
                failures += 1;
            }
        }
    }
    if !push_allowed {
        return Ok(failures);
    }
    // The hub refuses an ADR whose Concepts or Spec it does not have, so those go first.
    failures += push_concepts(hub, store, repository)?;
    failures += push_specs(hub, store, repository)?;
    let Ok(unsent) = store.unsent(identifier) else {
        return Ok(failures + 1);
    };
    // A record with an open conflict waits for the User's choice: the hub refuses the local
    // copy (422), so pushing it would fail on every cycle until then.
    let waiting: std::collections::HashSet<String> = store
        .open_conflicts(identifier)
        .unwrap_or_default()
        .into_iter()
        .flat_map(|conflict| [conflict.hub.adr_id, conflict.local.adr_id])
        .collect();
    for adr in unsent.into_iter().filter(|adr| !waiting.contains(&adr.adr_id)) {
        match hub.push(&repository.project_id, &adr.adr_id, &input_of(&adr)) {
            Ok(()) => {
                if store
                    .mark_pushed(identifier, &adr.adr_id, adr.updated_at_millis)
                    .is_err()
                {
                    failures += 1;
                }
            }
            Err(CallError::AuthRejected(reason)) => return Err(reason),
            Err(error) => {
                eprintln!("provenance: sync could not push ADR {}: {error}", adr.adr_id);
                failures += 1;
            }
        }
    }
    Ok(failures)
}

/// Pushes the repository's unsent Concepts. Returns the number of failed pushes, or the Session
/// rejection that stops the cycle.
fn push_concepts(
    hub: &dyn Hub,
    store: &dyn Store,
    repository: &SavedRepository,
) -> Result<usize, RejectReason> {
    let identifier = repository.identifier.as_str();
    let Ok(unsent) = store.unsent_concepts(identifier) else {
        return Ok(1);
    };
    let mut failures = 0;
    for concept in unsent {
        let input = ConceptInput {
            aliases: concept.aliases.clone(),
        };
        match hub.push_concept(&repository.project_id, &concept.concept, &input) {
            Ok(()) => {
                if store
                    .mark_concept_pushed(identifier, &concept.concept, concept.updated_at_millis)
                    .is_err()
                {
                    failures += 1;
                }
            }
            Err(CallError::AuthRejected(reason)) => return Err(reason),
            Err(error) => {
                eprintln!("provenance: sync could not push Concept {}: {error}", concept.concept);
                failures += 1;
            }
        }
    }
    Ok(failures)
}

/// Pushes the repository's unsent Specs. Returns the number of failed pushes, or the Session
/// rejection that stops the cycle.
fn push_specs(
    hub: &dyn Hub,
    store: &dyn Store,
    repository: &SavedRepository,
) -> Result<usize, RejectReason> {
    let identifier = repository.identifier.as_str();
    let Ok(unsent) = store.unsent_specs(identifier) else {
        return Ok(1);
    };
    let mut failures = 0;
    for spec in unsent {
        let input = SpecInput {
            title: spec.title,
            content: spec.content,
        };
        match hub.push_spec(&repository.project_id, &spec.spec_id, &input) {
            Ok(()) => {
                if store.mark_spec_pushed(identifier, &spec.spec_id).is_err() {
                    failures += 1;
                }
            }
            Err(CallError::AuthRejected(reason)) => return Err(reason),
            Err(error) => {
                eprintln!("provenance: sync could not push Spec {}: {error}", spec.spec_id);
                failures += 1;
            }
        }
    }
    Ok(failures)
}

/// One Sync cycle over `repositories`: push first, so unsent local edits are not overwritten,
/// then pull everything that changed on the hub since `since`, and settle new conflicts.
pub fn run_cycle(
    hub: &dyn Hub,
    store: &dyn Store,
    git: &dyn RepoGit,
    resolver: &dyn ConflictResolver,
    repositories: &[SavedRepository],
    since: Option<&str>,
    held: &[String],
) -> CycleReport {
    run_cycle_within(
        hub,
        store,
        git,
        resolver,
        repositories,
        since,
        held,
        AGENT_BUDGET,
    )
}

/// [`run_cycle`] with at most `agent_budget` spent asking the Agent about conflicts.
// ADR: Sam-ADR-014
#[allow(clippy::too_many_arguments)]
fn run_cycle_within(
    hub: &dyn Hub,
    store: &dyn Store,
    git: &dyn RepoGit,
    resolver: &dyn ConflictResolver,
    repositories: &[SavedRepository],
    since: Option<&str>,
    held: &[String],
    agent_budget: Duration,
) -> CycleReport {
    let mut report = CycleReport::default();
    for repository in repositories {
        match push_repository(
            hub,
            store,
            git,
            repository,
            !held.contains(&repository.remote_url),
        ) {
            Ok(failures) => report.failures += failures,
            Err(reason) => {
                report.rejected = Some(reason);
                return report;
            }
        }
    }
    let deadline = Instant::now() + agent_budget;
    match hub.pull(since) {
        Ok(page) => {
            for repository in repositories {
                apply_page(store, resolver, repository, &page, deadline, &mut report);
            }
            report.synced_at = Some(page.synced_at);
        }
        Err(CallError::AuthRejected(reason)) => {
            report.rejected = Some(reason);
            return report;
        }
        Err(error) => {
            eprintln!("provenance: sync could not pull from the hub: {error}");
            report.failures += 1;
        }
    }
    for repository in repositories {
        if let Ok(briefs) = store.briefs(&repository.identifier) {
            let adrs = briefs
                .into_iter()
                .map(|b| AdrSummary {
                    adr_id: b.adr_id,
                    title: b.title,
                    status: b.status,
                    affects: b.affects,
                    pending_rule_checks: b.pending_rule_checks,
                    detail: adrhub_sync_client::AdrDetail {
                        problem_statement: b.problem_statement,
                        decisions_taken: b.decisions_taken,
                        alternate_decisions: b.alternate_decisions,
                        consequences: b.consequences,
                        concepts: b.concepts,
                        rules: b.rules,
                        spec: b.spec,
                        supersedes: b.supersedes,
                        superseded_by: b.superseded_by,
                        created_by: b.created_by,
                        updated_by: b.updated_by,
                        created_at: b.created_at,
                        updated_at: b.updated_at,
                    },
                })
                .collect();
            report.summaries.push((repository.remote_url.clone(), adrs));
        }
        if let Ok(knowledge) = store.knowledge(&repository.identifier) {
            report.knowledge.push((repository.remote_url.clone(), knowledge));
        }
        if let Ok(rows) = open_conflict_rows(store, &repository.identifier) {
            report.conflicts.push((repository.remote_url.clone(), rows));
        }
    }
    report
}

/// Syncs through the real backend (`GET /sync`, `PUT /projects/{project}/adrs/{adr_id}`).
pub struct ApiHub {
    pub base_url: Option<String>,
    pub provider: Arc<dyn TokenProvider>,
}

impl ApiHub {
    fn base(&self) -> Result<&str, CallError> {
        self.base_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .ok_or_else(|| {
                CallError::Api(adrhub_sync_client::ApiFailure {
                    status: 0,
                    code: "backend_url_not_configured".to_owned(),
                    message: "Backend URL is not configured".to_owned(),
                })
            })
    }
}

impl Hub for ApiHub {
    fn pull(&self, since: Option<&str>) -> Result<SyncPage, CallError> {
        pull_changes(self.base()?, self.provider.as_ref(), since)
    }

    fn push(&self, project_id: &str, adr_id: &str, adr: &AdrInput) -> Result<(), CallError> {
        push_adr(
            self.base()?,
            self.provider.as_ref(),
            project_id,
            adr_id,
            adr,
        )
    }

    fn push_spec(
        &self,
        project_id: &str,
        spec_id: &str,
        spec: &SpecInput,
    ) -> Result<(), CallError> {
        push_spec(
            self.base()?,
            self.provider.as_ref(),
            project_id,
            spec_id,
            spec,
        )
    }

    fn push_concept(
        &self,
        project_id: &str,
        concept: &str,
        input: &ConceptInput,
    ) -> Result<(), CallError> {
        push_concept(
            self.base()?,
            self.provider.as_ref(),
            project_id,
            concept,
            input,
        )
    }
}

/// The Local DB, driven from the background thread through its own small runtime.
pub struct LocalDbStore {
    db: LocalDb,
    runtime: tokio::runtime::Runtime,
    /// The ADR Hub server's `/mcp` URL; Superseding records are created through it.
    server_url: Option<String>,
    /// Each linked Project's checkout, by identifier, as the last Sync saw it.
    checkouts: std::sync::Mutex<std::collections::HashMap<String, PathBuf>>,
}

impl LocalDbStore {
    pub fn open(backend: &adrhub_mcp::Backend) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let db = runtime
            .block_on(LocalDb::open(backend))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            db,
            runtime,
            server_url: None,
            checkouts: Default::default(),
        })
    }

    /// Creates Superseding records through the ADR Hub server at `url` (its `/mcp` endpoint).
    pub fn with_server(mut self, url: String) -> Self {
        self.server_url = Some(url);
        self
    }

    /// Remembers where each repository is checked out, for the server's `repo_path`.
    pub fn remember_checkouts(&self, repositories: &[SavedRepository]) {
        let mut checkouts = self.checkouts.lock().unwrap();
        for repository in repositories {
            checkouts.insert(repository.identifier.clone(), repository.path.clone());
        }
    }

    /// Runs one of the ADR Hub server's app-only tools for the Project `identifier`, with its
    /// checkout as `repo_path`.
    fn call_server(
        &self,
        url: &str,
        identifier: &str,
        tool: &str,
        arguments: impl FnOnce(&Path) -> serde_json::Value,
    ) -> Result<String, String> {
        let repo = self
            .checkouts
            .lock()
            .unwrap()
            .get(identifier)
            .cloned()
            .ok_or_else(|| format!("no checkout known for {identifier}; Sync once and try again"))?;
        self.runtime
            .block_on(via_server::call_app_tool(url, tool, arguments(&repo)))
    }

    /// Accepts a record's Pending Rule Checks through the server.
    pub fn accept_rule_checks_through_server(&self, identifier: &str, adr_id: &str) -> Result<bool, String> {
        match self.server_url.as_deref() {
            Some(url) => self
                .call_server(url, identifier, "accept_rule_checks", |repo| {
                    via_server::accept_rule_checks_args(repo, adr_id)
                })
                .map(|answer| via_server::accepted_some(&answer)),
            None => self
                .runtime
                .block_on(self.db.accept_rule_checks(identifier, adr_id))
                .map_err(|e| e.to_string()),
        }
    }
}

impl Store for LocalDbStore {
    fn link(&self, identifier: &str) -> Result<(), String> {
        self.runtime
            .block_on(self.db.link_project(identifier))
            .map_err(|e| e.to_string())
    }
    fn unsent(&self, identifier: &str) -> Result<Vec<UnsentAdr>, String> {
        self.runtime
            .block_on(self.db.unsent_adrs(identifier))
            .map_err(|e| e.to_string())
    }
    fn mark_pushed(
        &self,
        identifier: &str,
        adr_id: &str,
        updated_at_millis: i64,
    ) -> Result<bool, String> {
        self.runtime
            .block_on(self.db.mark_pushed(identifier, adr_id, updated_at_millis))
            .map_err(|e| e.to_string())
    }
    fn unsent_specs(&self, identifier: &str) -> Result<Vec<UnsentSpec>, String> {
        self.runtime
            .block_on(self.db.unsent_specs(identifier))
            .map_err(|e| e.to_string())
    }
    fn mark_spec_pushed(&self, identifier: &str, spec_id: &str) -> Result<bool, String> {
        self.runtime
            .block_on(self.db.mark_spec_pushed(identifier, spec_id))
            .map_err(|e| e.to_string())
    }
    fn unsent_concepts(&self, identifier: &str) -> Result<Vec<UnsentConcept>, String> {
        self.runtime
            .block_on(self.db.unsent_concepts(identifier))
            .map_err(|e| e.to_string())
    }
    fn mark_concept_pushed(
        &self,
        identifier: &str,
        concept: &str,
        updated_at_millis: i64,
    ) -> Result<bool, String> {
        self.runtime
            .block_on(
                self.db
                    .mark_concept_pushed(identifier, concept, updated_at_millis),
            )
            .map_err(|e| e.to_string())
    }
    fn apply(&self, identifier: &str, records: &[HubAdrRecord]) -> Result<ApplyOutcome, String> {
        self.runtime
            .block_on(self.db.apply_hub_adrs(identifier, records))
            .map_err(|e| e.to_string())
    }
    fn apply_specs(&self, identifier: &str, records: &[HubSpecRecord]) -> Result<usize, String> {
        self.runtime
            .block_on(self.db.apply_hub_specs(identifier, records))
            .map_err(|e| e.to_string())
    }
    fn apply_concepts(
        &self,
        identifier: &str,
        records: &[HubConceptRecord],
    ) -> Result<usize, String> {
        self.runtime
            .block_on(self.db.apply_hub_concepts(identifier, records))
            .map_err(|e| e.to_string())
    }
    fn open_conflicts(&self, identifier: &str) -> Result<Vec<ConflictDoc>, String> {
        self.runtime
            .block_on(self.db.open_conflicts(identifier))
            .map_err(|e| e.to_string())
    }
    fn resolve_conflict(
        &self,
        identifier: &str,
        conflict_id: ObjectId,
        choice: Choice,
        reason: Option<&str>,
    ) -> Result<(), String> {
        if let Some(url) = self.server_url.as_deref() {
            return self
                .call_server(url, identifier, "resolve_conflict", |repo| {
                    via_server::resolve_conflict_args(repo, &conflict_id.to_hex(), choice, reason)
                })
                .map(|_| ());
        }
        self.runtime
            .block_on(
                self.db
                    .resolve_conflict(identifier, conflict_id, choice, reason),
            )
            .map_err(|e| e.to_string())
    }
    fn note_conflict_reason(
        &self,
        identifier: &str,
        conflict_id: ObjectId,
        reason: &str,
    ) -> Result<(), String> {
        self.runtime
            .block_on(
                self.db
                    .note_conflict_reason(identifier, conflict_id, reason),
            )
            .map_err(|e| e.to_string())
    }
    fn pending_ids(&self, identifier: &str) -> Result<Vec<String>, String> {
        self.runtime
            .block_on(self.db.pending_adr_ids(identifier))
            .map_err(|e| e.to_string())
    }
    fn accept(&self, identifier: &str, adr_id: &str) -> Result<(), String> {
        if let Some(url) = self.server_url.as_deref() {
            return self
                .call_server(url, identifier, "set_adr_status", |repo| {
                    via_server::set_status_args(repo, adr_id, "accepted")
                })
                .map(|_| ());
        }
        self.runtime
            .block_on(self.db.set_status(identifier, adr_id, "accepted"))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    fn briefs(&self, identifier: &str) -> Result<Vec<AdrBrief>, String> {
        self.runtime
            .block_on(self.db.adr_briefs(identifier))
            .map_err(|e| e.to_string())
    }
    fn knowledge(&self, identifier: &str) -> Result<crate::features::knowledge::Knowledge, String> {
        let specs = self
            .runtime
            .block_on(self.db.spec_briefs(identifier))
            .map_err(|e| e.to_string())?;
        let glossary = self
            .runtime
            .block_on(self.db.concept_briefs(identifier))
            .map_err(|e| e.to_string())?;
        Ok(crate::features::knowledge::Knowledge {
            specs: specs.into_iter().map(Into::into).collect(),
            glossary: glossary.into_iter().map(Into::into).collect(),
        })
    }
}

/// System git.
pub struct SystemRepoGit;

/// The `id:` line of an ADR file, or its file name without extension.
fn declared_id(text: &str, path: &str) -> String {
    text.lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim().eq_ignore_ascii_case("id") && !value.trim().is_empty())
                .then(|| value.trim().to_owned())
        })
        .unwrap_or_else(|| {
            PathBuf::from(path)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
}

impl RepoGit for SystemRepoGit {
    fn fetch(&self, repository: &Path) -> Result<(), String> {
        adrhub_git::fetch_origin(repository, &SystemGit as &dyn GitRunner)
    }

    fn merged_adr_ids(&self, repository: &Path) -> Result<Vec<String>, String> {
        let files = adrhub_git::files_on_default_branch(repository, ADR_FOLDER, &SystemGit)?;
        Ok(files
            .iter()
            .filter(|path| path.ends_with(".md"))
            .filter_map(|path| {
                adrhub_git::file_on_default_branch(repository, path, &SystemGit)
                    .ok()
                    .map(|text| declared_id(&text, path))
            })
            .collect())
    }
}

/// The shipped Syncer: real backend, Local DB and git. The Local DB opens on first use.
pub struct RealSyncer {
    hub: Arc<ApiHub>,
    resolver: Arc<dyn ConflictResolver>,
    backend: Result<adrhub_mcp::Backend, String>,
    /// The ADR Hub server's `/mcp` URL on this Mac.
    server_url: Option<String>,
    store: std::sync::OnceLock<Result<Arc<LocalDbStore>, String>>,
}

impl RealSyncer {
    pub fn new(
        base_url: Option<String>,
        provider: Arc<dyn TokenProvider>,
        resolver: Arc<dyn ConflictResolver>,
    ) -> Self {
        Self {
            hub: Arc::new(ApiHub { base_url, provider }),
            resolver,
            server_url: adrhub_mcp::Config::from_env()
                .ok()
                .map(|config| format!("http://127.0.0.1:{}/mcp", config.port)),
            backend: adrhub_mcp::Config::from_env()
                .map(|config| config.backend)
                .map_err(|error| error.to_string()),
            store: std::sync::OnceLock::new(),
        }
    }
}

impl RealSyncer {
    fn local_store(&self) -> Result<&Arc<LocalDbStore>, String> {
        self.store
            .get_or_init(|| {
                self.backend
                    .clone()
                    .and_then(|backend| LocalDbStore::open(&backend))
                    .map(|store| match self.server_url.clone() {
                        Some(url) => store.with_server(url),
                        None => store,
                    })
                    .map(Arc::new)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

impl Syncer for RealSyncer {
    fn accept_rule_checks(&self, identifier: &str, adr_id: &str) -> Result<bool, String> {
        let store = self.store.get_or_init(|| {
            self.backend
                .clone()
                .and_then(|backend| LocalDbStore::open(&backend))
                    .map(|store| match self.server_url.clone() {
                        Some(url) => store.with_server(url),
                        None => store,
                    })
                    .map(Arc::new)
        });
        let store = store.as_ref().map_err(Clone::clone)?;
        store.accept_rule_checks_through_server(identifier, adr_id)
    }

    fn run(
        &self,
        repositories: &[SavedRepository],
        since: Option<&str>,
        held: &[String],
    ) -> CycleReport {
        match self.local_store() {
            Ok(store) => {
                store.remember_checkouts(repositories);
                run_cycle(
                self.hub.as_ref(),
                store.as_ref(),
                &SystemRepoGit,
                self.resolver.as_ref(),
                repositories,
                since,
                held,
            )
            }
            Err(_) => CycleReport {
                failures: 1,
                ..CycleReport::default()
            },
        }
    }

    fn resolve_conflict(
        &self,
        identifier: &str,
        conflict_id: &str,
        choice: Choice,
    ) -> Result<Vec<ConflictRowModel>, String> {
        settle_conflict(
            self.local_store()?.as_ref(),
            identifier,
            conflict_id,
            choice,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use adrhub_mcp::{AdrDoc, Choice, HubConceptRecord, HubSpecRecord, ObjectId};
    use adrhub_sync_client::{HubConcept, HubSpec};
    use serde_json::json;

    use super::*;
    use crate::features::conflicts::Verdict;

    type Log = Arc<Mutex<Vec<String>>>;

    struct FakeHub {
        log: Log,
        pull: Result<SyncPage, CallError>,
        push_error: Option<fn() -> CallError>,
    }

    impl Hub for FakeHub {
        fn pull(&self, since: Option<&str>) -> Result<SyncPage, CallError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("pull:{}", since.unwrap_or("-")));
            self.pull.clone()
        }
        fn push(&self, project_id: &str, adr_id: &str, _: &AdrInput) -> Result<(), CallError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("push:{project_id}:{adr_id}"));
            self.push_error.map_or(Ok(()), |error| Err(error()))
        }
        fn push_spec(
            &self,
            project_id: &str,
            spec_id: &str,
            _: &SpecInput,
        ) -> Result<(), CallError> {
            self.log
                .lock()
                .unwrap()
                .push(format!("push-spec:{project_id}:{spec_id}"));
            self.push_error.map_or(Ok(()), |error| Err(error()))
        }
        fn push_concept(
            &self,
            project_id: &str,
            concept: &str,
            input: &ConceptInput,
        ) -> Result<(), CallError> {
            self.log.lock().unwrap().push(format!(
                "push-concept:{project_id}:{concept}:{}",
                input.aliases.join("|")
            ));
            self.push_error.map_or(Ok(()), |error| Err(error()))
        }
    }

    struct FakeStore {
        log: Log,
        unsent: Vec<&'static str>,
        unsent_specs: Vec<&'static str>,
        unsent_concepts: Vec<&'static str>,
        pending: Vec<&'static str>,
        conflicts: Vec<ConflictDoc>,
        failing_resolutions: Vec<ObjectId>,
    }

    impl FakeStore {
        fn new(log: Log, unsent: Vec<&'static str>, pending: Vec<&'static str>) -> Self {
            Self {
                log,
                unsent,
                unsent_specs: vec![],
                unsent_concepts: vec![],
                pending,
                conflicts: vec![],
                failing_resolutions: vec![],
            }
        }
    }

    struct FakeResolver {
        verdict: Verdict,
        log: Log,
    }

    impl ConflictResolver for FakeResolver {
        fn decide(&self, conflict: &ConflictDoc) -> Verdict {
            self.log
                .lock()
                .unwrap()
                .push(format!("decide:{}", conflict.id));
            self.verdict.clone()
        }
    }

    fn timestamp() -> serde_json::Value {
        json!({"$date": "2026-01-01T00:00:00Z"})
    }

    fn adr_doc(adr_id: &str) -> AdrDoc {
        serde_json::from_value(json!({
            "project_id": {"$oid": ObjectId::new().to_hex()},
            "adr_id": adr_id,
            "status": "accepted",
            "title": "t",
            "problem_statement": "",
            "decisions_taken": "",
            "alternate_decisions": "",
            "consequences": "",
            "affects": [],
            "concepts": [],
            "rules": [],
            "spec": null,
            "supersedes": [],
            "superseded_by": null,
            "created_by": "a",
            "updated_by": "a",
            "created_at": timestamp(),
            "updated_at": timestamp(),
            "pushed_at": null,
        }))
        .unwrap()
    }

    fn conflict_doc() -> ConflictDoc {
        ConflictDoc {
            id: ObjectId::new(),
            project_id: ObjectId::new(),
            hub: adr_doc("A"),
            local: adr_doc("A"),
            kind: adrhub_mcp::conflict::ConflictKind::SameIdDifferentContent,
            state: adrhub_mcp::conflict::ConflictState::Open,
            agent_reason: None,
            created_at: serde_json::from_value(timestamp()).unwrap(),
        }
    }

    fn unsent(adr_id: &str) -> UnsentAdr {
        UnsentAdr {
            adr_id: adr_id.to_owned(),
            status: "pending".into(),
            title: "t".into(),
            problem_statement: String::new(),
            decisions_taken: String::new(),
            alternate_decisions: String::new(),
            consequences: String::new(),
            affects: vec![],
            concepts: vec![],
            rules: vec![],
            rule_checks: vec![],
            spec: None,
            supersedes: vec![],
            superseded_by: None,
            updated_at_millis: 7,
        }
    }

    impl Store for FakeStore {
        fn link(&self, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn unsent(&self, _: &str) -> Result<Vec<UnsentAdr>, String> {
            Ok(self.unsent.iter().map(|id| unsent(id)).collect())
        }
        fn mark_pushed(&self, _: &str, adr_id: &str, _: i64) -> Result<bool, String> {
            self.log.lock().unwrap().push(format!("marked:{adr_id}"));
            Ok(true)
        }
        fn unsent_specs(&self, _: &str) -> Result<Vec<UnsentSpec>, String> {
            Ok(self
                .unsent_specs
                .iter()
                .map(|id| UnsentSpec {
                    spec_id: (*id).to_owned(),
                    title: "t".into(),
                    content: "c".into(),
                })
                .collect())
        }
        fn mark_spec_pushed(&self, _: &str, spec_id: &str) -> Result<bool, String> {
            self.log
                .lock()
                .unwrap()
                .push(format!("marked-spec:{spec_id}"));
            Ok(true)
        }
        fn unsent_concepts(&self, _: &str) -> Result<Vec<UnsentConcept>, String> {
            Ok(self
                .unsent_concepts
                .iter()
                .map(|name| UnsentConcept {
                    concept: (*name).to_owned(),
                    aliases: vec![format!("{name} alias")],
                    updated_at_millis: 9,
                })
                .collect())
        }
        fn mark_concept_pushed(
            &self,
            _: &str,
            concept: &str,
            updated_at_millis: i64,
        ) -> Result<bool, String> {
            self.log
                .lock()
                .unwrap()
                .push(format!("marked-concept:{concept}:{updated_at_millis}"));
            Ok(true)
        }
        fn apply(
            &self,
            identifier: &str,
            records: &[HubAdrRecord],
        ) -> Result<ApplyOutcome, String> {
            self.log
                .lock()
                .unwrap()
                .push(format!("apply:{identifier}:{}", records.len()));
            Ok(ApplyOutcome {
                changed: records.len(),
                conflicts: self.conflicts.iter().map(|conflict| conflict.id).collect(),
            })
        }
        fn apply_specs(&self, _: &str, records: &[HubSpecRecord]) -> Result<usize, String> {
            self.log
                .lock()
                .unwrap()
                .push(format!("specs:{}", records.len()));
            Ok(records.len())
        }
        fn apply_concepts(&self, _: &str, records: &[HubConceptRecord]) -> Result<usize, String> {
            self.log
                .lock()
                .unwrap()
                .push(format!("concepts:{}", records.len()));
            Ok(records.len())
        }
        fn open_conflicts(&self, _: &str) -> Result<Vec<ConflictDoc>, String> {
            Ok(self.conflicts.clone())
        }
        fn resolve_conflict(
            &self,
            _: &str,
            conflict_id: ObjectId,
            choice: Choice,
            reason: Option<&str>,
        ) -> Result<(), String> {
            if self.failing_resolutions.contains(&conflict_id) {
                return Err("disk full".into());
            }
            self.log.lock().unwrap().push(format!(
                "resolve:{conflict_id}:{choice:?}:{}",
                reason.unwrap_or_default()
            ));
            Ok(())
        }
        fn note_conflict_reason(
            &self,
            _: &str,
            conflict_id: ObjectId,
            reason: &str,
        ) -> Result<(), String> {
            self.log
                .lock()
                .unwrap()
                .push(format!("note:{conflict_id}:{reason}"));
            Ok(())
        }
        fn pending_ids(&self, _: &str) -> Result<Vec<String>, String> {
            Ok(self.pending.iter().map(|id| (*id).to_owned()).collect())
        }
        fn accept(&self, _: &str, adr_id: &str) -> Result<(), String> {
            self.log.lock().unwrap().push(format!("accept:{adr_id}"));
            Ok(())
        }
        fn briefs(&self, _: &str) -> Result<Vec<AdrBrief>, String> {
            Ok(vec![])
        }
    }

    struct FakeGit {
        fetch_ok: bool,
        merged: Vec<&'static str>,
    }

    impl RepoGit for FakeGit {
        fn fetch(&self, _: &Path) -> Result<(), String> {
            if self.fetch_ok {
                Ok(())
            } else {
                Err("offline".into())
            }
        }
        fn merged_adr_ids(&self, _: &Path) -> Result<Vec<String>, String> {
            Ok(self.merged.iter().map(|id| (*id).to_owned()).collect())
        }
    }

    fn repository() -> SavedRepository {
        SavedRepository {
            path: PathBuf::from("/r"),
            remote_url: "git@bitbucket.org:t/a.git".into(),
            project_id: "p1".into(),
            identifier: "ID".into(),
            adrs: vec![],
            guardrails: None,
        }
    }

    fn hub_adr(project_id: &str, adr_id: &str) -> HubAdr {
        HubAdr {
            project_id: project_id.into(),
            adr_id: adr_id.into(),
            status: "accepted".into(),
            title: "t".into(),
            problem_statement: String::new(),
            decisions_taken: String::new(),
            alternate_decisions: String::new(),
            consequences: String::new(),
            affects: vec![],
            concepts: vec![],
            rules: vec![],
            rule_checks: None,
            spec: None,
            supersedes: vec![],
            superseded_by: None,
            created_by: "a".into(),
            updated_by: "a".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    fn hub_spec(project_id: &str, spec_id: &str) -> HubSpec {
        HubSpec {
            project_id: project_id.into(),
            spec_id: spec_id.into(),
            title: "t".into(),
            content: "c".into(),
            created_by: "a".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    fn hub_concept(project_id: &str, concept: &str) -> HubConcept {
        HubConcept {
            project_id: project_id.into(),
            concept: concept.into(),
            aliases: vec![],
            created_by: "a".into(),
            updated_by: "a".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    fn page(adrs: Vec<HubAdr>) -> Result<SyncPage, CallError> {
        Ok(SyncPage {
            adrs,
            specs: Vec::new(),
            concepts: Vec::new(),
            synced_at: "T9".into(),
        })
    }

    fn network_error() -> CallError {
        CallError::Api(adrhub_sync_client::ApiFailure {
            status: 0,
            code: "network_error".into(),
            message: "down".into(),
        })
    }

    fn run(
        pull: Result<SyncPage, CallError>,
        push_error: Option<fn() -> CallError>,
        unsent: Vec<&'static str>,
        pending: Vec<&'static str>,
        git: FakeGit,
        since: Option<&str>,
    ) -> (CycleReport, Vec<String>) {
        let log: Log = Arc::default();
        let hub = FakeHub {
            log: log.clone(),
            pull,
            push_error,
        };
        let store = FakeStore::new(log.clone(), unsent, pending);
        let resolver = unresolving(&log);
        let report = run_cycle(&hub, &store, &git, &resolver, &[repository()], since, &[]);
        let entries = log.lock().unwrap().clone();
        (report, entries)
    }

    fn unresolving(log: &Log) -> FakeResolver {
        FakeResolver {
            verdict: Verdict::Unresolved {
                reason: "not sure".into(),
            },
            log: log.clone(),
        }
    }

    /// Runs a cycle whose pull records `conflicts`; returns the report and the log.
    fn run_with_conflicts(
        conflicts: Vec<ConflictDoc>,
        failing_resolutions: Vec<ObjectId>,
        verdict: Verdict,
    ) -> (CycleReport, Vec<String>) {
        let log: Log = Arc::default();
        let hub = FakeHub {
            log: log.clone(),
            pull: page(vec![hub_adr("p1", "A")]),
            push_error: None,
        };
        let mut store = FakeStore::new(log.clone(), vec![], vec![]);
        store.conflicts = conflicts;
        store.failing_resolutions = failing_resolutions;
        let resolver = FakeResolver {
            verdict,
            log: log.clone(),
        };
        let report = run_cycle(
            &hub,
            &store,
            &online(vec![]),
            &resolver,
            &[repository()],
            None,
            &[],
        );
        let entries = log.lock().unwrap().clone();
        (report, entries)
    }

    fn online(merged: Vec<&'static str>) -> FakeGit {
        FakeGit {
            fetch_ok: true,
            merged,
        }
    }

    #[test]
    fn a_cycle_should_accept_merged_adrs_then_push_then_pull_in_that_order() {
        let (report, log) = run(
            page(vec![hub_adr("p1", "B")]),
            None,
            vec!["A"],
            vec!["A", "C"],
            online(vec!["A"]),
            Some("T1"),
        );
        assert_eq!(
            log,
            ["accept:A", "push:p1:A", "marked:A", "pull:T1", "apply:ID:1"]
        );
        assert_eq!(
            (report.failures, report.synced_at.as_deref()),
            (0, Some("T9"))
        );
    }

    #[test]
    fn a_repository_held_by_reconciliation_should_be_pulled_but_not_pushed() {
        let log: Log = Arc::default();
        let hub = FakeHub {
            log: log.clone(),
            pull: page(vec![]),
            push_error: None,
        };
        let store = FakeStore::new(log.clone(), vec!["A"], vec![]);
        let held = [repository().remote_url];
        run_cycle(
            &hub,
            &store,
            &online(vec![]),
            &unresolving(&log),
            &[repository()],
            None,
            &held,
        );
        assert_eq!(*log.lock().unwrap(), ["pull:-"]);
    }

    #[test]
    fn a_pull_without_a_position_should_ask_for_everything() {
        let (_, log) = run(page(vec![]), None, vec![], vec![], online(vec![]), None);
        assert_eq!(log, ["pull:-"]);
    }

    #[test]
    fn a_failed_fetch_should_not_stop_the_push_and_pull() {
        let git = FakeGit {
            fetch_ok: false,
            merged: vec!["A"],
        };
        let (report, log) = run(page(vec![]), None, vec!["A"], vec!["A"], git, None);
        assert_eq!(log, ["push:p1:A", "marked:A", "pull:-"]);
        assert_eq!(report.failures, 0);
    }

    #[test]
    fn a_record_with_an_open_conflict_should_wait_for_the_user_instead_of_failing_each_sync() {
        let log: Log = Arc::default();
        let hub = FakeHub { log: log.clone(), pull: page(vec![]), push_error: Some(network_error) };
        let mut store = FakeStore::new(log.clone(), vec!["A"], vec![]);
        store.conflicts = vec![conflict_doc()];
        let report = run_cycle(
            &hub,
            &store,
            &online(vec![]),
            &FakeResolver { verdict: Verdict::Unresolved { reason: String::new() }, log: log.clone() },
            &[repository()],
            None,
            &[],
        );
        let log = log.lock().unwrap().clone();
        assert!(!log.iter().any(|entry| entry.starts_with("push:")), "{log:?}");
        assert_eq!(report.failures, 0);
    }

    #[test]
    fn a_failed_push_should_stay_unsent_count_a_failure_and_still_pull() {
        let (report, log) = run(
            page(vec![]),
            Some(network_error),
            vec!["A"],
            vec![],
            online(vec![]),
            None,
        );
        assert_eq!(log, ["push:p1:A", "pull:-"]);
        assert_eq!(report.failures, 1);
        assert_eq!(report.synced_at.as_deref(), Some("T9"));
    }

    /// Runs a cycle with unsent Concepts, Specs and ADRs; `held` holds back the repository.
    fn run_glossary(
        push_error: Option<fn() -> CallError>,
        held: bool,
    ) -> (CycleReport, Vec<String>) {
        let log: Log = Arc::default();
        let hub = FakeHub {
            log: log.clone(),
            pull: page(vec![]),
            push_error,
        };
        let mut store = FakeStore::new(log.clone(), vec!["A"], vec![]);
        store.unsent_concepts = vec!["Ledger"];
        store.unsent_specs = vec!["S1"];
        let held = if held {
            vec![repository().remote_url]
        } else {
            vec![]
        };
        let report = run_cycle(
            &hub,
            &store,
            &online(vec![]),
            &unresolving(&log),
            &[repository()],
            None,
            &held,
        );
        let entries = log.lock().unwrap().clone();
        (report, entries)
    }

    #[test]
    fn concepts_then_specs_then_adrs_should_be_pushed_before_the_pull() {
        let (report, log) = run_glossary(None, false);
        assert_eq!(
            log,
            [
                "push-concept:p1:Ledger:Ledger alias",
                "marked-concept:Ledger:9",
                "push-spec:p1:S1",
                "marked-spec:S1",
                "push:p1:A",
                "marked:A",
                "pull:-",
            ]
        );
        assert_eq!(report.failures, 0);
    }

    #[test]
    fn a_held_repository_should_not_push_specs_or_concepts() {
        let (_, log) = run_glossary(None, true);
        assert_eq!(log, ["pull:-"]);
    }

    #[test]
    fn failed_spec_and_concept_pushes_should_stay_unmarked_and_still_pull() {
        let (report, log) = run_glossary(Some(network_error), false);
        assert_eq!(
            log,
            [
                "push-concept:p1:Ledger:Ledger alias",
                "push-spec:p1:S1",
                "push:p1:A",
                "pull:-"
            ]
        );
        assert_eq!(report.failures, 3);
        assert_eq!(report.synced_at.as_deref(), Some("T9"));
    }

    #[test]
    fn a_rejected_session_on_a_concept_push_should_stop_the_cycle() {
        let (report, log) = run_glossary(
            Some(|| CallError::AuthRejected(RejectReason::Expired)),
            false,
        );
        assert_eq!(log, ["push-concept:p1:Ledger:Ledger alias"]);
        assert_eq!(report.rejected, Some(RejectReason::Expired));
    }

    #[test]
    fn a_failed_pull_should_not_move_the_position() {
        let (report, _) = run(
            Err(network_error()),
            None,
            vec![],
            vec![],
            online(vec![]),
            Some("T1"),
        );
        assert_eq!((report.failures, report.synced_at), (1, None));
    }

    #[test]
    fn a_rejected_session_on_push_should_stop_before_pulling() {
        let (report, log) = run(
            page(vec![]),
            Some(|| CallError::AuthRejected(RejectReason::Expired)),
            vec!["A"],
            vec![],
            online(vec![]),
            None,
        );
        assert_eq!(log, ["push:p1:A"]);
        assert_eq!(report.rejected, Some(RejectReason::Expired));
    }

    #[test]
    fn a_rejected_session_on_pull_should_be_reported() {
        let (report, _) = run(
            Err(CallError::AuthRejected(RejectReason::Expired)),
            None,
            vec![],
            vec![],
            online(vec![]),
            None,
        );
        assert_eq!(
            (report.rejected, report.synced_at),
            (Some(RejectReason::Expired), None)
        );
    }

    #[test]
    fn pulled_adrs_of_other_projects_should_not_be_applied() {
        let (_, log) = run(
            page(vec![hub_adr("other", "X")]),
            None,
            vec![],
            vec![],
            online(vec![]),
            None,
        );
        assert_eq!(log, ["pull:-"]);
    }

    #[test]
    fn cycle_applies_specs_and_concepts() {
        let log: Log = Arc::default();
        let hub = FakeHub {
            log: log.clone(),
            pull: Ok(SyncPage {
                adrs: vec![hub_adr("p1", "A")],
                specs: vec![hub_spec("p1", "S1"), hub_spec("other", "S2")],
                concepts: vec![hub_concept("p1", "Timesheet")],
                synced_at: "T9".into(),
            }),
            push_error: None,
        };
        let store = FakeStore::new(log.clone(), vec![], vec![]);
        let report = run_cycle(
            &hub,
            &store,
            &online(vec![]),
            &unresolving(&log),
            &[repository()],
            None,
            &[],
        );
        assert_eq!(
            *log.lock().unwrap(),
            ["pull:-", "specs:1", "concepts:1", "apply:ID:1"]
        );
        assert_eq!(report.failures, 0);
    }

    #[test]
    fn cycle_auto_resolves_when_agent_decides() {
        let conflict = conflict_doc();
        let id = conflict.id;
        let (report, log) = run_with_conflicts(
            vec![conflict],
            vec![],
            Verdict::Resolve {
                choice: Choice::Theirs,
                reason: "wording only".into(),
            },
        );
        assert_eq!(
            log,
            [
                "pull:-".to_owned(),
                "apply:ID:1".to_owned(),
                format!("decide:{id}"),
                format!("resolve:{id}:Theirs:wording only"),
            ]
        );
        assert!(report.notices.is_empty());
    }

    #[test]
    fn cycle_leaves_conflict_open_when_agent_unresolved() {
        let conflict = conflict_doc();
        let id = conflict.id;
        let (report, log) = run_with_conflicts(
            vec![conflict],
            vec![],
            Verdict::Unresolved {
                reason: "decisions differ".into(),
            },
        );
        assert_eq!(
            log[2..],
            [
                format!("decide:{id}"),
                format!("note:{id}:decisions differ")
            ]
        );
        assert!(report.notices.is_empty());
    }

    #[test]
    fn cycle_stops_asking_the_agent_once_the_time_budget_is_used_up() {
        let (first, second) = (conflict_doc(), conflict_doc());
        let (first_id, second_id) = (first.id, second.id);
        let log: Log = Arc::default();
        let hub = FakeHub {
            log: log.clone(),
            pull: page(vec![hub_adr("p1", "A")]),
            push_error: None,
        };
        let mut store = FakeStore::new(log.clone(), vec![], vec![]);
        store.conflicts = vec![first, second];
        let resolver = unresolving(&log);
        let report = run_cycle_within(
            &hub,
            &store,
            &online(vec![]),
            &resolver,
            &[repository()],
            None,
            &[],
            Duration::ZERO,
        );
        let log = log.lock().unwrap().clone();
        assert!(
            !log.iter().any(|line| line.starts_with("decide:")),
            "{log:?}"
        );
        for id in [first_id, second_id] {
            assert!(
                log.contains(&format!("note:{id}:{BUDGET_USED_UP_REASON}")),
                "{log:?}"
            );
        }
        assert!(report.notices.is_empty());
    }

    #[test]
    fn cycle_leaves_conflict_open_when_agent_errors() {
        let (first, second) = (conflict_doc(), conflict_doc());
        let (first_id, second_id) = (first.id, second.id);
        let (report, log) = run_with_conflicts(
            vec![first, second],
            vec![first_id],
            Verdict::Resolve {
                choice: Choice::Superseded,
                reason: "newer".into(),
            },
        );
        assert!(
            log.contains(&format!("resolve:{second_id}:Superseded:newer")),
            "the other conflict is still settled: {log:?}"
        );
        assert!(
            !log.iter()
                .any(|line| line.starts_with(&format!("resolve:{first_id}")))
        );
        assert_eq!(report.notices, [CONFLICT_NOTICE]);
        assert_eq!(report.synced_at.as_deref(), Some("T9"));
    }

    #[test]
    fn declared_id_should_prefer_the_id_line_and_fall_back_to_the_file_name() {
        assert_eq!(
            declared_id("id: Sam-ADR-001\n", "docs/adr/x.md"),
            "Sam-ADR-001"
        );
        assert_eq!(
            declared_id("# no id\n", "docs/adr/Sam-ADR-002_x.md"),
            "Sam-ADR-002_x"
        );
    }

    #[test]
    fn an_unconfigured_backend_should_be_an_api_failure_not_a_panic() {
        struct NoToken;
        impl TokenProvider for NoToken {
            fn id_token(&self) -> Result<String, adrhub_sync_client::TokenError> {
                Err(adrhub_sync_client::TokenError::SignedOut)
            }
            fn refresh(&self) -> Result<String, adrhub_sync_client::TokenError> {
                Err(adrhub_sync_client::TokenError::SignedOut)
            }
        }
        let hub = ApiHub {
            base_url: None,
            provider: Arc::new(NoToken),
        };
        assert!(matches!(hub.pull(None), Err(CallError::Api(_))));
    }
}
