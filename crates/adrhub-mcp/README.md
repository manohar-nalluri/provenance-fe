# adrhub-mcp

The local MCP server that gives coding Agents (Claude Code, Cursor) the Project's Decision Records, Specs and Concept Glossary from the Local DB. Vocabulary: [GLOSSARY.md](GLOSSARY.md). Decisions: [docs/adr/](docs/adr/). Spec: `.scratch/adrhub-mcp-server/spec.md`.

One running server serves every Agent and every repo on the laptop. It listens on `127.0.0.1` only, at `/mcp`, over Streamable HTTP.

## Run it

Start the Local DB. For development, use the backend's Mongo replica set:

```sh
cd ../provenance-be && docker compose up -d
```

Then, from the workspace root:

```sh
cargo run -p adrhub-mcp
# ADR Hub MCP server on http://127.0.0.1:7419/mcp (db provenance)
```

The server starts even when Mongo is down. In that case each tool call returns an error that says so.

### Configuration

| Variable          | Default                                                          | Meaning                              |
| ----------------- | ---------------------------------------------------------------- | ------------------------------------ |
| `MONGO_URI`       | `mongodb://localhost:27017/?replicaSet=rs0&directConnection=true` | Local DB. Must be a replica set (creating a record runs a transaction). |
| `MONGO_DB`        | `provenance`                                                     | Database name                        |
| `ADRHUB_MCP_PORT` | `7419`                                                           | Port on `127.0.0.1`                  |
| `RUST_LOG`        | `info`                                                           | Log filter; logs go to stderr        |

## Register it with an Agent

Register it once per laptop. Every session in every repo then uses the same server.

**Claude Code**

```sh
claude mcp add --transport http --scope user adrhub http://127.0.0.1:7419/mcp
```

**Cursor**: add this to `~/.cursor/mcp.json`:

```json
{
  "mcpServers": {
    "adrhub": { "url": "http://127.0.0.1:7419/mcp" }
  }
}
```

To check it by hand, use the MCP Inspector (`npx @modelcontextprotocol/inspector`), choose Streamable HTTP, and enter the same URL.

## Which Project a call uses

Every tool takes an optional `repo_path`. Without it, the server uses the client's first MCP root. In that repo, the server reads:

- the `origin` remote, normalised to `host/owner/repo` (an SSH clone and an HTTPS clone of the same repo give the same Project);
- `user.email`, which becomes the record's author and the Author Hash in new IDs.

The Project must already exist in the Local DB's `projects` collection. Linking it is the Mac app's job; the server never creates Projects. If a call fails because the Project isn't linked, open ADR Hub and link the repo.

## Tools

| Tool                  | Use it to                                                          |
| --------------------- | ------------------------------------------------------------------ |
| `get_adr`             | Fetch a record by the ADR ID cited in a code comment (follows Supersedes to the latest) |
| `get_adr_history`     | See a record's whole Supersede Chain as a tree                     |
| `get_concepts`        | List the Project's Concepts and their Aliases                      |
| `get_adrs_by_concept` | Find the records about a Concept or Alias by meaning (tagged ones marked and ranked up) |
| `search_adrs`         | Find records by meaning from a free-text question or change description |
| `get_adrs_for_files`  | Fetch the records whose Affects cover files you are about to change |
| `list_adrs`           | Get one-line summaries, filtered by keyword, Concept, status or `mine` |
| `create_adr`          | Record a new decision (Pending) citing its Spec, optionally Superseding older ones |
| `add_aliases`         | Give a Concept another name                                        |
| `create_spec`         | Store an agreed Spec                                               |
| `get_spec`            | Fetch a Spec by ID                                                 |
| `list_specs`          | Get one-line summaries of Specs                                    |
| `get_guide`           | Fetch process guidance: `interview`, `authoring`, `review`, `reconciliation` |
| `import_adr_file`     | Reconciliation: import one of the repo's ADR files as a new record in the status the file records, Superseding records already here or Superseded by one |
| `skip_adr_file`       | Reconciliation: leave one of the repo's ADR, Spec or glossary files out (Tasks only) |
| `import_spec_file`    | Reconciliation: import one of the repo's Spec files as a Spec (Tasks only) |
| `import_glossary_file` | Reconciliation: import a glossary file's terms as Concepts and Aliases (Tasks only) |
| `record_blocked_paths` | Reconciliation: record where the repo keeps decisions, Specs and glossaries, as Blocked Paths (Tasks only) |
| `permission_prompt`   | The Mac app's unattended Tasks use it as their permission prompt tool; it denies everything |

Records are never edited. A changed decision becomes a new record that Supersedes the old one. Only the Mac app sets Accepted or Rejected.

### Reconciliation before an Initial Upload

The Mac app starts a Task that decides, for each ADR file still in the repo (`docs/adr/`), whether it is imported as it is, imported Superseding records already in ADR Hub, imported as Superseded by a record already there, or left out. Imported records keep the status their file records; records created any other way start Pending. When a record already here replaces an imported one, that record gains it in `supersedes`, so the Supersede Chain links both ways: the one change reconciliation makes to an existing record (see ADR 0006). Files are never changed. The Task's MCP config sends an `x-adrhub-task` header with its id, and every `import_adr_file` and `skip_adr_file` call made with it is logged, with its reason, in the `reconciliation_log` collection. The app reads records and that log through `adrhub_mcp::LocalDb`.

