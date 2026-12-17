//! The Agent's operations and the per-Conversation event streams.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};

use crate::{
    conversation::{
        ConversationEvent, ConversationId, ConversationKind, ConversationState, PermissionRequest, Project,
        QuestionBatch,
    },
    driver::{ExitStatus, LaunchSpec, LineReader, LineWriter, ProcessControl, ProcessDriver, Signal, SpawnError},
    hook::{self, Answer, Handoff},
    installation::{self, Installation},
    launch::{self, Launch, PermissionSetup},
    protocol::{self, Incoming, TurnResult},
    records::{ConversationRecord, InMemoryRecordStore, RecordStore},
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

/// How Claude Code runs the question-deferring hook (see [`crate::hook`]);
/// `--answers-dir <dir>` is appended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Supplies a note for the Agent when a Task resumes after waiting for Answers, e.g.
/// which ADRs it had looked at changed in the meantime. Handed over with the Answers.
pub trait ResumeNotice: Send + Sync {
    fn notice(&self, task: &ConversationId, project: &Project) -> Option<String>;
}

/// The current time; replaced in tests.
pub trait Clock: Send + Sync {
    fn now(&self) -> SystemTime;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

pub struct AgentConfig {
    pub driver: Arc<dyn ProcessDriver>,
    /// The `claude` executable.
    pub program: PathBuf,
    pub mcp_server: McpServerCommand,
    pub hook: HookCommand,
    /// Where Answers are handed to the hook, one file per deferred question call.
    pub answers_dir: PathBuf,
    /// Appended to every launch (e.g. `--model`).
    pub extra_args: Vec<String>,
    /// Where Conversation records are kept across restarts.
    pub records: Arc<dyn RecordStore>,
    pub clock: Arc<dyn Clock>,
    /// How long Claude Code keeps a Conversation's history (its default cleanup period);
    /// a Task waiting longer can no longer be resumed and becomes Expired.
    pub history_kept_for: Duration,
    /// How long before expiry to warn.
    pub expiry_warning: Duration,
    pub resume_notice: Option<Arc<dyn ResumeNotice>>,
}

impl AgentConfig {
    /// Defaults: the app's own binary serves MCP (`mcp`) and runs the hook (`agent-hook`).
    pub fn new(driver: Arc<dyn ProcessDriver>) -> Self {
        let app = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("provenance"));
        Self {
            driver,
            program: installation::default_program(),
            mcp_server: McpServerCommand { program: app.clone(), args: vec!["mcp".into()] },
            hook: HookCommand { program: app, args: vec!["agent-hook".into()] },
            answers_dir: std::env::temp_dir().join("provenance-answers"),
            extra_args: vec![],
            records: Arc::new(InMemoryRecordStore::new()),
            clock: Arc::new(SystemClock),
            history_kept_for: Duration::from_secs(30 * DAY),
            expiry_warning: Duration::from_secs(5 * DAY),
            resume_notice: None,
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
    record: ConversationRecord,
    records: Arc<dyn RecordStore>,
    process: Option<Live>,
    next_generation: u64,
    subscribers: Vec<async_channel::Sender<ConversationEvent>>,
    /// A Chat's undecided permission requests: request id → the tool's input.
    permissions: HashMap<String, Value>,
}

struct Live {
    generation: u64,
    stdin: Box<dyn LineWriter>,
    control: Arc<dyn ProcessControl>,
    /// How a Task's run ended, decided from its result and applied once it exits.
    outcome: Option<Outcome>,
    cancelled: bool,
}

#[derive(Debug, Clone)]
enum Outcome {
    Questions(QuestionBatch),
    Done,
    Failed(String),
}

impl Conversation {
    fn new(record: ConversationRecord, records: Arc<dyn RecordStore>) -> Self {
        Self { record, records, process: None, next_generation: 0, subscribers: vec![], permissions: HashMap::new() }
    }

    fn emit(&mut self, event: ConversationEvent) {
        self.subscribers.retain(|s| s.try_send(event.clone()).is_ok());
    }

    fn set_state(&mut self, state: ConversationState) {
        if self.record.state != state {
            self.record.state = state.clone();
            self.save();
            self.emit(ConversationEvent::StateChanged(state));
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.records.save(&self.record) {
            self.emit(ConversationEvent::Error(format!("could not save the Conversation: {e}")));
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

    fn is_task(&self) -> bool {
        self.record.kind == ConversationKind::Task
    }
}

impl Agent {
    /// Load the saved Conversations. A turn the app quit in the middle of cannot
    /// continue: a Chat becomes the User's turn again and a running Task is Failed.
    pub fn new(config: AgentConfig) -> Result<Self, AgentError> {
        let mut conversations = HashMap::new();
        for mut record in config.records.load_all().map_err(|e| AgentError::Store(e.to_string()))? {
            if record.state == ConversationState::Running {
                record.state = match record.kind {
                    ConversationKind::Chat => ConversationState::Idle,
                    ConversationKind::Task => {
                        ConversationState::Failed { reason: "the app quit while this Task was running".into() }
                    }
                };
                config.records.save(&record).map_err(|e| AgentError::Store(e.to_string()))?;
            }
            conversations.insert(record.id.clone(), Conversation::new(record, config.records.clone()));
        }
        let agent = Self {
            shared: Arc::new(Shared { config, installation: OnceLock::new(), conversations: Mutex::new(conversations) }),
        };
        agent.tick();
        Ok(agent)
    }

    /// Check waiting Tasks against Claude Code's history cleanup: warn a few days
    /// before, and mark them Expired once their history may be gone. Call periodically.
    pub fn tick(&self) {
        let config = &self.shared.config;
        let now = unix_seconds(config.clock.now());
        let kept = config.history_kept_for.as_secs();
        let warn = config.expiry_warning.as_secs();
        let mut conversations = self.shared.conversations.lock().unwrap();
        for c in conversations.values_mut() {
            let (ConversationState::WaitingForAnswers, Some(since)) = (&c.record.state, c.record.waiting_since) else {
                continue;
            };
            let expires_at = since + kept;
            if now >= expires_at {
                c.set_state(ConversationState::Expired);
            } else if now + warn >= expires_at && !c.record.expiry_warned {
                c.record.expiry_warned = true;
                c.save();
                c.emit(ConversationEvent::ExpiryWarning { expires_at });
            }
        }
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
        self.start(&mut conversations, id, ConversationKind::Chat, project, setup, None)
    }

    /// Start a Task in `project` working towards `goal`, with nobody watching.
    pub fn start_task(&self, project: Project, goal: &str) -> Result<Started, AgentError> {
        self.check_installation()?;
        let id = ConversationId::new();
        let setup = self.task_setup(&project, &id);
        let mut conversations = self.shared.conversations.lock().unwrap();
        // Two Tasks in one Project could overwrite each other's ADR changes.
        if conversations.values().any(|c| c.is_task() && c.record.project.id == project.id && !c.record.state.is_final()) {
            return Err(AgentError::TaskAlreadyRunning);
        }
        self.start(&mut conversations, id, ConversationKind::Task, project, setup, Some(goal))
    }

    fn start(
        &self,
        conversations: &mut HashMap<ConversationId, Conversation>,
        id: ConversationId,
        kind: ConversationKind,
        project: Project,
        setup: PermissionSetup,
        goal: Option<&str>,
    ) -> Result<Started, AgentError> {
        let record = ConversationRecord {
            id: id.clone(),
            kind,
            project,
            setup,
            state: match kind {
                ConversationKind::Chat => ConversationState::Idle,
                ConversationKind::Task => ConversationState::Running,
            },
            pending: None,
            answers: Default::default(),
            waiting_since: None,
            expiry_warned: false,
        };
        let mut conversation = Conversation::new(record, self.shared.config.records.clone());
        let events = conversation.subscribe();
        self.spawn(&mut conversation, Launch::Start)?;
        if let Some(goal) = goal {
            if let Err(e) = conversation.write(&protocol::user_message(goal)) {
                // Never leave a process running for a Conversation that was not created.
                if let Some(live) = conversation.process.take() {
                    let _ = live.control.signal(Signal::Kill);
                }
                return Err(e);
            }
        }
        conversation.save();
        conversations.insert(id.clone(), conversation);
        Ok(Started { id, events })
    }

    /// Send the User's message to a Chat, resuming it first if no Agent is running.
    /// A finished Task (Done, Failed or Cancelled) can be continued this way as a Chat.
    pub fn send(&self, id: &ConversationId, text: &str) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        if conversation.is_task() {
            match conversation.record.state {
                ConversationState::Expired => return Err(AgentError::Expired),
                ref s if !s.is_final() => return Err(AgentError::TaskInProgress),
                _ => {
                    conversation.record.kind = ConversationKind::Chat;
                    conversation.record.setup = self.chat_setup(&conversation.record.project);
                    conversation.set_state(ConversationState::Idle);
                    conversation.save();
                }
            }
        }
        if conversation.process.is_none() {
            self.spawn(conversation, Launch::Resume)?;
        }
        conversation.write(&protocol::user_message(text))?;
        conversation.set_state(ConversationState::Running);
        Ok(())
    }

    /// Stop the Agent's current turn; the Conversation stays usable.
    pub fn interrupt(&self, id: &ConversationId) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        if conversation.process.is_none() || conversation.record.state != ConversationState::Running {
            return Ok(());
        }
        conversation.write(&protocol::interrupt_request(&format!("interrupt-{}", uuid::Uuid::new_v4())))
    }

    /// Approve or deny a Chat's [`ConversationEvent::PermissionRequested`].
    pub fn decide_permission(&self, id: &ConversationId, request_id: &str, allow: bool) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        let input = conversation.permissions.remove(request_id).ok_or(AgentError::UnknownPermissionRequest)?;
        conversation.write(&protocol::permission_reply(request_id, allow, &input))
    }

    /// Record the Answer to one of a waiting Task's Questions. Once every Question in
    /// the batch has an Answer, the Task resumes and the Agent gets them all together.
    pub fn answer(&self, id: &ConversationId, question: &str, answer: Answer) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        match conversation.record.state {
            ConversationState::WaitingForAnswers => {}
            ConversationState::Expired => return Err(AgentError::Expired),
            _ => return Err(AgentError::NotWaitingForAnswers),
        }
        let batch = conversation.record.pending.clone().ok_or(AgentError::NotWaitingForAnswers)?;
        if !batch.questions.iter().any(|q| q.text == question) {
            return Err(AgentError::UnknownQuestion);
        }
        conversation.record.answers.insert(question.to_owned(), answer);
        conversation.save();
        if batch.questions.iter().all(|q| conversation.record.answers.contains_key(&q.text)) {
            self.resume_with_answers(conversation, batch)?;
        }
        Ok(())
    }

    fn resume_with_answers(&self, conversation: &mut Conversation, batch: QuestionBatch) -> Result<(), AgentError> {
        let notice = self
            .shared
            .config
            .resume_notice
            .as_ref()
            .and_then(|n| n.notice(&conversation.record.id, &conversation.record.project));
        let handoff = Handoff { answers: conversation.record.answers.clone(), notice };
        hook::write_handoff(&self.shared.config.answers_dir, &batch.tool_use_id, &handoff)
            .map_err(|e| AgentError::Io(format!("could not hand the Answers over: {e}")))?;
        self.spawn(conversation, Launch::Resume)?;
        conversation.record.pending = None;
        conversation.record.answers.clear();
        conversation.record.waiting_since = None;
        conversation.record.expiry_warned = false;
        conversation.set_state(ConversationState::Running);
        // No prompt: a prompt would be answered instead of the deferred question call.
        if let Some(live) = conversation.process.as_mut() {
            live.stdin.close();
        }
        Ok(())
    }

    /// Cancel a Task that is Running or Waiting for Answers, stopping any process.
    pub fn cancel(&self, id: &ConversationId) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        if !conversation.is_task() {
            return Err(AgentError::NotATask);
        }
        if conversation.record.state.is_final() {
            return Err(AgentError::Finished);
        }
        match conversation.process.as_mut() {
            Some(live) => {
                live.cancelled = true;
                live.control.signal(Signal::Terminate).map_err(|e| AgentError::Io(e.to_string()))?;
            }
            None => {
                conversation.record.pending = None;
                conversation.record.answers.clear();
                conversation.set_state(ConversationState::Cancelled);
            }
        }
        Ok(())
    }

    /// Start an Agent process for a Chat that has none, picking up its history by id.
    /// Refused when the Conversation already has one.
    pub fn resume(&self, id: &ConversationId) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        if conversation.process.is_some() {
            return Err(AgentError::AlreadyRunning);
        }
        if conversation.is_task() {
            return Err(AgentError::TaskInProgress);
        }
        self.spawn(conversation, Launch::Resume)
    }

    /// Every saved Conversation, including ones from before the app last quit.
    pub fn conversations(&self) -> Vec<ConversationRecord> {
        self.shared.conversations.lock().unwrap().values().map(|c| c.record.clone()).collect()
    }

    pub fn conversation(&self, id: &ConversationId) -> Option<ConversationRecord> {
        self.shared.conversations.lock().unwrap().get(id).map(|c| c.record.clone())
    }

    /// A new event stream for a Conversation, starting from now.
    pub fn subscribe(&self, id: &ConversationId) -> Result<Events, AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        Ok(conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?.subscribe())
    }

    pub fn state(&self, id: &ConversationId) -> Option<ConversationState> {
        self.shared.conversations.lock().unwrap().get(id).map(|c| c.record.state.clone())
    }

    fn mcp_config(&self, project: &Project, task: Option<&ConversationId>) -> String {
        let server = &self.shared.config.mcp_server;
        let mut args = server.args.clone();
        args.extend(["--project".to_string(), project.id.clone()]);
        if let Some(task) = task {
            args.extend(["--task".to_string(), task.to_string()]);
        }
        json!({"mcpServers": {MCP_SERVER_NAME: {"type": "stdio", "command": server.program, "args": args}}}).to_string()
    }

    /// Chats: Claude Code's default tools; anything beyond read-only tools and the ADR
    /// tools is asked for live over the control channel.
    fn chat_setup(&self, project: &Project) -> PermissionSetup {
        PermissionSetup {
            tools: None,
            allowed_tools: allowed_tools(),
            permission_mode: "default".into(),
            settings: "{}".into(),
            mcp_config: self.mcp_config(project, None),
            permission_prompt_tool: "stdio".into(),
        }
    }

    /// Tasks: read-only repo tools, the question tool and the ADR tools only. Anything
    /// else is denied by the MCP server's permission prompt tool, which headless mode
    /// also needs before it offers the question tool at all.
    fn task_setup(&self, project: &Project, id: &ConversationId) -> PermissionSetup {
        let config = &self.shared.config;
        let mut command: Vec<String> = vec![shell_quote(&config.hook.program.display().to_string())];
        command.extend(config.hook.args.iter().map(|a| shell_quote(a)));
        command.push("--answers-dir".into());
        command.push(shell_quote(&config.answers_dir.display().to_string()));
        let settings = json!({"hooks": {"PreToolUse": [{
            "matcher": hook::QUESTION_TOOL,
            "hooks": [{"type": "command", "command": command.join(" ")}],
        }]}});
        PermissionSetup {
            tools: Some(READ_ONLY_TOOLS.iter().map(|s| s.to_string()).chain([hook::QUESTION_TOOL.to_string()]).collect()),
            allowed_tools: allowed_tools(),
            permission_mode: "default".into(),
            settings: settings.to_string(),
            mcp_config: self.mcp_config(project, Some(id)),
            permission_prompt_tool: format!("mcp__{MCP_SERVER_NAME}__permission_prompt"),
        }
    }

    /// Launch the Agent for `conversation`, refusing if it already has a process.
    fn spawn(&self, conversation: &mut Conversation, how: Launch) -> Result<(), AgentError> {
        if conversation.process.is_some() {
            return Err(AgentError::AlreadyRunning);
        }
        let config = &self.shared.config;
        let record = &conversation.record;
        let spec = LaunchSpec {
            program: config.program.clone(),
            args: launch::arguments(record.id.as_str(), how, &record.setup, &config.extra_args),
            working_folder: record.project.working_folder.clone(),
        };
        let spawned = config.driver.spawn(&spec).map_err(|e| match e {
            SpawnError::NotFound(_) => AgentError::NotInstalled,
            other => AgentError::Spawn(other.to_string()),
        })?;
        let generation = conversation.next_generation;
        conversation.next_generation += 1;
        let control: Arc<dyn ProcessControl> = Arc::from(spawned.control);
        conversation.process =
            Some(Live { generation, stdin: spawned.stdin, control: control.clone(), outcome: None, cancelled: false });

        let shared = self.shared.clone();
        let id = conversation.record.id.clone();
        let stdout = spawned.stdout;
        thread::Builder::new()
            .name(format!("agent-{id}"))
            .spawn(move || pump(shared, id, generation, stdout, control))
            .map_err(|e| AgentError::Spawn(e.to_string()))?;
        Ok(())
    }
}

