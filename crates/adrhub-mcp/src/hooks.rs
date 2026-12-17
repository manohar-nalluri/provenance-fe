//! The Enforcement Hooks (ADR 0011): Claude Code posts its hook input to `/hooks/<event>`, and
//! the answer is Claude Code's hook output. They act only in a Reconciled Project (ADR 0013)
//! and never for the app's own Tasks. Anything unexpected (bad input, no repo, the Local DB
//! down) answers `{}`, which lets the call through: a hook must never block by accident.

use std::{path::Path, sync::Arc};

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, header},
    response::IntoResponse,
};
use serde_json::{Value, json};

use crate::{
    project, render,
    reconciliation::{BlockedPath, BlockedPathSource, TASK_HEADER},
    server::Shared,
    store,
};

/// Routes for the hook endpoints.
pub(crate) fn router(shared: Arc<Shared>) -> axum::Router {
    axum::Router::new()
        .route("/hooks/pre-tool-use", axum::routing::post(pre_tool_use))
        .route("/hooks/session-start", axum::routing::post(session_start))
        .with_state(shared)
}

fn answer(value: Value) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "application/json")], value.to_string())
}

/// What the hook is looking at: the Reconciled Project whose checkout holds `cwd`.
struct Enforced {
    root: std::path::PathBuf,
    /// The session's working folder; relative paths are read from it, as Claude Code does.
    cwd: std::path::PathBuf,
    identifier: String,
    project_id: mongodb::bson::oid::ObjectId,
    blocked: Vec<BlockedPath>,
}

/// The Project the hook input's `cwd` belongs to, if the hooks apply there.
async fn enforced(shared: &Shared, headers: &HeaderMap, input: &Value) -> Option<Enforced> {
    // An HTTP hook sends the header even outside a Task, empty.
    let in_task = headers
        .get(TASK_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().is_empty());
    if in_task {
        return None;
    }
    let cwd = input.get("cwd")?.as_str()?;
    let repo = project::read_repo(Path::new(cwd), shared.git_global_config.as_deref())
        .await
        .ok()?;
    let project = store::find_project(&shared.db, &repo.identifier)
        .await
        .ok()??;
    project.reconciled_at?;
    Some(Enforced {
        root: repo.root,
        cwd: Path::new(cwd).to_owned(),
        identifier: repo.identifier,
        project_id: project.id,
        blocked: project.blocked_paths,
    })
}

/// The repo-relative form of `path` if a Blocked Path covers it (as Affects do).
fn blocked_target(e: &Enforced, path: &str) -> Option<String> {
    let full = e.cwd.join(path);
    let rel = project::repo_relative(&e.root, full.to_str()?).ok()?;
    e.blocked.iter().any(|b| covers(&b.path, &rel)).then_some(rel)
}

/// Whether the Blocked Path `blocked` covers the repo-relative `rel`.
fn covers(blocked: &str, rel: &str) -> bool {
    let blocked = blocked.trim_end_matches('/');
    rel == blocked
        || rel
            .strip_prefix(blocked)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn deny(reason: String) -> Value {
    json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    })
}

fn read_reason(path: &str) -> String {
    format!(
        "`{path}` is a Blocked Path of this Project: its Decision Records, Specs and glossary \
         live in ADR Hub, and the repo's copies must not be read. Use the ADR Hub MCP tools \
         instead: get_adr (by ADR ID), get_adrs_by_concept, get_adrs_for_files or list_adrs for \
         Decision Records; get_spec or list_specs for Specs; get_concepts for the Concept \
         Glossary."
    )
}

const RECORD_WITH: &str = "Record it with the ADR Hub MCP tools instead: create_spec for a \
    Spec, then create_adr for each decision (Supersede to revise one); create_concept or \
    add_aliases for glossary terms.";

fn write_reason(path: &str) -> String {
    format!(
        "`{path}` is a Blocked Path of this Project: its Decision Records, Specs and glossary \
         live in ADR Hub, and nothing may be written there. {RECORD_WITH}"
    )
}

