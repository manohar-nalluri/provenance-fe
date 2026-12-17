//! Runs the ADR Hub MCP server standalone on 127.0.0.1.

use std::net::{Ipv4Addr, SocketAddr};

use adrhub_mcp::Config;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_writer(std::io::stderr)
        .init();

    let config = Config::from_env()?;
    let listener =
        tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, config.port))).await?;
    let db = config.backend.to_string();
    let server = adrhub_mcp::start(config, listener).await?;
    tracing::info!(
        "ADR Hub MCP server on http://{}/mcp (Local DB: {db})",
        server.addr()
    );

    tokio::signal::ctrl_c().await?;
    server.shutdown();
    server.wait().await?;
    Ok(())
}
