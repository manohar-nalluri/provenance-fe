//! Makes `PROVENANCE_GOOGLE_CLIENT_SECRET` available to the compiler.
//!
//! The value comes from the environment, or else from `.env.local` at the
//! workspace root. It is only compiled into the binary; nothing is printed.

use std::{env, fs, path::Path};

const KEY: &str = "PROVENANCE_GOOGLE_CLIENT_SECRET";

fn main() {
    let env_file = Path::new(&env::var("CARGO_MANIFEST_DIR").expect("set by cargo")).join("../../.env.local");
    println!("cargo:rerun-if-env-changed={KEY}");
    println!("cargo:rerun-if-changed={}", env_file.display());

    let secret = env::var(KEY)
        .ok()
        .or_else(|| fs::read_to_string(&env_file).ok().and_then(|text| from_env_file(&text)))
        .filter(|s| !s.is_empty());

    if let Some(secret) = secret {
        println!("cargo:rustc-env={KEY}={secret}");
    }
}

fn from_env_file(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| line.strip_prefix(KEY)?.trim_start().strip_prefix('='))
        .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
}
