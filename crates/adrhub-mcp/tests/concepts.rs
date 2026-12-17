//! The `concepts` collection and the shared namespace of Concept names and Aliases, through
//! the MCP tool interface (Specs and Concepts ticket 01).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call, with_spec};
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
    mongo_only!();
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
    mongo_only!();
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
    mongo_only!();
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
        with_spec(
            &agent,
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
        .await,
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
    mongo_only!();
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
async fn an_alias_taken_by_another_concept_is_refused_while_old_collisions_remain() {
    mongo_only!();
    // The old collision on `Billing` keeps the unique index from being built.
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(
            db,
            &[
                ("Tax Rounding", &["Billing", "Rounding Mode"]),
                ("Invoicing", &["billing"]),
            ],
        )
        .await;
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    let err = add_aliases(&agent, &sam, "Invoicing", &["Invoices", "rounding mode"])
        .await
        .err();

    assert!(err.contains("Tax Rounding"), "{err}");
    let text = concepts_text(&agent, &sam).await;
    assert_eq!(aliases_of(&text, "Invoicing"), ["billing"], "{text}");
}

/// Writes Concepts straight into `concepts`, as this version stores them (with `keys`), for
/// the Project `seed_glossary` linked.
async fn seed_concepts(db: &Database, concepts: &[(&str, &[&str])]) {
    let project = db
        .collection::<Document>("projects")
        .find_one(doc! { "identifier": PROJECT })
        .await
        .expect("read project")
        .expect("project linked");
    let project_id = project.get_object_id("_id").expect("project _id");
    for (name, aliases) in concepts {
        let now = DateTime::now();
        let keys: Vec<String> = std::iter::once(*name)
            .chain(aliases.iter().copied())
            .map(str::to_lowercase)
            .collect();
        db.collection::<Document>("concepts")
            .insert_one(doc! {
                "project_id": project_id,
                "concept": *name,
                "aliases": aliases.to_vec(),
                "keys": keys,
                "created_by": "new@example.com",
                "updated_by": "new@example.com",
                "created_at": now,
                "updated_at": now,
                "pushed_at": now,
            })
            .await
            .expect("seed concept");
    }
}

#[tokio::test]
async fn an_old_glossary_left_beside_concepts_is_merged_into_them() {
    mongo_only!();
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(
            db.clone(),
            &[
                // Same Concept, other case and spacing: its Aliases are added.
                ("tax  rounding", &["Rounding Mode", "tax"]),
                // `billing` is Invoicing's: skipped, the rest kept.
                ("Payroll", &["billing", "Wages"]),
                ("Refunds", &[]),
                // Already an Alias of Invoicing: cannot be its own Concept.
                ("invoices", &["Bills"]),
            ],
        )
        .await;
        seed_concepts(
            &db,
            &[
                ("Tax Rounding", &["Tax"]),
                ("Invoicing", &["Billing", "Invoices"]),
            ],
        )
        .await;
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    let text = concepts_text(&agent, &sam).await;

    assert_eq!(
        aliases_of(&text, "Tax Rounding"),
        ["Tax", "Rounding Mode"],
        "{text}"
    );
    assert_eq!(aliases_of(&text, "Payroll"), ["Wages"], "{text}");
    assert_eq!(aliases_of(&text, "Refunds"), Vec::<String>::new(), "{text}");
    assert_eq!(
        aliases_of(&text, "Invoicing"),
        ["Billing", "Invoices"],
        "{text}"
    );
    assert!(!text.contains("Bills"), "{text}");
    assert_eq!(text.matches("\n- ").count(), 4, "{text}");
    // The merged Tax Rounding is news to the hub.
    let merged = env.concept_doc("Tax Rounding").await;
    assert_eq!(merged.get("pushed_at"), Some(&mongodb::bson::Bson::Null));
    // The old collection is gone, so the merge is not repeated.
    let names = env
        .raw_db()
        .list_collection_names()
        .await
        .expect("collections");
    assert!(!names.contains(&"glossary".to_owned()), "{names:?}");
    // The namespace holds across both: a merged Alias is taken.
    let err = add_aliases(&agent, &sam, "Refunds", &["wages"]).await.err();
    assert!(err.contains("Payroll"), "{err}");
}

fn name_index() -> Document {
    doc! { "project_id": 1, "concept": 1 }
}

fn keys_index() -> Document {
    doc! { "project_id": 1, "keys": 1 }
}

#[tokio::test]
async fn the_old_name_index_is_replaced_once_the_keys_index_is_built() {
    mongo_only!();
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(db, &[("Tax Rounding", &["Rounding Mode"])]).await;
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;
    concepts_text(&agent, &sam).await;

    let indexes = env.index_keys("concepts").await;

    assert!(indexes.contains(&keys_index()), "{indexes:?}");
    assert!(!indexes.contains(&name_index()), "{indexes:?}");
}

#[tokio::test]
async fn the_old_name_index_stays_while_old_collisions_keep_the_keys_index_out() {
    mongo_only!();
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
    concepts_text(&agent, &sam).await;

    let indexes = env.index_keys("concepts").await;

    assert!(!indexes.contains(&keys_index()), "{indexes:?}");
    assert!(indexes.contains(&name_index()), "{indexes:?}");
}

#[tokio::test]
async fn a_name_index_without_the_old_collation_is_not_dropped() {
    mongo_only!();
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(db.clone(), &[("Tax Rounding", &[])]).await;
        db.collection::<Document>("glossary")
            .drop_index("project_id_1_concept_1")
            .await
            .expect("drop old index");
        db.collection::<Document>("glossary")
            .create_index(IndexModel::builder().keys(name_index()).build())
            .await
            .expect("plain name index");
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;
    concepts_text(&agent, &sam).await;

    let indexes = env.index_keys("concepts").await;

    assert!(indexes.contains(&keys_index()), "{indexes:?}");
    assert!(indexes.contains(&name_index()), "{indexes:?}");
}

#[tokio::test]
async fn a_local_db_that_cannot_be_readied_still_serves_reads() {
    mongo_only!();
    let mut env = TestEnv::seeded(|db| async move {
        seed_glossary(db.clone(), &[("Tax Rounding", &["Rounding Mode"])]).await;
        // Something this version cannot prepare: indexes cannot be built on a view.
        db.create_collection("specs")
            .view_on("adrs".to_owned())
            .pipeline(Vec::<Document>::new())
            .await
            .expect("specs view");
    })
    .await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    let text = concepts_text(&agent, &sam).await;
    assert!(
        text.contains("- Tax Rounding (aliases: Rounding Mode)\n"),
        "{text}"
    );

    let err = call(
        &agent,
        "create_concept",
        json!({ "repo_path": sam, "concept": "Invoicing" }),
    )
    .await
    .err();
    assert!(err.contains("could not be readied"), "{err}");
    assert!(!concepts_text(&agent, &sam).await.contains("Invoicing"));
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
    let err = call(
        &agent,
        "create_concept",
        json!({ "repo_path": sam, "concept": long }),
    )
    .await
    .err();
    assert!(err.contains("100"), "{err}");
    env.create_concepts(&sam, &[&hundred]).await;
    call(&agent, "create_adr", with_spec(&agent, adr(&hundred)).await)
        .await
        .ok();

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
    env.create_concepts(&sam, &["Tax Rounding"]).await;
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
    env.create_concepts(&sam, &["Tax Rounding"]).await;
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

async fn create_concept(
    agent: &Conn,
    repo: &PathBuf,
    concept: &str,
    aliases: &[&str],
) -> common::ToolOutput {
    call(
        agent,
        "create_concept",
        json!({ "repo_path": repo, "concept": concept, "aliases": aliases }),
    )
    .await
}

#[tokio::test]
async fn an_agent_creates_a_concept_with_aliases() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;

    let text = create_concept(&agent, &sam, "  Tax   Rounding ", &["Rounding Mode"])
        .await
        .ok();

    assert!(text.contains("Tax Rounding"), "{text}");
    assert!(text.contains("Rounding Mode"), "{text}");
    assert_eq!(
        aliases_of(&concepts_text(&agent, &sam).await, "Tax Rounding"),
        ["Rounding Mode"]
    );
    let doc = env.concept_doc("Tax Rounding").await;
    assert_eq!(doc.get_str("created_by").ok(), Some("sam@example.com"));
}

#[tokio::test]
async fn a_name_that_is_already_a_concept_in_any_case_is_refused() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;
    create_concept(&agent, &sam, "Tax Rounding", &[]).await.ok();

    let err = create_concept(&agent, &sam, " tax   ROUNDING", &["Line Rounding"])
        .await
        .err();

    assert!(err.contains("already the Concept `Tax Rounding`"), "{err}");
    let text = concepts_text(&agent, &sam).await;
    assert_eq!(aliases_of(&text, "Tax Rounding"), Vec::<String>::new());
    assert!(!text.to_lowercase().contains("line rounding"), "{text}");
}

