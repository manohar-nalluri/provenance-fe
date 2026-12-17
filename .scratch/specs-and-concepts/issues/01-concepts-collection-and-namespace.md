# 01: `concepts` collection and the shared namespace

**What to build:** In the Local DB (`crates/adrhub-mcp`), rename `glossary` to `concepts` at startup, add `keys[]` with a unique multikey index replacing the collation index and the code-level Alias check, add `updated_by`, and enforce the limits, as in `../spec.md` (Implementation Decisions → Collection rename, Concept shape, Normalization). `add_aliases` keeps its behaviour and also sets `updated_by`/`updated_at`. `create_adr`'s existing auto-add must keep working (ticket 03 changes it).

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] One-time rename `glossary` → `concepts` at startup; backfill `keys[]`; drop old collation index; pre-existing collisions warned, not fatal
- [ ] Unique (project_id, keys) index; duplicate-key errors map to AliasTaken
- [ ] Limits: 1–100 chars after normalization, ≤ 50 Aliases
- [ ] Tests through MCP tool calls, including a database seeded with an old `glossary` collection (user stories 7, 8, 11–17)
