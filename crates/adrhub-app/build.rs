//! Makes build-time settings available to the compiler.
//!
//! Each value comes from the environment, or else from `.env.local` at the
//! workspace root. It is only compiled into the binary; nothing is printed.

use std::{env, fs, path::Path};

const KEYS: [&str; 2] = ["PROVENANCE_GOOGLE_CLIENT_SECRET", "PROVENANCE_API_URL"];

fn main() {
    let env_file =
        Path::new(&env::var("CARGO_MANIFEST_DIR").expect("set by cargo")).join("../../.env.local");
    println!("cargo:rerun-if-changed={}", env_file.display());
    let file_text = fs::read_to_string(&env_file).ok();

    for key in KEYS {
        println!("cargo:rerun-if-env-changed={key}");
        let value = env::var(key)
            .ok()
            .or_else(|| {
                file_text
                    .as_deref()
                    .and_then(|text| from_env_file(text, key))
            })
            .filter(|v| !v.is_empty());

        if let Some(value) = value {
            println!("cargo:rustc-env={key}={value}");
        }
    }
}

fn from_env_file(text: &str, key: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| line.strip_prefix(key)?.trim_start().strip_prefix('='))
        .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
}
