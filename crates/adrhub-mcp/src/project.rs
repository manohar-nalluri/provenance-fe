//! Project and author resolution from a repo path (ADR 0005): repo root, `origin` remote and
//! `user.email` read from git on every call.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

use tokio::process::Command;

use crate::error::ToolError;

/// What a repo path tells the server: where the repo is, which Project it is, and who is asking.
#[derive(Debug, Clone)]
pub struct RepoInfo {
    pub root: PathBuf,
    /// Normalised Project identifier, `host/owner/repo`.
    pub identifier: String,
    /// The author's plain git `user.email`.
    pub email: String,
}

/// Reads a repo's root and Project identifier from git: `(root, identifier)`.
pub async fn read_project(
    path: &Path,
    git_global_config: Option<&Path>,
) -> Result<(PathBuf, String), ToolError> {
    if !path.exists() {
        return Err(ToolError::PathMissing(path.to_owned()));
    }
    let git = Git {
        global_config: git_global_config,
    };
    let root = git
        .output(path, &["rev-parse", "--show-toplevel"])
        .await?
        .map(PathBuf::from)
        .ok_or_else(|| ToolError::NotGitRepo(path.to_owned()))?;
    let remote = git
        .output(&root, &["config", "--get", "remote.origin.url"])
        .await?
        .ok_or_else(|| ToolError::NoOrigin(root.clone()))?;
    let identifier = normalize_remote(&remote).ok_or(ToolError::BadRemote(remote))?;
    Ok((root, identifier))
}

/// Reads a repo's root, Project identifier and author email from git.
pub async fn read_repo(
    path: &Path,
    git_global_config: Option<&Path>,
) -> Result<RepoInfo, ToolError> {
    let (root, identifier) = read_project(path, git_global_config).await?;
    let git = Git {
        global_config: git_global_config,
    };
    let email = git
        .output(&root, &["config", "--get", "user.email"])
        .await?
        .filter(|e| !e.trim().is_empty())
        .ok_or_else(|| ToolError::NoEmail(root.clone()))?;
    Ok(RepoInfo {
        root,
        identifier,
        email: email.trim().to_owned(),
    })
}

struct Git<'a> {
    global_config: Option<&'a Path>,
}

impl Git<'_> {
    /// Runs git in `dir`; `Ok(None)` when git exits unsuccessfully or prints nothing.
    async fn output(&self, dir: &Path, args: &[&str]) -> Result<Option<String>, ToolError> {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(dir).args(args).stdin(Stdio::null());
        if let Some(global) = self.global_config {
            cmd.env("GIT_CONFIG_GLOBAL", global)
                .env("GIT_CONFIG_NOSYSTEM", "1");
        }
        let out = cmd
            .output()
            .await
            .map_err(|e| ToolError::Git(e.to_string()))?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        Ok((out.status.success() && !text.is_empty()).then_some(text))
    }
}

/// Normalises a git remote URL (SSH, scp-like, HTTPS; with or without `.git`, trailing
/// slash, credentials or port) to a lowercase `host/owner/repo`. Same rules as the hub.
pub fn normalize_remote(remote_url: &str) -> Option<String> {
    let trimmed = remote_url.trim();
    let (host, path) = match trimmed.split_once("://") {
        Some((_scheme, rest)) => {
            let (authority, path) = rest.split_once('/')?;
            (strip_port(strip_userinfo(authority)), path)
        }
        // scp-like syntax: [user@]host:owner/repo
        None => {
            let (authority, path) = trimmed.split_once(':')?;
            (strip_userinfo(authority), path)
        }
    };
    let path = path.trim_matches('/');
    let path = path
        .strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/');
    let segments: Vec<&str> = path.split('/').collect();
    if host.is_empty() || segments.len() < 2 || segments.iter().any(|s| s.is_empty()) {
        return None;
    }
    Some(format!("{host}/{path}").to_lowercase())
}

fn strip_userinfo(authority: &str) -> &str {
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}

fn strip_port(host: &str) -> &str {
    host.split_once(':').map_or(host, |(name, _)| name)
}

/// Makes `input` (absolute, or relative to the repo root) a repo-relative path with `/`
/// separators and no `.` or `..` parts. Files need not exist yet.
pub fn repo_relative(root: &Path, input: &str) -> Result<String, ToolError> {
    let outside = || ToolError::PathOutsideRepo {
        path: input.to_owned(),
        root: root.to_owned(),
    };
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let given = Path::new(input);
    let full = if given.is_absolute() {
        canonicalize_existing(&normalize(given))
    } else {
        normalize(&root.join(given))
    };
    let relative = full.strip_prefix(&root).map_err(|_| outside())?;
    let parts: Vec<String> = relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if parts.is_empty() {
        return Err(ToolError::Invalid(format!(
            "`{input}` is the repo root. Pass the files or folders you are about to change."
        )));
    }
    Ok(parts.join("/"))
}

/// Resolves `.` and `..` without touching the file system.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Canonicalizes the longest existing ancestor of `path` (so symlinked folders such as macOS's
/// `/var` → `/private/var` compare equal to the repo root) and keeps the rest as given.
fn canonicalize_existing(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut current = path;
    loop {
        if let Ok(real) = current.canonicalize() {
            return rest.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (current.parent(), current.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                current = parent;
            }
            _ => return path.to_owned(),
        }
    }
}
