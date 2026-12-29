//! Holds a Project's Initial Upload until its reconciliation Task is Done and the User has
//! settled every Import conflict it left (adrhub-mcp ADR 0015).
//!
//! A stand-in until the real Initial Upload exists: it calls `on_release` once the
//! Project may be uploaded. With a file, the gate survives the app quitting, so a
//! Task resumed after a restart still releases the upload when it is Done.

use std::{collections::BTreeMap, fs, path::PathBuf, sync::Mutex};

use adrhub_agent::{ConversationId, ConversationState};
use adrhub_domain::ProjectId;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateStatus {
    /// No reconciliation Task has been started for the Project.
    #[default]
    NotStarted,
    /// The reconciliation Task (`task`) is not Done; the Initial Upload waits.
    Held { task: ConversationId },
    /// The Task (`task`) is Done, but the User must still settle Import conflicts; the Initial
    /// Upload waits.
    AwaitingUser { task: ConversationId },
    /// The reconciliation Task finished; the Initial Upload may run.
    Released,
}

type OnRelease = Box<dyn Fn(&ProjectId) + Send + Sync>;

pub struct InitialUploadGate {
    projects: Mutex<BTreeMap<ProjectId, GateStatus>>,
    file: Option<PathBuf>,
    on_release: OnRelease,
}

impl InitialUploadGate {
    /// An in-memory gate; `on_release` runs the Initial Upload for the Project.
    pub fn new(on_release: impl Fn(&ProjectId) + Send + Sync + 'static) -> Self {
        Self { projects: Mutex::new(BTreeMap::new()), file: None, on_release: Box::new(on_release) }
    }

    /// A gate kept in `file` across restarts.
    pub fn with_file(file: impl Into<PathBuf>, on_release: impl Fn(&ProjectId) + Send + Sync + 'static) -> Self {
        let file = file.into();
        let projects: Vec<(ProjectId, GateStatus)> =
            fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { projects: Mutex::new(projects.into_iter().collect()), file: Some(file), on_release: Box::new(on_release) }
    }

    pub fn status(&self, project: &ProjectId) -> GateStatus {
        self.projects.lock().unwrap().get(project).cloned().unwrap_or(GateStatus::NotStarted)
    }

    pub fn may_upload(&self, project: &ProjectId) -> bool {
        self.status(project) == GateStatus::Released
    }

    /// Whether the Project's Initial Upload must wait.
    pub fn holds(&self, project: &ProjectId) -> bool {
        matches!(self.status(project), GateStatus::Held { .. } | GateStatus::AwaitingUser { .. })
    }

    /// Projects whose Initial Upload is held, with the reconciliation Task it is held for.
    pub(super) fn held(&self) -> Vec<(ProjectId, ConversationId)> {
        self.projects
            .lock()
            .unwrap()
            .iter()
            .filter_map(|(p, s)| match s {
                GateStatus::Held { task } | GateStatus::AwaitingUser { task } => Some((p.clone(), task.clone())),
                _ => None,
            })
            .collect()
    }

    /// A new reconciliation Task started: hold until it is Done.
    pub(super) fn hold(&self, project: &ProjectId, task: ConversationId) {
        let mut projects = self.projects.lock().unwrap();
        projects.insert(project.clone(), GateStatus::Held { task });
        self.save(&projects);
    }

    /// The Task is Done but left Import conflicts: hold until [`Self::settled`].
    pub(super) fn await_user(&self, project: &ProjectId, task: &ConversationId) {
        let mut projects = self.projects.lock().unwrap();
        if projects.get(project) == Some(&GateStatus::Held { task: task.clone() }) {
            projects.insert(project.clone(), GateStatus::AwaitingUser { task: task.clone() });
            self.save(&projects);
        }
    }

    /// The User has settled every Import conflict. Releases only a Project that waited for that.
    pub(super) fn settled(&self, project: &ProjectId) {
        {
            let mut projects = self.projects.lock().unwrap();
            let Some(GateStatus::AwaitingUser { .. }) = projects.get(project) else { return };
            projects.insert(project.clone(), GateStatus::Released);
            self.save(&projects);
        }
        (self.on_release)(project);
    }

    /// Follow the Task's state. Only Done releases; Cancelled, Failed or Expired keep
    /// the gate held until a new reconciliation Task completes.
    pub(super) fn observe(&self, project: &ProjectId, task: &ConversationId, state: &ConversationState) {
        if *state != ConversationState::Done {
            return;
        }
        {
            let mut projects = self.projects.lock().unwrap();
            match projects.get(project) {
                Some(GateStatus::Held { task: current }) if current == task => {}
                _ => return,
            }
            projects.insert(project.clone(), GateStatus::Released);
            self.save(&projects);
        }
        (self.on_release)(project);
    }

    fn save(&self, projects: &BTreeMap<ProjectId, GateStatus>) {
        let Some(file) = &self.file else { return };
        let rows: Vec<(&ProjectId, &GateStatus)> = projects.iter().collect();
        let result = file
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|_| fs::write(file.with_extension("tmp"), serde_json::to_vec(&rows).unwrap_or_default()))
            .and_then(|_| fs::rename(file.with_extension("tmp"), file));
        if let Err(e) = result {
            eprintln!("provenance: could not save the Initial Upload gate: {e}");
        }
    }
}
