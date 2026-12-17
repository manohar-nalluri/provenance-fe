# Records live in the Local DB, not the repo

_Amended by [ADR 0011](0011-adr-hub-is-enforced-by-claude-code-hooks.md): Claude Code hooks enforce this, on top of the instructions._

Decision Records, Specs and the Concept Glossary are written and read only through this MCP server, against the Local DB. Nothing is written to the repository. Spec-driven skills (Matt Pocock's, Superpowers) normally keep ADRs as files in `docs/adr/`; for projects using ADR Hub those files are deprecated, and the server's prompts tell the Agent to use its tools instead. This keeps one copy that the Mac app can sync to the global hub, so every teammate's Agent reads the same decisions.

## Considered Options

- **ADR files in the repo, indexed by the server**: rejected; two sources of truth that drift, and hand edits bypass ID assignment and Supersede.
