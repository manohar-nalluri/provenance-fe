//! The reconciliation Task: settle every Conflict between a Project's local ADRs and
//! its hub ADRs before the Initial Upload (Manohar-ADR-002).

use std::{fmt::Write as _, sync::Arc, thread};

use adrhub_agent::{Agent, AgentError, ConversationEvent, ConversationId, Events, Project, ResumeNotice, Started};
use adrhub_domain::{Adr, Origin, ProjectId};
use adrhub_store::{AdrStore, StoreError, TaskJournal};

use super::gate::InitialUploadGate;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReconcileError {
    #[error(transparent)]
    Agent(#[from] AgentError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Starts reconciliation Tasks and keeps the Initial Upload gate in step with them.
/// Nothing here starts a Task by itself: the User must ask, so their Claude usage is
/// never spent without them.
pub struct Reconciliation {
    agent: Agent,
    store: Arc<dyn AdrStore>,
    gate: Arc<InitialUploadGate>,
}

impl Reconciliation {
    pub fn new(agent: Agent, store: Arc<dyn AdrStore>, gate: Arc<InitialUploadGate>) -> Self {
        Self { agent, store, gate }
    }

    /// Start reconciling `project` (an explicit User action). The returned stream
    /// carries every event of the Task (Questions, state changes, …).
    pub fn start(&self, project: &Project) -> Result<Started, ReconcileError> {
        let local: Vec<Adr> = self.store.list(&project.id, Origin::Local)?.into_iter().map(|s| s.adr).collect();
        let hub: Vec<Adr> = self.store.list(&project.id, Origin::Hub)?.into_iter().map(|s| s.adr).collect();
        let started = self.agent.start_task(project.clone(), &reconciliation_goal(&project.id, &local, &hub))?;
        self.gate.hold(&project.id, started.id.clone());
        let events = self.follow(project.id.clone(), started.id.clone(), started.events);
        Ok(Started { id: started.id, events })
    }

    /// After a restart, follow the reconciliation Tasks that still hold a Project's
    /// Initial Upload, so it is released when they finish.
    pub fn reattach(&self) {
        for (project, task) in self.gate.held() {
            let Ok(events) = self.agent.subscribe(&task) else { continue };
            if let Some(state) = self.agent.state(&task) {
                self.gate.observe(&project, &task, &state);
            }
            drop(self.follow(project, task, events));
        }
    }

    /// Keep the gate in step with the Task, passing every event on to the caller.
    fn follow(&self, project: ProjectId, task: ConversationId, source: Events) -> Events {
        let (tx, rx) = async_channel::unbounded();
        let gate = self.gate.clone();
        thread::spawn(move || {
            while let Ok(event) = source.recv_blocking() {
                if let ConversationEvent::StateChanged(state) = &event {
                    gate.observe(&project, &task, state);
                }
                let _ = tx.try_send(event);
            }
        });
        rx
    }
}

/// Local and hub ADRs that share an ADR ID: Conflicts that must always be settled.
pub fn same_id_conflicts<'a>(local: &'a [Adr], hub: &'a [Adr]) -> Vec<(&'a Adr, &'a Adr)> {
    local.iter().filter_map(|l| hub.iter().find(|h| h.id == l.id).map(|h| (l, h))).collect()
}

/// The Task's goal: what to do, where to look, and the Conflicts known up front.
pub fn reconciliation_goal(project: &ProjectId, local: &[Adr], hub: &[Adr]) -> String {
    let mut prompt = format!(
        "Reconcile the local ADRs of the Project {project} with its ADRs on the hub, before the Initial Upload.\n\n\
         There are {} local ADRs and {} hub ADRs. Use the provenance tools: list_local_adrs and list_hub_adrs \
         list every ADR, and read_adr reads one in full.\n\n\
         A Conflict is a local ADR and a hub ADR that cannot both stand as they are: they share an ADR ID, or \
         their decisions contradict each other, even when their Affects paths differ. Judge every pair yourself.\n\n",
        local.len(),
        hub.len()
    );
    let conflicts = same_id_conflicts(local, hub);
    if conflicts.is_empty() {
        prompt.push_str("No local ADR shares an ADR ID with a hub ADR.\n\n");
    } else {
        prompt.push_str("These local and hub ADRs share an ADR ID. Each is a Conflict you must settle:\n");
        for (l, h) in conflicts {
            let _ = writeln!(prompt, "- {}: local \"{}\" / hub \"{}\"", l.id, l.title, h.title);
        }
        prompt.push('\n');
    }
    prompt.push_str(
        "Settle each Conflict with one of these outcomes:\n\
         - both stand: change nothing;\n\
         - the local ADR Supersedes the hub ADR (supersede_adrs, newer = the local ADR);\n\
         - the hub ADR Supersedes the local ADR (supersede_adrs, newer = the hub ADR);\n\
         - the local ADR is Rejected (reject_local_adr). It is left out of the upload and its file stays.\n\
         Give a reason with every change; it goes in the change log. Do not edit files.\n\
         Ask with AskUserQuestion only when you cannot decide. Put all your doubts in one batch, each with choices.\n\
         When every Conflict is settled, reply with a short summary of what you did.",
    );
    prompt
}

/// Tells a resumed Task which ADRs it had read or changed have changed while it
/// waited for Answers, so it re-reads them instead of acting on stale copies.
pub struct ChangedAdrsNotice {
    pub store: Arc<dyn AdrStore>,
    pub journal: Arc<dyn TaskJournal>,
}

impl ChangedAdrsNotice {
    /// The ADRs the Task saw whose stored copy has moved on since.
    pub fn changed(&self, task: &ConversationId, project: &Project) -> Vec<String> {
        let seen = self.journal.seen(task.as_str()).unwrap_or_default();
        seen.into_iter()
            .filter(|(adr, revision)| match self.store.get(&project.id, adr) {
                Ok(Some(now)) => now.revision != *revision,
                Ok(None) => true,
                Err(_) => false,
            })
            .map(|(adr, _)| adr.to_string())
            .collect()
    }
}

impl ResumeNotice for ChangedAdrsNotice {
    fn notice(&self, task: &ConversationId, project: &Project) -> Option<String> {
        let changed = self.changed(task, project);
        if changed.is_empty() {
            return None;
        }
        Some(format!(
            "While you waited for Answers, these ADRs you had looked at changed: {}. Re-read them before acting on them.",
            changed.join(", ")
        ))
    }
}
