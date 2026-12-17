//! How records read to an Agent. Storage stays JSON documents; output is markdown.

use std::fmt::Write;

use crate::store::{AdrDoc, ChainNode, SpecDoc};

/// A Decision Record as markdown in the team's field order: status, ID, title, Affects,
/// Concepts, problem statement, decisions taken, alternate decisions, consequences,
/// Supersedes, Superseded by, Rules, Rule Checks, Project, Spec.
pub fn adr(adr: &AdrDoc, project: &str) -> String {
    let mut out = String::new();
    let affects: Vec<String> = adr.affects.iter().map(|a| format!("`{a}`")).collect();
    // Writing to a String never fails.
    let _ = writeln!(out, "**Status:** {}", adr.status.as_str());
    let _ = writeln!(out, "**ID:** {}", adr.adr_id);
    let _ = writeln!(out, "**Title:** {}", adr.title);
    let _ = writeln!(out, "**Affects:** {}", list_or_none(&affects));
    let _ = writeln!(out, "**Concepts:** {}", list_or_none(&adr.concepts));
    section(&mut out, "Problem statement", &adr.problem_statement);
    section(&mut out, "Decisions taken", &adr.decisions_taken);
    section(&mut out, "Alternate decisions", &adr.alternate_decisions);
    section(&mut out, "Consequences", &adr.consequences);
    let _ = writeln!(out, "\n**Supersedes:** {}", list_or_none(&adr.supersedes));
    let _ = writeln!(
        out,
        "**Superseded by:** {}",
        adr.superseded_by.as_deref().unwrap_or("none")
    );
    let rules: String = adr.rules.iter().map(|r| format!("- {r}\n")).collect();
    section(&mut out, "Rules", rules.trim_end());
    let checks: String = adr
        .rule_checks
        .iter()
        .map(|c| {
            format!(
                "- Rule {} · {} · {}: `{}` · {}\n",
                c.rule,
                c.language,
                c.status.as_str(),
                c.pattern,
                c.message
            )
        })
        .collect();
    section(&mut out, "Rule Checks", checks.trim_end());
    let _ = writeln!(out, "\n**Project:** {project}");
    let _ = writeln!(out, "**Spec:** {}", adr.spec.as_deref().unwrap_or("none"));
    out
}

fn section(out: &mut String, heading: &str, body: &str) {
    let body = if body.trim().is_empty() {
        "_None._"
    } else {
        body.trim()
    };
    let _ = write!(out, "\n## {heading}\n\n{body}\n");
}

fn list_or_none(items: &[String]) -> String {
    if items.is_empty() {
        "none".to_owned()
    } else {
        items.join(", ")
    }
}

/// Decision Records as one `- \`ID\` · status · title` line each.
pub fn adr_lines(adrs: &[AdrDoc]) -> String {
    adrs.iter()
        .map(|a| format!("- `{}` · {} · {}\n", a.adr_id, a.status.as_str(), a.title))
        .collect()
}

/// Search results, one `- \`ID\` · status · title · relevance 0.93` line each (plus `· tagged`
/// for records tagged with `tagged`), the part that matched under it, then any notes.
pub fn search_results(found: &crate::search::Found, tagged: Option<&str>) -> String {
    let tagged = tagged.map(crate::store::concept_key);
    let mut out = String::new();
    for hit in &found.hits {
        let a = &hit.adr;
        let _ = write!(out, "- `{}` · {} · {}", a.adr_id, a.status.as_str(), a.title);
        if let Some(relevance) = hit.relevance {
            let _ = write!(out, " · relevance {relevance:.2}");
        }
        if tagged
            .as_ref()
            .is_some_and(|key| a.concepts.iter().any(|c| crate::store::concept_key(c) == *key))
        {
            out.push_str(" · tagged");
        }
        out.push('\n');
        if let Some((label, excerpt)) = hit.matched.as_ref().filter(|(_, e)| !e.is_empty()) {
            let _ = writeln!(out, "  {label}: {excerpt}");
        }
    }
    for note in &found.notes {
        let _ = write!(out, "\nNote: {note}\n");
    }
    out
}

/// The history of a Supersede Chain from its latest record (`tip`): an indented outline of
/// it and every record it Supersedes, directly or not, oldest first (each record is listed
/// after the records it Supersedes, which are indented one level deeper), with the `asked`
/// record marked; then each of those records in full, in the same order.
pub fn history(tip: &ChainNode, asked: &str, project: &str) -> String {
    let mut out = format!(
        "History of `{asked}` in {project}: the latest record in its Supersede Chain and every \
         record that one replaced, oldest first (indented records were Superseded by the \
         record below them):\n\n"
    );
    write_node(&mut out, tip, 0, asked);
    if tip.adr_id != asked {
        let _ = write!(
            out,
            "\n> `{asked}` was Superseded; the current decision is `{}`, the last record below.\n",
            tip.adr_id
        );
    }
    let mut records = Vec::new();
    oldest_first(tip, &mut records);
    let total = records.len();
    for (i, node) in records.into_iter().enumerate() {
        let _ = write!(out, "\n---\n\n### {} of {total}: `{}`\n\n", i + 1, node.adr_id);
        match &node.adr {
            Some(adr) => out.push_str(&self::adr(adr, project)),
            None => out.push_str("_Missing from the Local DB._\n"),
        }
    }
    out
}

/// `node`'s older records first, then `node`: the order of the outline.
fn oldest_first<'a>(node: &'a ChainNode, out: &mut Vec<&'a ChainNode>) {
    for child in &node.children {
        oldest_first(child, out);
    }
    out.push(node);
}

/// Writes `node`'s older records first, then `node` itself at `level` (0 = latest).
fn write_node(out: &mut String, node: &ChainNode, level: usize, asked: &str) {
    for child in &node.children {
        write_node(out, child, level + 1, asked);
    }
    let indent = "  ".repeat(level);
    let _ = write!(out, "{indent}- `{}` · ", node.adr_id);
    match &node.adr {
        Some(adr) => {
            let _ = write!(out, "{} · {}", adr.status.as_str(), adr.title);
            if !adr.supersedes.is_empty() {
                let older: Vec<String> = adr.supersedes.iter().map(|s| format!("`{s}`")).collect();
                let _ = write!(out, " · supersedes {}", older.join(", "));
            }
        }
        None => out.push_str("missing from the Local DB"),
    }
    if node.adr_id == asked {
        out.push_str(" ← asked");
    }
    out.push('\n');
}

/// A Spec as markdown: its ID, title, Project and author line, then its content as written.
pub fn spec(spec: &SpecDoc, project: &str) -> String {
    format!(
        "**ID:** {}\n**Title:** {}\n**Project:** {project}\n**Created by:** {}\n\n---\n\n{}\n",
        spec.spec_id,
        spec.title,
        spec.created_by,
        spec.content.trim()
    )
}

/// Specs as one `- \`ID\` · title` line each.
pub fn spec_lines(specs: &[SpecDoc]) -> String {
    specs
        .iter()
        .map(|s| format!("- `{}` · {}\n", s.spec_id, s.title))
        .collect()
}
