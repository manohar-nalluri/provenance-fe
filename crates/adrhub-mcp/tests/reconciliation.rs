//! Reconciliation before an Initial Upload: importing the repo's ADR files as new records
//! (as they are, or Superseding a record), leaving files out, the Task's change log, and the
//! permission prompt tool, through the MCP tool interface.

mod common;

use std::path::{Path, PathBuf};

use adrhub_mcp::reconciliation::{LogEntry, Outcome};
use common::{TestEnv, call, with_spec};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

fn write_file(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A repo with one legacy ADR file, linked as a Project.
async fn setup(env: &mut TestEnv) -> PathBuf {
    let repo = env.repo(Some(ORIGIN), Some("sam@example.com"));
    write_file(
        &repo,
        "docs/adr/0001-use-postgres.md",
        "id: Sam-ADR-001\ntitle: Use Postgres\n",
    );
    env.link_project(PROJECT).await;
    repo
}

fn import_args(repo: &Path, file: &str, extra: Value) -> Value {
    let mut args = json!({
        "repo_path": repo,
        "file": file,
        "reason": "Still the team's decision",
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
async fn importing_a_file_creates_a_record_and_logs_it_for_the_task() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-1").await;

    let text = call(
        &task,
        "import_adr_file",
        import_args(&repo, "docs/adr/0001-use-postgres.md", json!({})),
    )
    .await
    .ok();
    assert!(
        text.starts_with("Imported `docs/adr/0001-use-postgres.md` as "),
        "{text}"
    );
    let id = field(&text, "ID");
    assert!(id.contains("_ADR_") && id.ends_with("use-postgres"), "{id}");

    let agent = env.connect().await;
    let record = call(&agent, "get_adr", json!({"repo_path": repo, "id": id}))
        .await
        .ok();
    assert!(record.contains("Use Postgres"), "{record}");
    assert!(
        repo.join("docs/adr/0001-use-postgres.md").exists(),
        "the file is left in place"
    );

    let log = env.local_db().await.change_log("task-1").await.unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].file, "docs/adr/0001-use-postgres.md");
    assert_eq!(log[0].reason, "Still the team's decision");
    assert_eq!(
        log[0].outcome,
        Outcome::Imported {
            adr_id: id,
            status: "accepted".into(),
            supersedes: vec![],
            superseded_by: None
        }
    );
}

#[tokio::test]
async fn an_imported_file_can_supersede_a_record_already_in_adr_hub() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    env.create_concepts(&repo, &["Storage"]).await;
    let agent = env.connect().await;
    let mut hub = import_args(
        &repo,
        "docs/adr/0001-use-postgres.md",
        json!({"functional_name": "use-mongo", "title": "Use MongoDB"}),
    );
    let hub = hub.as_object_mut().unwrap();
    hub.remove("file");
    hub.remove("reason");
    let old = field(
        &call(
            &agent,
            "create_adr",
            with_spec(&agent, Value::Object(hub.clone())).await,
        )
        .await
        .ok(),
        "ID",
    );

    let task = env.connect_as_task("task-2").await;
    let text = call(
        &task,
        "import_adr_file",
        import_args(
            &repo,
            "docs/adr/0001-use-postgres.md",
            json!({"supersedes": [old], "reason": "The local decision is newer"}),
        ),
    )
    .await
    .ok();
    let new = field(&text, "ID");

    let records = env.local_db().await.records(&repo).await.unwrap();
    let old_record = records.iter().find(|r| r.adr_id == old).unwrap();
    assert_eq!(old_record.status, "superseded");
    assert_eq!(old_record.superseded_by.as_deref(), Some(new.as_str()));
    let log = env.local_db().await.change_log("task-2").await.unwrap();
    assert_eq!(
        log[0].outcome,
        Outcome::Imported {
            adr_id: new,
            status: "accepted".into(),
            supersedes: vec![old],
            superseded_by: None
        }
    );
}

