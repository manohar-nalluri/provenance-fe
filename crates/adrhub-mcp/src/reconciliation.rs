//! Reconciliation before a Project's Initial Upload: the Mac app's Task decides, for each ADR
//! file still in the repo, whether to import it into the Local DB (as it is, Superseding
//! records there, or Superseded by one) or to leave it out. Imported records keep the status
//! their file records. Importing only creates records; the one exception to ADR 0004 is that a
//! record replacing an imported one gains it in `supersedes`, so the chain links both ways.
//! Each decision a Task makes is logged with the Agent's reason.

use std::path::{Path, PathBuf};

use futures_util::TryStreamExt;
use mongodb::bson::{DateTime, doc, oid::ObjectId};
use serde::{Deserialize, Serialize};

use crate::{
    config::Backend,
    conflict,
    db::{Db, DbError, FileError},
    import_conflict,
    project,
    rule_check::RuleCheck,
    store,
};

/// The collection holding every Task's reconciliation decisions.
pub const RECONCILIATION_LOG: &str = "reconciliation_log";

/// HTTP header naming the Mac app's Task (its Conversation id) a call is made for.
pub const TASK_HEADER: &str = "x-adrhub-task";

/// Sent by the Mac app on its own calls, for the tools only the app may use (resolving
/// conflicts, accepting records and Rule Checks).
pub const APP_HEADER: &str = "x-adrhub-app";

/// Sent beside [`TASK_HEADER`] by a Task that cannot ask Questions (one over ACP): only it is
/// offered `mark_conflict` (ADR 0015).
pub const IMPORT_CONFLICTS_HEADER: &str = "x-adrhub-import-conflicts";

/// The tool headless Tasks use as their permission prompt tool; it denies everything.
pub const PERMISSION_PROMPT_TOOL: &str = "permission_prompt";

/// What a Task decided for one ADR file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// Imported as a new record in `status`, Superseding the listed records (if any), or
    /// itself Superseded by a record already in ADR Hub.
    Imported {
        adr_id: String,
        status: String,
        supersedes: Vec<String>,
        superseded_by: Option<String>,
    },
    /// Left out of the Local DB; the file stays in the repo.
    NotImported,
    // ADR: Sam-ADR-014
    /// A Sync conflict resolved: `choice` is `theirs` or `superseded`; `new_adr_id` is the
    /// record created from the local content (Superseded only).
    ConflictResolved {
        choice: String,
        new_adr_id: Option<String>,
    },
    /// A Spec file imported as the Spec `spec_id`.
    SpecImported { spec_id: String },
    /// A glossary file whose terms were added to, or merged into, these Concepts.
    GlossaryImported { concepts: Vec<String> },
    /// Recorded as a Blocked Path (`file` is the path): not a decision about a file.
    Blocked,
    /// Left for the developer as an Import conflict: not a decision either.
    MarkedConflict { clashes_with: Option<String> },
}

impl Outcome {
    /// What was decided about a file, in a few words; `None` for entries that decide nothing.
    fn decision(&self) -> Option<String> {
        match self {
            Outcome::Imported { adr_id, .. } => Some(format!("imported as {adr_id}")),
            Outcome::NotImported => Some("left out".to_owned()),
            Outcome::SpecImported { spec_id } => Some(format!("imported as {spec_id}")),
            Outcome::GlossaryImported { .. } => Some("imported into the Concept Glossary".to_owned()),
            Outcome::ConflictResolved { .. } | Outcome::Blocked | Outcome::MarkedConflict { .. } => None,
        }
    }
}

/// One entry of a Task's change log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub task: String,
    pub project_id: ObjectId,
    /// The ADR file, relative to the repo root.
    pub file: String,
    #[serde(flatten)]
    pub outcome: Outcome,
    /// Why, in the Agent's words.
    pub reason: String,
    pub at: DateTime,
}

/// How a Blocked Path got on a Project's list (ADR 0012).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedPathSource {
    /// Recorded by the reconciliation Task from the repo's framework.
    Detected,
    /// Added after the content check denied a write there.
    Learned,
    /// Added by the developer in the Mac app.
    Manual,
}

/// A repo path the Enforcement Hooks keep the Agent away from. Repo-relative; like Affects, it
/// covers itself and everything under it, and a trailing `/` makes no difference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedPath {
    pub path: String,
    pub source: BlockedPathSource,
    /// Why it is blocked; empty for paths the developer added.
    pub reason: String,
    pub added_at: DateTime,
}

pub(crate) async fn record(db: &Db, entry: &LogEntry) -> Result<(), DbError> {
    match db {
        Db::Mongo(db) => {
            db.collection::<LogEntry>(RECONCILIATION_LOG)
                .insert_one(entry)
                .await?;
        }
        Db::File(f) => {
            f.write(|d| d.insert(RECONCILIATION_LOG, entry))?;
        }
    }
    Ok(())
}

/// A Task's change log, oldest first.
pub(crate) async fn entries(db: &Db, task: &str) -> Result<Vec<LogEntry>, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<LogEntry>(RECONCILIATION_LOG)
                .find(doc! { "task": task })
                .sort(doc! { "at": 1, "_id": 1 })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => {
            // Insert order breaks ties, as `_id` does in MongoDB.
            let mut log: Vec<LogEntry> =
                f.read(|d| d.find::<LogEntry>(RECONCILIATION_LOG, None, "task", task))?;
            log.sort_by_key(|e| e.at);
            log
        }
    })
}

/// Every change-log entry of a Project, from any Task, oldest first.
async fn project_log(db: &Db, project_id: ObjectId) -> Result<Vec<LogEntry>, DbError> {
    let mut log: Vec<LogEntry> = match db {
        Db::Mongo(db) => {
            db.collection::<LogEntry>(RECONCILIATION_LOG)
                .find(doc! { "project_id": project_id })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => f.read(|d| d.all::<LogEntry>(RECONCILIATION_LOG, Some(project_id)))?,
    };
    log.sort_by_key(|e| e.at);
    Ok(log)
}

/// Every file of a Project a Task has imported or left out, repo-relative.
async fn decided_files(db: &Db, project_id: ObjectId) -> Result<Vec<String>, DbError> {
    Ok(project_log(db, project_id)
        .await?
        .into_iter()
        .filter(|e| e.outcome.decision().is_some())
        .map(|e| e.file)
        .collect())
}

/// What already happened to `file`, in a few words: a file is decided once (ADR 0015).
/// `None` when it is still to be decided.
pub(crate) async fn already_decided(
    db: &Db,
    project_id: ObjectId,
    file: &str,
) -> Result<Option<String>, DbError> {
    if import_conflict::open(db, project_id).await?.iter().any(|c| c.file == file) {
        return Ok(Some("marked as an Import conflict, which the User will settle".to_owned()));
    }
    let log = project_log(db, project_id).await?;
    Ok(log.iter().filter(|e| e.file == file).find_map(|e| e.outcome.decision()))
}

/// The files of the checkout at `root` that `blocked` covers, repo-relative and sorted.
fn files_under(root: &Path, blocked: &[BlockedPath]) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name() == ".git" {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out);
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut files = Vec::new();
    // Like Affects: a path covers itself and everything under it; trailing slashes don't matter.
    for b in blocked {
        let rel = b.path.trim_end_matches('/');
        let full = root.join(rel);
        if full.is_dir() {
            walk(root, &full, &mut files);
        } else if full.is_file() {
            files.push(rel.to_owned());
        }
    }
    files.sort();
    files.dedup();
    files
}

/// A record already in the Local DB, as reconciliation needs to see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub adr_id: String,
    pub status: String,
    pub title: String,
    pub superseded_by: Option<String>,
}

/// How a Sync conflict is resolved.
// ADR: Sam-ADR-014
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Keep the hub's record.
    Theirs,
    /// Keep the hub's record and re-create the local content as a new record Superseding it.
    Superseded,
}

/// A Decision Record the hub has not accepted yet, with every field `PUT` sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsentAdr {
    pub adr_id: String,
    pub status: String,
    pub title: String,
    pub problem_statement: String,
    pub decisions_taken: String,
    pub alternate_decisions: String,
    pub consequences: String,
    pub affects: Vec<String>,
    pub concepts: Vec<String>,
    pub rules: Vec<String>,
    pub rule_checks: Vec<RuleCheck>,
    pub spec: Option<String>,
    pub supersedes: Vec<String>,
    pub superseded_by: Option<String>,
    /// Pass back to [`LocalDb::mark_pushed`]; a record edited since is not marked.
    pub updated_at_millis: i64,
}

