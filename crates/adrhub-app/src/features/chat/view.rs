// ADR: Sam-ADR-010
//! Drawing the chat pane and its plain-text input.
//!
//! Replies are plain text with line breaks kept; each tool call is a muted line. The input
//! is a real text field: macOS delivers typed and composed text (see `input.rs`), the arrow
//! keys, Home, End, Backspace and Delete edit around a caret, Enter sends, Shift-Enter starts
//! a new line, Cmd-V pastes. The send button turns into a stop button while a reply runs.
//! No mouse selection, word jumps or undo.
// ADR: Sam-ADR-013

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, ClickEvent, Context, FontWeight, HighlightStyle, IntoElement, KeyDownEvent,
    Render, SharedString, StyledText, Window, div, prelude::*, px, svg,
};

use super::{
    Availability, ChatPane, CHECKING_LABEL, Decision, Entry, INPUT_PLACEHOLDER, NEW_CHAT_LABEL,
    NO_SELECTION_PLACEHOLDER, Permission, SUGGESTIONS, THINKING_LABEL,
    input::{CaretText, InputCapture},
};
use crate::{
    assets::{SEND_ICON, STOP_ICON, brand_mark},
    theme,
};

pub const CHAT_PANE_WIDTH: f32 = 440.0;
const MAX_INPUT_LINES: usize = 6;
const INPUT_LINE_HEIGHT: f32 = 20.0;
const ACTION_BUTTON_SIZE: f32 = 30.0;
const ICON_SIZE: f32 = 16.0;
const ACTION_FADE: Duration = Duration::from_millis(150);

/// How many input lines are shown for a draft of `line_count` lines; more scroll.
pub fn visible_lines(line_count: usize) -> usize {
    line_count.clamp(1, MAX_INPUT_LINES)
}

impl ChatPane {
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.accepts_text() {
            return;
        }
        let stroke = &event.keystroke;
        let mods = stroke.modifiers;
        match stroke.key.as_str() {
            "enter" if mods.shift => self.edit_draft(|draft| draft.insert("\n"), cx),
            "enter" => self.send_draft(cx),
            "backspace" => self.edit_draft(|draft| draft.backspace(), cx),
            "delete" => self.edit_draft(|draft| draft.delete_forward(), cx),
            "left" => self.edit_draft(|draft| draft.move_left(), cx),
            "right" => self.edit_draft(|draft| draft.move_right(), cx),
            "up" => self.edit_draft(|draft| draft.up(), cx),
            "down" => self.edit_draft(|draft| draft.down(), cx),
            "home" => self.edit_draft(|draft| draft.home(), cx),
            "end" => self.edit_draft(|draft| draft.end(), cx),
            "v" if mods.platform => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.edit_draft(|draft| draft.insert(&text), cx);
                }
            }
            // Everything else, typed letters included, goes to macOS text input.
            _ => return,
        }
        cx.stop_propagation();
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
        .px_4()
        .py_2p5()
        .rounded_2xl()
        .text_sm()
        .line_height(px(20.0))
        .when(from_user, |b| {
            b.self_end()
                .bg(theme::pill())
                .text_color(theme::pill_text())
                .font_weight(FontWeight::MEDIUM)
        })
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

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_5()
            .pt_6()
            .pb_4()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(brand_mark(28.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(self.title()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::muted())
                                    .truncate()
                                    .child("Answers from this repository's decisions"),
                            ),
                    ),
            )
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
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .px_1()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::muted())
                        .child("SUGGESTED"),
                )
                .children(SUGGESTIONS.iter().enumerate().map(|(i, text)| {
                    div()
                        .id(("chat-suggestion", i))
                        .debug_selector(move || format!("chat-suggestion-{i}"))
                        .px_4()
                        .py_2()
                        .rounded_xl()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::surface())
                        .text_sm()
                        .text_color(theme::text())
                        .cursor_pointer()
                        .hover(|h| h.bg(theme::surface_hover()).border_color(theme::accent()))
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
            (_, false) => disabled_input(NO_SELECTION_PLACEHOLDER)
                .debug_selector(|| "chat-input".to_owned())
                .into_any_element(),
            (Availability::Ready, true) => self.input_field(window, cx).into_any_element(),
        };

        div()
            .debug_selector(|| "chat-pane".to_owned())
            .w(px(CHAT_PANE_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::surface())
            .border_l_1()
            .border_color(theme::border())
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .px_5()
                    .pt_4()
                    .pb_5()
                    .child(body)
                    .children(suggestions)
                    .child(footer),
            )
    }
}

