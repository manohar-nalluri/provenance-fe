//! `adrhub check`: the Citation Check (Guardrails). Reads a change from git and the Project's
//! Decision Records from the Local DB, refuses a change that loses a Citation, and runs the
//! Rule Checks of the records that govern the changed files (ADR 0010).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::LazyLock,
};

use regex::Regex;
use tokio::process::Command;

use crate::{
    config::Backend,
    db::{Db, DbError},
    project,
    rule_check::{self, CheckStatus},
    store::{self, AdrDoc, Status},
};

/// What to check.
#[derive(Debug, Clone)]
pub struct Options {
    pub backend: Backend,
    /// Check everything since this commit (committed and not). `None` checks what is staged.
    pub base: Option<String>,
    /// Overrides git's global config file (tests).
    pub git_global_config: Option<PathBuf>,
    /// Print the report as JSON, for an Agent to parse.
    pub json: bool,
}

/// One thing the check found, at a line of the change.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Finding {
    pub file: String,
    pub line: usize,
    pub adr_id: String,
    pub message: String,
}

/// What the check found. Failures fail the check; warnings (Pending Rule Checks) do not.
#[derive(Debug, Default)]
pub struct Report {
    pub failures: Vec<Finding>,
    pub warnings: Vec<Finding>,
    /// The Pending and Accepted records that govern the change: the latest record of every
    /// chain that Affects a changed file or is cited on a changed line. Decision Review loads
    /// only these; none means there is nothing for it to read.
    pub governed: Vec<String>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }
}

/// Why the check could not run at all (as opposed to failing).
#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("Provenance isn't running; start it from the menu bar. ({0})")]
    LocalDbDown(String),
    #[error("{0}")]
    Repo(String),
    #[error(
        "Project `{0}` is not linked in Provenance. Open the app and import this repository."
    )]
    NotLinked(String),
    #[error("git failed: {0}")]
    Git(String),
}

impl From<DbError> for CheckError {
    fn from(e: DbError) -> Self {
        CheckError::LocalDbDown(e.to_string())
    }
}

/// Runs the Citation Check on the repo containing `dir`.
pub async fn run(dir: &Path, options: &Options) -> Result<Report, CheckError> {
    let git_config = options.git_global_config.as_deref();
    let (root, identifier) = project::read_project(dir, git_config)
        .await
        .map_err(|e| CheckError::Repo(e.to_string()))?;
    let db = open_existing(&options.backend).await?;
    let project = store::find_project(&db, &identifier)
        .await?
        .ok_or_else(|| CheckError::NotLinked(identifier.clone()))?;
    let records: BTreeMap<String, AdrDoc> = store::all_adrs(&db, project.id)
        .await?
        .into_iter()
        .map(|a| (a.adr_id.clone(), a))
        .collect();

    let diff = git_diff(&root, options.base.as_deref(), git_config).await?;
    let changes = parse_diff(&diff);
    let mut report = citation_check(&changes, &records);
    report.governed = governed(&changes, &records);
    for (file, lines) in &changes.added_lines {
        let source = match &options.base {
            // Since a base: the working tree, as `git diff <base>` compares it.
            Some(_) => tokio::fs::read_to_string(root.join(file)).await.ok(),
            None => staged(&root, file, git_config).await?,
        };
        if let Some(source) = source {
            run_rule_checks(file, &source, lines, &records, &mut report);
        }
    }
    Ok(report)
}

/// The staged content of `file`, or `None` if it has none as text: a submodule (whose entry is
/// a commit, not a file), a binary, or anything else `git show` cannot print.
async fn staged(
    root: &Path,
    file: &str,
    git_global_config: Option<&Path>,
) -> Result<Option<String>, CheckError> {
    Ok(git(root, &["show", &format!(":{file}")], git_global_config)
        .await
        .ok()
        .and_then(|out| String::from_utf8(out).ok()))
}

