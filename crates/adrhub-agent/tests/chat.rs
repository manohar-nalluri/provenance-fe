//! Seam 1: Chats, through the Agent crate's public interface with the fake driver
//! replaying fixtures recorded from the real `claude` (ticket 01).

mod common;

use std::sync::Arc;

use adrhub_agent::{
    fake::{FakeDriver, FakeInstallation, FakeScript},
    AgentError, ConversationEvent, ConversationState,
};
use common::*;
use serde_json::Value;

#[test]
fn starting_a_chat_launches_the_agent_headless_in_the_project_folder() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();

    let launches = driver.launches();
    assert_eq!(launches.len(), 1);
    let launch = &launches[0];
    assert_eq!(launch.working_folder, project("shop").working_folder);
    assert_eq!(launch.program, std::path::PathBuf::from("claude"));
    assert!(launch.has_flag("-p"));
    assert_eq!(launch.flag_value("--input-format"), Some("stream-json"));
    assert_eq!(launch.flag_value("--output-format"), Some("stream-json"));
    assert!(launch.has_flag("--include-partial-messages"));
    assert!(!launch.has_flag("--bare"), "never --bare: it ignores the User's sign-in");
    assert_eq!(launch.flag_value("--session-id"), Some(chat.id.as_str()));
    assert_eq!(agent.state(&chat.id), Some(ConversationState::Idle));
    // ADRs change only through the app's tools (Manohar-ADR-002): no file-editing tools.
    assert_eq!(launch.flag_value("--tools"), Some("Read,Grep,Glob"));
    // Reads run without asking only inside the Project's folder: a bare `Read` rule would
    // let the Agent read any file on the Mac (the Project boundary).
    assert_eq!(launch.flag_value("--allowedTools"), Some("Read(//work/shop/**),mcp__adrhub"));
    assert_eq!(launch.flag_value("--permission-prompt-tool"), Some("stdio"), "other permissions are asked live");
}

#[test]
fn a_chats_adr_hub_connection_is_pinned_to_its_project() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    agent.start_chat(project("shop")).unwrap();

    let mcp: Value = serde_json::from_str(driver.launches()[0].flag_value("--mcp-config").unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["adrhub"]["headers"]["x-adrhub-project"], "/work/shop");
}

#[test]
fn a_chat_starts_with_instructions_about_its_project_and_tools() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    agent.start_chat(project("shop")).unwrap();

    let prompt = driver.launches()[0].flag_value("--append-system-prompt").unwrap().to_owned();
    assert!(prompt.contains("`/work/shop`"), "{prompt}");
    assert!(prompt.contains("get_concepts"), "{prompt}");
    assert!(prompt.contains("ADR IDs"), "{prompt}");
    assert!(prompt.contains("never change code"), "{prompt}");
}

#[test]
fn a_turn_streams_tool_activity_and_text_then_ends() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();

    agent.send(&chat.id, "What is in notes.txt?").unwrap();
    let events = until_turn_ended(&chat.events);

    assert_eq!(events.first(), Some(&ConversationEvent::StateChanged(ConversationState::Running)));
    assert_eq!(outline(&events), ["tool Read /project/notes.txt", "text", "turn ended interrupted=false"]);
    assert_eq!(text(&events), "The file notes.txt contains the text \"hello world\".");
    assert_eq!(next(&chat.events), ConversationEvent::StateChanged(ConversationState::Idle));

    let written: Value = serde_json::from_str(&driver.written(0)[0]).unwrap();
    assert_eq!(written["type"], "user");
    assert_eq!(written["message"]["content"], "What is in notes.txt?");
}

#[test]
fn one_process_takes_several_turns() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(
        FakeScript::new().on_user_message(fixture("chat_turn")).on_user_message(fixture("chat_permission_allowed")),
    );
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();

    agent.send(&chat.id, "first").unwrap();
    until_turn_ended(&chat.events);
    agent.send(&chat.id, "second").unwrap();
    let events = until_turn_ended(&chat.events);
    assert_eq!(text(&events), "Done.");
    assert_eq!(driver.launches().len(), 1);
}

#[test]
fn interrupting_a_running_turn_ends_it_cleanly() {
    let driver = Arc::new(FakeDriver::new());
    let (before, after) = split_at(fixture("chat_interrupted_turn"), "\"control_response\"");
    driver.push_script(FakeScript::new().on_user_message(before).on_interrupt(after));
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();

    agent.send(&chat.id, "Write a long essay").unwrap();
    until(&chat.events, |e| matches!(e, ConversationEvent::TextDelta(_)));
    agent.interrupt(&chat.id).unwrap();
    let events = until_turn_ended(&chat.events);

    assert_eq!(events.last(), Some(&ConversationEvent::TurnEnded { interrupted: true }));
    assert!(!events.iter().any(|e| matches!(e, ConversationEvent::Error(_))), "an interrupt is not an error: {events:?}");
    assert_eq!(next(&chat.events), ConversationEvent::StateChanged(ConversationState::Idle));
    let interrupt: Value = serde_json::from_str(&driver.written(0)[1]).unwrap();
    assert_eq!(interrupt["request"]["subtype"], "interrupt");
    assert_eq!(driver.running(), 1, "the process stays up for the next turn");
}

#[test]
fn an_agent_that_dies_mid_turn_ends_the_turn_with_an_error() {
    let driver = Arc::new(FakeDriver::new());
    let (before, _) = split_at(fixture("chat_turn"), "\"result\"");
    driver.push_script(FakeScript::new().on_user_message(before).then_exit(1));
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();

    agent.send(&chat.id, "hi").unwrap();
    let events = until_state(&chat.events, ConversationState::Idle);
    let outline = outline(&events);
    assert!(outline.contains(&"turn ended interrupted=true".to_string()), "{outline:?}");
    assert!(outline.iter().any(|e| e.starts_with("error") && e.contains("exit code 1")), "{outline:?}");
}

#[test]
fn missing_claude_code_is_reported() {
    let driver = Arc::new(FakeDriver::with_installation(FakeInstallation::Missing));
    let err = agent(&driver).start_chat(project("shop")).unwrap_err();
    assert_eq!(err, AgentError::NotInstalled);
    assert!(err.to_string().contains("not installed"), "{err}");
}

#[test]
fn signed_out_claude_code_is_reported() {
    let driver = Arc::new(FakeDriver::with_installation(FakeInstallation::Installed {
        version: "2.1.351".into(),
        signed_in: false,
    }));
    let err = agent(&driver).start_chat(project("shop")).unwrap_err();
    assert_eq!(err, AgentError::SignedOut);
    assert!(err.to_string().contains("sign in"), "{err}");
    assert!(driver.launches().is_empty());
}

#[test]
fn too_old_claude_code_is_reported() {
    let driver = Arc::new(FakeDriver::with_installation(FakeInstallation::Installed {
        version: "2.1.200".into(),
        signed_in: true,
    }));
    let err = agent(&driver).start_chat(project("shop")).unwrap_err();
    assert!(matches!(&err, AgentError::TooOld { found, .. } if found == "2.1.200"), "{err:?}");
    assert!(err.to_string().contains("update"), "{err}");
}

#[test]
fn sending_to_an_unknown_conversation_fails() {
    let driver = Arc::new(FakeDriver::new());
    let agent = agent(&driver);
    let err = agent.send(&adrhub_agent::ConversationId("nope".into()), "hi").unwrap_err();
    assert_eq!(err, AgentError::UnknownConversation);
}
