//! Client side of the Sync API.
//!
//! Authentication is injected through [`TokenProvider`]; the retry policy for
//! rejected tokens lives in [`call_with_auth`] and nowhere else.

mod auth;
mod link;
mod sync;

pub use auth::{ApiFailure, CallError, RejectReason, TokenError, TokenProvider, call_with_auth};
pub use link::{AdrDetail, AdrSummary, LinkedProject, link_project};
pub use sync::{
    AdrInput, BulkAdr, ConceptInput, HubAdr, HubConcept, HubRuleCheck, HubSpec, SpecInput,
    SyncPage, bulk_upload, pull_changes, push_adr, push_concept, push_spec,
};
