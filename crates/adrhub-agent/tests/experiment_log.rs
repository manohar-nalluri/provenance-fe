//! The experiment log, read back from its file as a developer would.

mod common;

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use adrhub_agent::{
    experiment_log::{ErrorType, Kind, Line, Outcome},
    fake::{FakeDriver, FakeScript},
    fake_acp::{FakeAcpAgent, Step},
    records::InMemoryRecordStore,
    Agent, AgentConfig, AgentKind, Clock, Connection, ConversationEvent, ConversationState,
};
use common::*;
use serde_json::{json, Value};

struct TestClock(Mutex<SystemTime>);

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(UNIX_EPOCH + Duration::from_secs(1_800_000_000))))
    }
    fn advance(&self, seconds: u64) {
        *self.0.lock().unwrap() += Duration::from_secs(seconds);
    }
}

impl Clock for TestClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

fn lines_in(file: &Path) -> Vec<Line> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// Waits for the log to hold what `check` wants; it is written on its own thread.
fn log_when(file: &Path, check: impl Fn(&[Line]) -> bool) -> Vec<Line> {
    eventually(&format!("the log, now {:?}", lines_in(file)), || check(&lines_in(file)));
    lines_in(file)
}

fn over_acp(acp: &FakeAcpAgent, file: &Path) -> AgentConfig {
    let mut config = config(&Arc::new(FakeDriver::new()));
    config.driver = Arc::new(acp.clone());
    config.connection = Connection::Acp;
    config.experiment_log = Some(file.to_owned());
    config
}

#[test]
fn a_chat_is_one_line_however_many_turns_and_restarts_it_has() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("log.jsonl");
    let (clock, records) = (TestClock::new(), Arc::new(InMemoryRecordStore::new()));
    let tick = |seconds| {
        let clock = clock.clone();
        Step::run(move || clock.advance(seconds))
    };
    let acp = FakeAcpAgent::with_turns([
        vec![tick(4), Step::text("One")],
        vec![Step::Exit],
        vec![tick(6), Step::text("Two")],
    ]);
    let start = || {
        let mut config = over_acp(&acp, &file);
        config.clock = clock.clone();
        config.records = records.clone();
        Agent::new(config).unwrap()
    };
    let id = {
        let agent = start();
        let chat = agent.start_chat(project("shop")).unwrap();
        agent.send(&chat.id, "1").unwrap();
        until_state(&chat.events, ConversationState::Idle);
        chat.id
    };
    clock.advance(1000);
    let agent = start();
    let events = agent.subscribe(&id).unwrap();
    agent.send(&id, "2").unwrap();
    until_state(&events, ConversationState::Idle);

    let log = log_when(&file, |l| l.first().is_some_and(|l| l.duration >= 10.0));
    assert_eq!(
        log,
        [Line {
            agent: AgentKind::ClaudeCode,
            connection: Connection::Acp,
            kind: Kind::Chat,
            started_at: 1_800_000_000,
            duration: 10.0,
            retries: 1,
            outcome: Outcome::Ok,
            error: None,
        }]
    );
}

#[test]
fn both_connections_and_every_kind_are_logged_with_how_they_ended() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("log.jsonl");
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(vec![]).then_exit(1));
    let mut headless = config(&driver);
    headless.experiment_log = Some(file.clone());
    let agent = Agent::new(headless).unwrap();
    let task = agent.start_task(project("shop"), "go").unwrap();
    until(&task.events, |e| matches!(e, ConversationEvent::StateChanged(ConversationState::Failed { .. })));
    let log = log_when(&file, |l| l.first().is_some_and(|l| l.outcome == Outcome::Failed));
    assert_eq!((log[0].connection, log[0].kind, log[0].error), (Connection::Headless, Kind::Reconciliation, Some(ErrorType::Connection)));

    let file = dir.path().join("acp.jsonl");
    let limit = Step::Fail { code: -32003, message: "resets at 5pm".into() };
    let acp = FakeAcpAgent::with_turns([vec![Step::text("ok")], vec![limit]]);
    let agent = Agent::new(over_acp(&acp, &file)).unwrap();
    let settled = agent.start_toolless_task(project("a"), "go").unwrap();
    until_state(&settled.events, ConversationState::Done);
    let failed = agent.start_task(project("b"), "go").unwrap();
    until(&failed.events, |e| matches!(e, ConversationEvent::StateChanged(ConversationState::Failed { .. })));
    let log = log_when(&file, |l| l.len() == 2 && l.iter().all(|l| l.outcome != Outcome::Unfinished));
    let mut seen: Vec<_> = log.iter().map(|l| (format!("{:?}", l.kind), l.outcome, l.error)).collect();
    seen.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        seen,
        [
            ("Reconciliation".into(), Outcome::Failed, Some(ErrorType::UsageLimit)),
            ("SyncConflict".into(), Outcome::Ok, None),
        ]
    );
}

#[test]
fn a_task_cut_short_by_quitting_the_app_is_logged_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("log.jsonl");
    let records = Arc::new(InMemoryRecordStore::new());
    let acp = FakeAcpAgent::with_turns([vec![Step::UntilCancelled]]);
    let start = || {
        let mut config = over_acp(&acp, &file);
        config.records = records.clone();
        Agent::new(config).unwrap()
    };
    let running = start();
    running.start_task(project("shop"), "go").unwrap();
    assert_eq!(log_when(&file, |l| l.len() == 1)[0].outcome, Outcome::Unfinished);
    let _after = start();
    let log = log_when(&file, |l| l.first().is_some_and(|l| l.outcome == Outcome::Failed));
    assert_eq!(log[0].error, Some(ErrorType::AppQuit));
}

#[test]
fn a_line_has_only_the_fields_of_the_spec_and_nothing_that_was_said() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("log.jsonl");
    let acp = FakeAcpAgent::with_turns([vec![
        Step::Tool { title: "Read SECRET".into(), input: json!({"file_path": "SECRET.md"}) },
        Step::text("SECRET"),
        Step::Fail { code: -32603, message: "SECRET broke".into() },
    ]]);
    let agent = Agent::new(over_acp(&acp, &file)).unwrap();
    let chat = agent.start_chat(project("SECRET")).unwrap();
    agent.send(&chat.id, "SECRET").unwrap();
    until_state(&chat.events, ConversationState::Idle);
    log_when(&file, |l| l.first().is_some_and(|l| l.outcome == Outcome::Failed));

    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("SECRET") && !text.contains(chat.id.as_str()) && !text.contains('/'), "{text}");
    let line: Value = serde_json::from_str(text.trim()).unwrap();
    let mut fields: Vec<&String> = line.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(fields, ["agent", "connection", "duration", "error", "kind", "outcome", "retries", "started_at"]);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_log_that_cannot_be_written_changes_nothing_for_the_conversation() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("in-the-way"), "").unwrap();
    let acp = FakeAcpAgent::with_turns([vec![Step::text("Hi")]]);
    let agent = Agent::new(over_acp(&acp, &dir.path().join("in-the-way/log.jsonl"))).unwrap();
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Hello").unwrap();
    assert_eq!(outline(&until_state(&chat.events, ConversationState::Idle)), ["text", "turn ended interrupted=false"]);
}