/// Runs the Rule Checks of the latest Pending or Accepted records that Affect `file`, reporting
/// only matches on `lines` (the ones the change adds): code the change does not touch is not
/// its problem. Accepted checks fail; Pending checks warn.
fn run_rule_checks(
    file: &str,
    source: &str,
    lines: &BTreeSet<usize>,
    records: &BTreeMap<String, AdrDoc>,
    report: &mut Report,
) {
    let governing = records.values().filter(|r| {
        matches!(r.status, Status::Pending | Status::Accepted)
            && r.superseded_by.is_none()
            && affects(r, file)
    });
    for record in governing {
        for check in &record.rule_checks {
            let rule = usize::try_from(check.rule)
                .ok()
                .and_then(|n| record.rules.get(n.checked_sub(1)?))
                .map_or("", String::as_str);
            for hit in rule_check::find(check, file, source) {
                if !(hit.first_line..=hit.last_line).any(|l| lines.contains(&l)) {
                    continue;
                }
                let finding = Finding {
                    file: file.to_owned(),
                    line: hit.first_line,
                    adr_id: record.adr_id.clone(),
                    message: format!(
                        "breaks Rule {} of {} (\"{rule}\"): {} Found `{}`.",
                        check.rule, record.adr_id, check.message, hit.text
                    ),
                };
                match check.status {
                    CheckStatus::Accepted => report.failures.push(finding),
                    CheckStatus::Pending => report.warnings.push(finding),
                }
            }
        }
    }
}

/// Opens the Local DB without creating it: a missing file means the app has never run here.
async fn open_existing(backend: &Backend) -> Result<Db, CheckError> {
    if let Backend::File(path) = backend
        && !path.exists()
    {
        return Err(CheckError::LocalDbDown(format!(
            "no Local DB at {}",
            path.display()
        )));
    }
    Ok(Db::open(backend).await?)
}

async fn git_diff(
    root: &Path,
    base: Option<&str>,
    git_global_config: Option<&Path>,
) -> Result<String, CheckError> {
    // Paths as written (not octal escapes); git still quotes names with quotes or tabs.
    let mut args = vec![
        "-c",
        "core.quotePath=false",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-renames",
        "-U0",
    ];
    args.push(base.unwrap_or("--cached"));
    let out = git(root, &args, git_global_config).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Runs git in `root` and returns its output; fails if git does.
async fn git(
    root: &Path,
    args: &[&str],
    git_global_config: Option<&Path>,
) -> Result<Vec<u8>, CheckError> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(root).args(args).stdin(Stdio::null());
    if let Some(global) = git_global_config {
        cmd.env("GIT_CONFIG_GLOBAL", global)
            .env("GIT_CONFIG_NOSYSTEM", "1");
    }
    let out = cmd
        .output()
        .await
        .map_err(|e| CheckError::Git(e.to_string()))?;
    if !out.status.success() {
        return Err(CheckError::Git(
            String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        ));
    }
    Ok(out.stdout)
}

/// A Citation on a removed or added line of the change.
#[derive(Debug, Clone)]
struct CitedLine {
    file: String,
    /// Line number in the old file (removed) or the new file (added).
    line: usize,
    adr_id: String,
}

#[derive(Debug, Default)]
struct Changes {
    removed: Vec<CitedLine>,
    added: Vec<CitedLine>,
    /// Every line the change adds, by file (new line numbers), for Rule Checks.
    added_lines: BTreeMap<String, BTreeSet<usize>>,
    /// Every file the change touches, by its old and its new path.
    files: BTreeSet<String>,
}

/// Reads the Citations a `git diff -U0 --no-renames` removes and adds, and the lines it adds.
fn parse_diff(diff: &str) -> Changes {
    let mut changes = Changes::default();
    let (mut old_file, mut new_file) = (String::new(), String::new());
    let (mut old_line, mut new_line) = (0usize, 0usize);
    // `--- ` and `+++ ` name files only in a file's header, before its first hunk; inside a
    // hunk they are a removed `-- ` or added `++ ` line (an SQL comment, say).
    let mut in_header = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            in_header = true;
            continue;
        }
        if in_header {
            if let Some(path) = line.strip_prefix("--- ") {
                old_file = diff_path(path);
                changes.files.insert(old_file.clone());
            } else if let Some(path) = line.strip_prefix("+++ ") {
                new_file = diff_path(path);
                changes.files.insert(new_file.clone());
            } else if let Some(hunk) = line.strip_prefix("@@ ") {
                in_header = false;
                (old_line, new_line) = hunk_starts(hunk);
            }
            continue;
        }
        if let Some(hunk) = line.strip_prefix("@@ ") {
            (old_line, new_line) = hunk_starts(hunk);
        } else if let Some(text) = line.strip_prefix('-') {
            for adr_id in citations(text) {
                changes.removed.push(CitedLine {
                    file: old_file.clone(),
                    line: old_line,
                    adr_id,
                });
            }
            old_line += 1;
        } else if let Some(text) = line.strip_prefix('+') {
            for adr_id in citations(text) {
                changes.added.push(CitedLine {
                    file: new_file.clone(),
                    line: new_line,
                    adr_id,
                });
            }
            changes
                .added_lines
                .entry(new_file.clone())
                .or_default()
                .insert(new_line);
            new_line += 1;
        }
    }
    changes
}

