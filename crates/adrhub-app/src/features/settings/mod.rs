//! The Settings popup, opened from the profile menu. Its one setting so far is the Agent that
//! new Conversations run. Every change is saved at once.

use std::{rc::Rc, sync::Arc};

use adrhub_agent::{AgentChoice, AgentKind, Connection};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    ParentElement, Render, Rgba, Styled, Task, Window, div, prelude::*, px,
};

use crate::theme;

pub const TITLE: &str = "Settings";
pub const OPEN_HINT: &str = "Choose your Agent";
pub const AGENT_LABEL: &str = "Agent";
pub const AGENT_TEXT: &str =
    "Runs new Chats and Tasks with your own sign-in. Chats and Tasks you already have keep the Agent they started with.";
pub const CHECKING_LABEL: &str = "Checking…";
pub const CHECK_AGAIN_LABEL: &str = "Check again";
pub const ACP_LABEL: &str = "Use ACP for Claude Code (experimental)";
pub const ACP_TEXT: &str =
    "A new way for the app to talk to Claude Code. The first Chat downloads an adapter of about 230 MB.";
pub const DONE_LABEL: &str = "Done";

const DIALOG_WIDTH: f32 = 480.0;
/// How dark the backdrop is (the same as the other popups').
const SCRIM_OPACITY: f32 = 0.35;

const AGENTS: [AgentKind; 2] = [AgentKind::ClaudeCode, AgentKind::Antigravity];

/// What the User gives up with an Agent, told before they pick it.
fn limits(agent: AgentKind) -> Option<&'static str> {
    match agent {
        AgentKind::ClaudeCode => None,
        AgentKind::Antigravity => Some("Can't search a repository's code in a Chat; it reads the files it is pointed to."),
    }
}

/// Whether an Agent can be used on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    Checking,
    /// Its version.
    Ready(String),
    /// Why not, and what to do about it.
    NotReady(String),
}

/// Looks at an Agent on this Mac: its version, or why it cannot be used. Blocking.
pub type Check = Arc<dyn Fn(AgentKind) -> Result<String, String> + Send + Sync>;
/// Saves a choice and puts it to use, or says why it could not.
pub type Choose = Rc<dyn Fn(AgentChoice, &mut App) -> Result<(), String>>;

pub struct Close;

pub struct SettingsDialog {
    choice: AgentChoice,
    readiness: [Readiness; AGENTS.len()],
    check: Check,
    choose: Choose,
    error: Option<String>,
    focus: FocusHandle,
    focused_once: bool,
    _checking: [Option<Task<()>>; AGENTS.len()],
}

impl EventEmitter<Close> for SettingsDialog {}

impl SettingsDialog {
    pub fn new(choice: AgentChoice, check: Check, choose: Choose, cx: &mut Context<Self>) -> Self {
        let mut dialog = Self {
            choice,
            readiness: AGENTS.map(|_| Readiness::Checking),
            check,
            choose,
            error: None,
            focus: cx.focus_handle(),
            focused_once: false,
            _checking: AGENTS.map(|_| None),
        };
        dialog.check_again(cx);
        dialog
    }

    pub fn choice(&self) -> AgentChoice {
        self.choice
    }

