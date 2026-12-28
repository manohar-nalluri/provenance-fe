//! Starts the Agent, the ADR Hub MCP server and the reconciliation machinery at launch.
//!
//! The ADR Hub server (`adrhub-mcp`) runs inside the app on `127.0.0.1` unless one is already
//! listening on its port (e.g. started with `cargo run -p adrhub-mcp`), in which case that one
//! is used. Its settings come from the same environment variables (`ADRHUB_MCP_PORT`, and
//! `MONGO_URI`/`MONGO_DB` to use a MongoDB server instead of the Local DB file). Everything
//! else stays in the app's data folder on this Mac:
//!
//! - `local.db`: the Local DB, one SQLite file shaped like the hub's MongoDB collections,
//!   created at launch if it isn't there (`ADRHUB_LOCAL_DB` moves it);
//! - `conversations/`: Conversation records, so Chats and waiting Tasks survive a quit;
//! - `answers/`: Answers handed to the question hook (owner-only, removed once used);
//! - `conflict-resolver/`: the empty folder the Agent runs in when it settles a Sync conflict;
//! - `waiting/`: what each waiting Task had seen, for the changed-files notice;
//! - `initial-upload-gate.json`: which Projects' Initial Uploads are held;
//! - `acp-adapter/`: the Claude adapter the ACP Connection runs, downloaded when first used;
//! - `antigravity/`: Antigravity's settings and history when the app runs it, apart from the
//!   User's own;
//! - `experiment-log.jsonl`: how each Conversation went, without its contents, to compare the
//!   Connections (`adrhub_agent::experiment_log`); never uploaded;
//! - `developer-settings.json`: optional, written by hand. `{"connection": "acp"}` starts new
//!   Conversations over ACP instead of Headless, `{"agent": "antigravity"}` with Antigravity
//!   instead of Claude Code, always over ACP (Manohar-ADR-005). Read at launch.

use std::{
    fs, io,
    net::{Ipv4Addr, SocketAddr},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

use adrhub_agent::{
    acp::adapter::Adapter, driver::SystemDriver, records::JsonFileRecordStore, Agent, AgentConfig, AgentError, AgentKind, Connection, HookCommand,
    McpServer,
};

use crate::features::conflicts::{
    AgentConflictResolver, ChangedAdrsNotice, ConflictResolver, InitialUploadGate, LocalDbRecords, Reconciliation,
    UnavailableConflictResolver,
};

/// How often waiting Tasks are checked against Claude Code's history cleanup.
const EXPIRY_CHECK_EVERY: Duration = Duration::from_secs(60 * 60);

pub struct AgentServices {
    pub agent: Agent,
    pub gate: Arc<InitialUploadGate>,
    pub reconciliation: Arc<Reconciliation>,
    /// Settles Sync conflicts with the Agent (Sam-ADR-014).
    pub conflict_resolver: Arc<dyn ConflictResolver>,
    /// The Local DB, as the Reconciliation card reads and edits it.
    pub hub: Arc<LocalDbRecords>,
    /// Keeps the embedded ADR Hub server running, when the app started it.
    server: Option<EmbeddedServer>,
    /// The ADR Hub settings the server runs with, to start it again from the menu bar.
    config: adrhub_mcp::Config,
}

struct EmbeddedServer {
    runtime: tokio::runtime::Runtime,
    server: adrhub_mcp::RunningServer,
}

impl EmbeddedServer {
    /// Asks the server to stop and lets it finish on its own thread: open Agent connections
    /// may take a while to close, and the caller is the UI thread.
    fn stop(self) {
        self.server.shutdown();
        let EmbeddedServer { runtime, server } = self;
        let _ = thread::Builder::new().name("adrhub-mcp-stop".into()).spawn(move || {
            let _ = runtime.block_on(server.wait());
        });
    }
}

impl gpui::Global for AgentServices {}

/// Why [`AgentServices`] could not start, for screens that would use the Agent.
pub struct AgentStartFailure(pub String);

impl gpui::Global for AgentStartFailure {}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("could not prepare the app's data folder: {0}")]
    Io(#[from] io::Error),
    #[error("ADR Hub server settings: {0}")]
    Config(String),
    #[error("could not reach the Local DB: {0}")]
    LocalDb(String),
    #[error(transparent)]
    Agent(#[from] AgentError),
}

/// `~/Library/Application Support/Provenance`.
pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join("Library/Application Support/Provenance")
}

/// The developer's own switches, in `developer-settings.json`.
#[derive(Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
struct DeveloperSettings {
    /// The Agent new Conversations run.
    agent: AgentKind,
    /// The Connection new Conversations start on.
    connection: Connection,
}

