//! Lookup by Files and Default Results, through the MCP tool interface (ticket 05).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

type Conn = RunningService<RoleClient, Agent>;

/// Creates a minimal valid record governing `affects`; returns its ADR ID.
async fn create(agent: &Conn, repo: &PathBuf, functional_name: &str, affects: &[&str]) -> String {
    create_with(agent, repo, functional_name, affects, &[]).await
}

async fn create_with(
    agent: &Conn,
    repo: &PathBuf,
    functional_name: &str,
    affects: &[&str],
    supersedes: &[&str],
) -> String {
    let text = call(
        agent,
        "create_adr",
        with_spec(
            agent,
            json!({
                "repo_path": repo,
                "functional_name": functional_name,
                "title": format!("Title of {functional_name}"),
                "problem_statement": "Invoice totals disagree with the tax authority by a cent.",
                "decisions_taken": "Round tax on each line, then sum.",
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
        .to_owned()
}

/// The ADR IDs a list response names, one `- \`ID\` · ...` line per record, in order.
fn listed_ids(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.strip_prefix("- `"))
        .filter_map(|l| l.split('`').next())
        .map(str::to_owned)
        .collect()
}

async fn for_files(agent: &Conn, repo: &PathBuf, paths: Value) -> common::ToolOutput {
    for_files_with(agent, repo, paths, json!({})).await
}

async fn for_files_with(
    agent: &Conn,
    repo: &PathBuf,
    paths: Value,
    flags: Value,
) -> common::ToolOutput {
    let mut args = json!({ "repo_path": repo, "paths": paths });
    if let (Value::Object(a), Value::Object(f)) = (&mut args, flags) {
        a.extend(f);
    }
    call(agent, "get_adrs_for_files", args).await
}

struct Setup {
    env: TestEnv,
    sam: PathBuf,
}

async fn setup() -> Setup {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    env.create_concepts(&sam, &["Tax Rounding"]).await;
    Setup { env, sam }
}

#[tokio::test]
async fn a_folder_entry_covers_files_beneath_it_but_not_lookalike_siblings() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let folder = create(&agent, &sam, "folder", &["billing/tax"]).await;
    let file = create(&agent, &sam, "file", &["billing/taxes.rs"]).await;
    let other = create(&agent, &sam, "other", &["shipping"]).await;

    let ids = |paths: Value| {
        let (agent, sam) = (&agent, &sam);
        async move { listed_ids(&for_files(agent, sam, paths).await.ok()) }
    };

    assert_eq!(
        ids(json!(["billing/tax/rate.rs"])).await,
        std::slice::from_ref(&folder)
    );
    assert_eq!(
        ids(json!(["billing/tax/deep/x.rs"])).await,
        std::slice::from_ref(&folder)
    );
    assert_eq!(
        ids(json!(["billing/tax"])).await,
        std::slice::from_ref(&folder)
    );
    assert_eq!(ids(json!(["billing/taxes.rs"])).await, [file]);
    assert_eq!(ids(json!(["shipping/label.rs"])).await, [other]);
    // Neither a parent folder nor a path that merely shares a prefix is covered.
    assert!(ids(json!(["billing"])).await.is_empty());
    assert!(ids(json!(["billing/tax.rs"])).await.is_empty());
}

#[tokio::test]
async fn a_path_no_record_covers_says_so() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    create(&agent, &sam, "a", &["billing/tax"]).await;

    let text = for_files(&agent, &sam, json!(["docs/readme.md"]))
        .await
        .ok();

    assert!(listed_ids(&text).is_empty(), "{text}");
    assert!(text.contains("docs/readme.md"), "{text}");
    assert!(
        text.contains("include_rejected") && text.contains("include_superseded"),
        "{text}"
    );
}

#[tokio::test]
async fn trailing_slashes_on_entries_are_ignored_and_globs_are_literal() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let slashed = create(&agent, &sam, "slashed", &["billing/tax/"]).await;
    create(&agent, &sam, "glob", &["billing/*.rs"]).await;

    let text = for_files(&agent, &sam, json!(["billing/tax/rate.rs", "billing/a.rs"]))
        .await
        .ok();

    assert_eq!(listed_ids(&text), [slashed], "{text}");
}

