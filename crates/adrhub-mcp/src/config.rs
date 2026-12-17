//! Runtime configuration, read from environment variables.

use std::path::PathBuf;

/// Mongo URI for the backend's local replica set (`docker compose up` in provenance-be).
/// Used only when the Local DB is a MongoDB server (`MONGO_URI` set).
pub const DEFAULT_MONGO_URI: &str =
    "mongodb://localhost:27017/?replicaSet=rs0&directConnection=true";
/// Database name used when `MONGO_DB` is unset (same as the backend's example environment).
pub const DEFAULT_MONGO_DB: &str = "provenance";
/// Port used when `ADRHUB_MCP_PORT` is unset.
pub const DEFAULT_PORT: u16 = 7419;

/// Where the Local DB lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Backend {
    /// A file on this Mac, created with the hub's collections on first open. The default.
    File(PathBuf),
    /// A MongoDB server (e.g. the backend's docker-compose replica set).
    Mongo { uri: String, db: String },
}

impl std::fmt::Display for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Backend::File(path) => write!(f, "file {}", path.display()),
            Backend::Mongo { db, .. } => write!(f, "MongoDB database {db}"),
        }
    }
}

/// The Local DB file used when neither `MONGO_URI` nor `ADRHUB_LOCAL_DB` is set:
/// `~/Library/Application Support/Provenance/local.db`, next to the Mac app's other data.
pub fn default_local_db_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join("Library/Application Support/Provenance/local.db")
}

/// Everything the server needs to start. Built from the environment by the binary and
/// constructed directly by tests.
#[derive(Debug, Clone)]
pub struct Config {
    pub backend: Backend,
    /// Port on 127.0.0.1; 0 picks a free one.
    pub port: u16,
    /// Overrides git's global config file for the git commands the server runs
    /// (`GIT_CONFIG_GLOBAL`). `None` uses the developer's normal git config.
    pub git_global_config: Option<PathBuf>,
    /// How Semantic Search runs (`search_adrs`, `get_adrs_by_concept`).
    pub search: crate::search::SearchSettings,
}

#[derive(Debug, thiserror::Error)]
#[error("invalid value for environment variable {name}: {reason}")]
pub struct ConfigError {
    pub name: &'static str,
    pub reason: String,
}

impl Config {
    /// Reads `ADRHUB_MCP_PORT` and where the Local DB lives: a MongoDB server if `MONGO_URI` is
    /// set (database `MONGO_DB`), otherwise the file at `ADRHUB_LOCAL_DB`, or the default file.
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
        let backend = match var("MONGO_URI") {
            Some(uri) => Backend::Mongo {
                uri,
                db: var("MONGO_DB").unwrap_or_else(|| DEFAULT_MONGO_DB.to_owned()),
            },
            None => Backend::File(
                var("ADRHUB_LOCAL_DB")
                    .map(PathBuf::from)
                    .unwrap_or_else(default_local_db_path),
            ),
        };
        Ok(Self {
            backend,
            port,
            git_global_config: None,
            search: crate::search::SearchSettings::from_env(),
        })
    }
}