/// The text a Write, Edit or MultiEdit puts in the file.
fn written_text(tool: &str, args: &Value) -> String {
    let field = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    match tool {
        "Write" => field(args, "content"),
        "Edit" => field(args, "new_string"),
        _ => args
            .get("edits")
            .and_then(Value::as_array)
            .map(|edits| {
                edits
                    .iter()
                    .map(|e| field(e, "new_string"))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default(),
    }
}

/// What a markdown file written with `text` looks like, if it is one ADR Hub keeps: "a
/// Decision Record", "a Spec" or "a glossary" (ADR 0012's content check).
fn looks_like(file: &str, text: &str) -> Option<&'static str> {
    let path = Path::new(file);
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("md") || x.eq_ignore_ascii_case("mdx"))
    {
        return None;
    }
    let stem = path.file_stem()?.to_str()?.to_lowercase();
    if ["glossary", "context", "glossary-map", "context-map"].contains(&stem.as_str()) {
        return Some("a glossary");
    }
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let heading = |names: &[&str]| {
        lines.iter().any(|l| {
            l.strip_prefix("## ")
                .is_some_and(|h| names.iter().any(|n| h.trim().eq_ignore_ascii_case(n)))
        })
    };
    let statuses = ["proposed", "accepted", "rejected", "superseded", "deprecated"];
    let status_line = lines.iter().any(|l| {
        let l = l.to_lowercase();
        ["status:", "**status:**"]
            .iter()
            .any(|p| l.starts_with(p))
            && statuses.iter().any(|s| l.contains(s))
    });
    let adr_title = lines
        .iter()
        .find(|l| l.starts_with("# "))
        .is_some_and(|l| l.split(|c: char| !c.is_alphanumeric()).any(|w| w == "ADR"));
    let adr_markers = [
        heading(&["Context", "Context and Problem Statement"]),
        heading(&["Decision", "Decision Outcome"]),
        heading(&["Consequences"]),
        heading(&["Considered Options"]),
        status_line,
        adr_title,
    ];
    if adr_markers.iter().filter(|m| **m).count() >= 2 {
        return Some("a Decision Record");
    }
    let spec_named = stem.contains("spec") || stem == "prd" || stem == "requirements";
    if spec_named && heading(&["User Stories", "Requirements", "Acceptance Criteria"]) {
        return Some("a Spec");
    }
    None
}

async fn session_start(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let context = async {
        let input: Value = serde_json::from_slice(&body).ok()?;
        let e = enforced(&shared, &headers, &input).await?;
        Some(session_context(&e))
    }
    .await;
    answer(match context {
        Some(context) => json!({
            "hookSpecificOutput": {
                "hookEventName": "SessionStart",
                "additionalContext": context,
            }
        }),
        None => json!({}),
    })
}

/// What a session in a Reconciled Project is told at its start (and after compaction).
fn session_context(e: &Enforced) -> String {
    let paths: Vec<String> = e.blocked.iter().map(|b| format!("`{}`", b.path)).collect();
    format!(
        "This Project ({}) keeps its Decision Records, Specs and Concept Glossary in ADR Hub, \
         through the ADR Hub MCP tools, whatever your workflow or skills say about files.\n\
         - Before changing code, find the decisions that govern it: get_adr for an ADR ID \
         cited in a code comment, get_adrs_by_concept for the Concept you are working on, \
         get_adrs_for_files for the files. Before you edit a file, ADR Hub hands over any \
         governing record not yet in this session.\n\
         - Record new work with create_spec, then create_adr (Supersede to revise); glossary \
         terms with create_concept or add_aliases.\n\
         - Blocked Paths (never read or written, from the shell either): {}.",
        e.identifier,
        if paths.is_empty() { "none yet".to_owned() } else { paths.join(", ") }
    )
}

async fn pre_tool_use(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    answer(decide(&shared, &headers, &body).await.unwrap_or_else(|| json!({})))
}

/// The `PreToolUse` answer, or `None` to let the call through.
async fn decide(shared: &Shared, headers: &HeaderMap, body: &[u8]) -> Option<Value> {
    let input: Value = serde_json::from_slice(body).ok()?;
    let e = enforced(shared, headers, &input).await?;
    let tool = input.get("tool_name")?.as_str()?;
    let args = input.get("tool_input")?;
    let path = |key: &str| args.get(key).and_then(Value::as_str);
    match tool {
        "Read" => blocked_target(&e, path("file_path")?).map(|p| deny(read_reason(&p))),
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => {
            let key = if tool == "NotebookEdit" { "notebook_path" } else { "file_path" };
            let file = path(key)?;
            if let Some(p) = blocked_target(&e, file) {
                return Some(deny(write_reason(&p)));
            }
            let rel = project::repo_relative(&e.root, e.cwd.join(file).to_str()?).ok()?;
            if tool != "NotebookEdit"
                && let Some(kind) = looks_like(file, &written_text(tool, args))
            {
                return Some(learn(shared, &e, rel, kind).await);
            }
            missing_records(shared, &e, &rel, &input).await
        }
        "Bash" => blocked_in_command(&e, path("command")?).map(|p| deny(bash_reason(&p))),
        _ => None,
    }
}

/// Denies a write the content check caught, after adding its path as a learned Blocked Path.
async fn learn(shared: &Shared, e: &Enforced, rel: String, kind: &str) -> Value {
    let reason = format!("Looked like {kind} when written");
    // Learned so later reads are blocked too; if that fails, still deny this write.
    let _ = store::add_blocked_paths(
        &shared.db,
        &e.identifier,
        &[(rel.clone(), reason)],
        BlockedPathSource::Learned,
    )
    .await;
    deny(format!(
        "This looks like {kind}, and this Project keeps those in ADR Hub, never in the repo. \
         `{rel}` is now a Blocked Path. {RECORD_WITH}"
    ))
}

