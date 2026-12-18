//! What the Main window can list besides Decision Records: the Selected repository's Specs and
//! its Glossary of Concepts. A dropdown at the left of the search box picks which one; the
//! search box then filters that list. Both are read-only.

use std::{collections::HashMap, rc::Rc};

use gpui::{
    AnyElement, App, FontWeight, IntoElement, SharedString, deferred, div, prelude::*, px,
};

use crate::{features::chat::markdown, features::search, theme};

/// A Spec as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecRow {
    pub spec_id: String,
    pub title: String,
    /// Markdown.
    pub content: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// A Concept of the Glossary as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermRow {
    pub concept: String,
    pub aliases: Vec<String>,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// The Specs and Glossary of one repository's Project, as the last Sync left them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Knowledge {
    pub specs: Vec<SpecRow>,
    pub glossary: Vec<TermRow>,
}

impl From<adrhub_mcp::SpecBrief> for SpecRow {
    fn from(b: adrhub_mcp::SpecBrief) -> Self {
        Self {
            spec_id: b.spec_id,
            title: b.title,
            content: b.content,
            created_by: b.created_by,
            created_at: b.created_at,
            updated_at: b.updated_at,
        }
    }
}

impl From<adrhub_mcp::ConceptBrief> for TermRow {
    fn from(b: adrhub_mcp::ConceptBrief) -> Self {
        Self {
            concept: b.concept,
            aliases: b.aliases,
            created_by: b.created_by,
            updated_by: b.updated_by,
            created_at: b.created_at,
            updated_at: b.updated_at,
        }
    }
}

/// Knowledge of each repository, by remote URL.
pub type KnowledgeByRepository = HashMap<String, Knowledge>;

/// What the list under the search box shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    Adrs,
    Specs,
    Glossary,
    /// The repository's Reconciliation card and Blocked Paths.
    Reconciliation,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Adrs, Kind::Specs, Kind::Glossary, Kind::Reconciliation];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Adrs => "ADRs",
            Kind::Specs => "Specs",
            Kind::Glossary => "Glossary",
            Kind::Reconciliation => "Reconciliation",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Kind::Adrs => "Search ADRs",
            Kind::Specs => "Search specs",
            Kind::Glossary => "Search the glossary",
            Kind::Reconciliation => "Search ADRs",
        }
    }
}

/// The dropdown and the opened row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Browser {
    pub kind: Kind,
    pub menu_open: bool,
    /// Id of the opened Spec, or name of the opened Concept.
    pub expanded: Option<String>,
}

impl Browser {
    pub fn toggle_menu(&mut self) {
        self.menu_open = !self.menu_open;
    }

    /// Switches the list and closes the menu.
    pub fn choose(&mut self, kind: Kind) {
        if self.kind != kind {
            self.kind = kind;
            self.expanded = None;
        }
        self.menu_open = false;
    }

    /// Opens the row, or closes it when it is the open one.
    pub fn toggle(&mut self, id: String) {
        self.expanded = (self.expanded.as_deref() != Some(id.as_str())).then_some(id);
    }
}

/// What a click on the dropdown or a row asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Menu,
    Choose(Kind),
    Toggle(String),
}

pub type EventHandler = Rc<dyn Fn(Event, &mut App)>;

/// The dropdown that picks the list, with its menu while open.
pub fn picker(browser: &Browser, on_event: EventHandler) -> AnyElement {
    let open = browser.menu_open;
    let button = {
        let on_event = on_event.clone();
        div()
            .id("kind-picker")
            .debug_selector(|| "kind-picker".to_owned())
            .h(px(40.0))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .rounded_lg()
            .border_1()
            .border_color(if open { theme::accent() } else { theme::border() })
            .bg(theme::surface())
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(|hover| hover.bg(theme::surface_hover()))
            .on_click(move |_, _, cx| on_event(Event::Menu, cx))
            .child(browser.kind.label())
            .child(
                div()
                    .text_xs()
                    .text_color(theme::muted())
                    .child(if open { "\u{25B4}" } else { "\u{25BE}" }),
            )
    };
    let menu = open.then(|| {
        deferred(
            div()
                .absolute()
                .top(px(44.0))
                .left_0()
                .w_full()
                .p_1()
                .flex()
                .flex_col()
                .rounded_lg()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .shadow_md()
                .occlude()
                .children(Kind::ALL.into_iter().map(|kind| {
                    let on_event = on_event.clone();
                    div()
                        .id(SharedString::from(format!("kind-{kind:?}")))
                        .debug_selector(move || format!("kind-{kind:?}"))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .text_sm()
                        .cursor_pointer()
                        .hover(|hover| hover.bg(theme::surface_hover()))
                        .when(kind == browser.kind, |row| {
                            row.font_weight(FontWeight::BOLD).text_color(theme::accent())
                        })
                        .on_click(move |_, _, cx| on_event(Event::Choose(kind), cx))
                        .child(kind.label())
                        .when(kind == browser.kind, |row| row.child("\u{2713}"))
                })),
        )
        .with_priority(1)
    });
    div()
        .relative()
        .flex_none()
        .w(px(170.0))
        .child(button)
        .children(menu)
        .into_any_element()
}

