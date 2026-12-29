// ADR: Sam-ADR-013
// ADR: Sam-ADR-008
// ADR: Sam-ADR-009
// ADR: Sam-ADR-010
// ADR: Sam-ADR-012
//! Process entry: opens the window and decides what it shows from the Session.
//! At launch the Session is restored silently; the sign-in screen appears
//! unless that works.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use adrhub_agent::{Project, ProjectId};
use adrhub_mcp::Choice;
use adrhub_git::{GitRunner, SystemGit, normalize_remote_url, redact_credentials};
use adrhub_sync_client::RejectReason;
use gpui::{
    App, Bounds, ClickEvent, Context, Entity, IntoElement, MouseButton, Render, SharedString,
    Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use gpui_platform::application;

use crate::{
    agent_services::{self, AgentServices, AgentStartFailure},
    features::{
        auth::{Auth, EndReason, LoginView, SessionEvent},
        chat::{self, ChatPane, ChatStore},
        conflicts::{
            AppCardBackend, CardBackend, ConflictResolver, ReconciliationCard,
            UnavailableConflictResolver,
        },
        guardrails::{
            self,
            view::{DialogEvent, GuardrailsDialog},
        },
        home,
        knowledge, mcp_server,
        search::SearchField,
        settings::{self, SettingsDialog},
        menu_bar::{self, login_item},
        repo_import::{
            self, ApiLinker, ImportEvent, ImportModel, ImportView, ImportViewEvent, LinkState, Linker,
        },
        saved_repositories::{self, Loaded, SavedRepository},
        startup::{StartupEvent, StartupView},
        sync::{CycleReport, FAILURE_NOTICE, RealSyncer, SYNC_INTERVAL, Syncer, position},
    },
    theme,
};

const CANNOT_SAVE_NOTICE: &str = "Cannot save repositories on this machine";
const SAVE_BLOCKED_REASON: &str =
    "your saved repositories file could not be backed up, so it is left as it was";
/// Part of the `saved_repositories::load` warning when a damaged file stayed in place.
const BACKUP_FAILED_MARKER: &str = "could not be backed up";
const DISMISS_LABEL: &str = "Dismiss";
/// Folder inside the app data folder that caches Google photos.
const AVATAR_FOLDER: &str = "avatars";
const NOTICE_WIDTH: f32 = 360.0;

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

enum Screen {
    /// Checking the Keychain credential with Google.
    Restoring,
    SignedOut(Entity<LoginView>),
    /// Signed in, loading the saved list before the Main window.
    Starting {
        view: Entity<StartupView>,
        email: SharedString,
    },
    SignedIn {
        email: SharedString,
        /// Path of the Selected repository.
        selected: Option<PathBuf>,
    },
    /// The Keychain could not be opened at all.
    Broken(SharedString),
}

/// Where the saved list of one email may be written.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Storage {
    Ready(PathBuf),
    /// The app data folder cannot be resolved; the list lives in memory only.
    Unavailable,
    /// A damaged file could not be moved aside; writing would destroy it.
    Blocked,
}

/// What the Import popup needs from outside the app; tests swap in fakes.
struct ImportServices {
    runner: Arc<dyn GitRunner>,
    linker: Arc<dyn Linker>,
    syncer: Arc<dyn Syncer>,
    end_session: Arc<dyn Fn(RejectReason) + Send + Sync>,
}

/// One Import model and the email it links for. It outlives its popup while
/// links are in flight, so a late `Linked` is still saved.
struct ImportSession {
    model: Entity<ImportModel>,
    email: SharedString,
    storage: Storage,
    _subscriptions: [Subscription; 2],
}

struct ImportPopup {
    model: Entity<ImportModel>,
    view: Entity<ImportView>,
    _close: Subscription,
}

struct Root {
    auth: Option<Auth>,
    services: Option<ImportServices>,
    screen: Screen,
    /// Folder the Import scan searches: the home folder.
    scan_root: Option<PathBuf>,
    data_directory: Option<PathBuf>,
    saved: Vec<SavedRepository>,
    /// Email the in-memory saved list belongs to.
    saved_owner: Option<SharedString>,
    storage: Storage,
    notices: Vec<SharedString>,
    popup: Option<ImportPopup>,
    /// The Add Guardrails dialog, while open.
    guardrails_dialog: Option<(Entity<GuardrailsDialog>, Subscription)>,
    /// The Settings popup, while open.
    settings: Option<(Entity<SettingsDialog>, Subscription)>,
    imports: Vec<ImportSession>,
    /// Links that finished while the same email's list was still loading.
    pending: Vec<(SharedString, SavedRepository)>,
    syncing: bool,
    /// An Import finished while a Sync ran; run a full pull when it ends.
    resync_full: bool,
    /// Bumped on every sign-out, so a Sync from an earlier Session is ignored.
    sync_generation: u64,
    /// Runs a Sync every `SYNC_INTERVAL` while the Main window is open.
    sync_timer: Option<Task<()>>,
    /// The signed-in User's chat pane; `None` while signed out.
    chat: Option<Entity<ChatPane>>,
    /// Who is signed in, for the profile card; `None` while signed out.
    profile: Option<home::Profile>,
    /// The Selected repository's Reconciliation card; `None` while signed out.
    reconciliation: Option<Entity<ReconciliationCard>>,
    /// Open conflicts per repository, keyed by Remote URL; refreshed after every Sync.
    conflicts: HashMap<String, Vec<home::ConflictRowModel>>,
    /// Ids of the conflicts whose resolution is running.
    resolving: HashSet<String>,
    /// The Selected repository's list tab and opened record.
    list: home::ListState,
    /// The search box above the Selected repository's list; made on first draw.
    search: Option<Entity<SearchField>>,
    /// The read-only MCP server inspector, while it replaces the ADR list.
    mcp: Option<mcp_server::Inspector>,
    /// Each repository's Specs and Glossary, as the last Sync left them.
    knowledge: knowledge::KnowledgeByRepository,
    /// Which list the search box filters, and the dropdown that picks it.
    browser: knowledge::Browser,
}

fn home_folder() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
}

fn backend_url() -> Option<String> {
    Some(crate::constants::BACKEND_URL.to_owned())
}

/// Keeps `selected` while it is still listed, else picks the first repository.
fn selection_after(selected: Option<PathBuf>, saved: &[SavedRepository]) -> Option<PathBuf> {
    selected
        .filter(|path| saved.iter().any(|repository| &repository.path == path))
        .or_else(|| saved.first().map(|repository| repository.path.clone()))
}

/// Appends `repository` unless one with the same normalized Remote URL is listed.
///
/// Returns:
///     Whether the list changed.
fn merge_saved(saved: &mut Vec<SavedRepository>, repository: SavedRepository) -> bool {
    let url = normalize_remote_url(&repository.remote_url);
    if saved
        .iter()
        .any(|existing| normalize_remote_url(&existing.remote_url) == url)
    {
        return false;
    }
    saved.push(repository);
    true
}

fn storage_for(directory: Option<PathBuf>, loaded: &Loaded) -> Storage {
    match directory {
        None => Storage::Unavailable,
        Some(_)
            if loaded
                .warning
                .as_deref()
                .is_some_and(|warning| warning.contains(BACKUP_FAILED_MARKER)) =>
        {
            Storage::Blocked
        }
        Some(directory) => Storage::Ready(directory),
    }
}

fn startup_notices(storage: &Storage, loaded: &Loaded) -> Vec<SharedString> {
    let mut notices: Vec<SharedString> = loaded
        .warning
        .iter()
        .filter(|warning| !warning.trim().is_empty())
        .map(|warning| warning.clone().into())
        .collect();
    if *storage == Storage::Unavailable {
        notices.push(CANNOT_SAVE_NOTICE.into());
    }
    notices
}

fn save_failed_notice(message: &str) -> String {
    format!("Could not save: {message}")
}

/// Writes the list for `email` where `storage` allows.
///
/// Returns:
///     The notice to show when nothing was written.
fn persist(storage: &Storage, email: &str, saved: &[SavedRepository]) -> Result<(), String> {
    match storage {
        Storage::Ready(directory) => saved_repositories::save(directory, email, saved)
            .map_err(|message| save_failed_notice(&message)),
        Storage::Unavailable => Err(CANNOT_SAVE_NOTICE.to_owned()),
        Storage::Blocked => Err(save_failed_notice(SAVE_BLOCKED_REASON)),
    }
}

/// Saves a link for an email whose list is not in memory, merging it into the file.
fn persist_detached(
    storage: &Storage,
    email: &str,
    repository: SavedRepository,
) -> Result<(), String> {
    let Storage::Ready(directory) = storage else {
        return persist(storage, email, &[]);
    };
    let loaded = saved_repositories::load(directory, email);
    let storage = storage_for(Some(directory.clone()), &loaded);
    let mut saved = loaded.repositories;
    if merge_saved(&mut saved, repository) {
        persist(&storage, email, &saved)
    } else {
        Ok(())
    }
}

fn is_linking(model: &ImportModel) -> bool {
    model
        .candidates()
        .iter()
        .any(|candidate| candidate.link == LinkState::Linking)
}

// ADR: Sam-ADR-014
/// The Agent-backed resolver, or one that leaves conflicts open when the Agent did not start.
fn conflict_resolver(cx: &App) -> Arc<dyn ConflictResolver> {
    match cx.try_global::<AgentServices>() {
        Some(services) => services.conflict_resolver.clone(),
        None => Arc::new(UnavailableConflictResolver {
            reason: "the Agent is not available".to_owned(),
        }),
    }
}

