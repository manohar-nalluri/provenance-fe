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

/// Markers around the block Add Guardrails appends to the User's review skill.
pub const SKILL_BLOCK_START: &str = "<!-- provenance:guardrails -->";
pub const SKILL_BLOCK_END: &str = "<!-- /provenance:guardrails -->";

/// The block in the User's review skill. It names no repository, so one block serves every
/// repository with Guardrails and does nothing in the others.
fn skill_block() -> String {
    format!(
        "{SKILL_BLOCK_START}
## Provenance Guardrails

If the repository you are reviewing has `{GUARDRAILS_FILE}` at its root, also follow it
(Decision Review) as part of this review. Otherwise ignore this section.
{SKILL_BLOCK_END}
"
    )
}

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
    /// The User's own review skill: append the Guardrails block to its `SKILL.md`.
    Skill(FoundSkill),
}

/// Which review skill Guardrails extend, by where it comes from and its name, so it is found
/// again after a plugin update moves it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRef {
    pub name: String,
    pub source: SkillSource,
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
    /// The block appended to the User's review skill. Empty `text` when the skill already had
    /// the block (another repository added it).
    #[serde(default)]
    pub skill_block: Option<Appended>,
    /// The review skill that block is in.
    #[serde(default)]
    pub skill: Option<SkillRef>,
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
    /// The block in the User's review skill is gone (a plugin update rewrote the skill, say).
    SkillBlockMissing,
}

#[derive(Debug, thiserror::Error)]
pub enum GuardrailsError {
    #[error("{} is not a git checkout", .0.display())]
    NotAGitCheckout(PathBuf),
    #[error("{} already exists and was not written by Provenance", .0.display())]
    AlreadyThere(PathBuf),
    #[error("the review skill {} is not there", .0.display())]
    SkillMissing(PathBuf),
    #[error(
        "git hooks for this repository live in {}, inside the repository, so a hook there could \
         be committed. Untick the pre-commit hook, or point core.hooksPath outside the repository.",
        .0.display()
    )]
    HooksInRepository(PathBuf),
    #[error(
        "the review skill {} is committed to this repository, so changing it would change the \
         repository. Pick another skill, or None.",
        .0.display()
    )]
    SkillTracked(PathBuf),
    #[error("could not write Guardrails: {0}")]
    Io(#[from] std::io::Error),
}

