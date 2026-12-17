// ADR: Sam-ADR-002
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::config::{parse_remote_urls, redact_credentials};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub path: PathBuf,
    pub remote_urls: Vec<String>,
}

pub struct ScanOptions {
    /// Folder names skipped at any depth.
    pub skip_anywhere: Vec<String>,
    /// Folder names skipped only directly under the scan root.
    pub skip_at_root: Vec<String>,
    /// Skip every folder whose name starts with a dot (tool caches and clones).
    pub skip_hidden_folders: bool,
    /// Set to `true` from another thread to make the scan return early.
    pub cancel: Arc<AtomicBool>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        let names = |names: [&str; 2]| names.map(str::to_owned).to_vec();
        Self {
            skip_anywhere: names(["node_modules", "target"]),
            skip_at_root: names(["Library", ".Trash"]),
            skip_hidden_folders: true,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScanSummary {
    pub repositories: Vec<Repository>,
    pub unreadable_folders: usize,
}

/// Finds git repositories with at least one remote under `root`.
///
/// Symlinks are not followed, hidden folders are skipped by default, and a
/// found repository is not searched further.
/// A `.git` file (worktree or submodule) or a symlinked `.git` skips that
/// folder without counting it.
///
/// Args:
///     root: Folder to search.
///     options: Folder names to skip.
///     on_found: Called once per repository as soon as it is found.
///
/// Returns:
///     The repositories found and how many folders could not be read.
pub fn scan(
    root: &Path,
    options: &ScanOptions,
    on_found: &mut dyn FnMut(&Repository),
) -> ScanSummary {
    let mut summary = ScanSummary {
        repositories: Vec::new(),
        unreadable_folders: 0,
    };
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        if options.cancel.load(Ordering::Relaxed) {
            break;
        }
        match fs::symlink_metadata(folder.join(".git")) {
            Ok(git) if git.is_dir() => {
                record_repository(&folder, &mut summary, on_found);
                continue;
            }
            Ok(_) => continue,
            Err(_) => {}
        }
        let Ok(entries) = fs::read_dir(&folder) else {
            summary.unreadable_folders += 1;
            continue;
        };
        let at_root = folder == root;
        for entry in entries.flatten() {
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let name = entry.file_name().to_string_lossy().into_owned();
            let skipped = options.skip_anywhere.contains(&name)
                || (at_root && options.skip_at_root.contains(&name))
                || (options.skip_hidden_folders && name.starts_with('.'));
            if is_folder && !skipped {
                pending.push(entry.path());
            }
        }
    }
    summary
}

fn record_repository(
    folder: &Path,
    summary: &mut ScanSummary,
    on_found: &mut dyn FnMut(&Repository),
) {
    let Ok(config) = fs::read_to_string(folder.join(".git/config")) else {
        summary.unreadable_folders += 1;
        return;
    };
    let remote_urls: Vec<String> = parse_remote_urls(&config)
        .iter()
        .map(|url| redact_credentials(url))
        .collect();
    if remote_urls.is_empty() {
        return;
    }
    let repository = Repository {
        path: folder.to_path_buf(),
        remote_urls,
    };
    on_found(&repository);
    summary.repositories.push(repository);
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::Path,
    };

    use tempfile::TempDir;

    use super::*;

    fn make_repo(parent: &Path, name: &str, config: &str) -> std::path::PathBuf {
        let repo = parent.join(name);
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/config"), config).unwrap();
        repo
    }

    fn with_remote(url: &str) -> String {
        format!("[remote \"origin\"]\n\turl = {url}\n")
    }

    fn found(root: &Path) -> Vec<Repository> {
        let mut summary = scan(root, &ScanOptions::default(), &mut |_| {});
        summary.repositories.sort_by(|a, b| a.path.cmp(&b.path));
        summary.repositories
    }

    #[test]
    fn scan_should_find_repo_with_remote() {
        let root = TempDir::new().unwrap();
        let repo = make_repo(
            &root.path().join("code"),
            "app",
            &with_remote("https://h/app.git"),
        );
        assert_eq!(
            found(root.path()),
            [Repository {
                path: repo,
                remote_urls: vec!["https://h/app.git".into()]
            }]
        );
    }

    #[test]
    fn scan_should_ignore_repo_without_remote() {
        let root = TempDir::new().unwrap();
        make_repo(root.path(), "local-only", "[core]\n\tbare = false\n");
        assert!(found(root.path()).is_empty());
    }

    #[test]
    fn scan_should_keep_all_remote_urls() {
        let root = TempDir::new().unwrap();
        make_repo(
            root.path(),
            "app",
            "[remote \"a\"]\n\turl = u1\n[remote \"b\"]\n\turl = u2\n",
        );
        assert_eq!(found(root.path())[0].remote_urls, ["u1", "u2"]);
    }

