//! Conversation records: what the app must remember to find and resume a Conversation
//! after it quits. Records live on this Mac only and never sync.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::PathBuf,
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

use crate::{
    experiment_log::Stats,
    conversation::{AccessLevel, AgentKind, Connection, ConversationId, ConversationKind, ConversationState, Project, QuestionBatch},
    hook::Answer,
    launch::PermissionSetup,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationRecord {
    /// Chosen by the app; on Headless also Claude Code's thread id.
    pub id: ConversationId,
    /// What the Conversation is now; a finished Task continued by the User is a Chat.
    pub kind: ConversationKind,
    /// What the Conversation started as, so a Task stays recognisable after that.
    pub started_as: ConversationKind,
    // Records from before Connections existed have none of the next four.
    #[serde(default)]
    pub agent: AgentKind,
    #[serde(default)]
    pub connection: Connection,
    #[serde(default)]
    pub access_level: AccessLevel,
    /// The Agent's own id for its session, where it issues one (ACP).
    #[serde(default)]
    pub agent_session: Option<String>,
    /// A Task that may use no tool at all.
    #[serde(default)]
    pub toolless: bool,
    /// For the experiment log; absent for Conversations from before it.
    #[serde(default)]
    pub stats: Option<Stats>,
    pub project: Project,
    /// Re-sent on every resume, because Claude Code does not restore it.
    pub setup: PermissionSetup,
    pub state: ConversationState,
    /// A Task's unanswered Question batch.
    pub pending: Option<QuestionBatch>,
    /// Answers collected so far for `pending`, keyed by Question text.
    pub answers: BTreeMap<String, Answer>,
    /// When the Task started waiting for Answers (Unix seconds).
    pub waiting_since: Option<u64>,
    /// Whether the expiry warning for the current wait was sent.
    pub expiry_warned: bool,
}

pub trait RecordStore: Send + Sync {
    fn load_all(&self) -> io::Result<Vec<ConversationRecord>>;
    fn save(&self, record: &ConversationRecord) -> io::Result<()>;
}

#[derive(Default)]
pub struct InMemoryRecordStore {
    records: Mutex<HashMap<ConversationId, ConversationRecord>>,
}

impl InMemoryRecordStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl RecordStore for InMemoryRecordStore {
    fn load_all(&self) -> io::Result<Vec<ConversationRecord>> {
        Ok(self.records.lock().unwrap().values().cloned().collect())
    }

    fn save(&self, record: &ConversationRecord) -> io::Result<()> {
        self.records.lock().unwrap().insert(record.id.clone(), record.clone());
        Ok(())
    }
}

/// One JSON file per Conversation in a folder (a stand-in until the local store exists).
pub struct JsonFileRecordStore {
    dir: PathBuf,
}

impl JsonFileRecordStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, id: &ConversationId) -> PathBuf {
        let safe: String = id.as_str().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        self.dir.join(format!("{safe}.json"))
    }
}

impl RecordStore for JsonFileRecordStore {
    fn load_all(&self) -> io::Result<Vec<ConversationRecord>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e),
        };
        let mut records = vec![];
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json") {
                let record = serde_json::from_slice(&fs::read(&path)?)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display())))?;
                records.push(record);
            }
        }
        Ok(records)
    }

    fn save(&self, record: &ConversationRecord) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let path = self.path(&record.id);
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(record)?)?;
        fs::rename(tmp, path)
    }
}
