//! The `concepts` collection and the shared namespace of Concept names and Aliases, through
//! the MCP tool interface (Specs and Concepts ticket 01).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call};
use mongodb::{
    Database, IndexModel,
    bson::{DateTime, Document, doc, oid::ObjectId},
    options::{Collation, CollationStrength, IndexOptions},
};
use rmcp::{RoleClient, service::RunningService};
use serde_json::json;

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

type Conn = RunningService<RoleClient, Agent>;

/// Writes the Local DB an earlier version left behind: the Project linked and its Concepts in
/// `glossary`, without `keys`, guarded by the old case-insensitive index on the name.
async fn seed_glossary(db: Database, concepts: &[(&str, &[&str])]) {
    let project_id = ObjectId::new();
    db.collection::<Document>("projects")
        .insert_one(
            doc! { "_id": project_id, "identifier": PROJECT, "created_at": DateTime::now() },
        )
        .await
        .expect("link project");
    let glossary = db.collection::<Document>("glossary");
    glossary
        .create_index(
            IndexModel::builder()
                .keys(doc! { "project_id": 1, "concept": 1 })
                .options(
                    IndexOptions::builder()
                        .unique(true)
                        .collation(
                            Collation::builder()
                                .locale("en")
                                .strength(CollationStrength::Secondary)
                                .build(),
                        )
                        .build(),
                )
                .build(),
        )
        .await
        .expect("old glossary index");
    for (name, aliases) in concepts {
        let now = DateTime::now();
        glossary
            .insert_one(doc! {
                "project_id": project_id,
                "concept": *name,
                "aliases": aliases.to_vec(),
                "created_by": "old@example.com",
                "created_at": now,
                "updated_at": now,
            })
            .await
            .expect("seed concept");
    }
}

