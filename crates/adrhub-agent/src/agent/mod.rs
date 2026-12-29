//! The Agent's operations and the per-Conversation event streams.

mod acp;
mod headless;
mod link;
mod process;
mod retry;
mod setup;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};

use crate::{
    acp::{
        adapter::{self, Adapter, Progress},
        antigravity::Antigravity,
        FailureKind,
    },
    experiment_log::{ErrorType, ExperimentLog, Outcome, Stats},
    conversation::{
        AccessLevel, AgentChoice, AgentKind, Connection, ConversationEvent, ConversationId, ConversationKind, ConversationState,
        Project, QuestionBatch,
    },
    driver::{LaunchSpec, ProcessDriver},
    hook::{self, Answer, Handoff},
    installation::{self, Installation},
    launch::{self, Launch, PermissionSetup},
    records::{ConversationRecord, InMemoryRecordStore, RecordStore},
    AgentError,
};
use link::{Link, TurnOutcome};

/// One Conversation's event stream.
pub type Events = async_channel::Receiver<ConversationEvent>;

/// The ADR Hub MCP server the Agent uses, reached over Streamable HTTP. One server serves
/// every Conversation; each call names its Project by repo path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServer {
    pub url: String,
    /// The header a Task's calls carry with its Conversation id, for its change log.
    pub task_header: String,
    /// The header a Chat's calls carry with its Project's folder, pinning the connection to
    /// that Project (adrhub-mcp ADR 0008).
    pub project_header: String,
    /// The server's permission prompt tool (its tool name, e.g. `permission_prompt`).
    pub permission_prompt_tool: String,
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
    /// The Task has just started waiting for Answers (e.g. to remember what it saw).
    fn waiting(&self, _task: &ConversationId, _project: &Project) {}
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
    /// The Agent new Conversations run at first; see [`Agent::choose`]. Existing ones keep their
    /// own.
    pub agent: AgentKind,
    /// The Connection new Conversations start on. Existing ones stay on their own. Antigravity
    /// is always reached over ACP.
    pub connection: Connection,
    pub driver: Arc<dyn ProcessDriver>,
    /// The `claude` executable.
    pub program: PathBuf,
    /// What the ACP Connection runs `program` through; downloaded when first used.
    pub adapter: Arc<Adapter>,
    pub antigravity: Antigravity,
    pub mcp_server: McpServer,
    pub hook: HookCommand,
    /// Where Answers are handed to the hook, one file per deferred question call.
    pub answers_dir: PathBuf,
    /// Appended to every Headless launch (e.g. `--model`).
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
    /// An environment variable a Task's process carries its Conversation id in, so hooks it
    /// runs can tell it is one of the app's Tasks (e.g. `ADRHUB_TASK`). Chats never get it.
    pub task_env: Option<String>,
    /// More headers for the ADR Hub calls of a Task over ACP, which cannot ask Questions.
    pub acp_task_headers: Vec<(String, String)>,
    /// The ADR Hub server's tools, which Antigravity asks about one by one.
    pub hub_tools: Vec<String>,
    /// How long to wait before each new try after an ACP connection broke off. There are as
    /// many tries as waits.
    pub retry_waits: Vec<Duration>,
    /// Where to log how each Conversation went (see [`crate::experiment_log`]), if anywhere.
    pub experiment_log: Option<PathBuf>,
}

