//! **Temporary.** The tools a reconciliation Task or Chat started by the app uses to read
//! and change ADRs (Manohar-ADR-002), plus the permission prompt tool headless runs need.
//! The project's MCP server is `adrhub-mcp` (Streamable HTTP, Local DB); these tools move
//! onto it once its model covers reconciliation (local versus hub ADRs, Reject, a Task's
//! change log), and this crate is then removed.
//!
//! Speaks JSON-RPC 2.0, one message per line, over any reader and writer.
//! Writes apply to the local store immediately, with no review step. When the caller
//! is a Task, every write is appended to that Task's change log with the Agent's reason.

use std::{
    io::{self, BufRead, Write},
    sync::Arc,
};

use adrhub_domain::{Adr, AdrId, AdrRef, Origin, ProjectId, Status};
use adrhub_store::{AdrStore, Change, StoreError, StoredAdr, TaskJournal};
use serde::Deserialize;
use serde_json::{json, Value};

/// The server name the Agent sees; tools appear as `mcp__provenance__<tool>`.
pub const SERVER_NAME: &str = "provenance";
/// The permission prompt tool, as passed to `--permission-prompt-tool`.
pub const PERMISSION_PROMPT_TOOL: &str = "mcp__provenance__permission_prompt";

const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

/// Who is calling the tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    Chat,
    /// A Task, named by its Conversation id; its writes are logged.
    Task { conversation_id: String },
}

pub struct AdrToolServer {
    store: Arc<dyn AdrStore>,
    journal: Arc<dyn TaskJournal>,
    project: ProjectId,
    caller: Caller,
}

/// A tool failure, reported to the Agent as a tool result with `isError`.
struct ToolError(String);

impl From<StoreError> for ToolError {
    fn from(e: StoreError) -> Self {
        Self(e.to_string())
    }
}

impl From<serde_json::Error> for ToolError {
    fn from(e: serde_json::Error) -> Self {
        Self(format!("invalid arguments: {e}"))
    }
}

type ToolResult = Result<Value, ToolError>;

impl AdrToolServer {
    pub fn new(store: Arc<dyn AdrStore>, journal: Arc<dyn TaskJournal>, project: ProjectId, caller: Caller) -> Self {
        Self { store, journal, project, caller }
    }

    /// Serve until `input` ends.
    pub fn serve(&self, input: impl BufRead, mut output: impl Write) -> io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Some(reply) = self.handle(&line) {
                writeln!(output, "{reply}")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// Handle one JSON-RPC message; notifications get no reply.
    pub fn handle(&self, message: &str) -> Option<String> {
        let request: Value = match serde_json::from_str(message) {
            Ok(v) => v,
            Err(e) => return Some(error_reply(Value::Null, -32700, &format!("parse error: {e}"))),
        };
        let id = request.get("id").cloned()?;
        let method = request.get("method").and_then(Value::as_str).unwrap_or_default();
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => {
                let version =
                    params.get("protocolVersion").and_then(Value::as_str).unwrap_or(DEFAULT_PROTOCOL_VERSION);
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({"tools": tool_definitions()}),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match self.call_tool(name, args) {
                    Ok(value) => json!({"content": [{"type": "text", "text": value.to_string()}]}),
                    Err(ToolError(message)) => {
                        json!({"content": [{"type": "text", "text": message}], "isError": true})
                    }
                }
            }
            other => return Some(error_reply(id, -32601, &format!("method not found: {other}"))),
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string())
    }

    fn call_tool(&self, name: &str, args: Value) -> ToolResult {
        match name {
            "list_local_adrs" => self.list(Origin::Local),
            "list_hub_adrs" => self.list(Origin::Hub),
            "read_adr" => self.read(serde_json::from_value(args)?),
            "create_adr" => self.create(serde_json::from_value(args)?),
            "supersede_adrs" => self.supersede(serde_json::from_value(args)?),
            "reject_local_adr" => self.reject(serde_json::from_value(args)?),
            "permission_prompt" => Ok(permission_decision(serde_json::from_value(args)?)),
            other => Err(ToolError(format!("unknown tool: {other}"))),
        }
    }