impl Root {
    // ADR: Sam-ADR-014
    fn new(cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let auth = match Auth::new(move |event| {
            let _ = tx.try_send(event);
        }) {
            Ok(auth) => auth,
            Err(e) => {
                return Self::with_parts(None, None, Screen::Broken(e.into()), None, None);
            }
        };

        // Session events arrive on arbitrary threads; apply them on the UI thread.
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this.update(cx, |this, cx| this.apply(event, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        let restoring = auth.clone();
        std::thread::spawn(move || restoring.restore());
        let rejecting = auth.clone();
        let services = ImportServices {
            runner: Arc::new(SystemGit),
            linker: Arc::new(ApiLinker {
                base_url: backend_url(),
                provider: auth.token_provider(),
            }),
            syncer: Arc::new(RealSyncer::new(
                backend_url(),
                auth.token_provider(),
                conflict_resolver(cx),
            )),
            end_session: Arc::new(move |reason| {
                let auth = rejecting.clone();
                std::thread::spawn(move || auth.report_rejected(reason));
            }),
        };
        Self::with_parts(
            Some(auth),
            Some(services),
            Screen::Restoring,
            home_folder(),
            saved_repositories::app_data_directory(),
        )
    }

    fn with_parts(
        auth: Option<Auth>,
        services: Option<ImportServices>,
        screen: Screen,
        scan_root: Option<PathBuf>,
        data_directory: Option<PathBuf>,
    ) -> Self {
        Self {
            auth,
            services,
            screen,
            scan_root,
            data_directory,
            saved: Vec::new(),
            saved_owner: None,
            storage: Storage::Unavailable,
            notices: Vec::new(),
            popup: None,
            guardrails_dialog: None,
            settings: None,
            imports: Vec::new(),
            pending: Vec::new(),
            syncing: false,
            resync_full: false,
            sync_generation: 0,
            sync_timer: None,
            chat: None,
            profile: None,
            reconciliation: None,
            conflicts: HashMap::new(),
            resolving: HashSet::new(),
            list: home::ListState::default(),
            search: None,
            mcp: None,
            knowledge: HashMap::new(),
            browser: knowledge::Browser::default(),
        }
    }

    fn apply(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::SignedIn {
                email,
                name,
                picture,
            } => {
                // Signed in through the browser: come back in front of it. The browser
                // also opens provenance://signed-in, which does this reliably in the
                // bundled app; this covers runs outside the bundle.
                if matches!(self.screen, Screen::SignedOut(_)) {
                    cx.activate(true);
                }
                let profile = home::Profile {
                    name,
                    ..home::Profile::new(email)
                };
                self.start_up(profile, picture, cx)
            }
            SessionEvent::SignedOut { reason } => self.show_login(reason, cx),
        }
        cx.notify();
    }

    fn start_up(&mut self, profile: home::Profile, picture: Option<String>, cx: &mut Context<Self>) {
        // A repeated SignedIn must not reload the list or swap the user.
        if matches!(
            self.screen,
            Screen::Starting { .. } | Screen::SignedIn { .. }
        ) {
            return;
        }
        let directory = self.data_directory.clone();
        let user = profile.email.clone();
        let email = SharedString::from(user.clone());
        self.profile = Some(profile);
        self.load_avatar(&user, picture, cx);
        let view = cx.new(|cx| StartupView::new(directory, user, cx));
        cx.subscribe(&view, |this, view, event: &StartupEvent, cx| {
            let StartupEvent::Loaded(loaded) = event;
            this.hand_over(&view, loaded.clone(), cx);
        })
        .detach();
        self.screen = Screen::Starting { view, email };
    }

    /// Downloads the Google photo in the background and hands it to the profile card.
    fn load_avatar(&mut self, email: &str, picture: Option<String>, cx: &mut Context<Self>) {
        let (Some(url), Some(data)) = (picture, self.data_directory.as_ref()) else {
            return;
        };
        let directory = data.join(AVATAR_FOLDER);
        let email = email.to_owned();
        cx.spawn(async move |this, cx| {
            let downloaded = cx
                .background_executor()
                .spawn(async move {
                    home::download_avatar(&directory, &url, home::fetch_over_network)
                })
                .await;
            if let Ok(path) = downloaded {
                this.update(cx, |this, cx| this.apply_avatar(&email, path, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn apply_avatar(&mut self, email: &str, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(profile) = self.profile.as_mut().filter(|profile| profile.email == email) {
            profile.avatar = Some(path);
            cx.notify();
        }
    }

    fn hand_over(&mut self, view: &Entity<StartupView>, loaded: Loaded, cx: &mut Context<Self>) {
        let Screen::Starting {
            view: current,
            email,
        } = &self.screen
        else {
            return;
        };
        if current != view {
            return;
        }
        let email = email.clone();
        self.storage = storage_for(self.data_directory.clone(), &loaded);
        self.notices = startup_notices(&self.storage, &loaded);
        self.saved = loaded.repositories;
        self.saved_owner = Some(email.clone());
        let with_guardrails: Vec<PathBuf> = self
            .saved
            .iter()
            .filter(|r| r.guardrails.is_some())
            .map(|r| r.path.clone())
            .collect();
        for path in with_guardrails {
            self.check_guardrails(&path);
        }
        let (waiting, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(owner, _)| *owner == email);
        self.pending = others;
        let mut changed = false;
        for (_, repository) in waiting {
            changed |= merge_saved(&mut self.saved, repository);
        }
        if changed {
            self.save_saved();
        }
        let selected = selection_after(None, &self.saved);
        let store = self
            .data_directory
            .as_deref()
            .map(|dir| ChatStore::new(dir, &email));
        let agent = match cx.try_global::<AgentServices>() {
            Some(services) => Ok(services.agent.clone()),
            None => Err(cx.try_global::<AgentStartFailure>().map_or_else(
                || "it was not started".to_owned(),
                |failure| failure.0.clone(),
            )),
        };
        self.chat = Some(cx.new(|cx| ChatPane::new(agent, store, cx)));
        let backend = cx.try_global::<AgentServices>().map(|services| {
            Arc::new(AppCardBackend {
                reconciliation: services.reconciliation.clone(),
                gate: services.gate.clone(),
                hub: services.hub.clone(),
                server_url: format!("http://{}/mcp", services.server_addr()),
            }) as Arc<dyn CardBackend>
        });
        self.reconciliation = Some(cx.new(|_| ReconciliationCard::new(backend)));
        self.screen = Screen::SignedIn { email, selected };
        self.sync_chat(cx);
        self.sync_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SYNC_INTERVAL).await;
                if this.update(cx, |this, cx| this.sync_now(cx)).is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn sync_now(&mut self, cx: &mut Context<Self>) {
        self.start_sync(false, cx);
    }

    /// Runs one Sync cycle off the UI thread (fetch, push unsent, pull). `full` ignores the stored
    /// position, so a just-Imported Project is pulled in full. Ignored while a Sync runs; an
    /// Import that arrives meanwhile is remembered.
    fn start_sync(&mut self, full: bool, cx: &mut Context<Self>) {
        let (Some(owner), Some(services)) = (self.saved_owner.clone(), &self.services) else {
            return;
        };
        if self.saved.is_empty() {
            return;
        }
        if self.syncing {
            self.resync_full |= full;
            return;
        }
        let syncer = services.syncer.clone();
        let repositories = self.saved.clone();
        let generation = self.sync_generation;
        let since = if full {
            None
        } else {
            self.data_directory
                .as_deref()
                .and_then(|directory| position::load(directory, &owner))
        };
        let held: Vec<String> = cx
            .try_global::<AgentServices>()
            .map_or_else(Vec::new, |agent| {
                repositories
                    .iter()
                    .filter(|repository| {
                        let project = ProjectId(redact_credentials(&repository.remote_url));
                        agent.gate.holds(&project)
                    })
                    .map(|repository| repository.remote_url.clone())
                    .collect()
            });
        self.syncing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let report = cx
                .background_spawn(async move { syncer.run(&repositories, since.as_deref(), &held) })
                .await;
            this.update(cx, |this, cx| {
                this.finish_sync(owner, generation, report, cx)
            })
            .ok();
        })
        .detach();
    }

    // ADR: Sam-ADR-014
    fn finish_sync(
        &mut self,
        owner: SharedString,
        generation: u64,
        report: CycleReport,
        cx: &mut Context<Self>,
    ) {
        if generation != self.sync_generation {
            return;
        }
        self.syncing = false;
        if self.saved_owner.as_ref() == Some(&owner) {
            let mut changed = false;
            for (remote_url, adrs) in report.summaries {
                if let Some(repository) = self
                    .saved
                    .iter_mut()
                    .find(|repository| repository.remote_url == remote_url)
                    && repository.adrs != adrs
                {
                    repository.adrs = adrs;
                    changed = true;
                }
            }
            if changed {
                self.save_saved();
            }
            for (remote_url, items) in report.knowledge {
                self.knowledge.insert(remote_url, items);
            }
            for (remote_url, rows) in report.conflicts {
                self.conflicts.insert(remote_url, rows);
            }
            if let (Some(synced_at), Some(directory)) = (&report.synced_at, &self.data_directory)
                && let Err(message) = position::save(directory, &owner, synced_at)
            {
                eprintln!("provenance: the sync position was not saved: {message}");
            }
            if let (Some(reason), Some(services)) = (report.rejected, &self.services) {
                (services.end_session)(reason);
            } else if report.failures > 0 {
                self.add_notice(FAILURE_NOTICE.into());
            }
            for notice in report.notices {
                self.add_notice(notice.into());
            }
            if std::mem::take(&mut self.resync_full) {
                self.start_sync(true, cx);
            }
        }
        cx.notify();
    }

    /// Settles one conflict of the Selected repository off the UI thread. The row's buttons stay
    /// disabled until it finishes; a failure shows one notice.
    // ADR: Sam-ADR-014
    fn resolve_conflict(&mut self, conflict_id: String, choice: Choice, cx: &mut Context<Self>) {
        let Screen::SignedIn {
            selected: Some(path),
            ..
        } = &self.screen
        else {
            return;
        };
        let Some(repository) = self.saved.iter().find(|repository| &repository.path == path) else {
            return;
        };
        let Some(services) = &self.services else {
            return;
        };
        if !self.resolving.insert(conflict_id.clone()) {
            return;
        }
        let syncer = services.syncer.clone();
        let identifier = repository.identifier.clone();
        let remote_url = repository.remote_url.clone();
        let generation = self.sync_generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let id = conflict_id.clone();
            let outcome = cx
                .background_spawn(async move {
                    syncer.resolve_conflict(&identifier, &conflict_id, choice)
                })
                .await;
            this.update(cx, |this, cx| {
                this.finish_resolution(generation, id, remote_url, outcome, cx)
            })
            .ok();
        })
        .detach();
    }

    // ADR: Sam-ADR-014
    fn finish_resolution(
        &mut self,
        generation: u64,
        conflict_id: String,
        remote_url: String,
        outcome: Result<Vec<home::ConflictRowModel>, String>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.sync_generation {
            return;
        }
        self.resolving.remove(&conflict_id);
        match outcome {
            Ok(rows) => {
                self.conflicts.insert(remote_url, rows);
                // Reload the list with the new statuses and send the result to the hub now.
                self.sync_now(cx);
            }
            Err(message) => {
                self.add_notice(format!("Could not settle the conflict: {message}").into());
            }
        }
        cx.notify();
    }

    /// Points the chat pane at the Selected repository.
    fn sync_chat(&mut self, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.clone() else {
            return;
        };
        let selection = match &self.screen {
            Screen::SignedIn {
                selected: Some(path),
                ..
            } => self
                .saved
                .iter()
                .find(|repository| &repository.path == path)
                .map(|repository| chat::Selection {
                    path: repository.path.clone(),
                    project: ProjectId(redact_credentials(&repository.remote_url)),
                }),
            _ => None,
        };
        if let Some(card) = self.reconciliation.clone() {
            let project = selection.as_ref().map(|s| Project {
                id: s.project.clone(),
                working_folder: s.path.clone(),
            });
            card.update(cx, |card, cx| card.select(project, cx));
        }
        chat.update(cx, |pane, cx| pane.select(selection, cx));
    }

    fn save_saved(&mut self) {
        let Some(email) = self.saved_owner.clone() else {
            return;
        };
        if let Err(notice) = persist(&self.storage, &email, &self.saved) {
            self.add_notice(notice.into());
        }
    }

    fn add_notice(&mut self, notice: SharedString) {
        if !self.notices.contains(&notice) {
            self.notices.push(notice);
        }
    }

    fn dismiss_notice(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.notices.len() {
            self.notices.remove(index);
            cx.notify();
        }
    }

    fn select(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Screen::SignedIn { selected, .. } = &mut self.screen {
            *selected = Some(path.clone());
            self.list = home::ListState::default();
            self.mcp = None;
            self.browser.expanded = None;
            self.browser.menu_open = false;
            if let Some(search) = &self.search {
                search.update(cx, |search, cx| search.clear(cx));
            }
            self.check_guardrails(&path);
            self.sync_chat(cx);
            cx.notify();
        }
    }

    /// Add Guardrails or Remove Guardrails, clicked in the Selected repository's header.
    /// Opens Settings; does nothing while the Agent is unavailable altogether.
    fn open_settings(&mut self, cx: &mut Context<Self>) {
        let Some(agent) = cx.try_global::<AgentServices>().map(|services| services.agent.clone()) else {
            return;
        };
        let choice = agent.choice();
        let check: settings::Check = Arc::new(move |kind| {
            agent.inspect(kind).map(|found| found.version).map_err(|why| why.to_string())
        });
        let chat = self.chat.clone();
        let choose: settings::Choose = Rc::new(move |choice, cx| {
            cx.global::<AgentServices>().choose_agent(choice).map_err(|e| e.to_string())?;
            if let Some(chat) = &chat {
                chat.update(cx, |chat, cx| chat.agent_changed(cx));
            }
            Ok(())
        });
        let dialog = cx.new(|cx| SettingsDialog::new(choice, check, choose, cx));
        let closing = cx.subscribe(&dialog, |this, _, _: &settings::Close, cx| {
            this.settings = None;
            cx.notify();
        });
        self.settings = Some((dialog, closing));
        cx.notify();
    }

    fn guardrails_clicked(&mut self, cx: &mut Context<Self>) {
        let Screen::SignedIn {
            selected: Some(path),
            ..
        } = &self.screen
        else {
            return;
        };
        let path = path.clone();
        let Some(repository) = self.saved.iter().find(|r| r.path == path) else {
            return;
        };
        match guardrails::status(&repository.path, repository.guardrails.as_ref()) {
            guardrails::Status::NotAdded => {
                let skills = home_folder()
                    .map(|home| guardrails::discover_skills(&home, &path))
                    .unwrap_or_default();
                let dialog = cx.new(|cx| GuardrailsDialog::new(path, skills, cx));
                let subscription =
                    cx.subscribe(&dialog, |this, dialog, event: &DialogEvent, cx| {
                        let repository = dialog.read(cx).repository.clone();
                        this.guardrails_dialog = None;
                        if let DialogEvent::Add { hook, skill } = event {
                            this.add_guardrails(repository, *hook, skill.clone(), cx);
                        }
                        cx.notify();
                    });
                self.guardrails_dialog = Some((dialog, subscription));
            }
            _ => self.remove_guardrails(&path),
        }
        cx.notify();
    }

    /// Accepts the Rule Checks of record `adr_id` in the Selected repository, which the User
    /// reviewed, then syncs so the hub (and so every teammate) gets them Accepted.
    fn accept_rule_checks(&mut self, adr_id: String, cx: &mut Context<Self>) {
        let Screen::SignedIn {
            selected: Some(path),
            ..
        } = &self.screen
        else {
            return;
        };
        let (Some(repository), Some(services)) = (
            self.saved.iter().find(|r| &r.path == path),
            &self.services,
        ) else {
            return;
        };
        let identifier = repository.identifier.clone();
        let path = path.clone();
        let syncer = services.syncer.clone();
        cx.spawn(async move |this, cx| {
            let accepted = cx
                .background_spawn({
                    let adr_id = adr_id.clone();
                    async move { syncer.accept_rule_checks(&identifier, &adr_id) }
                })
                .await;
            this.update(cx, |this, cx| {
                match accepted {
                    Ok(_) => {
                        if let Some(adr) = this
                            .saved
                            .iter_mut()
                            .find(|r| r.path == path)
                            .and_then(|r| r.adrs.iter_mut().find(|a| a.adr_id == adr_id))
                        {
                            adr.pending_rule_checks = 0;
                        }
                        this.save_saved();
                        this.sync_now(cx);
                    }
                    Err(e) => this.add_notice(format!("Could not accept the Rule Checks: {e}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The launch check for one repository: rewrites an older Guardrails file, follows the
    /// app to where it is now, and puts back a review-skill block a plugin update removed. A
    /// removed hook is only reported.
    fn check_guardrails(&mut self, path: &std::path::Path) {
        let Some(repository) = self.saved.iter().find(|r| r.path == path) else {
            return;
        };
        let Some(installed) = repository.guardrails.clone() else {
            return;
        };
        let (Some(home), Ok(command)) = (home_folder(), std::env::current_exe()) else {
            return;
        };
        let repairable = match guardrails::status(path, Some(&installed)) {
            guardrails::Status::NotAdded => return,
            guardrails::Status::Added => false,
            guardrails::Status::OutOfDate(stale) => stale.iter().any(|s| {
                matches!(
                    s,
                    guardrails::Staleness::OldFile | guardrails::Staleness::SkillBlockMissing
                )
            }),
        };
        if !repairable && installed.command == command {
            return;
        }
        match guardrails::refresh(path, &installed, &home, &command) {
            Ok(updated) if updated != installed => {
                if let Some(repository) = self.saved.iter_mut().find(|r| r.path == path) {
                    repository.guardrails = Some(updated);
                }
                self.save_saved();
            }
            Ok(_) => {}
            Err(e) => {
                self.add_notice(format!("Could not bring Guardrails up to date: {e}").into())
            }
        }
    }

    fn add_guardrails(
        &mut self,
        repository: PathBuf,
        hook: bool,
        skill: guardrails::SkillChoice,
        cx: &mut Context<Self>,
    ) {
        // Leftovers of Guardrails whose file was deleted by hand go first.
        self.remove_guardrails(&repository);
        let command = match std::env::current_exe() {
            Ok(command) => command,
            Err(e) => {
                self.add_notice(format!("Could not add Guardrails: {e}").into());
                cx.notify();
                return;
            }
        };
        let choice = guardrails::Choice {
            hook,
            skill,
            command,
        };
        let others: Vec<guardrails::Installed> = self
            .saved
            .iter()
            .filter(|r| r.path != repository)
            .filter_map(|r| r.guardrails.clone())
            .collect();
        match guardrails::add(&repository, &choice, &others) {
            Ok(installed) => {
                if let Some(saved) = self.saved.iter_mut().find(|r| r.path == repository) {
                    saved.guardrails = Some(installed);
                }
                self.save_saved();
            }
            Err(e) => self.add_notice(format!("Could not add Guardrails: {e}").into()),
        }
        cx.notify();
    }

    /// Takes out what Add Guardrails installed in the repository at `path`, if anything.
    fn remove_guardrails(&mut self, path: &std::path::Path) {
        // Another repository may share the same review skill; its block then stays.
        let others: Vec<guardrails::Installed> = self
            .saved
            .iter()
            .filter(|r| r.path != path)
            .filter_map(|r| r.guardrails.clone())
            .collect();
        let Some(repository) = self.saved.iter_mut().find(|r| r.path == path) else {
            return;
        };
        let Some(installed) = repository.guardrails.clone() else {
            return;
        };
        match guardrails::remove(path, &installed, &others) {
            Ok(()) => {
                repository.guardrails = None;
                self.save_saved();
            }
            Err(e) => self.add_notice(format!("Could not remove Guardrails: {e}").into()),
        }
    }

    /// Opens the Import popup and starts its scan; does nothing while one is open.
    fn open_import(&mut self, cx: &mut Context<Self>) {
        if self.popup.is_some() {
            return;
        }
        let Screen::SignedIn { email, .. } = &self.screen else {
            return;
        };
        let Some(services) = &self.services else {
            return;
        };
        let email = email.clone();
        let mut already_imported: Vec<String> = self
            .saved
            .iter()
            .map(|repository| repository.remote_url.clone())
            .collect();
        // Links still in flight from a closed popup must not be offered again.
        for session in self.imports.iter().filter(|session| session.email == email) {
            already_imported.extend(
                session
                    .model
                    .read(cx)
                    .candidates()
                    .iter()
                    .filter(|candidate| candidate.link == LinkState::Linking)
                    .map(|candidate| candidate.remote_url.clone()),
            );
        }
        let (runner, linker) = (services.runner.clone(), services.linker.clone());
        let scan_root = self.scan_root.clone();
        let model = cx.new(|cx| ImportModel::new(already_imported, runner, linker, scan_root, cx));
        let events = cx.subscribe(&model, |this, model, event: &ImportEvent, cx| {
            this.on_import_event(&model, event, cx)
        });
        let observation = cx.observe(&model, |this, _, cx| this.prune_imports(cx));
        self.imports.push(ImportSession {
            model: model.clone(),
            email,
            storage: self.storage.clone(),
            _subscriptions: [events, observation],
        });
        model.update(cx, |model, cx| model.start(cx));
        let had_imports = !self.saved.is_empty();
        let view =
            cx.new(|cx| ImportView::new(model.clone(), cx).with_all_imported_hint(had_imports));
        let close = cx.subscribe(&view, |this, _, _: &ImportViewEvent, cx| {
            this.close_import(cx)
        });
        self.popup = Some(ImportPopup {
            model,
            view,
            _close: close,
        });
        cx.notify();
    }

    fn close_import(&mut self, cx: &mut Context<Self>) {
        self.popup = None;
        self.prune_imports(cx);
        cx.notify();
    }

    /// Drops Import models that have no popup and no link in flight.
    fn prune_imports(&mut self, cx: &mut Context<Self>) {
        let open = self.popup.as_ref().map(|popup| popup.model.entity_id());
        self.imports.retain(|session| {
            Some(session.model.entity_id()) == open || is_linking(session.model.read(cx))
        });
    }

    fn on_import_event(
        &mut self,
        model: &Entity<ImportModel>,
        event: &ImportEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.imports.iter().find(|session| session.model == *model) else {
            return;
        };
        let (email, storage) = (session.email.clone(), session.storage.clone());
        match event {
            ImportEvent::Linked(repository) => {
                self.record_link(email, &storage, repository.clone(), cx)
            }
            ImportEvent::SessionEnded(reason) => {
                if let Some(services) = &self.services {
                    (services.end_session)(*reason);
                }
                if self
                    .popup
                    .as_ref()
                    .is_some_and(|popup| popup.model == *model)
                {
                    self.close_import(cx);
                }
            }
        }
    }

    fn record_link(
        &mut self,
        email: SharedString,
        storage: &Storage,
        repository: SavedRepository,
        cx: &mut Context<Self>,
    ) {
        if self.saved_owner.as_ref() == Some(&email) {
            if merge_saved(&mut self.saved, repository) {
                self.save_saved();
                if let Screen::SignedIn { selected, .. } = &mut self.screen {
                    *selected = selection_after(selected.take(), &self.saved);
                }
                self.sync_chat(cx);
                self.start_sync(true, cx);
            }
            cx.notify();
        } else if matches!(&self.screen, Screen::Starting { email: starting, .. } if *starting == email)
        {
            self.pending.push((email, repository));
        } else if let Err(message) = persist_detached(storage, &email, repository) {
            eprintln!("provenance: an imported repository was not saved: {message}");
        }
    }

    fn show_login(&mut self, reason: Option<EndReason>, cx: &mut Context<Self>) {
        self.end_signed_in_state(cx);
        self.chat = None;
        self.profile = None;
        self.reconciliation = None;
        if let Screen::SignedOut(login) = &self.screen {
            login.update(cx, |login, cx| login.show_reason(reason, cx));
        } else if let Some(auth) = self.auth.clone() {
            self.screen = Screen::SignedOut(cx.new(|_| LoginView::new(auth, reason)));
        }
    }

    /// Forgets the in-memory list and closes the popup; the saved file stays.
    fn end_signed_in_state(&mut self, cx: &mut Context<Self>) {
        self.popup = None;
        self.settings = None;
        self.sync_timer = None;
        self.syncing = false;
        self.sync_generation += 1;
        self.saved.clear();
        self.conflicts.clear();
        self.resolving.clear();
        self.saved_owner = None;
        self.storage = Storage::Unavailable;
        self.notices.clear();
        for (email, repository) in std::mem::take(&mut self.pending) {
            let storage = storage_for(self.data_directory.clone(), &Loaded::default());
            if let Err(message) = persist_detached(&storage, &email, repository) {
                eprintln!("provenance: an imported repository was not saved: {message}");
            }
        }
        self.prune_imports(cx);
    }
}

fn centered(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap_4()
        .justify_center()
        .items_center()
        .bg(theme::bg())
        .text_color(theme::muted())
        .child(text.into())
}

fn notice_stack(notices: &[SharedString], cx: &mut Context<Root>) -> impl IntoElement {
    div()
        .absolute()
        // Below the title bar, which would take a press on the notice as a window drag.
        .top(px(theme::TITLE_BAR_HEIGHT))
        .right_3()
        .w(px(NOTICE_WIDTH))
        .flex()
        .flex_col()
        .gap_2()
        .children(notices.iter().enumerate().map(|(index, notice)| {
            div()
                .id(("notice", index))
                // A notice floats over the panes: it takes every click on it, so nothing under
                // it (the chat's New chat button) is pressed as well.
                .occlude()
                .flex()
                .items_center()
                .gap_3()
                .pl_4()
                .pr_2()
                .py_2()
                .rounded_xl()
                .border_1()
                .border_color(theme::warning_border())
                .bg(theme::warning_bg())
                .shadow_lg()
                .text_color(theme::warning_text())
                .text_sm()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(
                    div()
                        .size(px(18.0))
                        .flex_none()
                        .rounded_full()
                        .bg(theme::warning_text())
                        .text_color(theme::warning_bg())
                        .flex()
                        .justify_center()
                        .items_center()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child("!"),
                )
                .child(div().flex_1().min_w_0().child(notice.clone()))
                .child(
                    div()
                        .id(("dismiss-notice", index))
                        .flex_none()
                        .px_3()
                        .py_1()
                        .rounded_lg()
                        .cursor_pointer()
                        .font_weight(gpui::FontWeight::BOLD)
                        .hover(|hover| hover.bg(theme::warning_border()))
                        .child(DISMISS_LABEL)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.dismiss_notice(index, cx)
                        })),
                )
        }))
}

/// The see-through strip the window buttons sit on: drags the window, and a double-click does
/// what the User chose for title bars in System Settings.
fn title_bar() -> impl IntoElement {
    div()
        .debug_selector(|| "title-bar".to_owned())
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(theme::TITLE_BAR_HEIGHT))
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count == 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
}

impl Render for Root {
    // ADR: Sam-ADR-014
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(self.screen, Screen::SignedIn { .. }) && self.search.is_none() {
            let search = cx.new(SearchField::new);
            // Typing in the box re-filters the list.
            cx.observe(&search, |_, _, cx| cx.notify()).detach();
            self.search = Some(search);
        }
        let screen = match &self.screen {
            Screen::Restoring => centered("Checking your session…").into_any_element(),
            Screen::SignedOut(login) => login.clone().into_any_element(),
            Screen::Starting { view, .. } => view.clone().into_any_element(),
            Screen::Broken(why) => {
                centered(format!("Cannot open the Keychain: {why}")).into_any_element()
            }
            Screen::SignedIn { email, selected } => {
                let on_select = |path: PathBuf| -> ClickHandler {
                    Box::new(cx.listener(move |this, _, _, cx| this.select(path.clone(), cx)))
                };
                let on_accept_checks = |adr_id: String| -> ClickHandler {
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.accept_rule_checks(adr_id.clone(), cx)
                    }))
                };
                let profile = self
                    .profile
                    .clone()
                    .unwrap_or_else(|| home::Profile::new(email.to_string()));
                let selected_conflicts = selected
                    .as_deref()
                    .and_then(|path| self.saved.iter().find(|repository| repository.path == path))
                    .and_then(|repository| self.conflicts.get(&repository.remote_url))
                    .map_or(&[][..], Vec::as_slice);
                let root = cx.entity();
                let on_resolve: home::ResolveHandler = Rc::new(move |id, choice, cx| {
                    root.update(cx, |this, cx| this.resolve_conflict(id, choice, cx))
                });
                let query = self
                    .search
                    .as_ref()
                    .map(|search| search.read(cx).query().to_owned())
                    .unwrap_or_default();
                let browser_root = cx.entity();
                let on_browse: knowledge::EventHandler = Rc::new(move |event, cx| {
                    browser_root.update(cx, |this, cx| {
                        match event {
                            knowledge::Event::Menu => this.browser.toggle_menu(),
                            knowledge::Event::Toggle(id) => this.browser.toggle(id),
                            knowledge::Event::Choose(kind) => {
                                this.browser.choose(kind);
                                if let Some(search) = &this.search {
                                    search.update(cx, |search, cx| {
                                        search.set_placeholder(kind.placeholder(), cx)
                                    });
                                }
                            }
                        }
                        cx.notify();
                    })
                });
                let selected_knowledge = selected
                    .as_deref()
                    .and_then(|path| self.saved.iter().find(|repository| repository.path == path))
                    .and_then(|repository| self.knowledge.get(&repository.remote_url))
                    .cloned()
                    .unwrap_or_default();
                let reconciliation_shown = self.browser.kind == knowledge::Kind::Reconciliation;
                let knowledge_list = match self.browser.kind {
                    knowledge::Kind::Adrs => None,
                    // Reconciliation takes the list's place; the search box is hidden.
                    knowledge::Kind::Reconciliation => Some(
                        div()
                            .id("reconciliation-view")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(self.reconciliation.clone())
                            .into_any_element(),
                    ),
                    _ => Some(knowledge::list(
                        self.browser.kind,
                        &selected_knowledge,
                        &query,
                        self.browser.expanded.as_deref(),
                        on_browse.clone(),
                    )),
                };
                let search_row = self.search.clone().map(|search| {
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(knowledge::picker(&self.browser, on_browse.clone()))
                        .when(!reconciliation_shown, |row| {
                            row.child(div().flex_1().min_w_0().child(search))
                        })
                        .into_any_element()
                });
                let inspector = self.mcp.as_ref().map(|state| {
                    let info = match cx.try_global::<AgentServices>() {
                        Some(services) => {
                            mcp_server::info(Some(services.server_addr()), services.runs_server())
                        }
                        None => mcp_server::info(None, false),
                    };
                    let root = cx.entity();
                    mcp_server::inspector(
                        info,
                        state,
                        Rc::new(move |event, cx| {
                            root.update(cx, |this, cx| {
                                match event {
                                    mcp_server::Event::Close => this.mcp = None,
                                    mcp_server::Event::Show(tab) => {
                                        if let Some(state) = &mut this.mcp {
                                            state.show(tab);
                                        }
                                    }
                                    mcp_server::Event::Toggle(name) => {
                                        if let Some(state) = &mut this.mcp {
                                            state.toggle(name);
                                        }
                                    }
                                }
                                cx.notify();
                            })
                        }),
                    )
                });
                let main_window = home::view(
                    &profile,
                    &self.saved,
                    selected.as_deref(),
                    self.scan_root.as_deref(),
                    &on_select,
                    cx.listener(|this, _, _, cx| this.open_import(cx)),
                    self.syncing,
                    cx.listener(|this, _, _, cx| this.sync_now(cx)),
                    cx.listener(|this, _, _, _| {
                        if let Some(auth) = this.auth.clone() {
                            std::thread::spawn(move || auth.sign_out());
                        }
                    }),
                    cx.listener(|this, _, _, cx| this.guardrails_clicked(cx)),
                    &on_accept_checks,
                    self.chat.clone().map(|chat| chat.into_any_element()),
                    // Reconciliation is reached from the list dropdown, not the All tab.
                    None,
                    selected_conflicts,
                    &self.resolving,
                    on_resolve,
                    home::ListState {
                        query: query.clone(),
                        ..self.list.clone()
                    },
                    {
                        let tab_root = cx.entity();
                        let toggle_root = cx.entity();
                        home::ListHandlers {
                            on_tab: Rc::new(move |tab, cx| {
                                tab_root.update(cx, |this, cx| {
                                    this.list.tab = tab;
                                    cx.notify();
                                })
                            }),
                            on_toggle: Rc::new(move |adr_id, cx| {
                                toggle_root.update(cx, |this, cx| {
                                    this.list.expanded =
                                        (this.list.expanded.as_deref() != Some(adr_id.as_str()))
                                            .then_some(adr_id);
                                    cx.notify();
                                })
                            }),
                        }
                    },
                    search_row,
                    Some(Box::new(cx.listener(|this, _, _, cx| {
                        this.mcp.get_or_insert_with(mcp_server::Inspector::default);
                        cx.notify();
                    }))),
                    cx.has_global::<AgentServices>().then(|| {
                        Box::new(cx.listener(|this, _, _, cx| this.open_settings(cx))) as ClickHandler
                    }),
                    inspector,
                    knowledge_list,
                );
                let dialog = self.guardrails_dialog.as_ref().map(|(d, _)| d.clone());
                div()
                    .size_full()
                    .relative()
                    .child(main_window)
                    .when(!self.notices.is_empty(), |root| {
                        root.child(notice_stack(&self.notices, cx))
                    })
                    .when_some(self.popup.as_ref(), |root, popup| {
                        root.child(repo_import::modal(popup.view.clone()))
                    })
                    .when_some(dialog, |root, dialog| {
                        root.child(guardrails::view::modal(dialog))
                    })
                    .when_some(self.settings.as_ref().map(|(d, _)| d.clone()), |root, dialog| {
                        root.child(settings::modal(dialog))
                    })
                    .into_any_element()
            }
        };
        div().size_full().relative().child(screen).child(title_bar())
    }
}

pub fn run() {
    application().with_assets(crate::assets::Assets).run(|cx: &mut App| {
        // Conversations, waiting Tasks and held Initial Uploads pick up where they left off.
        match AgentServices::start(&agent_services::data_dir()) {
            Ok(services) => cx.set_global(services),
            Err(e) => {
                eprintln!("provenance: the Agent is unavailable: {e}");
                cx.set_global(AgentStartFailure(e.to_string()));
            }
        }
        start_at_login_by_default();
        open_main_window(cx);
        #[cfg(target_os = "macos")]
        menu_bar_item(cx);
        cx.activate(true);
    });
}

fn open_main_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1240.0), px(780.0)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(980.0), px(600.0))),
            // The screens show through the title bar, so it matches them in Dark Mode too.
            titlebar: Some(TitlebarOptions {
                appears_transparent: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        |_, cx| cx.new(Root::new),
    )
    .detach_and_log_err(cx);
}

