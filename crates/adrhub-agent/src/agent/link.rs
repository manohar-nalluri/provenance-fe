//! What a Connection does for one Conversation: a [`Link`] to its running Agent, which
//! answers with [`Report`]s. Everything about how the Agent is reached stays behind it.

use crate::{
    acp::FailureKind,
    conversation::{PermissionRequest, QuestionBatch},
    AgentError,
};

/// One running Agent process. At most one per Conversation.
pub(super) trait Link: Send {
    /// Sends a message to the Agent.
    fn prompt(&mut self, text: &str) -> Result<(), AgentError>;
    /// Stops the current turn; the process stays.
    fn interrupt(&mut self) -> Result<(), AgentError>;
    /// Answers a [`Report::PermissionRequested`].
    fn decide(&mut self, request_id: &str, allow: bool) -> Result<(), AgentError>;
    /// Nothing more will be sent: the Agent ends its turn, if any, and exits.
    fn finish(&mut self);
    /// Stops the process now, leaving the turn unfinished.
    fn terminate(&mut self) -> Result<(), AgentError>;
}

/// What a [`Link`] tells the Agent interface, in order. [`Report::Exited`] is always the last.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Report {
    /// The Agent gave its own id for the session, to resume it by.
    Ready { session_id: String },
    Text(String),
    /// The Agent has started using a tool that is not shown yet.
    Working,
    Tool { name: String, target: Option<String> },
    PermissionRequested(PermissionRequest),
    TurnEnded { interrupted: bool, outcome: TurnOutcome },
    /// `kind` and `reason` say what went wrong when it was not `clean`, or the turn was not over.
    Exited { clean: bool, kind: FailureKind, reason: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum TurnOutcome {
    Finished,
    /// The Agent waits for Answers; only a Task on Headless can.
    Questions(QuestionBatch),
    Failed { kind: FailureKind, reason: String },
}
