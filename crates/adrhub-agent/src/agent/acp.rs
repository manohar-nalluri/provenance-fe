//! The ACP Connection (Manohar-ADR-005): one [`Session`] per Conversation. The session keeps
//! the read-only limits; nothing is sent before they are confirmed.

use std::sync::Mutex;

use super::{
    link::{Link, Report, TurnOutcome},
    setup::{chat_instructions, READ_ONLY_TOOLS},
    *,
};
use crate::{
    acp::{antigravity::Start, Failure, FailureKind, HubServer, Session, SessionEvent, SessionSpec, Undecided},
    driver::SpawnError,
};

/// Tells the adapter which Claude Code to run.
const CLAUDE_VARIABLE: &str = "CLAUDE_CODE_EXECUTABLE";

/// What Antigravity must know about where it runs and what it lacks.
const ANTIGRAVITY_INSTRUCTIONS: &str = "You do not run inside the project's folder: always give the full path of a \
    file, starting with the folder you are told the project is in. You can read files but not list folders or search \
    them, so read the files you are told about and those they lead to, and say so when you would need to search.";

/// How long an Agent gets to be ready for its first message.
const SETUP_LIMIT: Duration = Duration::from_secs(60);

pub(super) struct AcpLink(Session);

impl AcpLink {
    pub(super) fn open(
        driver: &dyn ProcessDriver,
        spec: SessionSpec,
        on_report: impl Fn(Report) + Send + Sync + 'static,
    ) -> Result<Self, AgentError> {
        let reports = Reports { agent: spec.agent, on_report, ready: Mutex::new(false), ended_by: Mutex::new(None) };
        let session = Session::open(driver, spec, move |event| reports.on_event(event)).map_err(|e| match e {
            SpawnError::NotFound(program) => AgentError::Spawn(format!("{program} is missing")),
            SpawnError::Other(why) => AgentError::Spawn(why),
        })?;
        Ok(Self(session))
    }
}

impl Link for AcpLink {
    fn prompt(&mut self, text: &str) -> Result<(), AgentError> {
        self.0.prompt(text);
        Ok(())
    }

    fn interrupt(&mut self) -> Result<(), AgentError> {
        self.0.stop();
        Ok(())
    }

    fn decide(&mut self, request_id: &str, allow: bool) -> Result<(), AgentError> {
        if self.0.decide(request_id, allow) { Ok(()) } else { Err(AgentError::UnknownPermissionRequest) }
    }

    fn finish(&mut self) {
        self.0.close();
    }

    fn terminate(&mut self) -> Result<(), AgentError> {
        self.0.close();
        Ok(())
    }
}

/// Turns what the session says into reports.
struct Reports<F> {
    agent: AgentKind,
    on_report: F,
    ready: Mutex<bool>,
    /// The failure that is ending the session.
    ended_by: Mutex<Option<Failure>>,
}

impl<F: Fn(Report)> Reports<F> {
    fn on_event(&self, event: SessionEvent) {
        let report = match event {
            SessionEvent::Ready { session_id } => {
                *self.ready.lock().unwrap() = true;
                Report::Ready { session_id }
            }
            SessionEvent::Text(text) => Report::Text(text),
            SessionEvent::Working => Report::Working,
            SessionEvent::Tool { name, target } => Report::Tool { name, target },
            SessionEvent::PermissionRequested(request) => Report::PermissionRequested(request),
            SessionEvent::TurnEnded { interrupted } => {
                Report::TurnEnded { interrupted, outcome: TurnOutcome::Finished }
            }
            SessionEvent::Failed(failure) => {
                let ends_session = matches!(failure.kind, FailureKind::Safety | FailureKind::Connection);
                if ends_session || !*self.ready.lock().unwrap() {
                    // Told with the exit that follows.
                    *self.ended_by.lock().unwrap() = Some(failure);
                    return;
                }
                Report::TurnEnded { interrupted: false, outcome: TurnOutcome::Failed { kind: failure.kind, reason: self.explain(failure) } }
            }
            SessionEvent::Closed => match self.ended_by.lock().unwrap().take() {
                Some(failure) => {
                    Report::Exited { clean: false, kind: failure.kind, reason: self.explain(failure) }
                }
                None => Report::Exited { clean: true, kind: FailureKind::Connection, reason: "the Agent stopped unexpectedly".into() },
            },
        };
        (self.on_report)(report);
    }

