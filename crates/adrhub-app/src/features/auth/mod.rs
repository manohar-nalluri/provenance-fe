//! Sign-in with Google (foxsense.io accounts only) and the Session that follows.
//!
//! This feature's single public surface is [`Auth`], [`SessionEvent`],
//! [`EndReason`] and [`LoginView`]. Everything else is private to the feature.

mod google;
mod id_token;
mod loopback;
mod pkce;
mod service;
mod store;
mod view;

use std::sync::Arc;

use adrhub_sync_client::{RejectReason, TokenProvider};

pub use service::{EndReason, SessionEvent};
pub use view::LoginView;

use service::AuthService;

/// Handle the host app holds. Cheap to clone.
#[derive(Clone)]
pub struct Auth {
    service: Arc<AuthService>,
}

impl Auth {
    /// Production wiring: Google over HTTPS, refresh token in the Keychain.
    /// `on_event` is called from whatever thread ends or starts the Session.
    pub fn new(on_event: impl Fn(SessionEvent) + Send + Sync + 'static) -> Result<Self, String> {
        let store = store::Keychain::new()?;
        Ok(Self {
            service: Arc::new(AuthService::new(
                Arc::new(google::HttpGoogle::new()),
                Arc::new(store),
                Arc::new(on_event),
            )),
        })
    }

    /// Call once at launch, off the UI thread: signs in silently if possible.
    pub fn restore(&self) {
        self.service.restore();
    }

    /// Opens the system browser and blocks until sign-in ends. Off the UI thread.
    pub fn sign_in(&self) {
        self.service.sign_in(&|url| {
            std::process::Command::new("open").arg(url).status().map(|_| ())
        });
    }

    pub fn sign_out(&self) {
        self.service.sign_out();
    }

    /// Give this to `adrhub-sync-client`; it renews tokens as needed.
    pub fn token_provider(&self) -> Arc<dyn TokenProvider> {
        self.service.clone()
    }

    /// Call when the sync client reports `CallError::AuthRejected`.
    pub fn report_rejected(&self, reason: RejectReason) {
        self.service.end_session(Some(reason.into()));
    }
}
