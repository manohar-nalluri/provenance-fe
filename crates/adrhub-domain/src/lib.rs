//! ADR domain types shared by the app, the store and the MCP server.
//!
//! Minimal for now: only the fields the glossary names and the Agent's ADR tools need.
//! Domain types never perform I/O (Sam-ADR-001).

use std::{fmt, path::PathBuf};

use serde::{Deserialize, Serialize};

/// A Project, named by its Project Identifier (the upstream git remote URL).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectId(pub String);

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The name of an ADR (e.g. `Sam_ADR_001`), unique within a Project.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AdrId(pub String);

impl fmt::Display for AdrId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where an ADR stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Status {
    Pending,
    Accepted,
    Rejected,
    Superseded,
}

/// Where the copy of an ADR came from. Before an Initial Upload a local ADR and a hub ADR
/// may share an ADR ID, so an ADR is addressed by origin and ADR ID together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Written in the Project's local checkout, not yet uploaded.
    Local,
    /// Already on the hub.
    Hub,
}

/// Addresses one ADR within a Project.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AdrRef {
    pub origin: Origin,
    pub id: AdrId,
}

impl AdrRef {
    pub fn local(id: &str) -> Self {
        Self { origin: Origin::Local, id: AdrId(id.to_owned()) }
    }
    pub fn hub(id: &str) -> Self {
        Self { origin: Origin::Hub, id: AdrId(id.to_owned()) }
    }
}

impl fmt::Display for AdrRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let origin = match self.origin {
            Origin::Local => "local",
            Origin::Hub => "hub",
        };
        write!(f, "{origin} {}", self.id)
    }
}

/// A record of one architecture decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adr {
    pub project: ProjectId,
    pub origin: Origin,
    pub id: AdrId,
    pub title: String,
    pub status: Status,
    /// Files and folders the ADR governs.
    pub affects: Vec<String>,
    /// ADRs this one Supersedes.
    pub supersedes: Vec<AdrRef>,
    /// ADRs that Supersede this one.
    pub superseded_by: Vec<AdrRef>,
    /// Problem, decision, alternatives and consequences, as written.
    pub body: String,
    /// The ADR's file in the local checkout, for local ADRs read from disk.
    pub file: Option<PathBuf>,
}

impl Adr {
    pub fn reference(&self) -> AdrRef {
        AdrRef { origin: self.origin, id: self.id.clone() }
    }
}
