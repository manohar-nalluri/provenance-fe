//! One Agent process and its ACP session.
//!
//! Nothing is sent to the Agent before its permission mode is confirmed as "ask": some Agents
//! start in a mode where they approve their own requests (docs/research/acp-prototype-findings.md).

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    pin::pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread,
    time::Duration,
};

use agent_client_protocol::{
    schema::ProtocolVersion,
    v1::{
        schema::{
            CancelNotification, ContentBlock, ErrorCode, HttpHeader, Implementation, InitializeRequest, McpServer,
            McpServerHttp, Meta, NewSessionRequest, PermissionOption, PermissionOptionKind, PromptRequest,
            RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse, ResumeSessionRequest,
            SelectedPermissionOutcome, SessionId, SessionModeState, SessionNotification, SessionUpdate,
            SetSessionModeRequest, StopReason, SystemPrompt, TextContent, ToolCallStatus,
        },
        ConnectionTo, Responder,
    },
    Agent, Client, Lines,
};
use futures::future::{select, Either};
use serde_json::{json, Value};

use super::boundary::{judge, Verdict};
use crate::{
    conversation::{AgentKind, PermissionRequest},
    driver::{LaunchSpec, LineReader, ProcessControl, ProcessDriver, Signal, SpawnError},
    protocol::tool_target,
};

/// The mode in which an Agent asks before anything its limits do not already allow. Claude
/// Code and Antigravity both call it this.
const ASK_MODE: &str = "default";
/// How long a process gets to stop by itself.
const GRACE: Duration = Duration::from_secs(5);

/// The ADR Hub server as offered to the Agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubServer {
    pub name: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Its tools' names, for an Agent that asks about each one.
    pub tools: Vec<String>,
}

/// Who answers a request that is neither plainly allowed nor refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undecided {
    AskUser,
    Refuse,
}

#[derive(Debug, Clone)]
pub struct SessionSpec {
    pub agent: AgentKind,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// The Project's folder; the Agent reads nothing outside it.
    pub folder: PathBuf,
    /// Where the Agent runs: the Project's folder, unless files in it could change the Agent.
    pub working_folder: PathBuf,
    /// Built-in tools the Agent may use at all, where it lets the app choose. With none, every
    /// request to use a tool is refused.
    pub tools: Vec<String>,
    pub hub: Option<HubServer>,
    /// Added to the Agent's own standing instructions.
    pub instructions: Option<String>,
    /// Instructions sent with the first message instead, for a session that began under others.
    pub preamble: Option<String>,
    pub undecided: Undecided,
    pub model: Option<String>,
    /// The Agent's own session id to continue, or `None` for a new session.
    pub resume: Option<String>,
    /// How long the Agent gets to be ready, limits confirmed.
    pub setup_limit: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// The read-only limits could not be confirmed, or stopped holding.
    Safety,
    SignedOut,
    /// The User's usage limit is reached; trying again would only fail.
    UsageLimit,
    /// The process stopped or the connection broke.
    Connection,
    /// The Agent reported an error.
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: FailureKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// The limits are confirmed; messages are now sent.
    Ready { session_id: String },
    Text(String),
    /// The Agent has started using a tool; [`SessionEvent::Tool`] may follow with its target.
    Working,
    Tool { name: String, target: Option<String> },
    PermissionRequested(PermissionRequest),
    TurnEnded { interrupted: bool },
    /// The turn, or the whole session, failed.
    Failed(Failure),
    /// The process is gone. Always the last event.
    Closed,
}

enum Command {
    Prompt(String),
    Stop,
}

/// A running session. Dropping it stops the process.
pub struct Session {
    commands: async_channel::Sender<Command>,
    /// Ends the session: with a failure, or without one when the app closes it.
    end: async_channel::Sender<Option<Failure>>,
    shared: Arc<Shared>,
}

