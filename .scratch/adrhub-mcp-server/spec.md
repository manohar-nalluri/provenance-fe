# ADR Hub MCP server

Status: ready-for-agent

Vocabulary follows `crates/adrhub-mcp/GLOSSARY.md`. Decisions behind this spec: `crates/adrhub-mcp/docs/adr/0001`–`0005`.

## Problem Statement

Developers on the team use spec-driven development with coding Agents (Claude Code, Cursor). Each developer's Decision Records live as files in their own repo, so a decision one developer makes never reaches a teammate's Agent, and new features drift from earlier decisions. ADR Hub fixes this by keeping every Decision Record, Spec and Concept of a Project in a Local DB that the Mac app syncs with the global hub. But Agents have no way to reach that Local DB: they cannot look up the decision a code comment cites, find the decisions behind a Concept, check which decisions govern the files they are about to change, or record the new decisions and Specs that come out of an interview.

## Solution

A local MCP server that every Agent on the laptop connects to over Streamable HTTP. It gives the Agent tools to read and write the Project's Decision Records, Specs and Concept Glossary in the Local DB, and guidance that tells the Agent to use these tools instead of ADR files in the repo. The Agent finds decisions three ways: by the ADR ID cited in a code comment, by Concept (or one of its Aliases), and, as a fallback, by the files it is changing. When the interview produces a new decision or Spec, the Agent creates it through the server, which mints its ID, marks it Pending, and Supersedes any records it replaces. The Agent never chooses IDs, never edits a Decision Record, and never writes records to the repo.

## User Stories

### Connecting

1. As a developer, I want to register the server with Claude Code or Cursor once, by its localhost URL, so that every Agent session on my laptop can use it.
2. As a developer, I want one running server to serve several Agents and several repos at once, so that I don't start a server per repo or per Agent.
3. As a developer, I want the server to listen on localhost only, so that nothing outside my laptop can read or write my Local DB.
4. As a developer, I want the server to reject browser requests from other origins, so that a web page cannot reach my Local DB through it.
5. As a developer, I want to set the Mongo connection, database name and port through environment variables, so that the same binary works against the test Mongo and the Mac app's bundled Mongo.
6. As an Agent, I want the server's always-on instructions in my context when I connect, so that I check Decision Records without being told to.

### Project and author

7. As an Agent, I want the server to work out the Project from the repo I'm working in, so that I never type a Project name.
8. As an Agent, I want to pass the repo path I'm working in on any call, so that a server serving many repos knows which Project I mean.
9. As an Agent whose client advertises MCP roots, I want the server to use my first root when I omit the repo path, so that I don't repeat it on every call.
10. As a developer, I want the Project identified by the repo's `origin` remote in the same `host/owner/repo` form the hub uses, so that SSH and HTTPS clones of the same repo are the same Project.
11. As a developer, I want my author identity taken from my git `user.email`, so that I don't configure anything extra.
12. As an Agent, I want a clear error when the path is not a git repo, has no `origin` remote, or has no `user.email`, so that I can tell the developer exactly what to fix.
13. As an Agent, I want a clear error when the Project has not been linked in the Local DB yet, telling the developer to open ADR Hub, so that I don't silently get empty results.
14. As a developer, I want the server never to create a Project itself, so that only the Mac app decides which Projects I can see.

### Lookup by ID

15. As an Agent reading code, I want to fetch a Decision Record by the ADR ID cited in a code comment, so that I follow the decision the code was built on.
16. As an Agent, I want a lookup on an ADR ID that has been Superseded to return the latest record in its Supersede Chain, with a note naming the ID I asked for, so that I follow the current decision even when the comment is out of date.
17. As an Agent, I want the record returned to show its status, so that I know when the latest record in a chain is Rejected and the decision is unsettled.
18. As an Agent, I want a clear "not found" error for an unknown ADR ID in this Project, so that I don't invent a decision.
19. As an Agent, I want to fetch the whole Supersede Chain of an ADR ID, including every record it replaced and every record that replaced it, so that I can see how and why the decision changed.
20. As an Agent, I want the chain to show each record's status and what it Supersedes, so that I can reason about Rejected attempts.
21. As an Agent, I want the chain shown correctly when one record Superseded several older ones, so that merged decisions are not lost.

