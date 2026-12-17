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
    let installed = add(repo.path(), &with_hook(), &[]).unwrap();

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
    let installed = add(repo.path(), &choice, &[]).unwrap();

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

    let installed = add(repo.path(), &with_hook(), &[]).unwrap();
    let text = std::fs::read_to_string(&hook).unwrap();
    assert!(text.starts_with("#!/bin/sh\n"), "{text}");
    assert!(text.ends_with("cargo fmt --check"), "the User's own lines stay: {text}");
    assert!(text.contains(&format!("'{COMMAND}' check")), "{text}");

    remove(repo.path(), &installed, &[]).unwrap();
    assert_eq!(snapshot(repo.path()), before);
}

#[test]
fn remove_leaves_the_repository_byte_for_byte_as_before() {
    let repo = repo();
    let before = snapshot(repo.path());

    let installed = add(repo.path(), &with_hook(), &[]).unwrap();
    assert_ne!(snapshot(repo.path()), before);
    remove(repo.path(), &installed, &[]).unwrap();

    assert_eq!(snapshot(repo.path()), before);
    assert_eq!(status(repo.path(), None), Status::NotAdded);
}

#[test]
fn a_custom_hooks_path_outside_the_repository_is_respected() {
    let repo = repo();
    let hooks = tempfile::tempdir().unwrap();
    git(repo.path(), &["config", "core.hooksPath", hooks.path().to_str().unwrap()]);

    add(repo.path(), &with_hook(), &[]).unwrap();

    assert!(hooks.path().join("pre-commit").exists());
    assert!(!repo.path().join(".git/hooks/pre-commit").exists());
}

#[test]
fn a_hooks_folder_inside_the_work_tree_is_refused_so_nothing_reaches_a_commit() {
    let repo = repo();
    git(repo.path(), &["config", "core.hooksPath", ".husky"]);
    std::fs::create_dir(repo.path().join(".husky")).unwrap();
    std::fs::write(repo.path().join(".husky/pre-commit"), "#!/bin/sh\nnpm test\n").unwrap();
    let before = snapshot(repo.path());

    let err = add(repo.path(), &with_hook(), &[]).unwrap_err();

    assert!(matches!(err, GuardrailsError::HooksInRepository(_)), "{err}");
    assert_eq!(snapshot(repo.path()), before);
    // Without the hook, Guardrails can still be added.
    let choice = Choice { hook: false, ..with_hook() };
    assert!(add(repo.path(), &choice, &[]).is_ok());
}

#[test]
fn a_hook_that_ends_with_exec_still_runs_the_check_first() {
    let repo = repo();
    let hook = repo.path().join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/usr/bin/env bash\nexec pre-commit run\n").unwrap();

    add(repo.path(), &with_hook(), &[]).unwrap();

    let text = std::fs::read_to_string(&hook).unwrap();
    let check = text.find(&format!("'{COMMAND}' check")).expect("check line");
    let exec = text.find("exec pre-commit").expect("the User's exec");
    assert!(check < exec, "{text}");
    assert!(text.starts_with("#!/usr/bin/env bash\n"), "{text}");
}

#[test]
fn add_refuses_a_folder_that_is_not_a_git_checkout_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let before = snapshot(dir.path());

    let err = add(dir.path(), &with_hook(), &[]).unwrap_err();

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

    assert!(add(repo.path(), &with_hook(), &[]).is_err());
    assert_eq!(snapshot(repo.path()), before);
}

#[test]
fn a_deleted_hook_makes_guardrails_out_of_date() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook(), &[]).unwrap();
    std::fs::remove_file(repo.path().join(".git/hooks/pre-commit")).unwrap();

    assert_eq!(
        status(repo.path(), Some(&installed)),
        Status::OutOfDate(vec![Staleness::HookMissing])
    );
}

#[test]
fn an_older_guardrails_file_is_out_of_date_and_refresh_rewrites_it() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook(), &[]).unwrap();
    let file = repo.path().join(GUARDRAILS_FILE);
    std::fs::write(&file, "<!-- provenance-guardrails v0 -->\nold\n").unwrap();

    assert_eq!(
        status(repo.path(), Some(&installed)),
        Status::OutOfDate(vec![Staleness::OldFile])
    );
    let installed = refresh(repo.path(), &installed, home_for_refresh().path(), Path::new(COMMAND)).unwrap();
    assert_eq!(status(repo.path(), Some(&installed)), Status::Added);
}

