//! An ACP session against a scripted Agent, including one that misbehaves.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{channel, Receiver},
    time::Duration,
};

use adrhub_agent::{
    acp::{AgentKind, FailureKind, HubServer, Session, SessionEvent, SessionSpec, Undecided},
    fake_acp::{Behaviour, FakeAcpAgent, SetMode, Step},
};
use serde_json::json;

struct Run {
    session: Session,
    events: Receiver<SessionEvent>,
}

impl Run {
    fn next(&self) -> SessionEvent {
        self.events.recv_timeout(Duration::from_secs(5)).expect("an event within 5 seconds")
    }

    fn until(&self, stop: impl Fn(&SessionEvent) -> bool) -> Vec<SessionEvent> {
        let mut got = vec![];
        loop {
            got.push(self.next());
            if stop(got.last().unwrap()) {
                return got;
            }
        }
    }

    fn until_turn_ended(&self) -> Vec<SessionEvent> {
        self.until(|e| matches!(e, SessionEvent::TurnEnded { .. }))
    }

    fn until_closed(&self) -> Vec<SessionEvent> {
        self.until(|e| *e == SessionEvent::Closed)
    }
}

fn spec(folder: &Path) -> SessionSpec {
    SessionSpec {
        agent: AgentKind::ClaudeCode,
        program: "claude-agent-acp".into(),
        args: vec![],
        env: vec![],
        folder: folder.into(),
        working_folder: folder.into(),
        tools: ["Read", "Grep", "Glob"].map(String::from).to_vec(),
        hub: None,
        instructions: None,
        preamble: None,
        undecided: Undecided::AskUser,
        model: None,
        resume: None,
        setup_limit: Duration::from_secs(60),
    }
}

fn open(agent: &FakeAcpAgent, spec: SessionSpec) -> Run {
    let (tx, events) = channel();
    let session = Session::open(agent, spec, move |e| drop(tx.send(e))).expect("starts");
    Run { session, events }
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap().join("project");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.md"), "").unwrap();
    (dir, folder)
}

fn failures(events: &[SessionEvent]) -> Vec<FailureKind> {
    events.iter().filter_map(|e| if let SessionEvent::Failed(f) = e { Some(f.kind) } else { None }).collect()
}

#[test]
fn a_turn_streams_text_and_tool_use_and_ends() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::with_turns([vec![
        Step::text("Hel"),
        Step::Tool { title: "Read File".into(), input: json!({"file_path": "a.md"}) },
        Step::text("lo"),
    ]]);
    let run = open(&agent, spec(&folder));
    run.session.prompt("hi");
    assert_eq!(
        run.until_turn_ended(),
        [
            SessionEvent::Ready { session_id: "session-1".into() },
            SessionEvent::Text("Hel".into()),
            SessionEvent::Tool { name: "Read File".into(), target: Some("a.md".into()) },
            SessionEvent::Text("lo".into()),
            SessionEvent::TurnEnded { interrupted: false },
        ]
    );
    assert_eq!(agent.params("session/prompt")[0]["prompt"], json!([{"type": "text", "text": "hi"}]));
}

#[test]
fn a_tool_whose_input_arrives_later_is_shown_once_with_its_target() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::with_turns([vec![
        Step::ToolThenInput { title: "Read".into(), input: json!({"file_path": "a.md"}) },
        Step::ToolThenInput { title: "Think".into(), input: json!({}) },
    ]]);
    let run = open(&agent, spec(&folder));
    run.session.prompt("hi");
    let tools: Vec<_> = run.until_turn_ended().into_iter().filter(|e| matches!(e, SessionEvent::Tool { .. })).collect();
    assert_eq!(
        tools,
        [
            SessionEvent::Tool { name: "Read".into(), target: Some("a.md".into()) },
            SessionEvent::Tool { name: "Think".into(), target: None },
        ]
    );
}

#[test]
fn the_mode_is_set_to_ask_before_anything_is_sent() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::default();
    let run = open(&agent, spec(&folder));
    run.session.prompt("hi");
    run.until_turn_ended();
    assert_eq!(agent.methods(), ["initialize", "session/new", "session/set_mode", "session/prompt"]);
    assert_eq!(agent.params("session/set_mode")[0]["modeId"], "default");
}

#[test]
fn nothing_is_sent_when_the_mode_cannot_be_confirmed() {
    let (_dir, folder) = project();
    let cases = [
        Behaviour { set_mode: SetMode::Refused, ..Behaviour::default() },
        Behaviour { starting_mode: None, ..Behaviour::default() },
    ];
    for behaviour in cases {
        let agent = FakeAcpAgent::new(behaviour.clone());
        let run = open(&agent, spec(&folder));
        run.session.prompt("hi");
        assert_eq!(failures(&run.until_closed()), [FailureKind::Safety], "{behaviour:?}");
        assert!(!agent.methods().contains(&"session/prompt".into()));
        assert_eq!(agent.running(), 0);
    }
}

