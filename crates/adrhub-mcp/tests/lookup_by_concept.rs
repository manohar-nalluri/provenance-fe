//! Lookup by Concept, Aliases and Default Results, through the MCP tool interface (ticket 04).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

type Conn = RunningService<RoleClient, Agent>;

/// A minimal valid `create_adr` call tagged with `concepts`.
fn adr_args(repo: &PathBuf, functional_name: &str, concepts: &[&str]) -> Value {
    json!({
        "repo_path": repo,
        "functional_name": functional_name,
        "title": format!("Title of {functional_name}"),
        "problem_statement": "Invoice totals disagree with the tax authority by a cent.",
        "decisions_taken": "Round tax on each line, then sum.",
        "affects": ["src/billing/tax"],
        "concepts": concepts,
    })
}

async fn create(agent: &Conn, repo: &PathBuf, functional_name: &str, concepts: &[&str]) -> String {
    let text = call(
        agent,
        "create_adr",
        with_spec(agent, adr_args(repo, functional_name, concepts)).await,
    )
    .await
    .ok();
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

async fn by_concept(agent: &Conn, repo: &PathBuf, args: Value) -> common::ToolOutput {
    let mut base = json!({ "repo_path": repo });
    if let (Value::Object(b), Value::Object(extra)) = (&mut base, args) {
        b.extend(extra);
    }
    call(agent, "get_adrs_by_concept", base).await
}

struct Setup {
    env: TestEnv,
    sam: PathBuf,
}

async fn setup() -> Setup {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    env.create_concepts(&sam, &["Tax Rounding", "Invoicing", "Currency"])
        .await;
    Setup { env, sam }
}

#[tokio::test]
async fn lookup_by_concept_ranks_the_tagged_records_first_and_marks_them() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, &sam, "a", &["Tax Rounding", "Invoicing"]).await;
    let b = create(&agent, &sam, "b", &["Currency"]).await;
    let c = create(&agent, &sam, "c", &["Tax Rounding"]).await;

    let text = by_concept(&agent, &sam, json!({ "concept": "Tax Rounding" }))
        .await
        .ok();

    // Semantic: the untagged record about the same thing is found too, after the tagged ones.
    let ids = listed_ids(&text);
    let mut first_two = ids[..2].to_vec();
    first_two.sort();
    let mut tagged = vec![a.clone(), c.clone()];
    tagged.sort();
    assert_eq!((first_two, &ids[2..]), (tagged, &[b.clone()][..]), "{text}");
    // Each line shows the record's status, title and relevance, and whether it is tagged.
    let line = |id: &str| {
        text.lines()
            .find(|l| l.starts_with(&format!("- `{id}`")))
            .unwrap_or_else(|| panic!("no line for {id} in {text}"))
            .to_owned()
    };
    assert!(line(&a).starts_with(&format!("- `{a}` · pending · Title of a · relevance ")), "{text}");
    assert!(line(&a).ends_with(" · tagged"), "{text}");
    assert!(!line(&b).ends_with(" · tagged"), "{text}");
    // Under each line, the part of the record that matched.
    assert!(text.contains("  Problem statement: ") || text.contains("  Decisions taken: "), "{text}");
}

#[tokio::test]
async fn an_unknown_concept_is_an_error_naming_the_known_concepts() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    create(&agent, &sam, "a", &["Tax Rounding", "Invoicing"]).await;

    let err = by_concept(&agent, &sam, json!({ "concept": "Rounding Mode" }))
        .await
        .err();

    assert!(err.contains("Rounding Mode"), "{err}");
    assert!(
        err.contains("Invoicing") && err.contains("Tax Rounding"),
        "{err}"
    );
    // Free-text search is the way to look for an idea that is not a Concept.
    assert!(err.contains("search_adrs"), "{err}");
}

async fn add_aliases(
    agent: &Conn,
    repo: &PathBuf,
    concept: &str,
    aliases: &[&str],
) -> common::ToolOutput {
    call(
        agent,
        "add_aliases",
        json!({ "repo_path": repo, "concept": concept, "aliases": aliases }),
    )
    .await
}

/// The `get_concepts` line for `concept`.
async fn concept_line(agent: &Conn, repo: &PathBuf, concept: &str) -> String {
    let text = call(agent, "get_concepts", json!({ "repo_path": repo }))
        .await
        .ok();
    text.lines()
        .find(|l| l.strip_prefix("- ").is_some_and(|r| r.starts_with(concept)))
        .unwrap_or_else(|| panic!("no {concept} line in: {text}"))
        .to_owned()
}

