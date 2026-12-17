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
    revise(agent, repo, name, affects, &[], "Round tax on each line, then sum.").await
}

/// Creates a record that Supersedes `supersedes` with `decisions`; with the old decision
/// unchanged, the server updates the old record in place instead (ADR 0009). Returns the ID
/// the server answers with.
async fn revise(
    agent: &Conn,
    repo: &Path,
    name: &str,
    affects: &[&str],
    supersedes: &[&str],
    decisions: &str,
) -> String {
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
                "decisions_taken": decisions,
                "affects": affects,
                "concepts": ["Tax Rounding"],
                "supersedes": supersedes,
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

// --- Following the Supersede Chain (ticket 02) ---

#[tokio::test]
async fn a_citation_moves_freely_within_what_the_latest_record_affects() {
    let (env, repo, agent) = setup().await;
    let old = create(&agent, &repo, "line-rounding", &["src/tax"]).await;
    revise(&agent, &repo, "line-rounding", &["src/billing"], &[&old], "Round in billing.").await;
    write_file(&repo, "src/tax/total.rs", &format!("// Decision: {old}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");

    write_file(&repo, "src/tax/total.rs", "\n");
    write_file(&repo, "src/billing/round.rs", &format!("// Decision: {old}\nfn round() {{}}\n"));
    stage_all(&repo);

    assert_eq!(env.adrhub(&repo, &["check"]).code, 0);
}

#[tokio::test]
async fn removing_a_citation_passes_once_the_records_affects_drop_the_file_in_place() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["src/tax.rs", "src/legacy.rs"]).await;
    write_file(&repo, "src/legacy.rs", &format!("// Decision: {id}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");

    // Same decision, narrower Affects: updated in place, same ADR ID (ADR 0009).
    let same = revise(&agent, &repo, "line-rounding", &["src/tax.rs"], &[&id], "Round tax on each line, then sum.").await;
    assert_eq!(same, id, "updated in place");
    common::remove_file(&repo, "src/legacy.rs");
    stage_all(&repo);

    let out = env.adrhub(&repo, &["check"]);
    assert_eq!(out.code, 0, "{out:?}");
}

#[tokio::test]
async fn removing_a_citation_passes_after_a_supersede_that_drops_the_file() {
    let (env, repo, agent) = setup().await;
    let old = create(&agent, &repo, "line-rounding", &["src/tax.rs", "src/legacy.rs"]).await;
    write_file(&repo, "src/legacy.rs", &format!("// Decision: {old}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");

    revise(&agent, &repo, "line-rounding", &["src/tax.rs"], &[&old], "Round once, in tax only.").await;
    common::remove_file(&repo, "src/legacy.rs");
    stage_all(&repo);

    let out = env.adrhub(&repo, &["check"]);
    assert_eq!(out.code, 0, "{out:?}");
}

#[tokio::test]
async fn a_citation_of_a_superseded_record_left_as_written_passes() {
    let (env, repo, agent) = setup().await;
    let old = create(&agent, &repo, "line-rounding", &["src/tax.rs"]).await;
    write_file(&repo, "src/tax.rs", &format!("// Decision: {old}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");
    revise(&agent, &repo, "line-rounding", &["src/tax.rs"], &[&old], "Round in cents.").await;

    write_file(&repo, "src/tax.rs", &format!("// Decision: {old}\nfn round() {{ todo!() }}\n"));
    stage_all(&repo);

    assert_eq!(env.adrhub(&repo, &["check"]).code, 0);
}

#[tokio::test]
async fn rewriting_a_superseded_citation_to_its_successor_fails_as_a_removal() {
    let (env, repo, agent) = setup().await;
    let old = create(&agent, &repo, "line-rounding", &["src/tax.rs"]).await;
    write_file(&repo, "src/tax.rs", &format!("// Decision: {old}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");
    let new = revise(&agent, &repo, "line-rounding", &["src/tax.rs"], &[&old], "Round in cents.").await;
    assert_ne!(new, old);

    write_file(&repo, "src/tax.rs", &format!("// Decision: {new}\nfn round() {{}}\n"));
    stage_all(&repo);

    let out = env.adrhub(&repo, &["check"]);
    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains(&old), "{out:?}");
}

#[tokio::test]
async fn a_rejected_record_still_keeps_its_citations() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["src/tax.rs"]).await;
    write_file(&repo, "src/tax.rs", &format!("// Decision: {id}\nfn round() {{}}\n"));
    commit_all(&repo, "round per line");
    env.set_status(&id, "rejected").await;

    write_file(&repo, "src/tax.rs", "fn round() {}\n");
    stage_all(&repo);

    assert_eq!(env.adrhub(&repo, &["check"]).code, 1);
}

#[tokio::test]
async fn a_removed_sql_comment_line_is_not_mistaken_for_a_file_header() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["db"]).await;
    write_file(&repo, "db/q.sql", &format!("select 1;\n-- tidy me\n-- Decision: {id}\n"));
    commit_all(&repo, "query");

    // Both lines removed: in the diff `-- tidy me` reads `--- tidy me`, like a file header.
    write_file(&repo, "db/q.sql", "select 1;\n");
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains("db/q.sql:3"), "{out:?}");
}

