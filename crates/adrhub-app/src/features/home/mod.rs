// ADR: Sam-ADR-010
// ADR: Sam-ADR-011
// ADR: Sam-ADR-012
// ADR: Sam-ADR-013
//! Main window: the Imported repositories on the left, the Selected
//! repository's ADRs in the middle and the chat pane (`features::chat`) on the
//! right. Every text of the left and middle panes comes from `MainWindowModel`;
//! the conflicts card and the Conflicts tab show the open conflicts of the Local DB.

mod avatar;
mod conflicts_view;
pub mod mock;
mod profile;

pub use avatar::{cache_path, download as download_avatar, fetch_over_network};
pub use conflicts_view::{
    ConflictCardModel, ConflictRowModel, FieldDiff, conflict_row, conflicts_tab_label,
};
pub use profile::Profile;

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
};

use adrhub_git::redact_credentials;
use adrhub_mcp::Choice;
use adrhub_sync_client::{AdrDetail, AdrSummary};
use gpui::{
    AnyElement, App, ClickEvent, FontWeight, IntoElement, Rgba, SharedString, Window, div,
    prelude::*, px, rgb,
};

use crate::{features::saved_repositories::SavedRepository, theme};

use profile::ProfileCard;

const LEFT_PANEL_WIDTH: f32 = 300.0;
/// The left panel and the chat give up width down to these before the middle pane does.
const LEFT_PANEL_MIN_WIDTH: f32 = 240.0;
/// The middle pane never gets narrower than this, so its header and notices stay readable.
pub const MIDDLE_PANE_MIN_WIDTH: f32 = 420.0;
const BRAND_MARK_SIZE: f32 = 40.0;
const BADGE_SIZE: f32 = 28.0;

pub const PRODUCT_NAME: &str = "Provenance";
pub const REPOSITORIES_LABEL: &str = "REPOSITORIES";
pub const MISSING_FOLDER_LABEL: &str = "Folder not found";
pub const IMPORT_LABEL: &str = "+ Import";
pub const REFRESH_LABEL: &str = "Refresh";
pub const SYNCING_LABEL: &str = "Syncing…";
pub const EMPTY_STATE_LABEL: &str = "Import a repository to get started";
pub const NO_SELECTION_LABEL: &str = "Select a repository";
pub const SIGN_OUT_LABEL: &str = "Sign out";
pub const GUARDRAILS_MISSING_LABEL: &str = "! Guardrails are not added for this repository";
pub const GUARDRAILS_HOOK_MISSING_LABEL: &str =
    "! The Guardrails pre-commit hook was removed, so commits are not checked";
