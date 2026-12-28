//! Shared helpers for tests at the Agent crate's public interface.
#![allow(dead_code)]

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use adrhub_agent::{
    acp::adapter::Adapter,
    fake::{lines, FakeDriver},
    Agent, AgentConfig, AgentKind, Connection, ConversationEvent, ConversationState, Events, McpServer, Project, ProjectId,
};

pub fn fixture(name: &str) -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(format!("{name}.jsonl"));
    lines(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
}

/// Split a fixture before the first line containing `marker`.
pub fn split_at(all: Vec<String>, marker: &str) -> (Vec<String>, Vec<String>) {
    let i = all.iter().position(|l| l.contains(marker)).unwrap_or_else(|| panic!("no line with {marker}"));
    let mut first = all;
    let second = first.split_off(i);
    (first, second)
}

pub fn project(name: &str) -> Project {
    Project { id: ProjectId(format!("git@github.com:acme/{name}.git")), working_folder: PathBuf::from(format!("/work/{name}")) }
}

pub fn config(driver: &Arc<FakeDriver>) -> AgentConfig {
    let mut config = AgentConfig::new(driver.clone(), mcp_server());
    config.program = "claude".into();
    // Tests never download the real one.
    config.adapter = Arc::new(Adapter::at("claude-agent-acp"));
    config.retry_waits = vec![Duration::from_millis(1); 3];
    config
}

/// Starts new Conversations over ACP with `agent`, on settings folders of the test's own.
pub fn run_over_acp(config: &mut AgentConfig, agent: AgentKind) {
    config.agent = agent;
    config.connection = Connection::Acp;
    config.hub_tools = vec!["list_adrs".into()];
    config.antigravity.program = "agy".into();
    config.antigravity.home = tempfile::tempdir().unwrap().keep();
}

/// What the ACP Connection launches for `agent`.
pub fn program(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::ClaudeCode => "claude-agent-acp",
        AgentKind::Antigravity => "agy",
    }
}

pub fn mcp_server() -> McpServer {
    McpServer {
        url: "http://127.0.0.1:7419/mcp".into(),
        task_header: "x-adrhub-task".into(),
        project_header: "x-adrhub-project".into(),
        permission_prompt_tool: "permission_prompt".into(),
    }
}

pub fn agent(driver: &Arc<FakeDriver>) -> Agent {
    Agent::new(config(driver)).expect("agent starts")
}

const TIMEOUT: Duration = Duration::from_secs(5);

/// The next event, failing the test after a timeout.
pub fn next(events: &Events) -> ConversationEvent {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match events.try_recv() {
            Ok(e) => return e,
            Err(async_channel::TryRecvError::Closed) => panic!("event stream closed"),
            Err(async_channel::TryRecvError::Empty) if Instant::now() > deadline => panic!("no event within {TIMEOUT:?}"),
            Err(_) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

/// Events up to and including the first one matching `stop`.
pub fn until(events: &Events, stop: impl Fn(&ConversationEvent) -> bool) -> Vec<ConversationEvent> {
    let mut got = vec![];
    loop {
        let e = next(events);
        let done = stop(&e);
        got.push(e);
        if done {
            return got;
        }
    }
}

pub fn until_state(events: &Events, state: ConversationState) -> Vec<ConversationEvent> {
    until(events, |e| *e == ConversationEvent::StateChanged(state.clone()))
}

pub fn until_turn_ended(events: &Events) -> Vec<ConversationEvent> {
    until(events, |e| matches!(e, ConversationEvent::TurnEnded { .. }))
}

/// Wait until `check` holds, failing after a timeout.
pub fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub fn text(events: &[ConversationEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            ConversationEvent::TextDelta(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

/// Events with text deltas merged and state changes dropped, for order checks.
pub fn outline(events: &[ConversationEvent]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for e in events {
        let item = match e {
            ConversationEvent::TextDelta(_) => "text".to_string(),
            ConversationEvent::ToolActivity { tool, target } => format!("tool {tool} {}", target.clone().unwrap_or_default()),
            ConversationEvent::TurnEnded { interrupted } => format!("turn ended interrupted={interrupted}"),
            ConversationEvent::QuestionsAsked(b) => format!("questions {}", b.questions.len()),
            ConversationEvent::PermissionRequested(p) => format!("permission {}", p.tool),
            ConversationEvent::StateChanged(_) => continue,
            ConversationEvent::ExpiryWarning { .. } => "expiry warning".into(),
            ConversationEvent::Retrying { attempt, of, .. } => format!("retrying {attempt} of {of}"),
            ConversationEvent::RetryOffered => "retry offered".into(),
            ConversationEvent::Error(m) => format!("error {m}"),
        };
        if out.last() != Some(&item) || item != "text" {
            out.push(item);
        }
    }
    out
}
