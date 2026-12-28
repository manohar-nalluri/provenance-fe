// Trying again after an ACP connection broke off, at the Agent interface.
// Included once per Agent, which names itself in `AGENT`.

use std::{path::Path, sync::Arc, time::{Duration, Instant}};

use adrhub_agent::{
    fake::FakeDriver,
    fake_acp::{Behaviour, FakeAcpAgent, SetMode, Step},
    records::InMemoryRecordStore,
    Agent, ConversationEvent, ConversationState,
};
use common::*;
use serde_json::{json, Value};

fn agent_over(acp: &FakeAcpAgent, waits: &[u64], records: &Arc<InMemoryRecordStore>) -> Agent {
    let mut config = config(&Arc::new(FakeDriver::new()));
    config.driver = Arc::new(acp.clone());
    run_over_acp(&mut config, AGENT);
    config.records = records.clone();
    config.retry_waits = waits.iter().copied().map(Duration::from_millis).collect();
    Agent::new(config).unwrap()
}

const QUICK: &[u64] = &[1, 1, 1];

/// Sends one message in a new Chat; returns what happened until it was the User's turn again.
fn chat_once(acp: &FakeAcpAgent) -> Vec<ConversationEvent> {
    let agent = agent_over(acp, QUICK, &Arc::default());
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Why?").unwrap();
    until_state(&chat.events, ConversationState::Idle)
}

fn prompts(acp: &FakeAcpAgent) -> Vec<String> {
    acp.params("session/prompt").iter().map(|p| p["prompt"][0]["text"].as_str().unwrap().to_owned()).collect()
}

fn fail(code: i64, message: &str) -> Step {
    Step::Fail { code, message: message.into() }
}

#[test]
fn a_chat_that_broke_off_before_any_reply_is_sent_again() {
    let acp = FakeAcpAgent::with_turns([vec![Step::Exit], vec![Step::text("Because.")]]);
    assert_eq!(outline(&chat_once(&acp)), ["retrying 1 of 3", "text", "turn ended interrupted=false"]);
    assert_eq!(prompts(&acp), ["Why?", "Why?"]);
    assert!(acp.launches().iter().all(|l| l.program == Path::new(program(AGENT))), "never on headless");
}

#[test]
fn a_chat_is_never_sent_again_by_itself_once_part_of_a_reply_has_arrived() {
    let unseen = Step::Announce { title: "create_adr".into() };
    for started in [Step::text("Beca"), unseen, Step::Tool { title: "Read".into(), input: json!({"file_path": "a.md"}) }] {
        let acp = FakeAcpAgent::with_turns([vec![started, Step::Exit], vec![Step::text("Because.")]]);
        let events = outline(&chat_once(&acp));
        assert_eq!(events[events.len() - 3..], ["turn ended interrupted=true", "error the Agent stopped unexpectedly", "retry offered"]);
        assert_eq!(prompts(&acp).len(), 1);
    }
}

#[test]
fn there_are_at_most_three_more_tries_and_then_the_user_may_retry() {
    let acp = FakeAcpAgent::with_turns((0..9).map(|_| vec![Step::Exit]));
    let events = outline(&chat_once(&acp));
    assert_eq!(
        events,
        [
            "retrying 1 of 3",
            "retrying 2 of 3",
            "retrying 3 of 3",
            "turn ended interrupted=true",
            "error the Agent stopped unexpectedly, also after trying 3 more times",
            "retry offered",
        ]
    );
    assert_eq!(acp.launches().len(), 4);
}

#[test]
fn the_default_waits_are_five_seconds_thirty_seconds_and_two_minutes() {
    let config = adrhub_agent::AgentConfig::new(Arc::new(FakeDriver::new()), mcp_server());
    assert_eq!(config.retry_waits, [5, 30, 120].map(Duration::from_secs));
}

#[test]
fn a_claude_code_that_died_behind_its_adapter_counts_as_a_crash() {
    let lost = |data: Value| Step::FailWith { code: -32603, message: "Internal error".into(), data };
    for broken in [
        fail(-32603, "Internal error: The Claude Agent process exited unexpectedly. Please start a new session."),
        lost(json!({"errorKind": "transport_lost"})),
        lost(json!({"details": "API Error: Unable to connect to API (ENOTFOUND)"})),
    ] {
        let acp = FakeAcpAgent::with_turns([vec![broken.clone()], vec![Step::text("Because.")]]);
        assert_eq!(text(&chat_once(&acp)), "Because.", "{broken:?}");
        assert_eq!(acp.launches().len(), 2, "a new process: {broken:?}");
    }
}

