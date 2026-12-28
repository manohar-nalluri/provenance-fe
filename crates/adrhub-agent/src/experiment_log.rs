//! The experiment log: how each Conversation went, to compare the Connections before headless is
//! retired (Manohar-ADR-005). One JSON line per Conversation, on this Mac only, never uploaded.
//!
//! A line holds no message text, error text, file path, Project or record content, and no
//! Conversation id: only the fields of [`Line`]. Writing happens on a thread of its own and a
//! failure is only reported, so it can never hold up or break a Conversation.

use std::{
    collections::BTreeMap,
    fs, io,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::mpsc::{channel, Receiver, Sender},
    thread,
};

use serde::{Deserialize, Serialize};

use crate::{
    acp::FailureKind,
    conversation::{AgentKind, Connection, ConversationId, ConversationKind, ConversationState},
    records::ConversationRecord,
};

/// What went wrong, without its message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorType {
    Safety,
    SignedOut,
    UsageLimit,
    Connection,
    Agent,
    /// The app quit during a Task.
    AppQuit,
}

impl From<FailureKind> for ErrorType {
    fn from(kind: FailureKind) -> Self {
        match kind {
            FailureKind::Safety => Self::Safety,
            FailureKind::SignedOut => Self::SignedOut,
            FailureKind::UsageLimit => Self::UsageLimit,
            FailureKind::Connection => Self::Connection,
            FailureKind::Agent => Self::Agent,
        }
    }
}

/// Kept with the Conversation record, so a line stays right across restarts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    /// Unix seconds.
    pub started_at: u64,
    /// How long the Agent worked, waits before new tries included, in milliseconds.
    pub worked_ms: u64,
    pub retries: u32,
    /// The latest failure of any turn.
    pub error: Option<ErrorType>,
    /// How the Task ended; stays when the User goes on with it as a Chat.
    pub ended: Option<Outcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Every turn of a Chat so far went well, or the Task is Done.
    Ok,
    /// A turn of the Chat failed, or the Task did.
    Failed,
    Cancelled,
    Expired,
    /// The Task has not ended.
    Unfinished,
}

impl Outcome {
    /// How a Task in `state` ended; `None` while it goes on.
    pub(crate) fn of_task(state: &ConversationState) -> Option<Self> {
        match state {
            ConversationState::Done => Some(Self::Ok),
            ConversationState::Failed { .. } => Some(Self::Failed),
            ConversationState::Cancelled => Some(Self::Cancelled),
            ConversationState::Expired => Some(Self::Expired),
            ConversationState::Idle | ConversationState::Running | ConversationState::WaitingForAnswers => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Chat,
    /// A Task with tools.
    Reconciliation,
    /// A Task without any.
    SyncConflict,
}

/// One Conversation in the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub agent: AgentKind,
    pub connection: Connection,
    pub kind: Kind,
    /// Unix seconds.
    pub started_at: u64,
    /// Seconds the Agent worked, waits before new tries included.
    pub duration: f64,
    pub retries: u32,
    pub outcome: Outcome,
    pub error: Option<ErrorType>,
}

impl Line {
    /// `None` for a record from before the log existed.
    fn of(record: &ConversationRecord) -> Option<Self> {
        let stats = record.stats.as_ref()?;
        let kind = match record.started_as {
            ConversationKind::Chat => Kind::Chat,
            ConversationKind::Task if record.toolless => Kind::SyncConflict,
            ConversationKind::Task => Kind::Reconciliation,
        };
        let outcome = match (kind, stats.error) {
            (Kind::Chat, None) => Outcome::Ok,
            (Kind::Chat, Some(_)) => Outcome::Failed,
            _ => stats.ended.unwrap_or(Outcome::Unfinished),
        };
        Some(Self {
            agent: record.agent,
            connection: record.connection,
            kind,
            started_at: stats.started_at,
            duration: stats.worked_ms as f64 / 1000.0,
            retries: stats.retries,
            outcome,
            error: stats.error,
        })
    }
}

/// Hands lines to the writing thread.
#[derive(Clone)]
pub(crate) struct ExperimentLog(Sender<(ConversationId, Line)>);

impl ExperimentLog {
    /// `None`, with the reason reported, when the thread cannot start.
    pub(crate) fn open(file: PathBuf) -> Option<Self> {
        let (tx, rx) = channel();
        match thread::Builder::new().name("experiment-log".into()).spawn(move || write_lines(&file, &rx)) {
            Ok(_) => Some(Self(tx)),
            Err(e) => {
                eprintln!("provenance: no experiment log: {e}");
                None
            }
        }
    }

    pub(crate) fn note(&self, record: &ConversationRecord) {
        if let Some(line) = Line::of(record) {
            let _ = self.0.send((record.id.clone(), line));
        }
    }
}

fn write_lines(file: &Path, lines: &Receiver<(ConversationId, Line)>) {
    let mut log = BTreeMap::new();
    while let Ok((id, line)) = lines.recv() {
        // Many come at once when the app starts.
        let mut changed = log.insert(id, line.clone()) != Some(line);
        while let Ok((id, line)) = lines.try_recv() {
            changed |= log.insert(id, line.clone()) != Some(line);
        }
        if changed && let Err(e) = write(file, log.values()) {
            eprintln!("provenance: could not write the experiment log: {e}");
        }
    }
}

fn write<'a>(file: &Path, lines: impl Iterator<Item = &'a Line>) -> io::Result<()> {
    let mut lines: Vec<&Line> = lines.collect();
    lines.sort_by_key(|l| l.started_at);
    let mut text = Vec::new();
    for line in lines {
        serde_json::to_writer(&mut text, line)?;
        text.push(b'\n');
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?.write_all(&text)?;
    fs::rename(tmp, file)
}