fn fact(label: &'static str, value: String) -> impl IntoElement {
    let value = if value.trim().is_empty() { "\u{2014}".to_owned() } else { value };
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

fn facts(items: Vec<(&'static str, String)>) -> impl IntoElement {
    div()
        .grid()
        .grid_cols(2)
        .gap_x_6()
        .gap_y_3()
        .children(items.into_iter().map(|(label, value)| fact(label, value)))
}

/// One row: a headline, a muted line, and details that open on click.
fn row(
    id: String,
    title: String,
    subtitle: String,
    meta: String,
    open: bool,
    details: impl IntoElement,
    on_event: EventHandler,
) -> impl IntoElement {
    let toggle_id = id.clone();
    let header = div()
        .id(SharedString::from(format!("knowledge-{id}")))
        .debug_selector({
            let id = id.clone();
            move || format!("knowledge-{id}")
        })
        .flex()
        .items_start()
        .gap_3()
        .px_5()
        .py_4()
        .cursor_pointer()
        .hover(|hover| hover.bg(theme::surface_hover()))
        .on_click(move |_, _, cx| on_event(Event::Toggle(toggle_id.clone()), cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .text_sm()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::danger_text())
                                .child(title),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_base()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(subtitle),
                        ),
                )
                .child(div().text_xs().text_color(theme::muted()).child(meta)),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::accent())
                .child(if open { "Hide details" } else { "View details" }),
        );
    div()
        // Rows keep their height and the list scrolls; shrinking them to fit clips their text.
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded_xl()
        .border_1()
        .border_color(if open { theme::accent() } else { theme::border() })
        .bg(theme::surface())
        .child(header)
        .when(open, |card| {
            card.child(
                div()
                    .px_5()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .border_t_1()
                    .border_color(theme::border())
                    .bg(theme::bg())
                    .child(details),
            )
        })
}

fn empty(text: String) -> AnyElement {
    div()
        .debug_selector(|| "knowledge-empty".to_owned())
        .py_6()
        .flex()
        .justify_center()
        .text_sm()
        .text_color(theme::muted())
        .child(text)
        .into_any_element()
}

fn spec_matches(spec: &SpecRow, query: &str) -> bool {
    search::matches(
        query,
        [
            spec.spec_id.as_str(),
            &spec.title,
            &spec.content,
            &spec.created_by,
            &spec.created_at,
            &spec.updated_at,
        ],
    )
}

fn term_matches(term: &TermRow, query: &str) -> bool {
    let mut fields = vec![
        term.concept.as_str(),
        &term.created_by,
        &term.updated_by,
        &term.created_at,
        &term.updated_at,
    ];
    fields.extend(term.aliases.iter().map(String::as_str));
    search::matches(query, fields)
}