    fn list(&self, origin: Origin) -> ToolResult {
        let adrs = self.store.list(&self.project, origin)?;
        for s in &adrs {
            self.seen(s)?;
        }
        Ok(json!({"adrs": adrs.iter().map(|s| summary(&s.adr)).collect::<Vec<_>>()}))
    }

    fn read(&self, args: AdrRef) -> ToolResult {
        let stored = self.fetch(&args)?;
        self.seen(&stored)?;
        let mut value = summary(&stored.adr);
        value["body"] = json!(stored.adr.body);
        Ok(value)
    }

    fn create(&self, args: CreateArgs) -> ToolResult {
        let reference = AdrRef { origin: Origin::Local, id: args.id.clone() };
        if self.store.get(&self.project, &reference)?.is_some() {
            return Err(ToolError(format!("local ADR {} already exists", args.id)));
        }
        let adr = Adr {
            project: self.project.clone(),
            origin: Origin::Local,
            id: args.id,
            title: args.title,
            status: args.status.unwrap_or(Status::Pending),
            affects: args.affects,
            supersedes: vec![],
            superseded_by: vec![],
            body: args.body,
            file: None,
        };
        let what = format!("Created with Status {:?}", adr.status);
        self.write(adr, what, &args.reason)?;
        Ok(json!({"created": reference}))
    }

    fn supersede(&self, args: SupersedeArgs) -> ToolResult {
        if args.replaced.is_empty() {
            return Err(ToolError("replaced must name at least one ADR".into()));
        }
        // Check everything first so a bad reference changes nothing.
        let mut newer = self.fetch(&args.newer)?.adr;
        let mut replaced = Vec::new();
        for r in &args.replaced {
            if *r == args.newer {
                return Err(ToolError(format!("{r} cannot Supersede itself")));
            }
            replaced.push(self.fetch(r)?.adr);
        }

        for r in &args.replaced {
            if !newer.supersedes.contains(r) {
                newer.supersedes.push(r.clone());
            }
        }
        let list = args.replaced.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
        self.write(newer, format!("Supersedes {list}"), &args.reason)?;

        for mut old in replaced {
            let before = old.status;
            old.status = Status::Superseded;
            if !old.superseded_by.contains(&args.newer) {
                old.superseded_by.push(args.newer.clone());
            }
            let what = format!("Status {before:?} → Superseded, Superseded by {}", args.newer);
            self.write(old, what, &args.reason)?;
        }
        Ok(json!({"superseded": args.replaced, "by": args.newer}))
    }

    fn reject(&self, args: RejectArgs) -> ToolResult {
        let reference = AdrRef { origin: Origin::Local, id: args.id };
        let mut adr = self.fetch(&reference)?.adr;
        let before = adr.status;
        adr.status = Status::Rejected;
        // Only the stored Status changes; the ADR's file in the checkout is never touched.
        self.write(adr, format!("Status {before:?} → Rejected, left out of the Initial Upload"), &args.reason)?;
        Ok(json!({"rejected": reference}))
    }

    fn fetch(&self, r: &AdrRef) -> Result<StoredAdr, ToolError> {
        self.store.get(&self.project, r)?.ok_or_else(|| ToolError(format!("no {r} ADR in this Project")))
    }

    fn write(&self, adr: Adr, what: String, why: &str) -> Result<(), ToolError> {
        let reference = adr.reference();
        let revision = self.store.put(adr)?;
        if let Caller::Task { conversation_id } = &self.caller {
            self.journal.record_change(conversation_id, Change { adr: reference.clone(), what, why: why.to_owned() })?;
            self.journal.record_seen(conversation_id, &reference, revision)?;
        }
        Ok(())
    }

    fn seen(&self, stored: &StoredAdr) -> Result<(), ToolError> {
        if let Caller::Task { conversation_id } = &self.caller {
            self.journal.record_seen(conversation_id, &stored.adr.reference(), stored.revision)?;
        }
        Ok(())
    }
}