pub const GUARDRAILS_OLD_LABEL: &str = "! Guardrails are out of date";
pub const ADD_GUARDRAILS_LABEL: &str = "Add Guardrails";
pub const REMOVE_GUARDRAILS_LABEL: &str = "Remove Guardrails";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryRow {
    /// The repository's path, used to identify the selection.
    pub key: PathBuf,
    pub name: String,
    pub location: String,
    pub missing_folder: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StatusCounts {
    pub all: usize,
    pub accepted: usize,
    pub proposed: usize,
    pub rejected: usize,
    pub superseded: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdrStatus {
    Accepted,
    Proposed,
    Rejected,
    Superseded,
    Other,
}

impl AdrStatus {
    fn parse(status: &str) -> Self {
        match status.trim().to_ascii_lowercase().as_str() {
            "accepted" => Self::Accepted,
            "proposed" | "pending" => Self::Proposed,
            "rejected" => Self::Rejected,
            "superseded" => Self::Superseded,
            _ => Self::Other,
        }
    }

    /// Returns: the pill's text color and fill.
    fn colors(self) -> (Rgba, Rgba) {
        match self {
            Self::Accepted => (theme::success_text(), theme::success_bg()),
            Self::Proposed => (theme::warning_text(), theme::warning_bg()),
            Self::Rejected => (theme::danger_text(), theme::danger_bg()),
            Self::Superseded | Self::Other => (theme::muted(), theme::bg()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftPanelModel {
    pub product_name: &'static str,
    pub repositories_label: &'static str,
    pub repository_count: String,
    pub rows: Vec<RepositoryRow>,
    pub profile: Profile,
    pub sign_out_label: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabModel {
    pub label: String,
    pub active: bool,
    pub tab: ListTab,
}

/// Which records the Selected repository's list shows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListTab {
    #[default]
    All,
    Conflicts,
    Accepted,
    Proposed,
    Rejected,
    Superseded,
}

impl ListTab {
    /// Whether a record with `status` is listed under this tab.
    fn shows(self, status: AdrStatus) -> bool {
        match self {
            Self::All => true,
            Self::Conflicts => false,
            Self::Accepted => status == AdrStatus::Accepted,
            Self::Proposed => status == AdrStatus::Proposed,
            Self::Rejected => status == AdrStatus::Rejected,
            Self::Superseded => status == AdrStatus::Superseded,
        }
    }
}

/// The list's tab and the record opened in it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ListState {
    pub tab: ListTab,
    /// ADR ID of the record whose details are open.
    pub expanded: Option<String>,
    /// What the User typed in the search box; only matching records are listed.
    pub query: String,
}

/// What clicking a tab or a record does.
#[derive(Clone)]
pub struct ListHandlers {
    pub on_tab: Rc<dyn Fn(ListTab, &mut App)>,
    pub on_toggle: Rc<dyn Fn(String, &mut App)>,
}

impl ListHandlers {
    pub fn noop() -> Self {
        Self { on_tab: Rc::new(|_, _| {}), on_toggle: Rc::new(|_, _| {}) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdrRowModel {
    pub adr_id: String,
    pub title: String,
    /// Affected files and folders, comma separated; empty when there are none.
    pub affects: String,
    pub status_label: String,
    pub status: AdrStatus,
    /// "N Rule Checks to review", while some wait for the User to accept them.
    pub rule_checks_label: Option<String>,
    /// Shown when the User opens the record.
    pub detail: AdrDetail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryPaneModel {
    pub name: String,
    /// The linked Project's identifier, shown in an opened record.
    pub project: String,
    pub remote_url: String,
    pub adr_count_label: String,
    pub guardrails: GuardrailsModel,
    pub tabs: Vec<TabModel>,
    pub adr_rows: Vec<AdrRowModel>,
    /// `None` while the Project has no open conflicts.
    pub conflict_card: Option<Box<ConflictCardModel>>,
    /// Shown under the tabs while there is no conflict card.
    pub conflicts_empty_text: Option<&'static str>,
}

/// The Guardrails line in the Selected repository's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardrailsModel {
    /// Shown while Guardrails are missing or out of date.
    pub warning: Option<&'static str>,
    /// Add Guardrails, or Remove Guardrails once they are added.
    pub action_label: &'static str,
}

fn guardrails_model(repository: &SavedRepository) -> GuardrailsModel {
    use crate::features::guardrails::{self, Staleness, Status};
    match guardrails::status(&repository.path, repository.guardrails.as_ref()) {
        Status::NotAdded => GuardrailsModel {
            warning: Some(GUARDRAILS_MISSING_LABEL),
            action_label: ADD_GUARDRAILS_LABEL,
        },
        Status::Added => GuardrailsModel {
            warning: None,
            action_label: REMOVE_GUARDRAILS_LABEL,
        },
        Status::OutOfDate(stale) => GuardrailsModel {
            warning: Some(if stale.contains(&Staleness::HookMissing) {
                GUARDRAILS_HOOK_MISSING_LABEL
            } else {
                GUARDRAILS_OLD_LABEL
            }),
            action_label: REMOVE_GUARDRAILS_LABEL,
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MiddleContent {
    /// Muted line shown when there is no Selected repository.
    Hint(&'static str),
    Repository(RepositoryPaneModel),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MiddlePaneModel {
    pub import_label: &'static str,
    pub content: MiddleContent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainWindowModel {
    pub left: LeftPanelModel,
    pub middle: MiddlePaneModel,
    /// Whether the chat pane is shown: hidden while no repository is imported.
    pub show_chat: bool,
}

impl MainWindowModel {
    /// Returns: every text the render functions draw from this model.
    pub fn texts(&self) -> Vec<&str> {
        let Self { left, middle, .. } = self;
        let LeftPanelModel {
            product_name,
            repositories_label,
            repository_count,
            rows,
            profile,
            sign_out_label,
        } = left;
        let mut texts = vec![*product_name, *repositories_label, repository_count];
        for row in rows {
            texts.extend([row.name.as_str(), row.location.as_str()]);
            if row.missing_folder {
                texts.push(MISSING_FOLDER_LABEL);
            }
        }
        texts.extend([profile.display_name(), profile.email.as_str(), *sign_out_label, middle.import_label]);
        match &middle.content {
            MiddleContent::Hint(hint) => texts.push(hint),
            MiddleContent::Repository(RepositoryPaneModel {
                name,
                project,
                remote_url,
                adr_count_label,
                guardrails,
                tabs,
                adr_rows,
                conflict_card,
                conflicts_empty_text,
            }) => {
                texts.extend([name.as_str(), remote_url, adr_count_label]);
                texts.push(project);
                texts.extend(guardrails.warning);
                texts.push(guardrails.action_label);
                texts.extend(tabs.iter().map(|tab| tab.label.as_str()));
                for row in adr_rows {
                    texts.extend([row.adr_id.as_str(), &row.title, &row.status_label]);
                    if !row.affects.is_empty() {
                        texts.push(&row.affects);
                    }
                }
                texts.extend(conflicts_empty_text.iter().copied());
                if let Some(card) = conflict_card {
                    texts.push(&card.title);
                    for row in &card.rows {
                        texts.extend([
                            row.hub_title.as_str(),
                            &row.local_title,
                            &row.kind_text,
                            conflicts_view::THEIRS_LABEL,
                            conflicts_view::SUPERSEDED_LABEL,
                        ]);
                        texts.extend(row.agent_reason.as_deref());
                    }
                }
            }
        }
        texts
    }
}

/// Shows `path` with the home folder written as `~`, only on a path boundary.
fn display_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(relative) if relative.as_os_str().is_empty() => "~".to_owned(),
        Some(relative) => format!("~/{}", relative.display()),
        None => path.display().to_string(),
    }
}

fn repository_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn first_letter(name: &str) -> char {
    name.chars().next().unwrap_or('?')
}

/// Builds the left-list rows.
///
/// Args:
///     repositories: The Imported repositories.
///     home: The home folder, shown as `~` at the start of a path.
///
/// Returns:
///     One row per repository, sorted by name and then by path.
pub fn repository_rows(
    repositories: &[SavedRepository],
    home: Option<&Path>,
) -> Vec<RepositoryRow> {
    let mut rows: Vec<RepositoryRow> = repositories
        .iter()
        .map(|repository| RepositoryRow {
            key: repository.path.clone(),
            name: repository_name(&repository.path),
            location: display_path(&repository.path, home),
            missing_folder: !repository.path.is_dir(),
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.key.cmp(&b.key)));
    rows
}

/// Counts ADRs per status tab. `pending` counts as Proposed; unknown statuses
/// count only in `all`.
///
/// Args:
///     adrs: The Imported repository's ADRs.
///
/// Returns:
///     The tab counts.
pub fn status_counts(adrs: &[AdrSummary]) -> StatusCounts {
    let mut counts = StatusCounts {
        all: adrs.len(),
        ..StatusCounts::default()
    };
    for adr in adrs {
        match AdrStatus::parse(&adr.status) {
            AdrStatus::Accepted => counts.accepted += 1,
            AdrStatus::Proposed => counts.proposed += 1,
            AdrStatus::Rejected => counts.rejected += 1,
            AdrStatus::Superseded => counts.superseded += 1,
            AdrStatus::Other => {}
        }
    }
    counts
}

fn adr_count_label(count: usize) -> String {
    let noun = if count == 1 { "ADR" } else { "ADRs" };
    format!("{count} {noun}")
}

// ADR: Sam-ADR-010
// ADR: Sam-ADR-014
fn tabs(counts: StatusCounts, conflict_count: usize) -> Vec<TabModel> {
    let tab = |label: String, tab: ListTab| TabModel { label, active: tab == ListTab::All, tab };
    vec![
        tab(format!("All {}", counts.all), ListTab::All),
        tab(conflicts_tab_label(conflict_count), ListTab::Conflicts),
        tab(format!("Accepted {}", counts.accepted), ListTab::Accepted),
        tab(format!("Proposed {}", counts.proposed), ListTab::Proposed),
        tab(format!("Rejected {}", counts.rejected), ListTab::Rejected),
        tab(format!("Superseded {}", counts.superseded), ListTab::Superseded),
    ]
}

fn adr_row(adr: &AdrSummary) -> AdrRowModel {
    let status = AdrStatus::parse(&adr.status);
    let status_label = match status {
        AdrStatus::Accepted => "Accepted".to_owned(),
        AdrStatus::Proposed => "Proposed".to_owned(),
        AdrStatus::Rejected => "Rejected".to_owned(),
        AdrStatus::Superseded => "Superseded".to_owned(),
        AdrStatus::Other => adr.status.clone(),
    };
    let rule_checks_label = match adr.pending_rule_checks {
        0 => None,
        1 => Some("1 Rule Check to review".to_owned()),
        n => Some(format!("{n} Rule Checks to review")),
    };
    AdrRowModel {
        adr_id: adr.adr_id.clone(),
        title: adr.title.clone(),
        affects: adr.affects.join(", "),
        status_label,
        status,
        rule_checks_label,
        detail: adr.detail.clone(),
    }
}

// ADR: Sam-ADR-014
fn repository_pane(
    repository: &SavedRepository,
    conflicts: &[ConflictRowModel],
    resolving: &HashSet<String>,
) -> RepositoryPaneModel {
    let conflict_card = conflicts_view::conflict_card_model(conflicts, resolving).map(Box::new);
    RepositoryPaneModel {
        name: repository_name(&repository.path),
        project: repository.identifier.clone(),
        remote_url: redact_credentials(&repository.remote_url),
        adr_count_label: adr_count_label(repository.adrs.len()),
        guardrails: guardrails_model(repository),
        tabs: tabs(status_counts(&repository.adrs), conflicts.len()),
        adr_rows: repository.adrs.iter().map(adr_row).collect(),
        conflicts_empty_text: conflict_card
            .is_none()
            .then_some(conflicts_view::NO_CONFLICTS_LABEL),
        conflict_card,
    }
}

/// Builds everything the Main window shows.
///
/// Args:
///     profile: The signed-in User.
///     repositories: The Imported repositories.
///     selected: Path of the Selected repository, if any.
///     home: The home folder, shown as `~`.
///     conflicts: The open conflicts of the Selected repository's Project.
///     resolving: Ids of the conflicts being resolved right now.
///
/// Returns:
///     The model the render functions draw.
// ADR: Sam-ADR-014
pub fn main_window_model(
    profile: &Profile,
    repositories: &[SavedRepository],
    selected: Option<&Path>,
    home: Option<&Path>,
    conflicts: &[ConflictRowModel],
    resolving: &HashSet<String>,
) -> MainWindowModel {
    let rows = repository_rows(repositories, home);
    let left = LeftPanelModel {
        product_name: PRODUCT_NAME,
        repositories_label: REPOSITORIES_LABEL,
        repository_count: rows.len().to_string(),
        rows,
        profile: profile.clone(),
        sign_out_label: SIGN_OUT_LABEL,
    };
    let selected_repository = selected.and_then(|selected| {
        repositories
            .iter()
            .find(|repository| repository.path == selected)
    });
    let content = match selected_repository {
        Some(repository) => MiddleContent::Repository(repository_pane(repository, conflicts, resolving)),
        None if repositories.is_empty() => MiddleContent::Hint(EMPTY_STATE_LABEL),
        None => MiddleContent::Hint(NO_SELECTION_LABEL),
    };
    MainWindowModel {
        left,
        middle: MiddlePaneModel {
            import_label: IMPORT_LABEL,
            content,
        },
        show_chat: !repositories.is_empty(),
    }
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

// ADR: Sam-ADR-011
fn brand_header(product_name: &'static str) -> impl IntoElement {
    div()
        .debug_selector(|| "brand-header".to_owned())
        .flex()
        .items_center()
        .gap_3()
        .px_1()
        .child(crate::assets::brand_mark(BRAND_MARK_SIZE))
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_lg()
                        .line_height(px(22.0))
                        .font_weight(FontWeight::BOLD)
                        .child(product_name),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted())
                        .child("Architecture decisions"),
                ),
        )
}

fn letter_badge(name: &str) -> impl IntoElement {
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

fn repository_row(row: RepositoryRow, selected: bool, on_click: ClickHandler) -> impl IntoElement {
    let name_color = if row.missing_folder {
        theme::muted()
    } else {
        theme::text()
    };
    let note = if row.missing_folder {
        MISSING_FOLDER_LABEL.to_owned()
    } else {
        row.location
    };
    div()
        .id(SharedString::from(row.key.display().to_string()))
        .debug_selector(|| format!("repository-row-{}", row.name))
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_xl()
        .border_1()
        .border_color(if selected {
            theme::border()
        } else {
            theme::bg()
        })
        .when(selected, |row| {
            row.bg(theme::surface_selected()).shadow_sm()
        })
        .when(!selected, |row| {
            row.hover(|hover| hover.bg(theme::surface_hover()))
        })
        .cursor_pointer()
        .child(letter_badge(&row.name))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(name_color)
                        .truncate()
                        .child(row.name),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted())
                        .truncate()
                        .child(note),
                ),
        )
        .on_click(on_click)
}

fn left_panel(
    model: LeftPanelModel,
    selected: Option<&Path>,
    on_select: &dyn Fn(PathBuf) -> ClickHandler,
    on_sign_out: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_mcp_info: Option<ClickHandler>,
    on_settings: Option<ClickHandler>,
) -> impl IntoElement {
    div()
        .debug_selector(|| "left-panel".to_owned())
        .w(px(LEFT_PANEL_WIDTH))
        .min_w(px(LEFT_PANEL_MIN_WIDTH))
        .flex_shrink(1.0)
        .h_full()
        .flex()
        .flex_col()
        .gap_4()
        .px_4()
        // Clears the window buttons, which sit over this panel.
        .pt(px(theme::TITLE_BAR_HEIGHT + 12.0))
        .pb_4()
        .bg(theme::bg())
        .child(brand_header(model.product_name))
        .child(
            div()
                .mt_2()
                .flex()
                .items_center()
                .justify_between()
                .px_2()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::muted())
                .child(model.repositories_label)
                .child(model.repository_count),
        )
        .child(
            div()
                .id("repository-list")
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap_1()
                .overflow_y_scroll()
                .children(model.rows.into_iter().map(|row| {
                    let is_selected = selected == Some(row.key.as_path());
                    let on_click = on_select(row.key.clone());
                    repository_row(row, is_selected, on_click)
                })),
        )
        .child(
            ProfileCard::new(model.profile, model.sign_out_label, on_sign_out)
                .mcp_server(on_mcp_info)
                .settings(on_settings),
        )
}

fn import_pill(
    label: &'static str,
    on_import: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id("import")
        .debug_selector(|| "import-pill".to_owned())
        .flex_none()
        .px_4()
        .py_2()
        .rounded_lg()
        .bg(theme::pill())
        .text_color(theme::pill_text())
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|hover| hover.opacity(0.88))
        .child(label)
        .on_click(on_import)
}

// ADR: Sam-ADR-012
fn refresh_pill(
    syncing: bool,
    on_refresh: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id("refresh")
        .debug_selector(|| "refresh-pill".to_owned())
        .flex_none()
        .px_4()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .text_color(theme::text())
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .when(syncing, |pill| pill.text_color(theme::muted()))
        .when(!syncing, |pill| {
            pill.cursor_pointer()
                .hover(|hover| hover.bg(theme::surface_hover()))
                .on_click(on_refresh)
        })
        .child(if syncing {
            SYNCING_LABEL
        } else {
            REFRESH_LABEL
        })
}

fn actions(
    import_label: &'static str,
    on_import: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    refresh: Option<(bool, impl Fn(&ClickEvent, &mut Window, &mut App) + 'static)>,
) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .gap_2()
        .when_some(refresh, |row, (syncing, on_refresh)| {
            row.child(refresh_pill(syncing, on_refresh))
        })
        .child(import_pill(import_label, on_import))
}

fn chip(text: String) -> gpui::Div {
    div()
        .min_w_0()
        .px_2()
        .py_0p5()
        .rounded_md()
        .bg(theme::track())
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text())
        .truncate()
        .child(text)
}

fn tab_pill(tab: TabModel, on_tab: Rc<dyn Fn(ListTab, &mut App)>) -> impl IntoElement {
    let which = tab.tab;
    div()
        .id(SharedString::from(format!("tab-{which:?}")))
        .debug_selector(move || format!("tab-{which:?}"))
        .cursor_pointer()
        .on_click(move |_, _, cx| on_tab(which, cx))
        // Each tab is as wide as its label plus a share of the spare width, so no label is
        // cut while there is room; only a very narrow window shortens them.
        .flex_grow(1.0)
        .min_w_0()
        .flex()
        .justify_center()
        .px_2()
        .py_1p5()
        .rounded_lg()
        .text_sm()
        .whitespace_nowrap()
        .overflow_hidden()
        .when(tab.active, |pill| {
            pill.bg(theme::surface())
                .text_color(theme::text())
                .font_weight(FontWeight::BOLD)
                .shadow_sm()
        })
        .when(!tab.active && which == ListTab::Conflicts, |pill| {
            pill.text_color(theme::accent()).font_weight(FontWeight::SEMIBOLD)
        })
        .when(!tab.active && which != ListTab::Conflicts, |pill| {
            pill.text_color(theme::muted())
                .hover(|hover| hover.text_color(theme::text()))
        })
        .child(div().min_w_0().truncate().child(tab.label))
}

pub const ACCEPT_RULE_CHECKS_LABEL: &str = "Accept";

/// One Decision Record in the list; `on_accept` accepts its Rule Checks waiting for review.
fn adr_list_row(
    row: AdrRowModel,
    on_accept: Option<ClickHandler>,
    expanded: bool,
    on_toggle: Rc<dyn Fn(String, &mut App)>,
    project: &str,
) -> impl IntoElement {
    let detail = expanded.then(|| adr_detail(&row, project));
    let toggle_id = row.adr_id.clone();
    let selector = format!("adr-row-{toggle_id}");
    let header = adr_row_header(row, on_accept);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .flex_none()
        .rounded_xl()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .cursor_pointer()
        .hover(|hover| hover.border_color(rgb(0xD9CFC6)))
        .when(expanded, |row| row.shadow_sm())
        .on_click(move |_, _, cx| on_toggle(toggle_id.clone(), cx))
        .child(header)
        .children(detail)
}

/// A labelled paragraph of an opened record; empty values are skipped.
fn detail_field(label: &'static str, value: String) -> Option<gpui::Div> {
    (!value.trim().is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::muted())
                    .child(label),
            )
            .child(div().text_sm().child(value))
    })
}

/// Whether a record matches the search `query` on any of its fields: ID, title, status,
/// affected paths, Project, Spec ID, supersede links, authors, dates and all of its text.
fn row_matches(row: &AdrRowModel, project: &str, query: &str) -> bool {
    let d = &row.detail;
    let fields = [
        row.adr_id.as_str(),
        &row.title,
        &row.status_label,
        &row.affects,
        project,
        &d.problem_statement,
        &d.decisions_taken,
        &d.alternate_decisions,
        &d.consequences,
        &d.spec,
        &d.superseded_by,
        &d.created_by,
        &d.updated_by,
        &d.created_at,
        &d.updated_at,
    ];
    let lists = d.concepts.iter().chain(&d.rules).chain(&d.supersedes).map(String::as_str);
    crate::features::search::matches(query, fields.into_iter().chain(lists))
}

/// One fact in an opened record's grid; "—" when the record has no value for it.
fn fact(label: &'static str, value: String) -> impl IntoElement {
    let value = if value.trim().is_empty() { "—".to_owned() } else { value };
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::muted())
                .child(label),
        )
        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(value))
}

