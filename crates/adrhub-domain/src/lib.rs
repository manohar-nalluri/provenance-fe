//! Domain types shared across the app's crates. Domain types never perform I/O (Sam-ADR-001).
//!
//! Decision Records themselves are modelled by the ADR Hub MCP server (`adrhub-mcp`), which owns
//! the Local DB.

use std::fmt;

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
