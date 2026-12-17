//! A hand-written fake process driver for tests: replays scripted stream-json lines and
//! records how each process was launched and what was written to it.
//!
//! A [`FakeScript`] is a list of steps, each fired by something the app does (the
//! process starting, a user message, a control response, an interrupt, stdin closing).
//! When a step fires, its lines are emitted and its optional action runs (for example
//! calling the MCP server, as the real Agent would).

use std::{
    collections::VecDeque,
    io,
    path::Path,
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex,
    },
};

use serde_json::Value;

use crate::driver::{
    CommandOutput, ExitStatus, LaunchSpec, LineReader, LineWriter, ProcessControl, ProcessDriver, Signal, SpawnError,
    Spawned,
};

/// Split JSON-lines text (e.g. a fixture) into lines.
pub fn lines(text: &str) -> Vec<String> {
    text.lines().filter(|l| !l.trim().is_empty()).map(String::from).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Spawn,
    UserMessage,
    ControlResponse,
    Interrupt,
    StdinClosed,
}

type Action = Arc<dyn Fn() + Send + Sync>;

struct Step {
    trigger: Trigger,
    lines: Vec<String>,
    action: Option<Action>,
    exit: Option<i32>,
}

/// What one fake Agent process does.
pub struct FakeScript {
    steps: VecDeque<Step>,
    exit_code_on_close: i32,
}

impl Default for FakeScript {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeScript {
    pub fn new() -> Self {
        Self { steps: VecDeque::new(), exit_code_on_close: 0 }
    }

    pub fn on(mut self, trigger: Trigger, lines: Vec<String>) -> Self {
        self.steps.push_back(Step { trigger, lines, action: None, exit: None });
        self
    }
    pub fn on_spawn(self, lines: Vec<String>) -> Self {
        self.on(Trigger::Spawn, lines)
    }
    pub fn on_user_message(self, lines: Vec<String>) -> Self {
        self.on(Trigger::UserMessage, lines)
    }
    pub fn on_control_response(self, lines: Vec<String>) -> Self {
        self.on(Trigger::ControlResponse, lines)
    }
    pub fn on_interrupt(self, lines: Vec<String>) -> Self {
        self.on(Trigger::Interrupt, lines)
    }
    pub fn on_stdin_closed(self, lines: Vec<String>) -> Self {
        self.on(Trigger::StdinClosed, lines)
    }

    /// Run `action` when the last added step fires, before its lines are emitted.
    pub fn with_action(mut self, action: impl Fn() + Send + Sync + 'static) -> Self {
        self.steps.back_mut().expect("add a step first").action = Some(Arc::new(action));
        self
    }

    /// Exit with `code` right after the last added step's lines.
    pub fn then_exit(mut self, code: i32) -> Self {
        self.steps.back_mut().expect("add a step first").exit = Some(code);
        self
    }

    /// Exit code used when stdin is closed (default 0).
    pub fn exit_code_on_close(mut self, code: i32) -> Self {
        self.exit_code_on_close = code;
        self
    }
}

/// The fake's answer to the installation check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeInstallation {
    Missing,
    Installed { version: String, signed_in: bool },
}

struct Process {
    tx: Mutex<Option<Sender<String>>>,
    steps: Mutex<VecDeque<Step>>,
    exit: Mutex<Option<i32>>,
    exit_code_on_close: i32,
    written: Mutex<Vec<String>>,
}

impl Process {
    fn fire(&self, trigger: Trigger) {
        let step = {
            let mut steps = self.steps.lock().unwrap();
            match steps.front() {
                Some(s) if s.trigger == trigger => steps.pop_front(),
                _ => None,
            }
        };
        let Some(step) = step else { return };
        if let Some(action) = &step.action {
            action();
        }
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            for line in step.lines {
                let _ = tx.send(line);
            }
        }
        if let Some(code) = step.exit {
            self.finish(code);
        }
    }

    fn finish(&self, code: i32) {
        let mut exit = self.exit.lock().unwrap();
        if exit.is_none() {
            *exit = Some(code);
        }
        self.tx.lock().unwrap().take();
    }

    fn finished(&self) -> bool {
        self.exit.lock().unwrap().is_some()
    }
}

#[derive(Default)]
struct State {
    scripts: VecDeque<FakeScript>,
    launches: Vec<LaunchSpec>,
    processes: Vec<Arc<Process>>,
}

pub struct FakeDriver {
    installation: Mutex<FakeInstallation>,
    state: Mutex<State>,
}

