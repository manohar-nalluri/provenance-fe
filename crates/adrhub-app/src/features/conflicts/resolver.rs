// ADR: Sam-ADR-014
//! Asks the Agent to settle a Sync conflict: it reads both records and answers with one JSON
//! object. Anything it cannot decide, or any failure, leaves the conflict open for the User.

use std::{
    fmt::Write as _,
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use adrhub_agent::{Agent, ConversationEvent, ConversationState, Project, ProjectId, Started};
use adrhub_mcp::{AdrDoc, Choice, conflict::ConflictDoc, conflict::ConflictKind};
use async_channel::TryRecvError;
use serde_json::Value;

/// How long the Agent has to answer, tries after a lost connection included, before the
/// conflict is left open.
pub const AGENT_WAIT: Duration = Duration::from_secs(120);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
/// How long a Task that is being stopped gets to end, so the next conflict can start one.
const STOP_WAIT: Duration = Duration::from_secs(6);
const RESOLVER_PROJECT: &str = "conflict-resolver";

/// What the resolver decided about one conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Resolve { choice: Choice, reason: String },
    Unresolved { reason: String },
}

/// Decides Sync conflicts. Called from the Sync thread, never the UI thread.
pub trait ConflictResolver: Send + Sync {
    fn decide(&self, conflict: &ConflictDoc) -> Verdict;
}

/// Leaves every conflict open, saying why; used when the Agent is not available.
pub struct UnavailableConflictResolver {
    pub reason: String,
}

impl ConflictResolver for UnavailableConflictResolver {
    fn decide(&self, _: &ConflictDoc) -> Verdict {
        Verdict::Unresolved {
            reason: self.reason.clone(),
        }
    }
}

/// Runs one Task per conflict through `Agent::start_toolless_task`. What is enforced:
/// the Task is launched with no built-in tools, nothing pre-approved and no MCP server, and any
/// permission request is denied, so it can only reply with text. It also runs in an empty
/// folder. Everything it needs is in its prompt. What is not enforced: the reply itself is
/// untrusted text, so the safety net in [`guard_wording_only`] limits what it can auto-resolve.
pub struct AgentConflictResolver {
    agent: Agent,
    workspace: PathBuf,
    wait: Duration,
}

impl AgentConflictResolver {
    /// Args:
    ///     agent: the app's Agent.
    ///     workspace: an existing empty folder the Task runs in.
    pub fn new(agent: Agent, workspace: PathBuf) -> Self {
        Self {
            agent,
            workspace,
            wait: AGENT_WAIT,
        }
    }

    pub fn with_wait(mut self, wait: Duration) -> Self {
        self.wait = wait;
        self
    }

    /// Starts the Task, waiting no longer than the limit: the first start over ACP may have to
    /// download the adapter, which goes on in the background for the next Sync.
    fn start(&self, project: Project, prompt: &str) -> Result<Started, String> {
        let (tell, started) = mpsc::channel();
        let (agent, prompt) = (self.agent.clone(), prompt.to_owned());
        thread::Builder::new()
            .name("conflict-start".into())
            .spawn(move || {
                let result = agent.start_toolless_task(project, &prompt);
                if let Err(mpsc::SendError(Ok(late))) = tell.send(result) {
                    // Nobody waits for its answer any more.
                    let _ = agent.cancel(&late.id);
                }
            })
            .map_err(|error| format!("the Agent could not start: {error}"))?;
        match started.recv_timeout(self.wait) {
            Ok(result) => result.map_err(|error| format!("the Agent could not start: {error}")),
            Err(_) => Err("the Agent was not ready in time".to_owned()),
        }
    }

