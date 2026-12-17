//! Process entry: opens the window and decides what it shows from the Session.
//! At launch the Session is restored silently; the sign-in screen appears
//! unless that works.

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
    },
    theme,
};

enum Screen {
    /// Checking the Keychain credential with Google.
    Restoring,
    SignedOut(Entity<LoginView>),
    SignedIn { email: SharedString },
    /// The Keychain could not be opened at all.
    Broken(SharedString),
}

struct Root {
    auth: Option<Auth>,
    screen: Screen,
}

impl Root {
    fn new(cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let auth = match Auth::new(move |event| {
            let _ = tx.try_send(event);
        }) {
            Ok(auth) => auth,
            Err(e) => return Self { auth: None, screen: Screen::Broken(e.into()) },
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
        Self { auth: Some(auth), screen: Screen::Restoring }
    }

    fn apply(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::SignedIn { email } => self.screen = Screen::SignedIn { email: email.into() },
            SessionEvent::SignedOut { reason } => self.show_login(reason, cx),
        }
        cx.notify();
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
            Screen::Broken(why) => centered(format!("Cannot open the Keychain: {why}")).into_any_element(),
            Screen::SignedIn { email } => home::view(
                email,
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
