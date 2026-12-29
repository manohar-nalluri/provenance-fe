// ADR: Sam-ADR-013
//! The signed-in User at the bottom of the left panel: Google photo and name; clicking
//! opens a menu above it with the email, Settings, the MCP server inspector and Sign out.

use std::{path::PathBuf, rc::Rc};

use gpui::{
    App, Bounds, ClickEvent, ElementId, Entity, FontWeight, ObjectFit, Pixels, RenderOnce, StyledImage,
    Window, div, img, prelude::*, px, svg,
};

use crate::{
    assets::CHEVRON_UP_ICON,
    features::{mcp_server, settings},
    theme,
};

const AVATAR_SIZE: f32 = 32.0;
const CHEVRON_SIZE: f32 = 14.0;
const MENU_GAP: f32 = 8.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// Google account display name, when Google shared one.
    pub name: Option<String>,
    pub email: String,
    /// Downloaded Google photo, once it is on disk.
    pub avatar: Option<PathBuf>,
}

impl Profile {
    pub fn new(email: impl Into<String>) -> Self {
        Self {
            name: None,
            email: email.into(),
            avatar: None,
        }
    }

    /// The Google name, or the email while there is none.
    pub fn display_name(&self) -> &str {
        match self.name.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => name,
            _ => &self.email,
        }
    }
}

/// The first letter or digit of `text`, uppercased, for the letter avatar.
///
/// Args:
///     text: The display name or email.
///
/// Returns:
///     One uppercase character, or `?` when there is no letter or digit.
pub fn avatar_initial(text: &str) -> String {
    text.chars()
        .find(|character| character.is_alphanumeric())
        .map(|character| character.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_owned())
}

/// Whether the menu is open and where it was last drawn; the menu sits outside the
/// card's own bounds, so a press on it must not count as a press outside.
#[derive(Default)]
struct MenuState {
    open: bool,
    menu_bounds: Option<Bounds<Pixels>>,
}

type SignOut = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ProfileCard {
    profile: Profile,
    sign_out_label: &'static str,
    on_sign_out: SignOut,
    /// Opens the MCP server inspector; `None` leaves it out of the menu.
    on_mcp_server: Option<SignOut>,
    /// Opens Settings; `None` leaves it out of the menu.
    on_settings: Option<SignOut>,
}

impl ProfileCard {
    pub fn new(
        profile: Profile,
        sign_out_label: &'static str,
        on_sign_out: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            profile,
            sign_out_label,
            on_sign_out: Rc::new(on_sign_out),
            on_mcp_server: None,
            on_settings: None,
        }
    }

    /// Adds "Settings" to the menu.
    pub fn settings(
        mut self,
        on_open: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    ) -> Self {
        self.on_settings = on_open.map(|f| Rc::new(f) as SignOut);
        self
    }

    /// Adds "MCP server" to the menu.
    pub fn mcp_server(
        mut self,
        on_open: Option<impl Fn(&ClickEvent, &mut Window, &mut App) + 'static>,
    ) -> Self {
        self.on_mcp_server = on_open.map(|f| Rc::new(f) as SignOut);
        self
    }
}

/// One entry of the menu; it closes the menu when clicked.
fn menu_item(
    id: &'static str,
    badge: &'static str,
    label: &'static str,
    hint: &'static str,
    on_open: SignOut,
    menu: Entity<MenuState>,
) -> impl IntoElement {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1p5()
        .rounded_lg()
        .cursor_pointer()
        .hover(|hover| hover.bg(theme::bg()))
        .child(
            div()
                .flex_none()
                .px_1()
                .rounded_md()
                .bg(theme::track())
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::accent())
                .child(badge),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(label),
                )
                .child(div().text_xs().text_color(theme::muted()).truncate().child(hint)),
        )
        .on_click(move |event, window, cx| {
            menu.update(cx, |state, cx| {
                state.open = false;
                cx.notify();
            });
            on_open(event, window, cx)
        })
}

fn avatar(profile: &Profile) -> impl IntoElement {
    let initial = avatar_initial(profile.display_name());
    let letter = move || {
        div()
            .size_full()
            .rounded_full()
            .flex()
            .justify_center()
            .items_center()
            .bg(theme::accent())
            .text_color(theme::pill_text())
            .text_sm()
            .font_weight(FontWeight::BOLD)
            .child(initial.clone())
            .into_any_element()
    };
    let content = match &profile.avatar {
        Some(path) => img(path.clone())
            .size_full()
            .rounded_full()
            .object_fit(ObjectFit::Cover)
            .with_fallback(letter.clone())
            .into_any_element(),
        None => letter(),
    };
    div()
        .debug_selector(|| "profile-avatar".to_owned())
        .size(px(AVATAR_SIZE))
        .flex_none()
        .rounded_full()
        .child(content)
}

