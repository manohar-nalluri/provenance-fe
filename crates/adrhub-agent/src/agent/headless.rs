//! The Headless Connection: Claude Code's stream-json mode (Manohar-ADR-001).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    thread,
};

use serde_json::Value;

use super::{
    link::{Link, Report, TurnOutcome},
    setup,
};
use crate::{
    acp::FailureKind,
    conversation::{ConversationKind, PermissionRequest, Project, QuestionBatch},
    driver::{ExitStatus, LaunchSpec, LineReader, LineWriter, ProcessControl, ProcessDriver, Signal, SpawnError},
    hook,
    protocol::{self, Incoming, TurnResult},
    AgentError,
};

pub(super) struct HeadlessLink {
    wire: Arc<Mutex<Wire>>,
    control: Arc<dyn ProcessControl>,
}

struct Wire {
    stdin: Box<dyn LineWriter>,
    /// Undecided permission requests: request id → the tool's input.
    permissions: HashMap<String, Value>,
}

impl Wire {
    fn write(&mut self, line: &str) -> Result<(), AgentError> {
        self.stdin.write_line(line).map_err(|e| AgentError::Io(e.to_string()))
    }
}

impl HeadlessLink {
    /// Launches Claude Code. Reports arrive on a thread of their own.
    pub(super) fn open(
        driver: &dyn ProcessDriver,
        spec: &LaunchSpec,
        kind: ConversationKind,
        project: Project,
        on_report: impl Fn(Report) + Send + 'static,
    ) -> Result<Self, AgentError> {
        let spawned = driver.spawn(spec).map_err(|e| match e {
            SpawnError::NotFound(_) => AgentError::NotInstalled,
            other => AgentError::Spawn(other.to_string()),
        })?;
        let control: Arc<dyn ProcessControl> = Arc::from(spawned.control);
        let wire = Arc::new(Mutex::new(Wire { stdin: spawned.stdin, permissions: HashMap::new() }));
        let reader = Reader { wire: wire.clone(), kind, project, on_report };
        let (stdout, exit) = (spawned.stdout, control.clone());
        thread::Builder::new()
            .name("agent-headless".into())
            .spawn(move || reader.run(stdout, exit))
            .map_err(|e| AgentError::Spawn(e.to_string()))?;
        Ok(Self { wire, control })
    }
}

impl Link for HeadlessLink {
    fn prompt(&mut self, text: &str) -> Result<(), AgentError> {
        self.wire.lock().unwrap().write(&protocol::user_message(text))
    }

    fn interrupt(&mut self) -> Result<(), AgentError> {
        let request = protocol::interrupt_request(&format!("interrupt-{}", uuid::Uuid::new_v4()));
        self.wire.lock().unwrap().write(&request)
    }

    fn decide(&mut self, request_id: &str, allow: bool) -> Result<(), AgentError> {
        let mut wire = self.wire.lock().unwrap();
        let input = wire.permissions.remove(request_id).ok_or(AgentError::UnknownPermissionRequest)?;
        wire.write(&protocol::permission_reply(request_id, allow, &input))
    }

    fn finish(&mut self) {
        self.wire.lock().unwrap().stdin.close();
    }

    fn terminate(&mut self) -> Result<(), AgentError> {
        self.control.signal(Signal::Terminate).map_err(|e| AgentError::Io(e.to_string()))
    }
}

/// Turns one process's output into reports until it ends.
struct Reader<F> {
    wire: Arc<Mutex<Wire>>,
    kind: ConversationKind,
    project: Project,
    on_report: F,
}

impl<F: Fn(Report)> Reader<F> {
    fn run(self, mut stdout: Box<dyn LineReader>, control: Arc<dyn ProcessControl>) {
        while let Ok(Some(line)) = stdout.read_line() {
            for incoming in protocol::parse(&line) {
                self.on_incoming(incoming);
            }
        }
        let status = control.wait().unwrap_or(ExitStatus { code: None });
        (self.on_report)(Report::Exited { clean: status.success(), kind: FailureKind::Connection, reason: exit_reason(status) });
    }

    /// Never holds the wire while reporting: the receiver may be writing to it.
    fn on_incoming(&self, incoming: Incoming) {
        match incoming {
            Incoming::TextDelta(text) => (self.on_report)(Report::Text(text)),
            Incoming::ToolUse { name, input } => {
                (self.on_report)(Report::Tool { name, target: protocol::tool_target(&input) });
            }
            Incoming::PermissionRequest { request_id, tool_name, description, input } => match self.kind {
                // The Project boundary: refused without asking the User.
                ConversationKind::Chat if setup::outside_project(&tool_name, &input, &self.project) => {
                    self.reply(&protocol::permission_refusal(&request_id, protocol::OUTSIDE_PROJECT));
                }
                ConversationKind::Chat => {
                    self.wire.lock().unwrap().permissions.insert(request_id.clone(), input.clone());
                    (self.on_report)(Report::PermissionRequested(PermissionRequest {
                        id: request_id,
                        tool: tool_name,
                        description,
                        input,
                    }));
                }
                // Unattended work never escalates: deny, never turn it into a Question.
                ConversationKind::Task => self.reply(&protocol::permission_reply(&request_id, false, &input)),
            },
            Incoming::Result(result) => {
                let interrupted = result.interrupted();
                (self.on_report)(Report::TurnEnded { interrupted, outcome: self.outcome(result) });
            }
            Incoming::Ignored => {}
        }
    }

    fn reply(&self, line: &str) {
        let _ = self.wire.lock().unwrap().write(line);
    }

    fn outcome(&self, result: TurnResult) -> TurnOutcome {
        let interrupted = result.interrupted();
        // Claude Code says why only in words, in this mode.
        let failed = |reason| TurnOutcome::Failed { kind: FailureKind::Agent, reason };
        let error = result.is_error.then(|| result.text.unwrap_or(result.subtype));
        match (self.kind, result.deferred, error) {
            (ConversationKind::Task, Some(d), _) if d.name == hook::QUESTION_TOOL => {
                TurnOutcome::Questions(QuestionBatch::from_tool_input(&d.id, &d.input))
            }
            (ConversationKind::Task, Some(d), _) => {
                failed(format!("the Agent paused on an unexpected tool: {}", d.name))
            }
            (ConversationKind::Task, None, Some(e)) => {
                failed(format!("the Agent reported an error: {e}"))
            }
            (ConversationKind::Chat, _, Some(e)) if !interrupted => failed(e),
            _ => TurnOutcome::Finished,
        }
    }
}

fn exit_reason(status: ExitStatus) -> String {
    match status.code {
        Some(code) => format!("the Agent stopped unexpectedly (exit code {code})"),
        None => "the Agent was stopped by a signal".into(),
    }
}
