//! Import conflicts (ADR 0015): a reconciliation Task marks what it cannot decide, and only the
//! Mac app settles it, through the MCP tool interface.

mod common;

use std::path::{Path, PathBuf};

use adrhub_mcp::reconciliation::{ImportConflict, LocalDbError, Outcome};
use common::{TestEnv, call};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";
const FILE: &str = "docs/adr/0001-use-postgres.md";
const OTHER: &str = "docs/adr/0002-cache.md";

async fn setup(env: &mut TestEnv) -> PathBuf {
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    std::fs::create_dir_all(repo.join("docs/adr")).unwrap();
    for file in [FILE, OTHER] {
        std::fs::write(repo.join(file), "title: Something\n").unwrap();
    }
    env.link_project(PROJECT).await;
    repo
}

fn record(repo: &Path, file: &str, extra: Value) -> Value {
    let mut args = json!({
        "repo_path": repo,
        "file": file,
        "reason": "Both look current",
        "status": "accepted",
        "functional_name": "use-postgres",
        "title": "Use Postgres",
        "problem_statement": "We need a database.",
        "decisions_taken": "Use Postgres.",
        "affects": ["src/db"],
        "concepts": ["Storage"],
    });
    if let (Value::Object(base), Value::Object(extra)) = (&mut args, extra) {
        base.extend(extra);
    }
    args
}

fn field(markdown: &str, name: &str) -> String {
    let prefix = format!("**{name}:** ");
    let line = markdown.lines().find_map(|l| l.strip_prefix(prefix.as_str()));
    line.unwrap_or_else(|| panic!("no {name} line in: {markdown}")).trim().to_owned()
}

/// A record already in ADR Hub, from another file.
async fn hub_record(env: &TestEnv, repo: &Path) -> String {
    let args = record(repo, OTHER, json!({"functional_name": "use-mongo", "title": "Use MongoDB", "decisions_taken": "Use MongoDB."}));
    field(&call(&env.connect().await, "import_adr_file", args).await.ok(), "ID")
}

async fn mark(env: &TestEnv, repo: &Path, extra: Value) -> String {
    call(&env.connect_as_acp_task("task-1").await, "mark_conflict", record(repo, FILE, extra)).await.ok()
}

async fn open(env: &TestEnv) -> Vec<ImportConflict> {
    env.local_db().await.import_conflicts(PROJECT).await.unwrap()
}

async fn settle(env: &TestEnv, repo: &Path, id: &str, choice: &str) -> common::ToolOutput {
    let app = env.connect_as_app().await;
    call(&app, "settle_import_conflict", json!({"repo_path": repo, "conflict_id": id, "choice": choice})).await
}

/// Every record's Functional Name with its status, sorted.
async fn records(env: &TestEnv, repo: &Path) -> Vec<(String, String)> {
    let all = env.local_db().await.records(repo).await.unwrap();
    let mut all: Vec<_> = all.into_iter().map(|r| (r.adr_id.rsplit('_').next().unwrap().to_owned(), r.status)).collect();
    all.sort();
    all
}

async fn log(env: &TestEnv) -> Vec<(String, String, Outcome)> {
    let log = env.local_db().await.project_change_log(PROJECT).await.unwrap();
    log.into_iter().map(|e| (e.task, e.file, e.outcome)).collect()
}

#[tokio::test]
async fn marking_keeps_the_file_the_reason_and_both_decisions_and_imports_nothing() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let hub = hub_record(&env, &repo).await;
    let text = mark(&env, &repo, json!({"clashes_with": hub})).await;
    assert!(text.contains(FILE) && text.contains("User"), "{text}");

    let conflicts = open(&env).await;
    assert_eq!(conflicts.len(), 1);
    let c = &conflicts[0];
    assert_eq!((c.file.as_str(), c.reason.as_str()), (FILE, "Both look current"));
    assert_eq!((c.title.as_str(), c.decisions_taken.as_str(), c.status.as_str()), ("Use Postgres", "Use Postgres.", "accepted"));
    let clash = c.clash.as_ref().unwrap();
    assert_eq!((clash.adr_id.as_str(), clash.decisions_taken.as_str()), (hub.as_str(), "Use MongoDB."));
    assert_eq!(records(&env, &repo).await, [("use-mongo".into(), "accepted".into())]);
    assert_eq!(
        log(&env).await,
        [("task-1".into(), FILE.into(), Outcome::MarkedConflict { clashes_with: Some(hub) })]
    );
}

