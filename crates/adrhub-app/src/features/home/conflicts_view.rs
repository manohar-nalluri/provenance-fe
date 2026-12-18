// ADR: Sam-ADR-014
//! What the conflicts card and the Conflicts tab show for one Project: plain rows built from the
//! open conflicts of the Local DB. GPUI-free so it can be tested without a window.

use std::collections::HashSet;

use adrhub_mcp::{
    conflict::{ConflictDoc, ConflictKind},
    AdrDoc,
};

pub const THEIRS_LABEL: &str = "Accept their changes";
pub const SUPERSEDED_LABEL: &str = "Supersede";
pub const NO_CONFLICTS_LABEL: &str = "No open conflicts";
pub const CONFLICTS_TAB_LABEL: &str = "Conflicts";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictRowModel {
    /// The conflict's id as hex text.
    pub id: String,
    /// The hub ADR's id and title.
    pub hub_title: String,
    pub local_title: String,
    pub kind_text: String,
    pub agent_reason: Option<String>,
    /// The hub and local ADR IDs being compared, as `hub ↔ local`.
    pub ids: String,
    /// Every field whose hub and local values differ.
    pub diffs: Vec<FieldDiff>,
}

/// One field that differs between the hub record and the local one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDiff {
    pub field: &'static str,
    pub hub: String,
    pub local: String,
}

