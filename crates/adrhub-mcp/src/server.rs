//! The MCP server: tools Agents call, each resolving its Project per call (ADR 0005).

use std::{path::PathBuf, sync::Arc};

use mongodb::bson::oid::ObjectId;
use rmcp::{
    ErrorData, Peer, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, Extensions, GetPromptRequestParams, GetPromptResponse, GetPromptResult,
        ListPromptsResult, ListToolsResult, PaginatedRequestParams, Prompt, PromptMessage, Role, ServerCapabilities,
        ServerConfig,
    },
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    db::Db,
    error::{ToolError, respond},
    guidance::{INSTRUCTIONS, Topic},
    ids,
    project::{self, RepoInfo},
    import_conflict::{self, ImportChoice, ImportConflictDoc},
    reconciliation::{self, APP_HEADER, Choice, IMPORT_CONFLICTS_HEADER, LocalDb, LogEntry, Outcome, TASK_HEADER},
    PROJECT_HEADER,
    render,
    rule_check::{self, CheckStatus, RuleCheck},
    store::{self, NewAdr, NewSpec, Status},
};

/// Shared by every connection.
pub(crate) struct Shared {
    pub db: Db,
    pub git_global_config: Option<PathBuf>,
    /// Set once [`store::prepare`] has readied the Local DB; retried on the next call if it failed.
    pub prepared: tokio::sync::OnceCell<()>,
    /// Held while a file is decided, so that two calls cannot both decide it (ADR 0015).
    pub deciding: tokio::sync::Mutex<()>,
}

impl Shared {
    /// Readies the Local DB once (see [`store::prepare`]); a failed attempt is retried next time.
    pub async fn prepare(&self) -> Result<(), crate::db::DbError> {
        self.prepared
            .get_or_try_init(|| store::prepare(&self.db))
            .await
            .map(|_| ())
    }
}

/// One Agent connection's handler.
#[derive(Clone)]
pub struct AdrHub {
    shared: Arc<Shared>,
    tool_router: ToolRouter<Self>,
}

/// The Project a call is about, and who is calling.
#[derive(Debug, Clone)]
pub(crate) struct Ctx {
    pub project_id: ObjectId,
    pub repo: RepoInfo,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct RepoArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots; the first root is used then.
    #[serde(default)]
    pub repo_path: Option<String>,
}

impl AdrHub {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            tool_router: Self::tool_router(),
        }
    }

    fn db(&self) -> &Db {
        &self.shared.db
    }

    /// Resolves a reading call's Project from `repo_path`, else the client's first MCP root.
    /// Reads work even if the Local DB could not be readied (see [`store::prepare`]).
    async fn resolve(
        &self,
        repo_path: Option<&str>,
        caller: &Caller,
    ) -> Result<Ctx, ToolError> {
        self.resolve_for(repo_path, caller, Access::Read).await
    }

    /// Like [`AdrHub::resolve`], for a call that writes: refused unless the Local DB is ready.
    async fn resolve_to_write(
        &self,
        repo_path: Option<&str>,
        caller: &Caller,
    ) -> Result<Ctx, ToolError> {
        self.resolve_for(repo_path, caller, Access::Write).await
    }

    async fn resolve_for(
        &self,
        repo_path: Option<&str>,
        caller: &Caller,
        access: Access,
    ) -> Result<Ctx, ToolError> {
        let git_config = self.shared.git_global_config.as_deref();
        let asked = repo_path.map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from);
        let repo = match (&caller.pinned, asked) {
            // A pinned connection (ADR 0008) only ever reaches its own Project.
            (Some(pinned), asked) => {
                let own = project::read_repo(pinned, git_config).await?;
                match asked {
                    None => own,
                    Some(path) => {
                        let repo = project::read_repo(&path, git_config).await?;
                        if !same_folder(&repo.root, &own.root) {
                            return Err(ToolError::OutsidePinnedProject {
                                asked: path,
                                pinned: own.root,
                            });
                        }
                        repo
                    }
                }
            }
            (None, Some(path)) => project::read_repo(&path, git_config).await?,
            (None, None) => project::read_repo(&first_root(&caller.peer).await?, git_config).await?,
        };
        if let Err(e) = self.shared.prepare().await {
            match access {
                Access::Write => return Err(ToolError::NotPrepared(e)),
                Access::Read => tracing::warn!("could not ready the Local DB; reading as is: {e}"),
            }
        }
        let project = store::find_project(self.db(), &repo.identifier)
            .await?
            .ok_or_else(|| ToolError::ProjectNotLinked(repo.identifier.clone()))?;
        Ok(Ctx {
            project_id: project.id,
            repo,
        })
    }
}

/// Who is making a tool call: the connection, and the Project the Mac app pinned it to, if any.
pub(crate) struct Caller {
    peer: Peer<RoleServer>,
    /// The checkout from the `x-adrhub-project` header (ADR 0008).
    pinned: Option<PathBuf>,
}

impl Caller {
    fn new(peer: Peer<RoleServer>, extensions: &Extensions) -> Self {
        Self {
            peer,
            pinned: pinned_project_of(extensions),
        }
    }
}

