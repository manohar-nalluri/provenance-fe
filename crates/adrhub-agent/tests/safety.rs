//! Seam 1: guard rails around Tasks: one per Project, Failed with a reason, and a
//! warning then Expired before Claude Code deletes a waiting Task's history.

mod common;

use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use adrhub_agent::{
    fake::{FakeDriver, FakeScript},
    hook::Answer,
    records::InMemoryRecordStore,
    Agent, AgentError, Clock, ConversationEvent, ConversationState,
};
use common::*;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

struct ManualClock(Mutex<SystemTime>);

impl ManualClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(UNIX_EPOCH + Duration::from_secs(1_800_000_000))))
    }
    fn advance(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
    fn unix(&self) -> u64 {
        self.now().duration_since(UNIX_EPOCH).unwrap().as_secs()
    }
}

impl Clock for ManualClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

fn agent_with_clock(driver: &Arc<FakeDriver>, clock: &Arc<ManualClock>) -> Agent {
    let mut config = config(driver);
    config.clock = clock.clone();
    Agent::new(config).unwrap()
}

#[test]
fn a_second_task_in_the_same_project_is_refused() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    agent.start_task(project("shop"), "first").unwrap();

    let err = agent.start_task(project("shop"), "second").unwrap_err();
    assert_eq!(err, AgentError::TaskAlreadyRunning);
    assert!(err.to_string().contains("already running"), "{err}");
    assert_eq!(driver.launches().len(), 1);

    agent.start_task(project("blog"), "other project").expect("other Projects are unaffected");
    agent.start_chat(project("shop")).expect("Chats are unaffected");
}

#[test]
fn a_task_waiting_for_answers_still_holds_the_project() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let agent = agent(&driver);
    let task = agent.start_task(project("shop"), "first").unwrap();
    until_state(&task.events, ConversationState::WaitingForAnswers);
    assert_eq!(agent.start_task(project("shop"), "second").unwrap_err(), AgentError::TaskAlreadyRunning);
}

#[test]
fn a_new_task_can_start_once_the_previous_one_ended() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    let first = agent.start_task(project("shop"), "first").unwrap();
    agent.cancel(&first.id).unwrap();
    until_state(&first.events, ConversationState::Cancelled);
    agent.start_task(project("shop"), "second").expect("the Project is free again");
}

#[test]
fn an_error_result_fails_the_task_with_the_reason() {
    let driver = Arc::new(FakeDriver::new());
    let (before, _) = split_at(fixture("chat_turn"), "\"result\"");
    let mut error_turn = before;
    error_turn.push(
        r#"{"type":"result","subtype":"error_max_turns","is_error":true,"result":"Reached the maximum number of turns","session_id":"x"}"#
            .into(),
    );
    driver.push_script(FakeScript::new().on_user_message(error_turn));
    let agent = agent(&driver);
    let task = agent.start_task(project("shop"), "goal").unwrap();

    let events = until(&task.events, |e| matches!(e, ConversationEvent::StateChanged(s) if s.is_final()));
    match events.last() {
        Some(ConversationEvent::StateChanged(ConversationState::Failed { reason })) => {
            assert!(reason.contains("maximum number of turns"), "{reason}")
        }
        other => panic!("expected Failed, got {other:?}"),
    }
    assert_eq!(driver.running(), 0);
}

#[test]
fn an_abnormal_exit_fails_the_task_with_the_reason() {
    let driver = Arc::new(FakeDriver::new());
    let (before, _) = split_at(fixture("chat_turn"), "\"result\"");
    driver.push_script(FakeScript::new().on_user_message(before).then_exit(137));
    let agent = agent(&driver);
    let task = agent.start_task(project("shop"), "goal").unwrap();

    let events = until(&task.events, |e| matches!(e, ConversationEvent::StateChanged(s) if s.is_final()));
    assert_eq!(
        events.last(),
        Some(&ConversationEvent::StateChanged(ConversationState::Failed {
            reason: "the Agent stopped unexpectedly (exit code 137)".into()
        }))
    );
}

