// ADR: Sam-ADR-012
//! Sync: replaces each Imported repository's ADRs with the global DB's, by
//! re-running the Project link.

use adrhub_git::normalize_remote_url;
use adrhub_sync_client::{CallError, LinkedProject, RejectReason};

use crate::features::{repo_import::Linker, saved_repositories::SavedRepository};

/// Time between automatic Syncs.
pub const SYNC_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// What one Sync pass found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// `(remote_url, project)` for every repository the backend answered for.
    pub updates: Vec<(String, LinkedProject)>,
    pub failures: usize,
    /// Set when the backend rejected the Session; the pass stops there.
    pub rejected: Option<RejectReason>,
}

/// Links every repository in `repositories` and collects the answers.
///
/// Args:
///     linker: Calls the backend.
///     repositories: The Imported repositories to refresh.
///
/// Returns: the answers, the number of failed repositories, and the Session
/// rejection if one stopped the pass.
pub fn sync_repositories(linker: &dyn Linker, repositories: &[SavedRepository]) -> SyncReport {
    let mut report = SyncReport::default();
    for repository in repositories {
        match linker.link(&repository.remote_url) {
            Ok(project) => report
                .updates
                .push((repository.remote_url.clone(), project)),
            Err(CallError::AuthRejected(reason)) => {
                report.rejected = Some(reason);
                return report;
            }
            Err(_) => report.failures += 1,
        }
    }
    report
}

/// Replaces the ADRs of listed repositories whose normalized Remote URL matches an update.
///
/// Returns: whether the list changed.
pub fn apply_updates(saved: &mut [SavedRepository], updates: Vec<(String, LinkedProject)>) -> bool {
    let mut changed = false;
    for (remote_url, project) in updates {
        let url = normalize_remote_url(&remote_url);
        let Some(repository) = saved
            .iter_mut()
            .find(|repository| normalize_remote_url(&repository.remote_url) == url)
        else {
            continue;
        };
        if repository.adrs != project.adrs
            || repository.project_id != project.project_id
            || repository.identifier != project.identifier
        {
            repository.adrs = project.adrs;
            repository.project_id = project.project_id;
            repository.identifier = project.identifier;
            changed = true;
        }
    }
    changed
}

/// The notice for a pass in which some repositories could not be synced. The
/// text is fixed so repeated failures show one notice, not one per count.
pub const FAILURE_NOTICE: &str = "Sync could not refresh some repositories from the backend";

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, path::PathBuf};

    use adrhub_sync_client::{AdrSummary, ApiFailure};

    use super::*;

    struct FakeLinker(HashMap<String, Result<LinkedProject, CallError>>);

    impl Linker for FakeLinker {
        fn link(&self, remote_url: &str) -> Result<LinkedProject, CallError> {
            self.0.get(remote_url).cloned().unwrap_or_else(|| {
                Err(CallError::Api(ApiFailure {
                    status: 0,
                    code: "network_error".into(),
                    message: "down".into(),
                }))
            })
        }
    }

    fn adr(id: &str) -> AdrSummary {
        AdrSummary {
            adr_id: id.into(),
            title: "t".into(),
            status: "accepted".into(),
            affects: vec![],
        }
    }

    fn project(adrs: Vec<AdrSummary>) -> LinkedProject {
        LinkedProject {
            project_id: "p".into(),
            identifier: "bitbucket.org/a/b".into(),
            adrs,
        }
    }

    fn saved(remote_url: &str, adrs: Vec<AdrSummary>) -> SavedRepository {
        SavedRepository {
            path: PathBuf::from("/r"),
            remote_url: remote_url.into(),
            project_id: "p".into(),
            identifier: "bitbucket.org/a/b".into(),
            adrs,
        }
    }

    #[test]
    fn sync_should_collect_answers_and_count_failures() {
        let linker = FakeLinker(HashMap::from([(
            "https://bitbucket.org/a/b.git".to_owned(),
            Ok(project(vec![adr("X")])),
        )]));
        let repositories = [
            saved("https://bitbucket.org/a/b.git", vec![]),
            saved("https://bitbucket.org/a/c.git", vec![]),
        ];
        let report = sync_repositories(&linker, &repositories);
        assert_eq!(report.updates.len(), 1);
        assert_eq!(report.failures, 1);
        assert_eq!(report.rejected, None);
    }

    #[test]
    fn sync_should_stop_at_a_rejected_session() {
        let linker = FakeLinker(HashMap::from([(
            "https://bitbucket.org/a/b.git".to_owned(),
            Err(CallError::AuthRejected(RejectReason::Expired)),
        )]));
        let repositories = [
            saved("https://bitbucket.org/a/b.git", vec![]),
            saved("https://bitbucket.org/a/c.git", vec![]),
        ];
        let report = sync_repositories(&linker, &repositories);
        assert_eq!(report.rejected, Some(RejectReason::Expired));
        assert_eq!(report.failures, 0);
        assert!(report.updates.is_empty());
    }

    #[test]
    fn sync_with_nothing_imported_should_report_nothing() {
        let report = sync_repositories(&FakeLinker(HashMap::new()), &[]);
        assert_eq!(report, SyncReport::default());
    }

    #[test]
    fn apply_should_replace_adrs_and_report_a_change() {
        let mut list = [saved("https://bitbucket.org/a/b.git", vec![adr("old")])];
        let changed = apply_updates(
            &mut list,
            vec![(
                "git@bitbucket.org:a/b.git".to_owned(),
                project(vec![adr("new")]),
            )],
        );
        assert!(changed);
        assert_eq!(list[0].adrs, vec![adr("new")]);
    }

    #[test]
    fn apply_should_report_no_change_for_identical_data_and_ignore_unlisted_remotes() {
        let mut list = [saved("https://bitbucket.org/a/b.git", vec![adr("same")])];
        let same = project(vec![adr("same")]);
        let other = project(vec![adr("other")]);
        assert!(!apply_updates(
            &mut list,
            vec![
                ("https://bitbucket.org/a/b.git".to_owned(), same),
                ("https://bitbucket.org/z/z.git".to_owned(), other),
            ],
        ));
        assert_eq!(list[0].adrs, vec![adr("same")]);
    }
}
