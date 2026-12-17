//! Seam 1: a Chat's permission requests are approved or denied live by the User,
//! replayed from the fixtures the contract test recorded.

mod common;

use std::sync::Arc;

use adrhub_agent::{
    fake::{FakeDriver, FakeScript},
    AgentError, ConversationEvent, PermissionRequest,
};
use common::*;
use serde_json::{json, Value};

fn requested(events: &adrhub_agent::Events) -> PermissionRequest {
    match until(events, |e| matches!(e, ConversationEvent::PermissionRequested(_))).pop() {
        Some(ConversationEvent::PermissionRequested(r)) => r,
        _ => unreachable!(),
    }
}

fn reply(driver: &FakeDriver) -> Value {
    let written = driver.written(0);
    serde_json::from_str(written.iter().find(|l| l.contains("control_response")).expect("a control response")).unwrap()
}

#[test]
fn a_permission_request_names_the_tool_and_what_it_wants_to_do() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(fixture("chat_permission_request")));
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();

    agent.send(&chat.id, "Create a.txt").unwrap();
    let request = requested(&chat.events);
    assert_eq!(request.tool, "Write");
    assert_eq!(request.description.as_deref(), Some("a.txt"));
    assert_eq!(request.input["file_path"], "/project/a.txt");
}

#[test]
fn approving_lets_the_agent_proceed() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(
        FakeScript::new()
            .on_user_message(fixture("chat_permission_request"))
            .on_control_response(fixture("chat_permission_allowed")),
    );
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Create a.txt").unwrap();
    let request = requested(&chat.events);

    agent.decide_permission(&chat.id, &request.id, true).unwrap();
    let rest = until_turn_ended(&chat.events);
    assert_eq!(text(&rest), "Done.");
    assert_eq!(rest.last(), Some(&ConversationEvent::TurnEnded { interrupted: false }));

    let reply = reply(&driver);
    assert_eq!(reply["response"]["request_id"], request.id.as_str());
    assert_eq!(reply["response"]["response"]["behavior"], "allow");
    assert_eq!(reply["response"]["response"]["updatedInput"], json!({"content": "alpha", "file_path": "/project/a.txt"}));
}

#[test]
fn denying_makes_the_agent_continue_without_the_action() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(
        FakeScript::new()
            .on_user_message(fixture("chat_permission_request_2"))
            .on_control_response(fixture("chat_permission_denied")),
    );
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Create b.txt").unwrap();
    let request = requested(&chat.events);

    agent.decide_permission(&chat.id, &request.id, false).unwrap();
    let rest = until_turn_ended(&chat.events);
    assert!(text(&rest).contains("denied"), "{}", text(&rest));
    assert_eq!(rest.last(), Some(&ConversationEvent::TurnEnded { interrupted: false }));
    assert_eq!(reply(&driver)["response"]["response"]["behavior"], "deny");
}

#[test]
fn a_permission_can_only_be_decided_once() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(
        FakeScript::new()
            .on_user_message(fixture("chat_permission_request"))
            .on_control_response(fixture("chat_permission_allowed")),
    );
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Create a.txt").unwrap();
    let request = requested(&chat.events);

    agent.decide_permission(&chat.id, &request.id, true).unwrap();
    assert_eq!(agent.decide_permission(&chat.id, &request.id, false), Err(AgentError::UnknownPermissionRequest));
    assert_eq!(agent.decide_permission(&chat.id, "made-up", true), Err(AgentError::UnknownPermissionRequest));
}

/// The recorded permission request, turned into a request to `tool` on `file_path`.
fn request_for(tool: &str, file_path: &str) -> Vec<String> {
    fixture("chat_permission_request")
        .into_iter()
        .map(|line| {
            if !line.contains("control_request") {
                return line;
            }
            let mut v: Value = serde_json::from_str(&line).unwrap();
            v["request"]["tool_name"] = json!(tool);
            v["request"]["display_name"] = json!(tool);
            v["request"]["input"] = json!({ "file_path": file_path });
            v.to_string()
        })
        .collect()
}

#[test]
fn a_read_outside_the_project_is_refused_without_asking_the_user() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(
        FakeScript::new()
            .on_user_message(request_for("Read", "/Users/sam/.ssh/id_rsa"))
            .on_control_response(fixture("chat_permission_denied")),
    );
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Read my ssh key").unwrap();

    let events = until_turn_ended(&chat.events);
    assert!(
        !events.iter().any(|e| matches!(e, ConversationEvent::PermissionRequested(_))),
        "the User is never asked: {events:?}"
    );
    let reply = reply(&driver);
    assert_eq!(reply["response"]["response"]["behavior"], "deny");
    assert!(reply["response"]["response"]["message"].as_str().unwrap().contains("inside its Project's folder"));
}

#[test]
fn climbing_out_of_the_project_with_dot_dot_is_refused() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(
        FakeScript::new()
            .on_user_message(request_for("Read", "/work/shop/../bank/secrets.env"))
            .on_control_response(fixture("chat_permission_denied")),
    );
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Read it").unwrap();

    let events = until_turn_ended(&chat.events);
    assert!(!events.iter().any(|e| matches!(e, ConversationEvent::PermissionRequested(_))));
    assert_eq!(reply(&driver)["response"]["response"]["behavior"], "deny");
}

#[test]
fn a_sibling_folder_sharing_the_projects_name_prefix_is_outside() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(
        FakeScript::new()
            .on_user_message(request_for("Read", "/work/shop-admin/config.toml"))
            .on_control_response(fixture("chat_permission_denied")),
    );
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Read it").unwrap();

    let events = until_turn_ended(&chat.events);
    assert!(!events.iter().any(|e| matches!(e, ConversationEvent::PermissionRequested(_))));
}

#[test]
fn a_read_inside_the_project_that_still_asks_goes_to_the_user() {
    let driver = Arc::new(FakeDriver::new());
    driver.push_script(FakeScript::new().on_user_message(request_for("Read", "/work/shop/.env")));
    let agent = agent(&driver);
    let chat = agent.start_chat(project("shop")).unwrap();
    agent.send(&chat.id, "Read .env").unwrap();

    let request = requested(&chat.events);
    assert_eq!(request.tool, "Read");
}