impl RenderOnce for ProfileCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let open = window.use_keyed_state(ElementId::from("profile-menu"), cx, |_, _| {
            MenuState::default()
        });
        let is_open = open.read(cx).open;
        let (toggle, dismiss) = (open.clone(), open);

        let card = div()
            .id("profile-card")
            .debug_selector(|| "profile-card".to_owned())
            .flex()
            .items_center()
            .gap_2()
            .p_2()
            .rounded_lg()
            .cursor_pointer()
            .when(is_open, |card| card.bg(theme::bg()))
            .hover(|hover| hover.bg(theme::bg()))
            .child(avatar(&self.profile))
            .child(
                div()
                    .debug_selector(|| "profile-name".to_owned())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text())
                    .child(self.profile.display_name().to_owned()),
            )
            .child(
                svg()
                    .path(CHEVRON_UP_ICON)
                    .size(px(CHEVRON_SIZE))
                    .flex_none()
                    .text_color(theme::muted()),
            )
            .on_click(move |_, _, cx| {
                toggle.update(cx, |state, cx| {
                    state.open = !state.open;
                    cx.notify();
                })
            });

        let on_sign_out = self.on_sign_out;
        let close_after_click = dismiss.clone();
        let item = |id, badge, label, hint, on_open: Option<SignOut>| {
            on_open.map(|on_open| menu_item(id, badge, label, hint, on_open, dismiss.clone()))
        };
        let items: Vec<_> = [
            item("settings-open", "SET", settings::TITLE, settings::OPEN_HINT, self.on_settings),
            item("mcp-server-open", "MCP", mcp_server::OPEN_LABEL, mcp_server::OPEN_HINT, self.on_mcp_server),
        ]
        .into_iter()
        .flatten()
        .collect();
        let menu = div()
            .id("profile-menu")
            .debug_selector(|| "profile-menu".to_owned())
            .occlude()
            .absolute()
            .bottom_full()
            .left_0()
            .right_0()
            .mb(px(MENU_GAP))
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_xl()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .shadow_lg()
            .child(
                div()
                    .debug_selector(|| "profile-email".to_owned())
                    .px_2()
                    .py_1()
                    .truncate()
                    .text_xs()
                    .text_color(theme::muted())
                    .child(self.profile.email.clone()),
            )
            .child(div().h(px(1.0)).bg(theme::border()))
            .when(!items.is_empty(), |menu| {
                menu.children(items).child(div().h(px(1.0)).bg(theme::border()))
            })
            .child(
                div()
                    .id("sign-out")
                    .debug_selector(|| "sign-out".to_owned())
                    .px_2()
                    .py_1()
                    .rounded_lg()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::danger_text())
                    .cursor_pointer()
                    .hover(|hover| hover.bg(theme::danger_bg()))
                    .child(self.sign_out_label)
                    .on_click(move |event, window, cx| {
                        close_after_click.update(cx, |state, cx| {
                            state.open = false;
                            cx.notify();
                        });
                        on_sign_out(event, window, cx)
                    }),
            );

        div()
            .on_children_prepainted({
                let state = dismiss.clone();
                move |children, _, cx| {
                    let menu_bounds = (is_open && children.len() > 1).then(|| children[0]);
                    state.update(cx, |state, _| state.menu_bounds = menu_bounds);
                }
            })
            .id("profile")
            .relative()
            .flex_none()
            .pt_3()
            .border_t_1()
            .border_color(theme::border())
            .on_mouse_down_out(move |event, _, cx| {
                dismiss.update(cx, |state, cx| {
                    let on_menu = state
                        .menu_bounds
                        .is_some_and(|bounds| bounds.contains(&event.position));
                    if state.open && !on_menu {
                        state.open = false;
                        cx.notify();
                    }
                })
            })
            .when(is_open, |wrapper| wrapper.child(menu))
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_should_prefer_the_google_name() {
        let profile = Profile {
            name: Some("Sam Bantham".into()),
            ..Profile::new("sam@x.io")
        };
        assert_eq!(profile.display_name(), "Sam Bantham");
    }

    #[test]
    fn display_name_should_fall_back_to_the_email_when_the_name_is_missing_or_blank() {
        assert_eq!(Profile::new("sam@x.io").display_name(), "sam@x.io");
        let blank = Profile {
            name: Some("  ".into()),
            ..Profile::new("sam@x.io")
        };
        assert_eq!(blank.display_name(), "sam@x.io");
    }

    #[test]
    fn avatar_initial_should_uppercase_the_first_letter() {
        assert_eq!(avatar_initial("sam@x.io"), "S");
    }

    #[test]
    fn avatar_initial_should_skip_leading_symbols() {
        assert_eq!(avatar_initial(".bob@x.io"), "B");
    }

    #[test]
    fn avatar_initial_should_fall_back_for_empty_or_symbol_only_input() {
        assert_eq!(avatar_initial(""), "?");
        assert_eq!(avatar_initial("@@"), "?");
    }
}
