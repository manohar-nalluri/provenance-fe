//! The JSON-file store is shared between the app and the MCP server process: what one
//! instance writes, another instance on the same folder sees.

use adrhub_domain::{Adr, AdrId, AdrRef, Origin, ProjectId, Status};
use adrhub_store::{AdrStore, Change, FileStore, TaskJournal};

fn adr(origin: Origin, id: &str) -> Adr {
    Adr {
        project: ProjectId("p".into()),
        origin,
        id: AdrId(id.into()),
        title: id.into(),
        status: Status::Accepted,
        affects: vec![],
        supersedes: vec![],
        superseded_by: vec![],
        body: String::new(),
        file: None,
    }
}

#[test]
fn adrs_written_by_one_instance_are_seen_by_another_with_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let app = FileStore::new(dir.path());
    let mcp = FileStore::new(dir.path());

    assert_eq!(app.put(adr(Origin::Local, "Sam_ADR_001")).unwrap(), 1);
    assert_eq!(app.put(adr(Origin::Hub, "Sam_ADR_001")).unwrap(), 1);
    let mut changed = adr(Origin::Local, "Sam_ADR_001");
    changed.status = Status::Rejected;
    assert_eq!(mcp.put(changed).unwrap(), 2);

    let local = app.get(&ProjectId("p".into()), &AdrRef::local("Sam_ADR_001")).unwrap().unwrap();
    assert_eq!((local.adr.status, local.revision), (Status::Rejected, 2));
    assert_eq!(app.list(&ProjectId("p".into()), Origin::Hub).unwrap().len(), 1);
    assert!(app.list(&ProjectId("other".into()), Origin::Local).unwrap().is_empty());
}

#[test]
fn a_task_journal_survives_across_instances() {
    let dir = tempfile::tempdir().unwrap();
    let mcp = FileStore::new(dir.path());
    mcp.record_change("task-1", Change { adr: AdrRef::local("A_1"), what: "Created".into(), why: "needed".into() })
        .unwrap();
    mcp.record_seen("task-1", &AdrRef::hub("B_2"), 1).unwrap();
    mcp.record_seen("task-1", &AdrRef::hub("B_2"), 3).unwrap();

    let app = FileStore::new(dir.path());
    assert_eq!(app.changes("task-1").unwrap()[0].why, "needed");
    assert_eq!(app.seen("task-1").unwrap(), vec![(AdrRef::hub("B_2"), 3)]);
    assert!(app.changes("task-2").unwrap().is_empty());
}