#[tokio::test]
async fn only_a_task_that_cannot_ask_may_mark() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    // Neither an ordinary Agent nor a Headless Task, which asks Questions instead.
    for connection in [env.connect().await, env.connect_as_task("headless").await] {
        let tools = connection.list_all_tools().await.unwrap();
        assert!(!tools.iter().any(|t| t.name == "mark_conflict"), "not offered");
        let err = call(&connection, "mark_conflict", record(&repo, FILE, json!({}))).await.err();
        assert!(err.contains("reconciliation Tasks"), "{err}");
    }
    let tools = env.connect_as_acp_task("t").await.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|t| t.name == "mark_conflict"));
    assert!(open(&env).await.is_empty());
}

#[tokio::test]
async fn only_the_app_settles() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    mark(&env, &repo, json!({})).await;
    let id = open(&env).await[0].id.clone();
    let args = json!({"repo_path": repo, "conflict_id": id, "choice": "import"});
    for connection in [env.connect().await, env.connect_as_acp_task("task-1").await] {
        let err = call(&connection, "settle_import_conflict", args.clone()).await.err();
        assert!(err.contains("Mac app"), "{err}");
    }
    assert_eq!(open(&env).await.len(), 1);
}

#[tokio::test]
async fn each_choice_for_a_clash_does_what_it_says() {
    for (choice, expected) in [
        ("keep_adr_hub", vec![("use-mongo", "accepted")]),
        ("use_repo", vec![("use-mongo", "superseded"), ("use-postgres", "accepted")]),
        ("keep_both", vec![("use-mongo", "accepted"), ("use-postgres", "accepted")]),
    ] {
        let mut env = TestEnv::new().await;
        let repo = setup(&mut env).await;
        let hub = hub_record(&env, &repo).await;
        // The Agent may also have listed the clash as Superseded; the User decides that.
        mark(&env, &repo, json!({"clashes_with": hub, "supersedes": [hub]})).await;
        let id = open(&env).await[0].id.clone();
        for wrong in ["import", "leave_out", "whatever"] {
            assert!(settle(&env, &repo, &id, wrong).await.err().contains("keep_both"));
        }
        settle(&env, &repo, &id, choice).await.ok();

        let expected: Vec<(String, String)> = expected.into_iter().map(|(a, b)| (a.into(), b.into())).collect();
        assert_eq!(records(&env, &repo).await, expected, "{choice}");
        assert!(open(&env).await.is_empty());
        let (task, file, outcome) = log(&env).await.pop().unwrap();
        assert_eq!((task, file.as_str()), (format!("import-conflict:{id}"), FILE));
        assert_eq!(matches!(outcome, Outcome::NotImported), choice == "keep_adr_hub", "{outcome:?}");
    }
}

#[tokio::test]
async fn a_file_that_stands_alone_is_imported_or_left_out() {
    for (choice, count) in [("import", 1), ("leave_out", 0)] {
        let mut env = TestEnv::new().await;
        let repo = setup(&mut env).await;
        mark(&env, &repo, json!({})).await;
        let id = open(&env).await[0].id.clone();
        assert!(settle(&env, &repo, &id, "keep_both").await.err().contains("leave_out"));
        settle(&env, &repo, &id, choice).await.ok();
        assert_eq!(records(&env, &repo).await.len(), count, "{choice}");
    }
}

#[tokio::test]
async fn deciding_a_file_twice_changes_nothing_and_says_so() {
    let skip = |repo: &Path| json!({"repo_path": repo, "file": FILE, "reason": "Not needed"});
    let decide = ["import_adr_file", "skip_adr_file", "mark_conflict"];
    for first in decide {
        let mut env = TestEnv::new().await;
        let repo = setup(&mut env).await;
        let args = |tool: &str| if tool == "skip_adr_file" { skip(&repo) } else { record(&repo, FILE, json!({})) };
        call(&env.connect_as_acp_task("task-1").await, first, args(first)).await.ok();
        let before = (records(&env, &repo).await, log(&env).await, open(&env).await);
        // A retried Task is another connection, possibly with another id.
        let retry = env.connect_as_acp_task("task-2").await;
        for again in decide {
            let text = call(&retry, again, args(again)).await.ok();
            assert!(text.contains("already") && text.contains("Nothing changed"), "{first} then {again}: {text}");
        }
        assert_eq!((records(&env, &repo).await, log(&env).await, open(&env).await), before, "{first}");
    }
}

