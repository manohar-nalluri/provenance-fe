//! Seam 3: opt-in contract test against the User's real `claude`.
//!
//! Skipped by default: it spends real Claude usage. Run it by hand before building on
//! the flows below and after every Claude Code upgrade:
//!
//! ```sh
//! PROVENANCE_CONTRACT_TEST=1 cargo test -p adrhub-agent --test contract -- --ignored --test-threads=1
//! ```
//!
//! Add `PROVENANCE_RECORD_FIXTURES=1` to rewrite `tests/fixtures/` (sanitised: paths,
//! session ids and signatures replaced, the init line trimmed) for the fake driver.
//! `PROVENANCE_CLAUDE` overrides the binary, `PROVENANCE_CONTRACT_MODEL` the model
//! (default `haiku`, the cheapest).
//!
//! Last run: 2026-12-17 against Claude Code 2.1.351 (all passed).
//! Findings: `docs/research/claude-agent-contract-findings.md`.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use adrhub_agent::{
    driver::{LaunchSpec, LineReader, LineWriter, ProcessControl, ProcessDriver, SystemDriver},
    hook::{self, Answer, Handoff},
    launch::{self, Launch, PermissionPrompt, PermissionSetup},
};
use serde_json::{json, Value};

const FIXTURE_SESSION_ID: &str = "00000000-0000-4000-8000-000000000001";

fn enabled() -> bool {
    let on = std::env::var("PROVENANCE_CONTRACT_TEST").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set PROVENANCE_CONTRACT_TEST=1 to run against the real claude");
    }
    on
}

fn recording() -> bool {
    std::env::var("PROVENANCE_RECORD_FIXTURES").is_ok_and(|v| v == "1")
}

fn program() -> PathBuf {
    std::env::var("PROVENANCE_CLAUDE").unwrap_or_else(|_| "claude".into()).into()
}

fn extra_args() -> Vec<String> {
    vec!["--model".into(), std::env::var("PROVENANCE_CONTRACT_MODEL").unwrap_or_else(|_| "haiku".into())]
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The ADR Hub MCP server for contract runs: the real server in-process on an ephemeral
/// localhost port, against the local MongoDB replica set (`TEST_MONGO_URI` overrides), in a
/// database reset at the start of each run, with the contract Project linked.
struct Hub {
    url: String,
}

const CONTRACT_PROJECT: &str = "github.com/acme/contract-test";
const CONTRACT_DB: &str = "adrhub_contract_test";

fn hub() -> &'static Hub {
    static HUB: std::sync::OnceLock<Hub> = std::sync::OnceLock::new();
    HUB.get_or_init(|| {
        let runtime: &'static tokio::runtime::Runtime =
            Box::leak(Box::new(tokio::runtime::Runtime::new().expect("tokio runtime")));
        let uri = std::env::var("TEST_MONGO_URI").unwrap_or_else(|_| adrhub_mcp::DEFAULT_MONGO_URI.to_owned());
        runtime.block_on(async {
            let db = mongodb::Client::with_uri_str(&uri).await.expect("MongoDB").database(CONTRACT_DB);
            db.drop().await.expect("reset contract database");
            db.collection::<mongodb::bson::Document>("projects")
                .insert_one(mongodb::bson::doc! { "identifier": CONTRACT_PROJECT, "created_at": mongodb::bson::DateTime::now() })
                .await
                .expect("link the contract Project");
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let config = adrhub_mcp::Config {
                mongo_uri: uri.clone(),
                mongo_db: CONTRACT_DB.into(),
                port: 0,
                git_global_config: Some(PathBuf::from("/dev/null")),
            };
            let server = adrhub_mcp::start(config, listener).await.expect("ADR Hub server starts");
            let url = format!("http://{}/mcp", server.addr());
            std::mem::forget(server);
            Hub { url }
        })
    })
}

fn quote(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', r"'\''"))
}

fn mcp_config(task: Option<&str>) -> String {
    let mut entry = json!({"type": "http", "url": hub().url});
    if let Some(task) = task {
        entry["headers"] = json!({ adrhub_mcp::TASK_HEADER: task });
    }
    json!({"mcpServers": {"adrhub": entry}}).to_string()
}

