//! The reconciliation Task: before a Project's Initial Upload, decide for each ADR file still in
//! the repo whether it is imported into ADR Hub (as it is, or Superseding a record already
//! there) or left out. Records live in the Local DB, not the repo (adrhub-mcp ADR 0001), and
//! are never edited (ADR 0004): importing only creates new records. Files are never touched.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    thread,
};

use adrhub_agent::{
    Agent, AgentError, AgentKind, Connection, ConversationEvent, ConversationId, ConversationState, Events, Project, ResumeNotice, Started,
};
use adrhub_domain::ProjectId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::gate::{GateStatus, InitialUploadGate};

/// Where a Project keeps its ADR files, relative to the repo root.
pub const ADR_FOLDER: &str = "docs/adr";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReconcileError {
    #[error(transparent)]
    Agent(#[from] AgentError),
    #[error("could not read the records already in ADR Hub: {0}")]
    Hub(String),
    #[error("could not read the Project's ADR files: {0}")]
    Files(String),
}

/// One ADR file in the repo, not yet in ADR Hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdrFile {
    /// Relative to the repo root.
    pub path: String,
    /// The ADR ID the file declares (`id:` line), or its file name.
    pub id: String,
    pub title: String,
    /// The status the file records (`Status:` line), if any.
    pub status: Option<String>,
    /// SHA-256 of the contents, to notice edits.
    pub hash: String,
}

/// A record already in ADR Hub for the Project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubRecord {
    pub adr_id: String,
    pub status: String,
    pub title: String,
    pub superseded_by: Option<String>,
}

/// Reads the records already in ADR Hub (the Local DB) for a Project.
pub trait HubRecords: Send + Sync {
    fn records(&self, project: &Project) -> Result<Vec<HubRecord>, String>;

    /// Marks the Project Reconciled (adrhub-mcp ADR 0013) once every file under its Blocked
    /// Paths has been imported or left out and no Import conflict is open. Returns the files
    /// still undecided, those of open Import conflicts included; empty means it
    /// is now Reconciled and the Enforcement Hooks apply.
    fn mark_reconciled(&self, project: &Project) -> Result<Vec<String>, String>;

    /// Whether the Project has Import conflicts the User has not settled (adrhub-mcp ADR 0015).
    fn has_import_conflicts(&self, project: &Project) -> Result<bool, String>;
}

/// The repo's ADR files, sorted by path. A missing ADR folder means none.
pub fn adr_files(repo: &Path) -> Result<Vec<AdrFile>, String> {
    let mut files = vec![];
    collect(repo, &repo.join(ADR_FOLDER), &mut files).map_err(|e| e.to_string())?;
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn collect(repo: &Path, dir: &Path, out: &mut Vec<AdrFile>) -> std::io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            collect(repo, &path, out)?;
        } else if path.extension().is_some_and(|e| e == "md") {
            let text = fs::read_to_string(&path)?;
            out.push(parse_file(repo, &path, &text));
        }
    }
    Ok(())
}