    // ADR: Sam-ADR-014
    fn ask(&self, prompt: &str) -> Result<String, String> {
        let project = Project {
            id: ProjectId(RESOLVER_PROJECT.into()),
            working_folder: self.workspace.clone(),
        };
        let deadline = Instant::now() + self.wait;
        let started = self.start(project, prompt)?;
        let mut text = String::new();
        let outcome = loop {
            if Instant::now() >= deadline {
                break Err("the Agent did not answer in time".to_owned());
            }
            match started.events.try_recv() {
                Ok(ConversationEvent::TextDelta(delta)) => text.push_str(&delta),
                // Only once the Task has ended well: it may still fail after its reply, and the
                // next conflict cannot start before this Task is over.
                Ok(ConversationEvent::StateChanged(ConversationState::Done)) => break Ok(text),
                Ok(ConversationEvent::TurnEnded { interrupted: true }) => {
                    break Err("the Agent was interrupted".to_owned());
                }
                Ok(ConversationEvent::QuestionsAsked(_)) => {
                    break Err("the Agent asked a question instead of deciding".to_owned());
                }
                // The limit covers every try, so Sync never waits longer than it did before
                // there were any: a try that could not start in time is not waited for.
                Ok(ConversationEvent::Retrying { after, .. }) => {
                    if Instant::now() + after >= deadline {
                        break Err("the connection to the Agent was lost".to_owned());
                    }
                    text.clear();
                }
                Ok(ConversationEvent::Error(message)) => {
                    break Err(format!("the Agent failed: {message}"));
                }
                Ok(ConversationEvent::StateChanged(
                    state @ (ConversationState::Failed { .. }
                    | ConversationState::Cancelled
                    | ConversationState::Expired),
                )) => break Err(format!("the Agent stopped: {state:?}")),
                Ok(_) => {}
                Err(TryRecvError::Empty) => thread::sleep(POLL_INTERVAL),
                Err(TryRecvError::Closed) => {
                    break Err("the Agent stopped before answering".to_owned());
                }
            }
        };
        if outcome.is_err() {
            let _ = self.agent.cancel(&started.id);
            let stopped = Instant::now() + STOP_WAIT;
            while Instant::now() < stopped && self.agent.state(&started.id).is_some_and(|s| !s.is_final()) {
                thread::sleep(POLL_INTERVAL);
            }
        }
        outcome
    }
}

impl ConflictResolver for AgentConflictResolver {
    // ADR: Sam-ADR-014
    fn decide(&self, conflict: &ConflictDoc) -> Verdict {
        match self.ask(&conflict_prompt(conflict)) {
            Ok(reply) => guard_wording_only(parse_verdict(&reply), conflict),
            Err(reason) => Verdict::Unresolved { reason },
        }
    }
}

// ADR: Sam-ADR-014
fn describe(adr: &AdrDoc) -> String {
    let mut text = String::new();
    let _ = writeln!(text, "ADR ID: {}", adr.adr_id);
    let _ = writeln!(text, "Status: {}", adr.status.as_str());
    let _ = writeln!(text, "Title: {}", adr.title);
    let _ = writeln!(text, "Problem statement: {}", adr.problem_statement);
    let _ = writeln!(text, "Decisions taken: {}", adr.decisions_taken);
    let _ = writeln!(text, "Alternate decisions: {}", adr.alternate_decisions);
    let _ = writeln!(text, "Consequences: {}", adr.consequences);
    let _ = writeln!(text, "Concepts: {}", adr.concepts.join(", "));
    let _ = writeln!(text, "Affects: {}", adr.affects.join(", "));
    let _ = writeln!(text, "Rules: {}", adr.rules.join(" | "));
    let _ = writeln!(text, "Spec: {}", adr.spec.as_deref().unwrap_or("none"));
    let _ = writeln!(text, "Created by: {}", adr.created_by);
    let _ = writeln!(text, "Supersedes: {}", adr.supersedes.join(", "));
    let _ = writeln!(
        text,
        "Superseded by: {}",
        adr.superseded_by.as_deref().unwrap_or("none")
    );
    text
}

// ADR: Sam-ADR-014
fn same_set(left: &[String], right: &[String]) -> bool {
    let left: std::collections::BTreeSet<&String> = left.iter().collect();
    let right: std::collections::BTreeSet<&String> = right.iter().collect();
    left == right
}

/// Downgrades `theirs` to unresolved when the records differ in status, affects, rules or
/// concepts, so only wording-only differences are settled without the User. Other verdicts
/// pass through.
// ADR: Sam-ADR-014
pub fn guard_wording_only(verdict: Verdict, conflict: &ConflictDoc) -> Verdict {
    if !matches!(
        verdict,
        Verdict::Resolve {
            choice: Choice::Theirs,
            ..
        }
    ) {
        return verdict;
    }
    let (hub, local) = (&conflict.hub, &conflict.local);
    let differing: Vec<&str> = [
        ("status", hub.status != local.status),
        ("affects", !same_set(&hub.affects, &local.affects)),
        ("rules", !same_set(&hub.rules, &local.rules)),
        ("concepts", !same_set(&hub.concepts, &local.concepts)),
    ]
    .into_iter()
    .filter_map(|(name, differs)| differs.then_some(name))
    .collect();
    if differing.is_empty() {
        verdict
    } else {
        Verdict::Unresolved {
            reason: format!("differs beyond wording: {}", differing.join(", ")),
        }
    }
}

