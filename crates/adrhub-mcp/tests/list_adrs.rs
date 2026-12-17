//! Listing and searching Decision Records, through the MCP tool interface (ticket 06).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

type Conn = RunningService<RoleClient, Agent>;

/// Creates a record and returns its ADR ID. `extra` overrides the defaults.
async fn create(agent: &Conn, repo: &PathBuf, functional_name: &str, extra: Value) -> String {
    let mut args = json!({
        "repo_path": repo,
        "functional_name": functional_name,
        "title": format!("Title of {functional_name}"),
        "problem_statement": "Something needs deciding.",
        "decisions_taken": "We decided something.",
        "affects": ["src/lib.rs"],
        "concepts": ["Widgets"],
    });
    if let (Value::Object(a), Value::Object(e)) = (&mut args, extra) {
        a.extend(e);
    }
    let args = with_spec(agent, args).await;
    let text = call(agent, "create_adr", args).await.ok();
    text.lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .unwrap_or_else(|| panic!("no ID line in: {text}"))
        .trim()
        .to_owned()
}

/// The ADR IDs a list response names, one `- \`ID\` · ...` line per record, in order.
fn listed_ids(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("- `"))
        .filter_map(|l| l.split('`').next())
        .map(str::to_owned)
        .collect()
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

async fn list(agent: &Conn, repo: &PathBuf, args: Value) -> common::ToolOutput {
    let mut base = json!({ "repo_path": repo });
    if let (Value::Object(b), Value::Object(extra)) = (&mut base, args) {
        b.extend(extra);
    }
    call(agent, "list_adrs", base).await
}

struct Setup {
    env: TestEnv,
    sam: PathBuf,
}

async fn setup() -> Setup {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    env.create_concepts(&sam, &["Widgets", "Tax Rounding", "Currency"])
        .await;
    Setup { env, sam }
}

#[tokio::test]
async fn lists_every_record_one_line_each_newest_first() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, &sam, "a", json!({})).await;
    let b = create(&agent, &sam, "b", json!({})).await;

    let text = list(&agent, &sam, json!({})).await.ok();

    assert_eq!(listed_ids(&text), [b.clone(), a.clone()], "{text}");
    assert!(
        text.contains(&format!("- `{a}` · pending · Title of a\n")),
        "{text}"
    );
    assert!(text.contains("showing 2 of 2"), "{text}");
    // One line per record: no record bodies.
    assert!(!text.contains("We decided something"), "{text}");
}

#[tokio::test]
async fn an_empty_project_says_so() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let text = list(&agent, &sam, json!({})).await.ok();

    assert!(listed_ids(&text).is_empty(), "{text}");
    assert!(text.contains("No matching Decision Records"), "{text}");
}

#[tokio::test]
async fn query_matches_title_problem_and_decision_ignoring_case() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let by_title = create(&agent, &sam, "t", json!({ "title": "Round TAX per line" })).await;
    let by_problem = create(
        &agent,
        &sam,
        "p",
        json!({ "problem_statement": "Totals disagree on tax." }),
    )
    .await;
    let by_decision = create(
        &agent,
        &sam,
        "d",
        json!({ "decisions_taken": "Store Tax as cents." }),
    )
    .await;
    // Other fields are not searched.
    create(
        &agent,
        &sam,
        "c",
        json!({ "consequences": "More tax code." }),
    )
    .await;
    create(&agent, &sam, "none", json!({})).await;

    let text = list(&agent, &sam, json!({ "query": "tax" })).await.ok();

    assert_eq!(
        sorted(listed_ids(&text)),
        sorted(vec![by_title, by_problem, by_decision]),
        "{text}"
    );
    assert!(text.contains("showing 3 of 3"), "{text}");
}

#[tokio::test]
async fn query_is_matched_literally_not_as_a_pattern() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let literal = create(&agent, &sam, "a", json!({ "title": "Use a.b (v2) paths" })).await;
    create(&agent, &sam, "b", json!({ "title": "Use axb v2 paths" })).await;

    let text = list(&agent, &sam, json!({ "query": "a.b (v2)" }))
        .await
        .ok();

    assert_eq!(listed_ids(&text), [literal], "{text}");
}

#[tokio::test]
async fn concept_filter_accepts_a_concept_or_an_alias() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let tax = create(&agent, &sam, "tax", json!({ "concepts": ["Tax Rounding"] })).await;
    create(&agent, &sam, "other", json!({ "concepts": ["Currency"] })).await;
    call(
        &agent,
        "add_aliases",
        json!({ "repo_path": sam, "concept": "Tax Rounding", "aliases": ["Penny Rounding"] }),
    )
    .await
    .ok();

    let by_name = list(&agent, &sam, json!({ "concept": "  tax rounding " }))
        .await
        .ok();
    let by_alias = list(&agent, &sam, json!({ "concept": "penny rounding" }))
        .await
        .ok();

    assert_eq!(
        listed_ids(&by_name),
        std::slice::from_ref(&tax),
        "{by_name}"
    );
    assert_eq!(listed_ids(&by_alias), [tax], "{by_alias}");
}

#[tokio::test]
async fn an_unknown_concept_is_an_error_naming_the_known_concepts() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    create(&agent, &sam, "a", json!({ "concepts": ["Tax Rounding"] })).await;

    let err = list(&agent, &sam, json!({ "concept": "Rounding Mode" }))
        .await
        .err();

    assert!(
        err.contains("Rounding Mode") && err.contains("Tax Rounding"),
        "{err}"
    );
}