/// An opened record: every fact about it, then its text.
fn adr_detail(row: &AdrRowModel, project: &str) -> gpui::Div {
    let AdrDetail {
        problem_statement,
        decisions_taken,
        alternate_decisions,
        consequences,
        concepts,
        rules,
        spec,
        supersedes,
        superseded_by,
        created_by,
        updated_by,
        created_at,
        updated_at,
    } = row.detail.clone();
    let facts = div()
        .grid()
        .grid_cols(2)
        .gap_x_6()
        .gap_y_3()
        .p_4()
        .rounded_lg()
        .bg(theme::bg())
        .child(fact("ADR ID", row.adr_id.clone()))
        .child(fact("Status", row.status_label.clone()))
        .child(fact("Project", project.to_owned()))
        .child(fact("Spec ID", spec))
        .child(fact("Supersedes", supersedes.join(", ")))
        .child(fact("Superseded by", superseded_by))
        .child(fact("Created by", created_by))
        .child(fact("Created", created_at))
        .child(fact("Updated by", updated_by))
        .child(fact("Updated", updated_at))
        .child(fact("Affects", row.affects.clone()));
    let text = [
        detail_field("Problem", problem_statement),
        detail_field("Decisions", decisions_taken),
        detail_field("Alternatives", alternate_decisions),
        detail_field("Consequences", consequences),
    ];
    let empty = text.iter().all(Option::is_none) && rules.is_empty() && concepts.is_empty();
    div()
        .flex()
        .flex_col()
        .gap_4()
        .px_5()
        .pb_5()
        .pt_4()
        .border_t_1()
        .border_color(theme::border())
        .child(facts)
        .children(text.into_iter().flatten())
        .when(!rules.is_empty(), |column| {
            column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::muted())
                            .child("Rules"),
                    )
                    .children(rules.into_iter().map(|rule| {
                        div()
                            .flex()
                            .gap_2()
                            .text_sm()
                            .child(div().flex_none().text_color(theme::accent()).child("•"))
                            .child(div().flex_1().min_w_0().child(rule))
                    })),
            )
        })
        .when(!concepts.is_empty(), |column| {
            column.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::muted())
                            .child("Concepts"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1p5()
                            .children(concepts.into_iter().map(|concept| chip(concept).flex_none())),
                    ),
            )
        })
        .when(empty, |column| {
            column.child(
                div()
                    .text_sm()
                    .text_color(theme::muted())
                    .child("No details yet. Refresh to load them."),
            )
        })
}

