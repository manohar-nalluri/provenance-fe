// ADR: Sam-ADR-011
//! Shared colors. Light, warm off-white surfaces with one red-orange accent.

use gpui::{Rgba, rgb};

/// The strip at the top of the window that macOS draws the close, minimize and zoom buttons
/// over. Screens paint their own background under it and keep their content below it.
pub const TITLE_BAR_HEIGHT: f32 = 28.0;

pub fn bg() -> Rgba {
    rgb(0xF6F2EE)
}
pub fn surface() -> Rgba {
    rgb(0xFFFFFF)
}
pub fn surface_hover() -> Rgba {
    rgb(0xFBF8F5)
}
pub fn surface_selected() -> Rgba {
    rgb(0xFFFFFF)
}
pub fn border() -> Rgba {
    rgb(0xE8E1DA)
}
pub fn text() -> Rgba {
    rgb(0x1A1715)
}
pub fn muted() -> Rgba {
    rgb(0x6F665F)
}
pub fn accent() -> Rgba {
    rgb(0xC0432A)
}
pub fn accent_hover() -> Rgba {
    rgb(0xA8381F)
}
pub fn danger() -> Rgba {
    rgb(0xC0432A)
}
pub fn danger_bg() -> Rgba {
    rgb(0xFDF0EC)
}
pub fn success_bg() -> Rgba {
    rgb(0xE4F3E8)
}
pub fn warning_bg() -> Rgba {
    rgb(0xFBF0C6)
}
pub fn success_text() -> Rgba {
    rgb(0x1F6B3A)
}
pub fn warning_text() -> Rgba {
    rgb(0x7A5A06)
}
pub fn danger_text() -> Rgba {
    rgb(0x9A3420)
}
/// The track behind the segmented tabs.
pub fn track() -> Rgba {
    rgb(0xF1ECE7)
}
/// A soft border on red-tinted surfaces (the conflict card).
pub fn danger_border() -> Rgba {
    rgb(0xF2C6BA)
}
/// A soft border on yellow-tinted surfaces (the Guardrails notice).
pub fn warning_border() -> Rgba {
    rgb(0xEED9A0)
}
pub fn pill() -> Rgba {
    rgb(0x1A1A1A)
}
pub fn pill_text() -> Rgba {
    rgb(0xFFFFFF)
}

const BADGE_TINTS: [u32; 6] = [0xFBE3DD, 0xE3ECFB, 0xE4F3E8, 0xFBF0C6, 0xEEEAE6, 0xEDE5FA];
const BADGE_TEXTS: [u32; 6] = [0x9A3420, 0x2D5BB0, 0x2F7A47, 0x8A6508, 0x5E5650, 0x6B46B8];

fn badge_index(letter: char) -> usize {
    let upper = letter.to_ascii_uppercase();
    if upper.is_ascii_uppercase() {
        (upper as usize - 'A' as usize) % BADGE_TINTS.len()
    } else {
        0
    }
}

pub fn badge_tint(letter: char) -> Rgba {
    rgb(BADGE_TINTS[badge_index(letter)])
}
pub fn badge_text(letter: char) -> Rgba {
    rgb(BADGE_TEXTS[badge_index(letter)])
}

#[cfg(test)]
fn relative_luminance(color: Rgba) -> f32 {
    let linear = |channel: f32| {
        if channel <= 0.03928 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

#[cfg(test)]
pub fn contrast_ratio(foreground: Rgba, background: Rgba) -> f32 {
    let first = relative_luminance(foreground);
    let second = relative_luminance(background);
    let (lighter, darker) = if first > second {
        (first, second)
    } else {
        (second, first)
    };
    (lighter + 0.05) / (darker + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_ratio_white_on_black_is_21() {
        let ratio = contrast_ratio(rgb(0xFFFFFF), rgb(0x000000));
        assert!((ratio - 21.0).abs() < 0.01, "got {ratio}");
    }

    #[test]
    fn text_on_background_meets_aaa() {
        assert!(contrast_ratio(text(), bg()) >= 7.0);
    }

    #[test]
    fn muted_on_background_meets_aa() {
        let ratio = contrast_ratio(muted(), bg());
        assert!(ratio >= 4.5, "got {ratio}");
    }

    #[test]
    fn pill_text_on_pill_meets_aaa() {
        assert!(contrast_ratio(pill_text(), pill()) >= 7.0);
    }

    #[test]
    fn accent_on_surface_meets_aa() {
        let ratio = contrast_ratio(accent(), surface());
        assert!(ratio >= 4.5, "got {ratio}");
    }

    #[test]
    fn badge_tint_is_deterministic_and_case_insensitive() {
        assert_eq!(badge_tint('a'), badge_tint('a'));
        assert_eq!(badge_tint('a'), badge_tint('A'));
        assert_eq!(badge_text('q'), badge_text('Q'));
    }

    #[test]
    fn badge_tint_handles_non_alphabetic_input() {
        for letter in ['1', ' ', '_', 'é', '日', '\0'] {
            let _ = badge_tint(letter);
            let _ = badge_text(letter);
        }
    }

    #[test]
    fn badge_text_is_readable_on_its_tint() {
        for letter in 'A'..='F' {
            let ratio = contrast_ratio(badge_text(letter), badge_tint(letter));
            assert!(ratio >= 4.5, "{letter}: {ratio}");
        }
    }

    #[test]
    fn status_text_is_readable_on_tint_and_surface() {
        let cases = [
            ("success", success_text(), success_bg()),
            ("warning", warning_text(), warning_bg()),
            ("danger", danger_text(), danger_bg()),
        ];
        for (name, foreground, tint) in cases {
            let on_tint = contrast_ratio(foreground, tint);
            let on_surface = contrast_ratio(foreground, surface());
            assert!(on_tint >= 4.5, "{name} on tint: {on_tint}");
            assert!(on_surface >= 4.5, "{name} on surface: {on_surface}");
        }
    }

    #[test]
    fn text_and_muted_are_readable_on_surface() {
        assert!(contrast_ratio(text(), surface()) >= 7.0);
        assert!(contrast_ratio(muted(), surface()) >= 4.5);
    }

    #[test]
    fn accent_family_is_readable() {
        let on_tint = contrast_ratio(accent(), danger_bg());
        let hover = contrast_ratio(accent_hover(), surface());
        assert!(on_tint >= 4.5, "accent on danger_bg: {on_tint}");
        assert!(hover >= 4.5, "accent_hover on surface: {hover}");
    }
}
