//! Tool errors: returned to the Agent as MCP tool errors (not protocol errors), each a plain
//! sentence saying what to do next.

use std::path::PathBuf;

use rmcp::model::{CallToolResult, ContentBlock};

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error(
        "No repo path: pass `repo_path` (the absolute path of the repo you are working in), \
         or connect from a client that advertises MCP roots."
    )]
    NoRepoPath,
    #[error("The MCP root `{0}` is not a local folder. Pass `repo_path` explicitly.")]
    RootNotAFolder(String),
    #[error("`{}` does not exist. Pass the absolute path of the repo you are working in as `repo_path`.", .0.display())]
    PathMissing(PathBuf),
    #[error("`{}` is not inside a git repository. Pass the path of the repo you are working in as `repo_path`.", .0.display())]
    NotGitRepo(PathBuf),
    #[error(
        "The repo at `{}` has no `origin` remote, so ADR Hub can't tell which Project it is. \
         Ask the developer to add one (`git remote add origin <url>`).", .0.display()
    )]
    NoOrigin(PathBuf),
    #[error(
        "The `origin` remote `{0}` is not a recognisable git URL (expected `host/owner/repo` \
         over SSH or HTTPS). Ask the developer to fix the remote."
    )]
    BadRemote(String),
    #[error(
        "Git `user.email` is not set for the repo at `{}`. Ask the developer to set it \
         (`git config user.email you@example.com`).", .0.display()
    )]
    NoEmail(PathBuf),
    #[error(
        "`{}` is outside this Chat's Project. This connection only reaches the repo at `{}`; \
         omit `repo_path` or pass a folder inside it.", .asked.display(), .pinned.display()
    )]
    OutsidePinnedProject { asked: PathBuf, pinned: PathBuf },
    #[error(
        "Project `{0}` is not linked in ADR Hub yet. Ask the developer to open the ADR Hub app \
         and link this repo, then try again."
    )]
    ProjectNotLinked(String),
    #[error(
        "`{path}` is outside the repo at `{}`, so it is not part of this Project. Pass paths \
         inside that repo, or pass the repo you are working in as `repo_path`.", .root.display()
    )]
    PathOutsideRepo { path: String, root: PathBuf },
    #[error("git could not be run ({0}). Ask the developer to check that git is installed.")]
    Git(String),
    /// Bad tool input; the message names the field and what to send instead.
    #[error("{0}")]
    Invalid(String),
    #[error(
        "Decision Record `{id}` not found in {project}. Check the ADR ID (it is cited in code \
         comments as `<hash>_ADR_<number>_<name>`); do not guess the decision."
    )]
    AdrNotFound { id: String, project: String },
    #[error(
        "Spec `{id}` not found in {project}. Check the Spec ID \
         (`<hash>_Spec_<number>_<name>`); list_specs shows the Project's Specs."
    )]
    SpecNotFound { id: String, project: String },
    #[error(
        "No Concept or Alias named `{concept}` in {project}. Known Concepts: {known}. Retry \
         with one of these (get_concepts also lists their Aliases), or use search_adrs to find \
         records by any words."
    )]
    UnknownConcept {
        concept: String,
        project: String,
        known: String,
    },
    #[error(
        "Not a Concept or Alias in this Project: {unknown}, so nothing was created. {close} Tag \
         the record with an existing Concept or one of its Aliases (get_concepts lists them), \
         or, if it really is a new idea, add it first with create_concept and retry."
    )]
    UnknownTags { unknown: String, close: String },
    #[error(
        "`{alias}` already names the Concept `{owner}`, so no Aliases were added. One name can \
         mean only one Concept: tag records with `{owner}` if that is what you mean, or choose \
         a different Alias."
    )]
    AliasTaken { alias: String, owner: String },
    #[error(
        "`{name}` is already the Concept `{owner}`, so nothing was created. Tag records with \
         `{owner}`; if teammates call it something else, use add_aliases on `{owner}`."
    )]
    ConceptExists { name: String, owner: String },
    #[error(
        "`{name}` already names the Concept `{owner}`, so nothing was created. One name can \
         mean only one Concept: tag records with `{owner}` if that is what you mean, or choose \
         a different name."
    )]
    NameTaken { name: String, owner: String },
    #[error(
        "`{concept}` would have more than {max} Aliases, so none were added. Add only the \
         names teammates really use."
    )]
    TooManyAliases { concept: String, max: usize },
    #[error(
        "Decision Record `{0}` in `supersedes` was not found in this Project, so nothing was \
         created. Check the ADR ID (get_adr or list_adrs) and try again."
    )]
    SupersedeTargetMissing(String),
    #[error(
        "Decision Record `{id}` in `supersedes` is already Superseded by `{by}`, so nothing was \
         created. Supersede the current record instead (get_adr `{id}` returns the latest one)."
    )]
    SupersedeTargetSuperseded { id: String, by: String },
    #[error(
        "Spec `{0}` in `spec` was not found in this Project, so nothing was created. Check the \
         Spec ID (list_specs), create the Spec first with create_spec, or leave `spec` out."
    )]
    CitedSpecMissing(String),
    #[error(
        "Decision Record `{0}` in `superseded_by` was not found in this Project, so nothing was \
         created. Check the ADR ID (get_adr or list_adrs) and try again."
    )]
    ReplacerMissing(String),
    #[error(
        "This would change nothing in `{0}`: its content, Affects, Concepts and Rules are \
         already these, so nothing was created or updated. To revise the decision, change its \
         content; to update it in place, change only `affects`, `concepts` or `rules`."
    )]
    NothingChanged(String),
    #[error("There is no guide topic `{topic}`. Use one of: {known}.")]
    UnknownTopic { topic: String, known: String },
    #[error(
        "Could not mint a unique ID because other records were being created at the same moment. \
         Try again."
    )]
    Contention,
    #[error(
        "The Local DB could not be read or written ({0}). Ask the developer to check that ADR \
         Hub is running and its Local DB is reachable."
    )]
    Db(#[from] crate::db::DbError),
    #[error(
        "Semantic search failed ({0}). list_adrs (by keyword or Concept) and get_adrs_for_files \
         still work; ask the developer to check the ADR Hub logs."
    )]
    Search(#[from] crate::search::SearchError),
    #[error(
        "The Local DB could not be readied for this version of ADR Hub ({0}), so nothing was \
         written. Reading still works. Ask the developer to check the ADR Hub logs and the \
         Local DB, then try again."
    )]
    NotPrepared(crate::db::DbError),
}