#[tokio::test]
async fn two_tasks_deciding_a_file_at_once_import_it_once() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let (a, b) = (env.connect_as_acp_task("a").await, env.connect_as_acp_task("b").await);
    let args = record(&repo, FILE, json!({}));
    let (one, two) = tokio::join!(call(&a, "import_adr_file", args.clone()), call(&b, "import_adr_file", args));
    one.ok();
    two.ok();
    assert_eq!(records(&env, &repo).await.len(), 1);
}

#[tokio::test]
async fn settling_twice_changes_nothing() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    mark(&env, &repo, json!({})).await;
    let id = open(&env).await[0].id.clone();
    settle(&env, &repo, &id, "import").await.ok();
    let text = settle(&env, &repo, &id, "import").await.ok();
    assert!(text.contains("already") && text.contains("Nothing changed"), "{text}");
    assert_eq!(records(&env, &repo).await.len(), 1);
}

#[tokio::test]
async fn an_open_import_conflict_keeps_the_project_from_being_reconciled() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let db = env.local_db().await;
    // Nothing is blocked, so the marked file counts wherever it is.
    mark(&env, &repo, json!({})).await;
    let err = db.mark_reconciled(&repo).await.unwrap_err();
    assert!(matches!(&err, LocalDbError::Unaccounted(files) if files == &[FILE.to_owned()]), "{err}");
    assert!(!db.is_reconciled(PROJECT).await.unwrap());

    let id = open(&env).await[0].id.clone();
    settle(&env, &repo, &id, "leave_out").await.ok();
    db.mark_reconciled(&repo).await.unwrap();
    assert!(db.is_reconciled(PROJECT).await.unwrap());
}

#[tokio::test]
async fn a_mark_the_user_could_not_settle_is_refused() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_acp_task("task-1").await;
    for (extra, field) in [
        (json!({"clashes_with": "abc_ADR_1_nothing"}), "clashes_with"),
        (json!({"supersedes": ["abc_ADR_1_nothing"]}), "supersedes"),
        (json!({"spec": "abc_Spec_1_nothing"}), "spec"),
        (json!({"reason": " "}), "reason"),
        (json!({"file": "docs/adr/missing.md"}), "not a file"),
        (json!({"status": "superseded"}), "status"),
    ] {
        let err = call(&task, "mark_conflict", record(&repo, FILE, extra)).await.err();
        assert!(err.contains(field), "{field}: {err}");
    }
    assert!(open(&env).await.is_empty());
}

#[tokio::test]
async fn two_files_that_clash_with_the_same_record_can_both_be_used() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    std::fs::write(repo.join("docs/adr/0003-orders.md"), "title: Orders\n").unwrap();
    let hub = hub_record(&env, &repo).await;
    mark(&env, &repo, json!({"clashes_with": hub})).await;
    let second = json!({"clashes_with": hub, "functional_name": "orders-in-postgres", "title": "Orders in Postgres"});
    let task = env.connect_as_acp_task("task-1").await;
    call(&task, "mark_conflict", record(&repo, "docs/adr/0003-orders.md", second)).await.ok();
    for conflict in open(&env).await {
        settle(&env, &repo, &conflict.id, "use_repo").await.ok();
    }
    assert_eq!(
        records(&env, &repo).await,
        [
            ("orders-in-postgres".into(), "accepted".into()),
            ("use-mongo".into(), "superseded".into()),
            ("use-postgres".into(), "accepted".into()),
        ]
    );
    // A record that is already Superseded is no longer something to clash with.
    std::fs::write(repo.join("docs/adr/0004-late.md"), "title: Late\n").unwrap();
    let late = record(&repo, "docs/adr/0004-late.md", json!({"clashes_with": hub}));
    assert!(call(&task, "mark_conflict", late).await.err().contains("already Superseded"));
}
