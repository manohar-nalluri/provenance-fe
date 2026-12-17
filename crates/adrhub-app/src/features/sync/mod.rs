// ADR: Sam-ADR-012
//! Sync: one cycle that fetches git, marks merged ADRs accepted, pushes unsent Local DB records
//! to the hub, then pulls what changed on the hub. The shipped app uses the real hub, Local DB
//! and git; the traits exist so the cycle's ordering and failures are unit-testable.

pub mod position;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use adrhub_git::{GitRunner, SystemGit};
use adrhub_mcp::{
    AdrBrief, HubAdrRecord, LocalDb, UnsentAdr,
    rule_check::{CheckStatus, RuleCheck},
};
use adrhub_sync_client::{
    AdrInput, AdrSummary, CallError, HubAdr, HubRuleCheck, RejectReason, SyncPage, TokenProvider,
    pull_changes, push_adr,
};

use crate::features::{conflicts::ADR_FOLDER, saved_repositories::SavedRepository};

/// Time between automatic Syncs.
pub const SYNC_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Shown when part of a Sync failed; fixed so repeated failures show one notice.
pub const FAILURE_NOTICE: &str = "Sync could not finish for some repositories";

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
}

pub trait Hub: Send + Sync {
    fn pull(&self, since: Option<&str>) -> Result<SyncPage, CallError>;
    fn push(&self, project_id: &str, adr_id: &str, adr: &AdrInput) -> Result<(), CallError>;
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
    fn apply(&self, identifier: &str, records: &[HubAdrRecord]) -> Result<usize, String>;
    fn pending_ids(&self, identifier: &str) -> Result<Vec<String>, String>;
    fn accept(&self, identifier: &str, adr_id: &str) -> Result<(), String>;
    fn briefs(&self, identifier: &str) -> Result<Vec<AdrBrief>, String>;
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

    /// Accepts the Pending Rule Checks of record `adr_id` in the Project `identifier`, once the
    /// User has reviewed them. Returns whether there were any.
    fn accept_rule_checks(&self, _identifier: &str, _adr_id: &str) -> Result<bool, String> {
        Ok(false)
    }
}

pub struct HubSyncer {
    pub hub: Arc<dyn Hub>,
    pub store: Arc<dyn Store>,
    pub git: Arc<dyn RepoGit>,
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
            repositories,
            since,
            held,
        )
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
    let Ok(unsent) = store.unsent(identifier) else {
        return Ok(failures + 1);
    };
    for adr in unsent {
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
            Err(_) => failures += 1,
        }
    }
    Ok(failures)
}

/// One Sync cycle over `repositories`: push first, so unsent local edits are not overwritten,
/// then pull everything that changed on the hub since `since`.
pub fn run_cycle(
    hub: &dyn Hub,
    store: &dyn Store,
    git: &dyn RepoGit,
    repositories: &[SavedRepository],
    since: Option<&str>,
    held: &[String],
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
    match hub.pull(since) {
        Ok(page) => {
            for repository in repositories {
                let records: Vec<HubAdrRecord> = page
                    .adrs
                    .iter()
                    .filter(|adr| adr.project_id == repository.project_id)
                    .map(record_of)
                    .collect();
                if !records.is_empty() && store.apply(&repository.identifier, &records).is_err() {
                    report.failures += 1;
                }
            }
            report.synced_at = Some(page.synced_at);
        }
        Err(CallError::AuthRejected(reason)) => {
            report.rejected = Some(reason);
            return report;
        }
        Err(_) => report.failures += 1,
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
                })
                .collect();
            report.summaries.push((repository.remote_url.clone(), adrs));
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
}

/// The Local DB, driven from the background thread through its own small runtime.
pub struct LocalDbStore {
    db: LocalDb,
    runtime: tokio::runtime::Runtime,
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
        Ok(Self { db, runtime })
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
    fn apply(&self, identifier: &str, records: &[HubAdrRecord]) -> Result<usize, String> {
        self.runtime
            .block_on(self.db.apply_hub_adrs(identifier, records))
            .map_err(|e| e.to_string())
    }
    fn pending_ids(&self, identifier: &str) -> Result<Vec<String>, String> {
        self.runtime
            .block_on(self.db.pending_adr_ids(identifier))
            .map_err(|e| e.to_string())
    }
    fn accept(&self, identifier: &str, adr_id: &str) -> Result<(), String> {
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
    backend: Result<adrhub_mcp::Backend, String>,
    store: std::sync::OnceLock<Result<Arc<LocalDbStore>, String>>,
}

impl RealSyncer {
    pub fn new(base_url: Option<String>, provider: Arc<dyn TokenProvider>) -> Self {
        Self {
            hub: Arc::new(ApiHub { base_url, provider }),
            backend: adrhub_mcp::Config::from_env()
                .map(|config| config.backend)
                .map_err(|error| error.to_string()),
            store: std::sync::OnceLock::new(),
        }
    }
}

impl Syncer for RealSyncer {
    fn accept_rule_checks(&self, identifier: &str, adr_id: &str) -> Result<bool, String> {
        let store = self.store.get_or_init(|| {
            self.backend
                .clone()
                .and_then(|backend| LocalDbStore::open(&backend).map(Arc::new))
        });
        let store = store.as_ref().map_err(Clone::clone)?;
        store
            .runtime
            .block_on(store.db.accept_rule_checks(identifier, adr_id))
            .map_err(|e| e.to_string())
    }

    fn run(
        &self,
        repositories: &[SavedRepository],
        since: Option<&str>,
        held: &[String],
    ) -> CycleReport {
        let store = self.store.get_or_init(|| {
            self.backend
                .clone()
                .and_then(|backend| LocalDbStore::open(&backend).map(Arc::new))
        });
        match store {
            Ok(store) => run_cycle(
                self.hub.as_ref(),
                store.as_ref(),
                &SystemRepoGit,
                repositories,
                since,
                held,
            ),
            Err(_) => CycleReport {
                failures: 1,
                ..CycleReport::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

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
    }

    struct FakeStore {
        log: Log,
        unsent: Vec<&'static str>,
        pending: Vec<&'static str>,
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
        fn apply(&self, identifier: &str, records: &[HubAdrRecord]) -> Result<usize, String> {
            self.log
                .lock()
                .unwrap()
                .push(format!("apply:{identifier}:{}", records.len()));
            Ok(records.len())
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

    fn page(adrs: Vec<HubAdr>) -> Result<SyncPage, CallError> {
        Ok(SyncPage {
            adrs,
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
        let store = FakeStore {
            log: log.clone(),
            unsent,
            pending,
        };
        let report = run_cycle(&hub, &store, &git, &[repository()], since, &[]);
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
        let store = FakeStore {
            log: log.clone(),
            unsent: vec!["A"],
            pending: vec![],
        };
        let held = [repository().remote_url];
        run_cycle(&hub, &store, &online(vec![]), &[repository()], None, &held);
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
