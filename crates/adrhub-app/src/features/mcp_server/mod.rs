//! The MCP server inspector: a read-only look at what Provenance exposes to coding Agents,
//! drawn in place of the ADR list. The ADR Hub MCP server's address, state and instructions,
//! its tools and prompts as the server itself lists them, and the review skill Guardrails add.
//! Each can be opened to see everything an Agent gets. Nothing here can be changed.

use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, FontWeight, IntoElement, SharedString, Window, div, prelude::*,
    px,
};

use crate::{
    assets::brand_mark,
    features::{chat::markdown, guardrails},
    theme,
};

pub const TITLE: &str = "ADR Hub MCP server";
pub const OPEN_LABEL: &str = "MCP server";
pub const OPEN_HINT: &str = "Tools, prompts and skills";
pub const BACK_LABEL: &str = "Back to ADRs";
pub const TRANSPORT: &str = "Streamable HTTP";
const MIDDLE_PANE_MIN_WIDTH: f32 = crate::features::home::MIDDLE_PANE_MIN_WIDTH;

/// One tool, prompt or skill as listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub description: String,
    /// Extra muted line, such as where a skill is installed.
    pub note: Option<String>,
    /// Markdown shown when the item is opened.
    pub detail: String,
}

/// Everything the inspector shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpInfo {
    /// `http://127.0.0.1:<port>/mcp`; `None` when the app does not know the server.
    pub url: Option<String>,
    pub running: bool,
    /// What every Agent is told when it connects.
    pub instructions: String,
    pub tools: Vec<Item>,
    pub prompts: Vec<Item>,
    pub skills: Vec<Item>,
}

/// Which part of the server the inspector shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Server,
    Tools,
    Prompts,
    Skills,
}

/// What the User is looking at.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Inspector {
    pub tab: Tab,
    /// Name of the opened item, if any.
    pub expanded: Option<String>,
}

impl Inspector {
    pub fn show(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            self.expanded = None;
        }
    }

    /// Opens the item, or closes it when it is the open one.
    pub fn toggle(&mut self, name: String) {
        self.expanded = (self.expanded.as_deref() != Some(name.as_str())).then_some(name);
    }
}

/// What a click in the inspector asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Show(Tab),
    Toggle(String),
    Close,
}

pub type EventHandler = Rc<dyn Fn(Event, &mut App)>;

/// Builds the inspector's content from the server's own catalog.
///
/// Args:
///     addr: Where the server listens, if the app started or found one.
///     running: Whether it is serving right now.
pub fn info(addr: Option<std::net::SocketAddr>, running: bool) -> McpInfo {
    let entries = |list: Vec<adrhub_mcp::CatalogEntry>| {
        list.into_iter()
            .map(|e| Item { name: e.name, description: e.description, note: None, detail: e.detail })
            .collect()
    };
    let (name, description, folder) = guardrails::local_skill();
    McpInfo {
        url: addr.map(|addr| format!("http://{addr}/mcp")),
        running,
        instructions: adrhub_mcp::server_instructions().to_owned(),
        tools: entries(adrhub_mcp::tool_catalog()),
        prompts: entries(adrhub_mcp::prompt_catalog()),
        skills: vec![Item {
            name: name.to_owned(),
            description: description.to_owned(),
            note: Some(format!("Added to a repository by Add Guardrails, at {folder}")),
            detail: guardrails::local_skill_text(),
        }],
    }
}

/// The card at the bottom of the left panel that opens the inspector.
pub fn open_row(
    active: bool,
    on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id("mcp-server-open")
        .debug_selector(|| "mcp-server-open".to_owned())
        .flex_none()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2p5()
        .rounded_xl()
        .border_1()
        .border_color(if active { theme::accent() } else { theme::border() })
        .bg(theme::surface())
        .cursor_pointer()
        .hover(|hover| hover.bg(theme::surface_hover()))
        .child(
            div()
                .size(px(28.0))
                .flex_none()
                .rounded_lg()
                .bg(theme::track())
                .flex()
                .justify_center()
                .items_center()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::accent())
                .child("MCP"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(OPEN_LABEL))
                .child(div().text_xs().text_color(theme::muted()).truncate().child(OPEN_HINT)),
        )
        .on_click(on_open)
}

