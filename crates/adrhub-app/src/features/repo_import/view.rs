// ADR: Sam-ADR-008
// ADR: Sam-ADR-011
// ADR: Sam-ADR-013
//! The Import popup: lists writable Bitbucket repositories, lets the User pick
//! some and shows each link's progress.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, FontWeight, IntoElement,
    KeyDownEvent, MouseDownEvent, Render, Rgba, SharedString, Subscription, Window, div,
    prelude::*, px,
};

use super::{
    model::{Access, Candidate, ImportModel, LinkState},
    scanning,
};
use crate::{features::repo_scan::ScanState, theme};

const POPUP_WIDTH: f32 = 480.0;
const POPUP_HEIGHT: f32 = 520.0;
const SCRIM_OPACITY: f32 = 0.35;
const BRAND_MARK_SIZE: f32 = 36.0;
const BADGE_SIZE: f32 = 32.0;
const CHECKBOX_SIZE: f32 = 18.0;
const PRODUCT_NAME: &str = "Provenance";
const SUBTITLE: &str = "Choose repositories to import";
const REPOSITORIES_LABEL: &str = "REPOSITORIES";
const SELECT_ALL_LABEL: &str = "Select all";
const CLOSE_LABEL: &str = "Close";
const RETRY_LABEL: &str = "Retry";
const IMPORTED_LABEL: &str = "Imported";
const SESSION_ENDED_MESSAGE: &str = "Your session ended. Sign in again.";
/// A background token and the token drawn on it.
type ColourPair = (fn() -> Rgba, fn() -> Rgba);
/// Fill and text of the disabled primary button; `muted` on `border` is below 4.5:1.
const DISABLED_PILL: ColourPair = (theme::bg, theme::muted);
/// Fill and glyph colour of a checked checkbox.
const CHECKED_BOX: ColourPair = (theme::accent, theme::pill_text);

pub enum ImportViewEvent {
    Close,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmptyState {
    NoneFound,
    NoneWritable,
    AllImported,
    ScanFailed(String),
}

impl EmptyState {
    pub fn message(&self) -> String {
        match self {
            Self::NoneFound => "No Bitbucket repositories found".to_owned(),
            Self::NoneWritable => "No repositories you can push to".to_owned(),
            Self::AllImported => {
                "All your writable Bitbucket repositories are already imported".to_owned()
            }
            Self::ScanFailed(message) => message.clone(),
        }
    }