fn chat_setup() -> PermissionSetup {
    PermissionSetup {
        tools: None,
        allowed_tools: ["Read", "Grep", "Glob", "mcp__adrhub"].map(String::from).to_vec(),
        permission_mode: "default".into(),
        settings: "{}".into(),
        mcp_config: mcp_config(None),
        permission_prompt: PermissionPrompt::Live,
        system_prompt: None,
    }
}

fn task_setup(id: &str, answers_dir: &Path) -> PermissionSetup {
    let hook_command = format!("{} --answers-dir {}", quote(Path::new(env!("CARGO_BIN_EXE_adrhub-agent-hook"))), quote(answers_dir));
    PermissionSetup {
        tools: Some(["Read", "Grep", "Glob", "AskUserQuestion"].map(String::from).to_vec()),
        allowed_tools: ["Read", "Grep", "Glob", "mcp__adrhub"].map(String::from).to_vec(),
        permission_mode: "default".into(),
        settings: json!({"hooks": {"PreToolUse": [{"matcher": hook::QUESTION_TOOL, "hooks": [{"type": "command", "command": hook_command}]}]}})
            .to_string(),
        mcp_config: mcp_config(Some(id)),
        permission_prompt: PermissionPrompt::McpTool(format!("mcp__adrhub__{}", adrhub_mcp::PERMISSION_PROMPT_TOOL)),
        system_prompt: None,
    }
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git").args(args).current_dir(dir).status().expect("git").success();
    assert!(ok, "git {args:?} failed");
}

struct Workspace {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let project = root.join("project");
        std::fs::create_dir(&project).unwrap();
        std::fs::write(project.join("notes.txt"), "hello world\n").unwrap();
        // A clone of the contract Project, so the ADR Hub server can tell which Project it is.
        git(&project, &["init", "-q"]);
        git(&project, &["remote", "add", "origin", "git@github.com:acme/contract-test.git"]);
        git(&project, &["config", "user.email", "contract@example.com"]);
        Self { _dir: dir, root }
    }
    fn project(&self) -> PathBuf {
        self.root.join("project")
    }
    fn answers(&self) -> PathBuf {
        self.root.join("answers")
    }
}

/// One real Agent process.
struct Run {
    stdin: Box<dyn LineWriter>,
    stdout: Box<dyn LineReader>,
    control: Box<dyn ProcessControl>,
    lines: Vec<String>,
}

impl Run {
    fn launch(ws: &Workspace, id: &str, how: Launch, setup: &PermissionSetup) -> Self {
        let spec = LaunchSpec {
            program: program(),
            args: launch::arguments(id, how, setup, &extra_args()),
            working_folder: ws.project(),
        };
        let spawned = SystemDriver.spawn(&spec).expect("claude starts");
        Self { stdin: spawned.stdin, stdout: spawned.stdout, control: spawned.control, lines: vec![] }
    }

    fn say(&mut self, text: &str) {
        self.send(json!({"type": "user", "message": {"role": "user", "content": text}, "parent_tool_use_id": null}));
    }

    fn send(&mut self, v: Value) {
        self.stdin.write_line(&v.to_string()).unwrap();
    }

    /// Read lines until `stop` matches one; returns everything read in this call.
    fn read_until(&mut self, mut stop: impl FnMut(&Value) -> bool) -> Vec<String> {
        let mut got = vec![];
        while let Some(line) = self.stdout.read_line().unwrap() {
            self.lines.push(line.clone());
            got.push(line.clone());
            if serde_json::from_str::<Value>(&line).is_ok_and(|v| stop(&v)) {
                return got;
            }
        }
        panic!("output ended early; last lines: {:#?}", &got[got.len().saturating_sub(5)..]);
    }

    fn read_turn(&mut self) -> Vec<String> {
        self.read_until(|v| v["type"] == "result")
    }

    fn finish(mut self) -> Vec<String> {
        self.stdin.close();
        let mut rest = vec![];
        while let Some(line) = self.stdout.read_line().unwrap() {
            rest.push(line);
        }
        let status = self.control.wait().unwrap();
        assert!(status.success(), "claude exited with {status:?}");
        rest
    }
}

