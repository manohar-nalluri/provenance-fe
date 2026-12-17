//! Launching Agent processes and turning their output into events and state changes.

use super::*;

impl Agent {
    /// Launch the Agent for `conversation`, refusing if it already has a process.
    pub(super) fn spawn(&self, conversation: &mut Conversation, how: Launch) -> Result<(), AgentError> {
        if conversation.process.is_some() {
            return Err(AgentError::AlreadyRunning);
        }
        let config = &self.shared.config;
        let record = &conversation.record;
        let spec = LaunchSpec {
            program: config.program.clone(),
            args: launch::arguments(record.id.as_str(), how, &record.setup, &config.extra_args),
            working_folder: record.project.working_folder.clone(),
            env: match (&config.task_env, &record.kind) {
                (Some(name), ConversationKind::Task) => vec![(name.clone(), record.id.as_str().to_owned())],
                _ => vec![],
            },
        };
        let spawned = config.driver.spawn(&spec).map_err(|e| match e {
            SpawnError::NotFound(_) => AgentError::NotInstalled,
            other => AgentError::Spawn(other.to_string()),
        })?;
        let generation = conversation.next_generation;
        conversation.next_generation += 1;
        let control: Arc<dyn ProcessControl> = Arc::from(spawned.control);
        conversation.process =
            Some(Live { generation, stdin: spawned.stdin, control: control.clone(), handoff: None, outcome: None, cancelled: false });

        let shared = self.shared.clone();
        let id = conversation.record.id.clone();
        let stdout = spawned.stdout;
        thread::Builder::new()
            .name(format!("agent-{id}"))
            .spawn(move || pump(shared, id, generation, stdout, control))
            .map_err(|e| AgentError::Spawn(e.to_string()))?;
        Ok(())
    }
}

/// Read one process's output until it ends, then record how it exited.
fn pump(
    shared: Arc<Shared>,
    id: ConversationId,
    generation: u64,
    mut stdout: Box<dyn LineReader>,
    control: Arc<dyn ProcessControl>,
) {
    while let Ok(Some(line)) = stdout.read_line() {
        for incoming in protocol::parse(&line) {
            shared.on_incoming(&id, generation, incoming);
        }
    }
    let status = control.wait().unwrap_or(ExitStatus { code: None });
    shared.on_exit(&id, generation, status);
}

impl Shared {
    fn with_live<R>(&self, id: &ConversationId, generation: u64, f: impl FnOnce(&mut Conversation) -> R) -> Option<R> {
        let mut conversations = self.conversations.lock().unwrap();
        let c = conversations.get_mut(id)?;
        if c.process.as_ref().map(|p| p.generation) != Some(generation) {
            return None;
        }
        Some(f(c))
    }

    fn on_incoming(&self, id: &ConversationId, generation: u64, incoming: Incoming) {
        self.with_live(id, generation, |c| match incoming {
            Incoming::TextDelta(text) => c.emit(ConversationEvent::TextDelta(text)),
            Incoming::ToolUse { name, input } => {
                let target = protocol::tool_target(&input);
                c.emit(ConversationEvent::ToolActivity { tool: name, target });
            }
            Incoming::PermissionRequest { request_id, tool_name, description, input } => match c.record.kind {
                // The Project boundary: refused without asking the User.
                ConversationKind::Chat if setup::outside_project(&tool_name, &input, &c.record.project) => {
                    let _ = c.write(&protocol::permission_refusal(&request_id, protocol::OUTSIDE_PROJECT));
                }
                ConversationKind::Chat => {
                    c.permissions.insert(request_id.clone(), input.clone());
                    c.emit(ConversationEvent::PermissionRequested(PermissionRequest {
                        id: request_id,
                        tool: tool_name,
                        description,
                        input,
                    }));
                }
                // Unattended work never escalates: deny, never turn it into a Question.
                ConversationKind::Task => {
                    let _ = c.write(&protocol::permission_reply(&request_id, false, &input));
                }
            },
            Incoming::Result(result) => match c.record.kind {
                ConversationKind::Chat => on_chat_result(c, result),
                ConversationKind::Task => on_task_result(c, result),
            },
            Incoming::Ignored => {}
        });
    }

    fn on_exit(&self, id: &ConversationId, generation: u64, status: ExitStatus) {
        let now = unix_seconds(self.config.clock.now());
        self.with_live(id, generation, |c| {
            let live = c.process.take().expect("live process");
            c.permissions.clear();
            if let Some(tool_use_id) = &live.handoff {
                if let Err(e) = hook::remove_handoff(&self.config.answers_dir, tool_use_id) {
                    c.emit(ConversationEvent::Error(format!("could not remove handed-over Answers: {e}")));
                }
            }
            match c.record.kind {
                ConversationKind::Chat => {
                    if c.record.state == ConversationState::Running {
                        c.emit(ConversationEvent::TurnEnded { interrupted: true });
                        c.emit(ConversationEvent::Error(exit_reason(status)));
                    }
                    c.set_state(ConversationState::Idle);
                }
                ConversationKind::Task if live.cancelled => c.set_state(ConversationState::Cancelled),
                ConversationKind::Task => match live.outcome {
                    Some(Outcome::Questions(batch)) => {
                        c.record.pending = Some(batch.clone());
                        c.record.answers.clear();
                        c.record.waiting_since = Some(now);
                        c.record.expiry_warned = false;
                        if let Some(notice) = &self.config.resume_notice {
                            notice.waiting(&c.record.id, &c.record.project);
                        }
                        c.emit(ConversationEvent::QuestionsAsked(batch));
                        c.set_state(ConversationState::WaitingForAnswers);
                    }
                    Some(Outcome::Done) if status.success() => c.set_state(ConversationState::Done),
                    Some(Outcome::Failed(reason)) => c.set_state(ConversationState::Failed { reason }),
                    Some(Outcome::Done) | None => {
                        c.set_state(ConversationState::Failed { reason: exit_reason(status) });
                    }
                },
            }
        });
    }
}

fn on_chat_result(c: &mut Conversation, result: TurnResult) {
    let interrupted = result.interrupted();
    c.emit(ConversationEvent::TurnEnded { interrupted });
    if result.is_error && !interrupted {
        c.emit(ConversationEvent::Error(result.text.unwrap_or(result.subtype)));
    }
    c.set_state(ConversationState::Idle);
}

/// A Task's run is over once it has a result: close stdin so the process exits, and
/// apply the outcome when it has.
fn on_task_result(c: &mut Conversation, result: TurnResult) {
    c.emit(ConversationEvent::TurnEnded { interrupted: result.interrupted() });
    let outcome = match &result.deferred {
        Some(d) if d.name == hook::QUESTION_TOOL => Outcome::Questions(QuestionBatch::from_tool_input(&d.id, &d.input)),
        Some(d) => Outcome::Failed(format!("the Agent paused on an unexpected tool: {}", d.name)),
        None if result.is_error => Outcome::Failed(format!(
            "the Agent reported an error: {}",
            result.text.clone().unwrap_or_else(|| result.subtype.clone())
        )),
        None => Outcome::Done,
    };
    if let Some(live) = c.process.as_mut() {
        live.outcome = Some(outcome);
        live.stdin.close();
    }
}

fn exit_reason(status: ExitStatus) -> String {
    match status.code {
        Some(code) => format!("the Agent stopped unexpectedly (exit code {code})"),
        None => "the Agent was stopped by a signal".into(),
    }
}