fn adr_row_header(row: AdrRowModel, on_accept: Option<ClickHandler>) -> impl IntoElement {
    let (status_text, status_fill) = row.status.colors();
    let waiting = row.rule_checks_label.clone().zip(on_accept);
    let adr_id = row.adr_id.clone();
    let status_pill = div()
        .flex_none()
        .px_3()
        .py_1()
        .rounded_full()
        .bg(status_fill)
        .text_color(status_text)
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .child(row.status_label);
    // The ID can be long (`2de321e1_ADR_001_call-services-…`): it shortens with an ellipsis so
    // the status always shows, and the title gets the full width below.
    div()
        .flex()
        .flex_col()
        .gap_2()
        .px_5()
        .py_4()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().flex_1().min_w_0().flex().child(chip(row.adr_id)))
                .child(status_pill),
        )
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .line_height(px(22.0))
                        .child(row.title),
                )
                .when(!row.affects.is_empty(), |column| {
                    column.child(
                        div()
                            .text_xs()
                            .text_color(theme::muted())
                            .truncate()
                            .child(row.affects),
                    )
                })
                .when_some(waiting, |column, (label, on_accept)| {
                    column.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .px_2()
                                    .rounded_md()
                                    .bg(theme::warning_bg())
                                    .text_color(theme::warning_text())
                                    .text_xs()
                                    .child(label),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("accept-rule-checks-{adr_id}")))
                                    .debug_selector(move || format!("accept-rule-checks-{adr_id}"))
                                    .px_2()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(theme::border())
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .child(ACCEPT_RULE_CHECKS_LABEL)
                                    .on_click(on_accept),
                            ),
                    )
                }),
        )
}

/// Runs with a conflict's id and the User's choice.
pub type ResolveHandler = Rc<dyn Fn(String, Choice, &mut App)>;

// ADR: Sam-ADR-014
fn resolve_button(
    label: &'static str,
    selector: String,
    id: (SharedString, usize),
    enabled: bool,
    primary: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .debug_selector(move || selector)
        .px_4()
        .py_1p5()
        .rounded_lg()
        .border_1()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .when(enabled && primary, |button| {
            button
                .bg(theme::accent())
                .border_color(theme::accent())
                .text_color(theme::pill_text())
                .hover(|hover| hover.bg(theme::accent_hover()))
        })
        .when(enabled && !primary, |button| {
            button
                .bg(theme::surface())
                .border_color(theme::border())
                .text_color(theme::text())
                .hover(|hover| hover.bg(theme::surface_hover()))
        })
        .when(enabled, |button| button.cursor_pointer().on_click(on_click))
        .when(!enabled, |button| {
            button
                .bg(theme::bg())
                .border_color(theme::border())
                .text_color(theme::muted())
        })
        .child(label)
}

// ADR: Sam-ADR-010
// ADR: Sam-ADR-014
fn conflict_card(model: ConflictCardModel, on_resolve: ResolveHandler) -> impl IntoElement {
    let ConflictCardModel {
        title,
        rows,
        resolving,
    } = model;
    let body = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_3()
        .p_5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .size(px(24.0))
                        .flex_none()
                        .rounded_full()
                        .bg(theme::accent())
                        .text_color(theme::pill_text())
                        .flex()
                        .justify_center()
                        .items_center()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child("!"),
                )
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::danger_text())
                        .child(title),
                ),
        )
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            let enabled = !resolving.contains(&row.id);
            let agent_line = row.agent_line();
            let button = |label, prefix: &'static str, choice, primary| {
                let on_resolve = on_resolve.clone();
                let id = row.id.clone();
                resolve_button(
                    label,
                    format!("conflict-{prefix}-{index}"),
                    (SharedString::from(format!("conflict-{prefix}")), index),
                    enabled,
                    primary,
                    move |_, _, cx| on_resolve(id.clone(), choice, cx),
                )
            };
            div()
                .flex()
                .items_start()
                .gap_4()
                .when(index > 0, |row| {
                    row.pt_3().border_t_1().border_color(theme::danger_border())
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .text_sm()
                        .text_color(theme::text())
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(row.hub_title.clone()))
                        .child(div().child(row.local_title.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::muted())
                                .child(format!("{} · {}", row.kind_text, row.ids)),
                        )
                        .children(row.diffs.iter().map(diff_block))
                        .when_some(agent_line, |column, line| {
                            column.child(div().text_xs().text_color(theme::muted()).child(line))
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .gap_2()
                        .child(button(conflicts_view::THEIRS_LABEL, "theirs", Choice::Theirs, true))
                        .child(button(
                            conflicts_view::SUPERSEDED_LABEL,
                            "superseded",
                            Choice::Superseded,
                            false,
                        )),
                )
        }));
    div()
        .debug_selector(|| "conflict-card".to_owned())
        .flex_none()
        .flex()
        .rounded_xl()
        .overflow_hidden()
        .bg(theme::danger_bg())
        .border_1()
        .border_color(theme::danger_border())
        .child(div().w(px(4.0)).flex_none().bg(theme::accent()))
        .child(body)
}

/// One field that differs: the hub's value above the local one.
fn diff_block(diff: &FieldDiff) -> impl IntoElement {
    let line = |side: &'static str, value: String| {
        div()
            .flex()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex_none()
                    .w(px(44.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::muted())
                    .child(side),
            )
            .child(div().flex_1().min_w_0().child(value))
    };
    div()
        .mt_1()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(theme::surface())
        .border_1()
        .border_color(theme::danger_border())
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .child(diff.field),
        )
        .child(line("Hub", diff.hub.clone()))
        .child(line("Local", diff.local.clone()))
}

/// The yellow notice at the top of the middle pane, above the repository name, while
/// Guardrails are missing or out of date. It sits inside the pane's padding so it lines up
/// with everything under it.
fn guardrails_banner(warning: &'static str, action: impl IntoElement) -> impl IntoElement {
    // The labels start with "! "; the icon circle stands in for it.
    let text = warning.strip_prefix("! ").unwrap_or(warning);
    div()
        .debug_selector(|| "guardrails-warning".to_owned())
        .w_full()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .pl_4()
        .pr_2()
        .py_2()
        .rounded_xl()
        .bg(theme::warning_bg())
        .border_1()
        .border_color(theme::warning_border())
        .text_color(theme::warning_text())
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .child(
            div()
                .size(px(20.0))
                .flex_none()
                .rounded_full()
                .bg(theme::warning_text())
                .text_color(theme::warning_bg())
                .flex()
                .justify_center()
                .items_center()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .child("!"),
        )
        .child(div().flex_1().min_w(px(200.0)).child(text))
        .child(action)
}

/// The button that adds or removes Guardrails. `on_notice` styles it for the yellow notice.
fn guardrails_action(
    label: &'static str,
    on_notice: bool,
    on_guardrails: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id("guardrails-action")
        .debug_selector(|| "guardrails-action".to_owned())
        .flex_none()
        .px_3()
        .py_1p5()
        .rounded_lg()
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .whitespace_nowrap()
        .cursor_pointer()
        .when(on_notice, |button| {
            button
                .bg(theme::warning_text())
                .text_color(theme::warning_bg())
                .hover(|hover| hover.opacity(0.88))
        })
        .when(!on_notice, |button| {
            button
                .border_1()
                .border_color(theme::border())
                .text_color(theme::text())
                .hover(|hover| hover.bg(theme::surface_hover()))
        })
        .child(label)
        .on_click(on_guardrails)
}

/// The Guardrails line under the repository name, once they are added: Remove Guardrails.
fn guardrails_line(
    model: GuardrailsModel,
    on_guardrails: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .debug_selector(|| "guardrails".to_owned())
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(guardrails_action(model.action_label, false, on_guardrails))
}

