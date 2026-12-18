//! Searching the Selected repository's Decision Records: the one-line search box above the
//! list, and the match rule the list filters with.
//!
//! The box takes text the way the chat input does (macOS text input, so capitals, dead keys
//! and input methods work), with the caret keys, Backspace, Delete, Cmd-V and Escape (clear).

use std::ops::Range;

use gpui::{
    App, Bounds, ClickEvent, Context, Element, ElementId, ElementInputHandler, Entity, FocusHandle,
    GlobalElementId, HighlightStyle, InspectorElementId, IntoElement, KeyDownEvent, LayoutId,
    Pixels, Render, Style, StyledText, UTF16Selection, Window, div, prelude::*, px, relative, svg,
};

use crate::{
    assets::SEARCH_ICON,
    features::chat::{draft::Draft, input::CaretText},
    theme,
};

pub const SEARCH_PLACEHOLDER: &str = "Search ADRs";

/// Whether a record whose text is `fields` matches `query`: every word of the query appears
/// somewhere in the fields, ignoring case. An empty query matches everything.
pub fn matches<'a>(query: &str, fields: impl IntoIterator<Item = &'a str>) -> bool {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if terms.is_empty() {
        return true;
    }
    let text = fields
        .into_iter()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("\n");
    terms.iter().all(|term| text.contains(term.as_str()))
}

/// The search box's state: the typed text and where its caret is.
pub struct SearchField {
    draft: Draft,
    focus: FocusHandle,
    /// Text an input method is still composing, as a byte range of the draft.
    marked: Option<Range<usize>>,
    /// The grey text shown while the box is empty.
    placeholder: &'static str,
}

impl SearchField {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            draft: Draft::new(""),
            focus: cx.focus_handle(),
            marked: None,
            placeholder: SEARCH_PLACEHOLDER,
        }
    }

    /// Changes what the empty box says, as when the list it filters changes.
    pub fn set_placeholder(&mut self, placeholder: &'static str, cx: &mut Context<Self>) {
        if self.placeholder != placeholder {
            self.placeholder = placeholder;
            cx.notify();
        }
    }

    /// What the User typed, as typed.
    pub fn query(&self) -> &str {
        self.draft.text()
    }

    /// Empties the box, as when another repository is selected.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.marked = None;
        self.edit(|draft| *draft = Draft::new(""), cx);
    }

    fn edit(&mut self, change: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        // A search is one line: pasted line breaks become spaces.
        change(&mut self.draft);
        if self.draft.text().contains('\n') {
            let flat = self.draft.text().replace('\n', " ");
            self.draft = Draft::new(flat);
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        match stroke.key.as_str() {
            "backspace" => self.edit(Draft::backspace, cx),
            "delete" => self.edit(Draft::delete_forward, cx),
            "left" => self.edit(Draft::move_left, cx),
            "right" => self.edit(Draft::move_right, cx),
            "home" | "up" => self.edit(Draft::home, cx),
            "end" | "down" => self.edit(Draft::end, cx),
            "escape" => self.clear(cx),
            "enter" => {}
            "v" if stroke.modifiers.platform => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.edit(|draft| draft.insert(&text), cx);
                }
            }
            // Everything else, typed letters included, goes to macOS text input.
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl gpui::EntityInputHandler for SearchField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let start = self.draft.utf16_to_utf8(range_utf16.start);
        let end = self.draft.utf16_to_utf8(range_utf16.end).max(start);
        *adjusted_range = Some(self.draft.utf8_to_utf16(start)..self.draft.utf8_to_utf16(end));
        Some(self.draft.text()[start..end].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let caret = self.draft.utf8_to_utf16(self.draft.caret());
        Some(UTF16Selection { range: caret..caret, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.marked.as_ref()?;
        Some(self.draft.utf8_to_utf16(marked.start)..self.draft.utf8_to_utf16(marked.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let marked = self.marked.take();
        self.edit(
            |draft| {
                let range = match range_utf16 {
                    Some(r) => draft.utf16_to_utf8(r.start)..draft.utf16_to_utf8(r.end),
                    None => marked.unwrap_or(draft.caret()..draft.caret()),
                };
                draft.replace_range(range, text);
            },
            cx,
        );
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.marked.take();
        let mut start = 0;
        self.edit(
            |draft| {
                let range = match range_utf16 {
                    Some(r) => draft.utf16_to_utf8(r.start)..draft.utf16_to_utf8(r.end),
                    None => previous.unwrap_or(draft.caret()..draft.caret()),
                };
                start = range.start;
                draft.replace_range(range, new_text);
            },
            cx,
        );
        if !new_text.is_empty() {
            self.marked = Some(start..start + new_text.len());
        }
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        true
    }
}

impl Render for SearchField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let query = self.draft.text().to_owned();
        let text = if query.is_empty() {
            let muted = HighlightStyle { color: Some(theme::muted().into()), ..HighlightStyle::default() };
            let placeholder = StyledText::new(self.placeholder)
                .with_highlights([(0..self.placeholder.len(), muted)]);
            CaretText::new(placeholder, focused.then_some(0), theme::accent())
        } else {
            let caret = focused.then(|| self.draft.caret().min(query.len()));
            CaretText::new(StyledText::new(query.clone()), caret, theme::accent())
        };
        div()
            .id("adr-search")
            .debug_selector(|| "adr-search".to_owned())
            .relative()
            .w_full()
            .h(px(40.0))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .rounded_lg()
            .border_1()
            .border_color(if focused { theme::accent() } else { theme::border() })
            .bg(theme::surface())
            .cursor_text()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.edit(|draft| draft.set_caret(usize::MAX), cx);
            }))
            .child(SearchCapture { field: cx.entity() })
            .child(
                svg()
                    .path(SEARCH_ICON)
                    .size(px(16.0))
                    .flex_none()
                    .text_color(theme::muted()),
            )
            .child(div().flex_1().min_w_0().overflow_hidden().text_sm().child(text))
            .when(!query.is_empty(), |field| {
                field.child(
                    div()
                        .id("adr-search-clear")
                        .debug_selector(|| "adr-search-clear".to_owned())
                        .flex_none()
                        .px_2()
                        .rounded_md()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::muted())
                        .cursor_pointer()
                        .hover(|hover| hover.bg(theme::track()).text_color(theme::text()))
                        .child("Clear")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.clear(cx);
                        })),
                )
            })
    }
}

/// An invisible element over the box that hands macOS text input to the field while it
/// has focus.
struct SearchCapture {
    field: Entity<SearchField>,
}

impl Element for SearchCapture {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        style.position = gpui::Position::Absolute;
        let zero: gpui::Length = px(0.).into();
        style.inset = gpui::Edges::all(zero);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.field.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.field.clone()), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn an_empty_query_should_match_everything() {
        assert!(matches("", ["anything"]));
        assert!(matches("   ", []));
    }

    #[test]
    fn every_word_should_appear_in_some_field_ignoring_case() {
        let fields = ["ADR-012", "Round tax on each line item", "billing/tax/*.ts"];
        assert!(matches("tax", fields));
        assert!(matches("adr-012 BILLING", fields));
        assert!(!matches("tax cents", fields));
    }
}
