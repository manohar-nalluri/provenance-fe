// ADR: Sam-ADR-003
//! The Repository scan: runs on a background executor and streams each
//! Repository to whoever observes it, so no screen has to wait for the end.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use adrhub_git::{Repository, ScanOptions, scan};
use gpui::{Context, Task, prelude::*};

/// Repositories found before the Main window opens while the scan continues.
pub const FIRST_BATCH: usize = 10;

const NO_HOME_FOLDER: &str = "Could not find your home folder";

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ScanState {
    Running,
    Done,
    Failed(String),
}

pub(crate) enum ScanMessage {
    Found(Repository),
    Done { unreadable_folders: usize },
}

pub struct RepositoryScan {
    repositories: Vec<Repository>,
    unreadable_folders: usize,
    state: ScanState,
    cancel: Arc<AtomicBool>,
    _scan: Option<Task<()>>,
    _listener: Task<()>,
}

impl RepositoryScan {
    /// Starts scanning in the background.
    ///
    /// Args:
    ///     root: The folder to scan, or `None` when it could not be found.
    pub fn new(root: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let Some(root) = root else {
            let listener = cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.state = ScanState::Failed(NO_HOME_FOLDER.to_owned());
                    cx.notify();
                });
            });
            return Self::with_tasks(None, listener, Arc::new(AtomicBool::new(false)));
        };

        let (sender, receiver) = async_channel::unbounded();
        let options = ScanOptions::default();
        let cancel = options.cancel.clone();
        let scan_task = cx.background_spawn(async move {
            let summary = scan(&root, &options, &mut |repository| {
                let _ = sender.try_send(ScanMessage::Found(repository.clone()));
            });
            let _ = sender.try_send(ScanMessage::Done {
                unreadable_folders: summary.unreadable_folders,
            });
        });
        let listener = cx.spawn(async move |this, cx| {
            while let Ok(message) = receiver.recv().await {
                if this.update(cx, |this, cx| this.apply(message, cx)).is_err() {
                    break;
                }
            }
        });
        Self::with_tasks(Some(scan_task), listener, cancel)
    }

    fn with_tasks(scan: Option<Task<()>>, listener: Task<()>, cancel: Arc<AtomicBool>) -> Self {
        Self {
            repositories: Vec::new(),
            unreadable_folders: 0,
            state: ScanState::Running,
            cancel,
            _scan: scan,
            _listener: listener,
        }
    }

    pub(crate) fn apply(&mut self, message: ScanMessage, cx: &mut Context<Self>) {
        match message {
            ScanMessage::Found(repository) => self.repositories.push(repository),
            ScanMessage::Done { unreadable_folders } => {
                self.unreadable_folders = unreadable_folders;
                self.state = ScanState::Done;
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    fn cancel_handle(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }

    pub fn repositories(&self) -> &[Repository] {
        &self.repositories
    }

    pub fn unreadable_folders(&self) -> usize {
        self.unreadable_folders
    }

    pub fn state(&self) -> &ScanState {
        &self.state
    }

    /// Present tense while scanning, past tense once done.
    pub fn label(&self) -> String {
        let found = self.repositories.len();
        match &self.state {
            ScanState::Running => format!("Scanning repositories… {found} found"),
            ScanState::Done if found == 1 => "Found 1 repository".to_owned(),
            ScanState::Done => format!("Found {found} repositories"),
            ScanState::Failed(message) => message.clone(),
        }
    }

    /// Whether the Main window can open: the First batch is in, or the scan has ended.
    pub fn is_ready(&self) -> bool {
        self.state != ScanState::Running || self.repositories.len() >= FIRST_BATCH
    }
}

/// Dropping the scan (for example on sign-out) stops the background walk.
impl Drop for RepositoryScan {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use gpui::TestAppContext;
    use tempfile::TempDir;

    use super::*;

    fn make_repo(parent: &Path, name: &str, config: &str) {
        let repo = parent.join(name);
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/config"), config).unwrap();
    }

    fn repository(name: &str) -> Repository {
        Repository {
            path: PathBuf::from(format!("/r/{name}")),
            remote_urls: vec!["u".into()],
        }
    }

    fn idle_scan(cx: &mut TestAppContext) -> (gpui::Entity<RepositoryScan>, TempDir) {
        let folder = TempDir::new().unwrap();
        let path = folder.path().to_path_buf();
        (cx.new(|cx| RepositoryScan::new(Some(path), cx)), folder)
    }

    #[gpui::test]
    fn scan_should_finish_with_only_repos_that_have_remotes(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        make_repo(folder.path(), "a", "[remote \"o\"]\n\turl = u1\n");
        make_repo(folder.path(), "b", "[remote \"o\"]\n\turl = u2\n");
        make_repo(folder.path(), "local-only", "[core]\n");
        let path = folder.path().to_path_buf();
        let scan = cx.new(|cx| RepositoryScan::new(Some(path), cx));

        cx.run_until_parked();

        scan.read_with(cx, |scan, _| {
            assert_eq!(scan.state(), &ScanState::Done);
            assert_eq!(scan.repositories().len(), 2);
            assert_eq!(scan.label(), "Found 2 repositories");
        });
    }

    #[gpui::test]
    fn apply_should_stream_repositories_and_show_a_live_count(cx: &mut TestAppContext) {
        let (scan, _folder) = idle_scan(cx);
        scan.update(cx, |scan, cx| {
            scan.apply(ScanMessage::Found(repository("a")), cx);
            scan.apply(ScanMessage::Found(repository("b")), cx);
        });
        scan.read_with(cx, |scan, _| {
            assert_eq!(scan.state(), &ScanState::Running);
            assert_eq!(scan.label(), "Scanning repositories… 2 found");
            assert!(!scan.is_ready());
        });
    }

    #[gpui::test]
    fn is_ready_should_be_true_once_the_first_batch_is_found_while_still_scanning(
        cx: &mut TestAppContext,
    ) {
        let (scan, _folder) = idle_scan(cx);
        scan.update(cx, |scan, cx| {
            for index in 0..FIRST_BATCH - 1 {
                scan.apply(ScanMessage::Found(repository(&index.to_string())), cx);
            }
        });
        scan.read_with(cx, |scan, _| assert!(!scan.is_ready()));
        scan.update(cx, |scan, cx| {
            scan.apply(ScanMessage::Found(repository("last")), cx)
        });
        scan.read_with(cx, |scan, _| {
            assert!(scan.is_ready());
            assert_eq!(scan.state(), &ScanState::Running);
        });
    }

    #[gpui::test]
    fn is_ready_should_be_true_when_done_with_fewer_than_a_batch(cx: &mut TestAppContext) {
        let (scan, _folder) = idle_scan(cx);
        scan.update(cx, |scan, cx| {
            scan.apply(
                ScanMessage::Done {
                    unreadable_folders: 3,
                },
                cx,
            )
        });
        scan.read_with(cx, |scan, _| {
            assert!(scan.is_ready());
            assert_eq!(scan.unreadable_folders(), 3);
            assert_eq!(scan.label(), "Found 0 repositories");
        });
    }

    #[gpui::test]
    fn label_should_use_singular_for_one_repository(cx: &mut TestAppContext) {
        let (scan, _folder) = idle_scan(cx);
        scan.update(cx, |scan, cx| {
            scan.apply(ScanMessage::Found(repository("a")), cx);
            scan.apply(
                ScanMessage::Done {
                    unreadable_folders: 0,
                },
                cx,
            );
        });
        scan.read_with(cx, |scan, _| assert_eq!(scan.label(), "Found 1 repository"));
    }

    #[gpui::test]
    fn scan_without_a_root_should_fail_with_a_message_and_be_ready(cx: &mut TestAppContext) {
        let scan = cx.new(|cx| RepositoryScan::new(None, cx));
        cx.run_until_parked();
        scan.read_with(cx, |scan, _| {
            assert!(matches!(scan.state(), ScanState::Failed(_)));
            assert!(scan.is_ready());
            assert!(scan.repositories().is_empty());
        });
    }

    #[gpui::test]
    fn dropping_the_scan_should_let_the_background_work_end_without_panicking(
        cx: &mut TestAppContext,
    ) {
        let folder = TempDir::new().unwrap();
        make_repo(folder.path(), "a", "[remote \"o\"]\n\turl = u1\n");
        let path = folder.path().to_path_buf();
        let scan = cx.new(|cx| RepositoryScan::new(Some(path), cx));
        drop(scan);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dropping_the_scan_should_tell_the_background_walk_to_stop(cx: &mut TestAppContext) {
        let (scan, _folder) = idle_scan(cx);
        let cancel = scan.read_with(cx, |scan, _| scan.cancel_handle());
        assert!(!cancel.load(std::sync::atomic::Ordering::Relaxed));
        drop(scan);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    }
}
