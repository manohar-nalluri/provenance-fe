//! A scripted ACP Agent behind the process-driver seam, for tests. It answers the protocol's
//! setup requests and plays one script per prompt; scripts can misbehave.

use std::{
    collections::VecDeque,
    io,
    path::Path,
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex,
    },
};

use serde_json::{json, Value};

use crate::driver::{
    CommandOutput, ExitStatus, LaunchSpec, LineReader, LineWriter, ProcessControl, ProcessDriver, Signal, SpawnError,
    Spawned,
};

/// One thing the Agent does during a turn. A script without a final step ends the turn normally.
#[derive(Debug, Clone)]
pub enum Step {
    Text(String),
    Tool { title: String, input: Value },
    /// Announces a tool call first and sends its input in a later update, as Claude Code does.
    ToolThenInput { title: String, input: Value },
    /// Announces a tool call whose input never follows.
    Announce { title: String },
    /// Asks for permission and waits for the decision. The fields are the tool call's.
    Ask(Value),
    ChangeMode(String),
    /// Does something of its own, e.g. calls the ADR Hub server as the real Agent would.
    Do(Action),
    /// Keeps the turn open until the client cancels it.
    UntilCancelled,
    /// Ends the turn with a JSON-RPC error.
    Fail { code: i64, message: String },
    /// Ends the turn with a JSON-RPC error that carries `data`.
    FailWith { code: i64, message: String, data: Value },
    /// The process stops.
    Exit,
}

#[derive(Clone)]
pub struct Action(Arc<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Action")
    }
}

impl Step {
    pub fn run(action: impl Fn() + Send + Sync + 'static) -> Self {
        Step::Do(Action(Arc::new(action)))
    }

    pub fn text(text: &str) -> Self {
        Step::Text(text.into())
    }

    /// Asks to use a tool of `kind` on `path`.
    pub fn ask(kind: &str, path: &Path) -> Self {
        Step::Ask(json!({"title": format!("{kind} {}", path.display()), "kind": kind,
            "rawInput": {"path": path}, "locations": [{"path": path}]}))
    }
}

/// How the Agent answers `session/set_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetMode {
    Accepted,
    Refused,
    /// Never answered.
    Ignored,
}

#[derive(Debug, Clone)]
pub struct Behaviour {
    /// The mode new and resumed sessions start in; `None` reports no modes at all.
    pub starting_mode: Option<String>,
    pub set_mode: SetMode,
    /// A JSON-RPC error for every session request.
    pub session_error: Option<(i64, String)>,
    /// One script per prompt, used up across every process.
    pub turns: VecDeque<Vec<Step>>,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self { starting_mode: Some("auto".into()), set_mode: SetMode::Accepted, session_error: None, turns: VecDeque::new() }
    }
}

#[derive(Default)]
struct State {
    behaviour: Behaviour,
    launches: Vec<LaunchSpec>,
    received: Vec<Value>,
    sessions: usize,
    running: usize,
}

#[derive(Clone, Default)]
pub struct FakeAcpAgent {
    state: Arc<Mutex<State>>,
}

impl FakeAcpAgent {
    pub fn new(behaviour: Behaviour) -> Self {
        Self { state: Arc::new(Mutex::new(State { behaviour, ..State::default() })) }
    }

    /// A well-behaved Agent that plays `turns`.
    pub fn with_turns(turns: impl IntoIterator<Item = Vec<Step>>) -> Self {
        Self::new(Behaviour { turns: turns.into_iter().collect(), ..Behaviour::default() })
    }

    pub fn launches(&self) -> Vec<LaunchSpec> {
        self.state.lock().unwrap().launches.clone()
    }

    pub fn running(&self) -> usize {
        self.state.lock().unwrap().running
    }

    /// The methods the client called, in order.
    pub fn methods(&self) -> Vec<String> {
        self.state.lock().unwrap().received.iter().filter_map(|m| m["method"].as_str().map(String::from)).collect()
    }