/// Installs Guardrails in the repository at `repo`. `others` are the other repositories'
/// Guardrails: a review skill they already extended keeps its one block. Nothing is written if
/// it fails before writing; a failure while writing undoes what was written.
pub fn add(repo: &Path, choice: &Choice, others: &[Installed]) -> Result<Installed, GuardrailsError> {
    let exclude_path = git_path(repo, "info/exclude")?;
    let hooks_dir = git_path(repo, "hooks")?;
    let guide = repo.join(GUARDRAILS_FILE);
    let skill_dir = repo.join(LOCAL_SKILL_DIR);
    if guide.exists() {
        return Err(GuardrailsError::AlreadyThere(guide));
    }
    match &choice.skill {
        SkillChoice::None if skill_dir.exists() => {
            return Err(GuardrailsError::AlreadyThere(skill_dir));
        }
        SkillChoice::Skill(skill) if !skill.path.is_file() => {
            return Err(GuardrailsError::SkillMissing(skill.path.clone()));
        }
        SkillChoice::Skill(skill) if tracked(repo, &skill.path) => {
            return Err(GuardrailsError::SkillTracked(skill.path.clone()));
        }
        _ => {}
    }
    // Guardrails never write where git could commit them (Manohar-ADR-003).
    if choice.hook && inside_work_tree(repo, &hooks_dir) {
        return Err(GuardrailsError::HooksInRepository(hooks_dir));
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
        skill_block: None,
        skill: None,
    };
    let result = (|| {
        write_new(&guide, &guardrails_file(&choice.command), &mut installed)?;
        let mut excluded = vec![format!("/{GUARDRAILS_FILE}")];
        match &choice.skill {
            SkillChoice::None => {
                write_new(&skill_dir.join("SKILL.md"), LOCAL_SKILL, &mut installed)?;
                excluded.push(format!("/{LOCAL_SKILL_DIR}/"));
            }
            SkillChoice::Skill(skill) => {
                installed.skill = Some(SkillRef {
                    name: skill.name.clone(),
                    source: skill.source.clone(),
                });
                let mut block = insert_skill_block(&skill.path)?;
                if block.text.is_empty() {
                    // Already there: remember what the repository that added it appended.
                    if let Some(theirs) = others
                        .iter()
                        .filter_map(|o| o.skill_block.as_ref())
                        .find(|b| b.path == skill.path && !b.text.is_empty())
                    {
                        block.text = theirs.text.clone();
                    }
                }
                installed.skill_block = Some(block);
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
            // Recorded before anything else can fail, so a failed Add takes it back out.
            installed.hook = Some(insert_hook_block(
                &hook,
                &hook_block(&choice.command),
                &mut installed.folders,
            )?);
            let previous_mode = make_executable(&hook)?;
            if let Some(appended) = &mut installed.hook {
                appended.previous_mode = previous_mode;
            }
        }
        Ok::<_, GuardrailsError>(())
    })();
    match result {
        Ok(()) => Ok(installed),
        Err(e) => {
            // `others` keep a review-skill block they share with this repository.
            let _ = remove(repo, &installed, others);
            Err(e)
        }
    }
}

/// Takes out everything `installed` records, leaving the repository as it was before Add.
/// The block in the User's review skill stays while one of `others` (the other repositories'
/// Guardrails) still uses that skill.
pub fn remove(
    _repo: &Path,
    installed: &Installed,
    others: &[Installed],
) -> Result<(), GuardrailsError> {
    if let Some(block) = &installed.skill_block {
        let shared = others.iter().any(|other| {
            other
                .skill_block
                .as_ref()
                .is_some_and(|b| b.path == block.path)
        });
        if !shared {
            remove_skill_block(block)?;
        }
    }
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

/// The launch check. Rewrites the Guardrails file with this app's version, points the hook
/// and the file at `command` (where the app is now: it may have moved), and puts back a
/// review-skill block that went missing, finding the skill again under `home` if a plugin
/// update moved it. A removed hook is left removed: the User may have meant it. Returns what
/// is installed now.
pub fn refresh(
    repo: &Path,
    installed: &Installed,
    home: &Path,
    command: &Path,
) -> Result<Installed, GuardrailsError> {
    let mut installed = installed.clone();
    fs::write(repo.join(GUARDRAILS_FILE), guardrails_file(command))?;
    if installed.command != command {
        if let Some(hook) = &mut installed.hook {
            let new_block = hook_block(command);
            if let Ok(text) = fs::read_to_string(&hook.path)
                && let Some(old) = text.rfind(&hook.text)
            {
                let new_text = hook.text.replace(&hook_block(&installed.command), &new_block);
                let updated = format!(
                    "{}{new_text}{}",
                    &text[..old],
                    &text[old + hook.text.len()..]
                );
                fs::write(&hook.path, updated)?;
                hook.text = new_text;
            }
        }
        installed.command = command.to_owned();
    }
    if let Some(block) = installed.skill_block.clone() {
        let present = fs::read_to_string(&block.path).is_ok_and(|t| t.contains(SKILL_BLOCK_START));
        if !present {
            // A plugin update moves its skills to a new install path: look the skill up again.
            let current = installed
                .skill
                .as_ref()
                .and_then(|wanted| {
                    discover_skills(home, repo)
                        .into_iter()
                        .find(|s| s.name == wanted.name && s.source == wanted.source)
                })
                .map(|s| s.path)
                .unwrap_or(block.path.clone());
            if current.is_file() {
                installed.skill_block = Some(insert_skill_block(&current)?);
            }
        }
    }
    Ok(installed)
}

/// The lines the pre-commit hook gets.
fn hook_block(command: &Path) -> String {
    format!(
        "{HOOK_START}\n{} check || exit $?\n{HOOK_END}\n",
        shell_quote(command)
    )
}

/// Puts `block` into the hook at `hook` right after its `#!` line, so it runs before anything
/// that ends the hook early (`exec`, `exit`); creates the hook if there is none.
fn insert_hook_block(
    hook: &Path,
    block: &str,
    folders: &mut Vec<PathBuf>,
) -> Result<Appended, GuardrailsError> {
    let existing = match fs::read_to_string(hook) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return append(hook, &format!("#!/bin/sh\n{block}"), folders);
        }
        Err(e) => return Err(e.into()),
    };
    let at = match existing.strip_prefix("#!") {
        Some(rest) => rest.find('\n').map_or(existing.len(), |end| end + 3),
        None => 0,
    };
    let (head, tail) = existing.split_at(at);
    let text = if head.is_empty() || head.ends_with('\n') {
        block.to_owned()
    } else {
        format!("\n{block}")
    };
    fs::write(hook, format!("{head}{text}{tail}"))?;
    Ok(Appended {
        path: hook.to_owned(),
        text,
        created: false,
        previous_mode: None,
    })
}

