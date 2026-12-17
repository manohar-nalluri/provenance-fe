//! Reads the records already in ADR Hub from the Local DB, through the MCP crate's `LocalDb`.

use adrhub_agent::Project;

use super::reconcile::{HubRecord, HubRecords};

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

impl HubRecords for LocalDbRecords {
    fn records(&self, project: &Project) -> Result<Vec<HubRecord>, String> {
        let records = self.runtime.block_on(self.db.records(&project.working_folder)).map_err(|e| e.to_string())?;
        Ok(records
            .into_iter()
            .map(|r| HubRecord { adr_id: r.adr_id, status: r.status, title: r.title, superseded_by: r.superseded_by })
            .collect())
    }
}
