//! The `pushed_at` marker the sync loop uses to find what the hub has not seen yet: records the
//! MCP server writes start (or become) unsent. `pushed_at` is read from the Local DB itself,
//! the sync loop's only interface (Specs and Concepts ticket 04, user stories 18–23).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call};
use mongodb::bson::{Bson, DateTime, Document, doc, oid::ObjectId};
use rmcp::{RoleClient, service::RunningService};
use serde_json::json;

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

type Conn = RunningService<RoleClient, Agent>;

async fn setup() -> (TestEnv, PathBuf) {
    let mut env = TestEnv::new().await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    env.link_project(PROJECT).await;
    (env, sam)
}

/// Asserts the stored document says the hub has not accepted it: `pushed_at` is present and
/// null, so the sync loop's `pushed_at: null` lookup finds it through the index.
fn assert_unsent(stored: &Document) {
    assert_eq!(stored.get("pushed_at"), Some(&Bson::Null), "{stored}");
}

#[tokio::test]
async fn a_created_spec_is_unsent() {
    let (env, sam) = setup().await;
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

    let stored = env.stored("specs", doc! { "title": "Billing" }).await;
    assert_unsent(&stored);
}

#[tokio::test]
async fn a_created_concept_is_unsent() {
    let (env, sam) = setup().await;
    let agent = env.connect().await;

    call(
        &agent,
        "create_concept",
        json!({ "repo_path": sam, "concept": "Tax Rounding", "aliases": ["Rounding Mode"] }),
    )
    .await
    .ok();

    let stored = env
        .stored("concepts", doc! { "concept": "Tax Rounding" })
        .await;
    assert_unsent(&stored);
}

#[tokio::test]
async fn a_created_record_and_the_concept_it_adds_are_unsent() {
    let (env, sam) = setup().await;
    let agent = env.connect().await;

    call(
        &agent,
        "create_adr",
        json!({
            "repo_path": sam,
            "functional_name": "line-tax",
            "title": "Round tax per line",
            "problem_statement": "Totals disagree by a cent.",
            "decisions_taken": "Round each line, then sum.",
            "affects": ["src/billing"],
            "concepts": ["Tax Rounding"],
        }),
    )
    .await
    .ok();

    assert_unsent(
        &env.stored("adrs", doc! { "title": "Round tax per line" })
            .await,
    );
    assert_unsent(
        &env.stored("concepts", doc! { "concept": "Tax Rounding" })
            .await,
    );
}

#[tokio::test]
async fn an_imported_record_and_the_concept_it_adds_are_unsent() {
    let (env, sam) = setup().await;
    let file = "docs/adr/0001-use-postgres.md";
    std::fs::create_dir_all(sam.join("docs/adr")).unwrap();
    std::fs::write(sam.join(file), "id: Sam-ADR-001\ntitle: Use Postgres\n").unwrap();
    let task = env.connect_as_task("task-1").await;

    call(
        &task,
        "import_adr_file",
        json!({
            "repo_path": sam,
            "file": file,
            "reason": "Still the team's decision",
            "status": "accepted",
            "functional_name": "use-postgres",
            "title": "Use Postgres",
            "problem_statement": "We need a database.",
            "decisions_taken": "Use Postgres.",
            "affects": ["src/db"],
            "concepts": ["Storage"],
        }),
    )
    .await
    .ok();

    assert_unsent(&env.stored("adrs", doc! { "title": "Use Postgres" }).await);
    assert_unsent(&env.stored("concepts", doc! { "concept": "Storage" }).await);
}

/// Creates a record tagged `concept`, which adds the Concept, then lets the sync loop push
/// everything.
async fn pushed_concept(env: &TestEnv, agent: &Conn, sam: &PathBuf, concept: &str) {
    call(
        agent,
        "create_adr",
        json!({
            "repo_path": sam,
            "functional_name": "line-tax",
            "title": "Round tax per line",
            "problem_statement": "Totals disagree by a cent.",
            "decisions_taken": "Round each line, then sum.",
            "affects": ["src/billing"],
            "concepts": [concept],
        }),
    )
    .await
    .ok();
    for collection in ["concepts", "adrs"] {
        env.mark_pushed(collection).await;
    }
}

#[tokio::test]
async fn adding_an_alias_makes_a_pushed_concept_unsent_again() {
    let (env, sam) = setup().await;
    let agent = env.connect().await;
    pushed_concept(&env, &agent, &sam, "Tax Rounding").await;

    call(
        &agent,
        "add_aliases",
        json!({ "repo_path": sam, "concept": "tax rounding", "aliases": ["Rounding Mode"] }),
    )
    .await
    .ok();

    assert_unsent(
        &env.stored("concepts", doc! { "concept": "Tax Rounding" })
            .await,
    );
}

