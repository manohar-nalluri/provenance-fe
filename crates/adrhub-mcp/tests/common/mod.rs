//! Test harness: the real server in-process on an ephemeral localhost port, reached over
//! Streamable HTTP with the `rmcp` client. Each test gets its own Local DB: a temporary file,
//! or, when `TEST_MONGO_URI` is set, a uniquely named MongoDB database (dropped afterwards);
//! and temporary git repos. The only seam is the MCP tool interface;
//! the harness writes to the database only to set up what the Mac app would (linking a Project).

#![allow(dead_code)] // each test binary uses a different subset of the helpers
#![allow(deprecated)] // MCP roots (SEP-2577); the server still supports them as a fallback

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use adrhub_mcp::{Backend, Config, RunningServer};
use rmcp::{
    ClientHandler, RoleClient, ServiceExt,
    model::{
        CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation, ListRootsResult,
        Root,
    },
    service::{RequestContext, RunningService},
    transport::StreamableHttpClientTransport,
};
use serde_json::Value;
use tempfile::TempDir;

/// MongoDB to test against instead of a file, if any.
fn mongo_uri() -> Option<String> {
    std::env::var("TEST_MONGO_URI").ok().filter(|v| !v.trim().is_empty())
}

pub struct TestEnv {
    pub url: String,
    backend: Backend,
    db: adrhub_mcp::LocalDb,
    /// Projects linked so far, to find a record's Project by.
    linked: std::sync::Mutex<Vec<String>>,
    server: Option<RunningServer>,
    dirs: Vec<TempDir>,
}

impl TestEnv {
    pub async fn new() -> Self {
        let db_dir = TempDir::new().expect("temp dir");
        let backend = match mongo_uri() {
            Some(uri) => Backend::Mongo {
                uri,
                db: format!("adrhub_mcp_test_{}", uuid::Uuid::new_v4().simple()),
            },
            None => Backend::File(db_dir.path().join("local.db")),
        };
        let config = Config {
            backend: backend.clone(),
            port: 0,
            // Keep the developer's own ~/.gitconfig (and its user.email) out of the tests.
            git_global_config: Some(PathBuf::from("/dev/null")),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let server = adrhub_mcp::start(config, listener)
            .await
            .expect("server starts");
        let db = adrhub_mcp::LocalDb::open(&backend)
            .await
            .expect("open the test Local DB")
            .with_git_global_config("/dev/null");
        Self {
            url: format!("http://{}/mcp", server.addr()),
            backend,
            db,
            linked: Default::default(),
            server: Some(server),
            dirs: vec![db_dir],
        }
    }

    /// A temporary directory that is not a git repo.
    pub fn plain_dir(&mut self) -> PathBuf {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().canonicalize().expect("canonical temp dir");
        self.dirs.push(dir);
        path
    }

    /// A temporary git repo with the given `origin` remote and `user.email` (either may be absent).
    pub fn repo(&mut self, origin: Option<&str>, email: Option<&str>) -> PathBuf {
        let path = self.plain_dir();
        git(&path, &["init", "-q"]);
        if let Some(origin) = origin {
            git(&path, &["remote", "add", "origin", origin]);
        }
        if let Some(email) = email {
            git(&path, &["config", "user.email", email]);
        }
        path
    }

    /// Links a Project in the Local DB, as the Mac app does. Setup only.
    pub async fn link_project(&self, identifier: &str) {
        self.db.link_project(identifier).await.expect("link project");
        self.linked.lock().unwrap().push(identifier.to_owned());
    }

    /// Sets a Decision Record's status (`accepted` or `rejected`), as the Mac app does after a
    /// merge. Setup only: never use it to verify a result.
    pub async fn set_status(&self, adr_id: &str, status: &str) {
        let linked = self.linked.lock().unwrap().clone();
        let mut found = false;
        for identifier in &linked {
            found |= self.db.set_status(identifier, adr_id, status).await.expect("set status");
        }
        assert!(found, "no record {adr_id} to set status on");
    }

    /// An Agent connection that advertises no MCP roots.
    pub async fn connect(&self) -> RunningService<RoleClient, Agent> {
        self.connect_with_roots(None).await
    }

    /// A connection made for one of the Mac app's Tasks (sends the Task header).
    pub async fn connect_as_task(&self, task: &str) -> RunningService<RoleClient, Agent> {
        use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
        let headers = std::collections::HashMap::from([(
            http::HeaderName::from_static(adrhub_mcp::TASK_HEADER),
            http::HeaderValue::from_str(task).expect("header value"),
        )]);
        let config = StreamableHttpClientTransportConfig::with_uri(self.url.as_str()).custom_headers(headers);
        Agent { roots: None }
            .serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("task connects")
    }

    /// The Mac app's read access to this test's Local DB.
    pub async fn local_db(&self) -> adrhub_mcp::LocalDb {
        self.db.clone()
    }

    /// An Agent connection whose client advertises these MCP roots (None = no roots capability).
    pub async fn connect_with_roots(
        &self,
        roots: Option<Vec<PathBuf>>,
    ) -> RunningService<RoleClient, Agent> {
        let transport = StreamableHttpClientTransport::from_uri(self.url.as_str());
        Agent { roots }
            .serve(transport)
            .await
            .expect("agent connects")
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.shutdown();
        }
        // A file goes with its temp dir; a MongoDB test database is dropped.
        let Backend::Mongo { uri, db } = self.backend.clone() else { return };
        // On a separate runtime; Drop can't await.
        let _ = std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("runtime");
            rt.block_on(async {
                if let Ok(client) = mongodb::Client::with_uri_str(&uri).await {
                    let _ = client.database(&db).drop().await;
                }
            });
        })
        .join();
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

