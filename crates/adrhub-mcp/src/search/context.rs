//! Contextual Retrieval (Anthropic, 2024): before a Section is indexed, a model reads the
//! whole Decision Record and writes one or two sentences placing the Section in it. The
//! Context is indexed with the Section, for both BM25 and embeddings, so a Section like
//! "Retry at most three times" is found by what it is about, not only by its own words.
//!
//! Contexts are written by Claude Code run headless (`claude -p`), the program the Mac app
//! already uses, so no API key is needed. It runs with no tools, no settings (so no hooks),
//! no MCP servers and no saved session, from a scratch folder.

use std::{collections::HashMap, path::PathBuf, process::Stdio, time::Duration};

use futures_util::future::BoxFuture;
use tokio::io::AsyncWriteExt;

use super::chunk::Section;
use crate::{render, store::AdrDoc};

/// How long one record's Contexts may take before the attempt is given up.
const TIMEOUT: Duration = Duration::from_secs(180);
/// The longest Context kept, in characters.
const MAX_CONTEXT_CHARS: usize = 600;

/// Writes Contexts.
pub(crate) trait Contextualizer: Send + Sync {
    /// A Context for each of `sections` of `adr`, by Section key. Sections it has none for
    /// are left out.
    fn contexts<'a>(
        &'a self,
        adr: &'a AdrDoc,
        sections: &'a [Section],
    ) -> BoxFuture<'a, Result<HashMap<String, String>, String>>;
}

/// How Contexts are written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextChoice {
    /// By `claude -p` with this model (e.g. `claude-opus-5-5`, or `haiku` for speed).
    ClaudeCli { program: PathBuf, model: String },
    /// Not at all: Sections are indexed with their header only.
    Off,
}

/// Where to find `claude`: `PATH`, then the usual install locations (apps started from
/// Finder do not get the shell's `PATH`). Same search as the Mac app's Agent.
pub fn default_claude_program() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut candidates: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join("claude")).collect())
        .unwrap_or_default();
    candidates.extend([
        home.join(".local/bin/claude"),
        home.join(".claude/local/claude"),
        PathBuf::from("/opt/homebrew/bin/claude"),
        PathBuf::from("/usr/local/bin/claude"),
    ]);
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("claude"))
}

/// Writes Contexts with `claude -p`.
pub(crate) struct ClaudeCli {
    pub program: PathBuf,
    pub model: String,
}

impl Contextualizer for ClaudeCli {
    fn contexts<'a>(
        &'a self,
        adr: &'a AdrDoc,
        sections: &'a [Section],
    ) -> BoxFuture<'a, Result<HashMap<String, String>, String>> {
        Box::pin(async move {
            let prompt = prompt(adr, sections);
            let scratch = std::env::temp_dir();
            let mut child = tokio::process::Command::new(&self.program)
                .args([
                    "-p",
                    "--model",
                    &self.model,
                    "--output-format",
                    "text",
                    "--tools",
                    "",
                    "--setting-sources",
                    "",
                    "--strict-mcp-config",
                    "--no-session-persistence",
                    "--disable-slash-commands",
                ])
                .current_dir(scratch)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| format!("could not run {}: {e}", self.program.display()))?;
            let mut stdin = child.stdin.take().ok_or("no stdin")?;
            stdin
                .write_all(prompt.as_bytes())
                .await
                .map_err(|e| format!("could not send the prompt: {e}"))?;
            drop(stdin);
            let output = tokio::time::timeout(TIMEOUT, child.wait_with_output())
                .await
                .map_err(|_| format!("no answer within {} s", TIMEOUT.as_secs()))?
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                let err = String::from_utf8_lossy(&output.stderr);
                return Err(format!(
                    "claude exited with {}: {}",
                    output.status,
                    err.trim().chars().take(300).collect::<String>()
                ));
            }
            parse(&String::from_utf8_lossy(&output.stdout), sections)
        })
    }
}

