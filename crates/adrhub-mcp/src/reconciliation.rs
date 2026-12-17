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
    db::{Db, DbError, FileError},
    project,
    rule_check::RuleCheck,
    store,
};

/// The collection holding every Task's reconciliation decisions.
pub const RECONCILIATION_LOG: &str = "reconciliation_log";

/// HTTP header naming the Mac app's Task (its Conversation id) a call is made for.
pub const TASK_HEADER: &str = "x-adrhub-task";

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
    /// A Spec file imported as the Spec `spec_id`.
    SpecImported { spec_id: String },
    /// A glossary file whose terms were added to, or merged into, these Concepts.
    GlossaryImported { concepts: Vec<String> },
    /// Recorded as a Blocked Path (`file` is the path): not a decision about a file.
    Blocked,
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
        .filter(|e| e.outcome != Outcome::Blocked)
        .map(|e| e.file)
        .collect())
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

/// A Decision Record's list-row fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdrBrief {
    pub adr_id: String,
    pub title: String,
    pub status: String,
    pub affects: Vec<String>,
    /// Rule Checks still waiting for the User's review (they only warn until accepted).
    pub pending_rule_checks: usize,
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

#[derive(Debug, thiserror::Error)]
pub enum LocalDbError {
    #[error("{0}")]
    Repo(String),
    #[error("Project `{0}` is not linked in ADR Hub yet")]
    NotLinked(String),
    #[error("`{0}` is not a status (pending, accepted, rejected or superseded)")]
    UnknownStatus(String),
    #[error("no import or skip yet for: {}", .0.join(", "))]
    Unaccounted(Vec<String>),
    #[error("the hub sent an invalid record `{0}`")]
    InvalidHubRecord(String),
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

    /// Stores records received from the hub for the linked Project `identifier`, marked as
    /// pushed. Records with unsent local changes are kept as they are. Returns how many records
    /// changed.
    pub async fn apply_hub_adrs(
        &self,
        identifier: &str,
        records: &[HubAdrRecord],
    ) -> Result<usize, LocalDbError> {
        let project = self.project_of(identifier).await?;
        let mut changed = 0;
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
            if store::upsert_hub_adr(&self.db, project.id, &doc).await? {
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// Every record of the linked Project `identifier`, as the Main window lists them.
    pub async fn adr_briefs(&self, identifier: &str) -> Result<Vec<AdrBrief>, LocalDbError> {
        let project = self.project_of(identifier).await?;
        Ok(store::all_adrs(&self.db, project.id)
            .await?
            .into_iter()
            .map(|d| AdrBrief {
                pending_rule_checks: d
                    .rule_checks
                    .iter()
                    .filter(|c| c.status == crate::rule_check::CheckStatus::Pending)
                    .count(),
                adr_id: d.adr_id,
                title: d.title,
                status: d.status.as_str().to_owned(),
                affects: d.affects,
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
    /// its Blocked Paths has been imported or left out by a Task. Otherwise refuses with
    /// [`LocalDbError::Unaccounted`], listing the files still without a decision.
    pub async fn mark_reconciled(&self, repo_path: &Path) -> Result<(), LocalDbError> {
        let repo = project::read_repo(repo_path, self.git_global_config.as_deref())
            .await
            .map_err(|e| LocalDbError::Repo(e.to_string()))?;
        let project = self.project_of(&repo.identifier).await?;
        let decided = decided_files(&self.db, project.id).await?;
        let unaccounted: Vec<String> = files_under(&repo.root, &project.blocked_paths)
            .into_iter()
            .filter(|f| !decided.contains(f))
            .collect();
        if !unaccounted.is_empty() {
            return Err(LocalDbError::Unaccounted(unaccounted));
        }
        Ok(store::set_reconciled(&self.db, &repo.identifier).await?)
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
        assert_eq!(db.apply_hub_adrs(IDENTIFIER, &first).await.unwrap(), 1);
        assert!(db.unsent_adrs(IDENTIFIER).await.unwrap().is_empty());
        let changed = [record("A_ADR_001_x", "accepted", "renamed")];
        assert_eq!(db.apply_hub_adrs(IDENTIFIER, &changed).await.unwrap(), 1);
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
    async fn a_pull_should_not_overwrite_a_record_with_unsent_local_changes() {
        let (_dir, db) = linked_db().await;
        db.apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "pending", "t")])
            .await
            .unwrap();
        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted")
            .await
            .unwrap();
        let changed = db
            .apply_hub_adrs(IDENTIFIER, &[record("A_ADR_001_x", "rejected", "hub")])
            .await
            .unwrap();
        assert_eq!(changed, 0);
        assert_eq!(
            db.unsent_adrs(IDENTIFIER).await.unwrap()[0].status,
            "accepted"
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

        db.set_status(IDENTIFIER, "A_ADR_001_x", "accepted").await.unwrap();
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
    }
}