impl Session {
    /// Starts the Agent and prepares its session on a thread of its own. Messages sent
    /// before it is ready wait for it.
    pub fn open(
        driver: &dyn ProcessDriver,
        spec: SessionSpec,
        on_event: impl Fn(SessionEvent) + Send + Sync + 'static,
    ) -> Result<Self, SpawnError> {
        let process = driver.spawn(&LaunchSpec {
            program: spec.program.clone(),
            args: spec.args.clone(),
            working_folder: spec.working_folder.clone(),
            env: spec.env.clone(),
        })?;
        let (commands, inbox) = async_channel::unbounded();
        let (end, ended) = async_channel::unbounded();
        let (setting_up, set_up) = mpsc::channel::<()>();
        let shared = Arc::new(Shared {
            on_event: Box::new(on_event),
            folder: spec.folder.clone(),
            working_folder: spec.working_folder.clone(),
            hub_tools: hub_tools(&spec),
            undecided: spec.undecided,
            toolless: spec.tools.is_empty(),
            session_id: OnceLock::new(),
            mode: Mutex::new(None),
            confirmed: AtomicBool::new(false),
            busy: AtomicBool::new(true),
            waiting: Mutex::new(Waiting::default()),
            unnamed_tools: Mutex::default(),
            end: end.clone(),
            setting_up: Mutex::new(Some(setting_up)),
        });
        let (lines, incoming) = async_channel::unbounded();
        let spawn = |name: &str, f: Box<dyn FnOnce() + Send>| {
            thread::Builder::new().name(name.into()).spawn(f).map_err(|e| SpawnError::Other(e.to_string()))
        };
        let (limit, late) = (spec.setup_limit, Arc::downgrade(&shared));
        spawn(
            "acp-setup-limit",
            Box::new(move || {
                if set_up.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout)
                    && let Some(shared) = late.upgrade()
                {
                    let _ = shared.end.try_send(Some(shared.not_ready_in_time()));
                }
            }),
        )?;
        let stdout = process.stdout;
        spawn("acp-output", Box::new(move || read_lines(stdout, &lines)))?;
        let outgoing = futures::sink::unfold(process.stdin, |mut stdin, line: String| async move {
            stdin.write_line(&line)?;
            Ok::<_, std::io::Error>(stdin)
        });
        let control = process.control;
        let run = shared.clone();
        spawn(
            "acp-session",
            Box::new(move || {
                let outcome = futures::executor::block_on(connect(&run, spec, Lines::new(outgoing, incoming), inbox, ended));
                run.setting_up.lock().unwrap().take();
                run.withdraw_requests();
                if let Err(failure) = outcome {
                    run.emit(SessionEvent::Failed(failure));
                }
                stop_process(control);
                run.emit(SessionEvent::Closed);
            }),
        )?;
        Ok(Self { commands, end, shared })
    }

    pub fn prompt(&self, text: &str) {
        let _ = self.commands.try_send(Command::Prompt(text.to_owned()));
    }

    /// Stops the current turn.
    pub fn stop(&self) {
        let _ = self.commands.try_send(Command::Stop);
    }

    /// Answers a [`SessionEvent::PermissionRequested`]. Returns whether it was still waiting.
    pub fn decide(&self, request_id: &str, allow: bool) -> bool {
        let waiting = self.shared.waiting.lock().unwrap().requests.remove(request_id);
        waiting.is_some_and(|(responder, options)| responder.respond(decision(allow, &options)).is_ok())
    }

    /// Ends the session and its process.
    pub fn close(&self) {
        let _ = self.end.try_send(None);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

type PermissionResponder = Responder<RequestPermissionResponse>;

#[derive(Default)]
struct Waiting {
    asked: usize,
    requests: HashMap<String, (PermissionResponder, Vec<PermissionOption>)>,
}

struct Shared {
    on_event: Box<dyn Fn(SessionEvent) + Send + Sync>,
    folder: PathBuf,
    working_folder: PathBuf,
    /// The exact names the ADR Hub server's tools are asked about with. They run without the
    /// User, as they do where the Agent takes the whole server as allowed.
    hub_tools: Vec<String>,
    undecided: Undecided,
    /// No tool may be used at all, not even to read inside the Project.
    toolless: bool,
    session_id: OnceLock<SessionId>,
    /// The mode the Agent last reported.
    mode: Mutex<Option<String>>,
    /// Whether the ask mode was confirmed, after which leaving it ends the session.
    confirmed: AtomicBool,
    /// Setting up or in a turn, when losing the process is a failure.
    busy: AtomicBool,
    waiting: Mutex<Waiting>,
    /// Tool calls not shown yet because their target is unknown: call id → tool name.
    unnamed_tools: Mutex<HashMap<String, String>>,
    end: async_channel::Sender<Option<Failure>>,
    /// Dropped once the session is ready or over, which stops the setup clock.
    setting_up: Mutex<Option<mpsc::Sender<()>>>,
}

impl Shared {
    fn emit(&self, event: SessionEvent) {
        (self.on_event)(event);
    }

    fn not_ready_in_time(&self) -> Failure {
        // With a session open, only the mode is left to confirm.
        if self.session_id.get().is_some() {
            return unsafe_mode("it did not confirm the mode in which it asks first");
        }
        Failure { kind: FailureKind::Connection, message: "the Agent did not get ready in time".into() }
    }

    fn is_ours(&self, session: &SessionId) -> bool {
        self.session_id.get() == Some(session)
    }

    fn in_ask_mode(&self) -> bool {
        self.mode.lock().unwrap().as_deref().is_none_or(|m| m == ASK_MODE)
    }

    fn on_mode(&self, mode: String) {
        *self.mode.lock().unwrap() = Some(mode);
        if self.confirmed.load(Ordering::SeqCst) && !self.in_ask_mode() {
            let _ = self.end.try_send(Some(unsafe_mode("the Agent left the mode in which it asks first")));
        }
    }

    fn on_update(&self, notification: SessionNotification) {
        // Subagents have sessions of their own; only this one's is shown.
        let ours = self.is_ours(&notification.session_id);
        match notification.update {
            SessionUpdate::CurrentModeUpdate(update) => self.on_mode(update.current_mode_id.to_string()),
            SessionUpdate::ConfigOptionUpdate(update) => {
                // Some Agents also report the mode as a setting.
                let options = serde_json::to_value(update.config_options).unwrap_or_default();
                let mode = options.as_array().into_iter().flatten().find(|o| o["id"] == "mode");
                if let Some(mode) = mode.and_then(|o| o["currentValue"].as_str()) {
                    self.on_mode(mode.to_owned());
                }
            }
            SessionUpdate::AgentMessageChunk(chunk) if ours => {
                if let ContentBlock::Text(text) = chunk.content {
                    self.emit(SessionEvent::Text(text.text));
                }
            }
            SessionUpdate::ToolCall(call) if ours => {
                let target = call.raw_input.as_ref().and_then(tool_target);
                let name = call.name.unwrap_or(call.title);
                match target {
                    Some(_) => self.emit(SessionEvent::Tool { name, target }),
                    // Its input may follow in an update.
                    None => {
                        self.unnamed_tools.lock().unwrap().insert(call.tool_call_id.to_string(), name);
                        self.emit(SessionEvent::Working);
                    }
                }
            }
            SessionUpdate::ToolCallUpdate(update) if ours => {
                let target = update.fields.raw_input.as_ref().and_then(tool_target);
                let ended = matches!(update.fields.status, Some(ToolCallStatus::Completed | ToolCallStatus::Failed));
                if target.is_some() || ended {
                    let name = self.unnamed_tools.lock().unwrap().remove(&update.tool_call_id.to_string());
                    if let Some(name) = name {
                        self.emit(SessionEvent::Tool { name, target });
                    }
                }
            }
            _ => {}
        }
    }

    fn on_permission_request(
        &self,
        request: RequestPermissionRequest,
        responder: PermissionResponder,
    ) -> Result<(), agent_client_protocol::Error> {
        let call = request.tool_call.fields;
        let locations: Vec<PathBuf> = call.locations.into_iter().flatten().map(|l| l.path).collect();
        let input = call.raw_input.unwrap_or(Value::Null);
        let asks_user = self.undecided == Undecided::AskUser && self.is_ours(&request.session_id);
        let hub_tool = call.name.as_ref().is_some_and(|name| self.hub_tools.contains(name));
        let verdict = if hub_tool {
            Verdict::Allow
        } else {
            judge(call.kind, &locations, &input, &self.folder, &self.working_folder)
        };
        match verdict {
            // Before the mode is confirmed nothing has been asked of the Agent.
            _ if self.toolless || !self.confirmed.load(Ordering::SeqCst) => {
                responder.respond(decision(false, &request.options))
            }
            Verdict::Allow => responder.respond(decision(true, &request.options)),
            Verdict::Ask if asks_user => {
                let id = {
                    let mut waiting = self.waiting.lock().unwrap();
                    waiting.asked += 1;
                    let id = format!("permission-{}", waiting.asked);
                    waiting.requests.insert(id.clone(), (responder, request.options));
                    id
                };
                self.emit(SessionEvent::PermissionRequested(PermissionRequest {
                    id,
                    tool: call.name.or(call.title.clone()).unwrap_or_else(|| "a tool".into()),
                    description: call.title,
                    input,
                }));
                Ok(())
            }
            Verdict::Ask | Verdict::Refuse => responder.respond(decision(false, &request.options)),
        }
    }

    fn withdraw_requests(&self) {
        let requests = std::mem::take(&mut self.waiting.lock().unwrap().requests);
        for (responder, _) in requests.into_values() {
            let _ = responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled));
        }
    }
}

