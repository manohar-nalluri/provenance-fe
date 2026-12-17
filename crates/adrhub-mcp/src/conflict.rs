// ADR: Sam-ADR-014
//! Conflicts between a Decision Record received from the hub and the Local DB's unsent ones.

use std::collections::BTreeSet;

use mongodb::bson::{DateTime, oid::ObjectId};
use serde::{Deserialize, Serialize};

use crate::store::{AdrDoc, Status};

/// Why a hub record and a local record cannot both stand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    SameIdDifferentContent,
    OverlappingAffects { local_adr_id: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictState {
    Open,
    ResolvedTheirs,
    ResolvedSuperseded,
}

impl ConflictState {
    pub fn as_str(self) -> &'static str {
        match self {
            ConflictState::Open => "open",
            ConflictState::ResolvedTheirs => "resolved_theirs",
            ConflictState::ResolvedSuperseded => "resolved_superseded",
        }
    }
}

/// A conflict as stored in `conflicts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConflictDoc {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub project_id: ObjectId,
    pub hub: AdrDoc,
    pub local: AdrDoc,
    pub kind: ConflictKind,
    pub state: ConflictState,
    pub agent_reason: Option<String>,
    pub created_at: DateTime,
}

/// The first local record that conflicts with `hub`, with why; see [`detect_all`].
pub fn detect(hub: &AdrDoc, local: &[AdrDoc]) -> Option<(ConflictKind, AdrDoc)> {
    detect_all(hub, local).into_iter().next()
}

/// Every local record that conflicts with `hub`, with why, one entry per local record. Records
/// are compared as the Local DB holds them; nothing is read or written.
///
/// A conflict is either an unsent local record with the hub's ID but different content, or an
/// unsent local record with another ID whose Affects overlap the hub's, with different Rules,
/// while neither is Superseded or Rejected and neither is meant to supersede the other. Records
/// the hub already holds never conflict with each other.
// ADR: Sam-ADR-014
pub fn detect_all(hub: &AdrDoc, local: &[AdrDoc]) -> Vec<(ConflictKind, AdrDoc)> {
    local
        .iter()
        .filter_map(|adr| {
            let kind = if adr.adr_id == hub.adr_id {
                (adr.pushed_at.is_none() && !same_content(adr, hub))
                    .then_some(ConflictKind::SameIdDifferentContent)
            } else {
                (adr.pushed_at.is_none() && overlaps_with_different_rules(hub, adr)).then(|| {
                    ConflictKind::OverlappingAffects {
                        local_adr_id: adr.adr_id.clone(),
                    }
                })
            };
            kind.map(|kind| (kind, adr.clone()))
        })
        .collect()
}

fn overlaps_with_different_rules(hub: &AdrDoc, local: &AdrDoc) -> bool {
    is_live(hub)
        && is_live(local)
        && !hub.supersedes.contains(&local.adr_id)
        && !local.supersedes.contains(&hub.adr_id)
        && affects_overlap(&local.affects, &hub.affects)
        && !same_set(&local.rules, &hub.rules)
}

fn is_live(adr: &AdrDoc) -> bool {
    !matches!(adr.status, Status::Superseded | Status::Rejected)
}

/// Whether every field except the timestamps, `updated_by` and `pushed_at` is equal.
fn same_content(a: &AdrDoc, b: &AdrDoc) -> bool {
    a.adr_id == b.adr_id
        && a.status == b.status
        && a.title == b.title
        && a.problem_statement == b.problem_statement
        && a.decisions_taken == b.decisions_taken
        && a.alternate_decisions == b.alternate_decisions
        && a.consequences == b.consequences
        && same_set(&a.affects, &b.affects)
        && same_set(&a.concepts, &b.concepts)
        && same_set(&a.rules, &b.rules)
        && a.spec == b.spec
        && same_set(&a.supersedes, &b.supersedes)
        && a.superseded_by == b.superseded_by
        && a.created_by == b.created_by
}

fn same_set(a: &[String], b: &[String]) -> bool {
    let a: BTreeSet<&String> = a.iter().collect();
    let b: BTreeSet<&String> = b.iter().collect();
    a == b
}

fn affects_overlap(a: &[String], b: &[String]) -> bool {
    a.iter()
        .any(|left| b.iter().any(|right| paths_overlap(left, right)))
}

/// Equal paths, or one a folder that contains the other.
fn paths_overlap(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim_end_matches('/'), b.trim_end_matches('/'));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b || is_inside(a, b) || is_inside(b, a)
}