impl AgentConfig {
    /// Defaults: the app's own binary runs the hook (`agent-hook`).
    pub fn new(driver: Arc<dyn ProcessDriver>, mcp_server: McpServer) -> Self {
        let app = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("provenance"));
        Self {
            agent: AgentKind::default(),
            connection: Connection::default(),
            driver,
            program: installation::default_program(),
            adapter: Arc::new(Adapter::pinned(std::env::temp_dir().join("provenance-acp-adapter"))),
            antigravity: Antigravity {
                program: installation::default_antigravity(),
                home: std::env::temp_dir().join("provenance-antigravity"),
            },
            mcp_server,
            hook: HookCommand { program: app, args: vec!["agent-hook".into()] },
            answers_dir: std::env::temp_dir().join("provenance-answers"),
            extra_args: vec![],
            records: Arc::new(InMemoryRecordStore::new()),
            clock: Arc::new(SystemClock),
            history_kept_for: Duration::from_secs(30 * DAY),
            expiry_warning: Duration::from_secs(5 * DAY),
            resume_notice: None,
            task_env: None,
            acp_task_headers: vec![],
            hub_tools: vec![],
            experiment_log: None,
            retry_waits: [5, 30, 120].map(Duration::from_secs).to_vec(),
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
    /// Set on a handle from [`Agent::pinned`].
    pinned: Option<AgentChoice>,
}

struct Shared {
    config: AgentConfig,
    choice: Mutex<AgentChoice>,
    claude: OnceLock<Installation>,
    antigravity: OnceLock<Installation>,
    log: Option<ExperimentLog>,
    conversations: Mutex<HashMap<ConversationId, Conversation>>,
}

struct Conversation {
    record: ConversationRecord,
    records: Arc<dyn RecordStore>,
    process: Option<Live>,
    next_generation: u64,
    subscribers: Vec<async_channel::Sender<ConversationEvent>>,
    turn: Turn,
    /// The try that is due after a wait; anything else that happens meanwhile clears it.
    retry_due: Option<u64>,
    clock: Arc<dyn Clock>,
    /// When the Agent started working, while it does.
    working_since: Option<SystemTime>,
    log: Option<ExperimentLog>,
}

/// The turn the Agent is taking, as far as needed to try it again.
#[derive(Default)]
struct Turn {
    prompt: String,
    /// Whether the Agent has said or done anything in it.
    replied: bool,
    /// The User stopped it, so it is never tried again.
    stopped: bool,
    retries: usize,
}

impl Turn {
    fn new(prompt: &str) -> Self {
        Self { prompt: prompt.to_owned(), ..Self::default() }
    }
}

struct Live {
    generation: u64,
    link: Box<dyn Link>,
    /// The Answers hand-over this run consumes; removed when it exits.
    handoff: Option<String>,
    /// How a Task's run ended, decided from its result and applied once it exits.
    outcome: Option<TurnOutcome>,
    cancelled: bool,
    /// Whether an ACP session is open; before that nothing has been sent to the Agent.
    ready: bool,
    /// The Agent's own id for its session, kept once it has done something in it: a session
    /// without a message may not be there to resume.
    session: Option<String>,
}

impl Conversation {
    fn new(record: ConversationRecord, config: &AgentConfig, log: Option<ExperimentLog>) -> Self {
        let clock = config.clock.clone();
        let working_since = (record.state == ConversationState::Running).then(|| clock.now());
        Self { record, records: config.records.clone(), clock, working_since, log, process: None, next_generation: 0, subscribers: vec![], turn: Turn::default(), retry_due: None }
    }

    fn emit(&mut self, event: ConversationEvent) {
        self.subscribers.retain(|s| s.try_send(event.clone()).is_ok());
    }

    fn set_state(&mut self, state: ConversationState) {
        if self.record.state != state {
            self.record.state = state.clone();
            let working = state == ConversationState::Running;
            let now = self.clock.now();
            let worked = std::mem::replace(&mut self.working_since, working.then_some(now));
            let ended = if self.is_task() { Outcome::of_task(&state) } else { None };
            if let Some(stats) = &mut self.record.stats {
                let worked = worked.and_then(|since| now.duration_since(since).ok()).unwrap_or_default();
                stats.worked_ms += worked.as_millis() as u64;
                stats.ended = ended.or(stats.ended);
            }
            self.save();
            self.emit(ConversationEvent::StateChanged(state));
        }
    }

    /// Notes for the experiment log that a turn failed.
    fn failed(&mut self, error: ErrorType) {
        if let Some(stats) = &mut self.record.stats {
            stats.error = Some(error);
        }
    }

    fn save(&mut self) {
        if let Some(log) = &self.log {
            log.note(&self.record);
        }
        if let Err(e) = self.records.save(&self.record) {
            self.emit(ConversationEvent::Error(format!("could not save the Conversation: {e}")));
        }
    }

