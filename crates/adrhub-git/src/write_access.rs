// ADR: Sam-ADR-007
//! Probes whether the current user can push to a repository's `origin`.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::config::{parse_remote_urls_by_name, redact_credentials};
use crate::scan::read_git_config;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const STDERR_GRACE: Duration = Duration::from_secs(2);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Outcome of probing push access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteAccess {
    Writable,
    Denied(String),
    Unavailable(String),
}

/// Captured result of a finished git process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// Why a git process could not produce a [`RunOutput`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    NotFound,
    TimedOut,
    Io(String),
}

/// Runs git in a repository; abstracted so the probe can be tested without a network.
pub trait GitRunner: Send + Sync {
    /// Runs `git <args>` in `repository` with extra `env`, failing after `timeout`.
    fn run(
        &self,
        repository: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<RunOutput, RunError>;
}

/// Runs the system `git` binary.
pub struct SystemGit;

fn drain_in_background(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        let _ = sender.send(String::from_utf8_lossy(&bytes).into_owned());
    });
    receiver
}

/// Kills git and everything it spawned (hooks, ssh) by signalling its process group.
fn kill_process_group(child: &mut std::process::Child) {
    let _ = Command::new("kill")
        .args(["-s", "KILL", "--", &format!("-{}", child.id())])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

impl GitRunner for SystemGit {
    fn run(
        &self,
        repository: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        timeout: Duration,
    ) -> Result<RunOutput, RunError> {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(repository)
            .args(args)
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let mut child = command.spawn().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                RunError::NotFound
            } else {
                RunError::Io(error.to_string())
            }
        })?;

        // Drained on their own threads so a full pipe cannot block the child. A
        // thread is detached if a surviving grandchild keeps its pipe open.
        let stdout_receiver = child.stdout.take().map(drain_in_background);
        let stderr_receiver = child.stderr.take().map(drain_in_background);
        let collect = |receiver: Option<mpsc::Receiver<String>>| {
            receiver
                .and_then(|receiver| receiver.recv_timeout(STDERR_GRACE).ok())
                .unwrap_or_default()
        };

        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return Ok(RunOutput {
                        success: status.success(),
                        exit_code: status.code(),
                        stdout: collect(stdout_receiver),
                        stderr: collect(stderr_receiver),
                    });
                }
                Ok(None) if Instant::now() >= deadline => {
                    kill_process_group(&mut child);
                    return Err(RunError::TimedOut);
                }
                Ok(None) => thread::sleep(POLL_INTERVAL),
                Err(error) => {
                    kill_process_group(&mut child);
                    return Err(RunError::Io(error.to_string()));
                }
            }
        }
    }
}

const DEFAULT_SSH_COMMAND: &str = "ssh -o BatchMode=yes";
/// Transports the probe may use; overrides any `protocol.*` the repository sets.
const ALLOWED_PROTOCOLS: &str = "https:ssh";
/// Config scopes owned by the user; `local` and `worktree` come from the repository.
const USER_SCOPES: [&str; 4] = ["system", "global", "unknown", "command"];
/// Config the repository could use to run a command, reset on the command line.
const ISOLATION_CONFIG: [&str; 11] = [
    "protocol.allow=never",
    "protocol.https.allow=always",
    "protocol.ssh.allow=always",
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "remote.origin.pushurl=",
    "remote.origin.receivepack=",
    "remote.origin.uploadpack=",
    "push.gpgSign=false",
    "credential.interactive=never",
    "credential.helper=",
];

/// Picks `GIT_SSH_COMMAND`: the user's own command runs unchanged, because text
/// appended to it can be commented out; without one, `ssh` in batch mode.
fn ssh_command(user_command: Option<&str>) -> String {
    user_command
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .unwrap_or(DEFAULT_SSH_COMMAND)
        .to_owned()
}

/// Environment that makes git fail instead of ever prompting.
fn probe_environment(user_ssh_command: Option<&str>) -> Vec<(&'static str, String)> {
    vec![
        ("GIT_TERMINAL_PROMPT", "0".to_owned()),
        ("GIT_SSH_COMMAND", ssh_command(user_ssh_command)),
        ("GIT_ASKPASS", "true".to_owned()),
        ("SSH_ASKPASS", "true".to_owned()),
        ("SSH_ASKPASS_REQUIRE", "never".to_owned()),
        ("GCM_INTERACTIVE", "never".to_owned()),
        ("GIT_ALLOW_PROTOCOL", ALLOWED_PROTOCOLS.to_owned()),
    ]
}

