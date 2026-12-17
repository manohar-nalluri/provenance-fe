//! Compile-time settings that are not secrets.

/// Backend base URL. A build-time `PROVENANCE_API_URL` overrides it.
pub const BACKEND_URL: &str = match option_env!("PROVENANCE_API_URL") {
    Some(url) => url,
    None => "https://192.168.0.174:8443",
};