/// Turns a tool's outcome into what the Agent receives.
pub fn respond(outcome: Result<String, ToolError>) -> CallToolResult {
    match outcome {
        Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
        Err(err) => CallToolResult::error(vec![ContentBlock::text(err.to_string())]),
    }
}

impl From<crate::store::CreateError> for ToolError {
    fn from(err: crate::store::CreateError) -> Self {
        match err {
            crate::store::CreateError::Db(e) => ToolError::Db(e),
            crate::store::CreateError::Contention(_) => ToolError::Contention,
            crate::store::CreateError::TargetMissing(id) => ToolError::SupersedeTargetMissing(id),
            crate::store::CreateError::TargetSuperseded { id, by } => {
                ToolError::SupersedeTargetSuperseded { id, by }
            }
            crate::store::CreateError::SpecMissing(id) => ToolError::CitedSpecMissing(id),
            crate::store::CreateError::ReplacerMissing(id) => ToolError::ReplacerMissing(id),
            crate::store::CreateError::NothingChanged(id) => ToolError::NothingChanged(id),
            crate::store::CreateError::UnknownConcepts { unknown, close } => {
                ToolError::UnknownTags {
                    unknown: backticked(&unknown),
                    close: if close.is_empty() {
                        "No existing Concept is close.".to_owned()
                    } else {
                        format!("Closest existing Concepts: {}.", backticked(&close))
                    },
                }
            }
        }
    }
}

/// `names` as "`A`, `B`".
fn backticked(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ")
}
