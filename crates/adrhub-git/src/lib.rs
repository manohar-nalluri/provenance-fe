// ADR: Sam-ADR-002
//! Finds git repositories that have a remote, and reads their remote URLs.

mod config;
mod fetch;
mod remote;
mod scan;
mod write_access;

pub use config::{parse_remote_urls, parse_remote_urls_by_name, redact_credentials};
pub use fetch::{fetch_origin, file_on_default_branch, files_on_default_branch};
pub use remote::{is_bitbucket_remote, normalize_remote_url};
pub use scan::{Repository, ScanOptions, ScanSummary, scan};
pub use write_access::{
    GitRunner, RunError, RunOutput, SystemGit, WriteAccess, check_write_access,
};
