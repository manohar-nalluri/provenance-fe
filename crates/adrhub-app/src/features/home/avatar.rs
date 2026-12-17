// ADR: Sam-ADR-013
//! Downloads the signed-in User's Google photo once and keeps it in the app data folder.

use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

const ALLOWED_HOST_SUFFIX: &str = ".googleusercontent.com";
const MAX_PHOTO_BYTES: u64 = 2 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether `url` is an https link to a Google photo host; nothing else is ever fetched.
pub fn is_google_photo_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.contains('@') && !host.contains(':') && host.ends_with(ALLOWED_HOST_SUFFIX)
}

/// Where the photo at `url` is cached inside `directory`.
pub fn cache_path(directory: &Path, url: &str) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    directory.join(format!("avatar-{:016x}", hasher.finish()))
}

/// Makes the photo at `url` available as a file in `directory`.
///
/// Args:
///     directory: The folder that holds cached photos; created when missing.
///     url: The `picture` claim of the ID token.
///     fetch: Returns the bytes behind a URL, at most `MAX_PHOTO_BYTES` of them.
///
/// Returns:
///     The cached file, or why there is none.
pub fn download(
    directory: &Path,
    url: &str,
    fetch: impl FnOnce(&str) -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    if !is_google_photo_url(url) {
        return Err("the photo is not hosted by Google".to_owned());
    }
    let target = cache_path(directory, url);
    if target.is_file() {
        return Ok(target);
    }
    let bytes = fetch(url)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_PHOTO_BYTES {
        return Err("the photo is empty or too large".to_owned());
    }
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let partial = target.with_extension("part");
    std::fs::write(&partial, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&partial, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

/// Fetches `url` over the network.
pub fn fetch_over_network(url: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(FETCH_TIMEOUT))
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_PHOTO_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use tempfile::TempDir;

    use super::*;

    const PHOTO: &str = "https://lh3.googleusercontent.com/a/abc=s96-c";

    #[test]
    fn only_https_google_photo_hosts_should_be_allowed() {
        assert!(is_google_photo_url(PHOTO));
        assert!(!is_google_photo_url("http://lh3.googleusercontent.com/a"));
        assert!(!is_google_photo_url("https://evil.example.com/a"));
        assert!(!is_google_photo_url(
            "https://googleusercontent.com.evil.io/a"
        ));
        assert!(!is_google_photo_url(
            "https://lh3.googleusercontent.com@evil.io/a"
        ));
        assert!(!is_google_photo_url("file:///etc/passwd"));
        assert!(!is_google_photo_url(""));
    }

    #[test]
    fn download_should_write_the_photo_and_reuse_it_next_time() {
        let folder = TempDir::new().unwrap();
        let calls = Cell::new(0);
        let fetch = |_: &str| {
            calls.set(calls.get() + 1);
            Ok(vec![1, 2, 3])
        };
        let first = download(folder.path(), PHOTO, fetch).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), [1, 2, 3]);
        let second = download(folder.path(), PHOTO, |_| Err("offline".to_owned())).unwrap();
        assert_eq!(first, second);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn download_should_not_fetch_a_foreign_host() {
        let folder = TempDir::new().unwrap();
        let result = download(folder.path(), "https://evil.example.com/a", |_| {
            panic!("must not fetch")
        });
        assert!(result.is_err());
    }

    #[test]
    fn download_should_report_a_failed_fetch_and_leave_no_file() {
        let folder = TempDir::new().unwrap();
        let result = download(folder.path(), PHOTO, |_| Err("offline".to_owned()));
        assert_eq!(result, Err("offline".to_owned()));
        assert!(!cache_path(folder.path(), PHOTO).exists());
    }

    #[test]
    fn download_should_reject_an_empty_or_oversized_photo() {
        let folder = TempDir::new().unwrap();
        assert!(download(folder.path(), PHOTO, |_| Ok(Vec::new())).is_err());
        let huge = vec![0; MAX_PHOTO_BYTES as usize + 1];
        assert!(download(folder.path(), PHOTO, |_| Ok(huge)).is_err());
        assert!(!cache_path(folder.path(), PHOTO).exists());
    }

    #[test]
    fn different_photos_should_not_share_a_cache_file() {
        let folder = TempDir::new().unwrap();
        assert_ne!(
            cache_path(folder.path(), PHOTO),
            cache_path(folder.path(), "https://lh3.googleusercontent.com/a/other")
        );
    }
}