    fn is_error(&self) -> bool {
        matches!(self, Self::ScanFailed(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowStatus {
    Hidden,
    Checking,
    Ready { selected: bool },
    Linking,
    Linked,
    Failed(String),
    Unavailable(String),
}

impl RowStatus {
    /// The text shown on the right of the row, if any.
    pub fn label(&self) -> Option<String> {
        match self {
            Self::Hidden | Self::Ready { .. } => None,
            Self::Checking => Some("Checking access…".to_owned()),
            Self::Linking => Some("Linking…".to_owned()),
            Self::Linked => Some(IMPORTED_LABEL.to_owned()),
            Self::Failed(message) => Some(message.clone()),
            Self::Unavailable(reason) => Some(format!("Can't check: {reason}")),
        }
    }

    pub fn can_retry(&self) -> bool {
        matches!(self, Self::Failed(_))
    }

    pub fn can_toggle(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    fn checked(&self) -> bool {
        matches!(self, Self::Ready { selected: true })
    }
}

/// Picks what the list area shows when no row can be listed, once everything is checked.
///
/// Args:
///     candidates: Every candidate, `Denied` ones included.
///     scan_failed: The scan's failure message, if it failed.
///     had_imports: Whether the User already has Imported repositories.
///
/// Returns:
///     `None` when at least one row is listed.
pub fn empty_state(
    candidates: &[Candidate],
    scan_failed: Option<&str>,
    had_imports: bool,
) -> Option<EmptyState> {
    if !visible_candidates(candidates).is_empty() {
        return None;
    }
    if let Some(message) = scan_failed {
        return Some(EmptyState::ScanFailed(message.to_owned()));
    }
    if !candidates.is_empty() {
        return Some(EmptyState::NoneWritable);
    }
    if had_imports {
        Some(EmptyState::AllImported)
    } else {
        Some(EmptyState::NoneFound)
    }
}

pub fn button_label(selected: usize, linking: bool) -> String {
    match (linking, selected) {
        (true, _) => "Importing…".to_owned(),
        (false, 1) => "Import 1 repository".to_owned(),
        (false, count) => format!("Import {count} repositories"),
    }
}

pub fn button_enabled(selected: usize, linking: bool, session_ended: bool) -> bool {
    selected > 0 && !linking && !session_ended
}

/// The Close button is hidden while a link call runs so the result is seen.
pub fn close_available(linking: bool) -> bool {
    !linking
}

/// Every candidate except `Denied` ones, which the User cannot import.
pub fn visible_candidates(candidates: &[Candidate]) -> Vec<&Candidate> {
    candidates
        .iter()
        .filter(|candidate| candidate.access != Access::Denied)
        .collect()
}

pub fn any_linking(candidates: &[Candidate]) -> bool {
    candidates
        .iter()
        .any(|candidate| candidate.link == LinkState::Linking)
}

/// Paths [`ImportModel::confirm`] will send for linking.
pub fn paths_to_confirm(candidates: &[Candidate]) -> Vec<PathBuf> {
    candidates
        .iter()
        .filter(|candidate| {
            candidate.selected
                && candidate.access == Access::Writable
                && candidate.link == LinkState::Idle
        })
        .map(|candidate| candidate.path.clone())
        .collect()
}

/// Whether the popup closes on its own after the User pressed Import.
///
/// Args:
///     confirmed_paths: Every path sent for linking from this popup.
///     candidates: The model's candidates.
///
/// Returns:
///     True only when every confirmed path is `Linked` and no writable row
///     waits, selected, for the next Import press; a failed, linking or
///     drained (back to `Idle`) row keeps the popup open.
pub fn should_auto_close(confirmed_paths: &HashSet<PathBuf>, candidates: &[Candidate]) -> bool {
    !confirmed_paths.is_empty()
        && paths_to_confirm(candidates).is_empty()
        && confirmed_paths.iter().all(|path| {
            candidates
                .iter()
                .any(|candidate| &candidate.path == path && candidate.link == LinkState::Linked)
        })
}

pub fn row_status(candidate: &Candidate, reason: Option<&str>) -> RowStatus {
    match (&candidate.link, &candidate.access) {
        (_, Access::Denied) => RowStatus::Hidden,
        (LinkState::Linking, _) => RowStatus::Linking,
        (LinkState::Linked, _) => RowStatus::Linked,
        (LinkState::Failed(message), _) => RowStatus::Failed(message.clone()),
        (LinkState::Idle, Access::Checking) => RowStatus::Checking,
        (LinkState::Idle, Access::Writable) => RowStatus::Ready {
            selected: candidate.selected,
        },
        (LinkState::Idle, Access::Unavailable(own_reason)) => {
            RowStatus::Unavailable(reason.unwrap_or(own_reason).to_owned())
        }
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn first_letter(name: &str) -> char {
    name.chars().next().unwrap_or('?')
}

pub struct ImportView {
    model: Entity<ImportModel>,
    had_imports: bool,
    confirmed_paths: HashSet<PathBuf>,
    closed: bool,
    focus: FocusHandle,
    focus_taken: bool,
    _observation: Subscription,
}

impl EventEmitter<ImportViewEvent> for ImportView {}

impl ImportView {
    pub fn new(model: Entity<ImportModel>, cx: &mut Context<Self>) -> Self {
        let observation = cx.observe(&model, |this, model, cx| {
            if should_auto_close(&this.confirmed_paths, model.read(cx).candidates()) {
                this.close(cx);
            }
            cx.notify();
        });
        Self {
            model,
            had_imports: false,
            confirmed_paths: HashSet::new(),
            closed: false,
            focus: cx.focus_handle(),
            focus_taken: false,
            _observation: observation,
        }
    }

    /// Tells the view the User already has Imported repositories, so an empty
    /// list reads "already imported" instead of "none found".
    pub fn with_all_imported_hint(mut self, had_imports: bool) -> Self {
        self.had_imports = had_imports;
        self
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let chosen = paths_to_confirm(self.model.read(cx).candidates());
        self.confirmed_paths.extend(chosen);
        self.model.update(cx, |model, cx| model.confirm(cx));
    }

    /// Closes from outside the Close button (backdrop click, Esc), under the same rule:
    /// never while a row is still linking.
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        let linking = any_linking(self.model.read(cx).candidates());
        if close_available(linking) {
            self.close(cx);
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.closed = true;
        cx.emit(ImportViewEvent::Close);
    }

    fn render_row(
        &self,
        candidate: &Candidate,
        status: RowStatus,
        session_ended: bool,
    ) -> impl IntoElement + use<> {
        let name = folder_name(&candidate.path);
        let path = candidate.path.clone();
        let toggle_model = self.model.clone();
        let toggle_path = path.clone();
        let retry_model = self.model.clone();
        let can_toggle = status.can_toggle();
        let row_selector = format!("import-row-{name}");
        let url_selector = format!("remote-url-{name}");
        let retry_selector = format!("retry-{name}");
        let unavailable = match &status {
            RowStatus::Unavailable(_) => status.label(),
            _ => None,
        };
        let summary = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(checkbox(status.checked(), can_toggle))
            .child(letter_badge(&name))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .child(name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::muted())
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .debug_selector(move || url_selector)
                            .child(candidate.remote_url.clone()),
                    ),
            )
            .child(status_marker(&status));
        div()
            .id(SharedString::from(path.display().to_string()))
            .debug_selector(move || row_selector)
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_xl()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .when(can_toggle, |row| {
                row.cursor_pointer()
                    .hover(|hover| hover.bg(theme::surface_hover()))
                    .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        toggle_model.update(cx, |model, cx| {
                            model.toggle(&toggle_path);
                            cx.notify();
                        });
                    })
            })
            .child(summary)
            .when_some(unavailable, |row, label| {
                row.child(div().text_xs().text_color(theme::muted()).child(label))
            })
            .when_some(
                status.label().filter(|_| status.can_retry()),
                |row, message| {
                    let retry = retry_button(path.clone(), retry_selector, !session_ended).when(
                        !session_ended,
                        |button| {
                            button.on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                retry_model.update(cx, |model, cx| model.retry(&path, cx));
                            })
                        },
                    );
                    row.child(failure_line(message, retry))
                },
            )
    }
}

fn checkbox(checked: bool, enabled: bool) -> impl IntoElement {
    let (checked_fill, check_mark) = CHECKED_BOX;
    let (background, border) = match (checked, enabled) {
        (true, _) => (checked_fill(), checked_fill()),
        (false, true) => (theme::surface(), theme::border()),
        (false, false) => (theme::bg(), theme::border()),
    };
    div()
        .size(px(CHECKBOX_SIZE))
        .flex_none()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(background)
        .flex()
        .justify_center()
        .items_center()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(check_mark())
        .when(checked, |checkbox| checkbox.child("✓"))
}

fn letter_badge(name: &str) -> impl IntoElement + use<> {
    let letter = first_letter(name);
    div()
        .size(px(BADGE_SIZE))
        .flex_none()
        .rounded_lg()
        .bg(theme::badge_tint(letter))
        .text_color(theme::badge_text(letter))
        .flex()
        .justify_center()
        .items_center()
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .child(letter.to_uppercase().to_string())
}

fn status_marker(status: &RowStatus) -> impl IntoElement + use<> {
    let marker = div().flex_none().text_xs();
    match status {
        RowStatus::Linked => marker
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_full()
            .bg(theme::success_bg())
            .text_color(theme::success_text())
            .font_weight(FontWeight::SEMIBOLD)
            .child("✓")
            .child(IMPORTED_LABEL),
        RowStatus::Checking | RowStatus::Linking => marker
            .text_color(theme::muted())
            .whitespace_nowrap()
            .children(status.label()),
        RowStatus::Hidden
        | RowStatus::Ready { .. }
        | RowStatus::Failed(_)
        | RowStatus::Unavailable(_) => marker,
    }
}

fn failure_line(message: String, retry: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(theme::danger_bg())
        .text_xs()
        .text_color(theme::danger_text())
        .child(div().flex_1().min_w_0().child(message))
        .child(retry)
}

/// A Retry button; when not `enabled` it is dimmed and its selector ends in `-disabled`.
fn retry_button(path: PathBuf, selector: String, enabled: bool) -> gpui::Stateful<gpui::Div> {
    let selector = if enabled {
        selector
    } else {
        format!("{selector}-disabled")
    };
    let button = ghost_button(
        SharedString::from(format!("retry-{}", path.display())),
        RETRY_LABEL,
        enabled,
    )
    .debug_selector(move || selector);
    if enabled {
        button.text_color(theme::danger_text())
    } else {
        button.text_color(theme::muted())
    }
}

fn ghost_button(
    id: impl Into<SharedString>,
    label: &'static str,
    enabled: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .px_3()
        .py_1()
        .rounded_lg()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(|hover| hover.bg(theme::surface_hover()))
        })
        .child(label)
}