### Lookup by Concept

22. As an Agent starting an interview, I want to list every Concept in the Project with its Aliases, so that I use the team's names for things.
23. As an Agent, I want to fetch the Decision Records tagged with a Concept, so that I align a new decision with earlier ones on the same topic.
24. As an Agent, I want that lookup to accept an Alias as well as a Concept name, so that I get results even when I use another name for it.
25. As an Agent, I want Concept and Alias names matched regardless of case and surrounding spaces, so that "Tax Rounding" and "tax rounding" are the same Concept.
26. As an Agent, I want a clear error naming the known Concepts when nothing matches, so that I can retry with the right name.

### Lookup by Files

27. As an Agent about to change files, I want to fetch every Decision Record whose Affects cover those files, so that I follow the decisions governing them even when no comment or Concept points to them.
28. As an Agent, I want an Affects entry for a folder to cover every file beneath it, so that decisions about a whole module apply to new files in it.
29. As an Agent, I want an Affects entry for `billing/tax` not to match `billing/taxes.rs`, so that I don't get decisions about unrelated files.
30. As an Agent, I want to pass absolute paths or repo-relative paths, so that I don't convert them myself.
31. As an Agent, I want paths outside the repo rejected with a clear error, so that I notice when I'm in the wrong Project.
32. As an Agent, I want each Decision Record returned once even when several of my files match it, so that the result stays short.

### Listing and search

33. As an Agent at the start of an interview, I want short one-line summaries of the Project's Decision Records, so that I see what exists without flooding my context.
34. As an Agent, I want to narrow the list by a keyword searched in the title, problem statement and decision, so that I find relevant records quickly.
35. As an Agent, I want to narrow the list by Concept or Alias, by status, and to only my own records, so that I can focus.
36. As an Agent, I want the list capped (20 by default) and told how many matched in total, so that I know when to narrow my search instead of reading everything.

### Default Results

37. As an Agent, I want every lookup except Lookup by ID and history to return only Pending and Accepted records by default, so that I build on current decisions only.
38. As an Agent, I want to ask for Rejected records too, so that I can learn why an approach was turned down.
39. As an Agent, I want to ask for Superseded records too, so that I can see older decisions when I need them.

### Creating Decision Records

40. As an Agent finishing an interview, I want to create a Decision Record by giving only its Functional Name and content, so that the server handles everything else.
41. As a developer, I want the server to mint the ADR ID as `<Author Hash>_ADR_<Number>_<Functional Name>`, so that IDs follow the team's naming rule and are unique across developers working offline.
42. As a developer, I want the Author Hash to be the first 8 hex characters of SHA-256 of my lowercased, trimmed email, so that my email never appears in code comments.
43. As a developer, I want the Number to be my highest existing Number in this Project plus one, zero-padded to three digits, so that each of my records gets the next number.
44. As an Agent, I want the server to turn my Functional Name into lowercase kebab-case (letters, digits and hyphens, at most 50 characters), so that a name like "Round Tax Per Line" still works.
45. As an Agent, I want the created record returned with its final ADR ID, so that I can cite it in code comments.
46. As a developer, I want every new record to start as Pending, so that only the Mac app moves it to Accepted or Rejected after a merge.
47. As an Agent, I want title, problem statement and decision required, and at least one Affects entry and one Concept required, so that every record can be found by Concept and by Files.
48. As an Agent, I want to give alternate decisions, consequences and Rules when I have them, and the Spec ID the decision came out of, so that the record is complete. A new Decision Record must cite a Spec ID; a record that Supersedes others may omit it (ADR 0007).
49. As an Agent, I want a clear error when the Spec ID I cite doesn't exist in this Project, so that records never point at missing Specs.
50. As a developer, I want the record to store my plain email as its author, so that the hub's records stay consistent with its other data.
51. As a developer, I want two records created at the same moment never to get the same ADR ID, so that a race doesn't corrupt the Local DB.

### Superseding

