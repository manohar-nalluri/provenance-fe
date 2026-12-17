//! Specs: create, fetch, list, and citing them from Decision Records, through the MCP tool
//! interface (ticket 07).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

/// Worked example: first 8 hex characters of SHA-256 of "sam@example.com".
const SAM_HASH: &str = "cd25a617";

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

fn spec_args(repo: &PathBuf, functional_name: &str, title: &str, content: &str) -> Value {
    json!({
        "repo_path": repo,
        "functional_name": functional_name,
        "title": title,
        "content": content,
    })
}

/// Creates a Spec and returns its Spec ID, read from the `ID` line of the response.
async fn create_spec(
    agent: &RunningService<RoleClient, Agent>,
    repo: &PathBuf,
    functional_name: &str,
    title: &str,
) -> String {
    let text = call(
        agent,
        "create_spec",
        spec_args(repo, functional_name, title, "## Behaviour\n\nIt works."),
    )
    .await
    .ok();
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
    Setup { env, sam }
}

#[tokio::test]
async fn created_spec_gets_a_minted_id_and_can_be_fetched() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let text = call(
        &agent,
        "create_spec",
        spec_args(
            &sam,
            "Invoice Tax",
            "Invoice tax",
            "## Behaviour\n\nTax is rounded per line.",
        ),
    )
    .await
    .ok();
    let id = id_of(&text);
    assert_eq!(id, format!("{SAM_HASH}_Spec_001_invoice-tax"));

    let fetched = call(&agent, "get_spec", json!({ "repo_path": sam, "id": id }))
        .await
        .ok();
    assert!(fetched.contains("**Title:** Invoice tax"), "{fetched}");
    assert!(fetched.contains("Tax is rounded per line."), "{fetched}");
    assert!(fetched.contains(PROJECT), "{fetched}");
}

#[tokio::test]
async fn spec_numbers_count_separately_from_adrs() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let first = create_spec(&agent, &sam, "invoice-tax", "Invoice tax").await;
    let adr = call(&agent, "create_adr", adr_citing(&sam, &first))
        .await
        .ok();
    let second = create_spec(&agent, &sam, "Refunds!", "Refunds").await;

    assert_eq!(first, format!("{SAM_HASH}_Spec_001_invoice-tax"));
    assert_eq!(
        id_of(&adr),
        format!("{SAM_HASH}_ADR_001_round-tax-per-line")
    );
    assert_eq!(second, format!("{SAM_HASH}_Spec_002_refunds"));
}

#[tokio::test]
async fn unknown_spec_id_is_a_not_found_error() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let err = call(
        &agent,
        "get_spec",
        json!({ "repo_path": sam, "id": "cd25a617_Spec_009_nope" }),
    )
    .await
    .err();
    assert!(err.contains("cd25a617_Spec_009_nope"), "{err}");
    assert!(err.contains("not found"), "{err}");
}

#[tokio::test]
async fn blank_title_or_content_is_an_error_naming_the_field() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let err = call(&agent, "create_spec", spec_args(&sam, "x", "  ", "body"))
        .await
        .err();
    assert!(err.contains("`title`"), "{err}");
    let err = call(&agent, "create_spec", spec_args(&sam, "x", "T", "\n"))
        .await
        .err();
    assert!(err.contains("`content`"), "{err}");
    let err = call(&agent, "create_spec", spec_args(&sam, "!!", "T", "body"))
        .await
        .err();
    assert!(err.contains("`functional_name`"), "{err}");
}

fn adr_citing(repo: &PathBuf, spec: &str) -> Value {
    json!({
        "repo_path": repo,
        "functional_name": "round-tax-per-line",
        "title": "Round tax per line",
        "problem_statement": "Totals are off by a cent.",
        "decisions_taken": "Round each line.",
        "affects": ["src/billing"],
        "concepts": ["Tax Rounding"],
        "spec": spec,
    })
}

#[tokio::test]
async fn adr_citing_a_missing_spec_is_an_error_and_nothing_is_created() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let err = call(
        &agent,
        "create_adr",
        adr_citing(&sam, "cd25a617_Spec_001_ghost"),
    )
    .await
    .err();
    assert!(err.contains("cd25a617_Spec_001_ghost"), "{err}");

    let list = call(&agent, "list_adrs", json!({ "repo_path": sam }))
        .await
        .ok();
    assert!(list.contains("No matching Decision Records"), "{list}");
    let concepts = call(&agent, "get_concepts", json!({ "repo_path": sam }))
        .await
        .ok();
    assert!(!concepts.contains("Tax Rounding"), "{concepts}");
}

