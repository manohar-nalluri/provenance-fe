//! Seam 2: the Agent's ADR tools, driven through the MCP server's JSON-RPC interface
//! against the in-memory store.

use std::sync::Arc;

use adrhub_domain::{Adr, AdrId, AdrRef, Origin, ProjectId, Status};
use adrhub_agent_tools::{AdrToolServer, Caller};
use adrhub_store::{upload_set, AdrStore, InMemoryAdrStore, InMemoryTaskJournal, TaskJournal};
use serde_json::{json, Value};

fn project() -> ProjectId {
    ProjectId("git@github.com:acme/shop.git".into())
}

fn adr(origin: Origin, id: &str, status: Status, affects: &[&str]) -> Adr {
    Adr {
        project: project(),
        origin,
        id: AdrId(id.into()),
        title: format!("Decision {id}"),
        status,
        affects: affects.iter().map(|s| s.to_string()).collect(),
        supersedes: vec![],
        superseded_by: vec![],
        body: format!("Body of {id}"),
        file: None,
    }
}

struct World {
    store: Arc<InMemoryAdrStore>,
    journal: Arc<InMemoryTaskJournal>,
}

impl World {
    fn new() -> Self {
        Self { store: Arc::new(InMemoryAdrStore::new()), journal: Arc::new(InMemoryTaskJournal::new()) }
    }

    fn server(&self, caller: Caller) -> AdrToolServer {
        AdrToolServer::new(self.store.clone(), self.journal.clone(), project(), caller)
    }

    fn stored(&self, r: AdrRef) -> Adr {
        self.store.get(&project(), &r).unwrap().expect("ADR exists").adr
    }
}

/// Call a tool and return the JSON inside its text content, failing on a tool error.
fn call(server: &AdrToolServer, tool: &str, args: Value) -> Value {
    let (is_error, body) = call_raw(server, tool, args);
    assert!(!is_error, "tool {tool} failed: {body}");
    serde_json::from_str(&body).unwrap_or(Value::String(body))
}

fn call_raw(server: &AdrToolServer, tool: &str, args: Value) -> (bool, String) {
    let request = json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let response: Value = serde_json::from_str(&server.handle(&request.to_string()).expect("a response")).unwrap();
    assert_eq!(response["id"], 7);
    let result = &response["result"];
    let text = result["content"][0]["text"].as_str().expect("text content").to_owned();
    (result["isError"].as_bool().unwrap_or(false), text)
}

#[test]
fn initialize_and_list_tools() {
    let world = World::new();
    let server = world.server(Caller::Chat);
    let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"0"}}});
    let response: Value = serde_json::from_str(&server.handle(&init.to_string()).unwrap()).unwrap();
    assert_eq!(response["result"]["protocolVersion"], "2025-11-25");
    assert!(response["result"]["capabilities"]["tools"].is_object());

    assert_eq!(server.handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#), None);

    let list: Value =
        serde_json::from_str(&server.handle(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#).unwrap()).unwrap();
    let mut names: Vec<&str> =
        list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "create_adr",
            "list_hub_adrs",
            "list_local_adrs",
            "permission_prompt",
            "read_adr",
            "reject_local_adr",
            "supersede_adrs"
        ]
    );
}