fn parse_file(repo: &Path, path: &Path, text: &str) -> AdrFile {
    let field = |name: &str| {
        text.lines().find_map(|l| {
            let (key, value) = l.split_once(':')?;
            (key.trim().eq_ignore_ascii_case(name) && !value.trim().is_empty()).then(|| value.trim().to_owned())
        })
    };
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let heading = text.lines().find_map(|l| l.strip_prefix("# ").map(|t| t.trim().to_owned()));
    AdrFile {
        path: path.strip_prefix(repo).unwrap_or(path).display().to_string(),
        id: field("id").unwrap_or_else(|| stem.clone()),
        title: field("title").or(heading).unwrap_or(stem),
        status: field("status").map(|s| s.to_lowercase()),
        hash: hex(&Sha256::digest(text.as_bytes())),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Starts reconciliation Tasks and keeps the Initial Upload gate in step with them.
/// Nothing here starts a Task by itself: the User must ask, so their Claude usage is
/// never spent without them.
pub struct Reconciliation {
    agent: Agent,
    outcome: Arc<TaskOutcome>,
    hub: Arc<dyn HubRecords>,
    gate: Arc<InitialUploadGate>,
}

/// What a finished Task means for its Project.
struct TaskOutcome {
    hub: Arc<dyn HubRecords>,
    gate: Arc<InitialUploadGate>,
    /// Per Project, the files the last Done Task left undecided (empty: Reconciled).
    undecided: Mutex<BTreeMap<ProjectId, Vec<String>>>,
}

impl TaskOutcome {
    fn on_state(&self, project: &ProjectId, checkout: Option<&Project>, task: &ConversationId, state: &ConversationState) {
        let done = *state == ConversationState::Done;
        match checkout {
            Some(checkout) if done && self.waits_for_user(checkout) => {
                self.gate.await_user(project, task);
                // The last one may have been settled just before the gate began to wait for it.
                self.on_settled(checkout);
            }
            _ => self.gate.observe(project, task, state),
        }
        if done && let Some(checkout) = checkout {
            self.mark_reconciled(checkout);
        }
    }

    /// The User settled an Import conflict: the last one lets the Project go on.
    fn on_settled(&self, checkout: &Project) {
        if !self.waits_for_user(checkout) && matches!(self.gate.status(&checkout.id), GateStatus::AwaitingUser { .. }) {
            self.mark_reconciled(checkout);
            self.gate.settled(&checkout.id);
        }
    }

    /// Whether Import conflicts are open. When that cannot be read the upload stays held.
    fn waits_for_user(&self, checkout: &Project) -> bool {
        self.hub.has_import_conflicts(checkout).unwrap_or_else(|e| {
            eprintln!("provenance: could not read the Import conflicts of {}: {e}", checkout.id.0);
            true
        })
    }

    fn mark_reconciled(&self, checkout: &Project) {
        match self.hub.mark_reconciled(checkout) {
            Ok(files) => {
                self.undecided.lock().unwrap().insert(checkout.id.clone(), files);
            }
            Err(e) => eprintln!("provenance: could not mark {} reconciled: {e}", checkout.id.0),
        }
    }
}

impl Reconciliation {
    pub fn new(agent: Agent, hub: Arc<dyn HubRecords>, gate: Arc<InitialUploadGate>) -> Self {
        let outcome = TaskOutcome { hub: hub.clone(), gate: gate.clone(), undecided: Default::default() };
        Self { agent, outcome: Arc::new(outcome), hub, gate }
    }

    /// The files under the Project's Blocked Paths that its last finished reconciliation
    /// Task left undecided: empty once it is Reconciled; `None` before any Task finished.
    pub fn undecided(&self, project: &ProjectId) -> Option<Vec<String>> {
        self.outcome.undecided.lock().unwrap().get(project).cloned()
    }

    /// Why the Task holding `project`'s Initial Upload is over without being Done; `None` while
    /// it goes on.
    pub fn stopped(&self, project: &ProjectId) -> Option<String> {
        let GateStatus::Held { task } = self.gate.status(project) else { return None };
        match self.agent.state(&task) {
            Some(ConversationState::Failed { reason }) => Some(reason),
            Some(ConversationState::Cancelled) => Some("it was cancelled".to_owned()),
            Some(ConversationState::Expired) => Some("it waited too long for Answers".to_owned()),
            // The User went on with it as a Chat.
            Some(ConversationState::Idle) => Some("it became a Chat".to_owned()),
            None => Some("its record is gone".to_owned()),
            Some(ConversationState::Running | ConversationState::WaitingForAnswers | ConversationState::Done) => None,
        }
    }

    /// Call after the User settles an Import conflict of `project`: once none is open, the
    /// Initial Upload is released and the Project is marked Reconciled if nothing else is
    /// undecided.
    pub fn import_conflict_settled(&self, project: &Project) {
        self.outcome.on_settled(project);
    }

    /// Start reconciling `project` (an explicit User action). The returned stream
    /// carries every event of the Task (Questions, state changes, …).
    pub fn start(&self, project: &Project) -> Result<Started, ReconcileError> {
        let files = adr_files(&project.working_folder).map_err(ReconcileError::Files)?;
        let hub = self.hub.records(project).map_err(ReconcileError::Hub)?;
        // The goal is written for the Agent that gets it.
        let agent = self.agent.pinned();
        let mut goal = match agent.connection() {
            Connection::Headless => reconciliation_goal(&project.working_folder, &files, &hub),
            Connection::Acp => reconciliation_goal_without_questions(&project.working_folder, &files, &hub),
        };
        if agent.agent_kind() == AgentKind::Antigravity {
            goal.push_str(&documents_note(documents(&project.working_folder).as_deref()));
        }
        let started = agent.start_task(project.clone(), &goal)?;
        self.gate.hold(&project.id, started.id.clone());
        let events = self.follow(project.id.clone(), started.id.clone(), started.events);
        Ok(Started { id: started.id, events })
    }

    /// After a restart, follow the reconciliation Tasks that still hold a Project's
    /// Initial Upload, so it is released when they finish.
    pub fn reattach(&self) {
        for (project, task) in self.gate.held() {
            let Ok(events) = self.agent.subscribe(&task) else { continue };
            let checkout = self.agent.conversation(&task).map(|c| c.project);
            if let GateStatus::AwaitingUser { .. } = self.gate.status(&project) {
                if let Some(checkout) = &checkout {
                    self.outcome.on_settled(checkout);
                }
                continue;
            }
            // Done while the app was quitting; other states change nothing.
            if self.agent.state(&task) == Some(ConversationState::Done) {
                self.outcome.on_state(&project, checkout.as_ref(), &task, &ConversationState::Done);
            }
            drop(self.follow(project, task, events));
        }
    }

    /// Keep the gate in step with the Task, passing every event on to the caller.
    fn follow(&self, project: ProjectId, task: ConversationId, source: Events) -> Events {
        let (tx, rx) = async_channel::unbounded();
        let outcome = self.outcome.clone();
        let checkout = self.agent.conversation(&task).map(|c| c.project);
        thread::spawn(move || {
            while let Ok(event) = source.recv_blocking() {
                if let ConversationEvent::StateChanged(state) = &event {
                    outcome.on_state(&project, checkout.as_ref(), &task, state);
                }
                let _ = tx.try_send(event);
            }
        });
        rx
    }
}

/// ADR files whose declared ADR ID is already a record in ADR Hub: Conflicts that must be settled.
pub fn same_id_conflicts<'a>(files: &'a [AdrFile], hub: &'a [HubRecord]) -> Vec<(&'a AdrFile, &'a HubRecord)> {
    files.iter().filter_map(|f| hub.iter().find(|h| h.adr_id == f.id).map(|h| (f, h))).collect()
}

/// The Task's goal: what to do, where to look, and the Conflicts known up front.
pub fn reconciliation_goal(repo: &Path, files: &[AdrFile], hub: &[HubRecord]) -> String {
    goal(
        repo,
        files,
        hub,
        "Ask with AskUserQuestion only when you cannot decide. Put all your doubts in one batch, each with choices.\n",
    )
}

/// The goal of a Task that cannot ask: what it is unsure about is left for the User as an
/// Import conflict (adrhub-mcp ADR 0015).
pub fn reconciliation_goal_without_questions(repo: &Path, files: &[AdrFile], hub: &[HubRecord]) -> String {
    goal(
        repo,
        files,
        hub,
        "You cannot ask questions. When you have read an ADR file and still cannot decide, do not guess: \
         leave it for the User with mark_conflict, giving what makes you unsure, the complete record you would \
         import and, if there is one, the record it clashes with. Use it only for real doubt; decide the rest \
         yourself. It is for ADR files only: import a Spec or glossary file or leave it out, and say in the \
         reason what you were unsure about.\n\
         A tool that answers that a file was already decided means it is settled: go on with the next file.\n",
    )
}

/// The repo's Markdown files outside the ADR folder, sorted by path; `None` when Git cannot tell.
pub(super) fn documents(repo: &Path) -> Option<Vec<String>> {
    let listed = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "*.md", "*.mdx"])
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let mut paths: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .split('\0')
        .filter(|path| !path.is_empty() && !Path::new(path).starts_with(ADR_FOLDER))
        .map(String::from)
        .collect();
    paths.sort();
    paths.dedup();
    Some(paths)
}

