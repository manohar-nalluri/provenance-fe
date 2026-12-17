//! Installing the Enforcement Hooks in Claude Code's user settings (ADR 0011), as the Mac app
//! does at launch.

use adrhub_mcp::claude_settings::install_hooks;
use serde_json::{Value, json};

const BASE: &str = "http://127.0.0.1:7419";

fn read(path: &std::path::Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// The hook entries of `event` whose URL is ADR Hub's.
fn ours(settings: &Value, event: &str) -> Vec<Value> {
    settings["hooks"][event]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|g| {
            g["hooks"].as_array().into_iter().flatten().any(|h| {
                h["url"].as_str().is_some_and(|u| u.contains("/hooks/"))
            })
        })
        .cloned()
        .collect()
}

#[test]
fn installing_into_a_missing_file_adds_both_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(".claude/settings.json");

    assert!(install_hooks(&path, BASE).unwrap(), "reports a change");

    let settings = read(&path);
    let pre = ours(&settings, "PreToolUse");
    assert_eq!(pre.len(), 1, "{settings}");
    assert_eq!(pre[0]["matcher"], "Read|Write|Edit|MultiEdit|NotebookEdit|Bash");
    let hook = &pre[0]["hooks"][0];
    assert_eq!(hook["type"], "http");
    assert_eq!(hook["url"], format!("{BASE}/hooks/pre-tool-use"));
    assert_eq!(hook["headers"]["x-adrhub-task"], "$ADRHUB_TASK");
    assert_eq!(hook["allowedEnvVars"], json!(["ADRHUB_TASK"]));
    let start = ours(&settings, "SessionStart");
    assert_eq!(start.len(), 1, "{settings}");
    assert_eq!(start[0]["hooks"][0]["url"], format!("{BASE}/hooks/session-start"));
}

#[test]
fn the_users_own_settings_and_hooks_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let theirs = json!({
        "model": "opus",
        "hooks": {
            "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "lint.sh"}]}]
        }
    });
    std::fs::write(&path, theirs.to_string()).unwrap();

    install_hooks(&path, BASE).unwrap();

    let settings = read(&path);
    assert_eq!(settings["model"], "opus");
    let pre = settings["hooks"]["PreToolUse"].as_array().unwrap();
    assert_eq!(pre.len(), 2, "{settings}");
    assert_eq!(pre[0], theirs["hooks"]["PreToolUse"][0]);
}

#[test]
fn installing_twice_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    install_hooks(&path, BASE).unwrap();
    let first = std::fs::read_to_string(&path).unwrap();

    assert!(!install_hooks(&path, BASE).unwrap(), "no change the second time");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
}

#[test]
fn a_new_port_replaces_the_old_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    install_hooks(&path, "http://127.0.0.1:7000").unwrap();

    install_hooks(&path, BASE).unwrap();

    let settings = read(&path);
    for event in ["PreToolUse", "SessionStart"] {
        let entries = ours(&settings, event);
        assert_eq!(entries.len(), 1, "{settings}");
        let url = entries[0]["hooks"][0]["url"].as_str().unwrap();
        assert!(url.starts_with(BASE), "{url}");
    }
}

#[test]
fn a_settings_file_that_is_not_json_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "{ not json").unwrap();

    assert!(install_hooks(&path, BASE).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
}