#[tokio::test]
async fn a_name_that_is_another_concepts_alias_is_refused() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;
    create_concept(&agent, &sam, "Tax Rounding", &["Rounding Mode"])
        .await
        .ok();

    let err = create_concept(&agent, &sam, "rounding mode", &[])
        .await
        .err();

    assert!(err.contains("`Tax Rounding`"), "{err}");
    assert!(err.contains("nothing was created"), "{err}");
    assert!(
        !concepts_text(&agent, &sam)
            .await
            .contains("- rounding mode")
    );
}

#[tokio::test]
async fn an_alias_that_is_another_concepts_name_or_alias_is_refused() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;
    create_concept(&agent, &sam, "Tax Rounding", &["Rounding Mode"])
        .await
        .ok();

    let by_name = create_concept(&agent, &sam, "Invoicing", &["Bills", "tax rounding"])
        .await
        .err();
    let by_alias = create_concept(&agent, &sam, "Invoicing", &["ROUNDING mode"])
        .await
        .err();

    assert!(by_name.contains("`Tax Rounding`"), "{by_name}");
    assert!(by_alias.contains("`Tax Rounding`"), "{by_alias}");
    let text = concepts_text(&agent, &sam).await;
    assert!(!text.contains("Invoicing"), "{text}");
    // Bills was not claimed by the refused call.
    create_concept(&agent, &sam, "Bills", &[]).await.ok();
}