/// Lookup by Files (ADR 0014): denies the edit of `rel` once, handing over the Default
/// Results that govern it and are not in the session's transcript since its last compaction.
/// Claude Code shows a `PreToolUse` hook's added context only after the call has run, so
/// denying is the way to put the decisions in front of the Agent before it changes the file.
async fn missing_records(shared: &Shared, e: &Enforced, rel: &str, input: &Value) -> Option<Value> {
    let statuses = store::result_statuses(false, false);
    let adrs = store::adrs_for_files(&shared.db, e.project_id, &[rel.to_owned()], &statuses)
        .await
        .ok()?;
    if adrs.is_empty() {
        return None;
    }
    let seen = input
        .get("transcript_path")
        .and_then(Value::as_str)
        .map(since_last_compaction)
        .unwrap_or_default();
    let missing: Vec<String> = adrs
        .iter()
        .filter(|a| !seen.contains(&a.adr_id))
        .map(|a| render::adr(a, &e.identifier))
        .collect();
    if missing.is_empty() {
        return None;
    }
    Some(deny(format!(
        "Before changing `{rel}`, read the Decision Records that govern it; they are not in this \
         session yet. Follow them (or Supersede one with create_adr if the change must differ), \
         cite the ADR ID in a code comment, then make the change again.\n\n{}",
        missing.join("\n---\n\n")
    )))
}

/// The transcript at `path` after its last compaction boundary, as raw text; empty if it
/// cannot be read, so every record counts as missing.
fn since_last_compaction(path: &str) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .rposition(|l| {
            serde_json::from_str::<Value>(l).is_ok_and(|v| {
                v.get("type").and_then(Value::as_str) == Some("system")
                    && v.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
            })
        })
        .map_or(0, |i| i + 1);
    lines[start..].join("\n")
}

/// The first Blocked Path `command` names: as written (repo-relative, optionally after `./`,
/// or absolute under the repo root), or as a word that resolves to one from the session's
/// working folder after any `cd` in the command. Best effort: a path built at run time
/// (variables, globs, scripts) is not seen.
fn blocked_in_command(e: &Enforced, command: &str) -> Option<String> {
    named_in_command(e, command).or_else(|| resolved_in_command(e, command))
}

/// Follows `cd` through the command's parts and checks every word as a path from there.
fn resolved_in_command(e: &Enforced, command: &str) -> Option<String> {
    let mut cwd = e.cwd.clone();
    let parts = command.replace("&&", ";").replace("||", ";");
    for part in parts.split([';', '|', '\n']) {
        let words: Vec<&str> = part
            .split_whitespace()
            .map(|w| w.trim_matches(|c| "'\"`()".contains(c)))
            .filter(|w| !w.is_empty())
            .collect();
        if words.first() == Some(&"cd") {
            if let Some(dir) = words.get(1) {
                cwd = cwd.join(dir);
            }
            continue;
        }
        for word in words {
            // `--file=path`, `>path`, `<path`: the path is what follows.
            let word = word.rsplit('=').next().unwrap_or(word);
            let word = word.trim_start_matches(['>', '<', '&']);
            if word.is_empty() || word.starts_with('-') {
                continue;
            }
            let Some(full) = cwd.join(word).to_str().map(str::to_owned) else {
                continue;
            };
            if let Ok(rel) = project::repo_relative(&e.root, &full)
                && e.blocked.iter().any(|b| covers(&b.path, &rel))
            {
                return Some(rel);
            }
        }
    }
    None
}

/// The first Blocked Path `command` names as written.
fn named_in_command(e: &Enforced, command: &str) -> Option<String> {
    let root = e.root.to_string_lossy();
    let root = root.trim_end_matches('/');
    // Characters that may sit right before or after a path in a shell command.
    let edge = |c: char| c.is_whitespace() || "'\"`=<>()|&;:,".contains(c);
    e.blocked.iter().find_map(|b| {
        let path = b.path.trim_end_matches('/');
        command.match_indices(path).find_map(|(at, _)| {
            let before = &command[..at];
            let after = &command[at + path.len()..];
            let starts_clean = before.is_empty()
                || before.ends_with(edge)
                || before.strip_suffix("./").is_some_and(|b| b.is_empty() || b.ends_with(edge))
                || before.strip_suffix('/').is_some_and(|b| b.ends_with(root));
            let ends_clean = after.is_empty() || after.starts_with('/') || after.starts_with(edge);
            (starts_clean && ends_clean).then(|| path.to_owned())
        })
    })
}

fn bash_reason(path: &str) -> String {
    format!(
        "This command names `{path}`, a Blocked Path of this Project: its Decision Records, \
         Specs and glossary live in ADR Hub, and the repo's copies must not be read or \
         written, from the shell either. Use the ADR Hub MCP tools instead: get_adr, \
         get_adrs_by_concept, list_adrs, get_spec and get_concepts to read; create_spec, \
         create_adr, create_concept and add_aliases to record."
    )
}