fn disabled_input(placeholder: &'static str) -> gpui::Div {
    div()
        .min_w_0()
        .px_4()
        .py_3()
        .rounded_2xl()
        .border_1()
        .border_color(theme::border())
        .bg(theme::bg())
        .text_sm()
        .text_color(theme::muted())
        .child(placeholder)
}

impl ChatPane {
    /// The text box with its send / stop button inside it.
    fn input_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.is_running();
        let shown = self.caret_shown(window);
        let draft = self.draft().to_owned();
        let blank = draft.trim().is_empty();
        let lines = visible_lines(draft.split('\n').count());
        let text = self.input_text(&draft, shown);

        let action = if running {
            action_button("chat-stop", STOP_ICON, true, cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.interrupt(cx)
            })).into_any_element()
        } else {
            action_button("chat-send", SEND_ICON, !blank, cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.send_draft(cx)
            })).into_any_element()
        };

        div()
            .id("chat-input")
            .debug_selector(|| "chat-input".to_owned())
            .relative()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .pt_3()
            .pb_3()
            .rounded_2xl()
            .border_1()
            .border_color(if shown { theme::accent() } else { theme::border() })
            .bg(theme::surface())
            .shadow_sm()
            .cursor_text()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.edit_draft(|draft| draft.set_caret(usize::MAX), cx);
            }))
            .child(InputCapture::new(cx.entity()))
            .child(
                div()
                    .id("chat-input-text")
                    .h(px(INPUT_LINE_HEIGHT * lines as f32))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_input)
                    .text_sm()
                    .line_height(px(INPUT_LINE_HEIGHT))
                    .child(text),
            )
            .child(div().flex().justify_end().child(action))
    }

    /// The draft (or the placeholder) with the caret at the caret position while the box has
    /// focus.
    fn input_text(&self, draft: &str, shown: bool) -> CaretText {
        let caret_color = theme::accent();
        if draft.is_empty() {
            let muted = HighlightStyle { color: Some(theme::muted().into()), ..HighlightStyle::default() };
            let text = StyledText::new(INPUT_PLACEHOLDER).with_highlights([(0..INPUT_PLACEHOLDER.len(), muted)]);
            return CaretText::new(text, shown.then_some(0), caret_color);
        }
        let caret = shown.then(|| self.caret().min(draft.len()));
        CaretText::new(StyledText::new(draft.to_owned()), caret, caret_color)
    }
}

/// A round button with an icon; it fades in whenever its role (send / stop) changes.
fn action_button(
    id: &'static str,
    icon: &'static str,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let (fill, icon_color) = if enabled {
        (theme::accent(), theme::pill_text())
    } else {
        (theme::border(), theme::muted())
    };
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .size(px(ACTION_BUTTON_SIZE))
        .flex_none()
        .flex()
        .justify_center()
        .items_center()
        .rounded_full()
        .bg(fill)
        .when(enabled, |button| {
            button.cursor_pointer().hover(|hover| hover.bg(theme::accent_hover()))
        })
        .child(svg().path(icon).size(px(ICON_SIZE)).flex_none().text_color(icon_color))
        .on_click(on_click)
        .with_animation(
            SharedString::from(format!("{id}-fade")),
            Animation::new(ACTION_FADE),
            |element, progress| element.opacity(progress),
        )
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
