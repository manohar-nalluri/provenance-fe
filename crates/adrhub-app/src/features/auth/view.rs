//! The sign-in screen. Shown whenever there is no Session; carries the reason
//! the previous Session ended, if any.

use gpui::{Context, IntoElement, Render, SharedString, Window, div, prelude::*, px};

use super::{Auth, EndReason};
use crate::theme;

pub struct LoginView {
    auth: Auth,
    error: Option<SharedString>,
    busy: bool,
}

impl LoginView {
    pub fn new(auth: Auth, reason: Option<EndReason>) -> Self {
        Self { auth, error: reason.map(|r| r.message().into()), busy: false }
    }

    /// Host calls this when a `SessionEvent::SignedOut` arrives.
    pub fn show_reason(&mut self, reason: Option<EndReason>, cx: &mut Context<Self>) {
        self.error = reason.map(|r| r.message().into());
        self.busy = false;
        cx.notify();
    }

    fn start_sign_in(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let auth = self.auth.clone();
        // Blocks until the browser round-trip ends; the outcome comes back as a SessionEvent.
        std::thread::spawn(move || auth.sign_in());
        cx.notify();
    }
}

impl Render for LoginView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy;
        div()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(theme::bg())
            .text_color(theme::text())
            .child(
                div()
                    .w(px(380.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_5()
                    .p_8()
                    .rounded_xl()
                    .bg(theme::surface())
                    .border_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .size(px(52.0))
                            .rounded_xl()
                            .bg(theme::accent())
                            .flex()
                            .justify_center()
                            .items_center()
                            .text_2xl()
                            .font_weight(gpui::FontWeight::BOLD)
                            .child("P"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .child(
                                div().text_2xl().font_weight(gpui::FontWeight::BOLD).child("Provenance"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme::muted())
                                    .child("Every architecture decision, in one place."),
                            ),
                    )
                    .child(
                        div()
                            .id("sign-in")
                            .w_full()
                            .py_2p5()
                            .rounded_lg()
                            .flex()
                            .justify_center()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .bg(if busy { theme::surface_hover() } else { theme::accent() })
                            .text_color(if busy { theme::muted() } else { theme::text() })
                            .when(!busy, |d| {
                                d.cursor_pointer().hover(|h| h.bg(theme::accent_hover()))
                            })
                            .child(if busy { "Waiting for your browser…" } else { "Continue with Google" })
                            .on_click(cx.listener(|this, _, _, cx| this.start_sign_in(cx))),
                    )
                    .children(self.error.clone().map(|e| {
                        div()
                            .w_full()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(theme::danger_bg())
                            .border_1()
                            .border_color(theme::danger())
                            .text_sm()
                            .text_color(theme::danger())
                            .child(e)
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::muted())
                            .child("Only foxsense.io accounts can sign in"),
                    ),
            )
    }
}