    fn link(&mut self) -> Result<&mut dyn Link, AgentError> {
        match self.process.as_mut() {
            Some(live) => Ok(live.link.as_mut()),
            None => Err(AgentError::Io("the Agent is not running".into())),
        }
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
        let log = config.experiment_log.clone().and_then(ExperimentLog::open);
        let mut conversations = HashMap::new();
        for mut record in config.records.load_all().map_err(|e| AgentError::Store(e.to_string()))? {
            if record.state == ConversationState::Running {
                record.state = match record.kind {
                    ConversationKind::Chat => ConversationState::Idle,
                    ConversationKind::Task => {
                        if let Some(stats) = &mut record.stats {
                            stats.error = Some(ErrorType::AppQuit);
                            stats.ended = Some(Outcome::Failed);
                        }
                        ConversationState::Failed { reason: "the app quit while this Task was running".into() }
                    }
                };
                config.records.save(&record).map_err(|e| AgentError::Store(e.to_string()))?;
            }
            if let Some(log) = &log {
                log.note(&record);
            }
            conversations.insert(record.id.clone(), Conversation::new(record, &config, log.clone()));
        }
        let choice = Mutex::new(AgentChoice { agent: config.agent, connection: config.connection });
        let agent = Self {
            pinned: None,
            shared: Arc::new(Shared { choice, config, log, claude: OnceLock::new(), antigravity: OnceLock::new(), conversations: Mutex::new(conversations) }),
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

    /// The Connection new Conversations start on.
    pub fn connection(&self) -> Connection {
        self.choice().effective_connection()
    }

    /// What new Conversations run on.
    pub fn choice(&self) -> AgentChoice {
        self.pinned.unwrap_or_else(|| *self.shared.choice.lock().unwrap())
    }

    /// Makes new Conversations run on `choice`. Existing ones keep their Agent and Connection.
    pub fn choose(&self, choice: AgentChoice) {
        *self.shared.choice.lock().unwrap() = choice;
    }

    /// A handle that stays on today's choice, for steps that belong together.
    pub fn pinned(&self) -> Self {
        Self { shared: self.shared.clone(), pinned: Some(self.choice()) }
    }

    /// The Agent new Conversations run.
    pub fn agent_kind(&self) -> AgentKind {
        self.choice().agent
    }

    /// Looks at `agent` on this Mac now, whatever an earlier check found.
    pub fn inspect(&self, agent: AgentKind) -> Result<Installation, AgentError> {
        let config = &self.shared.config;
        match agent {
            AgentKind::ClaudeCode => {
                installation::check(config.driver.as_ref(), &config.program, installation::MINIMUM_VERSION)
            }
            AgentKind::Antigravity => config.antigravity.check(config.driver.as_ref()),
        }
    }

    /// Check that the Agent is installed, new enough for new Conversations and signed in.
    /// Runs before the first one starts; call it earlier to report problems up front.
    pub fn check_installation(&self) -> Result<Installation, AgentError> {
        self.check_installation_for(self.agent_kind(), self.connection())
    }

    fn check_installation_for(&self, agent: AgentKind, connection: Connection) -> Result<Installation, AgentError> {
        if agent == AgentKind::Antigravity {
            if let Some(i) = self.shared.antigravity.get() {
                return Ok(i.clone());
            }
            let found = self.shared.config.antigravity.check(self.shared.config.driver.as_ref())?;
            return Ok(self.shared.antigravity.get_or_init(|| found).clone());
        }
        let minimum = match connection {
            Connection::Headless => installation::MINIMUM_VERSION,
            Connection::Acp => adapter::MINIMUM_CLAUDE,
        };
        if let Some(i) = self.shared.claude.get() {
            i.require(minimum)?;
            return Ok(i.clone());
        }
        let found = installation::check(self.shared.config.driver.as_ref(), &self.shared.config.program, minimum)?;
        Ok(self.shared.claude.get_or_init(|| found).clone())
    }

    /// Get ready to run a new Conversation, or `conversation` if it is on ACP (one on Headless
    /// needs nothing): check its Agent and, for Claude Code over ACP, install the adapter, which
    /// can take minutes the first time. Starting does this by itself; call it first to show
    /// progress.
    pub fn prepare(
        &self,
        conversation: Option<&ConversationId>,
        on_progress: &dyn Fn(Progress),
    ) -> Result<(), AgentError> {
        let (agent, connection) = match conversation.and_then(|id| self.conversation(id)) {
            Some(record) if record.connection == Connection::Headless => return Ok(()),
            Some(record) => (record.agent, record.connection),
            None => (self.agent_kind(), self.connection()),
        };
        self.check_installation_for(agent, connection)?;
        if (agent, connection) == (AgentKind::ClaudeCode, Connection::Acp) {
            self.shared.config.adapter.install(on_progress)?;
        }
        Ok(())
    }

    /// Start a Chat in `project`; the Agent waits for the first message.
    pub fn start_chat(&self, project: Project) -> Result<Started, AgentError> {
        let this = self.pinned();
        this.prepare(None, &|_| {})?;
        let id = ConversationId::new();
        let setup = self.chat_setup(&project);
        let mut conversations = self.shared.conversations.lock().unwrap();
        this.start(&mut conversations, id, ConversationKind::Chat, project, setup, None)
    }

    /// Start a Task in `project` working towards `goal`, with nobody watching.
    pub fn start_task(&self, project: Project, goal: &str) -> Result<Started, AgentError> {
        let this = self.pinned();
        this.prepare(None, &|_| {})?;
        let id = ConversationId::new();
        let setup = self.task_setup(&id, &project);
        let mut conversations = self.shared.conversations.lock().unwrap();
        // Two Tasks in one Project could overwrite each other's ADR changes.
        if conversations.values().any(|c| c.is_task() && c.record.project.id == project.id && !c.record.state.is_final()) {
            return Err(AgentError::TaskAlreadyRunning);
        }
        this.start(&mut conversations, id, ConversationKind::Task, project, setup, Some(goal))
    }

    /// Start a Task that can use no tool and reach no MCP server: it can only reply with text.
    /// Otherwise like [`Agent::start_task`].
    pub fn start_toolless_task(&self, project: Project, goal: &str) -> Result<Started, AgentError> {
        let this = self.pinned();
        this.prepare(None, &|_| {})?;
        let id = ConversationId::new();
        let mut conversations = self.shared.conversations.lock().unwrap();
        if conversations.values().any(|c| c.is_task() && c.record.project.id == project.id && !c.record.state.is_final()) {
            return Err(AgentError::TaskAlreadyRunning);
        }
        this.start(&mut conversations, id, ConversationKind::Task, project, setup::toolless_setup(), Some(goal))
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
            started_as: kind,
            agent: self.agent_kind(),
            connection: self.connection(),
            access_level: AccessLevel::ReadOnly,
            agent_session: None,
            toolless: setup.tools.as_ref().is_some_and(Vec::is_empty),
            stats: Some(Stats { started_at: unix_seconds(self.shared.config.clock.now()), ..Stats::default() }),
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
        let mut conversation = Conversation::new(record, &self.shared.config, self.shared.log.clone());
        let events = conversation.subscribe();
        self.spawn(&mut conversation, Launch::Start)?;
        if let Some(goal) = goal {
            conversation.turn = Turn::new(goal);
            if let Err(e) = conversation.link()?.prompt(goal) {
                // Never leave a process running for a Conversation that was not created.
                if let Some(mut live) = conversation.process.take() {
                    let _ = live.link.terminate();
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
        if self.conversation(id).is_some_and(|record| record.connection == Connection::Acp) {
            // Before taking the lock: a new version of the app may need a new adapter.
            self.prepare(Some(id), &|_| {})?;
        }
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        if conversation.is_task() {
            match conversation.record.state {
                ConversationState::Expired => return Err(AgentError::Expired),
                ref s if !s.is_final() => return Err(AgentError::TaskInProgress),
                _ => {
                    conversation.record.kind = ConversationKind::Chat;
                    conversation.set_state(ConversationState::Idle);
                }
            }
        }
        if conversation.process.is_none() {
            // Always resume a Chat with today's setup, so a Chat saved under an older one
            // (e.g. before the Project boundary) never runs with wider access.
            conversation.record.setup = self.chat_setup(&conversation.record.project);
            conversation.save();
            self.spawn(conversation, Launch::Resume)?;
        }
        conversation.retry_due = None;
        conversation.turn = Turn::new(text);
        conversation.link()?.prompt(text)?;
        conversation.set_state(ConversationState::Running);
        Ok(())
    }

    /// Stop the Agent's current turn; the Conversation stays usable.
    pub fn interrupt(&self, id: &ConversationId) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        let opening = conversation.record.connection == Connection::Acp
            && conversation.process.as_ref().is_some_and(|live| !live.ready);
        let running = conversation.record.state == ConversationState::Running;
        // Nothing has been sent yet, or the next try is still due: there is no turn to stop.
        if !conversation.is_task() && running && (opening || conversation.retry_due.is_some()) {
            conversation.retry_due = None;
            conversation.process = None;
            conversation.emit(ConversationEvent::TurnEnded { interrupted: true });
            conversation.set_state(ConversationState::Idle);
        }
        if conversation.process.is_none() || conversation.record.state != ConversationState::Running {
            return Ok(());
        }
        conversation.turn.stopped = true;
        conversation.link()?.interrupt()
    }

    /// Approve or deny a Chat's [`ConversationEvent::PermissionRequested`].
    pub fn decide_permission(&self, id: &ConversationId, request_id: &str, allow: bool) -> Result<(), AgentError> {
        let mut conversations = self.shared.conversations.lock().unwrap();
        let conversation = conversations.get_mut(id).ok_or(AgentError::UnknownConversation)?;
        // A request ends with the process that made it.
        let live = conversation.process.as_mut().ok_or(AgentError::UnknownPermissionRequest)?;
        live.link.decide(request_id, allow)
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
        if let Some(live) = conversation.process.as_mut() {
            live.handoff = Some(batch.tool_use_id.clone());
        }
        conversation.record.pending = None;
        conversation.record.answers.clear();
        conversation.record.waiting_since = None;
        conversation.record.expiry_warned = false;
        conversation.set_state(ConversationState::Running);
        // No prompt: a prompt would be answered instead of the deferred question call.
        if let Some(live) = conversation.process.as_mut() {
            live.link.finish();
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
                live.link.terminate()?;
            }
            None => {
                conversation.retry_due = None;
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
}

const DAY: u64 = 24 * 60 * 60;

fn unix_seconds(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