fn parsed(lines: &[String]) -> Vec<Value> {
    lines.iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn result_of(lines: &[String]) -> Value {
    parsed(lines).into_iter().rev().find(|v| v["type"] == "result").expect("a result")
}

fn init_of(lines: &[String]) -> Value {
    parsed(lines).into_iter().find(|v| v["type"] == "system" && v["subtype"] == "init").expect("an init")
}

fn text_deltas(lines: &[String]) -> String {
    parsed(lines)
        .iter()
        .filter(|v| v["type"] == "stream_event" && v["event"]["delta"]["type"] == "text_delta")
        .map(|v| v["event"]["delta"]["text"].as_str().unwrap().to_owned())
        .collect()
}

fn tool_uses(lines: &[String]) -> Vec<String> {
    parsed(lines)
        .iter()
        .filter(|v| v["type"] == "assistant")
        .flat_map(|v| v["message"]["content"].as_array().cloned().unwrap_or_default())
        .filter(|b| b["type"] == "tool_use")
        .map(|b| b["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Built-in tools from an init line, without MCP tools.
fn builtin_tools(init: &Value) -> Vec<String> {
    init["tools"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|t| !t.starts_with("mcp__")).map(String::from).collect()
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

// ---- fixtures ----------------------------------------------------------------------

fn record(name: &str, lines: &[String], ws: &Workspace, id: &str) {
    if !recording() {
        return;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let mut out = String::new();
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["type"] == "rate_limit_event" {
            continue;
        }
        let v = sanitize(v, &[(ws.project().display().to_string(), "/project".into()), (ws.root.display().to_string(), "/tmp".into()), (id.to_owned(), FIXTURE_SESSION_ID.into()), (home.clone(), "/Users/user".into())]);
        out.push_str(&v.to_string());
        out.push('\n');
    }
    let path = manifest_dir().join("tests/fixtures").join(format!("{name}.jsonl"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, out).unwrap();
}

const INIT_KEYS: &[&str] = &["type", "subtype", "session_id", "cwd", "tools", "mcp_servers", "model", "permissionMode", "claude_code_version", "capabilities", "uuid"];
const DROP_KEYS: &[&str] = &["email", "orgId", "orgName", "organization", "account", "messaging_socket_path", "memory_paths"];

fn sanitize(v: Value, replacements: &[(String, String)]) -> Value {
    match v {
        Value::String(s) => {
            let mut s = s;
            for (from, to) in replacements {
                if !from.is_empty() {
                    s = s.replace(from.as_str(), to);
                }
            }
            Value::String(s)
        }
        Value::Array(a) => Value::Array(a.into_iter().map(|x| sanitize(x, replacements)).collect()),
        Value::Object(o) => {
            let is_init = o.get("type") == Some(&json!("system")) && o.get("subtype") == Some(&json!("init"));
            let mut out = serde_json::Map::new();
            for (k, x) in o {
                if DROP_KEYS.contains(&k.as_str()) || (is_init && !INIT_KEYS.contains(&k.as_str())) {
                    continue;
                }
                let x = if k == "signature" { json!("") } else { sanitize(x, replacements) };
                out.insert(k, x);
            }
            Value::Object(out)
        }
        other => other,
    }
}

// ---- contract ----------------------------------------------------------------------

#[test]
#[ignore = "runs the real claude; see the module docs"]
fn chat_streams_several_turns_and_resumes_by_the_app_chosen_id() {
    if !enabled() {
        return;
    }
    let ws = Workspace::new();
    let id = new_id();
    let mut run = Run::launch(&ws, &id, Launch::Start, &chat_setup());

    run.say("Read notes.txt with the Read tool and tell me its contents in one short sentence.");
    let turn = run.read_turn();
    assert_eq!(init_of(&turn)["session_id"], id.as_str(), "the app-chosen id is the session id");
    assert!(!text_deltas(&turn).is_empty(), "text arrives as partial deltas");
    assert_eq!(tool_uses(&turn), ["Read"], "tool use is visible");
    assert_eq!(result_of(&turn)["subtype"], "success");
    record("chat_turn", &turn, &ws, &id);

    run.say("Now reply with just the word OK.");
    let second = run.read_turn();
    assert_eq!(result_of(&second)["subtype"], "success", "one process takes several turns");
    run.finish();

    let mut resumed = Run::launch(&ws, &id, Launch::Resume, &chat_setup());
    resumed.say("Which file did you read earlier? Answer with the file name only.");
    let turn = resumed.read_turn();
    assert_eq!(init_of(&turn)["session_id"], id.as_str());
    assert!(result_of(&turn)["result"].as_str().unwrap().contains("notes"), "history survived the exit");
    resumed.finish();
}

#[test]
#[ignore = "runs the real claude; see the module docs"]
fn an_interrupt_ends_the_turn_and_the_process_takes_the_next_one() {
    if !enabled() {
        return;
    }
    let ws = Workspace::new();
    let id = new_id();
    let mut run = Run::launch(&ws, &id, Launch::Start, &chat_setup());
    run.say("Write a 600 word essay about rivers.");
    let mut lines = run.read_until(|v| v["type"] == "stream_event" && v["event"]["delta"]["type"] == "text_delta");
    run.send(json!({"type": "control_request", "request_id": "interrupt-1", "request": {"subtype": "interrupt"}}));
    lines.extend(run.read_turn());
    let result = result_of(&lines);
    assert_eq!(result["subtype"], "error_during_execution");
    assert_eq!(result["terminal_reason"], "aborted_streaming");
    record("chat_interrupted_turn", &lines, &ws, &id);

    run.say("Reply with just OK.");
    assert_eq!(result_of(&run.read_turn())["subtype"], "success");
    run.finish();
}

#[test]
#[ignore = "runs the real claude; see the module docs"]
fn a_chat_permission_request_is_answered_live() {
    if !enabled() {
        return;
    }
    let ws = Workspace::new();
    let id = new_id();
    let mut run = Run::launch(&ws, &id, Launch::Start, &chat_setup());

    let answer = |run: &mut Run, prompt: &str, allow: bool, names: (&str, &str)| {
        run.say(prompt);
        let request_lines = run.read_until(|v| v["type"] == "control_request");
        let request = parsed(&request_lines).pop().unwrap();
        assert_eq!(request["request"]["subtype"], "can_use_tool");
        assert_eq!(request["request"]["tool_name"], "Write");
        let decision = if allow {
            json!({"behavior": "allow", "updatedInput": request["request"]["input"]})
        } else {
            json!({"behavior": "deny", "message": "The User denied this action."})
        };
        run.send(json!({"type": "control_response", "response": {"subtype": "success", "request_id": request["request_id"], "response": decision}}));
        let rest = run.read_turn();
        record(names.0, &request_lines, &ws, &id);
        record(names.1, &rest, &ws, &id);
        rest
    };

    answer(&mut run, "Use the Write tool to create a.txt containing alpha. Then say done.", true, ("chat_permission_request", "chat_permission_allowed"));
    assert_eq!(std::fs::read_to_string(ws.project().join("a.txt")).unwrap().trim(), "alpha");

    let denied = answer(&mut run, "Use the Write tool to create b.txt containing beta. If not allowed, say skipped.", false, ("chat_permission_request_2", "chat_permission_denied"));
    assert!(!ws.project().join("b.txt").exists());
    assert!(denied.iter().any(|l| l.contains("The User denied this action.")));
    run.finish();
}

#[test]
#[ignore = "runs the real claude; see the module docs"]
fn a_task_question_is_deferred_and_resumed_with_answers() {
    if !enabled() {
        return;
    }
    let ws = Workspace::new();
    let id = new_id();
    let setup = task_setup(&id, &ws.answers());
    let mut run = Run::launch(&ws, &id, Launch::Start, &setup);
    let init_tools = |lines: &[String]| init_of(lines)["tools"].clone();

    run.say("You must use the AskUserQuestion tool right now to ask me one question: which database should we use, with options Postgres and MongoDB. Do not do anything else first. After you get the answer, reply with one sentence naming the chosen database and quoting any notice you were given.");
    let turn = run.read_turn();
    assert!(init_tools(&turn).as_array().unwrap().contains(&json!("AskUserQuestion")), "question tool offered");
    let result = result_of(&turn);
    assert_eq!(result["stop_reason"], "tool_deferred");
    let deferred = &result["deferred_tool_use"];
    assert_eq!(deferred["name"], "AskUserQuestion");
    let question = deferred["input"]["questions"][0]["question"].as_str().unwrap().to_owned();
    run.finish();
    record("task_deferred_question", &turn, &ws, &id);

    hook::write_handoff(
        &ws.answers(),
        deferred["id"].as_str().unwrap(),
        &Handoff {
            answers: BTreeMap::from([(question.clone(), Answer::One("Postgres".into()))]),
            notice: Some("While you waited, ADR Sam_ADR_007 changed.".into()),
        },
    )
    .unwrap();

    // Resume with no prompt: the hook fires again for the same call and supplies the Answers.
    let mut resumed = Run::launch(&ws, &id, Launch::Resume, &setup);
    resumed.stdin.close();
    let turn = resumed.read_turn();
    let init = init_of(&turn);
    assert_eq!(init["session_id"], id.as_str());
    assert_eq!(builtin_tools(&init), ["AskUserQuestion", "Glob", "Grep", "Read"], "re-sent tool rules honoured");
    assert!(init["tools"].as_array().unwrap().contains(&json!("mcp__adrhub__import_adr_file")), "ADR Hub tools offered");
    assert_eq!(init["permissionMode"], "default");
    let joined = turn.join("\n");
    assert!(joined.contains(r#"\"Which database should we use?\"=\"Postgres\""#) || joined.contains("Postgres"), "answers accepted");
    assert!(joined.contains("Sam_ADR_007"), "the notice reached the Agent");
    let result = result_of(&turn);
    assert_eq!(result["stop_reason"], "end_turn");
    assert!(result["result"].as_str().unwrap().contains("Postgres"));
    resumed.finish();
    record("task_resumed_with_answers", &turn, &ws, &id);
}

#[test]
#[ignore = "runs the real claude; see the module docs"]
fn resume_does_not_restore_the_permission_setup_by_itself() {
    if !enabled() {
        return;
    }
    let ws = Workspace::new();
    let id = new_id();
    let setup = task_setup(&id, &ws.answers());
    let mut run = Run::launch(&ws, &id, Launch::Start, &setup);
    run.say("Reply with just OK.");
    run.read_turn();
    run.finish();

    let mut bare = chat_setup();
    bare.tools = None;
    bare.permission_mode = "plan".into();
    let mut resumed = Run::launch(&ws, &id, Launch::Resume, &bare);
    resumed.say("Reply with just OK.");
    let init = init_of(&resumed.read_turn());
    assert!(builtin_tools(&init).contains(&"Bash".to_string()), "the Task's tool restriction is not restored");
    assert_eq!(init["permissionMode"], "plan", "the mode passed on resume wins");
    resumed.finish();
}

#[test]
#[ignore = "runs the real claude; see the module docs"]
fn the_agent_runs_a_task_through_questions_end_to_end() {
    use adrhub_agent::{Agent, AgentConfig, ConversationEvent, ConversationState, HookCommand, McpServer, Project};
    use std::sync::Arc;

    if !enabled() {
        return;
    }
    let ws = Workspace::new();
    let server = McpServer {
        url: hub().url.clone(),
        task_header: adrhub_mcp::TASK_HEADER.into(),
        project_header: adrhub_mcp::PROJECT_HEADER.into(),
        permission_prompt_tool: adrhub_mcp::PERMISSION_PROMPT_TOOL.into(),
    };
    let mut config = AgentConfig::new(Arc::new(SystemDriver), server);
    config.program = program();
    config.extra_args = extra_args();
    config.answers_dir = ws.answers();
    config.hook = HookCommand { program: env!("CARGO_BIN_EXE_adrhub-agent-hook").into(), args: vec![] };
    let agent = Agent::new(config).unwrap();
    agent.check_installation().expect("claude installed, signed in and new enough");

    let project = Project { id: adrhub_agent::ProjectId("contract-test".into()), working_folder: ws.project() };
    let task = agent
        .start_task(project, "Use the AskUserQuestion tool right now to ask me one question: which database should we use, with options Postgres and MongoDB. After you get the answer, reply with one sentence naming it.")
        .unwrap();
    let mut text = String::new();
    let batch = loop {
        match task.events.recv_blocking().expect("events") {
            ConversationEvent::QuestionsAsked(batch) => break batch,
            ConversationEvent::StateChanged(s) if s.is_final() => panic!("Task ended early: {s:?}"),
            _ => {}
        }
    };
    assert_eq!(task.events.recv_blocking().unwrap(), ConversationEvent::StateChanged(ConversationState::WaitingForAnswers));
    let question = batch.questions[0].text.clone();
    agent.answer(&task.id, &question, Answer::One("Postgres".into())).unwrap();
    loop {
        match task.events.recv_blocking().expect("events") {
            ConversationEvent::TextDelta(t) => text.push_str(&t),
            ConversationEvent::StateChanged(ConversationState::Done) => break,
            ConversationEvent::StateChanged(s) if s.is_final() => panic!("Task ended as {s:?}"),
            _ => {}
        }
    }
    assert!(text.contains("Postgres"), "{text}");
}

#[test]
#[ignore = "runs the real claude; see the module docs"]
fn a_real_task_imports_an_adr_file_and_its_change_log_names_the_task() {
    use adrhub_agent::{Agent, AgentConfig, ConversationEvent, ConversationState, McpServer, Project};
    use std::sync::Arc;

    if !enabled() {
        return;
    }
    let ws = Workspace::new();
    std::fs::create_dir_all(ws.project().join("docs/adr")).unwrap();
    std::fs::write(ws.project().join("docs/adr/0001-use-postgres.md"), "id: Sam-ADR-001\ntitle: Use Postgres\n\nWe store orders in Postgres.\n").unwrap();
    let server = McpServer {
        url: hub().url.clone(),
        task_header: adrhub_mcp::TASK_HEADER.into(),
        project_header: adrhub_mcp::PROJECT_HEADER.into(),
        permission_prompt_tool: adrhub_mcp::PERMISSION_PROMPT_TOOL.into(),
    };
    let mut config = AgentConfig::new(Arc::new(SystemDriver), server);
    config.program = program();
    config.extra_args = extra_args();
    config.answers_dir = ws.answers();
    config.hook.program = env!("CARGO_BIN_EXE_adrhub-agent-hook").into();
    config.hook.args = vec![];
    let agent = Agent::new(config).unwrap();

    let project = Project { id: adrhub_agent::ProjectId("contract-test".into()), working_folder: ws.project() };
    let goal = format!(
        "Import the ADR file docs/adr/0001-use-postgres.md into ADR Hub with the adrhub import_adr_file tool: \
         repo_path \"{}\", file \"docs/adr/0001-use-postgres.md\", functional_name \"use-postgres\", title \"Use Postgres\", \
         problem_statement \"We need a database for orders.\", decisions_taken \"Store orders in Postgres.\", \
         affects [\"src/db\"], concepts [\"Storage\"], status \"accepted\", reason \"contract test import\". Then reply done.",
        ws.project().display()
    );
    let task = agent.start_task(project, &goal).unwrap();
    loop {
        match task.events.recv_blocking().expect("events") {
            ConversationEvent::StateChanged(ConversationState::Done) => break,
            ConversationEvent::StateChanged(s) if s.is_final() => panic!("Task ended as {s:?}"),
            _ => {}
        }
    }

    let uri = std::env::var("TEST_MONGO_URI").unwrap_or_else(|_| adrhub_mcp::DEFAULT_MONGO_URI.to_owned());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let log = runtime.block_on(async {
        let db = adrhub_mcp::LocalDb::connect(&uri, CONTRACT_DB).await.unwrap();
        db.change_log(task.id.as_str()).await.unwrap()
    });
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0].file, "docs/adr/0001-use-postgres.md");
    assert_eq!(log[0].reason, "contract test import");
    assert!(
        matches!(&log[0].outcome, adrhub_mcp::reconciliation::Outcome::Imported { adr_id, status, .. }
            if adr_id.ends_with("use-postgres") && status == "accepted"),
        "{:?}", log[0].outcome
    );
}
