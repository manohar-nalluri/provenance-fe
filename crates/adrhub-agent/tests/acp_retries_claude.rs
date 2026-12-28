//! Trying again over ACP with Claude Code: see the shared file.

mod common;

const AGENT: adrhub_agent::AgentKind = adrhub_agent::AgentKind::ClaudeCode;

include!("shared/acp_retries.rs");
