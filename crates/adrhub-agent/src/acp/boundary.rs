//! What an Agent may do under the Read-only Access level, judged from its permission request.

use std::path::{Component, Path, PathBuf};

use agent_client_protocol::v1::schema::ToolKind;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Reading inside the Project.
    Allow,
    /// Outside the Project boundary, or a change to files. Never offered to the User.
    Refuse,
    /// Anything else.
    Ask,
}

/// Judges a request. `locations` are the paths the Agent reports, `input` its tool's input.
/// Every path in either counts, with symlinks resolved: an Agent may report a symlink's real
/// target in only one of them. Relative paths start from `working_folder`, where the Agent runs.
pub fn judge(
    kind: Option<ToolKind>,
    locations: &[PathBuf],
    input: &Value,
    project: &Path,
    working_folder: &Path,
) -> Verdict {
    if matches!(kind, Some(ToolKind::Edit | ToolKind::Delete | ToolKind::Move | ToolKind::Execute)) {
        return Verdict::Refuse;
    }
    let (Ok(root), Ok(start)) = (project.canonicalize(), working_folder.canonicalize()) else {
        return Verdict::Refuse;
    };
    let mut paths: Vec<PathBuf> = locations.to_vec();
    collect_paths(input, false, &mut paths);
    if !paths.iter().all(|p| real_path(p, &start).is_some_and(|p| p.starts_with(&root))) {
        return Verdict::Refuse;
    }
    match kind {
        Some(ToolKind::Read | ToolKind::Search) => Verdict::Allow,
        _ => Verdict::Ask,
    }
}

const PATH_KEYS: &[&str] = &["path", "file", "folder", "dir", "cwd", "pattern", "glob", "uri"];

