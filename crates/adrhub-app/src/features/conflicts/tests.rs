//! The reconciliation Task end to end: the Agent crate with its fake driver, the
//! Agent's ADR tools (MCP server) and the in-memory store, all through public interfaces.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use adrhub_agent::{
    fake::{lines, FakeDriver, FakeScript},
    hook::{self, Answer},
    Agent, AgentConfig, ConversationEvent, ConversationState, Events, HookCommand, McpServerCommand, Project,
};
use adrhub_domain::{Adr, AdrId, AdrRef, Origin, ProjectId, Status};
use adrhub_agent_tools::{AdrToolServer, Caller};
use adrhub_store::{upload_set, AdrStore, InMemoryAdrStore, InMemoryTaskJournal, TaskJournal};
use serde_json::{json, Value};

use super::*;

const PROJECT: &str = "git@github.com:acme/shop.git";

fn pid() -> ProjectId {
    ProjectId(PROJECT.into())
}

fn project() -> Project {
    Project { id: pid(), working_folder: PathBuf::from("/work/shop") }
}

/// Every Answers hand-over currently in `dir`, as the hook would read them.
fn handoffs_in(dir: &Path) -> Vec<hook::Handoff> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| std::fs::read(e.ok()?.path()).ok())
                .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn fixture(name: &str) -> Vec<String> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../adrhub-agent/tests/fixtures").join(format!("{name}.jsonl"));
    lines(&std::fs::read_to_string(path).unwrap())
}

fn adr(origin: Origin, id: &str, title: &str, affects: &str) -> Adr {
    Adr {
        project: ProjectId(PROJECT.into()),
        origin,
        id: AdrId(id.into()),
        title: title.into(),
        status: Status::Accepted,
        affects: vec![affects.into()],
        supersedes: vec![],
        superseded_by: vec![],
        body: format!("We decided: {title}."),
        file: (origin == Origin::Local).then(|| PathBuf::from(format!("/work/shop/docs/adr/{id}.md"))),
    }
}

struct World {
    driver: Arc<FakeDriver>,
    store: Arc<InMemoryAdrStore>,
    journal: Arc<InMemoryTaskJournal>,
    answers: tempfile::TempDir,
    uploads: Arc<Mutex<Vec<String>>>,
    gate: Arc<InitialUploadGate>,
    agent: Agent,
    reconciliation: Reconciliation,
}

impl World {
    fn new() -> Self {
        Self::with(|_| {})
    }

    fn with(tweak: impl FnOnce(&mut AgentConfig)) -> Self {
        Self::build(tweak, None)
    }

    fn build(tweak: impl FnOnce(&mut AgentConfig), gate_file: Option<PathBuf>) -> Self {
        let driver = Arc::new(FakeDriver::new());
        let store = Arc::new(InMemoryAdrStore::new());
        let journal = Arc::new(InMemoryTaskJournal::new());
        let answers = tempfile::tempdir().unwrap();
        let mut config = AgentConfig::new(driver.clone());
        config.program = "claude".into();
        config.mcp_server = McpServerCommand { program: "/app/provenance".into(), args: vec!["agent-tools".into()] };
        config.hook = HookCommand { program: "/app/provenance".into(), args: vec!["agent-hook".into()] };
        config.answers_dir = answers.path().to_owned();
        config.resume_notice = Some(Arc::new(ChangedAdrsNotice { store: store.clone(), journal: journal.clone() }));
        tweak(&mut config);
        let agent = Agent::new(config).unwrap();
        let uploads = Arc::new(Mutex::new(vec![]));
        let gate = {
            let uploads = uploads.clone();
            let release = move |p: &ProjectId| uploads.lock().unwrap().push(p.0.clone());
            Arc::new(match gate_file {
                Some(file) => InitialUploadGate::with_file(file, release),
                None => InitialUploadGate::new(release),
            })
        };
        let reconciliation = Reconciliation::new(agent.clone(), store.clone(), gate.clone());
        Self { driver, store, journal, answers, uploads, gate, agent, reconciliation }
    }