/// The prompt for one conflict: both records, why they conflict, and the reply format.
// ADR: Sam-ADR-014
pub fn conflict_prompt(conflict: &ConflictDoc) -> String {
    let why = match &conflict.kind {
        ConflictKind::SameIdDifferentContent => {
            "they have the same ADR ID but different content".to_owned()
        }
        ConflictKind::OverlappingAffects { local_adr_id } => format!(
            "the hub record and the local record {local_adr_id} affect overlapping files with different Rules"
        ),
    };
    format!(
        "Two Decision Records conflict: {why}. Decide how to settle it. Everything you need is below.\n\n\
         === Hub record (from the team) ===\n{}\n\
         === Local record (not yet sent to the hub) ===\n{}\n\
         Choose one:\n\
         - \"theirs\": keep the hub record. Use it when the differences are wording only.\n\
         - \"superseded\": keep the hub record and re-create the local content as a new record that \
         Supersedes it. Use it only when the local record clearly supersedes the hub record.\n\
         - \"unresolved\": leave it to the User. Use it for any real disagreement on Decisions, \
         Rules, Affects or status unless one clearly supersedes the other.\n\n\
         Reply with exactly one JSON object and nothing else: \
         {{\"decision\":\"theirs\"|\"superseded\"|\"unresolved\",\"reason\":\"one short sentence\"}}",
        describe(&conflict.hub),
        describe(&conflict.local),
    )
}