52. As an Agent revising a decision, I want to create a new record that Supersedes the old one, because records are never edited, so that every step of the reasoning is kept.
53. As an Agent, I want the old record to become Superseded the moment the new one is created, even while the new one is Pending, so that I stop seeing the decision I just replaced.
54. As an Agent, I want to Supersede several records with one new record, so that I can merge decisions.
55. As an Agent, I want to Supersede Pending, Accepted and Rejected records by any author, so that the team can replace any decision.
56. As an Agent, I want a clear error, naming the record that replaced it, when I try to Supersede a record that is already Superseded, so that I Supersede the current one instead.
57. As an Agent, I want a clear error when a record I name to Supersede doesn't exist, and nothing to change at all in that case, so that a failed create never leaves half-Superseded records.
58. As a developer, I want each old record to point to its replacement and the new record to list what it Supersedes, so that the chain can be followed both ways.
59. As an Agent replacing a Rejected record, I want to Supersede it like any other, so that the rejected attempt stays in the chain.

### Concept Glossary

60. As an Agent, I want every new Concept named on a record I create to be added to the Concept Glossary automatically, so that the glossary grows with the decisions.
61. As an Agent, I want a Concept that already exists, in any case or spacing, to be reused rather than duplicated, so that the glossary stays clean.
62. As an Agent, I want to add Aliases to an existing Concept, so that teammates' other names for it find the same records.
63. As an Agent, I want an error naming the owning Concept when an Alias already belongs to a different Concept, so that one name never means two things.
64. As an Agent, I want adding an Alias that the Concept already has to succeed quietly, so that retries are safe.

### Specs

65. As an Agent finishing an interview, I want to create a Spec by giving a Functional Name, a title and markdown content, so that the agreed behaviour is stored in the Local DB, not the repo.
66. As a developer, I want Spec IDs minted as `<Author Hash>_Spec_<Number>_<Functional Name>` with their own counter, so that Specs follow the same naming rule as Decision Records.
67. As an Agent, I want to fetch a Spec by its Spec ID, so that I build and review against it.
68. As an Agent, I want short summaries of the Project's Specs, narrowed by keyword and capped, so that I find the right one.
69. As a developer, I want Specs never Superseded and with no edit tool, so that Specs stay simple.

### Output

70. As an Agent, I want each Decision Record returned as markdown in the team's field order (status, ID, title, Affects, Concepts, problem statement, decisions taken, alternate decisions, consequences, Supersedes, Superseded by, Rules, Project, Spec), so that it reads like an ADR file.
71. As an Agent, I want list results as one line each (ID · status · title), so that they stay cheap.
72. As an Agent, I want errors returned as tool errors with a plain sentence saying what to do next, so that I can recover or tell the developer.

### Guidance

73. As a developer, I want the server's always-on instructions to say that ADR and glossary files in the repo are deprecated for this Project and the tools must be used instead, so that any spec-driven skill set (Matt Pocock's, Superpowers) uses ADR Hub.
74. As a developer, I want the instructions to give the lookup order (ID from code comments, then Concept, then Files), so that Agents find decisions reliably.
75. As a developer, I want the instructions to say to cite ADR IDs in code comments, so that Lookup by ID keeps working.
76. As a developer, I want the instructions to say records are never edited, only Superseded, so that Agents don't look for an edit tool.
77. As a developer, I want each tool's description to say when to use it, so that Agents pick the right tool.
78. As an Agent, I want to fetch longer guidance (interview, authoring, review) by topic in the middle of a task, so that I follow the team's process without the user starting a prompt.
79. As a developer, I want `adr-interview`, `adr-authoring` and `adr-review` prompts I can start myself, so that I can run those workflows on demand.

## Implementation Decisions