#[tokio::test]
async fn adding_only_names_the_concept_has_leaves_it_pushed() {
    let (env, sam) = setup().await;
    let agent = env.connect().await;
    pushed_concept(&env, &agent, &sam, "Tax Rounding").await;
    let before = env
        .stored("concepts", doc! { "concept": "Tax Rounding" })
        .await;

    // Its own name in another case and spacing: nothing new to add.
    let text = call(
        &agent,
        "add_aliases",
        json!({ "repo_path": sam, "concept": "Tax Rounding", "aliases": ["  tax   ROUNDING"] }),
    )
    .await
    .ok();
    assert!(text.contains("Tax Rounding"), "{text}");

    let after = env
        .stored("concepts", doc! { "concept": "Tax Rounding" })
        .await;
    assert!(
        matches!(after.get("pushed_at"), Some(Bson::DateTime(_))),
        "{after}"
    );
    assert_eq!(after.get("pushed_at"), before.get("pushed_at"));
}

#[tokio::test]
async fn unsent_specs_concepts_and_records_are_indexed_by_project() {
    let (env, sam) = setup().await;
    // The server prepares the Local DB in the background; a tool call waits for it.
    call(
        &env.connect().await,
        "get_concepts",
        json!({ "repo_path": sam }),
    )
    .await
    .ok();

    for collection in ["specs", "concepts", "adrs"] {
        let keys = env.index_keys(collection).await;
        assert!(
            keys.contains(&doc! { "project_id": 1, "pushed_at": 1 }),
            "{collection}: {keys:?}"
        );
    }
}

/// Unsent documents of `collection`, found the way the sync loop looks for them.
async fn unsent(env: &TestEnv, collection: &str) -> Vec<Document> {
    use futures_util::TryStreamExt;
    env.raw_db()
        .collection::<Document>(collection)
        .find(doc! { "pushed_at": null })
        .await
        .expect("find unsent")
        .try_collect()
        .await
        .expect("read unsent")
}

#[tokio::test]
async fn old_records_are_unsent_and_records_from_the_hub_stay_pushed() {
    let mut env = TestEnv::seeded(|db| async move {
        let project_id = ObjectId::new();
        let now = DateTime::now();
        db.collection::<Document>("projects")
            .insert_one(doc! { "_id": project_id, "identifier": PROJECT, "created_at": now })
            .await
            .unwrap();
        // Written by an earlier version: no `pushed_at` at all.
        db.collection::<Document>("specs")
            .insert_one(doc! {
                "project_id": project_id, "spec_id": "abc_Spec_001_billing", "title": "Billing",
                "content": "Bills are correct.", "created_by": "old@example.com",
                "created_at": now, "updated_at": now,
            })
            .await
            .unwrap();
        db.collection::<Document>("concepts")
            .insert_one(doc! {
                "project_id": project_id, "concept": "Invoicing", "aliases": [],
                "keys": ["invoicing"], "created_by": "old@example.com",
                "updated_by": "old@example.com", "created_at": now, "updated_at": now,
            })
            .await
            .unwrap();
        // Received from the hub by the sync loop: already pushed.
        db.collection::<Document>("adrs")
            .insert_one(doc! {
                "project_id": project_id, "adr_id": "abc_ADR_001_invoice", "status": "accepted",
                "title": "Invoice monthly", "problem_statement": "When to bill.",
                "decisions_taken": "Monthly.", "alternate_decisions": "", "consequences": "",
                "affects": ["src/billing"], "concepts": ["Invoicing"], "rules": [],
                "spec": "abc_Spec_001_billing", "supersedes": [], "superseded_by": null,
                "created_by": "kim@example.com", "updated_by": "kim@example.com",
                "created_at": now, "updated_at": now, "pushed_at": now,
            })
            .await
            .unwrap();
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    // Every one of them still reads through the tools.
    let spec = call(
        &agent,
        "get_spec",
        json!({ "repo_path": sam, "id": "abc_Spec_001_billing" }),
    )
    .await
    .ok();
    assert!(spec.contains("Bills are correct."), "{spec}");
    let concepts = call(&agent, "get_concepts", json!({ "repo_path": sam }))
        .await
        .ok();
    assert!(concepts.contains("- Invoicing"), "{concepts}");
    let adr = call(
        &agent,
        "get_adr",
        json!({ "repo_path": sam, "id": "abc_ADR_001_invoice" }),
    )
    .await
    .ok();
    assert!(adr.contains("Invoice monthly"), "{adr}");

    // The old ones are what the sync loop will upload; the hub's own record is not.
    assert_eq!(unsent(&env, "specs").await.len(), 1);
    assert_eq!(unsent(&env, "concepts").await.len(), 1);
    assert!(unsent(&env, "adrs").await.is_empty());
}
