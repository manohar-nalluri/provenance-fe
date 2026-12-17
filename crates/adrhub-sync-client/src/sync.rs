//! `GET /sync`, `PUT /projects/{project}/adrs/{adr_id}` and
//! `POST /projects/{project}/adrs/bulk`: exchange ADRs with the backend.

use serde::{Deserialize, Serialize};

use crate::link::{auth_status_failure, build_agent, failure, is_secure_base_url};
use crate::{ApiFailure, CallError, TokenProvider, call_with_auth};

/// A Rule Check as the backend carries it: a pattern finding code that breaks one of the ADR's
/// Rules, with its own `pending`/`accepted` status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubRuleCheck {
    pub rule: u32,
    pub language: String,
    pub pattern: String,
    pub message: String,
    pub status: String,
}

/// An ADR as the backend returns it (`AdrView`).
// ADR: Sam-ADR-012
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubAdr {
    pub project_id: String,
    pub adr_id: String,
    pub status: String,
    pub title: String,
    pub problem_statement: String,
    pub decisions_taken: String,
    pub alternate_decisions: String,
    pub consequences: String,
    pub affects: Vec<String>,
    pub concepts: Vec<String>,
    pub rules: Vec<String>,
    /// `None` from a hub that predates Rule Checks: it says nothing about them, so the app
    /// keeps its own.
    #[serde(default)]
    pub rule_checks: Option<Vec<HubRuleCheck>>,
    pub spec: Option<String>,
    pub supersedes: Vec<String>,
    pub superseded_by: Option<String>,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// Every field of an ADR the app sends; the ADR ID travels in the path.
// ADR: Sam-ADR-012
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdrInput {
    pub status: String,
    pub title: String,
    pub problem_statement: String,
    pub decisions_taken: String,
    pub alternate_decisions: String,
    pub consequences: String,
    pub affects: Vec<String>,
    pub concepts: Vec<String>,
    pub rules: Vec<String>,
    #[serde(default)]
    pub rule_checks: Vec<HubRuleCheck>,
    pub spec: Option<String>,
    pub supersedes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
}

/// One ADR of the Initial Upload (`BulkAdrInput`).
// ADR: Sam-ADR-012
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkAdr {
    pub adr_id: String,
    #[serde(flatten)]
    pub adr: AdrInput,
}

/// A Spec as the backend returns it (`SpecView`).
// ADR: Sam-ADR-012
// ADR: Sam-ADR-014
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubSpec {
    pub project_id: String,
    pub spec_id: String,
    pub title: String,
    pub content: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// A Concept as the backend returns it (`ConceptView`).
// ADR: Sam-ADR-012
// ADR: Sam-ADR-014
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubConcept {
    pub project_id: String,
    pub concept: String,
    pub aliases: Vec<String>,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: String,
    pub updated_at: String,
}

/// ADRs, Specs and Concepts changed since the previous Sync, and the `since`
/// for the next one. An older backend omits `specs` and `concepts`.
// ADR: Sam-ADR-012
// ADR: Sam-ADR-014
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SyncPage {
    pub adrs: Vec<HubAdr>,
    #[serde(default)]
    pub specs: Vec<HubSpec>,
    #[serde(default)]
    pub concepts: Vec<HubConcept>,
    pub synced_at: String,
}

fn percent_encode(raw: &str) -> String {
    let mut encoded = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn send(
    agent: &ureq::Agent,
    method: &str,
    url: &str,
    token: &str,
    body: Option<&serde_json::Value>,
) -> Result<String, ApiFailure> {
    let authorization = format!("Bearer {token}");
    let outcome = match (method, body) {
        ("GET", _) => agent
            .get(url)
            .header("Authorization", &authorization)
            .call(),
        ("PUT", Some(json)) => agent
            .put(url)
            .header("Authorization", &authorization)
            .send_json(json),
        (_, Some(json)) => agent
            .post(url)
            .header("Authorization", &authorization)
            .send_json(json),
        _ => return Err(failure(0, "invalid_request", "request body is missing")),
    };
    let mut response =
        outcome.map_err(|_| failure(0, "network_error", "cannot reach the backend"))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|_| failure(status, "network_error", "cannot read the backend response"))?;
    if !(200..300).contains(&status) {
        return Err(auth_status_failure(ApiFailure::from_body(status, &text)));
    }
    Ok(text)
}

fn call(
    base_url: &str,
    provider: &dyn TokenProvider,
    method: &str,
    path_and_query: &str,
    body: Option<serde_json::Value>,
) -> Result<String, CallError> {
    if !is_secure_base_url(base_url) {
        return Err(CallError::Api(failure(
            0,
            "insecure_backend_url",
            "Backend URL must use https",
        )));
    }
    let url = format!("{}{path_and_query}", base_url.trim_end_matches('/'));
    let agent = build_agent();
    call_with_auth(provider, |token| {
        send(&agent, method, &url, token, body.as_ref())
    })
}

fn to_json<T: Serialize>(value: &T) -> Result<serde_json::Value, CallError> {
    serde_json::to_value(value)
        .map_err(|_| CallError::Api(failure(0, "invalid_request", "cannot encode the request")))
}

/// Fetch the ADRs changed since `since` across the User's linked Projects.
///
/// Args:
///     base_url: Backend root; a trailing `/` is ignored.
///     provider: Source of the bearer token.
///     since: `synced_at` of the previous page, or `None` for every ADR.
///
/// Returns: the changed ADRs and the next `since`, or a [`CallError`].
// ADR: Sam-ADR-012
pub fn pull_changes(
    base_url: &str,
    provider: &dyn TokenProvider,
    since: Option<&str>,
) -> Result<SyncPage, CallError> {
    let path = match since {
        Some(value) => format!("/sync?since={}", percent_encode(value)),
        None => "/sync".to_owned(),
    };
    let text = call(base_url, provider, "GET", &path, None)?;
    serde_json::from_str(&text).map_err(|_| {
        CallError::Api(failure(
            200,
            "invalid_response",
            "unreadable backend response",
        ))
    })
}

/// Create or update one ADR of a Project.
///
/// Args:
///     base_url: Backend root; a trailing `/` is ignored.
///     provider: Source of the bearer token.
///     project_id: Server-generated Project ID.
///     adr_id: ADR ID chosen by the app.
///     adr: Every field of the ADR.
///
/// Returns: `()` once the backend stored the ADR, or a [`CallError`].
// ADR: Sam-ADR-012
pub fn push_adr(
    base_url: &str,
    provider: &dyn TokenProvider,
    project_id: &str,
    adr_id: &str,
    adr: &AdrInput,
) -> Result<(), CallError> {
    let path = format!(
        "/projects/{}/adrs/{}",
        percent_encode(project_id),
        percent_encode(adr_id)
    );
    call(base_url, provider, "PUT", &path, Some(to_json(adr)?)).map(|_| ())
}

/// The body of `PUT /projects/{project}/specs/{spec_id}` (`SpecInput`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SpecInput {
    pub title: String,
    pub content: String,
}

/// The body of `PUT /projects/{project}/concepts/{concept}` (`ConceptRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConceptInput {
    pub aliases: Vec<String>,
}