/// The Specs or the Glossary, filtered by `query`, as the list under the search box.
pub fn list(
    kind: Kind,
    knowledge: &Knowledge,
    query: &str,
    expanded: Option<&str>,
    on_event: EventHandler,
) -> AnyElement {
    let rows: Vec<AnyElement> = match kind {
        Kind::Adrs | Kind::Reconciliation => Vec::new(),
        Kind::Specs => knowledge
            .specs
            .iter()
            .filter(|spec| spec_matches(spec, query))
            .map(|spec| {
                let open = expanded == Some(spec.spec_id.as_str());
                let details = div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(facts(vec![
                        ("Spec ID", spec.spec_id.clone()),
                        ("Title", spec.title.clone()),
                        ("Created by", spec.created_by.clone()),
                        ("Created", spec.created_at.clone()),
                        ("Updated", spec.updated_at.clone()),
                    ]))
                    .child(div().text_sm().child(markdown::render(&spec.content)));
                row(
                    spec.spec_id.clone(),
                    spec.spec_id.clone(),
                    spec.title.clone(),
                    format!("Created by {} \u{00B7} {}", spec.created_by, spec.created_at),
                    open,
                    details,
                    on_event.clone(),
                )
                .into_any_element()
            })
            .collect(),
        Kind::Glossary => knowledge
            .glossary
            .iter()
            .filter(|term| term_matches(term, query))
            .map(|term| {
                let open = expanded == Some(term.concept.as_str());
                let aliases = if term.aliases.is_empty() {
                    "No aliases".to_owned()
                } else {
                    format!("Also called {}", term.aliases.join(", "))
                };
                let details = facts(vec![
                    ("Concept", term.concept.clone()),
                    ("Aliases", term.aliases.join(", ")),
                    ("Created by", term.created_by.clone()),
                    ("Created", term.created_at.clone()),
                    ("Updated by", term.updated_by.clone()),
                    ("Updated", term.updated_at.clone()),
                ]);
                row(
                    term.concept.clone(),
                    term.concept.clone(),
                    aliases,
                    format!("Created by {} \u{00B7} {}", term.created_by, term.created_at),
                    open,
                    details,
                    on_event.clone(),
                )
                .into_any_element()
            })
            .collect(),
    };
    let total = match kind {
        Kind::Adrs | Kind::Reconciliation => 0,
        Kind::Specs => knowledge.specs.len(),
        Kind::Glossary => knowledge.glossary.len(),
    };
    let noun = kind.label().to_lowercase();
    let message = if total == 0 {
        Some(format!("No {noun} yet for this repository"))
    } else if rows.is_empty() {
        Some(format!("No {noun} match \u{201c}{}\u{201d}", query.trim()))
    } else {
        None
    };
    div()
        .id("knowledge-list")
        .debug_selector(|| "knowledge-list".to_owned())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap_2()
        .overflow_y_scroll()
        .children(message.map(empty))
        .children(rows)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: &str, title: &str, content: &str) -> SpecRow {
        SpecRow {
            spec_id: id.to_owned(),
            title: title.to_owned(),
            content: content.to_owned(),
            created_by: "sam@foxsense.io".to_owned(),
            created_at: "2026-01-02 10:00 UTC".to_owned(),
            updated_at: "2026-01-03 10:00 UTC".to_owned(),
        }
    }

    fn term(name: &str, aliases: &[&str]) -> TermRow {
        TermRow {
            concept: name.to_owned(),
            aliases: aliases.iter().map(|a| (*a).to_owned()).collect(),
            created_by: "sam@foxsense.io".to_owned(),
            updated_by: "sam@foxsense.io".to_owned(),
            created_at: "2026-01-02 10:00 UTC".to_owned(),
            updated_at: "2026-01-02 10:00 UTC".to_owned(),
        }
    }

    #[test]
    fn a_spec_should_match_on_any_field_including_its_text() {
        let s = spec("billing-001", "Invoices", "Each invoice is numbered in order.");
        assert!(spec_matches(&s, "billing"));
        assert!(spec_matches(&s, "numbered order"));
        assert!(spec_matches(&s, "sam@foxsense"));
        assert!(!spec_matches(&s, "refund"));
    }

    #[test]
    fn a_concept_should_match_on_its_aliases() {
        let t = term("Decision Record", &["ADR", "decision"]);
        assert!(term_matches(&t, "adr"));
        assert!(term_matches(&t, "record"));
        assert!(!term_matches(&t, "spec"));
    }

    #[test]
    fn choosing_a_kind_closes_the_menu_and_the_open_row() {
        let mut browser = Browser::default();
        browser.toggle_menu();
        assert!(browser.menu_open);
        browser.toggle("billing-001".to_owned());
        browser.choose(Kind::Specs);
        assert_eq!((browser.kind, browser.menu_open, browser.expanded.clone()), (Kind::Specs, false, None));
        browser.toggle("billing-001".to_owned());
        browser.choose(Kind::Specs);
        assert_eq!(browser.expanded.as_deref(), Some("billing-001"));
        browser.toggle("billing-001".to_owned());
        assert_eq!(browser.expanded, None);
    }
}
