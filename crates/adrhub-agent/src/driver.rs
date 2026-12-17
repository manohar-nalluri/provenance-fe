//! The process-driver seam: spawn the Agent with arguments, write and read JSON lines,
//! signal it, and collect its exit status. [`SystemDriver`] runs real processes; the
//! [`crate::fake`] driver replays scripts in tests. A terminal-based driver could be
//! added behind the same seam later (Manohar-ADR-001).

use std::{
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::Mutex,
};

/// How to launch one Agent process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_folder: PathBuf,
    /// Environment variables set for the process, on top of the app's own.
    pub env: Vec<(String, String)>,
}

impl LaunchSpec {
    /// The value following `flag`, if the flag is present.
    pub fn flag_value(&self, flag: &str) -> Option<&str> {
        let i = self.args.iter().position(|a| a == flag)?;
        self.args.get(i + 1).map(String::as_str)
    }

    pub fn has_flag(&self, flag: &str) -> bool {
        self.args.iter().any(|a| a == flag)
    }
}

/// Output of a short command run to completion (e.g. `claude --version`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: ExitStatus,
    pub stdout: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitStatus {
    /// `None` when the process was ended by a signal.
    pub code: Option<i32>,
}

impl ExitStatus {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    /// SIGTERM: stop now, leaving the turn unfinished.
    Terminate,
    /// SIGKILL.
    Kill,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpawnError {
    #[error("program not found: {0}")]
    NotFound(String),
    #[error("could not start the program: {0}")]
    Other(String),
}

pub trait LineWriter: Send {
    fn write_line(&mut self, line: &str) -> io::Result<()>;
    /// Close stdin; the Agent finishes its current turn and exits.
    fn close(&mut self);
}

pub trait LineReader: Send {
    /// The next line without its newline, or `None` at end of output.
    fn read_line(&mut self) -> io::Result<Option<String>>;
}

pub trait ProcessControl: Send + Sync {
    fn signal(&self, signal: Signal) -> io::Result<()>;
    /// Wait for exit. Called once, after output has ended.
    fn wait(&self) -> io::Result<ExitStatus>;
}

pub struct Spawned {
    pub stdin: Box<dyn LineWriter>,
    pub stdout: Box<dyn LineReader>,
    pub control: Box<dyn ProcessControl>,
}

pub trait ProcessDriver: Send + Sync {
    fn spawn(&self, spec: &LaunchSpec) -> Result<Spawned, SpawnError>;
    /// Run a short command to completion and capture stdout.
    fn run(&self, program: &std::path::Path, args: &[&str]) -> Result<CommandOutput, SpawnError>;
}

/// Runs real processes with `std::process`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemDriver;

impl ProcessDriver for SystemDriver {
    fn spawn(&self, spec: &LaunchSpec) -> Result<Spawned, SpawnError> {
        let mut child = Command::new(&spec.program)
            .args(&spec.args)
            .current_dir(&spec.working_folder)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| spawn_error(&spec.program, e))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let pid = child.id();
        Ok(Spawned {
            stdin: Box::new(SystemStdin(Some(stdin))),
            stdout: Box::new(SystemStdout(BufReader::new(stdout))),
            control: Box::new(SystemControl { pid, child: Mutex::new(child) }),
        })
    }

    fn run(&self, program: &std::path::Path, args: &[&str]) -> Result<CommandOutput, SpawnError> {
        let out = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|e| spawn_error(program, e))?;
        Ok(CommandOutput {
            status: ExitStatus { code: out.status.code() },
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        })
    }
}

fn spawn_error(program: &std::path::Path, e: io::Error) -> SpawnError {
    if e.kind() == io::ErrorKind::NotFound {
        SpawnError::NotFound(program.display().to_string())
    } else {
        SpawnError::Other(e.to_string())
    }
}

struct SystemStdin(Option<ChildStdin>);

impl LineWriter for SystemStdin {
    fn write_line(&mut self, line: &str) -> io::Result<()> {
        let stdin = self.0.as_mut().ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "stdin closed"))?;
        stdin.write_all(line.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()
    }

    fn close(&mut self) {
        self.0 = None;
    }
}

struct SystemStdout(BufReader<ChildStdout>);

impl LineReader for SystemStdout {
    fn read_line(&mut self) -> io::Result<Option<String>> {
        let mut line = String::new();
        if self.0.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        while line.ends_with('\n') || line.ends_with('\r') {
            line.pop();
        }
        Ok(Some(line))
    }
}

struct SystemControl {
    pid: u32,
    child: Mutex<Child>,
}

impl ProcessControl for SystemControl {
    fn signal(&self, signal: Signal) -> io::Result<()> {
        // `wait` may hold the child lock, so signal by pid.
        let name = match signal {
            Signal::Terminate => "-TERM",
            Signal::Kill => "-KILL",
        };
        Command::new("/bin/kill").arg(name).arg(self.pid.to_string()).status().map(|_| ())
    }

    fn wait(&self) -> io::Result<ExitStatus> {
        let status = self.child.lock().unwrap().wait()?;
        Ok(ExitStatus { code: status.code() })
    }
}
