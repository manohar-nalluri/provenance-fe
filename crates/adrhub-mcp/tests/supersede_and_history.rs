//! Superseding, chain-following Lookup by ID and history, through the MCP tool interface
//! (ticket 03).

mod common;

use std::path::PathBuf;

use common::{Agent, TestEnv, call, with_spec};
use rmcp::{RoleClient, service::RunningService};
use serde_json::{Value, json};

/// Worked examples: first 8 hex characters of SHA-256 of the lowercased, trimmed email.
const SAM_HASH: &str = "cd25a617"; // sam@example.com
const ALEX_HASH: &str = "6db61e6d"; // alex@example.com

const PROJECT: &str = "github.com/acme/widgets";
const ORIGIN: &str = "git@github.com:acme/widgets.git";

type Conn = RunningService<RoleClient, Agent>;

/// A minimal valid `create_adr` call for `repo`, with `extra` fields merged in.
fn adr_args(repo: &PathBuf, functional_name: &str, extra: Value) -> Value {
    let mut args = json!({
        "repo_path": repo,
        "functional_name": functional_name,
        "title": format!("Title of {functional_name}"),
        "problem_statement": "Invoice totals disagree with the tax authority by a cent.",
        "decisions_taken": "Round tax on each line, then sum.",
        "affects": ["src/billing/tax"],
        "concepts": ["Tax Rounding"],
    });
    if let (Value::Object(base), Value::Object(extra)) = (&mut args, extra) {
        base.extend(extra);
    }
    args
}

async fn create(agent: &Conn, args: Value) -> String {
    let args = with_spec(agent, args).await;
    let text = call(agent, "create_adr", args).await.ok();
    field(&text, "ID")
}

/// The value of a `**Name:** value` line.
#[track_caller]
fn field(markdown: &str, name: &str) -> String {
    let prefix = format!("**{name}:** ");
    markdown
        .lines()
        .find_map(|l| l.strip_prefix(prefix.as_str()))
        .unwrap_or_else(|| panic!("no {name} line in: {markdown}"))
        .trim()
        .to_owned()
}

async fn get_adr(agent: &Conn, repo: &PathBuf, id: &str) -> String {
    call(agent, "get_adr", json!({ "repo_path": repo, "id": id }))
        .await
        .ok()
}

async fn history(agent: &Conn, repo: &PathBuf, id: &str) -> String {
    call(
        agent,
        "get_adr_history",
        json!({ "repo_path": repo, "id": id }),
    )
    .await
    .ok()
}

/// The tree lines of a history (`- ` entries), as (indent, text after the bullet).
fn tree(history: &str) -> Vec<(usize, String)> {
    history
        .lines()
        .filter_map(|l| {
            let trimmed = l.trim_start();
            let entry = trimmed.strip_prefix("- ")?;
            Some((l.len() - trimmed.len(), entry.to_owned()))
        })
        .collect()
}

struct Setup {
    env: TestEnv,
    sam: PathBuf,
    alex: PathBuf,
}

async fn setup() -> Setup {
    let mut env = TestEnv::new().await;
    env.link_project(PROJECT).await;
    let sam = env.repo(Some(ORIGIN), Some("sam@example.com"));
    let alex = env.repo(Some(ORIGIN), Some("alex@example.com"));
    env.create_concepts(&sam, &["Tax Rounding"]).await;
    Setup { env, sam, alex }
}

#[tokio::test]
async fn superseding_links_both_records_and_supersedes_at_once() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;
    let old = create(&agent, adr_args(&sam, "round-total", json!({}))).await;

    let text = call(
        &agent,
        "create_adr",
        adr_args(&sam, "round-per-line", json!({ "supersedes": [old] })),
    )
    .await
    .ok();
    let new = field(&text, "ID");

    assert_eq!(field(&text, "Status"), "pending");
    assert_eq!(field(&text, "Supersedes"), old);
    assert_eq!(field(&text, "Superseded by"), "none");

    // The old record is Superseded straight away, though the new one is only Pending.
    let h = history(&agent, &sam, &old).await;
    let lines = tree(&h);
    assert_eq!(lines.len(), 2, "{h}");
    assert!(
        lines[0].1.starts_with(&format!("`{old}` · superseded ·")),
        "{h}"
    );
    assert!(
        lines[1].1.starts_with(&format!("`{new}` · pending ·")),
        "{h}"
    );
}

#[tokio::test]
async fn get_adr_on_a_superseded_id_returns_the_end_of_the_chain_with_a_note() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, adr_args(&sam, "a", json!({}))).await;
    let b = create(&agent, adr_args(&sam, "b", json!({ "supersedes": [a] }))).await;
    let c = create(&agent, adr_args(&sam, "c", json!({ "supersedes": [b] }))).await;

    let text = get_adr(&agent, &sam, &a).await;
    assert_eq!(field(&text, "ID"), c);
    assert_eq!(field(&text, "Supersedes"), b);
    let note = text.lines().next().unwrap();
    assert!(note.contains(&a) && note.contains("Superseded"), "{text}");

    // The tip itself, asked directly, carries no note.
    let text = get_adr(&agent, &sam, &c).await;
    assert!(text.starts_with("**Status:**"), "{text}");
}