// ADR: Sam-ADR-014
fn middle_pane(
    model: MiddlePaneModel,
    on_import: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    refresh: Option<(bool, impl Fn(&ClickEvent, &mut Window, &mut App) + 'static)>,
    on_guardrails: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_accept_checks: &dyn Fn(String) -> ClickHandler,
    reconciliation: Option<AnyElement>,
    on_resolve: ResolveHandler,
    list: ListState,
    handlers: ListHandlers,
    search: Option<AnyElement>,
    knowledge: Option<AnyElement>,
) -> impl IntoElement {
    let outer = div()
        .flex_1()
        .min_w(px(MIDDLE_PANE_MIN_WIDTH))
        .h_full()
        .flex()
        .flex_col()
        .bg(theme::surface())
        .border_l_1()
        .border_color(theme::border());
    let pane = div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap_5()
        .px_8()
        .pt_7()
        .pb_6();

    let detail = match model.content {
        MiddleContent::Hint(hint) => {
            return outer.child(
                pane.child(div().flex().justify_end().child(actions(
                    model.import_label,
                    on_import,
                    refresh,
                )))
                .child(
                    div()
                        .debug_selector(|| "middle-hint".to_owned())
                        .text_sm()
                        .text_color(theme::muted())
                        .child(hint),
                ),
            );
        }
        MiddleContent::Repository(detail) => detail,
    };
    let project = detail.project.clone();
    let tab_rows: Vec<AdrRowModel> = detail
        .adr_rows
        .iter()
        .filter(|row| list.tab.shows(row.status))
        .cloned()
        .collect();
    let shown_rows: Vec<AdrRowModel> = tab_rows
        .iter()
        .filter(|row| row_matches(row, &project, &list.query))
        .cloned()
        .collect();
    let no_match = !list.query.trim().is_empty() && !tab_rows.is_empty() && shown_rows.is_empty();

    // While Guardrails need attention their button sits at the right of the yellow notice;
    // once they are added, Remove Guardrails stays under the repository name.
    let (banner, guardrails_row): (Option<AnyElement>, Option<AnyElement>) =
        match detail.guardrails.warning {
            Some(warning) => (
                Some(
                    guardrails_banner(
                        warning,
                        guardrails_action(detail.guardrails.action_label, true, on_guardrails),
                    )
                    .into_any_element(),
                ),
                None,
            ),
            None => (
                None,
                Some(guardrails_line(detail.guardrails, on_guardrails).into_any_element()),
            ),
        };
    let pane = pane
        .children(banner)
        .child(
        div()
            .flex()
            .items_start()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(detail.name),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                chip(detail.remote_url).debug_selector(|| "remote-url".to_owned()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme::muted())
                                    .child(detail.adr_count_label),
                            ),
                    )
                    .children(guardrails_row),
            )
            .child(actions(model.import_label, on_import, refresh)),
    )
    .children(search);
    // Specs and Glossary take the place of the tabs and the record list.
    if let Some(knowledge) = knowledge {
        return outer.child(pane.child(knowledge));
    }
    let pane = pane
    .child(
        div()
            .flex()
            .gap_1()
            .p_1()
            .rounded_xl()
            .bg(theme::track())
            .children(detail.tabs.into_iter().map(|tab| {
                let tab = TabModel { active: tab.tab == list.tab, ..tab };
                tab_pill(tab, handlers.on_tab.clone())
            })),
    )
    .children(detail.conflicts_empty_text.filter(|_| {
        matches!(list.tab, ListTab::All | ListTab::Conflicts)
    }).map(|text| {
        div()
            .debug_selector(|| "no-conflicts".to_owned())
            .text_sm()
            .text_color(theme::muted())
            .child(text)
    }))
    .child(
        div()
            .id("adr-list")
            .debug_selector(|| "adr-list".to_owned())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .overflow_y_scroll()
            // Reconciliation leads the All list: until it runs nothing is enforced.
            .children(reconciliation.filter(|_| list.tab == ListTab::All))
            .children(
                detail
                    .conflict_card
                    .clone()
                    .filter(|_| list.tab == ListTab::Conflicts)
                    .map(|card| conflict_card(*card, on_resolve.clone())),
            )
            .when(no_match, |column| {
                column.child(
                    div()
                        .debug_selector(|| "no-search-results".to_owned())
                        .py_6()
                        .flex()
                        .justify_center()
                        .text_sm()
                        .text_color(theme::muted())
                        .child(format!("No ADRs match \u{201c}{}\u{201d}", list.query.trim())),
                )
            })
            .children(
                shown_rows
                    .into_iter()
                    .map(|row| {
                        let on_accept = row
                            .rule_checks_label
                            .is_some()
                            .then(|| on_accept_checks(row.adr_id.clone()));
                        let expanded = list.expanded.as_deref() == Some(row.adr_id.as_str());
                        adr_list_row(row, on_accept, expanded, handlers.on_toggle.clone(), &project)
                    }),
            )
            .when(list.tab == ListTab::All, |column| {
                column.children(
                    detail
                        .conflict_card
                        .map(|card| conflict_card(*card, on_resolve)),
                )
            }),
    );

    outer.child(pane)
}