/// A Spec the hub has not accepted yet, with every field `PUT` sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsentSpec {
    pub spec_id: String,
    pub title: String,
    pub content: String,
}

/// A Concept the hub has not accepted as it is now, with every field `PUT` sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsentConcept {
    /// The stored display name.
    pub concept: String,
    pub aliases: Vec<String>,
    /// Pass back to [`LocalDb::mark_concept_pushed`]; a Concept edited since is not marked.
    pub updated_at_millis: i64,
}

/// A Spec as the Main window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecBrief {
    pub spec_id: String,
    pub title: String,
    /// Markdown.
    pub content: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// A Concept of the Glossary as the Main window shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConceptBrief {
    pub concept: String,
    pub aliases: Vec<String>,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// A Decision Record's list-row fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdrBrief {
    pub adr_id: String,
    pub title: String,
    pub status: String,
    pub affects: Vec<String>,
    /// Rule Checks still waiting for the User's review (they only warn until accepted).
    pub pending_rule_checks: usize,
    pub problem_statement: String,
    pub decisions_taken: String,
    pub alternate_decisions: String,
    pub consequences: String,
    pub concepts: Vec<String>,
    pub rules: Vec<String>,
    /// Spec ID of the linked Spec; empty when there is none.
    pub spec: String,
    pub supersedes: Vec<String>,
    /// ADR ID of the record that replaced this one; empty when none has.
    pub superseded_by: String,
    pub created_by: String,
    pub updated_by: String,
    /// `YYYY-MM-DD HH:MM UTC`.
    pub created_at: String,
    /// `YYYY-MM-DD HH:MM UTC`.
    pub updated_at: String,
}

impl From<store::AdrDoc> for AdrBrief {
    fn from(d: store::AdrDoc) -> Self {
        AdrBrief {
            pending_rule_checks: d
                .rule_checks
                .iter()
                .filter(|c| c.status == crate::rule_check::CheckStatus::Pending)
                .count(),
            adr_id: d.adr_id,
            title: d.title,
            status: d.status.as_str().to_owned(),
            affects: d.affects,
            problem_statement: d.problem_statement,
            decisions_taken: d.decisions_taken,
            alternate_decisions: d.alternate_decisions,
            consequences: d.consequences,
            concepts: d.concepts,
            rules: d.rules,
            spec: d.spec.unwrap_or_default(),
            supersedes: d.supersedes,
            superseded_by: d.superseded_by.unwrap_or_default(),
            created_by: d.created_by,
            updated_by: d.updated_by,
            created_at: short_time(d.created_at),
            updated_at: short_time(d.updated_at),
        }
    }
}

/// An open Import conflict (ADR 0015) as the Mac app shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportConflict {
    pub id: String,
    /// The ADR file, relative to the repo root.
    pub file: String,
    /// Why the Agent could not decide, in its words.
    pub reason: String,
    pub title: String,
    /// The status the file records.
    pub status: String,
    pub problem_statement: String,
    pub decisions_taken: String,
    /// The ADR ID of the record it clashes with; `None` when it stands alone.
    pub clashes_with: Option<String>,
    /// That record as it is now, if it is still there.
    pub clash: Option<AdrBrief>,
}

/// `YYYY-MM-DD HH:MM UTC`, for showing a record's dates; empty if it cannot be written.
fn short_time(at: DateTime) -> String {
    at.try_to_rfc3339_string()
        .ok()
        .and_then(|s| s.get(..16).map(|minutes| format!("{} UTC", minutes.replace('T', " "))))
        .unwrap_or_default()
}

/// A Decision Record received from the hub (`GET /sync`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubAdrRecord {
    pub adr_id: String,
    pub status: String,
    pub title: String,
    pub problem_statement: String,
    pub decisions_taken: String,
    pub alternate_decisions: String,
    pub consequences: String,
    pub affects: Vec<String>,
    pub concepts: Vec<String>,
    pub rules: Vec<String>,
    /// `None` when the hub sent no Rule Checks at all (it predates them): the Local DB keeps
    /// the record's own.
    pub rule_checks: Option<Vec<RuleCheck>>,
    pub spec: Option<String>,
    pub supersedes: Vec<String>,
    pub superseded_by: Option<String>,
    pub created_by: String,
    pub updated_by: String,
    /// RFC 3339.
    pub created_at: String,
    /// RFC 3339.
    pub updated_at: String,
}

/// A Spec received from the hub (`GET /sync`).
// ADR: Sam-ADR-014
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubSpecRecord {
    pub spec_id: String,
    pub title: String,
    pub content: String,
    pub created_by: String,
    /// RFC 3339.
    pub created_at: String,
    /// RFC 3339.
    pub updated_at: String,
}

/// A Concept received from the hub (`GET /sync`).
// ADR: Sam-ADR-014
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubConceptRecord {
    pub concept: String,
    pub aliases: Vec<String>,
    pub created_by: String,
    pub updated_by: String,
    /// RFC 3339.
    pub created_at: String,
    /// RFC 3339.
    pub updated_at: String,
}