    fn explain(&self, failure: Failure) -> String {
        match failure.kind {
            FailureKind::SignedOut => match self.agent {
                AgentKind::ClaudeCode => AgentError::SignedOut.to_string(),
                AgentKind::Antigravity => AgentError::AntigravitySignedOut.to_string(),
            },
            FailureKind::UsageLimit => format!("your usage limit is reached, so the Agent cannot go on for now: {}", failure.message),
            FailureKind::Agent => format!("the Agent reported an error: {}", failure.message),
            FailureKind::Safety | FailureKind::Connection => failure.message,
        }
    }
}


impl Agent {
    /// The session for `record`, worked out afresh every time: an Agent does not keep its
    /// limits when it resumes.
    pub(super) fn session_spec(&self, record: &ConversationRecord) -> Result<SessionSpec, AgentError> {
        let config = &self.shared.config;
        let project = &record.project;
        let headers = match record.kind {
            ConversationKind::Chat => {
                vec![(config.mcp_server.project_header.clone(), project.working_folder.display().to_string())]
            }
            ConversationKind::Task => [(config.mcp_server.task_header.clone(), record.id.to_string())]
                .into_iter()
                .chain(config.acp_task_headers.iter().cloned())
                .collect(),
        };
        let toolless = record.toolless;
        let instructions = (record.kind == ConversationKind::Chat).then(|| chat_instructions(project));
        let mut preamble = None;
        let (program, start, mut env, instructions) = match record.agent {
            AgentKind::ClaudeCode => (
                config.adapter.install(&|_| {})?,
                Start { args: vec![], working_folder: project.working_folder.clone() },
                vec![(CLAUDE_VARIABLE.to_owned(), config.program.display().to_string())],
                instructions,
            ),
            // It ignores instructions sent with the session, so they go in its agent.
            AgentKind::Antigravity => {
                // A session keeps the agent it began with, here a Task's.
                if record.started_as == ConversationKind::Task {
                    preamble = instructions.clone();
                }
                let own = if toolless { "You have no tools: reply with text only." } else { ANTIGRAVITY_INSTRUCTIONS };
                let instructions = instructions.map_or(own.to_owned(), |i| format!("{i}\n\n{own}"));
                let start = config
                    .antigravity
                    .prepare(&instructions, !toolless)
                    .map_err(|e| AgentError::Spawn(format!("could not prepare Antigravity's folder: {e}")))?;
                (config.antigravity.program.clone(), start, vec![], None)
            }
        };
        if let (Some(name), ConversationKind::Task) = (&config.task_env, record.kind) {
            env.push((name.clone(), record.id.to_string()));
        }
        Ok(SessionSpec {
            agent: record.agent,
            program,
            args: start.args,
            env,
            folder: project.working_folder.clone(),
            working_folder: start.working_folder,
            tools: if toolless { vec![] } else { READ_ONLY_TOOLS.iter().map(|t| t.to_string()).collect() },
            hub: (!toolless).then(|| HubServer {
                name: setup::MCP_SERVER_NAME.into(),
                url: config.mcp_server.url.clone(),
                headers,
                tools: config.hub_tools.clone(),
            }),
            instructions,
            preamble,
            undecided: match record.kind {
                ConversationKind::Chat => Undecided::AskUser,
                ConversationKind::Task => Undecided::Refuse,
            },
            model: None,
            resume: record.agent_session.clone(),
            setup_limit: SETUP_LIMIT,
        })
    }
}
