//! `POST /projects/link`: tell the backend which repo the User opened.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{ApiFailure, CallError, TokenProvider, call_with_auth};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdrSummary {
    pub adr_id: String,
    pub title: String,
    pub status: String,
    pub affects: Vec<String>,
    /// Rule Checks waiting for the User's review; filled in from the Local DB, never sent by
    /// the hub.
    #[serde(default)]
    pub pending_rule_checks: usize,
    /// The record's full text, filled in from the Local DB, never sent by the hub.
    #[serde(default)]
    pub detail: AdrDetail,
}

/// A Decision Record's text and metadata, shown when the User opens it in the list.
/// Every field defaults, so details saved before a field existed still load.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AdrDetail {
    pub problem_statement: String,
    pub decisions_taken: String,
    pub alternate_decisions: String,
    pub consequences: String,
    pub concepts: Vec<String>,
    pub rules: Vec<String>,
    /// Spec ID of the linked Spec; empty when there is none.
    pub spec: String,
    pub supersedes: Vec<String>,
    /// ADR ID of the record that replaced this one; empty when none has.
    pub superseded_by: String,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedProject {
    pub project_id: String,
    pub identifier: String,
    pub adrs: Vec<AdrSummary>,
}

#[derive(Serialize)]
struct LinkRequest<'a> {
    remote_url: &'a str,
}

#[derive(Deserialize)]
struct LinkResponse {
    project: ProjectView,
    adrs: Vec<AdrSummary>,
}

#[derive(Deserialize)]
struct ProjectView {
    id: String,
    identifier: String,
}

