//! Runs the User's installed Claude Code (the Agent) headless, for Chats and Tasks.
//!
//! GPUI-free. See Manohar-ADR-001 for why the Agent is driven in stream-json mode.

pub mod driver;
pub mod hook;
pub mod launch;
