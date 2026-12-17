//! A Project's Blocked Paths and its Reconciled mark (ADR 0012, ADR 0013), through the Mac
//! app's `LocalDb` interface. Reconciliation decisions are made the real way: a Task imports or
//! leaves out each file over MCP.

mod common;

use std::path::{Path, PathBuf};

use adrhub_mcp::reconciliation::{BlockedPathSource, LocalDbError};
use common::{TestEnv, call};
use serde_json::json;

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

fn write_file(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A linked repo holding `files`.
async fn repo_with(env: &mut TestEnv, files: &[&str]) -> PathBuf {
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    for file in files {
        write_file(&repo, file, "id: Sam-ADR-001\ntitle: Use Postgres\n");
    }
    env.link_project(PROJECT).await;
    repo
}

/// A reconciliation Task leaves `file` out, which accounts for it.
async fn skip(env: &TestEnv, repo: &Path, file: &str) {
    let task = env.connect_as_task("task-1").await;
    call(
        &task,
        "skip_adr_file",
        json!({"repo_path": repo, "file": file, "reason": "Covered elsewhere"}),
    )
    .await
    .ok();
}

/// The files `mark_reconciled` reports as unaccounted for.
async fn unaccounted(env: &TestEnv, repo: &Path) -> Vec<String> {
    match env.local_db().await.mark_reconciled(repo).await {
        Err(LocalDbError::Unaccounted(files)) => files,
        other => panic!("expected unaccounted files, got {other:?}"),
    }
}

#[tokio::test]
async fn paths_the_app_sets_are_stored_as_manual() {
    let env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let db = env.local_db().await;

    db.set_blocked_paths(PROJECT, &["docs/adr/".into(), "CONTEXT.md".into()])
        .await
        .unwrap();

    let stored: Vec<(String, BlockedPathSource)> = db
        .blocked_paths(PROJECT)
        .await
        .unwrap()
        .into_iter()
        .map(|p| (p.path, p.source))
        .collect();
    assert_eq!(
        stored,
        vec![
            ("docs/adr/".to_owned(), BlockedPathSource::Manual),
            ("CONTEXT.md".to_owned(), BlockedPathSource::Manual),
        ]
    );
}

#[tokio::test]
async fn a_project_is_not_reconciled_while_a_blocked_file_has_no_decision() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(
        &mut env,
        &["docs/adr/0001-use-postgres.md", "docs/adr/0002-use-redis.md"],
    )
    .await;
    env.local_db()
        .await
        .set_blocked_paths(PROJECT, &["docs/adr/".into()])
        .await
        .unwrap();
    skip(&env, &repo, "docs/adr/0001-use-postgres.md").await;

    assert_eq!(
        unaccounted(&env, &repo).await,
        vec!["docs/adr/0002-use-redis.md".to_owned()]
    );
}

#[tokio::test]
async fn a_project_is_reconciled_once_every_blocked_file_has_a_decision() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(&mut env, &["docs/adr/0001-use-postgres.md"]).await;
    let db = env.local_db().await;
    db.set_blocked_paths(PROJECT, &["docs/adr/".into()])
        .await
        .unwrap();
    skip(&env, &repo, "docs/adr/0001-use-postgres.md").await;
    assert!(!db.is_reconciled(PROJECT).await.unwrap());

    db.mark_reconciled(&repo).await.unwrap();

    assert!(db.is_reconciled(PROJECT).await.unwrap());
}

#[tokio::test]
async fn a_blocked_path_covers_itself_and_everything_under_it_like_affects() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(
        &mut env,
        &[
            "CONTEXT.md",
            "docs/adr/0001-use-postgres.md",
            "docs/adr/archive/0000-start.md",
            "docs/adrs-old/0001-legacy.md",
            "README.md",
        ],
    )
    .await;
    env.local_db()
        .await
        .set_blocked_paths(PROJECT, &["docs/adr".into(), "CONTEXT.md".into()])
        .await
        .unwrap();

    assert_eq!(
        unaccounted(&env, &repo).await,
        vec![
            "CONTEXT.md".to_owned(),
            "docs/adr/0001-use-postgres.md".to_owned(),
            "docs/adr/archive/0000-start.md".to_owned(),
        ]
    );
}

/// What the Project's Blocked Paths are, as (path, source, reason).
async fn stored(env: &TestEnv) -> Vec<(String, BlockedPathSource, String)> {
    env.local_db()
        .await
        .blocked_paths(PROJECT)
        .await
        .unwrap()
        .into_iter()
        .map(|p| (p.path, p.source, p.reason))
        .collect()
}

