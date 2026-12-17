//! The Enforcement Hooks (ADR 0011): Claude Code posts its hook input to `/hooks/<event>` and
//! the server answers with Claude Code's hook output. In a Reconciled Project, access to a
//! Blocked Path is denied with a reason naming the ADR Hub tools to use instead.

mod common;

use std::path::{Path, PathBuf};

use common::{TestEnv, call};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";
const ADR: &str = "docs/adr/0001-use-postgres.md";

fn write_file(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A linked repo whose `docs/adr/` is a Blocked Path, with its one ADR file decided.
async fn blocked_repo(env: &mut TestEnv) -> PathBuf {
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    write_file(&repo, ADR, "id: Sam-ADR-001\ntitle: Use Postgres\n");
    write_file(&repo, "src/main.rs", "fn main() {}\n");
    env.link_project(PROJECT).await;
    let db = env.local_db().await;
    db.set_blocked_paths(PROJECT, &["docs/adr/".into()])
        .await
        .unwrap();
    let task = env.connect_as_task("task-1").await;
    call(
        &task,
        "skip_adr_file",
        json!({"repo_path": repo, "file": ADR, "reason": "Covered in ADR Hub"}),
    )
    .await
    .ok();
    repo
}

/// [`blocked_repo`], marked Reconciled.
async fn reconciled_repo(env: &mut TestEnv) -> PathBuf {
    let repo = blocked_repo(env).await;
    env.local_db().await.mark_reconciled(&repo).await.unwrap();
    repo
}

/// Claude Code's `PreToolUse` input for `tool` with `input`, run in `cwd`.
fn pre_tool_use(cwd: &Path, tool: &str, input: Value) -> Value {
    json!({
        "session_id": "s-1",
        "transcript_path": cwd.join("no-transcript.jsonl"),
        "cwd": cwd,
        "hook_event_name": "PreToolUse",
        "tool_name": tool,
        "tool_input": input,
    })
}

/// The deny reason of a `PreToolUse` answer, or `None` if it lets the call through.
fn denial(answer: &Value) -> Option<String> {
    let out = answer.get("hookSpecificOutput")?;
    assert_eq!(out["hookEventName"], "PreToolUse", "{answer}");
    (out["permissionDecision"] == "deny").then(|| {
        out["permissionDecisionReason"]
            .as_str()
            .expect("a deny carries a reason")
            .to_owned()
    })
}

#[tokio::test]
async fn reading_a_blocked_file_is_denied_and_points_to_the_lookup_tools() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;

    let answer = env
        .hook(
            "pre-tool-use",
            pre_tool_use(&repo, "Read", json!({"file_path": repo.join(ADR)})),
        )
        .await;

    let reason = denial(&answer).expect("denied");
    assert!(reason.contains(ADR), "{reason}");
    for tool in ["get_adr", "get_adrs_by_concept", "get_spec", "get_concepts"] {
        assert!(reason.contains(tool), "no {tool}: {reason}");
    }
}

#[tokio::test]
async fn writing_to_a_blocked_path_is_denied_and_points_to_the_create_tools() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let new_adr = "docs/adr/0002-use-redis.md";

    for (tool, input) in [
        ("Write", json!({"file_path": repo.join(new_adr), "content": "# Use Redis"})),
        ("Edit", json!({"file_path": ADR, "old_string": "a", "new_string": "b"})),
        ("MultiEdit", json!({"file_path": repo.join(ADR), "edits": []})),
        ("NotebookEdit", json!({"notebook_path": repo.join("docs/adr/x.ipynb"), "new_source": ""})),
    ] {
        let answer = env.hook("pre-tool-use", pre_tool_use(&repo, tool, input)).await;
        let reason = denial(&answer).unwrap_or_else(|| panic!("{tool} not denied: {answer}"));
        for create in ["create_spec", "create_adr", "create_concept"] {
            assert!(reason.contains(create), "{tool}: no {create}: {reason}");
        }
    }
}

#[tokio::test]
async fn other_files_and_tools_pass() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    for (tool, input) in [
        ("Read", json!({"file_path": repo.join("src/main.rs")})),
        ("Edit", json!({"file_path": "docs/adrs-old/x.md"})),
        ("Read", json!({"file_path": "/etc/hosts"})),
        ("Glob", json!({"pattern": "**/*.rs"})),
    ] {
        let answer = env.hook("pre-tool-use", pre_tool_use(&repo, tool, input.clone())).await;
        assert_eq!(answer, json!({}), "{tool} {input}");
    }
}

