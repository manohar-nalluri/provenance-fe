# 01: Server runs, resolves the Project, and lists Concepts

**What to build:** A developer starts the ADR Hub MCP server binary and registers it with an Agent by its localhost URL. An Agent connecting over Streamable HTTP receives the server's always-on instructions, and can call `get_concepts` for the repo it is working in (by `repo_path`, or by its first MCP root) and get back the Project's Concepts. Every way Project resolution can fail comes back as a tool error with a plain sentence saying what to fix. This ticket also lays down the integration test harness every later ticket uses.

**Blocked by:** None (can start immediately)

**Status:** done

Spec: `.scratch/adrhub-mcp-server/spec.md` — user stories 1–14, 22 (names only), 72, 73–76 (instructions text); ADR 0005.

- [x] The crate is a workspace member and builds a library (the server) and a binary that runs it standalone, on the workspace's pinned toolchain, using `rmcp` with its Streamable HTTP server transport
- [x] Listens on `127.0.0.1` at `/mcp`; Mongo URI, database name and port come from environment variables (Mongo names and defaults match the backend's example environment; port has a fixed default)
- [x] Requests carrying a browser `Origin` that is not localhost are rejected
- [x] Server instructions are sent on initialize: repo ADR/glossary files are deprecated for this Project, lookup order (ID from code comments → Concept → Files), cite ADR IDs in code comments, records are never edited only Superseded
- [x] Every tool takes optional `repo_path`; without it the first MCP root is used; with neither, a clear tool error
- [x] Project identifier = `origin` remote normalised to lowercase `host/owner/repo` (SSH, scp-like and HTTPS forms; credentials, ports and `.git` stripped), same rules as the backend; looked up in the projects collection, never created
- [x] Author email from git `user.email`
- [x] Clear tool errors for: not a git repo, no `origin` remote, no `user.email`, Project not linked (tells the developer to open ADR Hub), no repo path and no roots
- [x] `get_concepts` returns the Project's Concepts (empty glossary is a valid, non-error result)
- [x] Integration harness: real server in-process on an ephemeral localhost port, `rmcp` client, Docker Mongo replica set with a unique database per test dropped afterwards, temp git repo with `origin` + `user.email`, Project linked by inserting the project document; test Mongo URI overridable by env var
- [x] Tests cover remote normalisation with worked examples (SSH vs HTTPS clone of the same repo → same Project), each resolution error, the MCP roots fallback, and instructions being served

## Comments

- Done (uncommitted, branch `feat/adrhub-mcp`). Crate `crates/adrhub-mcp`: lib `start(Config, TcpListener)` + binary `adrhub-mcp`. Env: `MONGO_URI`, `MONGO_DB` (backend defaults), `ADRHUB_MCP_PORT` (default 7419). Git is read by shelling out to `git`; `Config::git_global_config` lets tests isolate from `~/.gitconfig`. Tests: `tests/project_resolution.rs` (11, all green); harness `tests/common/mod.rs`.
- Note: rmcp 3.15 marks MCP roots deprecated (SEP-2577, protocol 2026-07-28). Roots fallback still works for clients on earlier protocol versions; `repo_path` is the durable path.
