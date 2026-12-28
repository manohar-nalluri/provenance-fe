//! The permission setup each kind of Conversation is launched with.
//!
//! Neither kind gets Edit, Write or Bash: the Agent changes ADRs only through the ADR Hub
//! MCP server (Manohar-ADR-002), and a Task never touches files.

use super::*;
use std::path::Path;

use crate::launch::PermissionPrompt;

/// The name the ADR Hub server is registered under for the Agent: its tools appear as
/// `mcp__adrhub__<tool>`.
pub(super) const MCP_SERVER_NAME: &str = "adrhub";

impl Agent {
    /// Only the ADR Hub server, reached with `headers`.
    fn mcp_config(&self, headers: Value) -> String {
        let server = &self.shared.config.mcp_server;
        let mut entry = json!({"type": "http", "url": server.url});
        if headers.as_object().is_some_and(|h| !h.is_empty()) {
            entry["headers"] = headers;
        }
        json!({"mcpServers": {MCP_SERVER_NAME: entry}}).to_string()
    }

    /// Chats: read-only repo tools inside the Project's folder and the ADR Hub tools run
    /// without asking. The ADR Hub connection is pinned to the Project (adrhub-mcp ADR 0008).
    /// A request to read outside the folder is refused by the app without asking the User
    /// (the Project boundary); anything else still needing a permission is asked for live.
    pub(super) fn chat_setup(&self, project: &Project) -> PermissionSetup {
        let server = &self.shared.config.mcp_server;
        let folder = project.working_folder.display().to_string();
        PermissionSetup {
            tools: Some(READ_ONLY_TOOLS.iter().map(|s| s.to_string()).collect()),
            allowed_tools: allowed_tools(project),
            permission_mode: "default".into(),
            settings: "{}".into(),
            mcp_config: self.mcp_config(json!({ server.project_header.as_str(): folder })),
            permission_prompt: PermissionPrompt::Live,
            system_prompt: Some(chat_instructions(project)),
        }
    }

    /// Tasks: read-only repo tools, the question tool and the ADR Hub tools only. Anything
    /// else is denied by the server's permission prompt tool, which headless mode also needs
    /// before it offers the question tool at all.
    pub(super) fn task_setup(&self, id: &ConversationId, project: &Project) -> PermissionSetup {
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
            allowed_tools: allowed_tools(project),
            permission_mode: "default".into(),
            settings: settings.to_string(),
            mcp_config: self.mcp_config(json!({ config.mcp_server.task_header.as_str(): id.as_str() })),
            permission_prompt: PermissionPrompt::McpTool(format!(
                "mcp__{MCP_SERVER_NAME}__{}",
                config.mcp_server.permission_prompt_tool
            )),
            system_prompt: None,
        }
    }
}

/// A Task that can use no tool at all: no built-in tools, no MCP server, nothing pre-approved.
/// Permission requests are denied by the app (Tasks never escalate), so it can only reply.
pub(super) fn toolless_setup() -> PermissionSetup {
    PermissionSetup {
        tools: Some(vec![]),
        allowed_tools: vec![],
        permission_mode: "default".into(),
        settings: "{}".into(),
        mcp_config: json!({"mcpServers": {}}).to_string(),
        permission_prompt: PermissionPrompt::Live,
        system_prompt: None,
    }
}

pub(super) const READ_ONLY_TOOLS: &[&str] = &["Read", "Grep", "Glob"];

/// Reading inside the Project's folder plus every tool of the ADR Hub server.
///
/// A bare `Read` rule would let the Agent read any file on the Mac without asking, so the
/// rule names the folder (`//` marks an absolute path). Claude Code applies Read rules to
/// Grep and Glob too, and lets them search the working folder by default.
fn allowed_tools(project: &Project) -> Vec<String> {
    project_folders(project)
        .into_iter()
        .map(|folder| format!("Read(/{}/**)", folder.display()))
        .chain([format!("mcp__{MCP_SERVER_NAME}")])
        .collect()
}

/// The Project's folder as given and, when it differs, with symlinks resolved
/// (e.g. `/var` → `/private/var`), since Claude Code may name either.
pub(super) fn project_folders(project: &Project) -> Vec<PathBuf> {
    let given = project.working_folder.clone();
    match std::fs::canonicalize(&given) {
        Ok(real) if real != given => vec![given, real],
        _ => vec![given],
    }
}

/// Whether a request to use `tool` with `input` reaches outside the Project's folder.
/// Only file tools are judged; their relative paths are inside the working folder.
pub(super) fn outside_project(tool: &str, input: &Value, project: &Project) -> bool {
    if !READ_ONLY_TOOLS.contains(&tool) {
        return false;
    }
    let folders = project_folders(project);
    ["file_path", "path", "pattern"]
        .iter()
        .filter_map(|k| input[*k].as_str())
        .filter(|p| p.starts_with('/') || p.starts_with('~'))
        .any(|p| {
            let path = normalize(Path::new(p));
            !folders.iter().any(|f| path.starts_with(normalize(f)))
        })
}

/// `path` with `.` and `..` folded away, without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The standing instructions every Chat starts with.
pub(super) fn chat_instructions(project: &Project) -> String {
    let folder = project.working_folder.display();
    format!(
        "You are answering a developer's questions inside the ADR Hub app about one project: \
         the repository at `{folder}`. Stay inside it: never read, search or ask about files \
         outside that folder, and never discuss other projects.\n\
         - For decisions, specs and the team's vocabulary, use the `adrhub` tools. Check the \
         Concept Glossary (get_concepts) first when a question uses a domain term. Pass \
         `{folder}` as `repo_path`, or omit it.\n\
         - Cite ADR IDs and Spec IDs when an answer rests on them.\n\
         - You may record decisions, specs and Concepts through the `adrhub` tools when the \
         developer asks. You never change code: you have no tools to edit files or run \
         commands, and you must not ask for them."
    )
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}
