Status: pending

id: Manohar-ADR-002

title: The Agent writes to ADR Hub directly through its MCP server, with no review step, and Reconciles by deciding how each repo ADR file is imported

Affects: crates/adrhub-mcp/, crates/adrhub-app/src/features/conflicts/, crates/adrhub-app/src/features/chat/

Concepts: Agent, Task, Chat, Conflict, Reconcile, Initial Upload, Supersede

Problem statement: Before a Project's Initial Upload, the ADR files still in its repo must be Reconciled against the records already in ADR Hub. The Agent judges which pairs Conflict (shared ADR ID or contradictory decisions) and decides how each file is imported. Sam-ADR-001 states that the MCP server reads only the local DB, which leaves the Agent no way to record its outcome.

Decisions taken: The Agent writes to ADR Hub only through the ADR Hub MCP server (adrhub-mcp), whose records are never edited (its ADR 0004). For reconciliation the server gains import_adr_file (create a record from one of the repo's ADR files in the status the file records, Superseding records already in ADR Hub or Superseded by one, which then lists it in its supersedes; see adrhub-mcp ADR 0006) and skip_adr_file (leave a file out), plus a deny-all permission prompt tool for headless Tasks. A Task gets read access to the repo plus the ADR Hub tools, and no Edit, Write or Bash tools, so every change it makes goes through the server. Writes land in the Local DB immediately, in Tasks and in Chats alike. The Agent decides on its own and only asks a Question when it cannot. The Initial Upload waits while its reconciliation Task is not Done, and runs automatically once it is. A left-out file stays in the repo. Every import or skip a Task makes is logged, with its reason, under the Task's id, which its MCP config sends in a header.

Alternate decisions: Staging the Agent's writes as proposals that a User accepts before they apply was rejected to keep reconciliation unattended. Letting the Agent edit ADR files directly was rejected because the app could not see or log each change. Marking existing records Rejected or Superseded in place was rejected because records are never edited (adrhub-mcp ADR 0004); the repo's files are not yet records, so deciding how to import them needs no edits. Deleting a left-out file was rejected because it is hard to undo in the User's working tree. Detecting Conflicts only by fixed rules (same ADR ID or overlapping Affects) was rejected because it misses contradictory decisions on different paths.

Consequences: Reconciliation needs no human unless the Agent asks. A wrong decision by the Agent reaches the hub through the Initial Upload, which trusts the client (backend ADR 0003), so the change log is the only record for a User to check afterwards. Sam-ADR-001's rule that the MCP server only reads the local DB was amended, with its owner's agreement, to allow these writes.

Superseded: none

Superseded by: none

Rules: The Agent changes ADR Hub only through the ADR Hub MCP server. A Task never changes or deletes files. Only one Task runs per Project at a time.

Project: provenance-fe (.git)

Spec: docs/research/claude-agent-hosting.md