/// Upload one Spec of a Project. Specs never change: re-sending an identical Spec is a safe
/// retry, a different one under the same ID is refused (`spec_conflict`).
///
/// Args:
///     base_url: Backend root; a trailing `/` is ignored.
///     provider: Source of the bearer token.
///     project_id: Server-generated Project ID.
///     spec_id: Spec ID minted by the app.
///     spec: Title and content.
///
/// Returns: `()` once the backend stored the Spec, or a [`CallError`].
pub fn push_spec(
    base_url: &str,
    provider: &dyn TokenProvider,
    project_id: &str,
    spec_id: &str,
    spec: &SpecInput,
) -> Result<(), CallError> {
    let path = format!(
        "/projects/{}/specs/{}",
        percent_encode(project_id),
        percent_encode(spec_id)
    );
    call(base_url, provider, "PUT", &path, Some(to_json(spec)?)).map(|_| ())
}

/// Create a Concept of a Project, or add Aliases to it. Safe to retry; a name or Alias owned
/// by another Concept is refused (`alias_taken`).
///
/// Args:
///     base_url: Backend root; a trailing `/` is ignored.
///     provider: Source of the bearer token.
///     project_id: Server-generated Project ID.
///     concept: The Concept's name.
///     input: Its Aliases.
///
/// Returns: `()` once the backend stored the Concept, or a [`CallError`].
pub fn push_concept(
    base_url: &str,
    provider: &dyn TokenProvider,
    project_id: &str,
    concept: &str,
    input: &ConceptInput,
) -> Result<(), CallError> {
    let path = format!(
        "/projects/{}/concepts/{}",
        percent_encode(project_id),
        percent_encode(concept)
    );
    call(base_url, provider, "PUT", &path, Some(to_json(input)?)).map(|_| ())
}