/// The Chat's Project checkout, from the `x-adrhub-project` header.
fn pinned_project_of(extensions: &Extensions) -> Option<PathBuf> {
    let parts = extensions.get::<http::request::Parts>()?;
    let path = parts.headers.get(PROJECT_HEADER)?.to_str().ok()?.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

fn same_folder(a: &std::path::Path, b: &std::path::Path) -> bool {
    let real = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    real(a) == real(b)
}

/// Whether a tool call only reads the Local DB or also writes to it.
#[derive(Debug, Clone, Copy)]
enum Access {
    Read,
    Write,
}

/// The first root the client advertises, as a local path.
// MCP roots are deprecated by SEP-2577 (protocol 2026-07-28), but Claude Code and Cursor still
// send them; ADR 0005 uses them only as the fallback when `repo_path` is omitted.
#[allow(deprecated)]
async fn first_root(peer: &Peer<RoleServer>) -> Result<PathBuf, ToolError> {
    let advertises_roots = peer
        .peer_info()
        .is_some_and(|info| info.capabilities.roots.is_some());
    if !advertises_roots {
        return Err(ToolError::NoRepoPath);
    }
    let roots = peer.list_roots().await.map_err(|_| ToolError::NoRepoPath)?;
    let root = roots
        .roots
        .into_iter()
        .next()
        .ok_or(ToolError::NoRepoPath)?;
    url::Url::parse(&root.uri)
        .ok()
        .filter(|u| u.scheme() == "file")
        .and_then(|u| u.to_file_path().ok())
        .ok_or(ToolError::RootNotAFolder(root.uri))
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetAdrArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The ADR ID, e.g. as cited in a code comment: `<hash>_ADR_<number>_<name>`.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ByConceptArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// A Concept name or one of its Aliases (see get_concepts); case and surrounding spaces
    /// are ignored.
    pub concept: String,
    /// Also return Rejected records, e.g. to learn why an approach was turned down.
    #[serde(default)]
    pub include_rejected: bool,
    /// Also return Superseded records, e.g. to see older decisions.
    #[serde(default)]
    pub include_superseded: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ForFilesArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The files or folders you are about to change: absolute, or relative to the repo root.
    /// They need not exist yet.
    pub paths: Vec<String>,
    /// Also return Rejected records, e.g. to learn why an approach was turned down.
    #[serde(default)]
    pub include_rejected: bool,
    /// Also return Superseded records, e.g. to see older decisions.
    #[serde(default)]
    pub include_superseded: bool,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ListAdrsArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// A keyword or phrase, matched ignoring case in each record's title, problem statement
    /// and decisions taken.
    #[serde(default)]
    pub query: Option<String>,
    /// Only records tagged with this Concept, by its name or an Alias (see get_concepts).
    #[serde(default)]
    pub concept: Option<String>,
    /// Only records with this status: pending, accepted, rejected or superseded. Overrides
    /// the include flags.
    #[serde(default)]
    pub status: Option<String>,
    /// Only records you created (their author is your git `user.email`).
    #[serde(default)]
    pub mine: bool,
    /// How many records to show, newest first: 20 if omitted, at most 50. The reply says how
    /// many matched in total; narrow the search rather than raising the limit.
    #[serde(default)]
    pub limit: Option<u32>,
    /// Also list Rejected records, e.g. to learn why an approach was turned down.
    #[serde(default)]
    pub include_rejected: bool,
    /// Also list Superseded records, e.g. to see older decisions.
    #[serde(default)]
    pub include_superseded: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddAliasesArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The existing Concept to add Aliases to (its name or one of its Aliases).
    pub concept: String,
    /// Other names teammates use for this Concept.
    pub aliases: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateConceptArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The new Concept's name (1-100 characters), as the domain calls it, e.g. "Tax Rounding".
    pub concept: String,
    /// Other names teammates use for it (at most 50, each 1-100 characters).
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct RuleCheckArgs {
    /// The Rule this check enforces: its 1-based position in `rules`.
    pub rule: u32,
    /// The ast-grep language of the files it checks, e.g. "rust", "typescript", "python".
    pub language: String,
    /// An ast-grep pattern (`$VAR` matches one node, `$$$ARGS` many) matching code that breaks
    /// the Rule, e.g. "$A as f64".
    pub pattern: String,
    /// What to tell whoever wrote matching code, e.g. "Money is never a float; use Cents."
    pub message: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateAdrArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// What the decision is about, e.g. "round-tax-per-line". The only part of the ADR ID you
    /// choose; the server turns it into lowercase kebab-case (max 50 characters) and adds the
    /// author hash and number.
    pub functional_name: String,
    pub title: String,
    /// Markdown: the problem this decision solves.
    pub problem_statement: String,
    /// Markdown: the decision taken.
    pub decisions_taken: String,
    /// Markdown: the alternatives considered and why they were not chosen.
    #[serde(default)]
    pub alternate_decisions: Option<String>,
    /// Markdown: what follows from the decision.
    #[serde(default)]
    pub consequences: Option<String>,
    /// Repo-relative files and folders this decision governs (at least one).
    pub affects: Vec<String>,
    /// Domain Concepts this decision is about (at least one), each an existing Concept's name
    /// or Alias from get_concepts (stored as the Concept's name). Add a new Concept with
    /// create_concept first. For import_adr_file, unknown names are added as new Concepts.
    pub concepts: Vec<String>,
    /// Short, checkable statements the decision imposes on code.
    #[serde(default)]
    pub rules: Vec<String>,
    /// Rule Checks: for each Rule a code pattern can express, an ast-grep pattern that matches
    /// code breaking it. Patterns only, never scripts. A new or changed check is Pending (it only
    /// warns) until it is Accepted; an unchanged one keeps its status.
    #[serde(default)]
    pub rule_checks: Vec<RuleCheckArgs>,
    /// Spec ID of the Spec this decision came out of. Required for a new record: create the
    /// Spec first with create_spec. May be omitted only when `supersedes` is given.
    #[serde(default)]
    pub spec: Option<String>,
    /// ADR IDs of the records this one replaces. A record's content is never edited: to revise
    /// a decision, create a new record that Supersedes the old one. Each named record must exist
    /// and not already be Superseded; it becomes Superseded at once. Any status, any author.
    /// Exception: naming one record and changing only `affects`, `concepts` or `rules` updates that
    /// record in place instead (same ADR ID); changing nothing is refused.
    #[serde(default)]
    pub supersedes: Vec<String>,
}

impl CreateAdrArgs {
    /// Checks and tidies the input; errors name the field to fix.
    fn validate(self) -> Result<NewAdr, ToolError> {
        let functional_name =
            functional_name(&self.functional_name, "decision", "round-tax-per-line")?;
        let non_empty = |field: &str, what: &str, values: Vec<String>| {
            let values = tidy_list(values);
            if values.is_empty() {
                Err(ToolError::Invalid(format!(
                    "`{field}` needs at least one {what}."
                )))
            } else {
                Ok(values)
            }
        };
        let optional =
            |value: Option<String>| value.map(|v| v.trim().to_owned()).unwrap_or_default();
        let rules = tidy_list(self.rules);
        Ok(NewAdr {
            functional_name,
            title: required("title", self.title)?,
            problem_statement: required("problem_statement", self.problem_statement)?,
            decisions_taken: required("decisions_taken", self.decisions_taken)?,
            alternate_decisions: optional(self.alternate_decisions),
            consequences: optional(self.consequences),
            affects: non_empty(
                "affects",
                "repo-relative file or folder the decision governs",
                self.affects,
            )?,
            concepts: non_empty("concepts", "Concept (see get_concepts)", self.concepts).and_then(
                |concepts| {
                    concepts
                        .iter()
                        .try_for_each(|c| check_concept_name("concepts", c))
                        .map(|()| concepts)
                },
            )?,
            rule_checks: rule_checks(self.rule_checks, rules.len())?,
            rules,
            spec: self
                .spec
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            supersedes: tidy_list(self.supersedes),
        })
    }
}

/// Validated Rule Checks for a record with `rules` Rules, each Pending until written.
fn rule_checks(args: Vec<RuleCheckArgs>, rules: usize) -> Result<Vec<RuleCheck>, ToolError> {
    args.into_iter()
        .enumerate()
        .map(|(i, a)| {
            let at = format!("`rule_checks[{i}]`");
            let rule = usize::try_from(a.rule).unwrap_or(usize::MAX);
            if rule == 0 || rule > rules {
                return Err(ToolError::Invalid(format!(
                    "{at} names Rule {}, but the record has {rules} Rules. Give the 1-based \
                     position of the Rule it enforces in `rules`.",
                    a.rule
                )));
            }
            let pattern = a.pattern.trim().to_owned();
            let message = a.message.trim().to_owned();
            if pattern.is_empty() || message.is_empty() {
                return Err(ToolError::Invalid(format!(
                    "{at} needs a `pattern` and a `message`."
                )));
            }
            rule_check::validate(&a.language, &pattern)
                .map_err(|e| ToolError::Invalid(format!("{at}: {e}")))?;
            Ok(RuleCheck {
                rule: a.rule,
                language: a.language.trim().to_lowercase(),
                pattern,
                message,
                status: CheckStatus::Pending,
            })
        })
        .collect()
}

/// Spec first (ADR 0007): a new decision must come out of a Spec. A revision (Supersede) may
/// omit it, so records made before this rule can still be revised. Applies to `create_adr`
/// only, not to records imported from a repo's existing ADR files.
fn require_spec(new: &NewAdr) -> Result<(), ToolError> {
    if new.spec.is_none() && new.supersedes.is_empty() {
        return Err(ToolError::Invalid(
            "`spec` is required for a new Decision Record. Create the Spec first with \
             `create_spec`, then pass its Spec ID as `spec`."
                .to_owned(),
        ));
    }
    Ok(())
}

/// The normalised Functional Name, or an error with an example for this kind of record.
fn functional_name(raw: &str, what: &str, example: &str) -> Result<String, ToolError> {
    ids::functional_name(raw).ok_or_else(|| {
        ToolError::Invalid(format!(
            "`functional_name` has no letters or digits. Give a short name for what the {what} \
             is about, e.g. \"{example}\"."
        ))
    })
}

/// The trimmed value, or an error naming the blank field.
fn required(field: &str, value: String) -> Result<String, ToolError> {
    let value = value.trim().to_owned();
    if value.is_empty() {
        Err(ToolError::Invalid(format!("`{field}` must not be blank.")))
    } else {
        Ok(value)
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateSpecArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// What the Spec is about, e.g. "invoice-tax". The only part of the Spec ID you choose;
    /// the server turns it into lowercase kebab-case (max 50 characters) and adds the author
    /// hash and number.
    pub functional_name: String,
    pub title: String,
    /// Markdown: the agreed behaviour of the feature.
    pub content: String,
}

impl CreateSpecArgs {
    fn validate(self) -> Result<NewSpec, ToolError> {
        Ok(NewSpec {
            functional_name: functional_name(&self.functional_name, "Spec", "invoice-tax")?,
            title: required("title", self.title)?,
            content: required("content", self.content)?,
            source_path: None,
        })
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImportSpecFileArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The Spec file, relative to the repo root (or absolute). Its whole text becomes the
    /// Spec's content.
    pub file: String,
    /// What the Spec is about, e.g. "invoice-tax"; as for create_spec.
    pub functional_name: String,
    pub title: String,
    /// Why it is imported. Recorded in the reconciliation change log.
    pub reason: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetSpecArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The Spec ID: `<hash>_Spec_<number>_<name>`.
    pub id: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ListSpecsArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// A keyword or phrase, matched ignoring case in each Spec's title and content.
    #[serde(default)]
    pub query: Option<String>,
    /// How many Specs to show, newest first: 20 if omitted, at most 50. The reply says how
    /// many matched in total; narrow the search rather than raising the limit.
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetGuideArgs {
    /// Accepted for consistency with the other tools; guidance is the same for every Project.
    #[serde(default)]
    #[allow(dead_code)]
    pub repo_path: Option<String>,
    /// `interview`, `authoring`, `review` or `reconciliation`.
    pub topic: String,
}

/// The glossary entry `name` refers to among `known`, or an error naming the known Concepts.
fn resolve_concept<'a>(
    ctx: &Ctx,
    known: &'a [store::ConceptDoc],
    name: &str,
) -> Result<&'a store::ConceptDoc, ToolError> {
    store::find_concept(known, name).ok_or_else(|| ToolError::UnknownConcept {
        concept: name.trim().to_owned(),
        project: ctx.repo.identifier.clone(),
        known: known_list(known),
    })
}

/// The known Concepts for an error message, e.g. "`A`, `B`", or "none yet".
fn known_list(known: &[store::ConceptDoc]) -> String {
    if known.is_empty() {
        return "none yet".to_owned();
    }
    known
        .iter()
        .map(|c| format!("`{}`", c.concept))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Refuses a Concept name or Alias longer than the hub accepts (blanks are already gone).
fn check_concept_name(field: &str, name: &str) -> Result<(), ToolError> {
    let chars = store::concept_key(name).chars().count();
    if chars > store::MAX_CONCEPT_CHARS {
        return Err(ToolError::Invalid(format!(
            "`{field}`: `{name}` is {chars} characters; Concept names and Aliases are at most {} \
             characters. Use a shorter name.",
            store::MAX_CONCEPT_CHARS
        )));
    }
    Ok(())
}

/// A refused Concept write as the Agent sees it; `concept` is the Concept being changed.
fn concept_error(err: store::ConceptError, concept: &str) -> ToolError {
    match err {
        store::ConceptError::Db(e) => ToolError::Db(e),
        store::ConceptError::Taken { name, owner }
        | store::ConceptError::Exists { name, owner } => ToolError::AliasTaken {
            alias: name,
            owner: owner.concept,
        },
        store::ConceptError::TooManyAliases => ToolError::TooManyAliases {
            concept: concept.to_owned(),
            max: store::MAX_ALIASES,
        },
    }
}

/// Trimmed, without blanks or repeats, in the given order.
fn tidy_list(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(values.len());
    for value in values {
        let value = value.trim().to_owned();
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImportAdrFileArgs {
    /// The ADR file you are importing, relative to the repo root (or absolute), e.g.
    /// `docs/adr/0007-use-postgres.md`. The file is left in place.
    pub file: String,
    /// Why you import it this way, e.g. why it Supersedes a record. Recorded in the
    /// reconciliation change log.
    pub reason: String,
    /// The status the file records: pending, accepted or rejected. The record keeps it
    /// (records created outside reconciliation always start pending).
    pub status: String,
    /// ADR ID of a record already in ADR Hub that replaces this file's decision. The record is
    /// then created Superseded by it, and that record lists it in its `supersedes`.
    #[serde(default)]
    pub superseded_by: Option<String>,
    /// The record to create from the file, as for create_adr. Put the ADR IDs of the
    /// records it replaces in `supersedes`.
    #[serde(flatten)]
    pub record: CreateAdrArgs,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MarkConflictArgs {
    /// The ADR file you cannot decide on, relative to the repo root (or absolute).
    pub file: String,
    /// What makes you unsure, in one or two plain sentences: the User reads this to decide.
    pub reason: String,
    /// The status the file records: pending, accepted or rejected.
    pub status: String,
    /// ADR ID of the record already in ADR Hub that this file clashes with. Omit it when the
    /// file stands alone.
    #[serde(default)]
    pub clashes_with: Option<String>,
    /// The complete record to create if the User imports the file, as for import_adr_file. Do
    /// not list the record it clashes with in `supersedes`; the User decides that.
    #[serde(flatten)]
    pub record: CreateAdrArgs,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SettleImportConflictArgs {
    /// Absolute path of the repo (or any folder inside it).
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The Import conflict's id, as shown by the app.
    pub conflict_id: String,
    /// For a file that clashes with a record: `keep_adr_hub`, `use_repo` or `keep_both`. For one
    /// that stands alone: `import` or `leave_out`.
    pub choice: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SkipAdrFileArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The ADR file you are leaving out, relative to the repo root (or absolute).
    pub file: String,
    /// Why it should not be imported, e.g. which record already covers it. Recorded in the
    /// reconciliation change log.
    pub reason: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GlossaryTerm {
    /// The term as the file names it.
    pub concept: String,
    /// Other names the file gives for it.
    #[serde(default)]
    pub aliases: Vec<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ImportGlossaryFileArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The glossary file, relative to the repo root (or absolute).
    pub file: String,
    /// Every term the file defines, with its other names.
    pub concepts: Vec<GlossaryTerm>,
    /// Why it is imported. Recorded in the reconciliation change log.
    pub reason: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DetectedPath {
    /// Where the repo's framework keeps decisions, Specs or glossaries: a folder (e.g.
    /// `docs/adr/`) or a file (e.g. `CONTEXT.md`), relative to the repo root (or absolute).
    pub path: String,
    /// What it holds and how you know, e.g. "Spec Kit specs folder". Recorded in the change log.
    pub reason: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RecordBlockedPathsArgs {
    /// Absolute path of the repo (or any folder inside it) you are working in. Omit only if
    /// your client advertises MCP roots.
    #[serde(default)]
    pub repo_path: Option<String>,
    /// Every place the repo keeps decisions, Specs or glossaries.
    pub paths: Vec<DetectedPath>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResolveConflictArgs {
    /// Absolute path of the repo (or any folder inside it).
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The conflict's id, as shown by the app.
    pub conflict_id: String,
    /// `theirs` keeps the hub's record; `superseded` creates a new, accepted record from the
    /// local version that Supersedes the hub's.
    pub choice: String,
    /// Why, for the change log.
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetAdrStatusArgs {
    /// Absolute path of the repo (or any folder inside it).
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The record's ADR ID.
    pub id: String,
    /// `accepted`, `rejected` or `pending`. Superseded is only reached by Superseding.
    pub status: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AcceptRuleChecksArgs {
    /// Absolute path of the repo (or any folder inside it).
    #[serde(default)]
    pub repo_path: Option<String>,
    /// The record's ADR ID.
    pub id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PermissionPromptArgs {
    /// The tool asking for permission.
    pub tool_name: String,
    /// The tool's input.
    #[serde(default)]
    #[allow(dead_code)] // part of what Claude Code sends; every request is denied regardless
    pub input: serde_json::Value,
    #[serde(default)]
    #[allow(dead_code)]
    pub tool_use_id: Option<String>,
}

/// Refuses a call that did not come from the Mac app.
fn app_only(extensions: &Extensions, tool: &str) -> Result<(), ToolError> {
    if is_app(extensions) {
        Ok(())
    } else {
        Err(ToolError::Invalid(format!(
            "{tool} is only for the ADR Hub Mac app; the User decides this in the app."
        )))
    }
}

/// Whether the call comes from the Mac app itself.
fn is_app(extensions: &Extensions) -> bool {
    extensions
        .get::<http::request::Parts>()
        .is_some_and(|parts| parts.headers.contains_key(APP_HEADER))
}

/// The local version of a conflict as `create_adr` input that Supersedes the hub's record and,
/// for an overlap, the local record too.
fn superseding_args(conflict: &crate::conflict::ConflictDoc) -> CreateAdrArgs {
    let local = &conflict.local;
    let mut supersedes = vec![conflict.hub.adr_id.clone()];
    if let crate::conflict::ConflictKind::OverlappingAffects { local_adr_id } = &conflict.kind {
        supersedes.push(local_adr_id.clone());
    }
    let functional_name = local
        .adr_id
        .splitn(4, '_')
        .nth(3)
        .filter(|name| !name.trim().is_empty())
        .map_or_else(|| local.title.clone(), str::to_owned);
    CreateAdrArgs {
        repo_path: None,
        functional_name,
        title: local.title.clone(),
        problem_statement: local.problem_statement.clone(),
        decisions_taken: local.decisions_taken.clone(),
        alternate_decisions: Some(local.alternate_decisions.clone()),
        consequences: Some(local.consequences.clone()),
        affects: local.affects.clone(),
        concepts: local.concepts.clone(),
        rules: local.rules.clone(),
        rule_checks: Vec::new(),
        spec: local.spec.clone(),
        supersedes,
    }
}

fn local_error(e: reconciliation::LocalDbError) -> ToolError {
    ToolError::Invalid(e.to_string())
}

/// The Mac app's Task a call is made for, from the `x-adrhub-task` header.
fn task_of(extensions: &Extensions) -> Option<String> {
    let parts = extensions.get::<http::request::Parts>()?;
    let task = parts.headers.get(TASK_HEADER)?.to_str().ok()?.trim();
    (!task.is_empty()).then(|| task.to_owned())
}

/// Whether the call is made for a Task that marks Import conflicts (ADR 0015).
fn marks_conflicts(extensions: &Extensions) -> bool {
    task_of(extensions).is_some()
        && extensions
            .get::<http::request::Parts>()
            .is_some_and(|parts| parts.headers.contains_key(IMPORT_CONFLICTS_HEADER))
}

/// The status an ADR file may record.
fn file_status(status: &str) -> Result<Status, ToolError> {
    match Status::parse(status) {
        Some(s @ (Status::Pending | Status::Accepted | Status::Rejected)) => Ok(s),
        _ => Err(ToolError::Invalid(format!(
            "`status` must be the file's status: pending, accepted or rejected (got `{}`). \
             For a decision replaced by a record in ADR Hub, pass that record in `superseded_by`.",
            status.trim()
        ))),
    }
}

/// The answer when a file was decided before: a retried Task must not decide it again.
fn nothing_changed(file: &str, decision: &str) -> String {
    format!("`{file}` was already {decision}. Nothing changed; go on with the next file.")
}

#[tool_router]
impl AdrHub {
    #[tool(
        description = "Fetch a Decision Record by its ADR ID, as markdown. Use whenever code you \
        read or change cites an ADR ID in a comment, and follow the decision it records. \
        Shows the record's status. If the ID was Superseded, returns the latest record in its \
        Supersede Chain instead, with a note."
    )]
    async fn get_adr(
        &self,
        Parameters(args): Parameters<GetAdrArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.adr(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Show how a decision got to where it is. Any ADR ID in a Supersede Chain \
        leads to the latest record in it; returns that record and every record it replaced, \
        directly or not, Rejected attempts included, oldest first. Starts with an indented \
        outline of the chain (the asked record marked), then gives each record in full. Use to \
        see why a decision changed and which approaches were already tried, before revising it."
    )]
    async fn get_adr_history(
        &self,
        Parameters(args): Parameters<GetAdrArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.history(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Record a new architecture decision in ADR Hub (never as a file in the repo). \
        Use when an interview or task settles a decision. Give a Functional Name and the \
        content, and the Spec ID it came out of (create the Spec first with create_spec); \
        the server mints the ADR ID, stores the record as pending and returns it. \
        To revise a decision, pass the old ADR IDs in `supersedes`, carrying over every field \
        of the old record you are not changing. If you supersede one record and change only \
        its `affects`, `concepts` or `rules`, that record is updated in place and keeps its ADR ID; \
        changing nothing at all is refused. Tag it only with existing Concepts or their \
        Aliases (get_concepts); for a new idea call create_concept first. An unknown tag \
        refuses the whole call, naming the closest existing Concepts. \
        Cite the returned ADR ID in code comments next to the code that implements it. A \
        record's content is never edited."
    )]
    async fn create_adr(
        &self,
        Parameters(args): Parameters<CreateAdrArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.create(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "List every Concept in the Project's Concept Glossary with its Aliases. \
        Use at the start of an interview or before naming Concepts on a new Decision Record, so \
        you use the team's names for things. create_adr accepts only these names and Aliases; \
        add a genuinely new idea with create_concept first."
    )]
    async fn get_concepts(
        &self,
        Parameters(args): Parameters<RepoArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.concepts(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Fetch the Decision Records tagged with a Concept, by its name or an Alias. \
        Use during an interview to align a new decision with earlier ones on the same topic."
    )]
    async fn get_adrs_by_concept(
        &self,
        Parameters(args): Parameters<ByConceptArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.by_concept(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Fetch the Decision Records whose Affects cover the files you are about to \
        change (an Affects folder covers every file beneath it). Use before changing files, as a \
        fallback when no code comment cites an ADR ID and no Concept points to the decision."
    )]
    async fn get_adrs_for_files(
        &self,
        Parameters(args): Parameters<ForFilesArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.for_files(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "List the Project's Decision Records as one line each (ADR ID · status · \
        title), newest first, optionally narrowed by keyword, Concept or Alias, status, or only \
        your own. Use at the start of an interview to see what has been decided, then get_adr \
        for the ones that matter. Shows 20 by default and says how many matched in total."
    )]
    async fn list_adrs(
        &self,
        Parameters(args): Parameters<ListAdrsArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.list(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Add Aliases to an existing Concept, so teammates' other names for it find \
        the same Decision Records. Use when the developer or the code calls a known Concept by \
        another name. An Alias can belong to only one Concept; adding one the Concept already \
        has is a no-op, so retries are safe."
    )]
    async fn add_aliases(
        &self,
        Parameters(args): Parameters<AddAliasesArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.aliases(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Add a new Concept (a domain idea Decision Records are tagged with) to the \
        Project's Concept Glossary, optionally with Aliases (other names teammates use for it). \
        Use when a record is about an idea get_concepts does not list yet, before tagging the \
        record with it. Refused if the name is already a Concept, or if the name or an \
        Alias already names another Concept; the error says which one to use instead."
    )]
    async fn create_concept(
        &self,
        Parameters(args): Parameters<CreateConceptArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.new_concept(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Store a Spec (the agreed behaviour of a feature, as markdown) in ADR Hub, \
        never as a file in the repo. Use when an interview settles what a feature must do, \
        before creating the Decision Records that came out of it; cite the returned Spec ID in \
        their `spec` field. Give a Functional Name; the server mints the Spec ID. Specs are \
        never edited or Superseded."
    )]
    async fn create_spec(
        &self,
        Parameters(args): Parameters<CreateSpecArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.new_spec(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Fetch a Spec by its Spec ID, as markdown. Use when a Decision Record cites \
        a Spec, or to build or review a feature against its agreed behaviour."
    )]
    async fn get_spec(
        &self,
        Parameters(args): Parameters<GetSpecArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.spec(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "List the Project's Specs as one line each (Spec ID · title), newest \
        first, optionally narrowed by a keyword in the title or content. Use to find the Spec \
        behind a feature before building, reviewing or interviewing about it, then get_spec for \
        the one that matters. Shows 20 by default and says how many matched in total."
    )]
    async fn list_specs(
        &self,
        Parameters(args): Parameters<ListSpecsArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.specs(args, &Caller::new(peer, &extensions)).await))
    }

    #[tool(
        description = "Import one of the repo's ADR files into ADR Hub as a new record, in the \
        status the file records. Use during the ADR Hub app's reconciliation before a Project's \
        Initial Upload. Give the file and the record's content as for create_adr; unlike create_adr, Concepts \
        not yet in the Concept Glossary are added. If it replaces \
        records already in ADR Hub, list their ADR IDs in `supersedes`; if a record already in \
        ADR Hub replaces it, name that record in `superseded_by` (it is then created Superseded \
        and linked into that record's Supersede Chain). The server mints the ADR ID. The file is \
        left in place. Give a reason; it is recorded in the reconciliation change log."
    )]
    async fn import_adr_file(
        &self,
        Parameters(args): Parameters<ImportAdrFileArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(
            self.import(args, &Caller::new(peer, &extensions), task_of(&extensions)).await,
        ))
    }

    #[tool(
        description = "Import one of the repo's Spec files (a spec, PRD, requirements or design \
        document of its spec-driven framework) into ADR Hub as a Spec. Use during the ADR Hub \
        app's reconciliation. Give the file, a Functional Name and a title; the file's whole \
        text becomes the Spec's content and the server mints the Spec ID. The file is left in \
        place. Give a reason; it is recorded in the reconciliation change log."
    )]
    async fn import_spec_file(
        &self,
        Parameters(args): Parameters<ImportSpecFileArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(
            self.import_spec(args, &Caller::new(peer, &extensions), task_of(&extensions))
                .await,
        ))
    }

    #[tool(
        description = "Import one of the repo's glossary files (e.g. CONTEXT.md, GLOSSARY.md) \
        into the Concept Glossary. Use during the ADR Hub app's reconciliation. Read the file \
        and give every term it defines, with the other names it gives for it. A term that is \
        already a Concept or an Alias is merged into that Concept (its missing names become \
        Aliases); a new term becomes a Concept. A name that already belongs to another Concept \
        is reported and left out. Give a reason; it is recorded in the reconciliation change log."
    )]
    async fn import_glossary_file(
        &self,
        Parameters(args): Parameters<ImportGlossaryFileArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(
            self.import_glossary(args, &Caller::new(peer, &extensions), task_of(&extensions))
                .await,
        ))
    }

    #[tool(
        description = "Leave one of the repo's ADR, Spec or glossary files out of ADR Hub. Use \
        during the ADR Hub app's reconciliation before a Project's Initial Upload, e.g. when a \
        record in ADR Hub already replaces it, or the file holds nothing worth keeping. \
        Nothing is created and the file stays in the repo. Give a \
        reason; it is recorded in the reconciliation change log."
    )]
    async fn skip_adr_file(
        &self,
        Parameters(args): Parameters<SkipAdrFileArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.skip(args, &Caller::new(peer, &extensions), task_of(&extensions)).await))
    }

    #[tool(
        description = "Leave one of the repo's ADR files for the User to decide, as an Import \
        conflict. Use during the ADR Hub app's reconciliation, only when you have read the file \
        and still cannot tell whether to import it, e.g. it contradicts a record in ADR Hub and \
        nothing says which is current. Give your reason, the complete record to create if the \
        User imports it, and the record it clashes with, if any. Nothing is imported; go on with \
        the next file."
    )]
    async fn mark_conflict(
        &self,
        Parameters(args): Parameters<MarkConflictArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        let task = task_of(&extensions).filter(|_| marks_conflicts(&extensions));
        Ok(respond(self.mark(args, &Caller::new(peer, &extensions), task).await))
    }

    #[tool(
        description = "Use only from the ADR Hub Mac app, when the User settles an Import \
        conflict. Agents must not call this; it refuses them."
    )]
    async fn settle_import_conflict(
        &self,
        Parameters(args): Parameters<SettleImportConflictArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = Caller::new(peer, &extensions);
        Ok(respond(match app_only(&extensions, "settle_import_conflict") {
            Ok(()) => self.settle(args, &caller).await,
            Err(e) => Err(e),
        }))
    }

    #[tool(
        description = "Record where this repo keeps Decision Records, Specs and glossaries, so \
        that once the Project is reconciled the Agent is kept away from them and uses ADR Hub \
        instead. Use during the ADR Hub app's reconciliation, after working out which \
        spec-driven framework the repo uses (get_guide topic `reconciliation` lists common \
        layouts). Give each folder or file with a reason; they are recorded in the \
        reconciliation change log. Paths already recorded are ignored."
    )]
    async fn record_blocked_paths(
        &self,
        Parameters(args): Parameters<RecordBlockedPathsArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(
            self.record_blocked(args, &Caller::new(peer, &extensions), task_of(&extensions))
                .await,
        ))
    }

    #[tool(
        description = "Use only from the ADR Hub Mac app, when the User resolves a Sync conflict: \
        `theirs` keeps the hub's record; `superseded` creates an accepted record from the local \
        version that Supersedes the hub's. Agents must not call this; it refuses them."
    )]
    async fn resolve_conflict(
        &self,
        Parameters(args): Parameters<ResolveConflictArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = Caller::new(peer, &extensions);
        Ok(respond(match app_only(&extensions, "resolve_conflict") {
            Ok(()) => self.resolve_sync_conflict(args, &caller).await,
            Err(e) => Err(e),
        }))
    }

    #[tool(
        description = "Use only from the ADR Hub Mac app, when the User accepts or rejects a \
        record. Agents must not call this; it refuses them."
    )]
    async fn set_adr_status(
        &self,
        Parameters(args): Parameters<SetAdrStatusArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = Caller::new(peer, &extensions);
        Ok(respond(match app_only(&extensions, "set_adr_status") {
            Ok(()) => self.adr_status(args, &caller).await,
            Err(e) => Err(e),
        }))
    }

    #[tool(
        description = "Use only from the ADR Hub Mac app, when the User accepts a record's Pending \
        Rule Checks after reviewing them. Agents must not call this; it refuses them."
    )]
    async fn accept_rule_checks(
        &self,
        Parameters(args): Parameters<AcceptRuleChecksArgs>,
        peer: Peer<RoleServer>,
        extensions: Extensions,
    ) -> Result<CallToolResult, ErrorData> {
        let caller = Caller::new(peer, &extensions);
        Ok(respond(match app_only(&extensions, "accept_rule_checks") {
            Ok(()) => self.rule_checks_accepted(args, &caller).await,
            Err(e) => Err(e),
        }))
    }

    #[tool(
        description = "Permission decisions for the ADR Hub app's unattended Tasks. Use only as \
        Claude Code's permission prompt tool, never directly: it denies every request."
    )]
    async fn permission_prompt(
        &self,
        Parameters(args): Parameters<PermissionPromptArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let decision = serde_json::json!({
            "behavior": "deny",
            "message": format!(
                "ADR Hub Tasks run with read-only tools and the ADR Hub tools only; {} is not allowed.",
                args.tool_name.trim()
            ),
        });
        Ok(respond(Ok(decision.to_string())))
    }

    #[tool(
        description = "Fetch longer ADR Hub process guidance by topic: `interview` (question \
        the developer about a change, grounded in existing decisions), `authoring` (record the \
        resulting Spec and Decision Records), `review` (check code or a plan against the \
        decisions that govern it) or `reconciliation` (for the ADR Hub app's reconciliation \
        Tasks: find and import the repo's decisions, Specs and glossaries). Use in the middle of a task when you start one of these \
        workflows and want the steps."
    )]
    async fn get_guide(
        &self,
        Parameters(args): Parameters<GetGuideArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(guide(&args.topic)))
    }
}

