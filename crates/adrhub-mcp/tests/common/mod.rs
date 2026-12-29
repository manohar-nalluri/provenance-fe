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
use mongodb::bson::{Bson, DateTime, Document, doc};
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
    std::env::var("TEST_MONGO_URI")
        .ok()
        .filter(|v| !v.trim().is_empty())
}

/// Whether the tests run against MongoDB (`TEST_MONGO_URI`) rather than a Local DB file.
pub fn on_mongo() -> bool {
    mongo_uri().is_some()
}

/// Skips the rest of a test unless it runs against MongoDB: for what only MongoDB has (an old
/// `glossary` collection, MongoDB's own indexes, views).
#[macro_export]
macro_rules! mongo_only {
    () => {
        if !common::on_mongo() {
            eprintln!("skipped: MongoDB only (set TEST_MONGO_URI to run it)");
            return;
        }
    };
}

fn fresh_db_name() -> String {
    format!("adrhub_mcp_test_{}", uuid::Uuid::new_v4().simple())
}

/// A collection's table in the Local DB file (only names the schema has).
fn file_table(collection: &str) -> &str {
    const TABLES: [&str; 7] = [
        "users",
        "projects",
        "links",
        "adrs",
        "specs",
        "concepts",
        "reconciliation_log",
    ];
    assert!(
        TABLES.contains(&collection),
        "`{collection}` is not a Local DB collection"
    );
    collection
}

/// Every document of `collection` in the Local DB file at `path`, oldest insert first.
fn file_docs(path: &Path, collection: &str) -> Vec<Document> {
    let conn = rusqlite::Connection::open(path).expect("open the test Local DB file");
    let mut statement = conn
        .prepare(&format!(
            "SELECT doc FROM {} ORDER BY rowid",
            file_table(collection)
        ))
        .expect("query the Local DB file");
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("read the Local DB file")
        .map(|json| {
            let value: Value = serde_json::from_str(&json.expect("row")).expect("JSON document");
            match Bson::try_from(value).expect("Extended JSON") {
                Bson::Document(doc) => doc,
                other => panic!("not a document: {other}"),
            }
        })
        .collect()
}

