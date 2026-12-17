//! The Add Guardrails dialog.

use gpui::{App, ClickEvent, FontWeight, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};

use crate::theme;

pub const DIALOG_TITLE: &str = "Add Guardrails";
pub const DIALOG_TEXT: &str = "Provenance writes a Guardrails file into this repository, lists it in git's local exclude \
     file so it is never committed, and checks changes against the repository's Decision Records.";
pub const HOOK_LABEL: &str = "Check every commit with a pre-commit hook (recommended)";
pub const SKILL_NONE_LABEL: &str =
    "Review skill: none. Provenance adds its own Decision Review skill to this repository.";
pub const CANCEL_LABEL: &str = "Cancel";
pub const ADD_LABEL: &str = "Add";

const DIALOG_WIDTH: f32 = 460.0;

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Handlers for the dialog's controls.
pub struct DialogHandlers {
    pub toggle_hook: Handler,
    pub cancel: Handler,
    pub add: Handler,
}

/// The dialog, with the hook checkbox `hook` ticked or not.
pub fn dialog(hook: bool, handlers: DialogHandlers) -> impl IntoElement {
    let DialogHandlers {
        toggle_hook,
        cancel,
        add,
    } = handlers;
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
                .child(
                    div()
                        .size(px(16.0))
                        .flex()
                        .justify_center()
                        .items_center()
                        .rounded_sm()
                        .border_1()
                        .border_color(theme::border())
                        .text_xs()
                        .child(if hook { "✓" } else { "" }),
                )
                .child(HOOK_LABEL)
                .on_click(toggle_hook),
        )
        .child(div().text_sm().child(SKILL_NONE_LABEL))
        .child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(button("guardrails-cancel", CANCEL_LABEL, false, cancel))
                .child(button("guardrails-add", ADD_LABEL, true, add)),
        )
}

fn button(id: &'static str, label: &'static str, primary: bool, on_click: Handler) -> impl IntoElement {
    let base = div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .px_4()
        .py_2()
        .rounded_full()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .child(label)
        .on_click(on_click);
    if primary {
        base.bg(theme::pill()).text_color(theme::pill_text())
    } else {
        base.border_1().border_color(theme::border())
    }
}
