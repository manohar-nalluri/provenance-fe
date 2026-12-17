//! The reconciliation Task end to end: the Agent crate with its fake driver, the repo's ADR
//! files, and the records already in ADR Hub. Most tests use a fake [`HubRecords`]; the demo
//! runs the real ADR Hub server against the local MongoDB, and the scripted Agent calls its
//! tools over HTTP the way Claude Code does.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use adrhub_agent::{
    fake::{lines, FakeDriver, FakeScript},
    hook::{self, Answer},
    records::InMemoryRecordStore,
    Agent, AgentConfig, ConversationEvent, ConversationState, Events, HookCommand, McpServer, Project, ProjectId,
};
use serde_json::{json, Value};

use super::*;

const IDENTIFIER: &str = "github.com/acme/shop";
const ORIGIN: &str = "git@github.com:acme/shop.git";

fn fixture(name: &str) -> Vec<String> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../adrhub-agent/tests/fixtures").join(format!("{name}.jsonl"));
    lines(&std::fs::read_to_string(path).unwrap())
}

fn pid() -> ProjectId {
    ProjectId(ORIGIN.into())
}

fn write(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    assert!(Command::new("git").args(args).current_dir(dir).status().unwrap().success());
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

#[derive(Default)]
struct FakeHub(Mutex<Vec<HubRecord>>);

impl HubRecords for FakeHub {
    fn records(&self, _: &Project) -> Result<Vec<HubRecord>, String> {
        Ok(self.0.lock().unwrap().clone())
    }
}

fn record(id: &str, title: &str, status: &str) -> HubRecord {
    HubRecord { adr_id: id.into(), status: status.into(), title: title.into(), superseded_by: None }
}

struct World {
    driver: Arc<FakeDriver>,
    repo: tempfile::TempDir,
    answers: tempfile::TempDir,
    waiting: tempfile::TempDir,
    uploads: Arc<Mutex<Vec<String>>>,
    gate: Arc<InitialUploadGate>,
    agent: Agent,
    reconciliation: Reconciliation,
}

struct Options {
    hub: Arc<dyn HubRecords>,
    mcp: McpServer,
    repo: Option<tempfile::TempDir>,
    records: Option<Arc<InMemoryRecordStore>>,
    gate_file: Option<PathBuf>,
    waiting: Option<tempfile::TempDir>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            hub: Arc::new(FakeHub::default()),
            mcp: McpServer {
                url: "http://127.0.0.1:7419/mcp".into(),
                task_header: adrhub_mcp::TASK_HEADER.into(),
                project_header: adrhub_mcp::PROJECT_HEADER.into(),
                permission_prompt_tool: adrhub_mcp::PERMISSION_PROMPT_TOOL.into(),
            },
            repo: None,
            records: None,
            gate_file: None,
            waiting: None,
        }
    }
}

impl World {
    fn new() -> Self {
        Self::build(Options::default(), |_| {})
    }

    fn build(options: Options, tweak: impl FnOnce(&mut AgentConfig)) -> Self {
        let driver = Arc::new(FakeDriver::new());
        let answers = tempfile::tempdir().unwrap();
        let waiting = options.waiting.unwrap_or_else(|| tempfile::tempdir().unwrap());
        let repo = options.repo.unwrap_or_else(|| tempfile::tempdir().unwrap());
        let mut config = AgentConfig::new(driver.clone(), options.mcp);
        config.program = "claude".into();
        config.hook = HookCommand { program: "/app/provenance".into(), args: vec!["agent-hook".into()] };
        config.answers_dir = answers.path().to_owned();
        config.resume_notice =
            Some(Arc::new(ChangedAdrsNotice { dir: waiting.path().to_owned(), hub: options.hub.clone() }));
        if let Some(records) = options.records {
            config.records = records;
        }
        tweak(&mut config);
        let agent = Agent::new(config).unwrap();
        let uploads = Arc::new(Mutex::new(vec![]));
        let gate = {
            let uploads = uploads.clone();
            let release = move |p: &ProjectId| uploads.lock().unwrap().push(p.0.clone());
            Arc::new(match options.gate_file {
                Some(file) => InitialUploadGate::with_file(file, release),
                None => InitialUploadGate::new(release),
            })
        };
        let reconciliation = Reconciliation::new(agent.clone(), options.hub, gate.clone());
        Self { driver, repo, answers, waiting, uploads, gate, agent, reconciliation }
    }

