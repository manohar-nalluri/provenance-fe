//! Local storage for ADRs and for the record of what each Task did to them.
//!
//! Only interfaces, in-memory implementations and a JSON-file stand-in exist for now;
//! the real local store (Sam-ADR-001) will implement the same traits.

mod file;

pub use file::FileStore;

use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
};

use adrhub_domain::{Adr, AdrRef, Origin, ProjectId, Status};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("the local store failed: {0}")]
    Backend(String),
}

/// An ADR as stored, with a revision that goes up on every write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredAdr {
    pub adr: Adr,
    pub revision: u64,
}

/// The local DB's ADRs: a Project's local ADRs and its copies of hub ADRs.
pub trait AdrStore: Send + Sync {
    fn list(&self, project: &ProjectId, origin: Origin) -> Result<Vec<StoredAdr>, StoreError>;
    fn get(&self, project: &ProjectId, adr: &AdrRef) -> Result<Option<StoredAdr>, StoreError>;
    /// Insert or replace; returns the new revision.
    fn put(&self, adr: Adr) -> Result<u64, StoreError>;
}

/// The local ADRs an Initial Upload would send: every local ADR that is not Rejected.
pub fn upload_set(store: &dyn AdrStore, project: &ProjectId) -> Result<Vec<Adr>, StoreError> {
    Ok(store
        .list(project, Origin::Local)?
        .into_iter()
        .map(|s| s.adr)
        .filter(|a| a.status != Status::Rejected)
        .collect())
}

#[derive(Default)]
pub struct InMemoryAdrStore {
    adrs: Mutex<BTreeMap<(ProjectId, AdrRef), StoredAdr>>,
}

impl InMemoryAdrStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl AdrStore for InMemoryAdrStore {
    fn list(&self, project: &ProjectId, origin: Origin) -> Result<Vec<StoredAdr>, StoreError> {
        let adrs = self.adrs.lock().unwrap();
        Ok(adrs
            .iter()
            .filter(|((p, r), _)| p == project && r.origin == origin)
            .map(|(_, s)| s.clone())
            .collect())
    }

    fn get(&self, project: &ProjectId, adr: &AdrRef) -> Result<Option<StoredAdr>, StoreError> {
        Ok(self.adrs.lock().unwrap().get(&(project.clone(), adr.clone())).cloned())
    }

    fn put(&self, adr: Adr) -> Result<u64, StoreError> {
        let mut adrs = self.adrs.lock().unwrap();
        let key = (adr.project.clone(), adr.reference());
        let revision = adrs.get(&key).map_or(1, |s| s.revision + 1);
        adrs.insert(key, StoredAdr { adr, revision });
        Ok(revision)
    }
}

/// One change a Task made, with the Agent's stated reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub adr: AdrRef,
    /// What changed, in plain words (e.g. "Status Accepted → Superseded, Superseded by local X").
    pub what: String,
    pub why: String,
}

/// Per-Task record of changes made and ADRs looked at, keyed by the Task's Conversation id.
pub trait TaskJournal: Send + Sync {
    fn record_change(&self, task: &str, change: Change) -> Result<(), StoreError>;
    /// Remember that the Task saw `adr` at `revision` (by reading or writing it).
    fn record_seen(&self, task: &str, adr: &AdrRef, revision: u64) -> Result<(), StoreError>;
    /// The Task's change log, oldest first.
    fn changes(&self, task: &str) -> Result<Vec<Change>, StoreError>;
    /// Every ADR the Task has seen, with the latest revision it saw.
    fn seen(&self, task: &str) -> Result<Vec<(AdrRef, u64)>, StoreError>;
}

#[derive(Default)]
pub struct InMemoryTaskJournal {
    changes: Mutex<HashMap<String, Vec<Change>>>,
    seen: Mutex<HashMap<String, BTreeMap<AdrRef, u64>>>,
}

impl InMemoryTaskJournal {
    pub fn new() -> Self {
        Self::default()
    }
}

impl TaskJournal for InMemoryTaskJournal {
    fn record_change(&self, task: &str, change: Change) -> Result<(), StoreError> {
        self.changes.lock().unwrap().entry(task.to_owned()).or_default().push(change);
        Ok(())
    }

    fn record_seen(&self, task: &str, adr: &AdrRef, revision: u64) -> Result<(), StoreError> {
        self.seen
            .lock()
            .unwrap()
            .entry(task.to_owned())
            .or_default()
            .insert(adr.clone(), revision);
        Ok(())
    }

    fn changes(&self, task: &str) -> Result<Vec<Change>, StoreError> {
        Ok(self.changes.lock().unwrap().get(task).cloned().unwrap_or_default())
    }

    fn seen(&self, task: &str) -> Result<Vec<(AdrRef, u64)>, StoreError> {
        Ok(self
            .seen
            .lock()
            .unwrap()
            .get(task)
            .map(|m| m.iter().map(|(r, v)| (r.clone(), *v)).collect())
            .unwrap_or_default())
    }
}
