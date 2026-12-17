// ADR: Sam-ADR-010
//! The Main window's Reconciliation card for the Selected repository: draws [`card_model`]
//! and runs its actions (Reconcile, edit the Blocked Paths, the confirmed clean-up commit).
//! Everything that touches the Agent, the Local DB or git runs off the UI thread, behind
//! [`CardBackend`].

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use adrhub_agent::{Project, ProjectId};
use gpui::{
    ClickEvent, Context, FontWeight, IntoElement, PathPromptOptions, Render, SharedString, Task, Window, div,
    prelude::*,
};

use super::{
    card::{
        card_model, CardInputs, CardModel, Cleanup, Enforcement, Tone, ADD_PATH_LABEL, CANCEL_LABEL, CARD_TITLE,
        CONFIRM_CLEANUP_LABEL, NO_PATHS_LABEL, PATHS_LABEL,
    },
    cleanup_commit, GateStatus, InitialUploadGate, LocalDbRecords, Reconciliation,
};
use crate::theme;

/// How often the card re-reads while a reconciliation Task runs.
const POLL_EVERY: Duration = Duration::from_secs(2);

/// What the card reads and does. Calls block; the card makes them off the UI thread.
pub trait CardBackend: Send + Sync + 'static {
    fn gate(&self, project: &ProjectId) -> GateStatus;
    fn undecided(&self, project: &ProjectId) -> Option<Vec<String>>;
    fn enforcement(&self, repo: &Path) -> Result<Enforcement, String>;
    fn set_blocked_paths(&self, repo: &Path, paths: &[String]) -> Result<(), String>;
    fn reconcile(&self, project: &Project) -> Result<(), String>;
    fn cleanup(&self, repo: &Path, files: &[String]) -> Result<(), String>;
}

/// The app's [`CardBackend`]: the reconciliation machinery and the Local DB.
pub struct AppCardBackend {
    pub reconciliation: Arc<Reconciliation>,
    pub gate: Arc<InitialUploadGate>,
    pub hub: Arc<LocalDbRecords>,
}

impl CardBackend for AppCardBackend {
    fn gate(&self, project: &ProjectId) -> GateStatus {
        self.gate.status(project)
    }

    fn undecided(&self, project: &ProjectId) -> Option<Vec<String>> {
        self.reconciliation.undecided(project)
    }

    fn enforcement(&self, repo: &Path) -> Result<Enforcement, String> {
        self.hub.enforcement(repo)
    }

    fn set_blocked_paths(&self, repo: &Path, paths: &[String]) -> Result<(), String> {
        self.hub.set_blocked_paths(repo, paths)
    }

    fn reconcile(&self, project: &Project) -> Result<(), String> {
        // The gate follows the Task itself; the card only polls it.
        self.reconciliation.start(project).map(drop).map_err(|e| e.to_string())
    }

    fn cleanup(&self, repo: &Path, files: &[String]) -> Result<(), String> {
        cleanup_commit(repo, files)
    }
}

/// A picked file or folder as a Blocked Path: repo-relative, folders ending in `/`.
/// Refuses anything outside the repo.
pub fn repo_relative(repo: &Path, picked: &Path) -> Result<String, String> {
    let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (repo_c, picked_c) = (canonical(repo), canonical(picked));
    let rel = picked_c
        .strip_prefix(&repo_c)
        .map_err(|_| format!("{} is not inside this repository.", picked.display()))?;
    if rel.as_os_str().is_empty() {
        return Err("The whole repository cannot be a Blocked Path.".to_owned());
    }
    let mut path = rel.to_string_lossy().into_owned();
    if picked_c.is_dir() {
        path.push('/');
    }
    Ok(path)
}

/// What the card last read.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    gate: GateStatus,
    undecided: Option<Vec<String>>,
    enforcement: Option<Enforcement>,
}

pub struct ReconciliationCard {
    backend: Option<Arc<dyn CardBackend>>,
    project: Option<Project>,
    snapshot: Option<Snapshot>,
    confirming_cleanup: bool,
    message: Option<String>,
    _refresh: Option<Task<()>>,
    _poll: Option<Task<()>>,
}