    fn project(&self) -> Project {
        Project { id: pid(), working_folder: self.repo.path().canonicalize().unwrap() }
    }

    fn opening_message(&self) -> String {
        let goal: Value = serde_json::from_str(&self.driver.written(0)[0]).unwrap();
        goal["message"]["content"].as_str().unwrap().to_owned()
    }
}

fn next(events: &Events) -> ConversationEvent {
    let deadline = Instant::now() + Duration::from_secs(10);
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

fn questions(events: &[ConversationEvent]) -> adrhub_agent::QuestionBatch {
    events
        .iter()
        .find_map(|e| match e {
            ConversationEvent::QuestionsAsked(b) => Some(b.clone()),
            _ => None,
        })
        .expect("Questions asked")
}

fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !check() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

// ---- files and goal ---------------------------------------------------------------------

#[test]
fn adr_files_are_read_from_the_repo_with_their_declared_ids() {
    let repo = tempfile::tempdir().unwrap();
    write(repo.path(), "docs/adr/0001-api.md", "Status: accepted\n\nid: Sam-ADR-001\n\ntitle: Use REST\n");
    write(repo.path(), "docs/adr/team/0002-db.md", "# Use Postgres\n\nWe use Postgres.\n");
    write(repo.path(), "docs/adr/notes.txt", "not an ADR");
    let files = adr_files(repo.path()).unwrap();
    let seen: Vec<(&str, &str, &str, Option<&str>)> =
        files.iter().map(|f| (f.path.as_str(), f.id.as_str(), f.title.as_str(), f.status.as_deref())).collect();
    assert_eq!(
        seen,
        [
            ("docs/adr/0001-api.md", "Sam-ADR-001", "Use REST", Some("accepted")),
            ("docs/adr/team/0002-db.md", "0002-db", "Use Postgres", None)
        ]
    );
    assert!(adr_files(tempfile::tempdir().unwrap().path()).unwrap().is_empty(), "no ADR folder, no files");
}

#[test]
fn nothing_starts_reconciling_without_the_user() {
    let world = World::new();
    assert!(world.driver.launches().is_empty());
    assert_eq!(world.gate.status(&pid()), GateStatus::NotStarted);
    assert!(!world.gate.may_upload(&pid()));
}

#[test]
fn the_goal_lists_the_files_and_the_same_id_conflicts() {
    let hub = Arc::new(FakeHub::default());
    *hub.0.lock().unwrap() =
        vec![record("cd25a617_ADR_1_use-graphql", "Use GraphQL", "accepted"), record("x_ADR_2_logs", "Log as JSON", "pending")];
    let world = World::build(Options { hub, ..Default::default() }, |_| {});
    write(world.repo.path(), "docs/adr/0001-api.md", "id: cd25a617_ADR_1_use-graphql\ntitle: Use REST\n");
    write(world.repo.path(), "docs/adr/0002-db.md", "Status: Accepted\nid: Sam-ADR-002\ntitle: Use Postgres\n");
    world.reconciliation.start(&world.project()).unwrap();

    let goal = world.opening_message();
    let repo = world.project().working_folder.display().to_string();
    assert!(goal.starts_with("Reconcile this Project's ADR files with the records already in ADR Hub"), "{goal}");
    assert!(goal.contains(&format!("Pass repo_path \"{repo}\" to every ADR Hub tool")), "{goal}");
    assert!(goal.contains("- docs/adr/0002-db.md (ADR ID Sam-ADR-002, accepted): \"Use Postgres\""), "{goal}");
    assert!(goal.contains("- docs/adr/0001-api.md (ADR ID cd25a617_ADR_1_use-graphql, no status given)"), "{goal}");
    assert!(goal.contains("ADR Hub already holds 2 records"), "{goal}");
    assert!(
        goal.contains("- docs/adr/0001-api.md and record cd25a617_ADR_1_use-graphql (\"Use GraphQL\", accepted)"),
        "{goal}"
    );
    for tool in ["import_adr_file", "skip_adr_file", "list_adrs", "superseded_by", "pass the status the file records"] {
        assert!(goal.contains(tool), "{tool} missing: {goal}");
    }
}

#[test]
fn the_goal_says_so_when_no_ids_are_shared() {
    let goal = reconciliation_goal(Path::new("/r"), &[], &[record("a_ADR_1_x", "X", "pending")]);
    assert!(goal.contains("No ADR file shares an ADR ID with a record in ADR Hub."), "{goal}");
}

// ---- the Initial Upload gate ------------------------------------------------------------

#[test]
fn the_gate_is_held_until_done_and_then_the_upload_runs() {
    let world = World::new();
    let all = fixture("chat_permission_allowed");
    let i = all.iter().position(|l| l.contains("\"result\"")).unwrap();
    world.driver.push_script(FakeScript::new().on_user_message(all[..i].to_vec()).on_stdin_closed(all[i..].to_vec()));
    let task = world.reconciliation.start(&world.project()).unwrap();
    assert_eq!(world.gate.status(&pid()), GateStatus::Held { task: task.id.clone() });

    std::thread::sleep(Duration::from_millis(20));
    assert!(!world.gate.may_upload(&pid()), "still Running");
    world.agent.cancel(&task.id).unwrap();
    until_state(&task.events, ConversationState::Cancelled);
    assert!(!world.gate.may_upload(&pid()), "Cancelled keeps the upload held");

    world.driver.push_script(FakeScript::new().on_user_message(fixture("chat_permission_allowed")));
    let second = world.reconciliation.start(&world.project()).unwrap();
    until_state(&second.events, ConversationState::Done);
    eventually("upload released", || world.gate.may_upload(&pid()));
    assert_eq!(*world.uploads.lock().unwrap(), [ORIGIN]);
}

#[test]
fn a_failed_task_keeps_the_upload_held() {
    let world = World::new();
    world.driver.push_script(FakeScript::new().on_user_message(vec![]).then_exit(1));
    let task = world.reconciliation.start(&world.project()).unwrap();
    until_state(&task.events, ConversationState::Failed { reason: "the Agent stopped unexpectedly (exit code 1)".into() });
    assert_eq!(world.gate.status(&pid()), GateStatus::Held { task: task.id });
    assert!(world.uploads.lock().unwrap().is_empty());
}

#[test]
fn an_expired_task_keeps_the_upload_held() {
    let world = World::build(Options::default(), |c| {
        c.history_kept_for = Duration::ZERO;
        c.expiry_warning = Duration::ZERO;
    });
    world.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let task = world.reconciliation.start(&world.project()).unwrap();
    until_state(&task.events, ConversationState::WaitingForAnswers);
    world.agent.tick();
    until_state(&task.events, ConversationState::Expired);
    assert!(!world.gate.may_upload(&pid()));
}

#[test]
fn a_reconciliation_resumed_after_a_restart_still_releases_the_upload() {
    let dir = tempfile::tempdir().unwrap();
    let records = Arc::new(InMemoryRecordStore::new());
    let options = |repo, waiting| Options {
        records: Some(records.clone()),
        gate_file: Some(dir.path().join("gate.json")),
        repo: Some(repo),
        waiting: Some(waiting),
        ..Default::default()
    };

    let (id, repo, waiting) = {
        let before = World::build(options(tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()), |_| {});
        before.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
        let task = before.reconciliation.start(&before.project()).unwrap();
        until_state(&task.events, ConversationState::WaitingForAnswers);
        (task.id, before.repo, before.waiting)
    };

    // The app quits and starts again.
    let after = World::build(options(repo, waiting), |_| {});
    assert_eq!(after.gate.status(&pid()), GateStatus::Held { task: id.clone() });
    after.reconciliation.reattach();
    after.driver.push_script(FakeScript::new().on_stdin_closed(fixture("task_resumed_with_answers")));
    let question = after.agent.conversation(&id).unwrap().pending.unwrap().questions[0].text.clone();
    after.agent.answer(&id, &question, Answer::One("Postgres".into())).unwrap();

    eventually("upload released after the restart", || after.gate.may_upload(&pid()));
    assert_eq!(*after.uploads.lock().unwrap(), [ORIGIN]);
}

// ---- the changed-files notice -----------------------------------------------------------

/// Runs a Task that waits once; `during_wait` runs while it waits. Returns what was handed
/// to the Agent with the Answers.
fn wait_once(world: &World, during_wait: impl FnOnce()) -> hook::Handoff {
    world.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let handed = Arc::new(Mutex::new(vec![]));
    let (dir, out) = (world.answers.path().to_owned(), handed.clone());
    world.driver.push_script(
        FakeScript::new()
            .on_stdin_closed(fixture("task_resumed_with_answers"))
            .with_action(move || *out.lock().unwrap() = handoffs_in(&dir)),
    );
    let task = world.reconciliation.start(&world.project()).unwrap();
    let batch = questions(&until_state(&task.events, ConversationState::WaitingForAnswers));
    during_wait();
    world.agent.answer(&task.id, &batch.questions[0].text, Answer::One("Postgres".into())).unwrap();
    until_state(&task.events, ConversationState::Done);
    assert!(handoffs_in(world.answers.path()).is_empty(), "removed once the Agent has the Answers");
    let handed = handed.lock().unwrap();
    assert_eq!(handed.len(), 1);
    handed[0].clone()
}

#[test]
fn no_notice_is_sent_when_nothing_changed_during_the_wait() {
    let world = World::new();
    write(world.repo.path(), "docs/adr/0001-api.md", "id: A\ntitle: Use REST\n");
    assert_eq!(wait_once(&world, || {}).notice, None);
}

#[test]
fn the_notice_names_files_and_records_that_changed_during_the_wait() {
    let hub = Arc::new(FakeHub::default());
    *hub.0.lock().unwrap() = vec![record("x_ADR_1_mongo", "Use MongoDB", "pending"), record("x_ADR_2_logs", "Logs", "pending")];
    let world = World::build(Options { hub: hub.clone(), ..Default::default() }, |_| {});
    write(world.repo.path(), "docs/adr/0001-api.md", "id: A\ntitle: Use REST\n");
    write(world.repo.path(), "docs/adr/0002-db.md", "id: B\ntitle: Use Postgres\n");

    let handed = wait_once(&world, || {
        write(world.repo.path(), "docs/adr/0002-db.md", "id: B\ntitle: Use Postgres\nUpdated.\n");
        hub.0.lock().unwrap()[0].status = "accepted".into();
    });
    let notice = handed.notice.expect("a notice");
    assert!(notice.contains("the file docs/adr/0002-db.md was edited"), "{notice}");
    assert!(notice.contains("record x_ADR_1_mongo is now accepted"), "{notice}");
    assert!(!notice.contains("0001-api") && !notice.contains("x_ADR_2_logs"), "only what changed: {notice}");
}

// ---- demo against the real ADR Hub server --------------------------------------------------

fn mongo_uri() -> String {
    std::env::var("TEST_MONGO_URI").unwrap_or_else(|_| adrhub_mcp::DEFAULT_MONGO_URI.to_owned())
}

/// The real ADR Hub server in-process against the local MongoDB, in a database of its own.
struct RealHub {
    runtime: tokio::runtime::Runtime,
    url: String,
    db: mongodb::Database,
    _server: adrhub_mcp::RunningServer,
}

impl RealHub {
    fn start() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let name = format!("adrhub_app_reconcile_{}", std::process::id());
        let (server, db) = runtime.block_on(async {
            let db = mongodb::Client::with_uri_str(mongo_uri()).await.unwrap().database(&name);
            db.drop().await.unwrap();
            db.collection::<mongodb::bson::Document>("projects")
                .insert_one(mongodb::bson::doc! { "identifier": IDENTIFIER, "created_at": mongodb::bson::DateTime::now() })
                .await
                .unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let config = adrhub_mcp::Config {
                mongo_uri: mongo_uri(),
                mongo_db: name.clone(),
                port: 0,
                git_global_config: Some("/dev/null".into()),
            };
            (adrhub_mcp::start(config, listener).await.unwrap(), db)
        });
        let url = format!("http://{}/mcp", server.addr());
        Self { runtime, url, db, _server: server }
    }

    fn local_db(&self) -> adrhub_mcp::LocalDb {
        self.runtime.block_on(adrhub_mcp::LocalDb::connect(&mongo_uri(), self.db.name())).unwrap()
    }
}

