//! What the Main window's Reconciliation card shows for the Selected repository: where
//! reconciliation stands (adrhub-mcp ADR 0013), the files a Task left undecided, the Blocked
//! Paths the developer can edit (ADR 0012), and the clean-up commit, which runs only after
//! the developer confirms it. GPUI-free; `card_view` draws it.

use adrhub_mcp::{ImportChoice, ImportConflict};

use super::gate::GateStatus;

pub const CARD_TITLE: &str = "Reconciliation";
pub const RECONCILE_LABEL: &str = "Reconcile";
pub const RECONCILE_AGAIN_LABEL: &str = "Reconcile again";
pub const PATHS_LABEL: &str = "Blocked Paths";
pub const NO_PATHS_LABEL: &str = "None yet. Reconciliation finds them, or add one.";
pub const ADD_PATH_LABEL: &str = "Add path…";
pub const CONFIRM_CLEANUP_LABEL: &str = "Delete and commit";
pub const CANCEL_LABEL: &str = "Cancel";
pub const SETTLING_LABEL: &str = "Settling…";

/// One Blocked Path as the card lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedPathRow {
    pub path: String,
    /// How it got on the list, e.g. "Found by reconciliation: Spec Kit specs".
    pub detail: String,
}

/// What the Local DB says about the Project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Enforcement {
    pub reconciled: bool,
    pub blocked: Vec<BlockedPathRow>,
    /// Repo files imported into ADR Hub, which the clean-up commit would delete.
    pub imported: Vec<String>,
}

/// One side of an Import conflict: a decision and where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub heading: String,
    pub title: String,
    pub decision: String,
}

/// An Import conflict (adrhub-mcp ADR 0015) as the card lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportConflictRow {
    pub id: String,
    pub file: String,
    /// Why the Agent could not decide.
    pub reason: String,
    /// The record in ADR Hub first, when the file clashes with one; then the repo's file.
    pub sides: Vec<Side>,
    /// What the User can choose; empty while a choice is being carried out.
    pub choices: Vec<(ImportChoice, &'static str)>,
}

fn choice_label(choice: ImportChoice) -> &'static str {
    match choice {
        ImportChoice::KeepAdrHub => "Keep ADR Hub's",
        ImportChoice::UseRepo => "Use the repo's",
        ImportChoice::KeepBoth => "Keep both",
        ImportChoice::Import => "Import",
        ImportChoice::LeaveOut => "Leave out",
    }
}

fn conflict_row(conflict: &ImportConflict, settling: bool) -> ImportConflictRow {
    let repo = Side {
        heading: format!("In the repo ({})", conflict.status),
        title: conflict.title.clone(),
        decision: conflict.decisions_taken.clone(),
    };
    let hub = conflict.clashes_with.as_ref().map(|id| match &conflict.clash {
        Some(record) => Side {
            heading: format!("In ADR Hub ({})", record.status),
            title: format!("{id}: {}", record.title),
            decision: record.decisions_taken.clone(),
        },
        None => Side { heading: "In ADR Hub".to_owned(), title: format!("{id} is no longer there"), decision: String::new() },
    });
    let offered = ImportChoice::offered(conflict.clashes_with.is_some());
    ImportConflictRow {
        id: conflict.id.clone(),
        file: conflict.file.clone(),
        reason: conflict.reason.clone(),
        sides: hub.into_iter().chain([repo]).collect(),
        choices: if settling { vec![] } else { offered.iter().map(|c| (*c, choice_label(*c))).collect() },
    }
}