#[tokio::test]
async fn leaving_a_file_out_creates_nothing_and_logs_why() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-3").await;

    let text = call(
        &task,
        "skip_adr_file",
        json!({"repo_path": repo, "file": repo.join("docs/adr/0001-use-postgres.md"), "reason": "A hub record already covers it"}),
    )
    .await
    .ok();
    assert_eq!(
        text,
        "Left `docs/adr/0001-use-postgres.md` out of ADR Hub; it stays in the repo."
    );
    assert!(
        env.local_db()
            .await
            .records(&repo)
            .await
            .unwrap()
            .is_empty()
    );
    let log: Vec<LogEntry> = env.local_db().await.change_log("task-3").await.unwrap();
    assert_eq!(
        (log[0].outcome.clone(), log[0].reason.as_str()),
        (Outcome::NotImported, "A hub record already covers it")
    );
}

#[tokio::test]
async fn leaving_a_file_out_is_only_for_reconciliation_tasks() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let agent = env.connect().await;
    let err = call(
        &agent,
        "skip_adr_file",
        json!({"repo_path": repo, "file": "docs/adr/0001-use-postgres.md", "reason": "x"}),
    )
    .await
    .err();
    assert!(err.contains("reconciliation Tasks"), "{err}");
}

#[tokio::test]
async fn importing_outside_a_task_works_but_logs_nothing() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let agent = env.connect().await;
    call(
        &agent,
        "import_adr_file",
        import_args(&repo, "docs/adr/0001-use-postgres.md", json!({})),
    )
    .await
    .ok();
    assert_eq!(env.local_db().await.records(&repo).await.unwrap().len(), 1);
}

#[tokio::test]
async fn files_must_exist_in_the_repo_and_reasons_must_be_given() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-4").await;

    let err = call(
        &task,
        "import_adr_file",
        import_args(&repo, "docs/adr/missing.md", json!({})),
    )
    .await
    .err();
    assert!(
        err.contains("`docs/adr/missing.md` is not a file in the repo"),
        "{err}"
    );
    let err = call(
        &task,
        "skip_adr_file",
        json!({"repo_path": repo, "file": "docs/adr/0001-use-postgres.md", "reason": "  "}),
    )
    .await
    .err();
    assert!(err.contains("`reason`"), "{err}");
    assert!(
        env.local_db()
            .await
            .records(&repo)
            .await
            .unwrap()
            .is_empty(),
        "nothing was created"
    );
    assert!(
        env.local_db()
            .await
            .change_log("task-4")
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn the_permission_prompt_tool_denies_everything() {
    let env = TestEnv::new().await;
    let task = env.connect_as_task("task-5").await;
    let text = call(
        &task,
        "permission_prompt",
        json!({"tool_name": "Bash", "input": {"command": "ls"}, "tool_use_id": "t1"}),
    )
    .await
    .ok();
    let decision: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(decision["behavior"], "deny");
    assert!(decision["message"].as_str().unwrap().contains("Bash"));
}

#[tokio::test]
async fn the_app_can_list_a_projects_records_and_is_told_when_it_is_not_linked() {
    let mut env = TestEnv::new().await;
    let unlinked = env.repo(
        Some("git@github.com:acme/other.git"),
        Some("sam@example.com"),
    );
    let err = env.local_db().await.records(&unlinked).await.unwrap_err();
    assert!(err.to_string().contains("github.com/acme/other"), "{err}");
}

#[tokio::test]
async fn an_imported_record_keeps_the_status_its_file_records() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-6").await;
    for (name, status) in [
        ("kept-accepted", "accepted"),
        ("kept-rejected", "Rejected"),
        ("kept-pending", "pending"),
    ] {
        let file = format!("docs/adr/{name}.md");
        write_file(&repo, &file, "title: Use Postgres\n");
        call(
            &task,
            "import_adr_file",
            import_args(
                &repo,
                &file,
                json!({"functional_name": name, "status": status}),
            ),
        )
        .await
        .ok();
    }
    let mut statuses: Vec<(String, String)> = env
        .local_db()
        .await
        .records(&repo)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.adr_id.rsplit('_').next().unwrap().to_owned(), r.status))
        .collect();
    statuses.sort();
    assert_eq!(
        statuses,
        [
            ("kept-accepted".to_owned(), "accepted".to_owned()),
            ("kept-pending".to_owned(), "pending".to_owned()),
            ("kept-rejected".to_owned(), "rejected".to_owned()),
        ]
    );
}