impl Drop for RealHub {
    fn drop(&mut self) {
        let db = self.db.clone();
        let _ = self.runtime.block_on(async move { db.drop().await });
    }
}

/// A minimal MCP client over Streamable HTTP, connecting the way Claude Code does with the
/// `--mcp-config` it was launched with (URL and headers).
struct McpClient {
    url: String,
    headers: Vec<(String, String)>,
    session: Option<String>,
}

impl McpClient {
    fn connect(url: &str, headers: Vec<(String, String)>) -> Self {
        let mut client = Self { url: url.into(), headers, session: None };
        let (session, _) = client.post(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "fake-agent", "version": "0"}}}));
        client.session = session;
        client.post(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client
    }

    /// The Agent's MCP connection for the most recent launch.
    fn for_launch(driver: &FakeDriver) -> Self {
        let launch = driver.launches().pop().unwrap();
        let config: Value = serde_json::from_str(launch.flag_value("--mcp-config").unwrap()).unwrap();
        let server = &config["mcpServers"]["adrhub"];
        let headers = server["headers"]
            .as_object()
            .map(|h| h.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned())).collect())
            .unwrap_or_default();
        Self::connect(server["url"].as_str().unwrap(), headers)
    }

    fn post(&self, body: Value) -> (Option<String>, String) {
        let mut request = ureq::post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if let Some(s) = &self.session {
            request = request.header("mcp-session-id", s);
        }
        for (k, v) in &self.headers {
            request = request.header(k, v);
        }
        let mut response = request.send(body.to_string()).unwrap();
        let session = response.headers().get("mcp-session-id").map(|v| v.to_str().unwrap().to_owned());
        (session, response.body_mut().read_to_string().unwrap())
    }

    /// Call a tool; panics on a tool error. Returns its text.
    fn call(&self, tool: &str, args: Value) -> String {
        let (_, body) =
            self.post(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}}));
        let reply: Value = body
            .lines()
            .filter_map(|l| l.strip_prefix("data: "))
            .filter_map(|d| serde_json::from_str::<Value>(d).ok())
            .find(|v| v["id"] == 1)
            .unwrap_or_else(|| panic!("no reply to {tool}: {body}"));
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str().unwrap_or_default().to_owned();
        assert_ne!(result["isError"], true, "{tool} failed: {text}");
        text
    }
}

