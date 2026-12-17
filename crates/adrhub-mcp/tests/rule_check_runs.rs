//! `adrhub check` runs Rule Checks (Guardrails ticket 05, adrhub-mcp ADR 0010): Accepted ones
//! fail, Pending ones warn, only on files their record Affects and only for the latest record
//! in a Supersede Chain.

mod common;

use std::path::{Path, PathBuf};

use common::{Agent, TestEnv, call, commit_all, stage_all, with_spec, write_file};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";
const DECISION: &str = "Money is integer cents.";
const RULE: &str = "Money is never a float.";

type Conn = RunningService<RoleClient, Agent>;

async fn setup() -> (TestEnv, PathBuf, Conn) {
    let mut env = TestEnv::new().await;
    let repo = env.repo(Some(ORIGIN), Some("dev@acme.test"));
    env.link_project(PROJECT).await;
    env.create_concepts(&repo, &["Money"]).await;
    write_file(&repo, "README.md", "widgets\n");
    commit_all(&repo, "start");
    let agent = env.connect().await;
    (env, repo, agent)
}

fn no_float() -> Value {
    json!({
        "rule": 1,
        "language": "rust",
        "pattern": "$A as f64",
        "message": "Use Cents, not f64."
    })
}

/// Creates (or, given `supersedes`, revises) a record governing `src/money` with `checks`.
async fn record(agent: &Conn, repo: &Path, supersedes: &[&str], decisions: &str, checks: Value) -> String {
    let text = call(
        agent,
        "create_adr",
        with_spec(
            agent,
            json!({
                "repo_path": repo,
                "functional_name": "integer-cents",
                "title": "Money in integer cents",
                "problem_statement": "Float rounding loses cents.",
                "decisions_taken": decisions,
                "affects": ["src/money"],
                "concepts": ["Money"],
                "rules": [RULE],
                "rule_checks": checks,
                "supersedes": supersedes,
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
        .trim_matches('`')
        .to_owned()
}

const FLOAT_CODE: &str = "fn total(c: i64) -> f64 {\n    c as f64\n}\n";

#[tokio::test]
async fn an_accepted_rule_check_hit_fails_naming_the_adr_the_rule_and_the_code() {
    let (env, repo, agent) = setup().await;
    let id = record(&agent, &repo, &[], DECISION, json!([no_float()])).await;
    env.set_status(&id, "accepted").await;

    write_file(&repo, "src/money/total.rs", FLOAT_CODE);
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains(&id), "{out:?}");
    assert!(out.stdout.contains(RULE), "{out:?}");
    assert!(out.stdout.contains("c as f64"), "{out:?}");
    assert!(out.stdout.contains("src/money/total.rs:2"), "{out:?}");
    assert!(out.stdout.contains("Use Cents, not f64."), "{out:?}");
}

#[tokio::test]
async fn a_pending_rule_check_hit_only_warns() {
    let (env, repo, agent) = setup().await;
    let id = record(&agent, &repo, &[], DECISION, json!([no_float()])).await;

    write_file(&repo, "src/money/total.rs", FLOAT_CODE);
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 0, "{out:?}");
    assert!(out.stdout.contains("WARN"), "{out:?}");
    assert!(out.stdout.contains(&id), "{out:?}");
}

#[tokio::test]
async fn a_pending_check_added_to_an_accepted_record_only_warns() {
    let (env, repo, agent) = setup().await;
    let id = record(&agent, &repo, &[], DECISION, json!([])).await;
    env.set_status(&id, "accepted").await;
    // Added in place (ADR 0009): same ADR ID, the check is Pending.
    assert_eq!(record(&agent, &repo, &[&id], DECISION, json!([no_float()])).await, id);

    write_file(&repo, "src/money/total.rs", FLOAT_CODE);
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 0, "{out:?}");
    assert!(out.stdout.contains("WARN"), "{out:?}");
}

#[tokio::test]
async fn rule_checks_never_run_outside_their_records_affects() {
    let (env, repo, agent) = setup().await;
    let id = record(&agent, &repo, &[], DECISION, json!([no_float()])).await;
    env.set_status(&id, "accepted").await;

    write_file(&repo, "src/stats/mean.rs", FLOAT_CODE);
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 0, "{out:?}");
    assert!(!out.stdout.contains("WARN"), "{out:?}");
}

#[tokio::test]
async fn only_the_latest_record_in_a_chain_contributes_rule_checks() {
    let (env, repo, agent) = setup().await;
    let old = record(&agent, &repo, &[], DECISION, json!([no_float()])).await;
    env.set_status(&old, "accepted").await;
    // The successor drops the check.
    record(&agent, &repo, &[&old], "Money is integer cents, in i128.", json!([])).await;

    write_file(&repo, "src/money/total.rs", FLOAT_CODE);
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 0, "{out:?}");
    assert!(!out.stdout.contains("WARN"), "{out:?}");
}

#[tokio::test]
async fn a_rejected_records_rule_checks_never_run() {
    let (env, repo, agent) = setup().await;
    let id = record(&agent, &repo, &[], DECISION, json!([no_float()])).await;
    env.set_status(&id, "rejected").await;

    write_file(&repo, "src/money/total.rs", FLOAT_CODE);
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 0, "{out:?}");
    assert!(!out.stdout.contains("WARN"), "{out:?}");
}

#[tokio::test]
async fn code_the_change_does_not_touch_is_not_reported() {
    let (env, repo, agent) = setup().await;
    write_file(&repo, "src/money/total.rs", FLOAT_CODE);
    commit_all(&repo, "old float code");
    let id = record(&agent, &repo, &[], DECISION, json!([no_float()])).await;
    env.set_status(&id, "accepted").await;

    write_file(&repo, "src/money/total.rs", &format!("// Totals.\n{FLOAT_CODE}"));
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 0, "{out:?}");
}

#[tokio::test]
async fn json_output_lists_rule_check_warnings() {
    let (env, repo, agent) = setup().await;
    let id = record(&agent, &repo, &[], DECISION, json!([no_float()])).await;

    write_file(&repo, "src/money/total.rs", FLOAT_CODE);
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check", "--json"]);

    let report: Value = serde_json::from_str(&out.stdout).expect("JSON report");
    assert_eq!(report["passed"], true, "{report}");
    assert_eq!(report["warnings"][0]["adr_id"], id.as_str(), "{report}");
    assert_eq!(report["warnings"][0]["line"], 2, "{report}");
}
