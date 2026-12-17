//! The `PreToolUse` hook that defers the Agent's Questions in a Task.
//!
//! Claude Code runs the hook as a separate process for every question tool call. The
//! hook looks for Answers the app has handed over for that tool call (a file named
//! after the tool-use id): none yet → defer, so the run ends and the process exits;
//! Answers present → allow, with the Answers (and an optional notice) supplied in place
//! of the User's reply. Confirmed against Claude Code 2.1.351 by the contract test.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The built-in question tool.
pub const QUESTION_TOOL: &str = "AskUserQuestion";

/// A User's reply to one Question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Answer {
    /// One choice's label, or free text.
    One(String),
    /// Several choice labels, for a multi-select Question.
    Many(Vec<String>),
}

/// What the app hands to the hook for one deferred question tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    /// Answers keyed by Question text, as Claude Code expects.
    pub answers: BTreeMap<String, Answer>,
    /// Extra context for the Agent, e.g. which ADRs changed while it waited.
    pub notice: Option<String>,
}

fn handoff_path(dir: &Path, tool_use_id: &str) -> PathBuf {
    let safe: String =
        tool_use_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    dir.join(format!("{safe}.json"))
}

/// Hand Answers over for the tool call `tool_use_id`. Written before the resume starts.
pub fn write_handoff(dir: &Path, tool_use_id: &str, handoff: &Handoff) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = handoff_path(dir, tool_use_id);
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec(handoff)?)?;
    fs::rename(tmp, path)
}

/// Remove the hand-over once the Agent has taken the Answers, so they don't linger on disk.
pub fn remove_handoff(dir: &Path, tool_use_id: &str) -> io::Result<()> {
    match fs::remove_file(handoff_path(dir, tool_use_id)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Read Answers handed over for `tool_use_id`, if any.
pub fn read_handoff(dir: &Path, tool_use_id: &str) -> Option<Handoff> {
    let bytes = fs::read(handoff_path(dir, tool_use_id)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Decide one hook call. `input` is the JSON Claude Code writes to the hook's stdin;
/// the return value is what the hook prints (empty means "no opinion").
pub fn decide(input: &str, answers_dir: &Path) -> String {
    let Ok(input) = serde_json::from_str::<Value>(input) else {
        return String::new();
    };
    if input["tool_name"] != QUESTION_TOOL {
        return String::new();
    }
    let tool_use_id = input["tool_use_id"].as_str().unwrap_or_default();
    let output = match read_handoff(answers_dir, tool_use_id) {
        None => json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "defer"}}),
        Some(handoff) => {
            let mut specific = json!({
                "hookEventName": "PreToolUse",
                "permissionDecision": "allow",
                "updatedInput": {
                    "questions": input["tool_input"]["questions"].clone(),
                    "answers": handoff.answers,
                },
            });
            if let Some(notice) = handoff.notice {
                specific["additionalContext"] = json!(notice);
            }
            json!({"hookSpecificOutput": specific})
        }
    };
    output.to_string()
}

/// Entry point for the hook process: `<program> --answers-dir <dir>`, input on stdin.
pub fn run_from_args(args: impl IntoIterator<Item = String>) -> io::Result<()> {
    let mut args = args.into_iter();
    let mut dir = None;
    while let Some(a) = args.next() {
        if a == "--answers-dir" {
            dir = args.next().map(PathBuf::from);
        }
    }
    let dir = dir.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing --answers-dir"))?;
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    let output = decide(&input, &dir);
    if !output.is_empty() {
        let mut out = io::stdout().lock();
        writeln!(out, "{output}")?;
    }
    Ok(())
}
