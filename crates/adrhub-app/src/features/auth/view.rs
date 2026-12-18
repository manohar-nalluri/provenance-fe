//! The sign-in screen. Shown whenever there is no Session; carries the reason
//! the previous Session ended, if any.

use gpui::{
    Context, FontWeight, IntoElement, Render, SharedString, Window, div, img, prelude::*, px,
    relative, rgb,
};

use super::{Auth, EndReason};
use crate::{
    assets::{GOOGLE_G, brand_mark},
    theme,
};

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

/// What the brand panel says Provenance does, one line each, beside a dot in the logo's colours.
const HIGHLIGHTS: [(u32, &str); 3] = [
    (0xC0432A, "Ask Claude why a decision was made"),
    (0xE07A3F, "Guardrails check commits against your decisions"),
    (0xD99A4E, "Conflicting decisions surface for review"),
];

impl Render for LoginView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .bg(theme::bg())
            .text_color(theme::text())
            .child(brand_panel())
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_center()
                    .items_center()
                    .p_8()
                    .child(self.sign_in_column(cx)),
            )
    }
}

impl LoginView {
    fn sign_in_column(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(320.0))
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_3xl()
                            .font_weight(FontWeight::BOLD)
                            .child("Sign in"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme::muted())
                            .child("Pick up where your team left off."),
                    ),
            )
            .child(self.google_button(cx))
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
                    .text_color(theme::danger_text())
                    .child(e)
            }))
            .child(
                div()
                    .pt_4()
                    .border_t_1()
                    .border_color(theme::border())
                    .text_xs()
                    .text_color(theme::muted())
                    .child("Only foxsense.io accounts can sign in"),
            )
    }

    /// Google's light button style: white, a thin grey border and the coloured "G".
    fn google_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy;
        div()
            .id("sign-in")
            .w_full()
            .h(px(46.0))
            .px_4()
            .rounded_lg()
            .flex()
            .justify_center()
            .items_center()
            .gap_3()
            .border_1()
            .font_weight(FontWeight::MEDIUM)
            .map(|d| {
                if busy {
                    d.bg(theme::surface_hover())
                        .border_color(theme::border())
                        .text_color(theme::muted())
                        .child("Waiting for your browser…")
                } else {
                    d.bg(rgb(0xFFFFFF))
                        .border_color(rgb(0xDADCE0))
                        .text_color(rgb(0x1F1F1F))
                        .shadow_sm()
                        .cursor_pointer()
                        .hover(|h| h.bg(rgb(0xF8F9FA)).border_color(rgb(0xC6C9CE)))
                        .child(img(GOOGLE_G).size(px(18.0)).flex_none())
                        .child("Continue with Google")
                }
            })
            .on_click(cx.listener(|this, _, _, cx| this.start_sign_in(cx)))
    }
}

/// The dark left half: logo, name, tagline and what the app does.
fn brand_panel() -> impl IntoElement {
    let cream = rgb(0xF6F2EE);
    let soft = rgb(0xBFB2A6);
    div()
        .w(relative(0.46))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .justify_center()
        .gap_8()
        .px_12()
        .bg(rgb(0x1A1715))
        .text_color(cream)
        .child(brand_mark(112.0))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_3xl().font_weight(FontWeight::BOLD).child("Provenance"))
                .child(
                    div()
                        .text_base()
                        .text_color(soft)
                        .child("Every architecture decision, in one place."),
                ),
        )
        .child(div().flex().flex_col().gap_3().children(HIGHLIGHTS.map(|(dot, line)| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .text_color(soft)
                .child(div().size(px(8.0)).flex_none().rounded_full().bg(rgb(dot)))
                .child(line)
        })))
}
