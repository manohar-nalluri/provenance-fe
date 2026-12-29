//! What the Import popup shows until every repository is found and checked: a magnifier
//! circling a folder, and how far each step has come.

use std::{f32::consts::TAU, time::Duration};

use gpui::{
    Animation, AnimationExt, FontWeight, IntoElement, SharedString, div, prelude::*, px, svg,
};

use super::model::{Access, Candidate};
use crate::{
    assets::{FOLDER_ICON, SEARCH_ICON},
    theme,
};

const STAGE_SIZE: f32 = 176.0;
const FOLDER_SIZE: f32 = 56.0;
const MAGNIFIER_SIZE: f32 = 36.0;
/// How far the magnifier's centre stays from the folder's.
const ORBIT_RADIUS: f32 = 38.0;
const ORBIT_TIME: Duration = Duration::from_millis(2600);
const RING_TIME: Duration = Duration::from_millis(3000);
const RINGS: usize = 3;
const RING_OPACITY: f32 = 0.55;
/// Smooth enough here, at half the drawing work of a 60 Hz screen.
const MAX_FPS: f32 = 30.0;
const STEP_MARK_SIZE: f32 = 18.0;

/// How far the scan and the push access checks have come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Whether the Repository scan is still looking for repositories.
    pub finding: bool,
    pub found: usize,
    pub checked: usize,
}

impl Progress {
    pub fn new(finding: bool, candidates: &[Candidate]) -> Self {
        Self {
            finding,
            found: candidates.len(),
            checked: candidates
                .iter()
                .filter(|candidate| candidate.access != Access::Checking)
                .count(),
        }
    }

    pub fn title(&self) -> &'static str {
        if self.finding {
            "Looking for Bitbucket repositories…"
        } else {
            "Checking push access…"
        }
    }

    pub fn found_label(&self) -> String {
        format!("{} found", self.found)
    }

    /// The total is left out while it can still grow.
    pub fn checked_label(&self) -> String {
        if self.finding {
            format!("{} checked", self.checked)
        } else {
            format!("{} of {}", self.checked, self.found)
        }
    }
}

pub fn panel(progress: Progress) -> impl IntoElement {
    div()
        .debug_selector(|| "import-scanning".to_owned())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_4()
        .child(illustration())
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(progress.title()),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .rounded_xl()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .child(step(
                    "Finding repositories",
                    progress.found_label(),
                    !progress.finding,
                ))
                .child(step("Checking push access", progress.checked_label(), false)),
        )
}

fn step(label: &'static str, count: String, done: bool) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .child(
            div()
                .size(px(STEP_MARK_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .when(done, |mark| {
                    mark.bg(theme::accent())
                        .text_color(theme::pill_text())
                        .child("✓")
                })
                .when(!done, |mark| {
                    mark.border_2().border_color(theme::accent())
                }),
        )
        .child(div().flex_1().child(label))
        .child(div().text_color(theme::muted()).child(count))
}

/// Rings spreading from a folder that a magnifier circles. It stands still when the User has
/// asked for less motion.
fn illustration() -> impl IntoElement {
    let centre = STAGE_SIZE / 2.0;
    div()
        .relative()
        .size(px(STAGE_SIZE))
        .flex_none()
        .children((0..RINGS).map(|ring| {
            // Spread out evenly, so the rings also look right standing still.
            let offset = ring as f32 / RINGS as f32;
            div()
                .absolute()
                .rounded_full()
                .border_2()
                .border_color(theme::accent())
                .with_animation(
                    SharedString::from(format!("import-scan-ring-{ring}")),
                    Animation::new(RING_TIME).repeat().with_max_fps(MAX_FPS),
                    move |ring, time| {
                        let spread = (time + offset).fract();
                        let size = FOLDER_SIZE + (STAGE_SIZE - FOLDER_SIZE) * spread;
                        ring.size(px(size))
                            .left(px(centre - size / 2.0))
                            .top(px(centre - size / 2.0))
                            .opacity((1.0 - spread) * RING_OPACITY)
                    },
                )
        }))
        .child(
            svg()
                .path(FOLDER_ICON)
                .absolute()
                .left(px(centre - FOLDER_SIZE / 2.0))
                .top(px(centre - FOLDER_SIZE / 2.0))
                .size(px(FOLDER_SIZE))
                .text_color(theme::accent()),
        )
        .child(
            div()
                .absolute()
                .size(px(MAGNIFIER_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .shadow_md()
                .child(
                    svg()
                        .path(SEARCH_ICON)
                        .size(px(MAGNIFIER_SIZE * 0.6))
                        .text_color(theme::text()),
                )
                .with_animation(
                    "import-scan-magnifier",
                    Animation::new(ORBIT_TIME).repeat().with_max_fps(MAX_FPS),
                    move |magnifier, time| {
                        // Starts at the folder's lower right corner.
                        let angle = (time + 0.125) * TAU;
                        let corner = centre - MAGNIFIER_SIZE / 2.0;
                        magnifier
                            .left(px(corner + ORBIT_RADIUS * angle.cos()))
                            .top(px(corner + ORBIT_RADIUS * angle.sin()))
                    },
                ),
        )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::features::repo_import::LinkState;

    fn candidate(access: Access) -> Candidate {
        Candidate {
            path: PathBuf::from("/r/a"),
            remote_url: String::new(),
            access,
            link: LinkState::Idle,
            selected: false,
        }
    }

    #[test]
    fn progress_should_count_every_finished_check_whatever_its_answer() {
        let rows = [
            candidate(Access::Writable),
            candidate(Access::Denied),
            candidate(Access::Unavailable("x".into())),
            candidate(Access::Checking),
        ];
        let finding = Progress::new(true, &rows);
        assert_eq!(finding.title(), "Looking for Bitbucket repositories…");
        assert_eq!(finding.found_label(), "4 found");
        assert_eq!(finding.checked_label(), "3 checked");
        let checking = Progress::new(false, &rows);
        assert_eq!(checking.title(), "Checking push access…");
        assert_eq!(checking.checked_label(), "3 of 4");
    }
}