fn is_inside(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Backend, db::Db, store};

    fn adr(adr_id: &str) -> AdrDoc {
        AdrDoc {
            project_id: ObjectId::new(),
            adr_id: adr_id.into(),
            status: Status::Accepted,
            title: "title".into(),
            problem_statement: "problem".into(),
            decisions_taken: "decision".into(),
            alternate_decisions: "alternatives".into(),
            consequences: "consequences".into(),
            affects: vec!["src/a.rs".into()],
            concepts: vec![],
            rules: vec!["rule one".into()],
            rule_checks: vec![],
            spec: None,
            supersedes: vec![],
            superseded_by: None,
            created_by: "sam@example.com".into(),
            updated_by: "sam@example.com".into(),
            created_at: DateTime::from_millis(1_000),
            updated_at: DateTime::from_millis(1_000),
            pushed_at: None,
        }
    }

    #[test]
    fn same_id_unsent_differs_is_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut local = adr("A_ADR_001_x");
        local.title = "changed".into();
        let (kind, found) = detect(&hub, &[local.clone()]).unwrap();
        assert_eq!(kind, ConflictKind::SameIdDifferentContent);
        assert_eq!(found.title, "changed");
    }

    #[test]
    fn same_id_pushed_and_differs_is_not_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut local = adr("A_ADR_001_x");
        local.title = "changed".into();
        local.pushed_at = Some(DateTime::from_millis(2_000));
        assert!(detect(&hub, &[local]).is_none());
    }

    #[test]
    fn same_id_unsent_identical_is_not_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut local = adr("A_ADR_001_x");
        local.updated_at = DateTime::from_millis(9_000);
        local.updated_by = "other@example.com".into();
        local.created_at = DateTime::from_millis(5);
        assert!(detect(&hub, &[local]).is_none());
    }

    #[test]
    fn different_id_overlap_rules_differ_is_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut local = adr("A_ADR_002_y");
        local.rules = vec!["another rule".into()];
        let (kind, found) = detect(&hub, &[local]).unwrap();
        assert_eq!(
            kind,
            ConflictKind::OverlappingAffects {
                local_adr_id: "A_ADR_002_y".into()
            }
        );
        assert_eq!(found.adr_id, "A_ADR_002_y");
    }

    #[test]
    fn different_id_overlap_same_rules_is_not_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut hub_two_rules = hub.clone();
        hub_two_rules.rules = vec!["b".into(), "a".into()];
        let mut local = adr("A_ADR_002_y");
        local.rules = vec!["a".into(), "b".into()];
        assert!(detect(&hub_two_rules, &[local]).is_none());
    }

    #[test]
    fn overlap_with_superseded_local_is_not_conflict() {
        let hub = adr("A_ADR_001_x");
        for status in [Status::Superseded, Status::Rejected] {
            let mut local = adr("A_ADR_002_y");
            local.rules = vec!["another rule".into()];
            local.status = status;
            assert!(detect(&hub, &[local]).is_none());
        }
        let mut hub_rejected = adr("A_ADR_001_x");
        hub_rejected.status = Status::Rejected;
        let mut local = adr("A_ADR_002_y");
        local.rules = vec!["another rule".into()];
        assert!(detect(&hub_rejected, &[local]).is_none());
    }

    #[test]
    fn folder_prefix_counts_as_overlap() {
        let mut hub = adr("A_ADR_001_x");
        hub.affects = vec!["src/".into()];
        let mut local = adr("A_ADR_002_y");
        local.rules = vec!["another rule".into()];
        assert!(detect(&hub, &[local.clone()]).is_some());
        hub.affects = vec!["src".into()];
        assert!(detect(&hub, &[local.clone()]).is_some());
        local.affects = vec!["srcother/b.rs".into()];
        assert!(detect(&hub, &[local]).is_none());
    }

    #[test]
    fn overlap_with_a_pushed_local_is_not_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut local = adr("A_ADR_002_y");
        local.rules = vec!["another rule".into()];
        local.pushed_at = Some(DateTime::from_millis(2_000));
        assert!(detect(&hub, &[local]).is_none());
    }

    #[test]
    fn overlap_with_an_unsent_local_is_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut local = adr("A_ADR_002_y");
        local.rules = vec!["another rule".into()];
        assert!(detect(&hub, &[local]).is_some());
    }

    #[test]
    fn disjoint_affects_is_not_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut local = adr("A_ADR_002_y");
        local.affects = vec!["docs/".into()];
        local.rules = vec!["another rule".into()];
        assert!(detect(&hub, &[local]).is_none());
    }

    #[test]
    fn empty_affects_never_overlap() {
        let mut hub = adr("A_ADR_001_x");
        hub.affects = vec![];
        let mut local = adr("A_ADR_002_y");
        local.affects = vec![];
        local.rules = vec!["another rule".into()];
        assert!(detect(&hub, &[local]).is_none());
    }

    #[test]
    fn two_overlapping_locals_give_two_entries() {
        let hub = adr("A_ADR_001_x");
        let mut first = adr("A_ADR_002_y");
        first.rules = vec!["another rule".into()];
        let mut second = adr("A_ADR_003_z");
        second.rules = vec!["third rule".into()];
        let found = detect_all(&hub, &[first, second]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].1.adr_id, "A_ADR_003_z");
    }

    #[test]
    fn same_id_conflict_and_separate_overlap_are_both_reported() {
        let hub = adr("A_ADR_001_x");
        let mut same = adr("A_ADR_001_x");
        same.title = "changed".into();
        let mut overlapping = adr("A_ADR_002_y");
        overlapping.rules = vec!["another rule".into()];
        let found = detect_all(&hub, &[same, overlapping]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0, ConflictKind::SameIdDifferentContent);
        assert!(matches!(
            found[1].0,
            ConflictKind::OverlappingAffects { .. }
        ));
    }

    #[test]
    fn hub_superseding_the_local_is_not_conflict() {
        let mut hub = adr("A_ADR_001_x");
        hub.supersedes = vec!["A_ADR_002_y".into()];
        let mut local = adr("A_ADR_002_y");
        local.rules = vec!["another rule".into()];
        assert!(detect(&hub, &[local]).is_none());
    }

    #[test]
    fn local_superseding_the_hub_is_not_conflict() {
        let hub = adr("A_ADR_001_x");
        let mut local = adr("A_ADR_002_y");
        local.rules = vec!["another rule".into()];
        local.supersedes = vec!["A_ADR_001_x".into()];
        assert!(detect(&hub, &[local]).is_none());
    }

    #[test]
    fn reordered_lists_with_same_id_unsent_is_not_conflict() {
        let mut hub = adr("A_ADR_001_x");
        hub.affects = vec!["a".into(), "b".into()];
        hub.concepts = vec!["c1".into(), "c2".into()];
        hub.supersedes = vec!["s1".into(), "s2".into()];
        let mut local = hub.clone();
        local.affects.reverse();
        local.concepts.reverse();
        local.supersedes.reverse();
        assert!(detect(&hub, &[local]).is_none());
    }

    async fn file_db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&Backend::File(dir.path().join("local.db")))
            .await
            .unwrap();
        (dir, db)
    }

    fn conflict(project_id: ObjectId, hub_id: &str, local_id: &str) -> ConflictDoc {
        let mut hub = adr(hub_id);
        hub.project_id = project_id;
        let mut local = adr(local_id);
        local.project_id = project_id;
        ConflictDoc {
            id: ObjectId::new(),
            project_id,
            hub,
            local,
            kind: ConflictKind::SameIdDifferentContent,
            state: ConflictState::Open,
            agent_reason: None,
            created_at: DateTime::now(),
        }
    }

    #[tokio::test]
    async fn open_conflicts_round_trips_and_filters_by_project() {
        let (_dir, db) = file_db().await;
        let project = ObjectId::new();
        let mine = conflict(project, "A_ADR_001_x", "A_ADR_001_x");
        let theirs = conflict(ObjectId::new(), "A_ADR_001_x", "A_ADR_001_x");
        assert!(store::insert_conflict(&db, &mine).await.unwrap());
        assert!(store::insert_conflict(&db, &theirs).await.unwrap());

        let open = store::open_conflicts(&db, project).await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].id, mine.id);
        assert_eq!(open[0].kind, ConflictKind::SameIdDifferentContent);
        assert_eq!(open[0].hub.adr_id, "A_ADR_001_x");

        let found = store::find_conflict(&db, mine.id).await.unwrap().unwrap();
        assert_eq!(found.local.adr_id, "A_ADR_001_x");
        assert!(
            store::find_conflict(&db, ObjectId::new())
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn duplicate_open_conflict_is_not_inserted_twice() {
        let (_dir, db) = file_db().await;
        let project = ObjectId::new();
        assert!(
            store::insert_conflict(&db, &conflict(project, "A_ADR_001_x", "A_ADR_002_y"))
                .await
                .unwrap()
        );
        assert!(
            !store::insert_conflict(&db, &conflict(project, "A_ADR_001_x", "A_ADR_002_y"))
                .await
                .unwrap()
        );
        assert_eq!(store::open_conflicts(&db, project).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn resolved_conflict_leaves_open_list_and_allows_a_new_open_one() {
        let (_dir, db) = file_db().await;
        let project = ObjectId::new();
        let first = conflict(project, "A_ADR_001_x", "A_ADR_002_y");
        store::insert_conflict(&db, &first).await.unwrap();
        assert!(
            store::set_conflict_state(&db, first.id, ConflictState::ResolvedTheirs)
                .await
                .unwrap()
        );
        assert!(
            store::open_conflicts(&db, project)
                .await
                .unwrap()
                .is_empty()
        );
        let resolved = store::find_conflict(&db, first.id).await.unwrap().unwrap();
        assert_eq!(resolved.state, ConflictState::ResolvedTheirs);
        assert!(
            store::insert_conflict(&db, &conflict(project, "A_ADR_001_x", "A_ADR_002_y"))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn set_conflict_state_on_a_missing_conflict_returns_false() {
        let (_dir, db) = file_db().await;
        assert!(
            !store::set_conflict_state(&db, ObjectId::new(), ConflictState::ResolvedSuperseded)
                .await
                .unwrap()
        );
    }
}