async fn concepts_text(agent: &Conn, repo: &PathBuf) -> String {
    call(agent, "get_concepts", json!({ "repo_path": repo }))
        .await
        .ok()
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

#[tokio::test]
async fn an_old_glossary_is_readable_as_concepts_after_startup() {
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(
            db,
            &[("Tax Rounding", &["Rounding Mode"]), ("Invoicing", &[])],
        )
        .await;
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    let text = concepts_text(&agent, &sam).await;

    assert!(text.contains("- Invoicing\n"), "{text}");
    assert!(
        text.contains("- Tax Rounding (aliases: Rounding Mode)\n"),
        "{text}"
    );
}

/// Concept `concept`'s Aliases as `get_concepts` lists them.
fn aliases_of(text: &str, concept: &str) -> Vec<String> {
    let line = text
        .lines()
        .find_map(|l| l.strip_prefix(&format!("- {concept}")))
        .unwrap_or_else(|| panic!("no {concept} line in: {text}"));
    line.trim()
        .strip_prefix("(aliases: ")
        .and_then(|r| r.strip_suffix(')'))
        .map(|r| r.split(", ").map(str::to_owned).collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn two_writers_cannot_both_claim_the_same_alias() {
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(db, &[("Tax Rounding", &[]), ("Invoicing", &[])]).await;
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let (one, two) = (env.connect().await, env.connect().await);

    let names: Vec<String> = (0..20).map(|i| format!("Shared Name {i}")).collect();
    let races = names.iter().map(|name| {
        let (one, two, sam) = (&one, &two, &sam);
        let lower = name.to_lowercase();
        async move {
            let (mine, theirs) = ([name.as_str()], [lower.as_str()]);
            tokio::join!(
                add_aliases(one, sam, "Tax Rounding", &mine),
                add_aliases(two, sam, "Invoicing", &theirs),
            )
        }
    });
    let outcomes = futures_util::future::join_all(races).await;

    for (name, (a, b)) in names.iter().zip(outcomes) {
        assert!(
            a.is_error != b.is_error,
            "exactly one claim of {name} must win: {} / {}",
            a.text,
            b.text
        );
        let loser = if a.is_error { a.text } else { b.text };
        assert!(
            loser.to_lowercase().contains(&name.to_lowercase()),
            "{loser}"
        );
    }
    let text = concepts_text(&one, &sam).await;
    let claimed = aliases_of(&text, "Tax Rounding").len() + aliases_of(&text, "Invoicing").len();
    assert_eq!(claimed, names.len(), "{text}");
}

#[tokio::test]
async fn an_old_glossary_keeps_its_namespace_after_startup() {
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(
            db,
            &[("Tax Rounding", &["Rounding Mode"]), ("Invoicing", &[])],
        )
        .await;
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    // An old Alias, in another case and spacing, is still taken.
    let err = add_aliases(&agent, &sam, "Invoicing", &["  rounding   MODE"])
        .await
        .err();
    assert!(err.contains("Tax Rounding"), "{err}");

    // And an old Concept's name resolves when tagging a record.
    let text = call(
        &agent,
        "create_adr",
        json!({
            "repo_path": sam,
            "functional_name": "line-tax",
            "title": "Round tax per line",
            "problem_statement": "Totals disagree by a cent.",
            "decisions_taken": "Round each line, then sum.",
            "affects": ["src/billing"],
            "concepts": ["rounding mode"],
        }),
    )
    .await
    .ok();
    assert!(text.contains("Tax Rounding"), "{text}");
    assert_eq!(
        aliases_of(&concepts_text(&agent, &sam).await, "Invoicing"),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn concepts_that_already_collide_are_reported_not_fatal() {
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(
            db,
            &[("Tax Rounding", &["Billing"]), ("Invoicing", &["billing"])],
        )
        .await;
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    let text = concepts_text(&agent, &sam).await;

    assert_eq!(aliases_of(&text, "Tax Rounding"), ["Billing"], "{text}");
    assert_eq!(aliases_of(&text, "Invoicing"), ["billing"], "{text}");
    // The server keeps serving its other tools.
    add_aliases(&agent, &sam, "Invoicing", &["Invoices"])
        .await
        .ok();
}

#[tokio::test]
async fn concept_names_and_aliases_are_at_most_100_characters() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;
    let adr = |concept: &str| {
        json!({
            "repo_path": sam,
            "functional_name": "a",
            "title": "T",
            "problem_statement": "P",
            "decisions_taken": "D",
            "affects": ["src"],
            "concepts": [concept],
        })
    };
    // Counted after normalization: outer and repeated inner spaces don't count.
    let hundred = format!("  {}  {} ", "a".repeat(49), "b".repeat(50));
    let long = "c".repeat(101);

    let err = call(&agent, "create_adr", adr(&long)).await.err();
    assert!(err.contains("100"), "{err}");
    call(&agent, "create_adr", adr(&hundred)).await.ok();

    let name = format!("{} {}", "a".repeat(49), "b".repeat(50));
    let err = add_aliases(&agent, &sam, &name, &["Short", &long])
        .await
        .err();
    assert!(err.contains("100"), "{err}");
    add_aliases(&agent, &sam, &name, &[&"d".repeat(100)])
        .await
        .ok();
    assert_eq!(
        aliases_of(&concepts_text(&agent, &sam).await, &name),
        ["d".repeat(100)]
    );
}

#[tokio::test]
async fn a_concept_has_at_most_50_aliases() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;
    call(
        &agent,
        "create_adr",
        json!({
            "repo_path": sam,
            "functional_name": "a",
            "title": "T",
            "problem_statement": "P",
            "decisions_taken": "D",
            "affects": ["src"],
            "concepts": ["Tax Rounding"],
        }),
    )
    .await
    .ok();
    let names: Vec<String> = (0..51).map(|i| format!("Name {i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();

    let err = add_aliases(&agent, &sam, "Tax Rounding", &refs).await.err();
    assert!(err.contains("50"), "{err}");
    add_aliases(&agent, &sam, "Tax Rounding", &refs[..49])
        .await
        .ok();
    // The 50th fits; one more batch of two would not, and nothing of it is added.
    let err = add_aliases(&agent, &sam, "Tax Rounding", &refs[49..])
        .await
        .err();
    assert!(err.contains("50"), "{err}");
    add_aliases(&agent, &sam, "Tax Rounding", &refs[49..50])
        .await
        .ok();

    let aliases = aliases_of(&concepts_text(&agent, &sam).await, "Tax Rounding");
    assert_eq!(aliases.len(), 50);
    assert!(!aliases.contains(&"Name 50".to_owned()));
}

#[tokio::test]
async fn adding_aliases_records_who_and_when() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let kim = env.repo(Some(ORIGIN), Some("kim@example.com"));
    let agent = env.connect().await;
    call(
        &agent,
        "create_adr",
        json!({
            "repo_path": sam,
            "functional_name": "a",
            "title": "T",
            "problem_statement": "P",
            "decisions_taken": "D",
            "affects": ["src"],
            "concepts": ["Tax Rounding"],
        }),
    )
    .await
    .ok();
    let created = env.concept_doc("Tax Rounding").await;
    assert_eq!(created.get_str("created_by").ok(), Some("sam@example.com"));
    assert_eq!(created.get_str("updated_by").ok(), Some("sam@example.com"));

    add_aliases(&agent, &kim, "Tax Rounding", &["Rounding Mode"])
        .await
        .ok();

    let updated = env.concept_doc("Tax Rounding").await;
    assert_eq!(updated.get_str("created_by").ok(), Some("sam@example.com"));
    assert_eq!(updated.get_str("updated_by").ok(), Some("kim@example.com"));
    assert!(
        updated.get_datetime("updated_at").expect("updated_at")
            > created.get_datetime("updated_at").expect("updated_at")
    );
}
