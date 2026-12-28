//! Trying again over ACP with Antigravity: see the shared file.

mod common;

const AGENT: adrhub_agent::AgentKind = adrhub_agent::AgentKind::Antigravity;

include!("shared/acp_retries.rs");

#[test]
fn trying_again_never_needs_the_claude_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = Arc::new(Vanishing(std::sync::Mutex::new(0)));
    let acp = FakeAcpAgent::with_turns([vec![Step::Exit], vec![Step::text("ok")]]);
    let mut config = config(&Arc::new(FakeDriver::new()));
    config.driver = Arc::new(acp.clone());
    run_over_acp(&mut config, AGENT);
    let release = adrhub_agent::acp::adapter::Release { version: "1".into(), url: "x".into(), sha256: "wrong".into() };
    config.adapter = Arc::new(adrhub_agent::acp::adapter::Adapter::new(dir.path(), release, adapter.clone()));
    let agent = Agent::new(config).unwrap();
    let task = agent.start_task(project("shop"), "go").unwrap();
    until_state(&task.events, ConversationState::Done);
    assert_eq!(*adapter.0.lock().unwrap(), 0, "nothing is downloaded");
}
