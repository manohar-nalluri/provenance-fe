//! Creating Decision Records and Lookup by ID, through the MCP tool interface (ticket 02).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

/// Worked examples: first 8 hex characters of SHA-256 of the lowercased, trimmed email.
const SAM_HASH: &str = "cd25a617"; // sam@example.com
const ALEX_HASH: &str = "6db61e6d"; // alex@example.com

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

/// A minimal valid `create_adr` call for `repo`, with `extra` fields merged in.
fn adr_args(repo: &PathBuf, functional_name: &str, extra: Value) -> Value {
    let mut args = json!({
        "repo_path": repo,
        "functional_name": functional_name,
        "title": "Round tax per line",
        "problem_statement": "Invoice totals disagree with the tax authority by a cent.",
        "decisions_taken": "Round tax on each line, then sum.",
        "affects": ["src/billing/tax"],
        "concepts": ["Tax Rounding"],
    });
    if let (Value::Object(base), Value::Object(extra)) = (&mut args, extra) {
        base.extend(extra);
    }
    args
}

/// Creates a record and returns its ADR ID, read from the `ID` line of the response.
async fn create(agent: &RunningService<RoleClient, Agent>, args: Value) -> String {
    let args = with_spec(agent, args).await;
    let text = call(agent, "create_adr", args).await.ok();
    id_of(&text)
}

#[track_caller]
fn id_of(markdown: &str) -> String {
    markdown
        .lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .unwrap_or_else(|| panic!("no ID line in: {markdown}"))
        .trim()
        .trim_matches('`')
        .to_owned()
}

struct Setup {
    env: TestEnv,
    sam: PathBuf,
}

async fn setup() -> Setup {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    env.create_concepts(&sam, &["Tax Rounding", "Invoicing"])
        .await;
    Setup { env, sam }
}

#[tokio::test]
async fn created_record_gets_a_minted_id_and_starts_pending() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let text = call(
        &agent,
        "create_adr",
        with_spec(&agent, adr_args(&sam, "round-tax-per-line", json!({}))).await,
    )
    .await
    .ok();

    assert_eq!(
        id_of(&text),
        format!("{SAM_HASH}_ADR_001_round-tax-per-line")
    );
    assert!(text.contains("**Status:** pending"), "{text}");
}

#[tokio::test]
async fn author_hash_ignores_email_case() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let repo = env.repo(Some(ORIGIN), Some("Sam@Example.COM"));
    env.create_concepts(&repo, &["Tax Rounding"]).await;
    let agent = env.connect().await;

    let id = create(&agent, adr_args(&repo, "x", json!({}))).await;
    assert_eq!(id, format!("{SAM_HASH}_ADR_001_x"));
}

#[tokio::test]
async fn functional_name_is_normalised_to_kebab_case() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let id = create(
        &agent,
        adr_args(&sam, "  Round Tax -- Per_Line!! ", json!({})),
    )
    .await;
    assert_eq!(id, format!("{SAM_HASH}_ADR_001_round-tax-per-line"));

    let long = "a".repeat(45) + " bcdefgh";
    let id = create(&agent, adr_args(&sam, &long, json!({}))).await;
    let name = id.split_once("_ADR_002_").expect("second record").1;
    assert_eq!(name.len(), 50, "{name}");
    assert!(!name.ends_with('-'), "{name}");
}

#[tokio::test]
async fn functional_name_with_nothing_usable_is_an_error() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let err = call(&agent, "create_adr", adr_args(&sam, " !!_ ", json!({})))
        .await
        .err();
    assert!(err.contains("functional_name"), "{err}");
}

#[tokio::test]
async fn numbers_count_up_per_author_independently() {
    let Setup { mut env, sam } = setup().await;
    let alex = env.repo(
        Some("https://github.com/acme/widgets.git"),
        Some("alex@example.com"),
    );
    let agent = env.connect().await;

    assert_eq!(
        create(&agent, adr_args(&sam, "one", json!({}))).await,
        format!("{SAM_HASH}_ADR_001_one")
    );
    assert_eq!(
        create(&agent, adr_args(&sam, "two", json!({}))).await,
        format!("{SAM_HASH}_ADR_002_two")
    );
    assert_eq!(
        create(&agent, adr_args(&alex, "one", json!({}))).await,
        format!("{ALEX_HASH}_ADR_001_one")
    );
    assert_eq!(
        create(&agent, adr_args(&sam, "three", json!({}))).await,
        format!("{SAM_HASH}_ADR_003_three")
    );
}

