//! Citation Check: the `adrhub check` command, run the way the pre-commit hook and Decision
//! Review run it, against temporary git repos and the test Local DB (Guardrails ticket 01).

mod common;

use std::path::{Path, PathBuf};

use common::{Agent, TestEnv, call, commit_all, stage_all, with_spec, write_file};
use rmcp::{RoleClient, service::RunningService};
use serde_json::json;

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

type Conn = RunningService<RoleClient, Agent>;

/// A linked Project's repo with one commit, plus an Agent connection.
async fn setup() -> (TestEnv, PathBuf, Conn) {
    let mut env = TestEnv::new().await;
    let repo = env.repo(Some(ORIGIN), Some("dev@acme.test"));
    env.link_project(PROJECT).await;
    env.create_concepts(&repo, &["Tax Rounding"]).await;
    write_file(&repo, "README.md", "widgets\n");
    commit_all(&repo, "start");
    let agent = env.connect().await;
    (env, repo, agent)
}

/// Creates a Decision Record governing `affects`; returns its ADR ID.
async fn create(agent: &Conn, repo: &Path, name: &str, affects: &[&str]) -> String {
    let text = call(
        agent,
        "create_adr",
        with_spec(
            agent,
            json!({
                "repo_path": repo,
                "functional_name": name,
                "title": format!("Title of {name}"),
                "problem_statement": "Invoice totals disagree with the tax authority by a cent.",
                "decisions_taken": "Round tax on each line, then sum.",
                "affects": affects,
                "concepts": ["Tax Rounding"],
            }),
        )
        .await,
    )
    .await
    .ok();
    text.lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .unwrap_or_else(|| panic!("no ID line in: {text}"))
        .trim()
        .trim_matches('`')
        .to_owned()
}

#[tokio::test]
async fn deleting_a_citation_fails_and_names_the_file_line_and_adr_id() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["src/tax.rs"]).await;
    write_file(
        &repo,
        "src/tax.rs",
        &format!("fn total() {{}}\n// Decision: {id}\nfn round() {{}}\n"),
    );
    commit_all(&repo, "round per line");

    write_file(&repo, "src/tax.rs", "fn total() {}\nfn round() {}\n");
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains(&id), "{out:?}");
    assert!(out.stdout.contains("src/tax.rs:2"), "{out:?}");
}

#[tokio::test]
async fn moving_a_citation_into_another_file_the_record_affects_passes() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["src/tax"]).await;
    write_file(&repo, "src/tax/total.rs", &format!("// Decision: {id}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");

    write_file(&repo, "src/tax/total.rs", "fn total() {}\n");
    write_file(&repo, "src/tax/round.rs", &format!("// Decision: {id}\nfn round() {{}}\n"));
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 0, "{out:?}");
}

#[tokio::test]
async fn moving_a_citation_into_a_file_the_record_does_not_affect_fails() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["src/tax"]).await;
    write_file(&repo, "src/tax/total.rs", &format!("// Decision: {id}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");

    write_file(&repo, "src/tax/total.rs", "fn total() {}\n");
    write_file(&repo, "src/util.rs", &format!("// Decision: {id}\nfn round() {{}}\n"));
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains("src/tax/total.rs:1"), "{out:?}");
}

#[tokio::test]
async fn citing_an_adr_id_that_does_not_exist_fails() {
    let (env, repo, _agent) = setup().await;
    write_file(&repo, "src/tax.rs", "// Decision: 0badc0de_ADR_042_made-up\nfn round() {}\n");
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains("0badc0de_ADR_042_made-up"), "{out:?}");
    assert!(out.stdout.contains("src/tax.rs:1"), "{out:?}");
}

#[tokio::test]
async fn with_a_base_it_checks_every_commit_since_and_the_working_tree() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["src/tax.rs"]).await;
    write_file(&repo, "src/tax.rs", &format!("// Decision: {id}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");
    let base = git_out(&repo, &["rev-parse", "HEAD"]);

    // Removed in a commit made without the hook (`--no-verify`): nothing is staged now.
    write_file(&repo, "src/tax.rs", "fn round() {}\n");
    commit_all(&repo, "tidy");

    assert_eq!(env.adrhub(&repo, &["check"]).code, 0, "nothing staged");
    let out = env.adrhub(&repo, &["check", "--base", &base]);
    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains(&id), "{out:?}");
}

#[tokio::test]
async fn citations_are_found_in_any_comment_syntax() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["scripts", "src"]).await;
    write_file(&repo, "scripts/run.sh", &format!("#!/bin/sh\n# ADR: {id}\necho\n"));
    write_file(&repo, "src/view.html", &format!("<!-- Decision: {id} -->\n<p></p>\n"));
    write_file(&repo, "src/q.sql", &format!("select 1; -- {id}\n"));
    write_file(&repo, "src/strings.rs", &format!("let s = \"{id}\";\n"));
    commit_all(&repo, "cite");

    for file in ["scripts/run.sh", "src/view.html", "src/q.sql", "src/strings.rs"] {
        write_file(&repo, file, "\n");
    }
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains("scripts/run.sh:2"), "{out:?}");
    assert!(out.stdout.contains("src/view.html:1"), "{out:?}");
    assert!(out.stdout.contains("src/q.sql:1"), "{out:?}");
    // A string is code, not a Citation.
    assert!(!out.stdout.contains("src/strings.rs"), "{out:?}");
}

#[tokio::test]
async fn when_the_local_db_is_not_there_it_says_to_start_provenance() {
    let (mut env, repo, _agent) = setup().await;
    let missing = env.plain_dir().join("nowhere/local.db");
    let out = env.adrhub_with_backend(&repo, &["check"], &adrhub_mcp::Backend::File(missing));

    assert_eq!(out.code, 2, "{out:?}");
    assert!(
        out.stderr.contains("Provenance isn't running; start it from the menu bar"),
        "{out:?}"
    );
}

fn git_out(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .expect("run git");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn json_output_lists_each_failure_for_an_agent_to_parse() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["src/tax.rs"]).await;
    write_file(&repo, "src/tax.rs", &format!("// Decision: {id}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");
    write_file(&repo, "src/tax.rs", "fn round() {}\n");
    stage_all(&repo);

    let out = env.adrhub(&repo, &["check", "--json"]);

    assert_eq!(out.code, 1, "{out:?}");
    let report: serde_json::Value = serde_json::from_str(&out.stdout).expect("JSON report");
    assert_eq!(report["passed"], false, "{report}");
    assert_eq!(report["failures"][0]["adr_id"], id.as_str(), "{report}");
    assert_eq!(report["failures"][0]["file"], "src/tax.rs", "{report}");
    assert_eq!(report["failures"][0]["line"], 1, "{report}");
}