#[test]
fn a_waiting_task_is_warned_then_expired_and_can_no_longer_be_answered() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let clock = ManualClock::new();
    let agent = agent_with_clock(&driver, &clock);
    let task = agent.start_task(project("shop"), "goal").unwrap();
    until_state(&task.events, ConversationState::WaitingForAnswers);
    let expires_at = clock.unix() + 30 * DAY.as_secs();

    clock.advance(24 * DAY);
    agent.tick();
    assert!(task.events.is_empty(), "no warning yet: {:?}", task.events.try_recv());

    clock.advance(DAY);
    agent.tick();
    assert_eq!(next(&task.events), ConversationEvent::ExpiryWarning { expires_at });
    agent.tick();
    assert!(task.events.is_empty(), "warned only once");
    assert_eq!(agent.state(&task.id), Some(ConversationState::WaitingForAnswers));

    clock.advance(5 * DAY);
    agent.tick();
    assert_eq!(next(&task.events), ConversationEvent::StateChanged(ConversationState::Expired));
    let err = agent.answer(&task.id, "Which database should we use?", Answer::One("Postgres".into())).unwrap_err();
    assert_eq!(err, AgentError::Expired);
    assert!(err.to_string().contains("start a new one"), "{err}");
    assert_eq!(driver.launches().len(), 1, "never resumed");
    agent.start_task(project("shop"), "again").expect("an Expired Task no longer holds the Project");
}

#[test]
fn expiry_is_checked_when_the_app_starts() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let clock = ManualClock::new();
    let records = Arc::new(InMemoryRecordStore::new());
    let id = {
        let mut config = config(&driver);
        config.clock = clock.clone();
        config.records = records.clone();
        let agent = Agent::new(config).unwrap();
        let task = agent.start_task(project("shop"), "goal").unwrap();
        until_state(&task.events, ConversationState::WaitingForAnswers);
        task.id
    };

    clock.advance(31 * DAY);
    let mut config = config(&driver);
    config.clock = clock.clone();
    config.records = records;
    let after = Agent::new(config).unwrap();
    assert_eq!(after.state(&id), Some(ConversationState::Expired));
}

#[test]
fn chats_never_expire() {
    let driver = Arc::new(FakeDriver::new());
    let clock = ManualClock::new();
    let agent = agent_with_clock(&driver, &clock);
    let chat = agent.start_chat(project("shop")).unwrap();
    clock.advance(60 * DAY);
    agent.tick();
    assert_eq!(agent.state(&chat.id), Some(ConversationState::Idle));
    assert!(chat.events.is_empty());
}

#[test]
fn a_toolless_task_gets_no_tools_and_no_mcp_server_while_a_normal_task_is_unchanged() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    agent.start_toolless_task(project("shop"), "decide").unwrap();
    agent.start_task(project("blog"), "reconcile").unwrap();
    let launches = driver.launches();

    let toolless = &launches[0];
    assert_eq!(toolless.flag_value("--tools"), Some(""));
    assert_eq!(toolless.flag_value("--allowedTools"), Some(""));
    assert_eq!(toolless.flag_value("--mcp-config"), Some(r#"{"mcpServers":{}}"#));
    assert_eq!(toolless.flag_value("--permission-prompt-tool"), Some("stdio"));

    let normal = &launches[1];
    assert_eq!(normal.flag_value("--tools"), Some("Read,Grep,Glob,AskUserQuestion"));
    assert!(normal.flag_value("--allowedTools").unwrap().contains("mcp__adrhub"));
    assert!(normal.flag_value("--mcp-config").unwrap().contains("adrhub"));
    assert!(normal.flag_value("--permission-prompt-tool").unwrap().starts_with("mcp__adrhub__"));
}

#[test]
fn a_toolless_task_is_still_one_per_project() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    agent.start_toolless_task(project("shop"), "one").unwrap();
    assert_eq!(agent.start_toolless_task(project("shop"), "two").unwrap_err(), AgentError::TaskAlreadyRunning);
}