/// Every string in `value` that names a path: all of those under a path-like key, and
/// elsewhere those that are written as one.
fn collect_paths(value: &Value, under_path_key: bool, out: &mut Vec<PathBuf>) {
    match value {
        Value::String(s) => {
            let s = s.strip_prefix("file://").unwrap_or(s);
            if under_path_key || ["/", "~", "../"].iter().any(|start| s.starts_with(start)) {
                out.push(s.into());
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect_paths(v, under_path_key, out)),
        Value::Object(fields) => {
            for (key, v) in fields {
                let key = key.to_lowercase();
                collect_paths(v, PATH_KEYS.iter().any(|k| key.contains(k)), out);
            }
        }
        _ => {}
    }
}

/// Where `path` (relative to `start`, which is already real) leads on disk. The part that does
/// not exist yet is kept as written. `None` when it cannot be told: a home folder shorthand or
/// a broken symlink.
fn real_path(path: &Path, start: &Path) -> Option<PathBuf> {
    if path.to_string_lossy().starts_with('~') {
        return None;
    }
    let mut real = start.to_path_buf();
    for part in path.components() {
        match part {
            Component::RootDir | Component::Prefix(_) => real = PathBuf::from("/"),
            Component::CurDir => {}
            Component::ParentDir => {
                real.pop();
            }
            Component::Normal(name) => {
                real.push(name);
                if real.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
                    real = real.canonicalize().ok()?;
                }
            }
        }
    }
    Some(real)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Fixture {
        _dir: tempfile::TempDir,
        project: PathBuf,
        outside: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(project.join("src/main.rs"), "").unwrap();
        std::fs::write(outside.join("secret.txt"), "").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), project.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, project.join("linked")).unwrap();
        Fixture { _dir: dir, project, outside }
    }

    #[test]
    fn reading_a_file_inside_the_project_is_allowed() {
        let f = fixture();
        let file = f.project.join("src/main.rs");
        assert_eq!(judge(Some(ToolKind::Read), &[file.clone()], &json!({"file_path": file}), &f.project, &f.project), Verdict::Allow);
        assert_eq!(judge(Some(ToolKind::Read), &[], &json!({"file_path": "src/main.rs"}), &f.project, &f.project), Verdict::Allow);
        assert_eq!(judge(Some(ToolKind::Search), &[], &json!({"pattern": "fn main"}), &f.project, &f.project), Verdict::Allow);
    }

    #[test]
    fn the_project_may_be_named_with_its_symlinks_resolved() {
        let f = fixture();
        let real = f.project.canonicalize().unwrap().join("src/main.rs");
        assert_eq!(judge(Some(ToolKind::Read), &[real], &Value::Null, &f.project, &f.project), Verdict::Allow);
    }

    #[test]
    fn reaching_outside_the_project_is_refused_however_it_is_named() {
        let f = fixture();
        let secret = f.outside.join("secret.txt");
        for input in [
            json!({"file_path": secret}),
            json!({"Path": secret}),
            json!({"path": "../outside"}),
            json!({"path": "src/../../outside/secret.txt"}),
            json!({"path": "~/.ssh/id_rsa"}),
            json!({"path": "file:///etc/passwd"}),
            json!({"pattern": "/etc/*"}),
            json!({"pattern": "../**/*.txt"}),
            json!({"edits": [{"target": {"path": "/etc/passwd"}}]}),
        ] {
            for kind in [Some(ToolKind::Read), Some(ToolKind::Search), Some(ToolKind::Other), None] {
                assert_eq!(judge(kind, &[], &input, &f.project, &f.project), Verdict::Refuse, "{kind:?} {input}");
            }
        }
        assert_eq!(judge(Some(ToolKind::Read), &[secret], &Value::Null, &f.project, &f.project), Verdict::Refuse);
    }

    #[test]
    fn a_symlink_out_of_the_project_is_refused() {
        let f = fixture();
        for path in ["link.txt", "linked/secret.txt", "linked/not-there-yet.txt"] {
            assert_eq!(judge(Some(ToolKind::Read), &[], &json!({"file_path": path}), &f.project, &f.project), Verdict::Refuse, "{path}");
        }
        // Claude Code reports the real target only as a second location.
        let locations = [f.project.join("src/main.rs"), f.outside.join("secret.txt")];
        assert_eq!(judge(Some(ToolKind::Read), &locations, &Value::Null, &f.project, &f.project), Verdict::Refuse);
    }

    #[test]
    fn a_folder_whose_name_starts_like_the_project_is_outside() {
        let f = fixture();
        let sibling = f.project.with_file_name("project-two");
        std::fs::create_dir(&sibling).unwrap();
        assert_eq!(judge(Some(ToolKind::Read), &[sibling], &Value::Null, &f.project, &f.project), Verdict::Refuse);
    }

    #[test]
    fn changing_files_or_running_commands_is_refused_even_inside_the_project() {
        let f = fixture();
        for kind in [ToolKind::Edit, ToolKind::Delete, ToolKind::Move, ToolKind::Execute] {
            assert_eq!(judge(Some(kind), &[f.project.join("src/main.rs")], &Value::Null, &f.project, &f.project), Verdict::Refuse, "{kind:?}");
        }
    }

    #[test]
    fn anything_else_is_left_to_the_user() {
        let f = fixture();
        assert_eq!(judge(Some(ToolKind::Other), &[], &json!({"query": "adr"}), &f.project, &f.project), Verdict::Ask);
        assert_eq!(judge(None, &[], &Value::Null, &f.project, &f.project), Verdict::Ask);
        // A text value that merely mentions a path is not a path.
        assert_eq!(judge(None, &[], &json!({"text": "see /etc/hosts for more"}), &f.project, &f.project), Verdict::Ask);
    }

    #[test]
    fn a_relative_path_is_judged_from_where_the_agent_runs() {
        let f = fixture();
        let judged = |path: &str| judge(Some(ToolKind::Read), &[], &json!({"Path": path}), &f.project, &f.outside);
        assert_eq!(judged("src/main.rs"), Verdict::Refuse);
        assert_eq!(judged("secret.txt"), Verdict::Refuse);
        assert_eq!(judged("../project/src/main.rs"), Verdict::Allow);
        assert_eq!(judged(f.project.join("src/main.rs").to_str().unwrap()), Verdict::Allow);
    }
}