/// Initial Upload: store every ADR as sent, overwriting by ADR ID.
///
/// Args:
///     base_url: Backend root; a trailing `/` is ignored.
///     provider: Source of the bearer token.
///     project_id: Server-generated Project ID.
///     adrs: The ADRs to store.
///
/// Returns: `()` once the backend stored them, or a [`CallError`].
// ADR: Sam-ADR-012
pub fn bulk_upload(
    base_url: &str,
    provider: &dyn TokenProvider,
    project_id: &str,
    adrs: &[BulkAdr],
) -> Result<(), CallError> {
    let path = format!("/projects/{}/adrs/bulk", percent_encode(project_id));
    call(base_url, provider, "POST", &path, Some(to_json(&adrs)?)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::tests::{Fake, error_body, stub};
    use crate::{CallError, RejectReason};

    const ADR_VIEW: &str = r#"{"project_id":"665f1c2e9b1e8a3d4c5b6a79","adr_id":"Sam_ADR_001","status":"accepted","title":"T","problem_statement":"P","decisions_taken":"D","alternate_decisions":"A","consequences":"C","affects":["src/"],"concepts":["Sync"],"rules":["r"],"spec":null,"supersedes":[],"superseded_by":null,"created_by":"a@b.c","updated_by":"a@b.c","created_at":"2026-01-01T12:00:00Z","updated_at":"2026-01-02T12:00:00Z","extra":1}"#;

    fn sync_body() -> String {
        format!(r#"{{"adrs":[{ADR_VIEW}],"synced_at":"2026-01-03T00:00:00Z"}}"#)
    }

    fn input() -> AdrInput {
        AdrInput {
            status: "pending".into(),
            title: "T".into(),
            problem_statement: "P".into(),
            decisions_taken: "D".into(),
            alternate_decisions: "A".into(),
            consequences: "C".into(),
            affects: vec!["src/".into()],
            concepts: vec![],
            rules: vec![],
            rule_checks: vec![],
            spec: None,
            supersedes: vec![],
            superseded_by: None,
        }
    }

    fn bulk() -> BulkAdr {
        BulkAdr {
            adr_id: "ADR-1".into(),
            adr: input(),
        }
    }

    fn body_of(request: &str) -> serde_json::Value {
        serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap()
    }

    #[test]
    fn openapi_shaped_bodies_should_deserialize() {
        let view: HubAdr = serde_json::from_str(ADR_VIEW).unwrap();
        assert_eq!(view.adr_id, "Sam_ADR_001");
        assert_eq!(view.status, "accepted");
        assert_eq!(view.spec, None);
        assert_eq!(view.updated_at, "2026-01-02T12:00:00Z");
        let page: SyncPage = serde_json::from_str(&sync_body()).unwrap();
        assert_eq!(page.adrs, vec![view]);
        assert_eq!(page.synced_at, "2026-01-03T00:00:00Z");
    }

    #[test]
    fn sync_page_parses_specs_and_concepts() {
        let body = r##"{"adrs":[],"specs":[{"project_id":"p1","spec_id":"2026-12-18-x.md","title":"S","content":"# S","created_by":"a@b.c","created_at":"2026-01-01T12:00:00Z","updated_at":"2026-01-02T12:00:00Z","extra":1}],"concepts":[{"project_id":"p1","concept":"Sync","aliases":["Pull"],"created_by":"a@b.c","updated_by":"d@e.f","created_at":"2026-01-01T12:00:00Z","updated_at":"2026-01-02T12:00:00Z"}],"synced_at":"2026-01-03T00:00:00Z"}"##;
        let page: SyncPage = serde_json::from_str(body).unwrap();
        assert_eq!(page.specs.len(), 1);
        assert_eq!(page.specs[0].spec_id, "2026-12-18-x.md");
        assert_eq!(page.specs[0].content, "# S");
        assert_eq!(page.specs[0].updated_at, "2026-01-02T12:00:00Z");
        assert_eq!(page.concepts.len(), 1);
        assert_eq!(page.concepts[0].concept, "Sync");
        assert_eq!(page.concepts[0].aliases, vec!["Pull".to_owned()]);
        assert_eq!(page.concepts[0].updated_by, "d@e.f");
    }

    #[test]
    fn sync_page_without_new_fields_defaults_to_empty() {
        let page: SyncPage = serde_json::from_str(&sync_body()).unwrap();
        assert!(page.specs.is_empty());
        assert!(page.concepts.is_empty());
    }

    #[test]
    fn pull_without_since_should_omit_query() {
        let (base, handle) = stub(vec![(200, sync_body())]);
        let page = pull_changes(&base, &Fake, None).unwrap();
        assert_eq!(page.adrs.len(), 1);
        let request = handle.join().unwrap().remove(0);
        assert!(request.starts_with("GET /sync HTTP/1.1"), "{request}");
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer old")
        );
    }

    #[test]
    fn pull_should_url_encode_since() {
        let (base, handle) = stub(vec![(200, sync_body())]);
        pull_changes(&base, &Fake, Some("2026-01-01T12:00:00+00:00")).unwrap();
        let request = handle.join().unwrap().remove(0);
        assert!(
            request.starts_with("GET /sync?since=2026-01-01T12%3A00%3A00%2B00%3A00 "),
            "{request}"
        );
    }

    #[test]
    fn pull_invalid_since_should_be_api_error() {
        let (base, _h) = stub(vec![(422, error_body("invalid_since"))]);
        match pull_changes(&base, &Fake, Some("x")) {
            Err(CallError::Api(f)) => {
                assert_eq!((f.status, f.code.as_str()), (422, "invalid_since"))
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn pull_token_expired_should_retry_once() {
        let (base, handle) = stub(vec![(401, error_body("token_expired")), (200, sync_body())]);
        assert!(pull_changes(&base, &Fake, None).is_ok());
        let seen = handle.join().unwrap();
        assert!(seen[0].to_ascii_lowercase().contains("bearer old"));
        assert!(seen[1].to_ascii_lowercase().contains("bearer new"));
    }

    #[test]
    fn pull_invalid_token_should_reject() {
        let (base, _h) = stub(vec![(401, error_body("invalid_token"))]);
        assert_eq!(
            pull_changes(&base, &Fake, None),
            Err(CallError::AuthRejected(RejectReason::Invalid))
        );
    }

    #[test]
    fn pull_malformed_body_should_be_invalid_response() {
        let (base, _h) = stub(vec![(200, "{nope".into())]);
        match pull_changes(&base, &Fake, None) {
            Err(CallError::Api(f)) => assert_eq!(f.code, "invalid_response"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn unreachable_server_should_be_network_error() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let base = format!("http://127.0.0.1:{port}");
        for result in [
            pull_changes(&base, &Fake, None).map(|_| ()),
            push_adr(&base, &Fake, "p1", "ADR-1", &input()),
            bulk_upload(&base, &Fake, "p1", &[bulk()]),
        ] {
            match result {
                Err(CallError::Api(f)) => assert_eq!(f.code, "network_error"),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn insecure_base_should_be_refused() {
        for result in [
            pull_changes("http://backend.example.com", &Fake, None).map(|_| ()),
            push_adr("http://backend.example.com", &Fake, "p", "a", &input()),
            bulk_upload("http://backend.example.com", &Fake, "p", &[]),
        ] {
            match result {
                Err(CallError::Api(f)) => assert_eq!(f.code, "insecure_backend_url"),
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn push_should_put_adr_json_with_bearer() {
        let (base, handle) = stub(vec![(200, ADR_VIEW.into())]);
        push_adr(&format!("{base}/"), &Fake, "p1", "ADR-1", &input()).unwrap();
        let request = handle.join().unwrap().remove(0);
        assert!(
            request.starts_with("PUT /projects/p1/adrs/ADR-1 "),
            "{request}"
        );
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer old")
        );
        let body = body_of(&request);
        assert_eq!(body["status"], "pending");
        assert_eq!(body["affects"], serde_json::json!(["src/"]));
        assert!(body.get("adr_id").is_none());
        assert!(body.get("superseded_by").is_none());
    }

    #[test]
    fn push_spec_should_put_title_and_content() {
        let (base, handle) = stub(vec![(201, "{}".into())]);
        let spec = SpecInput {
            title: "Tax".into(),
            content: "# Tax \"rounding\"".into(),
        };
        push_spec(&base, &Fake, "p1", "3fa9c2d1_Spec_004_tax", &spec).unwrap();
        let request = handle.join().unwrap().remove(0);
        assert!(
            request.starts_with("PUT /projects/p1/specs/3fa9c2d1_Spec_004_tax "),
            "{request}"
        );
        let body = body_of(&request);
        assert_eq!(body["title"], "Tax");
        assert_eq!(body["content"], "# Tax \"rounding\"");
    }

    #[test]
    fn push_concept_should_encode_the_name_and_send_aliases() {
        let (base, handle) = stub(vec![(200, "{}".into())]);
        let input = ConceptInput {
            aliases: vec!["Books".into()],
        };
        push_concept(&base, &Fake, "p1", "Tax Rounding/EU", &input).unwrap();
        let request = handle.join().unwrap().remove(0);
        assert!(
            request.starts_with("PUT /projects/p1/concepts/Tax%20Rounding%2FEU "),
            "{request}"
        );
        assert_eq!(body_of(&request)["aliases"], serde_json::json!(["Books"]));
    }

    #[test]
    fn push_spec_conflict_should_surface() {
        let (base, _handle) = stub(vec![(409, error_body("spec_conflict"))]);
        let spec = SpecInput {
            title: "T".into(),
            content: "C".into(),
        };
        let err = push_spec(&base, &Fake, "p1", "s", &spec).unwrap_err();
        assert!(
            matches!(&err, CallError::Api(f) if f.status == 409 && f.code == "spec_conflict"),
            "{err:?}"
        );
    }

    #[test]
    fn rule_checks_should_travel_both_ways() {
        let with_checks = ADR_VIEW.replace(
            r#""rules":["r"]"#,
            r#""rules":["r"],"rule_checks":[{"rule":1,"language":"rust","pattern":"$A as f64","message":"m","status":"accepted"}]"#,
        );
        let view: HubAdr = serde_json::from_str(&with_checks).unwrap();
        let check = HubRuleCheck {
            rule: 1,
            language: "rust".into(),
            pattern: "$A as f64".into(),
            message: "m".into(),
            status: "accepted".into(),
        };
        assert_eq!(view.rule_checks, Some(vec![check.clone()]));
        // A hub that does not send them says nothing about them; an empty list means none.
        let old: HubAdr = serde_json::from_str(ADR_VIEW).unwrap();
        assert_eq!(old.rule_checks, None);
        let none: HubAdr =
            serde_json::from_str(&ADR_VIEW.replace(r#""rules":["r"]"#, r#""rules":["r"],"rule_checks":[]"#))
                .unwrap();
        assert_eq!(none.rule_checks, Some(vec![]));

        let (base, handle) = stub(vec![(200, ADR_VIEW.into())]);
        let mut sent = input();
        sent.rule_checks = vec![check];
        push_adr(&base, &Fake, "p1", "ADR-1", &sent).unwrap();
        let body = body_of(&handle.join().unwrap().remove(0));
        assert_eq!(body["rule_checks"][0]["pattern"], "$A as f64");
        assert_eq!(body["rule_checks"][0]["status"], "accepted");
    }

    #[test]
    fn push_should_encode_path_segments() {
        let (base, handle) = stub(vec![(200, ADR_VIEW.into())]);
        push_adr(&base, &Fake, "p/1", "A B?#", &input()).unwrap();
        let request = handle.join().unwrap().remove(0);
        assert!(
            request.starts_with("PUT /projects/p%2F1/adrs/A%20B%3F%23 "),
            "{request}"
        );
    }

    #[test]
    fn push_errors_should_surface() {
        for (status, code) in [
            (403, "not_linked"),
            (404, "project_not_found"),
            (422, "invalid_body"),
        ] {
            let (base, _h) = stub(vec![(status, error_body(code))]);
            match push_adr(&base, &Fake, "p1", "a", &input()) {
                Err(CallError::Api(f)) => assert_eq!((f.status, f.code.as_str()), (status, code)),
                Err(CallError::AuthRejected(_)) if status == 403 => {}
                other => panic!("unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn bulk_should_post_array_with_adr_ids() {
        let (base, handle) = stub(vec![(200, format!("[{ADR_VIEW}]"))]);
        bulk_upload(&base, &Fake, "p1", &[bulk()]).unwrap();
        let request = handle.join().unwrap().remove(0);
        assert!(
            request.starts_with("POST /projects/p1/adrs/bulk "),
            "{request}"
        );
        let body = body_of(&request);
        assert_eq!(body[0]["adr_id"], "ADR-1");
        assert_eq!(body[0]["title"], "T");
    }

    #[test]
    fn bulk_token_expired_should_retry_once() {
        let (base, handle) = stub(vec![(401, error_body("token_expired")), (200, "[]".into())]);
        bulk_upload(&base, &Fake, "p1", &[]).unwrap();
        assert_eq!(handle.join().unwrap().len(), 2);
    }
}
