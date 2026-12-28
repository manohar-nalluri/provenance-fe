//! Trying again over ACP with Antigravity: see the shared file.

mod common;

const AGENT: adrhub_agent::AgentKind = adrhub_agent::AgentKind::Antigravity;

include!("shared/acp_retries.rs");
