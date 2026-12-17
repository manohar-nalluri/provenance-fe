// ADR: Sam-ADR-010
//! Drawing the chat pane and its plain-text input.
//!
//! Replies are plain text with line breaks kept; each tool call is a muted line. The input
//! takes typed characters, Backspace, Enter (send) and Shift-Enter (new line), and pastes
//! text with Cmd-V. No IME composition or selection yet.

use gpui::{
    ClickEvent, Context, FontWeight, IntoElement, KeyDownEvent, Render, SharedString, Window, div, prelude::*, px,
};

use super::{
    Availability, ChatPane, CHECKING_LABEL, Decision, Entry, INPUT_PLACEHOLDER, NEW_CHAT_LABEL,
    NO_SELECTION_PLACEHOLDER, Permission, SEND_LABEL, STOP_LABEL, SUGGESTIONS, THINKING_LABEL,
};
use crate::theme;

pub const CHAT_PANE_WIDTH: f32 = 340.0;

impl ChatPane {
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.selection.is_none() {
            return;
        }
        let stroke = &event.keystroke;
        let mods = stroke.modifiers;
        let mut draft = self.draft().to_owned();
        match stroke.key.as_str() {
            "enter" if mods.shift => draft.push('\n'),
            "enter" => {
                cx.stop_propagation();
                self.send_draft(cx);
                return;
            }
            "backspace" => {
                draft.pop();
            }
            "v" if mods.platform => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    draft.push_str(&text);
                }
            }
            _ if mods.platform || mods.control => return,
            _ => match &stroke.key_char {
                Some(typed) => draft.push_str(typed),
                None => return,
            },
        }
        cx.stop_propagation();
        self.set_draft(draft, cx);
    }

    fn title(&self) -> String {
        match &self.selection {
            Some(s) => format!(
                "Ask about {}",
                s.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            ),
            None => "Ask about a repository".to_owned(),
        }
    }
}

fn button(id: impl Into<SharedString>, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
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
            b.border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .hover(|h| h.bg(theme::surface_hover()))
        })
        .child(label)
}

fn bubble(text: String, from_user: bool) -> impl IntoElement {
    div()
        .max_w_full()
        .px_3()
        .py_2()
        .rounded_xl()
        .text_sm()
        .when(from_user, |b| b.self_end().bg(theme::pill()).text_color(theme::pill_text()))
        .when(!from_user, |b| b.self_start().bg(theme::bg()).text_color(theme::text()))
        .child(text)
}

fn muted_line(text: String) -> impl IntoElement {
    div().text_xs().text_color(theme::muted()).child(text)
}

fn tool_line(tool: &str, target: Option<&str>) -> String {
    // `mcp__adrhub__get_concepts` reads better as `get_concepts`.
    let name = tool.rsplit("__").next().unwrap_or(tool);
    match target {
        Some(target) => format!("↳ {name} {target}"),
        None => format!("↳ {name}"),
    }
}