/// Marks that the User turned Start at login off, so the app never turns it back on.
fn login_opt_out_marker() -> PathBuf {
    agent_services::data_dir().join("start-at-login-off")
}

/// Provenance starts at login unless the User turned that off.
fn start_at_login_by_default() {
    let (Some(home), Ok(program)) = (home_folder(), std::env::current_exe()) else {
        return;
    };
    // Only an app bundle registers itself; a bare binary (a test run, say) never does.
    let in_bundle = program.to_string_lossy().contains(".app/Contents/MacOS/");
    if in_bundle
        && !login_item::is_enabled(&home)
        && !login_opt_out_marker().exists()
        && let Err(e) = login_item::enable(&home, &program)
    {
        eprintln!("provenance: could not start at login: {e}");
    }
}

/// How often the menu bar re-checks the server and the Local DB, and reads clicks.
const MENU_BAR_TICK: std::time::Duration = std::time::Duration::from_millis(250);
/// Status checks happen every this many ticks.
const MENU_BAR_STATUS_EVERY: u32 = 20;

/// The menu bar item: red or green status, Start/Stop, Open, Start at login, Quit.
#[cfg(target_os = "macos")]
fn menu_bar_item(cx: &mut App) {
    use crate::features::menu_bar::status_item::{MenuAction, StatusItem};
    let (sender, actions) = std::sync::mpsc::channel();
    let Some(item) = StatusItem::new(sender) else {
        return;
    };
    let show = |item: &StatusItem, cx: &App| {
        let status = match cx.try_global::<AgentServices>() {
            Some(services) => menu_bar::check_status(services.server_addr(), services.local_db()),
            None => menu_bar::ServiceStatus {
                server: false,
                local_db: false,
            },
        };
        let login = home_folder().is_some_and(|home| login_item::is_enabled(&home));
        item.show(&menu_bar::menu_model(status, login));
    };
    show(&item, cx);
    cx.spawn(async move |cx| {
        let mut ticks = 0u32;
        loop {
            cx.background_executor().timer(MENU_BAR_TICK).await;
            ticks = ticks.wrapping_add(1);
            let mut changed = ticks.is_multiple_of(MENU_BAR_STATUS_EVERY);
            while let Ok(action) = actions.try_recv() {
                changed = true;
                cx.update(|cx| match action {
                    MenuAction::Open => {
                        if cx.windows().is_empty() {
                            open_main_window(cx);
                        }
                        cx.activate(true);
                    }
                    MenuAction::Toggle => toggle_server(cx),
                    MenuAction::StartAtLogin => toggle_start_at_login(),
                    MenuAction::Quit => cx.quit(),
                });
            }
            if changed {
                cx.update(|cx| show(&item, cx));
            }
        }
    })
    .detach();
}