    /// The parameters of every call of `method`.
    pub fn params(&self, method: &str) -> Vec<Value> {
        self.state.lock().unwrap().received.iter().filter(|m| m["method"] == method).map(|m| m["params"].clone()).collect()
    }

    /// The option chosen for each permission request, or `cancelled`.
    pub fn decisions(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        let outcomes = state.received.iter().map(|m| &m["result"]["outcome"]).filter(|o| !o.is_null());
        outcomes.map(|o| o["optionId"].as_str().or(o["outcome"].as_str()).unwrap_or_default().to_owned()).collect()
    }
}

impl ProcessDriver for FakeAcpAgent {
    fn spawn(&self, spec: &LaunchSpec) -> Result<Spawned, SpawnError> {
        let (tx, rx) = channel();
        let mut state = self.state.lock().unwrap();
        state.launches.push(spec.clone());
        state.running += 1;
        let process = Arc::new(Process {
            state: self.state.clone(),
            run: Mutex::new(Run { out: Some(tx), session: String::new(), prompt: None, steps: VecDeque::new(), asking: None, asked: 0 }),
        });
        Ok(Spawned {
            stdin: Box::new(Stdin(process.clone())),
            stdout: Box::new(Stdout(rx)),
            control: Box::new(Control(process)),
        })
    }

    fn run(&self, _: &Path, args: &[&str]) -> Result<CommandOutput, SpawnError> {
        let stdout = match args {
            ["--version"] => "99.0.0 (Claude Code)\n",
            ["auth", "status", ..] => "{\"loggedIn\":true}\n",
            _ => "",
        };
        Ok(CommandOutput { status: ExitStatus { code: Some(0) }, stdout: stdout.into() })
    }
}

struct Run {
    /// `None` once the process has stopped.
    out: Option<Sender<String>>,
    session: String,
    prompt: Option<Value>,
    steps: VecDeque<Step>,
    asking: Option<Value>,
    asked: usize,
}

impl Run {
    fn say(&self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        if let Some(out) = &self.out {
            let _ = out.send(message.to_string());
        }
    }

    fn update(&self, update: Value) {
        self.say(json!({"method": "session/update", "params": {"sessionId": self.session, "update": update}}));
    }

    fn end_turn(&mut self, reason: &str) {
        self.steps.clear();
        if let Some(id) = self.prompt.take() {
            self.say(json!({"id": id, "result": {"stopReason": reason}}));
        }
    }
}

struct Process {
    state: Arc<Mutex<State>>,
    run: Mutex<Run>,
}

impl Process {
    fn stop(&self) {
        if self.run.lock().unwrap().out.take().is_some() {
            self.state.lock().unwrap().running -= 1;
        }
    }

