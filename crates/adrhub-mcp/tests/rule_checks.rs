//! Rule Checks on Decision Records, through the MCP tool interface (Guardrails ticket 03,
//! adrhub-mcp ADR 0010).

mod common;

use std::path::{Path, PathBuf};

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";
const DECISION: &str = "Round tax on each line, then sum.";

type Conn = RunningService<RoleClient, Agent>;

async fn setup() -> (TestEnv, PathBuf, Conn) {
    let mut env = TestEnv::new().await;
    let repo = env.repo(Some(ORIGIN), Some("dev@acme.test"));
    env.link_project(PROJECT).await;
    env.create_concepts(&repo, &["Tax Rounding"]).await;
    let agent = env.connect().await;
    (env, repo, agent)
}

fn no_float_check() -> Value {
    json!({
        "rule": 1,
        "language": "rust",
        "pattern": "$A as f64",
        "message": "Money is never a float; use Cents."
    })
}

fn args(repo: &Path, supersedes: &[&str], decisions: &str, checks: Value) -> Value {
    json!({
        "repo_path": repo,
        "functional_name": "line-rounding",
        "title": "Round tax per line",
        "problem_statement": "Invoice totals disagree with the tax authority by a cent.",
        "decisions_taken": decisions,
        "affects": ["src/tax"],
        "concepts": ["Tax Rounding"],
        "rules": ["Money is stored in integer cents.", "Tax is rounded per line."],
        "rule_checks": checks,
        "supersedes": supersedes,
    })
}

fn id_of(text: &str) -> String {
    text.lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .unwrap_or_else(|| panic!("no ID line in: {text}"))
        .trim()
        .trim_matches('`')
        .to_owned()
}

async fn create_adr(agent: &Conn, args: Value) -> common::ToolOutput {
    call(agent, "create_adr", with_spec(agent, args).await).await
}

async fn get_adr(agent: &Conn, repo: &Path, id: &str) -> String {
    call(agent, "get_adr", json!({ "repo_path": repo, "id": id }))
        .await
        .ok()
}