fn field_diffs(hub: &AdrDoc, local: &AdrDoc) -> Vec<FieldDiff> {
    let list = |items: &[String]| if items.is_empty() { "none".to_owned() } else { items.join("; ") };
    let status = |adr: &AdrDoc| adr.status.as_str().to_owned();
    let fields: [(&'static str, String, String); 10] = [
        ("Status", status(hub), status(local)),
        ("Title", hub.title.clone(), local.title.clone()),
        ("Problem", hub.problem_statement.clone(), local.problem_statement.clone()),
        ("Decisions", hub.decisions_taken.clone(), local.decisions_taken.clone()),
        ("Alternatives", hub.alternate_decisions.clone(), local.alternate_decisions.clone()),
        ("Consequences", hub.consequences.clone(), local.consequences.clone()),
        ("Affects", list(&hub.affects), list(&local.affects)),
        ("Concepts", list(&hub.concepts), list(&local.concepts)),
        ("Rules", list(&hub.rules), list(&local.rules)),
        ("Author", hub.created_by.clone(), local.created_by.clone()),
    ];
    fields
        .into_iter()
        .filter(|(_, hub, local)| hub != local)
        .map(|(field, hub, local)| FieldDiff { field, hub, local })
        .collect()
}

impl ConflictRowModel {
    /// Returns: the Agent's reason as shown to the User, when there is one.
    // ADR: Sam-ADR-014
    pub fn agent_line(&self) -> Option<String> {
        self.agent_reason
            .as_ref()
            .map(|reason| format!("Agent: {reason}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictCardModel {
    pub title: String,
    pub rows: Vec<ConflictRowModel>,
    /// Ids of the rows whose resolution is running; their buttons are disabled.
    pub resolving: HashSet<String>,
}

/// Converts one open conflict into the row the card shows.
///
/// Args:
///     conflict: The conflict as stored in the Local DB.
///
/// Returns:
///     The row; the Agent's reason is kept only when it has text.
// ADR: Sam-ADR-014
pub fn conflict_row(conflict: &ConflictDoc) -> ConflictRowModel {
    let kind_text = match &conflict.kind {
        ConflictKind::SameIdDifferentContent => "Same ADR, different content".to_owned(),
        ConflictKind::OverlappingAffects { local_adr_id } => {
            format!("Affects overlap with {local_adr_id}")
        }
    };
    ConflictRowModel {
        id: conflict.id.to_hex(),
        hub_title: format!("{}: {}", conflict.hub.adr_id, conflict.hub.title),
        local_title: conflict.local.title.clone(),
        kind_text,
        agent_reason: conflict
            .agent_reason
            .clone()
            .filter(|reason| !reason.trim().is_empty()),
        ids: format!("hub {} ↔ local {}", conflict.hub.adr_id, conflict.local.adr_id),
        diffs: field_diffs(&conflict.hub, &conflict.local),
    }
}

/// Returns: the Conflicts tab label, with the count only when there are open conflicts.
// ADR: Sam-ADR-014
pub fn conflicts_tab_label(count: usize) -> String {
    if count == 0 {
        CONFLICTS_TAB_LABEL.to_owned()
    } else {
        format!("{CONFLICTS_TAB_LABEL} {count}")
    }
}

/// Builds the card, or `None` when there is nothing to settle.
///
/// Args:
///     rows: The open conflicts of the Selected repository's Project.
///     resolving: Ids of the conflicts being resolved right now.
// ADR: Sam-ADR-014
pub fn conflict_card_model(
    rows: &[ConflictRowModel],
    resolving: &HashSet<String>,
) -> Option<ConflictCardModel> {
    if rows.is_empty() {
        return None;
    }
    let noun = if rows.len() == 1 {
        "conflict needs"
    } else {
        "conflicts need"
    };
    Some(ConflictCardModel {
        title: format!("{} {noun} you", rows.len()),
        rows: rows.to_vec(),
        resolving: resolving.clone(),
    })
}

#[cfg(test)]
mod tests {
    use adrhub_mcp::{AdrDoc, ObjectId, conflict::ConflictState};

    use super::*;

    fn timestamp() -> serde_json::Value {
        serde_json::json!({"$date": "2026-01-01T00:00:00Z"})
    }

    fn adr_doc(adr_id: &str, title: &str) -> AdrDoc {
        serde_json::from_value(serde_json::json!({
            "project_id": {"$oid": ObjectId::new().to_hex()},
            "adr_id": adr_id,
            "status": "accepted",
            "title": title,
            "problem_statement": "",
            "decisions_taken": "",
            "alternate_decisions": "",
            "consequences": "",
            "affects": [],
            "concepts": [],
            "rules": [],
            "spec": null,
            "supersedes": [],
            "superseded_by": null,
            "created_by": "a",
            "updated_by": "a",
            "created_at": timestamp(),
            "updated_at": timestamp(),
            "pushed_at": null,
        }))
        .unwrap()
    }

    fn conflict(kind: ConflictKind, reason: Option<&str>) -> ConflictDoc {
        ConflictDoc {
            id: ObjectId::new(),
            project_id: ObjectId::new(),
            hub: adr_doc("ADR_001", "Hub title"),
            local: adr_doc("ADR_009", "Local title"),
            kind,
            state: ConflictState::Open,
            agent_reason: reason.map(str::to_owned),
            created_at: serde_json::from_value(timestamp()).unwrap(),
        }
    }

    #[test]
    fn same_id_row_reads_in_plain_words() {
        let doc = conflict(ConflictKind::SameIdDifferentContent, None);
        let row = conflict_row(&doc);
        assert_eq!(row.id, doc.id.to_hex());
        assert_eq!(row.hub_title, "ADR_001: Hub title");
        assert_eq!(row.local_title, "Local title");
        assert_eq!(row.kind_text, "Same ADR, different content");
    }

    #[test]
    fn overlap_row_names_the_local_adr() {
        let row = conflict_row(&conflict(
            ConflictKind::OverlappingAffects {
                local_adr_id: "ADR_009".to_owned(),
            },
            None,
        ));
        assert_eq!(row.kind_text, "Affects overlap with ADR_009");
    }

    #[test]
    fn agent_reason_is_shown_only_when_present() {
        let with = conflict_row(&conflict(
            ConflictKind::SameIdDifferentContent,
            Some("could not decide"),
        ));
        assert_eq!(
            with.agent_line().as_deref(),
            Some("Agent: could not decide")
        );
        let missing = conflict_row(&conflict(ConflictKind::SameIdDifferentContent, None));
        assert_eq!(missing.agent_line(), None);
        let blank = conflict_row(&conflict(ConflictKind::SameIdDifferentContent, Some("  ")));
        assert_eq!(blank.agent_reason, None);
    }

    fn rows(count: usize) -> Vec<ConflictRowModel> {
        (0..count)
            .map(|_| conflict_row(&conflict(ConflictKind::SameIdDifferentContent, None)))
            .collect()
    }

    #[test]
    fn conflict_card_lists_open_conflicts() {
        let one = conflict_card_model(&rows(1), &HashSet::new()).unwrap();
        assert_eq!(one.title, "1 conflict needs you");
        let three = conflict_card_model(&rows(3), &HashSet::new()).unwrap();
        assert_eq!(three.title, "3 conflicts need you");
        assert_eq!(three.rows.len(), 3);
    }

    #[test]
    fn conflict_tab_label_counts_open_conflicts() {
        assert_eq!(conflicts_tab_label(2), "Conflicts 2");
        assert_eq!(conflicts_tab_label(0), "Conflicts");
    }

    #[test]
    fn no_conflicts_hides_card() {
        assert_eq!(conflict_card_model(&[], &HashSet::new()), None);
    }

    #[test]
    fn card_carries_the_rows_being_resolved() {
        let rows = rows(2);
        let resolving = HashSet::from([rows[0].id.clone()]);
        let card = conflict_card_model(&rows, &resolving).unwrap();
        assert!(card.resolving.contains(&rows[0].id));
        assert!(!card.resolving.contains(&rows[1].id));
    }
}