/// Everything the card is drawn from.
#[derive(Debug, Clone, Copy)]
pub struct CardInputs<'a> {
    pub gate: &'a GateStatus,
    /// Why the last Task ended without being Done, if it did.
    pub stopped: Option<&'a str>,
    /// Files the last finished Task left undecided; `None` before any finished.
    pub undecided: Option<&'a [String]>,
    /// `None` while it is being read, or if it could not be.
    pub enforcement: Option<&'a Enforcement>,
    /// The Import conflicts the User has not settled.
    pub conflicts: &'a [ImportConflict],
    /// The one being settled right now.
    pub settling: Option<&'a str>,
    pub confirming_cleanup: bool,
    /// The outcome of the developer's last action, e.g. an error.
    pub message: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Working,
    Warning,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cleanup {
    Hidden,
    /// The button that asks for confirmation.
    Offer(String),
    Confirm { question: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardModel {
    pub tone: Tone,
    pub status: String,
    pub conflicts: Vec<ImportConflictRow>,
    pub undecided: Vec<String>,
    /// The Reconcile button's label; `None` while a Task runs.
    pub reconcile: Option<&'static str>,
    pub paths: Vec<BlockedPathRow>,
    pub cleanup: Cleanup,
    pub message: Option<String>,
}

impl CardModel {
    /// Every text the card draws.
    pub fn texts(&self) -> Vec<String> {
        let mut texts = vec![CARD_TITLE.to_owned(), self.status.clone()];
        for row in &self.conflicts {
            texts.extend([row.file.clone(), row.reason.clone()]);
            for side in &row.sides {
                texts.extend([side.heading.clone(), side.title.clone(), side.decision.clone()]);
            }
            if row.choices.is_empty() {
                texts.push(SETTLING_LABEL.to_owned());
            }
            texts.extend(row.choices.iter().map(|(_, label)| (*label).to_owned()));
        }
        texts.extend(self.undecided.iter().cloned());
        texts.extend(self.reconcile.map(str::to_owned));
        texts.push(PATHS_LABEL.to_owned());
        if self.paths.is_empty() {
            texts.push(NO_PATHS_LABEL.to_owned());
        }
        for row in &self.paths {
            texts.extend([row.path.clone(), row.detail.clone()]);
        }
        texts.push(ADD_PATH_LABEL.to_owned());
        match &self.cleanup {
            Cleanup::Hidden => {}
            Cleanup::Offer(label) => texts.push(label.clone()),
            Cleanup::Confirm { question } => {
                texts.extend([question.clone(), CONFIRM_CLEANUP_LABEL.to_owned(), CANCEL_LABEL.to_owned()])
            }
        }
        texts.extend(self.message.clone());
        texts
    }
}

fn files(n: usize) -> String {
    if n == 1 { "1 file".to_owned() } else { format!("{n} files") }
}

/// Builds the card from where reconciliation stands.
pub fn card_model(inputs: CardInputs) -> CardModel {
    let running = matches!(inputs.gate, GateStatus::Held { .. }) && inputs.stopped.is_none();
    let reconciled = inputs.enforcement.is_some_and(|e| e.reconciled);
    let undecided: Vec<String> = match inputs.undecided {
        // The files of Import conflicts are shown with their conflict.
        Some(files) if !reconciled => {
            files.iter().filter(|f| !inputs.conflicts.iter().any(|c| c.file == **f)).cloned().collect()
        }
        _ => vec![],
    };
    let (tone, status) = if running {
        (
            Tone::Working,
            "Reconciling… A Task is deciding how each file comes into ADR Hub; the Initial Upload waits.".to_owned(),
        )
    } else if let Some(why) = inputs.stopped {
        (
            Tone::Warning,
            format!("Reconciliation stopped: {why}. What it decided is kept; reconcile again to go on with the rest."),
        )
    } else if inputs.enforcement.is_none() {
        (Tone::Warning, "Could not read this repository's reconciliation from the Local DB.".to_owned())
    } else if !inputs.conflicts.is_empty() {
        let (n, them) = match inputs.conflicts.len() {
            1 => ("1 file needs".to_owned(), "it"),
            n => (format!("{n} files need"), "each"),
        };
        (Tone::Warning, format!("{n} your decision. The Initial Upload waits until you have settled {them}."))
    } else if reconciled {
        (
            Tone::Done,
            "Reconciled. Claude Code is kept on ADR Hub here: the Blocked Paths below can't be read or written."
                .to_owned(),
        )
    } else if !undecided.is_empty() {
        (
            Tone::Warning,
            format!(
                "Not reconciled: {} under the Blocked Paths still undecided. Reconcile again, or change the paths.",
                files(undecided.len())
            ),
        )
    } else {
        (
            Tone::Neutral,
            "Not reconciled yet, so nothing is enforced. Reconciling brings this repository's decisions, Specs \
             and glossary into ADR Hub."
                .to_owned(),
        )
    };
    let reconcile = match () {
        _ if running => None,
        _ if reconciled || inputs.stopped.is_some() || inputs.undecided.is_some() => Some(RECONCILE_AGAIN_LABEL),
        _ => Some(RECONCILE_LABEL),
    };
    let imported = inputs.enforcement.map_or(&[][..], |e| &e.imported[..]);
    let cleanup = match () {
        _ if !reconciled || imported.is_empty() || running => Cleanup::Hidden,
        _ if inputs.confirming_cleanup => Cleanup::Confirm {
            question: format!(
                "Delete {} imported into ADR Hub and commit the deletion, with a note in CLAUDE.md? Files left \
                 out stay. {}",
                files(imported.len()),
                imported.join(", ")
            ),
        },
        _ if imported.len() == 1 => Cleanup::Offer("Remove 1 imported file from the repo…".to_owned()),
        _ => Cleanup::Offer(format!("Remove {} imported files from the repo…", imported.len())),
    };
    CardModel {
        tone,
        status,
        conflicts: inputs.conflicts.iter().map(|c| conflict_row(c, inputs.settling == Some(c.id.as_str()))).collect(),
        undecided,
        reconcile,
        paths: inputs.enforcement.map(|e| e.blocked.clone()).unwrap_or_default(),
        cleanup,
        message: inputs.message.map(str::to_owned),
    }
}


#[cfg(test)]
mod tests {
    use adrhub_agent::ConversationId;

    use super::*;

    fn row(path: &str) -> BlockedPathRow {
        BlockedPathRow { path: path.into(), detail: "Added by you".into() }
    }

    fn inputs<'a>(gate: &'a GateStatus, enforcement: Option<&'a Enforcement>) -> CardInputs<'a> {
        CardInputs { gate, stopped: None, undecided: None, enforcement, conflicts: &[], settling: None, confirming_cleanup: false, message: None }
    }

    #[test]
    fn before_any_reconciliation_it_offers_to_reconcile_and_says_nothing_is_enforced() {
        let local = Enforcement::default();
        let model = card_model(inputs(&GateStatus::NotStarted, Some(&local)));
        assert_eq!(model.tone, Tone::Neutral);
        assert!(model.status.contains("Not reconciled"), "{}", model.status);
        assert!(model.status.contains("nothing is enforced"), "{}", model.status);
        assert_eq!(model.reconcile, Some(RECONCILE_LABEL));
        assert_eq!(model.cleanup, Cleanup::Hidden);
        assert!(model.texts().contains(&NO_PATHS_LABEL.to_owned()));
    }

    #[test]
    fn while_a_task_runs_it_cannot_be_started_again() {
        let held = GateStatus::Held { task: ConversationId("t-1".into()) };
        let model = card_model(inputs(&held, Some(&Enforcement::default())));
        assert_eq!(model.tone, Tone::Working);
        assert!(model.status.contains("Reconciling"), "{}", model.status);
        assert_eq!(model.reconcile, None);
    }

    fn conflict(file: &str, clash: bool) -> ImportConflict {
        ImportConflict {
            id: format!("id-{file}"),
            file: file.into(),
            reason: "Both look current".into(),
            title: "Use Postgres".into(),
            status: "accepted".into(),
            problem_statement: "Why".into(),
            decisions_taken: "Postgres for orders.".into(),
            clashes_with: clash.then(|| "x_ADR_1_mongo".into()),
            clash: None,
        }
    }

    #[test]
    fn a_clash_shows_both_decisions_and_a_lone_file_only_its_own_with_the_choices_that_fit() {
        let conflicts = [conflict("a.md", true), conflict("b.md", false)];
        let local = Enforcement::default();
        let undecided = vec!["a.md".to_owned(), "specs/x.md".to_owned()];
        let gate = GateStatus::AwaitingUser { task: ConversationId("t".into()) };
        let model = card_model(CardInputs { conflicts: &conflicts, undecided: Some(&undecided), ..inputs(&gate, Some(&local)) });
        assert_eq!(model.tone, Tone::Warning);
        assert!(model.status.contains("2 files need your decision") && model.status.contains("Initial Upload waits"), "{}", model.status);
        let labels = |i: usize| model.conflicts[i].choices.iter().map(|(_, l)| *l).collect::<Vec<_>>();
        assert_eq!(labels(0), ["Keep ADR Hub's", "Use the repo's", "Keep both"]);
        assert_eq!(labels(1), ["Import", "Leave out"]);
        assert_eq!((model.conflicts[0].sides.len(), model.conflicts[1].sides.len()), (2, 1));
        assert_eq!(model.conflicts[0].reason, "Both look current");
        assert_eq!(model.undecided, ["specs/x.md"], "a conflict's file is not listed twice");
        assert_eq!(model.reconcile, Some(RECONCILE_AGAIN_LABEL));
    }

    #[test]
    fn a_conflict_being_settled_offers_no_choice() {
        let conflicts = [conflict("a.md", true), conflict("b.md", false)];
        let local = Enforcement::default();
        let model = card_model(CardInputs {
            conflicts: &conflicts,
            settling: Some("id-a.md"),
            ..inputs(&GateStatus::NotStarted, Some(&local))
        });
        assert!(model.conflicts[0].choices.is_empty() && !model.conflicts[1].choices.is_empty());
        assert!(model.texts().contains(&SETTLING_LABEL.to_owned()));
    }

    #[test]
    fn a_task_that_failed_says_why_and_can_be_started_again() {
        let held = GateStatus::Held { task: ConversationId("t-1".into()) };
        let local = Enforcement::default();
        let model = card_model(CardInputs { stopped: Some("your usage limit is reached"), ..inputs(&held, Some(&local)) });
        assert_eq!(model.tone, Tone::Warning);
        assert!(model.status.contains("your usage limit is reached"), "{}", model.status);
        assert_eq!(model.reconcile, Some(RECONCILE_AGAIN_LABEL));
    }

    #[test]
    fn undecided_files_are_listed_with_a_way_to_reconcile_again() {
        let undecided = vec!["specs/001/spec.md".to_owned(), "CONTEXT.md".to_owned()];
        let local = Enforcement { blocked: vec![row("specs/"), row("CONTEXT.md")], ..Default::default() };
        let model = card_model(CardInputs {
            undecided: Some(&undecided),
            ..inputs(&GateStatus::Released, Some(&local))
        });
        assert_eq!(model.tone, Tone::Warning);
        assert!(model.status.contains("2 files"), "{}", model.status);
        assert_eq!(model.undecided, undecided);
        assert_eq!(model.reconcile, Some(RECONCILE_AGAIN_LABEL));
        assert_eq!(model.cleanup, Cleanup::Hidden, "nothing is cleaned up before it is Reconciled");
    }

    #[test]
    fn a_reconciled_project_says_it_is_enforced_and_offers_the_cleanup() {
        let local = Enforcement {
            reconciled: true,
            blocked: vec![row("docs/adr/")],
            imported: vec!["docs/adr/0001.md".into(), "docs/adr/0002.md".into()],
        };
        let model = card_model(inputs(&GateStatus::Released, Some(&local)));
        assert_eq!(model.tone, Tone::Done);
        assert!(model.status.contains("Reconciled"), "{}", model.status);
        assert_eq!(model.paths, local.blocked);
        assert_eq!(model.reconcile, Some(RECONCILE_AGAIN_LABEL));
        assert_eq!(model.cleanup, Cleanup::Offer("Remove 2 imported files from the repo…".into()));
    }

    #[test]
    fn the_cleanup_asks_before_it_deletes_anything() {
        let local = Enforcement { reconciled: true, imported: vec!["docs/adr/0001.md".into()], ..Default::default() };
        let model = card_model(CardInputs { confirming_cleanup: true, ..inputs(&GateStatus::Released, Some(&local)) });
        let Cleanup::Confirm { question } = &model.cleanup else { panic!("{:?}", model.cleanup) };
        assert!(question.contains("1 file") && question.contains("commit"), "{question}");
        assert!(question.contains("docs/adr/0001.md"), "{question}");
    }

    #[test]
    fn a_reconciled_project_with_nothing_imported_offers_no_cleanup() {
        let local = Enforcement { reconciled: true, ..Default::default() };
        assert_eq!(card_model(inputs(&GateStatus::Released, Some(&local))).cleanup, Cleanup::Hidden);
    }

    #[test]
    fn an_unreadable_local_db_and_the_last_message_are_shown() {
        let model = card_model(CardInputs { message: Some("Committed."), ..inputs(&GateStatus::NotStarted, None) });
        assert!(model.status.contains("Could not read"), "{}", model.status);
        assert_eq!(model.message.as_deref(), Some("Committed."));
    }
}
