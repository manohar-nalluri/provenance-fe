//! Holds a Project's Initial Upload until its reconciliation Task is Done.
//!
//! A stand-in until the real Initial Upload exists: it calls `on_release` once
//! the Project may be uploaded.

use std::{collections::HashMap, sync::Mutex};

use adrhub_agent::{ConversationId, ConversationState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateStatus {
    /// No reconciliation Task has been started for the Project.
    NotStarted,
    /// The reconciliation Task (`task`) is not Done; the Initial Upload waits.
    Held { task: ConversationId },
    /// The reconciliation Task finished; the Initial Upload may run.
    Released,
}

type OnRelease = Box<dyn Fn(&str) + Send + Sync>;

pub struct InitialUploadGate {
    projects: Mutex<HashMap<String, GateStatus>>,
    on_release: OnRelease,
}

impl InitialUploadGate {
    /// `on_release` runs the Initial Upload for the given Project Identifier.
    pub fn new(on_release: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self { projects: Mutex::new(HashMap::new()), on_release: Box::new(on_release) }
    }

    pub fn status(&self, project: &str) -> GateStatus {
        self.projects.lock().unwrap().get(project).cloned().unwrap_or(GateStatus::NotStarted)
    }

    pub fn may_upload(&self, project: &str) -> bool {
        self.status(project) == GateStatus::Released
    }

    /// A new reconciliation Task started: hold until it is Done.
    pub(super) fn hold(&self, project: &str, task: ConversationId) {
        self.projects.lock().unwrap().insert(project.to_owned(), GateStatus::Held { task });
    }

    /// Follow the Task's state. Only Done releases; Cancelled, Failed or Expired keep
    /// the gate held until a new reconciliation Task completes.
    pub(super) fn observe(&self, project: &str, task: &ConversationId, state: &ConversationState) {
        if *state != ConversationState::Done {
            return;
        }
        {
            let mut projects = self.projects.lock().unwrap();
            match projects.get(project) {
                Some(GateStatus::Held { task: current }) if current == task => {}
                _ => return,
            }
            projects.insert(project.to_owned(), GateStatus::Released);
        }
        (self.on_release)(project);
    }
}