/// What applying hub Decision Records did.
// ADR: Sam-ADR-014
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// How many records were stored.
    pub changed: usize,
    /// Ids of the conflicts newly recorded; the local records they concern are untouched.
    pub conflicts: Vec<ObjectId>,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDbError {
    #[error("{0}")]
    Repo(String),
    #[error("Project `{0}` is not linked in ADR Hub yet")]
    NotLinked(String),
    #[error("`{0}` is not a status (pending, accepted, rejected or superseded)")]
    UnknownStatus(String),
    #[error("the hub's Concept `{0}` collides with a different local Concept's name or Alias")]
    ConceptClash(String),
    #[error("no import or skip yet for: {}", .0.join(", "))]
    Unaccounted(Vec<String>),
    #[error("the hub sent an invalid record `{0}`")]
    InvalidHubRecord(String),
    // ADR: Sam-ADR-014
    #[error("the conflict is already resolved")]
    ConflictNotOpen,
    // ADR: Sam-ADR-014
    #[error("no such conflict in this Project")]
    ConflictNotFound,
    #[error("the Local DB could not be reached: {0}")]
    Db(#[from] DbError),
}

impl From<FileError> for LocalDbError {
    fn from(e: FileError) -> Self {
        LocalDbError::Db(e.into())
    }
}

/// The Mac app's access to the Local DB: reconciliation reads records here (never writes
/// them), and the app links Projects and sets statuses.
#[derive(Clone, Debug)]
pub struct LocalDb {
    db: Db,
    git_global_config: Option<PathBuf>,
}

impl LocalDb {
    /// Opens the Local DB. The file is created, with every collection of the hub's schema, if it
    /// doesn't exist yet; a MongoDB server is contacted lazily, on the first call.
    /// The Local DB the ADR Hub server already has open.
    pub(crate) fn from_db(db: Db) -> Self {
        Self { db, git_global_config: None }
    }

    pub async fn open(backend: &Backend) -> Result<Self, DbError> {
        Ok(Self {
            db: Db::open(backend).await?,
            git_global_config: None,
        })
    }

    /// Read git settings from `path` instead of the User's global git config (for tests).
    pub fn with_git_global_config(mut self, path: impl Into<PathBuf>) -> Self {
        self.git_global_config = Some(path.into());
        self
    }

    /// Every record of the Project the repo at `repo_path` belongs to, any status.
    pub async fn records(&self, repo_path: &Path) -> Result<Vec<Record>, LocalDbError> {
        let repo = project::read_repo(repo_path, self.git_global_config.as_deref())
            .await
            .map_err(|e| LocalDbError::Repo(e.to_string()))?;
        let project = store::find_project(&self.db, &repo.identifier)
            .await?
            .ok_or_else(|| LocalDbError::NotLinked(repo.identifier.clone()))?;
        let docs = store::all_adrs(&self.db, project.id).await?;
        Ok(docs
            .into_iter()
            .map(|d| Record {
                adr_id: d.adr_id,
                status: d.status.as_str().to_owned(),
                title: d.title,
                superseded_by: d.superseded_by,
            })
            .collect())
    }

    /// Links the Project `identifier` (normalized git remote), unless it already is.
    pub async fn link_project(&self, identifier: &str) -> Result<(), LocalDbError> {
        Ok(store::link_project(&self.db, identifier).await?)
    }

    /// Sets the status of record `adr_id` of the linked Project `identifier`, as the app does
    /// once a decision is accepted or rejected. Returns whether the record exists.
    pub async fn set_status(
        &self,
        identifier: &str,
        adr_id: &str,
        status: &str,
    ) -> Result<bool, LocalDbError> {
        let status = store::Status::parse(status)
            .ok_or_else(|| LocalDbError::UnknownStatus(status.to_owned()))?;
        let project = store::find_project(&self.db, identifier)
            .await?
            .ok_or_else(|| LocalDbError::NotLinked(identifier.to_owned()))?;
        Ok(store::set_status(&self.db, project.id, adr_id, status).await?)
    }

    async fn project_of(&self, identifier: &str) -> Result<store::ProjectDoc, LocalDbError> {
        store::find_project(&self.db, identifier)
            .await?
            .ok_or_else(|| LocalDbError::NotLinked(identifier.to_owned()))
    }

    /// Records of the linked Project `identifier` the hub has not accepted as they are now.
    pub async fn unsent_adrs(&self, identifier: &str) -> Result<Vec<UnsentAdr>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::unsent_adrs(&self.db, project.id)
            .await?
            .into_iter()
            .map(|d| UnsentAdr {
                adr_id: d.adr_id,
                status: d.status.as_str().to_owned(),
                title: d.title,
                problem_statement: d.problem_statement,
                decisions_taken: d.decisions_taken,
                alternate_decisions: d.alternate_decisions,
                consequences: d.consequences,
                affects: d.affects,
                concepts: d.concepts,
                rules: d.rules,
                rule_checks: d.rule_checks,
                spec: d.spec,
                supersedes: d.supersedes,
                superseded_by: d.superseded_by,
                updated_at_millis: d.updated_at.timestamp_millis(),
            })
            .collect())
    }

    /// Marks `adr_id` as accepted by the hub, unless it changed since `updated_at_millis`.
    /// Returns whether it was marked.
    pub async fn mark_pushed(
        &self,
        identifier: &str,
        adr_id: &str,
        updated_at_millis: i64,
    ) -> Result<bool, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::mark_pushed(
            &self.db,
            project.id,
            adr_id,
            DateTime::from_millis(updated_at_millis),
        )
        .await?)
    }

    /// Specs of the linked Project `identifier` the hub has not accepted yet, oldest first.
    pub async fn unsent_specs(&self, identifier: &str) -> Result<Vec<UnsentSpec>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::unsent_specs(&self.db, project.id)
            .await?
            .into_iter()
            .map(|s| UnsentSpec {
                spec_id: s.spec_id,
                title: s.title,
                content: s.content,
            })
            .collect())
    }

    /// Marks `spec_id` as accepted by the hub. Returns whether it was marked.
    pub async fn mark_spec_pushed(
        &self,
        identifier: &str,
        spec_id: &str,
    ) -> Result<bool, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::mark_spec_pushed(&self.db, project.id, spec_id).await?)
    }

    /// Concepts of the linked Project `identifier` the hub has not accepted as they are now,
    /// oldest first.
    pub async fn unsent_concepts(
        &self,
        identifier: &str,
    ) -> Result<Vec<UnsentConcept>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::unsent_concepts(&self.db, project.id)
            .await?
            .into_iter()
            .map(|c| UnsentConcept {
                concept: c.concept,
                aliases: c.aliases,
                updated_at_millis: c.updated_at.timestamp_millis(),
            })
            .collect())
    }

    /// Marks the Concept `concept` as accepted by the hub, unless it changed since
    /// `updated_at_millis`. Returns whether it was marked.
    pub async fn mark_concept_pushed(
        &self,
        identifier: &str,
        concept: &str,
        updated_at_millis: i64,
    ) -> Result<bool, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::mark_concept_pushed(
            &self.db,
            project.id,
            concept,
            DateTime::from_millis(updated_at_millis),
        )
        .await?)
    }

    /// Stores records received from the hub for the linked Project `identifier`, marked as
    /// pushed. A record that conflicts with local ones is not stored: a conflict is recorded for
    /// each local record it conflicts with, and the local records stay as they are.
    ///
    /// Records are applied one at a time, without a transaction: an error leaves the earlier
    /// records applied and skips the rest, and a retry is safe because every write is
    /// idempotent. `conflicts` lists only the conflicts newly recorded by this call.
    // ADR: Sam-ADR-014
    pub async fn apply_hub_adrs(
        &self,
        identifier: &str,
        records: &[HubAdrRecord],
    ) -> Result<ApplyOutcome, LocalDbError> {
        let project = self.project_of(identifier).await?;
        let resolved = store::resolved_pairs(&self.db, project.id).await?;
        let mut outcome = ApplyOutcome {
            changed: 0,
            conflicts: Vec::new(),
        };
        for record in records {
            let invalid = || LocalDbError::InvalidHubRecord(record.adr_id.clone());
            let doc = store::AdrDoc {
                project_id: project.id,
                adr_id: record.adr_id.clone(),
                status: store::Status::parse(&record.status).ok_or_else(invalid)?,
                title: record.title.clone(),
                problem_statement: record.problem_statement.clone(),
                decisions_taken: record.decisions_taken.clone(),
                alternate_decisions: record.alternate_decisions.clone(),
                consequences: record.consequences.clone(),
                affects: record.affects.clone(),
                concepts: record.concepts.clone(),
                rules: record.rules.clone(),
                rule_checks: match &record.rule_checks {
                    Some(checks) => checks.clone(),
                    None => store::find_adr(&self.db, project.id, &record.adr_id)
                        .await?
                        .map(|stored| stored.rule_checks)
                        .unwrap_or_default(),
                },
                spec: record.spec.clone(),
                supersedes: record.supersedes.clone(),
                superseded_by: record.superseded_by.clone(),
                created_by: record.created_by.clone(),
                updated_by: record.updated_by.clone(),
                created_at: DateTime::parse_rfc3339_str(&record.created_at)
                    .map_err(|_| invalid())?,
                updated_at: DateTime::parse_rfc3339_str(&record.updated_at)
                    .map_err(|_| invalid())?,
                pushed_at: None,
            };
            // Re-read per record: an earlier hub record may have just been stored.
            let local = store::all_adrs(&self.db, project.id).await?;
            let mut found = conflict::detect_all(&doc, &local);
            found.retain(|(_, local_adr)| {
                !resolved.contains(&(
                    doc.adr_id.clone(),
                    local_adr.adr_id.clone(),
                    doc.updated_at.timestamp_millis(),
                    local_adr.updated_at.timestamp_millis(),
                ))
            });
            if found.is_empty() {
                if store::upsert_hub_adr(&self.db, project.id, &doc).await? {
                    outcome.changed += 1;
                }
                continue;
            }
            for (kind, local_adr) in found {
                let conflict = conflict::ConflictDoc {
                    id: ObjectId::new(),
                    project_id: project.id,
                    hub: doc.clone(),
                    local: local_adr,
                    kind,
                    state: conflict::ConflictState::Open,
                    agent_reason: None,
                    created_at: DateTime::now(),
                };
                if store::insert_conflict(&self.db, &conflict).await? {
                    outcome.conflicts.push(conflict.id);
                }
            }
        }
        Ok(outcome)
    }

    /// Stores Specs received from the hub for the linked Project `identifier`, marked as pushed;
    /// the hub's version wins. Returns how many Specs were stored.
    ///
    /// Applied one at a time, without a transaction: an error leaves the earlier Specs applied
    /// and skips the rest; a retry is safe because every write is idempotent.
    // ADR: Sam-ADR-014
    pub async fn apply_hub_specs(
        &self,
        identifier: &str,
        records: &[HubSpecRecord],
    ) -> Result<usize, LocalDbError> {
        let project = self.project_of(identifier).await?;
        for record in records {
            let invalid = || LocalDbError::InvalidHubRecord(record.spec_id.clone());
            let doc = store::SpecDoc {
                project_id: project.id,
                spec_id: record.spec_id.clone(),
                title: record.title.clone(),
                content: record.content.clone(),
                created_by: record.created_by.clone(),
                created_at: DateTime::parse_rfc3339_str(&record.created_at)
                    .map_err(|_| invalid())?,
                updated_at: DateTime::parse_rfc3339_str(&record.updated_at)
                    .map_err(|_| invalid())?,
                pushed_at: None,
                source_path: None,
            };
            store::upsert_hub_spec(&self.db, project.id, &doc).await?;
        }
        Ok(records.len())
    }

    /// Stores Concepts received from the hub for the linked Project `identifier`, marked as
    /// pushed; the hub's version wins. A name or Alias another local Concept already has is an
    /// error. Returns how many Concepts were stored.
    ///
    /// Applied one at a time, without a transaction: an error leaves the earlier Concepts
    /// applied and skips the rest; a retry is safe because every write is idempotent.
    // ADR: Sam-ADR-014
    pub async fn apply_hub_concepts(
        &self,
        identifier: &str,
        records: &[HubConceptRecord],
    ) -> Result<usize, LocalDbError> {
        let project = self.project_of(identifier).await?;
        for record in records {
            let invalid = || LocalDbError::InvalidHubRecord(record.concept.clone());
            let mut doc = store::ConceptDoc::new(
                project.id,
                &record.created_by,
                &record.concept,
                &record.aliases,
            );
            if doc.concept.is_empty() {
                return Err(invalid());
            }
            doc.updated_by = record.updated_by.clone();
            doc.created_at =
                DateTime::parse_rfc3339_str(&record.created_at).map_err(|_| invalid())?;
            doc.updated_at =
                DateTime::parse_rfc3339_str(&record.updated_at).map_err(|_| invalid())?;
            store::upsert_hub_concept(&self.db, project.id, &doc)
                .await
                .map_err(|e| match e {
                    store::ConceptError::Db(e) => LocalDbError::Db(e),
                    store::ConceptError::Taken { .. } => {
                        LocalDbError::ConceptClash(record.concept.clone())
                    }
                    _ => invalid(),
                })?;
        }
        Ok(records.len())
    }

    /// The linked Project `identifier`'s unresolved conflicts, oldest first.
    // ADR: Sam-ADR-014
    pub async fn open_conflicts(
        &self,
        identifier: &str,
    ) -> Result<Vec<conflict::ConflictDoc>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::open_conflicts(&self.db, project.id).await?)
    }

    /// Records why the Agent left an open conflict of the linked Project `identifier` unresolved.
    // ADR: Sam-ADR-014
    pub async fn note_conflict_reason(
        &self,
        identifier: &str,
        conflict_id: ObjectId,
        reason: &str,
    ) -> Result<(), LocalDbError> {
        let project = self.project_of(identifier).await?;
        store::find_conflict(&self.db, conflict_id)
            .await?
            .filter(|found| found.project_id == project.id)
            .ok_or(LocalDbError::ConflictNotFound)?;
        store::set_conflict_reason(&self.db, conflict_id, reason).await?;
        Ok(())
    }

    /// Resolves an open conflict of the linked Project `identifier`.
    ///
    /// Either way the hub's record is stored as received (marked pushed), replacing a local
    /// record with the same ID. With [`Choice::Superseded`] on a same-ID conflict a new unsent
    /// record is created from the local content, Superseding the hub's; on an overlap conflict
    /// the unsent local record is updated in place to Supersede the hub's. Either way the next
    /// push sends it. The conflict is marked resolved last, so a failure leaves it open
    /// and the resolution can be retried.
    // ADR: Sam-ADR-014
    pub async fn resolve_conflict(
        &self,
        identifier: &str,
        conflict_id: ObjectId,
        choice: Choice,
        reason: Option<&str>,
    ) -> Result<(), LocalDbError> {
        let project = self.project_of(identifier).await?;
        let conflict = store::find_conflict(&self.db, conflict_id)
            .await?
            .filter(|found| found.project_id == project.id)
            .ok_or(LocalDbError::ConflictNotFound)?;
        if conflict.state != conflict::ConflictState::Open {
            return Err(LocalDbError::ConflictNotOpen);
        }
        store::upsert_hub_adr(&self.db, project.id, &conflict.hub).await?;
        let (state, choice_name, new_adr_id) = match choice {
            Choice::Theirs => (conflict::ConflictState::ResolvedTheirs, "theirs", None),
            Choice::Superseded => {
                let new_adr_id = match &conflict.kind {
                    conflict::ConflictKind::SameIdDifferentContent => Some(
                        store::insert_superseding_copy(
                            &self.db,
                            project.id,
                            &conflict.local,
                            &conflict.hub.adr_id,
                        )
                        .await?
                        .adr_id,
                    ),
                    conflict::ConflictKind::OverlappingAffects { local_adr_id } => {
                        store::add_superseded_target(
                            &self.db,
                            project.id,
                            local_adr_id,
                            &conflict.hub.adr_id,
                        )
                        .await?;
                        None
                    }
                };
                (
                    conflict::ConflictState::ResolvedSuperseded,
                    "superseded",
                    new_adr_id,
                )
            }
        };
        record(
            &self.db,
            &LogEntry {
                task: format!("conflict:{conflict_id}"),
                project_id: project.id,
                file: conflict.hub.adr_id.clone(),
                outcome: Outcome::ConflictResolved {
                    choice: choice_name.to_owned(),
                    new_adr_id,
                },
                reason: reason.unwrap_or_default().to_owned(),
                at: DateTime::now(),
            },
        )
        .await?;
        store::set_conflict_state(&self.db, conflict_id, state).await?;
        Ok(())
    }

    /// First half of resolving an open conflict as Superseded through the ADR Hub server: puts
    /// the hub's version in the Local DB and returns the conflict, so the caller can create the
    /// Superseding record with the server's `create_adr`. Nothing is closed yet.
    pub async fn begin_superseding(
        &self,
        identifier: &str,
        conflict_id: ObjectId,
    ) -> Result<conflict::ConflictDoc, LocalDbError> {
        let project = self.project_of(identifier).await?;
        let conflict = store::find_conflict(&self.db, conflict_id)
            .await?
            .filter(|found| found.project_id == project.id)
            .ok_or(LocalDbError::ConflictNotFound)?;
        if conflict.state != conflict::ConflictState::Open {
            return Err(LocalDbError::ConflictNotOpen);
        }
        store::upsert_hub_adr(&self.db, project.id, &conflict.hub).await?;
        Ok(conflict)
    }

    /// Second half: closes the conflict as Superseded by `new_adr_id`, which the ADR Hub server
    /// has already created, and logs it.
    pub async fn finish_superseding(
        &self,
        identifier: &str,
        conflict_id: ObjectId,
        new_adr_id: &str,
        reason: Option<&str>,
    ) -> Result<(), LocalDbError> {
        let project = self.project_of(identifier).await?;
        let conflict = store::find_conflict(&self.db, conflict_id)
            .await?
            .filter(|found| found.project_id == project.id)
            .ok_or(LocalDbError::ConflictNotFound)?;
        record(
            &self.db,
            &LogEntry {
                task: format!("conflict:{conflict_id}"),
                project_id: project.id,
                file: conflict.hub.adr_id.clone(),
                outcome: Outcome::ConflictResolved {
                    choice: "superseded".to_owned(),
                    new_adr_id: Some(new_adr_id.to_owned()),
                },
                reason: reason.unwrap_or_default().to_owned(),
                at: DateTime::now(),
            },
        )
        .await?;
        store::set_conflict_state(&self.db, conflict_id, conflict::ConflictState::ResolvedSuperseded)
            .await?;
        Ok(())
    }

    /// Every record of the linked Project `identifier`, as the Main window lists them.
    pub async fn adr_briefs(&self, identifier: &str) -> Result<Vec<AdrBrief>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::all_adrs(&self.db, project.id)
            .await?
            .into_iter()
            .map(AdrBrief::from)
            .collect())
    }

    /// Every Spec of the linked Project `identifier`, newest first.
    pub async fn spec_briefs(&self, identifier: &str) -> Result<Vec<SpecBrief>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        let (specs, _) = store::list_specs(&self.db, project.id, None, usize::MAX).await?;
        Ok(specs
            .into_iter()
            .map(|s| SpecBrief {
                spec_id: s.spec_id,
                title: s.title,
                content: s.content,
                created_by: s.created_by,
                created_at: short_time(s.created_at),
                updated_at: short_time(s.updated_at),
            })
            .collect())
    }

    /// Every Concept of the linked Project `identifier`'s Glossary, by name.
    pub async fn concept_briefs(&self, identifier: &str) -> Result<Vec<ConceptBrief>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::concepts(&self.db, project.id)
            .await?
            .into_iter()
            .map(|c| ConceptBrief {
                concept: c.concept,
                aliases: c.aliases,
                created_by: c.created_by,
                updated_by: c.updated_by,
                created_at: short_time(c.created_at),
                updated_at: short_time(c.updated_at),
            })
            .collect())
    }

    /// Accepts the Pending Rule Checks of record `adr_id` of the linked Project `identifier`,
    /// as the User does after reviewing them. Returns whether there were any.
    pub async fn accept_rule_checks(
        &self,
        identifier: &str,
        adr_id: &str,
    ) -> Result<bool, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::accept_rule_checks(&self.db, project.id, adr_id).await?)
    }

    /// ADR IDs of the linked Project `identifier` that are still `pending`.
    pub async fn pending_adr_ids(&self, identifier: &str) -> Result<Vec<String>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::all_adrs(&self.db, project.id)
            .await?
            .into_iter()
            .filter(|d| d.status == store::Status::Pending)
            .map(|d| d.adr_id)
            .collect())
    }

    /// The Blocked Paths of the linked Project `identifier`.
    pub async fn blocked_paths(&self, identifier: &str) -> Result<Vec<BlockedPath>, LocalDbError> {
        Ok(self.project_of(identifier).await?.blocked_paths)
    }

    /// Sets the Blocked Paths of the linked Project `identifier`, as the developer edits them
    /// in the app. Paths already on the list keep how they were found; new ones are `manual`.
    pub async fn set_blocked_paths(
        &self,
        identifier: &str,
        paths: &[String],
    ) -> Result<(), LocalDbError> {
        let existing = self.project_of(identifier).await?.blocked_paths;
        let key = |p: &str| p.trim_end_matches('/').to_owned();
        let now = DateTime::now();
        let paths: Vec<BlockedPath> = paths
            .iter()
            .map(|path| {
                existing
                    .iter()
                    .find(|b| key(&b.path) == key(path))
                    .map(|b| BlockedPath { path: path.clone(), ..b.clone() })
                    .unwrap_or_else(|| BlockedPath {
                        path: path.clone(),
                        source: BlockedPathSource::Manual,
                        reason: String::new(),
                        added_at: now,
                    })
            })
            .collect();
        if store::set_blocked_paths(&self.db, identifier, &paths).await? {
            Ok(())
        } else {
            Err(LocalDbError::NotLinked(identifier.to_owned()))
        }
    }

    /// Marks the Project of the repo at `repo_path` Reconciled (ADR 0013), once every file under
    /// its Blocked Paths has been imported or left out, and no Import conflict is open. Otherwise refuses with
    /// [`LocalDbError::Unaccounted`], listing the files still without a decision.
    pub async fn mark_reconciled(&self, repo_path: &Path) -> Result<(), LocalDbError> {
        let repo = project::read_repo(repo_path, self.git_global_config.as_deref())
            .await
            .map_err(|e| LocalDbError::Repo(e.to_string()))?;
        let project = self.project_of(&repo.identifier).await?;
        let decided = decided_files(&self.db, project.id).await?;
        let open = import_conflict::open(&self.db, project.id).await?;
        let mut unaccounted: Vec<String> = files_under(&repo.root, &project.blocked_paths)
            .into_iter()
            .filter(|f| !decided.contains(f))
            .chain(open.into_iter().map(|c| c.file))
            .collect();
        unaccounted.sort();
        unaccounted.dedup();
        if !unaccounted.is_empty() {
            return Err(LocalDbError::Unaccounted(unaccounted));
        }
        Ok(store::set_reconciled(&self.db, &repo.identifier).await?)
    }

    /// The linked Project `identifier`'s open Import conflicts (ADR 0015), oldest first.
    pub async fn import_conflicts(&self, identifier: &str) -> Result<Vec<ImportConflict>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        let mut shown = Vec::new();
        for c in import_conflict::open(&self.db, project.id).await? {
            let clash = match &c.clashes_with {
                Some(id) => store::find_adr(&self.db, project.id, id).await?.map(AdrBrief::from),
                None => None,
            };
            shown.push(ImportConflict {
                id: c.id.to_hex(),
                file: c.file,
                reason: c.reason,
                title: c.record.title,
                status: c.status.as_str().to_owned(),
                problem_statement: c.record.problem_statement,
                decisions_taken: c.record.decisions_taken,
                clashes_with: c.clashes_with,
                clash,
            });
        }
        Ok(shown)
    }

    /// Whether the linked Project `identifier` is Reconciled, so the Enforcement Hooks apply.
    pub async fn is_reconciled(&self, identifier: &str) -> Result<bool, LocalDbError> {
        Ok(self.project_of(identifier).await?.reconciled_at.is_some())
    }

    /// The Project identifier (normalized `origin` remote) of the repo at `repo_path`.
    pub async fn identifier(&self, repo_path: &Path) -> Result<String, LocalDbError> {
        project::read_repo(repo_path, self.git_global_config.as_deref())
            .await
            .map(|repo| repo.identifier)
            .map_err(|e| LocalDbError::Repo(e.to_string()))
    }

    /// Every change-log entry of the linked Project `identifier`, from any Task, oldest first.
    pub async fn project_change_log(&self, identifier: &str) -> Result<Vec<LogEntry>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(project_log(&self.db, project.id).await?)
    }

    /// A Task's change log, oldest first.
    pub async fn change_log(&self, task: &str) -> Result<Vec<LogEntry>, LocalDbError> {
        Ok(entries(&self.db, task).await?)
    }
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    const IDENTIFIER: &str = "bitbucket.org/team/app";

    fn record(adr_id: &str, status: &str, title: &str) -> HubAdrRecord {
        HubAdrRecord {
            adr_id: adr_id.into(),
            status: status.into(),
            title: title.into(),
            problem_statement: "p".into(),
            decisions_taken: "d".into(),
            alternate_decisions: "a".into(),
            consequences: "c".into(),
            affects: vec!["src/".into()],
            concepts: vec![],
            rules: vec![],
            rule_checks: Some(vec![]),
            spec: None,
            supersedes: vec![],
            superseded_by: None,
            created_by: "sam@example.com".into(),
            updated_by: "sam@example.com".into(),
            created_at: "2026-12-17T10:00:00Z".into(),
            updated_at: "2026-12-17T10:00:00Z".into(),
        }
    }

    async fn linked_db() -> (tempfile::TempDir, LocalDb) {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDb::open(&Backend::File(dir.path().join("local.db")))
            .await
            .unwrap();
        db.link_project(IDENTIFIER).await.unwrap();
        (dir, db)
    }

    #[tokio::test]
    async fn applied_hub_records_should_be_stored_as_pushed_and_upserted_not_duplicated() {
        let (_dir, db) = linked_db().await;
        let first = [record("A_ADR_001_x", "pending", "one")];
        assert_eq!(
            db.apply_hub_adrs(IDENTIFIER, &first).await.unwrap().changed,
            1
        );
        assert!(db.unsent_adrs(IDENTIFIER).await.unwrap().is_empty());
        let changed = [record("A_ADR_001_x", "accepted", "renamed")];
        assert_eq!(
            db.apply_hub_adrs(IDENTIFIER, &changed)
                .await
                .unwrap()
                .changed,
            1
        );
        let ids = db.pending_adr_ids(IDENTIFIER).await.unwrap();
        assert!(ids.is_empty(), "status was updated by the second apply");
    }

    #[tokio::test]
    async fn a_status_change_should_make_the_record_unsent_until_marked_pushed() {
        let (_dir, db) = linked_db().await;
        db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "pending", "t")])
            .await
            .unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        let unsent = db.unsent_adrs(IDENTIFIER).await.unwrap();
        assert_eq!(unsent.len(), 1);
        assert_eq!(unsent[0].status, "accepted");
        let stale = unsent[0].updated_at_millis - 1;
        assert!(
            !db.mark_pushed(IDENTIFIER, "A_ADR_001_x", stale)
                .await
                .unwrap()
        );
        assert_eq!(db.unsent_adrs(IDENTIFIER).await.unwrap().len(), 1);
        assert!(
            db.mark_pushed(IDENTIFIER, "A_ADR_001_x", unsent[0].updated_at_millis)
                .await
                .unwrap()
        );
        assert!(db.unsent_adrs(IDENTIFIER).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn apply_hub_adrs_records_conflict_instead_of_skipping_unsent() {
        let (_dir, db) = linked_db().await;
        db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "pending", "t")])
            .await
            .unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        let outcome = db
            .apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "rejected", "hub")])
            .await
            .unwrap();
        assert_eq!(outcome.changed, 0);
        assert_eq!(outcome.conflicts.len(), 1);
        assert_eq!(
            db.unsent_adrs(IDENTIFIER).await.unwrap()[0].status,
            "accepted"
        );
        let open = db.open_conflicts(IDENTIFIER).await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, outcome.conflicts[0]);
        assert_eq!(open[0].hub.title, "hub");
        let again = db
            .apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "rejected", "hub")])
            .await
            .unwrap();
        assert!(
            again.conflicts.is_empty(),
            "an open pair is not recorded twice"
        );
        assert_eq!(db.open_conflicts(IDENTIFIER).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_noted_reason_is_kept_on_a_conflict_that_stays_open() {
        let (_dir, db) = linked_db().await;
        db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "pending", "t")])
            .await
            .unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        let outcome = db
            .apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "rejected", "hub")])
            .await
            .unwrap();
        let conflict_id = outcome.conflicts[0];
        db.note_conflict_reason(IDENTIFIER, conflict_id, "decisions differ")
            .await
            .unwrap();
        let open = db.open_conflicts(IDENTIFIER).await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].agent_reason.as_deref(), Some("decisions differ"));
        let missing = db
            .note_conflict_reason(IDENTIFIER, ObjectId::new(), "x")
            .await;
        assert!(matches!(missing, Err(LocalDbError::ConflictNotFound)));
    }

    #[tokio::test]
    async fn apply_hub_adrs_marks_an_identical_unsent_record_pushed() {
        let (_dir, db) = linked_db().await;
        db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "pending", "t")])
            .await
            .unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        let outcome = db
            .apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "accepted", "t")])
            .await
            .unwrap();
        assert_eq!(outcome.changed, 1);
        assert!(outcome.conflicts.is_empty());
        assert!(db.unsent_adrs(IDENTIFIER).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn apply_hub_adrs_still_applies_non_conflicting() {
        let (_dir, db) = linked_db().await;
        db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "pending", "t")])
            .await
            .unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        let mut other = record("A_ADR_002_y", "pending", "other");
        other.affects = vec!["docs/".into()];
        let outcome = db
            .apply_hub_adrs(
                IDENTIFIER,
                &[record("A_ADR_001_x", "rejected", "hub"), other],
            )
            .await
            .unwrap();
        assert_eq!(outcome.changed, 1);
        assert_eq!(outcome.conflicts.len(), 1);
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn apply_hub_adrs_records_one_conflict_per_overlapping_local_record() {
        let (_dir, db) = linked_db().await;
        let mut first = record("A_ADR_002_y", "accepted", "y");
        first.affects = vec!["src/".into()];
        first.rules = vec!["rule y".into()];
        let mut second = record("A_ADR_003_z", "accepted", "z");
        second.affects = vec!["lib/".into()];
        second.rules = vec!["rule z".into()];
        db.apply_hub_adrs(IDENTIFIER, &[first, second])
            .await
            .unwrap();
        for local_id in ["A_ADR_002_y", "A_ADR_003_z"] {
            db.set_status(IDENTIFIER, local_id, "accepted")
                .await
                .unwrap();
        }
        let mut hub = record("A_ADR_001_x", "accepted", "x");
        hub.affects = vec!["src/".into(), "lib/".into()];
        hub.rules = vec!["rule x".into()];
        let outcome = db.apply_hub_adrs(IDENTIFIER, &[hub]).await.unwrap();
        assert_eq!(outcome.changed, 0);
        assert_eq!(outcome.conflicts.len(), 2);
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
    }

    async fn same_id_conflict(db: &LocalDb) -> ObjectId {
        db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "pending", "t")])
            .await
            .unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "rejected", "hub")])
            .await
            .unwrap()
            .conflicts[0]
    }

    fn overlapping_hub() -> HubAdrRecord {
        let mut hub = record("A_ADR_002_y", "accepted", "hub two");
        hub.rules = vec!["hub rule".into()];
        hub
    }

    async fn overlap_conflict(db: &LocalDb) -> ObjectId {
        let mut local = record("A_ADR_001_x", "accepted", "local one");
        local.rules = vec!["local rule".into()];
        db.apply_hub_adrs(IDENTIFIER, &[local]).await.unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        db.apply_hub_adrs(IDENTIFIER, &[overlapping_hub()])
            .await
            .unwrap()
            .conflicts[0]
    }

    async fn stored(db: &LocalDb, adr_id: &str) -> Option<store::AdrDoc> {
        let project = db.project_of(IDENTIFIER).await.unwrap();
        store::find_adr(&db.db, project.id, adr_id).await.unwrap()
    }

    #[tokio::test]
    async fn theirs_replaces_same_id_local_with_hub() {
        let (_dir, db) = linked_db().await;
        let id = same_id_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Theirs, Some("hub is right"))
            .await
            .unwrap();
        let adr = stored(&db, "A_ADR_001_x").await.unwrap();
        assert_eq!(adr.title, "hub");
        assert_eq!(adr.status, store::Status::Rejected);
        assert!(adr.pushed_at.is_some());
        assert!(db.unsent_adrs(IDENTIFIER).await.unwrap().is_empty());
        assert!(db.open_conflicts(IDENTIFIER).await.unwrap().is_empty());
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn theirs_keeps_local_when_ids_differ() {
        let (_dir, db) = linked_db().await;
        let id = overlap_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Theirs, None)
            .await
            .unwrap();
        let local = stored(&db, "A_ADR_001_x").await.unwrap();
        assert_eq!(local.title, "local one");
        let hub = stored(&db, "A_ADR_002_y").await.unwrap();
        assert!(hub.pushed_at.is_some());
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn superseded_creates_new_adr_superseding_hub_one() {
        let (_dir, db) = linked_db().await;
        let id = same_id_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Superseded, Some("mine wins"))
            .await
            .unwrap();
        let hub = stored(&db, "A_ADR_001_x").await.unwrap();
        assert_eq!(hub.title, "hub");
        assert!(hub.pushed_at.is_some());
        let unsent = db.unsent_adrs(IDENTIFIER).await.unwrap();
        assert_eq!(unsent.len(), 1);
        assert_ne!(unsent[0].adr_id, "A_ADR_001_x");
        assert!(unsent[0].adr_id.contains("_ADR_"));
        assert!(unsent[0].adr_id.ends_with("_x"));
        assert_eq!(unsent[0].supersedes, vec!["A_ADR_001_x"]);
        assert_eq!(unsent[0].status, "accepted");
        assert_eq!(unsent[0].title, "t");
        assert_eq!(unsent[0].superseded_by, None);
    }

    #[tokio::test]
    async fn superseded_on_overlap_updates_the_unsent_local_in_place() {
        let (_dir, db) = linked_db().await;
        let id = overlap_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Superseded, None)
            .await
            .unwrap();
        assert!(
            stored(&db, "A_ADR_002_y")
                .await
                .unwrap()
                .pushed_at
                .is_some()
        );
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
        let unsent = db.unsent_adrs(IDENTIFIER).await.unwrap();
        assert_eq!(unsent.len(), 1);
        assert_eq!(unsent[0].adr_id, "A_ADR_001_x");
        assert_eq!(unsent[0].title, "local one");
        assert_eq!(unsent[0].rules, vec!["local rule"]);
        assert_eq!(unsent[0].supersedes, vec!["A_ADR_002_y"]);
        assert!(matches!(
            db.resolve_conflict(IDENTIFIER, id, Choice::Superseded, None)
                .await,
            Err(LocalDbError::ConflictNotOpen)
        ));
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn overlap_with_a_pushed_local_is_not_a_conflict() {
        let (_dir, db) = linked_db().await;
        let mut local = record("A_ADR_001_x", "accepted", "local one");
        local.rules = vec!["local rule".into()];
        db.apply_hub_adrs(IDENTIFIER, &[local]).await.unwrap();
        let outcome = db
            .apply_hub_adrs(IDENTIFIER, &[overlapping_hub()])
            .await
            .unwrap();
        assert!(outcome.conflicts.is_empty());
        assert_eq!(outcome.changed, 1);
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn edited_local_after_resolution_is_not_overwritten_by_the_same_hub_record() {
        let (_dir, db) = linked_db().await;
        let id = same_id_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Theirs, None)
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        let again = db
            .apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "rejected", "hub")])
            .await
            .unwrap();
        assert_eq!(again.conflicts.len(), 1);
        assert_eq!(again.changed, 0);
        assert_eq!(
            stored(&db, "A_ADR_001_x").await.unwrap().status,
            store::Status::Accepted
        );
    }

    #[tokio::test]
    async fn resolve_twice_returns_conflict_not_open() {
        let (_dir, db) = linked_db().await;
        let id = same_id_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Theirs, None)
            .await
            .unwrap();
        assert!(matches!(
            db.resolve_conflict(IDENTIFIER, id, Choice::Superseded, None)
                .await,
            Err(LocalDbError::ConflictNotOpen)
        ));
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn resolve_unknown_conflict_is_not_found() {
        let (_dir, db) = linked_db().await;
        assert!(matches!(
            db.resolve_conflict(IDENTIFIER, ObjectId::new(), Choice::Theirs, None)
                .await,
            Err(LocalDbError::ConflictNotFound)
        ));
        assert!(matches!(
            db.resolve_conflict(
                "github.com/other/repo",
                ObjectId::new(),
                Choice::Theirs,
                None
            )
            .await,
            Err(LocalDbError::NotLinked(_))
        ));
    }

    #[tokio::test]
    async fn resolving_a_conflict_of_another_project_is_not_found() {
        let (_dir, db) = linked_db().await;
        let id = same_id_conflict(&db).await;
        db.link_project("github.com/other/repo").await.unwrap();
        assert!(matches!(
            db.resolve_conflict("github.com/other/repo", id, Choice::Theirs, None)
                .await,
            Err(LocalDbError::ConflictNotFound)
        ));
        assert_eq!(db.open_conflicts(IDENTIFIER).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn resolution_is_logged_with_reason() {
        let (_dir, db) = linked_db().await;
        let id = same_id_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Superseded, Some("mine wins"))
            .await
            .unwrap();
        let log = db.change_log(&format!("conflict:{id}")).await.unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].reason, "mine wins");
        assert_eq!(log[0].file, "A_ADR_001_x");
        assert!(matches!(
            &log[0].outcome,
            Outcome::ConflictResolved { choice, new_adr_id: Some(_), .. } if choice == "superseded"
        ));
    }

    #[tokio::test]
    async fn resolved_pair_is_not_detected_again() {
        let (_dir, db) = linked_db().await;
        let id = overlap_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Theirs, None)
            .await
            .unwrap();
        let again = db
            .apply_hub_adrs(IDENTIFIER, &[overlapping_hub()])
            .await
            .unwrap();
        assert!(again.conflicts.is_empty());
        assert_eq!(again.changed, 1);
        assert!(db.open_conflicts(IDENTIFIER).await.unwrap().is_empty());
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn resolved_superseded_pair_is_not_detected_again_and_nothing_is_duplicated() {
        let (_dir, db) = linked_db().await;
        let id = overlap_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Superseded, None)
            .await
            .unwrap();
        let again = db
            .apply_hub_adrs(IDENTIFIER, &[overlapping_hub()])
            .await
            .unwrap();
        assert!(again.conflicts.is_empty());
        assert!(db.open_conflicts(IDENTIFIER).await.unwrap().is_empty());
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn changed_hub_record_after_resolution_is_detected_again() {
        let (_dir, db) = linked_db().await;
        let id = overlap_conflict(&db).await;
        db.resolve_conflict(IDENTIFIER, id, Choice::Theirs, None)
            .await
            .unwrap();
        let mut newer = overlapping_hub();
        newer.title = "hub two edited".into();
        newer.updated_at = "2026-12-18T10:00:00Z".into();
        let again = db.apply_hub_adrs(IDENTIFIER, &[newer]).await.unwrap();
        assert_eq!(again.conflicts.len(), 1);
        assert_eq!(db.open_conflicts(IDENTIFIER).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn superseded_copy_is_created_once_when_resolution_is_retried() {
        let (_dir, db) = linked_db().await;
        let id = same_id_conflict(&db).await;
        let project = db.project_of(IDENTIFIER).await.unwrap();
        let conflict = store::find_conflict(&db.db, id).await.unwrap().unwrap();
        let first = store::insert_superseding_copy(
            &db.db,
            project.id,
            &conflict.local,
            &conflict.hub.adr_id,
        )
        .await
        .unwrap();
        db.resolve_conflict(IDENTIFIER, id, Choice::Superseded, None)
            .await
            .unwrap();
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap().len(), 2);
        let log = db.change_log(&format!("conflict:{id}")).await.unwrap();
        assert!(matches!(
            &log[0].outcome,
            Outcome::ConflictResolved { new_adr_id: Some(found), .. } if *found == first.adr_id
        ));
    }

    #[tokio::test]
    async fn superseded_copy_keeps_local_supersedes_without_duplicates() {
        let (_dir, db) = linked_db().await;
        let mut local = record("A_ADR_001_x", "accepted", "local one");
        local.rules = vec!["local rule".into()];
        local.supersedes = vec!["A_ADR_000_w".into(), "A_ADR_002_y".into()];
        db.apply_hub_adrs(IDENTIFIER, &[local]).await.unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted").await.unwrap();
        let mut hub = overlapping_hub();
        hub.supersedes = vec![];
        let outcome = db.apply_hub_adrs(IDENTIFIER, &[hub]).await.unwrap();
        // A local that already supersedes the hub record is not a conflict; use another record.
        assert!(outcome.conflicts.is_empty());
        let project = db.project_of(IDENTIFIER).await.unwrap();
        let local = store::find_adr(&db.db, project.id, "A_ADR_001_x")
            .await
            .unwrap()
            .unwrap();
        let copy = store::insert_superseding_copy(&db.db, project.id, &local, "A_ADR_002_y")
            .await
            .unwrap();
        assert_eq!(copy.supersedes, vec!["A_ADR_000_w", "A_ADR_002_y"]);
        let other = store::insert_superseding_copy(&db.db, project.id, &local, "A_ADR_009_z")
            .await
            .unwrap();
        assert_eq!(
            other.supersedes,
            vec!["A_ADR_000_w", "A_ADR_002_y", "A_ADR_009_z"]
        );
    }

    #[tokio::test]
    async fn rule_checks_from_the_hub_should_be_stored_and_sent_back() {
        use crate::rule_check::{CheckStatus, RuleCheck};
        let (_dir, db) = linked_db().await;
        let check = RuleCheck {
            rule: 1,
            language: "rust".into(),
            pattern: "$A as f64".into(),
            message: "m".into(),
            status: CheckStatus::Pending,
        };
        let mut hub = record("A_ADR_001_x", "pending", "t");
        hub.rules = vec!["Money is integer cents.".into()];
        hub.rule_checks = Some(vec![check.clone()]);
        db.apply_hub_adrs(IDENTIFIER, &[hub]).await.unwrap();

        // Accepting the record locally makes it unsent, carrying its (now Accepted) checks.
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted").await.unwrap();
        let unsent = db.unsent_adrs(IDENTIFIER).await.unwrap();
        assert_eq!(
            unsent[0].rule_checks,
            vec![RuleCheck { status: CheckStatus::Accepted, ..check }]
        );
    }

    #[tokio::test]
    async fn a_hub_that_sends_no_rule_checks_leaves_the_local_ones_alone() {
        use crate::rule_check::{CheckStatus, RuleCheck};
        let (_dir, db) = linked_db().await;
        let check = RuleCheck {
            rule: 1,
            language: "rust".into(),
            pattern: "$A as f64".into(),
            message: "m".into(),
            status: CheckStatus::Pending,
        };
        let mut hub = record("A_ADR_001_x", "pending", "t");
        hub.rules = vec!["Money is integer cents.".into()];
        hub.rule_checks = Some(vec![check.clone()]);
        db.apply_hub_adrs(IDENTIFIER, &[hub.clone()]).await.unwrap();

        // An older hub: the same record, with a new title and no `rule_checks` field.
        hub.title = "renamed".into();
        hub.rule_checks = None;
        db.apply_hub_adrs(IDENTIFIER, &[hub]).await.unwrap();

        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        let unsent = db.unsent_adrs(IDENTIFIER).await.unwrap();
        assert_eq!(unsent[0].title, "renamed");
        assert_eq!(unsent[0].rule_checks.len(), 1);
    }

    #[tokio::test]
    async fn accepting_rule_checks_should_accept_them_and_queue_the_record_for_the_hub() {
        use crate::rule_check::{CheckStatus, RuleCheck};
        let (_dir, db) = linked_db().await;
        let check = RuleCheck {
            rule: 1,
            language: "rust".into(),
            pattern: "$A as f64".into(),
            message: "m".into(),
            status: CheckStatus::Pending,
        };
        // An Accepted record that gained a Pending check in place.
        let mut hub = record("A_ADR_001_x", "accepted", "t");
        hub.rules = vec!["Money is integer cents.".into()];
        hub.rule_checks = Some(vec![check.clone()]);
        db.apply_hub_adrs(IDENTIFIER, &[hub]).await.unwrap();
        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap()[0].pending_rule_checks, 1);

        assert!(db.accept_rule_checks(IDENTIFIER, "A_ADR_001_x").await.unwrap());

        assert_eq!(db.adr_briefs(IDENTIFIER).await.unwrap()[0].pending_rule_checks, 0);
        let unsent = db.unsent_adrs(IDENTIFIER).await.unwrap();
        assert_eq!(unsent[0].status, "accepted");
        assert_eq!(
            unsent[0].rule_checks,
            vec![RuleCheck { status: CheckStatus::Accepted, ..check }]
        );
        // Nothing to accept: says so.
        assert!(!db.accept_rule_checks(IDENTIFIER, "A_ADR_404_x").await.unwrap());
    }

    #[tokio::test]
    async fn pending_ids_should_list_only_pending_records() {
        let (_dir, db) = linked_db().await;
        db.apply_hub_adrs(
            IDENTIFIER,
            &[
                record("A_ADR_001_x", "pending", "t"),
                record("A_ADR_002_y", "accepted", "t"),
            ],
        )
        .await
        .unwrap();
        assert_eq!(
            db.pending_adr_ids(IDENTIFIER).await.unwrap(),
            vec!["A_ADR_001_x"]
        );
    }

    #[tokio::test]
    async fn an_unlinked_project_and_an_invalid_record_should_be_errors() {
        let (_dir, db) = linked_db().await;
        assert!(matches!(
            db.unsent_adrs("github.com/other/repo").await,
            Err(LocalDbError::NotLinked(_))
        ));
        assert!(matches!(
            db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "bogus", "t")])
                .await,
            Err(LocalDbError::InvalidHubRecord(_))
        ));
        let mut bad_date = record("A_ADR_002_y", "pending", "t");
        bad_date.updated_at = "not a date".into();
        assert!(matches!(
            db.apply_hub_adrs(IDENTIFIER, &[bad_date]).await,
            Err(LocalDbError::InvalidHubRecord(_))
        ));
        assert!(matches!(
            db.apply_hub_adrs("github.com/other/repo", &[]).await,
            Err(LocalDbError::NotLinked(_))
        ));
    }

    fn spec(spec_id: &str, title: &str) -> HubSpecRecord {
        HubSpecRecord {
            spec_id: spec_id.into(),
            title: title.into(),
            content: "body".into(),
            created_by: "sam@example.com".into(),
            created_at: "2026-12-17T10:00:00Z".into(),
            updated_at: "2026-12-17T10:00:00Z".into(),
        }
    }

    fn concept(name: &str, aliases: &[&str]) -> HubConceptRecord {
        HubConceptRecord {
            concept: name.into(),
            aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
            created_by: "sam@example.com".into(),
            updated_by: "sam@example.com".into(),
            created_at: "2026-12-17T10:00:00Z".into(),
            updated_at: "2026-12-17T10:00:00Z".into(),
        }
    }

    #[tokio::test]
    async fn apply_hub_specs_overwrites_local() {
        let (_dir, db) = linked_db().await;
        assert_eq!(
            db.apply_hub_specs(IDENTIFIER, &[spec("A_SPEC_001_x", "one")])
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            db.apply_hub_specs(IDENTIFIER, &[spec("A_SPEC_001_x", "two")])
                .await
                .unwrap(),
            1
        );
        let project = db.project_of(IDENTIFIER).await.unwrap();
        let stored = store::find_spec(&db.db, project.id, "A_SPEC_001_x")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.title, "two");
        assert!(stored.pushed_at.is_some());
        let all: Vec<store::SpecDoc> = match &db.db {
            Db::File(f) => f.read(|d| d.all(store::SPECS, Some(project.id))).unwrap(),
            Db::Mongo(_) => unreachable!(),
        };
        assert_eq!(all.len(), 1);
    }

    #[tokio::test]
    async fn apply_hub_specs_rejects_bad_date() {
        let (_dir, db) = linked_db().await;
        let mut bad = spec("A_SPEC_001_x", "one");
        bad.created_at = "yesterday".into();
        assert!(matches!(
            db.apply_hub_specs(IDENTIFIER, &[bad]).await,
            Err(LocalDbError::InvalidHubRecord(_))
        ));
        assert!(matches!(
            db.apply_hub_specs("github.com/other/repo", &[]).await,
            Err(LocalDbError::NotLinked(_))
        ));
    }

    #[tokio::test]
    async fn apply_hub_concepts_overwrites_and_keeps_key_uniqueness() {
        let (_dir, db) = linked_db().await;
        assert_eq!(
            db.apply_hub_concepts(IDENTIFIER, &[concept("Timesheet", &["time log"])])
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            db.apply_hub_concepts(IDENTIFIER, &[concept("timesheet", &["hours"])])
                .await
                .unwrap(),
            1
        );
        let project = db.project_of(IDENTIFIER).await.unwrap();
        let stored = store::concepts(&db.db, project.id).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].aliases, vec!["hours"]);
        assert!(stored[0].pushed_at.is_some());

        let clash = db
            .apply_hub_concepts(IDENTIFIER, &[concept("Payroll", &["Hours"])])
            .await;
        assert!(matches!(clash, Err(LocalDbError::ConceptClash(_))));
        assert_eq!(store::concepts(&db.db, project.id).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn new_specs_are_unsent_until_marked_and_hub_specs_never_are() {
        let (_dir, db) = linked_db().await;
        let project = db.project_of(IDENTIFIER).await.unwrap();
        let new = store::NewSpec {
            functional_name: "tax-rounding".into(),
            title: "Tax rounding".into(),
            content: "# Tax".into(),
            source_path: None,
        };
        let created = store::create_spec(&db.db, project.id, "sam@example.com", &new)
            .await
            .unwrap();
        db.apply_hub_specs(IDENTIFIER, &[spec("A_SPEC_001_x", "hub")])
            .await
            .unwrap();

        let unsent = db.unsent_specs(IDENTIFIER).await.unwrap();
        assert_eq!(
            unsent,
            vec![UnsentSpec {
                spec_id: created.spec_id.clone(),
                title: "Tax rounding".into(),
                content: "# Tax".into(),
            }]
        );
        assert!(
            db.mark_spec_pushed(IDENTIFIER, &created.spec_id)
                .await
                .unwrap()
        );
        assert!(db.unsent_specs(IDENTIFIER).await.unwrap().is_empty());
        assert!(!db.mark_spec_pushed(IDENTIFIER, "missing").await.unwrap());
    }

    #[tokio::test]
    async fn concepts_are_marked_only_if_unchanged_since_sent() {
        let (_dir, db) = linked_db().await;
        let project = db.project_of(IDENTIFIER).await.unwrap();
        store::create_concept(
            &db.db,
            project.id,
            "sam@example.com",
            "Ledger",
            &["Books".to_owned()],
        )
        .await
        .unwrap();

        let unsent = db.unsent_concepts(IDENTIFIER).await.unwrap();
        assert_eq!(unsent.len(), 1);
        assert_eq!(unsent[0].concept, "Ledger");
        assert_eq!(unsent[0].aliases, vec!["Books"]);
        let sent = unsent[0].updated_at_millis;

        assert!(
            !db.mark_concept_pushed(IDENTIFIER, "Ledger", sent - 1)
                .await
                .unwrap(),
            "a stale version must not be marked"
        );
        assert!(
            db.mark_concept_pushed(IDENTIFIER, "Ledger", sent)
                .await
                .unwrap()
        );
        assert!(db.unsent_concepts(IDENTIFIER).await.unwrap().is_empty());

        store::add_aliases(
            &db.db,
            project.id,
            "Ledger",
            &["Journal".to_owned()],
            "sam@example.com",
        )
        .await
        .unwrap();
        let again = db.unsent_concepts(IDENTIFIER).await.unwrap();
        assert_eq!(again.len(), 1, "a new Alias makes the Concept unsent again");
        assert_eq!(again[0].aliases, vec!["Books", "Journal"]);
    }

    #[tokio::test]
    async fn apply_hub_concepts_rejects_bad_date_and_empty_name() {
        let (_dir, db) = linked_db().await;
        let mut bad = concept("Timesheet", &[]);
        bad.updated_at = "nope".into();
        assert!(matches!(
            db.apply_hub_concepts(IDENTIFIER, &[bad]).await,
            Err(LocalDbError::InvalidHubRecord(_))
        ));
        assert!(matches!(
            db.apply_hub_concepts(IDENTIFIER, &[concept("  ", &[])])
                .await,
            Err(LocalDbError::InvalidHubRecord(_))
        ));
    }
}