/// The `## Rule Checks` section of a get_adr response.
fn rule_checks_section(text: &str) -> String {
    text.split("## Rule Checks")
        .nth(1)
        .unwrap_or_else(|| panic!("no Rule Checks section in: {text}"))
        .split("\n## ")
        .next()
        .unwrap()
        .split("\n**")
        .next()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn a_new_record_carries_its_rule_checks_and_each_starts_pending() {
    let (_env, repo, agent) = setup().await;
    let text = create_adr(&agent, args(&repo, &[], DECISION, json!([no_float_check()])))
        .await
        .ok();
    let checks = rule_checks_section(&get_adr(&agent, &repo, &id_of(&text)).await);

    assert!(checks.contains("$A as f64"), "{checks}");
    assert!(checks.contains("rust"), "{checks}");
    assert!(checks.contains("Money is never a float"), "{checks}");
    assert!(checks.contains("Rule 1"), "{checks}");
    assert!(checks.contains("pending"), "{checks}");
}

#[tokio::test]
async fn a_record_without_rule_checks_says_none() {
    let (_env, repo, agent) = setup().await;
    let text = create_adr(&agent, args(&repo, &[], DECISION, json!([]))).await.ok();
    let checks = rule_checks_section(&get_adr(&agent, &repo, &id_of(&text)).await);
    assert!(checks.contains("_None._"), "{checks}");
}

#[tokio::test]
async fn a_pattern_that_does_not_parse_is_refused() {
    let (_env, repo, agent) = setup().await;
    let mut check = no_float_check();
    check["pattern"] = json!("fn ( {");
    let err = create_adr(&agent, args(&repo, &[], DECISION, json!([check])))
        .await
        .err();
    assert!(err.contains("rule_checks"), "{err}");
    assert!(err.contains("fn ( {"), "{err}");
}

#[tokio::test]
async fn a_rule_check_naming_a_rule_that_does_not_exist_is_refused() {
    let (_env, repo, agent) = setup().await;
    let mut check = no_float_check();
    check["rule"] = json!(3);
    let err = create_adr(&agent, args(&repo, &[], DECISION, json!([check])))
        .await
        .err();
    assert!(err.contains("rule_checks"), "{err}");
    assert!(err.contains("2 Rules"), "{err}");
}

#[tokio::test]
async fn an_unknown_language_is_refused() {
    let (_env, repo, agent) = setup().await;
    let mut check = no_float_check();
    check["language"] = json!("cobol");
    let err = create_adr(&agent, args(&repo, &[], DECISION, json!([check])))
        .await
        .err();
    assert!(err.contains("cobol"), "{err}");
}

#[tokio::test]
async fn accepting_a_record_accepts_its_rule_checks() {
    let (env, repo, agent) = setup().await;
    let id = id_of(
        &create_adr(&agent, args(&repo, &[], DECISION, json!([no_float_check()])))
            .await
            .ok(),
    );
    env.set_status(&id, "accepted").await;
    let checks = rule_checks_section(&get_adr(&agent, &repo, &id).await);
    assert!(checks.contains("accepted"), "{checks}");
}

#[tokio::test]
async fn a_rule_check_added_in_place_keeps_the_adr_id_and_is_pending_on_an_accepted_record() {
    let (env, repo, agent) = setup().await;
    let id = id_of(&create_adr(&agent, args(&repo, &[], DECISION, json!([]))).await.ok());
    env.set_status(&id, "accepted").await;

    let text = create_adr(&agent, args(&repo, &[&id], DECISION, json!([no_float_check()])))
        .await
        .ok();
    assert_eq!(id_of(&text), id, "updated in place (ADR 0009)");
    let record = get_adr(&agent, &repo, &id).await;
    assert!(record.contains("**Status:** accepted"), "{record}");
    let checks = rule_checks_section(&record);
    assert!(checks.contains("$A as f64"), "{checks}");
    assert!(checks.contains("pending"), "{checks}");
}

#[tokio::test]
async fn changing_an_accepted_rule_check_makes_it_pending_again_and_unchanged_ones_stay_accepted() {
    let (env, repo, agent) = setup().await;
    let per_line = json!({
        "rule": 2, "language": "rust", "pattern": "round($$$ARGS)", "message": "Round per line."
    });
    let id = id_of(
        &create_adr(&agent, args(&repo, &[], DECISION, json!([no_float_check(), per_line])))
            .await
            .ok(),
    );
    env.set_status(&id, "accepted").await;

    let mut changed = no_float_check();
    changed["pattern"] = json!("$A as f32");
    create_adr(&agent, args(&repo, &[&id], DECISION, json!([changed, per_line])))
        .await
        .ok();

    let checks = rule_checks_section(&get_adr(&agent, &repo, &id).await);
    let line = |needle: &str| {
        checks
            .lines()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no `{needle}` in {checks}"))
            .to_owned()
    };
    assert!(line("$A as f32").contains("pending"), "{checks}");
    assert!(line("round($$$ARGS)").contains("accepted"), "{checks}");
    assert!(!checks.contains("$A as f64"), "{checks}");
}

#[tokio::test]
async fn changing_only_rule_checks_is_a_change_not_nothing() {
    let (_env, repo, agent) = setup().await;
    let id = id_of(&create_adr(&agent, args(&repo, &[], DECISION, json!([]))).await.ok());
    // Same everything: refused as "nothing changed".
    create_adr(&agent, args(&repo, &[&id], DECISION, json!([]))).await.err();
    // Only a Rule Check added: an in-place update.
    let text = create_adr(&agent, args(&repo, &[&id], DECISION, json!([no_float_check()])))
        .await
        .ok();
    assert_eq!(id_of(&text), id);
}

#[tokio::test]
async fn a_supersede_carries_rule_checks_over_and_unchanged_accepted_ones_stay_accepted() {
    let (env, repo, agent) = setup().await;
    let old = id_of(
        &create_adr(&agent, args(&repo, &[], DECISION, json!([no_float_check()])))
            .await
            .ok(),
    );
    env.set_status(&old, "accepted").await;

    let new = id_of(
        &create_adr(&agent, args(&repo, &[&old], "Round in cents.", json!([no_float_check()])))
            .await
            .ok(),
    );
    assert_ne!(new, old);
    let checks = rule_checks_section(&get_adr(&agent, &repo, &new).await);
    assert!(checks.contains("$A as f64"), "{checks}");
    assert!(checks.contains("accepted"), "{checks}");
}

#[tokio::test]
async fn the_authoring_guide_asks_for_a_rule_check_per_checkable_rule() {
    let (_env, _repo, agent) = setup().await;
    let guide = call(&agent, "get_guide", json!({ "topic": "authoring" }))
        .await
        .ok();
    assert!(guide.contains("rule_checks"), "{guide}");
    assert!(guide.contains("Rule Check"), "{guide}");
    assert!(guide.to_lowercase().contains("in place"), "{guide}");
}
