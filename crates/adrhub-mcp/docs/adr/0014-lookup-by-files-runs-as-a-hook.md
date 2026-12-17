# Lookup by Files runs as a hook, as the fallback when no record is in context

Lookup by ID and Lookup by Concept stay tools the Agent calls. Lookup by Files becomes a guarantee instead of a third thing to remember: a `PreToolUse` hook on Write, Edit, MultiEdit and NotebookEdit finds the Default Results whose Affects cover the file being changed and checks which of their ADR IDs already appear in the session transcript since its last compaction. If all of them do, the edit goes ahead silently. If any do not, the hook denies the edit once, with the missing records in its reason; the Agent reads them and retries, and the retry passes because the IDs are now in the transcript. Claude Code does let a `PreToolUse` hook add context without denying (`additionalContext`), but shows it next to the tool's result, after the edit has run; denying once is the only way to put the decisions in front of the Agent before it changes the file.

`get_adrs_for_files` stays a tool for an Agent that wants the records before planning, and the instructions drop Lookup by Files from the order the Agent follows.

## Considered Options

- **Lookup by Files stays a tool only**: rejected; the Agent forgets it, and it is the fallback for exactly the cases where nothing pointed the Agent to a record.
- **The server remembers which records it returned per session**: rejected; the hook knows Claude Code's session and transcript, not the MCP session, and compaction drops records from context that the server would still count.
- **Add the records on every edit**: rejected; it repeats the same records into context on every change to a file.