impl DeveloperSettings {
    /// The defaults when there is no file, or one that cannot be read.
    fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("developer-settings.json");
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    eprintln!("provenance: could not read {}: {e}", file.display());
                }
                return Self::default();
            }
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            eprintln!("provenance: {} is ignored: {e}", file.display());
            Self::default()
        })
    }
}

impl AgentServices {
    /// Start with the ADR Hub settings from the environment.
    pub fn start(data_dir: &Path) -> Result<Self, StartError> {
        let config = adrhub_mcp::Config::from_env().map_err(|e| StartError::Config(e.to_string()))?;
        let port = config.port;
        let services = Self::start_with(data_dir, config)?;
        install_claude_hooks(port);
        Ok(services)
    }

    pub fn start_with(data_dir: &Path, config: adrhub_mcp::Config) -> Result<Self, StartError> {
        let answers = data_dir.join("answers");
        fs::create_dir_all(&answers)?;
        // Answers are the User's alone: only they can read the folder.
        fs::set_permissions(&answers, fs::Permissions::from_mode(0o700))?;

        // Opening the Local DB creates it on first launch.
        let hub = Arc::new(LocalDbRecords::open(&config.backend).map_err(StartError::LocalDb)?);
        let (url, server) = serve(config.clone())?;
        let server_config = config.clone();

        let mcp = McpServer {
            url,
            task_header: adrhub_mcp::TASK_HEADER.into(),
            project_header: adrhub_mcp::PROJECT_HEADER.into(),
            permission_prompt_tool: adrhub_mcp::PERMISSION_PROMPT_TOOL.into(),
        };
        let mut agent_config = AgentConfig::new(Arc::new(SystemDriver), mcp);
        let settings = DeveloperSettings::load(data_dir);
        agent_config.agent = settings.agent;
        agent_config.connection = settings.connection;
        agent_config.antigravity.home = data_dir.join("antigravity");
        agent_config.hub_tools = adrhub_mcp::tool_catalog().into_iter().map(|tool| tool.name).collect();
        agent_config.adapter = Arc::new(Adapter::pinned(data_dir.join("acp-adapter")));
        agent_config.experiment_log = Some(data_dir.join("experiment-log.jsonl"));
        agent_config.records = Arc::new(JsonFileRecordStore::new(data_dir.join("conversations")));
        agent_config.answers_dir = answers;
        // Enforcement Hooks in managed settings still run inside Tasks; this lets them skip.
        agent_config.task_env = Some(adrhub_mcp::claude_settings::TASK_ENV.into());
        // Over ACP a Task marks what it cannot decide instead of asking (adrhub-mcp ADR 0015).
        agent_config.acp_task_headers = vec![(adrhub_mcp::IMPORT_CONFLICTS_HEADER.into(), "1".into())];
        agent_config.hook = HookCommand { program: std::env::current_exe()?, args: vec!["agent-hook".into()] };
        agent_config.resume_notice =
            Some(Arc::new(ChangedAdrsNotice { dir: data_dir.join("waiting"), hub: hub.clone() }));
        let agent = Agent::new(agent_config)?;

        // The Initial Upload does not exist yet; this is where it will be triggered.
        let gate = Arc::new(InitialUploadGate::with_file(data_dir.join("initial-upload-gate.json"), |project| {
            eprintln!("provenance: reconciliation Done; the Initial Upload of {project} may run");
        }));
        let reconciliation = Arc::new(Reconciliation::new(agent.clone(), hub.clone(), gate.clone()));
        reconciliation.reattach();

        let conflict_resolver = conflict_resolver(&agent, data_dir);

        let ticker = agent.clone();
        thread::Builder::new().name("agent-expiry".into()).spawn(move || loop {
            thread::sleep(EXPIRY_CHECK_EVERY);
            ticker.tick();
        })?;

        Ok(Self { agent, gate, reconciliation, conflict_resolver, hub, server, config: server_config })
    }

    /// Where the ADR Hub server listens.
    pub fn server_addr(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.config.port))
    }

    /// Where the Local DB lives.
    pub fn local_db(&self) -> &adrhub_mcp::Backend {
        &self.config.backend
    }

    /// Stops the ADR Hub server the app runs (Stop in the menu bar).
    pub fn stop_server(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop();
        }
    }

    /// Starts the ADR Hub server again (Start in the menu bar), unless something already
    /// listens on its port.
    pub fn start_server(&mut self) -> Result<(), StartError> {
        if self.server.is_none() {
            let (_, server) = serve(self.config.clone())?;
            self.server = server;
        }
        Ok(())
    }

    /// Whether the app runs the ADR Hub server itself (rather than using one already running).
    pub fn runs_server(&self) -> bool {
        self.server.is_some()
    }
}

