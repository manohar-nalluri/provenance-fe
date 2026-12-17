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
    project, store,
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

/// A record already in the Local DB, as reconciliation needs to see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub adr_id: String,
    pub status: String,
    pub title: String,
    pub superseded_by: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalDbError {
    #[error("{0}")]
    Repo(String),
    #[error("Project `{0}` is not linked in ADR Hub yet")]
    NotLinked(String),
    #[error("`{0}` is not a status (pending, accepted, rejected or superseded)")]
    UnknownStatus(String),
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

    /// A Task's change log, oldest first.
    pub async fn change_log(&self, task: &str) -> Result<Vec<LogEntry>, LocalDbError> {
        Ok(entries(&self.db, task).await?)
    }
}