#[tokio::test]
async fn numbers_are_per_project() {
    let Setup { env, sam } = setup().await;
    env.link_project("github.com/acme/gadgets").await;
    let mut env = env;
    let other = env.repo(
        Some("git@github.com:acme/gadgets.git"),
        Some("sam@example.com"),
    );
    env.create_concepts(&other, &["Tax Rounding"]).await;
    let agent = env.connect().await;

    create(&agent, adr_args(&sam, "one", json!({}))).await;
    assert_eq!(
        create(&agent, adr_args(&other, "one", json!({}))).await,
        format!("{SAM_HASH}_ADR_001_one")
    );
}

#[tokio::test]
async fn records_created_at_the_same_moment_get_distinct_ids() {
    let Setup { env, sam } = setup().await;
    let mut agents = Vec::new();
    for _ in 0..5 {
        agents.push(env.connect().await);
    }

    let creates = agents
        .iter()
        .map(|agent| create(agent, adr_args(&sam, "race", json!({}))));
    let mut ids = futures_util::future::join_all(creates).await;
    ids.sort();

    let expected: Vec<String> = (1..=5)
        .map(|n| format!("{SAM_HASH}_ADR_{n:03}_race"))
        .collect();
    assert_eq!(ids, expected);
}

#[tokio::test]
async fn required_fields_must_not_be_blank() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    for (field, blank) in [
        ("title", json!("  ")),
        ("problem_statement", json!("")),
        ("decisions_taken", json!(" ")),
        ("affects", json!([])),
        ("affects", json!(["  "])),
        ("concepts", json!([])),
        ("concepts", json!([" "])),
    ] {
        let err = call(
            &agent,
            "create_adr",
            adr_args(&sam, "x", json!({ field: blank })),
        )
        .await
        .err();
        assert!(err.contains(field), "blank {field}: {err}");
    }

    // Nothing was created: the next record is still number 001.
    assert_eq!(
        create(&agent, adr_args(&sam, "x", json!({}))).await,
        format!("{SAM_HASH}_ADR_001_x")
    );
}

#[tokio::test]
async fn get_adr_returns_markdown_in_the_teams_field_order() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    call(
        &agent,
        "create_spec",
        json!({
            "repo_path": sam,
            "functional_name": "billing",
            "title": "Billing",
            "content": "Bills are correct.",
        }),
    )
    .await
    .ok();
    let id = create(
        &agent,
        adr_args(
            &sam,
            "round-tax",
            json!({
                "affects": ["src/billing/tax", "src/billing/invoice.rs"],
                "concepts": ["Tax Rounding", "Invoicing"],
                "alternate_decisions": "Round the invoice total once.",
                "consequences": "Line totals may not sum to a rounded total.",
                "rules": ["Never round the invoice total", "Use banker's rounding"],
                "spec": "cd25a617_Spec_001_billing",
            }),
        ),
    )
    .await;

    let text = call(&agent, "get_adr", json!({ "repo_path": sam, "id": id }))
        .await
        .ok();

    let in_order = [
        "**Status:** pending",
        &format!("**ID:** {id}"),
        "Round tax per line",
        "src/billing/tax",
        "src/billing/invoice.rs",
        "Tax Rounding",
        "Invoicing",
        "Invoice totals disagree with the tax authority by a cent.",
        "Round tax on each line, then sum.",
        "Round the invoice total once.",
        "Line totals may not sum to a rounded total.",
        "**Supersedes:**",
        "**Superseded by:**",
        "Never round the invoice total",
        "Use banker's rounding",
        &format!("**Project:** {PROJECT}"),
        "**Spec:** cd25a617_Spec_001_billing",
    ];
    let mut from = 0;
    for part in in_order {
        let at = text[from..]
            .find(part)
            .unwrap_or_else(|| panic!("`{part}` missing or out of order in:\n{text}"));
        from += at + part.len();
    }
    for heading in [
        "Problem statement",
        "Decisions taken",
        "Alternate decisions",
        "Consequences",
        "Rules",
    ] {
        assert!(text.contains(heading), "no `{heading}` heading in:\n{text}");
    }
}