#[tokio::test]
async fn a_rejected_tip_shows_its_status() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, adr_args(&sam, "a", json!({}))).await;
    let b = create(&agent, adr_args(&sam, "b", json!({ "supersedes": [a] }))).await;
    env.set_status(&b, "rejected").await;

    let text = get_adr(&agent, &sam, &a).await;
    assert_eq!(field(&text, "ID"), b);
    assert_eq!(field(&text, "Status"), "rejected");
}

#[tokio::test]
async fn one_record_may_supersede_several_and_history_shows_the_merge() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, adr_args(&sam, "a", json!({}))).await;
    let b = create(&agent, adr_args(&sam, "b", json!({}))).await;
    let c = create(&agent, adr_args(&sam, "c", json!({ "supersedes": [a, b] }))).await;
    let d = create(&agent, adr_args(&sam, "d", json!({ "supersedes": [c] }))).await;

    // Both merged records now lead to the latest record.
    assert_eq!(field(&get_adr(&agent, &sam, &a).await, "ID"), d);
    assert_eq!(field(&get_adr(&agent, &sam, &b).await, "ID"), d);
    assert_eq!(field(&get_adr(&agent, &sam, &d).await, "Supersedes"), c,);

    // Asked from one branch, the history still shows the other branch of the merge.
    let h = history(&agent, &sam, &b).await;
    let lines = tree(&h);
    assert_eq!(lines.len(), 4, "{h}");
    // Oldest first; deeper indentation = older.
    let (ia, la) = &lines[0];
    let (ib, lb) = &lines[1];
    let (ic, lc) = &lines[2];
    let (id, ld) = &lines[3];
    assert!(
        la.starts_with(&format!("`{a}` · superseded · Title of a")),
        "{h}"
    );
    assert!(
        lb.starts_with(&format!("`{b}` · superseded · Title of b")),
        "{h}"
    );
    assert!(
        lc.starts_with(&format!("`{c}` · superseded · Title of c")),
        "{h}"
    );
    assert!(
        ld.starts_with(&format!("`{d}` · pending · Title of d")),
        "{h}"
    );
    assert_eq!(ia, ib);
    assert!(ia > ic && ic > id, "{h}");
    assert_eq!(*id, 0);
    assert!(lc.contains(&format!("supersedes `{a}`, `{b}`")), "{h}");
    assert!(ld.contains(&format!("supersedes `{c}`")), "{h}");
    assert!(lb.contains("asked"), "the asked record is marked: {h}");
    assert!(!ld.contains("asked"), "{h}");
}

#[tokio::test]
async fn history_from_the_middle_walks_both_ways() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, adr_args(&sam, "a", json!({}))).await;
    let b = create(&agent, adr_args(&sam, "b", json!({ "supersedes": [a] }))).await;
    let c = create(&agent, adr_args(&sam, "c", json!({ "supersedes": [b] }))).await;

    let h = history(&agent, &sam, &b).await;
    let ids: Vec<String> = tree(&h)
        .into_iter()
        .map(|(_, l)| l.split('`').nth(1).unwrap().to_owned())
        .collect();
    assert_eq!(ids, [a, b, c], "{h}");
}

#[tokio::test]
async fn history_of_a_record_never_superseded_is_just_itself() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, adr_args(&sam, "a", json!({}))).await;

    let h = history(&agent, &sam, &a).await;
    let lines = tree(&h);
    assert_eq!(lines.len(), 1, "{h}");
    assert_eq!(lines[0].0, 0);
    assert!(
        lines[0]
            .1
            .starts_with(&format!("`{a}` · pending · Title of a")),
        "{h}"
    );
}

#[tokio::test]
async fn history_of_an_unknown_id_is_not_found() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;

    let err = call(
        &agent,
        "get_adr_history",
        json!({ "repo_path": sam, "id": format!("{SAM_HASH}_ADR_404_nothing") }),
    )
    .await
    .err();
    assert!(err.contains("not found"), "{err}");
}

#[tokio::test]
async fn pending_accepted_and_rejected_records_of_any_author_can_be_superseded() {
    let Setup { env, sam, alex } = setup().await;
    let agent = env.connect().await;
    let pending = create(&agent, adr_args(&alex, "pending-one", json!({}))).await;
    let accepted = create(&agent, adr_args(&alex, "accepted-one", json!({}))).await;
    let rejected = create(&agent, adr_args(&alex, "rejected-one", json!({}))).await;
    env.set_status(&accepted, "accepted").await;
    env.set_status(&rejected, "rejected").await;
    assert!(pending.starts_with(ALEX_HASH));

    let new = create(
        &agent,
        adr_args(
            &sam,
            "replace-all",
            json!({ "supersedes": [pending, accepted, rejected] }),
        ),
    )
    .await;
    assert!(new.starts_with(SAM_HASH), "{new}");

    for old in [&pending, &accepted, &rejected] {
        assert_eq!(field(&get_adr(&agent, &sam, old).await, "ID"), new);
    }
    let h = history(&agent, &sam, &rejected).await;
    for old in [&pending, &accepted, &rejected] {
        assert!(
            h.contains(&format!("`{old}` · superseded ·")),
            "{old} should be superseded: {h}"
        );
    }
}

