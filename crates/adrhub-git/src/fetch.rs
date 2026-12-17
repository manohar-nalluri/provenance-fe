// ADR: Sam-ADR-012
//! `git fetch` and reading a folder on the default branch of `origin`, so Sync can see a
//! merge that happened elsewhere.

use std::{path::Path, time::Duration};

use crate::write_access::GitRunner;

const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const NO_PROMPT: [(&str, &str); 1] = [("GIT_TERMINAL_PROMPT", "0")];

fn run(
    repository: &Path,
    runner: &dyn GitRunner,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    let output = runner
        .run(repository, args, &NO_PROMPT, timeout)
        .map_err(|error| format!("git could not run: {error:?}"))?;
    if output.success {
        Ok(output.stdout)
    } else {
        Err(output.stderr.trim().to_owned())
    }
}

/// Fetches `origin` without prompting.
///
/// Args:
///     repository: The working folder.
///     runner: Runs git.
///
/// Returns: `Err` with git's message when the fetch fails (offline, no access).
pub fn fetch_origin(repository: &Path, runner: &dyn GitRunner) -> Result<(), String> {
    run(
        repository,
        runner,
        &[
            "-c",
            "credential.interactive=never",
            "fetch",
            "--quiet",
            "origin",
        ],
        FETCH_TIMEOUT,
    )
    .map(|_| ())
}

fn default_branch_ref(repository: &Path, runner: &dyn GitRunner) -> Result<String, String> {
    if let Ok(name) = run(
        repository,
        runner,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        READ_TIMEOUT,
    ) {
        return Ok(name.trim().to_owned());
    }
    ["origin/main", "origin/master"]
        .into_iter()
        .find(|candidate| {
            run(
                repository,
                runner,
                &["rev-parse", "--verify", "--quiet", candidate],
                READ_TIMEOUT,
            )
            .is_ok()
        })
        .map(str::to_owned)
        .ok_or_else(|| "origin has no default branch here".to_owned())
}

/// Lists the files under `folder` on the default branch of `origin`, as last fetched.
///
/// Args:
///     repository: The working folder.
///     folder: Repository-relative folder, for example `docs/adr`.
///     runner: Runs git.
///
/// Returns: repository-relative paths; empty when the folder does not exist there.
pub fn files_on_default_branch(
    repository: &Path,
    folder: &str,
    runner: &dyn GitRunner,
) -> Result<Vec<String>, String> {
    let branch = default_branch_ref(repository, runner)?;
    let listing = run(
        repository,
        runner,
        &["ls-tree", "-r", "--name-only", &branch, "--", folder],
        READ_TIMEOUT,
    )?;
    Ok(listing.lines().map(str::to_owned).collect())
}

/// Reads one file from the default branch of `origin`, as last fetched.
pub fn file_on_default_branch(
    repository: &Path,
    path: &str,
    runner: &dyn GitRunner,
) -> Result<String, String> {
    let branch = default_branch_ref(repository, runner)?;
    run(
        repository,
        runner,
        &["show", &format!("{branch}:{path}")],
        READ_TIMEOUT,
    )
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use tempfile::TempDir;

    use super::*;
    use crate::write_access::SystemGit;

    fn git(directory: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }

    /// A bare origin with `main`, a clone that pushes (`author`) and a clone that reads (`reader`).
    fn setup() -> (TempDir, std::path::PathBuf, std::path::PathBuf) {
        let root = TempDir::new().unwrap();
        let origin = root.path().join("origin.git");
        let (author, reader) = (root.path().join("author"), root.path().join("reader"));
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "--bare", "-b", "main"]);
        git(root.path(), &["clone", origin.to_str().unwrap(), "author"]);
        std::fs::write(author.join("README.md"), "x").unwrap();
        git(&author, &["add", "."]);
        git(&author, &["commit", "-m", "init"]);
        git(&author, &["push", "origin", "HEAD:main"]);
        git(root.path(), &["clone", origin.to_str().unwrap(), "reader"]);
        (root, author, reader)
    }

    #[test]
    fn a_file_merged_on_the_default_branch_should_be_listed_after_a_fetch() {
        let (_root, author, reader) = setup();
        assert_eq!(
            files_on_default_branch(&reader, "docs/adr", &SystemGit).unwrap(),
            Vec::<String>::new()
        );
        std::fs::create_dir_all(author.join("docs/adr")).unwrap();
        std::fs::write(author.join("docs/adr/Sam-ADR-001_x.md"), "x").unwrap();
        git(&author, &["add", "."]);
        git(&author, &["commit", "-m", "adr"]);
        git(&author, &["push", "origin", "HEAD:main"]);

        fetch_origin(&reader, &SystemGit).unwrap();

        assert_eq!(
            files_on_default_branch(&reader, "docs/adr", &SystemGit).unwrap(),
            vec!["docs/adr/Sam-ADR-001_x.md".to_owned()]
        );
        assert_eq!(
            file_on_default_branch(&reader, "docs/adr/Sam-ADR-001_x.md", &SystemGit).unwrap(),
            "x"
        );
    }

    #[test]
    fn an_unreachable_origin_should_be_an_error_not_a_panic() {
        let (root, _author, reader) = setup();
        let missing = root.path().join("gone.git");
        git(
            &reader,
            &["remote", "set-url", "origin", missing.to_str().unwrap()],
        );
        assert!(fetch_origin(&reader, &SystemGit).is_err());
    }

    #[test]
    fn a_folder_that_is_not_a_repository_should_be_an_error() {
        let folder = TempDir::new().unwrap();
        assert!(files_on_default_branch(folder.path(), "docs/adr", &SystemGit).is_err());
        assert!(fetch_origin(folder.path(), &SystemGit).is_err());
    }
}
