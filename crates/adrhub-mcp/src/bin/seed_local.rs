// ADR: Sam-ADR-014
//! Seeds the Local DB with three unsent Decision Records designed to clash with the hub's mock
//! records, so Sync hits each conflict kind.
//!
//! Usage: `cargo run -p adrhub-mcp --bin seed_local -- <project-identifier>`

use adrhub_mcp::{Config, seed_local::seed_local_adrs};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let identifier = std::env::args()
        .nth(1)
        .ok_or("usage: seed_local <project-identifier>")?;
    let config = Config::from_env()?;
    let inserted = seed_local_adrs(&config.backend, &identifier).await?;
    println!(
        "Seeded {inserted} local Decision Record(s) for {identifier} in {}",
        config.backend
    );
    Ok(())
}
