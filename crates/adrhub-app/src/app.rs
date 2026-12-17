// ADR: Sam-ADR-003
// ADR: Sam-ADR-004
//! Process entry: opens the window and decides what it shows from the Session.
//! At launch the Session is restored silently; the sign-in screen appears
//! unless that works.

use std::path::PathBuf;

use gpui::{
    App, Bounds, Context, Entity, IntoElement, Render, SharedString, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};
use gpui_platform::application;

use crate::{
    agent_services::{self, AgentServices},
    features::{
        auth::{Auth, EndReason, LoginView, SessionEvent},
        home,
        repo_scan::RepositoryScan,
        startup::{StartupEvent, StartupView},
    },
    theme,
};

enum Screen {
    /// Checking the Keychain credential with Google.
    Restoring,
    SignedOut(Entity<LoginView>),
    /// Signed in, showing the startup checklist before the main window.
    Starting {
        view: Entity<StartupView>,
        email: SharedString,
        scan: Entity<RepositoryScan>,
    },
    SignedIn {
        email: SharedString,
        scan: Entity<RepositoryScan>,
        /// Path of the Selected repository.
        selected: Option<PathBuf>,
    },
    /// The Keychain could not be opened at all.
    Broken(SharedString),
}

struct Root {
    auth: Option<Auth>,
    screen: Screen,
    /// Folder the startup scan searches: the home folder.
    scan_root: Option<PathBuf>,
}

fn home_folder() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
}

impl Root {
    fn new(cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let auth = match Auth::new(move |event| {
            let _ = tx.try_send(event);
        }) {
            Ok(auth) => auth,
            Err(e) => {
                return Self {
                    auth: None,
                    screen: Screen::Broken(e.into()),
                    scan_root: None,
                };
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
        Self {
            auth: Some(auth),
            screen: Screen::Restoring,
            scan_root: home_folder(),
        }
    }

    fn apply(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::SignedIn { email } => {
                // Signed in through the browser: come back in front of it. The browser
                // also opens provenance://signed-in, which does this reliably in the
                // bundled app; this covers runs outside the bundle.
                if matches!(self.screen, Screen::SignedOut(_)) {
                    cx.activate(true);
                }
                self.start_up(email.into(), cx)
            }
            SessionEvent::SignedOut { reason } => self.show_login(reason, cx),
        }
        cx.notify();
    }

    fn start_up(&mut self, email: SharedString, cx: &mut Context<Self>) {
        // A repeated SignedIn must not restart the scan or swap the user.
        if matches!(
            self.screen,
            Screen::Starting { .. } | Screen::SignedIn { .. }
        ) {
            return;
        }
        let root = self.scan_root.clone();
        let scan = cx.new(|cx| RepositoryScan::new(root, cx));
        // The Main window re-renders as repositories arrive.
        cx.observe(&scan, |_, _, cx| cx.notify()).detach();
        let view = cx.new(|cx| StartupView::new(scan.clone(), cx));
        cx.subscribe(&view, |this, _, _: &StartupEvent, cx| {
            if let Screen::Starting { email, scan, .. } = &this.screen {
                this.screen = Screen::SignedIn {
                    email: email.clone(),
                    scan: scan.clone(),
                    selected: None,
                };
                cx.notify();
            }
        })
        .detach();
        self.screen = Screen::Starting { view, email, scan };
    }

    fn select(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Screen::SignedIn { selected, .. } = &mut self.screen {
            *selected = Some(path);
            cx.notify();
        }
    }

    fn show_login(&mut self, reason: Option<EndReason>, cx: &mut Context<Self>) {
        if let Screen::SignedOut(login) = &self.screen {
            login.update(cx, |login, cx| login.show_reason(reason, cx));
        } else if let Some(auth) = self.auth.clone() {
            self.screen = Screen::SignedOut(cx.new(|_| LoginView::new(auth, reason)));
        }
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

impl Render for Root {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.screen {
            Screen::Restoring => centered("Checking your session…").into_any_element(),
            Screen::SignedOut(login) => login.clone().into_any_element(),
            Screen::Starting { view, .. } => view.clone().into_any_element(),
            Screen::Broken(why) => {
                centered(format!("Cannot open the Keychain: {why}")).into_any_element()
            }
            Screen::SignedIn {
                email,
                scan,
                selected,
            } => home::view(
                email,
                scan.read(cx),
                self.scan_root.as_deref(),
                selected.as_deref(),
                &|path| Box::new(cx.listener(move |this, _, _, cx| this.select(path.clone(), cx))),
                cx.listener(|this, _, _, _| {
                    if let Some(auth) = this.auth.clone() {
                        std::thread::spawn(move || auth.sign_out());
                    }
                }),
            )
            .into_any_element(),
        }
    }
}

pub fn run() {
    application().run(|cx: &mut App| {
        // Conversations, waiting Tasks and held Initial Uploads pick up where they left off.
        match AgentServices::start(&agent_services::data_dir()) {
            Ok(services) => cx.set_global(services),
            Err(e) => eprintln!("provenance: the Agent is unavailable: {e}"),
        }
        let bounds = Bounds::centered(None, size(px(1000.0), px(680.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(720.0), px(560.0))),
                ..Default::default()
            },
            |_, cx| cx.new(Root::new),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::TestAppContext;
    use tempfile::TempDir;

    use super::*;
    use crate::features::repo_scan::{FIRST_BATCH, ScanMessage, ScanState};

    fn root_scanning(scan_root: Option<PathBuf>) -> Root {
        let auth = Auth::new(|_| {}).expect("auth wiring does not touch the Keychain");
        Root {
            auth: Some(auth),
            screen: Screen::Restoring,
            scan_root,
        }
    }

    fn signed_in(email: &str) -> SessionEvent {
        SessionEvent::SignedIn {
            email: email.into(),
        }
    }

    fn repository(name: &str) -> adrhub_git::Repository {
        adrhub_git::Repository {
            path: PathBuf::from(format!("/r/{name}")),
            remote_urls: vec!["u".into()],
        }
    }

    #[gpui::test]
    fn signing_in_should_show_startup_first(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        let root = cx.new(|_| root_scanning(Some(folder.path().to_path_buf())));
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::Starting { .. }))
        });
    }

