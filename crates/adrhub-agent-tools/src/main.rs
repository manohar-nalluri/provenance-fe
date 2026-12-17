//! Stdio entry point: `adrhub-agent-tools --project <Project Identifier> [--task <Conversation id>]`.

fn main() -> std::io::Result<()> {
    adrhub_agent_tools::run_stdio(std::env::args().skip(1))
}
