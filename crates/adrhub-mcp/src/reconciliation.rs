//! Reconciliation before a Project's Initial Upload: the Mac app's Task decides, for each ADR
//! file still in the repo, whether to import it into the Local DB (as it is, Superseding
//! records there, or Superseded by one) or to leave it out. Imported records keep the status
//! their file records. Importing only creates records; the one exception to ADR 0004 is that a
//! record replacing an imported one gains it in `supersedes`, so the chain links both ways.
//! Each decision a Task makes is logged with the Agent's reason.

use std::path::{Path, PathBuf};

use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{DateTime, doc, oid::ObjectId},
};
use serde::{Deserialize, Serialize};

use crate::{project, store};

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

pub(crate) async fn record(db: &Database, entry: &LogEntry) -> Result<(), mongodb::error::Error> {
    db.collection::<LogEntry>(RECONCILIATION_LOG)
        .insert_one(entry)
        .await
        .map(|_| ())
}

/// A Task's change log, oldest first.
pub(crate) async fn entries(
    db: &Database,
    task: &str,
) -> Result<Vec<LogEntry>, mongodb::error::Error> {
    db.collection::<LogEntry>(RECONCILIATION_LOG)
        .find(doc! { "task": task })
        .sort(doc! { "at": 1, "_id": 1 })
        .await?
        .try_collect()
        .await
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
    #[error("the Local DB could not be reached: {0}")]
    Db(#[from] mongodb::error::Error),
}

/// Read access to the Local DB for the Mac app's reconciliation (never writes records).
#[derive(Clone)]
pub struct LocalDb {
    db: Database,
    git_global_config: Option<PathBuf>,
}

impl LocalDb {
    /// Connects lazily, like the server: nothing is contacted until the first call.
    pub async fn connect(mongo_uri: &str, mongo_db: &str) -> Result<Self, mongodb::error::Error> {
        let client = mongodb::Client::with_uri_str(mongo_uri).await?;
        Ok(Self {
            db: client.database(mongo_db),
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
        let docs: Vec<store::AdrDoc> = self
            .db
            .collection::<store::AdrDoc>(store::ADRS)
            .find(doc! { "project_id": project.id })
            .sort(doc! { "adr_id": 1 })
            .await?
            .try_collect()
            .await?;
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

    /// A Task's change log, oldest first.
    pub async fn change_log(&self, task: &str) -> Result<Vec<LogEntry>, LocalDbError> {
        Ok(entries(&self.db, task).await?)
    }
}
