//! Chats over ACP with Antigravity: see the shared file.

mod common;

const AGENT: adrhub_agent::AgentKind = adrhub_agent::AgentKind::Antigravity;

include!("shared/acp_chat.rs");

/// Everything that keeps `agy` in: its own settings folder, a working folder outside the
/// Project, an agent with one tool, and the Chat's instructions inside it.
#[test]
fn a_chat_runs_the_users_agy_away_from_the_project_and_its_own_settings() {
    let f = fixture();
    let acp = FakeAcpAgent::default();
    let agent = f.agent(&acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    agent.send(&chat.id, "hi").unwrap();
    until_turn_ended(&chat.events);

    let launch = &acp.launches()[0];
    assert_eq!(launch.program, std::path::Path::new("agy"));
    assert!(launch.env.is_empty(), "{:?}", launch.env);
    let home = std::path::PathBuf::from(launch.flag_value("--gemini-dir").unwrap());
    assert_eq!(launch.working_folder, home.join("empty"));
    let settings = std::fs::read_to_string(home.join("antigravity-cli/settings.json")).unwrap();
    assert_eq!(settings, r#"{"toolPermission": "strict"}"#);
    let name = launch.flag_value("--agent").unwrap();
    let definition = std::fs::read_to_string(home.join("config/agents").join(name).join("agent.md")).unwrap();
    assert!(definition.contains("\ntools: [read_file]\n") && definition.contains("excludeDefaultComponents: true"), "{definition}");
    assert!(definition.contains("Stay inside it") && definition.contains(f.project.working_folder.to_str().unwrap()));

    let new = &acp.params("session/new")[0];
    assert_eq!(new["cwd"], json!(home.join("empty")));
    assert_eq!(new["mcpServers"][0]["headers"], json!([{"name": "x-adrhub-project", "value": f.project.working_folder}]));
    assert_eq!(new["_meta"], json!({"antigravity": {"eagerMcpServers": ["adrhub"]}}));
}

#[test]
fn adr_hub_tools_run_without_asking_but_lookalikes_do_not() {
    let f = fixture();
    let hub = |name: &str| Step::Ask(json!({"title": name, "name": name, "kind": "other", "rawInput": {"file": "docs/adr/1.md"}}));
    let acp = FakeAcpAgent::with_turns([vec![
        hub("mcp_adrhub_list_adrs"),
        hub("mcp_adrhub_x_list_adrs"),
        hub("mcp_adrhub_ceb933cc_list_adrs"),
        hub("mcp_adrhub_wipe"),
    ]]);
    let agent = f.agent(&acp);
    let task = agent.start_task(f.project.clone(), "go").unwrap();
    until_state(&task.events, ConversationState::Done);
    assert_eq!(acp.decisions(), ["allow", "reject", "reject", "reject"]);
}

#[test]
fn a_toolless_task_gets_an_agent_without_tools() {
    let f = fixture();
    let acp = FakeAcpAgent::with_turns([vec![Step::ask("read", &f.project.working_folder.join("a.md"))]]);
    let agent = f.agent(&acp);
    let task = agent.start_toolless_task(f.project.clone(), "Decide").unwrap();
    until_state(&task.events, ConversationState::Done);
    assert_eq!(acp.decisions(), ["reject"]);
    let launch = &acp.launches()[0];
    let home = std::path::PathBuf::from(launch.flag_value("--gemini-dir").unwrap());
    let definition = home.join("config/agents").join(launch.flag_value("--agent").unwrap()).join("agent.md");
    assert!(std::fs::read_to_string(definition).unwrap().contains("\ntools: []\n"));
    assert_eq!(acp.params("session/new")[0]["mcpServers"], json!([]));
}

#[test]
fn it_does_not_start_when_something_was_put_in_its_working_folder() {
    let f = fixture();
    let acp = FakeAcpAgent::default();
    let mut config = config(&Arc::new(adrhub_agent::fake::FakeDriver::new()));
    config.driver = Arc::new(acp.clone());
    run_over_acp(&mut config, AGENT);
    std::fs::create_dir_all(config.antigravity.home.join("empty/.agents")).unwrap();
    let agent = Agent::new(config).unwrap();
    let why = agent.start_chat(f.project.clone()).unwrap_err().to_string();
    assert!(why.contains("should be empty but holds .agents"), "{why}");
    assert!(acp.launches().is_empty());
}

/// An `agy` that answers `--version` and `login --status` as told.
struct Installed {
    version: Option<&'static str>,
    signed_in: bool,
}

impl adrhub_agent::driver::ProcessDriver for Installed {
    fn spawn(&self, _: &adrhub_agent::driver::LaunchSpec) -> Result<adrhub_agent::driver::Spawned, adrhub_agent::driver::SpawnError> {
        panic!("nothing may start")
    }

    fn run(&self, program: &std::path::Path, args: &[&str]) -> Result<adrhub_agent::driver::CommandOutput, adrhub_agent::driver::SpawnError> {
        use adrhub_agent::driver::{CommandOutput, ExitStatus, SpawnError};
        assert_eq!(program, std::path::Path::new("agy"));
        let version = self.version.ok_or(SpawnError::NotFound("agy".into()))?;
        let code = if args == ["login", "--status"] && !self.signed_in { 1 } else { 0 };
        Ok(CommandOutput { status: ExitStatus { code: Some(code) }, stdout: format!("{version}\n") })
    }
}

#[test]
fn a_missing_old_or_signed_out_antigravity_is_explained_before_anything_starts() {
    let f = fixture();
    for (version, signed_in, expected) in [
        (None, true, AgentError::AntigravityNotInstalled),
        (Some("1.6.3"), true, AgentError::AntigravityTooOld { found: "1.6.3".into(), minimum: "1.6.4".into() }),
        (Some("1.6.4"), false, AgentError::AntigravitySignedOut),
    ] {
        let mut config = config(&Arc::new(adrhub_agent::fake::FakeDriver::new()));
        config.driver = Arc::new(Installed { version, signed_in });
        run_over_acp(&mut config, AGENT);
        let agent = Agent::new(config).unwrap();
        assert_eq!(agent.check_installation().unwrap_err(), expected);
        assert_eq!(agent.start_chat(f.project.clone()).unwrap_err(), expected);
    }
}

#[test]
fn antigravity_never_starts_on_headless() {
    let f = fixture();
    let acp = FakeAcpAgent::default();
    let mut config = config(&Arc::new(adrhub_agent::fake::FakeDriver::new()));
    config.driver = Arc::new(acp.clone());
    run_over_acp(&mut config, AGENT);
    config.connection = Connection::Headless;
    let agent = Agent::new(config).unwrap();
    assert_eq!(agent.connection(), Connection::Acp);
    let chat = agent.start_chat(f.project.clone()).unwrap();
    assert_eq!(agent.conversation(&chat.id).unwrap().connection, Connection::Acp);
}

/// `agy` goes on with the agent a session began with, so a Chat's instructions are sent.
#[test]
fn a_finished_task_continued_as_a_chat_gets_the_chats_instructions_once() {
    let f = fixture();
    let acp = FakeAcpAgent::with_turns([vec![Step::text("Done.")], vec![Step::text("Sure.")], vec![Step::text("Yes.")]]);
    let agent = f.agent(&acp);
    let task = agent.start_task(f.project.clone(), "go").unwrap();
    until_state(&task.events, ConversationState::Done);
    for text in ["Tell me more", "Really?"] {
        agent.send(&task.id, text).unwrap();
        until_state(&task.events, ConversationState::Running);
        until_state(&task.events, ConversationState::Idle);
    }
    let sent: Vec<_> = acp.params("session/prompt").iter().map(|p| p["prompt"].clone()).collect();
    assert_eq!(sent[0], json!([{"type": "text", "text": "go"}]));
    assert!(sent[1][0]["text"].as_str().unwrap().contains("Stay inside it"), "{}", sent[1]);
    assert_eq!(sent[1][1]["text"], "Tell me more");
    assert_eq!(sent[2], json!([{"type": "text", "text": "Really?"}]));
}
