//! The Claude adapter: one pinned, checksum-verified download that speaks ACP and runs the
//! User's own `claude` (Manohar-ADR-005). It handles its sign-in; the app never does.

use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use sha2::{Digest, Sha256};

use crate::AgentError;

/// The oldest Claude Code the pinned adapter runs (`minimumClaudeCodeVersion` in its
/// `package.json`). Check it whenever the pinned version changes.
pub const MINIMUM_CLAUDE: &str = "2.1.327";

const PROGRAM: &str = "claude-agent-acp";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// About 230 MB, so slow lines still finish.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// One downloadable version of the adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    /// Of the archive, in lowercase hex.
    pub sha256: String,
}

impl Release {
    /// The version the contract test passed with. Run that test before changing it.
    pub fn pinned() -> Self {
        let (arch, sha256) = if cfg!(target_arch = "x86_64") {
            ("x64", "f800e0484c9b55f1acd3dc3e1008c88289aca5eb11fe1e0bace77c0757edaebd")
        } else {
            ("arm64", "5321eed994dba4b8cdf382fd7f81440de799751b8db9a5229a03e4850a299aa8")
        };
        let version = "0.120.1";
        Self {
            version: version.into(),
            url: format!(
                "https://github.com/agentclientprotocol/claude-agent-acp/releases/download/v{version}/claude-agent-acp-darwin-{arch}.zip"
            ),
            sha256: sha256.into(),
        }
    }
}

/// How much of the download has arrived, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
}

/// Where archives come from; replaced in tests.
pub trait Download: Send + Sync {
    /// The body at `url`, and its length when known.
    fn open(&self, url: &str) -> Result<(Box<dyn Read>, Option<u64>), String>;
}

pub struct HttpDownload;

impl Download for HttpDownload {
    fn open(&self, url: &str) -> Result<(Box<dyn Read>, Option<u64>), String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_recv_response(Some(CONNECT_TIMEOUT))
            .timeout_recv_body(Some(DOWNLOAD_TIMEOUT))
            .https_only(true)
            .build()
            .into();
        let body = agent.get(url).call().map_err(|e| e.to_string())?.into_body();
        let length = body.content_length();
        Ok((Box::new(body.into_reader()), length))
    }
}

pub struct Adapter {
    source: Source,
    /// One download at a time; whoever comes second finds it installed.
    installing: Mutex<()>,
}

enum Source {
    Program(PathBuf),
    Release { dir: PathBuf, release: Release, download: Arc<dyn Download> },
}

impl Adapter {
    /// Keeps `release` in `dir`, downloading it when first needed.
    pub fn new(dir: impl Into<PathBuf>, release: Release, download: Arc<dyn Download>) -> Self {
        Self { source: Source::Release { dir: dir.into(), release, download }, installing: Mutex::new(()) }
    }

    pub fn pinned(dir: impl Into<PathBuf>) -> Self {
        Self::new(dir, Release::pinned(), Arc::new(HttpDownload))
    }

    /// An adapter that is already on this Mac.
    pub fn at(program: impl Into<PathBuf>) -> Self {
        Self { source: Source::Program(program.into()), installing: Mutex::new(()) }
    }

    /// The program to run, downloading and verifying it first if it is not here yet.
    pub fn install(&self, on_progress: &dyn Fn(Progress)) -> Result<PathBuf, AgentError> {
        let (dir, release, download) = match &self.source {
            Source::Program(program) => return Ok(program.clone()),
            Source::Release { dir, release, download } => (dir, release, download),
        };
        let _installing = self.installing.lock().unwrap_or_else(|e| e.into_inner());
        let home = dir.join(&release.version);
        let program = home.join(PROGRAM);
        if program.is_file() {
            return Ok(program);
        }
        // Everything happens beside the final place, which only a verified program reaches.
        let staging = dir.join(format!("{}.partial", release.version));
        let result = fetch(&staging, release, download.as_ref(), on_progress).and_then(|ready| {
            fs::create_dir_all(&home).and_then(|()| fs::rename(ready, &program)).map_err(failed)
        });
        let _ = fs::remove_dir_all(&staging);
        result.map(|()| program)
    }
}

fn failed(error: impl std::fmt::Display) -> AgentError {
    AgentError::AdapterDownload(error.to_string())
}

/// Downloads, verifies and unpacks `release` in `staging`; returns the program there.
fn fetch(
    staging: &Path,
    release: &Release,
    download: &dyn Download,
    on_progress: &dyn Fn(Progress),
) -> Result<PathBuf, AgentError> {
    let _ = fs::remove_dir_all(staging);
    fs::create_dir_all(staging).map_err(failed)?;
    let archive = staging.join("adapter.zip");
    let (mut body, total) = download.open(&release.url).map_err(failed)?;
    let mut file = File::create(&archive).map_err(failed)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    let (mut done, mut shown) = (0u64, None);
    loop {
        // Told once per percent, or per megabyte when the size is unknown.
        let step = done * 100 / total.unwrap_or(100 * 1024 * 1024).max(1);
        if shown != Some(step) {
            shown = Some(step);
            on_progress(Progress { done, total });
        }
        let n = body.read(&mut buffer).map_err(failed)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(failed)?;
        done += n as u64;
    }
    drop(file);
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if found != release.sha256 {
        return Err(AgentError::AdapterChecksum);
    }
    // Only the adapter: the archive also holds a `claude`, and the User's own is used.
    let unzip = Command::new("/usr/bin/unzip")
        .args(["-q", "-o"])
        .arg(&archive)
        .arg(PROGRAM)
        .arg("-d")
        .arg(staging)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(failed)?;
    if !unzip.success() {
        return Err(failed("the archive could not be unpacked"));
    }
    let program = staging.join(PROGRAM);
    let mut permissions = fs::metadata(&program).map_err(failed)?.permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    fs::set_permissions(&program, permissions).map_err(failed)?;
    Ok(program)
}
