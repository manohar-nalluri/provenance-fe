//! The question-deferring hook as a standalone executable. The app can instead run its
//! own binary in hook mode; both call [`adrhub_agent::hook::run_from_args`].

fn main() {
    if let Err(e) = adrhub_agent::hook::run_from_args(std::env::args().skip(1)) {
        eprintln!("adrhub-agent-hook: {e}");
        std::process::exit(1);
    }
}
