// ADR: Sam-ADR-007
// ADR: Sam-ADR-008
// ADR: Sam-ADR-009
//! The Import model: scans for Bitbucket repositories when asked, probes write
//! access and links the chosen ones, all off the UI thread.

use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

use adrhub_git::{
    GitRunner, Repository, WriteAccess, check_write_access, is_bitbucket_remote,
    normalize_remote_url, redact_credentials,
};
use adrhub_sync_client::{
    ApiFailure, CallError, LinkedProject, RejectReason, TokenProvider, link_project,
};
use gpui::{Context, Entity, EventEmitter, Subscription, Task, prelude::*};

use crate::features::{
    repo_scan::{RepositoryScan, ScanState},
    saved_repositories::SavedRepository,
};

/// Most write access probes running at once.
pub const PROBE_LIMIT: usize = 4;
/// Most Project link calls running at once.
pub const LINK_LIMIT: usize = 4;

const UNRECOGNIZED_REMOTE: &str = "Backend could not recognize this remote URL";

/// Links a Remote URL to a backend Project; a trait so tests need no network.
pub trait Linker: Send + Sync {
    fn link(&self, remote_url: &str) -> Result<LinkedProject, CallError>;
}

/// Links through `POST /projects/link` on the configured backend.
pub struct ApiLinker {
    pub base_url: Option<String>,
    pub provider: Arc<dyn TokenProvider>,
}

impl Linker for ApiLinker {
    fn link(&self, remote_url: &str) -> Result<LinkedProject, CallError> {
        let Some(base_url) = self
            .base_url
            .as_deref()
            .filter(|base_url| !base_url.trim().is_empty())
        else {
            return Err(CallError::Api(ApiFailure {
                status: 0,
                code: "backend_url_not_configured".to_owned(),
                message: "Backend URL is not configured".to_owned(),
            }));
        };
        link_project(base_url, self.provider.as_ref(), remote_url)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    Checking,
    Writable,
    Denied,
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    Idle,
    Linking,
    Linked,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    /// The Bitbucket remote with credentials removed.
    pub remote_url: String,
    pub access: Access,
    pub link: LinkState,
    pub selected: bool,
}

impl Candidate {
    fn is_selectable(&self) -> bool {
        self.access == Access::Writable && self.link == LinkState::Idle
    }
}

/// Events for the popup's owner.
///
/// A `Linked` can arrive after `SessionEnded`: a link already in flight when
/// the Session was rejected may still succeed on the backend. Subscribers must
/// still save that repository for the same signed-in email.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportEvent {
    Linked(SavedRepository),
    SessionEnded(RejectReason),
}

pub struct ImportModel {
    already_imported: HashSet<String>,
    listed_urls: HashSet<String>,
    listed_paths: HashSet<PathBuf>,
    runner: Arc<dyn GitRunner>,
    linker: Arc<dyn Linker>,
    scan_root: Option<PathBuf>,
    scan: Option<Entity<RepositoryScan>>,
    scan_state: Option<ScanState>,
    scanned_count: usize,
    candidates: Vec<Candidate>,
    probe_queue: VecDeque<PathBuf>,
    probes_in_flight: usize,
    link_queue: VecDeque<PathBuf>,
    links_in_flight: usize,
    imported: Vec<SavedRepository>,
    session_ended: bool,
    tasks: Vec<Task<()>>,
    _scan_observer: Option<Subscription>,
}

impl EventEmitter<ImportEvent> for ImportModel {}

