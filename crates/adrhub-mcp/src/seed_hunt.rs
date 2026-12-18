//! Local unsent Decision Records for the Hunt repositories, designed against the hub's mock
//! records in provenance-be `src/seed/hunt.rs`. Used by `seed_local`.
//!
//! - `major-be`: every conflict kind (same ID reworded, same ID changed, overlapping Affects),
//!   plus one record that conflicts with nothing.
//! - `csp-be`: new IDs in folders the hub records do not touch, so nothing conflicts.

use mongodb::bson::{DateTime, oid::ObjectId};

use crate::store::{AdrDoc, Status};

pub const MAJOR_BE: &str = "bitbucket.org/huntmilitarycommunities/major-be";
pub const CSP_BE: &str = "bitbucket.org/huntmilitarycommunities/csp-be";

/// Author of the hub's mock records; a local copy that keeps it differs only where intended.
const HUB_AUTHOR: &str = "seed@example.com";
const LOCAL_AUTHOR: &str = "local-seed@example.com";

/// One local record, also written as `docs/adr/<file>.md` in the repository.
pub struct LocalMock {
    pub adr_id: &'static str,
    pub status: Status,
    pub title: &'static str,
    pub problem: &'static str,
    pub decisions: &'static str,
    pub alternates: &'static str,
    pub consequences: &'static str,
    pub affects: &'static [&'static str],
    pub concepts: &'static [&'static str],
    pub rules: &'static [&'static str],
    pub author: &'static str,
}

/// The local mocks for `identifier`, or `None` for Projects that use the default seed.
pub fn mocks(identifier: &str) -> Option<&'static [LocalMock]> {
    match identifier {
        MAJOR_BE => Some(&MAJOR_BE_LOCAL),
        CSP_BE => Some(&CSP_BE_LOCAL),
        _ => None,
    }
}

pub fn to_docs(mocks: &[LocalMock], project_id: ObjectId, now: DateTime) -> Vec<AdrDoc> {
    let strings = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect();
    mocks
        .iter()
        .map(|mock| AdrDoc {
            project_id,
            adr_id: mock.adr_id.to_owned(),
            status: mock.status,
            title: mock.title.to_owned(),
            problem_statement: mock.problem.to_owned(),
            decisions_taken: mock.decisions.to_owned(),
            alternate_decisions: mock.alternates.to_owned(),
            consequences: mock.consequences.to_owned(),
            affects: strings(mock.affects),
            concepts: strings(mock.concepts),
            rules: strings(mock.rules),
            rule_checks: Vec::new(),
            spec: None,
            supersedes: Vec::new(),
            superseded_by: None,
            created_by: mock.author.to_owned(),
            updated_by: mock.author.to_owned(),
            created_at: now,
            updated_at: now,
            pushed_at: None,
        })
        .collect()
}

const MAJOR_BE_LOCAL: [LocalMock; 4] = [
    // Same as the hub's Major_ADR_001 except the wording of Decisions: an Agent can resolve it.
    LocalMock {
        adr_id: "Major_ADR_001",
        status: Status::Accepted,
        title: "Queue notifications through SQS",
        problem: "Sending notifications inline from request handlers made API latency depend on email and SMS providers.",
        decisions: "Request handlers never send a notification themselves; they publish it to the SQS notifications queue and the notification consumer delivers it.",
        alternates: "Sending inline with a short timeout was rejected: provider outages still failed user requests.",
        consequences: "Notifications are eventually delivered; the consumer must be monitored for queue depth.",
        affects: &["services/notification_service/", "shared/sqs_consumer/"],
        concepts: &["Notification"],
        rules: &["notifications are queued on SQS, never sent inline"],
        author: HUB_AUTHOR,
    },
    // Decisions and status differ from the hub's Major_ADR_002: only a person can resolve it.
    LocalMock {
        adr_id: "Major_ADR_002",
        status: Status::Pending,
        title: "Sync residents from Yardi nightly",
        problem: "Resident and lease data lives in Yardi and must be mirrored for the app.",
        decisions: "Replace the nightly batch with near real-time sync: poll Yardi every 15 minutes for changed residents and leases.",
        alternates: "Keeping the nightly batch was rejected because move-ins were invisible for up to a day.",
        consequences: "More Yardi API calls; the job must respect Yardi rate limits.",
        affects: &["services/yardi_service/"],
        concepts: &["Resident Sync"],
        rules: &["yardi sync polls every 15 minutes"],
        author: LOCAL_AUTHOR,
    },
    // A new ID whose Affects overlap the hub's Major_ADR_003 with different Rules.
    LocalMock {
        adr_id: "Major_ADR_021",
        status: Status::Accepted,
        title: "Fixed delay between push notification retries",
        problem: "Backoff made retry timing hard to predict for support.",
        decisions: "Retry a failed push every 30 seconds, at most three attempts.",
        alternates: "Exponential backoff was considered but makes delivery time unpredictable.",
        consequences: "Retries are predictable but can hit provider throttling.",
        affects: &["services/push_notification_service/"],
        concepts: &["Push Notification"],
        rules: &["push retries use a fixed 30 second delay"],
        author: LOCAL_AUTHOR,
    },
    // Touches a folder no hub record covers: conflicts with nothing.
    LocalMock {
        adr_id: "Major_ADR_022",
        status: Status::Pending,
        title: "Send SMS through a single provider client",
        problem: "SMS sending code is duplicated across services.",
        decisions: "All SMS goes through the client in sms_notification_service.",
        alternates: "Per-service provider calls were rejected as duplicated config.",
        consequences: "Switching SMS provider touches one module.",
        affects: &["services/sms_notification_service/"],
        concepts: &["Notification"],
        rules: &["sms is sent only through sms_notification_service"],
        author: LOCAL_AUTHOR,
    },
];