/// The test Agent: an MCP client that optionally advertises roots.
#[derive(Clone)]
pub struct Agent {
    roots: Option<Vec<PathBuf>>,
}

impl ClientHandler for Agent {
    fn get_info(&self) -> ClientConfig {
        let capabilities = if self.roots.is_some() {
            ClientCapabilities::builder().enable_roots().build()
        } else {
            ClientCapabilities::default()
        };
        ClientConfig::new(
            capabilities,
            Implementation::new("adrhub-test-agent", "0.0.0"),
        )
    }

    async fn list_roots(
        &self,
        _context: RequestContext<RoleClient>,
    ) -> Result<ListRootsResult, rmcp::ErrorData> {
        let roots = self
            .roots
            .iter()
            .flatten()
            .map(|p| Root::new(url::Url::from_file_path(p).expect("file url").to_string()))
            .collect();
        Ok(ListRootsResult::new(roots))
    }
}

/// What a tool call returned: whether it was a tool error, and its text.
#[derive(Debug)]
pub struct ToolOutput {
    pub is_error: bool,
    pub text: String,
}

impl ToolOutput {
    #[track_caller]
    pub fn ok(self) -> String {
        assert!(
            !self.is_error,
            "expected success, got tool error: {}",
            self.text
        );
        self.text
    }

    #[track_caller]
    pub fn err(self) -> String {
        assert!(self.is_error, "expected a tool error, got: {}", self.text);
        self.text
    }
}

/// `create_adr` arguments made valid under "Spec first": when `args` names neither a `spec`
/// nor anything it `supersedes`, creates a Spec in the same repo (via `create_spec`, as an
/// Agent would) and cites it. For tests whose subject is not the Spec rule itself.
pub async fn with_spec(agent: &RunningService<RoleClient, Agent>, mut args: Value) -> Value {
    let map = args
        .as_object_mut()
        .expect("create_adr arguments are an object");
    let revises = map
        .get("supersedes")
        .and_then(Value::as_array)
        .is_some_and(|s| !s.is_empty());
    if map.contains_key("spec") || revises {
        return args;
    }
    let mut spec_args = serde_json::json!({
        "functional_name": "behind-the-decision",
        "title": "Spec behind the decision",
        "content": "## Behaviour\n\nAs decided.",
    });
    if let Some(repo) = map.get("repo_path") {
        spec_args["repo_path"] = repo.clone();
    }
    let text = call(agent, "create_spec", spec_args).await.ok();
    let id = text
        .lines()
        .find_map(|l| l.strip_prefix("**ID:** "))
        .unwrap_or_else(|| panic!("no ID line in: {text}"))
        .trim()
        .trim_matches('`')
        .to_owned();
    map.insert("spec".to_owned(), Value::String(id));
    args
}

/// Calls a tool the way an Agent would.
pub async fn call(
    agent: &RunningService<RoleClient, Agent>,
    tool: &str,
    args: Value,
) -> ToolOutput {
    let arguments = match args {
        Value::Object(map) => map,
        Value::Null => Default::default(),
        other => panic!("tool arguments must be an object, got {other}"),
    };
    let result = agent
        .call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments))
        .await
        .unwrap_or_else(|e| panic!("calling {tool} failed at the protocol level: {e}"));
    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    ToolOutput {
        is_error: result.is_error.unwrap_or(false),
        text,
    }
}
