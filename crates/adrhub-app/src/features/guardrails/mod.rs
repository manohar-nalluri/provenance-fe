//! Guardrails for one Imported repository (Manohar-ADR-003): the files Add Guardrails writes,
//! all invisible to git, and how Remove Guardrails takes them back out exactly.
//!
//! Add records every byte it appends and every file and folder it creates, so Remove can leave
//! the repository exactly as it was.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde::{Deserialize, Serialize};

/// The Guardrails file, relative to the repository root.
pub const GUARDRAILS_FILE: &str = ".provenance/guardrails.md";
/// The app's own Decision Review skill, for a User with no review skill (relative to the root).
const LOCAL_SKILL_DIR: &str = ".claude/skills/decision-review";

/// Version of the Guardrails file this app writes; an older file is out of date.
const VERSION: u32 = 1;
const VERSION_PREFIX: &str = "<!-- provenance-guardrails v";

const HOOK_START: &str = "# >>> Provenance Guardrails (Remove Guardrails in the app takes this out) >>>";
const HOOK_END: &str = "# <<< Provenance Guardrails <<<";

/// What to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// Install the pre-commit hook.
    pub hook: bool,
    pub skill: SkillChoice,
    /// The command the hook runs as `<command> check`: the app's own executable.
    pub command: PathBuf,
}

/// Which review skill runs Decision Review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillChoice {
    /// The User has none: install the app's own Decision Review skill in the repository.
    None,
}

/// Text appended to a file that may have existed before: Remove strips exactly `text`, and
/// deletes the file only if Add `created` it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appended {
    pub path: PathBuf,
    pub text: String,
    pub created: bool,
    /// The file's Unix mode before Add changed it, restored by Remove.
    #[serde(default)]
    pub previous_mode: Option<u32>,
}