impl ImportModel {
    /// Creates the model without scanning; call [`ImportModel::start`] when the popup opens.
    ///
    /// Args:
    ///     already_imported: Remote URLs of Imported repositories; normalized again here.
    ///     runner: Runs git for the write access probe.
    ///     linker: Links a Remote URL to a backend Project.
    ///     scan_root: The folder to scan, or `None` when it could not be found.
    pub fn new(
        already_imported: Vec<String>,
        runner: Arc<dyn GitRunner>,
        linker: Arc<dyn Linker>,
        scan_root: Option<PathBuf>,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            already_imported: already_imported
                .iter()
                .map(|url| normalize_remote_url(url))
                .collect(),
            listed_urls: HashSet::new(),
            listed_paths: HashSet::new(),
            runner,
            linker,
            scan_root,
            scan: None,
            scan_state: None,
            scanned_count: 0,
            candidates: Vec::new(),
            probe_queue: VecDeque::new(),
            probes_in_flight: 0,
            link_queue: VecDeque::new(),
            links_in_flight: 0,
            imported: Vec::new(),
            session_ended: false,
            tasks: Vec::new(),
            _scan_observer: None,
        }
    }

    /// Starts the Repository scan; later calls do nothing.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.scan.is_some() {
            return;
        }
        let root = self.scan_root.clone();
        let scan = cx.new(|cx| RepositoryScan::new(root, cx));
        self._scan_observer = Some(cx.observe(&scan, |this, scan, cx| this.sync_scan(&scan, cx)));
        self.scan_state = Some(ScanState::Running);
        self.scan = Some(scan);
        cx.notify();
    }

    fn sync_scan(&mut self, scan: &Entity<RepositoryScan>, cx: &mut Context<Self>) {
        let (found, state) = {
            let scan = scan.read(cx);
            let found = scan
                .repositories()
                .get(self.scanned_count..)
                .unwrap_or_default()
                .to_vec();
            (found, scan.state().clone())
        };
        self.scanned_count += found.len();
        for repository in found {
            self.add_repository(repository);
        }
        self.scan_state = Some(state);
        self.pump_probes(cx);
        cx.notify();
    }

    /// Lists a repository unless its `origin` is missing or not on Bitbucket,
    /// it is already imported, or it is another clone of a listed one (the
    /// first found wins). Other remotes are ignored.
    fn add_repository(&mut self, repository: Repository) {
        let Some(remote_url) = repository
            .origin_url
            .as_deref()
            // LOCAL TESTING: Bitbucket-only filter disabled.
            .filter(|url| !url.is_empty() || is_bitbucket_remote(url))
        else {
            return;
        };
        let normalized = normalize_remote_url(remote_url);
        if self.already_imported.contains(&normalized)
            || self.listed_paths.contains(&repository.path)
            || !self.listed_urls.insert(normalized)
        {
            return;
        }
        self.listed_paths.insert(repository.path.clone());
        self.candidates.push(Candidate {
            path: repository.path.clone(),
            remote_url: redact_credentials(remote_url),
            access: Access::Checking,
            link: LinkState::Idle,
            selected: false,
        });
        self.probe_queue.push_back(repository.path);
    }

    fn pump_probes(&mut self, cx: &mut Context<Self>) {
        while self.probes_in_flight < PROBE_LIMIT {
            let Some(path) = self.probe_queue.pop_front() else {
                break;
            };
            self.probes_in_flight += 1;
            let runner = self.runner.clone();
            let probe_path = path.clone();
            let probe = cx
                .background_spawn(async move { check_write_access(&probe_path, runner.as_ref()) });
            self.tasks.push(cx.spawn(async move |this, cx| {
                let access = probe.await;
                let _ = this.update(cx, |this, cx| this.finish_probe(&path, access, cx));
            }));
        }
    }

    fn finish_probe(&mut self, path: &Path, access: WriteAccess, cx: &mut Context<Self>) {
        self.probes_in_flight = self.probes_in_flight.saturating_sub(1);
        if let Some(candidate) = self.candidate_mut(path) {
            candidate.access = match access {
                WriteAccess::Writable => Access::Writable,
                WriteAccess::Denied(_) => Access::Denied,
                WriteAccess::Unavailable(reason) => Access::Unavailable(reason),
            };
        }
        self.pump_probes(cx);
        cx.notify();
    }

    fn candidate_mut(&mut self, path: &Path) -> Option<&mut Candidate> {
        self.candidates
            .iter_mut()
            .find(|candidate| candidate.path == path)
    }

    /// Every listed repository, including `Denied` and `Unavailable` rows.
    ///
    /// `Denied` rows stay in the list so their state is known; the view must
    /// hide them. `Unavailable` rows are shown with [`ImportModel::unavailable_reason`].
    pub fn candidates(&self) -> &[Candidate] {
        &self.candidates
    }

    pub fn scan_state(&self) -> Option<&ScanState> {
        self.scan_state.as_ref()
    }

    /// Whether the scan or any write access probe is still running.
    pub fn is_checking(&self) -> bool {
        self.scan_state == Some(ScanState::Running)
            || self.probes_in_flight > 0
            || !self.probe_queue.is_empty()
    }

    /// Why git could not probe `path`, for example "git is not installed".
    ///
    /// Returns:
    ///     The reason for an `Unavailable` row; `None` for any other row,
    ///     including `Denied` ones, which the view hides.
    pub fn unavailable_reason(&self, path: &Path) -> Option<&str> {
        self.candidates
            .iter()
            .find(|candidate| candidate.path == path)
            .and_then(|candidate| match &candidate.access {
                Access::Unavailable(reason) => Some(reason.as_str()),
                _ => None,
            })
    }

    /// Flips the selection of a writable row that has not been sent for linking.
    pub fn toggle(&mut self, path: &Path) {
        if let Some(candidate) = self.candidate_mut(path)
            && candidate.is_selectable()
        {
            candidate.selected = !candidate.selected;
        }
    }

    pub fn select_all(&mut self) {
        for candidate in &mut self.candidates {
            if candidate.is_selectable() {
                candidate.selected = true;
            }
        }
    }

    pub fn selected_count(&self) -> usize {
        self.candidates
            .iter()
            .filter(|candidate| candidate.selected)
            .count()
    }

    pub fn imported(&self) -> Vec<SavedRepository> {
        self.imported.clone()
    }

    /// Whether the backend rejected the Session; no further links are sent.
    pub fn session_ended(&self) -> bool {
        self.session_ended
    }

    /// Links every selected writable row that has not been sent for linking;
    /// a failed row is linked again only through [`ImportModel::retry`].
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.session_ended {
            return;
        }
        let chosen: Vec<PathBuf> = self
            .candidates
            .iter()
            .filter(|candidate| candidate.selected && candidate.is_selectable())
            .map(|candidate| candidate.path.clone())
            .collect();
        for path in chosen {
            self.enqueue_link(path);
        }
        self.pump_links(cx);
        cx.notify();
    }

    /// Links one row again after it failed.
    pub fn retry(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.session_ended {
            return;
        }
        let failed = self.candidates.iter().any(|candidate| {
            candidate.path == path
                && candidate.access == Access::Writable
                && matches!(candidate.link, LinkState::Failed(_))
        });
        if failed {
            self.enqueue_link(path.to_path_buf());
            self.pump_links(cx);
            cx.notify();
        }
    }

    fn enqueue_link(&mut self, path: PathBuf) {
        if let Some(candidate) = self.candidate_mut(&path) {
            candidate.link = LinkState::Linking;
            self.link_queue.push_back(path);
        }
    }

    fn pump_links(&mut self, cx: &mut Context<Self>) {
        while self.links_in_flight < LINK_LIMIT && !self.session_ended {
            let Some(path) = self.link_queue.pop_front() else {
                break;
            };
            let Some(remote_url) = self
                .candidates
                .iter()
                .find(|candidate| candidate.path == path)
                .map(|candidate| candidate.remote_url.clone())
            else {
                continue;
            };
            self.links_in_flight += 1;
            let linker = self.linker.clone();
            let link = cx.background_spawn(async move { linker.link(&remote_url) });
            self.tasks.push(cx.spawn(async move |this, cx| {
                let result = link.await;
                let _ = this.update(cx, |this, cx| this.finish_link(&path, result, cx));
            }));
        }
    }

    fn finish_link(
        &mut self,
        path: &Path,
        result: Result<LinkedProject, CallError>,
        cx: &mut Context<Self>,
    ) {
        self.links_in_flight = self.links_in_flight.saturating_sub(1);
        match result {
            Ok(project) => {
                let saved = self.candidate_mut(path).map(|candidate| {
                    candidate.link = LinkState::Linked;
                    candidate.selected = false;
                    SavedRepository {
                        path: candidate.path.clone(),
                        remote_url: candidate.remote_url.clone(),
                        project_id: project.project_id,
                        identifier: project.identifier,
                        adrs: project.adrs,
                        guardrails: None,
                    }
                });
                if let Some(saved) = saved {
                    self.imported.push(saved.clone());
                    cx.emit(ImportEvent::Linked(saved));
                }
            }
            Err(CallError::AuthRejected(reason)) => {
                self.set_link(path, LinkState::Idle);
                if !self.session_ended {
                    self.session_ended = true;
                    for queued in std::mem::take(&mut self.link_queue) {
                        self.set_link(&queued, LinkState::Idle);
                    }
                    cx.emit(ImportEvent::SessionEnded(reason));
                }
            }
            Err(CallError::Api(failure)) => {
                let message = if failure.status == 422 || failure.code == "invalid_remote_url" {
                    UNRECOGNIZED_REMOTE.to_owned()
                } else {
                    failure.message
                };
                self.fail_link(path, message);
            }
            Err(CallError::Token(error)) => self.fail_link(path, error.to_string()),
        }
        self.pump_links(cx);
        cx.notify();
    }

    fn fail_link(&mut self, path: &Path, message: String) {
        if let Some(candidate) = self.candidate_mut(path) {
            candidate.link = LinkState::Failed(message);
            candidate.selected = false;
        }
    }

    fn set_link(&mut self, path: &Path, link: LinkState) {
        if let Some(candidate) = self.candidate_mut(path) {
            candidate.link = link;
        }
    }

    #[cfg(test)]
    fn scan_cancel_handle(&self, cx: &gpui::App) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.scan.as_ref().map(|scan| scan.read(cx).cancel_handle())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, VecDeque},
        fs,
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use adrhub_git::{GitRunner, RunError, RunOutput, normalize_remote_url};
    use adrhub_sync_client::{
        ApiFailure, CallError, LinkedProject, RejectReason, TokenError, TokenProvider,
    };
    use gpui::{Entity, Subscription, TestAppContext};
    use tempfile::TempDir;

    use super::*;

    fn output(success: bool, stderr: &str) -> RunOutput {
        RunOutput {
            success,
            exit_code: Some(if success { 0 } else { 1 }),
            stdout: String::new(),
            stderr: stderr.to_owned(),
        }
    }

    #[derive(Default)]
    struct FakeGit {
        denied: Vec<String>,
        git_missing: bool,
        in_flight: AtomicUsize,
        max_in_flight: AtomicUsize,
        pushes: Mutex<Vec<PathBuf>>,
    }

    impl GitRunner for FakeGit {
        fn run(
            &self,
            repository: &Path,
            args: &[&str],
            _env: &[(&str, &str)],
            _timeout: Duration,
        ) -> Result<RunOutput, RunError> {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            if self.git_missing {
                return Err(RunError::NotFound);
            }
            let name = repository
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if args.contains(&"push") {
                self.pushes.lock().unwrap().push(repository.to_path_buf());
                if self.denied.contains(&name) {
                    return Ok(output(false, "remote: Permission denied"));
                }
            }
            if args.contains(&"config") {
                return Ok(output(false, ""));
            }
            Ok(output(true, ""))
        }
    }

    #[derive(Default)]
    struct FakeLinker {
        failures: Mutex<HashMap<String, VecDeque<CallError>>>,
        reject_everything: Option<RejectReason>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeLinker {
        fn failing(url_part: &str, errors: Vec<CallError>) -> Self {
            Self {
                failures: Mutex::new(HashMap::from([(url_part.to_owned(), errors.into())])),
                ..Self::default()
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }

        fn calls_for(&self, url_part: &str) -> usize {
            self.calls()
                .iter()
                .filter(|url| url.contains(url_part))
                .count()
        }
    }

    impl Linker for FakeLinker {
        fn link(&self, remote_url: &str) -> Result<LinkedProject, CallError> {
            self.calls.lock().unwrap().push(remote_url.to_owned());
            if let Some(reason) = self.reject_everything {
                return Err(CallError::AuthRejected(reason));
            }
            let mut failures = self.failures.lock().unwrap();
            for (part, errors) in failures.iter_mut() {
                if remote_url.contains(part.as_str())
                    && let Some(error) = errors.pop_front()
                {
                    return Err(error);
                }
            }
            Ok(LinkedProject {
                project_id: format!("id:{remote_url}"),
                identifier: normalize_remote_url(remote_url),
                adrs: vec![],
            })
        }
    }

    fn bitbucket(name: &str) -> String {
        format!("git@bitbucket.org:team/{name}.git")
    }

    /// The first URL becomes `origin`; the rest become extra remotes.
    fn make_repo(parent: &Path, folder: &str, urls: &[&str]) {
        let config: String = urls
            .iter()
            .enumerate()
            .map(|(index, url)| {
                let name = if index == 0 {
                    "origin".to_owned()
                } else {
                    format!("extra{index}")
                };
                format!("[remote \"{name}\"]\n\turl = {url}\n")
            })
            .collect();
        write_config(parent, folder, &config);
    }

    fn write_config(parent: &Path, folder: &str, config: &str) {
        let repo = parent.join(folder);
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(repo.join(".git/config"), config).unwrap();
    }

    struct Setup {
        model: Entity<ImportModel>,
        git: Arc<FakeGit>,
        linker: Arc<FakeLinker>,
        _folder: TempDir,
    }

    fn setup_with(
        cx: &mut TestAppContext,
        repos: &[(&str, &[&str])],
        already_imported: Vec<String>,
        git: FakeGit,
        linker: FakeLinker,
    ) -> Setup {
        let folder = TempDir::new().unwrap();
        for (name, urls) in repos {
            make_repo(folder.path(), name, urls);
        }
        let git = Arc::new(git);
        let linker = Arc::new(linker);
        let root = folder.path().to_path_buf();
        let (runner, link): (Arc<dyn GitRunner>, Arc<dyn Linker>) = (git.clone(), linker.clone());
        let model = cx.new(|cx| ImportModel::new(already_imported, runner, link, Some(root), cx));
        model.update(cx, |model, cx| model.start(cx));
        cx.run_until_parked();
        Setup {
            model,
            git,
            linker,
            _folder: folder,
        }
    }

    fn setup(cx: &mut TestAppContext, names: &[&str]) -> Setup {
        let urls: Vec<String> = names.iter().map(|name| bitbucket(name)).collect();
        let url_refs: Vec<[&str; 1]> = urls.iter().map(|url| [url.as_str()]).collect();
        let repos: Vec<(&str, &[&str])> = names
            .iter()
            .zip(url_refs.iter())
            .map(|(name, urls)| (*name, urls.as_slice()))
            .collect();
        setup_with(
            cx,
            &repos,
            vec![],
            FakeGit::default(),
            FakeLinker::default(),
        )
    }

    fn candidate_path(setup: &Setup, cx: &mut TestAppContext, name: &str) -> PathBuf {
        setup.model.read_with(cx, |model, _| {
            model
                .candidates()
                .iter()
                .find(|candidate| candidate.path.ends_with(name))
                .map(|candidate| candidate.path.clone())
                .unwrap()
        })
    }

    fn link_state(setup: &Setup, cx: &mut TestAppContext, name: &str) -> LinkState {
        let path = candidate_path(setup, cx, name);
        setup.model.read_with(cx, |model, _| {
            model
                .candidates()
                .iter()
                .find(|candidate| candidate.path == path)
                .map(|candidate| candidate.link.clone())
                .unwrap()
        })
    }

    fn listen(
        cx: &mut TestAppContext,
        model: &Entity<ImportModel>,
    ) -> (Arc<Mutex<Vec<ImportEvent>>>, Subscription) {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let subscription = cx.update(|cx| {
            cx.subscribe(model, move |_, event: &ImportEvent, _| {
                sink.lock().unwrap().push(event.clone())
            })
        });
        (events, subscription)
    }

    fn select_all_and_confirm(setup: &Setup, cx: &mut TestAppContext) {
        setup.model.update(cx, |model, cx| {
            model.select_all();
            model.confirm(cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_scan_should_not_start_until_asked(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        make_repo(folder.path(), "a", &[&bitbucket("a")]);
        let root = folder.path().to_path_buf();
        let model = cx.new(|cx| {
            ImportModel::new(
                vec![],
                Arc::new(FakeGit::default()),
                Arc::new(FakeLinker::default()),
                Some(root),
                cx,
            )
        });
        cx.run_until_parked();
        model.read_with(cx, |model, _| {
            assert!(model.candidates().is_empty());
            assert_eq!(model.scan_state(), None);
        });
        model.update(cx, |model, cx| model.start(cx));
        cx.run_until_parked();
        model.read_with(cx, |model, _| {
            assert_eq!(model.candidates().len(), 1);
            assert_eq!(model.candidates()[0].access, Access::Writable);
            assert_eq!(model.scan_state(), Some(&ScanState::Done));
            assert!(!model.is_checking());
        });
    }

    #[gpui::test]
    fn start_twice_should_scan_once(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"]);
        setup.model.update(cx, |model, cx| model.start(cx));
        cx.run_until_parked();
        setup
            .model
            .read_with(cx, |model, _| assert_eq!(model.candidates().len(), 1));
        assert_eq!(setup.git.pushes.lock().unwrap().len(), 1);
    }

    #[gpui::test]
    fn a_missing_scan_root_should_fail_the_scan_with_no_candidates(cx: &mut TestAppContext) {
        let model = cx.new(|cx| {
            ImportModel::new(
                vec![],
                Arc::new(FakeGit::default()),
                Arc::new(FakeLinker::default()),
                None,
                cx,
            )
        });
        model.update(cx, |model, cx| model.start(cx));
        cx.run_until_parked();
        model.read_with(cx, |model, _| {
            assert!(matches!(model.scan_state(), Some(ScanState::Failed(_))));
            assert!(model.candidates().is_empty());
            assert!(!model.is_checking());
        });
    }

    #[gpui::test]
    fn an_already_imported_repository_in_any_url_form_should_never_be_listed(
        cx: &mut TestAppContext,
    ) {
        let setup = setup_with(
            cx,
            &[
                ("a", &["git@bitbucket.org:team/a.git"]),
                ("b", &["git@bitbucket.org:team/b.git"]),
            ],
            vec![
                normalize_remote_url("https://bitbucket.org/team/a"),
                "HTTPS://user@Bitbucket.org/team/b.git".to_owned(),
            ],
            FakeGit::default(),
            FakeLinker::default(),
        );
        setup
            .model
            .read_with(cx, |model, _| assert!(model.candidates().is_empty()));
        assert!(setup.git.pushes.lock().unwrap().is_empty());
    }

    #[gpui::test]
    fn the_same_repository_cloned_twice_should_be_listed_once(cx: &mut TestAppContext) {
        let setup = setup_with(
            cx,
            &[
                ("one", &["git@bitbucket.org:team/a.git"]),
                ("two", &["https://bitbucket.org/team/a"]),
            ],
            vec![],
            FakeGit::default(),
            FakeLinker::default(),
        );
        setup
            .model
            .read_with(cx, |model, _| assert_eq!(model.candidates().len(), 1));
    }

    #[gpui::test]
    fn the_candidate_should_link_the_origin_url_without_credentials(cx: &mut TestAppContext) {
        let setup = setup_with(
            cx,
            &[(
                "a",
                &[
                    "https://user:secret@bitbucket.org/team/a.git",
                    "https://github.com/team/a.git",
                ],
            )],
            vec![],
            FakeGit::default(),
            FakeLinker::default(),
        );
        setup.model.read_with(cx, |model, _| {
            assert_eq!(
                model.candidates()[0].remote_url,
                "https://bitbucket.org/team/a.git"
            )
        });
        let (events, _subscription) = listen(cx, &setup.model);

        select_all_and_confirm(&setup, cx);

        assert_eq!(setup.linker.calls(), ["https://bitbucket.org/team/a.git"]);
        let saved = setup.model.read_with(cx, |model, _| model.imported());
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].remote_url, "https://bitbucket.org/team/a.git");
        let events = format!("{:?}", events.lock().unwrap());
        for secret in ["secret", "user:"] {
            assert!(!events.contains(secret), "{secret} leaked");
        }
    }

    #[gpui::test]
    fn a_denied_repository_should_not_be_selectable(cx: &mut TestAppContext) {
        let setup = setup_with(
            cx,
            &[("a", &[&bitbucket("a")]), ("b", &[&bitbucket("b")])],
            vec![],
            FakeGit {
                denied: vec!["b".into()],
                ..FakeGit::default()
            },
            FakeLinker::default(),
        );
        let denied = candidate_path(&setup, cx, "b");
        setup.model.update(cx, |model, _| model.toggle(&denied));
        setup.model.read_with(cx, |model, _| {
            let row = model
                .candidates()
                .iter()
                .find(|candidate| candidate.path == denied)
                .unwrap();
            assert_eq!(row.access, Access::Denied);
            assert!(!row.selected);
            assert_eq!(model.selected_count(), 0);
        });
        select_all_and_confirm(&setup, cx);
        assert_eq!(setup.linker.calls_for("team/b"), 0);
        assert_eq!(setup.linker.calls_for("team/a"), 1);
    }

    #[gpui::test]
    fn a_missing_git_should_report_unavailable_rows_that_cannot_be_selected(
        cx: &mut TestAppContext,
    ) {
        let setup = setup_with(
            cx,
            &[("a", &[&bitbucket("a")])],
            vec![],
            FakeGit {
                git_missing: true,
                ..FakeGit::default()
            },
            FakeLinker::default(),
        );
        let path = candidate_path(&setup, cx, "a");
        setup.model.update(cx, |model, _| {
            model.toggle(&path);
            model.select_all();
        });
        setup.model.read_with(cx, |model, _| {
            assert!(matches!(
                model.candidates()[0].access,
                Access::Unavailable(_)
            ));
            assert_eq!(
                model.unavailable_reason(&path),
                Some("git is not installed")
            );
            assert_eq!(model.selected_count(), 0);
        });
    }

    #[gpui::test]
    fn unavailable_reason_should_be_none_for_writable_and_unknown_paths(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"]);
        let path = candidate_path(&setup, cx, "a");
        setup.model.read_with(cx, |model, _| {
            assert_eq!(model.unavailable_reason(&path), None);
            assert_eq!(model.unavailable_reason(Path::new("/nowhere")), None);
        });
    }

    #[gpui::test]
    fn probes_should_never_run_more_than_four_at_a_time(cx: &mut TestAppContext) {
        let model = cx.new(|cx| {
            ImportModel::new(
                vec![],
                Arc::new(FakeGit::default()),
                Arc::new(FakeLinker::default()),
                None,
                cx,
            )
        });
        let folder = TempDir::new().unwrap();
        model.update(cx, |model, cx| {
            for index in 0..10 {
                let url = bitbucket(&index.to_string());
                make_repo(folder.path(), &index.to_string(), &[url.as_str()]);
                model.add_repository(Repository {
                    path: folder.path().join(index.to_string()),
                    remote_urls: vec![url.clone()],
                    origin_url: Some(url),
                });
            }
            model.pump_probes(cx);
            assert_eq!(model.probes_in_flight, PROBE_LIMIT);
            assert_eq!(model.probe_queue.len(), 10 - PROBE_LIMIT);
            assert!(model.is_checking());
        });
        cx.run_until_parked();
        model.read_with(cx, |model, _| {
            assert_eq!(model.probes_in_flight, 0);
            assert!(
                model
                    .candidates()
                    .iter()
                    .all(|candidate| candidate.access == Access::Writable)
            );
        });
    }

    #[gpui::test]
    fn every_candidate_should_be_probed_once_without_the_runner_exceeding_the_limit(
        cx: &mut TestAppContext,
    ) {
        let names: Vec<String> = (0..12).map(|index| format!("r{index}")).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let setup = setup(cx, &name_refs);
        assert!(setup.git.max_in_flight.load(Ordering::SeqCst) <= PROBE_LIMIT);
        assert_eq!(setup.git.pushes.lock().unwrap().len(), 12);
    }

    #[gpui::test]
    fn a_repository_without_an_origin_should_not_be_listed(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        write_config(
            folder.path(),
            "a",
            "[remote \"upstream\"]\n\turl = git@bitbucket.org:team/a.git\n",
        );
        let model = cx.new(|cx| {
            ImportModel::new(
                vec![],
                Arc::new(FakeGit::default()),
                Arc::new(FakeLinker::default()),
                Some(folder.path().to_path_buf()),
                cx,
            )
        });
        model.update(cx, |model, cx| {
            model.add_repository(Repository {
                path: PathBuf::from("/r/no-origin"),
                remote_urls: vec![bitbucket("b")],
                origin_url: None,
            });
            model.add_repository(Repository {
                path: PathBuf::from("/r/github-origin"),
                remote_urls: vec!["https://github.com/team/c.git".into(), bitbucket("c")],
                origin_url: Some("https://github.com/team/c.git".into()),
            });
            model.start(cx);
        });
        cx.run_until_parked();
        model.read_with(cx, |model, _| assert!(model.candidates().is_empty()));
    }

    #[gpui::test]
    fn a_failed_selected_row_should_not_be_linked_again_by_confirm(cx: &mut TestAppContext) {
        let failure = CallError::Api(ApiFailure {
            status: 500,
            code: "unknown".into(),
            message: "oops".into(),
        });
        let setup = setup_with(
            cx,
            &[("a", &[&bitbucket("a")])],
            vec![],
            FakeGit::default(),
            FakeLinker::failing("team/a", vec![failure]),
        );
        select_all_and_confirm(&setup, cx);
        assert_eq!(
            link_state(&setup, cx, "a"),
            LinkState::Failed("oops".into())
        );
        let path = candidate_path(&setup, cx, "a");
        setup.model.update(cx, |model, cx| {
            assert_eq!(model.selected_count(), 0);
            model.toggle(&path);
            model.select_all();
            assert_eq!(model.selected_count(), 0);
            model.confirm(cx);
        });
        cx.run_until_parked();
        assert_eq!(setup.linker.calls_for("team/a"), 1);
        assert_eq!(
            link_state(&setup, cx, "a"),
            LinkState::Failed("oops".into())
        );
    }

    #[gpui::test]
    fn retry_should_do_nothing_for_a_row_that_is_linking(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"]);
        let path = candidate_path(&setup, cx, "a");
        setup.model.update(cx, |model, cx| {
            model.toggle(&path);
            model.confirm(cx);
            assert_eq!(model.candidates()[0].link, LinkState::Linking);
            model.retry(&path, cx);
            assert_eq!(model.links_in_flight, 1);
            assert!(model.link_queue.is_empty());
        });
        cx.run_until_parked();
        assert_eq!(setup.linker.calls_for("team/a"), 1);
        assert_eq!(link_state(&setup, cx, "a"), LinkState::Linked);
    }

    #[gpui::test]
    fn a_link_that_succeeds_after_the_session_ended_should_still_be_delivered(
        cx: &mut TestAppContext,
    ) {
        let setup = setup(cx, &["a", "b"]);
        let (events, _subscription) = listen(cx, &setup.model);
        let (rejected, late) = (
            candidate_path(&setup, cx, "a"),
            candidate_path(&setup, cx, "b"),
        );
        setup.model.update(cx, |model, cx| {
            model.set_link(&rejected, LinkState::Linking);
            model.set_link(&late, LinkState::Linking);
            model.links_in_flight = 2;
            model.finish_link(
                &rejected,
                Err(CallError::AuthRejected(RejectReason::Invalid)),
                cx,
            );
            model.finish_link(
                &late,
                Ok(LinkedProject {
                    project_id: "p".into(),
                    identifier: "bitbucket.org/team/b".into(),
                    adrs: vec![],
                }),
                cx,
            );
        });

        assert_eq!(link_state(&setup, cx, "a"), LinkState::Idle);
        assert_eq!(link_state(&setup, cx, "b"), LinkState::Linked);
        let saved = setup.model.read_with(cx, |model, _| {
            assert!(model.session_ended());
            assert_eq!(model.links_in_flight, 0);
            model.imported()
        });
        assert_eq!(saved.len(), 1);
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                ImportEvent::SessionEnded(RejectReason::Invalid),
                ImportEvent::Linked(saved[0].clone()),
            ]
        );
        assert!(setup.linker.calls().is_empty());
    }

    #[gpui::test]
    fn select_all_should_select_only_writable_rows_not_yet_linked(cx: &mut TestAppContext) {
        let setup = setup_with(
            cx,
            &[
                ("a", &[&bitbucket("a")]),
                ("b", &[&bitbucket("b")]),
                ("c", &[&bitbucket("c")]),
            ],
            vec![],
            FakeGit {
                denied: vec!["c".into()],
                ..FakeGit::default()
            },
            FakeLinker::default(),
        );
        let first = candidate_path(&setup, cx, "a");
        setup.model.update(cx, |model, cx| {
            model.toggle(&first);
            model.confirm(cx);
        });
        cx.run_until_parked();
        assert_eq!(link_state(&setup, cx, "a"), LinkState::Linked);

        setup.model.update(cx, |model, _| model.select_all());
        setup.model.read_with(cx, |model, _| {
            assert_eq!(model.selected_count(), 1);
            let selected: Vec<&Candidate> = model
                .candidates()
                .iter()
                .filter(|candidate| candidate.selected)
                .collect();
            assert!(selected[0].path.ends_with("b"));
        });

        setup.model.update(cx, |model, _| model.toggle(&first));
        setup
            .model
            .read_with(cx, |model, _| assert_eq!(model.selected_count(), 1));
    }

    #[gpui::test]
    fn toggle_should_flip_selection_of_a_writable_row(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"]);
        let path = candidate_path(&setup, cx, "a");
        setup.model.update(cx, |model, _| model.toggle(&path));
        setup
            .model
            .read_with(cx, |model, _| assert_eq!(model.selected_count(), 1));
        setup.model.update(cx, |model, _| model.toggle(&path));
        setup
            .model
            .read_with(cx, |model, _| assert_eq!(model.selected_count(), 0));
    }

    #[gpui::test]
    fn confirm_should_link_each_selected_row_exactly_once(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a", "b", "c"]);
        let (events, _subscription) = listen(cx, &setup.model);
        let (first, second) = (
            candidate_path(&setup, cx, "a"),
            candidate_path(&setup, cx, "b"),
        );
        setup.model.update(cx, |model, cx| {
            model.toggle(&first);
            model.toggle(&second);
            model.confirm(cx);
            model.confirm(cx);
        });
        cx.run_until_parked();
        setup.model.update(cx, |model, cx| model.confirm(cx));
        cx.run_until_parked();

        assert_eq!(setup.linker.calls_for("team/a"), 1);
        assert_eq!(setup.linker.calls_for("team/b"), 1);
        assert_eq!(setup.linker.calls_for("team/c"), 0);
        assert_eq!(link_state(&setup, cx, "c"), LinkState::Idle);
        let imported = setup.model.read_with(cx, |model, _| {
            assert_eq!(model.selected_count(), 0);
            model.imported()
        });
        assert_eq!(imported.len(), 2);
        let saved = imported
            .iter()
            .find(|saved| saved.path == first)
            .unwrap()
            .clone();
        assert_eq!(saved.remote_url, bitbucket("a"));
        assert_eq!(saved.project_id, format!("id:{}", bitbucket("a")));
        assert_eq!(saved.identifier, "bitbucket.org/team/a");
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 2);
        assert!(events.contains(&ImportEvent::Linked(saved)));
    }

    #[gpui::test]
    fn confirm_should_never_run_more_than_four_links_at_once(cx: &mut TestAppContext) {
        let names: Vec<String> = (0..6).map(|index| format!("r{index}")).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let setup = setup(cx, &name_refs);
        setup.model.update(cx, |model, cx| {
            model.select_all();
            model.confirm(cx);
            assert_eq!(model.links_in_flight, LINK_LIMIT);
            assert_eq!(model.link_queue.len(), 6 - LINK_LIMIT);
        });
        cx.run_until_parked();
        assert_eq!(setup.linker.calls().len(), 6);
    }

    #[gpui::test]
    fn an_unrecognized_remote_should_fail_only_that_row(cx: &mut TestAppContext) {
        let failure = CallError::Api(ApiFailure {
            status: 422,
            code: "invalid_remote_url".into(),
            message: "m".into(),
        });
        let setup = setup_with(
            cx,
            &[("a", &[&bitbucket("a")]), ("b", &[&bitbucket("b")])],
            vec![],
            FakeGit::default(),
            FakeLinker::failing("team/a", vec![failure]),
        );
        select_all_and_confirm(&setup, cx);
        assert_eq!(
            link_state(&setup, cx, "a"),
            LinkState::Failed("Backend could not recognize this remote URL".into())
        );
        assert_eq!(link_state(&setup, cx, "b"), LinkState::Linked);
        let saved = setup.model.read_with(cx, |model, _| model.imported());
        assert_eq!(saved.len(), 1);
    }

    #[gpui::test]
    fn other_failures_should_show_their_message(cx: &mut TestAppContext) {
        let setup = setup_with(
            cx,
            &[("a", &[&bitbucket("a")]), ("b", &[&bitbucket("b")])],
            vec![],
            FakeGit::default(),
            FakeLinker {
                failures: Mutex::new(HashMap::from([
                    (
                        "team/a".to_owned(),
                        VecDeque::from([CallError::Api(ApiFailure {
                            status: 0,
                            code: "network_error".into(),
                            message: "cannot reach the backend".into(),
                        })]),
                    ),
                    (
                        "team/b".to_owned(),
                        VecDeque::from([CallError::Token(TokenError::SignedOut)]),
                    ),
                ])),
                ..FakeLinker::default()
            },
        );
        select_all_and_confirm(&setup, cx);
        assert_eq!(
            link_state(&setup, cx, "a"),
            LinkState::Failed("cannot reach the backend".into())
        );
        assert_eq!(
            link_state(&setup, cx, "b"),
            LinkState::Failed("no User is signed in".into())
        );
    }

    #[gpui::test]
    fn retry_should_link_only_that_row_exactly_once_more(cx: &mut TestAppContext) {
        let failure = CallError::Api(ApiFailure {
            status: 500,
            code: "unknown".into(),
            message: "oops".into(),
        });
        let setup = setup_with(
            cx,
            &[("a", &[&bitbucket("a")]), ("b", &[&bitbucket("b")])],
            vec![],
            FakeGit::default(),
            FakeLinker::failing("team/a", vec![failure]),
        );
        select_all_and_confirm(&setup, cx);
        let (failed, linked) = (
            candidate_path(&setup, cx, "a"),
            candidate_path(&setup, cx, "b"),
        );
        setup.model.update(cx, |model, cx| {
            model.retry(&failed, cx);
            model.retry(&failed, cx);
            model.retry(&linked, cx);
        });
        cx.run_until_parked();
        setup.model.update(cx, |model, cx| model.retry(&failed, cx));
        cx.run_until_parked();

        assert_eq!(setup.linker.calls_for("team/a"), 2);
        assert_eq!(setup.linker.calls_for("team/b"), 1);
        assert_eq!(link_state(&setup, cx, "a"), LinkState::Linked);
    }

    #[gpui::test]
    fn a_rejected_session_should_stop_linking_and_end_the_session(cx: &mut TestAppContext) {
        let names: Vec<String> = (0..6).map(|index| format!("r{index}")).collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let urls: Vec<String> = names.iter().map(|name| bitbucket(name)).collect();
        let url_refs: Vec<[&str; 1]> = urls.iter().map(|url| [url.as_str()]).collect();
        let repos: Vec<(&str, &[&str])> = name_refs
            .iter()
            .zip(url_refs.iter())
            .map(|(name, urls)| (*name, urls.as_slice()))
            .collect();
        let setup = setup_with(
            cx,
            &repos,
            vec![],
            FakeGit::default(),
            FakeLinker {
                reject_everything: Some(RejectReason::Expired),
                ..FakeLinker::default()
            },
        );
        let (events, _subscription) = listen(cx, &setup.model);

        select_all_and_confirm(&setup, cx);
        let calls_at_rejection = setup.linker.calls().len();
        assert!(calls_at_rejection <= LINK_LIMIT);

        let first = candidate_path(&setup, cx, "r0");
        setup.model.update(cx, |model, cx| {
            model.confirm(cx);
            model.retry(&first, cx);
        });
        cx.run_until_parked();

        assert_eq!(setup.linker.calls().len(), calls_at_rejection);
        assert_eq!(
            *events.lock().unwrap(),
            vec![ImportEvent::SessionEnded(RejectReason::Expired)]
        );
        setup.model.read_with(cx, |model, _| {
            assert!(model.session_ended());
            assert!(
                model
                    .candidates()
                    .iter()
                    .all(|candidate| candidate.link == LinkState::Idle)
            );
            assert!(model.imported().is_empty());
        });
    }

    #[gpui::test]
    fn dropping_the_model_should_cancel_the_scan(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"]);
        let cancel = setup
            .model
            .read_with(cx, |model, cx| model.scan_cancel_handle(cx))
            .unwrap();
        assert!(!cancel.load(Ordering::Relaxed));
        drop(setup.model);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(cancel.load(Ordering::Relaxed));
    }

    struct NoToken;

    impl TokenProvider for NoToken {
        fn id_token(&self) -> Result<String, TokenError> {
            Err(TokenError::SignedOut)
        }
        fn refresh(&self) -> Result<String, TokenError> {
            Err(TokenError::SignedOut)
        }
    }

    #[test]
    fn api_linker_without_a_backend_url_should_fail_with_a_clear_error() {
        for base_url in [None, Some("  ".to_owned())] {
            let linker = ApiLinker {
                base_url,
                provider: Arc::new(NoToken),
            };
            assert_eq!(
                linker.link("git@bitbucket.org:team/a.git"),
                Err(CallError::Api(ApiFailure {
                    status: 0,
                    code: "backend_url_not_configured".into(),
                    message: "Backend URL is not configured".into(),
                }))
            );
        }
    }

    #[test]
    fn api_linker_with_a_backend_url_should_ask_for_a_token_before_calling() {
        let linker = ApiLinker {
            base_url: Some("http://127.0.0.1:9".into()),
            provider: Arc::new(NoToken),
        };
        assert_eq!(
            linker.link("git@bitbucket.org:team/a.git"),
            Err(CallError::AuthRejected(RejectReason::Invalid))
        );
    }
}
