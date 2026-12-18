//! Local unsent Decision Records for the Hunt repositories, designed against the hub's mock
//! records in provenance-be `src/seed/hunt.rs`. Used by `seed_local`.
//!
//! - `major-be`: every conflict kind (same ID reworded, same ID changed, overlapping Affects),
//!   plus one record that conflicts with nothing.
//! - `csp-be`: new IDs in folders the hub records do not touch, so nothing conflicts.

use mongodb::bson::{DateTime, oid::ObjectId};

use crate::store::{AdrDoc, ConceptDoc, SpecDoc, Status};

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
    pub spec: Option<&'static str>,
    pub author: &'static str,
}

/// The local mocks for `identifier`, or `None` for Projects that use the default seed.
pub fn mocks(identifier: &str) -> Option<&'static [LocalMock]> {
    match identifier {
        MAJOR_BE => Some(&MAJOR_BE_LOCAL[..]),
        CSP_BE => Some(&CSP_BE_LOCAL[..]),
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
            spec: mock.spec.map(str::to_owned),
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


macro_rules! id {
    ($h:expr, $kind:literal, $n:literal, $name:literal) => {
        concat!($h, "_", $kind, "_", $n, "_", $name)
    };
}

const SPEC_COMM: &str = "2de321e1_Spec_001_service-communication";
const SPEC_MSG: &str = "2de321e1_Spec_002_async-messaging";
const SPEC_WO: &str = "2de321e1_Spec_004_work-order-lifecycle";
const SPEC_INT: &str = "2de321e1_Spec_005_external-integrations";
const SPEC_NOTIFY: &str = "9a47e0c0_Spec_001_notification-delivery";
const SPEC_ERRORS: &str = "9a47e0c0_Spec_003_api-error-handling";

/// Nine records edited locally under the hub's own IDs (each a conflict) and four new ones.
const MAJOR_BE_LOCAL: [LocalMock; 13] = [
    // Only the wording of Decisions differs: an Agent can resolve it.
    LocalMock {
        adr_id: id!("2de321e1", "ADR", "001", "call-services-through-api-manager"),
        status: Status::Accepted,
        title: "Call other services through the API manager",
        problem: "Services called each other with hand-built URLs, so a moved route broke callers silently.",
        decisions: "No service builds a URL for another service; each call is `make_api_call(service_name, api_name, ...)`, which finds the route in `route_mapper`.",
        alternates: "A service mesh was rejected as too much infrastructure for eight services.",
        consequences: "A new route must be added to `route_mapper` before anyone can call it.",
        affects: &["shared/api_manager/"],
        concepts: &["Service Call"],
        rules: &["inter-service calls go through make_api_call", "routes are declared in route_mapper"],
        spec: Some(SPEC_COMM),
        author: HUB_AUTHOR,
    },
    // Decisions and status differ: only a person can resolve it.
    LocalMock {
        adr_id: id!("2de321e1", "ADR", "002", "propagate-request-id"),
        status: Status::Pending,
        title: "Propagate the request ID across services",
        problem: "A failed request could not be followed from core_service into the services it called.",
        decisions: "Replace X-Request-ID with the W3C `traceparent` header, set by the middleware and forwarded by `make_api_call`.",
        alternates: "Keeping X-Request-ID was rejected: it does not interoperate with our APM vendor.",
        consequences: "Every service must be redeployed together; old and new headers do not mix.",
        affects: &["shared/middleware/", "shared/utils/request_id.py", "shared/utils/request_id_logging_filter.py"],
        concepts: &["Request ID", "Service Call"],
        rules: &["every downstream call carries traceparent"],
        spec: Some(SPEC_COMM),
        author: LOCAL_AUTHOR,
    },
    LocalMock {
        adr_id: id!("2de321e1", "ADR", "003", "sqs-consumers-extend-base-consumer"),
        status: Status::Accepted,
        title: "SQS consumers extend the base consumer",
        problem: "Each service polled SQS its own way, with different retry and delete behaviour.",
        decisions: "Every consumer extends `BaseSQSConsumer` and only implements `process_message`. A message is received at most 5 times, then SQS moves it to the dead letter queue.",
        alternates: "A Celery worker pool was rejected; SQS is already the transport.",
        consequences: "Slow consumers hold a message longer before it reaches the dead letter queue.",
        affects: &["shared/sqs_consumer/"],
        concepts: &["SQS Consumer", "Dead Letter Queue"],
        rules: &["consumers extend BaseSQSConsumer", "max_receive_count is 5"],
        spec: Some(SPEC_MSG),
        author: LOCAL_AUTHOR,
    },
    LocalMock {
        adr_id: id!("2de321e1", "ADR", "004", "encrypt-pii-fields-with-fernet"),
        status: Status::Accepted,
        title: "Encrypt PII fields with Fernet",
        problem: "Resident phone numbers and emails were stored in plain text.",
        decisions: "PII columns are encrypted with AES-256-GCM through `encrypt_field`; the data key comes from AWS KMS, not Secrets Manager.",
        alternates: "Fernet was kept for v1 but its AES-128-CBC mode did not pass the security review.",
        consequences: "Existing Fernet data needs a one-time re-encryption job.",
        affects: &["shared/utils/encryption_utils.py"],
        concepts: &["Field Encryption", "Secret"],
        rules: &["pii fields are stored only through encrypt_field", "data keys come from KMS"],
        spec: None,
        author: LOCAL_AUTHOR,
    },
    LocalMock {
        adr_id: id!("2de321e1", "ADR", "007", "realtime-updates-over-mqtt"),
        status: Status::Accepted,
        title: "Send realtime updates over MQTT",
        problem: "The mobile app polled for work order changes every few seconds.",
        decisions: "Services publish changes with `mqtt_publish`, using topics from `MqttTopics` only, at QoS 1 so a dropped update is redelivered.",
        alternates: "QoS 0 was rejected after users missed status changes.",
        consequences: "Subscribers must ignore duplicate messages.",
        affects: &["shared/utils/mqtt_utils.py", "shared/constant/mqtt_topics.py"],
        concepts: &["Realtime Update", "Work Order"],
        rules: &["mqtt topics come from MqttTopics", "realtime updates use qos 1"],
        spec: Some(SPEC_WO),
        author: LOCAL_AUTHOR,
    },
    LocalMock {
        adr_id: id!("2de321e1", "ADR", "008", "sla-targets-in-code"),
        status: Status::Pending,
        title: "Keep SLA targets in code",
        problem: "SLA response and completion times differ per property group and priority.",
        decisions: "Move SLA targets into an `sla_targets` table so property managers can change them without a deploy.",
        alternates: "Keeping `SLA_CONFIG` in code was rejected: property managers ask for changes monthly.",
        consequences: "A migration and an admin screen are needed; reads add a database call.",
        affects: &["shared/constant/sla_config.py"],
        concepts: &["SLA", "Work Order"],
        rules: &["sla targets are read from the sla_targets table"],
        spec: Some(SPEC_WO),
        author: LOCAL_AUTHOR,
    },
    // Only the Problem wording differs: an Agent can resolve it.
    LocalMock {
        adr_id: id!("2de321e1", "ADR", "009", "schema-changes-as-alembic-migrations"),
        status: Status::Accepted,
        title: "Ship schema changes as Alembic migrations",
        problem: "Schema changes were applied by hand on each server and the environments drifted apart.",
        decisions: "Every schema change is an Alembic migration in `services/database_service/app/migrations/`.",
        alternates: "Hand-written SQL scripts were rejected; they are not ordered or tracked.",
        consequences: "Deployments run `alembic upgrade head` before the services start.",
        affects: &["services/database_service/app/migrations/"],
        concepts: &["Schema Migration"],
        rules: &["schema changes ship as alembic migrations"],
        spec: None,
        author: HUB_AUTHOR,
    },
    LocalMock {
        adr_id: id!("2de321e1", "ADR", "010", "sync-residents-from-yardi-nightly"),
        status: Status::Pending,
        title: "Sync residents from Yardi nightly",
        problem: "Resident and lease data lives in Yardi and must be mirrored for the app.",
        decisions: "Replace the nightly batch with near real-time sync: poll Yardi every 15 minutes for changed residents and leases.",
        alternates: "Keeping the nightly batch was rejected because move-ins were invisible for up to a day.",
        consequences: "More Yardi API calls; the job must respect Yardi rate limits.",
        affects: &["services/yardi_service/"],
        concepts: &["Resident Sync"],
        rules: &["yardi sync polls every 15 minutes"],
        spec: Some(SPEC_INT),
        author: LOCAL_AUTHOR,
    },
    LocalMock {
        adr_id: id!("9a47e0c0", "ADR", "003", "push-retries-use-exponential-backoff"),
        status: Status::Accepted,
        title: "Push notification retries use exponential backoff",
        problem: "Push providers throttle bursts of retries after an outage.",
        decisions: "Retry a failed push every 30 seconds, at most 3 attempts, then mark it failed.",
        alternates: "Exponential backoff was rejected: support cannot predict when a push arrives.",
        consequences: "Retries are predictable but can hit provider throttling.",
        affects: &["services/push_notification_service/", "shared/utils/push_notification_util.py"],
        concepts: &["Push Notification"],
        rules: &["push retries use a fixed 30 second delay"],
        spec: Some(SPEC_NOTIFY),
        author: M_AUTHOR,
    },
    // New records no hub record covers: no conflict.
    LocalMock {
        adr_id: id!("9a47e0c0", "ADR", "005", "return-errors-through-the-response-factory"),
        status: Status::Pending,
        title: "Return errors through the response factory",
        problem: "Each controller shaped its own error JSON, so the mobile app parsed five formats.",
        decisions: "Controllers raise the exceptions in `shared/models/exception.py`; `exception_handler` turns them into one response shape through `response_factory`.",
        alternates: "Per-controller try/except was rejected as inconsistent.",
        consequences: "New error types need a mapping in `exception_handler`.",
        affects: &["shared/utils/response_factory.py", "shared/utils/exception_handler.py", "shared/models/exception.py"],
        concepts: &["Error Response"],
        rules: &["controllers do not build error JSON by hand"],
        spec: Some(SPEC_ERRORS),
        author: M_AUTHOR,
    },
    LocalMock {
        adr_id: id!("9a47e0c0", "ADR", "006", "every-service-exposes-a-health-check"),
        status: Status::Accepted,
        title: "Every service exposes a health check",
        problem: "PM2 restarted services that were up but could not reach their database.",
        decisions: "Each service serves `/health`, which checks its own dependencies; core_service also reports the other services.",
        alternates: "Checking only the process was rejected: it hides dependency failures.",
        consequences: "A slow dependency makes the health check slow.",
        affects: &["services/core_service/app/controller/"],
        concepts: &["Health Check"],
        rules: &["every service has a /health endpoint"],
        spec: None,
        author: M_AUTHOR,
    },
    LocalMock {
        adr_id: id!("9a47e0c0", "ADR", "007", "send-sms-through-a-single-provider-client"),
        status: Status::Pending,
        title: "Send SMS through a single provider client",
        problem: "SMS sending code is duplicated across services.",
        decisions: "All SMS goes through the client in sms_notification_service; other services publish to SQS.",
        alternates: "Per-service provider calls were rejected as duplicated config.",
        consequences: "Switching SMS provider touches one module.",
        affects: &["services/sms_notification_service/"],
        concepts: &["Notification"],
        rules: &["sms is sent only through sms_notification_service"],
        spec: Some(SPEC_NOTIFY),
        author: M_AUTHOR,
    },
    LocalMock {
        adr_id: id!("9a47e0c0", "ADR", "008", "rate-limit-the-public-api"),
        status: Status::Pending,
        title: "Rate limit the public API",
        problem: "One misbehaving client slowed work order requests for everyone.",
        decisions: "core_service limits each caller to 100 requests per minute and answers 429 with a Retry-After header.",
        alternates: "Limiting at the load balancer was rejected: it cannot tell callers apart.",
        consequences: "Batch clients must back off on 429.",
        affects: &["services/core_service/app/main.py"],
        concepts: &["Rate Limit"],
        rules: &["public api calls are limited to 100 per minute per caller"],
        spec: None,
        author: M_AUTHOR,
    },
];

const M_AUTHOR: &str = "nithinvikas.av@foxsense.io";

/// A Spec the Local DB holds that the hub does not: Sync pushes it.
pub struct LocalSpec {
    pub spec_id: &'static str,
    pub title: &'static str,
    pub content: &'static str,
}

pub const MAJOR_BE_SPECS: [LocalSpec; 2] = [
    LocalSpec {
        spec_id: SPEC_ERRORS,
        title: "API error handling",
        content: include_str!("seed_specs/major-be-003-api-error-handling.md"),
    },
    LocalSpec {
        spec_id: "9a47e0c0_Spec_004_resident-communication-preferences",
        title: "Resident communication preferences",
        content: include_str!("seed_specs/major-be-004-resident-communication-preferences.md"),
    },
];

/// New glossary concepts, as `(name, aliases)`: Sync pushes them before the ADRs that use them.
pub const MAJOR_BE_CONCEPTS: [(&str, &[&str]); 6] = [
    ("Health Check", &["Liveness", "Readiness", "Health Endpoint", "/health"]),
    ("Rate Limit", &["Throttle", "Throttling", "Rate Limiter", "HTTP 429"]),
    ("Error Response", &["Error Body", "Error Payload", "Exception Handler", "exception_handler"]),
    ("Communication Preference", &["Contact Preference", "Notification Preference", "Opt-in"]),
    ("Quiet Hours", &["Do Not Disturb", "DND", "Quiet Time"]),
    ("Response Factory", &["Response Builder", "ResponseFactory", "response_factory"]),
];

pub const CSP_BE_SPECS: [LocalSpec; 1] = [LocalSpec {
    spec_id: "9a47e0c0_Spec_001_bulk-rescheduling",
    title: "Bulk rescheduling",
    content: include_str!("seed_specs/csp-be-001-bulk-rescheduling.md"),
}];

pub const CSP_BE_CONCEPTS: [(&str, &[&str]); 2] = [
    ("Pricing Structure", &["Pricing", "Price Model", "Rate Card", "pricing_structure"]),
    ("Conditions Assessment", &["Unit Inspection", "Condition Report", "Inspection", "conditions_assessment"]),
];

fn local_specs(identifier: &str) -> &'static [LocalSpec] {
    match identifier {
        MAJOR_BE => &MAJOR_BE_SPECS,
        CSP_BE => &CSP_BE_SPECS,
        _ => &[],
    }
}