/// The guide text for `topic`, or an error listing the topics.
fn guide(topic: &str) -> Result<String, ToolError> {
    Topic::parse(topic)
        .map(Topic::text)
        .ok_or_else(|| ToolError::UnknownTopic {
            topic: topic.trim().to_owned(),
            known: Topic::ALL
                .iter()
                .map(|t| format!("`{}`", t.name()))
                .collect::<Vec<_>>()
                .join(", "),
        })
}

impl AdrHub {
    /// The record asked for by `args.id`, and the Project's context.
    async fn asked_adr(
        &self,
        args: &GetAdrArgs,
        caller: &Caller,
    ) -> Result<(Ctx, store::AdrDoc), ToolError> {
        let ctx = self.resolve(args.repo_path.as_deref(), caller).await?;
        let id = args.id.trim();
        let adr = store::find_adr(self.db(), ctx.project_id, id)
            .await?
            .ok_or_else(|| ToolError::AdrNotFound {
                id: id.to_owned(),
                project: ctx.repo.identifier.clone(),
            })?;
        Ok((ctx, adr))
    }

    async fn adr(&self, args: GetAdrArgs, caller: &Caller) -> Result<String, ToolError> {
        let (ctx, asked) = self.asked_adr(&args, caller).await?;
        let asked_id = asked.adr_id.clone();
        let latest = store::latest_in_chain(self.db(), ctx.project_id, asked).await?;
        let record = render::adr(&latest, &ctx.repo.identifier);
        if latest.adr_id == asked_id {
            return Ok(record);
        }
        Ok(format!(
            "> `{asked_id}` was Superseded; this is the latest record in its Supersede Chain. \
             See get_adr_history for every step.\n\n{record}"
        ))
    }

