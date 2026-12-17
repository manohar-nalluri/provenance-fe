//! The Agent's operations and the per-Conversation event streams.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    thread,
};

use serde_json::json;

use crate::{
    conversation::{ConversationEvent, ConversationId, ConversationKind, ConversationState, Project},
    driver::{ExitStatus, LaunchSpec, LineReader, LineWriter, ProcessControl, ProcessDriver},
    installation::{self, Installation},
    launch::{self, Launch, PermissionSetup},
    protocol::{self, Incoming, TurnResult},
    AgentError,
};

/// One Conversation's event stream.
pub type Events = async_channel::Receiver<ConversationEvent>;

/// How the Agent starts the app's MCP server (the ADR tools).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerCommand {
    pub program: PathBuf,
    /// Arguments before the per-Conversation ones (`--project …`, `--task …`).
    pub args: Vec<String>,
}

pub struct AgentConfig {
    pub driver: Arc<dyn ProcessDriver>,
    /// The `claude` executable.
    pub program: PathBuf,
    pub mcp_server: McpServerCommand,
    /// Appended to every launch (e.g. `--model`).
    pub extra_args: Vec<String>,
}

impl AgentConfig {
    pub fn new(driver: Arc<dyn ProcessDriver>) -> Self {
        let app = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("provenance"));
        Self {
            driver,
            program: installation::default_program(),
            mcp_server: McpServerCommand { program: app, args: vec!["mcp".into()] },
            extra_args: vec![],
        }
    }
}

/// A newly started Conversation and its event stream.
#[derive(Debug)]
pub struct Started {
    pub id: ConversationId,
    pub events: Events,
}

/// Runs Conversations with the Agent. Cheap to clone; all clones share state.
#[derive(Clone)]
pub struct Agent {
    shared: Arc<Shared>,
}

struct Shared {
    config: AgentConfig,
    installation: OnceLock<Installation>,
    conversations: Mutex<HashMap<ConversationId, Conversation>>,
}

struct Conversation {
    kind: ConversationKind,
    project: Project,
    setup: PermissionSetup,
    state: ConversationState,
    process: Option<Live>,
    next_generation: u64,
    subscribers: Vec<async_channel::Sender<ConversationEvent>>,
}

struct Live {
    generation: u64,
    stdin: Box<dyn LineWriter>,
    control: Arc<dyn ProcessControl>,
}

impl Conversation {
    fn emit(&mut self, event: ConversationEvent) {
        self.subscribers.retain(|s| s.try_send(event.clone()).is_ok());
    }

    fn set_state(&mut self, state: ConversationState) {
        if self.state != state {
            self.state = state.clone();
            self.emit(ConversationEvent::StateChanged(state));
        }
    }

    fn write(&mut self, line: &str) -> Result<(), AgentError> {
        let live = self.process.as_mut().ok_or_else(|| AgentError::Io("the Agent is not running".into()))?;
        live.stdin.write_line(line).map_err(|e| AgentError::Io(e.to_string()))
    }

    fn subscribe(&mut self) -> Events {
        let (tx, rx) = async_channel::unbounded();
        self.subscribers.push(tx);
        rx
    }
}

