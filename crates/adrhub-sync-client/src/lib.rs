//! Client side of the Sync API.
//!
//! Authentication is injected through [`TokenProvider`]; the retry policy for
//! rejected tokens lives in [`call_with_auth`] and nowhere else.

mod auth;

pub use auth::{
    ApiFailure, CallError, RejectReason, TokenError, TokenProvider, call_with_auth,
};
