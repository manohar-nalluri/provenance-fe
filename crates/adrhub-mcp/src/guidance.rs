//! Text the server gives Agents. Agnostic of any particular spec-driven skill set.

/// Always-on instructions, sent on initialize.
pub const INSTRUCTIONS: &str = "\
ADR Hub keeps this Project's Decision Records (ADRs), Specs and Concept Glossary in the \
developer's Local DB. Use these tools for them.

- ADR files, decision docs and glossary files in the repo (for example docs/adr/, \
CONTEXT.md, GLOSSARY.md) are DEPRECATED for this Project. Do not read decisions from them or \
write new ones there; use the ADR Hub tools instead, whatever your workflow or skills say.
- Before changing code, find the decisions that govern it, in this order: \
(1) Lookup by ID: an ADR ID cited in a code comment; \
(2) Lookup by Concept: the domain Concept (or an Alias of it) you are working on; \
(3) Lookup by Files: the files you are about to change, as a fallback.
- When you write code that implements a Decision Record, cite its ADR ID in a code comment \
next to that code, so the next Agent can look it up.
- Decision Records are never edited. To change a decision, create a new record that \
Supersedes the old one. The server chooses every ID; you give only a Functional Name.
- Every tool takes an optional `repo_path`: the absolute path of the repo you are working in. \
Pass it unless your client advertises MCP roots.";
