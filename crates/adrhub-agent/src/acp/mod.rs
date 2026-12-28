//! The ACP Connection: talks to an Agent over the Agent Client Protocol, version 1
//! (Manohar-ADR-005).

pub mod adapter;
pub mod antigravity;
pub mod boundary;
mod session;

pub use crate::conversation::AgentKind;
pub use session::{
    Failure, FailureKind, HubServer, Session, SessionEvent, SessionSpec, Undecided,
};
