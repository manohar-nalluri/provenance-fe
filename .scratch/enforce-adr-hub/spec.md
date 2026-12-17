# Spec: Enforcing ADR Hub in Claude Code

Status: ready

Decisions: MCP ADRs 0011–0014 (`crates/adrhub-mcp/docs/adr/`). Vocabulary: `crates/adrhub-mcp/GLOSSARY.md` (Reconciled, Blocked Path, Enforcement Hooks).

## Problem Statement

Every developer who works Spec first must keep a Project's Decision Records, Specs and Concept Glossary in ADR Hub. Today only the server's instructions say so. A spec-driven skill that says "write to `docs/adr/`" can override them, the Agent can still read old decisions from repo files, and Lookup by Files depends on the Agent remembering it. Reconciliation imports only ADR files, so Specs and glossaries in the repo never reach the Local DB, and blocking the repo now would lose them.

## Solution

Two layers. The soft layer tells the Agent to use ADR Hub (instructions, guides, `CLAUDE.md`, a `SessionStart` hook). The hard layer is a set of Claude Code hooks, served by the running server, that deny any access to a Project's Blocked Paths and redirect the Agent to the matching ADR Hub tool, and that run Lookup by Files before an edit. Blocked Paths are detected per Project during reconciliation, caught by a content check and learned, never hard-coded. Enforcement starts only after reconciliation has imported every ADR, Spec and glossary file and the Project is marked Reconciled.

## User Stories

### Reconciliation brings everything in

1. As the reconciliation Task, I want to record the Project's Blocked Paths with a reason each, so that the hooks know where this repo's framework keeps decisions, Specs and glossaries, whatever the framework.
2. As the reconciliation Task, I want known frameworks' layouts as hints in my guidance, so that I detect common setups quickly but still find unfamiliar ones.
3. As the reconciliation Task, I want `import_spec_file` to store a repo Spec file as a Spec with a minted Spec ID and its source path, so that no Spec is lost when the repo is blocked.
4. As the reconciliation Task, I want `import_glossary_file` to add a glossary file's terms as Concepts and Aliases, merging with existing Concepts, so that the Concept Glossary holds the repo's vocabulary.
5. As the reconciliation Task, I want every import and skip of a Spec or glossary file logged with its reason, like ADR imports, so that a User can check what happened.
6. As the Mac app, I want to mark a Project Reconciled only when every file under its Blocked Paths has an import or skip logged, and get the unaccounted files otherwise, so that enforcement never hides an un-imported decision.

### The hard layer

7. As a developer, I want Read, Write, Edit, MultiEdit and NotebookEdit on a Blocked Path denied in a Reconciled Project, with a reason naming the ADR Hub tool to use, so that the Agent goes to ADR Hub instead.
8. As a developer, I want Bash commands that name a Blocked Path denied the same way, so that `cat`, `echo >` or `sed -i` cannot get around the block.
9. As a developer, I want a write whose content looks like a Decision Record, Spec or glossary denied even off the list, and its path learned as a Blocked Path, so that unfamiliar layouts are caught.
10. As a developer, I want the hooks to do nothing in repos that are not Reconciled Projects and inside the app's own Tasks, so that other work is untouched and reconciliation can read the files.
11. As a developer, I want the hooks to let calls through when the server is not running, so that Claude Code still works with the app closed.

### Lookup by Files as a hook

12. As a developer, I want an edit to a file whose governing Default Results are not yet in the session denied once with those records in the reason, so that no change is made without its decisions in context.
13. As a developer, I want the edit to go through silently when every governing ADR ID already appears in the transcript since the last compaction, so that the hook only acts as a fallback.

### The soft layer

14. As an Agent, I want a `SessionStart` hook to tell me this Project uses ADR Hub, at start-up and after compaction, so that I follow it before I hit a block.
15. As an Agent, I want the server instructions and guides to say the repo's Blocked Paths are off limits and that Lookup by Files happens automatically, so that the guidance matches what the hooks do.

### The Mac app

16. As a developer, I want the Mac app to install the hooks in `~/.claude/settings.json` once, so that every Claude Code session is covered without changing any repo.
17. As an administrator, I want documented managed-settings entries for the same hooks, so that developers cannot remove them.
18. As a developer, I want the app to offer one commit, which I confirm, that deletes the imported files and adds the ADR Hub note to `CLAUDE.md`, so that the repo stops carrying stale copies.
19. As a developer, I want to see and edit a Project's Blocked Paths in the app, so that I can fix a wrong detection.

## Implementation Decisions

