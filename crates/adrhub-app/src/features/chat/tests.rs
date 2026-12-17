//! The chat pane against the Agent crate with its fake driver, replaying the fixtures
//! recorded from the real `claude`.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use adrhub_agent::{
    Agent, AgentConfig, McpServer, ProjectId,
    fake::{FakeDriver, FakeInstallation, FakeScript, lines},
};
use gpui::{Entity, TestAppContext};
use serde_json::Value;
use tempfile::TempDir;

use super::*;

fn fixture(name: &str) -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../adrhub-agent/tests/fixtures")
        .join(format!("{name}.jsonl"));
    lines(&std::fs::read_to_string(path).unwrap())
}

fn agent(driver: &Arc<FakeDriver>) -> Agent {
    agent_with(driver, None)
}

/// An Agent whose Conversation records live in `records`, so a second one picks them up
/// the way the app does after a restart.
fn agent_with(driver: &Arc<FakeDriver>, records: Option<&Path>) -> Agent {
    let mut config = AgentConfig::new(
        driver.clone(),
        McpServer {
            url: "http://127.0.0.1:7419/mcp".into(),
            task_header: adrhub_mcp::TASK_HEADER.into(),
            project_header: adrhub_mcp::PROJECT_HEADER.into(),
            permission_prompt_tool: adrhub_mcp::PERMISSION_PROMPT_TOOL.into(),
        },
    );
    config.program = "claude".into();
    if let Some(dir) = records {
        config.records = Arc::new(adrhub_agent::records::JsonFileRecordStore::new(dir));
    }
    Agent::new(config).unwrap()
}

fn selection(path: &str) -> Selection {
    Selection { path: PathBuf::from(path), project: ProjectId(format!("git@bitbucket.org:team{path}.git")) }
}

fn open(cx: &mut TestAppContext, agent: Result<Agent, String>, store: Option<ChatStore>) -> Entity<ChatPane> {
    cx.executor().allow_parking();
    let pane = cx.new(|cx| ChatPane::new(agent, store, cx));
    settle(cx, &pane, |p| *p.availability() != Availability::Checking);
    pane
}