/// The signed-in screen.
///
/// Args:
///     profile: The signed-in User.
///     repositories: The Imported repositories.
///     selected: Path of the Selected repository, if any.
///     home: The home folder, shown as `~`.
///     on_select: Builds the click handler that selects the repository at a path.
///     on_import: Runs when the User clicks `+ Import`.
///     syncing: Whether a Sync is running; the Refresh pill then shows `Syncing…`.
///     on_refresh: Runs when the User clicks Refresh.
///     on_sign_out: Runs when the User clicks Sign out.
///     on_guardrails: Runs when the User clicks Add Guardrails or Remove Guardrails.
///     on_accept_checks: Builds the click handler that accepts a record's Rule Checks.
///     chat: The chat pane, drawn on the right while any repository is imported.
///     reconciliation: The Selected repository's Reconciliation card, drawn in place of the
///         Conflicts placeholder.
///     conflicts: The open conflicts of the Selected repository's Project.
///     resolving: Ids of the conflicts being resolved right now.
///     on_resolve: Runs with the conflict id and the User's choice.
///     search: The search box, drawn above the tabs while a repository is selected.
///     on_mcp_info: Opens the MCP server inspector; `None` hides the row that opens it.
///     on_settings: Opens Settings; `None` hides the row that opens it.
///     mcp: The MCP server inspector, drawn in place of the ADR list while it is open.
///     knowledge: The Specs or Glossary list, drawn in place of the tabs and the ADR list.
// ADR: Sam-ADR-014
#[allow(clippy::too_many_arguments)]
pub fn view(
    profile: &Profile,
    repositories: &[SavedRepository],
    selected: Option<&Path>,
    home: Option<&Path>,
    on_select: &dyn Fn(PathBuf) -> ClickHandler,
    on_import: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    syncing: bool,
    on_refresh: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_sign_out: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_guardrails: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_accept_checks: &dyn Fn(String) -> ClickHandler,
    chat: Option<AnyElement>,
    reconciliation: Option<AnyElement>,
    conflicts: &[ConflictRowModel],
    resolving: &HashSet<String>,
    on_resolve: ResolveHandler,
    list: ListState,
    handlers: ListHandlers,
    search: Option<AnyElement>,
    on_mcp_info: Option<ClickHandler>,
    on_settings: Option<ClickHandler>,
    mcp: Option<AnyElement>,
    knowledge: Option<AnyElement>,
) -> impl IntoElement {
    let MainWindowModel {
        left,
        middle,
        show_chat,
    } = main_window_model(profile, repositories, selected, home, conflicts, resolving);
    let refresh = (!repositories.is_empty()).then_some((syncing, on_refresh));
    let mcp_open = mcp.is_some();
    div()
        .size_full()
        .flex()
        .bg(theme::bg())
        .text_color(theme::text())
        .child(left_panel(left, selected, on_select, on_sign_out, on_mcp_info, on_settings))
        .when_some(mcp, |window, mcp| window.child(mcp))
        .when(!mcp_open, |window| window.child(middle_pane(
            middle,
            on_import,
            refresh,
            on_guardrails,
            on_accept_checks,
            reconciliation,
            on_resolve,
            list,
            handlers,
            search,
            knowledge,
        )))
        .children(chat.filter(|_| show_chat))
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        path::{Path, PathBuf},
        rc::Rc,
    };

    use adrhub_sync_client::AdrSummary;
    use gpui::{Context, Modifiers, Render, TestAppContext, VisualTestContext};
    use tempfile::TempDir;

    use super::mock::*;
    use super::*;

    fn adr(adr_id: &str, status: &str, affects: &[&str]) -> AdrSummary {
        AdrSummary {
            adr_id: adr_id.to_owned(),
            title: format!("Title of {adr_id}"),
            status: status.to_owned(),
            affects: affects.iter().map(|path| (*path).to_owned()).collect(),
            pending_rule_checks: 0,
            detail: Default::default(),
        }
    }

    fn saved(path: &str, adrs: Vec<AdrSummary>) -> SavedRepository {
        SavedRepository {
            path: PathBuf::from(path),
            remote_url: "https://bitbucket.org/team/app.git".to_owned(),
            project_id: "project-1".to_owned(),
            identifier: "APP".to_owned(),
            adrs,
            guardrails: None,
        }
    }

    const FORBIDDEN: [&str; 5] = ["Invite", "New ADR", "Live sync", "MCP", "Search"];

    fn assert_nothing_forbidden(model: &MainWindowModel) {
        for text in model.texts() {
            for forbidden in FORBIDDEN {
                assert!(!text.contains(forbidden), "{text:?} contains {forbidden:?}");
            }
        }
    }

    fn existing_repository(folder: &TempDir, name: &str, adrs: Vec<AdrSummary>) -> SavedRepository {
        let path = folder.path().join(name);
        std::fs::create_dir(&path).unwrap();
        saved(&path.display().to_string(), adrs)
    }

    #[test]
    fn the_header_should_warn_until_guardrails_are_added_and_then_offer_to_remove_them() {
        use crate::features::guardrails::{self, Choice, SkillChoice};
        let folder = TempDir::new().unwrap();
        let mut repository = existing_repository(&folder, "app", Vec::new());
        let git = std::process::Command::new("git")
            .arg("-C")
            .arg(&repository.path)
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(git.success());
        let guardrails_of = |repository: &SavedRepository| {
            let model = main_window_model(
                &Profile::new("sam@example.com"),
                std::slice::from_ref(repository),
                Some(&repository.path),
                None,
                &[],
                &HashSet::new(),
            );
            match model.middle.content {
                MiddleContent::Repository(pane) => pane.guardrails,
                MiddleContent::Hint(hint) => panic!("no repository pane: {hint}"),
            }
        };

        let before = guardrails_of(&repository);
        assert_eq!(before.warning, Some(GUARDRAILS_MISSING_LABEL));
        assert_eq!(before.action_label, ADD_GUARDRAILS_LABEL);

        let choice = Choice {
            hook: true,
            skill: SkillChoice::None,
            command: "/bin/true".into(),
        };
        repository.guardrails = Some(guardrails::add(&repository.path, &choice, &[]).unwrap());
        let after = guardrails_of(&repository);
        assert_eq!(after.warning, None);
        assert_eq!(after.action_label, REMOVE_GUARDRAILS_LABEL);
    }

    #[test]
    fn a_row_with_rule_checks_waiting_should_say_how_many_and_offer_accept() {
        let mut waiting = adr("A-1", "accepted", &[]);
        waiting.pending_rule_checks = 2;
        let mut one = adr("A-2", "accepted", &[]);
        one.pending_rule_checks = 1;
        let none = adr("A-3", "accepted", &[]);

        assert_eq!(adr_row(&waiting).rule_checks_label.as_deref(), Some("2 Rule Checks to review"));
        assert_eq!(adr_row(&one).rule_checks_label.as_deref(), Some("1 Rule Check to review"));
        assert_eq!(adr_row(&none).rule_checks_label, None);
    }

    #[test]
    fn status_counts_should_group_pending_with_proposed_and_count_superseded_on_its_own() {
        let counts = status_counts(&[
            adr("A-1", "accepted", &[]),
            adr("A-2", "proposed", &[]),
            adr("A-3", "pending", &[]),
            adr("A-4", "rejected", &[]),
            adr("A-5", "superseded", &[]),
            adr("A-6", "Accepted", &[]),
        ]);
        assert_eq!(
            counts,
            StatusCounts {
                all: 6,
                accepted: 2,
                proposed: 2,
                rejected: 1,
                superseded: 1,
            }
        );
    }

    #[test]
    fn search_should_match_a_record_on_any_field() {
        let mut summary = adr("APP-ADR-007", "superseded", &["billing/tax/"]);
        summary.detail.spec = "APP-SPEC-002".to_owned();
        summary.detail.created_by = "a1b2c3".to_owned();
        summary.detail.consequences = "Rounding moves to each line".to_owned();
        summary.detail.concepts = vec!["Banker's rounding".to_owned()];
        summary.detail.superseded_by = "APP-ADR-009".to_owned();
        let row = adr_row(&summary);
        for query in [
            "",
            "adr-007",
            "Title of",
            "superseded",
            "billing/tax",
            "github.com/team/app",
            "app-spec-002",
            "a1b2c3",
            "each LINE",
            "banker",
            "adr-009",
        ] {
            assert!(row_matches(&row, "github.com/team/app", query), "{query} should match");
        }
        assert!(!row_matches(&row, "github.com/team/app", "cents"));
    }

    #[test]
    fn status_counts_should_be_zero_for_no_adrs_and_ignore_unknown_statuses() {
        assert_eq!(status_counts(&[]), StatusCounts::default());
        let counts = status_counts(&[adr("A-1", "draft", &[])]);
        assert_eq!(
            counts,
            StatusCounts {
                all: 1,
                ..StatusCounts::default()
            }
        );
    }

    #[test]
    fn repository_rows_should_be_sorted_by_name_then_path() {
        let rows = repository_rows(
            &[
                saved("/b/zeta", vec![]),
                saved("/b/alpha", vec![]),
                saved("/a/alpha", vec![]),
            ],
            None,
        );
        assert_eq!(
            rows.iter().map(|row| row.key.as_path()).collect::<Vec<_>>(),
            [
                Path::new("/a/alpha"),
                Path::new("/b/alpha"),
                Path::new("/b/zeta")
            ]
        );
        assert_eq!(rows[0].name, "alpha");
    }

    #[test]
    fn repository_rows_should_shorten_home_only_on_a_path_boundary() {
        let rows = repository_rows(
            &[
                saved("/Users/sam/code/app", vec![]),
                saved("/Users/samuel/app", vec![]),
            ],
            Some(Path::new("/Users/sam")),
        );
        assert_eq!(rows[0].location, "~/code/app");
        assert_eq!(rows[1].location, "/Users/samuel/app");
    }

    #[test]
    fn repository_rows_should_be_empty_for_no_repositories() {
        assert!(repository_rows(&[], None).is_empty());
    }

    #[test]
    fn repository_rows_should_mark_only_a_deleted_folder_missing() {
        let folder = TempDir::new().unwrap();
        let existing = existing_repository(&folder, "existing", vec![]);
        let deleted = saved(&folder.path().join("deleted").display().to_string(), vec![]);
        let rows = repository_rows(&[existing, deleted], None);
        assert_eq!(rows[0].name, "deleted");
        assert!(rows[0].missing_folder);
        assert_eq!(rows[1].name, "existing");
        assert!(!rows[1].missing_folder);
    }

    #[test]
    fn every_mock_string_should_start_with_the_mock_prefix() {
        for text in MOCK_VISIBLE_STRINGS {
            assert!(text.starts_with("Mock:"), "{text:?}");
        }
    }

    #[test]
    fn empty_model_should_show_only_the_import_pill_and_the_hint_and_no_chat() {
        let model = main_window_model(
            &Profile::new("sam@example.com"),
            &[],
            None,
            None,
            &[],
            &HashSet::new(),
        );
        assert_eq!(model.middle.import_label, IMPORT_LABEL);
        assert_eq!(model.middle.content, MiddleContent::Hint(EMPTY_STATE_LABEL));
        assert!(!model.show_chat);
        assert_eq!(model.left.repository_count, "0");
        assert_eq!(model.left.profile.email, "sam@example.com");
        assert!(model.texts().iter().all(|text| !text.starts_with("Mock:")));
        assert_nothing_forbidden(&model);
    }

    #[test]
    fn populated_model_should_hold_real_counts_and_rows_and_no_mock_text() {
        let folder = TempDir::new().unwrap();
        let repository = existing_repository(
            &folder,
            "app",
            vec![
                adr("APP-ADR-001", "accepted", &["src/api", "docs"]),
                adr("APP-ADR-002", "pending", &[]),
                adr("APP-ADR-003", "superseded", &[]),
            ],
        );
        let model = main_window_model(
            &Profile::new("sam@example.com"),
            std::slice::from_ref(&repository),
            Some(&repository.path),
            Some(folder.path()),
            &[],
            &HashSet::new(),
        );

        assert_eq!(model.left.repository_count, "1");
        assert_eq!(model.left.rows[0].name, "app");
        assert_eq!(model.left.rows[0].location, "~/app");
        let MiddleContent::Repository(pane) = &model.middle.content else {
            panic!("expected the repository pane");
        };
        assert_eq!(pane.name, "app");
        assert_eq!(pane.remote_url, "https://bitbucket.org/team/app.git");
        assert_eq!(pane.adr_count_label, "3 ADRs");
        assert_eq!(
            pane.tabs
                .iter()
                .map(|tab| (tab.label.as_str(), tab.active))
                .collect::<Vec<_>>(),
            [
                ("All 3", true),
                ("Conflicts", false),
                ("Accepted 1", false),
                ("Proposed 1", false),
                ("Rejected 0", false),
                ("Superseded 1", false),
            ]
        );
        assert_eq!(
            pane.adr_rows[0],
            AdrRowModel {
                adr_id: "APP-ADR-001".to_owned(),
                title: "Title of APP-ADR-001".to_owned(),
                affects: "src/api, docs".to_owned(),
                status_label: "Accepted".to_owned(),
                status: AdrStatus::Accepted,
                rule_checks_label: None,
                detail: Default::default(),
            }
        );
        assert_eq!(pane.adr_rows[1].status_label, "Proposed");
        assert_eq!(pane.adr_rows[1].affects, "");
        assert_eq!(pane.adr_rows[2].status, AdrStatus::Superseded);
        assert_eq!(pane.conflict_card, None);
        assert_eq!(pane.conflicts_empty_text, Some("No open conflicts"));
        assert!(model.show_chat);

        assert!(!model.texts().contains(&EMPTY_STATE_LABEL));
        assert!(!model.texts().contains(&MISSING_FOLDER_LABEL));
        assert_nothing_forbidden(&model);
    }

    #[test]
    fn a_deleted_folder_should_be_labelled_and_never_show_credentials() {
        let mut repository = saved("/nowhere/provenance-missing-folder", vec![]);
        repository.remote_url = "https://me:secret@bitbucket.org/team/app.git".to_owned();
        let model = main_window_model(
            &Profile::new("sam@example.com"),
            std::slice::from_ref(&repository),
            Some(&repository.path),
            None,
            &[],
            &HashSet::new(),
        );
        assert!(model.texts().contains(&MISSING_FOLDER_LABEL));
        assert!(model.texts().iter().all(|text| !text.contains("secret")));
    }

    #[test]
    fn no_selection_should_ask_to_select_and_keep_the_chat() {
        let repositories = [saved("/r/app", vec![adr("APP-ADR-001", "accepted", &[])])];
        let model = main_window_model(
            &Profile::new("sam@example.com"),
            &repositories,
            None,
            None,
            &[],
            &HashSet::new(),
        );
        assert_eq!(
            model.middle.content,
            MiddleContent::Hint(NO_SELECTION_LABEL)
        );
        assert!(model.show_chat);
        assert!(!model.texts().contains(&"APP-ADR-001"));
    }

    #[test]
    fn an_unknown_selected_path_should_fall_back_to_the_hint() {
        let repositories = [saved("/r/app", vec![])];
        let model = main_window_model(
            &Profile::new("sam@example.com"),
            &repositories,
            Some(Path::new("/r/zzz")),
            None,
            &[],
            &HashSet::new(),
        );
        assert_eq!(
            model.middle.content,
            MiddleContent::Hint(NO_SELECTION_LABEL)
        );
    }

    struct Harness {
        repositories: Vec<SavedRepository>,
        selected: Option<PathBuf>,
        imports: Rc<Cell<usize>>,
        syncing: bool,
        refreshes: Rc<Cell<usize>>,
        profile: Profile,
        sign_outs: Rc<Cell<usize>>,
        conflicts: Vec<ConflictRowModel>,
        resolving: HashSet<String>,
        resolved: Rc<RefCell<Vec<(String, Choice)>>>,
    }

    impl Render for Harness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let imports = self.imports.clone();
            let sign_outs = self.sign_outs.clone();
            let resolved = self.resolved.clone();
            view(
                &self.profile,
                &self.repositories,
                self.selected.as_deref(),
                None,
                &|_| Box::new(|_, _, _| {}),
                move |_, _, _| imports.set(imports.get() + 1),
                self.syncing,
                {
                    let refreshes = self.refreshes.clone();
                    move |_, _, _| refreshes.set(refreshes.get() + 1)
                },
                move |_, _, _| sign_outs.set(sign_outs.get() + 1),
                |_, _, _| {},
                &|_| Box::new(|_, _, _| {}),
                Some(
                    div()
                        .debug_selector(|| "chat-pane".to_owned())
                        .w(px(340.0))
                        .h_full()
                        .into_any_element(),
                ),
                None,
                &self.conflicts,
                &self.resolving,
                Rc::new(move |id, choice, _| resolved.borrow_mut().push((id, choice))),
                ListState::default(),
                ListHandlers::noop(),
                None,
                None,
                Some(Box::new(|_, _, _| {})),
                None,
                None,
            )
        }
    }

    fn open(
        cx: &mut TestAppContext,
        repositories: Vec<SavedRepository>,
        selected: Option<PathBuf>,
    ) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
        let (imports, _, cx) = open_syncing(cx, repositories, selected, false);
        (imports, cx)
    }

    fn open_syncing(
        cx: &mut TestAppContext,
        repositories: Vec<SavedRepository>,
        selected: Option<PathBuf>,
        syncing: bool,
    ) -> (Rc<Cell<usize>>, Rc<Cell<usize>>, &mut VisualTestContext) {
        let imports = Rc::new(Cell::new(0));
        let refreshes = Rc::new(Cell::new(0));
        let (counter, refresh_counter) = (imports.clone(), refreshes.clone());
        let (_, cx) = cx.add_window_view(|_, _| Harness {
            repositories,
            selected,
            imports: counter,
            syncing,
            refreshes: refresh_counter,
            profile: Profile::new("sam@example.com"),
            sign_outs: Rc::new(Cell::new(0)),
            conflicts: Vec::new(),
            resolving: HashSet::new(),
            resolved: Rc::default(),
        });
        (imports, refreshes, cx)
    }

    fn open_profile(
        cx: &mut TestAppContext,
        profile: Profile,
    ) -> (Rc<Cell<usize>>, &mut VisualTestContext) {
        let sign_outs = Rc::new(Cell::new(0));
        let counter = sign_outs.clone();
        let (_, cx) = cx.add_window_view(|_, _| Harness {
            repositories: Vec::new(),
            selected: None,
            imports: Rc::new(Cell::new(0)),
            syncing: false,
            refreshes: Rc::new(Cell::new(0)),
            profile,
            sign_outs: counter,
            conflicts: Vec::new(),
            resolving: HashSet::new(),
            resolved: Rc::default(),
        });
        (sign_outs, cx)
    }

    fn google_profile() -> Profile {
        Profile {
            name: Some("Sam Bantham".to_owned()),
            ..Profile::new("sam@example.com")
        }
    }

    fn open_menu(cx: &mut VisualTestContext) {
        let card = cx.debug_bounds("profile-card").unwrap();
        cx.simulate_click(card.center(), Modifiers::none());
    }

    #[gpui::test]
    fn the_profile_card_should_show_the_google_name_and_hide_the_email_until_clicked(
        cx: &mut TestAppContext,
    ) {
        let (_, cx) = open_profile(cx, google_profile());
        assert!(cx.debug_bounds("profile-avatar").is_some());
        assert!(cx.debug_bounds("profile-name").is_some());
        assert!(cx.debug_bounds("profile-email").is_none());
        assert!(cx.debug_bounds("sign-out").is_none());
    }

    #[gpui::test]
    fn clicking_the_profile_should_open_a_menu_above_it_with_the_email_and_sign_out(
        cx: &mut TestAppContext,
    ) {
        let (sign_outs, cx) = open_profile(cx, google_profile());
        open_menu(cx);
        let card = cx.debug_bounds("profile-card").unwrap();
        let menu = cx.debug_bounds("profile-menu").unwrap();
        let panel = cx.debug_bounds("left-panel").unwrap();
        assert!(menu.bottom() <= card.top(), "{menu:?} is not above {card:?}");
        assert!(menu.left() >= panel.left() && menu.right() <= panel.right());
        assert!(cx.debug_bounds("profile-email").is_some());
        let button = cx.debug_bounds("sign-out").unwrap();
        cx.simulate_click(button.center(), Modifiers::none());
        assert_eq!(sign_outs.get(), 1);
        assert!(cx.debug_bounds("profile-menu").is_none(), "the menu stays open after Sign out");
    }

    #[gpui::test]
    fn the_brand_header_should_sit_below_the_window_buttons(cx: &mut TestAppContext) {
        let (_, cx) = open_profile(cx, google_profile());
        let panel = cx.debug_bounds("left-panel").unwrap();
        let brand = cx.debug_bounds("brand-header").unwrap();
        assert_eq!(panel.top(), px(0.0));
        assert!(brand.top() >= px(theme::TITLE_BAR_HEIGHT), "{brand:?}");
    }

    #[gpui::test]
    fn the_menu_should_offer_settings_and_close_when_it_is_clicked(cx: &mut TestAppContext) {
        let (_, cx) = open_profile(cx, google_profile());
        open_menu(cx);
        let item = cx.debug_bounds("settings-open").unwrap();
        cx.simulate_click(item.center(), Modifiers::none());
        assert!(cx.debug_bounds("profile-menu").is_none());
    }

    #[gpui::test]
    fn clicking_the_profile_again_or_outside_it_should_close_the_menu(cx: &mut TestAppContext) {
        let (_, cx) = open_profile(cx, google_profile());
        open_menu(cx);
        open_menu(cx);
        assert!(cx.debug_bounds("profile-menu").is_none());
        open_menu(cx);
        assert!(cx.debug_bounds("profile-menu").is_some());
        let panel = cx.debug_bounds("left-panel").unwrap();
        cx.simulate_click(gpui::point(panel.right() + px(40.0), px(100.0)), Modifiers::none());
        assert!(cx.debug_bounds("profile-menu").is_none());
    }

    #[gpui::test]
    fn without_a_google_name_the_card_should_show_the_email(cx: &mut TestAppContext) {
        let (_, cx) = open_profile(cx, Profile::new("sam@example.com"));
        assert!(cx.debug_bounds("profile-name").is_some());
        assert!(cx.debug_bounds("profile-avatar").is_some());
    }

    #[gpui::test]
    fn a_very_long_name_and_email_should_stay_inside_the_left_panel(cx: &mut TestAppContext) {
        let profile = Profile {
            name: Some("n".repeat(300)),
            ..Profile::new(format!("{}@example.com", "a".repeat(300)))
        };
        let (_, cx) = open_profile(cx, profile);
        open_menu(cx);
        let panel = cx.debug_bounds("left-panel").unwrap();
        for selector in ["profile-name", "profile-email", "sign-out", "profile-menu"] {
            let bounds = cx.debug_bounds(selector).unwrap();
            assert!(bounds.right() <= panel.right(), "{selector} {bounds:?} leaves {panel:?}");
            if selector != "profile-menu" {
                assert!(bounds.size.height < px(40.0), "{selector} {bounds:?} wraps");
            }
        }
    }

    #[gpui::test]
    fn refresh_should_be_hidden_with_nothing_imported(cx: &mut TestAppContext) {
        let (_, cx) = open(cx, Vec::new(), None);
        assert!(cx.debug_bounds("refresh-pill").is_none());
    }

    #[gpui::test]
    fn refresh_should_run_on_click_when_idle(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        let repository = existing_repository(&folder, "a", vec![]);
        let (_, refreshes, cx) = open_syncing(cx, vec![repository], None, false);
        let pill = cx.debug_bounds("refresh-pill").unwrap();
        cx.simulate_click(pill.center(), Modifiers::none());
        assert_eq!(refreshes.get(), 1);
    }

    #[gpui::test]
    fn refresh_should_ignore_clicks_while_syncing(cx: &mut TestAppContext) {
        let folder = TempDir::new().unwrap();
        let repository = existing_repository(&folder, "a", vec![]);
        let (_, refreshes, cx) = open_syncing(cx, vec![repository], None, true);
        let pill = cx.debug_bounds("refresh-pill").unwrap();
        cx.simulate_click(pill.center(), Modifiers::none());
        assert_eq!(refreshes.get(), 0);
    }

    #[gpui::test]
    fn empty_window_should_draw_the_pill_and_hint_and_no_chat_and_import_on_click(
        cx: &mut TestAppContext,
    ) {
        let (imports, cx) = open(cx, Vec::new(), None);
        assert!(cx.debug_bounds("middle-hint").is_some());
        assert!(cx.debug_bounds("chat-pane").is_none());
        assert!(cx.debug_bounds("adr-list").is_none());
        let pill = cx.debug_bounds("import-pill").unwrap();
        cx.simulate_click(pill.center(), Modifiers::none());
        assert_eq!(imports.get(), 1);
    }

    #[gpui::test]
    fn a_long_origin_url_should_not_push_the_import_pill_off_the_middle_pane(
        cx: &mut TestAppContext,
    ) {
        let mut repository = saved("/r/app", vec![adr("APP-ADR-001", "accepted", &["src"])]);
        repository.remote_url = format!("https://bitbucket.org/team/{}.git", "a".repeat(600));
        let (_, cx) = open(cx, vec![repository], Some(PathBuf::from("/r/app")));
        let pill = cx.debug_bounds("import-pill").unwrap();
        let chat = cx.debug_bounds("chat-pane").unwrap();
        let url = cx.debug_bounds("remote-url").unwrap();
        assert!(cx.debug_bounds("adr-list").is_some());
        assert!(cx.debug_bounds("conflict-card").is_none());
        assert!(cx.debug_bounds("no-conflicts").is_some());
        assert!(cx.debug_bounds("middle-hint").is_none());
        assert!(pill.right() <= chat.left(), "{pill:?} overlaps {chat:?}");
        assert!(url.right() <= pill.left(), "{url:?} overlaps {pill:?}");
        assert!(url.size.height < px(30.0), "{url:?} wraps onto more lines");
    }

    fn row(id: &str, reason: Option<&str>) -> ConflictRowModel {
        ConflictRowModel {
            id: id.to_owned(),
            hub_title: format!("ADR_{id}: Hub"),
            local_title: "Local".to_owned(),
            kind_text: "Same ADR, different content".to_owned(),
            agent_reason: reason.map(str::to_owned),
            ids: String::new(),
            diffs: Vec::new(),
        }
    }

    type Resolved = Rc<RefCell<Vec<(String, Choice)>>>;

    fn open_with_conflicts<'a>(
        cx: &'a mut TestAppContext,
        conflicts: Vec<ConflictRowModel>,
        resolving: &[&str],
    ) -> (Resolved, &'a mut VisualTestContext) {
        let resolved = Resolved::default();
        let shared = resolved.clone();
        let resolving = resolving.iter().map(|id| (*id).to_owned()).collect();
        let (_, cx) = cx.add_window_view(|_, _| Harness {
            repositories: vec![saved("/r/app", vec![])],
            selected: Some(PathBuf::from("/r/app")),
            imports: Rc::default(),
            syncing: false,
            refreshes: Rc::default(),
            profile: Profile::new("sam@example.com"),
            sign_outs: Rc::default(),
            conflicts,
            resolving,
            resolved: shared,
        });
        (resolved, cx)
    }

    #[test]
    fn the_pane_should_show_the_open_conflicts_in_the_tab_and_the_card() {
        let repositories = [saved("/r/app", vec![])];
        let rows = [row("aa", Some("unsure")), row("bb", None)];
        let model = main_window_model(
            &Profile::new("sam@example.com"),
            &repositories,
            Some(Path::new("/r/app")),
            None,
            &rows,
            &HashSet::new(),
        );
        let MiddleContent::Repository(pane) = &model.middle.content else {
            panic!("expected the repository pane");
        };
        assert_eq!(pane.tabs[1].label, "Conflicts 2");
        let card = pane.conflict_card.as_ref().unwrap();
        assert_eq!(card.title, "2 conflicts need you");
        assert_eq!(pane.conflicts_empty_text, None);
        let texts = model.texts();
        for expected in ["ADR_aa: Hub", "Local", "Same ADR, different content", "unsure"] {
            assert!(texts.contains(&expected), "{expected}");
        }
        assert_nothing_forbidden(&model);
    }

    #[gpui::test]
    fn theirs_and_superseded_should_report_the_matching_choice(cx: &mut TestAppContext) {
        let (resolved, cx) = open_with_conflicts(cx, vec![row("aa", None), row("bb", None)], &[]);
        assert!(cx.debug_bounds("conflict-card").is_some());
        assert!(cx.debug_bounds("no-conflicts").is_none());
        let theirs = cx.debug_bounds("conflict-theirs-0").unwrap();
        cx.simulate_click(theirs.center(), Modifiers::none());
        let superseded = cx.debug_bounds("conflict-superseded-1").unwrap();
        cx.simulate_click(superseded.center(), Modifiers::none());
        assert_eq!(
            *resolved.borrow(),
            [
                ("aa".to_owned(), Choice::Theirs),
                ("bb".to_owned(), Choice::Superseded)
            ]
        );
    }

    #[gpui::test]
    fn buttons_of_a_row_being_resolved_should_ignore_clicks(cx: &mut TestAppContext) {
        let (resolved, cx) =
            open_with_conflicts(cx, vec![row("aa", None), row("bb", None)], &["aa"]);
        for selector in ["conflict-theirs-0", "conflict-superseded-0"] {
            let button = cx.debug_bounds(selector).unwrap();
            cx.simulate_click(button.center(), Modifiers::none());
        }
        assert!(resolved.borrow().is_empty());
        let other = cx.debug_bounds("conflict-theirs-1").unwrap();
        cx.simulate_click(other.center(), Modifiers::none());
        assert_eq!(*resolved.borrow(), [("bb".to_owned(), Choice::Theirs)]);
    }
}
