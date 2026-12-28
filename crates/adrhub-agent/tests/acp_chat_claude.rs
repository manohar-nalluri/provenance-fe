//! Chats over ACP with Claude Code: see the shared file.

mod common;

const AGENT: adrhub_agent::AgentKind = adrhub_agent::AgentKind::ClaudeCode;

include!("shared/acp_chat.rs");

#[test]
fn a_chat_runs_the_users_claude_pinned_to_its_project() {
    let f = fixture();
    let acp = FakeAcpAgent::default();
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    agent.send(&chat.id, "hi").unwrap();
    until_turn_ended(&chat.events);

    let launch = &acp.launches()[0];
    assert_eq!(launch.program, std::path::Path::new("claude-agent-acp"));
    assert_eq!(launch.working_folder, f.project.working_folder);
    assert_eq!(launch.env, [("CLAUDE_CODE_EXECUTABLE".to_owned(), "claude".to_owned())]);
    let new = &acp.params("session/new")[0];
    assert_eq!(new["mcpServers"][0]["name"], "adrhub");
    assert_eq!(new["mcpServers"][0]["headers"], json!([{"name": "x-adrhub-project", "value": f.project.working_folder}]));
    assert_eq!(new["_meta"]["claudeCode"]["options"]["tools"], json!(["Read", "Grep", "Glob"]));
    assert!(new["systemPrompt"].to_string().contains("Stay inside it"));
}

/// The User picks another Agent in Settings while the app runs.
#[test]
fn a_new_choice_is_for_new_conversations_only() {
    use adrhub_agent::{AgentChoice, AgentKind};
    let f = fixture();
    let acp = FakeAcpAgent::default();
    let agent = f.agent(&acp);
    let before = agent.start_chat(f.project.clone()).unwrap();
    let pinned = agent.pinned();
    agent.choose(AgentChoice { agent: AgentKind::Antigravity, connection: Connection::Headless });
    let after = agent.start_chat(f.project.clone()).unwrap();
    let still = pinned.start_chat(f.project.clone()).unwrap();
    agent.send(&before.id, "hi").unwrap();
    until_turn_ended(&before.events);

    let runs = |id| agent.conversation(id).map(|r| (r.agent, r.connection)).unwrap();
    assert_eq!(runs(&before.id), (AgentKind::ClaudeCode, Connection::Acp));
    assert_eq!(runs(&after.id), (AgentKind::Antigravity, Connection::Acp));
    assert_eq!(runs(&still.id), (AgentKind::ClaudeCode, Connection::Acp));
}
