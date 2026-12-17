//! The clean-up commit after reconciliation (adrhub-mcp ADR 0013): once a Project is
//! Reconciled, the developer may confirm one commit that deletes the files imported into ADR
//! Hub and points `CLAUDE.md` at ADR Hub. Left-out files stay (Manohar-ADR-002). Nothing here
//! runs without the developer: a Task never changes files.

use std::{fs, path::Path, process::Command};

use adrhub_mcp::reconciliation::{LogEntry, Outcome};

/// Marks the note so it is added once.
const NOTE_MARK: &str = "<!-- ADR Hub note -->";

const NOTE: &str = "\
## Decisions, Specs and glossary

This Project keeps its Decision Records, Specs and Concept Glossary in ADR Hub, not in this \
repo. Read and record them only through the ADR Hub MCP tools (get_adr, get_adrs_by_concept, \
get_spec, get_concepts; create_spec, create_adr, create_concept), whatever your workflow or \
skills say about files.
";

/// The repo files a reconciliation change log imported into ADR Hub, sorted and once each.
pub fn imported_files(log: &[LogEntry]) -> Vec<String> {
    let mut files: Vec<String> = log
        .iter()
        .filter(|e| {
            matches!(
                e.outcome,
                Outcome::Imported { .. } | Outcome::SpecImported { .. } | Outcome::GlossaryImported { .. }
            )
        })
        .map(|e| e.file.clone())
        .collect();
    files.sort();
    files.dedup();
    files
}

fn git(repo: &Path, args: &[&str]) -> Result<(), String> {
    let out = Command::new("git").args(args).current_dir(repo).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Deletes `files` (repo-relative) from the checkout at `repo`, adds the ADR Hub note to
/// `CLAUDE.md` (once, after what is there), and commits exactly those paths, leaving anything
/// else the developer has staged alone.
pub fn cleanup_commit(repo: &Path, files: &[String]) -> Result<(), String> {
    let mut paths: Vec<String> = Vec::new();
    for file in files {
        let full = repo.join(file);
        if full.is_file() {
            fs::remove_file(&full).map_err(|e| format!("{file}: {e}"))?;
        }
        paths.push(file.clone());
    }
    let claude = repo.join("CLAUDE.md");
    let existing = fs::read_to_string(&claude).unwrap_or_default();
    if !existing.contains(NOTE_MARK) {
        let mut text = existing.clone();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("{NOTE_MARK}\n{NOTE}"));
        fs::write(&claude, text).map_err(|e| format!("CLAUDE.md: {e}"))?;
        paths.push("CLAUDE.md".into());
    }
    if paths.is_empty() {
        return Ok(());
    }
    let mut add = vec!["add", "-A", "--"];
    add.extend(paths.iter().map(String::as_str));
    git(repo, &add)?;
    let mut commit = vec!["commit", "-q", "-m", "Move decisions, Specs and glossary to ADR Hub", "--"];
    commit.extend(paths.iter().map(String::as_str));
    git(repo, &commit)
}