    #[gpui::test]
    fn first_batch_should_open_the_main_window_while_the_scan_keeps_running(
        cx: &mut TestAppContext,
    ) {
        let folder = TempDir::new().unwrap();
        let root = cx.new(|_| root_scanning(Some(folder.path().to_path_buf())));
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        let scan = root.read_with(cx, |root, _| match &root.screen {
            Screen::Starting { scan, .. } => scan.clone(),
            _ => panic!("expected the startup screen"),
        });

        scan.update(cx, |scan, cx| {
            for index in 0..FIRST_BATCH {
                scan.apply(ScanMessage::Found(repository(&index.to_string())), cx);
            }
        });

        root.read_with(cx, |root, cx| match &root.screen {
            Screen::SignedIn { email, scan, .. } => {
                assert_eq!(email.as_ref(), "sam@foxsense.io");
                assert_eq!(scan.read(cx).state(), &ScanState::Running);
            }
            _ => panic!("expected the main window"),
        });
    }

    #[gpui::test]
    fn a_small_finished_scan_should_open_the_main_window(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        let root = cx.new(|_| root_scanning(Some(folder.path().to_path_buf())));
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        cx.run_until_parked();
        root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::SignedIn { .. }))
        });
    }

    #[gpui::test]
    fn a_scan_failure_should_still_reach_the_main_window_with_the_error(cx: &mut TestAppContext) {
        let root = cx.new(|_| root_scanning(None));
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        cx.run_until_parked();
        root.read_with(cx, |root, cx| match &root.screen {
            Screen::SignedIn { scan, .. } => {
                assert!(matches!(scan.read(cx).state(), ScanState::Failed(_)))
            }
            _ => panic!("expected the main window"),
        });
    }

    #[gpui::test]
    fn session_end_during_startup_should_show_login_and_never_reach_the_main_window(
        cx: &mut TestAppContext,
    ) {
        let folder = TempDir::new().unwrap();
        let root = cx.new(|_| root_scanning(Some(folder.path().to_path_buf())));
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx)
        });
        cx.run_until_parked();
        root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::SignedOut(_)))
        });
    }

    #[gpui::test]
    fn signing_in_again_after_sign_out_should_run_startup_again(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        let root = cx.new(|_| root_scanning(Some(folder.path().to_path_buf())));
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        cx.run_until_parked();
        root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx)
        });
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::Starting { .. }))
        });
    }

    fn signed_in_root(
        cx: &mut TestAppContext,
    ) -> (gpui::Entity<Root>, gpui::Entity<RepositoryScan>, TempDir) {
        let folder = TempDir::new().unwrap();
        let root = cx.new(|_| root_scanning(Some(folder.path().to_path_buf())));
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        cx.run_until_parked();
        let scan = root.read_with(cx, |root, _| match &root.screen {
            Screen::SignedIn { scan, .. } => scan.clone(),
            _ => panic!("expected the main window"),
        });
        (root, scan, folder)
    }

    #[gpui::test]
    fn select_should_mark_the_repository_selected(cx: &mut TestAppContext) {
        let (root, _scan, _folder) = signed_in_root(cx);
        root.update(cx, |root, cx| root.select(PathBuf::from("/r/a"), cx));
        root.read_with(cx, |root, _| match &root.screen {
            Screen::SignedIn { selected, .. } => {
                assert_eq!(selected.as_deref(), Some(Path::new("/r/a")))
            }
            _ => panic!("expected the main window"),
        });
    }

    #[gpui::test]
    fn select_should_be_ignored_when_not_signed_in(cx: &mut TestAppContext) {
        let root = cx.new(|_| root_scanning(None));
        root.update(cx, |root, cx| root.select(PathBuf::from("/r/a"), cx));
        root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::Restoring))
        });
    }

    #[gpui::test]
    fn selection_should_survive_new_repositories_arriving(cx: &mut TestAppContext) {
        let (root, scan, _folder) = signed_in_root(cx);
        root.update(cx, |root, cx| root.select(PathBuf::from("/r/a"), cx));
        scan.update(cx, |scan, cx| {
            scan.apply(ScanMessage::Found(repository("zzz")), cx)
        });
        root.read_with(cx, |root, _| match &root.screen {
            Screen::SignedIn { selected, .. } => {
                assert_eq!(selected.as_deref(), Some(Path::new("/r/a")))
            }
            _ => panic!("expected the main window"),
        });
    }

    #[gpui::test]
    fn signing_out_should_leave_the_main_window_and_drop_the_selection(cx: &mut TestAppContext) {
        let (root, _scan, _folder) = signed_in_root(cx);
        root.update(cx, |root, cx| root.select(PathBuf::from("/r/a"), cx));
        root.update(cx, |root, cx| {
            root.apply(SessionEvent::SignedOut { reason: None }, cx)
        });
        root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::SignedOut(_)));
        });
        root.update(cx, |root, cx| root.apply(signed_in("sam@foxsense.io"), cx));
        root.read_with(cx, |root, _| {
            assert!(matches!(root.screen, Screen::Starting { .. }));
        });
    }
}
