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
| `get_adrs_by_concept` | Fetch the records tagged with a Concept or Alias                   |
| `get_adrs_for_files`  | Fetch the records whose Affects cover files you are about to change |
| `list_adrs`           | Get one-line summaries, filtered by keyword, Concept, status or `mine` |
| `create_adr`          | Record a new decision (Pending) citing its Spec, optionally Superseding older ones |
| `add_aliases`         | Give a Concept another name                                        |
| `create_spec`         | Store an agreed Spec                                               |
| `get_spec`            | Fetch a Spec by ID                                                 |
| `list_specs`          | Get one-line summaries of Specs                                    |
| `get_guide`           | Fetch process guidance: `interview`, `authoring`, `review`         |
| `import_adr_file`     | Reconciliation: import one of the repo's ADR files as a new record in the status the file records, Superseding records already here or Superseded by one |
| `skip_adr_file`       | Reconciliation: leave one of the repo's ADR files out (Tasks only)  |
| `permission_prompt`   | The Mac app's unattended Tasks use it as their permission prompt tool; it denies everything |

Records are never edited. A changed decision becomes a new record that Supersedes the old one. Only the Mac app sets Accepted or Rejected.

### Reconciliation before an Initial Upload

The Mac app starts a Task that decides, for each ADR file still in the repo (`docs/adr/`), whether it is imported as it is, imported Superseding records already in ADR Hub, imported as Superseded by a record already there, or left out. Imported records keep the status their file records; records created any other way start Pending. When a record already here replaces an imported one, that record gains it in `supersedes`, so the Supersede Chain links both ways: the one change reconciliation makes to an existing record (see ADR 0006). Files are never changed. The Task's MCP config sends an `x-adrhub-task` header with its id, and every `import_adr_file` and `skip_adr_file` call made with it is logged, with its reason, in the `reconciliation_log` collection. The app reads records and that log through `adrhub_mcp::LocalDb`.

## Tests

The tests start the real server in-process and call it through an `rmcp` client. They need the Docker Mongo replica set above. Each test uses its own database and drops it at the end.

```sh
cargo test -p adrhub-mcp
```

To point the tests at another Mongo, set `TEST_MONGO_URI`.