    pub fn readiness(&self, agent: AgentKind) -> &Readiness {
        &self.readiness[index(agent)]
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Looks at every Agent anew, e.g. after the User signed in to one.
    pub fn check_again(&mut self, cx: &mut Context<Self>) {
        for agent in AGENTS {
            self.readiness[index(agent)] = Readiness::Checking;
            let check = self.check.clone();
            let found = cx.background_spawn(async move { check(agent) });
            self._checking[index(agent)] = Some(cx.spawn(async move |this, cx| {
                let found = found.await;
                let _ = this.update(cx, |this, cx| {
                    this.readiness[index(agent)] = match found {
                        Ok(version) => Readiness::Ready(version),
                        Err(why) => Readiness::NotReady(why),
                    };
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    /// Picks `agent`, if it can be used.
    pub fn pick(&mut self, agent: AgentKind, cx: &mut Context<Self>) {
        if matches!(self.readiness(agent), Readiness::Ready(_)) {
            self.change(AgentChoice { agent, ..self.choice }, cx);
        }
    }

    pub fn toggle_acp(&mut self, cx: &mut Context<Self>) {
        let connection = match self.choice.connection {
            Connection::Headless => Connection::Acp,
            Connection::Acp => Connection::Headless,
        };
        self.change(AgentChoice { connection, ..self.choice }, cx);
    }

    fn change(&mut self, choice: AgentChoice, cx: &mut Context<Self>) {
        if choice == self.choice {
            return;
        }
        match (self.choose.clone())(choice, cx) {
            Ok(()) => {
                self.choice = choice;
                self.error = None;
            }
            Err(why) => self.error = Some(format!("Your choice was not saved: {why}")),
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(Close);
        }
    }

    fn agent_row(&self, agent: AgentKind, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.choice.agent == agent;
        let readiness = self.readiness(agent);
        let usable = matches!(readiness, Readiness::Ready(_));
        let (status, colour) = match readiness {
            Readiness::Checking => (CHECKING_LABEL.to_owned(), theme::muted()),
            Readiness::Ready(version) => (format!("Ready · {version}"), theme::success_text()),
            Readiness::NotReady(why) => (why.clone(), theme::danger_text()),
        };
        let id = match agent {
            AgentKind::ClaudeCode => "settings-claude-code",
            AgentKind::Antigravity => "settings-antigravity",
        };
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .flex()
            .items_start()
            .gap_3()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(if chosen { theme::accent() } else { theme::border() })
            .when(usable, |row| row.cursor_pointer().hover(|hover| hover.bg(theme::surface_hover())))
            .child(mark(chosen, true))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(agent.name()))
                    .child(div().text_xs().text_color(colour).child(status))
                    .when_some(limits(agent), |text, limits| {
                        text.child(div().text_xs().text_color(theme::muted()).child(limits))
                    }),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick(agent, cx)))
            .into_any_element()
    }

    fn acp_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("settings-acp")
            .debug_selector(|| "settings-acp".to_owned())
            .flex()
            .items_start()
            .gap_3()
            .px_3()
            .cursor_pointer()
            .child(mark(self.choice.connection == Connection::Acp, false))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().child(ACP_LABEL))
                    .child(div().text_xs().text_color(theme::muted()).child(ACP_TEXT)),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_acp(cx)))
    }
}

fn index(agent: AgentKind) -> usize {
    AGENTS.iter().position(|a| *a == agent).expect("every Agent is offered")
}

/// A round mark for one of several, a square one for on or off.
fn mark(on: bool, round: bool) -> impl IntoElement {
    div()
        .size(px(16.0))
        .flex_none()
        .flex()
        .justify_center()
        .items_center()
        .map(|mark| if round { mark.rounded_full() } else { mark.rounded_sm() })
        .border_1()
        .border_color(if on { theme::accent() } else { theme::border() })
        .when(on, |mark| mark.bg(theme::accent()).text_color(theme::pill_text()))
        .text_xs()
        .child(if on { "✓" } else { "" })
}

fn button(id: &'static str, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    let base = div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .px_4()
        .py_2()
        .rounded_full()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(label);
    if primary {
        base.bg(theme::pill()).text_color(theme::pill_text())
    } else {
        base.border_1().border_color(theme::border())
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !std::mem::replace(&mut self.focused_once, true) {
            // So that Escape closes it straight away.
            self.focus.focus(window, cx);
        }
        let not_ready = self.readiness.iter().any(|r| matches!(r, Readiness::NotReady(_)));
        div()
            .debug_selector(|| "settings-dialog".to_owned())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .w(px(DIALOG_WIDTH))
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .rounded_lg()
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::text())
            .child(div().text_lg().font_weight(FontWeight::BOLD).child(TITLE))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(AGENT_LABEL))
                    .child(div().text_xs().text_color(theme::muted()).child(AGENT_TEXT)),
            )
            .child(div().flex().flex_col().gap_2().children(AGENTS.map(|agent| self.agent_row(agent, cx))))
            .when(self.choice.agent == AgentKind::ClaudeCode, |dialog| dialog.child(self.acp_switch(cx)))
            .when_some(self.error.clone(), |dialog, why| {
                dialog.child(
                    div()
                        .debug_selector(|| "settings-error".to_owned())
                        .text_xs()
                        .text_color(theme::danger_text())
                        .child(why),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .when(not_ready, |buttons| {
                        buttons.child(
                            button("settings-check-again", CHECK_AGAIN_LABEL, false)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.check_again(cx))),
                        )
                    })
                    .child(
                        button("settings-done", DONE_LABEL, true)
                            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(Close))),
                    ),
            )
    }
}

/// The dialog over a dimmed backdrop, centred.
pub fn modal(view: Entity<SettingsDialog>) -> impl IntoElement {
    div()
        .debug_selector(|| "settings-backdrop".to_owned())
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_center()
        .bg(Rgba { a: SCRIM_OPACITY, ..theme::text() })
        .occlude()
        .child(view)
}

#[cfg(test)]
mod tests;