#[test]
fn an_agent_that_never_confirms_the_mode_gets_nothing() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::new(Behaviour { set_mode: SetMode::Ignored, ..Behaviour::default() });
    let run = open(&agent, spec(&folder));
    run.session.prompt("hi");
    assert!(run.events.recv_timeout(Duration::from_millis(200)).is_err());
    assert!(!agent.methods().contains(&"session/prompt".into()));
    run.session.close();
    run.until_closed();
}

#[test]
fn an_agent_that_is_not_ready_in_time_is_stopped() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::new(Behaviour { set_mode: SetMode::Ignored, ..Behaviour::default() });
    let run = open(&agent, SessionSpec { setup_limit: Duration::from_millis(50), ..spec(&folder) });
    run.session.prompt("hi");
    assert_eq!(failures(&run.until_closed()), [FailureKind::Safety]);
    assert!(!agent.methods().contains(&"session/prompt".into()));
    assert_eq!(agent.running(), 0);
}

#[test]
fn a_ready_session_has_no_time_limit() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::default();
    let run = open(&agent, SessionSpec { setup_limit: Duration::from_millis(300), ..spec(&folder) });
    assert!(matches!(run.next(), SessionEvent::Ready { .. }));
    assert!(run.events.recv_timeout(Duration::from_millis(600)).is_err(), "nothing ends it");
}

#[test]
fn leaving_ask_mode_later_ends_the_session() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::with_turns([vec![Step::ChangeMode("auto".into()), Step::UntilCancelled]]);
    let run = open(&agent, spec(&folder));
    run.session.prompt("hi");
    assert_eq!(failures(&run.until_closed()), [FailureKind::Safety]);
    assert_eq!(agent.running(), 0);
}

#[test]
fn requests_are_judged_and_only_undecided_ones_reach_the_user() {
    let (dir, folder) = project();
    let agent = FakeAcpAgent::with_turns([vec![
        Step::ask("read", &folder.join("a.md")),
        Step::ask("read", &dir.path().join("secret.txt")),
        Step::ask("edit", &folder.join("a.md")),
        Step::Ask(json!({"title": "Look it up", "name": "lookup", "kind": "other", "rawInput": {"query": "x"}})),
        Step::text("done"),
    ]]);
    let run = open(&agent, spec(&folder));
    run.session.prompt("hi");
    let events = run.until(|e| matches!(e, SessionEvent::PermissionRequested(_)));
    let Some(SessionEvent::PermissionRequested(request)) = events.last() else { unreachable!() };
    assert_eq!((request.tool.as_str(), &request.input), ("lookup", &json!({"query": "x"})));
    assert_eq!(request.description.as_deref(), Some("Look it up"));
    assert_eq!(agent.decisions(), ["allow", "reject", "reject"]);

    assert!(run.session.decide(&request.id, true));
    assert!(!run.session.decide(&request.id, true), "decided once");
    run.until_turn_ended();
    assert_eq!(agent.decisions().last().unwrap(), "allow");
}

#[test]
fn a_task_refuses_undecided_requests_without_asking() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::with_turns([vec![Step::Ask(json!({"title": "Look it up", "kind": "other"}))]]);
    let run = open(&agent, SessionSpec { undecided: Undecided::Refuse, ..spec(&folder) });
    run.session.prompt("go");
    let events = run.until_turn_ended();
    assert!(!events.iter().any(|e| matches!(e, SessionEvent::PermissionRequested(_))));
    assert_eq!(agent.decisions(), ["reject"]);
}

#[test]
fn stopping_ends_the_turn_and_the_session_stays_usable() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::with_turns([vec![Step::text("once"), Step::UntilCancelled], vec![Step::text("again")]]);
    let run = open(&agent, spec(&folder));
    run.session.prompt("tell a story");
    run.until(|e| *e == SessionEvent::Text("once".into()));
    run.session.stop();
    assert_eq!(run.next(), SessionEvent::TurnEnded { interrupted: true });
    run.session.prompt("go on");
    assert_eq!(run.until_turn_ended(), [SessionEvent::Text("again".into()), SessionEvent::TurnEnded { interrupted: false }]);
}

#[test]
fn stopping_withdraws_a_request_waiting_for_the_user() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::with_turns([vec![Step::Ask(json!({"title": "Look it up", "kind": "other"}))]]);
    let run = open(&agent, spec(&folder));
    run.session.prompt("hi");
    let events = run.until(|e| matches!(e, SessionEvent::PermissionRequested(_)));
    let Some(SessionEvent::PermissionRequested(request)) = events.last() else { unreachable!() };
    run.session.stop();
    assert_eq!(run.next(), SessionEvent::TurnEnded { interrupted: true });
    assert!(!run.session.decide(&request.id, true));
}