#[tokio::test]
async fn absolute_and_dotted_paths_are_made_repo_relative() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, &sam, "a", &["billing/tax"]).await;

    // Files that don't exist yet are fine: an Agent asks before creating them.
    for path in [
        sam.join("billing/tax/new.rs").display().to_string(),
        "./billing/tax/new.rs".to_owned(),
        "billing/./other/../tax/new.rs".to_owned(),
    ] {
        let text = for_files(&agent, &sam, json!([path])).await.ok();
        assert_eq!(
            listed_ids(&text),
            std::slice::from_ref(&a),
            "{path}: {text}"
        );
    }
}

#[tokio::test]
async fn repo_path_inside_the_repo_still_resolves_paths_against_the_repo_root() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, &sam, "a", &["billing/tax"]).await;
    let sub = sam.join("billing");
    std::fs::create_dir_all(&sub).expect("make subfolder");

    let text = for_files(&agent, &sub, json!(["billing/tax/rate.rs"]))
        .await
        .ok();

    assert_eq!(listed_ids(&text), [a], "{text}");
}

#[tokio::test]
async fn paths_outside_the_repo_are_rejected() {
    let Setup { mut env, sam } = setup().await;
    let agent = env.connect().await;
    create(&agent, &sam, "a", &["billing/tax"]).await;
    let elsewhere = env.plain_dir().join("billing/tax/rate.rs");

    for path in [
        elsewhere.display().to_string(),
        "../billing/tax/rate.rs".to_owned(),
        "billing/../../x.rs".to_owned(),
    ] {
        let err = for_files(&agent, &sam, json!(["billing/tax/rate.rs", path]))
            .await
            .err();
        assert!(err.contains(&path), "{path}: {err}");
        assert!(err.contains("outside"), "{path}: {err}");
        assert!(err.contains(&sam.display().to_string()), "{path}: {err}");
    }
}

#[tokio::test]
async fn no_paths_is_an_error() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;

    let err = for_files(&agent, &sam, json!(["  "])).await.err();

    assert!(err.contains("paths"), "{err}");
}

#[tokio::test]
async fn each_record_is_returned_once_even_when_several_paths_match_it() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, &sam, "a", &["billing/tax", "billing/invoice.rs"]).await;
    let b = create(&agent, &sam, "b", &["shipping"]).await;

    let text = for_files(
        &agent,
        &sam,
        json!([
            "billing/tax/rate.rs",
            "billing/tax/round.rs",
            "billing/invoice.rs",
            "shipping/label.rs",
        ]),
    )
    .await
    .ok();

    assert_eq!(listed_ids(&text), [a.clone(), b], "{text}");
    // Each line shows the record's status and title.
    assert!(
        text.contains(&format!("- `{a}` · pending · Title of a")),
        "{text}"
    );
}

#[tokio::test]
async fn default_results_are_pending_and_accepted_and_flags_widen_them() {
    let Setup { env, sam } = setup().await;
    let agent = env.connect().await;
    let old = create(&agent, &sam, "old", &["billing/tax"]).await;
    let accepted = create(&agent, &sam, "accepted", &["billing"]).await;
    let rejected = create(&agent, &sam, "rejected", &["billing/tax/rate.rs"]).await;
    let pending = create_with(&agent, &sam, "pending", &["billing/tax"], &[&old]).await;
    env.set_status(&accepted, "accepted").await;
    env.set_status(&rejected, "rejected").await;

    let ids = |flags: Value| {
        let (agent, sam) = (&agent, &sam);
        async move {
            listed_ids(
                &for_files_with(agent, sam, json!(["billing/tax/rate.rs"]), flags)
                    .await
                    .ok(),
            )
        }
    };

    assert_eq!(ids(json!({})).await, [accepted.clone(), pending.clone()]);
    assert_eq!(
        ids(json!({ "include_rejected": true })).await,
        [accepted.clone(), rejected.clone(), pending.clone()]
    );
    assert_eq!(
        ids(json!({ "include_superseded": true })).await,
        [old.clone(), accepted.clone(), pending.clone()]
    );
    assert_eq!(
        ids(json!({ "include_rejected": true, "include_superseded": true })).await,
        [old, accepted, rejected, pending]
    );
}
