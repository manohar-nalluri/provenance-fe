//! The ACP Connection: talks to an Agent over the Agent Client Protocol, version 1
//! (Manohar-ADR-005).

pub mod boundary;
mod session;

pub use session::{
    AgentKind, Failure, FailureKind, HubServer, Session, SessionEvent, SessionSpec, Undecided,
};