#[tokio::test]
async fn nothing_is_blocked_before_the_project_is_reconciled() {
    let mut env = TestEnv::new().await;
    let repo = blocked_repo(&mut env).await;
    let answer = env
        .hook("pre-tool-use", pre_tool_use(&repo, "Read", json!({"file_path": ADR})))
        .await;
    assert_eq!(answer, json!({}));
}

#[tokio::test]
async fn nothing_is_blocked_outside_a_linked_project() {
    let mut env = TestEnv::new().await;
    let unlinked = env.repo(Some("git@github.com:acme/other.git"), Some("sam@example.com"));
    let plain = env.plain_dir();
    for cwd in [unlinked, plain] {
        let answer = env
            .hook("pre-tool-use", pre_tool_use(&cwd, "Read", json!({"file_path": ADR})))
            .await;
        assert_eq!(answer, json!({}), "{}", cwd.display());
    }
}

#[tokio::test]
async fn the_apps_own_tasks_are_never_blocked() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let input = pre_tool_use(&repo, "Read", json!({"file_path": ADR}));
    let answer = env
        .hook_raw("pre-tool-use", input.to_string(), Some("task-9"))
        .await;
    assert_eq!(answer, json!({}));
}

#[tokio::test]
async fn malformed_input_never_blocks() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    for body in [
        "not json".to_owned(),
        json!({"cwd": repo}).to_string(),
        json!({"cwd": repo, "tool_name": "Read", "tool_input": {}}).to_string(),
    ] {
        let answer = env.hook_raw("pre-tool-use", body.clone(), None).await;
        assert_eq!(answer, json!({}), "{body}");
    }
}

#[tokio::test]
async fn a_relative_path_is_read_from_the_sessions_working_folder() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let answer = env
        .hook(
            "pre-tool-use",
            pre_tool_use(&repo.join("docs"), "Read", json!({"file_path": "adr/0001-use-postgres.md"})),
        )
        .await;
    assert!(denial(&answer).is_some(), "{answer}");
}

/// [`reconciled_repo`] whose Blocked Paths also hold a glossary and a Spec Kit folder.
async fn reconciled_with_more_paths(env: &mut TestEnv) -> PathBuf {
    let repo = reconciled_repo(env).await;
    env.local_db()
        .await
        .set_blocked_paths(PROJECT, &["docs/adr/".into(), "CONTEXT.md".into(), "specs".into()])
        .await
        .unwrap();
    repo
}

#[tokio::test]
async fn bash_commands_that_name_a_blocked_path_are_denied() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_with_more_paths(&mut env).await;
    let absolute = format!("cat {}", repo.join(ADR).display());
    for command in [
        "cat docs/adr/0001-use-postgres.md",
        "echo '**Invoice**' >> CONTEXT.md",
        "sed -i '' 's/a/b/' specs/001-invoice-tax/spec.md",
        "ls ./docs/adr",
        "grep -r Postgres docs/adr/",
        absolute.as_str(),
    ] {
        let answer = env
            .hook("pre-tool-use", pre_tool_use(&repo, "Bash", json!({"command": command})))
            .await;
        let reason = denial(&answer).unwrap_or_else(|| panic!("not denied: {command}"));
        assert!(reason.contains("get_adr") && reason.contains("create_adr"), "{reason}");
    }
}

#[tokio::test]
async fn bash_commands_that_only_look_alike_pass() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_with_more_paths(&mut env).await;
    for command in [
        "ls docs/adrs-old",
        "cat src/docs/adr.rs",
        "cargo test -p specs-runner",
        "cat CONTEXT.md.bak",
        "git status",
    ] {
        let answer = env
            .hook("pre-tool-use", pre_tool_use(&repo, "Bash", json!({"command": command})))
            .await;
        assert_eq!(answer, json!({}), "{command}");
    }
}

const ADR_TEXT: &str = "# ADR 3: Use Kafka\n\nStatus: Accepted\n\n## Context\n\nWe need events.\n\n## Decision\n\nUse Kafka.\n\n## Consequences\n\nOps work.\n";

#[tokio::test]
async fn a_write_that_looks_like_a_decision_record_is_denied_and_its_path_learned() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let file = "docs/decisions/0003-use-kafka.md";

    let answer = env
        .hook(
            "pre-tool-use",
            pre_tool_use(&repo, "Write", json!({"file_path": repo.join(file), "content": ADR_TEXT})),
        )
        .await;

    let reason = denial(&answer).expect("denied");
    assert!(reason.contains("create_adr"), "{reason}");
    let learned: Vec<_> = env
        .local_db()
        .await
        .blocked_paths(PROJECT)
        .await
        .unwrap()
        .into_iter()
        .filter(|p| p.source == adrhub_mcp::reconciliation::BlockedPathSource::Learned)
        .map(|p| p.path)
        .collect();
    assert_eq!(learned, vec![file.to_owned()]);
    let read = env
        .hook("pre-tool-use", pre_tool_use(&repo, "Read", json!({"file_path": file})))
        .await;
    assert!(denial(&read).is_some(), "{read}");
}

