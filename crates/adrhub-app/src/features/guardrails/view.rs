//! The Add Guardrails dialog: the pre-commit hook box and the review-skill picker.

use std::path::PathBuf;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    ParentElement, Render, Rgba, SharedString, Styled, Window, div, prelude::*, px,
};

use super::{FoundSkill, SkillChoice, filter_skills};
use crate::theme;

pub const DIALOG_TITLE: &str = "Add Guardrails";
pub const DIALOG_TEXT: &str = "Provenance writes a Guardrails file into this repository, lists it in git's local exclude \
     file so it is never committed, and checks changes against the repository's Decision Records.";
pub const HOOK_LABEL: &str = "Check every commit with a pre-commit hook (recommended)";
pub const SKILL_LABEL: &str = "Which review skill do you use? Decision Review runs with it.";
pub const FILTER_PLACEHOLDER: &str = "Type to filter skills…";
pub const NONE_LABEL: &str = "None: add Provenance's own Decision Review skill to this repository";
pub const CANCEL_LABEL: &str = "Cancel";
pub const ADD_LABEL: &str = "Add";

const DIALOG_WIDTH: f32 = 520.0;
/// How dark the backdrop behind the dialog is (the same as the Import popup's).
const SCRIM_OPACITY: f32 = 0.35;
const LIST_HEIGHT: f32 = 220.0;

/// What the User decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogEvent {
    Cancel,
    Add { hook: bool, skill: SkillChoice },
}

pub struct GuardrailsDialog {
    pub repository: PathBuf,
    hook: bool,
    skills: Vec<FoundSkill>,
    query: String,
    /// The picked skill's `SKILL.md`; `None` is the None option.
    chosen: Option<PathBuf>,
    focus: FocusHandle,
}

impl EventEmitter<DialogEvent> for GuardrailsDialog {}

impl GuardrailsDialog {
    pub fn new(repository: PathBuf, skills: Vec<FoundSkill>, cx: &mut Context<Self>) -> Self {
        Self {
            repository,
            hook: true,
            skills,
            query: String::new(),
            chosen: None,
            focus: cx.focus_handle(),
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        match stroke.key.as_str() {
            "backspace" => {
                self.query.pop();
            }
            "escape" => {
                cx.emit(DialogEvent::Cancel);
                return;
            }
            _ if stroke.modifiers.platform || stroke.modifiers.control => return,
            _ => match &stroke.key_char {
                Some(typed) if typed != "\r" && typed != "\n" => self.query.push_str(typed),
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn choice(&self) -> SkillChoice {
        self.chosen
            .as_ref()
            .and_then(|path| self.skills.iter().find(|s| &s.path == path))
            .map_or(SkillChoice::None, |skill| SkillChoice::Skill(skill.clone()))
    }
}

impl Render for GuardrailsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let placeholder = self.query.is_empty();
        let filter_text = if placeholder {
            FILTER_PLACEHOLDER.to_owned()
        } else if focused {
            format!("{}▏", self.query)
        } else {
            self.query.clone()
        };
        let rows: Vec<(Option<PathBuf>, SharedString)> = std::iter::once((None, NONE_LABEL.into()))
            .chain(filter_skills(&self.skills, &self.query).into_iter().map(|s| {
                (
                    Some(s.path.clone()),
                    format!("{} · {}", s.name, s.source.label()).into(),
                )
            }))
            .collect();
        let chosen = self.chosen.clone();

        div()
            .debug_selector(|| "guardrails-dialog".to_owned())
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
            .child(div().text_lg().font_weight(FontWeight::BOLD).child(DIALOG_TITLE))
            .child(div().text_sm().text_color(theme::muted()).child(DIALOG_TEXT))
            .child(
                div()
                    .id("guardrails-hook")
                    .debug_selector(|| "guardrails-hook".to_owned())
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_sm()
                    .child(checkbox(self.hook))
                    .child(HOOK_LABEL)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.hook = !this.hook;
                        cx.notify();
                    })),
            )
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(SKILL_LABEL))
            .child(
                div()
                    .id("guardrails-filter")
                    .debug_selector(|| "guardrails-filter".to_owned())
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(if focused { theme::accent() } else { theme::border() })
                    .bg(theme::bg())
                    .text_sm()
                    .text_color(if placeholder { theme::muted() } else { theme::text() })
                    .child(filter_text)
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.focus.focus(window, cx)
                    })),
            )
            .child(
                div()
                    .id("guardrails-skills")
                    .debug_selector(|| "guardrails-skills".to_owned())
                    .max_h(px(LIST_HEIGHT))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows.into_iter().enumerate().map(|(index, (path, label))| {
                        let selected = path == chosen;
                        div()
                            .id(("guardrails-skill", index))
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .text_sm()
                            .cursor_pointer()
                            .when(selected, |row| {
                                row.bg(theme::pill()).text_color(theme::pill_text())
                            })
                            .when(!selected, |row| row.hover(|h| h.bg(theme::surface_hover())))
                            .child(label)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.chosen = path.clone();
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("guardrails-cancel", CANCEL_LABEL, false).on_click(cx.listener(
                            |_, _: &ClickEvent, _, cx| cx.emit(DialogEvent::Cancel),
                        )),
                    )
                    .child(button("guardrails-add", ADD_LABEL, true).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            cx.emit(DialogEvent::Add {
                                hook: this.hook,
                                skill: this.choice(),
                            })
                        },
                    ))),
            )
    }
}

fn checkbox(ticked: bool) -> impl IntoElement {
    div()
        .size(px(16.0))
        .flex()
        .justify_center()
        .items_center()
        .rounded_sm()
        .border_1()
        .border_color(theme::border())
        .text_xs()
        .child(if ticked { "✓" } else { "" })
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

/// The dialog over a dimmed backdrop, centred.
pub fn modal(view: Entity<GuardrailsDialog>) -> impl IntoElement {
    let scrim = Rgba {
        a: SCRIM_OPACITY,
        ..theme::text()
    };
    div()
        .debug_selector(|| "guardrails-backdrop".to_owned())
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_center()
        .bg(scrim)
        .occlude()
        .child(view)
}
