//! Conflicts before an Initial Upload: the reconciliation Task and the gate that holds
//! the upload until it is Done. GPUI-free; screens are out of scope.

mod gate;
mod reconcile;
#[cfg(test)]
mod tests;

pub use gate::{GateStatus, InitialUploadGate};
pub use reconcile::{reconciliation_goal, same_id_conflicts, ChangedAdrsNotice, ReconcileError, Reconciliation};