/// So that a goal stays readable in a repo with very many documents.
const MOST_DOCUMENTS: usize = 400;

/// For an Agent that cannot list folders: where Specs and glossaries could be.
pub(super) fn documents_note(documents: Option<&[String]>) -> String {
    let Some(documents) = documents else {
        return "\n\nYou cannot list folders, and the repo's other Markdown files could not be listed for you. Look \
                for Specs and glossaries where the files you read point to, and say in your summary that others may \
                have been missed.\n"
            .into();
    };
    let mut note = String::from(
        "\n\nYou cannot list folders. Look for Specs and glossaries among the repo's other Markdown files:\n",
    );
    for path in documents.iter().take(MOST_DOCUMENTS) {
        let _ = writeln!(note, "- {path}");
    }
    match documents.len() {
        0 => note.push_str("(there are none)\n"),
        n if n > MOST_DOCUMENTS => {
            let _ = writeln!(note, "and {} more, not listed here: say so in your summary.", n - MOST_DOCUMENTS);
        }
        _ => {}
    }
    note
}

/// `unsure` says what to do about files the Task cannot decide.
fn goal(repo: &Path, files: &[AdrFile], hub: &[HubRecord], unsure: &str) -> String {
    let repo = repo.display();
    let mut goal = format!(
        "Reconcile this Project's ADR files with the records already in ADR Hub, before the Project's \
         Initial Upload. Pass repo_path \"{repo}\" to every ADR Hub tool.\n\n\
         ADR files in the repo ({}), which are not in ADR Hub yet:\n",
        files.len()
    );
    for f in files {
        let status = f.status.as_deref().unwrap_or("no status given");
        let _ = writeln!(goal, "- {} (ADR ID {}, {status}): \"{}\"", f.path, f.id, f.title);
    }
    let _ = write!(
        goal,
        "\nADR Hub already holds {} records for this Project. List them with list_adrs \
         (include_rejected and include_superseded to see all) and read them with get_adr.\n\n\
         A Conflict is an ADR file and a record that cannot both stand as they are: they share an \
         ADR ID, or their decisions contradict each other, even when their Affects differ. Judge \
         every pair yourself; read each file with Read.\n\n",
        hub.len()
    );
    let conflicts = same_id_conflicts(files, hub);
    if conflicts.is_empty() {
        goal.push_str("No ADR file shares an ADR ID with a record in ADR Hub.\n\n");
    } else {
        goal.push_str("These ADR files share an ADR ID with a record in ADR Hub. Each is a Conflict you must settle:\n");
        for (f, h) in conflicts {
            let _ = writeln!(goal, "- {} and record {} (\"{}\", {})", f.path, h.adr_id, h.title, h.status);
        }
        goal.push('\n');
    }
    goal.push_str(
        "The repo may also keep decisions, Specs and glossaries elsewhere, depending on its \
         spec-driven framework. First read get_guide topic `reconciliation`, find every such \
         folder or file, and record them with record_blocked_paths. Then decide every file under \
         them: ADR files as below; Spec files with import_spec_file; glossary files with \
         import_glossary_file; or leave a file out with skip_adr_file. Once every file under \
         them is decided, the Agent is kept away from those paths and uses ADR Hub instead.\n\n",
    );
    goal.push_str(
        "Decide every ADR file with exactly one of:\n\
         - import it as it is (import_adr_file);\n\
         - import it so it Supersedes the records it replaces (import_adr_file with their ADR IDs in supersedes);\n\
         - import it as Superseded by the record in ADR Hub that replaces it (import_adr_file with that record in superseded_by);\n\
         - leave it out, e.g. because it duplicates a record (skip_adr_file).\n\
         When importing, pass the status the file records (pending, accepted or rejected; pending if it gives none). \
         Files are never changed or deleted. Give a reason with every decision; it goes in the change log.\n",
    );
    goal.push_str(unsure);
    goal.push_str("When every file is decided, reply with a short summary of what you did.");
    goal
}

