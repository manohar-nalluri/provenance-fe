//! Lookup by Files as a hook (ADR 0014): before an edit, the Decision Records governing the
//! file that are not yet in the session's transcript (since its last compaction) are handed
//! to the Agent by denying the edit once.

mod common;

use std::path::{Path, PathBuf};

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

type Conn = RunningService<RoleClient, Agent>;

/// A linked, Reconciled repo with no Blocked Paths.
async fn reconciled_repo(env: &mut TestEnv) -> PathBuf {
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    std::fs::create_dir_all(repo.join("src/billing")).unwrap();
    std::fs::write(repo.join("src/billing/tax.rs"), "").unwrap();
    env.link_project(PROJECT).await;
    env.local_db().await.mark_reconciled(&repo).await.unwrap();
    env.create_concepts(&repo, &["Tax Rounding"]).await;
    repo
}

/// Creates a record governing `affects` that decides `decision`; returns its ADR ID.
async fn create(agent: &Conn, repo: &Path, name: &str, affects: &[&str], decision: &str) -> String {
    let text = call(
        agent,
        "create_adr",
        with_spec(
            agent,
            json!({
                "repo_path": repo,
                "functional_name": name,
                "title": format!("Title of {name}"),
                "problem_statement": "Invoice totals disagree with the tax authority.",
                "decisions_taken": decision,
                "affects": affects,
                "concepts": ["Tax Rounding"],
            }),
        )
        .await,
    )
    .await
    .ok();
    text.lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .unwrap_or_else(|| panic!("no ID line in: {text}"))
        .trim()
        .to_owned()
}

/// Writes a transcript of `lines` (JSON values, one per line) into `dir`; returns its path.
fn transcript(dir: &Path, lines: &[Value]) -> PathBuf {
    let path = dir.join("transcript.jsonl");
    let text: Vec<String> = lines.iter().map(Value::to_string).collect();
    std::fs::write(&path, text.join("\n")).unwrap();
    path
}

fn said(text: &str) -> Value {
    json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})
}

fn compaction() -> Value {
    json!({"type": "system", "subtype": "compact_boundary", "content": "Conversation compacted"})
}

/// The `PreToolUse` answer to editing `file` in `repo`, with the session's transcript.
async fn edit(env: &TestEnv, repo: &Path, file: &str, transcript: &Path) -> Value {
    env.hook(
        "pre-tool-use",
        json!({
            "session_id": "s-1",
            "transcript_path": transcript,
            "cwd": repo,
            "hook_event_name": "PreToolUse",
            "tool_name": "Edit",
            "tool_input": {"file_path": repo.join(file), "old_string": "a", "new_string": "b"},
        }),
    )
    .await
}

fn denial(answer: &Value) -> Option<String> {
    let out = answer.get("hookSpecificOutput")?;
    (out["permissionDecision"] == "deny").then(|| out["permissionDecisionReason"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn an_edit_without_its_governing_records_in_context_is_denied_with_them() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let agent = env.connect().await;
    let id = create(&agent, &repo, "line-rounding", &["src/billing"], "Round tax per line.").await;
    let empty = transcript(&env.plain_dir(), &[]);

    let answer = edit(&env, &repo, "src/billing/tax.rs", &empty).await;

    let reason = denial(&answer).expect("denied once");
    assert!(reason.contains(&id), "{reason}");
    assert!(reason.contains("Round tax per line."), "{reason}");
}

#[tokio::test]
async fn an_edit_whose_records_are_already_in_context_passes() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let agent = env.connect().await;
    let id = create(&agent, &repo, "line-rounding", &["src/billing"], "Round tax per line.").await;
    let seen = transcript(&env.plain_dir(), &[said(&format!("Following {id}."))]);

    assert_eq!(edit(&env, &repo, "src/billing/tax.rs", &seen).await, json!({}));
}

#[tokio::test]
async fn records_seen_only_before_a_compaction_count_as_missing() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let agent = env.connect().await;
    let id = create(&agent, &repo, "line-rounding", &["src/billing"], "Round tax per line.").await;
    let compacted = transcript(
        &env.plain_dir(),
        &[said(&format!("Following {id}.")), compaction(), said("Carrying on.")],
    );

    let reason = denial(&edit(&env, &repo, "src/billing/tax.rs", &compacted).await).expect("denied");
    assert!(reason.contains(&id), "{reason}");
}

#[tokio::test]
async fn only_the_missing_records_are_handed_over() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let agent = env.connect().await;
    let seen = create(&agent, &repo, "line-rounding", &["src/billing"], "Round tax per line.").await;
    let missing = create(&agent, &repo, "tax-in-cents", &["src/billing/tax.rs"], "Keep tax in cents.").await;
    let partial = transcript(&env.plain_dir(), &[said(&format!("Following {seen}."))]);

    let reason = denial(&edit(&env, &repo, "src/billing/tax.rs", &partial).await).expect("denied");
    assert!(reason.contains(&missing), "{reason}");
    assert!(!reason.contains(&seen), "{reason}");
}

#[tokio::test]
async fn an_edit_no_record_governs_passes() {
    let mut env = TestEnv::new().await;
    let repo = reconciled_repo(&mut env).await;
    let agent = env.connect().await;
    create(&agent, &repo, "line-rounding", &["src/billing"], "Round tax per line.").await;
    let empty = transcript(&env.plain_dir(), &[]);

    assert_eq!(edit(&env, &repo, "README.md", &empty).await, json!({}));
}
