//! Seam 1: Tasks that ask Questions, wait with no process running, and resume once
//! every Answer is in. Replays the deferred-question fixtures from the contract test.

mod common;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use adrhub_agent::{
    fake::{FakeDriver, FakeScript},
    hook::{self, Answer},
    records::{InMemoryRecordStore, RecordStore},
    Agent, AgentConfig, AgentError, ConversationEvent, ConversationState, HookCommand, QuestionBatch, Started,
};
use common::*;
use serde_json::{json, Value};

struct Setup {
    driver: Arc<FakeDriver>,
    records: Arc<InMemoryRecordStore>,
    answers: tempfile::TempDir,
}

impl Setup {
    fn new() -> Self {
        Self {
            driver: Arc::new(FakeDriver::new()),
            records: Arc::new(InMemoryRecordStore::new()),
            answers: tempfile::tempdir().unwrap(),
        }
    }

    fn config(&self) -> AgentConfig {
        let mut config = config(&self.driver);
        config.records = self.records.clone();
        config.answers_dir = self.answers.path().to_owned();
        config.hook = HookCommand { program: "/app/provenance".into(), args: vec!["agent-hook".into()] };
        config
    }

    fn agent(&self) -> Agent {
        Agent::new(self.config()).unwrap()
    }
}

const GOAL: &str = "Reconcile the Project's ADRs.";

/// The deferred-question fixture with a different tool-use id and extra Questions.
fn deferred(tool_use_id: &str, extra_questions: &[&str]) -> Vec<String> {
    fixture("task_deferred_question")
        .into_iter()
        .map(|line| {
            let mut v: Value = serde_json::from_str(&line).unwrap();
            if v["type"] == "result" {
                v["deferred_tool_use"]["id"] = json!(tool_use_id);
                let questions = v["deferred_tool_use"]["input"]["questions"].as_array_mut().unwrap();
                for q in extra_questions {
                    questions.push(json!({"question": q, "header": "Extra", "multiSelect": false,
                        "options": [{"label": "Yes", "description": "y"}, {"label": "No", "description": "n"}]}));
                }
                return v.to_string();
            }
            line
        })
        .collect()
}

fn questions_asked(events: &adrhub_agent::Events) -> (QuestionBatch, Vec<ConversationEvent>) {
    let got = until_state(events, ConversationState::WaitingForAnswers);
    let batch = got
        .iter()
        .find_map(|e| match e {
            ConversationEvent::QuestionsAsked(b) => Some(b.clone()),
            _ => None,
        })
        .expect("Questions asked before waiting");
    (batch, got)
}

/// What the hook would hand back to the Agent for this tool call.
fn hook_reply(answers_dir: &Path, tool_use_id: &str) -> Value {
    let input = json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion", "tool_use_id": tool_use_id,
        "tool_input": {"questions": []}});
    serde_json::from_str(&hook::decide(&input.to_string(), answers_dir)).unwrap()
}

/// A resumed run that, like the real hook, reads the handed-over Answers for
/// `tool_use_id` while it runs, then emits `lines` once stdin closes.
fn resumed_run(dir: &Path, tool_use_id: &str, lines: Vec<String>) -> (FakeScript, Arc<Mutex<Option<Value>>>) {
    let seen = Arc::new(Mutex::new(None));
    let (dir, id, out): (PathBuf, String, _) = (dir.to_owned(), tool_use_id.to_owned(), seen.clone());
    let script = FakeScript::new().on_stdin_closed(lines).with_action(move || {
        *out.lock().unwrap() = Some(hook_reply(&dir, &id));
    });
    (script, seen)
}

fn start(setup: &Setup, agent: &Agent) -> Started {
    let _ = setup;
    agent.start_task(project("shop"), GOAL).unwrap()
}

