//! Launching the Agent on a Conversation's own Connection, and turning what it reports into
//! events and state changes.

use super::{
    acp::AcpLink,
    headless::HeadlessLink,
    link::{Report, TurnOutcome},
    *,
};

impl Agent {
    /// Launch the Agent for `conversation`, refusing if it already has a process.
    pub(super) fn spawn(&self, conversation: &mut Conversation, how: Launch) -> Result<(), AgentError> {
        if conversation.process.is_some() {
            return Err(AgentError::AlreadyRunning);
        }
        let generation = conversation.next_generation;
        let (shared, id) = (self.shared.clone(), conversation.record.id.clone());
        let on_report = move |report| shared.on_report(&id, generation, report);
        let link: Box<dyn Link> = match conversation.record.connection {
            Connection::Headless => Box::new(self.open_headless(&conversation.record, how, on_report)?),
            // A failure here never falls back to Headless (Manohar-ADR-005).
            Connection::Acp => Box::new(AcpLink::open(
                self.shared.config.driver.as_ref(),
                self.session_spec(&conversation.record)?,
                on_report,
            )?),
        };
        conversation.next_generation += 1;
        conversation.process = Some(Live { generation, link, handoff: None, outcome: None, cancelled: false, ready: false, session: None });
        Ok(())
    }

    fn open_headless(
        &self,
        record: &ConversationRecord,
        how: Launch,
        on_report: impl Fn(Report) + Send + 'static,
    ) -> Result<HeadlessLink, AgentError> {
        let config = &self.shared.config;
        let spec = LaunchSpec {
            program: config.program.clone(),
            args: launch::arguments(record.id.as_str(), how, &record.setup, &config.extra_args),
            working_folder: record.project.working_folder.clone(),
            env: match (&config.task_env, &record.kind) {
                (Some(name), ConversationKind::Task) => vec![(name.clone(), record.id.as_str().to_owned())],
                _ => vec![],
            },
        };
        HeadlessLink::open(config.driver.as_ref(), &spec, record.kind, record.project.clone(), on_report)
    }
}

impl Shared {
    /// Applies a report, unless it is from an earlier process than the current one.
    fn on_report(self: &Arc<Self>, id: &ConversationId, generation: u64, report: Report) {
        let mut conversations = self.conversations.lock().unwrap();
        let Some(c) = conversations.get_mut(id) else { return };
        if c.process.as_ref().map(|p| p.generation) != Some(generation) {
            return;
        }
        if !matches!(report, Report::Ready { .. } | Report::Exited { .. }) {
            c.turn.replied = true;
            if let Some(session) = c.process.as_mut().and_then(|live| live.session.take())
                && c.record.agent_session.as_ref() != Some(&session)
            {
                c.record.agent_session = Some(session);
                c.save();
            }
        }
        match report {
            Report::Ready { session_id } => {
                if let Some(live) = c.process.as_mut() {
                    live.ready = true;
                    live.session = Some(session_id);
                }
            }
            Report::Text(text) => c.emit(ConversationEvent::TextDelta(text)),
            Report::Working => {}
            Report::Tool { name, target } => c.emit(ConversationEvent::ToolActivity { tool: name, target }),
            Report::PermissionRequested(request) => c.emit(ConversationEvent::PermissionRequested(request)),
            Report::TurnEnded { interrupted, outcome } => {
                c.emit(ConversationEvent::TurnEnded { interrupted });
                match c.record.kind {
                    ConversationKind::Chat => {
                        if let TurnOutcome::Failed { kind, reason } = outcome {
                            c.failed(kind.into());
                            c.emit(ConversationEvent::Error(reason));
                        }
                        c.set_state(ConversationState::Idle);
                    }
                    // A Task's run is over once it has a result: the outcome is applied when
                    // the process has exited.
                    ConversationKind::Task => {
                        if let Some(live) = c.process.as_mut() {
                            live.outcome = Some(outcome);
                            live.link.finish();
                        }
                    }
                }
            }
            Report::Exited { clean, kind, reason } => self.on_exit(c, clean, kind, reason),
        }
    }

    fn on_exit(self: &Arc<Self>, c: &mut Conversation, clean: bool, kind: FailureKind, reason: String) {
        let Some(live) = c.process.take() else { return };
        if let Some(tool_use_id) = &live.handoff {
            if let Err(e) = hook::remove_handoff(&self.config.answers_dir, tool_use_id) {
                c.emit(ConversationEvent::Error(format!("could not remove handed-over Answers: {e}")));
            }
        }
        let lost = !clean && kind == FailureKind::Connection && c.record.connection == Connection::Acp;
        if lost && !live.cancelled {
            self.on_lost(c, reason);
            return;
        }
        match c.record.kind {
            ConversationKind::Chat => {
                if c.record.state == ConversationState::Running {
                    c.failed(kind.into());
                    c.emit(ConversationEvent::TurnEnded { interrupted: true });
                    c.emit(ConversationEvent::Error(reason));
                }
                c.set_state(ConversationState::Idle);
            }
            ConversationKind::Task if live.cancelled => c.set_state(ConversationState::Cancelled),
            ConversationKind::Task => match live.outcome {
                Some(TurnOutcome::Questions(batch)) => {
                    c.record.pending = Some(batch.clone());
                    c.record.answers.clear();
                    c.record.waiting_since = Some(unix_seconds(self.config.clock.now()));
                    c.record.expiry_warned = false;
                    if let Some(notice) = &self.config.resume_notice {
                        notice.waiting(&c.record.id, &c.record.project);
                    }
                    c.emit(ConversationEvent::QuestionsAsked(batch));
                    c.set_state(ConversationState::WaitingForAnswers);
                }
                Some(TurnOutcome::Finished) if clean => c.set_state(ConversationState::Done),
                Some(TurnOutcome::Failed { kind, reason }) => {
                    c.failed(kind.into());
                    c.set_state(ConversationState::Failed { reason });
                }
                Some(TurnOutcome::Finished) | None => {
                    c.failed(kind.into());
                    c.set_state(ConversationState::Failed { reason });
                }
            },
        }
    }
}