The Task also finds where the repo's spec-driven framework keeps decisions, Specs and glossaries (`get_guide` topic `reconciliation` lists common layouts as hints) and records them with `record_blocked_paths`. It decides every file under those Blocked Paths: `import_adr_file`, `import_spec_file`, `import_glossary_file`, or `skip_adr_file`. Once every file is decided, the app calls `LocalDb::mark_reconciled`, which refuses with the files still undecided until then (ADRs 0012, 0013).

## Enforcement Hooks

In a Reconciled Project, Claude Code is kept on ADR Hub by hooks this server answers at `/hooks/<event>` (ADRs 0011, 0014):

- `SessionStart` (`/hooks/session-start`) tells each session, and each session after compaction, to use ADR Hub, and lists the Blocked Paths.
- `PreToolUse` (`/hooks/pre-tool-use`) has three jobs:
  - It denies Read, Write, Edit, MultiEdit, NotebookEdit and Bash calls that touch a Blocked Path, naming the ADR Hub tools to use instead.
  - It denies a markdown write that looks like a Decision Record, Spec or glossary, and adds its path to the Blocked Paths as `learned`.
  - Before an edit, it hands over the Decision Records whose Affects cover the file and that are not yet in the session's transcript since its last compaction (Lookup by Files). It does this by denying the edit once. Claude Code shows a `PreToolUse` hook's added context only after the call has run, so denying is the only way to deliver the records first.

Outside a Reconciled Project, inside the app's Tasks, or when the input is malformed, the hooks answer `{}` and let the call through. They are HTTP hooks, so when the server is not running, Claude Code treats the failed request as a non-blocking error and goes ahead (fail-open).

The Mac app installs them at launch in `~/.claude/settings.json` (`adrhub_mcp::claude_settings::install_hooks`). It keeps the developer's own settings and hooks, and replaces only entries it installed before. To make them impossible to remove, put the same entries in Claude Code's managed settings (`/Library/Application Support/ClaudeCode/managed-settings.json` on macOS):

```json
{
  "hooks": {
    "PreToolUse": [{
      "matcher": "Read|Write|Edit|MultiEdit|NotebookEdit|Bash",
      "hooks": [{
        "type": "http",
        "url": "http://127.0.0.1:7419/hooks/pre-tool-use",
        "timeout": 10,
        "headers": { "x-adrhub-task": "$ADRHUB_TASK" },
        "allowedEnvVars": ["ADRHUB_TASK"]
      }]
    }],
    "SessionStart": [{
      "hooks": [{ "type": "http", "url": "http://127.0.0.1:7419/hooks/session-start", "timeout": 10 }]
    }]
  }
}
```

Limits:
- **Bash guard:** it checks the command's words as paths from the session's folder, following any `cd` in the command. A path built at run time (variables, globs, a script's own reads) is not caught.
- **The app's Tasks and Chats:** they launch Claude Code with `--setting-sources ""`, so user-level hooks never fire there; managed settings still apply. The app sets `ADRHUB_TASK` to the Task's id in each Task's environment, so the hooks skip its own Tasks; Chats get no such variable and are enforced.
- **Other Agents:** Cursor and others get only the instructions, not the hooks.

## Tests

The tests start the real server in-process and call it through an `rmcp` client. They need the Docker Mongo replica set above. Each test uses its own database and drops it at the end.

```sh
cargo test -p adrhub-mcp
```

To point the tests at another Mongo, set `TEST_MONGO_URI`.

## Semantic Search

`search_adrs` and `get_adrs_by_concept` use hybrid retrieval (ADR 0015):

1. Every record is split into Sections (problem, decision, alternatives, consequences, Rules), each indexed under its record's title and Concepts in `search-index.db` next to the Local DB. The index is derived and safe to delete.
2. **Contextual Retrieval:** in the background, `claude -p` writes a one- or two-sentence Context for each Section, placing it in its record; it is indexed with the Section. The first search of a new record uses it without Contexts.
3. A query is ranked by **BM25** (SQLite FTS5, Porter stemming) and by **embedding similarity** (BGE-small-en-v1.5 via sqlite-vec), fused per record with **Reciprocal Rank Fusion** (k = 60); for a Concept, the records tagged with it are a third ranking.
4. The top 25 are **reranked** by a cross-encoder (Jina Reranker v1 Turbo), which reads the query with each record and its best Section's Context.

The models run on the CPU through ONNX (fastembed) and are downloaded from Hugging Face on first start, about 210 MB. Settings:

| Variable | Default |
| --- | --- |
| `ADRHUB_MODELS_DIR` | `~/Library/Application Support/Provenance/models` |
| `ADRHUB_SEARCH_INDEX` | `search-index.db` beside the Local DB |
| `ADRHUB_CONTEXT_MODEL` | `claude-opus-5-5` (`haiku` is faster and cheaper) |
| `ADRHUB_SEARCH_CONTEXT` | on; `off` indexes without Contexts |

If the models cannot load, search falls back to BM25 alone and says so. `cargo test -p adrhub-mcp -- --ignored` runs the checks against the real models and `claude`.
