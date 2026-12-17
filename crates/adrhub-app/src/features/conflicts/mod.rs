//! Conflicts before an Initial Upload: the reconciliation Task that decides how the repo's ADR
//! files are imported into ADR Hub, and the gate that holds the upload until it is Done.
//! GPUI-free; screens are out of scope.

mod gate;
mod hub;
mod reconcile;
mod resolver;
#[cfg(test)]
mod tests;

pub use gate::{GateStatus, InitialUploadGate};
pub use hub::LocalDbRecords;
pub use reconcile::{
    adr_files, reconciliation_goal, same_id_conflicts, AdrFile, ChangedAdrsNotice, HubRecord, HubRecords,
    ReconcileError, Reconciliation, ADR_FOLDER,
};
pub use resolver::{AgentConflictResolver, ConflictResolver, UnavailableConflictResolver, Verdict};