/// `a/src/x.rs` → `src/x.rs`; `/dev/null` stays as it is.
fn diff_path(raw: &str) -> String {
    let raw = unquote(raw.trim_end());
    let raw = raw.as_str();
    raw.strip_prefix("a/")
        .or_else(|| raw.strip_prefix("b/"))
        .unwrap_or(raw)
        .to_owned()
}

/// A path as git prints it, without the C-style quotes git puts around unusual names
/// (`"b/a \"b\".rs"`, octal escapes for bytes when `core.quotePath` is on).
fn unquote(raw: &str) -> String {
    let Some(inner) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
        return raw.to_owned();
    };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut chars = inner.bytes().peekable();
    while let Some(b) = chars.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        match chars.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(b'r') => bytes.push(b'\r'),
            Some(d @ b'0'..=b'7') => {
                let mut value = u32::from(d - b'0');
                for _ in 0..2 {
                    match chars.peek() {
                        Some(&o @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(o - b'0');
                            chars.next();
                        }
                        _ => break,
                    }
                }
                bytes.push(u8::try_from(value).unwrap_or(b'?'));
            }
            Some(other) => bytes.push(other),
            None => bytes.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The first old and new line numbers of a hunk header `-a,b +c,d @@`.
fn hunk_starts(hunk: &str) -> (usize, usize) {
    let mut parts = hunk.split_whitespace();
    let start = |part: Option<&str>, sign: char| {
        part.and_then(|p| p.strip_prefix(sign))
            .and_then(|p| p.split(',').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    };
    let old = start(parts.next(), '-');
    let new = start(parts.next(), '+');
    (old, new)
}

/// An ADR ID: `<Author Hash>_ADR_<Number>_<Functional Name>`, or a legacy `<Name>-ADR-<Number>`.
static ADR_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:[0-9a-f]{8}_ADR_[0-9]+_[a-z0-9-]*[a-z0-9]|[A-Za-z][A-Za-z0-9]*-ADR-[0-9]+)\b")
        .expect("valid regex")
});

/// Where a comment starts, in the languages a repository is likely to hold.
static COMMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"//|#|/\*|<!--|--|;|^\s*\*").expect("valid regex"));

/// The ADR IDs cited in a comment on this line.
fn citations(line: &str) -> Vec<String> {
    let Some(start) = COMMENT.find(line) else {
        return Vec::new();
    };
    ADR_ID
        .find_iter(&line[start.start()..])
        .map(|m| m.as_str().to_owned())
        .collect()
}

fn citation_check(changes: &Changes, records: &BTreeMap<String, AdrDoc>) -> Report {
    let mut report = Report::default();
    for added in &changes.added {
        if !records.contains_key(&added.adr_id) {
            report.failures.push(Finding {
                file: added.file.clone(),
                line: added.line,
                adr_id: added.adr_id.clone(),
                message: format!(
                    "cites {}, which is not a Decision Record of this Project. Cite the ADR ID \
                     the record has (get_adr finds it); do not invent one.",
                    added.adr_id
                ),
            });
        }
    }
    // Each added Citation can stand in for one removed Citation of the same ADR ID.
    let mut unused: Vec<&CitedLine> = changes.added.iter().collect();
    for removed in &changes.removed {
        // A Citation of a Superseded record still names its chain: Lookup by ID answers with
        // the latest record, so that record's Affects are the ones that count. Its status
        // never matters by itself.
        let latest = latest_in_chain(records, &removed.adr_id);
        let replaced = unused.iter().position(|added| {
            added.adr_id == removed.adr_id
                && (added.file == removed.file
                    || latest.is_some_and(|r| affects(r, &added.file)))
        });
        if let Some(i) = replaced {
            unused.swap_remove(i);
            continue;
        }
        // The decision no longer governs this file (its Affects dropped it, in place or by a
        // Supersede), so the code it cited can go.
        if !latest.is_some_and(|r| affects(r, &removed.file)) {
            continue;
        }
        report.failures.push(Finding {
            file: removed.file.clone(),
            line: removed.line,
            adr_id: removed.adr_id.clone(),
            message: format!(
                "removes the Citation of {}. Keep it next to the code that implements that \
                 decision, or move it with that code into a file the record Affects.",
                removed.adr_id
            ),
        });
    }
    report
}