/// What Add Guardrails installed, saved with the Imported repository so Remove can undo it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// The app command the Guardrails file and hook run (`<command> check`).
    #[serde(default)]
    pub command: PathBuf,
    pub exclude: Appended,
    #[serde(default)]
    pub hook: Option<Appended>,
    /// Files Add wrote whole (the Guardrails file, the local skill).
    pub files: Vec<PathBuf>,
    /// Folders Add created, outermost first.
    pub folders: Vec<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    NotAdded,
    Added,
    OutOfDate(Vec<Staleness>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Staleness {
    /// The Guardrails file is older than this app's.
    OldFile,
    /// The pre-commit hook the User chose is gone.
    HookMissing,
}

#[derive(Debug, thiserror::Error)]
pub enum GuardrailsError {
    #[error("{} is not a git checkout", .0.display())]
    NotAGitCheckout(PathBuf),
    #[error("{} already exists and was not written by Provenance", .0.display())]
    AlreadyThere(PathBuf),
    #[error("could not write Guardrails: {0}")]
    Io(#[from] std::io::Error),
}

/// Installs Guardrails in the repository at `repo`. Nothing is written if it fails before
/// writing; a failure while writing undoes what was written.
pub fn add(repo: &Path, choice: &Choice) -> Result<Installed, GuardrailsError> {
    let exclude_path = git_path(repo, "info/exclude")?;
    let hooks_dir = git_path(repo, "hooks")?;
    let guide = repo.join(GUARDRAILS_FILE);
    let skill_dir = repo.join(LOCAL_SKILL_DIR);
    for taken in [&guide, &skill_dir] {
        if taken.exists() {
            return Err(GuardrailsError::AlreadyThere(taken.clone()));
        }
    }

    let mut installed = Installed {
        command: choice.command.clone(),
        exclude: Appended {
            path: exclude_path.clone(),
            text: String::new(),
            created: false,
            previous_mode: None,
        },
        hook: None,
        files: Vec::new(),
        folders: Vec::new(),
    };
    let result = (|| {
        write_new(&guide, &guardrails_file(&choice.command), &mut installed)?;
        let mut excluded = vec![format!("/{GUARDRAILS_FILE}")];
        match choice.skill {
            SkillChoice::None => {
                write_new(&skill_dir.join("SKILL.md"), LOCAL_SKILL, &mut installed)?;
                excluded.push(format!("/{LOCAL_SKILL_DIR}/"));
            }
        }
        let lines: String = excluded
            .iter()
            .map(|line| format!("{line}\n"))
            .collect();
        installed.exclude = append(
            &exclude_path,
            &format!("# Provenance Guardrails\n{lines}"),
            &mut installed.folders,
        )?;
        if choice.hook {
            let hook = hooks_dir.join("pre-commit");
            let block = format!(
                "{HOOK_START}\n{} check || exit $?\n{HOOK_END}\n",
                shell_quote(&choice.command)
            );
            let fresh = !hook.exists();
            let text = if fresh { format!("#!/bin/sh\n{block}") } else { block };
            let mut appended = append(&hook, &text, &mut installed.folders)?;
            appended.previous_mode = make_executable(&hook)?;
            installed.hook = Some(appended);
        }
        Ok::<_, GuardrailsError>(())
    })();
    match result {
        Ok(()) => Ok(installed),
        Err(e) => {
            let _ = remove(repo, &installed);
            Err(e)
        }
    }
}

/// Takes out everything `installed` records, leaving the repository as it was before Add.
pub fn remove(_repo: &Path, installed: &Installed) -> Result<(), GuardrailsError> {
    if let Some(hook) = &installed.hook {
        unappend(hook)?;
    }
    unappend(&installed.exclude)?;
    for file in &installed.files {
        match fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    // Innermost first; a folder someone has since put files in stays.
    for folder in installed.folders.iter().rev() {
        let _ = fs::remove_dir(folder);
    }
    Ok(())
}

/// Rewrites the Guardrails file with this app's version.
pub fn refresh(repo: &Path, installed: &Installed) -> Result<(), GuardrailsError> {
    fs::write(repo.join(GUARDRAILS_FILE), guardrails_file(&installed.command))?;
    Ok(())
}

/// Where Guardrails stand for the repository at `repo`, given what was installed.
pub fn status(repo: &Path, installed: Option<&Installed>) -> Status {
    let Some(installed) = installed else {
        return Status::NotAdded;
    };
    let Ok(guide) = fs::read_to_string(repo.join(GUARDRAILS_FILE)) else {
        return Status::NotAdded;
    };
    let mut stale = Vec::new();
    if file_version(&guide).is_none_or(|v| v < VERSION) {
        stale.push(Staleness::OldFile);
    }
    if let Some(hook) = &installed.hook {
        let present = fs::read_to_string(&hook.path).is_ok_and(|t| t.contains(HOOK_START));
        if !present {
            stale.push(Staleness::HookMissing);
        }
    }
    if stale.is_empty() {
        Status::Added
    } else {
        Status::OutOfDate(stale)
    }
}

fn file_version(text: &str) -> Option<u32> {
    let rest = text.lines().next()?.strip_prefix(VERSION_PREFIX)?;
    rest.split_whitespace().next()?.parse().ok()
}

/// The Guardrails file as this app writes it, naming the app's `check` command.
fn guardrails_file(command: &Path) -> String {
    let check = format!("{} check", shell_quote(command));
    format!(
        "{VERSION_PREFIX}{VERSION} -->
# Provenance Guardrails

This repository's code must keep following its Decision Records. Provenance (the Mac app)
wrote this file; it is not committed, and the app rewrites it when it updates.

## Decision Review

Whenever you review a change in this repository (a branch, a pull request, or work before a
commit), also do this, keeping it cheap:

1. Run the Citation Check over the whole branch, which also catches commits made with
   `--no-verify`. `<base>` is the merge base with the branch the change will merge into
   (`git merge-base HEAD origin/main`, say):

   ```sh
   {check} --base <base> --json
   ```

   Every entry in `failures` must be fixed: restore a removed Citation next to its code, or
   move it with that code into a file the record Affects. Report every entry in `warnings`
   (Pending Rule Checks); they do not block.
2. If `governed` is empty, no Decision Record covers this change: stop here.
3. Otherwise follow the ADR Hub MCP `review` guide (get_guide, topic `review`), reading only
   the Decision Records listed in `governed`. Report each decision the change breaks without
   Superseding it, with its ADR ID and the Rule it breaks.

Never remove or rewrite a Citation of a Superseded record: the ADR Hub tools resolve it to the
latest record in its chain.
"
    )
}

const LOCAL_SKILL: &str = "\
---
name: decision-review
description: Check a change in this repository against its Decision Records (Provenance Guardrails). Use when reviewing code, a branch or a pull request here, or before committing.
---

Follow `.provenance/guardrails.md` at the repository root.
";

/// The absolute path git uses for `name` inside the repository's git folder (honours
/// worktrees and `core.hooksPath`).
fn git_path(repo: &Path, name: &str) -> Result<PathBuf, GuardrailsError> {
    let not_git = || GuardrailsError::NotAGitCheckout(repo.to_owned());
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--path-format=absolute", "--git-path", name])
        .output()
        .map_err(|_| not_git())?;
    if !out.status.success() {
        return Err(not_git());
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if path.is_empty() {
        return Err(not_git());
    }
    Ok(PathBuf::from(path))
}

/// Writes a file that did not exist, recording it and any folders created for it.
fn write_new(path: &Path, text: &str, installed: &mut Installed) -> Result<(), GuardrailsError> {
    create_folders(path, &mut installed.folders)?;
    fs::write(path, text)?;
    installed.files.push(path.to_owned());
    Ok(())
}

/// Appends `text` to `path` on a line of its own, creating it (and its folders) if needed.
fn append(path: &Path, text: &str, folders: &mut Vec<PathBuf>) -> Result<Appended, GuardrailsError> {
    let existing = match fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let text = match &existing {
        Some(t) if !t.is_empty() && !t.ends_with('\n') => format!("\n{text}"),
        _ => text.to_owned(),
    };
    if existing.is_none() {
        create_folders(path, folders)?;
    }
    fs::write(path, format!("{}{text}", existing.as_deref().unwrap_or("")))?;
    Ok(Appended {
        path: path.to_owned(),
        text,
        created: existing.is_none(),
        previous_mode: None,
    })
}

/// Strips what [`append`] added; deletes the file if `append` created it and nothing else is
/// in it. A file already without the text is left as it is.
fn unappend(appended: &Appended) -> Result<(), GuardrailsError> {
    let Ok(current) = fs::read_to_string(&appended.path) else {
        return Ok(());
    };
    let Some(at) = current.rfind(&appended.text) else {
        return Ok(());
    };
    let rest = format!("{}{}", &current[..at], &current[at + appended.text.len()..]);
    if appended.created && rest.is_empty() {
        fs::remove_file(&appended.path)?;
    } else {
        fs::write(&appended.path, rest)?;
        if let Some(mode) = appended.previous_mode {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&appended.path, fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

fn create_folders(path: &Path, folders: &mut Vec<PathBuf>) -> Result<(), GuardrailsError> {
    let mut missing = Vec::new();
    let mut current = path.parent();
    while let Some(dir) = current
        && !dir.exists()
    {
        missing.push(dir.to_owned());
        current = dir.parent();
    }
    for dir in missing.into_iter().rev() {
        fs::create_dir(&dir)?;
        folders.push(dir);
    }
    Ok(())
}

/// Makes `path` executable; returns its mode before, if that changed it.
fn make_executable(path: &Path) -> Result<Option<u32>, GuardrailsError> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path)?.permissions();
    let before = permissions.mode() & 0o7777;
    let after = before | 0o755;
    if after == before {
        return Ok(None);
    }
    permissions.set_mode(after);
    fs::set_permissions(path, permissions)?;
    Ok(Some(before))
}

/// `path` single-quoted for `sh`.
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

pub mod view;

#[cfg(test)]
mod tests;
