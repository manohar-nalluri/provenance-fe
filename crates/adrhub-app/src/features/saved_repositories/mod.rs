// ADR: Sam-ADR-009
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use adrhub_git::redact_credentials;
use adrhub_sync_client::AdrSummary;
use serde::{Deserialize, Serialize};

const FORMAT_VERSION: u32 = 1;
const TEMPORARY_ATTEMPTS: u64 = 5;
static TEMPORARY_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRepository {
    pub path: PathBuf,
    pub remote_url: String,
    pub project_id: String,
    pub identifier: String,
    pub adrs: Vec<AdrSummary>,
    /// What Add Guardrails installed in this repository, if they are added.
    #[serde(default)]
    pub guardrails: Option<crate::features::guardrails::Installed>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Loaded {
    pub repositories: Vec<SavedRepository>,
    pub warning: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct StoredFile {
    version: u32,
    repositories: Vec<SavedRepository>,
}

pub fn app_data_directory() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    data_directory_from(Some(Path::new(&home)))
}

fn data_directory_from(home: Option<&Path>) -> Option<PathBuf> {
    Some(
        home?
            .join("Library")
            .join("Application Support")
            .join("provenance"),
    )
}

fn file_path(directory: &Path, email: &str) -> PathBuf {
    let hex: String = email
        .to_lowercase()
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    directory.join(format!("saved-repositories-{hex}.json"))
}

pub fn load(directory: &Path, email: &str) -> Loaded {
    let path = file_path(directory, email);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Loaded::default(),
        Err(_) => return quarantine(&path, "could not be read"),
    };
    match serde_json::from_slice::<StoredFile>(&bytes) {
        Ok(stored) if stored.version == FORMAT_VERSION => Loaded {
            repositories: stored.repositories,
            warning: None,
        },
        Ok(_) => quarantine(&path, "was written by a different version of the app"),
        Err(_) => quarantine(&path, "is damaged"),
    }
}

const MAXIMUM_BACKUPS: u32 = 1000;

fn backup_path(path: &Path, index: u32) -> PathBuf {
    if index == 0 {
        path.with_extension("json.corrupt")
    } else {
        path.with_extension(format!("json.corrupt.{index}"))
    }
}

fn quarantine(path: &Path, reason: &str) -> Loaded {
    quarantine_with_limit(path, reason, MAXIMUM_BACKUPS)
}

fn quarantine_with_limit(path: &Path, reason: &str, limit: u32) -> Loaded {
    let backed_up = (0..limit)
        .map(|index| backup_path(path, index))
        .find(|candidate| !candidate.exists())
        .is_some_and(|backup| fs::rename(path, backup).is_ok());
    let kept = if backed_up {
        "The old file was kept as a .corrupt backup."
    } else {
        "The old file could not be backed up."
    };
    Loaded {
        repositories: Vec::new(),
        warning: Some(format!(
            "Your saved repositories file {reason}; starting empty. {kept}"
        )),
    }
}

pub fn save(directory: &Path, email: &str, repositories: &[SavedRepository]) -> Result<(), String> {
    let counter = TEMPORARY_COUNTER.fetch_add(TEMPORARY_ATTEMPTS, Ordering::Relaxed);
    save_with_counter(directory, email, repositories, counter)
}

fn temp_path(directory: &Path, process_id: u32, counter: u64) -> PathBuf {
    directory.join(format!(".saved-repositories-{process_id}-{counter}.tmp"))
}