/// See [`Report::governed`].
fn governed(changes: &Changes, records: &BTreeMap<String, AdrDoc>) -> Vec<String> {
    let live = |r: &AdrDoc| matches!(r.status, Status::Pending | Status::Accepted);
    let affecting = changes.files.iter().flat_map(|file| {
        records
            .values()
            .filter(move |r| r.superseded_by.is_none() && affects(r, file))
    });
    let cited = changes
        .removed
        .iter()
        .chain(&changes.added)
        .filter_map(|c| latest_in_chain(records, &c.adr_id));
    affecting
        .chain(cited)
        .filter(|r| live(r))
        .map(|r| r.adr_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// The latest record in the Supersede Chain of `adr_id`, following `superseded_by` and
/// stopping at a missing record or a cycle.
fn latest_in_chain<'a>(records: &'a BTreeMap<String, AdrDoc>, adr_id: &str) -> Option<&'a AdrDoc> {
    let mut current = records.get(adr_id)?;
    let mut seen = std::collections::HashSet::from([current.adr_id.as_str()]);
    while let Some(next) = current.superseded_by.as_deref().and_then(|id| records.get(id)) {
        if !seen.insert(next.adr_id.as_str()) {
            break;
        }
        current = next;
    }
    Some(current)
}

/// Whether `record` governs the repo-relative `file` (same rule as Lookup by Files).
fn affects(record: &AdrDoc, file: &str) -> bool {
    record.affects.iter().any(|entry| store::covers(entry, file))
}

/// The report as JSON: `{ "passed": bool, "failures": [Finding], "warnings": [Finding],
/// "governed": [ADR ID] }`, each Finding `{ file, line, adr_id, message }`.
pub fn render_json(report: &Report) -> String {
    let value = serde_json::json!({
        "passed": report.passed(),
        "failures": report.failures,
        "warnings": report.warnings,
        "governed": report.governed,
    });
    format!("{value}\n")
}

/// Prints `report` for a person or an Agent to act on.
pub fn render(report: &Report) -> String {
    let mut out = String::new();
    for f in &report.failures {
        out.push_str(&format!("FAIL {}:{} {}: {}\n", f.file, f.line, f.adr_id, f.message));
    }
    for w in &report.warnings {
        out.push_str(&format!(
            "WARN {}:{} {}: {} (Pending Rule Check: warns until Accepted)\n",
            w.file, w.line, w.adr_id, w.message
        ));
    }
    if report.governed.is_empty() {
        out.push_str("No Decision Record governs this change.\n");
    } else {
        out.push_str(&format!("Governed by: {}\n", report.governed.join(", ")));
    }
    if report.passed() {
        out.push_str("Citation Check passed.\n");
    } else {
        out.push_str(&format!("Citation Check failed: {} problem(s).\n", report.failures.len()));
    }
    out
}

/// Runs `adrhub check [--base <commit>]` from command-line arguments (after `check`) and
/// returns the process exit code: 0 passed, 1 failed, 2 could not run.
pub fn run_from_args(args: impl Iterator<Item = String>) -> i32 {
    let mut base = None;
    let mut json = false;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--base" => match args.next() {
                Some(commit) => base = Some(commit),
                None => {
                    eprintln!("adrhub check: --base needs a commit");
                    return 2;
                }
            },
            "--json" => json = true,
            other => {
                eprintln!("adrhub check: unknown argument `{other}`");
                return 2;
            }
        }
    }
    let backend = match crate::Config::from_env() {
        Ok(config) => config.backend,
        Err(e) => {
            eprintln!("adrhub check: {e}");
            return 2;
        }
    };
    let options = Options {
        backend,
        base,
        git_global_config: None,
        json,
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("adrhub check: {e}");
            return 2;
        }
    };
    let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match runtime.block_on(run(&dir, &options)) {
        Ok(report) => {
            if options.json {
                print!("{}", render_json(&report));
            } else {
                print!("{}", render(&report));
            }
            if report.passed() { 0 } else { 1 }
        }
        Err(e) => {
            eprintln!("adrhub check: {e}");
            2
        }
    }
}