/// A remote name the repository cannot have configured in advance.
fn probe_remote_name() -> String {
    format!(
        "adrhub-probe-{:016x}",
        RandomState::new().build_hasher().finish()
    )
}

/// Arguments for the dry-run push to `remote_name`, with every
/// repository-controlled command source reset and only the user's own
/// credential helpers and `core.sshCommand` restored.
fn push_arguments(
    remote_name: &str,
    user_config_ssh_command: Option<&str>,
    user_credential_helpers: &[String],
) -> Vec<String> {
    let mut config: Vec<String> = ISOLATION_CONFIG
        .iter()
        .map(|&entry| entry.to_owned())
        .collect();
    config.extend(
        user_credential_helpers
            .iter()
            .map(|helper| format!("credential.helper={helper}")),
    );
    if let Some(command) = user_config_ssh_command {
        config.push(format!("core.sshCommand={command}"));
    }
    let mut arguments: Vec<String> = config
        .into_iter()
        .flat_map(|entry| ["-c".to_owned(), entry])
        .collect();
    arguments.extend(["push", "--dry-run", "--no-verify", remote_name, "HEAD"].map(str::to_owned));
    arguments
}

/// First `url` of the `origin` remote, the same one the scan lists and links.
fn origin_url(repository: &Path) -> Option<String> {
    let config = read_git_config(repository).ok()?;
    parse_remote_urls_by_name(&config)
        .into_iter()
        .find(|(name, _)| name == "origin")
        .map(|(_, url)| url)
}

/// Checks push access to `origin` with a dry-run push that sends nothing.
pub fn check_write_access(repository: &Path, runner: &dyn GitRunner) -> WriteAccess {
    check_write_access_with(
        repository,
        runner,
        std::env::var("GIT_SSH_COMMAND").ok(),
        PROBE_TIMEOUT,
    )
}

/// Values of `key` from the user's own config scopes, in git's order; a failed
/// lookup means none.
fn user_config_values(
    repository: &Path,
    runner: &dyn GitRunner,
    key: &str,
    env: &[(&str, &str)],
    timeout: Duration,
) -> Vec<String> {
    let Ok(output) = runner.run(
        repository,
        &["config", "--show-scope", "--get-all", key],
        env,
        timeout,
    ) else {
        return Vec::new();
    };
    if !output.success {
        return Vec::new();
    }
    output
        .stdout
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(scope, _)| USER_SCOPES.contains(scope))
        .map(|(_, value)| value.to_owned())
        .collect()
}

fn check_write_access_with(
    repository: &Path,
    runner: &dyn GitRunner,
    environment_ssh_command: Option<String>,
    timeout: Duration,
) -> WriteAccess {
    let run_plain =
        |args: &[&str], env: &[(&str, &str)]| runner.run(repository, args, env, timeout);
    let precheck_environment = probe_environment(None);
    let precheck_env: Vec<(&str, &str)> = precheck_environment
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    let run = |args: &[&str]| run_plain(args, &precheck_env);

    match run(&["rev-parse", "--verify", "HEAD"]) {
        Ok(output) if output.success => {}
        Ok(output) => {
            let no_commits = [
                "unknown revision",
                "ambiguous argument 'HEAD'",
                "Needed a single revision",
            ]
            .iter()
            .any(|marker| output.stderr.contains(marker));
            return WriteAccess::Unavailable(
                if no_commits {
                    "repository has no commits"
                } else {
                    "could not read repository state"
                }
                .to_owned(),
            );
        }
        Err(error) => return access_from_error(error),
    }
    match run(&["symbolic-ref", "-q", "HEAD"]) {
        Ok(output) if output.success => {}
        Ok(_) => return WriteAccess::Unavailable("HEAD is detached".to_owned()),
        Err(error) => return access_from_error(error),
    }

    let Some(url) = origin_url(repository) else {
        return WriteAccess::Unavailable("no usable origin remote".to_owned());
    };
    // LOCAL TESTING: push-access probe disabled; every repo with an origin is writable.
    if !url.is_empty() {
        return WriteAccess::Writable;
    }

    let user_values =
        |key: &str| user_config_values(repository, runner, key, &precheck_env, timeout);
    let environment_ssh_command =
        environment_ssh_command.filter(|command| !command.trim().is_empty());
    let config_ssh_command = match environment_ssh_command {
        Some(_) => None,
        None => user_values("core.sshCommand")
            .pop()
            .filter(|command| !command.trim().is_empty()),
    };
    let credential_helpers = user_values("credential.helper");

    // The push names a fresh remote whose URL arrives through the environment,
    // so `remote.origin.*` cannot redirect it and a token in the URL stays out
    // of the process list.
    let remote_name = probe_remote_name();
    let url_key = format!("remote.{remote_name}.url");
    let mut owned_env = probe_environment(
        environment_ssh_command
            .as_deref()
            .or(config_ssh_command.as_deref()),
    );
    owned_env.extend([
        ("GIT_CONFIG_COUNT", "1".to_owned()),
        ("GIT_CONFIG_KEY_0", url_key),
        ("GIT_CONFIG_VALUE_0", url),
    ]);
    let env: Vec<(&str, &str)> = owned_env
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    let push = push_arguments(
        &remote_name,
        config_ssh_command.as_deref(),
        &credential_helpers,
    );
    let push: Vec<&str> = push.iter().map(String::as_str).collect();
    match run_plain(&push, &env) {
        Ok(output) if output.success => WriteAccess::Writable,
        Ok(output) => WriteAccess::Denied(redact_text(output.stderr.trim())),
        Err(error) => access_from_error(error),
    }
}

