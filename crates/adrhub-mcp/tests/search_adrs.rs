//! Semantic Search with `search_adrs`, through the MCP tool interface. The server runs the
//! deterministic stand-in models (`SearchSettings::for_tests`), so these tests check the
//! hybrid pipeline's plumbing (indexing, fusion, reranking, statuses, limits, rendering); the
//! real models' grasp of meaning is checked by `search::models`' ignored test.

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/shop";
const ORIGIN: &str = "git@github.com:acme/shop.git";

type Conn = RunningService<RoleClient, Agent>;

async fn create(agent: &Conn, repo: &PathBuf, name: &str, title: &str, decision: &str) -> String {
    let args = json!({
        "repo_path": repo,
        "functional_name": name,
        "title": title,
        "problem_statement": format!("We needed to decide: {title}."),
        "decisions_taken": decision,
        "affects": ["src"],
        "concepts": ["Storefront"],
    });
    let text = call(agent, "create_adr", with_spec(agent, args).await).await.ok();
    text.lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .unwrap_or_else(|| panic!("no ID line in: {text}"))
        .trim()
        .to_owned()
}

fn listed_ids(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("- `"))
        .filter_map(|l| l.split('`').next())
        .map(str::to_owned)
        .collect()
}

async fn search(agent: &Conn, repo: &PathBuf, args: Value) -> common::ToolOutput {
    let mut base = json!({ "repo_path": repo });
    if let (Value::Object(b), Value::Object(extra)) = (&mut base, args) {
        b.extend(extra);
    }
    call(agent, "search_adrs", base).await
}

struct Setup {
    env: TestEnv,
    repo: PathBuf,
    retry: String,
    logo: String,
    cache: String,
}

async fn setup() -> (Setup, Conn) {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    env.create_concepts(&repo, &["Storefront"]).await;
    let agent = env.connect().await;
    let retry = create(
        &agent,
        &repo,
        "payment_retries",
        "Retry failed card payments",
        "Retry a failed charge up to three times with the same idempotency key.",
    )
    .await;
    let logo = create(&agent, &repo, "logo", "Use the blue logo", "Ship the blue logo everywhere.")
        .await;
    let cache = create(
        &agent,
        &repo,
        "product_cache",
        "Cache product pages",
        "Cache rendered product pages for five minutes.",
    )
    .await;
    (Setup { env, repo, retry, logo, cache }, agent)
}

#[tokio::test]
async fn the_most_relevant_record_comes_first_with_its_relevance_and_the_part_that_matched() {
    let (Setup { env: _env, repo, retry, .. }, agent) = setup().await;

    let text = search(&agent, &repo, json!({ "query": "idempotency key for a failed charge" }))
        .await
        .ok();

    assert_eq!(listed_ids(&text)[0], retry, "{text}");
    let first = text.lines().find(|l| l.starts_with("- `")).unwrap();
    assert!(
        first.starts_with(&format!("- `{retry}` · pending · Retry failed card payments · relevance ")),
        "{text}"
    );
    assert!(text.contains("  Decisions taken: Retry a failed charge"), "{text}");
    assert!(text.starts_with(&format!("Decision Records in {PROJECT} most relevant to")), "{text}");
}

#[tokio::test]
async fn a_new_record_is_searchable_at_once_and_limit_caps_the_results() {
    let (Setup { env: _env, repo, cache, logo, .. }, agent) = setup().await;
    search(&agent, &repo, json!({ "query": "anything" })).await.ok();
    let fresh = create(&agent, &repo, "fonts", "Self-host the fonts", "Serve fonts ourselves.")
        .await;

    let text = search(&agent, &repo, json!({ "query": "self-host fonts", "limit": 1 }))
        .await
        .ok();
    assert_eq!(listed_ids(&text), [fresh], "{text}");

    let all = listed_ids(&search(&agent, &repo, json!({ "query": "blue logo cache" })).await.ok());
    assert!(all.contains(&cache) && all.contains(&logo), "{all:?}");
}

#[tokio::test]
async fn rejected_records_are_found_only_when_asked_for() {
    let (Setup { env, repo, retry, .. }, agent) = setup().await;
    env.set_status(&retry, "rejected").await;

    let query = json!({ "query": "retry card payments" });
    let text = search(&agent, &repo, query.clone()).await.ok();
    assert!(!listed_ids(&text).contains(&retry), "{text}");

    let mut widened = query;
    widened["include_rejected"] = json!(true);
    let text = search(&agent, &repo, widened).await.ok();
    assert_eq!(listed_ids(&text)[0], retry, "{text}");
    assert!(text.contains(&format!("- `{retry}` · rejected · ")), "{text}");
}

#[tokio::test]
async fn a_project_without_matching_records_says_so_and_names_the_flags() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    let text = search(&agent, &repo, json!({ "query": "anything at all" })).await.ok();
    assert!(listed_ids(&text).is_empty(), "{text}");
    assert!(text.contains("include_rejected") && text.contains("include_superseded"), "{text}");
}

#[tokio::test]
async fn a_blank_query_or_a_zero_limit_is_refused() {
    let (Setup { env: _env, repo, .. }, agent) = setup().await;

    let err = search(&agent, &repo, json!({ "query": "   " })).await.err();
    assert!(err.contains("query"), "{err}");
    let err = search(&agent, &repo, json!({ "query": "logo", "limit": 0 })).await.err();
    assert!(err.contains("`limit` must be at least 1"), "{err}");
}