#[tokio::test]
async fn a_task_records_the_paths_it_detects_with_their_reasons() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(&mut env, &["docs/adr/0001-use-postgres.md"]).await;
    let task = env.connect_as_task("task-1").await;

    let text = call(
        &task,
        "record_blocked_paths",
        json!({"repo_path": repo, "paths": [
            {"path": "docs/adr/", "reason": "Matt Pocock's ADR folder"},
            {"path": repo.join("CONTEXT.md"), "reason": "Matt Pocock's glossary"},
        ]}),
    )
    .await
    .ok();

    assert!(text.contains("docs/adr/") && text.contains("CONTEXT.md"), "{text}");
    assert_eq!(
        stored(&env).await,
        vec![
            ("docs/adr/".to_owned(), BlockedPathSource::Detected, "Matt Pocock's ADR folder".to_owned()),
            ("CONTEXT.md".to_owned(), BlockedPathSource::Detected, "Matt Pocock's glossary".to_owned()),
        ]
    );
}

#[tokio::test]
async fn recording_blocked_paths_is_only_for_reconciliation_tasks() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(&mut env, &[]).await;
    let agent = env.connect().await;
    let err = call(
        &agent,
        "record_blocked_paths",
        json!({"repo_path": repo, "paths": [{"path": "docs/adr/", "reason": "x"}]}),
    )
    .await
    .err();
    assert!(err.contains("reconciliation Tasks"), "{err}");
    assert!(stored(&env).await.is_empty());
}

#[tokio::test]
async fn a_path_already_recorded_is_ignored() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(&mut env, &[]).await;
    let task = env.connect_as_task("task-1").await;
    let record = |path: &'static str, reason: &'static str| {
        call(
            &task,
            "record_blocked_paths",
            json!({"repo_path": repo, "paths": [{"path": path, "reason": reason}]}),
        )
    };
    record("docs/adr/", "first").await.ok();
    let text = record("docs/adr", "second").await.ok();

    assert_eq!(text, "Every path was already recorded.");
    assert_eq!(
        stored(&env).await,
        vec![("docs/adr/".to_owned(), BlockedPathSource::Detected, "first".to_owned())]
    );
}

#[tokio::test]
async fn recording_a_path_does_not_decide_its_files() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(&mut env, &["docs/adr/0001-use-postgres.md"]).await;
    let task = env.connect_as_task("task-1").await;
    call(
        &task,
        "record_blocked_paths",
        json!({"repo_path": repo, "paths": [{"path": "docs/adr/0001-use-postgres.md", "reason": "ADR"}]}),
    )
    .await
    .ok();

    assert_eq!(
        unaccounted(&env, &repo).await,
        vec!["docs/adr/0001-use-postgres.md".to_owned()]
    );
}

#[tokio::test]
async fn the_app_keeps_how_existing_paths_were_found_when_it_saves_the_list() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(&mut env, &[]).await;
    let task = env.connect_as_task("task-1").await;
    call(
        &task,
        "record_blocked_paths",
        json!({"repo_path": repo, "paths": [{"path": "specs/", "reason": "Spec Kit specs"}]}),
    )
    .await
    .ok();

    env.local_db()
        .await
        .set_blocked_paths(PROJECT, &["specs/".into(), "docs/prd.md".into()])
        .await
        .unwrap();

    assert_eq!(
        stored(&env).await,
        vec![
            ("specs/".to_owned(), BlockedPathSource::Detected, "Spec Kit specs".to_owned()),
            ("docs/prd.md".to_owned(), BlockedPathSource::Manual, String::new()),
        ]
    );
}

#[tokio::test]
async fn the_app_reads_a_repos_project_and_its_whole_change_log() {
    let mut env = TestEnv::new().await;
    let repo = repo_with(&mut env, &["docs/adr/0001-use-postgres.md", "docs/adr/0002-use-redis.md"]).await;
    for (task, file) in [("task-1", "docs/adr/0001-use-postgres.md"), ("task-2", "docs/adr/0002-use-redis.md")] {
        let t = env.connect_as_task(task).await;
        call(&t, "skip_adr_file", json!({"repo_path": repo, "file": file, "reason": "r"}))
            .await
            .ok();
    }
    let db = env.local_db().await;

    assert_eq!(db.identifier(&repo).await.unwrap(), PROJECT);
    let files: Vec<String> = db
        .project_change_log(PROJECT)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.file)
        .collect();
    assert_eq!(files, ["docs/adr/0001-use-postgres.md", "docs/adr/0002-use-redis.md"]);
}