#[tokio::test]
async fn an_alias_finds_the_same_records_ignoring_case_and_spaces() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, &sam, "a", &["Tax Rounding"]).await;
    create(&agent, &sam, "b", &["Invoicing"]).await;

    add_aliases(
        &agent,
        &sam,
        "  tax ROUNDING ",
        &["Rounding Mode", "Cent Rounding"],
    )
    .await
    .ok();

    assert_eq!(
        concept_line(&agent, &sam, "Tax Rounding").await,
        "- Tax Rounding (aliases: Rounding Mode, Cent Rounding)"
    );
    let text = by_concept(&agent, &sam, json!({ "concept": "  rounding MODE " }))
        .await
        .ok();
    assert_eq!(listed_ids(&text)[0], a, "{text}");
    assert!(text.starts_with("Decision Records about Tax Rounding in"), "{text}");
}

#[tokio::test]
async fn an_alias_owned_by_another_concept_is_refused_naming_the_owner() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    create(&agent, &sam, "a", &["Tax Rounding", "Invoicing"]).await;
    add_aliases(&agent, &sam, "Invoicing", &["Billing"])
        .await
        .ok();

    // Another Concept's Alias, in any case; nothing in the batch is added.
    let err = add_aliases(
        &agent,
        &sam,
        "Tax Rounding",
        &["Cent Rounding", " BILLING "],
    )
    .await
    .err();
    assert!(
        err.contains("Invoicing") && err.to_lowercase().contains("billing"),
        "{err}"
    );

    // Another Concept's own name is taken too: one name never means two things.
    let err = add_aliases(&agent, &sam, "Tax Rounding", &["invoicing"])
        .await
        .err();
    assert!(err.contains("Invoicing"), "{err}");

    assert_eq!(
        concept_line(&agent, &sam, "Tax Rounding").await,
        "- Tax Rounding"
    );
    assert_eq!(
        concept_line(&agent, &sam, "Invoicing").await,
        "- Invoicing (aliases: Billing)"
    );
}

#[tokio::test]
async fn adding_an_alias_the_concept_already_has_succeeds_quietly() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    create(&agent, &sam, "a", &["Tax Rounding"]).await;
    add_aliases(&agent, &sam, "Tax Rounding", &["Rounding Mode"])
        .await
        .ok();

    // A retry, in another case, alongside the Concept's own name and a new Alias.
    add_aliases(
        &agent,
        &sam,
        "Tax Rounding",
        &[
            " rounding mode",
            "TAX ROUNDING",
            "Cent Rounding",
            "cent  rounding",
        ],
    )
    .await
    .ok();

    assert_eq!(
        concept_line(&agent, &sam, "Tax Rounding").await,
        "- Tax Rounding (aliases: Rounding Mode, Cent Rounding)"
    );
}

#[tokio::test]
async fn default_results_are_pending_and_accepted_and_flags_widen_them() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let old = create(&agent, &sam, "old", &["Tax Rounding"]).await;
    let accepted = create(&agent, &sam, "accepted", &["Tax Rounding"]).await;
    let rejected = create(&agent, &sam, "rejected", &["Tax Rounding"]).await;
    let mut args = adr_args(&sam, "pending", &["Tax Rounding"]);
    args["supersedes"] = json!([old]);
    let text = call(&agent, "create_adr", args).await.ok();
    let pending = text
        .lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .expect("ID line")
        .trim()
        .to_owned();
    env.set_status(&accepted, "accepted").await;
    env.set_status(&rejected, "rejected").await;

    let ids = |flags: Value| {
        let agent = &agent;
        let sam = &sam;
        async move {
            let mut args = json!({ "concept": "Tax Rounding" });
            if let (Value::Object(a), Value::Object(f)) = (&mut args, flags) {
                a.extend(f);
            }
            listed_ids(&by_concept(agent, sam, args).await.ok())
        }
    };

    assert_eq!(ids(json!({})).await, [accepted.clone(), pending.clone()]);
    assert_eq!(
        ids(json!({ "include_rejected": true })).await,
        [accepted.clone(), rejected.clone(), pending.clone()]
    );
    assert_eq!(
        ids(json!({ "include_superseded": true })).await,
        [old.clone(), accepted.clone(), pending.clone()]
    );
    assert_eq!(
        ids(json!({ "include_rejected": true, "include_superseded": true })).await,
        [old, accepted, rejected, pending]
    );
}

#[tokio::test]
async fn a_concept_with_only_hidden_records_says_so_and_names_the_flags() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let rejected = create(&agent, &sam, "rejected", &["Tax Rounding"]).await;
    env.set_status(&rejected, "rejected").await;

    let text = by_concept(&agent, &sam, json!({ "concept": "Tax Rounding" }))
        .await
        .ok();

    assert!(listed_ids(&text).is_empty(), "{text}");
    assert!(
        text.contains("include_rejected") && text.contains("include_superseded"),
        "{text}"
    );
}