/// Allows or refuses this one request. Never picks an "always" option: the Agent could save it
/// to the User's own settings.
fn decision(allow: bool, options: &[PermissionOption]) -> RequestPermissionResponse {
    let kind = if allow { PermissionOptionKind::AllowOnce } else { PermissionOptionKind::RejectOnce };
    RequestPermissionResponse::new(match options.iter().find(|o| o.kind == kind) {
        Some(option) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option.option_id.clone())),
        None => RequestPermissionOutcome::Cancelled,
    })
}

fn read_lines(mut stdout: Box<dyn LineReader>, lines: &async_channel::Sender<std::io::Result<String>>) {
    while let Ok(Some(line)) = stdout.read_line() {
        if lines.send_blocking(Ok(line)).is_err() {
            return;
        }
    }
}

/// Stops the process and waits for it, by force if it does not stop in time.
fn stop_process(control: Box<dyn ProcessControl>) {
    let control: Arc<dyn ProcessControl> = Arc::from(control);
    let _ = control.signal(Signal::Terminate);
    let (stopped, wait) = mpsc::channel::<()>();
    let force = control.clone();
    let watchdog = thread::spawn(move || {
        if wait.recv_timeout(GRACE) == Err(mpsc::RecvTimeoutError::Timeout) {
            let _ = force.signal(Signal::Kill);
        }
    });
    let _ = control.wait();
    drop(stopped);
    let _ = watchdog.join();
}

