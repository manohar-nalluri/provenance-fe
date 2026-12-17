fn main() {
    let mut args = std::env::args().skip(1);
    // Helper modes the Agent (Claude Code) starts as child processes.
    let helper = match args.next().as_deref() {
        Some("agent-hook") => Some(adrhub_agent::hook::run_from_args(args)),
        // The Citation Check, run by a repository's Guardrails pre-commit hook and by
        // Decision Review: `provenance-fe check [--base <commit>] [--json]`.
        Some("check") => std::process::exit(adrhub_mcp::check::run_from_args(args)),
        _ => None,
    };
    match helper {
        None => adrhub_app::run(),
        Some(Ok(())) => {}
        Some(Err(e)) => {
            eprintln!("provenance: {e}");
            std::process::exit(1);
        }
    }
}