#[tokio::test]
async fn edits_that_look_like_specs_or_glossaries_are_denied() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    for (tool, input) in [
        ("Write", json!({"file_path": "features/checkout/spec.md",
                          "content": "# Checkout\n\n## User Stories\n\n1. As a buyer..."})),
        ("Edit", json!({"file_path": "GLOSSARY.md", "old_string": "", "new_string": "**Invoice**:\nA bill."})),
        ("MultiEdit", json!({"file_path": "notes/adr-0004.md",
                              "edits": [{"old_string": "x", "new_string": ADR_TEXT}]})),
    ] {
        let answer = env.hook("pre-tool-use", pre_tool_use(&repo, tool, input.clone())).await;
        assert!(denial(&answer).is_some(), "{tool} {input}: {answer}");
    }
}

#[tokio::test]
async fn ordinary_markdown_passes_the_content_check() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    for (file, content) in [
        ("README.md", "# Widgets\n\n## Context\n\nA demo."),
        ("CHANGELOG.md", "## 1.2.0\n\n- Decision: drop Node 18."),
        ("docs/plan.md", "# Plan\n\n## Requirements\n\n- Ship it."),
        ("src/main.rs", ADR_TEXT),
    ] {
        let answer = env
            .hook(
                "pre-tool-use",
                pre_tool_use(&repo, "Write", json!({"file_path": file, "content": content})),
            )
            .await;
        assert_eq!(answer, json!({}), "{file}");
    }
    assert_eq!(env.local_db().await.blocked_paths(PROJECT).await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_empty_task_header_is_not_a_task() {
    // An HTTP hook sends `$ADRHUB_TASK` as the header; outside a Task it is empty.
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let input = pre_tool_use(&repo, "Read", json!({"file_path": ADR}));
    let answer = env.hook_raw("pre-tool-use", input.to_string(), Some("")).await;
    assert!(denial(&answer).is_some(), "{answer}");
}

/// The context a `SessionStart` answer adds, or `None`.
fn session_context(answer: &Value) -> Option<String> {
    let out = answer.get("hookSpecificOutput")?;
    assert_eq!(out["hookEventName"], "SessionStart", "{answer}");
    Some(out["additionalContext"].as_str().expect("context").to_owned())
}

fn session_start(cwd: &Path, source: &str) -> Value {
    json!({"session_id": "s-1", "transcript_path": cwd.join("t.jsonl"), "cwd": cwd,
           "hook_event_name": "SessionStart", "source": source})
}

#[tokio::test]
async fn a_session_in_a_reconciled_project_is_told_to_use_adr_hub() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_with_more_paths(&mut env).await;
    for source in ["startup", "resume", "compact"] {
        let answer = env.hook("session-start", session_start(&repo, source)).await;
        let context = session_context(&answer).unwrap_or_else(|| panic!("{source}: {answer}"));
        for needed in ["ADR Hub", "docs/adr/", "CONTEXT.md", "specs", "get_adr", "get_adrs_by_concept", "create_adr"] {
            assert!(context.contains(needed), "{source}: no {needed}: {context}");
        }
    }
}

#[tokio::test]
async fn a_session_elsewhere_is_told_nothing() {
    let mut env = TestEnv::new().await;
    let repo = blocked_repo(&mut env).await;
    let plain = env.plain_dir();
    for cwd in [repo, plain] {
        let answer = env.hook("session-start", session_start(&cwd, "startup")).await;
        assert_eq!(answer, json!({}), "{}", cwd.display());
    }
}

#[tokio::test]
async fn bash_paths_are_resolved_from_the_working_folder_and_any_cd() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_with_more_paths(&mut env).await;
    let docs = repo.join("docs");
    for (cwd, command, blocked) in [
        (&repo, "cd docs && cat adr/0001-use-postgres.md", true),
        (&repo, "cd docs; cd adr && cat 0001-use-postgres.md", true),
        (&docs, "cat adr/0001-use-postgres.md", true),
        (&docs, "cat ../CONTEXT.md", true),
        (&repo, "cat --file=docs/adr/0001-use-postgres.md", true),
        (&repo, "cd docs && ls adrs-old", false),
        (&docs, "cat ../README.md", false),
    ] {
        let answer = env
            .hook("pre-tool-use", pre_tool_use(cwd, "Bash", json!({"command": command})))
            .await;
        assert_eq!(denial(&answer).is_some(), blocked, "{} in {}: {answer}", command, cwd.display());
    }
}
