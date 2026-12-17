// ADR: Sam-ADR-012
//! The hub position (`synced_at`) of the last successful Sync, per signed-in email.

use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

const FORMAT_VERSION: u32 = 1;
static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
struct StoredPosition {
    version: u32,
    synced_at: String,
}

fn file_path(directory: &Path, email: &str) -> PathBuf {
    let hex: String = email
        .to_lowercase()
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    directory.join(format!("sync-position-{hex}.json"))
}

/// Reads the hub position saved by the last successful Sync.
///
/// Args:
///     directory: App data folder holding the position files.
///     email: Signed-in email; letter case is ignored.
///
/// Returns:
///     The saved `synced_at`, or `None` when the file is missing, unreadable,
///     damaged, of another version or empty (the next Sync then pulls everything).
pub fn load(directory: &Path, email: &str) -> Option<String> {
    let bytes = fs::read(file_path(directory, email)).ok()?;
    let stored = serde_json::from_slice::<StoredPosition>(&bytes).ok()?;
    (stored.version == FORMAT_VERSION && !stored.synced_at.is_empty()).then_some(stored.synced_at)
}

/// Saves the hub position of a successful Sync, replacing any earlier one.
///
/// Args:
///     directory: App data folder holding the position files; created if missing.
///     email: Signed-in email; letter case is ignored.
///     synced_at: Hub position returned by `GET /sync`.
///
/// Returns:
///     `Ok(())` once the file is replaced, or a short message when it cannot be written.
pub fn save(directory: &Path, email: &str, synced_at: &str) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
        .map_err(|_| "Could not create the folder for the sync position".to_string())?;
    let json = serde_json::to_vec(&StoredPosition {
        version: FORMAT_VERSION,
        synced_at: synced_at.to_string(),
    })
    .map_err(|_| "Could not encode the sync position".to_string())?;
    let counter = TEMPORARY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = directory.join(format!(
        ".sync-position-{}-{counter}.tmp",
        std::process::id()
    ));
    write_synced(&temporary, &json).map_err(|_| "Could not write the sync position".to_string())?;
    fs::rename(&temporary, file_path(directory, email)).map_err(|_| {
        let _ = fs::remove_file(&temporary);
        "Could not save the sync position".to_string()
    })
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let written = file
        .write_all(bytes)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all());
    if written.is_err() {
        let _ = fs::remove_file(path);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    const STAMP: &str = "2026-12-17T10:00:00Z";

    fn only_file_count(directory: &Path) -> usize {
        std::fs::read_dir(directory).map_or(0, Iterator::count)
    }

    #[test]
    fn round_trip() {
        let dir = TempDir::new().unwrap();
        save(dir.path(), "a@x.com", STAMP).unwrap();
        assert_eq!(load(dir.path(), "a@x.com").as_deref(), Some(STAMP));
    }

    #[test]
    fn missing_file_is_none() {
        let dir = TempDir::new().unwrap();
        assert_eq!(load(dir.path(), "a@x.com"), None);
    }

    #[test]
    fn damaged_file_is_none() {
        let dir = TempDir::new().unwrap();
        save(dir.path(), "a@x.com", STAMP).unwrap();
        let file = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::write(file, b"{not json").unwrap();
        assert_eq!(load(dir.path(), "a@x.com"), None);
    }

    #[test]
    fn wrong_version_is_none() {
        let dir = TempDir::new().unwrap();
        save(dir.path(), "a@x.com", STAMP).unwrap();
        let file = std::fs::read_dir(dir.path())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        std::fs::write(file, format!(r#"{{"version":2,"synced_at":"{STAMP}"}}"#)).unwrap();
        assert_eq!(load(dir.path(), "a@x.com"), None);
    }

    #[test]
    fn empty_synced_at_is_none() {
        let dir = TempDir::new().unwrap();
        save(dir.path(), "a@x.com", "").unwrap();
        assert_eq!(load(dir.path(), "a@x.com"), None);
    }

    #[test]
    fn same_email_in_other_case_shares_one_file() {
        let dir = TempDir::new().unwrap();
        save(dir.path(), "A@X.com", STAMP).unwrap();
        assert_eq!(load(dir.path(), "a@x.COM").as_deref(), Some(STAMP));
        assert_eq!(only_file_count(dir.path()), 1);
    }

    #[test]
    fn different_emails_do_not_share() {
        let dir = TempDir::new().unwrap();
        save(dir.path(), "a@x.com", STAMP).unwrap();
        assert_eq!(load(dir.path(), "b@x.com"), None);
    }

    #[test]
    fn saving_twice_keeps_latest() {
        let dir = TempDir::new().unwrap();
        save(dir.path(), "a@x.com", STAMP).unwrap();
        save(dir.path(), "a@x.com", "2026-12-18T10:00:00Z").unwrap();
        assert_eq!(
            load(dir.path(), "a@x.com").as_deref(),
            Some("2026-12-18T10:00:00Z")
        );
        assert_eq!(only_file_count(dir.path()), 1);
    }

    #[test]
    fn unwritable_folder_is_err() {
        let dir = TempDir::new().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, b"x").unwrap();
        let result = save(&blocker.join("child"), "a@x.com", STAMP);
        assert!(result.is_err());
        assert!(!result.unwrap_err().contains("a@x.com"));
    }
}