#[test]
fn unknown_method_is_a_json_rpc_error() {
    let world = World::new();
    let response: Value = serde_json::from_str(
        &world.server(Caller::Chat).handle(r#"{"jsonrpc":"2.0","id":"x","method":"server/discover"}"#).unwrap(),
    )
    .unwrap();
    assert_eq!(response["error"]["code"], -32601);
}

#[test]
fn read_tools_separate_local_and_hub_adrs() {
    let world = World::new();
    world.store.put(adr(Origin::Local, "Sam_ADR_001", Status::Accepted, &["src/db/"])).unwrap();
    world.store.put(adr(Origin::Hub, "Sam_ADR_001", Status::Accepted, &["src/db/"])).unwrap();
    world.store.put(adr(Origin::Hub, "Ana_ADR_002", Status::Pending, &["src/api/"])).unwrap();
    let server = world.server(Caller::Chat);

    let local = call(&server, "list_local_adrs", json!({}));
    let local_ids: Vec<&str> = local["adrs"].as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap()).collect();
    assert_eq!(local_ids, ["Sam_ADR_001"]);
    assert!(local["adrs"].as_array().unwrap().iter().all(|a| a["origin"] == "local"));

    let hub = call(&server, "list_hub_adrs", json!({}));
    let mut hub_ids: Vec<&str> = hub["adrs"].as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap()).collect();
    hub_ids.sort();
    assert_eq!(hub_ids, ["Ana_ADR_002", "Sam_ADR_001"]);
    assert!(hub["adrs"].as_array().unwrap().iter().all(|a| a["origin"] == "hub"));

    let read = call(&server, "read_adr", json!({"origin":"hub","id":"Ana_ADR_002"}));
    assert_eq!(read["body"], "Body of Ana_ADR_002");
    assert_eq!(read["status"], "Pending");
    assert_eq!(read["affects"], json!(["src/api/"]));
}

#[test]
fn reading_a_missing_adr_is_a_tool_error() {
    let world = World::new();
    let (is_error, text) = call_raw(&world.server(Caller::Chat), "read_adr", json!({"origin":"local","id":"Nope_1"}));
    assert!(is_error);
    assert!(text.contains("Nope_1"), "{text}");
}

#[test]
fn create_stores_a_local_adr_with_the_glossary_fields() {
    let world = World::new();
    let server = world.server(Caller::Chat);
    call(
        &server,
        "create_adr",
        json!({
            "id": "Sam_ADR_010",
            "title": "Use Postgres",
            "status": "Accepted",
            "affects": ["src/db/"],
            "body": "We use Postgres.",
            "reason": "The User asked for it"
        }),
    );
    let created = world.stored(AdrRef::local("Sam_ADR_010"));
    assert_eq!(created.title, "Use Postgres");
    assert_eq!(created.status, Status::Accepted);
    assert_eq!(created.affects, vec!["src/db/".to_string()]);
    assert!(created.supersedes.is_empty() && created.superseded_by.is_empty());

    let (is_error, text) = call_raw(
        &server,
        "create_adr",
        json!({"id":"Sam_ADR_010","title":"again","affects":[],"body":"","reason":"dup"}),
    );
    assert!(is_error, "creating a duplicate ADR ID must fail");
    assert!(text.contains("already exists"), "{text}");
}

#[test]
fn create_defaults_to_pending() {
    let world = World::new();
    call(
        &world.server(Caller::Chat),
        "create_adr",
        json!({"id":"Sam_ADR_011","title":"t","affects":[],"body":"b","reason":"r"}),
    );
    assert_eq!(world.stored(AdrRef::local("Sam_ADR_011")).status, Status::Pending);
}

#[test]
fn supersede_links_both_sides() {
    let world = World::new();
    world.store.put(adr(Origin::Local, "Sam_ADR_002", Status::Accepted, &["src/db/"])).unwrap();
    world.store.put(adr(Origin::Hub, "Ana_ADR_001", Status::Accepted, &["src/db/"])).unwrap();
    world.store.put(adr(Origin::Hub, "Ana_ADR_003", Status::Accepted, &["src/cache/"])).unwrap();

    call(
        &world.server(Caller::Chat),
        "supersede_adrs",
        json!({
            "newer": {"origin":"local","id":"Sam_ADR_002"},
            "replaced": [{"origin":"hub","id":"Ana_ADR_001"},{"origin":"hub","id":"Ana_ADR_003"}],
            "reason": "The local decision is newer"
        }),
    );

    let newer = world.stored(AdrRef::local("Sam_ADR_002"));
    assert_eq!(newer.supersedes, vec![AdrRef::hub("Ana_ADR_001"), AdrRef::hub("Ana_ADR_003")]);
    assert_eq!(newer.status, Status::Accepted);
    for id in ["Ana_ADR_001", "Ana_ADR_003"] {
        let old = world.stored(AdrRef::hub(id));
        assert_eq!(old.status, Status::Superseded);
        assert_eq!(old.superseded_by, vec![AdrRef::local("Sam_ADR_002")]);
    }
}