#[test]
fn resuming_continues_the_agents_session_under_the_same_limits() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::default();
    let run = open(&agent, SessionSpec { resume: Some("earlier".into()), ..spec(&folder) });
    run.session.prompt("hi");
    assert_eq!(run.next(), SessionEvent::Ready { session_id: "earlier".into() });
    run.until_turn_ended();
    assert_eq!(agent.methods(), ["initialize", "session/resume", "session/set_mode", "session/prompt"]);
    let options = &agent.params("session/resume")[0]["_meta"]["claudeCode"]["options"];
    assert_eq!(options["tools"], json!(["Read", "Grep", "Glob"]));
}

#[test]
fn claude_code_gets_only_the_tools_server_and_settings_the_app_names() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::default();
    let hub = HubServer { name: "adrhub".into(), url: "http://127.0.0.1:1/mcp".into(), headers: vec![("x-task".into(), "t1".into())], tools: vec![] };
    let run = open(&agent, SessionSpec { hub: Some(hub), instructions: Some("Be brief.".into()), ..spec(&folder) });
    run.next();
    let new = &agent.params("session/new")[0];
    assert_eq!(new["cwd"], json!(folder));
    assert_eq!(
        new["mcpServers"],
        json!([{"type": "http", "name": "adrhub", "url": "http://127.0.0.1:1/mcp", "headers": [{"name": "x-task", "value": "t1"}]}])
    );
    let options = &new["_meta"]["claudeCode"]["options"];
    assert_eq!(options["tools"], json!(["Read", "Grep", "Glob"]));
    assert_eq!(options["settingSources"], json!([]));
    assert_eq!(options["strictMcpConfig"], json!(true));
    assert_eq!(options["allowDangerouslySkipPermissions"], json!(false));
    assert_eq!(options["allowedTools"], json!([format!("Read(/{}/**)", folder.display()), "mcp__adrhub"]));
    assert_eq!(new["systemPrompt"], json!({"mode": "append", "content": [{"type": "text", "text": "Be brief."}]}));
    // The Agent is never offered the app's file system or terminal.
    let capabilities = &agent.params("initialize")[0]["clientCapabilities"];
    assert_ne!(capabilities["fs"]["readTextFile"], json!(true));
    assert_ne!(capabilities["fs"]["writeTextFile"], json!(true));
    assert_ne!(capabilities["terminal"], json!(true));
}

#[test]
fn failures_say_what_kind_they_are() {
    let (_dir, folder) = project();
    let signed_out = FakeAcpAgent::new(Behaviour { session_error: Some((-32000, "sign in first".into())), ..Behaviour::default() });
    assert_eq!(failures(&open(&signed_out, spec(&folder)).until_closed()), [FailureKind::SignedOut]);

    let broken = FakeAcpAgent::new(Behaviour { session_error: Some((-32603, "boom".into())), ..Behaviour::default() });
    assert_eq!(failures(&open(&broken, spec(&folder)).until_closed()), [FailureKind::Agent]);

    let crashing = FakeAcpAgent::with_turns([vec![Step::text("so"), Step::Exit]]);
    let run = open(&crashing, spec(&folder));
    run.session.prompt("hi");
    assert_eq!(failures(&run.until_closed()), [FailureKind::Connection]);
}

#[test]
fn an_error_in_one_turn_leaves_the_session_usable() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::with_turns([vec![Step::Fail { code: -32603, message: "try later".into() }], vec![Step::text("ok")]]);
    let run = open(&agent, spec(&folder));
    run.session.prompt("hi");
    let events = run.until(|e| matches!(e, SessionEvent::Failed(_)));
    let Some(SessionEvent::Failed(failure)) = events.last() else { unreachable!() };
    assert_eq!(failure.kind, FailureKind::Agent);
    assert!(failure.message.contains("try later"), "{}", failure.message);
    run.session.prompt("again");
    assert_eq!(run.until_turn_ended().last(), Some(&SessionEvent::TurnEnded { interrupted: false }));
}

#[test]
fn closing_or_dropping_a_session_stops_the_process() {
    let (_dir, folder) = project();
    let agent = FakeAcpAgent::default();
    let run = open(&agent, spec(&folder));
    run.next();
    run.session.close();
    assert_eq!(failures(&run.until_closed()), []);
    assert_eq!(agent.running(), 0);

    let Run { session, events } = open(&agent, spec(&folder));
    events.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(session);
    assert_eq!(events.recv_timeout(Duration::from_secs(5)).unwrap(), SessionEvent::Closed);
    assert_eq!(agent.running(), 0);
}