#[tokio::test]
async fn new_adr_without_a_spec_is_an_error_and_nothing_is_created() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let mut args = adr_citing(&sam, "unused");
    args.as_object_mut().unwrap().remove("spec");

    let err = call(&agent, "create_adr", args).await.err();
    assert!(err.contains("create_spec"), "{err}");

    let list = call(&agent, "list_adrs", json!({ "repo_path": sam }))
        .await
        .ok();
    assert!(list.contains("No matching Decision Records"), "{list}");
}

#[tokio::test]
async fn a_revision_may_omit_the_spec() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let spec = create_spec(&agent, &sam, "invoice-tax", "Invoice tax").await;
    let old = id_of(
        &call(&agent, "create_adr", adr_citing(&sam, &spec))
            .await
            .ok(),
    );
    let mut revision = adr_citing(&sam, "unused");
    let fields = revision.as_object_mut().unwrap();
    fields.remove("spec");
    fields.insert("supersedes".to_owned(), json!([old]));

    let text = call(&agent, "create_adr", revision).await.ok();
    assert!(text.contains(&format!("**Supersedes:** {old}")), "{text}");
}

#[tokio::test]
async fn adr_citing_an_existing_spec_shows_it() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let spec = create_spec(&agent, &sam, "invoice-tax", "Invoice tax").await;
    let text = call(&agent, "create_adr", adr_citing(&sam, &spec))
        .await
        .ok();
    assert!(text.contains(&format!("**Spec:** {spec}")), "{text}");
}

#[tokio::test]
async fn adr_cannot_cite_a_spec_from_another_project() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    env.link_project("github.com/acme/gadgets").await;
    let widgets = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let gadgets = env.repo(
        Some("https://github.com/acme/gadgets.git"),
        Some("sam@example.com"),
    );
    let agent = env.connect().await;

    let spec = create_spec(&agent, &gadgets, "invoice-tax", "Invoice tax").await;
    call(&agent, "create_adr", adr_citing(&widgets, &spec))
        .await
        .err();
}

#[tokio::test]
async fn list_specs_shows_one_line_each_newest_first() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let tax = create_spec(&agent, &sam, "invoice-tax", "Invoice tax").await;
    let refunds = create_spec(&agent, &sam, "refunds", "Refunds").await;

    let text = call(&agent, "list_specs", json!({ "repo_path": sam }))
        .await
        .ok();
    assert!(text.contains("showing 2 of 2"), "{text}");
    let refunds_at = text.find(&format!("- `{refunds}` · Refunds")).expect(&text);
    let tax_at = text.find(&format!("- `{tax}` · Invoice tax")).expect(&text);
    assert!(refunds_at < tax_at, "newest first: {text}");
}

#[tokio::test]
async fn list_specs_narrows_by_keyword_in_title_or_content() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let tax = create_spec(&agent, &sam, "invoice-tax", "Invoice tax").await;
    call(
        &agent,
        "create_spec",
        spec_args(
            &sam,
            "refunds",
            "Refunds",
            "Refunds reverse the TAX lines too.",
        ),
    )
    .await
    .ok();
    create_spec(&agent, &sam, "exports", "Exports").await;

    let text = call(
        &agent,
        "list_specs",
        json!({ "repo_path": sam, "query": "tax" }),
    )
    .await
    .ok();
    assert!(text.contains("showing 2 of 2"), "{text}");
    assert!(text.contains(&tax), "{text}");
    assert!(text.contains("Refunds"), "{text}");
    assert!(!text.contains("Exports"), "{text}");

    // Matched literally, not as a regex.
    let text = call(
        &agent,
        "list_specs",
        json!({ "repo_path": sam, "query": ".*" }),
    )
    .await
    .ok();
    assert!(text.contains("No matching Specs"), "{text}");
}

#[tokio::test]
async fn list_specs_is_capped_and_says_how_many_matched() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    for n in 0..3 {
        create_spec(&agent, &sam, &format!("spec-{n}"), &format!("Spec {n}")).await;
    }

    let text = call(
        &agent,
        "list_specs",
        json!({ "repo_path": sam, "limit": 2 }),
    )
    .await
    .ok();
    assert!(text.contains("showing 2 of 3"), "{text}");
    assert_eq!(
        text.lines().filter(|l| l.starts_with("- ")).count(),
        2,
        "{text}"
    );

    let err = call(
        &agent,
        "list_specs",
        json!({ "repo_path": sam, "limit": 0 }),
    )
    .await
    .err();
    assert!(err.contains("`limit`"), "{err}");
}
