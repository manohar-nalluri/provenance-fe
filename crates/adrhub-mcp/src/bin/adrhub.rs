//! The `adrhub` command. `adrhub check [--base <commit>]` runs the Citation Check on the repo
//! in the current folder; the pre-commit hook and Decision Review run it.

fn main() {
    let mut args = std::env::args().skip(1);
    let code = match args.next().as_deref() {
        Some("check") => adrhub_mcp::check::run_from_args(args),
        _ => {
            eprintln!("usage: adrhub check [--base <commit>] [--json]");
            2
        }
    };
    std::process::exit(code);
}
