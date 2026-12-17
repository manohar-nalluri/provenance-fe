//! Seam 1: Conversations survive the app quitting and are resumed by their id.

mod common;

use std::sync::Arc;

use adrhub_agent::{
    driver::LaunchSpec,
    fake::{FakeDriver, FakeScript},
    records::{InMemoryRecordStore, JsonFileRecordStore, RecordStore},
    Agent, AgentError, ConversationKind, ConversationState,
};
use common::*;

fn agent_with(driver: &Arc<FakeDriver>, records: Arc<dyn RecordStore>) -> Agent {
    let mut config = config(driver);
    config.records = records;
    Agent::new(config).unwrap()
}

/// The permission setup flags Claude Code needs again on every launch.
fn setup_flags(launch: &LaunchSpec) -> Vec<(String, Option<String>)> {
    ["--tools", "--allowedTools", "--permission-mode", "--settings", "--mcp-config", "--permission-prompt-tool"]
        .iter()
        .map(|f| (f.to_string(), launch.flag_value(f).map(String::from)))
        .collect()
}

#[test]
fn starting_a_conversation_stores_its_record_under_the_app_chosen_id() {
    let driver = Arc::new(FakeDriver::new());
    let records = Arc::new(InMemoryRecordStore::new());
    let agent = agent_with(&driver, records.clone());
    let chat = agent.start_chat(project("shop")).unwrap();

    let stored = records.load_all().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, chat.id);
    assert_eq!(stored[0].kind, ConversationKind::Chat);
    assert_eq!(stored[0].project, project("shop"));
    assert_eq!(driver.launches()[0].flag_value("--session-id"), Some(chat.id.as_str()));
}

#[test]
fn conversations_and_their_states_are_listed_after_a_restart() {
    let driver = Arc::new(FakeDriver::new());
    let records = Arc::new(InMemoryRecordStore::new());
    let (a, b) = {
        let agent = agent_with(&driver, records.clone());
        let a = agent.start_chat(project("shop")).unwrap();
        let b = agent.start_chat(project("blog")).unwrap();
        agent.send(&b.id, "still thinking when the app quits").unwrap();
        (a.id, b.id)
    };

    let after = agent_with(&driver, records);
    let mut listed: Vec<_> = after.conversations().into_iter().map(|r| (r.id, r.project.id, r.state)).collect();
    listed.sort_by(|x, y| x.0.cmp(&y.0));
    let mut expected = vec![
        (a, project("shop").id, ConversationState::Idle),
        // A turn cut short by the quit cannot continue; the Chat is the User's turn again.
        (b, project("blog").id, ConversationState::Idle),
    ];
    expected.sort_by(|x, y| x.0.cmp(&y.0));
    assert_eq!(listed, expected);
}

#[test]
fn sending_to_a_chat_without_a_process_resumes_it_with_the_same_permission_setup() {
    let driver = Arc::new(FakeDriver::new());
    let records = Arc::new(InMemoryRecordStore::new());
    let id = agent_with(&driver, records.clone()).start_chat(project("shop")).unwrap().id;

    driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let after = agent_with(&driver, records);
    let events = after.subscribe(&id).unwrap();
    after.send(&id, "What is in notes.txt?").unwrap();
    let turn = until_turn_ended(&events);
    assert_eq!(text(&turn), "The file notes.txt contains the text \"hello world\".");

    let launches = driver.launches();
    assert_eq!(launches.len(), 2);
    let (first, resumed) = (&launches[0], &launches[1]);
    assert_eq!(resumed.flag_value("--resume"), Some(id.as_str()));
    assert!(!resumed.has_flag("--session-id"));
    assert_eq!(resumed.working_folder, first.working_folder);
    assert_eq!(setup_flags(resumed), setup_flags(first));
}

#[test]
fn a_second_process_for_a_conversation_is_refused() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();

    let err = agent.resume(&chat.id).unwrap_err();
    assert_eq!(err, AgentError::AlreadyRunning);
    assert!(err.to_string().contains("only one"), "{err}");
    assert_eq!(driver.launches().len(), 1);
    assert_eq!(driver.running(), 1);
}

#[test]
fn resume_after_restart_starts_exactly_one_process() {
    let driver = Arc::new(FakeDriver::new());
    let records = Arc::new(InMemoryRecordStore::new());
    let id = agent_with(&driver, records.clone()).start_chat(project("shop")).unwrap().id;

    let after = agent_with(&driver, records);
    after.resume(&id).unwrap();
    assert_eq!(after.resume(&id).unwrap_err(), AgentError::AlreadyRunning);
    after.send(&id, "hi").unwrap();
    assert_eq!(driver.launches().len(), 2, "send reuses the resumed process");
}

#[test]
fn records_can_live_in_json_files() {
    let dir = tempfile::tempdir().unwrap();
    let driver = Arc::new(FakeDriver::new());
    let id = agent_with(&driver, Arc::new(JsonFileRecordStore::new(dir.path()))).start_chat(project("shop")).unwrap().id;

    let after = agent_with(&driver, Arc::new(JsonFileRecordStore::new(dir.path())));
    let record = after.conversation(&id).expect("record reloaded from disk");
    assert_eq!(record.project, project("shop"));
    assert_eq!(record.kind, ConversationKind::Chat);
}
