//! Placeholder home screen shown after sign-in. The decisions listed are fake
//! sample data until the ADR browser exists.

use gpui::{
    App, ClickEvent, FontWeight, IntoElement, Rgba, SharedString, Window, div, prelude::*, px,
};

use crate::theme;

struct Sample {
    id: &'static str,
    title: &'static str,
    project: &'static str,
    status: &'static str,
}

const SAMPLES: [Sample; 5] = [
    Sample { id: "Sam_ADR_001", title: "Cargo workspace with one app process", project: "provenance-fe", status: "Accepted" },
    Sample { id: "Sam_ADR_002", title: "ADR IDs are assigned by the Mac app", project: "provenance-be", status: "Accepted" },
    Sample { id: "Sam_ADR_003", title: "Server clock sync, last write wins", project: "provenance-be", status: "Accepted" },
    Sample { id: "Sam_ADR_004", title: "Sign in with Google, foxsense.io only", project: "provenance-fe", status: "Pending" },
    Sample { id: "Sam_ADR_005", title: "Local MongoDB for the ADR store", project: "provenance-fe", status: "Pending" },
];

fn status_color(status: &str) -> Rgba {
    match status {
        "Accepted" => theme::success(),
        "Pending" => theme::warning(),
        _ => theme::muted(),
    }
}

fn nav_item(label: &'static str, active: bool) -> impl IntoElement {
    div()
        .px_3()
        .py_2()
        .rounded_lg()
        .text_sm()
        .when(active, |d| d.bg(theme::surface_hover()).font_weight(FontWeight::SEMIBOLD))
        .when(!active, |d| d.text_color(theme::muted()))
        .child(label)
}

fn sample_row(s: &Sample) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px_4()
        .py_3()
        .rounded_lg()
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(s.title))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted())
                        .child(format!("{} · {}", s.id, s.project)),
                ),
        )
        .child(
            div()
                .px_2()
                .py_0p5()
                .rounded_full()
                .text_xs()
                .border_1()
                .border_color(status_color(s.status))
                .text_color(status_color(s.status))
                .child(s.status),
        )
}

/// The signed-in screen. `on_sign_out` runs when the User clicks Sign out.
pub fn view(
    email: &SharedString,
    on_sign_out: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let initial: SharedString = email
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_default()
        .into();

    div()
        .size_full()
        .flex()
        .bg(theme::bg())
        .text_color(theme::text())
        .child(
            div()
                .w(px(230.0))
                .h_full()
                .flex()
                .flex_col()
                .justify_between()
                .p_4()
                .bg(theme::surface())
                .border_r_1()
                .border_color(theme::border())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .size(px(28.0))
                                        .rounded_lg()
                                        .bg(theme::accent())
                                        .flex()
                                        .justify_center()
                                        .items_center()
                                        .font_weight(FontWeight::BOLD)
                                        .child("P"),
                                )
                                .child(div().font_weight(FontWeight::BOLD).child("Provenance")),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(nav_item("Decisions", true))
                                .child(nav_item("Projects", false))
                                .child(nav_item("Sync", false)),
                        ),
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
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_4()
                .p_6()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Decisions"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme::muted())
                                .child("Sample data. Your team's real decisions will appear here."),
                        ),
                )
                .child(div().flex().flex_col().gap_2().children(SAMPLES.iter().map(sample_row))),
        )
}