/// The request: the whole record, then its Sections by key, then what to answer.
pub(crate) fn prompt(adr: &AdrDoc, sections: &[Section]) -> String {
    let mut out = String::from("<document>\n");
    out.push_str(&render::adr(adr, "this project"));
    out.push_str("</document>\n\nHere are the sections of this architecture decision record that we want to index for search:\n\n");
    for section in sections {
        out.push_str(&format!(
            "<section id=\"{}\" part=\"{}\">\n{}\n</section>\n",
            section.key, section.label, section.text
        ));
    }
    out.push_str(
        "\nFor each section, write a short, succinct context (one or two sentences, at most 60 \
         words) that situates the section within the whole decision record, to improve search \
         retrieval of the section. Say which decision it belongs to, and name the domain ideas, \
         parts of the system and problems it concerns, including terms a developer might search \
         for that the section itself does not use. Answer only with a JSON object that maps each \
         section id to its context, and nothing else.",
    );
    out
}

/// The Contexts in a model's answer: the JSON object in it (anything around it is ignored),
/// for the known Section keys only, trimmed and cut to [`MAX_CONTEXT_CHARS`].
pub(crate) fn parse(answer: &str, sections: &[Section]) -> Result<HashMap<String, String>, String> {
    let start = answer.find('{');
    let end = answer.rfind('}');
    let (Some(start), Some(end)) = (start, end) else {
        return Err("the answer held no JSON object".into());
    };
    if end < start {
        return Err("the answer held no JSON object".into());
    }
    let map: HashMap<String, serde_json::Value> = serde_json::from_str(&answer[start..=end])
        .map_err(|e| format!("the answer's JSON could not be read: {e}"))?;
    Ok(sections
        .iter()
        .filter_map(|s| {
            let context = map.get(&s.key)?.as_str()?.trim();
            (!context.is_empty())
                .then(|| (s.key.clone(), context.chars().take(MAX_CONTEXT_CHARS).collect()))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::{chunk::sections, tests::adr};

    #[test]
    fn the_prompt_holds_the_record_and_every_section_by_key() {
        let mut record = adr("A_ADR_1_retry", "Retry payments", "Charges fail.");
        record.decisions_taken = "Retry thrice.".into();
        let found = sections(&record);
        let text = prompt(&record, &found);
        assert!(text.contains("<document>") && text.contains("Retry payments"));
        assert!(text.contains("<section id=\"summary\" part=\"Problem statement\">\nCharges fail."));
        assert!(text.contains("<section id=\"decision\" part=\"Decisions taken\">\nRetry thrice."));
    }

    #[test]
    fn the_answer_is_read_from_the_json_object_for_known_sections_only() {
        let mut record = adr("A_ADR_1_x", "T", "Problem.");
        record.decisions_taken = "Decision.".into();
        let found = sections(&record);
        let answer = "Sure:\n```json\n{\"summary\": \" About billing. \", \"decision\": \"\", \"bogus\": \"x\"}\n```";
        let contexts = parse(answer, &found).unwrap();
        assert_eq!(contexts.len(), 1);
        assert_eq!(contexts["summary"], "About billing.");
        assert!(parse("no json here", &found).is_err());
        assert!(parse("} backwards {", &found).is_err());
    }

    /// Runs the real `claude -p` (uses the developer's Claude sign-in). Run with
    /// `cargo test -- --ignored`; `ADRHUB_CONTEXT_MODEL` picks the model.
    #[tokio::test]
    #[ignore]
    async fn claude_writes_a_context_for_every_section() {
        let mut record = adr(
            "A_ADR_1_retry",
            "Retry card payments",
            "Charges to the card processor sometimes time out.",
        );
        record.decisions_taken = "Retry up to three times with the same idempotency key.".into();
        record.rules = vec!["Never send a charge without an idempotency key".into()];
        let found = sections(&record);
        let writer = ClaudeCli {
            program: default_claude_program(),
            model: std::env::var("ADRHUB_CONTEXT_MODEL")
                .unwrap_or_else(|_| crate::search::DEFAULT_CONTEXT_MODEL.to_owned()),
        };
        let contexts = writer.contexts(&record, &found).await.unwrap();
        for section in &found {
            let context = contexts.get(&section.key).unwrap_or_else(|| panic!("{contexts:?}"));
            assert!(!context.is_empty() && context.len() <= MAX_CONTEXT_CHARS);
        }
        eprintln!("{contexts:#?}");
    }
}