#[test]
fn a_hub_adr_can_supersede_a_local_one() {
    let world = World::new();
    world.store.put(adr(Origin::Local, "Sam_ADR_004", Status::Accepted, &[])).unwrap();
    world.store.put(adr(Origin::Hub, "Ana_ADR_009", Status::Accepted, &[])).unwrap();
    call(
        &world.server(Caller::Chat),
        "supersede_adrs",
        json!({"newer":{"origin":"hub","id":"Ana_ADR_009"},"replaced":[{"origin":"local","id":"Sam_ADR_004"}],"reason":"hub is newer"}),
    );
    assert_eq!(world.stored(AdrRef::local("Sam_ADR_004")).status, Status::Superseded);
    assert_eq!(world.stored(AdrRef::hub("Ana_ADR_009")).supersedes, vec![AdrRef::local("Sam_ADR_004")]);
}

#[test]
fn supersede_with_a_missing_adr_changes_nothing() {
    let world = World::new();
    world.store.put(adr(Origin::Local, "Sam_ADR_002", Status::Accepted, &[])).unwrap();
    let (is_error, _) = call_raw(
        &world.server(Caller::Chat),
        "supersede_adrs",
        json!({"newer":{"origin":"local","id":"Sam_ADR_002"},"replaced":[{"origin":"hub","id":"Missing_1"}],"reason":"x"}),
    );
    assert!(is_error);
    assert!(world.stored(AdrRef::local("Sam_ADR_002")).supersedes.is_empty());
}

