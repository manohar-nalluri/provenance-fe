//! Reconciliation of the repo's Spec and glossary files (ADR 0013): a Task imports them into
//! the Local DB, or leaves them out, and each decision accounts for the file.

mod common;

use std::path::{Path, PathBuf};

use adrhub_mcp::reconciliation::Outcome;
use common::{TestEnv, call};
use serde_json::json;

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";
const SPEC: &str = "# Spec: Invoice tax\n\n## User Stories\n\n1. As a buyer, I see tax per line.\n";

fn write_file(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A linked repo with a Spec Kit spec and a glossary, both under the Project's Blocked Paths.
async fn setup(env: &mut TestEnv) -> PathBuf {
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    write_file(&repo, "specs/001-invoice-tax/spec.md", SPEC);
    write_file(
        &repo,
        "CONTEXT.md",
        "# Billing\n\n**Invoice**:\nA bill sent to a buyer.\n_Avoid_: bill\n",
    );
    env.link_project(PROJECT).await;
    env.local_db()
        .await
        .set_blocked_paths(PROJECT, &["specs/".into(), "CONTEXT.md".into()])
        .await
        .unwrap();
    repo
}

/// The value of a `**Name:** value` line.
fn field(markdown: &str, name: &str) -> String {
    let prefix = format!("**{name}:** ");
    markdown
        .lines()
        .find_map(|l| l.strip_prefix(prefix.as_str()))
        .unwrap_or_else(|| panic!("no {name} line in: {markdown}"))
        .trim()
        .to_owned()
}

#[tokio::test]
async fn importing_a_spec_file_stores_its_content_under_a_minted_spec_id() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-1").await;

    let imported = call(
        &task,
        "import_spec_file",
        json!({
            "repo_path": repo,
            "file": "specs/001-invoice-tax/spec.md",
            "functional_name": "invoice-tax",
            "title": "Invoice tax",
            "reason": "The Spec behind the tax decisions",
        }),
    )
    .await
    .ok();

    let spec_id = field(&imported, "ID");
    assert!(spec_id.ends_with("_Spec_001_invoice-tax"), "{spec_id}");
    let fetched = call(&task, "get_spec", json!({"repo_path": repo, "id": spec_id}))
        .await
        .ok();
    assert!(fetched.contains(SPEC.trim()), "{fetched}");
    let log = env.local_db().await.change_log("task-1").await.unwrap();
    assert_eq!(
        (log[0].file.as_str(), log[0].outcome.clone()),
        ("specs/001-invoice-tax/spec.md", Outcome::SpecImported { spec_id })
    );
}

#[tokio::test]
async fn importing_a_spec_file_is_only_for_reconciliation_tasks() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let agent = env.connect().await;
    let err = call(
        &agent,
        "import_spec_file",
        json!({"repo_path": repo, "file": "specs/001-invoice-tax/spec.md",
               "functional_name": "invoice-tax", "title": "Invoice tax", "reason": "x"}),
    )
    .await
    .err();
    assert!(err.contains("reconciliation Tasks"), "{err}");
}

#[tokio::test]
async fn imported_and_skipped_spec_and_glossary_files_let_the_project_be_reconciled() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-1").await;
    call(
        &task,
        "import_spec_file",
        json!({"repo_path": repo, "file": "specs/001-invoice-tax/spec.md",
               "functional_name": "invoice-tax", "title": "Invoice tax", "reason": "Current Spec"}),
    )
    .await
    .ok();
    call(
        &task,
        "skip_adr_file",
        json!({"repo_path": repo, "file": "CONTEXT.md", "reason": "Empty template"}),
    )
    .await
    .ok();

    let db = env.local_db().await;
    db.mark_reconciled(&repo).await.unwrap();
    assert!(db.is_reconciled(PROJECT).await.unwrap());
}

#[tokio::test]
async fn importing_a_glossary_file_adds_new_concepts_and_merges_known_ones() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    env.create_concepts(&repo, &["Customer"]).await;
    let agent = env.connect().await;
    call(
        &agent,
        "add_aliases",
        json!({"repo_path": repo, "concept": "Customer", "aliases": ["Buyer"]}),
    )
    .await
    .ok();
    call(
        &agent,
        "create_concept",
        json!({"repo_path": repo, "concept": "Payment", "aliases": ["Charge"]}),
    )
    .await
    .ok();
    let task = env.connect_as_task("task-1").await;

    let text = call(
        &task,
        "import_glossary_file",
        json!({
            "repo_path": repo,
            "file": "CONTEXT.md",
            "reason": "The team's billing vocabulary",
            "concepts": [
                {"concept": "Invoice", "aliases": ["Bill", "charge"]},
                {"concept": "buyer", "aliases": ["Client"]},
            ],
        }),
    )
    .await
    .ok();

    let concepts = call(&agent, "get_concepts", json!({"repo_path": repo}))
        .await
        .ok();
    assert!(concepts.contains("- Invoice (aliases: Bill)"), "{concepts}");
    assert!(concepts.contains("- Customer (aliases: Buyer, Client)"), "{concepts}");
    assert!(concepts.contains("- Payment (aliases: Charge)"), "{concepts}");
    assert!(text.contains("`charge`") && text.contains("Payment"), "{text}");
    let log = env.local_db().await.change_log("task-1").await.unwrap();
    assert_eq!(
        (log[0].file.as_str(), log[0].outcome.clone()),
        (
            "CONTEXT.md",
            Outcome::GlossaryImported {
                concepts: vec!["Invoice".into(), "Customer".into()]
            }
        )
    );
}

#[tokio::test]
async fn an_imported_glossary_file_counts_as_decided() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-1").await;
    call(
        &task,
        "import_glossary_file",
        json!({"repo_path": repo, "file": "CONTEXT.md", "reason": "Vocabulary",
               "concepts": [{"concept": "Invoice", "aliases": ["Bill"]}]}),
    )
    .await
    .ok();
    call(
        &task,
        "skip_adr_file",
        json!({"repo_path": repo, "file": "specs/001-invoice-tax/spec.md", "reason": "Abandoned"}),
    )
    .await
    .ok();

    env.local_db().await.mark_reconciled(&repo).await.unwrap();
}