#[test]
fn a_task_runs_with_read_only_tools_the_adr_tools_and_explicit_settings() {
    let setup = Setup::new();
    let agent = setup.agent();
    let task = start(&setup, &agent);

    let launch = &setup.driver.launches()[0];
    assert_eq!(launch.flag_value("--session-id"), Some(task.id.as_str()));
    assert_eq!(launch.flag_value("--tools"), Some("Read,Grep,Glob,AskUserQuestion"));
    assert_eq!(launch.flag_value("--allowedTools"), Some("Read(//work/shop/**),mcp__adrhub"), "reads only inside the Project's folder");
    for forbidden in ["Edit", "Write", "Bash"] {
        assert!(!launch.flag_value("--tools").unwrap().split(',').any(|t| t == forbidden));
    }
    assert_eq!(launch.flag_value("--setting-sources"), Some(""), "the Project's own settings and hooks are ignored");
    assert!(launch.has_flag("--strict-mcp-config"), "the Project's .mcp.json is ignored");
    assert_eq!(launch.flag_value("--permission-prompt-tool"), Some("mcp__adrhub__permission_prompt"));

    let settings: Value = serde_json::from_str(launch.flag_value("--settings").unwrap()).unwrap();
    let hook = &settings["hooks"]["PreToolUse"][0];
    assert_eq!(hook["matcher"], "AskUserQuestion");
    let command = hook["hooks"][0]["command"].as_str().unwrap();
    assert!(command.starts_with("'/app/provenance' 'agent-hook' --answers-dir "), "{command}");
    assert!(command.contains(setup.answers.path().to_str().unwrap()), "{command}");

    let mcp: Value = serde_json::from_str(launch.flag_value("--mcp-config").unwrap()).unwrap();
    assert_eq!(
        mcp,
        json!({"mcpServers": {"adrhub": {"type": "http", "url": "http://127.0.0.1:7419/mcp",
            "headers": {"x-adrhub-task": task.id.as_str()}}}}),
        "only the ADR Hub server, told which Task is calling"
    );

    let goal: Value = serde_json::from_str(&setup.driver.written(0)[0]).unwrap();
    assert_eq!(goal["message"]["content"], GOAL);
    assert_eq!(agent.state(&task.id), Some(ConversationState::Running));
}

#[test]
fn a_deferred_question_waits_for_answers_with_no_process_running() {
    let setup = Setup::new();
    setup.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let agent = setup.agent();
    let task = start(&setup, &agent);

    let (batch, _) = questions_asked(&task.events);
    assert_eq!(setup.driver.running(), 0, "no Agent process while waiting");
    assert_eq!(batch.questions.len(), 1);
    let q = &batch.questions[0];
    assert_eq!(q.text, "Which database should we use?");
    assert_eq!(q.header, "Database");
    assert_eq!(q.choices.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(), ["Postgres", "MongoDB"]);
    assert!(!q.multi_select);
    assert_eq!(agent.conversation(&task.id).unwrap().pending, Some(batch));
}

#[test]
fn only_a_complete_batch_resumes_the_task_and_all_answers_go_back_together() {
    let setup = Setup::new();
    setup.driver.push_script(FakeScript::new().on_user_message(deferred("toolu_two", &["Keep the cache?"])));
    let (resumed, hook_saw) = resumed_run(setup.answers.path(), "toolu_two", fixture("task_resumed_with_answers"));
    setup.driver.push_script(resumed);
    let agent = setup.agent();
    let task = start(&setup, &agent);
    questions_asked(&task.events);

    agent.answer(&task.id, "Which database should we use?", Answer::One("Postgres".into())).unwrap();
    assert_eq!(setup.driver.launches().len(), 1, "partial Answers do not resume");
    assert_eq!(agent.state(&task.id), Some(ConversationState::WaitingForAnswers));
    assert_eq!(hook_reply(setup.answers.path(), "toolu_two")["hookSpecificOutput"]["permissionDecision"], "defer");

    agent.answer(&task.id, "Keep the cache?", Answer::One("No".into())).unwrap();
    let events = until_state(&task.events, ConversationState::Done);
    assert!(events.contains(&ConversationEvent::StateChanged(ConversationState::Running)));
    assert!(text(&events).contains("Postgres"));

    let launches = setup.driver.launches();
    assert_eq!(launches.len(), 2);
    assert_eq!(launches[1].flag_value("--resume"), Some(task.id.as_str()));
    for flag in ["--tools", "--allowedTools", "--permission-mode", "--settings", "--mcp-config", "--permission-prompt-tool"] {
        assert_eq!(launches[1].flag_value(flag), launches[0].flag_value(flag), "{flag} re-sent on resume");
    }
    assert!(setup.driver.written(1).is_empty(), "resumed with no prompt, so the deferred call runs");

    let reply = hook_saw.lock().unwrap().clone().expect("the hook ran during the resumed run");
    assert_eq!(reply["hookSpecificOutput"]["permissionDecision"], "allow");
    assert_eq!(
        reply["hookSpecificOutput"]["updatedInput"]["answers"],
        json!({"Which database should we use?": "Postgres", "Keep the cache?": "No"})
    );
    assert_eq!(setup.driver.running(), 0);
    assert_eq!(agent.conversation(&task.id).unwrap().pending, None);
    assert_eq!(
        hook_reply(setup.answers.path(), "toolu_two")["hookSpecificOutput"]["permissionDecision"],
        "defer",
        "the Answers no longer linger on disk once the Agent has them"
    );
}

