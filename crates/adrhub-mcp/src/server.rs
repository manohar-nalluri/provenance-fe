//! The MCP server: tools Agents call, each resolving its Project per call (ADR 0005).

use std::{path::PathBuf, sync::Arc};

use mongodb::{Database, bson::oid::ObjectId};
use rmcp::{
    ErrorData, Peer, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    error::{ToolError, respond},
    guidance::INSTRUCTIONS,
    ids,
    project::{self, RepoInfo},
    render,
    store::{self, NewAdr},
};

/// Shared by every connection.
pub(crate) struct Shared {
    pub db: Database,
    pub git_global_config: Option<PathBuf>,
    /// Set once the indexes writes rely on exist; retried on the next write if creating them failed.
    pub indexes: tokio::sync::OnceCell<()>,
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

    fn db(&self) -> &Database {
        &self.shared.db
    }

    /// Resolves the call's Project from `repo_path`, else the client's first MCP root.
    async fn resolve(
        &self,
        repo_path: Option<&str>,
        peer: &Peer<RoleServer>,
    ) -> Result<Ctx, ToolError> {
        let path = match repo_path.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => PathBuf::from(p),
            None => first_root(peer).await?,
        };
        let repo = project::read_repo(&path, self.shared.git_global_config.as_deref()).await?;
        let project = store::find_project(self.db(), &repo.identifier)
            .await?
            .ok_or_else(|| ToolError::ProjectNotLinked(repo.identifier.clone()))?;
        Ok(Ctx {
            project_id: project.id,
            repo,
        })
    }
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
    /// Domain Concepts this decision is about (at least one). Use names from get_concepts;
    /// new ones are added to the Concept Glossary.
    pub concepts: Vec<String>,
    /// Short, checkable statements the decision imposes on code.
    #[serde(default)]
    pub rules: Vec<String>,
    /// Spec ID of the Spec this decision came out of, if any.
    #[serde(default)]
    pub spec: Option<String>,
    /// ADR IDs of the records this one replaces. Records are never edited: to revise a
    /// decision, create a new record that Supersedes the old one. Each named record must exist
    /// and not already be Superseded; it becomes Superseded at once. Any status, any author.
    #[serde(default)]
    pub supersedes: Vec<String>,
}

impl CreateAdrArgs {
    /// Checks and tidies the input; errors name the field to fix.
    fn validate(self) -> Result<NewAdr, ToolError> {
        let functional_name = ids::functional_name(&self.functional_name).ok_or_else(|| {
            ToolError::Invalid(
                "`functional_name` has no letters or digits. Give a short name for what the \
                 decision is about, e.g. \"round-tax-per-line\"."
                    .to_owned(),
            )
        })?;
        let required = |field: &str, value: String| {
            let value = value.trim().to_owned();
            if value.is_empty() {
                Err(ToolError::Invalid(format!("`{field}` must not be blank.")))
            } else {
                Ok(value)
            }
        };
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
            concepts: non_empty("concepts", "Concept (see get_concepts)", self.concepts)?,
            rules: tidy_list(self.rules),
            spec: self
                .spec
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty()),
            supersedes: tidy_list(self.supersedes),
        })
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
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.adr(args, &peer).await))
    }

    #[tool(
        description = "Show the whole Supersede Chain of an ADR ID as an indented tree, oldest \
        to newest: every record it replaced and every record that replaced it, each with its \
        status, title and what it Supersedes. Use to see how and why a decision changed, \
        including Rejected attempts."
    )]
    async fn get_adr_history(
        &self,
        Parameters(args): Parameters<GetAdrArgs>,
        peer: Peer<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.history(args, &peer).await))
    }

    #[tool(
        description = "Record a new architecture decision in ADR Hub (never as a file in the repo). \
        Use when an interview or task settles a decision. Give a Functional Name and the \
        content; the server mints the ADR ID, stores the record as pending and returns it. \
        To revise a decision, pass the old ADR IDs in `supersedes`. \
        Cite the returned ADR ID in code comments next to the code that implements it. Records \
        are never edited."
    )]
    async fn create_adr(
        &self,
        Parameters(args): Parameters<CreateAdrArgs>,
        peer: Peer<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.create(args, &peer).await))
    }

    #[tool(
        description = "List every Concept in the Project's Concept Glossary with its Aliases. \
        Use at the start of an interview or before naming Concepts on a new Decision Record, so \
        you use the team's names for things."
    )]
    async fn get_concepts(
        &self,
        Parameters(args): Parameters<RepoArgs>,
        peer: Peer<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        Ok(respond(self.concepts(args, &peer).await))
    }
}

impl AdrHub {
    /// The record asked for by `args.id`, and the Project's context.
    async fn asked_adr(
        &self,
        args: &GetAdrArgs,
        peer: &Peer<RoleServer>,
    ) -> Result<(Ctx, store::AdrDoc), ToolError> {
        let ctx = self.resolve(args.repo_path.as_deref(), peer).await?;
        let id = args.id.trim();
        let adr = store::find_adr(self.db(), ctx.project_id, id)
            .await?
            .ok_or_else(|| ToolError::AdrNotFound {
                id: id.to_owned(),
                project: ctx.repo.identifier.clone(),
            })?;
        Ok((ctx, adr))
    }

    async fn adr(&self, args: GetAdrArgs, peer: &Peer<RoleServer>) -> Result<String, ToolError> {
        let (ctx, asked) = self.asked_adr(&args, peer).await?;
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
        peer: &Peer<RoleServer>,
    ) -> Result<String, ToolError> {
        let (ctx, asked) = self.asked_adr(&args, peer).await?;
        let asked_id = asked.adr_id.clone();
        let latest = store::latest_in_chain(self.db(), ctx.project_id, asked).await?;
        let tree = store::supersede_tree(self.db(), ctx.project_id, latest).await?;
        Ok(render::history(&tree, &asked_id, &ctx.repo.identifier))
    }

    async fn create(
        &self,
        args: CreateAdrArgs,
        peer: &Peer<RoleServer>,
    ) -> Result<String, ToolError> {
        let repo_path = args.repo_path.clone();
        let new = args.validate()?;
        let ctx = self.resolve(repo_path.as_deref(), peer).await?;
        self.shared
            .indexes
            .get_or_try_init(|| store::ensure_indexes(self.db()))
            .await?;
        let adr = store::create_adr(self.db(), ctx.project_id, &ctx.repo.email, &new).await?;
        Ok(render::adr(&adr, &ctx.repo.identifier))
    }

    async fn concepts(&self, args: RepoArgs, peer: &Peer<RoleServer>) -> Result<String, ToolError> {
        let ctx = self.resolve(args.repo_path.as_deref(), peer).await?;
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
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for AdrHub {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(INSTRUCTIONS)
    }
}
