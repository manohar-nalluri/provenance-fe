//! Antigravity: the User's own `agy`, run so that neither its settings nor the Project's files
//! can widen what it may do (Manohar-ADR-005).
//!
//! Three things keep it in, each proved by `tests/acp_contract.rs`:
//! - a settings folder of the app's own: the User's "always allow" rules, hooks and servers
//!   live in another;
//! - an empty working folder: `agy` runs the hooks, plugins and servers it finds from its
//!   working folder upwards, so it is never started in the Project;
//! - an agent of the app's own that has no tool but reading a file.
//!
//! It signs itself in; the app never reads its sign-in.

use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

use crate::{
    driver::{ProcessDriver, SpawnError},
    installation::Installation,
    AgentError,
};

/// The oldest `agy` the app runs: the first the contract test passed with. It updates itself,
/// so newer ones are accepted; run that test again when it has. Before 1.6.1 several at once
/// could sign the User out.
pub const MINIMUM_VERSION: &str = "1.6.4";

/// Asks before everything, also what an "allow" rule covers.
const SETTINGS: &str = r#"{"toolPermission": "strict"}"#;

/// The User's `agy` and the folder the app keeps for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Antigravity {
    pub program: PathBuf,
    /// Its settings and history, apart from the User's own in `~/.gemini`.
    pub home: PathBuf,
}

/// How to start `agy` for one Conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub args: Vec<String>,
    pub working_folder: PathBuf,
}

impl Antigravity {
    /// Check that it is installed, new enough and signed in.
    pub fn check(&self, driver: &dyn ProcessDriver) -> Result<Installation, AgentError> {
        let fail = |e: SpawnError| match e {
            SpawnError::NotFound(_) => AgentError::AntigravityNotInstalled,
            SpawnError::Other(why) => AgentError::AntigravityInstallation(why),
        };
        let out = driver.run(&self.program, &["--version"]).map_err(fail)?;
        let installation = Installation::parse(&out.stdout).ok_or_else(|| {
            AgentError::AntigravityInstallation(format!("unrecognised version output: {}", out.stdout.trim()))
        })?;
        if !installation.is_at_least(MINIMUM_VERSION) {
            return Err(AgentError::AntigravityTooOld { found: installation.version, minimum: MINIMUM_VERSION.into() });
        }
        if !driver.run(&self.program, &["login", "--status"]).map_err(fail)?.status.success() {
            return Err(AgentError::AntigravitySignedOut);
        }
        Ok(installation)
    }

    /// Writes the app's settings afresh and an agent that follows `instructions`, and may read
    /// files only if `reads`. A resumed session keeps the agent it began with.
    pub fn prepare(&self, instructions: &str, reads: bool) -> io::Result<Start> {
        let working_folder = self.home.join("empty");
        // Its history holds the User's Conversations.
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.home)?;
        fs::set_permissions(&self.home, fs::Permissions::from_mode(0o700))?;
        // `agy` looks no further up than the root of a repository, and an empty `.git` folder is
        // not one: a home folder kept in Git would be searched.
        for folder in ["objects", "refs"] {
            fs::create_dir_all(working_folder.join(".git").join(folder))?;
        }
        replace(&working_folder.join(".git/HEAD"), "ref: refs/heads/main\n")?;
        if let Some(name) = unexpected(&working_folder)? {
            return Err(io::Error::other(format!("{} should be empty but holds {name}", working_folder.display())));
        }
        replace(&self.home.join("antigravity-cli/settings.json"), SETTINGS)?;

        let tools = if reads { "read_file" } else { "" };
        // Named after its contents: Conversations with other instructions run beside this one.
        let digest = Sha256::digest(format!("{tools}\n{instructions}").as_bytes());
        let id: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        let name = format!("provenance-{id}");
        let definition = format!(
            "---\nname: {name}\ndescription: Reads one project without changing it\nmainAgent: true\nsubagent: false\n\
             inheritMcp: true\nexcludeDefaultComponents: true\ntools: [{tools}]\n---\n# Instructions\n{instructions}\n"
        );
        replace(&self.home.join("config/agents").join(&name).join("agent.md"), &definition)?;
        Ok(Start {
            args: vec![
                "acp".into(),
                "--sandbox".into(),
                "--gemini-dir".into(),
                self.home.display().to_string(),
                "--agent".into(),
                name,
            ],
            working_folder,
        })
    }
}

/// Anything in the working folder that should not be there. Finder may leave its own file.
fn unexpected(folder: &Path) -> io::Result<Option<String>> {
    for entry in fs::read_dir(folder)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name != ".git" && name != ".DS_Store" {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Writes `file` in one step: another Conversation's `agy` may be reading it.
fn replace(file: &Path, text: &str) -> io::Result<()> {
    let folder = file.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let draft = folder.join(format!(".{}", uuid::Uuid::new_v4()));
    fs::write(&draft, text)?;
    fs::rename(draft, file)
}