    async fn history(
        &self,
        args: GetAdrArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let (ctx, asked) = self.asked_adr(&args, caller).await?;
        let asked_id = asked.adr_id.clone();
        let latest = store::latest_in_chain(self.db(), ctx.project_id, asked).await?;
        let tree = store::supersede_tree(self.db(), ctx.project_id, latest).await?;
        Ok(render::history(&tree, &asked_id, &ctx.repo.identifier))
    }

    async fn create(
        &self,
        args: CreateAdrArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let repo_path = args.repo_path.clone();
        let new = args.validate()?;
        require_spec(&new)?;
        let ctx = self.resolve_to_write(repo_path.as_deref(), caller).await?;
        Ok(
            match store::create_adr(self.db(), ctx.project_id, &ctx.repo.email, &new).await? {
                store::Created::New(adr) => render::adr(&adr, &ctx.repo.identifier),
                store::Created::UpdatedInPlace(adr) => format!(
                    "> Only Affects, Concepts or Rules changed, so `{}` was updated in place: no new \
                     record was created and nothing was Superseded. Keep citing this ADR ID.\n\n{}",
                    adr.adr_id,
                    render::adr(&adr, &ctx.repo.identifier)
                ),
            },
        )
    }

    /// The repo-relative path of an existing ADR file, and the reason, checked.
    fn adr_file(ctx: &Ctx, file: &str, reason: &str) -> Result<(String, String), ToolError> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(ToolError::Invalid(
                "`reason` must say why; it goes in the change log.".to_owned(),
            ));
        }
        let file = project::repo_relative(&ctx.repo.root, file.trim())?;
        if !ctx.repo.root.join(&file).is_file() {
            return Err(ToolError::Invalid(format!(
                "`{file}` is not a file in the repo."
            )));
        }
        Ok((file, reason.to_owned()))
    }

    async fn import(
        &self,
        args: ImportAdrFileArgs,
        caller: &Caller,
        task: Option<String>,
    ) -> Result<String, ToolError> {
        let repo_path = args.record.repo_path.clone();
        let status = file_status(&args.status)?;
        let superseded_by = args
            .superseded_by
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let new = args.record.validate()?;
        let ctx = self.resolve_to_write(repo_path.as_deref(), caller).await?;
        let (file, reason) = Self::adr_file(&ctx, &args.file, &args.reason)?;
        let _deciding = self.shared.deciding.lock().await;
        if let Some(decision) = reconciliation::already_decided(self.db(), ctx.project_id, &file).await? {
            return Ok(nothing_changed(&file, &decision));
        }
        let import = store::Import {
            status,
            superseded_by,
        };
        let adr =
            store::import_adr(self.db(), ctx.project_id, &ctx.repo.email, &new, &import).await?;
        if let Some(task) = task {
            let outcome = Outcome::Imported {
                adr_id: adr.adr_id.clone(),
                status: adr.status.as_str().to_owned(),
                supersedes: adr.supersedes.clone(),
                superseded_by: adr.superseded_by.clone(),
            };
            reconciliation::record(
                self.db(),
                &LogEntry {
                    task,
                    project_id: ctx.project_id,
                    file: file.clone(),
                    outcome,
                    reason,
                    at: mongodb::bson::DateTime::now(),
                },
            )
            .await?;
        }
        Ok(format!(
            "Imported `{file}` as {}.\n\n{}",
            adr.adr_id,
            render::adr(&adr, &ctx.repo.identifier)
        ))
    }

    async fn skip(
        &self,
        args: SkipAdrFileArgs,
        caller: &Caller,
        task: Option<String>,
    ) -> Result<String, ToolError> {
        let task = task.ok_or_else(|| {
            ToolError::Invalid(
                "skip_adr_file is only for the ADR Hub app's reconciliation Tasks.".to_owned(),
            )
        })?;
        let ctx = self
            .resolve_to_write(args.repo_path.as_deref(), caller)
            .await?;
        let (file, reason) = Self::adr_file(&ctx, &args.file, &args.reason)?;
        let _deciding = self.shared.deciding.lock().await;
        if let Some(decision) = reconciliation::already_decided(self.db(), ctx.project_id, &file).await? {
            return Ok(nothing_changed(&file, &decision));
        }
        reconciliation::record(
            self.db(),
            &LogEntry {
                task,
                project_id: ctx.project_id,
                file: file.clone(),
                outcome: Outcome::NotImported,
                reason,
                at: mongodb::bson::DateTime::now(),
            },
        )
        .await?;
        Ok(format!(
            "Left `{file}` out of ADR Hub; it stays in the repo."
        ))
    }

    async fn mark(
        &self,
        args: MarkConflictArgs,
        caller: &Caller,
        task: Option<String>,
    ) -> Result<String, ToolError> {
        let task = task.ok_or_else(|| {
            ToolError::Invalid(
                "mark_conflict is only for the ADR Hub app's reconciliation Tasks that cannot ask \
                 the User."
                    .to_owned(),
            )
        })?;
        let status = file_status(&args.status)?;
        let clashes_with = args.clashes_with.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let repo_path = args.record.repo_path.clone();
        let mut record = args.record.validate()?;
        record.supersedes.retain(|id| Some(id) != clashes_with.as_ref());
        let ctx = self.resolve_to_write(repo_path.as_deref(), caller).await?;
        let (file, reason) = Self::adr_file(&ctx, &args.file, &args.reason)?;
        self.check_named(&ctx, &record, clashes_with.as_deref()).await?;
        let _deciding = self.shared.deciding.lock().await;
        if let Some(decision) = reconciliation::already_decided(self.db(), ctx.project_id, &file).await? {
            return Ok(nothing_changed(&file, &decision));
        }
        let now = mongodb::bson::DateTime::now();
        // Logged first: a mark that is logged but not stored is simply made again.
        let entry = LogEntry {
            task: task.clone(),
            project_id: ctx.project_id,
            file: file.clone(),
            outcome: Outcome::MarkedConflict { clashes_with: clashes_with.clone() },
            reason: reason.clone(),
            at: now,
        };
        reconciliation::record(self.db(), &entry).await?;
        let conflict = ImportConflictDoc {
            id: ObjectId::new(),
            project_id: ctx.project_id,
            task,
            file: file.clone(),
            reason,
            record,
            status,
            clashes_with,
            open: true,
            created_at: now,
        };
        import_conflict::insert(self.db(), &conflict).await?;
        Ok(format!(
            "Left `{file}` for the User to decide. Nothing was imported; go on with the next file."
        ))
    }

    /// Checks now that everything a prepared record names exists: once the User settles the
    /// Import conflict, no Agent is there to correct it.
    async fn check_named(&self, ctx: &Ctx, record: &NewAdr, clashes_with: Option<&str>) -> Result<(), ToolError> {
        let supersedes = record.supersedes.iter().map(|id| ("supersedes", id.as_str()));
        for (field, id) in clashes_with.map(|id| ("clashes_with", id)).into_iter().chain(supersedes) {
            let Some(adr) = store::find_adr(self.db(), ctx.project_id, id).await? else {
                return Err(ToolError::Invalid(format!(
                    "`{field}` names `{id}`, which is not a record in ADR Hub. Use list_adrs to find its ADR ID."
                )));
            };
            if adr.status == Status::Superseded {
                return Err(ToolError::Invalid(format!(
                    "`{field}` names `{id}`, which is already Superseded. Name the record that replaced it, if the file clashes with that one (get_adr shows it)."
                )));
            }
        }
        if let Some(spec) = &record.spec
            && store::find_spec(self.db(), ctx.project_id, spec).await?.is_none()
        {
            return Err(ToolError::Invalid(format!(
                "`spec` names `{spec}`, which is not a Spec in ADR Hub. Omit it, or use list_specs to find its Spec ID."
            )));
        }
        Ok(())
    }

    async fn settle(&self, args: SettleImportConflictArgs, caller: &Caller) -> Result<String, ToolError> {
        let ctx = self.resolve_to_write(args.repo_path.as_deref(), caller).await?;
        let _deciding = self.shared.deciding.lock().await;
        let conflict = match ObjectId::parse_str(args.conflict_id.trim()) {
            Ok(id) => import_conflict::find(self.db(), id).await?,
            Err(_) => None,
        };
        let conflict = conflict
            .filter(|c| c.project_id == ctx.project_id)
            .ok_or_else(|| ToolError::Invalid("No such Import conflict in this Project.".to_owned()))?;
        let file = &conflict.file;
        let settling = format!("import-conflict:{}", conflict.id);
        // Logged but still open: an earlier settling failed at its last step.
        let logged = !reconciliation::entries(self.db(), &settling).await?.is_empty();
        if logged && conflict.open {
            import_conflict::close(self.db(), conflict.id).await?;
        }
        if logged || !conflict.open {
            return Ok(format!("`{file}` was already settled. Nothing changed."));
        }
        let offered = ImportChoice::offered(conflict.clashes_with.is_some());
        let wanted = args.choice.trim();
        let choice = offered.iter().copied().find(|c| c.as_str() == wanted).ok_or_else(|| {
            let names: Vec<&str> = offered.iter().map(|c| c.as_str()).collect();
            ToolError::Invalid(format!("`choice` must be one of {}, not `{wanted}`.", names.join(", ")))
        })?;
        let outcome = if choice.imports() {
            let mut record = conflict.record.clone();
            if choice == ImportChoice::UseRepo {
                record.supersedes.extend(conflict.clashes_with.clone());
            }
            // One may have been replaced since, e.g. by another file that clashed with it.
            let mut current = Vec::new();
            for id in record.supersedes {
                let adr = store::find_adr(self.db(), ctx.project_id, &id).await?;
                if adr.is_some_and(|adr| adr.status != Status::Superseded) {
                    current.push(id);
                }
            }
            record.supersedes = current;
            let import = store::Import { status: conflict.status, superseded_by: None };
            let adr = store::import_adr(self.db(), ctx.project_id, &ctx.repo.email, &record, &import).await?;
            Outcome::Imported {
                adr_id: adr.adr_id,
                status: adr.status.as_str().to_owned(),
                supersedes: adr.supersedes,
                superseded_by: adr.superseded_by,
            }
        } else {
            Outcome::NotImported
        };
        let answer = match &outcome {
            Outcome::Imported { adr_id, .. } => format!("Imported `{file}` as {adr_id}."),
            _ => format!("Left `{file}` out of ADR Hub; it stays in the repo."),
        };
        let entry = LogEntry {
            task: settling,
            project_id: ctx.project_id,
            file: file.clone(),
            outcome,
            reason: format!("The User chose {}. The Agent was unsure: {}", choice.as_str(), conflict.reason),
            at: mongodb::bson::DateTime::now(),
        };
        reconciliation::record(self.db(), &entry).await?;
        import_conflict::close(self.db(), conflict.id).await?;
        Ok(answer)
    }

    async fn import_spec(
        &self,
        args: ImportSpecFileArgs,
        caller: &Caller,
        task: Option<String>,
    ) -> Result<String, ToolError> {
        let task = task.ok_or_else(|| {
            ToolError::Invalid(
                "import_spec_file is only for the ADR Hub app's reconciliation Tasks.".to_owned(),
            )
        })?;
        let ctx = self
            .resolve_to_write(args.repo_path.as_deref(), caller)
            .await?;
        let (file, reason) = Self::adr_file(&ctx, &args.file, &args.reason)?;
        let _deciding = self.shared.deciding.lock().await;
        if let Some(decision) = reconciliation::already_decided(self.db(), ctx.project_id, &file).await? {
            return Ok(nothing_changed(&file, &decision));
        }
        let content = std::fs::read_to_string(ctx.repo.root.join(&file)).map_err(|e| {
            ToolError::Invalid(format!("`{file}` could not be read as text: {e}."))
        })?;
        let new = store::NewSpec {
            source_path: Some(file.clone()),
            ..CreateSpecArgs {
                repo_path: None,
                functional_name: args.functional_name,
                title: args.title,
                content,
            }
            .validate()?
        };
        let spec = store::create_spec(self.db(), ctx.project_id, &ctx.repo.email, &new).await?;
        reconciliation::record(
            self.db(),
            &LogEntry {
                task,
                project_id: ctx.project_id,
                file,
                outcome: Outcome::SpecImported {
                    spec_id: spec.spec_id.clone(),
                },
                reason,
                at: mongodb::bson::DateTime::now(),
            },
        )
        .await?;
        Ok(render::spec(&spec, &ctx.repo.identifier))
    }

    async fn import_glossary(
        &self,
        args: ImportGlossaryFileArgs,
        caller: &Caller,
        task: Option<String>,
    ) -> Result<String, ToolError> {
        let task = task.ok_or_else(|| {
            ToolError::Invalid(
                "import_glossary_file is only for the ADR Hub app's reconciliation Tasks."
                    .to_owned(),
            )
        })?;
        let mut terms = Vec::new();
        for term in args.concepts {
            let name = required("concept", term.concept)?;
            check_concept_name("concept", &name)?;
            let aliases = tidy_list(term.aliases);
            for alias in &aliases {
                check_concept_name("aliases", alias)?;
            }
            terms.push((name, aliases));
        }
        let ctx = self
            .resolve_to_write(args.repo_path.as_deref(), caller)
            .await?;
        let (file, reason) = Self::adr_file(&ctx, &args.file, &args.reason)?;
        let _deciding = self.shared.deciding.lock().await;
        if let Some(decision) = reconciliation::already_decided(self.db(), ctx.project_id, &file).await? {
            return Ok(nothing_changed(&file, &decision));
        }
        let (db, project, email) = (self.db(), ctx.project_id, ctx.repo.email.as_str());
        let owner_of = |known: &[store::ConceptDoc], name: &str| {
            let key = store::concept_key(name);
            known
                .iter()
                .find(|c| c.keys.contains(&key))
                .map(|c| c.concept.clone())
        };
        let mut touched: Vec<String> = Vec::new();
        let mut report: Vec<String> = Vec::new();
        for (name, aliases) in terms {
            let known = store::concepts(db, project).await?;
            let names: Vec<&String> = std::iter::once(&name).chain(&aliases).collect();
            // The term's own name decides which Concept it is; its Aliases never do.
            let target = owner_of(&known, &name);
            let mut free = Vec::new();
            for n in names {
                match owner_of(&known, n) {
                    Some(owner) if Some(&owner) == target.as_ref() => {}
                    Some(owner) => report.push(format!(
                        "`{n}` already names the Concept {owner}, so it was left out."
                    )),
                    None => free.push(n.clone()),
                }
            }
            let concept = match target {
                Some(concept) => {
                    if !free.is_empty() {
                        store::add_aliases(db, project, &concept, &free, email)
                            .await
                            .map_err(|e| concept_error(e, &concept))?;
                        report.push(format!("Added to {concept}: {}.", free.join(", ")));
                    }
                    concept
                }
                None => {
                    let (first, rest) = free.split_first().expect("the term's own name is free");
                    let created = store::create_concept(db, project, email, first, rest)
                        .await
                        .map_err(|e| concept_error(e, first))?;
                    report.push(format!("Created the Concept {}.", created.concept));
                    created.concept
                }
            };
            if !touched.contains(&concept) {
                touched.push(concept);
            }
        }
        reconciliation::record(
            db,
            &LogEntry {
                task,
                project_id: project,
                file: file.clone(),
                outcome: Outcome::GlossaryImported { concepts: touched },
                reason,
                at: mongodb::bson::DateTime::now(),
            },
        )
        .await?;
        Ok(format!("Imported `{file}`.\n{}", report.join("\n")))
    }

    async fn resolve_sync_conflict(
        &self,
        args: ResolveConflictArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let ctx = self.resolve_to_write(args.repo_path.as_deref(), caller).await?;
        let conflict_id = ObjectId::parse_str(args.conflict_id.trim())
            .map_err(|_| ToolError::Invalid(format!("`{}` is not a conflict id.", args.conflict_id)))?;
        let reason = args.reason.as_deref().map(str::trim).filter(|r| !r.is_empty());
        let local = LocalDb::from_db(self.db().clone());
        let identifier = ctx.repo.identifier.as_str();
        match args.choice.trim().to_ascii_lowercase().as_str() {
            "theirs" => {
                local
                    .resolve_conflict(identifier, conflict_id, Choice::Theirs, reason)
                    .await
                    .map_err(local_error)?;
                Ok("Resolved: the hub's record was kept.".to_owned())
            }
            "superseded" => {
                let conflict = local
                    .begin_superseding(identifier, conflict_id)
                    .await
                    .map_err(local_error)?;
                let new = superseding_args(&conflict).validate()?;
                let adr = match store::create_adr(self.db(), ctx.project_id, &ctx.repo.email, &new).await? {
                    store::Created::New(adr) | store::Created::UpdatedInPlace(adr) => adr,
                };
                local
                    .set_status(identifier, &adr.adr_id, "accepted")
                    .await
                    .map_err(local_error)?;
                local
                    .finish_superseding(identifier, conflict_id, &adr.adr_id, reason)
                    .await
                    .map_err(local_error)?;
                Ok(format!(
                    "Resolved: `{}` now Supersedes `{}` and is accepted.\n**ID:** {}",
                    adr.adr_id, conflict.hub.adr_id, adr.adr_id
                ))
            }
            other => Err(ToolError::Invalid(format!(
                "`choice` must be `theirs` or `superseded`, not `{other}`."
            ))),
        }
    }

    async fn adr_status(&self, args: SetAdrStatusArgs, caller: &Caller) -> Result<String, ToolError> {
        let status = args.status.trim().to_ascii_lowercase();
        if !matches!(status.as_str(), "accepted" | "rejected" | "pending") {
            return Err(ToolError::Invalid(format!(
                "`status` must be accepted, rejected or pending, not `{}`.",
                args.status
            )));
        }
        let ctx = self.resolve_to_write(args.repo_path.as_deref(), caller).await?;
        let found = LocalDb::from_db(self.db().clone())
            .set_status(&ctx.repo.identifier, args.id.trim(), &status)
            .await
            .map_err(local_error)?;
        if found {
            Ok(format!("`{}` is now {status}.", args.id.trim()))
        } else {
            Err(ToolError::Invalid(format!("No record `{}` in this Project.", args.id.trim())))
        }
    }

    async fn rule_checks_accepted(
        &self,
        args: AcceptRuleChecksArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let ctx = self.resolve_to_write(args.repo_path.as_deref(), caller).await?;
        let any = LocalDb::from_db(self.db().clone())
            .accept_rule_checks(&ctx.repo.identifier, args.id.trim())
            .await
            .map_err(local_error)?;
        Ok(if any {
            format!("Accepted the Rule Checks of `{}`.", args.id.trim())
        } else {
            format!("`{}` had no Rule Checks waiting.", args.id.trim())
        })
    }

    async fn record_blocked(
        &self,
        args: RecordBlockedPathsArgs,
        caller: &Caller,
        task: Option<String>,
    ) -> Result<String, ToolError> {
        let task = task.ok_or_else(|| {
            ToolError::Invalid(
                "record_blocked_paths is only for the ADR Hub app's reconciliation Tasks."
                    .to_owned(),
            )
        })?;
        let ctx = self
            .resolve_to_write(args.repo_path.as_deref(), caller)
            .await?;
        let mut detected = Vec::new();
        for p in &args.paths {
            let reason = p.reason.trim();
            if reason.is_empty() {
                return Err(ToolError::Invalid(format!(
                    "Give a `reason` for `{}`; it goes in the change log.",
                    p.path.trim()
                )));
            }
            let input = p.path.trim();
            let mut path = project::repo_relative(&ctx.repo.root, input)?;
            if input.ends_with('/') {
                path.push('/');
            }
            detected.push((path, reason.to_owned()));
        }
        let added = store::add_blocked_paths(
            self.db(),
            &ctx.repo.identifier,
            &detected,
            reconciliation::BlockedPathSource::Detected,
        )
        .await?;
        for (path, reason) in &added {
            reconciliation::record(
                self.db(),
                &LogEntry {
                    task: task.clone(),
                    project_id: ctx.project_id,
                    file: path.clone(),
                    outcome: Outcome::Blocked,
                    reason: reason.clone(),
                    at: mongodb::bson::DateTime::now(),
                },
            )
            .await?;
        }
        if added.is_empty() {
            return Ok("Every path was already recorded.".to_owned());
        }
        let list: Vec<String> = added.iter().map(|(p, _)| format!("`{p}`")).collect();
        Ok(format!("Recorded as Blocked Paths: {}.", list.join(", ")))
    }

    async fn concepts(&self, args: RepoArgs, caller: &Caller) -> Result<String, ToolError> {
        let ctx = self.resolve(args.repo_path.as_deref(), caller).await?;
        let concepts = store::concepts(self.db(), ctx.project_id).await?;
        let project = &ctx.repo.identifier;
        if concepts.is_empty() {
            return Ok(format!("No Concepts in {project} yet."));
        }
        let mut out = format!("Concepts in {project}:\n");
        for c in concepts {
            out.push_str(&format!("- {}", c.concept));
            if !c.aliases.is_empty() {
                out.push_str(&format!(" (aliases: {})", c.aliases.join(", ")));
            }
            out.push('\n');
        }
        Ok(out)
    }

    /// The glossary entry `name` refers to, or an error naming the known Concepts.
    async fn known_concept(&self, ctx: &Ctx, name: &str) -> Result<store::ConceptDoc, ToolError> {
        let known = store::concepts(self.db(), ctx.project_id).await?;
        resolve_concept(ctx, &known, name).cloned()
    }

    async fn new_concept(
        &self,
        args: CreateConceptArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let name = required("concept", args.concept)?;
        check_concept_name("concept", &name)?;
        let aliases = tidy_list(args.aliases);
        for alias in &aliases {
            check_concept_name("aliases", alias)?;
        }
        let ctx = self
            .resolve_to_write(args.repo_path.as_deref(), caller)
            .await?;
        let created =
            store::create_concept(self.db(), ctx.project_id, &ctx.repo.email, &name, &aliases)
                .await
                .map_err(|e| match e {
                    store::ConceptError::Db(e) => ToolError::Db(e),
                    store::ConceptError::Exists { name, owner } => ToolError::ConceptExists {
                        name,
                        owner: owner.concept,
                    },
                    store::ConceptError::Taken { name, owner } => ToolError::NameTaken {
                        name,
                        owner: owner.concept,
                    },
                    store::ConceptError::TooManyAliases => ToolError::Invalid(format!(
                        "`aliases` has more than {} names; a Concept has at most {}, so nothing \
                         was created. Give only the names teammates really use.",
                        store::MAX_ALIASES,
                        store::MAX_ALIASES
                    )),
                })?;
        let mut out = format!(
            "Created Concept {} in {}",
            created.concept, ctx.repo.identifier
        );
        if !created.aliases.is_empty() {
            out.push_str(&format!(" (aliases: {})", created.aliases.join(", ")));
        }
        out.push_str(". Tag Decision Records with this name.");
        Ok(out)
    }

    async fn aliases(
        &self,
        args: AddAliasesArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let aliases = tidy_list(args.aliases);
        if aliases.is_empty() {
            return Err(ToolError::Invalid(
                "`aliases` needs at least one other name for the Concept.".to_owned(),
            ));
        }
        for alias in &aliases {
            check_concept_name("aliases", alias)?;
        }
        let ctx = self
            .resolve_to_write(args.repo_path.as_deref(), caller)
            .await?;
        let known = store::concepts(self.db(), ctx.project_id).await?;
        let entry = resolve_concept(&ctx, &known, &args.concept)?;
        let concept = entry.concept.clone();
        // Names the Concept already has (or that repeat in the batch) are skipped quietly.
        let mut have: Vec<String> = std::iter::once(&entry.concept)
            .chain(&entry.aliases)
            .map(|n| store::concept_key(n))
            .collect();
        let mut new = Vec::new();
        for alias in aliases {
            let key = store::concept_key(&alias);
            if !have.contains(&key) {
                have.push(key);
                new.push(alias);
            }
        }
        if !new.is_empty() {
            // One name never means two Concepts: the Local DB refuses the whole batch if
            // another Concept has any of these names.
            store::add_aliases(self.db(), ctx.project_id, &concept, &new, &ctx.repo.email)
                .await
                .map_err(|e| concept_error(e, &concept))?;
        }
        let updated = self.known_concept(&ctx, &concept).await?;
        Ok(format!(
            "{} now has aliases: {}",
            updated.concept,
            updated.aliases.join(", ")
        ))
    }

    async fn by_concept(
        &self,
        args: ByConceptArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let ctx = self.resolve(args.repo_path.as_deref(), caller).await?;
        let project = &ctx.repo.identifier;
        let concept = self.known_concept(&ctx, &args.concept).await?.concept;
        let adrs = store::adrs_by_concept(
            self.db(),
            ctx.project_id,
            &concept,
            &store::result_statuses(args.include_rejected, args.include_superseded),
        )
        .await?;
        if adrs.is_empty() {
            return Ok(format!(
                "No matching Decision Records tagged {concept} in {project}. Pass \
                 include_rejected or include_superseded to see Rejected or Superseded ones."
            ));
        }
        Ok(format!(
            "Decision Records tagged {concept} in {project}:\n\n{}",
            render::adr_lines(&adrs)
        ))
    }
}