#[test]
fn a_deleted_guardrails_file_means_guardrails_are_not_added() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook(), &[]).unwrap();
    std::fs::remove_file(repo.path().join(GUARDRAILS_FILE)).unwrap();

    assert_eq!(status(repo.path(), Some(&installed)), Status::NotAdded);
}

#[test]
fn a_hook_that_was_not_executable_is_not_executable_again_after_remove() {
    let repo = repo();
    let hook = repo.path().join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap();
    let before = snapshot(repo.path());

    let installed = add(repo.path(), &with_hook(), &[]).unwrap();
    remove(repo.path(), &installed, &[]).unwrap();

    assert_eq!(snapshot(repo.path()), before);
}

#[test]
fn the_guardrails_file_names_the_apps_check_command_and_the_review_steps() {
    let repo = repo();
    let installed = add(repo.path(), &with_hook(), &[]).unwrap();
    let guide = std::fs::read_to_string(repo.path().join(GUARDRAILS_FILE)).unwrap();

    assert!(guide.contains(&format!("'{COMMAND}' check --base")), "{guide}");
    assert!(guide.contains("--json"), "{guide}");
    assert!(guide.contains("governed"), "{guide}");
    assert!(guide.contains("review"), "{guide}");

    // A refresh keeps naming the same command.
    std::fs::write(repo.path().join(GUARDRAILS_FILE), "<!-- provenance-guardrails v0 -->\n").unwrap();
    refresh(repo.path(), &installed, home_for_refresh().path(), Path::new(COMMAND)).unwrap();
    let guide = std::fs::read_to_string(repo.path().join(GUARDRAILS_FILE)).unwrap();
    assert!(guide.contains(&format!("'{COMMAND}' check --base")), "{guide}");
}

// --- The User's own review skill (ticket 08) ---

const REVIEW_SKILL: &str = "---\nname: code-review\ndescription: Review code.\n---\n\nReview it.\n";

/// A home folder with a global skill, an installed plugin's skill (and an older cached
/// version of it that is not installed), as Claude Code lays them out.
fn home_with_skills() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let claude = home.path().join(".claude");
    let write = |rel: &str, text: &str| {
        let path = claude.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("skills/code-review/SKILL.md", REVIEW_SKILL);
    let plugin = claude.join("plugins/cache/market/reviewer/2.0.0");
    write(
        "plugins/cache/market/reviewer/2.0.0/skills/engineering/pr-review/SKILL.md",
        "---\nname: pr-review\ndescription: Review a PR.\n---\n",
    );
    write(
        "plugins/cache/market/reviewer/1.0.0/skills/old-review/SKILL.md",
        "---\nname: old-review\ndescription: Old.\n---\n",
    );
    write(
        "plugins/installed_plugins.json",
        &serde_json::json!({
            "version": 2,
            "plugins": { "reviewer@market": [{ "installPath": plugin }] }
        })
        .to_string(),
    );
    home
}

fn with_skill(skill: &Path) -> Choice {
    Choice {
        skill: SkillChoice::Skill(FoundSkill {
            name: "code-review".into(),
            source: SkillSource::Global,
            path: skill.to_owned(),
        }),
        ..with_hook()
    }
}

/// A home folder with no skills, for refreshes that need none.
fn home_for_refresh() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn discovery_lists_global_installed_plugin_and_repository_skills_with_where_they_come_from() {
    let home = home_with_skills();
    let repo = repo();
    let local = repo.path().join(".claude/skills/team-review/SKILL.md");
    std::fs::create_dir_all(local.parent().unwrap()).unwrap();
    std::fs::write(&local, "---\nname: team-review\ndescription: Ours.\n---\n").unwrap();

    let found: Vec<(String, SkillSource)> = discover_skills(home.path(), repo.path())
        .into_iter()
        .map(|s| (s.name, s.source))
        .collect();

    assert!(found.contains(&("code-review".into(), SkillSource::Global)), "{found:?}");
    assert!(found.contains(&("pr-review".into(), SkillSource::Plugin("reviewer".into()))), "{found:?}");
    assert!(found.contains(&("team-review".into(), SkillSource::Repository)), "{found:?}");
    assert!(!found.iter().any(|(n, _)| n == "old-review"), "not installed: {found:?}");
}

