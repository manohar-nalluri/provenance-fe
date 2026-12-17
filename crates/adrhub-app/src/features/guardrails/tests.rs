//! Guardrails on temporary repositories (Guardrails ticket 06): Add, Remove and Status, seen
//! only through the files they leave and what Status reports.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use super::*;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    std::fs::write(dir.path().join("README.md"), "hi\n").unwrap();
    dir
}

const COMMAND: &str = "/Applications/Provenance.app/Contents/MacOS/provenance-fe";

fn with_hook() -> Choice {
    Choice {
        hook: true,
        skill: SkillChoice::None,
        command: PathBuf::from(COMMAND),
    }
}

/// Every file under `dir` (including `.git`) with its bytes and whether it is executable.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, bool)> {
    use std::os::unix::fs::PermissionsExt;
    let mut files = BTreeMap::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let meta = std::fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                // An empty folder counts too, so leftovers are seen.
                files.insert(path.strip_prefix(dir).unwrap().to_owned(), (b"<dir>".to_vec(), false));
                stack.push(path);
            } else {
                let exec = meta.permissions().mode() & 0o111 != 0;
                files.insert(
                    path.strip_prefix(dir).unwrap().to_owned(),
                    (std::fs::read(&path).unwrap(), exec),
                );
            }
        }
    }
    files
}

#[test]
fn a_repository_without_guardrails_is_not_added() {
    let repo = repo();
    assert_eq!(status(repo.path(), None), Status::NotAdded);
}

#[test]
fn add_writes_the_guardrails_file_hook_and_skill_and_git_status_shows_none_of_them() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook()).unwrap();

    assert_eq!(status(repo.path(), Some(&installed)), Status::Added);
    let guide = std::fs::read_to_string(repo.path().join(GUARDRAILS_FILE)).unwrap();
    assert!(guide.contains("adrhub check") || guide.contains(" check --base"), "{guide}");
    let skill = repo.path().join(".claude/skills/decision-review/SKILL.md");
    assert!(std::fs::read_to_string(skill).unwrap().contains(GUARDRAILS_FILE));
    let hook = repo.path().join(".git/hooks/pre-commit");
    let hook_text = std::fs::read_to_string(&hook).unwrap();
    assert!(hook_text.starts_with("#!/bin/sh"), "{hook_text}");
    assert!(hook_text.contains(&format!("'{COMMAND}' check")), "{hook_text}");
    use std::os::unix::fs::PermissionsExt;
    assert!(std::fs::metadata(&hook).unwrap().permissions().mode() & 0o111 != 0);

    // Only the README the test wrote is untracked; nothing Add wrote shows up.
    assert_eq!(git(repo.path(), &["status", "--porcelain", "--untracked-files=all"]), "?? README.md");
}

#[test]
fn without_the_hook_no_hook_is_written() {
    let repo = repo();
    let choice = Choice { hook: false, ..with_hook() };
    let installed = add(repo.path(), &choice).unwrap();

    assert!(!repo.path().join(".git/hooks/pre-commit").exists());
    assert_eq!(status(repo.path(), Some(&installed)), Status::Added);
}

#[test]
fn an_existing_pre_commit_hook_keeps_working_and_comes_back_unchanged_after_remove() {
    use std::os::unix::fs::PermissionsExt;
    let repo = repo();
    let hook = repo.path().join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\ncargo fmt --check").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let before = snapshot(repo.path());

    let installed = add(repo.path(), &with_hook()).unwrap();
    let text = std::fs::read_to_string(&hook).unwrap();
    assert!(text.starts_with("#!/bin/sh\ncargo fmt --check\n"), "{text}");
    assert!(text.contains(&format!("'{COMMAND}' check")), "{text}");

    remove(repo.path(), &installed).unwrap();
    assert_eq!(snapshot(repo.path()), before);
}

