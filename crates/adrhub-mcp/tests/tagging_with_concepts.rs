//! Tagging Decision Records with Concepts: create_adr accepts only existing Concepts (by name
//! or Alias) and refuses unknown tags; import_adr_file still adds them (MCP ADR 0007), through
//! the MCP tool interface.

mod common;

use std::path::{Path, PathBuf};

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

fn adr_args(repo: &Path, concepts: &[&str]) -> Value {
    json!({
        "repo_path": repo,
        "functional_name": "round-tax-per-line",
        "title": "Round tax per line",
        "problem_statement": "Invoice totals disagree with the tax authority by a cent.",
        "decisions_taken": "Round tax on each line, then sum.",
        "affects": ["src/billing/tax"],
        "concepts": concepts,
    })
}

async fn setup() -> (TestEnv, PathBuf) {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    (env, repo)
}

async fn concept(
    agent: &RunningService<RoleClient, Agent>,
    repo: &Path,
    name: &str,
    aliases: &[&str],
) {
    call(
        agent,
        "create_concept",
        json!({ "repo_path": repo, "concept": name, "aliases": aliases }),
    )
    .await
    .ok();
}

async fn records(agent: &RunningService<RoleClient, Agent>, repo: &Path) -> String {
    call(agent, "list_adrs", json!({ "repo_path": repo }))
        .await
        .ok()
}

#[tokio::test]
async fn an_unknown_tag_is_refused_naming_the_closest_concepts_and_nothing_is_written() {
    let (env, repo) = setup().await;
    let agent = env.connect().await;
    concept(&agent, &repo, "Tax Rounding", &[]).await;
    concept(&agent, &repo, "Invoice", &["Bill"]).await;
    let before = call(&agent, "get_concepts", json!({ "repo_path": repo }))
        .await
        .ok();

    let err = call(
        &agent,
        "create_adr",
        with_spec(&agent, adr_args(&repo, &["tax-rounding"])).await,
    )
    .await
    .err();

    assert!(err.contains("`tax-rounding`"), "{err}");
    assert!(err.contains("`Tax Rounding`"), "close match: {err}");
    assert!(!err.contains("`Invoice`"), "not close: {err}");
    assert!(err.contains("create_concept"), "{err}");
    let after = call(&agent, "get_concepts", json!({ "repo_path": repo }))
        .await
        .ok();
    assert_eq!(before, after, "no Concept added");
    assert!(!records(&agent, &repo).await.contains("_ADR_"), "no record");
}

#[tokio::test]
async fn every_unknown_tag_is_listed_even_when_others_are_known() {
    let (env, repo) = setup().await;
    let agent = env.connect().await;
    concept(&agent, &repo, "Invoice", &[]).await;

    let err = call(
        &agent,
        "create_adr",
        with_spec(
            &agent,
            adr_args(&repo, &["Invoice", "Ledger", "  Payment   Terms "]),
        )
        .await,
    )
    .await
    .err();

    assert!(err.contains("`Ledger`"), "{err}");
    assert!(err.contains("`Payment Terms`"), "{err}");
    assert!(err.contains("No existing Concept is close"), "{err}");
    assert!(!records(&agent, &repo).await.contains("_ADR_"), "no record");
}

#[tokio::test]
async fn at_most_five_close_concepts_are_named_closest_first() {
    let (env, repo) = setup().await;
    let agent = env.connect().await;
    let names = [
        "Sales Tax",
        "Tax Rate",
        "Tax Rule",
        "Tax Code",
        "Tax Zone",
        "Taxes",
    ];
    for name in names {
        concept(&agent, &repo, name, &[]).await;
    }

    let err = call(
        &agent,
        "create_adr",
        with_spec(&agent, adr_args(&repo, &["tax"])).await,
    )
    .await
    .err();

    let named: Vec<&str> = names
        .into_iter()
        .filter(|n| err.contains(&format!("`{n}`")))
        .collect();
    assert_eq!(named.len(), 5, "{err}");
    assert!(named.contains(&"Taxes"), "closest kept: {err}");
    assert!(!named.contains(&"Sales Tax"), "farthest dropped: {err}");
}

#[tokio::test]
async fn an_alias_close_to_the_tag_names_its_concept() {
    let (env, repo) = setup().await;
    let agent = env.connect().await;
    concept(&agent, &repo, "Invoice", &["Billing Document"]).await;

    let err = call(
        &agent,
        "create_adr",
        with_spec(&agent, adr_args(&repo, &["billing-documents"])).await,
    )
    .await
    .err();

    assert!(err.contains("`Invoice`"), "{err}");
}

#[tokio::test]
async fn an_alias_tag_is_stored_as_its_concepts_name_once() {
    let (env, repo) = setup().await;
    let agent = env.connect().await;
    concept(&agent, &repo, "Tax Rounding", &["Rounding Rule"]).await;

    let text = call(
        &agent,
        "create_adr",
        with_spec(&agent, adr_args(&repo, &["rounding rule", "TAX ROUNDING"])).await,
    )
    .await
    .ok();

    let line = text
        .lines()
        .find(|l| l.starts_with("**Concepts:**"))
        .unwrap_or_else(|| panic!("no Concepts line: {text}"));
    assert_eq!(line.trim(), "**Concepts:** Tax Rounding", "{text}");
    let found = call(
        &agent,
        "get_adrs_by_concept",
        json!({ "repo_path": repo, "concept": "Rounding Rule" }),
    )
    .await
    .ok();
    assert!(found.contains("Round tax per line"), "{found}");
}

#[tokio::test]
async fn importing_an_adr_file_still_adds_unknown_tags_as_concepts() {
    let (env, repo) = setup().await;
    let file = "docs/adr/0001-use-postgres.md";
    std::fs::create_dir_all(repo.join("docs/adr")).unwrap();
    std::fs::write(repo.join(file), "title: Use Postgres\n").unwrap();
    let agent = env.connect().await;

    let mut args = with_spec(&agent, adr_args(&repo, &["Storage"])).await;
    args["file"] = json!(file);
    args["reason"] = json!("Still the team's decision");
    args["status"] = json!("accepted");
    call(&agent, "import_adr_file", args).await.ok();

    let concepts = call(&agent, "get_concepts", json!({ "repo_path": repo }))
        .await
        .ok();
    assert!(concepts.contains("Storage"), "{concepts}");
}