impl Default for FakeDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeDriver {
    /// An installed, signed-in Claude Code at the version the contract test last ran against.
    pub fn new() -> Self {
        Self::with_installation(FakeInstallation::Installed { version: "2.1.351".into(), signed_in: true })
    }

    pub fn with_installation(installation: FakeInstallation) -> Self {
        Self { installation: Mutex::new(installation), state: Mutex::default() }
    }

    /// Queue the script for the next spawned process. Processes without a script
    /// emit nothing and exit 0 when stdin closes.
    pub fn push_script(&self, script: FakeScript) {
        self.state.lock().unwrap().scripts.push_back(script);
    }

    /// Every launch so far, in order.
    pub fn launches(&self) -> Vec<LaunchSpec> {
        self.state.lock().unwrap().launches.clone()
    }

    /// Lines written to the stdin of the `index`th launched process.
    pub fn written(&self, index: usize) -> Vec<String> {
        let state = self.state.lock().unwrap();
        state.processes.get(index).map(|p| p.written.lock().unwrap().clone()).unwrap_or_default()
    }

    /// How many launched processes have not exited.
    pub fn running(&self) -> usize {
        self.state.lock().unwrap().processes.iter().filter(|p| !p.finished()).count()
    }
}

impl ProcessDriver for FakeDriver {
    fn spawn(&self, spec: &LaunchSpec) -> Result<Spawned, SpawnError> {
        if *self.installation.lock().unwrap() == FakeInstallation::Missing {
            return Err(SpawnError::NotFound(spec.program.display().to_string()));
        }
        let (tx, rx) = channel();
        let process = {
            let mut state = self.state.lock().unwrap();
            let script = state.scripts.pop_front().unwrap_or_default();
            let process = Arc::new(Process {
                tx: Mutex::new(Some(tx)),
                steps: Mutex::new(script.steps),
                exit: Mutex::new(None),
                exit_code_on_close: script.exit_code_on_close,
                written: Mutex::new(vec![]),
            });
            state.launches.push(spec.clone());
            state.processes.push(process.clone());
            process
        };
        process.fire(Trigger::Spawn);
        Ok(Spawned {
            stdin: Box::new(FakeStdin { process: process.clone(), closed: false }),
            stdout: Box::new(FakeStdout(rx)),
            control: Box::new(FakeControl(process)),
        })
    }

    fn run(&self, program: &Path, args: &[&str]) -> Result<CommandOutput, SpawnError> {
        let (version, signed_in) = match &*self.installation.lock().unwrap() {
            FakeInstallation::Missing => return Err(SpawnError::NotFound(program.display().to_string())),
            FakeInstallation::Installed { version, signed_in } => (version.clone(), *signed_in),
        };
        let stdout = match args {
            ["--version"] => format!("{version} (Claude Code)\n"),
            ["auth", "status", ..] => format!("{{\"loggedIn\":{signed_in},\"authMethod\":\"claude.ai\"}}\n"),
            _ => String::new(),
        };
        Ok(CommandOutput { status: ExitStatus { code: Some(0) }, stdout })
    }
}

struct FakeStdin {
    process: Arc<Process>,
    closed: bool,
}

impl LineWriter for FakeStdin {
    fn write_line(&mut self, line: &str) -> io::Result<()> {
        if self.closed || self.process.finished() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "process stdin is closed"));
        }
        self.process.written.lock().unwrap().push(line.to_owned());
        let value: Value = serde_json::from_str(line).unwrap_or(Value::Null);
        let trigger = match value["type"].as_str() {
            Some("user") => Some(Trigger::UserMessage),
            Some("control_response") => Some(Trigger::ControlResponse),
            Some("control_request") if value["request"]["subtype"] == "interrupt" => Some(Trigger::Interrupt),
            _ => None,
        };
        if let Some(t) = trigger {
            self.process.fire(t);
        }
        Ok(())
    }

    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        self.process.fire(Trigger::StdinClosed);
        self.process.finish(self.process.exit_code_on_close);
    }
}

struct FakeStdout(Receiver<String>);

impl LineReader for FakeStdout {
    fn read_line(&mut self) -> io::Result<Option<String>> {
        Ok(self.0.recv().ok())
    }
}

struct FakeControl(Arc<Process>);

impl ProcessControl for FakeControl {
    fn signal(&self, signal: Signal) -> io::Result<()> {
        self.0.finish(match signal {
            Signal::Terminate => 143,
            Signal::Kill => 137,
        });
        Ok(())
    }

    fn wait(&self) -> io::Result<ExitStatus> {
        loop {
            if let Some(code) = *self.0.exit.lock().unwrap() {
                return Ok(ExitStatus { code: Some(code) });
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}
