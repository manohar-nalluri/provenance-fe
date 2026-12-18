//! Draws the Agent's replies, which are Markdown, as formatted text: `**bold**`,
//! `` `code` ``, `- ` / `* ` / `1. ` list items and `#` headings. The markers themselves are
//! never shown. Anything else stays plain text.

use std::ops::Range;

use gpui::{FontWeight, HighlightStyle, IntoElement, StyledText, div, prelude::*, px};

use crate::theme;

/// One line's text with its markers removed, and where bold and code runs sit in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Inline {
    pub text: String,
    pub bold: Vec<Range<usize>>,
    pub code: Vec<Range<usize>>,
}

/// Strips `**…**` and `` `…` `` from a line, recording the runs they marked. A marker with
/// no closing partner is kept as typed.
pub fn parse_inline(line: &str) -> Inline {
    let mut out = Inline::default();
    let mut rest = line;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            // Code inside bold is uncommon; its backticks are dropped and the run stays bold.
            let inner = after[..end].replace('`', "");
            let start = out.text.len();
            out.text.push_str(&inner);
            out.bold.push(start..out.text.len());
            rest = &after[end + 2..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
            && end > 0
        {
            let start = out.text.len();
            out.text.push_str(&after[..end]);
            out.code.push(start..out.text.len());
            rest = &after[end + 1..];
            continue;
        }
        let ch = rest.chars().next().unwrap_or_default();
        out.text.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// What a source line is.
#[derive(Debug, PartialEq, Eq)]
pub enum Block<'a> {
    Blank,
    Heading(&'a str),
    /// A list item: its marker as shown ("•" or "3.") and its text.
    Item(String, &'a str),
    Text(&'a str),
}

pub fn classify(line: &str) -> Block<'_> {
    let trimmed = line.trim_start();
    if trimmed.trim().is_empty() {
        return Block::Blank;
    }
    if let Some(heading) = trimmed.strip_prefix('#') {
        return Block::Heading(heading.trim_start_matches('#').trim());
    }
    if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
        return Block::Item("•".to_owned(), item);
    }
    if let Some((number, item)) = trimmed.split_once(". ")
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
    {
        return Block::Item(format!("{number}."), item);
    }
    Block::Text(trimmed)
}

fn styled(line: &str, all_bold: bool) -> StyledText {
    let Inline { text, bold, code } = parse_inline(line);
    let strong = HighlightStyle { font_weight: Some(FontWeight::BOLD), ..HighlightStyle::default() };
    let mono = HighlightStyle {
        background_color: Some(theme::track().into()),
        color: Some(theme::danger_text().into()),
        ..HighlightStyle::default()
    };
    // gpui wants highlights in order and not overlapping; a heading is bold throughout.
    let highlights: Vec<(Range<usize>, HighlightStyle)> = if all_bold {
        vec![(0..text.len(), strong)]
    } else {
        let mut runs: Vec<_> = bold
            .into_iter()
            .map(|range| (range, strong))
            .chain(code.into_iter().map(|range| (range, mono)))
            .collect();
        runs.sort_by_key(|(range, _)| range.start);
        runs
    };
    StyledText::new(text).with_highlights(highlights)
}

/// The cells of a Markdown table row (`| a | b |`), or `None` if the line is not one.
pub fn table_cells(line: &str) -> Option<Vec<String>> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|')?.strip_suffix('|')?;
    Some(inner.split('|').map(|cell| cell.trim().to_owned()).collect())
}

/// Whether a table row is the `|---|:--:|` line under the header.
fn is_separator(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let dashes = cell.trim_matches(':');
            !dashes.is_empty() && dashes.chars().all(|c| c == '-')
        })
}

/// A table: the first row is the header; every row gets the same number of columns.
fn table(rows: Vec<Vec<String>>) -> impl IntoElement {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1);
    let last = rows.len().saturating_sub(1);
    div()
        .my_1()
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(theme::border())
        .overflow_hidden()
        .bg(theme::surface())
        .text_xs()
        .children(rows.into_iter().enumerate().map(move |(index, cells)| {
            let header = index == 0;
            div()
                .flex()
                .when(header, |row| row.bg(theme::track()))
                .when(index < last, |row| row.border_b_1().border_color(theme::border()))
                .children((0..columns).map(|column| {
                    let cell = cells.get(column).cloned().unwrap_or_default();
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .py_1p5()
                        .when(column > 0, |c| c.border_l_1().border_color(theme::border()))
                        .child(styled(&cell, header))
                }))
        }))
}

/// The reply as a column of formatted lines.
pub fn render(source: &str) -> impl IntoElement {
    let mut column = div().flex().flex_col().gap_1();
    let mut rows: Vec<Vec<String>> = Vec::new();
    for line in source.lines() {
        if let Some(cells) = table_cells(line) {
            if !is_separator(&cells) {
                rows.push(cells);
            }
            continue;
        }
        if !rows.is_empty() {
            column = column.child(table(std::mem::take(&mut rows)));
        }
        column = match classify(line) {
            Block::Blank => column.child(div().h(px(4.0))),
            Block::Heading(text) => column.child(div().pt_1().child(styled(text, true))),
            Block::Item(marker, text) => column.child(
                div()
                    .flex()
                    .gap_2()
                    .pl_1()
                    .child(div().flex_none().text_color(theme::accent()).child(marker))
                    .child(div().flex_1().min_w_0().child(styled(text, false))),
            ),
            Block::Text(text) => column.child(styled(text, false)),
        };
    }
    if !rows.is_empty() {
        column = column.child(table(rows));
    }
    column
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bold_and_code_markers_are_removed_and_their_runs_recorded() {
        let inline = parse_inline("- **Glob**: find files, e.g. `src/**/*.ts`.");
        assert_eq!(inline.text, "- Glob: find files, e.g. src/**/*.ts.");
        assert_eq!(&inline.text[inline.bold[0].clone()], "Glob");
        assert_eq!(&inline.text[inline.code[0].clone()], "src/**/*.ts");
    }

    #[test]
    fn a_marker_without_a_partner_stays_as_typed() {
        assert_eq!(parse_inline("2 ** 3 and a ` tick").text, "2 ** 3 and a ` tick");
    }

    #[test]
    fn bold_around_code_keeps_the_text_bold_without_backticks() {
        let inline = parse_inline("**Reading the repo** (only inside `tool-search-discovery`)");
        assert_eq!(inline.text, "Reading the repo (only inside tool-search-discovery)");
        assert_eq!(inline.bold.len(), 1);
        assert_eq!(inline.code.len(), 1);
    }

    #[test]
    fn table_rows_split_into_trimmed_cells_and_the_dash_row_is_a_separator() {
        let header = table_cells("| | `Major_ADR_003` | `Major_ADR_021` |").unwrap();
        assert_eq!(header, ["", "`Major_ADR_003`", "`Major_ADR_021`"]);
        assert!(is_separator(&table_cells("|---|:---:|---|").unwrap()));
        assert!(!is_separator(&header));
        assert_eq!(table_cells("not | a table"), None);
    }

    #[test]
    fn lines_are_classified_as_items_headings_text_or_blank() {
        assert_eq!(classify("- **Grep**: search"), Block::Item("•".into(), "**Grep**: search"));
        assert_eq!(classify("* item"), Block::Item("•".into(), "item"));
        assert_eq!(classify("3. third"), Block::Item("3.".into(), "third"));
        assert_eq!(classify("## Tools"), Block::Heading("Tools"));
        assert_eq!(classify("   "), Block::Blank);
        assert_eq!(classify("e.g. this"), Block::Text("e.g. this"));
    }
}