impl AdrHub {
    async fn for_files(
        &self,
        args: ForFilesArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let paths = tidy_list(args.paths);
        if paths.is_empty() {
            return Err(ToolError::Invalid(
                "`paths` needs at least one file or folder you are about to change.".to_owned(),
            ));
        }
        let ctx = self.resolve(args.repo_path.as_deref(), caller).await?;
        let relative = paths
            .iter()
            .map(|p| project::repo_relative(&ctx.repo.root, p))
            .collect::<Result<Vec<_>, _>>()?;
        let adrs = store::adrs_for_files(
            self.db(),
            ctx.project_id,
            &relative,
            &store::result_statuses(args.include_rejected, args.include_superseded),
        )
        .await?;
        let project = &ctx.repo.identifier;
        let shown: Vec<String> = relative.iter().map(|p| format!("`{p}`")).collect();
        let shown = shown.join(", ");
        if adrs.is_empty() {
            return Ok(format!(
                "No matching Decision Records cover {shown} in {project}. Pass include_rejected \
                 or include_superseded to see Rejected or Superseded ones."
            ));
        }
        Ok(format!(
            "Decision Records covering {shown} in {project} (get_adr shows each in full):\n\n{}",
            render::adr_lines(&adrs)
        ))
    }
}

impl AdrHub {
    async fn list(&self, args: ListAdrsArgs, caller: &Caller) -> Result<String, ToolError> {
        let limit = list_limit(args.limit)?;
        let status = match args.status.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => Some(Status::parse(name).ok_or_else(|| {
                ToolError::Invalid(format!(
                    "`status` `{name}` is not a status. Use one of: pending, accepted, \
                     rejected, superseded."
                ))
            })?),
            _ => None,
        };
        let ctx = self.resolve(args.repo_path.as_deref(), caller).await?;
        let concept = match args.concept.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => Some(self.known_concept(&ctx, name).await?.concept),
            _ => None,
        };
        let filter = store::ListFilter {
            concept,
            author: args.mine.then(|| ctx.repo.email.clone()),
            query: args
                .query
                .map(|q| q.trim().to_owned())
                .filter(|q| !q.is_empty()),
            statuses: match status {
                Some(status) => vec![status],
                None => store::result_statuses(args.include_rejected, args.include_superseded),
            },
            limit,
        };
        let (adrs, total) = store::list_adrs(self.db(), ctx.project_id, &filter).await?;
        let project = &ctx.repo.identifier;
        let widen = if status.is_none() && !(args.include_rejected && args.include_superseded) {
            " Pass include_rejected or include_superseded to see Rejected or Superseded ones."
        } else {
            ""
        };
        if adrs.is_empty() {
            return Ok(format!("No matching Decision Records in {project}.{widen}"));
        }
        let shown = adrs.len();
        let narrow = if shown < total {
            " More matched than shown: narrow with query, concept, status or mine."
        } else {
            ""
        };
        Ok(format!(
            "Decision Records in {project}, newest first (showing {shown} of {total}; get_adr \
             shows each in full).{narrow}{widen}\n\n{}",
            render::adr_lines(&adrs)
        ))
    }
}