impl Render for ChatPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let transcript = self.transcript().cloned().unwrap_or_default();
        let running = transcript.running;
        let selected = self.selection.is_some();
        let focused = self.focus.is_focused(window);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(div().font_weight(FontWeight::BOLD).truncate().child(self.title()))
            .when(selected && !transcript.is_empty(), |h| {
                h.child(
                    button("new-chat", NEW_CHAT_LABEL, false)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.new_chat(cx))),
                )
            });

        let mut lines: Vec<gpui::AnyElement> = Vec::new();
        for (index, entry) in transcript.entries.iter().enumerate() {
            lines.push(match entry {
                Entry::User(text) => bubble(text.clone(), true).into_any_element(),
                Entry::Agent(text) => bubble(text.clone(), false).into_any_element(),
                Entry::Tool { tool, target } => muted_line(tool_line(tool, target.as_deref())).into_any_element(),
                Entry::Stopped => muted_line("Stopped.".to_owned()).into_any_element(),
                Entry::Error(message) => div()
                    .text_xs()
                    .text_color(theme::danger_text())
                    .child(message.clone())
                    .into_any_element(),
                Entry::Permission(p) => permission_card(index, p, cx).into_any_element(),
            });
        }
        if running && !matches!(transcript.entries.last(), Some(Entry::Agent(_))) {
            lines.push(muted_line(THINKING_LABEL.to_owned()).into_any_element());
        }

        let body = div()
            .id("chat-transcript")
            .debug_selector(|| "chat-transcript".to_owned())
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            .children(lines);

        let suggestions = (selected && transcript.is_empty() && self.availability == Availability::Ready).then(|| {
            div().flex().flex_col().gap_2().children(SUGGESTIONS.iter().enumerate().map(|(i, text)| {
                div()
                    .id(("chat-suggestion", i))
                    .debug_selector(move || format!("chat-suggestion-{i}"))
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .border_1()
                    .border_color(theme::border())
                    .text_xs()
                    .text_color(theme::muted())
                    .cursor_pointer()
                    .hover(|h| h.bg(theme::surface_hover()))
                    .child(*text)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.send(text, cx)))
            }))
        });

        let footer = match (&self.availability, selected) {
            (Availability::Unavailable(why), _) => div()
                .debug_selector(|| "chat-unavailable".to_owned())
                .px_3()
                .py_2()
                .rounded_xl()
                .bg(theme::danger_bg())
                .text_sm()
                .text_color(theme::danger_text())
                .child(why.clone())
                .into_any_element(),
            (Availability::Checking, true) => muted_line(CHECKING_LABEL.to_owned()).into_any_element(),
            (_, false) => input_box(NO_SELECTION_PLACEHOLDER.to_owned(), true, false)
                .debug_selector(|| "chat-input".to_owned())
                .into_any_element(),
            (Availability::Ready, true) => {
                let draft = self.draft().to_owned();
                let (text, placeholder) =
                    if draft.is_empty() { (INPUT_PLACEHOLDER.to_owned(), true) } else { (draft, false) };
                let action = if running {
                    button("chat-stop", STOP_LABEL, false)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.interrupt(cx)))
                } else {
                    button("chat-send", SEND_LABEL, true)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.send_draft(cx)))
                };
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .child(
                        input_box(text, placeholder, focused && !running)
                            .id("chat-input")
                            .debug_selector(|| "chat-input".to_owned())
                            .flex_1()
                            .track_focus(&self.focus)
                            .on_key_down(cx.listener(Self::on_key))
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.focus.focus(window, cx))),
                    )
                    .child(action)
                    .into_any_element()
            }
        };

        div()
            .debug_selector(|| "chat-pane".to_owned())
            .w(px(CHAT_PANE_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme::surface())
            .border_l_1()
            .border_color(theme::border())
            .child(header)
            .child(body)
            .children(suggestions)
            .child(footer)
    }
}

fn input_box(text: String, placeholder: bool, caret: bool) -> gpui::Div {
    div()
        .min_w_0()
        .px_3()
        .py_2()
        .rounded_xl()
        .border_1()
        .border_color(if caret { theme::accent() } else { theme::border() })
        .bg(theme::bg())
        .text_sm()
        .text_color(if placeholder { theme::muted() } else { theme::text() })
        .child(if caret && !placeholder { format!("{text}▏") } else { text })
}

fn permission_card(index: usize, p: &Permission, cx: &mut Context<ChatPane>) -> impl IntoElement {
    let what = match &p.description {
        Some(d) => format!("The Agent wants to use {}: {d}", p.tool),
        None => format!("The Agent wants to use {}", p.tool),
    };
    let card = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_xl()
        .border_1()
        .border_color(theme::border())
        .bg(theme::warning_bg())
        .text_sm()
        .child(div().text_color(theme::warning_text()).child(what));
    match p.decision {
        Decision::Waiting => {
            let (allow, deny) = (p.request_id.clone(), p.request_id.clone());
            card.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button_indexed("chat-allow", index, "Allow", true)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.decide(&allow, true, cx))),
                    )
                    .child(
                        button_indexed("chat-deny", index, "Deny", false)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.decide(&deny, false, cx))),
                    ),
            )
        }
        decided => card.child(muted_line(
            match decided {
                Decision::Approved => "Allowed.",
                Decision::Denied => "Denied.",
                _ => "No longer waiting.",
            }
            .to_owned(),
        )),
    }
}

fn button_indexed(prefix: &'static str, index: usize, label: &'static str, primary: bool) -> gpui::Stateful<gpui::Div> {
    button(format!("{prefix}-{index}"), label, primary)
}
