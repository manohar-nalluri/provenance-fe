//! Trying a turn again after an ACP connection broke off. Headless never does.
//!
//! Only a crash or a broken connection leads here: being signed out, out of usage or unsafe
//! would only fail again. A new try is always on the Conversation's own Connection.

use std::thread;

use super::*;

/// Sent instead of the goal when a Task goes on in the session it already worked in.
const CONTINUE: &str = "The connection broke off while you were working, and has been restored. Go on from where you \
                        stopped. Do not repeat what is already done: go on with only the files that have no decision yet. \
                        A tool that answers that a file was already decided means it is settled.";

impl Shared {
    /// The connection of `c` broke off: try its turn again, or end it.
    pub(super) fn on_lost(self: &Arc<Self>, c: &mut Conversation, reason: String) {
        if c.record.state != ConversationState::Running {
            return;
        }
        // Part of a Chat's reply has been shown; sending again would answer twice.
        let may_repeat = !c.turn.stopped && (c.is_task() || !c.turn.replied);
        let waits = &self.config.retry_waits;
        if let Some(wait) = waits.get(c.turn.retries).copied().filter(|_| may_repeat) {
            c.turn.retries += 1;
            if let Some(stats) = &mut c.record.stats {
                stats.retries += 1;
            }
            let due = c.next_generation;
            let retry = (Agent { shared: self.clone(), pinned: None }, c.record.id.clone());
            let timer = thread::Builder::new().name("agent-retry".into()).spawn(move || {
                thread::sleep(wait);
                retry.0.retry(&retry.1, due);
            });
            if timer.is_ok() {
                c.retry_due = Some(due);
                c.save();
                c.emit(ConversationEvent::Retrying {
                    attempt: c.turn.retries as u32,
                    of: waits.len() as u32,
                    after: wait,
                });
                return;
            }
        }
        self.give_up(c, reason);
    }

    /// Ends the turn that broke off.
    fn give_up(&self, c: &mut Conversation, reason: String) {
        if c.turn.stopped && !c.is_task() {
            c.emit(ConversationEvent::TurnEnded { interrupted: true });
            c.set_state(ConversationState::Idle);
            return;
        }
        let reason = match c.turn.retries {
            0 => reason,
            1 => format!("{reason}, also after trying again"),
            n => format!("{reason}, also after trying {n} more times"),
        };
        c.failed(FailureKind::Connection.into());
        if c.is_task() {
            c.set_state(ConversationState::Failed { reason });
        } else {
            c.emit(ConversationEvent::TurnEnded { interrupted: true });
            c.emit(ConversationEvent::Error(reason));
            c.emit(ConversationEvent::RetryOffered);
            c.set_state(ConversationState::Idle);
        }
    }
}

impl Agent {
    /// Takes the turn again, unless it was stopped or overtaken during the wait.
    fn retry(&self, id: &ConversationId, due: u64) {
        // Before taking the lock: what this Agent needs may have to be downloaded again.
        let ready = self.prepare(Some(id), &|_| {});
        let mut conversations = self.shared.conversations.lock().unwrap();
        let Some(c) = conversations.get_mut(id).filter(|c| c.retry_due == Some(due)) else { return };
        c.retry_due = None;
        let goes_on = c.is_task() && !c.record.toolless && c.record.agent_session.is_some();
        let prompt = if goes_on { CONTINUE.to_owned() } else { c.turn.prompt.clone() };
        let sent = ready.and_then(|_| self.spawn(c, Launch::Resume)).and_then(|()| c.link()?.prompt(&prompt));
        if let Err(e) = sent {
            // Not a broken connection: the Agent could not be started at all.
            c.process = None;
            self.shared.give_up(c, e.to_string());
        }
    }
}