#[test]
fn what_would_only_fail_again_is_never_retried() {
    let limit = |kind: &str| Step::FailWith { code: -32603, message: "Internal error".into(), data: json!({"errorKind": kind}) };
    let cases = [
        (FakeAcpAgent::with_turns([vec![fail(-32000, "sign in")]]), "not signed in"),
        (FakeAcpAgent::with_turns([vec![limit("authentication_failed")]]), "not signed in"),
        (FakeAcpAgent::with_turns([vec![fail(-32003, "resets at 5pm")]]), "usage limit is reached"),
        (FakeAcpAgent::with_turns([vec![limit("rate_limit")]]), "usage limit is reached"),
        (FakeAcpAgent::with_turns([vec![fail(-32603, "bad request")]]), "bad request"),
        (FakeAcpAgent::with_turns([vec![Step::ChangeMode("auto".into()), Step::UntilCancelled]]), "read-only limits"),
    ];
    for (acp, why) in cases {
        let events = chat_once(&acp);
        assert!(!events.iter().any(|e| matches!(e, ConversationEvent::Retrying { .. } | ConversationEvent::RetryOffered)), "{why}: {events:?}");
        assert!(events.iter().any(|e| matches!(e, ConversationEvent::Error(m) if m.contains(why))), "{why}: {events:?}");
        assert_eq!(acp.launches().len(), 1, "{why}");
    }
    let unsafe_agent = FakeAcpAgent::new(Behaviour { set_mode: SetMode::Refused, ..Behaviour::default() });
    let task = agent_over(&unsafe_agent, QUICK, &Arc::default()).start_task(project("shop"), "go").unwrap();
    until(&task.events, |e| matches!(e, ConversationEvent::StateChanged(ConversationState::Failed { .. })));
    assert_eq!(unsafe_agent.launches().len(), 1);
}

#[test]
fn a_task_goes_on_in_its_own_session_instead_of_starting_over() {
    let acp = FakeAcpAgent::with_turns([vec![Step::text("Decided one."), Step::Exit], vec![Step::text("Decided the rest.")]]);
    let task = agent_over(&acp, QUICK, &Arc::default()).start_task(project("shop"), "Decide every file").unwrap();
    until_state(&task.events, ConversationState::Done);
    assert_eq!(acp.params("session/resume")[0]["sessionId"], "session-1");
    let prompts = prompts(&acp);
    assert_eq!(prompts[0], "Decide every file");
    assert!(prompts[1].contains("only the files that have no decision yet"), "{}", prompts[1]);
}

#[test]
fn a_task_that_broke_off_before_doing_anything_starts_over() {
    let acp = FakeAcpAgent::with_turns([vec![Step::Exit], vec![Step::text("Done.")]]);
    let task = agent_over(&acp, QUICK, &Arc::default()).start_task(project("shop"), "Decide every file").unwrap();
    until_state(&task.events, ConversationState::Done);
    assert!(acp.params("session/resume").is_empty(), "there may be nothing to resume");
    assert_eq!(prompts(&acp), ["Decide every file"; 2]);
}

#[test]
fn a_task_that_keeps_breaking_off_fails_with_the_reason() {
    let acp = FakeAcpAgent::with_turns((0..9).map(|_| vec![Step::text("x"), Step::Exit]));
    let task = agent_over(&acp, QUICK, &Arc::default()).start_task(project("shop"), "go").unwrap();
    let reason = "the Agent stopped unexpectedly, also after trying 3 more times".to_owned();
    until_state(&task.events, ConversationState::Failed { reason });
    assert_eq!(acp.launches().len(), 4);
}

#[test]
fn stopping_during_the_wait_ends_it_at_once_for_good() {
    let started = Instant::now();
    let acp = FakeAcpAgent::with_turns([vec![Step::Exit], vec![Step::Exit]]);
    let agent = agent_over(&acp, &[300, 300, 300], &Arc::default());
    let retrying = |e: &ConversationEvent| matches!(e, ConversationEvent::Retrying { .. });

    let task = agent.start_task(project("shop"), "go").unwrap();
    until(&task.events, retrying);
    agent.cancel(&task.id).unwrap();
    until_state(&task.events, ConversationState::Cancelled);

    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Why?").unwrap();
    until(&chat.events, retrying);
    agent.interrupt(&chat.id).unwrap();
    assert_eq!(outline(&until_state(&chat.events, ConversationState::Idle)), ["turn ended interrupted=true"]);
    assert!(started.elapsed() < Duration::from_millis(300) + Duration::from_secs(1));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(acp.launches().len(), 2, "no try after it was stopped");
}