/// The Agent-backed conflict resolver; when its empty working folder cannot be created, one that
/// leaves every conflict open, so the rest of the Agent still starts.
// ADR: Sam-ADR-014
fn conflict_resolver(agent: &Agent, data_dir: &Path) -> Arc<dyn ConflictResolver> {
    let workspace = data_dir.join("conflict-resolver");
    match fs::create_dir_all(&workspace) {
        Ok(()) => Arc::new(AgentConflictResolver::new(agent.clone(), workspace)),
        Err(error) => {
            eprintln!("provenance: conflicts cannot be settled by the Agent: {error}");
            Arc::new(UnavailableConflictResolver {
                reason: format!("the Agent's working folder could not be created: {error}"),
            })
        }
    }
}

/// Puts ADR Hub's Enforcement Hooks in the User's Claude Code settings
/// (`~/.claude/settings.json`), so every Claude Code session on this Mac is covered (ADR 0011).
/// They do nothing outside Reconciled Projects. A failure only costs the hard layer, so it is
/// reported and launch goes on.
fn install_claude_hooks(port: u16) {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let settings = home.join(".claude/settings.json");
    let base = format!("http://127.0.0.1:{port}");
    if let Err(e) = adrhub_mcp::claude_settings::install_hooks(&settings, &base) {
        eprintln!("provenance: could not install the ADR Hub hooks in {}: {e}", settings.display());
    }
}

/// The ADR Hub server's URL, starting it inside the app unless its port is already taken
/// (by a server started separately), in which case that one is used.
fn serve(config: adrhub_mcp::Config) -> Result<(String, Option<EmbeddedServer>), StartError> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, config.port));
    let listener = match std::net::TcpListener::bind(addr) {
        Ok(l) => l,
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Ok((format!("http://{addr}/mcp"), None)),
        Err(e) => return Err(e.into()),
    };
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("adrhub-mcp")
        .enable_all()
        .build()?;
    let server = runtime.block_on(async {
        let listener = tokio::net::TcpListener::from_std(listener)?;
        adrhub_mcp::start(config, listener).await.map_err(|e| io::Error::other(e.to_string()))
    })?;
    let url = format!("http://{}/mcp", server.addr());
    Ok((url, Some(EmbeddedServer { runtime, server })))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn an_unusable_resolver_folder_should_not_stop_the_agent_starting() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("conflict-resolver"), "a file, not a folder").unwrap();
        let config = adrhub_mcp::Config {
            backend: adrhub_mcp::Backend::File(dir.path().join("local.db")),
            port: 0,
            git_global_config: None,
        };
        let services = AgentServices::start_with(dir.path(), config).unwrap();
        assert!(services.runs_server());
    }

    #[test]
    fn the_developer_setting_picks_the_connection_and_defaults_to_headless() {
        let dir = tempfile::tempdir().unwrap();
        let connection = || DeveloperSettings::load(dir.path()).connection;
        assert_eq!(connection(), Connection::Headless);
        for (text, expected) in [
            (r#"{"connection": "acp"}"#, Connection::Acp),
            (r#"{"connection": "headless"}"#, Connection::Headless),
            ("{}", Connection::Headless),
            (r#"{"connection": "telepathy"}"#, Connection::Headless),
            ("not json", Connection::Headless),
        ] {
            fs::write(dir.path().join("developer-settings.json"), text).unwrap();
            assert_eq!(connection(), expected, "{text}");
        }
    }

    #[test]
    fn the_developer_setting_picks_the_agent_and_defaults_to_claude_code() {
        let dir = tempfile::tempdir().unwrap();
        let settings = || DeveloperSettings::load(dir.path());
        assert_eq!(settings().agent, AgentKind::ClaudeCode);
        for (text, expected) in [
            (r#"{"agent": "antigravity"}"#, AgentKind::Antigravity),
            (r#"{"agent": "claude_code", "connection": "acp"}"#, AgentKind::ClaudeCode),
            (r#"{"agent": "hal"}"#, AgentKind::ClaudeCode),
        ] {
            fs::write(dir.path().join("developer-settings.json"), text).unwrap();
            assert_eq!(settings().agent, expected, "{text}");
        }
    }

    #[test]
    fn starting_runs_the_adr_hub_server_and_a_private_answers_folder() {
        let dir = tempfile::tempdir().unwrap();
        let local_db = dir.path().join("local.db");
        let config = adrhub_mcp::Config {
            backend: adrhub_mcp::Backend::File(local_db.clone()),
            port: 0,
            git_global_config: None,
        };
        let services = AgentServices::start_with(dir.path(), config).unwrap();
        assert!(local_db.is_file(), "the Local DB file is created at launch");
        let mode = fs::metadata(dir.path().join("answers")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(services.agent.conversations().is_empty());
        assert!(services.runs_server(), "the app started its own ADR Hub server");
    }
}
