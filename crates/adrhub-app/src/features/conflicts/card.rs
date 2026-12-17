//! What the Main window's Reconciliation card shows for the Selected repository: where
//! reconciliation stands (adrhub-mcp ADR 0013), the files a Task left undecided, the Blocked
//! Paths the developer can edit (ADR 0012), and the clean-up commit, which runs only after
//! the developer confirms it. GPUI-free; `card_view` draws it.

use super::gate::GateStatus;

pub const CARD_TITLE: &str = "Reconciliation";
pub const RECONCILE_LABEL: &str = "Reconcile";
pub const RECONCILE_AGAIN_LABEL: &str = "Reconcile again";
pub const PATHS_LABEL: &str = "Blocked Paths";
pub const NO_PATHS_LABEL: &str = "None yet. Reconciliation finds them, or add one.";
pub const ADD_PATH_LABEL: &str = "Add path…";
pub const CONFIRM_CLEANUP_LABEL: &str = "Delete and commit";
pub const CANCEL_LABEL: &str = "Cancel";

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

/// Everything the card is drawn from.
#[derive(Debug, Clone, Copy)]
pub struct CardInputs<'a> {
    pub gate: &'a GateStatus,
    /// Files the last finished Task left undecided; `None` before any finished.
    pub undecided: Option<&'a [String]>,
    /// `None` while it is being read, or if it could not be.
    pub enforcement: Option<&'a Enforcement>,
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
    let running = matches!(inputs.gate, GateStatus::Held { .. });
    let reconciled = inputs.enforcement.is_some_and(|e| e.reconciled);
    let undecided: Vec<String> = match inputs.undecided {
        Some(files) if !reconciled => files.to_vec(),
        _ => vec![],
    };
    let (tone, status) = if running {
        (
            Tone::Working,
            "Reconciling… A Task is deciding how each file comes into ADR Hub; the Initial Upload waits.".to_owned(),
        )
    } else if inputs.enforcement.is_none() {
        (Tone::Warning, "Could not read this repository's reconciliation from the Local DB.".to_owned())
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
        _ if reconciled || inputs.undecided.is_some() => Some(RECONCILE_AGAIN_LABEL),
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
        CardInputs { gate, undecided: None, enforcement, confirming_cleanup: false, message: None }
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