    fn seed(&self, adrs: Vec<Adr>) {
        for a in adrs {
            self.store.put(a).unwrap();
        }
    }

    fn stored(&self, r: AdrRef) -> Adr {
        self.store.get(&pid(), &r).unwrap().unwrap().adr
    }
}

/// Acts as Claude Code would: starts the app's MCP server from the latest launch's
/// `--mcp-config` and calls a tool on it.
fn call_tool(driver: &FakeDriver, store: &Arc<InMemoryAdrStore>, journal: &Arc<InMemoryTaskJournal>, tool: &str, args: Value) {
    let launch = driver.launches().pop().unwrap();
    let config: Value = serde_json::from_str(launch.flag_value("--mcp-config").unwrap()).unwrap();
    let argv: Vec<String> =
        config["mcpServers"]["provenance"]["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().into()).collect();
    let after = |flag: &str| argv.iter().position(|a| a == flag).map(|i| argv[i + 1].clone());
    let caller = match after("--task") {
        Some(id) => Caller::Task { conversation_id: id },
        None => Caller::Chat,
    };
    let server = AdrToolServer::new(store.clone(), journal.clone(), ProjectId(after("--project").unwrap()), caller);
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let reply: Value = serde_json::from_str(&server.handle(&request.to_string()).unwrap()).unwrap();
    assert_ne!(reply["result"]["isError"], true, "{tool} failed: {reply}");
}

fn next(events: &Events) -> ConversationEvent {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(e) = events.try_recv() {
            return e;
        }
        assert!(Instant::now() < deadline, "no event in time");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn until_state(events: &Events, state: ConversationState) -> Vec<ConversationEvent> {
    let mut got = vec![];
    loop {
        let e = next(events);
        let done = e == ConversationEvent::StateChanged(state.clone());
        got.push(e);
        if done {
            return got;
        }
    }
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn opening_message(world: &World) -> String {
    let goal: Value = serde_json::from_str(&world.driver.written(0)[0]).unwrap();
    goal["message"]["content"].as_str().unwrap().to_owned()
}

#[test]
fn nothing_starts_reconciling_without_the_user() {
    let world = World::new();
    world.seed(vec![adr(Origin::Local, "Sam_ADR_001", "Use REST", "src/api/")]);
    assert!(world.driver.launches().is_empty());
    assert_eq!(world.gate.status(&pid()), GateStatus::NotStarted);
    assert!(!world.gate.may_upload(&pid()));
}

#[test]
fn the_opening_prompt_states_the_goal_and_the_same_id_conflicts() {
    let world = World::new();
    world.seed(vec![
        adr(Origin::Local, "Sam_ADR_001", "Use REST", "src/api/"),
        adr(Origin::Hub, "Sam_ADR_001", "Use GraphQL", "src/api/"),
        adr(Origin::Local, "Sam_ADR_002", "Use Postgres", "src/db/"),
        adr(Origin::Hub, "Ana_ADR_005", "Use MongoDB", "services/store/"),
    ]);
    world.reconciliation.start(&project()).unwrap();

    let prompt = opening_message(&world);
    assert!(prompt.starts_with(&format!("Reconcile the local ADRs of the Project {PROJECT}")), "{prompt}");
    assert!(prompt.contains("- Sam_ADR_001: local \"Use REST\" / hub \"Use GraphQL\""), "{prompt}");
    assert!(!prompt.contains("- Sam_ADR_002"), "different IDs are for the Agent to judge: {prompt}");
    assert!(prompt.contains("list_local_adrs") && prompt.contains("list_hub_adrs"), "{prompt}");
    assert!(prompt.contains("2 local ADRs and 2 hub ADRs"), "{prompt}");
}

#[test]
fn the_prompt_says_so_when_no_ids_are_shared() {
    let prompt = reconciliation_goal(&pid(), &[adr(Origin::Local, "Sam_ADR_002", "a", "x")], &[adr(Origin::Hub, "Ana_ADR_005", "b", "y")]);
    assert!(prompt.contains("No local ADR shares an ADR ID with a hub ADR."), "{prompt}");
}

#[test]
fn the_gate_is_held_until_done_and_then_the_upload_runs() {
    let world = World::new();
    let (before, result) = {
        let all = fixture("chat_permission_allowed");
        let i = all.iter().position(|l| l.contains("\"result\"")).unwrap();
        (all[..i].to_vec(), all[i..].to_vec())
    };
    world.driver.push_script(FakeScript::new().on_user_message(before).on_stdin_closed(result));
    let task = world.reconciliation.start(&project()).unwrap();
    assert_eq!(world.gate.status(&pid()), GateStatus::Held { task: task.id.clone() });
    assert!(world.uploads.lock().unwrap().is_empty());

    // The run has no result yet: the Task is still Running and the upload waits.
    std::thread::sleep(Duration::from_millis(20));
    assert!(!world.gate.may_upload(&pid()));
    world.agent.cancel(&task.id).unwrap();
    until_state(&task.events, ConversationState::Cancelled);
    assert!(!world.gate.may_upload(&pid()), "Cancelled keeps the upload held");

    world.driver.push_script(FakeScript::new().on_user_message(fixture("chat_permission_allowed")));
    let second = world.reconciliation.start(&project()).unwrap();
    until_state(&second.events, ConversationState::Done);
    eventually("upload released", || world.gate.may_upload(&pid()));
    assert_eq!(*world.uploads.lock().unwrap(), [PROJECT]);
}

#[test]
fn a_failed_task_keeps_the_upload_held() {
    let world = World::new();
    world.driver.push_script(FakeScript::new().on_user_message(vec![]).then_exit(1));
    let task = world.reconciliation.start(&project()).unwrap();
    let events = until_state(&task.events, ConversationState::Failed { reason: "the Agent stopped unexpectedly (exit code 1)".into() });
    assert!(!events.is_empty());
    assert_eq!(world.gate.status(&pid()), GateStatus::Held { task: task.id });
    assert!(world.uploads.lock().unwrap().is_empty());
}

#[test]
fn an_expired_task_keeps_the_upload_held() {
    let world = World::with(|c| {
        c.history_kept_for = Duration::ZERO;
        c.expiry_warning = Duration::ZERO;
    });
    world.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let task = world.reconciliation.start(&project()).unwrap();
    until_state(&task.events, ConversationState::WaitingForAnswers);
    world.agent.tick();
    until_state(&task.events, ConversationState::Expired);
    assert!(!world.gate.may_upload(&pid()));
}

#[test]
fn no_notice_is_sent_when_nothing_changed_during_the_wait() {
    let world = World::new();
    world.seed(vec![adr(Origin::Hub, "Ana_ADR_006", "Log in JSON", "src/log/")]);
    let (driver, store, journal) = (world.driver.clone(), world.store.clone(), world.journal.clone());
    world.driver.push_script(
        FakeScript::new()
            .on_user_message(fixture("task_deferred_question"))
            .with_action(move || call_tool(&driver, &store, &journal, "list_hub_adrs", json!({}))),
    );
    let handed_over = Arc::new(Mutex::new(vec![]));
    let (dir, out) = (world.answers.path().to_owned(), handed_over.clone());
    world.driver.push_script(
        FakeScript::new()
            .on_stdin_closed(fixture("task_resumed_with_answers"))
            .with_action(move || *out.lock().unwrap() = handoffs_in(&dir)),
    );
    let task = world.reconciliation.start(&project()).unwrap();
    let batch = match until_state(&task.events, ConversationState::WaitingForAnswers).into_iter().find_map(|e| match e {
        ConversationEvent::QuestionsAsked(b) => Some(b),
        _ => None,
    }) {
        Some(b) => b,
        None => panic!("no Questions"),
    };
    world.agent.answer(&task.id, &batch.questions[0].text, Answer::One("Postgres".into())).unwrap();
    until_state(&task.events, ConversationState::Done);
    let handed_over = handed_over.lock().unwrap();
    assert_eq!(handed_over.len(), 1);
    assert_eq!(handed_over[0].notice, None);
    assert!(handoffs_in(world.answers.path()).is_empty(), "removed once the Agent has the Answers");
}

/// The ticket's demo: one same-ID pair, one contradiction on different Affects, and one
/// pair that does not Conflict, settled by a scripted Agent through the real ADR tools.
#[test]
fn demo_reconciliation_settles_every_conflict_and_releases_the_upload() {
    let world = World::new();
    world.seed(vec![
        // Same ADR ID: must be settled.
        adr(Origin::Local, "Sam_ADR_001", "Use REST for the public API", "src/api/"),
        adr(Origin::Hub, "Sam_ADR_001", "Use GraphQL for the public API", "src/api/"),
        // Contradiction on different Affects.
        adr(Origin::Local, "Sam_ADR_002", "Store orders in Postgres", "src/db/"),
        adr(Origin::Hub, "Ana_ADR_005", "Store orders in MongoDB", "services/store/"),
        // No Conflict.
        adr(Origin::Local, "Sam_ADR_003", "Style the web app with Tailwind", "web/"),
        adr(Origin::Hub, "Ana_ADR_006", "Write logs as JSON", "src/log/"),
    ]);

    // First run: the Agent reads everything, settles the same-ID pair itself, and asks
    // which database wins.
    let (driver, store, journal) = (world.driver.clone(), world.store.clone(), world.journal.clone());
    world.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")).with_action(move || {
        let call = |tool: &str, args: Value| call_tool(&driver, &store, &journal, tool, args);
        call("list_local_adrs", json!({}));
        call("list_hub_adrs", json!({}));
        for (origin, id) in [("local", "Sam_ADR_001"), ("hub", "Sam_ADR_001"), ("local", "Sam_ADR_002"), ("hub", "Ana_ADR_005"), ("local", "Sam_ADR_003"), ("hub", "Ana_ADR_006")] {
            call("read_adr", json!({"origin": origin, "id": id}));
        }
        call("reject_local_adr", json!({"id": "Sam_ADR_001", "reason": "Same ADR ID as the hub's GraphQL decision, which the team already follows"}));
    }));
    // Second run, after the Answer: the local Postgres decision Supersedes the hub one.
    let (driver, store, journal) = (world.driver.clone(), world.store.clone(), world.journal.clone());
    let handed_over = Arc::new(Mutex::new(vec![]));
    let (dir, out) = (world.answers.path().to_owned(), handed_over.clone());
    world.driver.push_script(FakeScript::new().on_stdin_closed(fixture("task_resumed_with_answers")).with_action(move || {
        *out.lock().unwrap() = handoffs_in(&dir);
        call_tool(&driver, &store, &journal, "supersede_adrs", json!({
            "newer": {"origin": "local", "id": "Sam_ADR_002"},
            "replaced": [{"origin": "hub", "id": "Ana_ADR_005"}],
            "reason": "The User chose Postgres; the local decision replaces the hub's MongoDB one"
        }));
    }));

    let task = world.reconciliation.start(&project()).unwrap();
    assert!(opening_message(&world).contains("- Sam_ADR_001: local \"Use REST for the public API\""));
    let batch = until_state(&task.events, ConversationState::WaitingForAnswers)
        .into_iter()
        .find_map(|e| match e {
            ConversationEvent::QuestionsAsked(b) => Some(b),
            _ => None,
        })
        .expect("a Question");
    assert!(!world.gate.may_upload(&pid()), "held while waiting for Answers");

    // A teammate's Sync changes a hub ADR the Agent had read while the Task waits.
    let mut changed = world.stored(AdrRef::hub("Ana_ADR_006"));
    changed.body.push_str(" Include request ids.");
    world.store.put(changed).unwrap();

    world.agent.answer(&task.id, &batch.questions[0].text, Answer::One("Postgres".into())).unwrap();
    until_state(&task.events, ConversationState::Done);

    // The Agent was told which ADR changed, and only that one.
    let notice = handed_over.lock().unwrap()[0].notice.clone().expect("a notice");
    assert!(notice.contains("hub Ana_ADR_006"), "{notice}");
    assert!(!notice.contains("Sam_ADR_00"), "the Task's own changes are not news: {notice}");

    // Outcomes in the store.
    let rejected = world.stored(AdrRef::local("Sam_ADR_001"));
    assert_eq!(rejected.status, Status::Rejected);
    assert!(rejected.file.is_some(), "the Rejected ADR keeps its file");
    assert_eq!(world.stored(AdrRef::hub("Sam_ADR_001")).status, Status::Accepted);
    assert_eq!(world.stored(AdrRef::local("Sam_ADR_002")).supersedes, vec![AdrRef::hub("Ana_ADR_005")]);
    let replaced = world.stored(AdrRef::hub("Ana_ADR_005"));
    assert_eq!(replaced.status, Status::Superseded);
    assert_eq!(replaced.superseded_by, vec![AdrRef::local("Sam_ADR_002")]);
    assert_eq!(world.stored(AdrRef::local("Sam_ADR_003")).status, Status::Accepted, "both stand");
    assert_eq!(world.stored(AdrRef::hub("Ana_ADR_006")).status, Status::Accepted, "both stand");

    let upload: Vec<String> =
        upload_set(world.store.as_ref(), &pid()).unwrap().into_iter().map(|a| a.id.0).collect();
    assert_eq!(upload, ["Sam_ADR_002", "Sam_ADR_003"]);

    // The change log explains each change.
    let log = world.journal.changes(task.id.as_str()).unwrap();
    let explained: Vec<(String, String)> = log.iter().map(|c| (c.adr.to_string(), c.why.clone())).collect();
    assert_eq!(
        explained,
        [
            ("local Sam_ADR_001".into(), "Same ADR ID as the hub's GraphQL decision, which the team already follows".into()),
            ("local Sam_ADR_002".into(), "The User chose Postgres; the local decision replaces the hub's MongoDB one".into()),
            ("hub Ana_ADR_005".into(), "The User chose Postgres; the local decision replaces the hub's MongoDB one".into()),
        ]
    );

    // Done releases the gate and the Initial Upload runs.
    eventually("upload released", || world.gate.may_upload(&pid()));
    assert_eq!(*world.uploads.lock().unwrap(), [PROJECT]);
}

#[test]
fn a_reconciliation_resumed_after_a_restart_still_releases_the_upload() {
    let dir = tempfile::tempdir().unwrap();
    let records = Arc::new(adrhub_agent::records::InMemoryRecordStore::new());
    let gate_file = dir.path().join("gate.json");
    let config = |c: &mut AgentConfig| c.records = records.clone();

    let id = {
        let before = World::build(config, Some(gate_file.clone()));
        before.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
        let task = before.reconciliation.start(&project()).unwrap();
        until_state(&task.events, ConversationState::WaitingForAnswers);
        task.id
    };

    // The app quits and starts again.
    let after = World::build(config, Some(gate_file));
    assert_eq!(after.gate.status(&pid()), GateStatus::Held { task: id.clone() });
    after.reconciliation.reattach();
    after.driver.push_script(FakeScript::new().on_stdin_closed(fixture("task_resumed_with_answers")));
    let question = after.agent.conversation(&id).unwrap().pending.unwrap().questions[0].text.clone();
    after.agent.answer(&id, &question, Answer::One("Postgres".into())).unwrap();

    eventually("upload released after the restart", || after.gate.may_upload(&pid()));
    assert_eq!(*after.uploads.lock().unwrap(), [PROJECT]);
}
