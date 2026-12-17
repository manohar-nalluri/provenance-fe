//! Rule Checks (ADR 0010): a declarative ast-grep pattern that finds code breaking one of a
//! Decision Record's Rules, with its own review state. Never a script.

use std::str::FromStr;

use ast_grep_core::{Language, Pattern, tree_sitter::LanguageExt};
use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};

/// Whether a Rule Check has been reviewed: a Pending one only warns, an Accepted one fails
/// `adrhub check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Pending,
    Accepted,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CheckStatus::Pending => "pending",
            CheckStatus::Accepted => "accepted",
        }
    }
}

/// One Rule Check as stored on a Decision Record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleCheck {
    /// The Rule it enforces: its 1-based position in the record's Rules.
    pub rule: u32,
    /// An ast-grep language name, e.g. `rust`, `typescript`, `python`.
    pub language: String,
    /// An ast-grep pattern; code matching it breaks the Rule.
    pub pattern: String,
    /// What to tell whoever wrote the matching code.
    pub message: String,
    pub status: CheckStatus,
}

impl RuleCheck {
    /// Whether two checks would find the same code and say the same thing (status aside).
    pub fn same_check(&self, other: &RuleCheck) -> bool {
        self.rule == other.rule
            && self.language.eq_ignore_ascii_case(&other.language)
            && self.pattern == other.pattern
            && self.message == other.message
    }
}

/// The ast-grep language named `name`, ignoring case.
pub fn language(name: &str) -> Option<SupportLang> {
    SupportLang::from_str(name.trim()).ok()
}

/// Checks that `pattern` is one well-formed ast-grep pattern in `language`.
pub fn validate(language_name: &str, pattern: &str) -> Result<(), String> {
    let lang = language(language_name).ok_or_else(|| {
        let known: Vec<String> = SupportLang::all_langs()
            .iter()
            .map(|l| l.to_string().to_lowercase())
            .collect();
        format!(
            "`{language_name}` is not a language ast-grep knows. Use one of: {}.",
            known.join(", ")
        )
    })?;
    let invalid = |why: String| format!("`{pattern}` is not a valid {language_name} pattern: {why}");
    let parsed = Pattern::try_new(pattern, lang).map_err(|e| invalid(e.to_string()))?;
    // Tree-sitter reads anything; what it could not read becomes an error node.
    if parsed.has_error() {
        return Err(invalid("it does not parse".to_owned()));
    }
    Ok(())
}

/// `checks` with a status each: a check equal to one of `previous` keeps that check's status;
/// a new or changed one is Pending, so it is reviewed before it can block anyone.
pub fn carry_status<'a>(
    checks: &[RuleCheck],
    previous: impl IntoIterator<Item = &'a RuleCheck> + Clone,
) -> Vec<RuleCheck> {
    checks
        .iter()
        .map(|check| {
            let status = previous
                .clone()
                .into_iter()
                .find(|old| old.same_check(check))
                .map_or(CheckStatus::Pending, |old| old.status);
            RuleCheck {
                status,
                ..check.clone()
            }
        })
        .collect()
}

/// Whether two lists hold the same checks in the same order (status aside).
pub fn same_checks(a: &[RuleCheck], b: &[RuleCheck]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same_check(y))
}

/// Code a Rule Check found: 1-based first and last line, and the first line of its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub first_line: usize,
    pub last_line: usize,
    pub text: String,
}

/// Where `check` matches `source`, the contents of `file`. Nothing when the file is not in the
/// check's language or the stored pattern no longer builds.
pub fn find(check: &RuleCheck, file: &str, source: &str) -> Vec<Hit> {
    let Some(lang) = language(&check.language) else {
        return Vec::new();
    };
    if SupportLang::from_path(file) != Some(lang) {
        return Vec::new();
    }
    let Ok(pattern) = Pattern::try_new(&check.pattern, lang) else {
        return Vec::new();
    };
    let root = lang.ast_grep(source);
    root.root()
        .find_all(&pattern)
        .map(|m| Hit {
            first_line: m.start_pos().line() + 1,
            last_line: m.end_pos().line() + 1,
            text: m.text().lines().next().unwrap_or_default().trim().to_owned(),
        })
        .collect()
}
