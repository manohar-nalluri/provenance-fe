//! Google's OAuth token endpoint.

use serde::Deserialize;

const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";

/// The Mac app's OAuth client; the same ID as the backend's `GOOGLE_CLIENT_ID`.
pub const CLIENT_ID: &str =
    "1002349458945-efbpbrmb4dkq0265cqe0o8tcvpp59tvt.apps.googleusercontent.com";

/// Injected at build time (`PROVENANCE_GOOGLE_CLIENT_SECRET=… cargo build`); never committed.
/// Google does not treat a desktop client's secret as confidential, but its token endpoint requires it.
pub const CLIENT_SECRET: Option<&str> = option_env!("PROVENANCE_GOOGLE_CLIENT_SECRET");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub id_token: String,
    /// Present on the first exchange; Google omits it on refresh.
    pub refresh_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GoogleError {
    #[error("Google refused the credential")]
    Rejected,
    #[error("{0}")]
    Failed(String),
}

pub trait Google: Send + Sync {
    fn exchange_code(&self, code: &str, verifier: &str, redirect_uri: &str) -> Result<Tokens, GoogleError>;
    fn refresh(&self, refresh_token: &str) -> Result<Tokens, GoogleError>;
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: String,
    refresh_token: Option<String>,
}

pub struct HttpGoogle {
    agent: ureq::Agent,
    client_secret: Option<String>,
}

impl HttpGoogle {
    pub fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(std::time::Duration::from_secs(15)))
            .build()
            .into();
        Self { agent, client_secret: CLIENT_SECRET.map(str::to_owned) }
    }

    fn post<'a>(&'a self, mut form: Vec<(&'a str, &'a str)>) -> Result<Tokens, GoogleError> {
        let secret = self
            .client_secret
            .as_deref()
            .ok_or_else(|| GoogleError::Failed("PROVENANCE_GOOGLE_CLIENT_SECRET was not set at build time".into()))?;
        form.push(("client_id", CLIENT_ID));
        form.push(("client_secret", secret));
        let mut resp = self
            .agent
            .post(TOKEN_ENDPOINT)
            .send_form(form)
            .map_err(|e| GoogleError::Failed(e.to_string()))?;
        let status = resp.status().as_u16();
        if status == 400 || status == 401 {
            return Err(GoogleError::Rejected);
        }
        if status != 200 {
            return Err(GoogleError::Failed(format!("Google answered HTTP {status}")));
        }
        let body: TokenResponse = resp
            .body_mut()
            .read_json()
            .map_err(|e| GoogleError::Failed(e.to_string()))?;
        Ok(Tokens { id_token: body.id_token, refresh_token: body.refresh_token })
    }
}

impl Google for HttpGoogle {
    fn exchange_code(&self, code: &str, verifier: &str, redirect_uri: &str) -> Result<Tokens, GoogleError> {
        self.post(vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect_uri),
        ])
    }
    fn refresh(&self, refresh_token: &str) -> Result<Tokens, GoogleError> {
        self.post(vec![("grant_type", "refresh_token"), ("refresh_token", refresh_token)])
    }
}