/// Whether `path` lies inside the work tree of the repository at `repo`.
fn inside_work_tree(repo: &Path, path: &Path) -> bool {
    let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
    let root = git_output(repo, &["rev-parse", "--show-toplevel"])
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.to_owned());
    let git_dir = git_output(repo, &["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .map(PathBuf::from);
    let path = canonical(path);
    path.starts_with(canonical(&root))
        && !git_dir.is_some_and(|dir| path.starts_with(canonical(&dir)))
}

/// Whether git tracks `path` in the repository at `repo`.
fn tracked(repo: &Path, path: &Path) -> bool {
    inside_work_tree(repo, path)
        && Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["ls-files", "--error-unmatch", "--"])
            .arg(path)
            .output()
            .is_ok_and(|out| out.status.success())
}

fn git_output(repo: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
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
    if let Some(block) = &installed.skill_block {
        let present =
            fs::read_to_string(&block.path).is_ok_and(|t| t.contains(SKILL_BLOCK_START));
        if !present {
            stale.push(Staleness::SkillBlockMissing);
        }
    }
    if stale.is_empty() {
        Status::Added
    } else {
        Status::OutOfDate(stale)
    }
}

/// Appends the Guardrails block to the skill at `skill`, after a blank line, unless it is
/// already there.
fn insert_skill_block(skill: &Path) -> Result<Appended, GuardrailsError> {
    let current = fs::read_to_string(skill)?;
    if current.contains(SKILL_BLOCK_START) {
        return Ok(Appended {
            path: skill.to_owned(),
            text: String::new(),
            created: false,
            previous_mode: None,
        });
    }
    let separator = if current.is_empty() || current.ends_with("\n\n") {
        ""
    } else if current.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let text = format!("{separator}{}", skill_block());
    fs::write(skill, format!("{current}{text}"))?;
    Ok(Appended {
        path: skill.to_owned(),
        text,
        created: false,
        previous_mode: None,
    })
}

/// Takes the Guardrails block out of a review skill: exactly what was appended when it is
/// still there as appended, otherwise whatever lies between the markers.
fn remove_skill_block(block: &Appended) -> Result<(), GuardrailsError> {
    let Ok(current) = fs::read_to_string(&block.path) else {
        return Ok(());
    };
    if !block.text.is_empty() && current.contains(&block.text) {
        return unappend(block);
    }
    let (Some(start), Some(end)) = (
        current.find(SKILL_BLOCK_START),
        current.find(SKILL_BLOCK_END),
    ) else {
        return Ok(());
    };
    if end < start {
        return Ok(());
    }
    let mut end = end + SKILL_BLOCK_END.len();
    if current[end..].starts_with('\n') {
        end += 1;
    }
    fs::write(&block.path, format!("{}{}", &current[..start], &current[end..]))?;
    Ok(())
}

/// Where a review skill was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkillSource {
    /// `~/.claude/skills`.
    Global,
    /// An installed Claude Code plugin, by name.
    Plugin(String),
    /// The repository's own `.claude/skills`.
    Repository,
}

impl SkillSource {
    pub fn label(&self) -> String {
        match self {
            SkillSource::Global => "global".to_owned(),
            SkillSource::Plugin(name) => format!("plugin {name}"),
            SkillSource::Repository => "this repository".to_owned(),
        }
    }
}

/// A skill the User could pick as their review skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundSkill {
    pub name: String,
    pub source: SkillSource,
    /// Its `SKILL.md`.
    pub path: PathBuf,
}

