//! Checking the User's installed Claude Code before running it.
//!
//! Only the version and whether the User is signed in are read; the User's Claude
//! credentials are never read or stored.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{
    driver::{ProcessDriver, SpawnError},
    AgentError,
};

/// The oldest Claude Code the app supports on Headless: the deferred-question flow relies on
/// behaviour documented from 2.1.349 (one deferred call per response). The contract
/// test last passed on 2.1.351.
pub const MINIMUM_VERSION: &str = "2.1.349";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    pub version: String,
}

fn parse_version(s: &str) -> Option<Vec<u64>> {
    let word = s.split_whitespace().next()?;
    word.split('.').map(|p| p.parse().ok()).collect()
}

impl Installation {
    /// Whether this version is `minimum` or newer.
    pub fn require(&self, minimum: &str) -> Result<(), AgentError> {
        if parse_version(&self.version) < parse_version(minimum) {
            return Err(AgentError::TooOld { found: self.version.clone(), minimum: minimum.into() });
        }
        Ok(())
    }
}

/// Check that Claude Code is installed, at least version `minimum` and signed in.
pub fn check(driver: &dyn ProcessDriver, program: &Path, minimum: &str) -> Result<Installation, AgentError> {
    let fail = |e: SpawnError| match e {
        SpawnError::NotFound(_) => AgentError::NotInstalled,
        SpawnError::Other(m) => AgentError::Installation(m),
    };
    let out = driver.run(program, &["--version"]).map_err(fail)?;
    let version = out.stdout.split_whitespace().next().unwrap_or_default().to_owned();
    if parse_version(&version).is_none() {
        return Err(AgentError::Installation(format!("unrecognised version output: {}", out.stdout.trim())));
    }
    let installation = Installation { version };
    installation.require(minimum)?;

    let out = driver.run(program, &["auth", "status", "--json"]).map_err(fail)?;
    let status: Value = serde_json::from_str(out.stdout.trim()).unwrap_or(Value::Null);
    if status["loggedIn"] != Value::Bool(true) {
        return Err(AgentError::SignedOut);
    }
    Ok(installation)
}

/// Where to find `claude`. Apps started from Finder do not get the shell's `PATH`, so
/// the usual install locations are tried after `PATH`.
pub fn default_program() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut candidates: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).map(|d| d.join("claude")).collect()).unwrap_or_default();
    candidates.extend([
        home.join(".local/bin/claude"),
        home.join(".claude/local/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
    ]);
    candidates.into_iter().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from("claude"))
}