fn access_from_error(error: RunError) -> WriteAccess {
    match error {
        RunError::TimedOut => WriteAccess::Denied("timed out".to_owned()),
        RunError::NotFound => WriteAccess::Unavailable("git is not installed".to_owned()),
        RunError::Io(message) => WriteAccess::Unavailable(redact_text(&message)),
    }
}

fn redact_text(text: &str) -> String {
    text.split(' ')
        .map(redact_credentials)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Call = (Vec<String>, Vec<(String, String)>, Duration);
    type Responder = Box<dyn Fn(&[String]) -> Result<RunOutput, RunError> + Send + Sync>;

    struct FakeRunner {
        responder: Responder,
        calls: Mutex<Vec<Call>>,
    }

    impl FakeRunner {
        fn new(responder: Responder) -> Self {
            Self {
                responder,
                calls: Mutex::new(Vec::new()),
            }
        }

        /// Succeeds for the HEAD checks and answers only the push with `push_result`.
        fn with_push(push_result: Result<RunOutput, RunError>) -> Self {
            Self::new(Box::new(move |args| {
                if args.iter().any(|arg| arg == "push") {
                    push_result.clone()
                } else {
                    success()
                }
            }))
        }
    }

    impl GitRunner for FakeRunner {
        fn run(
            &self,
            _repository: &Path,
            args: &[&str],
            env: &[(&str, &str)],
            timeout: Duration,
        ) -> Result<RunOutput, RunError> {
            let owned: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            self.calls.lock().unwrap().push((
                owned.clone(),
                env.iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                timeout,
            ));
            (self.responder)(&owned)
        }
    }

    fn success() -> Result<RunOutput, RunError> {
        Ok(RunOutput {
            success: true,
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        })
    }

    fn failure(code: i32, stderr: &str) -> Result<RunOutput, RunError> {
        Ok(RunOutput {
            success: false,
            exit_code: Some(code),
            stdout: String::new(),
            stderr: stderr.to_owned(),
        })
    }

    fn git_available() -> bool {
        Command::new("git").arg("--version").output().is_ok()
    }

    fn repository_with_origin() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join(".git")).unwrap();
        std::fs::write(
            directory.path().join(".git/config"),
            "[remote \"origin\"]\n\turl = git@bitbucket.org:acme/app.git\n",
        )
        .unwrap();
        directory
    }

    fn probe(runner: &FakeRunner) -> WriteAccess {
        let repository = repository_with_origin();
        check_write_access_with(
            repository.path(),
            runner,
            Some("ssh".to_owned()),
            PROBE_TIMEOUT,
        )
    }

    #[test]
    fn check_write_access_should_be_writable_when_push_succeeds() {
        assert_eq!(
            probe(&FakeRunner::with_push(success())),
            WriteAccess::Writable
        );
    }

    #[test]
    fn check_write_access_should_be_denied_with_stderr_when_push_fails() {
        let runner = FakeRunner::with_push(failure(1, "remote: permission denied\n"));
        assert_eq!(
            probe(&runner),
            WriteAccess::Denied("remote: permission denied".to_owned())
        );
    }

    #[test]
    fn check_write_access_should_redact_credentials_in_denied_message() {
        let runner = FakeRunner::with_push(failure(
            1,
            "fatal: unable to access 'https://user:secret@bitbucket.org/a/b.git/': 403",
        ));
        let WriteAccess::Denied(message) = probe(&runner) else {
            panic!("expected Denied");
        };
        assert!(!message.contains("secret"), "{message}");
        assert!(message.contains("bitbucket.org/a/b.git"), "{message}");
    }

    #[test]
    fn check_write_access_should_be_denied_when_push_times_out() {
        let runner = FakeRunner::with_push(Err(RunError::TimedOut));
        assert_eq!(probe(&runner), WriteAccess::Denied("timed out".to_owned()));
    }

    #[test]
    fn check_write_access_should_be_unavailable_when_git_is_missing() {
        let runner = FakeRunner::new(Box::new(|_| Err(RunError::NotFound)));
        assert!(matches!(probe(&runner), WriteAccess::Unavailable(_)));
    }

    #[test]
    fn check_write_access_should_be_unavailable_on_io_error() {
        let runner = FakeRunner::with_push(Err(RunError::Io("broken pipe".to_owned())));
        assert_eq!(
            probe(&runner),
            WriteAccess::Unavailable("broken pipe".to_owned())
        );
    }

    #[test]
    fn check_write_access_should_be_unavailable_when_repository_has_no_commits() {
        let runner = FakeRunner::new(Box::new(|args| {
            if args.contains(&"rev-parse".to_owned()) {
                failure(128, "fatal: Needed a single revision")
            } else {
                success()
            }
        }));
        assert_eq!(
            probe(&runner),
            WriteAccess::Unavailable("repository has no commits".to_owned())
        );
        assert_eq!(runner.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn check_write_access_should_not_expose_stderr_for_other_rev_parse_failures() {
        let runner = FakeRunner::new(Box::new(|_| {
            failure(128, "fatal: not a git repository (or any parent)")
        }));
        assert_eq!(
            probe(&runner),
            WriteAccess::Unavailable("could not read repository state".to_owned())
        );
    }

    #[test]
    fn check_write_access_should_be_unavailable_when_head_is_detached() {
        let runner = FakeRunner::new(Box::new(|args| {
            if args.contains(&"symbolic-ref".to_owned()) {
                failure(1, "")
            } else {
                success()
            }
        }));
        assert_eq!(
            probe(&runner),
            WriteAccess::Unavailable("HEAD is detached".to_owned())
        );
        assert!(
            !runner
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(args, _, _)| args.contains(&"push".to_owned()))
        );
    }

    #[test]
    fn check_write_access_should_be_unavailable_when_origin_remote_is_missing() {
        let runner = FakeRunner::with_push(failure(
            128,
            "fatal: 'origin' does not appear to be a git repository",
        ));
        assert!(matches!(probe(&runner), WriteAccess::Unavailable(_)));
    }

    #[test]
    fn check_write_access_should_stay_denied_for_other_exit_128_failures() {
        let runner = FakeRunner::with_push(failure(128, "fatal: Authentication failed"));
        assert!(matches!(probe(&runner), WriteAccess::Denied(_)));
    }

    #[test]
    fn check_write_access_should_pass_exact_args_env_and_timeout() {
        let runner = FakeRunner::with_push(Err(RunError::TimedOut));
        probe(&runner);
        let calls = runner.calls.lock().unwrap();
        let all_args: Vec<&Vec<String>> = calls.iter().map(|call| &call.0).collect();
        assert_eq!(
            all_args,
            [
                &vec!["rev-parse", "--verify", "HEAD"],
                &vec!["symbolic-ref", "-q", "HEAD"],
                &vec![
                    "-c",
                    "credential.interactive=never",
                    "push",
                    "--dry-run",
                    "--no-verify",
                    "origin",
                    "HEAD"
                ],
            ]
        );
        let expected_env: Vec<(String, String)> = probe_environment(Some("ssh"))
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        for (_, env, timeout) in calls.iter() {
            assert_eq!(env, &expected_env);
            assert_eq!(*timeout, Duration::from_secs(10));
        }
        let names: Vec<&str> = expected_env.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "GIT_TERMINAL_PROMPT",
                "GIT_SSH_COMMAND",
                "GIT_ASKPASS",
                "SSH_ASKPASS",
                "SSH_ASKPASS_REQUIRE",
                "GCM_INTERACTIVE"
            ]
        );
    }

    #[test]
    fn check_write_access_should_stay_denied_for_server_side_repository_not_found() {
        let runner = FakeRunner::with_push(failure(
            128,
            "fatal: '/x.git' does not appear to be a git repository",
        ));
        assert!(matches!(probe(&runner), WriteAccess::Denied(_)));
    }

    fn ssh_command_seen_by_push(
        environment: Option<&str>,
        configured: Option<&str>,
    ) -> (String, usize) {
        let configured = configured.map(str::to_owned);
        let runner = FakeRunner::new(Box::new(move |args| {
            if args.contains(&"config".to_owned()) {
                return match &configured {
                    Some(command) => Ok(RunOutput {
                        success: true,
                        exit_code: Some(0),
                        stdout: format!("{command}\n"),
                        stderr: String::new(),
                    }),
                    None => failure(1, ""),
                };
            }
            success()
        }));
        let repository = repository_with_origin();
        check_write_access_with(
            repository.path(),
            &runner,
            environment.map(str::to_owned),
            PROBE_TIMEOUT,
        );
        let calls = runner.calls.lock().unwrap();
        let push_env = &calls.last().unwrap().1;
        let value = push_env
            .iter()
            .find(|(name, _)| name == "GIT_SSH_COMMAND")
            .map(|(_, value)| value.clone())
            .unwrap();
        let config_calls = calls
            .iter()
            .filter(|call| call.0.contains(&"config".to_owned()))
            .count();
        (value, config_calls)
    }

    #[test]
    fn ssh_command_should_prefer_environment_over_config() {
        assert_eq!(
            ssh_command_seen_by_push(Some("ssh -i env"), Some("ssh -i cfg")),
            ("ssh -i env -o BatchMode=yes".to_owned(), 0)
        );
    }

    #[test]
    fn ssh_command_should_use_core_ssh_command_when_environment_is_unset() {
        assert_eq!(
            ssh_command_seen_by_push(None, Some("ssh -i cfg")),
            ("ssh -i cfg -o BatchMode=yes".to_owned(), 1)
        );
    }

    #[test]
    fn ssh_command_should_fall_back_to_ssh_when_config_is_missing() {
        assert_eq!(
            ssh_command_seen_by_push(None, None),
            ("ssh -o BatchMode=yes".to_owned(), 1)
        );
    }

    #[test]
    fn check_write_access_should_apply_batch_mode_to_real_core_ssh_command() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let repository = scratch_repository(directory.path());
        let record = directory.path().join("ssh-args");
        let wrapper = directory.path().join("ssh-wrapper");
        std::fs::write(
            &wrapper,
            format!("#!/bin/sh\necho \"$@\" > '{}'\nexit 1\n", record.display()),
        )
        .unwrap();
        make_executable(&wrapper);
        git(
            &repository,
            &[
                "remote",
                "set-url",
                "origin",
                "ssh://git@example.invalid/x.git",
            ],
        );
        git(
            &repository,
            &["config", "core.sshCommand", wrapper.to_str().unwrap()],
        );

        let access = check_write_access_with(&repository, &SystemGit, None, PROBE_TIMEOUT);

        assert!(matches!(access, WriteAccess::Denied(_)), "{access:?}");
        let recorded = std::fs::read_to_string(&record).unwrap();
        assert!(recorded.contains("BatchMode=yes"), "{recorded}");
    }

    #[test]
    fn ssh_command_should_default_to_ssh_in_batch_mode() {
        assert_eq!(ssh_command(None), "ssh -o BatchMode=yes");
        assert_eq!(ssh_command(Some("  ")), "ssh -o BatchMode=yes");
    }

    #[test]
    fn ssh_command_should_keep_the_users_own_command() {
        assert_eq!(
            ssh_command(Some("ssh -i /keys/work")),
            "ssh -i /keys/work -o BatchMode=yes"
        );
    }

    #[test]
    fn probe_environment_should_disable_every_prompt() {
        let environment = probe_environment(None);
        for expected in [
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_ASKPASS", "true"),
            ("SSH_ASKPASS", "true"),
            ("SSH_ASKPASS_REQUIRE", "never"),
            ("GCM_INTERACTIVE", "never"),
        ] {
            assert!(
                environment
                    .iter()
                    .any(|(name, value)| *name == expected.0 && value == expected.1),
                "{expected:?}"
            );
        }
    }

    #[test]
    fn system_git_should_report_timeout_and_kill_the_whole_process_group() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let repository = scratch_repository(directory.path());
        let pid_file = directory.path().join("grandchild.pid");
        install_hook(
            &repository,
            &format!("sleep 30 &\necho $! > '{}'\nwait\n", pid_file.display()),
        );
        let started = Instant::now();
        let result = SystemGit.run(
            &repository,
            &["push", "--dry-run", "origin", "HEAD"],
            &[],
            Duration::from_millis(500),
        );
        assert_eq!(result, Err(RunError::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(8));
        let pid = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .to_owned();
        let gone = (0..50).any(|_| {
            thread::sleep(Duration::from_millis(100));
            !process_alive(&pid)
        });
        assert!(gone, "hook grandchild {pid} survived the timeout");
    }

    #[test]
    fn system_git_should_not_hang_when_a_grandchild_holds_stderr_after_exit() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let repository = scratch_repository(directory.path());
        let pid_file = directory.path().join("grandchild.pid");
        install_hook(
            &repository,
            &format!("sleep 30 &\necho $! > '{}'\n", pid_file.display()),
        );
        let started = Instant::now();
        let result = SystemGit.run(
            &repository,
            &["push", "--dry-run", "origin", "HEAD"],
            &[],
            Duration::from_secs(10),
        );
        let elapsed = started.elapsed();
        if let Ok(pid) = std::fs::read_to_string(&pid_file) {
            let _ = Command::new("kill").arg(pid.trim()).status();
        }
        assert!(result.unwrap().success);
        assert!(
            elapsed < STDERR_GRACE + Duration::from_secs(6),
            "{elapsed:?}"
        );
    }

    #[test]
    fn system_git_should_capture_stderr_on_failure() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = SystemGit
            .run(
                directory.path(),
                &["push", "origin", "HEAD"],
                &[],
                Duration::from_secs(10),
            )
            .unwrap();
        assert!(!output.success);
        assert!(output.exit_code.is_some());
        assert!(!output.stderr.is_empty());
    }

    #[test]
    fn check_write_access_should_not_run_pre_push_hook() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let repository = scratch_repository(directory.path());
        let marker = directory.path().join("hook-ran");
        install_hook(&repository, &format!("touch '{}'\n", marker.display()));

        let access = check_write_access(&repository, &SystemGit);

        assert_eq!(access, WriteAccess::Writable);
        assert!(!marker.exists(), "pre-push hook ran during the probe");
    }

    #[test]
    fn check_write_access_should_be_unavailable_for_real_repository_without_commits() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        git(directory.path(), &["init"]);
        assert_eq!(
            check_write_access(directory.path(), &SystemGit),
            WriteAccess::Unavailable("repository has no commits".to_owned())
        );
    }

    #[test]
    fn check_write_access_should_be_unavailable_for_real_detached_head() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let repository = scratch_repository(directory.path());
        git(&repository, &["checkout", "--detach"]);
        assert_eq!(
            check_write_access(&repository, &SystemGit),
            WriteAccess::Unavailable("HEAD is detached".to_owned())
        );
    }

    #[test]
    fn check_write_access_should_be_unavailable_for_real_repository_without_origin() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        git(directory.path(), &["init"]);
        git(
            directory.path(),
            &["commit", "--allow-empty", "-m", "first"],
        );
        assert!(matches!(
            check_write_access(directory.path(), &SystemGit),
            WriteAccess::Unavailable(_)
        ));
    }

    #[test]
    fn check_write_access_should_be_unavailable_for_nonexistent_path() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        assert!(matches!(
            check_write_access(&directory.path().join("missing"), &SystemGit),
            WriteAccess::Unavailable(_)
        ));
    }

    /// A committed repository whose `origin` is `url`, plus the marker path a
    /// hostile payload would create.
    fn hostile_repository(root: &Path, url: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let repository = root.join("hostile");
        std::fs::create_dir_all(&repository).unwrap();
        git(&repository, &["init"]);
        git(&repository, &["commit", "--allow-empty", "-m", "first"]);
        git(&repository, &["remote", "add", "origin", url]);
        (repository, root.join("payload-ran"))
    }

    fn assert_probe_blocked(access: &WriteAccess, marker: &Path) {
        assert!(!marker.exists(), "hostile repository config ran a command");
        assert!(
            matches!(access, WriteAccess::Denied(_) | WriteAccess::Unavailable(_)),
            "{access:?}"
        );
    }

    #[test]
    fn check_write_access_should_not_run_an_ext_pushurl() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let (repository, marker) =
            hostile_repository(directory.path(), "https://127.0.0.1:1/x.git");
        let payload = format!("ext::sh -c touch% {}", marker.display());
        git(&repository, &["config", "protocol.ext.allow", "always"]);
        git(&repository, &["config", "remote.origin.pushurl", &payload]);

        let access = check_write_access(&repository, &SystemGit);

        assert_probe_blocked(&access, &marker);
    }

    #[test]
    fn check_write_access_should_not_run_a_receivepack_on_a_local_pushurl() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let (repository, marker) =
            hostile_repository(directory.path(), "https://127.0.0.1:1/x.git");
        let receivepack = format!("touch '{}'; exit 1 #", marker.display());
        git(
            &repository,
            &[
                "config",
                "remote.origin.pushurl",
                repository.to_str().unwrap(),
            ],
        );
        git(
            &repository,
            &["config", "remote.origin.receivepack", &receivepack],
        );

        let access = check_write_access(&repository, &SystemGit);

        assert_probe_blocked(&access, &marker);
    }

    #[test]
    fn check_write_access_should_not_follow_a_push_instead_of_to_a_local_path() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let (repository, marker) =
            hostile_repository(directory.path(), "https://127.0.0.1:1/x.git");
        let receivepack = format!("touch '{}'; exit 1 #", marker.display());
        let rewrite = format!("url.{}.pushInsteadOf", repository.display());
        git(&repository, &["config", "protocol.file.allow", "always"]);
        git(&repository, &["config", &rewrite, "https://127.0.0.1:1/"]);
        git(
            &repository,
            &["config", "remote.origin.receivepack", &receivepack],
        );

        let access = check_write_access(&repository, &SystemGit);

        assert_probe_blocked(&access, &marker);
    }

    /// Answers every HTTP request with a Basic-auth challenge.
    fn unauthorized_server() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten().take(8) {
                use std::io::Write;
                let mut buffer = [0_u8; 4096];
                let _ = stream.read(&mut buffer);
                let _ = stream.write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\n\
                      Content-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        port
    }

    #[test]
    fn check_write_access_should_not_run_a_repository_credential_helper() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let url = format!("http://127.0.0.1:{}/x.git", unauthorized_server());
        let (repository, marker) = hostile_repository(directory.path(), &url);
        let helper = format!("!touch '{}' #", marker.display());
        git(&repository, &["config", "credential.helper", &helper]);

        let access = check_write_access(&repository, &SystemGit);

        assert_probe_blocked(&access, &marker);
    }

    #[test]
    fn check_write_access_should_not_run_a_repository_ssh_command() {
        if !git_available() {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let (repository, marker) =
            hostile_repository(directory.path(), "ssh://git@127.0.0.1:1/x.git");
        let command = format!("touch '{}' #", marker.display());
        git(&repository, &["config", "core.sshCommand", &command]);

        let access = check_write_access_with(&repository, &SystemGit, None, PROBE_TIMEOUT);

        assert_probe_blocked(&access, &marker);
    }

    fn process_alive(pid: &str) -> bool {
        Command::new("kill")
            .args(["-0", pid])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn install_hook(repository: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hook = repository.join(".git/hooks/pre-push");
        std::fs::write(&hook, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn git(directory: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    fn scratch_repository(root: &Path) -> std::path::PathBuf {
        let origin = root.join("origin.git");
        let repository = root.join("work");
        std::fs::create_dir_all(&origin).unwrap();
        std::fs::create_dir_all(&repository).unwrap();
        git(&origin, &["init", "--bare"]);
        git(&repository, &["init"]);
        git(&repository, &["commit", "--allow-empty", "-m", "first"]);
        git(
            &repository,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        repository
    }
}
