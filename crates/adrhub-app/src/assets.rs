// ADR: Sam-ADR-013
//! Icons embedded in the binary and served to gpui's `svg()` element, plus the multi-colour
//! brand logo, served to `img()` (`svg()` would flatten it to one colour).

use std::borrow::Cow;

use gpui::{AssetSource, IntoElement, Result, SharedString, Styled, img, px};

pub const SEND_ICON: &str = "icons/send.svg";
pub const STOP_ICON: &str = "icons/stop.svg";
pub const CHEVRON_UP_ICON: &str = "icons/chevron-up.svg";
pub const SEARCH_ICON: &str = "icons/search.svg";
pub const FOLDER_ICON: &str = "icons/folder.svg";
/// Four people (quarters) gathered around a spark.
pub const LOGO: &str = "brand/logo.svg";
/// Google's "G", for the Sign in with Google button.
pub const GOOGLE_G: &str = "brand/google-g.svg";

/// The Provenance logo, `size` pixels square.
pub fn brand_mark(size: f32) -> impl IntoElement {
    img(LOGO).size(px(size)).flex_none()
}

const ICONS: [(&str, &[u8]); 7] = [
    (LOGO, include_bytes!("../assets/brand/logo.svg")),
    (GOOGLE_G, include_bytes!("../assets/brand/google-g.svg")),
    (SEND_ICON, include_bytes!("../assets/icons/send.svg")),
    (STOP_ICON, include_bytes!("../assets/icons/stop.svg")),
    (
        CHEVRON_UP_ICON,
        include_bytes!("../assets/icons/chevron-up.svg"),
    ),
    (SEARCH_ICON, include_bytes!("../assets/icons/search.svg")),
    (FOLDER_ICON, include_bytes!("../assets/icons/folder.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| {
                name.strip_prefix(path)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource;

    use super::*;

    #[test]
    fn load_should_return_bytes_for_every_asset() {
        for path in [SEND_ICON, STOP_ICON, CHEVRON_UP_ICON, SEARCH_ICON, FOLDER_ICON, LOGO, GOOGLE_G] {
            let bytes = Assets.load(path).unwrap().expect(path);
            assert!(bytes.starts_with(b"<svg"), "{path} is not an svg");
        }
    }

    #[test]
    fn load_should_return_none_for_an_unknown_path() {
        assert!(Assets.load("icons/missing.svg").unwrap().is_none());
    }

    #[test]
    fn list_should_name_both_icons() {
        let listed = Assets.list("icons").unwrap();
        assert_eq!(listed, [SEND_ICON, STOP_ICON, CHEVRON_UP_ICON, SEARCH_ICON, FOLDER_ICON]);
    }

    #[test]
    fn list_should_be_empty_for_an_unknown_folder() {
        assert!(Assets.list("nothing").unwrap().is_empty());
    }
}
