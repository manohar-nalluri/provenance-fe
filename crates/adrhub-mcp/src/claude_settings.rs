//! Installs the Enforcement Hooks (ADR 0011) in a Claude Code settings file, as the Mac app
//! does at launch. They are HTTP hooks to this server: if it is not running, Claude Code
//! treats the failed request as a non-blocking error and the call goes ahead (fail-open).

use std::{io, path::Path};

use serde_json::{Map, Value, json};

use crate::reconciliation::TASK_HEADER;

/// The environment variable a Task's `claude` process would carry its id in; outside a Task it
/// is unset and Claude Code sends the header empty, which the server ignores.
pub const TASK_ENV: &str = "ADRHUB_TASK";

/// The tools the `PreToolUse` hook looks at.
pub const PRE_TOOL_USE_MATCHER: &str = "Read|Write|Edit|MultiEdit|NotebookEdit|Bash";

/// Seconds Claude Code waits for an answer before going ahead without one.
const TIMEOUT_SECS: u64 = 10;

/// The hook entries, by event, for the server at `base_url` (e.g. `http://127.0.0.1:7419`).
/// The same JSON goes in managed settings to stop developers removing them.
pub fn hook_entries(base_url: &str) -> Value {
    let base = base_url.trim_end_matches('/');
    let var = format!("${TASK_ENV}");
    json!({
        "PreToolUse": [{
            "matcher": PRE_TOOL_USE_MATCHER,
            "hooks": [{
                "type": "http",
                "url": format!("{base}/hooks/pre-tool-use"),
                "timeout": TIMEOUT_SECS,
                "headers": { TASK_HEADER: var },
                "allowedEnvVars": [TASK_ENV],
            }],
        }],
        "SessionStart": [{
            "hooks": [{
                "type": "http",
                "url": format!("{base}/hooks/session-start"),
                "timeout": TIMEOUT_SECS,
            }],
        }],
    })
}

/// Whether a hook group is one this function installed: every hook in it is an HTTP hook to
/// an ADR Hub endpoint on this Mac, whatever its port.
fn is_ours(group: &Value) -> bool {
    let Some(hooks) = group.get("hooks").and_then(Value::as_array) else {
        return false;
    };
    !hooks.is_empty()
        && hooks.iter().all(|h| {
            h.get("type").and_then(Value::as_str) == Some("http")
                && h.get("url").and_then(Value::as_str).is_some_and(|u| {
                    let local = u.starts_with("http://127.0.0.1:") || u.starts_with("http://localhost:");
                    local
                        && (u.ends_with("/hooks/pre-tool-use") || u.ends_with("/hooks/session-start"))
                })
        })
}

/// Makes the settings file at `path` carry ADR Hub's hooks for `base_url`, replacing any it
/// installed before (for another port) and keeping everything else. Creates the file (and its
/// folder) if needed. Returns whether the file changed. A file that is not a JSON object is
/// left alone and reported as an error.
pub fn install_hooks(path: &Path, base_url: &str) -> io::Result<bool> {
    let before = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let mut settings: Map<String, Value> = match &before {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(text).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is not a JSON object: {e}", path.display()),
            )
        })?,
        _ => Map::new(),
    };
    let original = Value::Object(settings.clone());

    let hooks = settings
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(hooks) = hooks.as_object_mut() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("`hooks` in {} is not an object", path.display()),
        ));
    };
    let Value::Object(ours) = hook_entries(base_url) else {
        unreachable!("hook_entries is an object")
    };
    for (event, groups) in ours {
        let list = hooks
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(list) = list.as_array_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("`hooks.{event}` in {} is not a list", path.display()),
            ));
        };
        list.retain(|g| !is_ours(g));
        list.extend(groups.as_array().into_iter().flatten().cloned());
    }

    let updated = Value::Object(settings);
    if before.is_some() && updated == original {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(&updated).map_err(io::Error::other)?;
    std::fs::write(path, text + "\n")?;
    Ok(true)
}