fn unsafe_mode(why: &str) -> Failure {
    Failure { kind: FailureKind::Safety, message: format!("the Agent was stopped because its read-only limits could not be relied on: {why}") }
}

fn connection_lost() -> Failure {
    Failure { kind: FailureKind::Connection, message: "the Agent stopped unexpectedly".into() }
}

fn failure(error: &agent_client_protocol::Error, cx: &ConnectionTo<Agent>) -> Failure {
    if cx.is_incoming_closed() || agent_client_protocol::is_incoming_transport_closed(error) {
        return connection_lost();
    }
    let detail = error.data.as_ref().and_then(|d| d["details"].as_str().or(d.as_str()));
    let message = match detail {
        Some(detail) => format!("{}: {detail}", error.message),
        None => error.message.clone(),
    };
    Failure { kind: failure_kind(error, &message), message }
}

/// ACP's "Quota exceeded".
const QUOTA_EXCEEDED: i64 = -32003;

/// Agents say what went wrong in the error's code, in `errorKind` (the Claude adapter), or only
/// in words.
fn failure_kind(error: &agent_client_protocol::Error, message: &str) -> FailureKind {
    let raw = serde_json::to_value(error).unwrap_or_default();
    let said = |words: &[&str]| words.iter().any(|w| message.to_lowercase().contains(w));
    match raw["data"]["errorKind"].as_str().unwrap_or_default() {
        _ if error.code == ErrorCode::AuthRequired => FailureKind::SignedOut,
        "authentication_failed" => FailureKind::SignedOut,
        "rate_limit" | "billing_error" => FailureKind::UsageLimit,
        _ if raw["code"] == QUOTA_EXCEEDED => FailureKind::UsageLimit,
        "transport_lost" | "worker_shutdown" => FailureKind::Connection,
        // The adapter outlives the Claude Code it runs, and says so in words only.
        _ if said(&["process exited unexpectedly", "session has ended", "unable to connect", "connection error"]) => {
            FailureKind::Connection
        }
        _ => FailureKind::Agent,
    }
}

