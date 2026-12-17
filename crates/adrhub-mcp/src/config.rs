//! Runtime configuration, read from environment variables.

use std::path::PathBuf;

/// Mongo URI used when `MONGO_URI` is unset: the backend's local replica set.
pub const DEFAULT_MONGO_URI: &str =
    "mongodb://localhost:27017/?replicaSet=rs0&directConnection=true";
/// Database name used when `MONGO_DB` is unset (same as the backend's example environment).
pub const DEFAULT_MONGO_DB: &str = "provenance";
/// Port used when `ADRHUB_MCP_PORT` is unset.
pub const DEFAULT_PORT: u16 = 7419;

/// Everything the server needs to start. Built from the environment by the binary and
/// constructed directly by tests.
#[derive(Debug, Clone)]
pub struct Config {
    pub mongo_uri: String,
    pub mongo_db: String,
    /// Port on 127.0.0.1; 0 picks a free one.
    pub port: u16,
    /// Overrides git's global config file for the git commands the server runs
    /// (`GIT_CONFIG_GLOBAL`). `None` uses the developer's normal git config.
    pub git_global_config: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid value for environment variable {name}: {reason}")]
pub struct ConfigError {
    pub name: &'static str,
    pub reason: String,
}

impl Config {
    /// Reads `MONGO_URI`, `MONGO_DB` and `ADRHUB_MCP_PORT`, falling back to the defaults.
    pub fn from_env() -> Result<Self, ConfigError> {
        let var = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let port = match var("ADRHUB_MCP_PORT") {
            Some(raw) => raw
                .trim()
                .parse()
                .map_err(|e: std::num::ParseIntError| ConfigError {
                    name: "ADRHUB_MCP_PORT",
                    reason: e.to_string(),
                })?,
            None => DEFAULT_PORT,
        };
        Ok(Self {
            mongo_uri: var("MONGO_URI").unwrap_or_else(|| DEFAULT_MONGO_URI.to_owned()),
            mongo_db: var("MONGO_DB").unwrap_or_else(|| DEFAULT_MONGO_DB.to_owned()),
            port,
            git_global_config: None,
        })
    }
}