pub struct TestEnv {
    pub url: String,
    backend: Backend,
    db: adrhub_mcp::LocalDb,
    /// The MongoDB database, when testing against MongoDB.
    mongo: Option<mongodb::Database>,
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
                db: fresh_db_name(),
            },
            None => Backend::File(db_dir.path().join("local.db")),
        };
        Self::start(backend, db_dir).await
    }

    /// Like [`TestEnv::new`], but on MongoDB only, where `seed` writes to the database before
    /// the server starts, as an earlier version of the Mac app would have left it. Setup only;
    /// tests that use it start with [`mongo_only!`].
    pub async fn seeded<F, Fut>(seed: F) -> Self
    where
        F: FnOnce(mongodb::Database) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let uri =
            mongo_uri().expect("TestEnv::seeded needs TEST_MONGO_URI (start with mongo_only!)");
        let db = fresh_db_name();
        let client = mongodb::Client::with_uri_str(&uri)
            .await
            .expect("connect to test Mongo");
        seed(client.database(&db)).await;
        Self::start(
            Backend::Mongo { uri, db },
            TempDir::new().expect("temp dir"),
        )
        .await
    }

    async fn start(backend: Backend, db_dir: TempDir) -> Self {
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
        let mongo = match &backend {
            Backend::Mongo { uri, db } => Some(
                mongodb::Client::with_uri_str(uri)
                    .await
                    .expect("connect to test Mongo")
                    .database(db),
            ),
            Backend::File(_) => None,
        };
        Self {
            url: format!("http://{}/mcp", server.addr()),
            backend,
            db,
            mongo,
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
        self.db
            .link_project(identifier)
            .await
            .expect("link project");
        self.linked.lock().unwrap().push(identifier.to_owned());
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
        let linked = self.linked.lock().unwrap().clone();
        let mut found = false;
        for identifier in &linked {
            found |= self
                .db
                .set_status(identifier, adr_id, status)
                .await
                .expect("set status");
        }
        assert!(found, "no record {adr_id} to set status on");
    }

    /// The stored `concepts` document named `concept`: the fields the sync loop reads, which
    /// no tool shows. Only for those fields; everything else is checked through the tools.
    pub async fn concept_doc(&self, concept: &str) -> Document {
        self.stored("concepts", doc! { "concept": concept }).await
    }

    /// The one stored document in `collection` matching `filter` (top-level fields, equal):
    /// for fields only the sync loop reads (such as `pushed_at`), which no tool shows.
    pub async fn stored(&self, collection: &str, filter: Document) -> Document {
        let found = match &self.backend {
            Backend::Mongo { .. } => self
                .raw_db()
                .collection::<Document>(collection)
                .find_one(filter.clone())
                .await
                .expect("read stored document"),
            Backend::File(path) => file_docs(path, collection)
                .into_iter()
                .find(|d| filter.iter().all(|(k, v)| d.get(k) == Some(v))),
        };
        found.unwrap_or_else(|| panic!("nothing in `{collection}` matches {filter}"))
    }

    /// The documents of `collection` the hub has not accepted yet (`pushed_at` null or
    /// missing), found the way the sync loop looks for them.
    pub async fn unsent(&self, collection: &str) -> Vec<Document> {
        match &self.backend {
            Backend::Mongo { .. } => {
                use futures_util::TryStreamExt;
                self.raw_db()
                    .collection::<Document>(collection)
                    .find(doc! { "pushed_at": null })
                    .await
                    .expect("find unsent")
                    .try_collect()
                    .await
                    .expect("read unsent")
            }
            Backend::File(path) => file_docs(path, collection)
                .into_iter()
                .filter(|d| matches!(d.get("pushed_at"), None | Some(Bson::Null)))
                .collect(),
        }
    }

    /// Marks every document in `collection` as accepted by the hub, as the sync loop does after
    /// a push. Setup only.
    pub async fn mark_pushed(&self, collection: &str) {
        match &self.backend {
            Backend::Mongo { .. } => {
                self.raw_db()
                    .collection::<Document>(collection)
                    .update_many(doc! {}, doc! { "$set": { "pushed_at": DateTime::now() } })
                    .await
                    .expect("mark pushed");
            }
            Backend::File(path) => {
                let now = DateTime::now().try_to_rfc3339_string().expect("now");
                rusqlite::Connection::open(path)
                    .expect("open the test Local DB file")
                    .execute(
                        &format!(
                            "UPDATE {} SET doc = json_set(doc, '$.pushed_at', json(?1))",
                            file_table(collection)
                        ),
                        [serde_json::json!({ "$date": now }).to_string()],
                    )
                    .expect("mark pushed");
            }
        }
    }

    /// This test's MongoDB database (MongoDB only).
    pub fn raw_db(&self) -> &mongodb::Database {
        self.mongo
            .as_ref()
            .expect("raw_db is MongoDB only; start the test with mongo_only!")
    }

    /// The key patterns of `collection`'s MongoDB indexes (MongoDB only).
    pub async fn index_keys(&self, collection: &str) -> Vec<Document> {
        use futures_util::TryStreamExt;
        self.raw_db()
            .collection::<Document>(collection)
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
        self.connect_with_headers(&[(adrhub_mcp::TASK_HEADER, task)]).await
    }

    /// A Task over ACP, which marks Import conflicts instead of asking (ADR 0015).
    pub async fn connect_as_acp_task(&self, task: &str) -> RunningService<RoleClient, Agent> {
        self.connect_with_headers(&[(adrhub_mcp::TASK_HEADER, task), (adrhub_mcp::IMPORT_CONFLICTS_HEADER, "1")])
            .await
    }

    /// The Mac app's own connection.
    pub async fn connect_as_app(&self) -> RunningService<RoleClient, Agent> {
        self.connect_with_headers(&[(adrhub_mcp::APP_HEADER, "provenance")]).await
    }

    /// A connection made for one of the Mac app's Chats, pinned to `repo` (ADR 0008).
    pub async fn connect_pinned(&self, repo: &Path) -> RunningService<RoleClient, Agent> {
        self.connect_with_headers(&[(adrhub_mcp::PROJECT_HEADER, repo.to_str().expect("utf-8 path"))])
            .await
    }

    async fn connect_with_headers(&self, headers: &[(&'static str, &str)]) -> RunningService<RoleClient, Agent> {
        use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
        let headers: std::collections::HashMap<_, _> = headers
            .iter()
            .map(|(name, value)| {
                (http::HeaderName::from_static(name), http::HeaderValue::from_str(value).expect("header value"))
            })
            .collect();
        let config = StreamableHttpClientTransportConfig::with_uri(self.url.as_str())
            .custom_headers(headers);
        Agent { roots: None }
            .serve(StreamableHttpClientTransport::from_config(config))
            .await
            .expect("connects")
    }

    /// Posts `body` (Claude Code's hook input, as raw text) to `/hooks/<event>`, as the
    /// installed hook command does, with the Task header when `task` is given. Returns the
    /// answer parsed as JSON; the call must succeed.
    pub async fn hook_raw(&self, event: &str, body: String, task: Option<&str>) -> Value {
        let base = self.url.trim_end_matches("/mcp");
        let mut request = reqwest::Client::new()
            .post(format!("{base}/hooks/{event}"))
            .header("content-type", "application/json")
            .body(body);
        if let Some(task) = task {
            request = request.header(adrhub_mcp::TASK_HEADER, task);
        }
        let response = request.send().await.expect("hook request");
        assert!(response.status().is_success(), "hook answered {}", response.status());
        let text = response.text().await.expect("hook answer");
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("hook answer not JSON ({e}): {text}"))
    }

    /// [`TestEnv::hook_raw`] with a JSON body and no Task.
    pub async fn hook(&self, event: &str, body: Value) -> Value {
        self.hook_raw(event, body.to_string(), None).await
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
        let Backend::Mongo { uri, db } = self.backend.clone() else {
            return;
        };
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

/// What one run of the `adrhub` command printed and how it exited.
#[derive(Debug)]
pub struct CommandOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl TestEnv {
    /// Runs the `adrhub` command in `dir` against this test's Local DB, with the given
    /// arguments, the way the pre-commit hook or an Agent runs it.
    pub fn adrhub(&self, dir: &Path, args: &[&str]) -> CommandOutput {
        self.adrhub_with_backend(dir, args, &self.backend)
    }

    /// Like [`TestEnv::adrhub`], but pointed at another Local DB (e.g. one that is not there).
    pub fn adrhub_with_backend(&self, dir: &Path, args: &[&str], backend: &Backend) -> CommandOutput {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_adrhub"));
        cmd.current_dir(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("MONGO_URI")
            .env_remove("MONGO_DB")
            .env_remove("ADRHUB_LOCAL_DB");
        match backend {
            Backend::File(path) => cmd.env("ADRHUB_LOCAL_DB", path),
            Backend::Mongo { uri, db } => cmd.env("MONGO_URI", uri).env("MONGO_DB", db),
        };
        let out = cmd.output().expect("run adrhub");
        CommandOutput {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

/// Writes `contents` to `file` (repo-relative) in `repo`, creating folders as needed.
pub fn write_file(repo: &Path, file: &str, contents: &str) {
    let path = repo.join(file);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create folders");
    std::fs::write(path, contents).expect("write file");
}

/// Deletes `file` (repo-relative) from `repo`'s working tree.
pub fn remove_file(repo: &Path, file: &str) {
    std::fs::remove_file(repo.join(file)).expect("remove file");
}

/// Stages every change in `repo`.
pub fn stage_all(repo: &Path) {
    git(repo, &["add", "-A"]);
}

/// Stages and commits every change in `repo`.
pub fn commit_all(repo: &Path, message: &str) {
    stage_all(repo);
    git(
        repo,
        &["-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-q", "-m", message],
    );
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