/// The tab labels with their counts, in order.
pub fn tab_labels(info: &McpInfo) -> Vec<(Tab, String)> {
    vec![
        (Tab::Server, "Server".to_owned()),
        (Tab::Tools, format!("Tools {}", info.tools.len())),
        (Tab::Prompts, format!("Prompts {}", info.prompts.len())),
        (Tab::Skills, format!("Skills {}", info.skills.len())),
    ]
}

fn tab_pill(tab: Tab, label: String, active: bool, on_event: EventHandler) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("mcp-tab-{tab:?}")))
        .debug_selector(move || format!("mcp-tab-{tab:?}"))
        .cursor_pointer()
        .on_click(move |_, _, cx| on_event(Event::Show(tab), cx))
        .flex_1()
        .flex()
        .justify_center()
        .px_4()
        .py_1p5()
        .rounded_lg()
        .text_sm()
        .whitespace_nowrap()
        .when(active, |pill| {
            pill.bg(theme::surface())
                .text_color(theme::text())
                .font_weight(FontWeight::BOLD)
                .shadow_sm()
        })
        .when(!active, |pill| {
            pill.text_color(theme::muted()).hover(|hover| hover.text_color(theme::text()))
        })
        .child(label)
}

/// Markdown the chat renderer can draw: code fences become plain lines.
fn readable(text: &str) -> String {
    text.lines().filter(|line| !line.trim_start().starts_with("```")).collect::<Vec<_>>().join("\n")
}

fn fact(label: &'static str, value: String) -> impl IntoElement {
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

fn card() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .rounded_xl()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
}

fn server_tab(info: &McpInfo) -> impl IntoElement {
    let facts = card().px_5().py_4().child(
        div()
            .grid()
            .grid_cols(2)
            .gap_x_6()
            .gap_y_4()
            .child(fact("Address", info.url.clone().unwrap_or_else(|| "Not started".to_owned())))
            .child(fact("Status", if info.running { "Running" } else { "Stopped" }.to_owned()))
            .child(fact("Transport", TRANSPORT.to_owned()))
            .child(fact("Server name", "ADR Hub".to_owned()))
            .child(fact("Tools", info.tools.len().to_string()))
            .child(fact("Prompts", info.prompts.len().to_string()))
            .child(fact("Skills", info.skills.len().to_string())),
    );
    let instructions = card()
        .gap_2()
        .px_5()
        .py_4()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme::muted())
                .child("INSTRUCTIONS EVERY AGENT RECEIVES"),
        )
        .child(div().text_sm().child(markdown::render(&readable(&info.instructions))));
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div().text_sm().text_color(theme::muted()).child(
                "Coding Agents such as Claude Code connect to this server to read and record \
                 your team's decisions. Open Tools, Prompts or Skills to see what it offers.",
            ),
        )
        .child(facts)
        .child(instructions)
}

fn item_row(item: Item, open: bool, on_event: EventHandler) -> impl IntoElement {
    let name = item.name.clone();
    let header = div()
        .id(SharedString::from(format!("mcp-item-{name}")))
        .debug_selector({
            let name = name.clone();
            move || format!("mcp-item-{name}")
        })
        .flex()
        .items_start()
        .gap_3()
        .px_5()
        .py_4()
        .cursor_pointer()
        .hover(|hover| hover.bg(theme::surface_hover()))
        .on_click(move |_, _, cx| on_event(Event::Toggle(name.clone()), cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::danger_text())
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .text_sm()
                        .line_height(px(20.0))
                        .text_color(theme::text())
                        .child(item.description.clone()),
                )
                .children(
                    item.note.clone().map(|note| div().text_xs().text_color(theme::muted()).child(note)),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::accent())
                .child(if open { "Hide details" } else { "View details" }),
        );
    card()
        .overflow_hidden()
        .when(open, |c| c.border_color(theme::accent()))
        .child(header)
        .when(open, |c| {
            c.child(
                div()
                    .debug_selector(|| "mcp-item-detail".to_owned())
                    .px_5()
                    .py_4()
                    .border_t_1()
                    .border_color(theme::border())
                    .bg(theme::bg())
                    .text_sm()
                    .child(markdown::render(&readable(&item.detail))),
            )
        })
}