#[test]
fn reject_marks_the_local_adr_rejected_leaves_its_file_and_drops_it_from_the_upload() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Sam-ADR-005.md");
    std::fs::write(&file, "Status: accepted\n").unwrap();

    let world = World::new();
    let mut local = adr(Origin::Local, "Sam_ADR_005", Status::Accepted, &[]);
    local.file = Some(file.clone());
    world.store.put(local).unwrap();
    world.store.put(adr(Origin::Local, "Sam_ADR_006", Status::Accepted, &[])).unwrap();

    call(&world.server(Caller::Chat), "reject_local_adr", json!({"id":"Sam_ADR_005","reason":"No longer stands"}));

    let rejected = world.stored(AdrRef::local("Sam_ADR_005"));
    assert_eq!(rejected.status, Status::Rejected);
    assert_eq!(rejected.file, Some(file.clone()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Status: accepted\n", "file untouched");
    let upload: Vec<String> = upload_set(world.store.as_ref(), &project()).unwrap().into_iter().map(|a| a.id.0).collect();
    assert_eq!(upload, ["Sam_ADR_006"]);
}

#[test]
fn only_local_adrs_can_be_rejected() {
    let world = World::new();
    world.store.put(adr(Origin::Hub, "Ana_ADR_001", Status::Accepted, &[])).unwrap();
    let (is_error, _) =
        call_raw(&world.server(Caller::Chat), "reject_local_adr", json!({"id":"Ana_ADR_001","reason":"x"}));
    assert!(is_error, "there is no local Ana_ADR_001");
    assert_eq!(world.stored(AdrRef::hub("Ana_ADR_001")).status, Status::Accepted);
}

#[test]
fn every_task_write_lands_in_its_change_log_with_the_reason() {
    let world = World::new();
    world.store.put(adr(Origin::Local, "Sam_ADR_002", Status::Accepted, &[])).unwrap();
    world.store.put(adr(Origin::Hub, "Ana_ADR_001", Status::Accepted, &[])).unwrap();
    world.store.put(adr(Origin::Local, "Sam_ADR_005", Status::Accepted, &[])).unwrap();
    let task = world.server(Caller::Task { conversation_id: "task-1".into() });

    call(&task, "create_adr", json!({"id":"Sam_ADR_020","title":"t","affects":[],"body":"b","reason":"Needed a merged decision"}));
    call(
        &task,
        "supersede_adrs",
        json!({"newer":{"origin":"local","id":"Sam_ADR_002"},"replaced":[{"origin":"hub","id":"Ana_ADR_001"}],"reason":"Local is newer"}),
    );
    call(&task, "reject_local_adr", json!({"id":"Sam_ADR_005","reason":"Duplicate of hub decision"}));

    let log = world.journal.changes("task-1").unwrap();
    let summary: Vec<(String, &str)> = log.iter().map(|c| (c.adr.to_string(), c.why.as_str())).collect();
    assert_eq!(
        summary,
        [
            ("local Sam_ADR_020".to_string(), "Needed a merged decision"),
            ("local Sam_ADR_002".to_string(), "Local is newer"),
            ("hub Ana_ADR_001".to_string(), "Local is newer"),
            ("local Sam_ADR_005".to_string(), "Duplicate of hub decision"),
        ]
    );
    assert!(log[0].what.contains("Created"), "{}", log[0].what);
    assert!(log[2].what.contains("Superseded"), "{}", log[2].what);
    assert!(log[3].what.contains("Rejected"), "{}", log[3].what);
}

#[test]
fn chat_writes_apply_but_are_not_logged_to_any_task() {
    let world = World::new();
    call(&world.server(Caller::Chat), "create_adr", json!({"id":"Sam_ADR_030","title":"t","affects":[],"body":"b","reason":"r"}));
    assert!(world.store.get(&project(), &AdrRef::local("Sam_ADR_030")).unwrap().is_some());
    assert!(world.journal.changes("task-1").unwrap().is_empty());
}

#[test]
fn a_task_remembers_which_adrs_it_read_and_at_which_revision() {
    let world = World::new();
    world.store.put(adr(Origin::Hub, "Ana_ADR_001", Status::Accepted, &[])).unwrap();
    let task = world.server(Caller::Task { conversation_id: "task-1".into() });
    call(&task, "read_adr", json!({"origin":"hub","id":"Ana_ADR_001"}));
    assert_eq!(world.journal.seen("task-1").unwrap(), vec![(AdrRef::hub("Ana_ADR_001"), 1)]);
}

#[test]
fn the_permission_prompt_tool_denies_everything() {
    let world = World::new();
    let task = world.server(Caller::Task { conversation_id: "task-1".into() });
    let decision = call(&task, "permission_prompt", json!({"tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"toolu_1"}));
    assert_eq!(decision["behavior"], "deny");
    assert!(decision["message"].as_str().unwrap().contains("Bash"));
}

#[test]
fn the_server_process_writes_to_the_store_shared_with_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let args = |extra: &[&str]| {
        let mut a: Vec<String> = ["--data-dir", dir.path().to_str().unwrap(), "--project", "git@github.com:acme/shop.git"]
            .map(String::from)
            .to_vec();
        a.extend(extra.iter().map(|s| s.to_string()));
        a
    };
    let task = adrhub_agent_tools::server_from_args(args(&["--task", "task-9"])).unwrap();
    call(&task, "create_adr", json!({"id":"Sam_ADR_040","title":"t","affects":[],"body":"b","reason":"why"}));

    // The app opens the same folder and sees the ADR and the change log.
    let app = adrhub_store::FileStore::new(dir.path());
    assert!(app.get(&project(), &AdrRef::local("Sam_ADR_040")).unwrap().is_some());
    assert_eq!(app.changes("task-9").unwrap()[0].why, "why");

    // A later server process (e.g. after a resume) still sees it.
    let again = adrhub_agent_tools::server_from_args(args(&[])).unwrap();
    assert_eq!(call(&again, "read_adr", json!({"origin":"local","id":"Sam_ADR_040"}))["title"], "t");
}

#[test]
fn the_server_refuses_to_start_without_a_data_folder() {
    let err = adrhub_agent_tools::server_from_args(["--project".to_string(), "p".into()]).err().unwrap();
    assert!(err.contains("--data-dir"), "{err}");
}
