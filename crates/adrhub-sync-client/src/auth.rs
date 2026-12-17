//! Bearer-token handling for Sync API calls.

use serde::Deserialize;

/// Supplies Google ID tokens. Implemented by the app's `auth` feature.
///
/// Both methods may block on the network: call them off the UI thread.
pub trait TokenProvider: Send + Sync {
    /// A currently valid ID token, renewed first if it is about to expire.
    fn id_token(&self) -> Result<String, TokenError>;
    /// Force a renewal, e.g. after the backend answered `token_expired`.
    fn refresh(&self) -> Result<String, TokenError>;
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    #[error("no User is signed in")]
    SignedOut,
    #[error("Google refused to renew the sign-in")]
    Rejected,
    #[error("cannot reach Google: {0}")]
    Network(String),
}

/// An error response from the backend: `{"error": {"code", "message"}}`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message} (HTTP {status})")]
pub struct ApiFailure {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl ApiFailure {
    /// Parse a backend error body; an unreadable body becomes code `unknown`.
    pub fn from_body(status: u16, body: &str) -> Self {
        #[derive(Deserialize)]
        struct Body {
            error: Detail,
        }
        #[derive(Deserialize)]
        struct Detail {
            code: String,
            message: String,
        }
        match serde_json::from_str::<Body>(body) {
            Ok(b) => Self {
                status,
                code: b.error.code,
                message: b.error.message,
            },
            Err(_) => Self {
                status,
                code: "unknown".to_owned(),
                message: body.chars().take(200).collect(),
            },
        }
    }
}

/// Why the backend turned the User's credentials away for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    Expired,
    Invalid,
    DomainNotAllowed,
    EmailNotVerified,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    /// The Session cannot continue; the app must return to the sign-in screen.
    #[error("authentication rejected: {0:?}")]
    AuthRejected(RejectReason),
    #[error(transparent)]
    Token(TokenError),
    #[error(transparent)]
    Api(ApiFailure),
}

fn reject_reason(code: &str) -> Option<RejectReason> {
    match code {
        "token_expired" => Some(RejectReason::Expired),
        "invalid_token" | "missing_token" => Some(RejectReason::Invalid),
        "domain_not_allowed" => Some(RejectReason::DomainNotAllowed),
        "email_not_verified" => Some(RejectReason::EmailNotVerified),
        _ => None,
    }
}

/// Run `op` with a bearer token. On `token_expired`, renew once and retry;
/// any other auth rejection (or a second `token_expired`) is final.
pub fn call_with_auth<T>(
    provider: &dyn TokenProvider,
    mut op: impl FnMut(&str) -> Result<T, ApiFailure>,
) -> Result<T, CallError> {
    let token = provider.id_token().map_err(token_error)?;
    let failure = match op(&token) {
        Ok(v) => return Ok(v),
        Err(f) => f,
    };
    match reject_reason(&failure.code) {
        None => Err(CallError::Api(failure)),
        Some(RejectReason::Expired) => {
            let fresh = provider.refresh().map_err(token_error)?;
            match op(&fresh) {
                Ok(v) => Ok(v),
                Err(f) => Err(match reject_reason(&f.code) {
                    Some(reason) => CallError::AuthRejected(reason),
                    None => CallError::Api(f),
                }),
            }
        }
        Some(reason) => Err(CallError::AuthRejected(reason)),
    }
}

fn token_error(e: TokenError) -> CallError {
    match e {
        TokenError::Rejected => CallError::AuthRejected(RejectReason::Expired),
        TokenError::SignedOut => CallError::AuthRejected(RejectReason::Invalid),
        other => CallError::Token(other),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct Fake {
        refresh_result: Result<String, TokenError>,
        calls: Mutex<Vec<&'static str>>,
    }

    impl Fake {
        fn new(refresh_result: Result<String, TokenError>) -> Self {
            Self { refresh_result, calls: Mutex::new(vec![]) }
        }
    }

    impl TokenProvider for Fake {
        fn id_token(&self) -> Result<String, TokenError> {
            self.calls.lock().unwrap().push("id_token");
            Ok("old".into())
        }
        fn refresh(&self) -> Result<String, TokenError> {
            self.calls.lock().unwrap().push("refresh");
            self.refresh_result.clone()
        }
    }

    fn failure(code: &str) -> ApiFailure {
        ApiFailure { status: 401, code: code.into(), message: "m".into() }
    }

    #[test]
    fn success_should_not_refresh() {
        let p = Fake::new(Ok("new".into()));
        let r = call_with_auth(&p, |t| Ok::<_, ApiFailure>(t.to_owned()));
        assert_eq!(r, Ok("old".into()));
        assert_eq!(*p.calls.lock().unwrap(), ["id_token"]);
    }

    #[test]
    fn token_expired_should_refresh_once_and_retry() {
        let p = Fake::new(Ok("new".into()));
        let r = call_with_auth(&p, |t| {
            if t == "old" { Err(failure("token_expired")) } else { Ok(t.to_owned()) }
        });
        assert_eq!(r, Ok("new".into()));
        assert_eq!(*p.calls.lock().unwrap(), ["id_token", "refresh"]);
    }

    #[test]
    fn second_token_expired_should_be_final() {
        let p = Fake::new(Ok("new".into()));
        let r: Result<(), _> = call_with_auth(&p, |_| Err(failure("token_expired")));
        assert_eq!(r, Err(CallError::AuthRejected(RejectReason::Expired)));
    }

    #[test]
    fn refused_refresh_should_reject_as_expired() {
        let p = Fake::new(Err(TokenError::Rejected));
        let r: Result<(), _> = call_with_auth(&p, |_| Err(failure("token_expired")));
        assert_eq!(r, Err(CallError::AuthRejected(RejectReason::Expired)));
    }

    #[test]
    fn invalid_token_should_not_refresh() {
        let p = Fake::new(Ok("new".into()));
        let r: Result<(), _> = call_with_auth(&p, |_| Err(failure("invalid_token")));
        assert_eq!(r, Err(CallError::AuthRejected(RejectReason::Invalid)));
        assert_eq!(*p.calls.lock().unwrap(), ["id_token"]);
    }

    #[test]
    fn domain_and_email_rejections_should_map_to_reasons() {
        let p = Fake::new(Ok("new".into()));
        let r: Result<(), _> = call_with_auth(&p, |_| Err(failure("domain_not_allowed")));
        assert_eq!(r, Err(CallError::AuthRejected(RejectReason::DomainNotAllowed)));
        let r: Result<(), _> = call_with_auth(&p, |_| Err(failure("email_not_verified")));
        assert_eq!(r, Err(CallError::AuthRejected(RejectReason::EmailNotVerified)));
    }

    #[test]
    fn other_errors_should_pass_through() {
        let p = Fake::new(Ok("new".into()));
        let r: Result<(), _> = call_with_auth(&p, |_| Err(failure("not_linked")));
        assert_eq!(r, Err(CallError::Api(failure("not_linked"))));
    }

    #[test]
    fn from_body_should_parse_backend_error_shape() {
        let f = ApiFailure::from_body(401, r#"{"error":{"code":"token_expired","message":"x"}}"#);
        assert_eq!(f.code, "token_expired");
        assert_eq!(ApiFailure::from_body(502, "<html>").code, "unknown");
    }
}