impl ReconciliationCard {
    /// `backend` is `None` when the Agent could not start; the card then draws nothing.
    pub fn new(backend: Option<Arc<dyn CardBackend>>) -> Self {
        Self { backend, project: None, snapshot: None, confirming_cleanup: false, message: None, _refresh: None, _poll: None }
    }

    pub fn project(&self) -> Option<&Project> {
        self.project.as_ref()
    }

    /// Shows the Selected repository's reconciliation, re-reading it.
    pub fn select(&mut self, project: Option<Project>, cx: &mut Context<Self>) {
        if self.project == project {
            return;
        }
        self.project = project;
        self.snapshot = None;
        self.confirming_cleanup = false;
        self.message = None;
        self.refresh(cx);
    }

    /// The card as drawn now; `None` with no repository or no backend.
    pub fn model(&self) -> Option<CardModel> {
        self.backend.as_ref()?;
        self.project.as_ref()?;
        let snapshot = self.snapshot.as_ref();
        let gate = snapshot.map_or(GateStatus::NotStarted, |s| s.gate.clone());
        Some(card_model(CardInputs {
            gate: &gate,
            undecided: snapshot.and_then(|s| s.undecided.as_deref()),
            enforcement: snapshot.and_then(|s| s.enforcement.as_ref()),
            confirming_cleanup: self.confirming_cleanup,
            message: self.message.as_deref(),
        }))
    }

    /// Re-reads the gate, the undecided files and the Local DB in the background; keeps
    /// polling while a Task runs.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(project)) = (self.backend.clone(), self.project.clone()) else {
            return;
        };
        let read = cx.background_spawn(async move {
            Snapshot {
                gate: backend.gate(&project.id),
                undecided: backend.undecided(&project.id),
                enforcement: backend.enforcement(&project.working_folder).ok(),
            }
        });
        let for_project = self.project.clone();
        self._refresh = Some(cx.spawn(async move |this, cx| {
            let snapshot = read.await;
            let _ = this.update(cx, |card, cx| {
                if card.project != for_project {
                    return;
                }
                let running = matches!(snapshot.gate, GateStatus::Held { .. });
                card.snapshot = Some(snapshot);
                card._poll = running.then(|| {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(POLL_EVERY).await;
                        let _ = this.update(cx, |card, cx| card.refresh(cx));
                    })
                });
                cx.notify();
            });
        }));
    }

    /// Runs `work` off the UI thread, then shows its error (or `done`) and re-reads.
    fn run(
        &mut self,
        done: Option<&'static str>,
        work: impl FnOnce(&dyn CardBackend, &Project) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let (Some(backend), Some(project)) = (self.backend.clone(), self.project.clone()) else {
            return;
        };
        let for_project = project.clone();
        let task = cx.background_spawn(async move { work(backend.as_ref(), &project) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |card, cx| {
                if card.project.as_ref() != Some(&for_project) {
                    return;
                }
                card.message = match result {
                    Ok(()) => done.map(str::to_owned),
                    Err(e) => Some(e),
                };
                card.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn reconcile(&mut self, cx: &mut Context<Self>) {
        if let Some(snapshot) = &mut self.snapshot {
            // Shown as running at once; the next read confirms it.
            snapshot.gate = GateStatus::Held { task: adrhub_agent::ConversationId(String::new()) };
        }
        self.message = None;
        self.run(None, |backend, project| backend.reconcile(project), cx);
        cx.notify();
    }

    fn blocked(&self) -> Vec<String> {
        self.snapshot
            .as_ref()
            .and_then(|s| s.enforcement.as_ref())
            .map(|e| e.blocked.iter().map(|b| b.path.clone()).collect())
            .unwrap_or_default()
    }

    pub fn remove_path(&mut self, path: &str, cx: &mut Context<Self>) {
        let paths: Vec<String> = self.blocked().into_iter().filter(|p| p != path).collect();
        self.run(None, move |backend, project| backend.set_blocked_paths(&project.working_folder, &paths), cx);
    }

    /// Adds picked files or folders; those outside the repo are refused with a message.
    pub fn add_paths(&mut self, picked: &[PathBuf], cx: &mut Context<Self>) {
        let Some(project) = &self.project else { return };
        let mut paths = self.blocked();
        let mut refused = vec![];
        for p in picked {
            match repo_relative(&project.working_folder, p) {
                Ok(rel) if !paths.contains(&rel) => paths.push(rel),
                Ok(_) => {}
                Err(e) => refused.push(e),
            }
        }
        let refused = (!refused.is_empty()).then(|| refused.join(" "));
        let (backend, project) = match (self.backend.clone(), self.project.clone()) {
            (Some(b), Some(p)) => (b, p),
            _ => return,
        };
        let task = cx.background_spawn(async move { backend.set_blocked_paths(&project.working_folder, &paths) });
        let for_project = self.project.clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |card, cx| {
                if card.project != for_project {
                    return;
                }
                card.message = result.err().or(refused);
                card.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_paths(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Block".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |card, cx| card.add_paths(&paths, cx));
            }
        })
        .detach();
    }

    /// First click asks; [`Self::confirm_cleanup`] runs it.
    pub fn offer_cleanup(&mut self, cx: &mut Context<Self>) {
        self.confirming_cleanup = true;
        cx.notify();
    }

    pub fn cancel_cleanup(&mut self, cx: &mut Context<Self>) {
        self.confirming_cleanup = false;
        cx.notify();
    }

    pub fn confirm_cleanup(&mut self, cx: &mut Context<Self>) {
        let files = self
            .snapshot
            .as_ref()
            .and_then(|s| s.enforcement.as_ref())
            .map(|e| e.imported.clone())
            .unwrap_or_default();
        self.confirming_cleanup = false;
        self.run(
            Some("Committed the clean-up."),
            move |backend, project| backend.cleanup(&project.working_folder, &files),
            cx,
        );
        cx.notify();
    }
}

fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, primary: bool) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector)
        .flex_none()
        .px_3()
        .py_1()
        .rounded_lg()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .when(primary, |b| b.bg(theme::pill()).text_color(theme::pill_text()))
        .when(!primary, |b| {
            b.border_1().border_color(theme::border()).bg(theme::surface()).hover(|h| h.bg(theme::surface_hover()))
        })
        .child(label.into())
}