/// Runs the app until `done` holds; the fake Agent answers from its own threads.
fn settle(cx: &mut TestAppContext, pane: &Entity<ChatPane>, done: impl Fn(&ChatPane) -> bool) {
    for _ in 0..500 {
        cx.run_until_parked();
        if pane.read_with(cx, |p, _| done(p)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the chat pane did not settle");
}

fn turn_over(p: &ChatPane) -> bool {
    p.transcript().is_some_and(|t| !t.running && t.entries.len() > 1)
}

fn select(cx: &mut TestAppContext, pane: &Entity<ChatPane>, path: Option<&str>) {
    pane.update(cx, |p, cx| p.select(path.map(selection), cx));
}

fn send(cx: &mut TestAppContext, pane: &Entity<ChatPane>, text: &str) {
    pane.update(cx, |p, cx| p.send(text, cx));
}

#[gpui::test]
fn with_no_selection_nothing_can_be_sent(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    let pane = open(cx, Ok(agent(&driver)), None);
    assert_eq!(pane.read_with(cx, |p, _| p.availability().clone()), Availability::Ready);
    assert!(!pane.read_with(cx, |p, _| p.can_send()));
    send(cx, &pane, "Hello?");
    cx.run_until_parked();
    assert!(driver.launches().is_empty(), "no Agent is started without a Selected repository");
}

#[gpui::test]
fn a_message_streams_the_reply_and_tool_calls_into_the_selected_repositorys_chat(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let pane = open(cx, Ok(agent(&driver)), None);
    select(cx, &pane, Some("/r/shop"));

    send(cx, &pane, "What is in notes.txt?");
    settle(cx, &pane, turn_over);

    let entries = pane.read_with(cx, |p, _| p.transcript().unwrap().entries.clone());
    assert_eq!(entries[0], Entry::User("What is in notes.txt?".into()));
    assert_eq!(entries[1], Entry::Tool { tool: "Read".into(), target: Some("/project/notes.txt".into()) });
    assert_eq!(entries[2], Entry::Agent("The file notes.txt contains the text \"hello world\".".into()));

    let launch = &driver.launches()[0];
    assert_eq!(launch.working_folder, Path::new("/r/shop"), "the Agent runs in the Selected repository");
    let mcp: Value = serde_json::from_str(launch.flag_value("--mcp-config").unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["adrhub"]["headers"]["x-adrhub-project"], "/r/shop");
}

#[gpui::test]
fn each_repository_has_its_own_current_chat(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let pane = open(cx, Ok(agent(&driver)), None);
    select(cx, &pane, Some("/r/shop"));
    send(cx, &pane, "What is in notes.txt?");

    // Switch away while the reply is still being written; it keeps arriving.
    select(cx, &pane, Some("/r/bank"));
    assert!(pane.read_with(cx, |p, _| p.transcript().is_none()));
    assert!(pane.read_with(cx, |p, _| p.can_send()), "another repository's reply does not block this one");

    select(cx, &pane, Some("/r/shop"));
    settle(cx, &pane, turn_over);
    assert_eq!(pane.read_with(cx, |p, _| p.transcript().unwrap().entries.len()), 3);
}

#[gpui::test]
fn the_draft_belongs_to_its_repository_and_is_cleared_by_sending(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let pane = open(cx, Ok(agent(&driver)), None);
    select(cx, &pane, Some("/r/shop"));
    pane.update(cx, |p, cx| p.set_draft("half a thought", cx));
    select(cx, &pane, Some("/r/bank"));
    assert_eq!(pane.read_with(cx, |p, _| p.draft().to_owned()), "");
    select(cx, &pane, Some("/r/shop"));
    assert_eq!(pane.read_with(cx, |p, _| p.draft().to_owned()), "half a thought");

    pane.update(cx, |p, cx| p.send_draft(cx));
    assert_eq!(pane.read_with(cx, |p, _| p.draft().to_owned()), "");
    settle(cx, &pane, turn_over);
}

#[gpui::test]
fn new_chat_starts_a_fresh_conversation(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let pane = open(cx, Ok(agent(&driver)), None);
    select(cx, &pane, Some("/r/shop"));
    send(cx, &pane, "What is in notes.txt?");
    settle(cx, &pane, turn_over);

    pane.update(cx, |p, cx| p.new_chat(cx));
    assert!(pane.read_with(cx, |p, _| p.transcript().unwrap().is_empty()));
    send(cx, &pane, "And again?");
    settle(cx, &pane, turn_over);

    let launches = driver.launches();
    assert_eq!(launches.len(), 2);
    assert_ne!(launches[0].flag_value("--session-id"), launches[1].flag_value("--session-id"));
}

#[gpui::test]
fn the_current_chat_comes_back_after_a_restart_and_resumes_the_same_conversation(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let records = dir.path().join("conversations");
    std::fs::create_dir_all(&records).unwrap();
    let store = ChatStore::new(dir.path(), "sam@example.com");

    let before = Arc::new(FakeDriver::new());
    before.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let first = open(cx, Ok(agent_with(&before, Some(&records))), Some(store.clone()));
    select(cx, &first, Some("/r/shop"));
    send(cx, &first, "What is in notes.txt?");
    settle(cx, &first, turn_over);
    let id = before.launches()[0].flag_value("--session-id").unwrap().to_owned();
    drop(first);

    // The app restarts: a new Agent and a new pane read what was saved.
    let after = Arc::new(FakeDriver::new());
    after.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let second = open(cx, Ok(agent_with(&after, Some(&records))), Some(store));
    select(cx, &second, Some("/r/shop"));
    assert_eq!(second.read_with(cx, |p, _| p.transcript().unwrap().entries.len()), 3);

    send(cx, &second, "Thanks, and the other file?");
    settle(cx, &second, |p| p.transcript().is_some_and(|t| !t.running && t.entries.len() > 4));
    let launch = &after.launches()[0];
    assert_eq!(launch.flag_value("--resume"), Some(id.as_str()), "the same Conversation is resumed");
    assert!(launch.flag_value("--append-system-prompt").is_some(), "with today's Chat setup");
}

#[gpui::test]
fn a_permission_request_is_approved_inline(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(
        FakeScript::new()
            .on_user_message(fixture("chat_permission_request"))
            .on_control_response(fixture("chat_permission_allowed")),
    );
    let pane = open(cx, Ok(agent(&driver)), None);
    select(cx, &pane, Some("/r/shop"));
    send(cx, &pane, "Create a.txt");
    settle(cx, &pane, |p| {
        p.transcript().is_some_and(|t| t.entries.iter().any(|e| matches!(e, Entry::Permission(_))))
    });

    let request = pane.read_with(cx, |p, _| {
        p.transcript()
            .unwrap()
            .entries
            .iter()
            .find_map(|e| match e {
                Entry::Permission(p) => Some(p.clone()),
                _ => None,
            })
            .unwrap()
    });
    assert_eq!(request.decision, Decision::Waiting);
    pane.update(cx, |p, cx| p.decide(&request.request_id, true, cx));
    settle(cx, &pane, |p| p.transcript().is_some_and(|t| !t.running));

    let decided = pane.read_with(cx, |p, _| {
        p.transcript().unwrap().entries.iter().any(|e| {
            matches!(e, Entry::Permission(Permission { decision: Decision::Approved, .. }))
        })
    });
    assert!(decided);
    assert!(driver.written(0).iter().any(|l| l.contains("control_response") && l.contains("allow")));
}

#[gpui::test]
fn a_missing_claude_code_is_shown_in_place_of_the_input(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::with_installation(FakeInstallation::Missing));
    let pane = open(cx, Ok(agent(&driver)), None);
    select(cx, &pane, Some("/r/shop"));
    match pane.read_with(cx, |p, _| p.availability().clone()) {
        Availability::Unavailable(why) => assert!(why.contains("not installed"), "{why}"),
        other => panic!("expected Unavailable, got {other:?}"),
    }
    assert!(!pane.read_with(cx, |p, _| p.can_send()));
}

#[gpui::test]
fn signed_out_claude_code_is_shown_in_place_of_the_input(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::with_installation(FakeInstallation::Installed {
        version: "9.9.9".into(),
        signed_in: false,
    }));
    let pane = open(cx, Ok(agent(&driver)), None);
    match pane.read_with(cx, |p, _| p.availability().clone()) {
        Availability::Unavailable(why) => assert!(why.contains("not signed in"), "{why}"),
        other => panic!("expected Unavailable, got {other:?}"),
    }
}