/// What a waiting Task had seen: its Project's ADR files and records.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Snapshot {
    files: BTreeMap<String, String>,
    records: BTreeMap<String, (String, Option<String>)>,
}

/// Tells a resumed Task which ADR files and ADR Hub records changed while it waited for
/// Answers, so it re-reads them instead of acting on stale copies. What it saw is kept in
/// `dir` (one file per Task), so a wait survives the app quitting.
pub struct ChangedAdrsNotice {
    pub dir: PathBuf,
    pub hub: Arc<dyn HubRecords>,
}

impl ChangedAdrsNotice {
    fn snapshot(&self, project: &Project) -> Snapshot {
        let files = adr_files(&project.working_folder).unwrap_or_default();
        let records = self.hub.records(project).unwrap_or_default();
        Snapshot {
            files: files.into_iter().map(|f| (f.path, f.hash)).collect(),
            records: records.into_iter().map(|r| (r.adr_id, (r.status, r.superseded_by))).collect(),
        }
    }

    fn path(&self, task: &ConversationId) -> PathBuf {
        self.dir.join(format!("{task}.json"))
    }

    /// What changed since the Task started waiting, in plain words.
    pub fn changed(&self, task: &ConversationId, project: &Project) -> Vec<String> {
        let Some(before) = fs::read(self.path(task)).ok().and_then(|b| serde_json::from_slice::<Snapshot>(&b).ok())
        else {
            return vec![];
        };
        let now = self.snapshot(project);
        let mut changed = vec![];
        for (path, hash) in &before.files {
            match now.files.get(path) {
                Some(h) if h == hash => {}
                Some(_) => changed.push(format!("the file {path} was edited")),
                None => changed.push(format!("the file {path} was removed")),
            }
        }
        for path in now.files.keys().filter(|p| !before.files.contains_key(*p)) {
            changed.push(format!("the file {path} was added"));
        }
        for (id, (status, by)) in &now.records {
            match before.records.get(id) {
                Some((s, b)) if s == status && b == by => {}
                Some(_) => changed.push(format!("record {id} is now {status}")),
                None => changed.push(format!("record {id} was added ({status})")),
            }
        }
        changed
    }
}

impl ResumeNotice for ChangedAdrsNotice {
    fn waiting(&self, task: &ConversationId, project: &Project) {
        let snapshot = self.snapshot(project);
        let result = fs::create_dir_all(&self.dir)
            .and_then(|_| fs::write(self.path(task), serde_json::to_vec(&snapshot).unwrap_or_default()));
        if let Err(e) = result {
            eprintln!("provenance: could not remember what the waiting Task saw: {e}");
        }
    }

    fn notice(&self, task: &ConversationId, project: &Project) -> Option<String> {
        let changed = self.changed(task, project);
        (!changed.is_empty()).then(|| {
            format!(
                "While you waited for Answers: {}. Re-read them before deciding anything that depends on them.",
                changed.join("; ")
            )
        })
    }
}
