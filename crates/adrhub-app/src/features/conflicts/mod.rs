//! Conflicts before an Initial Upload: the reconciliation Task that decides how the repo's ADR
//! files are imported into ADR Hub, and the gate that holds the upload until it is Done.
//! `card_view` draws the Main window's Reconciliation card; the rest is GPUI-free.

pub mod card;
mod card_view;
mod cleanup;
mod gate;
mod hub;
mod reconcile;
mod resolver;
#[cfg(test)]
mod tests;

pub use card_view::{AppCardBackend, CardBackend, ReconciliationCard};
pub use cleanup::{cleanup_commit, imported_files};
pub use gate::{GateStatus, InitialUploadGate};
pub use hub::LocalDbRecords;
pub use reconcile::{
    adr_files, reconciliation_goal, reconciliation_goal_without_questions, same_id_conflicts, AdrFile, ChangedAdrsNotice, HubRecord, HubRecords,
    ReconcileError, Reconciliation, ADR_FOLDER,
};
pub use resolver::{AgentConflictResolver, ConflictResolver, UnavailableConflictResolver, Verdict};