const CSP_BE_LOCAL: [LocalMock; 3] = [
    LocalMock {
        adr_id: "Csp_ADR_010",
        status: Status::Accepted,
        title: "Access the database only through repositories",
        problem: "Route handlers were building SQLAlchemy queries directly.",
        decisions: "Every database read and write goes through a class in app/repositories; services never import the session directly.",
        alternates: "Queries in services were rejected as hard to test.",
        consequences: "Each new table needs a repository class.",
        affects: &["app/repositories/"],
        concepts: &["Repository"],
        rules: &["only repositories use the database session"],
        author: LOCAL_AUTHOR,
    },
    LocalMock {
        adr_id: "Csp_ADR_011",
        status: Status::Pending,
        title: "Make scheduled jobs idempotent",
        problem: "Jobs re-ran after deploys and created duplicate records.",
        decisions: "Every job in app/jobs records a run key and skips work already done for that key.",
        alternates: "Distributed locks were rejected as more infrastructure.",
        consequences: "Jobs can be retried safely.",
        affects: &["app/jobs/"],
        concepts: &["Scheduled Job"],
        rules: &["jobs are safe to run twice"],
        author: LOCAL_AUTHOR,
    },
    LocalMock {
        adr_id: "Csp_ADR_012",
        status: Status::Accepted,
        title: "Validate requests with Pydantic schemas",
        problem: "Request validation was scattered across handlers.",
        decisions: "Every request and response body is a Pydantic model in app/schemas.",
        alternates: "Manual dict validation was rejected.",
        consequences: "OpenAPI docs stay accurate.",
        affects: &["app/schemas/"],
        concepts: &[],
        rules: &["route bodies are pydantic models"],
        author: LOCAL_AUTHOR,
    },
];

/// The file name and Markdown for `mock`, in the repo's `docs/adr` format.
pub fn to_markdown(mock: &LocalMock, project: &str) -> (String, String) {
    let slug: String = mock
        .title
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let file = format!("{}_{slug}.md", mock.adr_id.replace('_', "-"));
    let status = match mock.status {
        Status::Pending => "Pending",
        Status::Accepted => "Accepted",
        Status::Rejected => "Rejected",
        Status::Superseded => "Superseded",
    };
    let list = |items: &[&str], sep: &str| {
        if items.is_empty() { "none".to_owned() } else { items.join(sep) }
    };
    let text = format!(
        "Status: {status}\n\nid: {id}\n\ntitle: {title}\n\nAffects: {affects}\n\nConcepts: {concepts}\n\n\
         Problem statement: {problem}\n\nDecisions taken: {decisions}\n\n\
         Alternate decisions: {alternates}\n\nConsequences: {consequences}\n\n\
         Superseded: none\n\nSuperseded by: none\n\nRules: {rules}\n\nProject: {project}\n\nSpec: none\n",
        id = mock.adr_id,
        title = mock.title,
        affects = list(mock.affects, ", "),
        concepts = list(mock.concepts, ", "),
        problem = mock.problem,
        decisions = mock.decisions,
        alternates = mock.alternates,
        consequences = mock.consequences,
        rules = list(mock.rules, ". "),
    );
    (file, text)
}