- **Where it lives**: a new crate in the Mac app workspace, its slot already reserved; added to the workspace members. It builds a library (the server, so the Mac app can embed it later) and a binary that runs it standalone. Everything it needs (types, Mongo access, git reading) stays inside this crate for now; the shared domain and store crates belong to the Mac app's design and are left empty until their owner starts them.
- **MCP SDK**: the official Rust SDK `rmcp`, with its Streamable HTTP server transport. Uses the toolchain pinned by the workspace.
- **Transport and config**: Streamable HTTP on `127.0.0.1` at the `/mcp` path. Configured by environment: Mongo URI and database name (same names and defaults as the backend's example environment) and the listening port (default fixed, overridable). Requests with a browser `Origin` that is not localhost are rejected.
- **Project resolution, per call** (ADR 0005): every tool takes an optional `repo_path`. Without it, the first root the client advertises through MCP roots is used; with neither, the call fails with a clear error. From that path the server finds the repo root, reads the `origin` remote URL and `user.email` from git, and normalises the remote to lowercase `host/owner/repo` with the same rules as the backend (SSH, scp-like and HTTPS forms, credentials, ports and `.git` stripped). The Project is looked up in the projects collection by that identifier; a missing Project is an error, never created.
- **Schema**: the Local DB has the same structure as the hub. Decision Records use the backend's ADR document as-is: project id, ADR ID, status (lowercase `pending|accepted|rejected|superseded`), title, problem statement, decisions taken, alternate decisions, consequences (markdown strings), affects, concepts, rules (string lists), spec (a Spec ID; required for a new record, optional for one that Supersedes others; ADR 0007), supersedes (list of ADR IDs), superseded by (optional ADR ID), created by / updated by (email), created / updated at. Two collections are new and have been proposed to the backend developer: **specs** (project id, spec ID, title, content markdown, created by, timestamps; unique on project + spec ID) and **glossary** (project id, concept, aliases list, created by, timestamps; one entry per Concept, unique per Project ignoring case). Until the backend confirms, the server uses these shapes.
- **ID minting** (ADR 0002): Author Hash = first 8 lowercase hex characters of SHA-256 of the trimmed, lowercased email. Functional Name normalised to lowercase kebab-case, `a-z0-9-`, repeated hyphens collapsed, trimmed, at most 50 characters; an empty result is an error. Number = highest existing Number for that Author Hash and kind (ADR or Spec, separate counters) in the Project, plus one, zero-padded to three digits (grows past 999 naturally). The unique index on (Project, ID) is the final guard: on a duplicate-key error the server recomputes and retries a few times.
- **Create and Supersede** (ADRs 0003, 0004): creating a Decision Record and Superseding its targets happen in one MongoDB transaction (the Local DB runs as a replica set, as in the backend's compose file). Inside it: every target must exist in the Project and must not already be Superseded; each target gets status `superseded` and `superseded_by` set to the new ID; the new record is inserted as `pending` with `supersedes` listing the targets; any new Concepts are added to the glossary. Any failure aborts the whole transaction. There is no update tool for Decision Records or Specs, and the server never sets `accepted` or `rejected`.
- **Lookup by ID**: find the record by ADR ID in the Project, then follow `superseded_by` forward to the end of the chain (guarding against cycles), and return that last record with a note when it differs from the ID asked for. Explicit lookups ignore Default Results.
- **History**: from the asked ID, walk `superseded_by` forward to the latest record, then walk `supersedes` backward from it recursively, returning the tree (oldest to newest) with each record's ID, status, title and what it Supersedes.
- **Concept matching**: names compared after trimming and lowercasing. `get_adrs_by_concept` resolves the input against Concept names first, then Aliases, and returns the Decision Records whose concepts include the resolved Concept (compared the same way). Adding an Alias already owned by another Concept is an error naming the owner; one the Concept already has is a no-op.
- **File matching**: input paths are made repo-relative against the resolved repo root; paths outside it are an error. An Affects entry matches a path when they are equal or the path starts with the entry followed by `/`. Trailing slashes on entries are ignored. No glob patterns. Results are de-duplicated.
- **Default Results**: `pending` and `accepted`. Lookup by Concept, Lookup by Files and the list tool take an `include_rejected` and an `include_superseded` flag.
- **Tools**: `get_adr(id)`, `get_adr_history(id)`, `get_concepts()`, `get_adrs_by_concept(concept)`, `get_adrs_for_files(paths)`, `list_adrs(query, concept, status, mine, limit)`, `create_adr(functional_name, title, problem_statement, decisions_taken, alternate_decisions?, consequences?, affects, concepts, rules?, spec (required unless supersedes is given), supersedes?)`, `add_aliases(concept, aliases)`, `create_spec(functional_name, title, content)`, `get_spec(id)`, `list_specs(query, limit)`, `get_guide(topic)`; every tool also takes optional `repo_path`. `list_adrs` keyword search is a case-insensitive match on title, problem statement and decisions taken; limit defaults to 20 with a hard maximum; the response states "showing N of M".
- **Output**: Decision Records rendered as markdown in the whiteboard field order; lists as one line per record; history as an indented tree. Storage stays JSON documents. Errors are MCP tool errors (not protocol errors) with an actionable sentence.
- **Guidance**: server instructions sent on initialize (deprecate repo ADR and glossary files, lookup order, cite ADR IDs in comments, never edit, always Supersede); a description on every tool saying when to use it; `get_guide` topics `interview`, `authoring`, `review`; MCP prompts `adr-interview`, `adr-authoring`, `adr-review` carrying the same text as the guide topics. The text is agnostic of any particular spec-driven skill set.

## Testing Decisions

- **A good test** calls a tool the way an Agent would and checks what comes back, or what a later tool call shows. It never reaches into the database directly to verify a write, never calls internal functions, and never mocks Mongo. Expected values come from worked examples (a known email and its known hash, a known remote URL and its known identifier), not from re-running the server's own logic.
- **The single seam is the MCP tool interface.** Each test starts the real server in-process on an ephemeral localhost port with Streamable HTTP, connects with the `rmcp` client, and calls tools. The server runs against the Docker Mongo replica set with a uniquely named database per test, dropped afterwards. Each test creates a temporary git repo with an `origin` remote and a `user.email`, and links its Project by inserting the project document as test setup (the Mac app's job in real use; setup is the one place the harness writes to the database). Setup may also set a record's status to accepted or rejected, standing in for the Mac app, so that Rejected records and the include flags can be tested; it is never used to verify a result. Tests pass `repo_path` explicitly; one test covers the MCP roots fallback.
- **Covered through the seam**: Project and author resolution and its errors, ID minting and Functional Name normalisation, Number sequencing per author and kind, create validation, Supersede (single, multiple, already-Superseded, missing target and the all-or-nothing rollback), Lookup by ID following the chain, history trees, Concepts and Aliases (auto-add, case-insensitive reuse, alias conflicts), file matching (folder prefix, the `billing/tax` vs `billing/taxes.rs` boundary, absolute paths, outside-repo errors), Default Results and the include flags, list filtering and caps, Specs, markdown output shape, and the instructions, prompts and guide topics being served.
- **Not covered automatically**: the binary's real connection to Claude Code and Cursor, and whether the guidance changes Agent behaviour. Both are checked by hand with the MCP Inspector and a Claude Code session against a seeded Local DB.
- **Prior art**: the backend's integration harness runs the whole app in-process against a uniquely named MongoDB database per test, with the HTTP API as its only seam. This crate follows the same pattern with the MCP interface as the seam, and the same test Mongo URI convention (overridable by an environment variable).

## Out of Scope

- Syncing with the global hub, pushing on merge, repo scanning, conflict handling and the chat bot (the Mac app's job).
- Changing a record's status to Accepted or Rejected (the Mac app's job).
- Creating Projects or checking access.
- Cross-repo ADRs: linked groups, cross-repo checks, change sets.
- Editing Decision Records or Specs, and Superseding Specs.
- Semantic (meaning-based) search; keyword search only.
- An LLM-based alignment check; the Agent judges alignment itself from the records it fetches.
- Glob patterns in Affects.
- Embedding the server in the Mac app process and bundling the Mac app's Mongo.
- Authentication on the MCP endpoint beyond localhost binding and Origin checks.

## Further Notes

- **Waiting on the backend developer**: the specs and glossary collections, and `spec` holding a Spec ID instead of a path. The server uses the shapes above meanwhile; if the backend lands different field names, only the storage mapping changes.
- **Changed late**: the transport moved from stdio to Streamable HTTP, so the Project is resolved per call (ADR 0005) instead of from the server's start folder.
- **Local setup for tests**: Rust via rustup (the workspace pins the toolchain), and the backend's `docker compose up -d` for the Mongo replica set.
- **Hash collisions**: 8 hex characters can collide (about 0.01% at 1,000 developers); colliding authors share a counter and IDs stay unique, so no handling is needed (ADR 0002).
- **Fast-growing numbers**: because every revision during an interview mints a new ADR ID, Numbers grow quickly; this is expected (ADR 0004).
