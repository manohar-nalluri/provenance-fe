//! Chats over ACP at the Agent interface, against a scripted Agent that may misbehave.

mod common;

use std::sync::Arc;

use adrhub_agent::{
    fake_acp::{Behaviour, FakeAcpAgent, SetMode, Step},
    records::{InMemoryRecordStore, RecordStore},
    Agent, AgentError, AgentKind, Connection, ConversationEvent, ConversationState, PermissionRequest, Project, ProjectId,
};
use common::*;
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    project: Project,
    records: Arc<InMemoryRecordStore>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap().join("shop");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.md"), "").unwrap();
    std::fs::write(folder.with_file_name("secret.txt"), "").unwrap();
    std::os::unix::fs::symlink(folder.with_file_name("secret.txt"), folder.join("link.txt")).unwrap();
    Fixture {
        project: Project { id: ProjectId("git@github.com:acme/shop.git".into()), working_folder: folder },
        records: Arc::new(InMemoryRecordStore::new()),
        _dir: dir,
    }
}

impl Fixture {
    fn agent(&self, acp: &FakeAcpAgent) -> Agent {
        let mut config = config(&Arc::new(adrhub_agent::fake::FakeDriver::new()));
        config.driver = Arc::new(acp.clone());
        config.connection = Connection::Acp;
        config.records = self.records.clone();
        config.task_env = Some("ADRHUB_TASK".into());
        Agent::new(config).unwrap()
    }
}

fn requested(events: &adrhub_agent::Events) -> PermissionRequest {
    match until(events, |e| matches!(e, ConversationEvent::PermissionRequested(_))).pop() {
        Some(ConversationEvent::PermissionRequested(request)) => request,
        other => panic!("no request: {other:?}"),
    }
}

#[test]
fn a_chat_streams_text_and_tool_activity_like_headless() {
    let f = fixture();
    let acp = FakeAcpAgent::with_turns([vec![
        Step::text("Let me look. "),
        Step::Tool { title: "Read".into(), input: json!({"file_path": "a.md"}) },
        Step::text("Done."),
    ]]);
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    agent.send(&chat.id, "What is in a.md?").unwrap();
    let turn = until_state(&chat.events, ConversationState::Idle);
    assert_eq!(outline(&turn), ["text", "tool Read a.md", "text", "turn ended interrupted=false"]);
    assert_eq!(text(&turn), "Let me look. Done.");

    let record = agent.conversation(&chat.id).unwrap();
    assert_eq!((record.agent, record.connection), (AgentKind::ClaudeCode, Connection::Acp));
    assert_eq!(record.agent_session.as_deref(), Some("session-1"), "the Agent's own id is kept");
}

#[test]
fn a_chat_runs_the_users_claude_pinned_to_its_project() {
    let f = fixture();
    let acp = FakeAcpAgent::default();
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    agent.send(&chat.id, "hi").unwrap();
    until_turn_ended(&chat.events);

    let launch = &acp.launches()[0];
    assert_eq!(launch.program, std::path::Path::new("claude-agent-acp"));
    assert_eq!(launch.working_folder, f.project.working_folder);
    assert_eq!(launch.env, [("CLAUDE_CODE_EXECUTABLE".to_owned(), "claude".to_owned())]);
    let new = &acp.params("session/new")[0];
    assert_eq!(new["mcpServers"][0]["name"], "adrhub");
    assert_eq!(new["mcpServers"][0]["headers"], json!([{"name": "x-adrhub-project", "value": f.project.working_folder}]));
    assert_eq!(new["_meta"]["claudeCode"]["options"]["tools"], json!(["Read", "Grep", "Glob"]));
    assert!(new["systemPrompt"].to_string().contains("Stay inside it"));
}

#[test]
fn stopping_ends_the_turn_and_the_chat_goes_on() {
    let f = fixture();
    let acp = FakeAcpAgent::with_turns([vec![Step::text("Once"), Step::UntilCancelled], vec![Step::text("Again")]]);
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    agent.send(&chat.id, "Tell a story").unwrap();
    until(&chat.events, |e| matches!(e, ConversationEvent::TextDelta(_)));
    agent.interrupt(&chat.id).unwrap();
    let stopped = until_state(&chat.events, ConversationState::Idle);
    assert_eq!(outline(&stopped), ["turn ended interrupted=true"]);

    agent.send(&chat.id, "Go on").unwrap();
    assert_eq!(text(&until_turn_ended(&chat.events)), "Again");
    assert_eq!(acp.launches().len(), 1);
}