#[test]
fn a_task_can_ask_a_second_batch_after_resuming() {
    let setup = Setup::new();
    setup.driver.push_script(FakeScript::new().on_user_message(deferred("toolu_first", &[])));
    setup.driver.push_script(FakeScript::new().on_stdin_closed(deferred("toolu_second", &["Also Redis?"])));
    let (resumed, hook_saw) = resumed_run(setup.answers.path(), "toolu_second", fixture("task_resumed_with_answers"));
    setup.driver.push_script(resumed);
    let agent = setup.agent();
    let task = start(&setup, &agent);

    let (first, _) = questions_asked(&task.events);
    assert_eq!(first.tool_use_id, "toolu_first");
    agent.answer(&task.id, "Which database should we use?", Answer::One("Postgres".into())).unwrap();

    let (second, _) = questions_asked(&task.events);
    assert_eq!(second.tool_use_id, "toolu_second");
    assert_eq!(second.questions.len(), 2);
    assert_eq!(setup.driver.running(), 0);
    agent.answer(&task.id, "Which database should we use?", Answer::One("MongoDB".into())).unwrap();
    assert_eq!(setup.driver.launches().len(), 2, "the second batch needs both Answers");
    agent.answer(&task.id, "Also Redis?", Answer::Many(vec!["Yes".into()])).unwrap();

    until_state(&task.events, ConversationState::Done);
    assert_eq!(setup.driver.launches().len(), 3);
    assert_eq!(
        hook_saw.lock().unwrap().clone().unwrap()["hookSpecificOutput"]["updatedInput"]["answers"],
        json!({"Which database should we use?": "MongoDB", "Also Redis?": ["Yes"]})
    );
}

#[test]
fn cancelling_a_running_task_stops_its_process() {
    let setup = Setup::new();
    let agent = setup.agent();
    let task = start(&setup, &agent);
    assert_eq!(setup.driver.running(), 1);

    agent.cancel(&task.id).unwrap();
    until_state(&task.events, ConversationState::Cancelled);
    assert_eq!(setup.driver.running(), 0);
    assert_eq!(agent.cancel(&task.id), Err(AgentError::Finished));
}

#[test]
fn cancelling_a_waiting_task_ends_it_without_resuming() {
    let setup = Setup::new();
    setup.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let agent = setup.agent();
    let task = start(&setup, &agent);
    questions_asked(&task.events);

    agent.cancel(&task.id).unwrap();
    assert_eq!(next(&task.events), ConversationEvent::StateChanged(ConversationState::Cancelled));
    assert_eq!(setup.driver.launches().len(), 1);
    assert_eq!(
        agent.answer(&task.id, "Which database should we use?", Answer::One("Postgres".into())),
        Err(AgentError::NotWaitingForAnswers)
    );
}