    #[test]
    fn scan_should_not_descend_into_found_repo() {
        let root = TempDir::new().unwrap();
        let outer = make_repo(root.path(), "outer", &with_remote("u1"));
        make_repo(&outer, "inner", &with_remote("u2"));
        let repos = found(root.path());
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].path, outer);
    }

    #[test]
    fn scan_should_skip_node_modules_and_target_at_any_depth() {
        let root = TempDir::new().unwrap();
        make_repo(
            &root.path().join("a/node_modules"),
            "dep",
            &with_remote("u"),
        );
        make_repo(&root.path().join("a/b/target"), "built", &with_remote("u"));
        make_repo(&root.path().join("a"), "kept", &with_remote("u"));
        let repos = found(root.path());
        assert_eq!(repos.len(), 1);
        assert!(repos[0].path.ends_with("a/kept"));
    }

    #[test]
    fn scan_should_skip_library_only_at_root() {
        let root = TempDir::new().unwrap();
        make_repo(&root.path().join("Library"), "cached", &with_remote("u"));
        make_repo(&root.path().join("code/Library"), "mine", &with_remote("u"));
        let repos = found(root.path());
        assert_eq!(repos.len(), 1);
        assert!(repos[0].path.ends_with("code/Library/mine"));
    }

    #[test]
    fn scan_should_skip_git_file_worktrees() {
        let root = TempDir::new().unwrap();
        let worktree = root.path().join("wt");
        fs::create_dir_all(&worktree).unwrap();
        fs::write(
            worktree.join(".git"),
            "gitdir: /elsewhere/.git/worktrees/wt\n",
        )
        .unwrap();
        assert!(found(root.path()).is_empty());
    }

    #[test]
    fn scan_should_not_follow_symlinks_and_terminate_on_loops() {
        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        make_repo(outside.path(), "far", &with_remote("u"));
        symlink(outside.path(), root.path().join("link-out")).unwrap();
        fs::create_dir_all(root.path().join("loop")).unwrap();
        symlink(root.path(), root.path().join("loop/back")).unwrap();
        assert!(found(root.path()).is_empty());
    }

    #[test]
    fn scan_should_count_unreadable_folder_and_continue() {
        let root = TempDir::new().unwrap();
        let locked = root.path().join("locked");
        fs::create_dir_all(&locked).unwrap();
        make_repo(root.path(), "ok", &with_remote("u"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let summary = scan(root.path(), &ScanOptions::default(), &mut |_| {});
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(summary.unreadable_folders, 1);
        assert_eq!(summary.repositories.len(), 1);
    }

    #[test]
    fn scan_should_report_each_repo_through_callback_as_found() {
        let root = TempDir::new().unwrap();
        make_repo(root.path(), "a", &with_remote("u"));
        make_repo(root.path(), "b", &with_remote("u"));
        let mut seen = 0;
        let summary = scan(root.path(), &ScanOptions::default(), &mut |_| seen += 1);
        assert_eq!(seen, 2);
        assert_eq!(summary.repositories.len(), 2);
    }

    #[test]
    fn scan_of_missing_root_should_count_it_unreadable() {
        let summary = scan(
            Path::new("/definitely/not/here"),
            &ScanOptions::default(),
            &mut |_| {},
        );
        assert_eq!(summary.unreadable_folders, 1);
        assert!(summary.repositories.is_empty());
    }

    #[test]
    fn scan_should_stop_early_when_cancelled() {
        let root = TempDir::new().unwrap();
        make_repo(root.path(), "a", &with_remote("u"));
        let options = ScanOptions::default();
        options
            .cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let summary = scan(root.path(), &options, &mut |_| {});
        assert!(summary.repositories.is_empty());
    }

    #[test]
    fn scan_should_skip_hidden_folders_at_any_depth() {
        let root = TempDir::new().unwrap();
        make_repo(
            &root.path().join(".cache/pre-commit"),
            "hook",
            &with_remote("u"),
        );
        make_repo(&root.path().join("code/.tools"), "clone", &with_remote("u"));
        make_repo(&root.path().join("code"), "mine", &with_remote("u"));
        let repos = found(root.path());
        assert_eq!(repos.len(), 1);
        assert!(repos[0].path.ends_with("code/mine"));
    }

    #[test]
    fn scan_should_include_hidden_folders_when_asked() {
        let root = TempDir::new().unwrap();
        make_repo(&root.path().join(".dotfiles"), "repo", &with_remote("u"));
        let options = ScanOptions {
            skip_hidden_folders: false,
            ..ScanOptions::default()
        };
        let summary = scan(root.path(), &options, &mut |_| {});
        assert_eq!(summary.repositories.len(), 1);
    }

    #[test]
    fn scan_should_store_remote_urls_without_credentials() {
        let root = TempDir::new().unwrap();
        make_repo(
            root.path(),
            "a",
            &with_remote("https://me:secret@host.com/x.git"),
        );
        let mut seen = Vec::new();
        let summary = scan(root.path(), &ScanOptions::default(), &mut |repository| {
            seen.extend(repository.remote_urls.clone());
        });
        assert_eq!(seen, ["https://host.com/x.git"]);
        assert_eq!(
            summary.repositories[0].remote_urls,
            ["https://host.com/x.git"]
        );
    }
}
