// ADR: Sam-ADR-003
// ADR: Sam-ADR-004
//! Main window shown after the startup scan: the repositories on the left, the
//! selected repository in the middle. Everything on it is real data; the ADR,
//! conflict and chat panes appear when their features exist.

use std::path::{Path, PathBuf};

use adrhub_git::{Repository, redact_credentials};
use gpui::{
    App, ClickEvent, FontWeight, IntoElement, SharedString, Window, div, linear_color_stop,
    linear_gradient, prelude::*, px, rgb, rgba,
};

use crate::{
    features::repo_scan::{RepositoryScan, ScanState},
    theme,
};

pub struct RepositoryRow {
    /// The repository's path, used to identify the selection.
    pub key: PathBuf,
    pub name: String,
    pub location: String,
}

pub struct RepositoryDetail {
    pub location: String,
    pub remote_urls: Vec<String>,
}

/// Shows `path` with the home folder written as `~`, only on a path boundary.
fn display_path(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(relative) if relative.as_os_str().is_empty() => "~".to_owned(),
        Some(relative) => format!("~/{}", relative.display()),
        None => path.display().to_string(),
    }
}

/// Builds the left-list rows.
///
/// Args:
///     repositories: Repositories that have at least one remote.
///     home: The home folder, shown as `~` at the start of a path.
///
/// Returns:
///     One row per repository, sorted by path.
pub fn repository_rows(repositories: &[Repository], home: Option<&Path>) -> Vec<RepositoryRow> {
    let mut rows: Vec<RepositoryRow> = repositories
        .iter()
        .map(|repository| RepositoryRow {
            key: repository.path.clone(),
            name: repository
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| repository.path.display().to_string()),
            location: display_path(&repository.path, home),
        })
        .collect();
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    rows
}

/// Returns: the repository whose path equals `selected`, if any.
pub fn selected_repository<'a>(
    repositories: &'a [Repository],
    selected: Option<&Path>,
) -> Option<&'a Repository> {
    let selected = selected?;
    repositories
        .iter()
        .find(|repository| repository.path == selected)
}

/// Returns: the path and every remote URL of `repository`, credentials removed.
pub fn repository_detail(repository: &Repository, home: Option<&Path>) -> RepositoryDetail {
    RepositoryDetail {
        location: display_path(&repository.path, home),
        remote_urls: repository
            .remote_urls
            .iter()
            .map(|url| redact_credentials(url))
            .collect(),
    }
}

fn unreadable_note(count: usize) -> String {
    let noun = if count == 1 { "folder" } else { "folders" };
    format!("{count} {noun} could not be read")
}

/// Serif display face installed with macOS, used for the product name.
const BRAND_FONT: &str = "Didot";

/// The product mark and name shown at the top of the left panel.
fn brand_header() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_3()
        .pb_2()
        .child(
            div()
                .size(px(40.0))
                .flex_none()
                .rounded_xl()
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(theme::brand_start(), 0.0),
                    linear_color_stop(theme::brand_end(), 1.0),
                ))
                .border_1()
                .border_color(rgba(0xffffff33))
                .shadow_md()
                .flex()
                .justify_center()
                .items_center()
                .text_xl()
                .font_family(BRAND_FONT)
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(rgb(0xffffff))
                .child("P"),
        )
        .child(
            div()
                .font_family(BRAND_FONT)
                .italic()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .child("Provenance"),
        )
}

fn note(text: String, color: gpui::Rgba) -> impl IntoElement {
    div().text_sm().text_color(color).child(text)
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn repository_row(row: RepositoryRow, selected: bool, on_click: ClickHandler) -> impl IntoElement {
    div()
        .id(SharedString::from(row.key.display().to_string()))
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_lg()
        .border_1()
        .border_color(if selected {
            theme::accent()
        } else {
            theme::surface()
        })
        .when(selected, |row| row.bg(theme::surface_hover()))
        .cursor_pointer()
        .hover(|hover| hover.bg(theme::surface_hover()))
        .child(div().font_weight(FontWeight::SEMIBOLD).child(row.name))
        .child(
            div()
                .text_xs()
                .text_color(theme::muted())
                .overflow_hidden()
                .child(row.location),
        )
        .on_click(on_click)
}

fn detail_pane(detail: Option<(String, RepositoryDetail)>) -> impl IntoElement {
    let content = match detail {
        Some((name, detail)) => div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_2xl().font_weight(FontWeight::BOLD).child(name))
            .child(
                div()
                    .text_sm()
                    .text_color(theme::muted())
                    .child(detail.location),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Remotes"))
                    .children(detail.remote_urls.into_iter().map(|url| {
                        div()
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(theme::surface())
                            .border_1()
                            .border_color(theme::border())
                            .text_sm()
                            .child(url)
                    })),
            ),
        None => div(),
    };
    div().flex_1().h_full().p_6().child(content)
}