#[test]
fn a_chat_that_never_got_an_answer_starts_a_new_session_after_a_restart() {
    let records: Arc<InMemoryRecordStore> = Arc::default();
    let acp = FakeAcpAgent::with_turns([vec![Step::text("Hi")]]);
    let id = {
        let agent = agent_over(&acp, QUICK, &records);
        let chat = agent.start_chat(project("shop")).unwrap();
        eventually("the session is open", || acp.params("session/set_mode").len() == 1);
        chat.id
    };
    let after = agent_over(&acp, QUICK, &records);
    let events = after.subscribe(&id).unwrap();
    after.send(&id, "Hello").unwrap();
    assert_eq!(text(&until_turn_ended(&events)), "Hi");
    assert_eq!((acp.params("session/new").len(), acp.params("session/resume").len()), (2, 0));
}

#[test]
fn a_chat_the_user_stopped_is_not_sent_again_when_the_agent_then_crashes() {
    // The Agent ignores the stop and crashes.
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let wait = std::sync::Mutex::new(wait);
    let hold = Step::run(move || wait.lock().unwrap().recv().unwrap_or_default());
    let acp = FakeAcpAgent::with_turns([vec![hold, Step::Exit], vec![Step::text("Because.")]]);
    let agent = agent_over(&acp, QUICK, &Arc::default());
    let chat = agent.start_chat(project("shop")).unwrap();
    eventually("ready", || !acp.params("session/set_mode").is_empty());
    std::thread::sleep(Duration::from_millis(50));
    agent.send(&chat.id, "Why?").unwrap();
    eventually("sent", || !acp.params("session/prompt").is_empty());
    agent.interrupt(&chat.id).unwrap();
    go.send(()).unwrap();
    assert_eq!(outline(&until_state(&chat.events, ConversationState::Idle)), ["turn ended interrupted=true"]);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(prompts(&acp).len(), 1);
}

#[test]
fn stopping_while_the_agent_is_still_getting_ready_ends_the_turn_at_once_and_sends_nothing() {
    let acp = FakeAcpAgent::new(Behaviour { set_mode: SetMode::Ignored, ..Behaviour::default() });
    let agent = agent_over(&acp, QUICK, &Arc::default());
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Why?").unwrap();
    agent.interrupt(&chat.id).unwrap();
    assert_eq!(outline(&until_state(&chat.events, ConversationState::Idle)), ["turn ended interrupted=true"]);
    eventually("the process has stopped", || acp.running() == 0);
    assert!(prompts(&acp).is_empty());
}

#[test]
fn interrupting_a_task_during_the_wait_leaves_it_running() {
    let acp = FakeAcpAgent::with_turns([vec![Step::Exit], vec![Step::text("ok")]]);
    let agent = agent_over(&acp, &[100], &Arc::default());
    let task = agent.start_task(project("shop"), "go").unwrap();
    until(&task.events, |e| matches!(e, ConversationEvent::Retrying { .. }));
    agent.interrupt(&task.id).unwrap();
    until_state(&task.events, ConversationState::Done);
}

#[test]
fn an_agent_that_can_no_longer_be_started_is_not_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = Arc::new(Vanishing(std::sync::Mutex::new(0)));
    let acp = FakeAcpAgent::with_turns([vec![Step::Exit], vec![Step::Exit]]);
    let mut config = config(&Arc::new(FakeDriver::new()));
    config.driver = Arc::new(acp.clone());
    run_over_acp(&mut config, AGENT);
    let home = dir.path().join("1");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("claude-agent-acp"), "").unwrap();
    let release = adrhub_agent::acp::adapter::Release { version: "1".into(), url: "x".into(), sha256: "wrong".into() };
    config.adapter = Arc::new(adrhub_agent::acp::adapter::Adapter::new(dir.path(), release, adapter.clone()));
    config.retry_waits = vec![Duration::from_millis(100); 3];
    let agent = Agent::new(config).unwrap();
    let task = agent.start_task(project("shop"), "go").unwrap();
    until(&task.events, |e| matches!(e, ConversationEvent::Retrying { .. }));
    std::fs::remove_dir_all(&home).unwrap();
    let events = until(&task.events, |e| matches!(e, ConversationEvent::StateChanged(ConversationState::Failed { .. })));
    assert!(!events.iter().any(|e| matches!(e, ConversationEvent::Retrying { .. })), "{events:?}");
    assert_eq!(*adapter.0.lock().unwrap(), 1, "downloaded once more, not three times");
}

/// Always hands out something with the wrong checksum, and counts.
struct Vanishing(std::sync::Mutex<usize>);

impl adrhub_agent::acp::adapter::Download for Vanishing {
    fn open(&self, _: &str) -> Result<(Box<dyn std::io::Read>, Option<u64>), String> {
        *self.0.lock().unwrap() += 1;
        Ok((Box::new(&b"tampered"[..]), None))
    }
}
