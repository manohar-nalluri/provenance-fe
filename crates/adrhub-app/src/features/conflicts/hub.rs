//! Reads the records already in ADR Hub from the Local DB, through the MCP crate's `LocalDb`.

use std::path::Path;

use adrhub_agent::Project;
use adrhub_mcp::{ImportChoice, ImportConflict};
use adrhub_mcp::reconciliation::{BlockedPath, BlockedPathSource, LocalDbError};

use crate::features::sync::via_server;

use super::{
    card::{BlockedPathRow, Enforcement},
    cleanup::imported_files,
    reconcile::{HubRecord, HubRecords},
};

/// [`HubRecords`] backed by the Local DB. Owns a small runtime, because the rest of the app
/// (and the Agent's threads that ask for records) is not async.
pub struct LocalDbRecords {
    db: adrhub_mcp::LocalDb,
    runtime: tokio::runtime::Runtime,
}

impl LocalDbRecords {
    /// Opens the Local DB, creating the file (with the hub's collections) if it doesn't exist.
    pub fn open(backend: &adrhub_mcp::Backend) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let db = runtime.block_on(adrhub_mcp::LocalDb::open(backend)).map_err(|e| e.to_string())?;
        Ok(Self { db, runtime })
    }
}

impl LocalDbRecords {
    /// What the Local DB says about the Project of the repo at `repo`, for the card.
    pub fn enforcement(&self, repo: &Path) -> Result<Enforcement, String> {
        self.runtime
            .block_on(async {
                let id = self.db.identifier(repo).await?;
                let reconciled = self.db.is_reconciled(&id).await?;
                let blocked = self.db.blocked_paths(&id).await?.into_iter().map(row).collect();
                let imported = imported_files(&self.db.project_change_log(&id).await?);
                Ok::<_, LocalDbError>(Enforcement { reconciled, blocked, imported })
            })
            .map_err(|e| e.to_string())
    }

    /// The Import conflicts the User has not settled, oldest first.
    pub fn import_conflicts(&self, repo: &Path) -> Result<Vec<ImportConflict>, String> {
        self.runtime
            .block_on(async {
                let id = self.db.identifier(repo).await?;
                self.db.import_conflicts(&id).await
            })
            .map_err(|e| e.to_string())
    }

    /// Settles an Import conflict through the ADR Hub server at `url`, which applies its rules
    /// to every write.
    pub fn settle_import_conflict(&self, url: &str, repo: &Path, id: &str, choice: ImportChoice) -> Result<(), String> {
        let args = via_server::settle_import_conflict_args(repo, id, choice);
        self.runtime.block_on(via_server::call_app_tool(url, "settle_import_conflict", args)).map(drop)
    }

    /// Replaces the Project's Blocked Paths with `paths`, as the developer edits them.
    pub fn set_blocked_paths(&self, repo: &Path, paths: &[String]) -> Result<(), String> {
        self.runtime
            .block_on(async {
                let id = self.db.identifier(repo).await?;
                self.db.set_blocked_paths(&id, paths).await
            })
            .map_err(|e| e.to_string())
    }
}

/// How a Blocked Path got on the list, in the card's words.
fn row(b: BlockedPath) -> BlockedPathRow {
    let detail = match b.source {
        BlockedPathSource::Detected => format!("Found by reconciliation: {}", b.reason),
        BlockedPathSource::Learned => format!("Learned: {}", b.reason),
        BlockedPathSource::Manual => "Added by you".to_owned(),
    };
    BlockedPathRow { path: b.path, detail }
}

impl HubRecords for LocalDbRecords {
    fn records(&self, project: &Project) -> Result<Vec<HubRecord>, String> {
        let records = self.runtime.block_on(self.db.records(&project.working_folder)).map_err(|e| e.to_string())?;
        Ok(records
            .into_iter()
            .map(|r| HubRecord { adr_id: r.adr_id, status: r.status, title: r.title, superseded_by: r.superseded_by })
            .collect())
    }

    fn mark_reconciled(&self, project: &Project) -> Result<Vec<String>, String> {
        match self.runtime.block_on(self.db.mark_reconciled(&project.working_folder)) {
            Ok(()) => Ok(vec![]),
            Err(LocalDbError::Unaccounted(files)) => Ok(files),
            Err(e) => Err(e.to_string()),
        }
    }

    fn has_import_conflicts(&self, project: &Project) -> Result<bool, String> {
        self.import_conflicts(&project.working_folder).map(|open| !open.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, process::Command};

    use super::*;

    fn git(repo: &Path, args: &[&str]) {
        assert!(Command::new("git").args(args).current_dir(repo).status().unwrap().success());
    }

    fn linked_repo() -> (tempfile::TempDir, LocalDbRecords) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["remote", "add", "origin", "https://github.com/acme/shop.git"]);
        let hub = LocalDbRecords::open(&adrhub_mcp::Backend::File(dir.path().join("local.db"))).unwrap();
        let id = hub.runtime.block_on(hub.db.identifier(&repo)).unwrap();
        hub.runtime.block_on(hub.db.link_project(&id)).unwrap();
        (dir, hub)
    }

    #[test]
    fn a_new_project_is_not_reconciled_and_has_no_blocked_paths() {
        let (dir, hub) = linked_repo();
        let e = hub.enforcement(&dir.path().join("repo")).unwrap();
        assert_eq!(e, Enforcement::default());
    }

    #[test]
    fn paths_the_developer_sets_are_listed_as_added_by_them() {
        let (dir, hub) = linked_repo();
        let repo = dir.path().join("repo");
        hub.set_blocked_paths(&repo, &["specs/".into(), "docs/adr".into()]).unwrap();
        let e = hub.enforcement(&repo).unwrap();
        assert_eq!(
            e.blocked,
            vec![
                BlockedPathRow { path: "specs/".into(), detail: "Added by you".into() },
                BlockedPathRow { path: "docs/adr".into(), detail: "Added by you".into() },
            ]
        );
        hub.set_blocked_paths(&repo, &["docs/adr".into()]).unwrap();
        assert_eq!(hub.enforcement(&repo).unwrap().blocked.len(), 1, "removing a path drops it");
    }

    #[test]
    fn an_unlinked_repo_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        git(dir.path(), &["remote", "add", "origin", "https://github.com/acme/other.git"]);
        let hub = LocalDbRecords::open(&adrhub_mcp::Backend::File(dir.path().join("local.db"))).unwrap();
        assert!(hub.enforcement(dir.path()).is_err());
    }
}