/// The skills Claude Code would load for the repository at `repo`: the User's global skills
/// under `home`, the skills of installed plugins, and the repository's own (except the
/// Decision Review skill Guardrails write there). Sorted by name.
pub fn discover_skills(home: &Path, repo: &Path) -> Vec<FoundSkill> {
    let claude = home.join(".claude");
    let mut found = Vec::new();
    for path in skill_files(&claude.join("skills")) {
        found.push(found_skill(path, SkillSource::Global));
    }
    for (plugin, install_path) in installed_plugins(&claude.join("plugins/installed_plugins.json")) {
        for path in skill_files(&install_path.join("skills")) {
            found.push(found_skill(path, SkillSource::Plugin(plugin.clone())));
        }
    }
    let ours = repo.join(LOCAL_SKILL_DIR).join("SKILL.md");
    for path in skill_files(&repo.join(".claude/skills")) {
        if path != ours {
            found.push(found_skill(path, SkillSource::Repository));
        }
    }
    found.sort_by(|a, b| (&a.name, a.source.label()).cmp(&(&b.name, b.source.label())));
    found
}

/// The skills whose name or source contains `query`, ignoring case.
pub fn filter_skills<'a>(skills: &'a [FoundSkill], query: &str) -> Vec<&'a FoundSkill> {
    let query = query.trim().to_lowercase();
    skills
        .iter()
        .filter(|s| {
            query.is_empty()
                || s.name.to_lowercase().contains(&query)
                || s.source.label().to_lowercase().contains(&query)
        })
        .collect()
}

fn found_skill(path: PathBuf, source: SkillSource) -> FoundSkill {
    let from_folder = path
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = fs::read_to_string(&path)
        .ok()
        .and_then(|text| frontmatter_name(&text))
        .unwrap_or(from_folder);
    FoundSkill { name, source, path }
}

/// The `name:` of a skill's YAML frontmatter.
fn frontmatter_name(text: &str) -> Option<String> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    lines
        .take_while(|l| l.trim() != "---")
        .find_map(|l| l.strip_prefix("name:"))
        .map(|n| n.trim().trim_matches(['"', '\'']).to_owned())
        .filter(|n| !n.is_empty())
}

/// Every `SKILL.md` below `dir` (skills may be grouped in folders), not following links.
fn skill_files(dir: &Path) -> Vec<PathBuf> {
    const MAX_DEPTH: usize = 4;
    let mut found = Vec::new();
    let mut stack = vec![(dir.to_owned(), 0)];
    while let Some((folder, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth < MAX_DEPTH {
                stack.push((path, depth + 1));
            } else if kind.is_file() && path.file_name().is_some_and(|n| n == "SKILL.md") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// `(plugin name, install path)` of every installed plugin, from Claude Code's registry.
fn installed_plugins(registry: &Path) -> Vec<(String, PathBuf)> {
    let Some(json) = fs::read_to_string(registry)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    else {
        return Vec::new();
    };
    let Some(plugins) = json.get("plugins").and_then(|p| p.as_object()) else {
        return Vec::new();
    };
    plugins
        .iter()
        .flat_map(|(key, installs)| {
            let name = key.split('@').next().unwrap_or(key).to_owned();
            installs
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| i.get("installPath")?.as_str().map(PathBuf::from))
                .map(move |path| (name.clone(), path))
        })
        .collect()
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

/// The app's own Decision Review skill as its `SKILL.md` front matter states it:
/// `(name, description, folder relative to the repository root)`.
pub fn local_skill() -> (&'static str, &'static str, &'static str) {
    let field = |key: &str| {
        LOCAL_SKILL
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .map(str::trim)
            .unwrap_or_default()
    };
    (field("name:"), field("description:"), LOCAL_SKILL_DIR)
}

/// What the Decision Review skill gives an Agent, as Markdown: its `SKILL.md` and the
/// Guardrails file it points to.
pub fn local_skill_text() -> String {
    let skill = LOCAL_SKILL.split("---").nth(2).unwrap_or(LOCAL_SKILL).trim();
    let guide = guardrails_file(Path::new("provenance"));
    let guide = guide.split_once("\n").map_or(guide.as_str(), |(_, rest)| rest);
    format!("**`{LOCAL_SKILL_DIR}/SKILL.md`**\n\n{skill}\n\n**`{GUARDRAILS_FILE}`**\n\n{guide}")
}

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
