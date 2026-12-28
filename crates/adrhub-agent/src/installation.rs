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
    /// From the output of `--version`.
    pub(crate) fn parse(output: &str) -> Option<Self> {
        let version = output.split_whitespace().next()?.to_owned();
        parse_version(&version).map(|_| Self { version })
    }

    pub(crate) fn is_at_least(&self, minimum: &str) -> bool {
        parse_version(&self.version) >= parse_version(minimum)
    }

    /// Whether this version is `minimum` or newer.
    pub fn require(&self, minimum: &str) -> Result<(), AgentError> {
        if !self.is_at_least(minimum) {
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
    let installation = Installation::parse(&out.stdout)
        .ok_or_else(|| AgentError::Installation(format!("unrecognised version output: {}", out.stdout.trim())))?;
    installation.require(minimum)?;

    let out = driver.run(program, &["auth", "status", "--json"]).map_err(fail)?;
    let status: Value = serde_json::from_str(out.stdout.trim()).unwrap_or(Value::Null);
    if status["loggedIn"] != Value::Bool(true) {
        return Err(AgentError::SignedOut);
    }
    Ok(installation)
}

/// Where to find `claude`.
pub fn default_program() -> PathBuf {
    find("claude", &[".local/bin", ".claude/local"])
}

/// Where to find Antigravity's `agy`.
pub fn default_antigravity() -> PathBuf {
    find("agy", &[".local/bin"])
}

/// Apps started from Finder do not get the shell's `PATH`, so the usual install locations are
/// tried after `PATH`, those in the home folder first.
fn find(name: &str, in_home: &[&str]) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut candidates: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).map(|d| d.join(name)).collect()).unwrap_or_default();
    candidates.extend(in_home.iter().map(|folder| home.join(folder).join(name)));
    candidates.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(|folder| Path::new(folder).join(name)));
    candidates.into_iter().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(name))
}
