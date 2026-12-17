//! The Session: sign in, silent renewal, sign out, and ending it with a reason.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use adrhub_sync_client::{RejectReason, TokenError, TokenProvider};

use super::{
    google::{self, Google, GoogleError, Tokens},
    id_token, loopback::{Loopback, Redirect}, pkce,
    store::CredentialStore,
};

/// Renew the ID token this long before it expires.
const EXPIRY_MARGIN_SECS: u64 = 60;
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);

/// Why the User is back on the sign-in screen with an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndReason {
    Expired,
    DomainNotAllowed,
    EmailNotVerified,
    SignInFailed(String),
}

impl EndReason {
    pub fn message(&self) -> String {
        match self {
            Self::Expired => "Your session expired. Please sign in again.".into(),
            Self::DomainNotAllowed => "Only foxsense.io accounts can sign in.".into(),
            Self::EmailNotVerified => "Your Google account's email address is not verified.".into(),
            Self::SignInFailed(why) => format!("Sign-in failed: {why}"),
        }
    }
}

impl From<RejectReason> for EndReason {
    fn from(r: RejectReason) -> Self {
        match r {
            RejectReason::Expired | RejectReason::Invalid => Self::Expired,
            RejectReason::DomainNotAllowed => Self::DomainNotAllowed,
            RejectReason::EmailNotVerified => Self::EmailNotVerified,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    SignedIn {
        email: String,
        name: Option<String>,
        picture: Option<String>,
    },
    /// `reason` is `None` for a deliberate sign-out or a first launch.
    SignedOut { reason: Option<EndReason> },
}

type Listener = Arc<dyn Fn(SessionEvent) + Send + Sync>;

struct Current {
    id_token: String,
    exp: u64,
}

pub struct AuthService {
    google: Arc<dyn Google>,
    store: Arc<dyn CredentialStore>,
    listener: Listener,
    current: Mutex<Option<Current>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl AuthService {
    pub fn new(google: Arc<dyn Google>, store: Arc<dyn CredentialStore>, listener: Listener) -> Self {
        Self { google, store, listener, current: Mutex::new(None) }
    }

    /// Launch: renew silently from the stored refresh token, if there is one.
    pub fn restore(&self) {
        match self.store.load() {
            Ok(Some(refresh)) => match self.google.refresh(&refresh) {
                Ok(tokens) => self.install(tokens),
                Err(GoogleError::Rejected) => self.end_session(Some(EndReason::Expired)),
                Err(GoogleError::Failed(e)) => {
                    // Keep the stored credential: the network may just be down.
                    (self.listener)(SessionEvent::SignedOut { reason: Some(EndReason::SignInFailed(e)) });
                }
            },
            Ok(None) => (self.listener)(SessionEvent::SignedOut { reason: None }),
            Err(e) => self.end_session(Some(EndReason::SignInFailed(e))),
        }
    }

    /// Interactive sign-in through the system browser. Blocks until done.
    pub fn sign_in(&self, open_browser: &dyn Fn(&str) -> std::io::Result<()>) {
        match self.run_sign_in(open_browser) {
            Ok(()) => {}
            Err(reason) => self.end_session(Some(reason)),
        }
    }

    fn run_sign_in(&self, open_browser: &dyn Fn(&str) -> std::io::Result<()>) -> Result<(), EndReason> {
        let fail = |e: &dyn std::fmt::Display| EndReason::SignInFailed(e.to_string());
        // Fail before opening a browser the User would approve for nothing.
        if google::CLIENT_SECRET.is_none() {
            return Err(EndReason::SignInFailed(
                "this build has no Google client secret (set PROVENANCE_GOOGLE_CLIENT_SECRET when building)".into(),
            ));
        }
        let loopback = Loopback::bind().map_err(|e| fail(&e))?;
        let redirect_uri = loopback.redirect_uri();
        let pkce = pkce::Pkce::generate();
        let url = pkce::authorization_url(google::CLIENT_ID, &redirect_uri, &pkce);
        open_browser(url.as_str()).map_err(|e| fail(&e))?;

        let (code, state) = match loopback.wait(SIGN_IN_TIMEOUT).map_err(|e| fail(&e))? {
            Redirect::Code { code, state } => (code, state),
            Redirect::Denied(why) => return Err(EndReason::SignInFailed(why)),
        };
        if state != pkce.state {
            return Err(EndReason::SignInFailed("state mismatch".into()));
        }
        let tokens = self
            .google
            .exchange_code(&code, &pkce.verifier, &redirect_uri)
            .map_err(|e| fail(&e))?;
        let Some(refresh) = tokens.refresh_token.clone() else {
            return Err(EndReason::SignInFailed("Google returned no refresh token".into()));
        };
        self.store.save(&refresh).map_err(|e| EndReason::SignInFailed(e))?;
        self.install(tokens);
        Ok(())
    }

    fn install(&self, tokens: Tokens) {
        let Some(claims) = id_token::parse(&tokens.id_token) else {
            return self.end_session(Some(EndReason::SignInFailed("unreadable ID token".into())));
        };
        *self.current.lock().unwrap() = Some(Current { id_token: tokens.id_token, exp: claims.exp });
        (self.listener)(SessionEvent::SignedIn {
            email: claims.email,
            name: claims.name,
            picture: claims.picture,
        });
    }

    /// Deliberate sign-out: forget the credential, no error shown.
    pub fn sign_out(&self) {
        self.end_session(None);
    }

    /// End the Session (e.g. the backend rejected the token) and report why.
    pub fn end_session(&self, reason: Option<EndReason>) {
        *self.current.lock().unwrap() = None;
        let _ = self.store.delete();
        (self.listener)(SessionEvent::SignedOut { reason });
    }

    fn renew(&self) -> Result<String, TokenError> {
        let refresh = match self.store.load() {
            Ok(Some(r)) => r,
            _ => return Err(TokenError::SignedOut),
        };
        match self.google.refresh(&refresh) {
            Ok(tokens) => {
                let claims = id_token::parse(&tokens.id_token)
                    .ok_or_else(|| TokenError::Network("unreadable ID token".into()))?;
                *self.current.lock().unwrap() =
                    Some(Current { id_token: tokens.id_token.clone(), exp: claims.exp });
                Ok(tokens.id_token)
            }
            Err(GoogleError::Rejected) => {
                self.end_session(Some(EndReason::Expired));
                Err(TokenError::Rejected)
            }
            Err(GoogleError::Failed(e)) => Err(TokenError::Network(e)),
        }
    }
}

impl TokenProvider for AuthService {
    fn id_token(&self) -> Result<String, TokenError> {
        if let Some(cur) = self.current.lock().unwrap().as_ref() {
            if cur.exp > now() + EXPIRY_MARGIN_SECS {
                return Ok(cur.id_token.clone());
            }
        } else {
            return Err(TokenError::SignedOut);
        }
        self.renew()
    }

    fn refresh(&self) -> Result<String, TokenError> {
        if self.current.lock().unwrap().is_none() {
            return Err(TokenError::SignedOut);
        }
        self.renew()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::features::auth::{id_token::fake_token, store::MemoryStore};

    struct FakeGoogle {
        refresh: Mutex<Result<Tokens, GoogleError>>,
        refresh_calls: AtomicUsize,
    }

    impl FakeGoogle {
        fn returning(r: Result<Tokens, GoogleError>) -> Arc<Self> {
            Arc::new(Self { refresh: Mutex::new(r), refresh_calls: AtomicUsize::new(0) })
        }
    }

    impl Google for FakeGoogle {
        fn exchange_code(&self, _: &str, _: &str, _: &str) -> Result<Tokens, GoogleError> {
            unreachable!()
        }
        fn refresh(&self, _: &str) -> Result<Tokens, GoogleError> {
            self.refresh_calls.fetch_add(1, Ordering::SeqCst);
            self.refresh.lock().unwrap().clone()
        }
    }

    fn tokens(email: &str, exp: u64) -> Tokens {
        Tokens { id_token: fake_token(email, exp), refresh_token: None }
    }

    fn service(
        google: Arc<FakeGoogle>,
        stored: Option<&str>,
    ) -> (AuthService, Arc<Mutex<Vec<SessionEvent>>>, Arc<MemoryStore>) {
        let store = Arc::new(MemoryStore::default());
        if let Some(t) = stored {
            store.save(t).unwrap();
        }
        let events = Arc::new(Mutex::new(vec![]));
        let sink = events.clone();
        let svc = AuthService::new(
            google,
            store.clone(),
            Arc::new(move |e| sink.lock().unwrap().push(e)),
        );
        (svc, events, store)
    }

    #[test]
    fn restore_without_credential_should_sign_out_without_error() {
        let (svc, events, _) = service(FakeGoogle::returning(Err(GoogleError::Rejected)), None);
        svc.restore();
        assert_eq!(*events.lock().unwrap(), [SessionEvent::SignedOut { reason: None }]);
    }

    #[test]
    fn restore_should_sign_in_from_refresh_token() {
        let g = FakeGoogle::returning(Ok(tokens("sam@foxsense.io", now() + 3600)));
        let (svc, events, _) = service(g, Some("r"));
        svc.restore();
        assert_eq!(*events.lock().unwrap(), [SessionEvent::SignedIn { email: "sam@foxsense.io".into(), name: None, picture: None }]);
        assert!(svc.id_token().is_ok());
    }

    #[test]
    fn restore_with_revoked_credential_should_report_expired_and_forget_it() {
        let (svc, events, store) = service(FakeGoogle::returning(Err(GoogleError::Rejected)), Some("r"));
        svc.restore();
        assert_eq!(
            *events.lock().unwrap(),
            [SessionEvent::SignedOut { reason: Some(EndReason::Expired) }]
        );
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn restore_offline_should_keep_the_credential() {
        let (svc, _, store) = service(FakeGoogle::returning(Err(GoogleError::Failed("down".into()))), Some("r"));
        svc.restore();
        assert_eq!(store.load().unwrap(), Some("r".into()));
    }

    #[test]
    fn id_token_should_renew_when_nearly_expired() {
        let g = FakeGoogle::returning(Ok(tokens("sam@foxsense.io", now() + 10)));
        let (svc, _, _) = service(g.clone(), Some("r"));
        svc.restore();
        assert_eq!(g.refresh_calls.load(Ordering::SeqCst), 1);
        svc.id_token().unwrap();
        assert_eq!(g.refresh_calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn id_token_when_signed_out_should_fail() {
        let (svc, _, _) = service(FakeGoogle::returning(Err(GoogleError::Rejected)), None);
        assert_eq!(svc.id_token(), Err(TokenError::SignedOut));
    }

    #[test]
    fn refusal_during_renewal_should_end_session_as_expired() {
        let g = FakeGoogle::returning(Ok(tokens("sam@foxsense.io", now() + 3600)));
        let (svc, events, store) = service(g.clone(), Some("r"));
        svc.restore();
        *g.refresh.lock().unwrap() = Err(GoogleError::Rejected);
        assert_eq!(svc.refresh(), Err(TokenError::Rejected));
        assert_eq!(
            events.lock().unwrap().last(),
            Some(&SessionEvent::SignedOut { reason: Some(EndReason::Expired) })
        );
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn sign_out_should_forget_credential_without_error() {
        let g = FakeGoogle::returning(Ok(tokens("sam@foxsense.io", now() + 3600)));
        let (svc, events, store) = service(g, Some("r"));
        svc.restore();
        svc.sign_out();
        assert_eq!(events.lock().unwrap().last(), Some(&SessionEvent::SignedOut { reason: None }));
        assert_eq!(store.load().unwrap(), None);
        assert_eq!(svc.id_token(), Err(TokenError::SignedOut));
    }

    #[test]
    fn backend_rejection_should_map_to_end_reason() {
        assert_eq!(EndReason::from(RejectReason::DomainNotAllowed), EndReason::DomainNotAllowed);
        assert_eq!(EndReason::from(RejectReason::Invalid), EndReason::Expired);
    }
}
