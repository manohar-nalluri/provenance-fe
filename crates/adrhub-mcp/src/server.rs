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
    project::{self, RepoInfo},
    store,
};

/// Shared by every connection.
pub(crate) struct Shared {
    pub db: Database,
    pub git_global_config: Option<PathBuf>,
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
    async fn resolve(&self, repo_path: Option<&str>, peer: &Peer<RoleServer>) -> Result<Ctx, ToolError> {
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
    let root = roots.roots.into_iter().next().ok_or(ToolError::NoRepoPath)?;
    url::Url::parse(&root.uri)
        .ok()
        .filter(|u| u.scheme() == "file")
        .and_then(|u| u.to_file_path().ok())
        .ok_or(ToolError::RootNotAFolder(root.uri))
}

#[tool_router]
impl AdrHub {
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
