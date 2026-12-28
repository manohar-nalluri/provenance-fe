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
    let mut config = agent_config(driver);
    if let Some(dir) = records {
        config.records = Arc::new(adrhub_agent::records::JsonFileRecordStore::new(dir));
    }
    Agent::new(config).unwrap()
}

fn agent_config(driver: &Arc<impl adrhub_agent::driver::ProcessDriver + 'static>) -> AgentConfig {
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
    config.adapter = Arc::new(adrhub_agent::acp::adapter::Adapter::at("claude-agent-acp"));
    config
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
fn an_empty_chat_shows_only_the_input_and_no_suggestions(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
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
    assert!(vcx.debug_bounds("chat-input").is_some());
    assert!(vcx.debug_bounds("chat-suggestion-0").is_none());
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

fn ready_window<'a>(
    cx: &'a mut TestAppContext,
    driver: &Arc<FakeDriver>,
) -> (Entity<ChatPane>, &'a mut gpui::VisualTestContext) {
    let agent = agent(driver);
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
    (pane, vcx)
}

fn focus_input(vcx: &mut gpui::VisualTestContext) {
    let input = vcx.debug_bounds("chat-input").expect("the input is drawn");
    vcx.simulate_click(input.center(), gpui::Modifiers::none());
}

fn draft_of(pane: &Entity<ChatPane>, vcx: &mut gpui::VisualTestContext) -> String {
    pane.read_with(vcx, |p, _| p.draft().to_owned())
}

#[gpui::test]
fn typed_capital_letters_should_keep_their_case(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    vcx.simulate_input("Hello World");
    assert_eq!(draft_of(&pane, vcx), "Hello World");
}

#[gpui::test]
fn clicking_the_empty_input_should_show_the_caret(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    let shown = |pane: &Entity<ChatPane>, vcx: &mut gpui::VisualTestContext| {
        vcx.update(|window, cx| pane.read(cx).caret_shown(window))
    };
    assert!(!shown(&pane, vcx), "no caret before the box has focus");
    focus_input(vcx);
    assert!(shown(&pane, vcx));
    assert_eq!(draft_of(&pane, vcx), "", "the box is still empty");
}

#[gpui::test]
fn the_arrow_keys_should_move_the_caret_and_typing_should_insert_there(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    vcx.simulate_input("ab");
    vcx.simulate_keystrokes("left");
    vcx.simulate_input("X");
    assert_eq!(draft_of(&pane, vcx), "aXb");
    vcx.simulate_keystrokes("right right");
    vcx.simulate_input("Y");
    assert_eq!(draft_of(&pane, vcx), "aXbY");
}

#[gpui::test]
fn backspace_and_delete_should_edit_around_the_caret(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    vcx.simulate_input("abc");
    vcx.simulate_keystrokes("left backspace");
    assert_eq!(draft_of(&pane, vcx), "ac");
    vcx.simulate_keystrokes("delete");
    assert_eq!(draft_of(&pane, vcx), "a");
}

#[gpui::test]
fn enter_should_send_and_clear_the_draft(cx: &mut TestAppContext) {
    let driver = Arc::new(FakeDriver::new());
    let (pane, vcx) = ready_window(cx, &driver);
    focus_input(vcx);
    vcx.simulate_input("hi there");
    vcx.simulate_keystrokes("enter");
    assert_eq!(draft_of(&pane, vcx), "");
    let first = pane.read_with(vcx, |p, _| p.transcript().map(|t| t.entries[0].clone()));
    assert_eq!(first, Some(Entry::User("hi there".into())));
}

#[gpui::test]
fn shift_enter_should_insert_a_newline_without_sending(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    vcx.simulate_input("a");
    vcx.simulate_keystrokes("shift-enter");
    vcx.simulate_input("b");
    assert_eq!(draft_of(&pane, vcx), "a\nb");
    assert!(pane.read_with(vcx, |p, _| p.transcript().is_none_or(|t| t.is_empty())));
}

#[gpui::test]
fn enter_on_a_blank_draft_should_not_send(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    vcx.simulate_keystrokes("enter");
    vcx.simulate_input("   ");
    vcx.simulate_keystrokes("enter");
    assert!(pane.read_with(vcx, |p, _| p.transcript().is_none_or(|t| t.is_empty())));
}

#[gpui::test]
fn enter_while_a_reply_is_running_should_not_send_again(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    vcx.simulate_input("one");
    vcx.simulate_keystrokes("enter");
    assert!(pane.read_with(vcx, |p, _| p.is_running()));
    vcx.simulate_input("two");
    vcx.simulate_keystrokes("enter");
    let users = pane.read_with(vcx, |p, _| {
        p.transcript().unwrap().entries.iter().filter(|e| matches!(e, Entry::User(_))).count()
    });
    assert_eq!(users, 1);
    assert_eq!(draft_of(&pane, vcx), "two", "the unsent text stays in the box");
}

#[gpui::test]
fn the_send_button_should_send_when_clicked_and_be_inert_when_blank(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    let button = vcx.debug_bounds("chat-send").expect("the send button is drawn");
    vcx.simulate_click(button.center(), gpui::Modifiers::none());
    assert!(pane.read_with(vcx, |p, _| p.transcript().is_none_or(|t| t.is_empty())), "blank draft: nothing sent");
    vcx.simulate_input("ping");
    let button = vcx.debug_bounds("chat-send").unwrap();
    vcx.simulate_click(button.center(), gpui::Modifiers::none());
    assert_eq!(
        pane.read_with(vcx, |p, _| p.transcript().map(|t| t.entries[0].clone())),
        Some(Entry::User("ping".into()))
    );
}

#[gpui::test]
fn a_running_reply_should_swap_the_send_button_for_stop(cx: &mut TestAppContext) {
    let (_, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    assert!(vcx.debug_bounds("chat-stop").is_none());
    vcx.simulate_input("go");
    vcx.simulate_keystrokes("enter");
    assert!(vcx.debug_bounds("chat-stop").is_some());
    assert!(vcx.debug_bounds("chat-send").is_none());
}

#[test]
fn the_input_should_grow_to_six_lines_then_scroll() {
    assert_eq!(view::visible_lines(1), 1);
    assert_eq!(view::visible_lines(3), 3);
    assert_eq!(view::visible_lines(6), 6);
    assert_eq!(view::visible_lines(40), 6);
}

#[gpui::test]
fn clicking_the_empty_input_should_keep_the_placeholder_and_caret_in_view(cx: &mut TestAppContext) {
    let (pane, vcx) = ready_window(cx, &Arc::new(FakeDriver::new()));
    focus_input(vcx);
    vcx.run_until_parked();
    let (offset, max) = pane.read_with(vcx, |p, _| (p.scroll_input.offset(), p.scroll_input.max_offset()));
    assert_eq!(max.y, gpui::px(0.0), "the placeholder wraps and overflows the one-line box");
    assert_eq!(offset.y, gpui::px(0.0), "the box scrolled away from the caret");
}

#[gpui::test]
fn a_chat_over_acp_streams_its_reply_and_picks_up_after_a_restart(cx: &mut TestAppContext) {
    use adrhub_agent::{Connection, fake_acp::{FakeAcpAgent, Step}};
    let records = TempDir::new().unwrap();
    let chats = TempDir::new().unwrap();
    let store = ChatStore::new(chats.path(), "sam@example.com");
    let acp = Arc::new(FakeAcpAgent::with_turns([
        vec![Step::Tool { title: "Read".into(), input: serde_json::json!({"file_path": "a.md"}) }, Step::text("Hello.")],
        vec![Step::text("Still here.")],
    ]));
    let start = |connection| {
        let mut config = agent_config(&acp);
        config.connection = connection;
        config.records = Arc::new(adrhub_agent::records::JsonFileRecordStore::new(records.path()));
        Agent::new(config).unwrap()
    };
    let pane = open(cx, Ok(start(Connection::Acp)), Some(store.clone()));
    select(cx, &pane, Some("/r/shop"));
    send(cx, &pane, "Hi");
    settle(cx, &pane, turn_over);
    let entries = pane.read_with(cx, |p, _| p.transcript().unwrap().entries.clone());
    assert_eq!(
        entries,
        [
            Entry::User("Hi".into()),
            Entry::Tool { tool: "Read".into(), target: Some("a.md".into()) },
            Entry::Agent("Hello.".into()),
        ]
    );

    // After a restart the Chat stays on ACP, although new ones would use Headless.
    let pane = open(cx, Ok(start(Connection::Headless)), Some(store));
    select(cx, &pane, Some("/r/shop"));
    send(cx, &pane, "Are you there?");
    settle(cx, &pane, |p| turn_over(p) && p.transcript().unwrap().entries.len() > 4);
    let last = pane.read_with(cx, |p, _| p.transcript().unwrap().entries.last().cloned());
    assert_eq!(last, Some(Entry::Agent("Still here.".into())));
    assert_eq!(acp.params("session/resume")[0]["sessionId"], "session-1");
}

/// 84 of 200 bytes arrive, then the connection breaks.
struct BrokenDownload;

impl adrhub_agent::acp::adapter::Download for BrokenDownload {
    fn open(&self, _: &str) -> Result<(Box<dyn std::io::Read>, Option<u64>), String> {
        Ok((Box::new(BrokenBody { sent: false }), Some(200)))
    }
}

struct BrokenBody {
    sent: bool,
}

impl std::io::Read for BrokenBody {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        if std::mem::replace(&mut self.sent, true) {
            return Err(std::io::Error::other("connection lost"));
        }
        Ok(84)
    }
}

#[gpui::test]
fn getting_the_acp_adapter_shows_progress_and_a_failure_is_explained(cx: &mut TestAppContext) {
    use adrhub_agent::{Connection, acp::adapter::{Adapter, Release}};
    let dir = TempDir::new().unwrap();
    let mut config = agent_config(&Arc::new(FakeDriver::new()));
    config.connection = Connection::Acp;
    config.adapter = Arc::new(Adapter::new(dir.path(), Release::pinned(), Arc::new(BrokenDownload)));
    let pane = open(cx, Ok(Agent::new(config).unwrap()), None);
    select(cx, &pane, Some("/r/shop"));
    let shown = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = shown.clone();
    let _watching = cx.update(|cx| {
        cx.observe(&pane, move |pane, cx| seen.borrow_mut().push(pane.read(cx).preparing().map(String::from)))
    });

    send(cx, &pane, "Hello");
    settle(cx, &pane, turn_over);

    let shown = shown.borrow();
    assert!(shown.contains(&Some(format!("{PREPARING_LABEL} 0%"))), "{shown:?}");
    assert!(shown.contains(&Some(format!("{PREPARING_LABEL} 42%"))), "{shown:?}");
    assert_eq!(shown.last(), Some(&None));
    let last = pane.read_with(cx, |p, _| p.transcript().unwrap().entries.last().cloned());
    assert!(matches!(&last, Some(Entry::Error(why)) if why.contains("could not download the Claude adapter")), "{last:?}");
}

#[gpui::test]
fn a_reply_that_broke_off_offers_a_retry_that_sends_the_message_again_once(cx: &mut TestAppContext) {
    use adrhub_agent::{Connection, fake_acp::{FakeAcpAgent, Step}};
    let acp = Arc::new(FakeAcpAgent::with_turns([vec![Step::text("Beca"), Step::Exit], vec![Step::text("Because.")]]));
    let mut config = agent_config(&acp);
    config.connection = Connection::Acp;
    let pane = open(cx, Ok(Agent::new(config).unwrap()), None);
    select(cx, &pane, Some("/r/shop"));
    send(cx, &pane, "Why?");
    settle(cx, &pane, |p| p.can_retry());

    pane.update(cx, |p, cx| {
        p.retry(cx);
        assert!(!p.can_retry() && p.is_running());
        p.retry(cx);
    });
    settle(cx, &pane, |p| !p.is_running());
    let entries = pane.read_with(cx, |p, _| p.transcript().unwrap().entries.clone());
    assert_eq!(entries.iter().filter(|e| matches!(e, Entry::User(_))).count(), 1, "the message is not shown twice");
    assert_eq!(entries.last(), Some(&Entry::Agent("Because.".into())));
    assert_eq!(acp.params("session/prompt").len(), 2);
    assert!(!pane.read_with(cx, |p, _| p.can_retry()));
}

#[test]
fn waiting_to_try_again_is_shown_until_something_happens() {
    let mut t = Transcript::default();
    t.push_user("Why?");
    t.apply(ConversationEvent::Retrying { attempt: 2, of: 3, after: Duration::from_secs(30) });
    assert_eq!(t.waiting.as_deref(), Some("Connection lost. Trying again in 30 s (2 of 3)…"));
    assert!(t.running);
    t.apply(ConversationEvent::TextDelta("Because".into()));
    assert_eq!(t.waiting, None);
}

/// Runs Claude Code as scripted; Antigravity is not installed.
struct OnlyClaude(Arc<adrhub_agent::fake_acp::FakeAcpAgent>);

impl adrhub_agent::driver::ProcessDriver for OnlyClaude {
    fn spawn(&self, spec: &adrhub_agent::driver::LaunchSpec) -> Result<adrhub_agent::driver::Spawned, adrhub_agent::driver::SpawnError> {
        self.0.spawn(spec)
    }

    fn run(&self, program: &Path, args: &[&str]) -> Result<adrhub_agent::driver::CommandOutput, adrhub_agent::driver::SpawnError> {
        if program == Path::new("agy") {
            return Err(adrhub_agent::driver::SpawnError::NotFound("agy".into()));
        }
        self.0.run(program, args)
    }
}

#[gpui::test]
fn choosing_another_agent_checks_it_for_new_chats_and_leaves_an_existing_chat_alone(cx: &mut TestAppContext) {
    use adrhub_agent::{AgentChoice, AgentKind, Connection, fake_acp::{FakeAcpAgent, Step}};
    let acp = Arc::new(FakeAcpAgent::with_turns([vec![Step::text("One")], vec![Step::text("Two")]]));
    let mut config = agent_config(&Arc::new(OnlyClaude(acp)));
    config.connection = Connection::Acp;
    config.antigravity.program = "agy".into();
    let agent = Agent::new(config).unwrap();
    let pane = open(cx, Ok(agent.clone()), None);
    select(cx, &pane, Some("/r/shop"));
    send(cx, &pane, "1");
    settle(cx, &pane, turn_over);

    agent.choose(AgentChoice { agent: AgentKind::Antigravity, connection: Connection::Acp });
    pane.update(cx, |p, cx| p.agent_changed(cx));
    assert_eq!(pane.read_with(cx, |p, _| p.agent_kind()), Some(AgentKind::ClaudeCode));
    assert!(pane.read_with(cx, |p, _| p.can_send()), "its own Agent still works");
    send(cx, &pane, "2");
    settle(cx, &pane, |p| p.transcript().is_some_and(|t| !t.running && t.entries.len() == 4));

    select(cx, &pane, Some("/r/bank"));
    settle(cx, &pane, |p| *p.availability() != Availability::Checking);
    assert_eq!(pane.read_with(cx, |p, _| p.agent_kind()), Some(AgentKind::Antigravity));
    let availability = pane.read_with(cx, |p, _| p.availability().clone());
    assert!(matches!(&availability, Availability::Unavailable(why) if why.contains("Antigravity is not installed")), "{availability:?}");
}
