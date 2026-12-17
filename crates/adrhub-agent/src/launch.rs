//! The command line for one Agent process.
//!
//! Always headless stream-json in and out with partial messages. Never `--bare` (it
//! ignores the User's own sign-in). Settings and MCP config are always explicit, with
//! the User's and Project's setting files and `.mcp.json` ignored, so a cloned repo
//! cannot run its own hooks or servers through the app. Claude Code does not restore
//! any of the permission setup on resume, so it is sent again every time.

use serde::{Deserialize, Serialize};

/// Tools, rules and permission plumbing for a Conversation; stored and re-sent on resume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionSetup {
    /// Built-in tools available at all (`--tools`); `None` keeps Claude Code's default set.
    pub tools: Option<Vec<String>>,
    /// Tools that run without asking (`--allowedTools`).
    pub allowed_tools: Vec<String>,
    /// `--permission-mode`.
    pub permission_mode: String,
    /// `--settings`, as a JSON string.
    pub settings: String,
    /// `--mcp-config`, as a JSON string.
    pub mcp_config: String,
    /// Who answers permission requests (`--permission-prompt-tool`).
    pub permission_prompt: PermissionPrompt,
    /// Standing instructions added to Claude Code's own (`--append-system-prompt`).
    #[serde(default)]
    pub system_prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PermissionPrompt {
    /// The app, live over the control channel (`stdio`); for Chats.
    Live,
    /// An MCP tool, e.g. the app's deny-all tool; for Tasks.
    McpTool(String),
}

/// Whether this process starts the Conversation or picks it up again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Start,
    Resume,
}

/// Arguments for `claude`, given the Conversation id (also Claude Code's thread id).
pub fn arguments(conversation_id: &str, launch: Launch, setup: &PermissionSetup, extra: &[String]) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    ]
    .map(String::from)
    .to_vec();
    args.push(match launch {
        Launch::Start => "--session-id".into(),
        Launch::Resume => "--resume".into(),
    });
    args.push(conversation_id.into());
    if let Some(tools) = &setup.tools {
        args.push("--tools".into());
        args.push(tools.join(","));
    }
    args.push("--allowedTools".into());
    args.push(setup.allowed_tools.join(","));
    args.push("--permission-mode".into());
    args.push(setup.permission_mode.clone());
    args.push("--setting-sources".into());
    args.push(String::new());
    args.push("--settings".into());
    args.push(setup.settings.clone());
    args.push("--strict-mcp-config".into());
    args.push("--mcp-config".into());
    args.push(setup.mcp_config.clone());
    args.push("--permission-prompt-tool".into());
    args.push(match &setup.permission_prompt {
        PermissionPrompt::Live => "stdio".into(),
        PermissionPrompt::McpTool(tool) => tool.clone(),
    });
    if let Some(prompt) = &setup.system_prompt {
        args.push("--append-system-prompt".into());
        args.push(prompt.clone());
    }
    args.extend(extra.iter().cloned());
    args
}