#[tokio::test]
async fn creating_a_concept_enforces_the_limits() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let agent = env.connect().await;
    let long = "c".repeat(101);
    let names: Vec<String> = (0..51).map(|i| format!("Name {i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();

    assert!(
        create_concept(&agent, &sam, "   ", &[])
            .await
            .err()
            .contains("blank")
    );
    assert!(
        create_concept(&agent, &sam, &long, &[])
            .await
            .err()
            .contains("100")
    );
    let err = create_concept(&agent, &sam, "Tax", &["Ok", &long])
        .await
        .err();
    assert!(err.contains("100"), "{err}");
    let err = create_concept(&agent, &sam, "Tax", &refs).await.err();
    assert!(err.contains("50"), "{err}");
    assert!(concepts_text(&agent, &sam).await.contains("No Concepts"));

    // Repeats of the name or of each other don't count against the limit.
    let mut fifty = refs[..50].to_vec();
    fifty.extend(["tax", "name 0"]);
    create_concept(&agent, &sam, "Tax", &fifty).await.ok();
    assert_eq!(
        aliases_of(&concepts_text(&agent, &sam).await, "Tax").len(),
        50
    );
}

#[tokio::test]
async fn two_agents_cannot_both_create_the_same_concept() {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let (one, two) = (env.connect().await, env.connect().await);

    for i in 0..10 {
        let name = format!("Concept {i}");
        let lower = name.to_lowercase();
        let (a, b) = tokio::join!(
            create_concept(&one, &sam, &name, &[]),
            create_concept(&two, &sam, &lower, &[]),
        );
        assert!(a.is_error != b.is_error, "{} / {}", a.text, b.text);
        let loser = if a.is_error { a.text } else { b.text };
        assert!(loser.contains("already the Concept"), "{loser}");
    }
}