/// The ADR ID in a rendered record (`**ID:** …`).
fn id_in(markdown: &str) -> String {
    markdown
        .lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .unwrap_or_else(|| panic!("no ID in {markdown}"))
        .trim()
        .into()
}

fn adr_args(repo: &Path, name: &str, title: &str, extra: Value) -> Value {
    let mut args = json!({
        "repo_path": repo, "functional_name": name, "title": title,
        "problem_statement": format!("Why: {title}."), "decisions_taken": title,
        "affects": ["src"], "concepts": ["Architecture"],
    });
    if let (Value::Object(base), Value::Object(extra)) = (&mut args, extra) {
        base.extend(extra);
    }
    args
}

/// The ticket's demo, with every outcome: a file the hub's record replaces (same ADR ID), a
/// file that replaces a record (a contradiction on different Affects, settled by a Question),
/// a file with no Conflict, and a duplicate left out, decided by a scripted Agent through the
/// real ADR Hub tools.
#[test]
fn demo_reconciliation_imports_the_files_and_releases_the_upload() {
    let real = RealHub::start();
    let repo_dir = tempfile::tempdir().unwrap();
    let repo = repo_dir.path().canonicalize().unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["remote", "add", "origin", ORIGIN]);
    git(&repo, &["config", "user.email", "sam@example.com"]);

    // Records already in ADR Hub, created as a teammate's Agent would.
    let teammate = McpClient::connect(&real.url, vec![]);
    teammate.call("create_concept", json!({"repo_path": repo, "concept": "Architecture"}));
    let graphql = id_in(&teammate.call(
        "create_adr",
        adr_args(&repo, "public-api-graphql", "Use GraphQL for the public API", json!({"affects": ["src/api"]})),
    ));
    let mongo = id_in(&teammate.call(
        "create_adr",
        adr_args(&repo, "orders-in-mongo", "Store orders in MongoDB", json!({"affects": ["services/store"]})),
    ));

    // The repo's ADR files, from before ADR Hub: already accepted.
    write(&repo, "docs/adr/0001-public-api.md", &format!("Status: accepted\nid: {graphql}\ntitle: Use REST for the public API\n"));
    write(&repo, "docs/adr/0002-orders-db.md", "Status: accepted\nid: Sam-ADR-002\ntitle: Store orders in Postgres\n");
    write(&repo, "docs/adr/0003-styling.md", "Status: accepted\nid: Sam-ADR-003\ntitle: Style the web app with Tailwind\n");
    write(&repo, "docs/adr/0004-public-api-copy.md", "Status: accepted\nid: Sam-ADR-004\ntitle: Use GraphQL (copy)\n");

    let hub: Arc<dyn HubRecords> = Arc::new(LocalDbRecords::connect(&mongo_uri(), real.db.name()).unwrap());
    let options = Options {
        hub,
        mcp: McpServer {
            url: real.url.clone(),
            task_header: adrhub_mcp::TASK_HEADER.into(),
            project_header: adrhub_mcp::PROJECT_HEADER.into(),
            permission_prompt_tool: adrhub_mcp::PERMISSION_PROMPT_TOOL.into(),
        },
        repo: Some(repo_dir),
        ..Default::default()
    };
    let world = World::build(options, |_| {});

    // First run: the hub's GraphQL record replaces our REST file, the copy is left out, the
    // styling file goes in as it is, and the Agent asks which database wins.
    let (driver, r, g) = (world.driver.clone(), repo.clone(), graphql.clone());
    world.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")).with_action(move || {
        let agent = McpClient::for_launch(&driver);
        agent.call("list_adrs", json!({"repo_path": r, "include_rejected": true, "include_superseded": true}));
        agent.call(
            "import_adr_file",
            adr_args(&r, "public-api-rest", "Use REST for the public API", json!({
                "file": "docs/adr/0001-public-api.md", "status": "accepted", "superseded_by": g,
                "reason": "Same ADR ID as the hub's GraphQL decision, which replaced it", "affects": ["src/api"]})),
        );
        agent.call(
            "skip_adr_file",
            json!({"repo_path": r, "file": "docs/adr/0004-public-api-copy.md", "reason": "A copy of the hub's GraphQL record"}),
        );
        agent.call(
            "import_adr_file",
            adr_args(&r, "style-with-tailwind", "Style the web app with Tailwind", json!({
                "file": "docs/adr/0003-styling.md", "status": "accepted", "reason": "No record covers styling", "affects": ["web"]})),
        );
    }));
    // Second run, after the Answer: the Postgres file is imported and Supersedes the MongoDB record.
    let (driver, r, m) = (world.driver.clone(), repo.clone(), mongo.clone());
    let handed = Arc::new(Mutex::new(vec![]));
    let (answers, out) = (world.answers.path().to_owned(), handed.clone());
    world.driver.push_script(FakeScript::new().on_stdin_closed(fixture("task_resumed_with_answers")).with_action(move || {
        *out.lock().unwrap() = handoffs_in(&answers);
        McpClient::for_launch(&driver).call(
            "import_adr_file",
            adr_args(&r, "orders-in-postgres", "Store orders in Postgres", json!({
                "file": "docs/adr/0002-orders-db.md", "status": "accepted", "supersedes": [m],
                "reason": "The User chose Postgres; it replaces the MongoDB record", "affects": ["src/db"]})),
        );
    }));

    let task = world.reconciliation.start(&world.project()).unwrap();
    let goal = world.opening_message();
    assert!(goal.contains(&format!("- docs/adr/0001-public-api.md and record {graphql}")), "{goal}");
    let batch = questions(&until_state(&task.events, ConversationState::WaitingForAnswers));
    assert!(!world.gate.may_upload(&pid()), "held while waiting for Answers");

    // A teammate edits the undecided file while the Task waits.
    write(&repo, "docs/adr/0002-orders-db.md", "Status: accepted\nid: Sam-ADR-002\ntitle: Store orders in Postgres\nWith read replicas.\n");

    world.agent.answer(&task.id, &batch.questions[0].text, Answer::One("Postgres".into())).unwrap();
    until_state(&task.events, ConversationState::Done);

    let notice = handed.lock().unwrap()[0].notice.clone().expect("a notice");
    assert!(notice.contains("the file docs/adr/0002-orders-db.md was edited"), "{notice}");
    assert!(!notice.contains("0001") && !notice.contains("0003"), "only what changed: {notice}");

    // Outcomes in ADR Hub: imported records keep their status, and both chains link both ways.
    let local_db = real.local_db();
    let records = real.runtime.block_on(local_db.records(&repo)).unwrap();
    let by_title = |t: &str| records.iter().find(|r| r.title == t).unwrap_or_else(|| panic!("no record {t}")).clone();
    let rest = by_title("Use REST for the public API");
    let postgres = by_title("Store orders in Postgres");
    assert_eq!(records.len(), 5, "two records plus three imports: {records:?}");
    assert_eq!((rest.status.as_str(), rest.superseded_by.as_deref()), ("superseded", Some(graphql.as_str())));
    assert_eq!(by_title("Use GraphQL for the public API").status, "pending", "the hub's record stays current");
    let history = teammate.call("get_adr_history", json!({"repo_path": repo, "id": graphql}));
    assert!(history.contains(&rest.adr_id), "our REST record is in the GraphQL chain: {history}");
    assert_eq!(postgres.status, "accepted", "imported in its recorded status");
    assert_eq!(by_title("Store orders in MongoDB").status, "superseded");
    assert_eq!(by_title("Store orders in MongoDB").superseded_by, Some(postgres.adr_id.clone()));
    assert_eq!(by_title("Style the web app with Tailwind").status, "accepted");
    assert!(records.iter().all(|r| r.title != "Use GraphQL (copy)"), "the copy was left out");
    for file in ["0001-public-api.md", "0002-orders-db.md", "0003-styling.md", "0004-public-api-copy.md"] {
        assert!(repo.join("docs/adr").join(file).exists(), "{file} is never touched");
    }

    // The change log explains each decision.
    let log = real.runtime.block_on(local_db.change_log(task.id.as_str())).unwrap();
    let explained: Vec<(&str, &str)> = log.iter().map(|e| (e.file.as_str(), e.reason.as_str())).collect();
    assert_eq!(
        explained,
        [
            ("docs/adr/0001-public-api.md", "Same ADR ID as the hub's GraphQL decision, which replaced it"),
            ("docs/adr/0004-public-api-copy.md", "A copy of the hub's GraphQL record"),
            ("docs/adr/0003-styling.md", "No record covers styling"),
            ("docs/adr/0002-orders-db.md", "The User chose Postgres; it replaces the MongoDB record"),
        ]
    );
    use adrhub_mcp::reconciliation::Outcome;
    assert_eq!(
        log[0].outcome,
        Outcome::Imported { adr_id: rest.adr_id, status: "superseded".into(), supersedes: vec![], superseded_by: Some(graphql) }
    );
    assert_eq!(log[1].outcome, Outcome::NotImported);
    assert_eq!(
        log[3].outcome,
        Outcome::Imported { adr_id: postgres.adr_id, status: "accepted".into(), supersedes: vec![mongo], superseded_by: None }
    );

    eventually("upload released", || world.gate.may_upload(&pid()));
    assert_eq!(*world.uploads.lock().unwrap(), [ORIGIN]);
}
