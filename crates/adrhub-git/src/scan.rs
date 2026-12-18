// ADR: Sam-ADR-002
// ADR: Sam-ADR-006
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    config::{parse_remote_urls_by_name, redact_credentials},
    remote::is_bitbucket_remote,
};

/// Largest `.git/config` read; a bigger one is skipped as unreadable.
pub(crate) const CONFIG_SIZE_LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub path: PathBuf,
    pub remote_urls: Vec<String>,
    /// Redacted `url` of the `origin` remote, the first when it lists several.
    pub origin_url: Option<String>,
}

pub struct ScanOptions {
    /// Folder names skipped at any depth.
    pub skip_anywhere: Vec<String>,
    /// Folder names skipped only directly under the scan root.
    pub skip_at_root: Vec<String>,
    /// Skip every folder whose name starts with a dot (tool caches and clones).
    pub skip_hidden_folders: bool,
    /// Drop repositories whose `origin` remote is not on Bitbucket.
    pub keep_only_bitbucket: bool,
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
            keep_only_bitbucket: false, // LOCAL TESTING: was true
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
                record_repository(&folder, options.keep_only_bitbucket, &mut summary, on_found);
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

/// Reads `<folder>/.git/config` only when it is a regular file of at most
/// [`CONFIG_SIZE_LIMIT`] bytes, so a symlink, FIFO or device cannot hang or
/// exhaust the scan.
pub(crate) fn read_git_config(folder: &Path) -> io::Result<String> {
    let path = folder.join(".git/config");
    if !fs::symlink_metadata(&path)?.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "config is not a regular file",
        ));
    }
    let mut text = String::new();
    File::open(&path)?
        .take(CONFIG_SIZE_LIMIT + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > CONFIG_SIZE_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "config is too large",
        ));
    }
    Ok(text)
}

