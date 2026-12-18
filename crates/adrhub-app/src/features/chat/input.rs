// ADR: Sam-ADR-013
//! Lets macOS deliver typed text, composed text and pasted text to the chat input, so
//! capitals, dead keys and input methods behave as in any other Mac app.

use std::ops::Range;

use gpui::{
    App, Bounds, Context, Element, ElementId, ElementInputHandler, Entity, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Rgba, Style, StyledText, UTF16Selection, Window, fill,
    point, px, relative, size,
};

use super::{Availability, ChatPane};

impl ChatPane {
    pub(super) fn accepts_text(&self) -> bool {
        self.selection.is_some() && self.availability == Availability::Ready
    }
}

impl gpui::EntityInputHandler for ChatPane {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let chat = self.current()?;
        let start = chat.draft.utf16_to_utf8(range_utf16.start);
        let end = chat.draft.utf16_to_utf8(range_utf16.end).max(start);
        *adjusted_range = Some(chat.draft.utf8_to_utf16(start)..chat.draft.utf8_to_utf16(end));
        Some(chat.draft.text()[start..end].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let chat = self.current()?;
        let caret = chat.draft.utf8_to_utf16(chat.draft.caret());
        Some(UTF16Selection {
            range: caret..caret,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let chat = self.current()?;
        let marked = self.marked.as_ref()?;
        Some(chat.draft.utf8_to_utf16(marked.start)..chat.draft.utf8_to_utf16(marked.end))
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
        if !self.accepts_text() {
            return;
        }
        let marked = self.marked.take();
        let text = text.to_owned();
        self.edit_draft(
            move |draft| {
                let range = match range_utf16 {
                    Some(range) => draft.utf16_to_utf8(range.start)..draft.utf16_to_utf8(range.end),
                    None => marked.unwrap_or(draft.caret()..draft.caret()),
                };
                draft.replace_range(range, &text);
            },
            cx,
        );
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_text() {
            return;
        }
        let previous = self.marked.take();
        let text = new_text.to_owned();
        let mut start = 0;
        self.edit_draft(
            |draft| {
                let range = match range_utf16 {
                    Some(range) => draft.utf16_to_utf8(range.start)..draft.utf16_to_utf8(range.end),
                    None => previous.unwrap_or(draft.caret()..draft.caret()),
                };
                start = range.start;
                draft.replace_range(range, &text);
            },
            cx,
        );
        if !new_text.is_empty() {
            self.marked = Some(start..start + new_text.len());
        }
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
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
        self.accepts_text()
    }
}

/// An invisible element that fills the input box and hands the focused pane's text input
/// to macOS while it is painted.
pub(super) struct InputCapture {
    pane: Entity<ChatPane>,
}

impl InputCapture {
    pub(super) fn new(pane: Entity<ChatPane>) -> Self {
        Self { pane }
    }
}

impl Element for InputCapture {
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
        let zero: gpui::Length = gpui::px(0.).into();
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
        let focus = self.pane.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.pane.clone()),
            cx,
        );
    }
}

const CARET_WIDTH: f32 = 1.5;

/// The input's text with a caret drawn at a byte index as a thin bar, so it never moves the
/// text and does not depend on any font having a caret character.
pub(crate) struct CaretText {
    text: StyledText,
    caret: Option<usize>,
    color: Rgba,
}

impl CaretText {
    pub(crate) fn new(text: StyledText, caret: Option<usize>, color: Rgba) -> Self {
        Self { text, caret, color }
    }
}

impl Element for CaretText {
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
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.text.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .prepaint(id, inspector_id, bounds, state, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text
            .paint(id, inspector_id, bounds, state, prepaint, window, cx);
        let Some(index) = self.caret else { return };
        let layout = self.text.layout();
        let Some(origin) = layout.position_for_index(index) else {
            return;
        };
        let bar = Bounds::new(
            point(origin.x, origin.y),
            size(px(CARET_WIDTH), layout.line_height()),
        );
        window.paint_quad(fill(bar, self.color));
    }
}
