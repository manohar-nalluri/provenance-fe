//! Conversation identity, states and the event stream's event kinds.

use std::{fmt, path::PathBuf, time::Duration};

pub use adrhub_domain::ProjectId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A Conversation's id, chosen by the app. On Headless it is also Claude Code's thread id
/// (`--session-id` / `--resume`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConversationId(pub String);

impl ConversationId {
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4().to_string())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for ConversationId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ConversationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The Project a Conversation works in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    /// The Project's local checkout; the Agent runs here.
    pub working_folder: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversationKind {
    Chat,
    Task,
}

/// Which Agent a Conversation runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentKind {
    #[default]
    #[serde(alias = "claude_code")]
    ClaudeCode,
    /// Over ACP only.
    #[serde(alias = "antigravity")]
    Antigravity,
}

impl AgentKind {
    /// Its name as the User knows it.
    pub fn name(self) -> &'static str {
        match self {
            AgentKind::ClaudeCode => "Claude Code",
            AgentKind::Antigravity => "Antigravity",
        }
    }
}

/// How the app talks to the Agent. A Conversation stays on the one it started with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Connection {
    /// Claude Code's stream-json mode (Manohar-ADR-001).
    #[default]
    Headless,
    /// The Agent Client Protocol (Manohar-ADR-005).
    Acp,
}

/// What new Conversations run on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentChoice {
    pub agent: AgentKind,
    /// Claude Code's Connection. Antigravity is always reached over ACP.
    pub connection: Connection,
}

impl AgentChoice {
    /// The Connection this Agent is reached over.
    pub fn effective_connection(self) -> Connection {
        match self.agent {
            AgentKind::ClaudeCode => self.connection,
            AgentKind::Antigravity => Connection::Acp,
        }
    }
}

/// What an Agent may do in a Conversation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccessLevel {
    /// Reads the Project and never changes a file.
    #[default]
    ReadOnly,
}

/// Where a Conversation stands.
///
/// Chats move between `Idle` (the User's turn) and `Running` (the Agent's turn).
/// Tasks: `Running` → `WaitingForAnswers` → `Running` (repeatable) → `Done`; any
/// non-final state → `Cancelled` or `Failed`; `WaitingForAnswers` → `Expired`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversationState {
    Idle,
    Running,
    WaitingForAnswers,
    Done,
    Cancelled,
    Failed { reason: String },
    Expired,
}

impl ConversationState {
    /// Done, Cancelled, Failed and Expired are final for a Task.
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Done | Self::Cancelled | Self::Failed { .. } | Self::Expired)
    }
}

/// One choice offered with a Question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub description: String,
}

/// Something the Agent asks during a Task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub text: String,
    /// A short label (at most 12 characters).
    pub header: String,
    pub choices: Vec<Choice>,
    pub multi_select: bool,
}

/// The Questions from one question tool call; answered and handed back together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionBatch {
    /// The deferred tool call these Questions came from.
    pub tool_use_id: String,
    pub questions: Vec<Question>,
}

impl QuestionBatch {
    pub(crate) fn from_tool_input(tool_use_id: &str, input: &Value) -> Self {
        let questions = input["questions"]
            .as_array()
            .map(|qs| {
                qs.iter()
                    .map(|q| Question {
                        text: q["question"].as_str().unwrap_or_default().to_owned(),
                        header: q["header"].as_str().unwrap_or_default().to_owned(),
                        multi_select: q["multiSelect"].as_bool().unwrap_or(false),
                        choices: q["options"]
                            .as_array()
                            .map(|os| {
                                os.iter()
                                    .map(|o| Choice {
                                        label: o["label"].as_str().unwrap_or_default().to_owned(),
                                        description: o["description"].as_str().unwrap_or_default().to_owned(),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self { tool_use_id: tool_use_id.to_owned(), questions }
    }
}

/// A Chat's request for a permission outside its allowed tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// Pass back to [`crate::Agent::decide_permission`].
    pub id: String,
    pub tool: String,
    /// What the tool wants to do, in Claude Code's words (e.g. a file name).
    pub description: Option<String>,
    pub input: Value,
}

/// Everything a feature needs to follow one Conversation.
#[derive(Debug, Clone, PartialEq)]
pub enum ConversationEvent {
    /// Reply text as it is written.
    TextDelta(String),
    /// The Agent is using a tool, e.g. `Read` on `src/main.rs`.
    ToolActivity { tool: String, target: Option<String> },
    /// The Agent's turn is over.
    TurnEnded { interrupted: bool },
    /// A Task asked Questions and is waiting for every Answer.
    QuestionsAsked(QuestionBatch),
    /// A Chat needs the User to approve or deny something (never sent for Tasks).
    PermissionRequested(PermissionRequest),
    StateChanged(ConversationState),
    /// The connection to the Agent broke off; the turn is tried again after a wait (ACP only).
    /// Anything the Agent said in it so far will be said again or continued.
    Retrying { attempt: u32, of: u32, after: Duration },
    /// A Chat's turn broke off and is not tried again by itself; the User may send it again.
    RetryOffered,
    /// A Task waiting for Answers will soon be Expired, at `expires_at` (Unix seconds).
    ExpiryWarning { expires_at: u64 },
    Error(String),
}