fn local_concepts(identifier: &str) -> &'static [(&'static str, &'static [&'static str])] {
    match identifier {
        MAJOR_BE => &MAJOR_BE_CONCEPTS,
        CSP_BE => &CSP_BE_CONCEPTS,
        _ => &[],
    }
}

pub fn specs(identifier: &str, project_id: ObjectId, now: DateTime) -> Vec<SpecDoc> {
    local_specs(identifier)
        .iter()
        .map(|spec| SpecDoc {
            project_id,
            spec_id: spec.spec_id.to_owned(),
            title: spec.title.to_owned(),
            content: spec.content.to_owned(),
            created_by: M_AUTHOR.to_owned(),
            created_at: now,
            updated_at: now,
            pushed_at: None,
            source_path: None,
        })
        .collect()
}

pub fn concepts(identifier: &str, project_id: ObjectId) -> Vec<ConceptDoc> {
    local_concepts(identifier)
        .iter()
        .map(|(name, aliases)| {
            let aliases: Vec<String> = aliases.iter().map(|a| (*a).to_owned()).collect();
            ConceptDoc::new(project_id, M_AUTHOR, name, &aliases)
        })
        .collect()
}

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
        spec: None,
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
        spec: None,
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
        spec: None,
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
         Superseded: none\n\nSuperseded by: none\n\nRules: {rules}\n\nProject: {project}\n\nSpec: {spec}\n",
        id = mock.adr_id,
        title = mock.title,
        affects = list(mock.affects, ", "),
        concepts = list(mock.concepts, ", "),
        problem = mock.problem,
        decisions = mock.decisions,
        alternates = mock.alternates,
        consequences = mock.consequences,
        rules = list(mock.rules, ". "),
        spec = mock.spec.unwrap_or("none"),
    );
    (file, text)
}
