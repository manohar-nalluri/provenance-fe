//! Stdio entry point: `adrhub-mcp --project <Project Identifier> [--task <Conversation id>]`.
//!
//! Until the real local store exists this serves an empty in-memory store, which is
//! enough for the Agent to connect and for the permission prompt tool to work.

use std::{io, sync::Arc};

use adrhub_domain::ProjectId;
use adrhub_mcp::{AdrToolServer, Caller};
use adrhub_store::{InMemoryAdrStore, InMemoryTaskJournal};

fn main() -> io::Result<()> {
    let mut project = None;
    let mut caller = Caller::Chat;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project" => project = args.next(),
            "--task" => caller = Caller::Task { conversation_id: args.next().unwrap_or_default() },
            other => eprintln!("adrhub-mcp: ignoring unknown argument {other}"),
        }
    }
    let server = AdrToolServer::new(
        Arc::new(InMemoryAdrStore::new()),
        Arc::new(InMemoryTaskJournal::new()),
        ProjectId(project.unwrap_or_default()),
        caller,
    );
    server.serve(io::stdin().lock(), io::stdout().lock())
}
