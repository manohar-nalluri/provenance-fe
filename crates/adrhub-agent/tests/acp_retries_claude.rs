//! Trying again over ACP with Claude Code: see the shared file.

mod common;

const AGENT: adrhub_agent::AgentKind = adrhub_agent::AgentKind::ClaudeCode;

include!("shared/acp_retries.rs");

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