    fn receive(&self, message: Value) {
        let mut state = self.state.lock().unwrap();
        state.received.push(message.clone());
        let mut run = self.run.lock().unwrap();
        let (id, params) = (message["id"].clone(), &message["params"]);
        match message["method"].as_str() {
            Some("initialize") => run.say(json!({"id": id, "result": {"protocolVersion": 1,
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}, "sessionCapabilities": {"resume": {}}}}})),
            Some("session/new" | "session/resume") => {
                if let Some((code, text)) = &state.behaviour.session_error {
                    run.say(json!({"id": id, "error": {"code": code, "message": text}}));
                    return;
                }
                run.session = match params["sessionId"].as_str() {
                    Some(known) => known.to_owned(),
                    None => {
                        state.sessions += 1;
                        format!("session-{}", state.sessions)
                    }
                };
                let mut result = json!({});
                if message["method"] == "session/new" {
                    result["sessionId"] = json!(run.session);
                }
                if let Some(mode) = &state.behaviour.starting_mode {
                    result["modes"] = json!({"currentModeId": mode, "availableModes": [
                        {"id": "default", "name": "Ask"}, {"id": "auto", "name": "Auto"}]});
                }
                run.say(json!({"id": id, "result": result}));
            }
            Some("session/set_mode") => match state.behaviour.set_mode {
                SetMode::Accepted => {
                    run.update(json!({"sessionUpdate": "current_mode_update", "currentModeId": params["modeId"]}));
                    run.say(json!({"id": id, "result": {}}));
                }
                SetMode::Refused => run.say(json!({"id": id, "error": {"code": -32602, "message": "mode refused"}})),
                SetMode::Ignored => {}
            },
            Some("session/prompt") => {
                run.prompt = Some(id);
                run.steps = state.behaviour.turns.pop_front().unwrap_or_default().into();
                drop((run, state));
                self.play();
            }
            Some("session/cancel") => {
                run.asking = None;
                run.end_turn("cancelled");
            }
            Some(_) if !id.is_null() => run.say(json!({"id": id, "error": {"code": -32601, "message": "unknown method"}})),
            // The answer to a permission request.
            None if run.asking.is_some() && run.asking.as_ref() == Some(&id) => {
                run.asking = None;
                drop((run, state));
                self.play();
            }
            _ => {}
        }
    }

    fn play(&self) {
        let mut run = self.run.lock().unwrap();
        while let Some(step) = run.steps.pop_front() {
            match step {
                Step::Text(text) => run
                    .update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})),
                Step::Tool { title, input } => run.update(json!({"sessionUpdate": "tool_call", "toolCallId": "tool",
                    "title": title, "status": "pending", "rawInput": input})),
                Step::Announce { title } => run.update(json!({"sessionUpdate": "tool_call", "toolCallId": title,
                    "title": title, "status": "pending", "rawInput": {}})),
                Step::ToolThenInput { title, input } => {
                    run.update(json!({"sessionUpdate": "tool_call", "toolCallId": title, "title": title, "status": "pending", "rawInput": {}}));
                    for status in ["in_progress", "completed"] {
                        run.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": title, "status": status, "rawInput": input}));
                    }
                }
                Step::Ask(mut call) => {
                    run.asked += 1;
                    let id = json!(format!("ask-{}", run.asked));
                    call["toolCallId"] = id.clone();
                    run.say(json!({"id": id, "method": "session/request_permission", "params": {
                        "sessionId": run.session, "toolCall": call, "options": [
                            {"optionId": "always", "name": "Always", "kind": "allow_always"},
                            {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]}}));
                    run.asking = Some(id);
                    return;
                }
                Step::ChangeMode(mode) => run.update(json!({"sessionUpdate": "current_mode_update", "currentModeId": mode})),
                Step::Do(action) => (action.0)(),
                Step::UntilCancelled => return,
                Step::Fail { code, message } => {
                    run.steps.clear();
                    if let Some(id) = run.prompt.take() {
                        run.say(json!({"id": id, "error": {"code": code, "message": message}}));
                    }
                    return;
                }
                Step::FailWith { code, message, data } => {
                    run.steps.clear();
                    if let Some(id) = run.prompt.take() {
                        run.say(json!({"id": id, "error": {"code": code, "message": message, "data": data}}));
                    }
                    return;
                }
                Step::Exit => {
                    drop(run);
                    self.stop();
                    return;
                }
            }
        }
        run.end_turn("end_turn");
    }
}

struct Stdin(Arc<Process>);

impl LineWriter for Stdin {
    fn write_line(&mut self, line: &str) -> io::Result<()> {
        if self.0.run.lock().unwrap().out.is_none() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the process has stopped"));
        }
        self.0.receive(serde_json::from_str(line)?);
        Ok(())
    }

    fn close(&mut self) {
        self.0.stop();
    }
}

struct Stdout(Receiver<String>);

impl LineReader for Stdout {
    fn read_line(&mut self) -> io::Result<Option<String>> {
        Ok(self.0.recv().ok())
    }
}

struct Control(Arc<Process>);

impl ProcessControl for Control {
    fn signal(&self, _: Signal) -> io::Result<()> {
        self.0.stop();
        Ok(())
    }

    fn wait(&self) -> io::Result<ExitStatus> {
        Ok(ExitStatus { code: Some(0) })
    }
}
