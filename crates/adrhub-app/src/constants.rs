//! Compile-time settings that are not secrets.

/// Backend base URL. Set `PROVENANCE_API_URL` at build time to override it, for example
/// `https://<host-ip>:8443` for a teammate's backend. The default is a backend on this Mac.
pub const BACKEND_URL: &str = match option_env!("PROVENANCE_API_URL") {
    Some(url) => url,
    None => "http://127.0.0.1:8080",
};
