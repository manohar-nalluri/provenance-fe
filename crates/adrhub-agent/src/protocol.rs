//! Reading and writing Claude Code's stream-json lines (shapes confirmed by the
//! contract test; see `docs/research/claude-agent-contract-findings.md`).

use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Incoming {
    TextDelta(String),
    ToolUse { name: String, input: Value },
    PermissionRequest { request_id: String, tool_name: String, description: Option<String>, input: Value },
    Result(TurnResult),
    Ignored,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TurnResult {
    pub subtype: String,
    pub is_error: bool,
    pub stop_reason: Option<String>,
    pub terminal_reason: Option<String>,
    pub text: Option<String>,
    pub deferred: Option<DeferredToolUse>,
}

impl TurnResult {
    pub fn interrupted(&self) -> bool {
        self.terminal_reason.as_deref() == Some("aborted_streaming")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DeferredToolUse {
    pub id: String,
    pub name: String,
    pub input: Value,
}

fn string(v: &Value) -> Option<String> {
    v.as_str().map(String::from)
}

/// Parse one stdout line. Lines the app does not use come back as [`Incoming::Ignored`];
/// an assistant message may carry several tool uses, so this returns a list.
pub(crate) fn parse(line: &str) -> Vec<Incoming> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![];
    };
    match v["type"].as_str() {
        Some("stream_event") => {
            let delta = &v["event"]["delta"];
            if v["event"]["type"] == "content_block_delta" && delta["type"] == "text_delta" {
                return vec![Incoming::TextDelta(string(&delta["text"]).unwrap_or_default())];
            }
            vec![Incoming::Ignored]
        }
        // Subagent messages carry a parent tool-use id; only the main thread is shown.
        Some("assistant") if v["parent_tool_use_id"].is_null() => v["message"]["content"]
            .as_array()
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|b| b["type"] == "tool_use")
                    .map(|b| Incoming::ToolUse {
                        name: string(&b["name"]).unwrap_or_default(),
                        input: b["input"].clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        Some("control_request") if v["request"]["subtype"] == "can_use_tool" => {
            let r = &v["request"];
            vec![Incoming::PermissionRequest {
                request_id: string(&v["request_id"]).unwrap_or_default(),
                tool_name: string(&r["tool_name"]).unwrap_or_default(),
                description: string(&r["description"]),
                input: r["input"].clone(),
            }]
        }
        Some("result") => {
            let d = &v["deferred_tool_use"];
            vec![Incoming::Result(TurnResult {
                subtype: string(&v["subtype"]).unwrap_or_default(),
                is_error: v["is_error"].as_bool().unwrap_or(false),
                stop_reason: string(&v["stop_reason"]),
                terminal_reason: string(&v["terminal_reason"]),
                text: string(&v["result"]),
                deferred: d.is_object().then(|| DeferredToolUse {
                    id: string(&d["id"]).unwrap_or_default(),
                    name: string(&d["name"]).unwrap_or_default(),
                    input: d["input"].clone(),
                }),
            })]
        }
        _ => vec![Incoming::Ignored],
    }
}

pub(crate) fn user_message(text: &str) -> String {
    json!({"type": "user", "message": {"role": "user", "content": text}, "parent_tool_use_id": null}).to_string()
}

pub(crate) fn interrupt_request(request_id: &str) -> String {
    json!({"type": "control_request", "request_id": request_id, "request": {"subtype": "interrupt"}}).to_string()
}

pub(crate) fn permission_reply(request_id: &str, allow: bool, input: &Value) -> String {
    let decision = if allow {
        json!({"behavior": "allow", "updatedInput": input})
    } else {
        json!({"behavior": "deny", "message": "The User denied this action."})
    };
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id, "response": decision}})
        .to_string()
}

/// Why a Chat's request to read outside its Project's folder was refused.
pub(crate) const OUTSIDE_PROJECT: &str =
    "Refused: this Chat can only read files inside its Project's folder. Do not try other paths outside it.";

/// A denial the app makes on its own, with the reason the Agent is told.
pub(crate) fn permission_refusal(request_id: &str, message: &str) -> String {
    json!({"type": "control_response", "response": {"subtype": "success", "request_id": request_id,
        "response": {"behavior": "deny", "message": message}}})
    .to_string()
}

/// A short description of what a tool call is aimed at, e.g. a file path or a pattern.
pub(crate) fn tool_target(input: &Value) -> Option<String> {
    if let (Some(origin), Some(id)) = (input["origin"].as_str(), input["id"].as_str()) {
        return Some(format!("{origin} {id}"));
    }
    ["file_path", "path", "Path", "pattern", "command", "url", "query", "id"]
        .iter()
        .find_map(|k| input[*k].as_str())
        .map(|s| {
            let mut short: String = s.chars().take(80).collect();
            if s.chars().count() > 80 {
                short.push('…');
            }
            short
        })
}
