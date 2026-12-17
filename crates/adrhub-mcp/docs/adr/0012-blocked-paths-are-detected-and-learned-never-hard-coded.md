# Blocked Paths are detected per Project and learned, never hard-coded

Spec-driven frameworks keep decisions, Specs and glossaries in different places (Matt Pocock's `docs/adr/`, `CONTEXT.md`, `.scratch/`; Spec Kit's `specs/` and `.specify/memory/`; Kiro's `.kiro/specs/` and `.kiro/steering/`; OpenSpec's `openspec/`; Superpowers' `docs/superpowers/specs/`; BMAD's `docs/prd.md` and `docs/architecture.md`), and a team may use one we have never seen. The hooks therefore match no fixed paths. Each Project stores its own list of Blocked Paths in the Local DB, built three ways:

1. **Detected.** The reconciliation Task reads the repo, works out which framework it uses, and records the paths where it keeps decisions, Specs and glossaries, each with its reason. The known frameworks above are given to the Task as hints, not rules.
2. **Content check.** A Write or Edit whose path is not on the list is still denied when its content looks like a Decision Record, Spec or glossary (for example ADR headings such as `## Decision` and `## Consequences`, or a `Status:` line with Accepted or Superseded).
3. **Learned.** A path the content check denies is added to the list, with source `learned`, so later reads of it are blocked too.

The developer can see and edit the list in the Mac app.

## Considered Options

- **A fixed list of known paths in the hook**: rejected; it breaks for any framework or layout not on it.
- **Content check only**: rejected; reads cannot be judged by content before they happen, and a large share of reads would need parsing.
- **Block every markdown file outside source folders**: rejected; it stops READMEs, changelogs and plans that ADR Hub does not hold.