impl Agent {
    pub fn new(config: AgentConfig) -> Result<Self, AgentError> {
        Ok(Self {
            shared: Arc::new(Shared {
                config,
                installation: OnceLock::new(),
                conversations: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// Check that Claude Code is installed, new enough and signed in. Runs before the
    /// first Conversation starts; call it earlier to report problems up front.
    pub fn check_installation(&self) -> Result<Installation, AgentError> {
        if let Some(i) = self.shared.installation.get() {
            return Ok(i.clone());
        }
        let found = installation::check(self.shared.config.driver.as_ref(), &self.shared.config.program)?;
        Ok(self.shared.installation.get_or_init(|| found).clone())
    }

    /// Start a Chat in `project`; the Agent waits for the first message.
    pub fn start_chat(&self, project: Project) -> Result<Started, AgentError> {
        self.check_installation()?;
        let id = ConversationId::new();
        let setup = self.chat_setup(&project);
        let mut conversations = self.shared.conversations.lock().unwrap();
        let mut conversation = Conversation {
            kind: ConversationKind::Chat,
            project,
            setup,
            state: ConversationState::Idle,
            process: None,
            next_generation: 0,
            subscribers: vec![],
        };
        let events = conversation.subscribe();
        self.spawn(&id, &mut conversation, Launch::Start)?;
        conversations.insert(id.clone(), conversation);
        Ok(Started { id, events })
    }

    /// Send the User's message to a Chat.
    pub fn send(&self, id: &ConversationId, text: &str) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        conversation.write(&protocol::user_message(text))?;
        conversation.set_state(ConversationState::Running);
        Ok(())
    }

    /// Stop the Agent's current turn; the Conversation stays usable.
    pub fn interrupt(&self, id: &ConversationId) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        if conversation.process.is_none() || conversation.state != ConversationState::Running {
            return Ok(());
        }
        conversation.write(&protocol::interrupt_request(&format!("interrupt-{}", uuid::Uuid::new_v4())))
    }

    /// A new event stream for a Conversation, starting from now.
    pub fn subscribe(&self, id: &ConversationId) -> Result<Events, AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        Ok(conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?.subscribe())
    }

    pub fn state(&self, id: &ConversationId) -> Option<ConversationState> {
        self.shared.conversations.lock().unwrap().get(id).map(|c| c.state.clone())
    }

    fn mcp_config(&self, project: &Project, task: Option<&ConversationId>) -> String {
        let server = &self.shared.config.mcp_server;
        let mut args = server.args.clone();
        args.extend(["--project".to_string(), project.id.clone()]);
        if let Some(task) = task {
            args.extend(["--task".to_string(), task.to_string()]);
        }
        json!({"mcpServers": {adrhub_server_name(): {"type": "stdio", "command": server.program, "args": args}}})
            .to_string()
    }

    /// Chats: Claude Code's default tools; anything beyond read-only tools and the ADR
    /// tools is asked for live over the control channel.
    fn chat_setup(&self, project: &Project) -> PermissionSetup {
        PermissionSetup {
            tools: None,
            allowed_tools: READ_ONLY_TOOLS.iter().map(|s| s.to_string()).chain([adrhub_tools()]).collect(),
            permission_mode: "default".into(),
            settings: "{}".into(),
            mcp_config: self.mcp_config(project, None),
            permission_prompt_tool: "stdio".into(),
        }
    }

    /// Launch the Agent for `conversation`, refusing if it already has a process.
    fn spawn(&self, id: &ConversationId, conversation: &mut Conversation, how: Launch) -> Result<(), AgentError> {
        if conversation.process.is_some() {
            return Err(AgentError::AlreadyRunning);
        }
        let config = &self.shared.config;
        let spec = LaunchSpec {
            program: config.program.clone(),
            args: launch::arguments(id.as_str(), how, &conversation.setup, &config.extra_args),
            working_folder: conversation.project.working_folder.clone(),
        };
        let spawned = config.driver.spawn(&spec).map_err(|e| match e {
            crate::driver::SpawnError::NotFound(_) => AgentError::NotInstalled,
            other => AgentError::Spawn(other.to_string()),
        })?;
        let generation = conversation.next_generation;
        conversation.next_generation += 1;
        let control: Arc<dyn ProcessControl> = Arc::from(spawned.control);
        conversation.process = Some(Live { generation, stdin: spawned.stdin, control: control.clone() });

        let shared = self.shared.clone();
        let id = id.clone();
        let stdout = spawned.stdout;
        thread::Builder::new()
            .name(format!("agent-{id}"))
            .spawn(move || pump(shared, id, generation, stdout, control))
            .map_err(|e| AgentError::Spawn(e.to_string()))?;
        Ok(())
    }
}

const READ_ONLY_TOOLS: &[&str] = &["Read", "Grep", "Glob"];

fn adrhub_server_name() -> &'static str {
    "provenance"
}

/// Allow-rule for every tool of the app's MCP server.
fn adrhub_tools() -> String {
    format!("mcp__{}", adrhub_server_name())
}

/// Read one process's output until it ends, then record how it exited.
fn pump(
    shared: Arc<Shared>,
    id: ConversationId,
    generation: u64,
    mut stdout: Box<dyn LineReader>,
    control: Arc<dyn ProcessControl>,
) {
    while let Ok(Some(line)) = stdout.read_line() {
        for incoming in protocol::parse(&line) {
            shared.on_incoming(&id, generation, incoming);
        }
    }
    let status = control.wait().unwrap_or(ExitStatus { code: None });
    shared.on_exit(&id, generation, status);
}

impl Shared {
    fn with_live<R>(&self, id: &ConversationId, generation: u64, f: impl FnOnce(&mut Conversation) -> R) -> Option<R> {
        let mut conversations = self.conversations.lock().unwrap();
        let c = conversations.get_mut(id)?;
        if c.process.as_ref().map(|p| p.generation) != Some(generation) {
            return None;
        }
        Some(f(c))
    }

    fn on_incoming(&self, id: &ConversationId, generation: u64, incoming: Incoming) {
        self.with_live(id, generation, |c| match incoming {
            Incoming::TextDelta(text) => c.emit(ConversationEvent::TextDelta(text)),
            Incoming::ToolUse { name, input } => {
                let target = protocol::tool_target(&input);
                c.emit(ConversationEvent::ToolActivity { tool: name, target });
            }
            Incoming::PermissionRequest { .. } => {}
            Incoming::Result(result) => on_chat_result(c, result),
            Incoming::Ignored => {}
        });
    }

    fn on_exit(&self, id: &ConversationId, generation: u64, status: ExitStatus) {
        self.with_live(id, generation, |c| {
            c.process = None;
            if c.state == ConversationState::Running {
                c.emit(ConversationEvent::TurnEnded { interrupted: true });
                c.emit(ConversationEvent::Error(exit_reason(status)));
            }
            c.set_state(ConversationState::Idle);
        });
    }
}

fn on_chat_result(c: &mut Conversation, result: TurnResult) {
    let interrupted = result.interrupted();
    c.emit(ConversationEvent::TurnEnded { interrupted });
    if result.is_error && !interrupted {
        c.emit(ConversationEvent::Error(result.text.unwrap_or(result.subtype)));
    }
    c.set_state(ConversationState::Idle);
}

fn exit_reason(status: ExitStatus) -> String {
    match status.code {
        Some(code) => format!("the Agent stopped unexpectedly (exit code {code})"),
        None => "the Agent was stopped by a signal".into(),
    }
}