// --- What governs the change, for Decision Review (ticket 07) ---

#[tokio::test]
async fn json_output_lists_the_records_that_govern_the_change() {
    let (env, repo, agent) = setup().await;
    let tax = create(&agent, &repo, "line-rounding", &["src/tax"]).await;
    let billing = create(&agent, &repo, "billing-cycle", &["src/billing"]).await;
    let _unrelated = create(&agent, &repo, "ui-colours", &["ui"]).await;
    // Cited from a file it does not Affect: cited records govern too.
    write_file(&repo, "src/tax/total.rs", "fn total() {}\n");
    write_file(&repo, "docs/notes.md", &format!("<!-- see {billing} -->\n"));
    stage_all(&repo);

    let out = env.adrhub(&repo, &["check", "--json"]);
    let report: serde_json::Value = serde_json::from_str(&out.stdout).expect("JSON report");
    let mut governed: Vec<String> = report["governed"]
        .as_array()
        .expect("governed")
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    governed.sort();
    let mut expected = vec![tax, billing];
    expected.sort();
    assert_eq!(governed, expected, "{report}");
}

#[tokio::test]
async fn a_change_no_record_governs_reports_none() {
    let (env, repo, agent) = setup().await;
    create(&agent, &repo, "line-rounding", &["src/tax"]).await;
    write_file(&repo, "docs/notes.md", "nothing to see\n");
    stage_all(&repo);

    let out = env.adrhub(&repo, &["check", "--json"]);
    let report: serde_json::Value = serde_json::from_str(&out.stdout).expect("JSON report");
    assert_eq!(report["governed"], serde_json::json!([]), "{report}");
    assert!(env.adrhub(&repo, &["check"]).stdout.contains("No Decision Record governs"));
}

#[tokio::test]
async fn a_superseded_citation_governs_through_its_latest_record() {
    let (env, repo, agent) = setup().await;
    let old = create(&agent, &repo, "line-rounding", &["src/tax"]).await;
    let new = revise(&agent, &repo, "line-rounding", &["src/tax"], &[&old], "Round in cents.").await;
    write_file(&repo, "docs/notes.md", &format!("<!-- see {old} -->\n"));
    stage_all(&repo);

    let out = env.adrhub(&repo, &["check", "--json"]);
    let report: serde_json::Value = serde_json::from_str(&out.stdout).expect("JSON report");
    assert_eq!(report["governed"], serde_json::json!([new]), "{report}");
}

// --- Review findings ---

#[tokio::test]
async fn files_with_non_ascii_names_are_checked_like_any_other() {
    let (env, repo, agent) = setup().await;
    let id = create(&agent, &repo, "line-rounding", &["docs"]).await;
    write_file(&repo, "docs/café.md", &format!("<!-- Decision: {id} -->\nhello\n"));
    stage_all(&repo);
    assert_eq!(env.adrhub(&repo, &["check"]).code, 0, "adding lines is fine");
    commit_all(&repo, "notes");

    write_file(&repo, "docs/café.md", "hello\n");
    stage_all(&repo);
    let out = env.adrhub(&repo, &["check"]);

    assert_eq!(out.code, 1, "{out:?}");
    assert!(out.stdout.contains("docs/café.md:1"), "{out:?}");
}

#[tokio::test]
async fn a_submodule_bump_does_not_stop_the_check() {
    let (mut env, repo, _agent) = setup().await;
    let library = env.repo(None, None);
    write_file(&library, "lib.rs", "fn a() {}\n");
    commit_all(&library, "one");
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo)
        .args(["-c", "protocol.file.allow=always", "submodule", "add", "-q"])
        .arg(&library)
        .arg("vendor/lib")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(status.success());
    commit_all(&repo, "add submodule");

    write_file(&library, "lib.rs", "fn b() {}\n");
    commit_all(&library, "two");
    let pull = std::process::Command::new("git")
        .arg("-C")
        .arg(repo.join("vendor/lib"))
        .args(["pull", "-q"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(pull.success());
    stage_all(&repo);

    let out = env.adrhub(&repo, &["check"]);
    assert_eq!(out.code, 0, "{out:?}");
}