/// Runs the connection until the session ends. An error is why it failed.
async fn connect(
    shared: &Arc<Shared>,
    spec: SessionSpec,
    transport: impl agent_client_protocol::ConnectTo<Client> + 'static,
    inbox: async_channel::Receiver<Command>,
    ended: async_channel::Receiver<Option<Failure>>,
) -> Result<(), Failure> {
    let (updates, requests) = (shared.clone(), shared.clone());
    let result = Client
        .v1()
        .name("provenance")
        .on_receive_notification(
            async move |notification: SessionNotification, _cx| {
                updates.on_update(notification);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, _cx| requests.on_permission_request(request, responder),
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async |cx: ConnectionTo<Agent>| {
            let session = pin!(run_session(shared, &spec, &cx, &inbox));
            let stopped = pin!(async {
                match select(pin!(ended.recv()), pin!(cx.incoming_closed())).await {
                    Either::Left((Ok(Some(failure)), _)) => Err(failure),
                    Either::Left(_) => Ok(()),
                    Either::Right(_) if shared.busy.load(Ordering::SeqCst) => Err(connection_lost()),
                    Either::Right(_) => Ok(()),
                }
            });
            // Whether the limits still hold is looked at first.
            Ok(match select(stopped, session).await {
                Either::Left((outcome, _)) | Either::Right((outcome, _)) => outcome,
            })
        })
        .await;
    result.unwrap_or_else(|_| Err(connection_lost()))
}

async fn run_session(
    shared: &Shared,
    spec: &SessionSpec,
    cx: &ConnectionTo<Agent>,
    inbox: &async_channel::Receiver<Command>,
) -> Result<(), Failure> {
    let session_id = prepare(shared, spec, cx).await?;
    shared.setting_up.lock().unwrap().take();
    shared.busy.store(false, Ordering::SeqCst);
    shared.emit(SessionEvent::Ready { session_id: session_id.to_string() });
    let mut queued = VecDeque::new();
    let mut preamble = spec.preamble.clone();
    loop {
        let text = match queued.pop_front() {
            Some(text) => text,
            None => match inbox.recv().await {
                Ok(Command::Prompt(text)) => text,
                Ok(Command::Stop) => continue,
                Err(_) => return Ok(()),
            },
        };
        shared.busy.store(true, Ordering::SeqCst);
        let prompt = PromptRequest::new(
            session_id.clone(),
            preamble.take().into_iter().chain([text]).map(|t| ContentBlock::Text(TextContent::new(t))).collect::<Vec<_>>(),
        );
        let mut turn = pin!(cx.send_request(prompt).block_task());
        let mut stopped = false;
        let result = loop {
            match select(turn.as_mut(), pin!(inbox.recv())).await {
                Either::Left((result, _)) => break result,
                Either::Right((Ok(Command::Stop), _)) => {
                    stopped = true;
                    let _ = cx.send_notification(CancelNotification::new(session_id.clone()));
                    shared.withdraw_requests();
                }
                Either::Right((Ok(Command::Prompt(text)), _)) => queued.push_back(text),
                Either::Right((Err(_), _)) => return Ok(()),
            }
        };
        shared.withdraw_requests();
        match result {
            Ok(response) => {
                shared.busy.store(false, Ordering::SeqCst);
                shared.emit(SessionEvent::TurnEnded { interrupted: stopped || response.stop_reason == StopReason::Cancelled });
            }
            Err(error) => {
                let failure = failure(&error, cx);
                if failure.kind == FailureKind::Connection {
                    return Err(failure);
                }
                shared.busy.store(false, Ordering::SeqCst);
                shared.emit(SessionEvent::Failed(failure));
            }
        }
    }
}

/// Opens or resumes the session and confirms the ask mode.
async fn prepare(shared: &Shared, spec: &SessionSpec, cx: &ConnectionTo<Agent>) -> Result<SessionId, Failure> {
    let fail = |e| failure(&e, cx);
    // No file system or terminal is offered: the default capabilities have neither.
    let hello = InitializeRequest::new(ProtocolVersion::V1)
        .client_info(Implementation::new("provenance", env!("CARGO_PKG_VERSION")));
    cx.send_request(hello).block_task().await.map_err(fail)?;

    let servers: Vec<McpServer> = spec.hub.iter().map(hub_server).collect();
    let instructions = spec
        .instructions
        .as_ref()
        .map(|text| SystemPrompt::new(vec![ContentBlock::Text(TextContent::new(text.clone()))]));
    let (session_id, modes): (SessionId, Option<SessionModeState>) = match &spec.resume {
        None => {
            let request = NewSessionRequest::new(&spec.working_folder).mcp_servers(servers).system_prompt(instructions).meta(limits(spec));
            let new = cx.send_request(request).block_task().await.map_err(fail)?;
            (new.session_id, new.modes)
        }
        Some(id) => {
            let request = ResumeSessionRequest::new(id.clone(), &spec.working_folder)
                .mcp_servers(servers)
                .system_prompt(instructions)
                .meta(limits(spec));
            let resumed = cx.send_request(request).block_task().await.map_err(fail)?;
            (id.clone().into(), resumed.modes)
        }
    };
    let _ = shared.session_id.set(session_id.clone());

    if !modes.is_some_and(|m| m.available_modes.iter().any(|mode| mode.id.to_string() == ASK_MODE)) {
        return Err(unsafe_mode("it offers no mode in which it asks first"));
    }
    cx.send_request(SetSessionModeRequest::new(session_id.clone(), ASK_MODE)).block_task().await.map_err(|e| {
        let failure = fail(e);
        if failure.kind == FailureKind::Connection { failure } else { unsafe_mode(&failure.message) }
    })?;
    shared.confirmed.store(true, Ordering::SeqCst);
    if !shared.in_ask_mode() {
        return Err(unsafe_mode("it did not change to the mode in which it asks first"));
    }
    Ok(session_id)
}

/// Antigravity asks about every tool of a server by a name made of the server's and the tool's.
/// Names are matched whole: a server called `adrhub_x` would share the beginning.
fn hub_tools(spec: &SessionSpec) -> Vec<String> {
    match (spec.agent, &spec.hub) {
        (AgentKind::Antigravity, Some(hub)) => hub.tools.iter().map(|tool| format!("mcp_{}_{tool}", hub.name)).collect(),
        _ => vec![],
    }
}

fn hub_server(hub: &HubServer) -> McpServer {
    let headers = hub.headers.iter().map(|(name, value)| HttpHeader::new(name, value)).collect();
    McpServer::Http(McpServerHttp::new(&hub.name, &hub.url).headers(headers))
}

/// The limits an Agent takes at the start of a session, beside the mode. They are not kept
/// when a session resumes, so they are sent every time.
fn limits(spec: &SessionSpec) -> Option<Meta> {
    match spec.agent {
        AgentKind::ClaudeCode => claude_limits(spec),
        AgentKind::Antigravity => {
            // Otherwise it first reads each tool's description from its settings folder, which
            // is outside the Project.
            let hub = spec.hub.as_ref()?;
            json!({"antigravity": {"eagerMcpServers": [hub.name]}}).as_object().cloned()
        }
    }
}

fn claude_limits(spec: &SessionSpec) -> Option<Meta> {
    let mut allowed = vec![];
    if spec.tools.iter().any(|t| t == "Read") {
        // `//` marks an absolute path. The rule covers Grep and Glob too.
        let mut folders = vec![spec.folder.clone()];
        folders.extend(spec.folder.canonicalize().ok().filter(|real| *real != spec.folder));
        allowed.extend(folders.iter().map(|f| format!("Read(/{}/**)", f.display())));
    }
    allowed.extend(spec.hub.iter().map(|hub| format!("mcp__{}", hub.name)));
    let mut options = json!({
        "tools": spec.tools,
        "allowedTools": allowed,
        // The User's and the Project's own settings, hooks and servers are left out.
        "settingSources": [],
        "strictMcpConfig": true,
        "allowDangerouslySkipPermissions": false,
    });
    if let Some(model) = &spec.model {
        options["model"] = json!(model);
    }
    json!({"claudeCode": {"options": options}}).as_object().cloned()
}