#[gpui::test]
fn an_agent_that_could_not_start_says_why(cx: &mut TestAppContext) {
    let pane = open(cx, Err("could not reach the Local DB".into()), None);
    match pane.read_with(cx, |p, _| p.availability().clone()) {
        Availability::Unavailable(why) => assert!(why.contains("could not reach the Local DB"), "{why}"),
        other => panic!("expected Unavailable, got {other:?}"),
    }
}

#[gpui::test]
fn the_pane_draws_suggestions_only_while_the_chat_is_empty(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let agent = agent(&driver);
    cx.executor().allow_parking();
    let (pane, vcx) = cx.add_window_view(|_, cx| ChatPane::new(Ok(agent), None, cx));
    for _ in 0..200 {
        vcx.run_until_parked();
        if pane.read_with(vcx, |p, _| *p.availability() == Availability::Ready) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    pane.update(vcx, |p, cx| p.select(Some(selection("/r/shop")), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("chat-suggestion-0").is_some());
    assert!(vcx.debug_bounds("chat-input").is_some());

    let chip = vcx.debug_bounds("chat-suggestion-0").unwrap();
    vcx.simulate_click(chip.center(), gpui::Modifiers::none());
    for _ in 0..500 {
        vcx.run_until_parked();
        if pane.read_with(vcx, |p, _| turn_over(p)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        pane.read_with(vcx, |p, _| p.transcript().unwrap().entries[0].clone()),
        Entry::User(SUGGESTIONS[0].into())
    );
    assert!(vcx.debug_bounds("chat-suggestion-0").is_none());
    assert!(vcx.debug_bounds("new-chat").is_some());
}

#[gpui::test]
fn with_no_selection_the_input_is_disabled_and_says_so(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    let (pane, vcx) = cx.add_window_view(|_, cx| ChatPane::new(Ok(agent), None, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("chat-input").is_some());
    assert!(vcx.debug_bounds("chat-send").is_none());
    assert!(pane.read_with(vcx, |p, _| p.selection().is_none()));
    assert_eq!(NO_SELECTION_PLACEHOLDER, "Select a repository to chat about it");
}