fn save_with_counter(
    directory: &Path,
    email: &str,
    repositories: &[SavedRepository],
    counter: u64,
) -> Result<(), String> {
    if repositories
        .iter()
        .any(|repository| repository.path.to_str().is_none())
    {
        return Err("A repository path is not valid UTF-8".to_string());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
        .map_err(|_| "Could not create the folder for saved repositories".to_string())?;
    let stored = StoredFile {
        version: FORMAT_VERSION,
        repositories: repositories
            .iter()
            .map(|repository| SavedRepository {
                remote_url: redact_credentials(&repository.remote_url),
                ..repository.clone()
            })
            .collect(),
    };
    let json = serde_json::to_vec_pretty(&stored)
        .map_err(|_| "Could not encode saved repositories".to_string())?;
    let target = file_path(directory, email);
    let mut temporary = None;
    for attempt in 0..TEMPORARY_ATTEMPTS {
        let candidate = temp_path(directory, std::process::id(), counter + attempt);
        match write_synced(&candidate, &json) {
            Ok(()) => {
                temporary = Some(candidate);
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("Could not write saved repositories".to_string()),
        }
    }
    let temporary = temporary.ok_or_else(|| "Could not write saved repositories".to_string())?;
    fs::rename(&temporary, &target).map_err(|_| {
        let _ = fs::remove_file(&temporary);
        "Could not save repositories".to_string()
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

    fn sample(path: &str, url: &str) -> SavedRepository {
        SavedRepository {
            path: PathBuf::from(path),
            remote_url: url.to_string(),
            project_id: "p1".to_string(),
            identifier: "ID".to_string(),
            adrs: vec![AdrSummary {
                adr_id: "A-1".to_string(),
                title: "Title".to_string(),
                status: "Accepted".to_string(),
                affects: vec!["src".to_string()],
                pending_rule_checks: 0,
                detail: Default::default(),
            }],
            guardrails: None,
        }
    }

    #[test]
    fn installed_guardrails_should_round_trip_and_older_files_load_without_them() {
        use crate::features::guardrails::{Appended, Installed};
        let dir = tempfile::tempdir().unwrap();
        let mut repo = sample("/r/a", "git@bitbucket.org:team/a.git");
        repo.guardrails = Some(Installed {
            command: PathBuf::from("/Applications/Provenance.app/Contents/MacOS/provenance-fe"),
            exclude: Appended {
                path: PathBuf::from("/r/a/.git/info/exclude"),
                text: "/.provenance/guardrails.md\n".into(),
                created: false,
                previous_mode: None,
            },
            hook: None,
            files: vec![PathBuf::from("/r/a/.provenance/guardrails.md")],
            folders: vec![PathBuf::from("/r/a/.provenance")],
            skill_block: None,
            skill: None,
        });
        save(dir.path(), "a@b.com", std::slice::from_ref(&repo)).unwrap();
        assert_eq!(load(dir.path(), "a@b.com").repositories, vec![repo]);

        // A file written before Guardrails existed.
        let older = r#"{"version":1,"repositories":[{"path":"/r/b","remote_url":"u","project_id":"p","identifier":"i","adrs":[]}]}"#;
        std::fs::write(file_path(dir.path(), "b@b.com"), older).unwrap();
        let loaded = load(dir.path(), "b@b.com");
        assert_eq!(loaded.warning, None);
        assert_eq!(loaded.repositories[0].guardrails, None);
    }

    #[test]
    fn save_then_load_should_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let repos = vec![sample("/a", "https://h.com/x.git")];
        save(dir.path(), "a@b.com", &repos).unwrap();
        let loaded = load(dir.path(), "a@b.com");
        assert_eq!(loaded.repositories, repos);
        assert_eq!(loaded.warning, None);
    }

    #[test]
    fn load_should_be_empty_without_warning_when_file_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path(), "a@b.com"), Loaded::default());
    }

    #[test]
    fn load_should_warn_when_file_corrupt_without_leaking_contents() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(file_path(dir.path(), "a@b.com"), "SECRETCONTENT{").unwrap();
        let loaded = load(dir.path(), "a@b.com");
        assert!(loaded.repositories.is_empty());
        let warning = loaded.warning.unwrap();
        assert!(!warning.contains("SECRETCONTENT"));
    }

    #[test]
    fn load_should_warn_when_version_unknown() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            file_path(dir.path(), "a@b.com"),
            r#"{"version":99,"repositories":[]}"#,
        )
        .unwrap();
        let loaded = load(dir.path(), "a@b.com");
        assert!(loaded.repositories.is_empty());
        assert!(loaded.warning.is_some());
    }

    #[test]
    fn load_should_warn_when_path_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(file_path(dir.path(), "a@b.com")).unwrap();
        let loaded = load(dir.path(), "a@b.com");
        assert!(loaded.repositories.is_empty());
        assert!(loaded.warning.is_some());
    }

    #[test]
    fn corrupt_file_should_be_kept_as_backup_and_next_save_writes_fresh_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = file_path(dir.path(), "a@b.com");
        fs::write(&target, "garbage{").unwrap();
        let loaded = load(dir.path(), "a@b.com");
        assert!(loaded.warning.unwrap().contains(".corrupt"));
        assert_eq!(
            fs::read(target.with_extension("json.corrupt")).unwrap(),
            b"garbage{"
        );
        save(dir.path(), "a@b.com", &[sample("/a", "u")]).unwrap();
        assert_eq!(load(dir.path(), "a@b.com").repositories.len(), 1);
    }

    #[test]
    fn unknown_version_should_be_preserved_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let target = file_path(dir.path(), "a@b.com");
        let original = br#"{"version":2,"repositories":[],"future":true}"#;
        fs::write(&target, original).unwrap();
        load(dir.path(), "a@b.com");
        assert_eq!(
            fs::read(target.with_extension("json.corrupt")).unwrap(),
            original
        );
        assert!(!target.exists());
    }

    #[test]
    fn successive_corruptions_should_keep_every_backup() {
        let dir = tempfile::tempdir().unwrap();
        let target = file_path(dir.path(), "a@b.com");
        fs::write(&target, "first{").unwrap();
        load(dir.path(), "a@b.com");
        fs::write(&target, "second{").unwrap();
        load(dir.path(), "a@b.com");
        assert_eq!(fs::read(backup_path(&target, 0)).unwrap(), b"first{");
        assert_eq!(fs::read(backup_path(&target, 1)).unwrap(), b"second{");
    }

    #[test]
    fn failed_backup_rename_should_warn_and_keep_original() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let target = file_path(dir.path(), "a@b.com");
        fs::write(&target, "bad{").unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
        let loaded = load(dir.path(), "a@b.com");
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(loaded.warning.unwrap().contains("could not be backed up"));
        assert_eq!(fs::read(&target).unwrap(), b"bad{");
    }

    #[test]
    fn existing_temporary_file_should_not_be_removed_by_a_failed_create() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.tmp");
        fs::write(&path, "theirs").unwrap();
        assert!(write_synced(&path, b"x").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"theirs");
    }

    #[test]
    fn sequential_saves_should_leave_no_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), "a@b.com", &[]).unwrap();
        save(dir.path(), "a@b.com", &[sample("/a", "u")]).unwrap();
        let leftovers = fs::read_dir(dir.path())
            .unwrap()
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn created_directory_and_file_should_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("data");
        save(&nested, "a@b.com", &[]).unwrap();
        let directory_mode = fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
        let file_mode = fs::metadata(file_path(&nested, "a@b.com"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(directory_mode, 0o700);
        assert_eq!(file_mode, 0o600);
    }

    #[test]
    fn non_utf8_path_should_return_clear_error() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let mut repository = sample("/a", "u");
        repository.path = PathBuf::from(std::ffi::OsStr::from_bytes(b"/bad\xff"));
        let error = save(dir.path(), "a@b.com", &[repository]).unwrap_err();
        assert_eq!(error, "A repository path is not valid UTF-8");
    }

    #[test]
    fn blocked_directory_should_return_short_error() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        fs::write(&blocker, "x").unwrap();
        let error = save(&blocker.join("a").join("b"), "a@b.com", &[]).unwrap_err();
        assert_eq!(error, "Could not create the folder for saved repositories");
    }

    #[test]
    fn data_directory_from_should_append_application_support_path() {
        assert_eq!(
            data_directory_from(Some(Path::new("/Users/x"))),
            Some(PathBuf::from(
                "/Users/x/Library/Application Support/provenance"
            ))
        );
        assert_eq!(data_directory_from(None), None);
    }

    #[test]
    fn different_emails_should_not_mix() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), "a@b.com", &[sample("/a", "u")]).unwrap();
        save(dir.path(), "c@d.com", &[sample("/c", "u")]).unwrap();
        assert_eq!(
            load(dir.path(), "a@b.com").repositories[0].path,
            PathBuf::from("/a")
        );
        assert_eq!(
            load(dir.path(), "c@d.com").repositories[0].path,
            PathBuf::from("/c")
        );
    }

    #[test]
    fn emails_differing_by_case_should_share_a_file() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), "A@B.com", &[sample("/a", "u")]).unwrap();
        assert_eq!(load(dir.path(), "a@b.COM").repositories.len(), 1);
        assert_eq!(
            file_path(dir.path(), "A@B.com"),
            file_path(dir.path(), "a@b.com")
        );
    }

    #[test]
    fn empty_email_should_still_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), "", &[sample("/a", "u")]).unwrap();
        assert_eq!(load(dir.path(), "").repositories.len(), 1);
    }

    #[test]
    fn file_name_should_not_contain_raw_email_or_separators() {
        let name = file_path(Path::new("/d"), "../evil/@x.com");
        let file = name.file_name().unwrap().to_string_lossy().into_owned();
        assert!(!file.contains('/') && !file.contains('@') && !file.contains(".."));
        assert_eq!(name.parent(), Some(Path::new("/d")));
    }

    #[test]
    fn stale_temp_file_should_be_skipped_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let stale = temp_path(dir.path(), std::process::id(), 100);
        fs::write(&stale, "partial{").unwrap();
        assert_eq!(load(dir.path(), "a@b.com"), Loaded::default());
        save_with_counter(dir.path(), "a@b.com", &[sample("/a", "u")], 100).unwrap();
        assert_eq!(load(dir.path(), "a@b.com").repositories.len(), 1);
        assert_eq!(fs::read(&stale).unwrap(), b"partial{");
    }

    #[test]
    fn save_should_fail_when_every_temp_name_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        for attempt in 0..TEMPORARY_ATTEMPTS {
            fs::write(
                temp_path(dir.path(), std::process::id(), 200 + attempt),
                "x",
            )
            .unwrap();
        }
        assert!(save_with_counter(dir.path(), "a@b.com", &[], 200).is_err());
    }

    #[test]
    fn failed_rename_should_remove_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(file_path(dir.path(), "a@b.com")).unwrap();
        assert!(save_with_counter(dir.path(), "a@b.com", &[], 300).is_err());
        assert!(!temp_path(dir.path(), std::process::id(), 300).exists());
    }

    #[test]
    fn exhausted_backup_names_should_not_overwrite_or_rename() {
        let dir = tempfile::tempdir().unwrap();
        let target = file_path(dir.path(), "a@b.com");
        fs::write(&target, "current{").unwrap();
        fs::write(backup_path(&target, 0), "b0").unwrap();
        fs::write(backup_path(&target, 1), "b1").unwrap();
        let loaded = quarantine_with_limit(&target, "is damaged", 2);
        assert!(loaded.warning.unwrap().contains("could not be backed up"));
        assert_eq!(fs::read(&target).unwrap(), b"current{");
        assert_eq!(fs::read(backup_path(&target, 0)).unwrap(), b"b0");
        assert_eq!(fs::read(backup_path(&target, 1)).unwrap(), b"b1");
    }

    #[test]
    fn save_should_create_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("x").join("y");
        save(&nested, "a@b.com", &[]).unwrap();
        assert!(nested.is_dir());
    }

    #[test]
    fn save_should_return_short_error_when_directory_cannot_be_created() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        fs::write(&blocker, "x").unwrap();
        let error = save(&blocker.join("sub"), "a@b.com", &[]).unwrap_err();
        assert!(!error.is_empty() && !error.contains(blocker.to_str().unwrap()));
    }

    #[test]
    fn save_should_redact_credentials_in_remote_url() {
        let dir = tempfile::tempdir().unwrap();
        save(
            dir.path(),
            "a@b.com",
            &[sample("/a", "https://user:tok3n@h.com/x.git")],
        )
        .unwrap();
        let raw = fs::read_to_string(file_path(dir.path(), "a@b.com")).unwrap();
        assert!(!raw.contains("tok3n") && !raw.contains("user:"));
        assert!(raw.contains("h.com/x.git"));
    }

    #[test]
    fn save_should_write_versioned_format() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), "a@b.com", &[]).unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(file_path(dir.path(), "a@b.com")).unwrap()).unwrap();
        assert_eq!(value["version"], 1);
        assert!(value["repositories"].is_array());
    }
}
