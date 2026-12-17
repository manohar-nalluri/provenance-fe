// ADR: Sam-ADR-002
//! Finds git repositories that have a remote, and reads their remote URLs.

mod config;
mod scan;

pub use config::{parse_remote_urls, redact_credentials};
pub use scan::{Repository, ScanOptions, ScanSummary, scan};
