//! Runs the User's installed Claude Code (the Agent), Headless or over ACP, for Chats and Tasks.
//!
//! GPUI-free. Features use [`Agent`]'s operations and one [`Events`] stream per
//! Conversation; how the Agent is launched stays behind the [`driver`] seam
//! (Manohar-ADR-001).

pub mod acp;
mod agent;
mod conversation;
pub mod driver;
mod error;
pub mod experiment_log;
#[cfg(feature = "fake")]
pub mod fake;
#[cfg(feature = "fake")]
pub mod fake_acp;
pub mod hook;
pub mod installation;
pub mod launch;
mod protocol;
pub mod records;

pub use agent::{Agent, AgentConfig, Clock, Events, HookCommand, McpServer, ResumeNotice, Started, SystemClock};
pub use conversation::{
    AccessLevel, AgentChoice, AgentKind, Choice, Connection, ConversationEvent, ConversationId, ConversationKind, ConversationState, PermissionRequest, Project,
    ProjectId, Question, QuestionBatch,
};
pub use error::AgentError;