pub(crate) fn failure(status: u16, code: &str, message: &str) -> ApiFailure {
    ApiFailure {
        status,
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

/// The backend refuses a push for a Project the caller is not linked to; that is not a Session problem.
const NOT_LINKED: &str = "not_linked";

const RECOGNIZED_AUTH_CODES: [&str; 5] = [
    "token_expired",
    "invalid_token",
    "missing_token",
    "domain_not_allowed",
    "email_not_verified",
];

/// A 401/403 with an unrecognized code (proxy, gateway, future code) must still
/// end the Session, so it is reported as `invalid_token`.
pub(crate) fn auth_status_failure(mut failure: ApiFailure) -> ApiFailure {
    if matches!(failure.status, 401 | 403)
        && failure.code != NOT_LINKED
        && !RECOGNIZED_AUTH_CODES.contains(&failure.code.as_str())
    {
        failure.code = "invalid_token".to_owned();
    }
    failure
}

fn post_link(
    agent: &ureq::Agent,
    url: &str,
    token: &str,
    remote_url: &str,
) -> Result<LinkedProject, ApiFailure> {
    let mut response = agent
        .post(url)
        .header("Authorization", &format!("Bearer {token}"))
        .send_json(LinkRequest { remote_url })
        .map_err(|_| failure(0, "network_error", "cannot reach the backend"))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|_| failure(status, "network_error", "cannot read the backend response"))?;
    if !(200..300).contains(&status) {
        return Err(auth_status_failure(ApiFailure::from_body(status, &body)));
    }
    let parsed: LinkResponse = serde_json::from_str(&body)
        .map_err(|_| failure(status, "invalid_response", "unreadable backend response"))?;
    Ok(LinkedProject {
        project_id: parsed.project.id,
        identifier: parsed.project.identifier,
        adrs: parsed.adrs,
    })
}

/// True for `https`, or for plain `http` only when the host is the loopback.
// ADR: Sam-ADR-009
pub(crate) fn is_secure_base_url(base_url: &str) -> bool {
    let lowered = base_url.to_ascii_lowercase();
    if lowered.starts_with("https://") {
        return true;
    }
    let Some(rest) = lowered.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_and_port = authority.rsplit('@').next().unwrap_or_default();
    let host = if host_and_port.starts_with('[') {
        host_and_port
            .split_inclusive(']')
            .next()
            .unwrap_or_default()
    } else {
        host_and_port.split(':').next().unwrap_or_default()
    };
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Shared HTTP agent for every Sync API call.
// ADR: Sam-ADR-009
pub(crate) fn build_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(REQUEST_TIMEOUT))
        // Trust the macOS Keychain, so a backend whose certificate comes from a
        // CA the user trusts there (e.g. a team's mkcert CA on a LAN) works.
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

/// Link `remote_url` to a Project on the backend and return its current ADRs.
///
/// Args:
///     base_url: Backend root; a trailing `/` is ignored.
///     provider: Source of the bearer token.
///     remote_url: The repo's upstream git remote URL.
///
/// Returns: the linked Project, or a [`CallError`]; network failures surface
/// as `CallError::Api` with code `network_error` and status 0.
// ADR: Sam-ADR-009
pub fn link_project(
    base_url: &str,
    provider: &dyn TokenProvider,
    remote_url: &str,
) -> Result<LinkedProject, CallError> {
    if !is_secure_base_url(base_url) {
        return Err(CallError::Api(failure(
            0,
            "insecure_backend_url",
            "Backend URL must use https",
        )));
    }
    let url = format!("{}/projects/link", base_url.trim_end_matches('/'));
    let agent = build_agent();
    call_with_auth(provider, |token| post_link(&agent, &url, token, remote_url))
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn a_403_not_linked_should_stay_an_api_failure_not_a_session_end() {
        let failure = auth_status_failure(failure(403, "not_linked", "m"));
        assert_eq!(failure.code, "not_linked");
        let unknown = auth_status_failure(failure_with(403, "weird"));
        assert_eq!(unknown.code, "invalid_token");
    }

    fn failure_with(status: u16, code: &str) -> ApiFailure {
        failure(status, code, "m")
    }

    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::{RejectReason, TokenError};

    pub(crate) struct Fake;

    impl TokenProvider for Fake {
        fn id_token(&self) -> Result<String, TokenError> {
            Ok("old".into())
        }
        fn refresh(&self) -> Result<String, TokenError> {
            Ok("new".into())
        }
    }

    const OK_BODY: &str = r#"{"project":{"id":"p1","identifier":"github.com/a/b"},"adrs":[{"project_id":"p1","adr_id":"Sam_ADR_001","status":"accepted","title":"T","affects":["src/"],"extra":1}]}"#;

    pub(crate) fn error_body(code: &str) -> String {
        format!(r#"{{"error":{{"code":"{code}","message":"m"}}}}"#)
    }

    /// Serves one canned (status, body) per connection and returns the raw
    /// requests seen. Gives up after a deadline so a failing client assertion
    /// cannot hang the run.
    pub(crate) fn stub(responses: Vec<(u16, String)>) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut seen = vec![];
            for (status, body) in responses {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(_) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(_) => return seen,
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(idx) = text.find("\r\n\r\n") {
                        let length = text[..idx]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if buf.len() >= idx + 4 + length {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&buf).to_string());
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
            seen
        });
        (base, handle)
    }

    #[test]
    fn ok_should_parse_and_send_expected_request() {
        let (base, handle) = stub(vec![(200, OK_BODY.into())]);
        let linked = link_project(&base, &Fake, "git@h:a/b.git").unwrap();
        assert_eq!(linked.project_id, "p1");
        assert_eq!(linked.identifier, "github.com/a/b");
        assert_eq!(
            linked.adrs,
            vec![AdrSummary {
                adr_id: "Sam_ADR_001".into(),
                title: "T".into(),
                status: "accepted".into(),
                affects: vec!["src/".into()],
                pending_rule_checks: 0,
                detail: Default::default(),
            }]
        );
        let request = handle.join().unwrap().remove(0);
        assert!(request.starts_with("POST /projects/link "));
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer old")
        );
        let body: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, serde_json::json!({"remote_url": "git@h:a/b.git"}));
    }

    #[test]
    fn trailing_slash_base_should_work() {
        let (base, handle) = stub(vec![(200, OK_BODY.into())]);
        link_project(&format!("{base}/"), &Fake, "u").unwrap();
        assert!(handle.join().unwrap()[0].starts_with("POST /projects/link "));
    }

    #[test]
    fn unprocessable_should_be_api_error() {
        let (base, _h) = stub(vec![(422, error_body("invalid_remote_url"))]);
        match link_project(&base, &Fake, "x") {
            Err(CallError::Api(f)) => {
                assert_eq!(f.code, "invalid_remote_url");
                assert_eq!(f.status, 422);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn token_expired_should_retry_once_with_fresh_token() {
        let (base, handle) = stub(vec![
            (401, error_body("token_expired")),
            (200, OK_BODY.into()),
        ]);
        assert!(link_project(&base, &Fake, "x").is_ok());
        let seen = handle.join().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].to_ascii_lowercase().contains("bearer old"));
        assert!(seen[1].to_ascii_lowercase().contains("bearer new"));
    }

    #[test]
    fn invalid_token_should_reject_without_retry() {
        let (base, _h) = stub(vec![(401, error_body("invalid_token"))]);
        assert_eq!(
            link_project(&base, &Fake, "x"),
            Err(CallError::AuthRejected(RejectReason::Invalid))
        );
    }

    #[test]
    fn forbidden_should_reject() {
        let (base, _h) = stub(vec![(403, error_body("domain_not_allowed"))]);
        assert_eq!(
            link_project(&base, &Fake, "x"),
            Err(CallError::AuthRejected(RejectReason::DomainNotAllowed))
        );
    }

    #[test]
    fn unreachable_server_should_be_network_error() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        match link_project(&format!("http://127.0.0.1:{port}"), &Fake, "x") {
            Err(CallError::Api(f)) => assert_eq!(f.code, "network_error"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn malformed_ok_body_should_be_error() {
        let (base, _h) = stub(vec![(200, "{not json".into())]);
        match link_project(&base, &Fake, "x") {
            Err(CallError::Api(f)) => assert_eq!(f.code, "invalid_response"),
            other => panic!("unexpected {other:?}"),
        }
    }

    fn assert_rejected_invalid(status: u16, body: &str) {
        let (base, _h) = stub(vec![(status, body.into())]);
        assert_eq!(
            link_project(&base, &Fake, "x"),
            Err(CallError::AuthRejected(RejectReason::Invalid))
        );
    }

    #[test]
    fn unauthorized_with_empty_body_should_reject() {
        assert_rejected_invalid(401, "");
    }

    #[test]
    fn unauthorized_with_non_json_body_should_reject() {
        assert_rejected_invalid(401, "<html>bad gateway</html>");
    }

    #[test]
    fn forbidden_with_unknown_code_should_reject() {
        assert_rejected_invalid(403, &error_body("something_new"));
    }

    #[test]
    fn server_error_with_non_json_body_should_be_api_error() {
        let (base, _h) = stub(vec![(500, "<html>oops</html>".into())]);
        match link_project(&base, &Fake, "x") {
            Err(CallError::Api(f)) => assert_eq!((f.status, f.code.as_str()), (500, "unknown")),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn errors_should_not_leak_token_or_remote_credentials() {
        let remote = "https://user:secret@bitbucket.org/a/b.git";
        let mut texts = vec![];
        for (status, body) in [
            (500, "oops".to_owned()),
            (422, error_body("invalid_remote_url")),
            (200, "{bad".to_owned()),
            (401, String::new()),
        ] {
            let (base, _h) = stub(vec![(status, body)]);
            texts.push(format!("{:?}", link_project(&base, &Fake, remote)));
        }
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        texts.push(format!(
            "{:?}",
            link_project(&format!("http://127.0.0.1:{port}"), &Fake, remote)
        ));
        for text in texts {
            for secret in ["secret", "user:", "old"] {
                assert!(!text.contains(secret), "{secret} leaked in {text}");
            }
        }
    }

    #[test]
    fn empty_and_schemeless_base_should_error_without_panic() {
        for base in ["", "localhost:9"] {
            assert!(link_project(base, &Fake, "x").is_err(), "base {base:?}");
        }
    }

    fn insecure_url_error() -> CallError {
        CallError::Api(ApiFailure {
            status: 0,
            code: "insecure_backend_url".to_owned(),
            message: "Backend URL must use https".to_owned(),
        })
    }

    #[test]
    fn plain_http_to_a_remote_host_should_be_refused_before_any_request() {
        for base in [
            "http://backend.example.com",
            "HTTP://backend.example.com/api",
            "http://localhost.example.com",
            "http://127.0.0.1@example.com",
            "http://127.0.0.1.example.com:8080",
            "ftp://backend.example.com",
            "",
            "localhost:9",
        ] {
            assert_eq!(
                link_project(base, &Fake, "x"),
                Err(insecure_url_error()),
                "base {base:?}"
            );
        }
    }

    #[test]
    fn plain_http_to_loopback_should_be_allowed() {
        for host in ["localhost", "LOCALHOST", "127.0.0.1", "[::1]"] {
            assert!(
                is_secure_base_url(&format!("http://{host}:8080/api")),
                "{host}"
            );
            assert!(is_secure_base_url(&format!("http://{host}")), "{host}");
        }
        assert!(is_secure_base_url("https://backend.example.com"));
        assert!(is_secure_base_url("HTTPS://backend.example.com/"));
    }
}
