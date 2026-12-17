//! How records read to an Agent. Storage stays JSON documents; output is markdown.

use std::fmt::Write;

use crate::store::AdrDoc;

/// A Decision Record as markdown in the team's field order: status, ID, title, Affects,
/// Concepts, problem statement, decisions taken, alternate decisions, consequences,
/// Supersedes, Superseded by, Rules, Project, Spec.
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
