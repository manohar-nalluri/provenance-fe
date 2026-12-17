//! Starts the Agent and the reconciliation machinery at launch, with everything kept
//! in the app's data folder on this Mac (nothing here syncs):
//!
//! - `conversations/`: Conversation records, so Chats and waiting Tasks survive a quit;
//! - `answers/`: Answers handed to the question hook (owner-only, removed once used);
//! - `store/`: the ADR store shared with the MCP server process (a stand-in until the
//!   real local store exists);
//! - `initial-upload-gate.json`: which Projects' Initial Uploads are held.

use std::{
    fs,
    io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

use adrhub_agent::{
    driver::SystemDriver, records::JsonFileRecordStore, Agent, AgentConfig, AgentError, HookCommand, McpServerCommand,
};
use adrhub_store::FileStore;

use crate::features::conflicts::{ChangedAdrsNotice, InitialUploadGate, Reconciliation};

/// How often waiting Tasks are checked against Claude Code's history cleanup.
const EXPIRY_CHECK_EVERY: Duration = Duration::from_secs(60 * 60);

pub struct AgentServices {
    pub agent: Agent,
    pub store: Arc<FileStore>,
    pub gate: Arc<InitialUploadGate>,
    pub reconciliation: Arc<Reconciliation>,
}

impl gpui::Global for AgentServices {}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("could not prepare the app's data folder: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Agent(#[from] AgentError),
}

/// `~/Library/Application Support/Provenance`.
pub fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join("Library/Application Support/Provenance")
}

impl AgentServices {
    pub fn start(data_dir: &Path) -> Result<Self, StartError> {
        let answers = data_dir.join("answers");
        fs::create_dir_all(&answers)?;
        // Answers are the User's alone: only they can read the folder.
        fs::set_permissions(&answers, fs::Permissions::from_mode(0o700))?;
        let store_dir = data_dir.join("store");
        let app = std::env::current_exe()?;

        let store = Arc::new(FileStore::new(&store_dir));
        let mut config = AgentConfig::new(Arc::new(SystemDriver));
        config.records = Arc::new(JsonFileRecordStore::new(data_dir.join("conversations")));
        config.answers_dir = answers;
        config.mcp_server = McpServerCommand {
            program: app.clone(),
            args: vec!["agent-tools".into(), "--data-dir".into(), store_dir.display().to_string()],
        };
        config.hook = HookCommand { program: app, args: vec!["agent-hook".into()] };
        config.resume_notice = Some(Arc::new(ChangedAdrsNotice { store: store.clone(), journal: store.clone() }));
        let agent = Agent::new(config)?;

        // The Initial Upload does not exist yet; this is where it will be triggered.
        let gate = Arc::new(InitialUploadGate::with_file(data_dir.join("initial-upload-gate.json"), |project| {
            eprintln!("provenance: reconciliation Done; the Initial Upload of {project} may run");
        }));
        let reconciliation = Arc::new(Reconciliation::new(agent.clone(), store.clone(), gate.clone()));
        reconciliation.reattach();

        let ticker = agent.clone();
        thread::Builder::new().name("agent-expiry".into()).spawn(move || loop {
            thread::sleep(EXPIRY_CHECK_EVERY);
            ticker.tick();
        })?;

        Ok(Self { agent, store, gate, reconciliation })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn starting_prepares_a_private_answers_folder_and_launches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let services = AgentServices::start(dir.path()).unwrap();
        let mode = fs::metadata(dir.path().join("answers")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(services.agent.conversations().is_empty());
    }
}
