//! Stdio entry point: `adrhub-mcp --project <Project Identifier> [--task <Conversation id>]`.

fn main() -> std::io::Result<()> {
    adrhub_mcp::run_stdio(std::env::args().skip(1))
}
