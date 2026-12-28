//! Installing the pinned Claude adapter, with the network replaced.

mod common;

use std::{
    io::{Cursor, Read},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
};

use adrhub_agent::{
    acp::adapter::{Adapter, Download, Progress, Release},
    fake::{FakeDriver, FakeInstallation},
    Agent, AgentError, Connection,
};
use common::*;
use sha2::{Digest, Sha256};

/// Serves the same bytes for every address, or fails.
struct Canned {
    bytes: Result<Vec<u8>, String>,
    asked: Mutex<Vec<String>>,
}

impl Canned {
    fn new(bytes: Result<Vec<u8>, String>) -> Arc<Self> {
        Arc::new(Self { bytes, asked: Mutex::default() })
    }
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl Download for Canned {
    fn open(&self, url: &str) -> Result<(Box<dyn Read>, Option<u64>), String> {
        self.asked.lock().unwrap().push(url.into());
        let bytes = self.bytes.clone()?;
        let length = bytes.len() as u64;
        Ok((Box::new(Cursor::new(bytes)), Some(length)))
    }
}

/// An archive laid out like a release: the adapter, and a `claude` the app does not want.
fn archive() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("claude-agent-acp"), "#!/bin/sh\necho adapter\n").unwrap();
    std::fs::write(dir.path().join("claude"), "unwanted").unwrap();
    let zip = Command::new("/usr/bin/zip").args(["-q", "a.zip", "claude-agent-acp", "claude"]).current_dir(dir.path()).status();
    assert!(zip.unwrap().success());
    std::fs::read(dir.path().join("a.zip")).unwrap()
}

fn release(archive: &[u8]) -> Release {
    let sha256 = Sha256::digest(archive).iter().map(|b| format!("{b:02x}")).collect();
    Release { version: "1.2.3".into(), url: "https://example.test/adapter.zip".into(), sha256 }
}

fn files(dir: &Path) -> Vec<String> {
    let mut found = vec![];
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            found.extend(files(&entry.path()));
        } else {
            found.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    found
}

#[test]
fn the_verified_adapter_is_installed_once_and_without_the_bundled_claude() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = archive();
    let network = Canned::new(Ok(bytes.clone()));
    let adapter = Adapter::new(dir.path(), release(&bytes), network.clone());
    assert!(network.asked().is_empty(), "nothing is downloaded before it is needed");

    let program = adapter.install(&|_| {}).unwrap();
    assert_eq!(std::fs::read_to_string(&program).unwrap(), "#!/bin/sh\necho adapter\n");
    assert_ne!(program.metadata().unwrap().permissions().mode() & 0o100, 0, "it can be run");
    assert_eq!(files(dir.path()), ["claude-agent-acp"]);

    assert_eq!(adapter.install(&|_| {}).unwrap(), program);
    assert_eq!(network.asked(), ["https://example.test/adapter.zip"]);
}

#[test]
fn a_wrong_checksum_is_refused_and_leaves_nothing_to_run() {
    let dir = tempfile::tempdir().unwrap();
    let expected = release(&archive());
    let adapter = Adapter::new(dir.path(), expected, Canned::new(Ok(b"something else".to_vec())));
    let error = adapter.install(&|_| {}).unwrap_err();
    assert_eq!(error, AgentError::AdapterChecksum);
    assert_eq!(files(dir.path()), [""; 0]);
}

#[test]
fn a_failed_download_says_so_and_can_be_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = archive();
    let offline = Adapter::new(dir.path(), release(&bytes), Canned::new(Err("no route to host".into())));
    let error = offline.install(&|_| {}).unwrap_err();
    assert!(matches!(&error, AgentError::AdapterDownload(why) if why.contains("no route to host")), "{error:?}");
    assert_eq!(files(dir.path()), [""; 0]);
    Adapter::new(dir.path(), release(&bytes), Canned::new(Ok(bytes))).install(&|_| {}).unwrap();
}

#[test]
fn progress_runs_up_to_the_whole_download() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = archive();
    let total = bytes.len() as u64;
    let seen = Mutex::new(vec![]);
    let adapter = Adapter::new(dir.path(), release(&bytes), Canned::new(Ok(bytes)));
    adapter.install(&|p| seen.lock().unwrap().push(p)).unwrap();
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.first(), Some(&Progress { done: 0, total: Some(total) }));
    assert_eq!(seen.last(), Some(&Progress { done: total, total: Some(total) }));
    assert!(seen.is_sorted_by_key(|p| p.done));
}

fn acp_agent(dir: &Path, installation: FakeInstallation, network: Arc<Canned>) -> Agent {
    let mut config = config(&Arc::new(FakeDriver::with_installation(installation)));
    config.connection = Connection::Acp;
    let bytes = network.bytes.clone().unwrap_or_default();
    config.adapter = Arc::new(Adapter::new(dir, release(&bytes), network));
    Agent::new(config).unwrap()
}

fn installed(version: &str, signed_in: bool) -> FakeInstallation {
    FakeInstallation::Installed { version: version.into(), signed_in }
}

#[test]
fn problems_with_claude_code_are_told_apart_before_anything_is_downloaded() {
    let dir = tempfile::tempdir().unwrap();
    for (installation, expected) in [
        (FakeInstallation::Missing, AgentError::NotInstalled),
        (installed("2.1.326", true), AgentError::TooOld { found: "2.1.326".into(), minimum: "2.1.327".into() }),
        (installed("2.1.358", false), AgentError::SignedOut),
    ] {
        let network = Canned::new(Ok(archive()));
        let agent = acp_agent(dir.path(), installation, network.clone());
        assert_eq!(agent.prepare(None, &|_| {}).unwrap_err(), expected);
        assert!(network.asked().is_empty());
    }
}

#[test]
fn each_connection_has_its_own_lowest_claude_version() {
    let dir = tempfile::tempdir().unwrap();
    acp_agent(dir.path(), installed("2.1.327", true), Canned::new(Ok(archive()))).prepare(None, &|_| {}).unwrap();

    let headless = Agent::new(config(&Arc::new(FakeDriver::with_installation(installed("2.1.327", true))))).unwrap();
    assert!(matches!(headless.prepare(None, &|_| {}), Err(AgentError::TooOld { .. })));
}

#[test]
fn headless_never_downloads_the_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let network = Canned::new(Ok(archive()));
    let mut config = config(&Arc::new(FakeDriver::new()));
    config.adapter = Arc::new(Adapter::new(dir.path(), release(&archive()), network.clone()));
    let agent = Agent::new(config).unwrap();
    agent.prepare(None, &|_| {}).unwrap();
    agent.start_chat(project("shop")).unwrap();
    assert!(network.asked().is_empty());
}

/// Run it when the pinned version changes: `cargo test -p adrhub-agent --test acp_adapter -- --ignored`.
#[test]
#[ignore = "downloads about 230 MB"]
fn the_pinned_release_downloads_and_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let program = Adapter::pinned(dir.path()).install(&|_| {}).unwrap();
    assert!(program.is_file());
}