/// Start or Stop in the menu bar.
fn toggle_server(cx: &mut App) {
    if !cx.has_global::<AgentServices>() {
        return;
    }
    cx.update_global::<AgentServices, _>(|services, _| {
        if menu_bar::check_status(services.server_addr(), services.local_db()).server {
            services.stop_server();
        } else if let Err(e) = services.start_server() {
            eprintln!("provenance: could not start the ADR Hub server: {e}");
        }
    });
}

fn toggle_start_at_login() {
    let (Some(home), Ok(program)) = (home_folder(), std::env::current_exe()) else {
        return;
    };
    let marker = login_opt_out_marker();
    let result = if login_item::is_enabled(&home) {
        login_item::disable(&home).and_then(|()| std::fs::write(&marker, b""))
    } else {
        login_item::enable(&home, &program).and_then(|()| match std::fs::remove_file(&marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        })
    };
    if let Err(e) = result {
        eprintln!("provenance: could not change Start at login: {e}");
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::Path,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use adrhub_git::{RunError, RunOutput};
    use adrhub_sync_client::{CallError, LinkedProject, TokenError, TokenProvider};
    use gpui::TestAppContext;
    use tempfile::TempDir;

    use super::*;

    const EMAIL: &str = "sam@foxsense.io";

    /// Every git command succeeds, so each candidate probes as writable.
    struct WritableGit;

    impl GitRunner for WritableGit {
        fn run(
            &self,
            _: &Path,
            _: &[&str],
            _: &[(&str, &str)],
            _: Duration,
        ) -> Result<RunOutput, RunError> {
            Ok(RunOutput {
                success: true,
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    struct FakeLinker {
        reply: Result<LinkedProject, CallError>,
        calls: AtomicUsize,
    }

    impl Linker for FakeLinker {
        fn link(&self, _: &str) -> Result<LinkedProject, CallError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.reply.clone()
        }
    }

    /// Stands in for the whole Sync cycle in app-level tests; the cycle itself is tested in
    /// `features::sync`.
    struct FakeSyncer {
        reply: Result<LinkedProject, CallError>,
        calls: AtomicUsize,
        since_seen: Mutex<Vec<Option<String>>>,
        open_conflicts: Mutex<Vec<home::ConflictRowModel>>,
        resolve_outcome: Mutex<Result<Vec<home::ConflictRowModel>, String>>,
        resolutions: Mutex<Vec<(String, String, Choice)>>,
    }

    impl Syncer for FakeSyncer {
        fn resolve_conflict(
            &self,
            identifier: &str,
            conflict_id: &str,
            choice: Choice,
        ) -> Result<Vec<home::ConflictRowModel>, String> {
            self.resolutions.lock().unwrap().push((
                identifier.to_owned(),
                conflict_id.to_owned(),
                choice,
            ));
            self.resolve_outcome.lock().unwrap().clone()
        }

        fn run(
            &self,
            repositories: &[SavedRepository],
            since: Option<&str>,
            _: &[String],
        ) -> CycleReport {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.since_seen
                .lock()
                .unwrap()
                .push(since.map(str::to_owned));
            match &self.reply {
                Ok(project) => CycleReport {
                    summaries: repositories
                        .iter()
                        .map(|repository| (repository.remote_url.clone(), project.adrs.clone()))
                        .collect(),
                    conflicts: repositories
                        .iter()
                        .map(|repository| {
                            (
                                repository.remote_url.clone(),
                                self.open_conflicts.lock().unwrap().clone(),
                            )
                        })
                        .collect(),
                    synced_at: Some(format!("t{call}")),
                    ..CycleReport::default()
                },
                Err(CallError::AuthRejected(reason)) => CycleReport {
                    rejected: Some(*reason),
                    ..CycleReport::default()
                },
                Err(_) => CycleReport {
                    failures: 1,
                    ..CycleReport::default()
                },
            }
        }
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

    fn linked_project() -> Result<LinkedProject, CallError> {
        Ok(LinkedProject {
            project_id: "p9".into(),
            identifier: "NEW".into(),
            adrs: Vec::new(),
        })
    }

    struct Setup {
        root: Entity<Root>,
        linker: Arc<FakeLinker>,
        syncer: Arc<FakeSyncer>,
        rejected: Arc<Mutex<Vec<RejectReason>>>,
        scan_folder: TempDir,
        data_folder: TempDir,
    }

    fn setup_with(
        cx: &mut TestAppContext,
        reply: Result<LinkedProject, CallError>,
        with_data_directory: bool,
        linker_override: Option<Arc<dyn Linker>>,
    ) -> Setup {
        let scan_folder = TempDir::new().unwrap();
        let data_folder = TempDir::new().unwrap();
        let reply_for_syncer = reply.clone();
        let linker = Arc::new(FakeLinker {
            reply,
            calls: AtomicUsize::new(0),
        });
        let syncer = Arc::new(FakeSyncer {
            reply: reply_for_syncer,
            calls: AtomicUsize::new(0),
            since_seen: Mutex::new(Vec::new()),
            open_conflicts: Mutex::new(Vec::new()),
            resolve_outcome: Mutex::new(Ok(Vec::new())),
            resolutions: Mutex::new(Vec::new()),
        });
        let rejected = Arc::new(Mutex::new(Vec::new()));
        let recorder = rejected.clone();
        let services = ImportServices {
            syncer: syncer.clone(),
            runner: Arc::new(WritableGit),
            linker: linker_override.unwrap_or_else(|| linker.clone() as Arc<dyn Linker>),
            end_session: Arc::new(move |reason| recorder.lock().unwrap().push(reason)),
        };
        let auth = Auth::new(|_| {}).expect("auth wiring does not touch the Keychain");
        let scan_root = Some(scan_folder.path().to_path_buf());
        let data_directory = with_data_directory.then(|| data_folder.path().to_path_buf());
        let root = cx.new(|_| {
            Root::with_parts(
                Some(auth),
                Some(services),
                Screen::Restoring,
                scan_root,
                data_directory,
            )
        });
        Setup {
            root,
            linker,
            syncer,
            rejected,
            scan_folder,
            data_folder,
        }
    }

    fn setup(cx: &mut TestAppContext) -> Setup {
        setup_with(cx, linked_project(), true, None)
    }

    fn signed_in(email: &str) -> SessionEvent {
        SessionEvent::SignedIn {
            email: email.into(),
            name: None,
            picture: None,
        }
    }

    fn saved(path: &str, remote_url: &str) -> SavedRepository {
        SavedRepository {
            path: PathBuf::from(path),
            remote_url: remote_url.into(),
            project_id: "p1".into(),
            identifier: "A".into(),
            adrs: Vec::new(),
            guardrails: None,
        }
    }

    fn make_bitbucket_repo(parent: &Path, name: &str) {
        let repo = parent.join(name);
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::write(
            repo.join(".git/config"),
            format!("[remote \"origin\"]\n\turl = git@bitbucket.org:team/{name}.git\n"),
        )
        .unwrap();
    }

    fn saved_file_bytes(folder: &Path) -> Vec<Vec<u8>> {
        let mut files: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                !path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().contains("sync-position"))
            })
            .collect();
        files.sort();
        files.iter().map(|path| fs::read(path).unwrap()).collect()
    }

    fn sign_in(setup: &Setup, cx: &mut TestAppContext) {
        setup
            .root
            .update(cx, |root, cx| root.apply(signed_in(EMAIL), cx));
        cx.run_until_parked();
    }

    fn open_import_and_link_all(setup: &Setup, cx: &mut TestAppContext) -> Entity<ImportModel> {
        setup.root.update(cx, |root, cx| root.open_import(cx));
        cx.run_until_parked();
        let model = popup_model(setup, cx).expect("the popup is open");
        model.update(cx, |model, cx| {
            model.select_all();
            model.confirm(cx);
        });
        cx.run_until_parked();
        model
    }

    fn popup_model(setup: &Setup, cx: &mut TestAppContext) -> Option<Entity<ImportModel>> {
        setup.root.read_with(cx, |root, _| {
            root.popup.as_ref().map(|popup| popup.model.clone())
        })
    }

    fn selected(setup: &Setup, cx: &mut TestAppContext) -> Option<PathBuf> {
        setup.root.read_with(cx, |root, _| match &root.screen {
            Screen::SignedIn { selected, .. } => selected.clone(),
            _ => panic!("expected the main window"),
        })
    }

    #[gpui::test]
    fn signing_in_should_show_startup_first(cx: &mut TestAppContext) {
        let setup = setup(cx);
        setup
            .root
            .update(cx, |root, cx| root.apply(signed_in(EMAIL), cx));
        setup.root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::Starting { .. }))
        });
    }

    #[gpui::test]
    fn sign_in_should_load_the_saved_list_and_open_the_main_window_without_scan_or_link(
        cx: &mut TestAppContext,
    ) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "on-disk");
        let list = vec![
            saved("/r/a", "git@bitbucket.org:team/a.git"),
            saved("/r/b", "git@bitbucket.org:team/b.git"),
        ];
        saved_repositories::save(setup.data_folder.path(), EMAIL, &list).unwrap();

        sign_in(&setup, cx);

        setup.root.read_with(cx, |root, _| {
            assert_eq!(root.saved, list);
            assert!(root.imports.is_empty() && root.popup.is_none());
            assert!(root.notices.is_empty());
        });
        assert_eq!(selected(&setup, cx).as_deref(), Some(Path::new("/r/a")));
        assert_eq!(setup.linker.calls.load(Ordering::SeqCst), 0);
    }

    #[gpui::test]
    fn sign_in_with_nothing_saved_should_open_the_main_window_with_no_selection(
        cx: &mut TestAppContext,
    ) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        assert_eq!(selected(&setup, cx), None);
    }

    #[gpui::test]
    fn import_should_open_one_popup_and_start_the_scan_only_then(cx: &mut TestAppContext) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);

        setup.root.update(cx, |root, cx| root.open_import(cx));
        let first = popup_model(&setup, cx).expect("the popup is open");
        setup.root.update(cx, |root, cx| root.open_import(cx));
        cx.run_until_parked();

        assert_eq!(popup_model(&setup, cx), Some(first.clone()));
        first.read_with(cx, |model, _| {
            assert!(model.scan_state().is_some());
            assert_eq!(model.candidates().len(), 1);
        });
        setup
            .root
            .read_with(cx, |root, _| assert_eq!(root.imports.len(), 1));
    }

    #[gpui::test]
    fn import_should_be_ignored_before_the_main_window(cx: &mut TestAppContext) {
        let setup = setup(cx);
        setup.root.update(cx, |root, cx| root.open_import(cx));
        assert_eq!(popup_model(&setup, cx), None);
    }

    #[gpui::test]
    fn import_should_leave_out_already_imported_repositories(cx: &mut TestAppContext) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        saved_repositories::save(
            setup.data_folder.path(),
            EMAIL,
            &[saved("/elsewhere/a", "https://bitbucket.org/team/a.git")],
        )
        .unwrap();
        sign_in(&setup, cx);

        setup.root.update(cx, |root, cx| root.open_import(cx));
        cx.run_until_parked();

        let model = popup_model(&setup, cx).unwrap();
        model.read_with(cx, |model, _| assert!(model.candidates().is_empty()));
    }

    #[gpui::test]
    fn linked_should_append_select_and_save(cx: &mut TestAppContext) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);

        open_import_and_link_all(&setup, cx);

        let expected_path = setup.scan_folder.path().join("a");
        let in_memory = setup.root.read_with(cx, |root, _| root.saved.clone());
        assert_eq!(in_memory.len(), 1);
        assert_eq!(in_memory[0].path, expected_path);
        assert_eq!(in_memory[0].project_id, "p9");
        assert_eq!(
            saved_repositories::load(setup.data_folder.path(), EMAIL).repositories,
            in_memory
        );
        assert_eq!(selected(&setup, cx), Some(expected_path));
        setup
            .root
            .read_with(cx, |root, _| assert!(root.notices.is_empty()));
    }

    /// Confirms every row, then closes the popup before the links run.
    fn start_links_then_close(setup: &Setup, cx: &mut TestAppContext) -> Entity<ImportModel> {
        setup.root.update(cx, |root, cx| root.open_import(cx));
        cx.run_until_parked();
        let model = popup_model(setup, cx).expect("the popup is open");
        model.update(cx, |model, cx| {
            model.select_all();
            model.confirm(cx);
        });
        setup.root.update(cx, |root, cx| root.close_import(cx));
        model
    }

    #[gpui::test]
    fn a_popup_closed_while_linking_should_keep_its_model_and_save_the_late_link(
        cx: &mut TestAppContext,
    ) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);

        start_links_then_close(&setup, cx);
        setup.root.read_with(cx, |root, _| {
            assert!(root.popup.is_none());
            assert_eq!(root.imports.len(), 1);
        });
        cx.run_until_parked();

        let on_disk = saved_repositories::load(setup.data_folder.path(), EMAIL).repositories;
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].path, setup.scan_folder.path().join("a"));
        setup.root.read_with(cx, |root, _| {
            assert_eq!(root.saved, on_disk);
            assert!(root.imports.is_empty());
        });
    }

    #[gpui::test]
    fn reopening_import_should_leave_out_repositories_still_linking(cx: &mut TestAppContext) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);
        start_links_then_close(&setup, cx);

        setup.root.update(cx, |root, cx| root.open_import(cx));
        let reopened = popup_model(&setup, cx).expect("the popup is open");
        cx.run_until_parked();
        reopened.update(cx, |model, cx| {
            model.select_all();
            model.confirm(cx);
        });
        cx.run_until_parked();

        reopened.read_with(cx, |model, _| assert!(model.candidates().is_empty()));
        assert_eq!(setup.linker.calls.load(Ordering::SeqCst), 1);
        setup
            .root
            .read_with(cx, |root, _| assert_eq!(root.saved.len(), 1));
    }

    #[gpui::test]
    fn a_late_link_for_a_signed_out_user_should_go_to_their_file_only(cx: &mut TestAppContext) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        let data = setup.data_folder.path().to_path_buf();
        let other = "other@foxsense.io";
        sign_in(&setup, cx);
        start_links_then_close(&setup, cx);

        setup.root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx);
            root.apply(signed_in(other), cx);
        });
        cx.run_until_parked();

        let first_user = saved_repositories::load(&data, EMAIL).repositories;
        assert_eq!(first_user.len(), 1);
        assert_eq!(first_user[0].path, setup.scan_folder.path().join("a"));
        assert!(
            saved_repositories::load(&data, other)
                .repositories
                .is_empty()
        );
        assert_eq!(saved_file_bytes(&data).len(), 1);
        setup.root.read_with(cx, |root, _| {
            assert!(
                matches!(&root.screen, Screen::SignedIn { email, .. } if email.as_ref() == other)
            );
            assert!(root.saved.is_empty());
            assert!(root.imports.is_empty());
        });
    }

    #[gpui::test]
    fn closing_the_popup_should_drop_it_and_its_idle_model(cx: &mut TestAppContext) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        setup.root.update(cx, |root, cx| root.open_import(cx));
        cx.run_until_parked();

        setup.root.update(cx, |root, cx| root.close_import(cx));

        setup.root.read_with(cx, |root, _| {
            assert!(root.popup.is_none());
            assert!(root.imports.is_empty());
        });
    }

    #[gpui::test]
    fn a_failed_save_should_show_a_notice_and_keep_the_list(cx: &mut TestAppContext) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);
        let data = setup.data_folder.path();
        fs::set_permissions(data, fs::Permissions::from_mode(0o500)).unwrap();

        open_import_and_link_all(&setup, cx);
        fs::set_permissions(data, fs::Permissions::from_mode(0o700)).unwrap();

        setup.root.read_with(cx, |root, _| {
            assert_eq!(root.saved.len(), 1);
            assert_eq!(
                root.notices,
                vec![SharedString::from(
                    "Could not save: Could not write saved repositories"
                )]
            );
        });
    }

    #[gpui::test]
    fn session_ended_should_end_the_session_close_the_popup_and_keep_the_file(
        cx: &mut TestAppContext,
    ) {
        let setup = setup_with(
            cx,
            Err(CallError::AuthRejected(RejectReason::Expired)),
            true,
            None,
        );
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        saved_repositories::save(
            setup.data_folder.path(),
            EMAIL,
            &[saved("/r/kept", "git@bitbucket.org:team/kept.git")],
        )
        .unwrap();
        let before = saved_file_bytes(setup.data_folder.path());
        sign_in(&setup, cx);

        open_import_and_link_all(&setup, cx);

        assert_eq!(*setup.rejected.lock().unwrap(), vec![RejectReason::Expired]);
        assert_eq!(popup_model(&setup, cx), None);
        setup.root.update(cx, |root, cx| {
            root.apply(
                SessionEvent::SignedOut {
                    reason: Some(RejectReason::Expired.into()),
                },
                cx,
            )
        });
        setup.root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::SignedOut(_)));
            assert!(root.saved.is_empty());
        });
        assert_eq!(saved_file_bytes(setup.data_folder.path()), before);
    }

    #[gpui::test]
    fn a_late_link_after_sign_out_should_still_be_saved_for_that_email(cx: &mut TestAppContext) {
        let setup = setup(cx);
        let data = setup.data_folder.path().to_path_buf();
        saved_repositories::save(
            &data,
            EMAIL,
            &[saved("/r/a", "git@bitbucket.org:team/a.git")],
        )
        .unwrap();
        sign_in(&setup, cx);
        setup.root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx)
        });

        let late = saved("/r/late", "git@bitbucket.org:team/late.git");
        setup.root.update(cx, |root, cx| {
            root.record_link(
                EMAIL.into(),
                &Storage::Ready(data.clone()),
                late.clone(),
                cx,
            )
        });

        let on_disk = saved_repositories::load(&data, EMAIL).repositories;
        assert_eq!(on_disk.len(), 2);
        assert_eq!(on_disk[1], late);
        setup
            .root
            .read_with(cx, |root, _| assert!(root.saved.is_empty()));
    }

    #[gpui::test]
    fn a_link_during_startup_should_be_merged_when_the_list_arrives(cx: &mut TestAppContext) {
        let setup = setup(cx);
        let data = setup.data_folder.path().to_path_buf();
        saved_repositories::save(
            &data,
            EMAIL,
            &[saved("/r/a", "git@bitbucket.org:team/a.git")],
        )
        .unwrap();
        setup
            .root
            .update(cx, |root, cx| root.apply(signed_in(EMAIL), cx));
        let late = saved("/r/late", "git@bitbucket.org:team/late.git");
        setup.root.update(cx, |root, cx| {
            root.record_link(
                EMAIL.into(),
                &Storage::Ready(data.clone()),
                late.clone(),
                cx,
            )
        });

        cx.run_until_parked();

        let in_memory = setup.root.read_with(cx, |root, _| root.saved.clone());
        assert_eq!(in_memory.len(), 2);
        assert_eq!(
            saved_repositories::load(&data, EMAIL).repositories,
            in_memory
        );
    }

    #[gpui::test]
    fn a_store_warning_should_be_shown_and_dismissable(cx: &mut TestAppContext) {
        let setup = setup(cx);
        saved_repositories::save(setup.data_folder.path(), EMAIL, &[]).unwrap();
        for entry in fs::read_dir(setup.data_folder.path()).unwrap() {
            fs::write(entry.unwrap().path(), "damaged{").unwrap();
        }

        sign_in(&setup, cx);

        setup.root.read_with(cx, |root, _| {
            assert_eq!(root.notices.len(), 1);
            assert!(root.notices[0].contains("is damaged"));
            assert!(matches!(root.storage, Storage::Ready(_)));
        });
        setup.root.update(cx, |root, cx| root.dismiss_notice(0, cx));
        setup
            .root
            .read_with(cx, |root, _| assert!(root.notices.is_empty()));
    }

    #[gpui::test]
    fn a_failed_backup_should_block_every_save_and_keep_the_damaged_file(cx: &mut TestAppContext) {
        let setup = setup(cx);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        let data = setup.data_folder.path();
        saved_repositories::save(data, EMAIL, &[]).unwrap();
        for entry in fs::read_dir(data).unwrap() {
            fs::write(entry.unwrap().path(), "damaged{").unwrap();
        }
        fs::set_permissions(data, fs::Permissions::from_mode(0o500)).unwrap();
        sign_in(&setup, cx);
        fs::set_permissions(data, fs::Permissions::from_mode(0o700)).unwrap();

        open_import_and_link_all(&setup, cx);

        setup.root.read_with(cx, |root, _| {
            assert_eq!(root.storage, Storage::Blocked);
            assert_eq!(root.saved.len(), 1);
            assert!(root.notices[0].contains("could not be backed up"));
            assert!(
                root.notices
                    .contains(&SharedString::from(save_failed_notice(SAVE_BLOCKED_REASON)))
            );
        });
        assert_eq!(saved_file_bytes(data), vec![b"damaged{".to_vec()]);
    }

    #[gpui::test]
    fn without_a_data_folder_the_list_should_live_in_memory_with_a_notice(cx: &mut TestAppContext) {
        let setup = setup_with(cx, linked_project(), false, None);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);

        open_import_and_link_all(&setup, cx);

        setup.root.read_with(cx, |root, _| {
            assert_eq!(root.saved.len(), 1);
            assert_eq!(root.notices, vec![SharedString::from(CANNOT_SAVE_NOTICE)]);
        });
        assert!(saved_file_bytes(setup.data_folder.path()).is_empty());
    }

    #[gpui::test]
    fn an_unset_backend_url_should_show_on_the_link_rows(cx: &mut TestAppContext) {
        let api: Arc<dyn Linker> = Arc::new(ApiLinker {
            base_url: None,
            provider: Arc::new(NoToken),
        });
        let setup = setup_with(cx, linked_project(), true, Some(api));
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);

        let model = open_import_and_link_all(&setup, cx);

        model.read_with(cx, |model, _| {
            assert_eq!(
                model.candidates()[0].link,
                LinkState::Failed("Backend URL is not configured".into())
            )
        });
        setup
            .root
            .read_with(cx, |root, _| assert!(root.saved.is_empty()));
    }

    #[gpui::test]
    fn signing_out_should_clear_the_list_close_the_popup_and_keep_the_file(
        cx: &mut TestAppContext,
    ) {
        let setup = setup(cx);
        saved_repositories::save(
            setup.data_folder.path(),
            EMAIL,
            &[saved("/r/a", "git@bitbucket.org:team/a.git")],
        )
        .unwrap();
        let before = saved_file_bytes(setup.data_folder.path());
        sign_in(&setup, cx);
        setup.root.update(cx, |root, cx| root.open_import(cx));

        setup.root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx)
        });

        setup.root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::SignedOut(_)));
            assert!(root.saved.is_empty() && root.saved_owner.is_none());
            assert!(root.popup.is_none() && root.notices.is_empty());
        });
        assert_eq!(saved_file_bytes(setup.data_folder.path()), before);
    }

    #[gpui::test]
    fn session_end_during_startup_should_show_login_and_never_reach_the_main_window(
        cx: &mut TestAppContext,
    ) {
        let setup = setup(cx);
        setup
            .root
            .update(cx, |root, cx| root.apply(signed_in(EMAIL), cx));
        setup.root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx)
        });
        cx.run_until_parked();
        setup.root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::SignedOut(_)))
        });
    }

    #[gpui::test]
    fn signing_in_again_after_sign_out_should_run_startup_again(cx: &mut TestAppContext) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        setup.root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx)
        });
        setup
            .root
            .update(cx, |root, cx| root.apply(signed_in(EMAIL), cx));
        setup.root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::Starting { .. }))
        });
        cx.run_until_parked();
        setup.root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::SignedIn { .. }))
        });
    }

    #[gpui::test]
    fn signing_in_should_keep_the_google_name_for_the_profile(cx: &mut TestAppContext) {
        let setup = setup(cx);
        setup.root.update(cx, |root, cx| {
            root.apply(
                SessionEvent::SignedIn {
                    email: EMAIL.into(),
                    name: Some("Sam Bantham".into()),
                    picture: None,
                },
                cx,
            )
        });
        setup.root.read_with(cx, |root, _| {
            let profile = root.profile.as_ref().expect("profile");
            assert_eq!(profile.display_name(), "Sam Bantham");
            assert_eq!(profile.email, EMAIL);
        });
    }

    #[gpui::test]
    fn a_downloaded_photo_should_reach_the_profile_of_the_same_user_only(cx: &mut TestAppContext) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        let photo = PathBuf::from("/tmp/photo");
        setup.root.update(cx, |root, cx| {
            root.apply_avatar("other@foxsense.io", photo.clone(), cx)
        });
        setup
            .root
            .read_with(cx, |root, _| assert_eq!(root.profile.as_ref().unwrap().avatar, None));
        setup
            .root
            .update(cx, |root, cx| root.apply_avatar(EMAIL, photo.clone(), cx));
        setup.root.read_with(cx, |root, _| {
            assert_eq!(root.profile.as_ref().unwrap().avatar, Some(photo))
        });
    }

    #[gpui::test]
    fn signing_out_should_forget_the_profile(cx: &mut TestAppContext) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        setup.root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx)
        });
        setup
            .root
            .read_with(cx, |root, _| assert!(root.profile.is_none()));
    }

    #[gpui::test]
    fn a_repeated_sign_in_should_not_restart_startup(cx: &mut TestAppContext) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        setup.root.update(cx, |root, cx| {
            root.apply(signed_in("other@foxsense.io"), cx)
        });
        setup.root.read_with(cx, |root, _| match &root.screen {
            Screen::SignedIn { email, .. } => assert_eq!(email.as_ref(), EMAIL),
            _ => panic!("expected the main window"),
        });
    }

    #[gpui::test]
    fn select_should_mark_the_repository_selected(cx: &mut TestAppContext) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        setup
            .root
            .update(cx, |root, cx| root.select(PathBuf::from("/r/a"), cx));
        assert_eq!(selected(&setup, cx).as_deref(), Some(Path::new("/r/a")));
    }

    #[gpui::test]
    fn select_should_be_ignored_when_not_signed_in(cx: &mut TestAppContext) {
        let setup = setup(cx);
        setup
            .root
            .update(cx, |root, cx| root.select(PathBuf::from("/r/a"), cx));
        setup.root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::Restoring))
        });
    }

    #[gpui::test]
    fn dismissing_a_missing_notice_should_do_nothing(cx: &mut TestAppContext) {
        let setup = setup(cx);
        setup.root.update(cx, |root, cx| root.dismiss_notice(3, cx));
        setup
            .root
            .read_with(cx, |root, _| assert!(root.notices.is_empty()));
    }

    #[test]
    fn selection_after_should_keep_a_listed_path_or_fall_back_to_the_first() {
        let list = [saved("/r/a", "u1"), saved("/r/b", "u2")];
        assert_eq!(
            selection_after(Some(PathBuf::from("/r/b")), &list),
            Some(PathBuf::from("/r/b"))
        );
        assert_eq!(
            selection_after(Some(PathBuf::from("/r/gone")), &list),
            Some(PathBuf::from("/r/a"))
        );
        assert_eq!(selection_after(None, &list), Some(PathBuf::from("/r/a")));
        assert_eq!(selection_after(Some(PathBuf::from("/r/a")), &[]), None);
    }

    #[test]
    fn merge_saved_should_skip_the_same_remote_in_another_form() {
        let mut list = vec![saved("/r/a", "git@bitbucket.org:team/a.git")];
        assert!(!merge_saved(
            &mut list,
            saved("/other/a", "https://bitbucket.org/Team/a.git")
        ));
        assert!(merge_saved(
            &mut list,
            saved("/r/b", "git@bitbucket.org:team/b.git")
        ));
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].path, PathBuf::from("/r/b"));
    }

    #[test]
    fn storage_for_should_block_only_when_the_backup_failed() {
        let directory = PathBuf::from("/data");
        let warned = |warning: &str| Loaded {
            repositories: Vec::new(),
            warning: Some(warning.into()),
        };
        assert_eq!(
            storage_for(Some(directory.clone()), &Loaded::default()),
            Storage::Ready(directory.clone())
        );
        assert_eq!(
            storage_for(
                Some(directory.clone()),
                &warned(
                    "x is damaged; starting empty. The old file was kept as a .corrupt backup."
                )
            ),
            Storage::Ready(directory.clone())
        );
        assert_eq!(
            storage_for(
                Some(directory),
                &warned("x is damaged; starting empty. The old file could not be backed up.")
            ),
            Storage::Blocked
        );
        assert_eq!(storage_for(None, &Loaded::default()), Storage::Unavailable);
    }

    #[test]
    fn startup_notices_should_show_the_warning_and_the_missing_folder() {
        let warned = Loaded {
            repositories: Vec::new(),
            warning: Some("file is damaged".into()),
        };
        assert_eq!(
            startup_notices(&Storage::Unavailable, &warned),
            vec![
                SharedString::from("file is damaged"),
                SharedString::from(CANNOT_SAVE_NOTICE)
            ]
        );
        let blank = Loaded {
            repositories: Vec::new(),
            warning: Some("  ".into()),
        };
        assert!(startup_notices(&Storage::Ready(PathBuf::from("/d")), &blank).is_empty());
    }

    #[test]
    fn persist_should_refuse_without_writing_when_storage_is_not_ready() {
        let list = [saved("/r/a", "u")];
        assert_eq!(
            persist(&Storage::Unavailable, EMAIL, &list),
            Err(CANNOT_SAVE_NOTICE.to_owned())
        );
        assert_eq!(
            persist(&Storage::Blocked, EMAIL, &list),
            Err(save_failed_notice(SAVE_BLOCKED_REASON))
        );
        assert_eq!(save_failed_notice("disk full"), "Could not save: disk full");
    }

    #[test]
    fn persist_detached_should_not_duplicate_a_saved_remote() {
        let folder = TempDir::new().unwrap();
        let storage = Storage::Ready(folder.path().to_path_buf());
        let first = saved("/r/a", "git@bitbucket.org:team/a.git");
        persist_detached(&storage, EMAIL, first.clone()).unwrap();
        persist_detached(
            &storage,
            EMAIL,
            saved("/x/a", "https://bitbucket.org/team/a"),
        )
        .unwrap();
        assert_eq!(
            saved_repositories::load(folder.path(), EMAIL).repositories,
            vec![first]
        );
    }

    #[test]
    fn a_real_failed_backup_warning_should_block_saves() {
        let folder = TempDir::new().unwrap();
        saved_repositories::save(folder.path(), EMAIL, &[]).unwrap();
        for entry in fs::read_dir(folder.path()).unwrap() {
            fs::write(entry.unwrap().path(), "damaged{").unwrap();
        }
        fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o500)).unwrap();
        let loaded = saved_repositories::load(folder.path(), EMAIL);
        fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            storage_for(Some(folder.path().to_path_buf()), &loaded),
            Storage::Blocked
        );
    }

    fn adr(adr_id: &str) -> adrhub_sync_client::AdrSummary {
        adrhub_sync_client::AdrSummary {
            adr_id: adr_id.into(),
            title: "t".into(),
            status: "accepted".into(),
            affects: Vec::new(),
            pending_rule_checks: 0,
            detail: Default::default(),
        }
    }

    fn project_with(adrs: Vec<adrhub_sync_client::AdrSummary>) -> Result<LinkedProject, CallError> {
        Ok(LinkedProject {
            project_id: "p9".into(),
            identifier: "NEW".into(),
            adrs,
        })
    }

    fn signed_in_with_one_saved(
        cx: &mut TestAppContext,
        reply: Result<LinkedProject, CallError>,
    ) -> Setup {
        let setup = setup_with(cx, reply, true, None);
        let mut repository = saved("/r/a", "git@bitbucket.org:team/a.git");
        repository.adrs = vec![adr("old")];
        saved_repositories::save(setup.data_folder.path(), EMAIL, &[repository]).unwrap();
        sign_in(&setup, cx);
        setup
    }

    fn sync_and_settle(setup: &Setup, cx: &mut TestAppContext) {
        setup.root.update(cx, |root, cx| root.sync_now(cx));
        cx.run_until_parked();
    }

    fn conflict_row(id: &str) -> home::ConflictRowModel {
        home::ConflictRowModel {
            id: id.to_owned(),
            hub_title: format!("ADR_{id}: Hub"),
            local_title: "Local".to_owned(),
            kind_text: "Same ADR, different content".to_owned(),
            agent_reason: None,
            ids: String::new(),
            diffs: Vec::new(),
        }
    }

    fn conflict_ids(setup: &Setup, cx: &mut TestAppContext) -> Vec<String> {
        setup.root.read_with(cx, |root, _| {
            root.conflicts
                .get("git@bitbucket.org:team/a.git")
                .map(|rows| rows.iter().map(|row| row.id.clone()).collect())
                .unwrap_or_default()
        })
    }

    #[gpui::test]
    fn sync_should_load_the_open_conflicts_of_each_repository(cx: &mut TestAppContext) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        *setup.syncer.open_conflicts.lock().unwrap() = vec![conflict_row("aa"), conflict_row("bb")];
        sync_and_settle(&setup, cx);
        assert_eq!(conflict_ids(&setup, cx), ["aa", "bb"]);
        setup.syncer.open_conflicts.lock().unwrap().clear();
        sync_and_settle(&setup, cx);
        assert!(conflict_ids(&setup, cx).is_empty());
    }

    #[gpui::test]
    fn resolving_should_disable_the_row_run_the_choice_and_refresh_the_list(
        cx: &mut TestAppContext,
    ) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        *setup.syncer.open_conflicts.lock().unwrap() = vec![conflict_row("aa"), conflict_row("bb")];
        *setup.syncer.resolve_outcome.lock().unwrap() = Ok(vec![conflict_row("bb")]);
        sync_and_settle(&setup, cx);

        setup.root.update(cx, |root, cx| {
            root.resolve_conflict("aa".to_owned(), Choice::Superseded, cx);
            root.resolve_conflict("aa".to_owned(), Choice::Theirs, cx);
        });
        setup
            .root
            .read_with(cx, |root, _| assert!(root.resolving.contains("aa")));
        // The Sync that follows a resolution reads the Local DB, where `aa` is closed now.
        *setup.syncer.open_conflicts.lock().unwrap() = vec![conflict_row("bb")];
        cx.run_until_parked();

        assert_eq!(
            *setup.syncer.resolutions.lock().unwrap(),
            [("A".to_owned(), "aa".to_owned(), Choice::Superseded)]
        );
        assert_eq!(conflict_ids(&setup, cx), ["bb"]);
        setup.root.read_with(cx, |root, _| {
            assert!(root.resolving.is_empty());
            assert!(root.notices.is_empty());
        });
    }

    #[gpui::test]
    fn a_failed_resolution_should_show_one_notice_and_enable_the_buttons_again(
        cx: &mut TestAppContext,
    ) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        *setup.syncer.open_conflicts.lock().unwrap() = vec![conflict_row("aa")];
        *setup.syncer.resolve_outcome.lock().unwrap() = Err("conflict is not open".to_owned());
        sync_and_settle(&setup, cx);
        for _ in 0..2 {
            setup.root.update(cx, |root, cx| {
                root.resolve_conflict("aa".to_owned(), Choice::Theirs, cx)
            });
            cx.run_until_parked();
        }
        assert_eq!(conflict_ids(&setup, cx), ["aa"]);
        setup.root.read_with(cx, |root, _| {
            assert!(root.resolving.is_empty());
            assert_eq!(root.notices.len(), 1);
            assert!(root.notices[0].contains("conflict is not open"));
        });
    }

    #[gpui::test]
    fn resolving_without_a_selected_repository_should_do_nothing(cx: &mut TestAppContext) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        setup.root.update(cx, |root, cx| {
            root.resolve_conflict("aa".to_owned(), Choice::Theirs, cx)
        });
        cx.run_until_parked();
        assert!(setup.syncer.resolutions.lock().unwrap().is_empty());
        setup
            .root
            .read_with(cx, |root, _| assert!(root.resolving.is_empty()));
    }

    #[gpui::test]
    fn a_resolution_finishing_after_sign_out_should_be_ignored(cx: &mut TestAppContext) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        setup.root.update(cx, |root, cx| {
            root.resolve_conflict("aa".to_owned(), Choice::Theirs, cx);
            root.end_signed_in_state(cx);
        });
        cx.run_until_parked();
        setup.root.read_with(cx, |root, _| {
            assert!(root.conflicts.is_empty() && root.notices.is_empty());
        });
    }

    fn saved_adrs(setup: &Setup, cx: &mut TestAppContext) -> Vec<String> {
        setup.root.read_with(cx, |root, _| {
            root.saved[0]
                .adrs
                .iter()
                .map(|a| a.adr_id.clone())
                .collect()
        })
    }

    #[gpui::test]
    fn import_should_store_the_adrs_from_the_project_link(cx: &mut TestAppContext) {
        let setup = setup_with(cx, project_with(vec![adr("fresh")]), true, None);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);
        open_import_and_link_all(&setup, cx);
        assert_eq!(saved_adrs(&setup, cx), vec!["fresh".to_owned()]);
        let on_disk = saved_repositories::load(setup.data_folder.path(), EMAIL).repositories;
        assert_eq!(on_disk[0].adrs, vec![adr("fresh")]);
    }

    #[gpui::test]
    fn sync_should_replace_the_adrs_save_them_and_stop_showing_syncing(cx: &mut TestAppContext) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        sync_and_settle(&setup, cx);
        assert_eq!(saved_adrs(&setup, cx), vec!["fresh".to_owned()]);
        let on_disk = saved_repositories::load(setup.data_folder.path(), EMAIL).repositories;
        assert_eq!(on_disk[0].adrs, vec![adr("fresh")]);
        setup.root.read_with(cx, |root, _| {
            assert!(!root.syncing && root.notices.is_empty());
        });
        assert_eq!(setup.syncer.calls.load(Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn sync_should_run_every_interval_and_not_before(cx: &mut TestAppContext) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        cx.executor().advance_clock(SYNC_INTERVAL / 2);
        cx.run_until_parked();
        assert_eq!(setup.syncer.calls.load(Ordering::SeqCst), 0);
        cx.executor().advance_clock(SYNC_INTERVAL / 2);
        cx.run_until_parked();
        assert_eq!(setup.syncer.calls.load(Ordering::SeqCst), 1);
        cx.executor().advance_clock(SYNC_INTERVAL);
        cx.run_until_parked();
        assert_eq!(setup.syncer.calls.load(Ordering::SeqCst), 2);
    }

    #[gpui::test]
    fn sync_should_stop_after_sign_out(cx: &mut TestAppContext) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        setup.root.update(cx, |root, cx| root.show_login(None, cx));
        cx.executor().advance_clock(SYNC_INTERVAL * 2);
        cx.run_until_parked();
        assert_eq!(setup.syncer.calls.load(Ordering::SeqCst), 0);
    }

    #[gpui::test]
    fn sync_should_do_nothing_with_nothing_imported(cx: &mut TestAppContext) {
        let setup = setup(cx);
        sign_in(&setup, cx);
        sync_and_settle(&setup, cx);
        assert_eq!(setup.syncer.calls.load(Ordering::SeqCst), 0);
        setup.root.read_with(cx, |root, _| assert!(!root.syncing));
    }

    #[gpui::test]
    fn a_sync_started_while_syncing_should_be_ignored(cx: &mut TestAppContext) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        setup.root.update(cx, |root, cx| {
            root.sync_now(cx);
            root.sync_now(cx);
        });
        cx.run_until_parked();
        assert_eq!(setup.syncer.calls.load(Ordering::SeqCst), 1);
    }

    #[gpui::test]
    fn a_failed_sync_should_keep_the_old_adrs_and_show_one_notice(cx: &mut TestAppContext) {
        let failure = CallError::Api(adrhub_sync_client::ApiFailure {
            status: 0,
            code: "network_error".into(),
            message: "down".into(),
        });
        let setup = signed_in_with_one_saved(cx, Err(failure));
        sync_and_settle(&setup, cx);
        sync_and_settle(&setup, cx);
        assert_eq!(saved_adrs(&setup, cx), vec!["old".to_owned()]);
        setup.root.read_with(cx, |root, _| {
            assert_eq!(root.notices.len(), 1);
            assert!(!root.syncing);
        });
    }

    #[gpui::test]
    fn a_rejected_session_during_sync_should_end_the_session_and_keep_the_adrs(
        cx: &mut TestAppContext,
    ) {
        let setup =
            signed_in_with_one_saved(cx, Err(CallError::AuthRejected(RejectReason::Expired)));
        sync_and_settle(&setup, cx);
        assert_eq!(*setup.rejected.lock().unwrap(), vec![RejectReason::Expired]);
        assert_eq!(saved_adrs(&setup, cx), vec!["old".to_owned()]);
    }

    #[gpui::test]
    fn a_sync_finishing_after_sign_out_should_not_touch_the_list_or_the_file(
        cx: &mut TestAppContext,
    ) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        setup.root.update(cx, |root, cx| {
            root.sync_now(cx);
            root.show_login(None, cx);
        });
        cx.run_until_parked();
        setup.root.read_with(cx, |root, _| {
            assert!(root.saved.is_empty() && !root.syncing);
        });
        let on_disk = saved_repositories::load(setup.data_folder.path(), EMAIL).repositories;
        assert_eq!(on_disk[0].adrs, vec![adr("old")]);
    }

    #[gpui::test]
    fn a_sync_from_a_previous_session_should_not_touch_the_new_session_of_the_same_email(
        cx: &mut TestAppContext,
    ) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        setup.root.update(cx, |root, cx| {
            root.sync_now(cx);
            root.show_login(None, cx);
        });
        sign_in(&setup, cx);
        setup.root.update(cx, |root, cx| {
            root.syncing = true;
            let stale_generation = root.sync_generation - 1;
            root.finish_sync(
                EMAIL.into(),
                stale_generation,
                CycleReport {
                    rejected: Some(RejectReason::Expired),
                    ..CycleReport::default()
                },
                cx,
            );
        });
        setup.root.read_with(cx, |root, _| assert!(root.syncing));
        assert!(setup.rejected.lock().unwrap().is_empty());
        assert_eq!(saved_adrs(&setup, cx), vec!["old".to_owned()]);
    }

    #[gpui::test]
    fn import_should_start_a_full_sync(cx: &mut TestAppContext) {
        let setup = setup_with(cx, project_with(vec![adr("fresh")]), true, None);
        make_bitbucket_repo(setup.scan_folder.path(), "a");
        sign_in(&setup, cx);
        open_import_and_link_all(&setup, cx);
        assert_eq!(setup.syncer.calls.load(Ordering::SeqCst), 1);
        assert_eq!(*setup.syncer.since_seen.lock().unwrap(), vec![None]);
    }

    #[gpui::test]
    fn refresh_should_sync_since_the_position_the_last_sync_stored(cx: &mut TestAppContext) {
        let setup = signed_in_with_one_saved(cx, project_with(vec![adr("fresh")]));
        sync_and_settle(&setup, cx);
        sync_and_settle(&setup, cx);
        assert_eq!(
            *setup.syncer.since_seen.lock().unwrap(),
            vec![None, Some("t1".to_owned())]
        );
    }

    #[gpui::test]
    fn a_failed_sync_should_not_move_the_stored_position(cx: &mut TestAppContext) {
        let failure = CallError::Api(adrhub_sync_client::ApiFailure {
            status: 0,
            code: "network_error".into(),
            message: "down".into(),
        });
        let setup = signed_in_with_one_saved(cx, Err(failure));
        sync_and_settle(&setup, cx);
        assert_eq!(position::load(setup.data_folder.path(), EMAIL), None);
    }
}