#[test]
fn filtering_skills_matches_name_or_source_ignoring_case() {
    let home = home_with_skills();
    let repo = repo();
    let skills = discover_skills(home.path(), repo.path());

    let names = |query: &str| -> Vec<String> {
        filter_skills(&skills, query).into_iter().map(|s| s.name.clone()).collect()
    };
    assert_eq!(names("PR-"), vec!["pr-review".to_owned()]);
    assert_eq!(names("reviewer"), vec!["pr-review".to_owned()]);
    assert_eq!(names("").len(), skills.len());
}

#[test]
fn choosing_a_skill_appends_a_marked_block_that_only_acts_where_guardrails_are() {
    let home = home_with_skills();
    let repo = repo();
    let skill = home.path().join(".claude/skills/code-review/SKILL.md");

    let installed = add(repo.path(), &with_skill(&skill), &[]).unwrap();

    let text = std::fs::read_to_string(&skill).unwrap();
    assert!(text.starts_with(REVIEW_SKILL), "the skill's own text is untouched: {text}");
    assert!(text.contains(SKILL_BLOCK_START) && text.contains(SKILL_BLOCK_END), "{text}");
    assert!(text.contains(GUARDRAILS_FILE), "{text}");
    assert!(text.contains("Otherwise"), "does nothing elsewhere: {text}");
    assert!(!repo.path().join(".claude/skills/decision-review").exists());
    assert_eq!(status(repo.path(), Some(&installed)), Status::Added);
}

#[test]
fn remove_strips_the_block_leaving_the_skill_byte_for_byte_as_before() {
    let home = home_with_skills();
    let repo = repo();
    let skill = home.path().join(".claude/skills/code-review/SKILL.md");
    let before_home = snapshot(home.path());
    let before_repo = snapshot(repo.path());

    let installed = add(repo.path(), &with_skill(&skill), &[]).unwrap();
    remove(repo.path(), &installed, &[]).unwrap();

    assert_eq!(snapshot(home.path()), before_home);
    assert_eq!(snapshot(repo.path()), before_repo);
}

#[test]
fn a_skill_shared_by_two_repositories_keeps_its_block_until_the_last_one_is_removed() {
    let home = home_with_skills();
    let (one, two) = (repo(), repo());
    let skill = home.path().join(".claude/skills/code-review/SKILL.md");
    let before = std::fs::read(&skill).unwrap();

    let first = add(one.path(), &with_skill(&skill), &[]).unwrap();
    let second = add(two.path(), &with_skill(&skill), std::slice::from_ref(&first)).unwrap();
    let text = std::fs::read_to_string(&skill).unwrap();
    assert_eq!(text.matches(SKILL_BLOCK_START).count(), 1, "one block: {text}");

    remove(one.path(), &first, std::slice::from_ref(&second)).unwrap();
    assert!(std::fs::read_to_string(&skill).unwrap().contains(SKILL_BLOCK_START));
    remove(two.path(), &second, &[]).unwrap();
    assert_eq!(std::fs::read(&skill).unwrap(), before);
}

#[test]
fn a_block_removed_by_a_plugin_update_is_out_of_date_and_refresh_puts_it_back_but_not_the_hook() {
    let home = home_with_skills();
    let repo = repo();
    let skill = home.path().join(".claude/skills/code-review/SKILL.md");
    let installed = add(repo.path(), &with_skill(&skill), &[]).unwrap();
    std::fs::write(&skill, REVIEW_SKILL).unwrap();
    std::fs::remove_file(repo.path().join(".git/hooks/pre-commit")).unwrap();

    assert_eq!(
        status(repo.path(), Some(&installed)),
        Status::OutOfDate(vec![Staleness::HookMissing, Staleness::SkillBlockMissing])
    );
    let installed = refresh(repo.path(), &installed, home.path(), Path::new(COMMAND)).unwrap();

    assert!(std::fs::read_to_string(&skill).unwrap().contains(SKILL_BLOCK_START));
    assert!(!repo.path().join(".git/hooks/pre-commit").exists(), "a removed hook stays removed");
    assert_eq!(
        status(repo.path(), Some(&installed)),
        Status::OutOfDate(vec![Staleness::HookMissing])
    );
}

// --- Review findings ---

