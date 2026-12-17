//! A JSON-file store shared by the app and the MCP server process, standing in for the
//! real local store until it exists. Every operation takes an exclusive file lock,
//! reads the file, and writes it back atomically if it changed anything.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    path::PathBuf,
};

use adrhub_domain::{Adr, AdrRef, Origin, ProjectId};
use serde::{Deserialize, Serialize};

use crate::{AdrStore, Change, StoreError, StoredAdr, TaskJournal};

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    adrs: Vec<Row>,
    /// Change log per Task (Conversation id).
    changes: BTreeMap<String, Vec<Change>>,
    /// ADRs each Task has seen, with the latest revision it saw.
    seen: BTreeMap<String, Vec<(AdrRef, u64)>>,
}

#[derive(Serialize, Deserialize)]
struct Row {
    adr: Adr,
    revision: u64,
}

/// ADRs and Task journals in `<dir>/store.json`.
pub struct FileStore {
    dir: PathBuf,
}

fn backend(e: impl std::fmt::Display) -> StoreError {
    StoreError::Backend(e.to_string())
}

impl FileStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn with<R>(&self, f: impl FnOnce(&mut Contents) -> (R, bool)) -> Result<R, StoreError> {
        fs::create_dir_all(&self.dir).map_err(backend)?;
        let lock: File = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.dir.join("store.lock"))
            .map_err(backend)?;
        lock.lock().map_err(backend)?;
        let path = self.dir.join("store.json");
        let mut contents: Contents = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(backend)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Contents::default(),
            Err(e) => return Err(backend(e)),
        };
        let (result, changed) = f(&mut contents);
        if changed {
            let tmp = path.with_extension("json.tmp");
            fs::write(&tmp, serde_json::to_vec(&contents).map_err(backend)?).map_err(backend)?;
            fs::rename(&tmp, &path).map_err(backend)?;
        }
        Ok(result)
    }
}

impl AdrStore for FileStore {
    fn list(&self, project: &ProjectId, origin: Origin) -> Result<Vec<StoredAdr>, StoreError> {
        self.with(|c| {
            let mut found: Vec<StoredAdr> = c
                .adrs
                .iter()
                .filter(|r| r.adr.project == *project && r.adr.origin == origin)
                .map(|r| StoredAdr { adr: r.adr.clone(), revision: r.revision })
                .collect();
            found.sort_by(|a, b| a.adr.id.cmp(&b.adr.id));
            (found, false)
        })
    }

    fn get(&self, project: &ProjectId, adr: &AdrRef) -> Result<Option<StoredAdr>, StoreError> {
        self.with(|c| {
            let found = c
                .adrs
                .iter()
                .find(|r| r.adr.project == *project && r.adr.reference() == *adr)
                .map(|r| StoredAdr { adr: r.adr.clone(), revision: r.revision });
            (found, false)
        })
    }

    fn put(&self, adr: Adr) -> Result<u64, StoreError> {
        self.with(|c| {
            let key = (adr.project.clone(), adr.reference());
            let revision = match c.adrs.iter_mut().find(|r| (r.adr.project.clone(), r.adr.reference()) == key) {
                Some(row) => {
                    row.revision += 1;
                    row.adr = adr;
                    row.revision
                }
                None => {
                    c.adrs.push(Row { adr, revision: 1 });
                    1
                }
            };
            (revision, true)
        })
    }
}

impl TaskJournal for FileStore {
    fn record_change(&self, task: &str, change: Change) -> Result<(), StoreError> {
        self.with(|c| {
            c.changes.entry(task.to_owned()).or_default().push(change);
            ((), true)
        })
    }

    fn record_seen(&self, task: &str, adr: &AdrRef, revision: u64) -> Result<(), StoreError> {
        self.with(|c| {
            let seen = c.seen.entry(task.to_owned()).or_default();
            match seen.iter_mut().find(|(r, _)| r == adr) {
                Some(entry) => entry.1 = revision,
                None => seen.push((adr.clone(), revision)),
            }
            ((), true)
        })
    }

    fn changes(&self, task: &str) -> Result<Vec<Change>, StoreError> {
        self.with(|c| (c.changes.get(task).cloned().unwrap_or_default(), false))
    }

    fn seen(&self, task: &str) -> Result<Vec<(AdrRef, u64)>, StoreError> {
        self.with(|c| (c.seen.get(task).cloned().unwrap_or_default(), false))
    }
}