- **Project state** (Local DB, `projects` collection, local-only fields): `blocked_paths[]` of `{ path, source: detected|learned|manual, reason, added_at }` and `reconciled_at`. A path is repo-relative and, like Affects, covers itself and everything under it; a trailing `/` makes no difference.
- **`record_blocked_paths(paths[])`**: new tool, Task-only (refused without the `x-adrhub-task` header), logged in `reconciliation_log`. Duplicates are ignored.
- **`import_spec_file(path, functional_name, content)`** and **`import_glossary_file(path, concepts[{concept, aliases[]}])`**: Task-only, logged. Specs get a minted Spec ID and `source_path`; glossary terms that match an existing Concept or Alias are merged into it, as `import_adr_file` adds unknown tags.
- **`LocalDb::mark_reconciled(identifier, repo_path)`**: lists the files under the Blocked Paths in the checkout, refuses with the unaccounted ones if any lack an import or skip in the log, else sets `reconciled_at`. `LocalDb::blocked_paths` / `set_blocked_paths` for the app's editor.
- **Hook endpoints**: `POST /hooks/session-start` and `POST /hooks/pre-tool-use` on the existing HTTP server. Each takes Claude Code's hook JSON (`cwd`, `session_id`, `transcript_path`, `tool_name`, `tool_input`) and answers with Claude Code's hook JSON output (`permissionDecision: deny` with `permissionDecisionReason`, or `additionalContext`). The Project is resolved from `cwd` as for tools; not linked or not Reconciled → empty answer.
- **Installed hook command**: an HTTP POST of the hook's stdin to `http://127.0.0.1:<port>/hooks/<event>` that exits non-zero (but not 2) when the server is unreachable, which Claude Code treats as a non-blocking error: fail-open (ADR 0011). If the targeted Claude Code supports `type: "http"` hooks, use those instead.
- **Tasks**: the app sets `ADRHUB_TASK=<id>` when it launches a Task; the hook command passes it as the `x-adrhub-task` header and the endpoint answers empty.
- **Path guard**: Read/Write/Edit/MultiEdit/NotebookEdit use `tool_input.file_path` / `notebook_path`, made repo-relative. Bash: deny when the command contains any Blocked Path (repo-relative or absolute); best effort, documented as such. Deny reasons: reading a decision → `get_adr` / `get_adrs_by_concept`; a Spec → `get_spec` / `list_specs`; a glossary → `get_concepts`; writing → `create_adr` / `create_spec` / `create_concept` / `add_aliases`.
- **Content check**: on Write (`content`) and Edit (`new_string`) of a `.md` file not on the list, deny when it has two or more of `## Context`, `## Decision`, `## Consequences`, `## Considered Options`, a `Status:` line with Proposed/Accepted/Rejected/Superseded/Deprecated, or `ADR` in the first heading; or Spec markers (`## User Stories`, `## Requirements`, `## Acceptance Criteria`) in a file named like a spec; or a glossary file name (`GLOSSARY`, `CONTEXT`). The denied path is added with source `learned`.
- **Lookup by Files hook**: on Write/Edit/MultiEdit/NotebookEdit of a file not on the Blocked Paths, run the `get_adrs_for_files` query; read the transcript JSONL after its last compaction boundary; deny once with the missing records rendered as `get_adrs_for_files` renders them; use `additionalContext` instead if Claude Code supports it for `PreToolUse`.
- **Soft layer**: `session-start` returns `additionalContext` with the ground rules and the Project's Blocked Paths. Update `INSTRUCTIONS` and `GROUND_RULES`: Lookup by Files is automatic; Blocked Paths are off limits.
- **App** (`crates/adrhub-app`): installs or updates the hook entries in `~/.claude/settings.json` without touching other entries; the README documents the managed-settings equivalent; the clean-up commit and the Blocked Paths editor.

## Testing Decisions

- Server work is tested through the existing seam: the real server in-process against a per-test database (`tests/common`). Tool tests go through the `rmcp` client; hook tests POST Claude Code hook JSON to `/hooks/*` and assert on the JSON answer.
- Cases that must exist: framework fixtures (Matt Pocock, Spec Kit, Kiro) record their Blocked Paths and import everything; `mark_reconciled` refuses while a file is unaccounted for; each tool denied on a Blocked Path with the right redirect; Bash denial; a content-check denial learns the path; no denial in an unlinked or un-Reconciled repo or with the Task header; Lookup by Files denies once, then allows when the IDs are in the transcript, and denies again after a compaction boundary.
- Prior art: `reconciliation.rs`, `lookup_by_files.rs`, `pinned_project.rs`, `guidance.rs`.

## Out of Scope

- Hard enforcement for Agents other than Claude Code; they get the soft layer only.
- Hooks for Lookup by ID and Lookup by Concept (for example a `PostToolUse` on Read that surfaces cited ADR IDs). Not decided yet.
- Parsing shell scripts that build paths at run time; the Bash guard matches the command text only.

## Further Notes

- ADR 0013 amends ADR 0006 and Manohar-ADR-002: left-out files stay in the repo but are blocked; only the developer-confirmed commit deletes files, never a Task.
