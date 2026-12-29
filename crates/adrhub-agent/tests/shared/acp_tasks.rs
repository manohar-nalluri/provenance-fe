// Tasks over ACP at the Agent interface, against a scripted Agent.
// Included once per Agent, which names itself in `AGENT`.

use std::sync::Arc;

use adrhub_agent::{
    fake::{FakeDriver, FakeScript},
    fake_acp::{FakeAcpAgent, Step},
    records::InMemoryRecordStore,
    Agent, AgentError, ConversationEvent, ConversationState, Project, ProjectId,
};
use common::*;
use serde_json::json;

fn shop() -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().canonicalize().unwrap();
    std::fs::write(folder.join("a.md"), "").unwrap();
    (dir, Project { id: project("shop").id, working_folder: folder })
}

fn agent_over(acp: &FakeAcpAgent, records: &Arc<InMemoryRecordStore>) -> Agent {
    let mut config = config(&Arc::new(FakeDriver::new()));
    config.driver = Arc::new(acp.clone());
    run_over_acp(&mut config, AGENT);
    config.records = records.clone();
    config.task_env = Some("ADRHUB_TASK".into());
    config.acp_task_headers = vec![("x-adrhub-import-conflicts".into(), "1".into())];
    Agent::new(config).unwrap()
}

#[test]
fn a_task_works_towards_its_goal_and_is_done_without_asking() {
    let (_dir, shop) = shop();
    let acp = FakeAcpAgent::with_turns([vec![
        Step::ask("read", &shop.working_folder.join("a.md")),
        Step::Ask(json!({"title": "Ask the User", "kind": "other"})),
        Step::text("All decided."),
    ]]);
    let agent = agent_over(&acp, &Arc::default());
    let task = agent.start_task(shop, "Decide every file").unwrap();
    let events = until_state(&task.events, ConversationState::Done);
    assert!(!events.iter().any(|e| matches!(e, ConversationEvent::PermissionRequested(_) | ConversationEvent::QuestionsAsked(_))));
    assert_eq!(acp.decisions(), ["allow", "reject"]);
    assert_eq!(acp.running(), 0, "its process ends with it");

    assert_eq!(acp.params("session/prompt")[0]["prompt"][0]["text"], "Decide every file");
    assert_eq!(
        acp.params("session/new")[0]["mcpServers"][0]["headers"],
        json!([{"name": "x-adrhub-task", "value": task.id.as_str()}, {"name": "x-adrhub-import-conflicts", "value": "1"}])
    );
    assert!(acp.launches()[0].env.contains(&("ADRHUB_TASK".into(), task.id.to_string())));
}

#[test]
fn a_task_can_be_cancelled() {
    let (_dir, shop) = shop();
    let acp = FakeAcpAgent::with_turns([vec![Step::text("Working"), Step::UntilCancelled]]);
    let agent = agent_over(&acp, &Arc::default());
    let task = agent.start_task(shop, "go").unwrap();
    until(&task.events, |e| matches!(e, ConversationEvent::TextDelta(_)));
    agent.cancel(&task.id).unwrap();
    until_state(&task.events, ConversationState::Cancelled);
    assert_eq!(acp.running(), 0);
}

#[test]
fn one_task_runs_per_project_across_both_connections() {
    let (_dir, shop) = shop();
    let records: Arc<InMemoryRecordStore> = Arc::default();
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let mut headless = config(&driver);
    headless.records = records.clone();
    let waiting = Agent::new(headless).unwrap().start_task(shop.clone(), "go").unwrap();
    until_state(&waiting.events, ConversationState::WaitingForAnswers);

    // The developer switches the setting and restarts the app.
    let acp = FakeAcpAgent::default();
    let agent = agent_over(&acp, &records);
    assert_eq!(agent.start_task(shop.clone(), "go").unwrap_err(), AgentError::TaskAlreadyRunning);
    assert!(acp.launches().is_empty());
    let elsewhere = Project { id: ProjectId("git@github.com:acme/bank.git".into()), ..shop };
    let other = agent.start_task(elsewhere, "go").unwrap();
    until_state(&other.events, ConversationState::Done);
}
