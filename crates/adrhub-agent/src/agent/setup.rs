//! The permission setup each kind of Conversation is launched with.
//!
//! Neither kind gets Edit, Write or Bash: the Agent changes ADRs only through the ADR Hub
//! MCP server (Manohar-ADR-002), and a Task never touches files.

use super::*;
use crate::launch::PermissionPrompt;

/// The name the ADR Hub server is registered under for the Agent: its tools appear as
/// `mcp__adrhub__<tool>`.
const MCP_SERVER_NAME: &str = "adrhub";

impl Agent {
    /// Only the ADR Hub server; a Task's calls carry its id so its changes are logged.
    fn mcp_config(&self, task: Option<&ConversationId>) -> String {
        let server = &self.shared.config.mcp_server;
        let mut entry = json!({"type": "http", "url": server.url});
        if let Some(task) = task {
            entry["headers"] = json!({ server.task_header.as_str(): task.as_str() });
        }
        json!({"mcpServers": {MCP_SERVER_NAME: entry}}).to_string()
    }

    /// Chats: read-only repo tools and the ADR Hub tools run without asking. Anything that
    /// still needs a permission (e.g. reading outside the Project's folder) is asked
    /// for live over the control channel.
    pub(super) fn chat_setup(&self) -> PermissionSetup {
        PermissionSetup {
            tools: Some(READ_ONLY_TOOLS.iter().map(|s| s.to_string()).collect()),
            allowed_tools: allowed_tools(),
            permission_mode: "default".into(),
            settings: "{}".into(),
            mcp_config: self.mcp_config(None),
            permission_prompt: PermissionPrompt::Live,
        }
    }

    /// Tasks: read-only repo tools, the question tool and the ADR Hub tools only. Anything
    /// else is denied by the server's permission prompt tool, which headless mode also needs
    /// before it offers the question tool at all.
    pub(super) fn task_setup(&self, id: &ConversationId) -> PermissionSetup {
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
            mcp_config: self.mcp_config(Some(id)),
            permission_prompt: PermissionPrompt::McpTool(format!(
                "mcp__{MCP_SERVER_NAME}__{}",
                config.mcp_server.permission_prompt_tool
            )),
        }
    }
}

const READ_ONLY_TOOLS: &[&str] = &["Read", "Grep", "Glob"];

/// Read-only repo tools plus every tool of the ADR Hub server.
fn allowed_tools() -> Vec<String> {
    READ_ONLY_TOOLS.iter().map(|s| s.to_string()).chain([format!("mcp__{MCP_SERVER_NAME}")]).collect()
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}