#[tokio::test]
async fn records_created_outside_reconciliation_still_start_pending() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    env.create_concepts(&repo, &["Storage"]).await;
    let agent = env.connect().await;
    let mut args = import_args(&repo, "", json!({}));
    for key in ["file", "reason", "status"] {
        args.as_object_mut().unwrap().remove(key);
    }
    call(&agent, "create_adr", with_spec(&agent, args).await)
        .await
        .ok();
    assert_eq!(
        env.local_db().await.records(&repo).await.unwrap()[0].status,
        "pending"
    );
}

#[tokio::test]
async fn an_import_status_must_be_pending_accepted_or_rejected() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-7").await;
    let err = call(
        &task,
        "import_adr_file",
        import_args(
            &repo,
            "docs/adr/0001-use-postgres.md",
            json!({"status": "superseded"}),
        ),
    )
    .await
    .err();
    assert!(
        err.contains("`status` must be the file's status") && err.contains("superseded_by"),
        "{err}"
    );
    assert!(
        env.local_db()
            .await
            .records(&repo)
            .await
            .unwrap()
            .is_empty(),
        "nothing was created"
    );
}

#[tokio::test]
async fn a_file_replaced_by_a_record_already_in_adr_hub_joins_that_records_chain() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    env.create_concepts(&repo, &["Storage"]).await;
    let agent = env.connect().await;
    let mut hub = import_args(
        &repo,
        "",
        json!({"functional_name": "use-cockroach", "title": "Use CockroachDB"}),
    );
    for key in ["file", "reason", "status"] {
        hub.as_object_mut().unwrap().remove(key);
    }
    let replacer = field(
        &call(&agent, "create_adr", with_spec(&agent, hub).await)
            .await
            .ok(),
        "ID",
    );

    let task = env.connect_as_task("task-8").await;
    let text = call(
        &task,
        "import_adr_file",
        import_args(
            &repo,
            "docs/adr/0001-use-postgres.md",
            json!({"superseded_by": replacer, "reason": "The hub moved to CockroachDB"}),
        ),
    )
    .await
    .ok();
    let ours = field(&text, "ID");

    let records = env.local_db().await.records(&repo).await.unwrap();
    let ours_record = records.iter().find(|r| r.adr_id == ours).unwrap();
    assert_eq!(ours_record.status, "superseded");
    assert_eq!(
        ours_record.superseded_by.as_deref(),
        Some(replacer.as_str())
    );
    let replacer_record = records.iter().find(|r| r.adr_id == replacer).unwrap();
    assert_eq!(
        (
            replacer_record.status.as_str(),
            replacer_record.superseded_by.as_deref()
        ),
        ("pending", None),
        "the replacer stays current"
    );

    // Lookup by our ID leads to the replacer; the replacer's history shows ours.
    let latest = call(&agent, "get_adr", json!({"repo_path": repo, "id": ours}))
        .await
        .ok();
    assert!(
        latest.contains(&format!("`{ours}` was Superseded")) && latest.contains("Use CockroachDB"),
        "{latest}"
    );
    let history = call(
        &agent,
        "get_adr_history",
        json!({"repo_path": repo, "id": replacer}),
    )
    .await
    .ok();
    assert!(
        history.contains(&ours),
        "the chain links both ways: {history}"
    );

    let log = env.local_db().await.change_log("task-8").await.unwrap();
    assert_eq!(
        log[0].outcome,
        Outcome::Imported {
            adr_id: ours,
            status: "superseded".into(),
            supersedes: vec![],
            superseded_by: Some(replacer)
        }
    );
}

#[tokio::test]
async fn superseded_by_must_name_a_record_in_the_project() {
    let mut env = TestEnv::new().await;
    let repo = setup(&mut env).await;
    let task = env.connect_as_task("task-9").await;
    let err = call(
        &task,
        "import_adr_file",
        import_args(
            &repo,
            "docs/adr/0001-use-postgres.md",
            json!({"superseded_by": "nope_ADR_1_x"}),
        ),
    )
    .await
    .err();
    assert!(
        err.contains("`nope_ADR_1_x` in `superseded_by` was not found"),
        "{err}"
    );
    assert!(
        env.local_db()
            .await
            .records(&repo)
            .await
            .unwrap()
            .is_empty(),
        "nothing was created"
    );
}