/// The inspector, drawn in place of the ADR list.
pub fn inspector(info: McpInfo, state: &Inspector, on_event: EventHandler) -> AnyElement {
    let (status, status_text, status_fill) = if info.running {
        ("Running", theme::success_text(), theme::success_bg())
    } else {
        ("Stopped", theme::danger_text(), theme::danger_bg())
    };
    let url: SharedString = info.url.clone().unwrap_or_else(|| "Not started".to_owned()).into();
    let close = on_event.clone();
    let header = div()
        .flex()
        .items_center()
        .gap_3()
        .child(brand_mark(36.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_xl().font_weight(FontWeight::BOLD).child(TITLE))
                        .child(
                            div()
                                .debug_selector(|| "mcp-server-status".to_owned())
                                .px_2()
                                .py_0p5()
                                .rounded_full()
                                .bg(status_fill)
                                .text_color(status_text)
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .child(status),
                        ),
                )
                .child(div().text_sm().text_color(theme::muted()).truncate().child(url)),
        )
        .child(
            div()
                .id("mcp-server-back")
                .debug_selector(|| "mcp-server-back".to_owned())
                .flex_none()
                .px_4()
                .py_1p5()
                .rounded_lg()
                .border_1()
                .border_color(theme::border())
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|hover| hover.bg(theme::surface_hover()))
                .child(BACK_LABEL)
                .on_click(move |_, _, cx| close(Event::Close, cx)),
        );
    let tabs = div()
        .flex()
        .flex_wrap()
        .gap_1()
        .p_1()
        .rounded_xl()
        .bg(theme::track())
        .children(tab_labels(&info).into_iter().map(|(tab, label)| {
            tab_pill(tab, label, tab == state.tab, on_event.clone())
        }));
    let items = |items: Vec<Item>| {
        div().flex().flex_col().gap_3().children(items.into_iter().map(|item| {
            let open = state.expanded.as_deref() == Some(item.name.as_str());
            item_row(item, open, on_event.clone())
        }))
    };
    let content: AnyElement = match state.tab {
        Tab::Server => server_tab(&info).into_any_element(),
        Tab::Tools => items(info.tools).into_any_element(),
        Tab::Prompts => items(info.prompts).into_any_element(),
        Tab::Skills => items(info.skills).into_any_element(),
    };
    div()
        .debug_selector(|| "mcp-inspector".to_owned())
        .flex_1()
        .min_w(px(MIDDLE_PANE_MIN_WIDTH))
        .h_full()
        .flex()
        .flex_col()
        .gap_5()
        .px_8()
        .pt_7()
        .pb_6()
        .bg(theme::surface())
        .border_l_1()
        .border_color(theme::border())
        .text_color(theme::text())
        .child(header)
        .child(tabs)
        .child(
            div()
                .id("mcp-inspector-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(content),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_should_list_the_served_tools_prompts_and_the_review_skill() {
        let addr = "127.0.0.1:7419".parse().ok();
        let info = info(addr, true);
        assert_eq!(info.url.as_deref(), Some("http://127.0.0.1:7419/mcp"));
        assert!(info.tools.iter().any(|t| t.name == "get_adr"));
        assert_eq!(info.prompts.len(), 4);
        assert_eq!(info.skills[0].name, "decision-review");
        assert!(!info.skills[0].description.is_empty());
        assert!(!info.instructions.is_empty());
    }

    #[test]
    fn every_item_should_have_details_to_open() {
        let info = info(None, false);
        let get_adr = info.tools.iter().find(|t| t.name == "get_adr").expect("get_adr");
        assert!(get_adr.detail.contains("| Parameter |"), "{}", get_adr.detail);
        assert!(info.prompts.iter().all(|p| p.detail.len() > p.description.len()));
        assert!(info.skills[0].detail.contains("Decision Review"));
    }

    #[test]
    fn without_a_server_there_is_no_url() {
        assert_eq!(info(None, false).url, None);
    }

    #[test]
    fn opening_an_item_twice_closes_it_and_a_new_tab_closes_it_too() {
        let mut state = Inspector::default();
        assert_eq!(state.tab, Tab::Server);
        state.show(Tab::Tools);
        state.toggle("get_adr".to_owned());
        assert_eq!(state.expanded.as_deref(), Some("get_adr"));
        state.toggle("get_adr".to_owned());
        assert_eq!(state.expanded, None);
        state.toggle("get_adr".to_owned());
        state.show(Tab::Prompts);
        assert_eq!(state.expanded, None);
    }
}