impl AdrHub {
    async fn new_spec(
        &self,
        args: CreateSpecArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let repo_path = args.repo_path.clone();
        let new = args.validate()?;
        let ctx = self.resolve_to_write(repo_path.as_deref(), caller).await?;
        let spec = store::create_spec(self.db(), ctx.project_id, &ctx.repo.email, &new).await?;
        Ok(render::spec(&spec, &ctx.repo.identifier))
    }

    async fn spec(&self, args: GetSpecArgs, caller: &Caller) -> Result<String, ToolError> {
        let ctx = self.resolve(args.repo_path.as_deref(), caller).await?;
        let id = args.id.trim();
        let spec = store::find_spec(self.db(), ctx.project_id, id)
            .await?
            .ok_or_else(|| ToolError::SpecNotFound {
                id: id.to_owned(),
                project: ctx.repo.identifier.clone(),
            })?;
        Ok(render::spec(&spec, &ctx.repo.identifier))
    }

    async fn specs(
        &self,
        args: ListSpecsArgs,
        caller: &Caller,
    ) -> Result<String, ToolError> {
        let limit = list_limit(args.limit)?;
        let ctx = self.resolve(args.repo_path.as_deref(), caller).await?;
        let query = args
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty());
        let (specs, total) = store::list_specs(self.db(), ctx.project_id, query, limit).await?;
        let project = &ctx.repo.identifier;
        if specs.is_empty() {
            return Ok(format!("No matching Specs in {project}."));
        }
        let shown = specs.len();
        let narrow = if shown < total {
            " More matched than shown: narrow with query."
        } else {
            ""
        };
        Ok(format!(
            "Specs in {project}, newest first (showing {shown} of {total}; get_spec shows each \
             in full).{narrow}\n\n{}",
            render::spec_lines(&specs)
        ))
    }
}