/// The app's MCP server as the Agent sees it; its tools are `mcp__provenance__*`.
const MCP_SERVER_NAME: &str = "provenance";
const DAY: u64 = 24 * 60 * 60;
const READ_ONLY_TOOLS: &[&str] = &["Read", "Grep", "Glob"];

fn allowed_tools() -> Vec<String> {
    READ_ONLY_TOOLS.iter().map(|s| s.to_string()).chain([format!("mcp__{MCP_SERVER_NAME}")]).collect()
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn unix_seconds(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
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
            Incoming::PermissionRequest { request_id, tool_name, description, input } => match c.record.kind {
                ConversationKind::Chat => {
                    c.permissions.insert(request_id.clone(), input.clone());
                    c.emit(ConversationEvent::PermissionRequested(PermissionRequest {
                        id: request_id,
                        tool: tool_name,
                        description,
                        input,
                    }));
                }
                // Unattended work never escalates: deny, never turn it into a Question.
                ConversationKind::Task => {
                    let _ = c.write(&protocol::permission_reply(&request_id, false, &input));
                }
            },
            Incoming::Result(result) => match c.record.kind {
                ConversationKind::Chat => on_chat_result(c, result),
                ConversationKind::Task => on_task_result(c, result),
            },
            Incoming::Ignored => {}
        });
    }

    fn on_exit(&self, id: &ConversationId, generation: u64, status: ExitStatus) {
        let now = unix_seconds(self.config.clock.now());
        self.with_live(id, generation, |c| {
            let live = c.process.take().expect("live process");
            c.permissions.clear();
            match c.record.kind {
                ConversationKind::Chat => {
                    if c.record.state == ConversationState::Running {
                        c.emit(ConversationEvent::TurnEnded { interrupted: true });
                        c.emit(ConversationEvent::Error(exit_reason(status)));
                    }
                    c.set_state(ConversationState::Idle);
                }
                ConversationKind::Task if live.cancelled => c.set_state(ConversationState::Cancelled),
                ConversationKind::Task => match live.outcome {
                    Some(Outcome::Questions(batch)) => {
                        c.record.pending = Some(batch.clone());
                        c.record.answers.clear();
                        c.record.waiting_since = Some(now);
                        c.record.expiry_warned = false;
                        c.emit(ConversationEvent::QuestionsAsked(batch));
                        c.set_state(ConversationState::WaitingForAnswers);
                    }
                    Some(Outcome::Done) if status.success() => c.set_state(ConversationState::Done),
                    Some(Outcome::Failed(reason)) => c.set_state(ConversationState::Failed { reason }),
                    Some(Outcome::Done) | None => {
                        c.set_state(ConversationState::Failed { reason: exit_reason(status) });
                    }
                },
            }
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

/// A Task's run is over once it has a result: close stdin so the process exits, and
/// apply the outcome when it has.
fn on_task_result(c: &mut Conversation, result: TurnResult) {
    c.emit(ConversationEvent::TurnEnded { interrupted: result.interrupted() });
    let outcome = match &result.deferred {
        Some(d) if d.name == hook::QUESTION_TOOL => Outcome::Questions(QuestionBatch::from_tool_input(&d.id, &d.input)),
        Some(d) => Outcome::Failed(format!("the Agent paused on an unexpected tool: {}", d.name)),
        None if result.is_error => Outcome::Failed(format!(
            "the Agent reported an error: {}",
            result.text.clone().unwrap_or_else(|| result.subtype.clone())
        )),
        None => Outcome::Done,
    };
    if let Some(live) = c.process.as_mut() {
        live.outcome = Some(outcome);
        live.stdin.close();
    }
}

fn exit_reason(status: ExitStatus) -> String {
    match status.code {
        Some(code) => format!("the Agent stopped unexpectedly (exit code {code})"),
        None => "the Agent was stopped by a signal".into(),
    }
}