/// Build the server from its command line:
/// `--data-dir <dir> --project <Project Identifier> [--task <Conversation id>]`.
/// The data folder holds the store shared with the app (see [`adrhub_store::FileStore`]).
pub fn server_from_args(args: impl IntoIterator<Item = String>) -> Result<AdrToolServer, String> {
    let (mut project, mut data_dir) = (None, None);
    let mut caller = Caller::Chat;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--project" => project = args.next(),
            "--data-dir" => data_dir = args.next(),
            "--task" => caller = Caller::Task { conversation_id: args.next().ok_or("--task needs a value")? },
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let project = project.ok_or("missing --project")?;
    let store = Arc::new(adrhub_store::FileStore::new(data_dir.ok_or("missing --data-dir")?));
    Ok(AdrToolServer::new(store.clone(), store, ProjectId(project), caller))
}

/// Serve on stdin/stdout; see [`server_from_args`] for the arguments.
pub fn run_stdio(args: impl IntoIterator<Item = String>) -> io::Result<()> {
    let server = server_from_args(args).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    server.serve(io::stdin().lock(), io::stdout().lock())
}

#[derive(Deserialize)]
struct CreateArgs {
    id: AdrId,
    title: String,
    #[serde(default)]
    status: Option<Status>,
    #[serde(default)]
    affects: Vec<String>,
    #[serde(default)]
    body: String,
    reason: String,
}

#[derive(Deserialize)]
struct SupersedeArgs {
    newer: AdrRef,
    replaced: Vec<AdrRef>,
    reason: String,
}

#[derive(Deserialize)]
struct RejectArgs {
    id: AdrId,
    reason: String,
}

#[derive(Deserialize)]
struct PermissionArgs {
    tool_name: String,
}

/// The permission prompt tool is only configured for Tasks, which never get extra
/// permissions: every request is denied, never turned into a Question.
fn permission_decision(args: PermissionArgs) -> Value {
    json!({
        "behavior": "deny",
        "message": format!(
            "Provenance Tasks run with read-only tools and the ADR tools only; {} is not allowed.",
            args.tool_name
        ),
    })
}

fn summary(adr: &Adr) -> Value {
    json!({
        "origin": adr.origin,
        "id": adr.id,
        "title": adr.title,
        "status": adr.status,
        "affects": adr.affects,
        "supersedes": adr.supersedes,
        "superseded_by": adr.superseded_by,
    })
}

fn error_reply(id: Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

fn tool_definitions() -> Value {
    let adr_ref = json!({
        "type": "object",
        "properties": {
            "origin": {"type": "string", "enum": ["local", "hub"]},
            "id": {"type": "string", "description": "The ADR ID, e.g. Sam_ADR_001"}
        },
        "required": ["origin", "id"]
    });
    let reason = json!({"type": "string", "description": "Why you are making this change; recorded in the change log."});
    json!([
        {
            "name": "list_local_adrs",
            "description": "List the Project's local ADRs (not yet uploaded to the hub).",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "list_hub_adrs",
            "description": "List the ADRs already on the hub for this Project.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "read_adr",
            "description": "Read one ADR in full. Local and hub ADRs may share an ADR ID, so give the origin.",
            "inputSchema": adr_ref
        },
        {
            "name": "create_adr",
            "description": "Create a new local ADR. Applies immediately.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "title": {"type": "string"},
                    "status": {"type": "string", "enum": ["Pending", "Accepted", "Rejected", "Superseded"]},
                    "affects": {"type": "array", "items": {"type": "string"}},
                    "body": {"type": "string"},
                    "reason": reason
                },
                "required": ["id", "title", "reason"]
            }
        },
        {
            "name": "supersede_adrs",
            "description": "Make one ADR Supersede one or more others. Each replaced ADR becomes Superseded. Applies immediately.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "newer": adr_ref,
                    "replaced": {"type": "array", "items": adr_ref, "minItems": 1},
                    "reason": reason
                },
                "required": ["newer", "replaced", "reason"]
            }
        },
        {
            "name": "reject_local_adr",
            "description": "Mark a local ADR Rejected so it is left out of the Initial Upload. Its file stays in the repo. Applies immediately.",
            "inputSchema": {
                "type": "object",
                "properties": {"id": {"type": "string"}, "reason": reason},
                "required": ["id", "reason"]
            }
        },
        {
            "name": "permission_prompt",
            "description": "Permission decisions for unattended runs. Not for direct use.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool_name": {"type": "string"},
                    "input": {"type": "object"},
                    "tool_use_id": {"type": "string"}
                },
                "required": ["tool_name", "input"]
            }
        }
    ])
}