/// How many records a list tool shows when no `limit` is given.
const DEFAULT_LIST_LIMIT: usize = 20;
/// The most records a list tool shows, whatever `limit` asks for.
const MAX_LIST_LIMIT: usize = 50;

/// A list tool's `limit`: the default when omitted, capped at the maximum, never zero.
fn list_limit(limit: Option<u32>) -> Result<usize, ToolError> {
    match limit {
        None => Ok(DEFAULT_LIST_LIMIT),
        Some(0) => Err(ToolError::Invalid(format!(
            "`limit` must be at least 1 (at most {MAX_LIST_LIMIT}); omit it for \
             {DEFAULT_LIST_LIMIT}."
        ))),
        Some(n) => Ok(usize::try_from(n).map_or(MAX_LIST_LIMIT, |n| n.min(MAX_LIST_LIMIT))),
    }
}

/// One tool or prompt the server offers, for showing in the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    pub name: String,
    pub description: String,
    /// Markdown with everything an Agent gets: a tool's parameters, a prompt's full text.
    pub detail: String,
}

/// The instructions every Agent receives when it connects.
pub fn server_instructions() -> &'static str {
    crate::guidance::INSTRUCTIONS
}

/// A tool's input schema as a Markdown table of its parameters.
fn parameters_table(schema: &serde_json::Map<String, serde_json::Value>) -> String {
    use serde_json::Value;
    let Some(Value::Object(properties)) = schema.get("properties") else {
        return "Takes no parameters.".to_owned();
    };
    if properties.is_empty() {
        return "Takes no parameters.".to_owned();
    }
    let required: Vec<&str> = match schema.get("required") {
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    fn type_of(property: &Value) -> String {
        match property.get("type") {
            Some(Value::String(t)) => t.clone(),
            Some(Value::Array(ts)) => ts
                .iter()
                .filter_map(Value::as_str)
                .filter(|t| *t != "null")
                .collect::<Vec<_>>()
                .join(" or "),
            _ => ["anyOf", "oneOf"]
                .iter()
                .find_map(|key| property.get(*key).and_then(Value::as_array))
                .map(|options| {
                    options
                        .iter()
                        .map(type_of)
                        .filter(|t| !t.is_empty() && t != "null")
                        .collect::<Vec<_>>()
                        .join(" or ")
                })
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "object".to_owned()),
        }
    }
    let mut table = "| Parameter | Type | Required | Description |\n|---|---|---|---|\n".to_owned();
    for (name, property) in properties {
        let description = property
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .replace('\n', " ")
            .replace('|', "/");
        let needed = if required.contains(&name.as_str()) { "Yes" } else { "No" };
        table.push_str(&format!("| `{name}` | {} | {needed} | {description} |\n", type_of(property)));
    }
    table
}