#[test]
fn remove_leaves_the_repository_byte_for_byte_as_before() {
    let repo = repo();
    let before = snapshot(repo.path());

    let installed = add(repo.path(), &with_hook()).unwrap();
    assert_ne!(snapshot(repo.path()), before);
    remove(repo.path(), &installed).unwrap();

    assert_eq!(snapshot(repo.path()), before);
    assert_eq!(status(repo.path(), None), Status::NotAdded);
}

#[test]
fn a_custom_hooks_path_is_respected() {
    let repo = repo();
    git(repo.path(), &["config", "core.hooksPath", ".githooks"]);
    std::fs::create_dir(repo.path().join(".githooks")).unwrap();

    add(repo.path(), &with_hook()).unwrap();

    assert!(repo.path().join(".githooks/pre-commit").exists());
    assert!(!repo.path().join(".git/hooks/pre-commit").exists());
}

#[test]
fn add_refuses_a_folder_that_is_not_a_git_checkout_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let before = snapshot(dir.path());

    let err = add(dir.path(), &with_hook()).unwrap_err();

    assert!(matches!(err, GuardrailsError::NotAGitCheckout(_)), "{err}");
    assert_eq!(snapshot(dir.path()), before);
}

#[test]
fn add_refuses_to_overwrite_a_decision_review_skill_it_did_not_write() {
    let repo = repo();
    let skill = repo.path().join(".claude/skills/decision-review");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "mine").unwrap();
    let before = snapshot(repo.path());

    assert!(add(repo.path(), &with_hook()).is_err());
    assert_eq!(snapshot(repo.path()), before);
}

#[test]
fn a_deleted_hook_makes_guardrails_out_of_date() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook()).unwrap();
    std::fs::remove_file(repo.path().join(".git/hooks/pre-commit")).unwrap();

    assert_eq!(
        status(repo.path(), Some(&installed)),
        Status::OutOfDate(vec![Staleness::HookMissing])
    );
}

#[test]
fn an_older_guardrails_file_is_out_of_date_and_refresh_rewrites_it() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook()).unwrap();
    let file = repo.path().join(GUARDRAILS_FILE);
    std::fs::write(&file, "<!-- provenance-guardrails v0 -->\nold\n").unwrap();

    assert_eq!(
        status(repo.path(), Some(&installed)),
        Status::OutOfDate(vec![Staleness::OldFile])
    );
    refresh(repo.path(), &installed).unwrap();
    assert_eq!(status(repo.path(), Some(&installed)), Status::Added);
}

#[test]
fn a_deleted_guardrails_file_means_guardrails_are_not_added() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook()).unwrap();
    std::fs::remove_file(repo.path().join(GUARDRAILS_FILE)).unwrap();

    assert_eq!(status(repo.path(), Some(&installed)), Status::NotAdded);
}

#[test]
fn a_hook_that_was_not_executable_is_not_executable_again_after_remove() {
    let repo = repo();
    let hook = repo.path().join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap();
    let before = snapshot(repo.path());

    let installed = add(repo.path(), &with_hook()).unwrap();
    remove(repo.path(), &installed).unwrap();

    assert_eq!(snapshot(repo.path()), before);
}

#[test]
fn the_guardrails_file_names_the_apps_check_command_and_the_review_steps() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook()).unwrap();
    let guide = std::fs::read_to_string(repo.path().join(GUARDRAILS_FILE)).unwrap();

    assert!(guide.contains(&format!("'{COMMAND}' check --base")), "{guide}");
    assert!(guide.contains("--json"), "{guide}");
    assert!(guide.contains("governed"), "{guide}");
    assert!(guide.contains("review"), "{guide}");

    // A refresh keeps naming the same command.
    std::fs::write(repo.path().join(GUARDRAILS_FILE), "<!-- provenance-guardrails v0 -->\n").unwrap();
    refresh(repo.path(), &installed).unwrap();
    let guide = std::fs::read_to_string(repo.path().join(GUARDRAILS_FILE)).unwrap();
    assert!(guide.contains(&format!("'{COMMAND}' check --base")), "{guide}");
}