/// Reads the Agent's reply: the last JSON object in it that has a `decision`. Anything else,
/// including an unknown decision, is [`Verdict::Unresolved`] with a reason saying so.
// ADR: Sam-ADR-014
pub fn parse_verdict(reply: &str) -> Verdict {
    let unresolved = |reason: String| Verdict::Unresolved { reason };
    let object = reply
        .match_indices('{')
        .filter_map(|(start, _)| {
            serde_json::Deserializer::from_str(&reply[start..])
                .into_iter::<Value>()
                .next()?
                .ok()
        })
        .rfind(|value| value.get("decision").is_some());
    let Some(object) = object else {
        return unresolved("the Agent did not reply with a decision".to_owned());
    };
    let reason = object
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let decision = object
        .get("decision")
        .and_then(Value::as_str)
        .map(|decision| decision.trim().to_ascii_lowercase());
    match decision.as_deref() {
        Some("theirs") => Verdict::Resolve {
            choice: Choice::Theirs,
            reason,
        },
        Some("superseded") => Verdict::Resolve {
            choice: Choice::Superseded,
            reason,
        },
        Some("unresolved") if reason.is_empty() => {
            unresolved("the Agent left it to the User".to_owned())
        }
        Some("unresolved") => unresolved(reason),
        Some(other) => unresolved(format!("the Agent gave an unknown decision \"{other}\"")),
        None => unresolved("the Agent's decision was not text".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use adrhub_agent::{
        AgentConfig, AgentKind, Connection, HookCommand, McpServer,
        acp::adapter::Adapter,
        driver::ProcessDriver,
        fake::{FakeDriver, FakeScript},
        fake_acp::{Behaviour, FakeAcpAgent, SetMode, Step},
    };
    use adrhub_mcp::{ObjectId, conflict::ConflictState};
    use serde_json::json;

    use super::*;

    fn adr_doc(adr_id: &str, title: &str) -> AdrDoc {
        let timestamp = json!({"$date": "2026-01-01T00:00:00Z"});
        serde_json::from_value(json!({
            "project_id": {"$oid": ObjectId::new().to_hex()},
            "adr_id": adr_id, "status": "accepted", "title": title,
            "problem_statement": "", "decisions_taken": "use postgres",
            "alternate_decisions": "", "consequences": "",
            "affects": ["src/db"], "concepts": [], "rules": [], "spec": null,
            "supersedes": [], "superseded_by": null,
            "created_by": "a", "updated_by": "a",
            "created_at": timestamp, "updated_at": timestamp, "pushed_at": null,
        }))
        .unwrap()
    }

    fn conflict() -> ConflictDoc {
        ConflictDoc {
            id: ObjectId::new(),
            project_id: ObjectId::new(),
            hub: adr_doc("A", "hub title"),
            local: adr_doc("A", "local title"),
            kind: ConflictKind::SameIdDifferentContent,
            state: ConflictState::Open,
            agent_reason: None,
            created_at: serde_json::from_value(json!({"$date": "2026-01-01T00:00:00Z"})).unwrap(),
        }
    }

    fn resolver(script: FakeScript, wait: Duration) -> (AgentConflictResolver, Arc<FakeDriver>) {
        let driver = Arc::new(FakeDriver::new());
        driver.push_script(script);
        (resolver_on(driver.clone(), Connection::Headless, wait), driver)
    }

    fn resolver_on(driver: Arc<dyn ProcessDriver>, connection: Connection, wait: Duration) -> AgentConflictResolver {
        resolver_with(driver, connection, wait, vec![Duration::from_millis(1); 3])
    }

    fn resolver_with(
        driver: Arc<dyn ProcessDriver>,
        connection: Connection,
        wait: Duration,
        retry_waits: Vec<Duration>,
    ) -> AgentConflictResolver {
        resolver_for(AgentKind::ClaudeCode, driver, connection, wait, retry_waits)
    }

    fn resolver_for(
        kind: AgentKind,
        driver: Arc<dyn ProcessDriver>,
        connection: Connection,
        wait: Duration,
        retry_waits: Vec<Duration>,
    ) -> AgentConflictResolver {
        let mcp = McpServer {
            url: "http://127.0.0.1:7419/mcp".into(),
            task_header: adrhub_mcp::TASK_HEADER.into(),
            project_header: adrhub_mcp::PROJECT_HEADER.into(),
            permission_prompt_tool: adrhub_mcp::PERMISSION_PROMPT_TOOL.into(),
        };
        let mut config = AgentConfig::new(driver, mcp);
        config.agent = kind;
        config.antigravity.home = tempfile::tempdir().unwrap().keep();
        config.connection = connection;
        config.retry_waits = retry_waits;
        config.adapter = Arc::new(Adapter::at("claude-agent-acp"));
        config.program = "claude".into();
        config.hook = HookCommand {
            program: "/app/provenance".into(),
            args: vec!["agent-hook".into()],
        };
        config.answers_dir = tempfile::tempdir().unwrap().keep();
        let agent = Agent::new(config).unwrap();
        let workspace = tempfile::tempdir().unwrap().keep();
        AgentConflictResolver::new(agent, workspace).with_wait(wait)
    }

    fn reply_lines(text: &str) -> Vec<String> {
        vec![
            json!({"type": "stream_event", "event": {"type": "content_block_delta",
                "delta": {"type": "text_delta", "text": text}}})
            .to_string(),
            json!({"type": "result", "subtype": "success", "is_error": false, "result": text})
                .to_string(),
        ]
    }

    fn theirs() -> Verdict {
        Verdict::Resolve {
            choice: Choice::Theirs,
            reason: "wording".into(),
        }
    }

    #[test]
    fn theirs_passes_through_when_only_wording_differs() {
        let mut conflict = conflict();
        conflict.local.title = "other wording".into();
        conflict.local.decisions_taken = "reworded".into();
        assert_eq!(guard_wording_only(theirs(), &conflict), theirs());
    }

    #[test]
    fn theirs_is_downgraded_when_a_deciding_field_differs() {
        type Change = fn(&mut ConflictDoc);
        let changes: [(&str, Change); 4] = [
            ("status", |c| {
                c.local.status = serde_json::from_value(json!("rejected")).unwrap()
            }),
            ("affects", |c| c.local.affects = vec!["src/other".into()]),
            ("rules", |c| c.local.rules = vec!["new rule".into()]),
            ("concepts", |c| c.local.concepts = vec!["Timesheet".into()]),
        ];
        for (field, change) in changes {
            let mut conflict = conflict();
            change(&mut conflict);
            match guard_wording_only(theirs(), &conflict) {
                Verdict::Unresolved { reason } => {
                    assert!(reason.starts_with("differs beyond wording:"), "{reason}");
                    assert!(reason.contains(field), "{reason}");
                }
                other => panic!("{field}: {other:?}"),
            }
        }
    }

    #[test]
    fn superseded_and_unresolved_are_not_second_guessed() {
        let mut conflict = conflict();
        conflict.local.rules = vec!["new rule".into()];
        let superseded = Verdict::Resolve {
            choice: Choice::Superseded,
            reason: "newer".into(),
        };
        assert_eq!(
            guard_wording_only(superseded.clone(), &conflict),
            superseded
        );
        let unresolved = Verdict::Unresolved { reason: "x".into() };
        assert_eq!(
            guard_wording_only(unresolved.clone(), &conflict),
            unresolved
        );
    }

    #[test]
    fn the_prompt_shows_every_field_that_decides_equality() {
        let mut conflict = conflict();
        conflict.local.spec = Some("SPEC-9".into());
        conflict.local.concepts = vec!["Timesheet".into()];
        conflict.local.created_by = "someone-else".into();
        conflict.local.supersedes = vec!["B".into()];
        let prompt = conflict_prompt(&conflict);
        for needle in [
            "Concepts: Timesheet",
            "Spec: SPEC-9",
            "Created by: someone-else",
            "Supersedes: B",
        ] {
            assert!(prompt.contains(needle), "{needle}");
        }
    }

    #[test]
    fn the_resolver_task_is_started_without_tools() {
        let script = FakeScript::new()
            .on_user_message(reply_lines(r#"{"decision":"unresolved","reason":"x"}"#));
        let (resolver, driver) = resolver(script, Duration::from_secs(10));
        resolver.decide(&conflict());
        let launch = &driver.launches()[0];
        assert_eq!(launch.flag_value("--allowedTools"), Some(""));
        assert_eq!(launch.flag_value("--tools"), Some(""));
        assert_eq!(
            launch.flag_value("--mcp-config"),
            Some(r#"{"mcpServers":{}}"#)
        );
    }

    #[test]
    fn the_prompt_shows_both_records_and_why_they_conflict() {
        let prompt = conflict_prompt(&conflict());
        assert!(prompt.contains("hub title") && prompt.contains("local title"));
        assert!(prompt.contains("same ADR ID"));
        assert!(prompt.contains("\"decision\""));
    }

    #[test]
    fn the_agent_resolver_turns_the_agents_reply_into_a_verdict() {
        let script = FakeScript::new().on_user_message(reply_lines(
            r#"{"decision":"theirs","reason":"wording only"}"#,
        ));
        let (resolver, driver) = resolver(script, Duration::from_secs(10));
        assert_eq!(
            resolver.decide(&conflict()),
            Verdict::Resolve {
                choice: Choice::Theirs,
                reason: "wording only".into()
            }
        );
        assert!(driver.written(0)[0].contains("Hub record"));
    }

    #[test]
    fn the_agent_resolver_leaves_the_conflict_open_when_the_agent_fails() {
        let script = FakeScript::new().on_user_message(vec![]).then_exit(1);
        let (resolver, _) = resolver(script, Duration::from_secs(10));
        assert!(matches!(
            resolver.decide(&conflict()),
            Verdict::Unresolved { reason } if reason.contains("Agent")
        ));
    }

    #[test]
    fn the_agent_resolver_leaves_the_conflict_open_when_the_agent_does_not_answer_in_time() {
        let script = FakeScript::new().on_user_message(vec![]);
        let (resolver, _) = resolver(script, Duration::from_millis(100));
        assert!(matches!(
            resolver.decide(&conflict()),
            Verdict::Unresolved { reason } if reason.contains("in time")
        ));
    }

    #[test]
    fn the_agent_resolver_leaves_the_conflict_open_when_the_reply_is_not_a_decision() {
        let script = FakeScript::new().on_user_message(reply_lines("I think they are the same."));
        let (resolver, _) = resolver(script, Duration::from_secs(10));
        assert!(matches!(
            resolver.decide(&conflict()),
            Verdict::Unresolved { .. }
        ));
    }

    const AGENTS: [AgentKind; 2] = [AgentKind::ClaudeCode, AgentKind::Antigravity];

    fn over_acp(kind: AgentKind, agent: &FakeAcpAgent) -> AgentConflictResolver {
        let waits = vec![Duration::from_millis(1); 3];
        resolver_for(kind, Arc::new(agent.clone()), Connection::Acp, Duration::from_secs(10), waits)
    }

    #[test]
    fn both_connections_give_the_same_verdict_for_the_same_reply() {
        for kind in AGENTS {
            for reply in [
                r#"{"decision":"theirs","reason":"wording only"}"#,
                r#"{"decision":"superseded","reason":"newer"}"#,
                r#"{"decision":"unresolved","reason":"they differ"}"#,
                r#"Here you go: {"decision":"THEIRS","reason":"same"}"#,
                r#"{"decision":"mine","reason":"x"}"#,
                "I think they are the same.",
            ] {
                let (headless, _) = resolver(FakeScript::new().on_user_message(reply_lines(reply)), Duration::from_secs(10));
                let acp = over_acp(kind, &FakeAcpAgent::with_turns([vec![Step::text(reply)]]));
                assert_eq!(acp.decide(&conflict()), headless.decide(&conflict()), "{reply}");
            }
        }
    }

    #[test]
    fn over_acp_the_agent_gets_no_tool_and_no_server_and_every_request_is_refused() {
        for kind in AGENTS {
            let agent = FakeAcpAgent::with_turns([vec![
                Step::Ask(json!({"title": "Read", "kind": "read", "rawInput": {"file_path": "notes.txt"}})),
                Step::Ask(json!({"title": "Look it up", "kind": "other"})),
                Step::Ask(json!({"title": "Edit", "kind": "edit"})),
                Step::text(r#"{"decision":"theirs","reason":"wording only"}"#),
            ]]);
            assert!(matches!(over_acp(kind, &agent).decide(&conflict()), Verdict::Resolve { .. }));
            assert_eq!(agent.decisions(), ["reject", "reject", "reject"]);
            let new = &agent.params("session/new")[0];
            assert_eq!(new["mcpServers"], json!([]));
            if kind == AgentKind::ClaudeCode {
                assert_eq!(new["_meta"]["claudeCode"]["options"]["tools"], json!([]));
                assert_eq!(new["_meta"]["claudeCode"]["options"]["allowedTools"], json!([]));
            }
        }
    }

    #[test]
    fn over_acp_any_failure_leaves_the_conflict_open_even_after_a_decision() {
        for kind in AGENTS {
            let decision = || Step::text(r#"{"decision":"theirs","reason":"wording only"}"#);
            let failing = [
                FakeAcpAgent::with_turns([vec![decision(), Step::Fail { code: -32603, message: "boom".into() }]]),
                FakeAcpAgent::with_turns([vec![decision(), Step::Fail { code: -32000, message: "sign in".into() }]]),
                FakeAcpAgent::with_turns([vec![decision(), Step::ChangeMode("auto".into()), Step::UntilCancelled]]),
                FakeAcpAgent::new(Behaviour { set_mode: SetMode::Refused, ..Behaviour::default() }),
            ];
            for agent in failing {
                let verdict = over_acp(kind, &agent).decide(&conflict());
                assert!(matches!(verdict, Verdict::Unresolved { .. }), "{verdict:?}");
            }
            let silent = FakeAcpAgent::with_turns([vec![Step::UntilCancelled]]);
            let resolver = resolver_for(kind, Arc::new(silent), Connection::Acp, Duration::from_millis(100), vec![]);
            assert!(matches!(resolver.decide(&conflict()), Verdict::Unresolved { reason } if reason.contains("in time")));
        }
    }

    #[test]
    fn a_lost_connection_is_tried_again_and_only_the_last_reply_counts() {
        for kind in AGENTS {
            let agent = FakeAcpAgent::with_turns([
                vec![Step::text(r#"{"decision":"theirs","reason":"half"}"#), Step::Exit],
                vec![Step::text(r#"{"decision":"unresolved","reason":"they differ"}"#)],
            ]);
            assert_eq!(over_acp(kind, &agent).decide(&conflict()), Verdict::Unresolved { reason: "they differ".into() });
            let lost = FakeAcpAgent::with_turns((0..9).map(|_| vec![Step::Exit]));
            assert!(matches!(over_acp(kind, &lost).decide(&conflict()), Verdict::Unresolved { .. }));
            assert_eq!(lost.launches().len(), 4);
        }
    }

    #[test]
    fn a_try_that_cannot_start_within_the_limit_is_not_waited_for() {
        let agent = Arc::new(FakeAcpAgent::with_turns([vec![Step::Exit]]));
        let started = Instant::now();
        let resolver =
            resolver_with(agent.clone(), Connection::Acp, Duration::from_secs(20), vec![Duration::from_secs(30)]);
        assert!(matches!(resolver.decide(&conflict()), Verdict::Unresolved { reason } if reason.contains("lost")));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(agent.launches().len(), 1);
    }

    /// A download that takes longer than the limit.
    struct SlowDownload;

    impl adrhub_agent::acp::adapter::Download for SlowDownload {
        fn open(&self, _: &str) -> Result<(Box<dyn std::io::Read>, Option<u64>), String> {
            thread::sleep(Duration::from_secs(2));
            Err("too slow".into())
        }
    }

    #[test]
    fn getting_the_adapter_does_not_hold_sync_up_past_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let agent = Arc::new(FakeAcpAgent::default());
        let mcp = McpServer {
            url: "http://127.0.0.1:7419/mcp".into(),
            task_header: adrhub_mcp::TASK_HEADER.into(),
            project_header: adrhub_mcp::PROJECT_HEADER.into(),
            permission_prompt_tool: adrhub_mcp::PERMISSION_PROMPT_TOOL.into(),
        };
        let mut config = AgentConfig::new(agent.clone(), mcp);
        config.connection = Connection::Acp;
        let release = adrhub_agent::acp::adapter::Release::pinned();
        config.adapter = Arc::new(Adapter::new(dir.path(), release, Arc::new(SlowDownload)));
        let resolver = AgentConflictResolver::new(Agent::new(config).unwrap(), dir.path().to_owned())
            .with_wait(Duration::from_millis(100));
        let started = Instant::now();
        assert!(matches!(resolver.decide(&conflict()), Verdict::Unresolved { reason } if reason.contains("in time")));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(agent.launches().is_empty());
    }

    #[test]
    fn conflicts_are_settled_one_after_another_also_after_one_that_timed_out() {
        let reply = || vec![Step::text(r#"{"decision":"theirs","reason":"wording only"}"#)];
        let agent = FakeAcpAgent::with_turns([reply(), vec![Step::UntilCancelled], reply()]);
        let resolver = resolver_on(Arc::new(agent), Connection::Acp, Duration::from_millis(500));
        let settled: Vec<bool> =
            (0..3).map(|_| matches!(resolver.decide(&conflict()), Verdict::Resolve { .. })).collect();
        assert_eq!(settled, [true, false, true]);
    }

    #[test]
    fn agent_reply_parsing_rejects_garbage() {
        for reply in [
            "",
            "no idea",
            "{",
            "{\"decision\":",
            "[1,2]",
            "{\"reason\":\"x\"}",
        ] {
            assert!(
                matches!(parse_verdict(reply), Verdict::Unresolved { .. }),
                "{reply:?}"
            );
        }
    }

    #[test]
    fn agent_reply_parsing_rejects_an_unknown_decision() {
        let verdict = parse_verdict(r#"{"decision":"mine","reason":"x"}"#);
        assert!(matches!(verdict, Verdict::Unresolved { reason } if reason.contains("mine")));
    }

    #[test]
    fn agent_reply_parsing_finds_json_inside_extra_text_and_ignores_case() {
        let verdict = parse_verdict(
            "Sure {not json}. Here: {\"decision\":\"THEIRS\",\"reason\":\"same meaning\"} done.",
        );
        assert_eq!(
            verdict,
            Verdict::Resolve {
                choice: Choice::Theirs,
                reason: "same meaning".into()
            }
        );
    }

    #[test]
    fn agent_reply_parsing_maps_each_decision() {
        assert_eq!(
            parse_verdict(r#"{"decision":"superseded","reason":"newer"}"#),
            Verdict::Resolve {
                choice: Choice::Superseded,
                reason: "newer".into()
            }
        );
        assert_eq!(
            parse_verdict(r#"{"decision":"unresolved","reason":"differ"}"#),
            Verdict::Unresolved {
                reason: "differ".into()
            }
        );
    }

    #[test]
    fn agent_reply_parsing_uses_the_last_decision_and_tolerates_a_missing_reason() {
        let verdict =
            parse_verdict(r#"{"decision":"theirs","reason":"a"} then {"decision":"superseded"}"#);
        assert!(matches!(
            verdict,
            Verdict::Resolve {
                choice: Choice::Superseded,
                ..
            }
        ));
    }
}