/// A Pending, an Accepted, a Rejected and a Superseded record (Superseded by the Pending one).
struct Mixed {
    pending: String,
    accepted: String,
    rejected: String,
    superseded: String,
}

async fn mixed(env: &TestEnv, agent: &Conn, repo: &PathBuf) -> Mixed {
    let superseded = create(agent, repo, "old", json!({})).await;
    let accepted = create(agent, repo, "acc", json!({})).await;
    let rejected = create(agent, repo, "rej", json!({})).await;
    let pending = create(agent, repo, "new", json!({ "supersedes": [superseded] })).await;
    env.set_status(&accepted, "accepted").await;
    env.set_status(&rejected, "rejected").await;
    Mixed {
        pending,
        accepted,
        rejected,
        superseded,
    }
}

#[tokio::test]
async fn by_default_only_pending_and_accepted_records_are_listed() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let m = mixed(&env, &agent, &sam).await;

    let text = list(&agent, &sam, json!({})).await.ok();

    assert_eq!(
        sorted(listed_ids(&text)),
        sorted(vec![m.pending, m.accepted]),
        "{text}"
    );
    assert!(text.contains("showing 2 of 2"), "{text}");
    assert!(text.contains("include_rejected"), "{text}");
}

#[tokio::test]
async fn include_flags_add_rejected_and_superseded_records() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let m = mixed(&env, &agent, &sam).await;

    let rejected = list(&agent, &sam, json!({ "include_rejected": true }))
        .await
        .ok();
    let superseded = list(&agent, &sam, json!({ "include_superseded": true }))
        .await
        .ok();

    assert_eq!(
        sorted(listed_ids(&rejected)),
        sorted(vec![
            m.pending.clone(),
            m.accepted.clone(),
            m.rejected.clone()
        ]),
        "{rejected}"
    );
    assert_eq!(
        sorted(listed_ids(&superseded)),
        sorted(vec![m.pending, m.accepted, m.superseded.clone()]),
        "{superseded}"
    );
    assert!(
        superseded.contains(&format!("- `{}` · superseded · ", m.superseded)),
        "{superseded}"
    );
}

#[tokio::test]
async fn status_filter_lists_only_records_with_that_status() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let m = mixed(&env, &agent, &sam).await;

    let accepted = list(&agent, &sam, json!({ "status": "Accepted" }))
        .await
        .ok();
    // Naming a status is asking for it, Default Results or not.
    let rejected = list(&agent, &sam, json!({ "status": "rejected" }))
        .await
        .ok();

    assert_eq!(listed_ids(&accepted), [m.accepted], "{accepted}");
    assert_eq!(listed_ids(&rejected), [m.rejected], "{rejected}");
}

#[tokio::test]
async fn an_unknown_status_is_an_error_naming_the_statuses() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let err = list(&agent, &sam, json!({ "status": "approved" }))
        .await
        .err();

    assert!(err.contains("approved"), "{err}");
    for status in ["pending", "accepted", "rejected", "superseded"] {
        assert!(err.contains(status), "{err}");
    }
}

#[tokio::test]
async fn mine_lists_only_the_callers_records() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let kim = env.repo(Some(ORIGIN), Some("kim@example.com"));
    env.create_concepts(&sam, &["Widgets"]).await;
    let agent = env.connect().await;
    let sams = create(&agent, &sam, "a", json!({})).await;
    let kims = create(&agent, &kim, "b", json!({})).await;

    let sam_mine = list(&agent, &sam, json!({ "mine": true })).await.ok();
    let kim_mine = list(&agent, &kim, json!({ "mine": true })).await.ok();
    let everyone = list(&agent, &kim, json!({})).await.ok();

    assert_eq!(
        listed_ids(&sam_mine),
        std::slice::from_ref(&sams),
        "{sam_mine}"
    );
    assert_eq!(
        listed_ids(&kim_mine),
        std::slice::from_ref(&kims),
        "{kim_mine}"
    );
    assert_eq!(
        sorted(listed_ids(&everyone)),
        sorted(vec![sams, kims]),
        "{everyone}"
    );
}

#[tokio::test]
async fn the_list_is_capped_at_20_by_default_and_says_how_many_matched() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let mut ids = Vec::new();
    for n in 0..22 {
        ids.push(create(&agent, &sam, &format!("r{n}"), json!({})).await);
    }

    let text = list(&agent, &sam, json!({})).await.ok();

    ids.reverse();
    assert_eq!(listed_ids(&text), ids[..20], "{text}");
    assert!(text.contains("showing 20 of 22"), "{text}");
    // A cut-off list tells the Agent to narrow its search.
    assert!(text.contains("narrow"), "{text}");
}

#[tokio::test]
async fn limit_sets_how_many_are_shown_up_to_a_hard_maximum_of_50() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let mut ids = Vec::new();
    for n in 0..52 {
        ids.push(create(&agent, &sam, &format!("r{n}"), json!({})).await);
    }
    ids.reverse();

    let three = list(&agent, &sam, json!({ "limit": 3 })).await.ok();
    let too_many = list(&agent, &sam, json!({ "limit": 1000 })).await.ok();

    assert_eq!(listed_ids(&three), ids[..3], "{three}");
    assert!(three.contains("showing 3 of 52"), "{three}");
    assert_eq!(listed_ids(&too_many).len(), 50, "{too_many}");
    assert!(too_many.contains("showing 50 of 52"), "{too_many}");
}

#[tokio::test]
async fn a_zero_limit_is_an_error() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let err = list(&agent, &sam, json!({ "limit": 0 })).await.err();

    assert!(err.contains("`limit`"), "{err}");
}