#[test]
fn a_failed_add_never_takes_out_a_skill_block_another_repository_uses() {
    use std::os::unix::fs::PermissionsExt;
    let home = home_with_skills();
    let (one, two) = (repo(), repo());
    let skill = home.path().join(".claude/skills/code-review/SKILL.md");
    let first = add(one.path(), &with_skill(&skill), &[]).unwrap();
    // The second repository's hooks folder cannot be written: its Add fails on the hook.
    let hooks = two.path().join(".git/hooks");
    std::fs::set_permissions(&hooks, std::fs::Permissions::from_mode(0o555)).unwrap();

    let result = add(two.path(), &with_skill(&skill), std::slice::from_ref(&first));
    std::fs::set_permissions(&hooks, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert!(result.is_err());
    assert!(std::fs::read_to_string(&skill).unwrap().contains(SKILL_BLOCK_START));
    assert_eq!(status(one.path(), Some(&first)), Status::Added);
}

#[test]
fn a_review_skill_git_tracks_is_refused() {
    let repo = repo();
    let skill = repo.path().join(".claude/skills/team-review/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(&skill, REVIEW_SKILL).unwrap();
    git(repo.path(), &["add", ".claude"]);
    let before = snapshot(repo.path());

    let err = add(repo.path(), &with_skill(&skill), &[]).unwrap_err();

    assert!(matches!(err, GuardrailsError::SkillTracked(_)), "{err}");
    assert_eq!(snapshot(repo.path()), before);
}

#[test]
fn after_the_app_moves_refresh_points_the_hook_and_file_at_its_new_place() {
    let repo = repo();
    let before = snapshot(repo.path());
    let installed = add(repo.path(), &with_hook(), &[]).unwrap();
    let moved = Path::new("/opt/apps/Provenance.app/Contents/MacOS/provenance-fe");

    let installed = refresh(repo.path(), &installed, home_for_refresh().path(), moved).unwrap();

    let hook = std::fs::read_to_string(repo.path().join(".git/hooks/pre-commit")).unwrap();
    assert!(hook.contains(&format!("'{}' check", moved.display())), "{hook}");
    assert!(!hook.contains(COMMAND), "{hook}");
    let guide = std::fs::read_to_string(repo.path().join(GUARDRAILS_FILE)).unwrap();
    assert!(guide.contains(&format!("'{}' check", moved.display())), "{guide}");
    assert_eq!(installed.command, moved);
    remove(repo.path(), &installed, &[]).unwrap();
    assert_eq!(snapshot(repo.path()), before);
}

#[test]
fn after_a_plugin_update_refresh_finds_the_skill_at_its_new_install_path() {
    let home = home_with_skills();
    let repo = repo();
    let claude = home.path().join(".claude");
    let old = claude.join("plugins/cache/market/reviewer/2.0.0/skills/engineering/pr-review/SKILL.md");
    let choice = Choice {
        skill: SkillChoice::Skill(FoundSkill {
            name: "pr-review".into(),
            source: SkillSource::Plugin("reviewer".into()),
            path: old.clone(),
        }),
        ..with_hook()
    };
    let installed = add(repo.path(), &choice, &[]).unwrap();

    // The plugin updates: a new version folder without the block, and the registry moves.
    let new_root = claude.join("plugins/cache/market/reviewer/3.0.0");
    let new = new_root.join("skills/engineering/pr-review/SKILL.md");
    std::fs::create_dir_all(new.parent().unwrap()).unwrap();
    std::fs::write(&new, "---\nname: pr-review\ndescription: Review a PR.\n---\n").unwrap();
    std::fs::write(
        claude.join("plugins/installed_plugins.json"),
        serde_json::json!({ "version": 2, "plugins": { "reviewer@market": [{ "installPath": new_root }] } })
            .to_string(),
    )
    .unwrap();
    std::fs::write(&old, "---\nname: pr-review\n---\n").unwrap();
    assert_eq!(
        status(repo.path(), Some(&installed)),
        Status::OutOfDate(vec![Staleness::SkillBlockMissing])
    );

    let installed = refresh(repo.path(), &installed, home.path(), Path::new(COMMAND)).unwrap();

    assert!(std::fs::read_to_string(&new).unwrap().contains(SKILL_BLOCK_START));
    assert_eq!(status(repo.path(), Some(&installed)), Status::Added);
}
