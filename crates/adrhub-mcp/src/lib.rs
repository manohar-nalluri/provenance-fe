//! ADR Hub MCP server: gives coding Agents the Project's Decision Records, Specs and Concept
//! Glossary from the Local DB, over Streamable HTTP on localhost.

pub mod check;
pub mod claude_settings;
mod config;
pub mod conflict;
mod db;
mod error;
mod guidance;
mod hooks;
mod ids;
mod project;
pub mod reconciliation;
mod render;
pub mod seed_local;
pub mod rule_check;
mod server;
pub(crate) mod search;
mod store;

use std::{net::SocketAddr, sync::Arc};

use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

pub use config::{
    Backend, Config, ConfigError, DEFAULT_MONGO_DB, DEFAULT_MONGO_URI, DEFAULT_PORT,
    default_local_db_path,
};
pub use db::{DbError, FileError};
pub use search::{
    ContextChoice, DEFAULT_CONTEXT_MODEL, IndexLocation, ModelChoice, SearchSettings,
    default_claude_program, default_models_dir,
};
pub use mongodb::bson::oid::ObjectId;
pub use reconciliation::{
    AdrBrief, ApplyOutcome, Choice, HubAdrRecord, HubConceptRecord, HubSpecRecord, LocalDb,
    PERMISSION_PROMPT_TOOL, TASK_HEADER, UnsentAdr, UnsentConcept, UnsentSpec,
};
pub use store::AdrDoc;

/// Header carrying the checkout a Chat's connection is pinned to (ADR 0008): every tool call
/// on that connection works on this Project only.
pub const PROJECT_HEADER: &str = "x-adrhub-project";

/// Browser origins allowed to reach the server; requests without an `Origin` (Agents) pass.
const ALLOWED_ORIGINS: [&str; 6] = [
    "http://localhost:*",
    "https://localhost:*",
    "http://127.0.0.1:*",
    "https://127.0.0.1:*",
    "http://[::1]:*",
    "https://[::1]:*",
];

/// A server started by [`start`]. Stops when [`RunningServer::shutdown`] is called.
pub struct RunningServer {
    addr: SocketAddr,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl RunningServer {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn shutdown(&self) {
        self.cancel.cancel();
    }

    /// Waits until the server stops.
    pub async fn wait(self) -> std::io::Result<()> {
        self.task
            .await
            .unwrap_or_else(|e| Err(std::io::Error::other(e)))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("could not read the listening address: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not open the Local DB: {0}")]
    Db(#[from] DbError),
}

/// Starts serving MCP at `/mcp` on `listener`. A Local DB file is opened (and created, with
/// the hub's collections, if needed) right away; a MongoDB client connects lazily, so the
/// server starts even when MongoDB is down, and tools then report it.
pub async fn start(config: Config, listener: TcpListener) -> Result<RunningServer, StartError> {
    let addr = listener.local_addr()?;
    let shared = Arc::new(server::Shared {
        db: db::Db::open(&config.backend).await?,
        git_global_config: config.git_global_config.clone(),
        prepared: Default::default(),
        search: search::SearchEngine::new(&config.search, &config.backend),
    });
    // Load the search models now (downloading them the first time), so the first search
    // need not wait for them.
    let warming = shared.clone();
    tokio::spawn(async move { warming.search.warm().await });
    // Ready the Local DB now (renaming an old `glossary`, building indexes); if MongoDB is
    // down, the first tool call tries again.
    let preparing = shared.clone();
    tokio::spawn(async move {
        if let Err(e) = preparing.prepare().await {
            tracing::warn!("could not ready the Local DB yet: {e}");
        }
    });

    let cancel = CancellationToken::new();
    let http_config = StreamableHttpServerConfig::default()
        .with_allowed_origins(ALLOWED_ORIGINS)
        .with_cancellation_token(cancel.child_token());
    let hooks = hooks::router(shared.clone());
    let service: StreamableHttpService<server::AdrHub, LocalSessionManager> =
        StreamableHttpService::new(
            move || Ok(server::AdrHub::new(shared.clone())),
            Default::default(),
            http_config,
        );
    let router = axum::Router::new()
        .route_service("/mcp", service)
        .merge(hooks);

    let shutdown = cancel.clone();
    let task = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async move { shutdown.cancelled_owned().await })
            .await
    });
    Ok(RunningServer { addr, cancel, task })
}
