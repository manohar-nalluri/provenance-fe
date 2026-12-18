// ADR: Sam-ADR-014
//! Seeds the Local DB with unsent Decision Records designed to clash with the hub's mock
//! records, so Sync hits each conflict kind. With `--repo <path>`, also writes the Hunt
//! repositories' records as Markdown under `<path>/docs/adr`.
//!
//! Usage: `cargo run -p adrhub-mcp --bin seed_local -- <project-identifier> [--repo <path>]`

use std::path::PathBuf;

use adrhub_mcp::{Config, seed_hunt, seed_local::seed_local_adrs};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut identifier = None;
    let mut repo: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        if arg == "--repo" {
            repo = Some(args.next().ok_or("--repo needs a path")?.into());
        } else {
            identifier = Some(arg);
        }
    }
    let identifier =
        identifier.ok_or("usage: seed_local <project-identifier> [--repo <path>]")?;
    let config = Config::from_env()?;
    let inserted = seed_local_adrs(&config.backend, &identifier).await?;
    println!(
        "Seeded {inserted} local Decision Record(s) for {identifier} in {}",
        config.backend
    );
    if let Some(repo) = repo {
        let mocks = seed_hunt::mocks(identifier.trim())
            .ok_or("--repo is only supported for the Hunt repositories")?;
        let dir = repo.join("docs/adr");
        std::fs::create_dir_all(&dir)?;
        let project = identifier.rsplit('/').next().unwrap_or(&identifier).to_owned();
        for mock in mocks {
            let (file, text) = seed_hunt::to_markdown(mock, &project);
            std::fs::write(dir.join(&file), text)?;
            println!("wrote {}", dir.join(&file).display());
        }
    }
    Ok(())
}