#[tokio::test]
async fn superseding_an_already_superseded_record_fails_and_changes_nothing() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, adr_args(&sam, "a", json!({}))).await;
    let b = create(&agent, adr_args(&sam, "b", json!({ "supersedes": [a] }))).await;
    let other = create(&agent, adr_args(&sam, "other", json!({}))).await;
    let history_before = history(&agent, &sam, &a).await;

    let err = call(
        &agent,
        "create_adr",
        adr_args(
            &sam,
            "late",
            json!({ "supersedes": [other, a], "concepts": ["Brand New Concept"] }),
        ),
    )
    .await
    .err();
    assert!(
        err.contains(&a) && err.contains(&b),
        "names the replacement: {err}"
    );

    assert_no_trace_of_failed_create(&agent, &sam, &other, "Brand New Concept").await;
    assert_eq!(history(&agent, &sam, &a).await, history_before);
    // The failed create used no Number: the next one is 004 (a, b, other came first).
    let next = create(&agent, adr_args(&sam, "next", json!({}))).await;
    assert_eq!(next, format!("{SAM_HASH}_ADR_004_next"));
}

#[tokio::test]
async fn superseding_a_missing_record_fails_and_changes_nothing() {
    let Setup { env, sam, .. } = setup().await;
    let agent = env.connect().await;
    let a = create(&agent, adr_args(&sam, "a", json!({}))).await;
    let missing = format!("{SAM_HASH}_ADR_099_never-made");

    let err = call(
        &agent,
        "create_adr",
        adr_args(
            &sam,
            "late",
            json!({ "supersedes": [a, missing], "concepts": ["Brand New Concept"] }),
        ),
    )
    .await
    .err();
    assert!(err.contains(&missing) && err.contains("not found"), "{err}");

    assert_no_trace_of_failed_create(&agent, &sam, &a, "Brand New Concept").await;
    let next = create(&agent, adr_args(&sam, "next", json!({}))).await;
    assert_eq!(next, format!("{SAM_HASH}_ADR_002_next"));
}

/// After a failed create: `target` is untouched and the new Concept never reached the glossary.
async fn assert_no_trace_of_failed_create(
    agent: &Conn,
    repo: &PathBuf,
    target: &str,
    concept: &str,
) {
    let text = get_adr(agent, repo, target).await;
    assert_eq!(field(&text, "ID"), target, "target still current: {text}");
    assert_eq!(field(&text, "Status"), "pending");
    assert_eq!(field(&text, "Superseded by"), "none");
    let concepts = call(agent, "get_concepts", json!({ "repo_path": repo }))
        .await
        .ok();
    assert!(!concepts.contains(concept), "{concepts}");
}

#[tokio::test]
async fn a_superseded_record_of_another_project_cannot_be_named() {
    let Setup { mut env, sam, .. } = setup().await;
    env.link_project("github.com/acme/other").await;
    let elsewhere = env.repo(
        Some("https://github.com/acme/other.git"),
        Some("sam@example.com"),
    );
    env.create_concepts(&elsewhere, &["Tax Rounding"]).await;
    let agent = env.connect().await;
    let foreign = create(&agent, adr_args(&elsewhere, "foreign", json!({}))).await;

    let err = call(
        &agent,
        "create_adr",
        adr_args(&sam, "local", json!({ "supersedes": [foreign] })),
    )
    .await
    .err();
    assert!(err.contains("not found"), "{err}");
    let text = get_adr(&agent, &elsewhere, &foreign).await;
    assert_eq!(field(&text, "Status"), "pending");
}

#[tokio::test]
async fn two_records_racing_to_supersede_the_same_one_cannot_both_win() {
    let Setup { env, sam, alex } = setup().await;
    let first = env.connect().await;
    let second = env.connect().await;
    let old = create(&first, adr_args(&sam, "old", json!({}))).await;

    let (a, b) = tokio::join!(
        call(
            &first,
            "create_adr",
            adr_args(&sam, "mine", json!({ "supersedes": [old] }))
        ),
        call(
            &second,
            "create_adr",
            adr_args(&alex, "theirs", json!({ "supersedes": [old] }))
        ),
    );
    let (winner, loser) = match (a.is_error, b.is_error) {
        (false, true) => (field(&a.text, "ID"), b.text),
        (true, false) => (field(&b.text, "ID"), a.text),
        _ => panic!("exactly one should win:\n{}\n---\n{}", a.text, b.text),
    };
    assert!(loser.contains(&winner), "names the winner: {loser}");
    assert_eq!(field(&get_adr(&first, &sam, &old).await, "ID"), winner);
}