#[test]
fn a_chat_resumes_the_agents_session_after_a_restart_under_the_same_limits() {
    let f = fixture();
    let acp = FakeAcpAgent::with_turns([vec![Step::text("One")], vec![Step::text("Two")]]);
    let id = {
        let agent = f.agent(&acp);
        let chat = agent.start_chat(f.project.clone()).unwrap();
        agent.send(&chat.id, "1").unwrap();
        until_state(&chat.events, ConversationState::Idle);
        chat.id
    };

    let after = f.agent(&acp);
    let events = after.subscribe(&id).unwrap();
    after.send(&id, "2").unwrap();
    assert_eq!(text(&until_turn_ended(&events)), "Two");
    let (new, resumed) = (&acp.params("session/new")[0], &acp.params("session/resume")[0]);
    assert_eq!(resumed["sessionId"], "session-1");
    for limit in ["_meta", "mcpServers", "cwd"] {
        assert_eq!(resumed[limit], new[limit], "{limit}");
    }
    assert_eq!(acp.params("session/set_mode").len(), 2, "the mode is set again");
}

#[test]
fn nothing_is_sent_and_the_user_is_told_when_the_limits_cannot_be_confirmed() {
    let f = fixture();
    let acp = FakeAcpAgent::new(Behaviour { set_mode: SetMode::Refused, ..Behaviour::default() });
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    eventually("the first process has stopped", || acp.running() == 0);
    agent.send(&chat.id, "hi").unwrap();
    let events = until(&chat.events, |e| matches!(e, ConversationEvent::Error(_)));
    let Some(ConversationEvent::Error(why)) = events.last() else { unreachable!() };
    assert!(why.contains("read-only limits"), "{why}");
    until_state(&chat.events, ConversationState::Idle);
    assert!(acp.params("session/prompt").is_empty());
}

#[test]
fn requests_inside_the_boundary_reach_the_user_and_others_are_refused_without_asking() {
    let f = fixture();
    let folder = &f.project.working_folder;
    let acp = FakeAcpAgent::with_turns([vec![
        Step::ask("read", &folder.with_file_name("secret.txt")),
        Step::ask("read", &folder.join("link.txt")),
        Step::ask("edit", &folder.join("a.md")),
        Step::ask("execute", folder),
        Step::Ask(json!({"title": "Look it up", "name": "lookup", "kind": "other", "rawInput": {"query": "x"}})),
        Step::Ask(json!({"title": "Look again", "name": "lookup", "kind": "other", "rawInput": {"query": "y"}})),
    ]]);
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    agent.send(&chat.id, "Look around").unwrap();

    let first = requested(&chat.events);
    assert_eq!(first.input, json!({"query": "x"}), "the refused ones were never offered");
    agent.decide_permission(&chat.id, &first.id, true).unwrap();
    assert_eq!(agent.decide_permission(&chat.id, &first.id, true), Err(AgentError::UnknownPermissionRequest));
    let second = requested(&chat.events);
    agent.decide_permission(&chat.id, &second.id, false).unwrap();
    until_turn_ended(&chat.events);
    assert_eq!(acp.decisions(), ["reject", "reject", "reject", "reject", "allow", "reject"]);
}

#[test]
fn an_agent_that_leaves_ask_mode_is_stopped_and_the_user_is_told() {
    let f = fixture();
    let acp = FakeAcpAgent::with_turns([vec![Step::ChangeMode("auto".into()), Step::UntilCancelled]]);
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    agent.send(&chat.id, "hi").unwrap();
    let events = until_state(&chat.events, ConversationState::Idle);
    assert!(events.iter().any(|e| matches!(e, ConversationEvent::Error(why) if why.contains("read-only limits"))), "{events:?}");
    assert_eq!(acp.running(), 0);
}

#[test]
fn problems_the_agent_reports_are_shown_and_the_chat_stays_usable() {
    let f = fixture();
    let acp = FakeAcpAgent::with_turns([
        vec![Step::Fail { code: -32603, message: "try later".into() }],
        vec![Step::Fail { code: -32000, message: "sign in".into() }],
        vec![Step::text("ok")],
    ]);
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    for expected in ["try later", "not signed in"] {
        agent.send(&chat.id, "hi").unwrap();
        let events = until_state(&chat.events, ConversationState::Idle);
        assert!(events.iter().any(|e| matches!(e, ConversationEvent::Error(why) if why.contains(expected))), "{events:?}");
    }
    agent.send(&chat.id, "hi").unwrap();
    assert_eq!(text(&until_turn_ended(&chat.events)), "ok");
    assert_eq!(f.records.load_all().unwrap().len(), 1);
}