/// Every tool the server exposes, sorted by name, with the description Agents see.
pub fn tool_catalog() -> Vec<CatalogEntry> {
    AdrHub::tool_router()
        .list_all()
        .into_iter()
        .map(|tool| CatalogEntry {
            name: tool.name.to_string(),
            description: tool.description.map(|d| d.to_string()).unwrap_or_default(),
            detail: parameters_table(&tool.input_schema),
        })
        .collect()
}

/// Every prompt the server exposes (one per guide topic), with its one-line summary.
pub fn prompt_catalog() -> Vec<CatalogEntry> {
    Topic::ALL
        .iter()
        .map(|t| CatalogEntry {
            name: t.prompt_name().to_owned(),
            description: t.summary().to_owned(),
            detail: t.text(),
        })
        .collect()
}

#[cfg(test)]
mod catalog_tests {
    use super::*;

    #[test]
    fn the_catalog_lists_the_served_tools_with_descriptions_and_one_prompt_per_topic() {
        let tools = tool_catalog();
        assert!(tools.iter().any(|t| t.name == "get_adr"));
        assert!(tools.iter().all(|t| !t.description.is_empty()), "{tools:?}");
        assert!(tools.windows(2).all(|w| w[0].name <= w[1].name));
        let prompts = prompt_catalog();
        assert_eq!(prompts.len(), Topic::ALL.len());
        assert!(prompts.iter().any(|p| p.name == "adr-review"));
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for AdrHub {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_prompts()
                .build(),
        )
        .with_instructions(INSTRUCTIONS)
    }

    /// The Import conflict tools are listed only for those who may use them (ADR 0015): Tasks
    /// that cannot ask the User, and the Mac app.
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut tools = self.tool_router.list_all();
        let (marks, app) = (marks_conflicts(&context.extensions), is_app(&context.extensions));
        tools.retain(|t| match t.name.as_ref() {
            "mark_conflict" => marks,
            "settle_import_conflict" => app,
            _ => true,
        });
        Ok(ListToolsResult::with_all_items(tools))
    }

    /// One prompt per guide topic, so a developer can start the workflow themselves.
    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        Ok(ListPromptsResult::with_all_items(
            Topic::ALL
                .iter()
                .map(|t| Prompt::new(t.prompt_name(), Some(t.summary()), None))
                .collect(),
        ))
    }

    /// The prompt's text is the guide topic's text, word for word.
    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        let topic = Topic::ALL
            .into_iter()
            .find(|t| t.prompt_name() == request.name)
            .ok_or_else(|| {
                let known: Vec<&str> = Topic::ALL.iter().map(|t| t.prompt_name()).collect();
                ErrorData::invalid_params(
                    format!(
                        "There is no prompt `{}`. Use one of: {}.",
                        request.name,
                        known.join(", ")
                    ),
                    None,
                )
            })?;
        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, topic.text())])
                .with_description(topic.summary())
                .into(),
        )
    }
}
