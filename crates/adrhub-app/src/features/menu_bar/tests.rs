//! The menu bar's status, menu and login item (Guardrails ticket 09).

use std::net::{Ipv4Addr, SocketAddr, TcpListener};

use super::*;

fn free_addr() -> SocketAddr {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.local_addr().unwrap()
}

#[test]
fn a_listening_server_and_an_existing_local_db_are_up() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("local.db");
    std::fs::write(&db, b"").unwrap();

    let status = check_status(listener.local_addr().unwrap(), &adrhub_mcp::Backend::File(db));

    assert_eq!(status, ServiceStatus { server: true, local_db: true });
}

#[test]
fn a_closed_port_and_a_missing_local_db_are_down() {
    let dir = tempfile::tempdir().unwrap();
    let status = check_status(
        free_addr(),
        &adrhub_mcp::Backend::File(dir.path().join("missing.db")),
    );
    assert_eq!(status, ServiceStatus { server: false, local_db: false });
}

#[test]
fn the_menu_is_green_with_stop_when_everything_runs() {
    let menu = menu_model(ServiceStatus { server: true, local_db: true }, true);
    assert_eq!(menu.title, TITLE_UP);
    assert_eq!(menu.server_line, format!("{UP} {SERVER_LABEL}: running"));
    assert_eq!(menu.local_db_line, format!("{UP} {LOCAL_DB_LABEL}: running"));
    assert_eq!(menu.toggle, Toggle::Stop);
    assert!(menu.start_at_login);
}

#[test]
fn the_menu_is_red_with_start_when_the_server_is_down() {
    let menu = menu_model(ServiceStatus { server: false, local_db: true }, false);
    assert_eq!(menu.title, TITLE_DOWN);
    assert_eq!(menu.server_line, format!("{DOWN} {SERVER_LABEL}: stopped"));
    assert_eq!(menu.toggle, Toggle::Start);
    assert!(!menu.start_at_login);
}

#[test]
fn start_at_login_writes_a_launch_agent_for_the_app_and_turning_it_off_removes_it() {
    let home = tempfile::tempdir().unwrap();
    let program = std::path::Path::new("/Applications/Provenance & Co.app/Contents/MacOS/provenance-fe");
    assert!(!login_item::is_enabled(home.path()));

    login_item::enable(home.path(), program).unwrap();

    assert!(login_item::is_enabled(home.path()));
    let plist = std::fs::read_to_string(login_item::plist_path(home.path())).unwrap();
    assert!(plist.contains("<string>/Applications/Provenance &amp; Co.app/Contents/MacOS/provenance-fe</string>"), "{plist}");
    assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"), "{plist}");
    assert!(plist.contains(login_item::LABEL), "{plist}");

    login_item::disable(home.path()).unwrap();
    assert!(!login_item::is_enabled(home.path()));
    // Turning it off twice is fine.
    login_item::disable(home.path()).unwrap();
}