#[test]
fn a_waiting_task_and_its_batch_survive_a_restart() {
    let setup = Setup::new();
    setup.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let id = {
        let agent = setup.agent();
        let task = start(&setup, &agent);
        questions_asked(&task.events);
        task.id
    };

    setup.driver.push_script(FakeScript::new().on_stdin_closed(fixture("task_resumed_with_answers")));
    let after = setup.agent();
    let record = after.conversation(&id).unwrap();
    assert_eq!(record.state, ConversationState::WaitingForAnswers);
    assert_eq!(record.pending.unwrap().questions[0].text, "Which database should we use?");

    let events = after.subscribe(&id).unwrap();
    after.answer(&id, "Which database should we use?", Answer::One("Postgres".into())).unwrap();
    until_state(&events, ConversationState::Done);
    assert_eq!(setup.driver.launches()[1].flag_value("--resume"), Some(id.as_str()));
    assert_eq!(setup.records.load_all().unwrap()[0].state, ConversationState::Done);
}

#[test]
fn answers_must_match_a_pending_question() {
    let setup = Setup::new();
    setup.driver.push_script(FakeScript::new().on_user_message(fixture("task_deferred_question")));
    let agent = setup.agent();
    let task = start(&setup, &agent);
    assert_eq!(agent.answer(&task.id, "anything", Answer::One("x".into())), Err(AgentError::NotWaitingForAnswers));
    questions_asked(&task.events);
    assert_eq!(agent.answer(&task.id, "Not asked?", Answer::One("x".into())), Err(AgentError::UnknownQuestion));
}

#[test]
fn a_permission_request_in_a_task_is_denied_and_never_surfaces() {
    let setup = Setup::new();
    setup.driver.push_script(
        FakeScript::new()
            .on_user_message(fixture("chat_permission_request"))
            .on_control_response(fixture("chat_permission_denied")),
    );
    let agent = setup.agent();
    let task = start(&setup, &agent);

    let events = until_state(&task.events, ConversationState::Done);
    assert!(!events.iter().any(|e| matches!(e, ConversationEvent::PermissionRequested(_))), "{events:?}");
    let reply: Value = serde_json::from_str(&setup.driver.written(0)[1]).unwrap();
    assert_eq!(reply["response"]["response"]["behavior"], "deny");
}

#[test]
fn a_finished_task_can_be_continued_as_a_chat() {
    let setup = Setup::new();
    setup.driver.push_script(FakeScript::new().on_user_message(fixture("chat_permission_allowed")));
    setup.driver.push_script(FakeScript::new().on_user_message(fixture("chat_turn")));
    let agent = setup.agent();
    let task = start(&setup, &agent);
    until_state(&task.events, ConversationState::Done);

    agent.send(&task.id, "Why did you decide that?").unwrap();
    let turn = until_turn_ended(&task.events);
    assert!(text(&turn).contains("hello world"));
    let record = agent.conversation(&task.id).unwrap();
    assert_eq!(record.kind, adrhub_agent::ConversationKind::Chat);
    assert_eq!(record.started_as, adrhub_agent::ConversationKind::Task, "still recognisable as a Task");
    let resumed = &setup.driver.launches()[1];
    assert_eq!(resumed.flag_value("--resume"), Some(task.id.as_str()));
    assert_eq!(resumed.flag_value("--permission-prompt-tool"), Some("stdio"), "now a Chat: permissions asked live");
}

#[test]
fn a_task_process_carries_its_id_in_the_task_env_var_and_a_chat_does_not() {
    let setup = Setup::new();
    let mut config = setup.config();
    config.task_env = Some("ADRHUB_TASK".into());
    let agent = Agent::new(config).unwrap();

    let task = start(&setup, &agent);
    agent.start_chat(project("cart")).unwrap();

    let launches = setup.driver.launches();
    assert_eq!(launches[0].env, vec![("ADRHUB_TASK".to_owned(), task.id.as_str().to_owned())]);
    assert!(launches[1].env.is_empty(), "{:?}", launches[1].env);
}
