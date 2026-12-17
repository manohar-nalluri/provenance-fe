fn main() {
    let mut args = std::env::args().skip(1);
    // Helper modes the Agent (Claude Code) starts as child processes.
    let helper = match args.next().as_deref() {
        Some("agent-hook") => Some(adrhub_agent::hook::run_from_args(args)),
        Some("agent-tools") => Some(adrhub_agent_tools::run_stdio(args)),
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
