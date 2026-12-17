# 02: `create_concept` MCP tool

**What to build:** A new `create_concept(concept, aliases[])` tool, as in `../spec.md` (Implementation Decisions → `create_concept`). Refuses ConceptExists or AliasTaken naming the owning Concept.

**Blocked by:** 01

**Status:** ready-for-agent

- [ ] Tool registered with optional `repo_path`, validated limits, returns the created Concept
- [ ] ConceptExists for a name matching an existing Concept (any case/spacing); AliasTaken for a name or Alias owned elsewhere
- [ ] Tests for user stories 1–3
