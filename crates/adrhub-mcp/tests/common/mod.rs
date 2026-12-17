//! Test harness: the real server in-process on an ephemeral localhost port, reached over
//! Streamable HTTP with the `rmcp` client. Each test gets a uniquely named MongoDB database
//! (dropped afterwards) and temporary git repos. The only seam is the MCP tool interface;
//! the harness writes to the database only to set up what the Mac app would (linking a Project).

#![allow(dead_code)] // each test binary uses a different subset of the helpers
#![allow(deprecated)] // MCP roots (SEP-2577); the server still supports them as a fallback

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use adrhub_mcp::{Config, RunningServer};
use mongodb::bson::{DateTime, doc};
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

pub const MONGO_URI: &str = "mongodb://localhost:27017/?replicaSet=rs0&directConnection=true";

fn mongo_uri() -> String {
    std::env::var("TEST_MONGO_URI").unwrap_or_else(|_| MONGO_URI.to_owned())
}

pub struct TestEnv {
    pub url: String,
    db_name: String,
    db: mongodb::Database,
    server: Option<RunningServer>,
    dirs: Vec<TempDir>,
}

impl TestEnv {
    pub async fn new() -> Self {
        Self::seeded(|_| async {}).await
    }

    /// Like [`TestEnv::new`], but `seed` writes to the database before the server starts, as
    /// an earlier version of the Mac app would have left it. Setup only.
    pub async fn seeded<F, Fut>(seed: F) -> Self
    where
        F: FnOnce(mongodb::Database) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let db_name = format!("adrhub_mcp_test_{}", uuid::Uuid::new_v4().simple());
        let client = mongodb::Client::with_uri_str(mongo_uri())
            .await
            .expect("connect to test Mongo");
        seed(client.database(&db_name)).await;
        let config = Config {
            mongo_uri: mongo_uri(),
            mongo_db: db_name.clone(),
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
        Self {
            url: format!("http://{}/mcp", server.addr()),
            db: client.database(&db_name),
            db_name,
            server: Some(server),
            dirs: Vec::new(),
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
        self.db
            .collection::<mongodb::bson::Document>("projects")
            .insert_one(doc! { "identifier": identifier, "created_at": DateTime::now() })
            .await
            .expect("link project");
    }

    /// Creates each of `concepts` in the Project of `repo` through create_concept, as an Agent
    /// does before tagging records with them (create_adr refuses unknown tags). Setup only.
    pub async fn create_concepts(&self, repo: &Path, concepts: &[&str]) {
        let agent = self.connect().await;
        for concept in concepts {
            call(
                &agent,
                "create_concept",
                serde_json::json!({ "repo_path": repo, "concept": concept }),
            )
            .await
            .ok();
        }
    }

    /// Sets a Decision Record's status (`accepted` or `rejected`), as the Mac app does after a
    /// merge. Setup only: never use it to verify a result.
    pub async fn set_status(&self, adr_id: &str, status: &str) {
        let result = self
            .db
            .collection::<mongodb::bson::Document>("adrs")
            .update_one(
                doc! { "adr_id": adr_id },
                doc! { "$set": { "status": status, "updated_at": DateTime::now() } },
            )
            .await
            .expect("set status");
        assert_eq!(
            result.matched_count, 1,
            "no record {adr_id} to set status on"
        );
    }

    /// The stored `concepts` document named `concept`: the fields the sync loop reads, which
    /// no tool shows. Only for those fields; everything else is checked through the tools.
    pub async fn concept_doc(&self, concept: &str) -> mongodb::bson::Document {
        self.db
            .collection::<mongodb::bson::Document>("concepts")
            .find_one(doc! { "concept": concept })
            .await
            .expect("read concepts")
            .unwrap_or_else(|| panic!("no Concept {concept} in `concepts`"))
    }

    /// The one stored document in `collection` matching `filter`: for fields only the sync
    /// loop reads (such as `pushed_at`), which no tool shows.
    pub async fn stored(
        &self,
        collection: &str,
        filter: mongodb::bson::Document,
    ) -> mongodb::bson::Document {
        self.db
            .collection::<mongodb::bson::Document>(collection)
            .find_one(filter.clone())
            .await
            .expect("read stored document")
            .unwrap_or_else(|| panic!("nothing in `{collection}` matches {filter}"))
    }

    /// Marks every document in `collection` as accepted by the hub, as the sync loop does after
    /// a push. Setup only.
    pub async fn mark_pushed(&self, collection: &str) {
        self.db
            .collection::<mongodb::bson::Document>(collection)
            .update_many(doc! {}, doc! { "$set": { "pushed_at": DateTime::now() } })
            .await
            .expect("mark pushed");
    }

    /// This test's Local DB, for reading what only the sync loop reads (`pushed_at`).
    pub fn raw_db(&self) -> &mongodb::Database {
        &self.db
    }

    /// The key patterns of `collection`'s indexes.
    pub async fn index_keys(&self, collection: &str) -> Vec<mongodb::bson::Document> {
        use futures_util::TryStreamExt;
        self.db
            .collection::<mongodb::bson::Document>(collection)
            .list_indexes()
            .await
            .expect("list indexes")
            .map_ok(|i| i.keys)
            .try_collect()
            .await
            .expect("read indexes")
    }

    /// An Agent connection that advertises no MCP roots.
    pub async fn connect(&self) -> RunningService<RoleClient, Agent> {
        self.connect_with_roots(None).await
    }

    /// A connection made for one of the Mac app's Tasks (sends the Task header).
    pub async fn connect_as_task(&self, task: &str) -> RunningService<RoleClient, Agent> {
        self.connect_with_header(adrhub_mcp::TASK_HEADER, task).await
    }

    /// A connection made for one of the Mac app's Chats, pinned to `repo` (ADR 0008).
    pub async fn connect_pinned(&self, repo: &Path) -> RunningService<RoleClient, Agent> {
        self.connect_with_header(adrhub_mcp::PROJECT_HEADER, repo.to_str().expect("utf-8 path"))
            .await
    }

    async fn connect_with_header(&self, name: &'static str, value: &str) -> RunningService<RoleClient, Agent> {
        use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
        let headers = std::collections::HashMap::from([(
            http::HeaderName::from_static(name),
            http::HeaderValue::from_str(value).expect("header value"),
        )]);
        let config = StreamableHttpClientTransportConfig::with_uri(self.url.as_str())
            .custom_headers(headers);
        Agent { roots: None }
            .serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("connects")
    }

    /// The Mac app's read access to this test's Local DB.
    pub async fn local_db(&self) -> adrhub_mcp::LocalDb {
        adrhub_mcp::LocalDb::connect(&mongo_uri(), &self.db_name)
            .await
            .expect("local db")
            .with_git_global_config("/dev/null")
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
        let db_name = self.db_name.clone();
        // Drop the test database on a separate runtime; Drop can't await.
        let _ = std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().expect("runtime");
            rt.block_on(async {
                if let Ok(client) = mongodb::Client::with_uri_str(mongo_uri()).await {
                    let _ = client.database(&db_name).drop().await;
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