/// The signed-in screen.
///
/// Args:
///     email: The signed-in User.
///     scan: The live Repository scan.
///     home: The home folder, shown as `~`.
///     selected: Path of the Selected repository, if any.
///     on_select: Builds the click handler that selects the repository at a path.
///     on_sign_out: Runs when the User clicks Sign out.
pub fn view(
    email: &SharedString,
    scan: &RepositoryScan,
    home: Option<&Path>,
    selected: Option<&Path>,
    on_select: &dyn Fn(PathBuf) -> ClickHandler,
    on_sign_out: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let initial: SharedString = email
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default()
        .into();
    let found = scan.repositories().len();
    let unreadable = scan.unreadable_folders();
    let scan_note = match scan.state() {
        ScanState::Running => Some(note(
            format!("Scanning in the background… {found} found so far"),
            theme::muted(),
        )),
        ScanState::Failed(message) => Some(note(message.clone(), theme::danger())),
        ScanState::Done if found == 0 => Some(note(
            "No git repositories with a remote found".to_owned(),
            theme::muted(),
        )),
        ScanState::Done => None,
    };
    let rows = repository_rows(scan.repositories(), home);
    let detail = selected_repository(scan.repositories(), selected).map(|repository| {
        let name = repository
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| repository.path.display().to_string());
        (name, repository_detail(repository, home))
    });

    div()
        .size_full()
        .flex()
        .bg(theme::bg())
        .text_color(theme::text())
        .child(
            div()
                .w(px(300.0))
                .h_full()
                .flex()
                .flex_col()
                .gap_4()
                .p_4()
                .bg(theme::surface())
                .border_r_1()
                .border_color(theme::border())
                .child(brand_header())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Repositories"),
                        )
                        .children(scan_note)
                        .children(
                            (unreadable > 0)
                                .then(|| note(unreadable_note(unreadable), theme::warning())),
                        ),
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
                        .children(rows.into_iter().map(|row| {
                            let is_selected = selected == Some(row.key.as_path());
                            let on_click = on_select(row.key.clone());
                            repository_row(row, is_selected, on_click)
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .size(px(30.0))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(theme::accent())
                                        .flex()
                                        .justify_center()
                                        .items_center()
                                        .text_sm()
                                        .font_weight(FontWeight::BOLD)
                                        .child(initial),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::muted())
                                        .overflow_hidden()
                                        .child(email.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id("sign-out")
                                .px_3()
                                .py_2()
                                .rounded_lg()
                                .text_sm()
                                .text_center()
                                .border_1()
                                .border_color(theme::border())
                                .cursor_pointer()
                                .hover(|h| h.bg(theme::surface_hover()))
                                .child("Sign out")
                                .on_click(on_sign_out),
                        ),
                ),
        )
        .child(detail_pane(detail))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use adrhub_git::Repository;

    use super::*;

    fn repository(path: &str, urls: &[&str]) -> Repository {
        Repository {
            path: PathBuf::from(path),
            remote_urls: urls.iter().map(|url| (*url).to_owned()).collect(),
        }
    }

    #[test]
    fn repository_rows_should_give_name_and_tilde_location() {
        let rows = repository_rows(
            &[repository("/Users/sam/code/app", &["u"])],
            Some(Path::new("/Users/sam")),
        );
        assert_eq!(rows[0].name, "app");
        assert_eq!(rows[0].location, "~/code/app");
        assert_eq!(rows[0].key, PathBuf::from("/Users/sam/code/app"));
    }

    #[test]
    fn repository_rows_should_be_sorted_by_path() {
        let rows = repository_rows(&[repository("/b", &["u"]), repository("/a", &["u"])], None);
        assert_eq!(
            rows.iter()
                .map(|row| row.location.as_str())
                .collect::<Vec<_>>(),
            ["/a", "/b"]
        );
    }

    #[test]
    fn repository_rows_should_be_empty_for_no_repositories() {
        assert!(repository_rows(&[], None).is_empty());
    }

    #[test]
    fn repository_rows_should_not_shorten_a_path_that_only_shares_a_prefix_with_home() {
        let rows = repository_rows(
            &[repository("/Users/samuel/app", &["u"])],
            Some(Path::new("/Users/sam")),
        );
        assert_eq!(rows[0].location, "/Users/samuel/app");
    }

    #[test]
    fn selected_repository_should_find_by_path() {
        let repositories = [repository("/a", &["u"]), repository("/b", &["u"])];
        let found = selected_repository(&repositories, Some(Path::new("/b")));
        assert_eq!(
            found.map(|repository| repository.path.as_path()),
            Some(Path::new("/b"))
        );
    }

    #[test]
    fn selected_repository_should_be_none_for_an_unknown_path_or_no_selection() {
        let repositories = [repository("/a", &["u"])];
        assert!(selected_repository(&repositories, Some(Path::new("/zzz"))).is_none());
        assert!(selected_repository(&repositories, None).is_none());
    }

    #[test]
    fn repository_detail_should_list_every_remote_url_without_credentials() {
        let detail = repository_detail(
            &repository(
                "/Users/sam/app",
                &[
                    "https://me:secret@host.com/x.git",
                    "git@github.com:org/x.git",
                ],
            ),
            Some(Path::new("/Users/sam")),
        );
        assert_eq!(detail.location, "~/app");
        assert_eq!(
            detail.remote_urls,
            ["https://host.com/x.git", "git@github.com:org/x.git"]
        );
    }

    #[test]
    fn unreadable_note_should_use_singular_and_plural() {
        assert_eq!(unreadable_note(1), "1 folder could not be read");
        assert_eq!(unreadable_note(2), "2 folders could not be read");
    }
}