#[tokio::test]
async fn optional_fields_may_be_omitted() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let id = create(&agent, adr_args(&sam, "minimal", json!({}))).await;

    let text = call(&agent, "get_adr", json!({ "repo_path": sam, "id": id }))
        .await
        .ok();
    assert!(text.contains("## Alternate decisions\n\n_None._"), "{text}");
    assert!(text.contains("**Supersedes:** none"), "{text}");
}

#[tokio::test]
async fn unknown_adr_id_is_not_found() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let err = call(
        &agent,
        "get_adr",
        json!({ "repo_path": sam, "id": "cd25a617_ADR_999_nope" }),
    )
    .await
    .err();
    assert!(err.contains("not found"), "{err}");
    assert!(err.contains("cd25a617_ADR_999_nope"), "{err}");
}

#[tokio::test]
async fn records_of_another_project_are_not_found() {
    let Setup { mut env, sam } = setup().await;
    env.link_project("github.com/acme/gadgets").await;
    let other = env.repo(
        Some("git@github.com:acme/gadgets.git"),
        Some("sam@example.com"),
    );
    let agent = env.connect().await;
    let id = create(&agent, adr_args(&sam, "x", json!({}))).await;

    let err = call(&agent, "get_adr", json!({ "repo_path": other, "id": id }))
        .await
        .err();
    assert!(err.contains("not found"), "{err}");
}

#[tokio::test]
async fn existing_concepts_are_reused_in_the_glossarys_spelling() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    create(
        &agent,
        adr_args(
            &sam,
            "a",
            json!({ "concepts": ["Tax Rounding", "Invoicing"] }),
        ),
    )
    .await;
    let id = create(
        &agent,
        adr_args(&sam, "b", json!({ "concepts": ["  tax   ROUNDING "] })),
    )
    .await;

    let concepts = call(&agent, "get_concepts", json!({ "repo_path": sam }))
        .await
        .ok();
    let names: Vec<&str> = concepts
        .lines()
        .filter_map(|l| l.strip_prefix("- "))
        .collect();
    assert_eq!(names, ["Invoicing", "Tax Rounding"], "{concepts}");

    // The record carries the glossary's spelling of a reused Concept.
    let text = call(&agent, "get_adr", json!({ "repo_path": sam, "id": id }))
        .await
        .ok();
    assert!(text.contains("Tax Rounding"), "{text}");
    assert!(!text.contains("ROUNDING"), "{text}");
}

/// The tools only the Mac app may call: they change a record's status or close a conflict for
/// the User, so they refuse any call without the app's header.
const APP_ONLY_TOOLS: [&str; 3] = ["resolve_conflict", "set_adr_status", "accept_rule_checks"];

#[tokio::test]
async fn no_agent_tool_edits_a_record_or_sets_its_status() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;

    let tools = agent.list_all_tools().await.expect("list tools");
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    assert!(
        names.contains(&"create_adr") && names.contains(&"get_adr"),
        "{names:?}"
    );
    for name in names.iter().filter(|name| !APP_ONLY_TOOLS.contains(name)) {
        for banned in ["update", "edit", "set_status", "accept", "reject", "delete"] {
            assert!(!name.contains(banned), "unexpected tool {name}");
        }
    }
}

#[tokio::test]
async fn app_only_tools_refuse_an_agent() {
    let env = TestEnv::new().await;
    let agent = env.connect().await;
    // Refused before the repo is looked at, so any path will do.
    let repo = "/nowhere";
    for (tool, args) in [
        ("resolve_conflict", json!({ "repo_path": repo, "conflict_id": "6b2490f235ff3a1fe452a16c", "choice": "theirs" })),
        ("set_adr_status", json!({ "repo_path": repo, "id": "X", "status": "accepted" })),
        ("accept_rule_checks", json!({ "repo_path": repo, "id": "X" })),
    ] {
        let text = call(&agent, tool, args).await.err();
        assert!(text.contains("only for the ADR Hub Mac app"), "{tool}: {text}");
    }
}