fn message_card(state: &EmptyState) -> impl IntoElement + use<> {
    let card = div()
        .flex()
        .justify_center()
        .items_center()
        .p_6()
        .rounded_xl()
        .text_sm()
        .text_center()
        .debug_selector(|| "empty-state".to_owned());
    if state.is_error() {
        card.bg(theme::danger_bg())
            .text_color(theme::danger_text())
            .child(state.message())
    } else {
        card.bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_color(theme::muted())
            .child(state.message())
    }
}

fn brand_header() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(crate::assets::brand_mark(BRAND_MARK_SIZE))
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .child(PRODUCT_NAME),
                )
                .child(div().text_sm().text_color(theme::muted()).child(SUBTITLE)),
        )
}

/// The Import popup as a modal: a dimmed backdrop with the card centred on it.
///
/// Args:
///     view: The popup; it closes itself on an outside click or Esc.
// ADR: Sam-ADR-013
pub fn modal(view: Entity<ImportView>) -> impl IntoElement {
    let scrim = Rgba {
        a: SCRIM_OPACITY,
        ..theme::text()
    };
    div()
        .debug_selector(|| "modal-backdrop".to_owned())
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_center()
        .bg(scrim)
        .occlude()
        .child(view)
}

impl Render for ImportView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus_taken {
            self.focus_taken = true;
            self.focus.focus(window, cx);
        }
        let model = self.model.read(cx);
        let candidates = model.candidates();
        let scan_failed = match model.scan_state() {
            Some(ScanState::Failed(message)) => Some(message.as_str()),
            _ => None,
        };
        let checking = model.is_checking() || model.scan_state().is_none();
        let progress = scanning::Progress::new(
            matches!(model.scan_state(), None | Some(ScanState::Running)),
            candidates,
        );
        let linking = any_linking(candidates);
        let session_ended = model.session_ended();
        let selected = model.selected_count();
        let visible = visible_candidates(candidates);
        let empty = empty_state(candidates, scan_failed, self.had_imports);
        let rows: Vec<_> = visible
            .iter()
            .map(|candidate| {
                let status = row_status(candidate, model.unavailable_reason(&candidate.path));
                self.render_row(candidate, status, session_ended)
            })
            .collect();
        let listed = rows.len();
        let scan_error = scan_failed
            .filter(|_| !checking && empty.is_none())
            .map(|message| message_card(&EmptyState::ScanFailed(message.to_owned())));
        let enabled = button_enabled(selected, linking, session_ended);
        let select_all_model = self.model.clone();

        div()
            .id("import-popup")
            .debug_selector(|| "import-popup".to_owned())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.dismiss(cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| this.dismiss(cx)))
            .w(px(POPUP_WIDTH))
            .h(px(POPUP_HEIGHT))
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .rounded_xl()
            .border_1()
            .border_color(theme::border())
            .shadow_lg()
            .bg(theme::bg())
            .text_color(theme::text())
            .child(brand_header())
            .child(
                div()
                    .debug_selector(|| "import-list-header".to_owned())
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::muted())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(REPOSITORIES_LABEL)
                            .when(!checking, |label| label.child(listed.to_string())),
                    )
                    .when(!checking && listed > 0, |header| {
                        header.child(
                            ghost_button("select-all", SELECT_ALL_LABEL, true)
                                .debug_selector(|| "select-all".to_owned())
                                .text_color(theme::accent())
                                .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                    select_all_model.update(cx, |model, cx| {
                                        model.select_all();
                                        cx.notify();
                                    });
                                }),
                        )
                    }),
            )
            .children(scan_error)
            .child(match &empty {
                // One screen until every check is done, instead of rows that come and go.
                _ if checking => scanning::panel(progress).into_any_element(),
                Some(state) => div().flex_1().child(message_card(state)).into_any_element(),
                None => div()
                    .id("import-list")
                    .debug_selector(|| "import-list".to_owned())
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .overflow_y_scroll()
                    .children(rows)
                    .into_any_element(),
            })
            .when(session_ended, |popup| {
                popup.child(
                    div()
                        .debug_selector(|| "session-ended".to_owned())
                        .text_sm()
                        .text_color(theme::danger_text())
                        .child(SESSION_ENDED_MESSAGE),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .when(close_available(linking), |footer| {
                        footer.child(
                            ghost_button("close", CLOSE_LABEL, true)
                                .debug_selector(|| "close-button".to_owned())
                                .text_color(theme::text())
                                .on_click(
                                    cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx)),
                                ),
                        )
                    })
                    .child(
                        div()
                            .id("import-confirm")
                            .px_4()
                            .py_2()
                            .rounded_full()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(enabled, |button| {
                                button
                                    .debug_selector(|| "import-confirm-enabled".to_owned())
                                    .bg(theme::pill())
                                    .text_color(theme::pill_text())
                                    .cursor_pointer()
                                    .on_click(
                                        cx.listener(|this, _: &ClickEvent, _, cx| this.confirm(cx)),
                                    )
                            })
                            .when(!enabled, |button| {
                                let (fill, text) = DISABLED_PILL;
                                button
                                    .debug_selector(|| "import-confirm-disabled".to_owned())
                                    .bg(fill())
                                    .border_1()
                                    .border_color(theme::border())
                                    .text_color(text())
                            })
                            .child(button_label(selected, linking)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        fs,
        path::{Path, PathBuf},
        rc::Rc,
        sync::{Arc, Mutex},
        time::Duration,
    };

    use adrhub_git::{GitRunner, RunError, RunOutput, normalize_remote_url};
    use adrhub_sync_client::{ApiFailure, CallError, LinkedProject, RejectReason};
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use tempfile::TempDir;

    use super::*;
    use crate::features::repo_import::Linker;

    fn candidate(name: &str, access: Access, link: LinkState, selected: bool) -> Candidate {
        Candidate {
            path: PathBuf::from(format!("/r/{name}")),
            remote_url: format!("git@bitbucket.org:team/{name}.git"),
            access,
            link,
            selected,
        }
    }

    fn writable(name: &str) -> Candidate {
        candidate(name, Access::Writable, LinkState::Idle, false)
    }

    #[test]
    fn button_label_should_count_and_pluralize() {
        assert_eq!(button_label(0, false), "Import 0 repositories");
        assert_eq!(button_label(1, false), "Import 1 repository");
        assert_eq!(button_label(2, false), "Import 2 repositories");
        assert_eq!(button_label(2, true), "Importing…");
    }

    #[test]
    fn button_should_be_disabled_with_nothing_selected_or_while_linking() {
        assert!(!button_enabled(0, false, false));
        assert!(button_enabled(1, false, false));
        assert!(!button_enabled(2, true, false));
    }

    #[test]
    fn button_should_be_disabled_after_the_session_ended_even_with_rows_selected() {
        assert!(!button_enabled(3, false, true));
        assert_eq!(SESSION_ENDED_MESSAGE, "Your session ended. Sign in again.");
        assert!(close_available(false));
    }

    #[test]
    fn close_should_not_be_available_while_linking() {
        assert!(!close_available(true));
        assert!(close_available(false));
        let rows = [
            writable("a"),
            candidate("b", Access::Writable, LinkState::Linking, false),
        ];
        assert!(any_linking(&rows));
        assert!(!any_linking(&rows[..1]));
    }

    #[test]
    fn denied_rows_should_be_hidden() {
        let rows = [
            writable("a"),
            candidate("b", Access::Denied, LinkState::Idle, false),
            candidate("c", Access::Checking, LinkState::Idle, false),
            candidate("d", Access::Unavailable("x".into()), LinkState::Idle, false),
        ];
        let visible: Vec<&Path> = visible_candidates(&rows)
            .iter()
            .map(|candidate| candidate.path.as_path())
            .collect();
        assert_eq!(
            visible,
            [Path::new("/r/a"), Path::new("/r/c"), Path::new("/r/d")]
        );
        assert_eq!(row_status(&rows[1], None), RowStatus::Hidden);
    }

    #[test]
    fn empty_states_should_use_the_exact_messages() {
        let denied = [candidate("a", Access::Denied, LinkState::Idle, false)];
        let message =
            |state: Option<EmptyState>| state.map(|state| state.message()).unwrap_or_default();
        assert_eq!(
            message(empty_state(&[], None, false)),
            "No Bitbucket repositories found"
        );
        assert_eq!(
            message(empty_state(&denied, None, false)),
            "No repositories you can push to"
        );
        assert_eq!(
            message(empty_state(&[], None, true)),
            "All your writable Bitbucket repositories are already imported"
        );
        assert_eq!(
            empty_state(&[], Some("disk gone"), false),
            Some(EmptyState::ScanFailed("disk gone".into()))
        );
    }

    #[test]
    fn empty_state_should_be_none_when_any_row_is_listed() {
        let rows = [candidate("a", Access::Checking, LinkState::Idle, false)];
        assert_eq!(empty_state(&rows, None, true), None);
        assert_eq!(empty_state(&rows, Some("failed"), false), None);
    }

    #[test]
    fn checking_and_writable_rows_should_show_a_spinner_and_checkboxes() {
        let rows = [
            candidate("a", Access::Checking, LinkState::Idle, false),
            writable("b"),
            candidate("c", Access::Writable, LinkState::Idle, true),
        ];
        let statuses: Vec<RowStatus> = rows.iter().map(|row| row_status(row, None)).collect();
        assert_eq!(statuses[0], RowStatus::Checking);
        assert_eq!(statuses[0].label().as_deref(), Some("Checking access…"));
        assert!(!statuses[0].can_toggle());
        assert_eq!(statuses[1], RowStatus::Ready { selected: false });
        assert!(statuses[1].can_toggle() && statuses[1].label().is_none());
        assert!(statuses[2].checked());
    }

    #[test]
    fn a_failed_row_should_show_its_message_and_retry() {
        let row = candidate(
            "a",
            Access::Writable,
            LinkState::Failed("cannot reach the backend".into()),
            false,
        );
        let status = row_status(&row, None);
        assert_eq!(status.label().as_deref(), Some("cannot reach the backend"));
        assert!(status.can_retry());
        assert!(!status.can_toggle());
        assert!(!row_status(&writable("b"), None).can_retry());
    }

    #[test]
    fn link_states_should_show_linking_and_imported() {
        let linking = candidate("a", Access::Writable, LinkState::Linking, false);
        let linked = candidate("b", Access::Writable, LinkState::Linked, false);
        assert_eq!(
            row_status(&linking, None).label().as_deref(),
            Some("Linking…")
        );
        assert_eq!(
            row_status(&linked, None).label().as_deref(),
            Some("Imported")
        );
    }

    #[test]
    fn an_unavailable_row_should_show_the_reason_and_not_toggle() {
        let row = candidate(
            "a",
            Access::Unavailable("own".into()),
            LinkState::Idle,
            false,
        );
        let status = row_status(&row, Some("git is not installed"));
        assert_eq!(
            status.label().as_deref(),
            Some("Can't check: git is not installed")
        );
        assert!(!status.can_toggle());
        assert_eq!(
            row_status(&row, None).label().as_deref(),
            Some("Can't check: own")
        );
    }

    fn paths(names: &[&str]) -> HashSet<PathBuf> {
        names
            .iter()
            .map(|name| PathBuf::from(format!("/r/{name}")))
            .collect()
    }

    #[test]
    fn auto_close_should_wait_for_every_confirmed_path_to_link() {
        let linked = candidate("a", Access::Writable, LinkState::Linked, false);
        let linking = candidate("b", Access::Writable, LinkState::Linking, false);
        let failed = candidate("c", Access::Writable, LinkState::Failed("x".into()), false);
        let drained = candidate("d", Access::Writable, LinkState::Idle, true);
        assert!(!should_auto_close(
            &HashSet::new(),
            std::slice::from_ref(&linked)
        ));
        assert!(should_auto_close(
            &paths(&["a"]),
            &[linked.clone(), writable("e")]
        ));
        assert!(!should_auto_close(
            &paths(&["a", "b"]),
            &[linked.clone(), linking]
        ));
        assert!(!should_auto_close(
            &paths(&["a", "c"]),
            &[linked.clone(), failed]
        ));
        assert!(!should_auto_close(
            &paths(&["a", "d"]),
            &[linked.clone(), drained]
        ));
        assert!(!should_auto_close(&paths(&["a", "gone"]), &[linked]));
    }

    #[test]
    fn auto_close_should_not_depend_on_the_selected_flag() {
        let linked_still_selected = candidate("a", Access::Writable, LinkState::Linked, true);
        assert!(should_auto_close(
            &paths(&["a"]),
            &[
                linked_still_selected,
                candidate("b", Access::Unavailable("x".into()), LinkState::Idle, true),
                candidate("c", Access::Checking, LinkState::Idle, true),
            ]
        ));
    }

    #[test]
    fn auto_close_should_wait_while_a_new_writable_row_is_selected() {
        let linked = candidate("a", Access::Writable, LinkState::Linked, false);
        let waiting = candidate("b", Access::Writable, LinkState::Idle, true);
        assert!(!should_auto_close(
            &paths(&["a"]),
            &[linked.clone(), waiting]
        ));
        assert!(should_auto_close(&paths(&["a"]), &[linked, writable("b")]));
    }

    #[test]
    fn paths_to_confirm_should_match_what_the_model_links() {
        let rows = [
            candidate("a", Access::Writable, LinkState::Idle, true),
            candidate("b", Access::Writable, LinkState::Idle, false),
            candidate("c", Access::Writable, LinkState::Failed("x".into()), true),
            candidate("d", Access::Checking, LinkState::Idle, true),
            candidate("e", Access::Writable, LinkState::Linked, true),
        ];
        assert_eq!(paths_to_confirm(&rows), [PathBuf::from("/r/a")]);
    }

    #[test]
    fn button_and_checkbox_colours_should_be_readable() {
        let (fill, text) = DISABLED_PILL;
        let disabled = theme::contrast_ratio(text(), fill());
        assert!(disabled >= 4.5, "disabled pill: {disabled}");
        let (fill, mark) = CHECKED_BOX;
        let checked = theme::contrast_ratio(mark(), fill());
        assert!(checked >= 4.5, "check mark: {checked}");
    }

    #[test]
    fn first_letter_should_fall_back_for_an_empty_name() {
        assert_eq!(first_letter(""), '?');
        assert_eq!(first_letter("api"), 'a');
        assert_eq!(folder_name(Path::new("/r/api")), "api");
    }

    struct FakeGit;

    impl GitRunner for FakeGit {
        fn run(
            &self,
            _repository: &Path,
            args: &[&str],
            _env: &[(&str, &str)],
            _timeout: Duration,
        ) -> Result<RunOutput, RunError> {
            Ok(RunOutput {
                success: !args.contains(&"config"),
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    /// Links every repository except the named ones, which fail once, always
    /// fail, or reject the Session.
    #[derive(Default)]
    struct FakeLinker {
        fail_once: Vec<&'static str>,
        fail_always: Vec<&'static str>,
        reject: Vec<&'static str>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeLinker {
        fn calls_for(&self, name: &str) -> usize {
            let needle = format!("team/{name}.git");
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|url| url.contains(&needle))
                .count()
        }
    }

    impl Linker for FakeLinker {
        fn link(&self, remote_url: &str) -> Result<LinkedProject, CallError> {
            self.calls.lock().unwrap().push(remote_url.to_owned());
            let named = |names: &[&str]| {
                names
                    .iter()
                    .any(|name| remote_url.contains(&format!("team/{name}.git")))
            };
            let failure = CallError::Api(ApiFailure {
                status: 500,
                code: "unknown".into(),
                message: "oops".into(),
            });
            if named(&self.reject) {
                return Err(CallError::AuthRejected(RejectReason::Expired));
            }
            let first_call = self
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|url| *url == remote_url)
                .count()
                == 1;
            if named(&self.fail_always) || (named(&self.fail_once) && first_call) {
                return Err(failure);
            }
            Ok(LinkedProject {
                project_id: format!("id:{remote_url}"),
                identifier: normalize_remote_url(remote_url),
                adrs: vec![],
            })
        }
    }

    struct Setup {
        model: Entity<ImportModel>,
        linker: Arc<FakeLinker>,
        _folder: TempDir,
    }

    fn setup_with_urls(
        cx: &mut TestAppContext,
        repos: &[(&str, String)],
        linker: FakeLinker,
        start: bool,
    ) -> Setup {
        let folder = TempDir::new().unwrap();
        for (name, url) in repos {
            let repo = folder.path().join(name);
            fs::create_dir_all(repo.join(".git")).unwrap();
            fs::write(
                repo.join(".git/config"),
                format!("[remote \"origin\"]\n\turl = {url}\n"),
            )
            .unwrap();
        }
        let root = folder.path().to_path_buf();
        let linker = Arc::new(linker);
        let link: Arc<dyn Linker> = linker.clone();
        let model = cx.new(|cx| ImportModel::new(vec![], Arc::new(FakeGit), link, Some(root), cx));
        if start {
            model.update(cx, |model, cx| model.start(cx));
            cx.run_until_parked();
        }
        Setup {
            model,
            linker,
            _folder: folder,
        }
    }

    fn setup(cx: &mut TestAppContext, names: &[&str], linker: FakeLinker) -> Setup {
        let repos: Vec<(&str, String)> = names
            .iter()
            .map(|name| (*name, format!("git@bitbucket.org:team/{name}.git")))
            .collect();
        setup_with_urls(cx, &repos, linker, true)
    }

    fn path_of(setup: &Setup, cx: &mut TestAppContext, name: &str) -> PathBuf {
        setup.model.read_with(cx, |model, _| {
            model
                .candidates()
                .iter()
                .find(|candidate| candidate.path.ends_with(name))
                .map(|candidate| candidate.path.clone())
                .unwrap()
        })
    }

    fn link_of(setup: &Setup, cx: &mut TestAppContext, name: &str) -> LinkState {
        let path = path_of(setup, cx, name);
        setup.model.read_with(cx, |model, _| {
            model
                .candidates()
                .iter()
                .find(|candidate| candidate.path == path)
                .map(|candidate| candidate.link.clone())
                .unwrap()
        })
    }

    fn count_closes(view: &Entity<ImportView>, cx: &mut TestAppContext) -> Rc<RefCell<usize>> {
        let closes = Rc::new(RefCell::new(0));
        let counter = closes.clone();
        cx.update(|cx| {
            cx.subscribe(view, move |_, event: &ImportViewEvent, _| match event {
                ImportViewEvent::Close => *counter.borrow_mut() += 1,
            })
            .detach();
        });
        closes
    }

    #[gpui::test]
    fn confirming_should_close_the_popup_once_after_every_link_succeeds(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a", "b"], FakeLinker::default());
        let view = cx.new(|cx| ImportView::new(setup.model.clone(), cx));
        let closes = count_closes(&view, cx);
        let first = path_of(&setup, cx, "a");

        setup.model.update(cx, |model, cx| {
            model.toggle(&first);
            cx.notify();
        });
        view.update(cx, |view, cx| view.confirm(cx));
        setup
            .model
            .read_with(cx, |model, _| assert!(any_linking(model.candidates())));
        assert_eq!(*closes.borrow(), 0);

        cx.run_until_parked();

        assert_eq!(link_of(&setup, cx, "a"), LinkState::Linked);
        assert_eq!(link_of(&setup, cx, "b"), LinkState::Idle);
        assert_eq!(*closes.borrow(), 1);
        setup.model.update(cx, |_, cx| cx.notify());
        view.update(cx, |view, cx| view.close(cx));
        cx.run_until_parked();
        assert_eq!(*closes.borrow(), 1);
    }

    #[gpui::test]
    fn a_failed_link_should_keep_the_popup_open_until_retry_succeeds(cx: &mut TestAppContext) {
        let setup = setup(
            cx,
            &["a", "b"],
            FakeLinker {
                fail_once: vec!["a"],
                ..FakeLinker::default()
            },
        );
        let view = cx.new(|cx| ImportView::new(setup.model.clone(), cx));
        let closes = count_closes(&view, cx);
        setup.model.update(cx, |model, _| model.select_all());
        view.update(cx, |view, cx| view.confirm(cx));
        cx.run_until_parked();
        assert_eq!(link_of(&setup, cx, "a"), LinkState::Failed("oops".into()));
        assert_eq!(link_of(&setup, cx, "b"), LinkState::Linked);
        assert_eq!(*closes.borrow(), 0);

        let failed = path_of(&setup, cx, "a");
        setup.model.update(cx, |model, cx| model.retry(&failed, cx));
        cx.run_until_parked();

        assert_eq!(link_of(&setup, cx, "a"), LinkState::Linked);
        assert_eq!(setup.linker.calls_for("a"), 2);
        assert_eq!(*closes.borrow(), 1);
    }

    #[gpui::test]
    fn a_session_ended_with_rows_still_selected_should_not_auto_close(cx: &mut TestAppContext) {
        let setup = setup(
            cx,
            &["a", "b", "c"],
            FakeLinker {
                reject: vec!["b", "c"],
                ..FakeLinker::default()
            },
        );
        let view = cx.new(|cx| ImportView::new(setup.model.clone(), cx));
        let closes = count_closes(&view, cx);
        setup.model.update(cx, |model, _| model.select_all());
        view.update(cx, |view, cx| view.confirm(cx));
        cx.run_until_parked();

        assert_eq!(link_of(&setup, cx, "a"), LinkState::Linked);
        setup.model.read_with(cx, |model, _| {
            assert!(model.session_ended());
            assert!(model.selected_count() > 0);
        });
        assert_eq!(*closes.borrow(), 0);
    }

    #[gpui::test]
    fn a_row_selected_while_others_link_should_keep_the_popup_open(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a", "b"], FakeLinker::default());
        let view = cx.new(|cx| ImportView::new(setup.model.clone(), cx));
        let closes = count_closes(&view, cx);
        let (first, second) = (path_of(&setup, cx, "a"), path_of(&setup, cx, "b"));
        setup.model.update(cx, |model, _| model.toggle(&first));
        view.update(cx, |view, cx| view.confirm(cx));
        setup.model.update(cx, |model, cx| {
            model.toggle(&second);
            cx.notify();
        });
        cx.run_until_parked();

        assert_eq!(link_of(&setup, cx, "a"), LinkState::Linked);
        assert_eq!(link_of(&setup, cx, "b"), LinkState::Idle);
        assert_eq!(*closes.borrow(), 0);

        view.update(cx, |view, cx| view.confirm(cx));
        cx.run_until_parked();

        assert_eq!(link_of(&setup, cx, "b"), LinkState::Linked);
        assert_eq!(*closes.borrow(), 1);
    }

    fn open<'a>(
        model: &Entity<ImportModel>,
        cx: &'a mut TestAppContext,
    ) -> &'a mut VisualTestContext {
        let model = model.clone();
        let (_, cx) = cx.add_window_view(|_, cx| ImportView::new(model, cx));
        cx
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is not drawn"));
        cx.simulate_click(bounds.center(), Modifiers::none());
    }

    fn redraw(cx: &mut VisualTestContext) {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn an_empty_popup_should_draw_the_empty_state_and_a_working_close(cx: &mut TestAppContext) {
        let setup = setup(cx, &[], FakeLinker::default());
        let model = setup.model.clone();
        let view = cx.new(|cx| ImportView::new(model, cx));
        let closes = count_closes(&view, cx);
        let view_for_window = view.clone();
        let (_, cx) = cx.add_window_view(|_, _| Host(view_for_window));
        assert!(cx.debug_bounds("empty-state").is_some());
        assert!(cx.debug_bounds("import-list").is_none());
        assert!(cx.debug_bounds("select-all").is_none());
        assert!(cx.debug_bounds("import-confirm-disabled").is_some());
        assert!(cx.debug_bounds("import-confirm-enabled").is_none());
        click(cx, "close-button");
        assert_eq!(*closes.borrow(), 1);
    }

    struct Host(Entity<ImportView>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    struct ModalHost(Entity<ImportView>);

    impl Render for ModalHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(modal(self.0.clone()))
        }
    }

    fn open_modal<'a>(
        setup: &Setup,
        cx: &'a mut TestAppContext,
    ) -> (Rc<RefCell<usize>>, &'a mut VisualTestContext) {
        let view = cx.new(|cx| ImportView::new(setup.model.clone(), cx));
        let closes = count_closes(&view, cx);
        let (_, cx) = cx.add_window_view(|_, _| ModalHost(view));
        (closes, cx)
    }

    fn click_backdrop(cx: &mut VisualTestContext) {
        cx.simulate_click(gpui::point(px(4.0), px(4.0)), Modifiers::none());
    }

    #[gpui::test]
    fn the_popup_card_should_have_a_fixed_medium_size(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a", "b"], FakeLinker::default());
        let (_, cx) = open_modal(&setup, cx);
        let card = cx.debug_bounds("import-popup").expect("the card is drawn");
        assert_eq!(card.size.width, px(POPUP_WIDTH));
        assert_eq!(card.size.height, px(POPUP_HEIGHT));
        assert!(cx.debug_bounds("modal-backdrop").is_some());
    }

    #[gpui::test]
    fn clicking_the_backdrop_should_close_the_popup(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"], FakeLinker::default());
        let (closes, cx) = open_modal(&setup, cx);
        click_backdrop(cx);
        assert_eq!(*closes.borrow(), 1);
    }

    #[gpui::test]
    fn clicking_inside_the_card_should_keep_the_popup_open(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"], FakeLinker::default());
        let (closes, cx) = open_modal(&setup, cx);
        click(cx, "import-row-a");
        assert_eq!(*closes.borrow(), 0);
    }

    #[gpui::test]
    fn escape_should_close_the_popup(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"], FakeLinker::default());
        let (closes, cx) = open_modal(&setup, cx);
        cx.simulate_keystrokes("escape");
        assert_eq!(*closes.borrow(), 1);
    }

    #[gpui::test]
    fn dismissing_should_do_nothing_while_a_row_is_linking(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"], FakeLinker::default());
        let view = cx.new(|cx| ImportView::new(setup.model.clone(), cx));
        let closes = count_closes(&view, cx);
        setup.model.update(cx, |model, cx| {
            model.select_all();
            model.confirm(cx);
        });
        assert!(setup.model.read_with(cx, |model, _| any_linking(model.candidates())));
        view.update(cx, |view, cx| view.dismiss(cx));
        assert_eq!(*closes.borrow(), 0);
    }

    #[gpui::test]
    fn select_all_should_share_the_label_row_and_sit_close_above_the_list(
        cx: &mut TestAppContext,
    ) {
        let setup = setup(cx, &["a", "b"], FakeLinker::default());
        let cx = open(&setup.model, cx);
        let header = cx.debug_bounds("import-list-header").unwrap();
        let select_all = cx.debug_bounds("select-all").unwrap();
        let list = cx.debug_bounds("import-list").unwrap();
        assert!(
            select_all.top() >= header.top() && select_all.bottom() <= header.bottom(),
            "{select_all:?} is not on the label row {header:?}"
        );
        let gap = list.top() - header.bottom();
        assert!(gap <= px(12.0), "{gap:?} between the label row and the list");
    }

    #[gpui::test]
    fn clicking_a_row_and_the_pill_should_import_it(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a", "b"], FakeLinker::default());
        let cx = open(&setup.model, cx);
        assert!(cx.debug_bounds("import-list").is_some());
        assert!(cx.debug_bounds("empty-state").is_none());
        click(cx, "import-confirm-disabled");
        assert!(setup.linker.calls.lock().unwrap().is_empty());

        click(cx, "import-row-a");
        assert!(cx.debug_bounds("import-confirm-enabled").is_some());
        click(cx, "import-confirm-enabled");

        assert_eq!(setup.linker.calls_for("a"), 1);
        assert_eq!(setup.linker.calls_for("b"), 0);
    }

    #[gpui::test]
    fn close_should_be_hidden_while_a_row_is_linking(cx: &mut TestAppContext) {
        let setup = setup(cx, &["a"], FakeLinker::default());
        let model = setup.model.clone();
        let cx = open(&setup.model, cx);
        assert!(cx.debug_bounds("close-button").is_some());
        cx.update(|window, cx| {
            model.update(cx, |model, cx| {
                model.select_all();
                model.confirm(cx);
            });
            window.refresh();
        });
        assert!(model.read_with(cx, |model, _| any_linking(model.candidates())));
        assert!(cx.debug_bounds("close-button").is_none());
        assert!(cx.debug_bounds("import-confirm-disabled").is_some());
    }

    #[gpui::test]
    fn after_the_session_ended_retry_and_import_should_be_disabled(cx: &mut TestAppContext) {
        let setup = setup(
            cx,
            &["a", "b"],
            FakeLinker {
                fail_always: vec!["a"],
                reject: vec!["b"],
                ..FakeLinker::default()
            },
        );
        let cx = open(&setup.model, cx);
        click(cx, "select-all");
        click(cx, "import-confirm-enabled");
        redraw(cx);

        assert!(setup.model.read_with(cx, |model, _| model.session_ended()));
        assert!(cx.debug_bounds("session-ended").is_some());
        assert!(cx.debug_bounds("retry-a").is_none());
        assert!(cx.debug_bounds("retry-a-disabled").is_some());
        assert!(cx.debug_bounds("import-confirm-disabled").is_some());
        assert!(cx.debug_bounds("close-button").is_some());
        click(cx, "retry-a-disabled");
        assert_eq!(setup.linker.calls_for("a"), 1);
    }

    #[gpui::test]
    fn retry_should_be_drawn_for_a_failed_row_and_link_again(cx: &mut TestAppContext) {
        let setup = setup(
            cx,
            &["a"],
            FakeLinker {
                fail_always: vec!["a"],
                ..FakeLinker::default()
            },
        );
        let cx = open(&setup.model, cx);
        click(cx, "select-all");
        click(cx, "import-confirm-enabled");
        redraw(cx);
        assert!(cx.debug_bounds("retry-a-disabled").is_none());
        click(cx, "retry-a");
        assert_eq!(setup.linker.calls_for("a"), 2);
    }

    #[gpui::test]
    fn a_long_origin_url_should_not_widen_the_row(cx: &mut TestAppContext) {
        let url = format!("git@bitbucket.org:team/{}.git", "a".repeat(600));
        let setup = setup_with_urls(cx, &[("app", url)], FakeLinker::default(), true);
        let cx = open(&setup.model, cx);
        let popup = cx.debug_bounds("import-popup").unwrap();
        let row = cx.debug_bounds("import-row-app").unwrap();
        let url = cx.debug_bounds("remote-url-app").unwrap();
        assert!(row.right() <= popup.right(), "{row:?} overflows {popup:?}");
        assert!(url.right() <= row.right(), "{url:?} overflows {row:?}");
        assert!(url.size.height < px(30.0), "{url:?} wraps onto more lines");
    }

    #[gpui::test]
    fn the_popup_should_show_the_scan_until_every_repository_is_checked(cx: &mut TestAppContext) {
        let repos: Vec<(&str, String)> = ["a", "b"]
            .map(|name| (name, format!("git@bitbucket.org:team/{name}.git")))
            .into();
        let setup = setup_with_urls(cx, &repos, FakeLinker::default(), false);
        let model = setup.model.clone();
        let cx = open(&setup.model, cx);
        let mut saw_a_row_waiting = false;
        model.update(cx, |model, cx| model.start(cx));
        // One task at a time, so every state between the first and the last is drawn.
        loop {
            cx.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            let (checking, waiting) = model.read_with(cx, |model, _| {
                (model.is_checking(), !model.candidates().is_empty())
            });
            assert_eq!(cx.debug_bounds("import-scanning").is_some(), checking);
            assert_eq!(cx.debug_bounds("import-list").is_some(), !checking);
            assert_eq!(cx.debug_bounds("select-all").is_some(), !checking);
            assert!(cx.debug_bounds("close-button").is_some());
            if !checking {
                break;
            }
            saw_a_row_waiting |= waiting;
            assert!(cx.executor().tick(), "the scan never finished");
        }
        assert!(saw_a_row_waiting);
        assert!(cx.debug_bounds("import-row-a").is_some());
        assert!(cx.debug_bounds("import-row-b").is_some());
    }

    #[gpui::test]
    fn a_failed_scan_should_draw_its_message(cx: &mut TestAppContext) {
        let model = cx.new(|cx| {
            ImportModel::new(
                vec![],
                Arc::new(FakeGit),
                Arc::new(FakeLinker::default()),
                None,
                cx,
            )
        });
        model.update(cx, |model, cx| model.start(cx));
        cx.run_until_parked();
        assert!(matches!(
            model.read_with(cx, |model, _| model.scan_state().cloned()),
            Some(ScanState::Failed(_))
        ));
        let cx = open(&model, cx);
        assert!(cx.debug_bounds("empty-state").is_some());
        assert!(cx.debug_bounds("import-list").is_none());
    }
}