fn record_repository(
    folder: &Path,
    keep_only_bitbucket: bool,
    summary: &mut ScanSummary,
    on_found: &mut dyn FnMut(&Repository),
) {
    let Ok(config) = read_git_config(folder) else {
        summary.unreadable_folders += 1;
        return;
    };
    let named_urls = parse_remote_urls_by_name(&config);
    if named_urls.is_empty() {
        return;
    }
    let origin_url = named_urls
        .iter()
        .find(|(name, _)| name == "origin")
        .map(|(_, url)| redact_credentials(url));
    if keep_only_bitbucket && !origin_url.as_deref().is_some_and(is_bitbucket_remote) {
        return;
    }
    let remote_urls = named_urls
        .iter()
        .map(|(_, url)| redact_credentials(url))
        .collect();
    let repository = Repository {
        path: folder.to_path_buf(),
        remote_urls,
        origin_url,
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

    fn unfiltered() -> ScanOptions {
        ScanOptions {
            keep_only_bitbucket: false,
            ..ScanOptions::default()
        }
    }

    fn found(root: &Path) -> Vec<Repository> {
        let mut summary = scan(root, &unfiltered(), &mut |_| {});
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
                remote_urls: vec!["https://h/app.git".into()],
                origin_url: Some("https://h/app.git".into()),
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
        let summary = scan(root.path(), &unfiltered(), &mut |_| {});
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(summary.unreadable_folders, 1);
        assert_eq!(summary.repositories.len(), 1);
    }

    fn make_git_folder(root: &Path, name: &str) -> std::path::PathBuf {
        let git_folder = root.join(name).join(".git");
        fs::create_dir_all(&git_folder).unwrap();
        git_folder
    }

    #[test]
    fn scan_should_skip_a_repo_whose_config_is_a_symlink() {
        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let target = outside.path().join("config");
        fs::write(&target, with_remote("u")).unwrap();
        symlink(
            &target,
            make_git_folder(root.path(), "linked").join("config"),
        )
        .unwrap();
        symlink(
            "/dev/zero",
            make_git_folder(root.path(), "zero").join("config"),
        )
        .unwrap();
        let summary = scan(root.path(), &unfiltered(), &mut |_| {});
        assert!(summary.repositories.is_empty());
        assert_eq!(summary.unreadable_folders, 2);
    }

    #[test]
    fn scan_should_skip_a_fifo_config_without_blocking() {
        let root = TempDir::new().unwrap();
        let fifo = make_git_folder(root.path(), "fifo").join("config");
        let status = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(status.success());
        make_repo(root.path(), "ok", &with_remote("u"));
        let scanned_root = root.path().to_path_buf();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let summary = scan(&scanned_root, &unfiltered(), &mut |_| {});
            let _ = sender.send(summary);
        });
        let summary = receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("scan blocked on a FIFO config");
        assert_eq!(summary.repositories.len(), 1);
        assert_eq!(summary.unreadable_folders, 1);
    }

    #[test]
    fn scan_should_skip_a_config_larger_than_the_limit() {
        let root = TempDir::new().unwrap();
        let mut oversized = with_remote("u");
        oversized.push_str(&"#".repeat(CONFIG_SIZE_LIMIT as usize));
        make_repo(root.path(), "huge", &oversized);
        let mut at_limit = with_remote("u");
        at_limit.push_str(&"#".repeat(CONFIG_SIZE_LIMIT as usize - at_limit.len()));
        make_repo(root.path(), "fits", &at_limit);
        let summary = scan(root.path(), &unfiltered(), &mut |_| {});
        assert_eq!(summary.repositories.len(), 1);
        assert!(summary.repositories[0].path.ends_with("fits"));
        assert_eq!(summary.unreadable_folders, 1);
    }

    #[test]
    fn scan_should_report_each_repo_through_callback_as_found() {
        let root = TempDir::new().unwrap();
        make_repo(root.path(), "a", &with_remote("u"));
        make_repo(root.path(), "b", &with_remote("u"));
        let mut seen = 0;
        let summary = scan(root.path(), &unfiltered(), &mut |_| seen += 1);
        assert_eq!(seen, 2);
        assert_eq!(summary.repositories.len(), 2);
    }

    #[test]
    fn scan_of_missing_root_should_count_it_unreadable() {
        let summary = scan(
            Path::new("/definitely/not/here"),
            &unfiltered(),
            &mut |_| {},
        );
        assert_eq!(summary.unreadable_folders, 1);
        assert!(summary.repositories.is_empty());
    }

    #[test]
    fn scan_should_stop_early_when_cancelled() {
        let root = TempDir::new().unwrap();
        make_repo(root.path(), "a", &with_remote("u"));
        let options = unfiltered();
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
            ..unfiltered()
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
        let summary = scan(root.path(), &unfiltered(), &mut |repository| {
            seen.extend(repository.remote_urls.clone());
        });
        assert_eq!(seen, ["https://host.com/x.git"]);
        assert_eq!(
            summary.repositories[0].remote_urls,
            ["https://host.com/x.git"]
        );
    }

    fn scan_mixed_remotes(options: &ScanOptions) -> Vec<Repository> {
        let root = TempDir::new().unwrap();
        make_repo(
            root.path(),
            "bb",
            &with_remote("git@bitbucket.org:acme/app.git"),
        );
        make_repo(
            root.path(),
            "gh",
            &with_remote("https://github.com/acme/bitbucket-tools.git"),
        );
        scan(root.path(), options, &mut |_| {}).repositories
    }

    #[test]
    fn scan_should_keep_only_bitbucket_repos_by_default() {
        let repos = scan_mixed_remotes(&ScanOptions::default());
        assert_eq!(repos.len(), 1);
        assert!(repos[0].path.ends_with("bb"));
    }

    #[test]
    fn scan_should_keep_all_repos_when_filter_is_off() {
        assert_eq!(scan_mixed_remotes(&unfiltered()).len(), 2);
    }

    #[test]
    fn scan_should_not_report_filtered_repo_through_callback() {
        let root = TempDir::new().unwrap();
        make_repo(
            root.path(),
            "gh",
            &with_remote("https://github.com/a/b.git"),
        );
        let mut seen = 0;
        scan(root.path(), &ScanOptions::default(), &mut |_| seen += 1);
        assert_eq!(seen, 0);
    }

    #[test]
    fn scan_should_drop_repo_without_remotes_whether_filter_is_on_or_off() {
        let root = TempDir::new().unwrap();
        make_repo(root.path(), "local", "[core]\n\tbare = false\n");
        for options in [ScanOptions::default(), unfiltered()] {
            let summary = scan(root.path(), &options, &mut |_| {});
            assert!(summary.repositories.is_empty());
        }
    }

    const BITBUCKET_ORIGIN: &str = "[remote \"origin\"]\n\turl = https://me:tok@bitbucket.org/acme/app.git\n[remote \"mirror\"]\n\turl = https://github.com/acme/app.git\n";
    const GITHUB_ORIGIN: &str = "[remote \"origin\"]\n\turl = https://github.com/acme/app.git\n[remote \"upstream\"]\n\turl = git@bitbucket.org:acme/app.git\n";

    fn scan_one(config: &str, options: &ScanOptions) -> Vec<Repository> {
        let root = TempDir::new().unwrap();
        make_repo(root.path(), "app", config);
        scan(root.path(), options, &mut |_| {}).repositories
    }

    #[test]
    fn scan_should_keep_repo_whose_origin_is_bitbucket_and_record_redacted_origin() {
        let repos = scan_one(BITBUCKET_ORIGIN, &ScanOptions::default());
        assert_eq!(repos.len(), 1);
        assert_eq!(
            repos[0].origin_url.as_deref(),
            Some("https://bitbucket.org/acme/app.git")
        );
        assert_eq!(repos[0].remote_urls.len(), 2);
    }

    #[test]
    fn scan_should_drop_repo_with_bitbucket_non_origin_remote_only() {
        assert!(scan_one(GITHUB_ORIGIN, &ScanOptions::default()).is_empty());
    }

    #[test]
    fn scan_should_keep_such_repo_when_filter_is_off() {
        let repos = scan_one(GITHUB_ORIGIN, &unfiltered());
        assert_eq!(repos.len(), 1);
        assert_eq!(
            repos[0].origin_url.as_deref(),
            Some("https://github.com/acme/app.git")
        );
        assert_eq!(repos[0].remote_urls.len(), 2);
    }

    #[test]
    fn scan_should_drop_repo_without_origin_when_filter_is_on() {
        let config = "[remote \"upstream\"]\n\turl = git@bitbucket.org:acme/app.git\n";
        assert!(scan_one(config, &ScanOptions::default()).is_empty());
        let repos = scan_one(config, &unfiltered());
        assert_eq!(repos[0].origin_url, None);
    }

    #[test]
    fn scan_should_not_treat_differently_cased_remote_name_as_origin() {
        let config = "[remote \"Origin\"]\n\turl = git@bitbucket.org:acme/app.git\n";
        assert!(scan_one(config, &ScanOptions::default()).is_empty());
    }

    #[test]
    fn scan_should_use_first_url_line_of_origin() {
        let config = "[remote \"origin\"]\n\turl = git@bitbucket.org:acme/a.git\n\turl = https://github.com/acme/b.git\n";
        let repos = scan_one(config, &ScanOptions::default());
        assert_eq!(
            repos[0].origin_url.as_deref(),
            Some("git@bitbucket.org:acme/a.git")
        );
    }
}