impl Render for ReconciliationCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(model) = self.model() else {
            return div().into_any_element();
        };
        let (bg, border, text) = match model.tone {
            Tone::Done => (theme::success_bg(), theme::border(), theme::success_text()),
            Tone::Warning => (theme::warning_bg(), theme::border(), theme::warning_text()),
            Tone::Neutral | Tone::Working => (theme::bg(), theme::border(), theme::text()),
        };
        let paths = div().flex().flex_col().gap_1().children(model.paths.iter().enumerate().map(|(i, row)| {
            let path = row.path.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_sm().truncate().child(row.path.clone()))
                        .child(div().text_xs().text_color(theme::muted()).child(row.detail.clone())),
                )
                .child(
                    button(format!("blocked-path-remove-{i}"), "Remove", false)
                        .on_click(cx.listener(move |card, _: &ClickEvent, _, cx| card.remove_path(&path, cx))),
                )
        }));
        div()
            .debug_selector(|| "reconciliation-card".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_xl()
            .bg(bg)
            .border_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().font_weight(FontWeight::BOLD).child(CARD_TITLE))
                    .when_some(model.reconcile, |row, label| {
                        row.child(
                            button("reconcile", label, true)
                                .on_click(cx.listener(|card, _: &ClickEvent, _, cx| card.reconcile(cx))),
                        )
                    }),
            )
            .child(div().text_sm().text_color(text).child(model.status.clone()))
            .children(model.undecided.iter().map(|f| div().text_xs().text_color(theme::muted()).child(f.clone())))
            .child(div().pt_2().text_xs().font_weight(FontWeight::SEMIBOLD).child(PATHS_LABEL))
            .when(model.paths.is_empty(), |c| c.child(div().text_xs().text_color(theme::muted()).child(NO_PATHS_LABEL)))
            .child(paths)
            .child(
                div().flex().child(
                    button("blocked-path-add", ADD_PATH_LABEL, false)
                        .on_click(cx.listener(|card, _: &ClickEvent, _, cx| card.pick_paths(cx))),
                ),
            )
            .map(|c| match model.cleanup.clone() {
                Cleanup::Hidden => c,
                Cleanup::Offer(label) => c.child(
                    div().flex().child(
                        button("cleanup-offer", label, false)
                            .on_click(cx.listener(|card, _: &ClickEvent, _, cx| card.offer_cleanup(cx))),
                    ),
                ),
                Cleanup::Confirm { question } => c
                    .child(div().text_sm().child(question))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                button("cleanup-confirm", CONFIRM_CLEANUP_LABEL, true)
                                    .on_click(cx.listener(|card, _: &ClickEvent, _, cx| card.confirm_cleanup(cx))),
                            )
                            .child(
                                button("cleanup-cancel", CANCEL_LABEL, false)
                                    .on_click(cx.listener(|card, _: &ClickEvent, _, cx| card.cancel_cleanup(cx))),
                            ),
                    ),
            })
            .when_some(model.message.clone(), |c, m| {
                c.child(div().debug_selector(|| "reconciliation-message".to_owned()).text_xs().child(m))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use gpui::{Entity, TestAppContext};

    use super::{super::card::BlockedPathRow, *};

    #[derive(Default)]
    struct FakeBackend {
        gate: Mutex<GateStatus>,
        enforcement: Mutex<Enforcement>,
        reconciled_for: Mutex<Vec<ProjectId>>,
        cleaned: Mutex<Vec<Vec<String>>>,
        fail_cleanup: bool,
    }

    impl CardBackend for FakeBackend {
        fn gate(&self, _: &ProjectId) -> GateStatus {
            self.gate.lock().unwrap().clone()
        }
        fn undecided(&self, _: &ProjectId) -> Option<Vec<String>> {
            None
        }
        fn enforcement(&self, _: &Path) -> Result<Enforcement, String> {
            Ok(self.enforcement.lock().unwrap().clone())
        }
        fn set_blocked_paths(&self, _: &Path, paths: &[String]) -> Result<(), String> {
            self.enforcement.lock().unwrap().blocked =
                paths.iter().map(|p| BlockedPathRow { path: p.clone(), detail: "Added by you".into() }).collect();
            Ok(())
        }
        fn reconcile(&self, project: &Project) -> Result<(), String> {
            self.reconciled_for.lock().unwrap().push(project.id.clone());
            *self.gate.lock().unwrap() = GateStatus::Released;
            Ok(())
        }
        fn cleanup(&self, _: &Path, files: &[String]) -> Result<(), String> {
            if self.fail_cleanup {
                return Err("git said no".into());
            }
            self.cleaned.lock().unwrap().push(files.to_vec());
            self.enforcement.lock().unwrap().imported.clear();
            Ok(())
        }
    }

    fn project(dir: &Path) -> Project {
        Project { id: ProjectId("git@github.com:acme/shop.git".into()), working_folder: dir.to_path_buf() }
    }

    fn open(cx: &mut TestAppContext, backend: Arc<FakeBackend>, dir: &Path) -> Entity<ReconciliationCard> {
        let card = cx.new(|_| ReconciliationCard::new(Some(backend)));
        card.update(cx, |c, cx| c.select(Some(project(dir)), cx));
        cx.run_until_parked();
        card
    }

    fn texts(cx: &mut TestAppContext, card: &Entity<ReconciliationCard>) -> Vec<String> {
        card.read_with(cx, |c, _| c.model().unwrap().texts())
    }

    #[gpui::test]
    fn with_no_repository_or_no_backend_nothing_is_drawn(cx: &mut TestAppContext) {
        let card = cx.new(|_| ReconciliationCard::new(Some(Arc::new(FakeBackend::default()))));
        assert!(card.read_with(cx, |c, _| c.model()).is_none());
        let dir = tempfile::tempdir().unwrap();
        let card = cx.new(|_| ReconciliationCard::new(None));
        card.update(cx, |c, cx| c.select(Some(project(dir.path())), cx));
        assert!(card.read_with(cx, |c, _| c.model()).is_none());
    }

    #[gpui::test]
    fn reconcile_starts_a_task_for_the_selected_repository(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let backend = Arc::new(FakeBackend::default());
        let card = open(cx, backend.clone(), dir.path());
        assert!(texts(cx, &card).contains(&"Reconcile".to_owned()));
        card.update(cx, |c, cx| c.reconcile(cx));
        cx.run_until_parked();
        assert_eq!(*backend.reconciled_for.lock().unwrap(), vec![project(dir.path()).id]);
    }

    #[gpui::test]
    fn paths_are_added_inside_the_repo_and_removed(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("specs")).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let backend = Arc::new(FakeBackend::default());
        let card = open(cx, backend.clone(), dir.path());
        card.update(cx, |c, cx| c.add_paths(&[dir.path().join("specs"), outside.path().to_path_buf()], cx));
        cx.run_until_parked();
        let shown = texts(cx, &card);
        assert!(shown.contains(&"specs/".to_owned()), "{shown:?}");
        assert!(shown.iter().any(|t| t.contains("is not inside this repository")), "{shown:?}");
        card.update(cx, |c, cx| c.remove_path("specs/", cx));
        cx.run_until_parked();
        assert!(texts(cx, &card).contains(&NO_PATHS_LABEL.to_owned()));
    }

    #[gpui::test]
    fn the_cleanup_commit_runs_only_after_confirming(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let backend = Arc::new(FakeBackend::default());
        *backend.enforcement.lock().unwrap() =
            Enforcement { reconciled: true, blocked: vec![], imported: vec!["docs/adr/0001.md".into()] };
        let card = open(cx, backend.clone(), dir.path());
        card.update(cx, |c, cx| c.offer_cleanup(cx));
        cx.run_until_parked();
        assert!(backend.cleaned.lock().unwrap().is_empty(), "asking deletes nothing");
        assert!(texts(cx, &card).contains(&CONFIRM_CLEANUP_LABEL.to_owned()));
        card.update(cx, |c, cx| c.confirm_cleanup(cx));
        cx.run_until_parked();
        assert_eq!(*backend.cleaned.lock().unwrap(), vec![vec!["docs/adr/0001.md".to_owned()]]);
        let shown = texts(cx, &card);
        assert!(shown.contains(&"Committed the clean-up.".to_owned()), "{shown:?}");
        assert!(card.read_with(cx, |c, _| c.model().unwrap().cleanup == Cleanup::Hidden));
    }

    #[gpui::test]
    fn a_failed_cleanup_says_why(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let backend = Arc::new(FakeBackend { fail_cleanup: true, ..Default::default() });
        *backend.enforcement.lock().unwrap() =
            Enforcement { reconciled: true, blocked: vec![], imported: vec!["specs/a.md".into()] };
        let card = open(cx, backend, dir.path());
        card.update(cx, |c, cx| c.confirm_cleanup(cx));
        cx.run_until_parked();
        assert!(texts(cx, &card).contains(&"git said no".to_owned()));
    }

    #[test]
    fn picked_paths_become_repo_relative_with_folders_ending_in_a_slash() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs/adr")).unwrap();
        std::fs::write(dir.path().join("GLOSSARY.md"), "").unwrap();
        assert_eq!(repo_relative(dir.path(), &dir.path().join("docs/adr")).unwrap(), "docs/adr/");
        assert_eq!(repo_relative(dir.path(), &dir.path().join("GLOSSARY.md")).unwrap(), "GLOSSARY.md");
        assert!(repo_relative(dir.path(), dir.path()).is_err());
        assert!(repo_relative(dir.path(), Path::new("/etc/hosts")).is_err());
    }
}
