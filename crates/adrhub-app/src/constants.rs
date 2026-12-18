//! Compile-time settings that are not secrets.

/// Backend base URL. Set `PROVENANCE_API_URL` at build time to override it, for example
/// `http://127.0.0.1:8080` for a backend on this Mac.
pub const BACKEND_URL: &str = match option_env!("PROVENANCE_API_URL") {
    Some(url) => url,
    None => "https://192.168.0.174:8443",
};
