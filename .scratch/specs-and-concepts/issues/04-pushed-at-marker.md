# 04: `pushed_at` marker on local records

**What to build:** Optional `pushed_at` on Specs, Concepts and Decision Records with a (project_id, pushed_at) index, as in `../spec.md` (Implementation Decisions → `pushed_at`). The MCP server only writes it empty: on creation, and on a Concept when `add_aliases` adds at least one Alias.

**Blocked by:** 01

**Status:** ready-for-agent

- [ ] Field and index on all three collections; old records read as empty
- [ ] Created records (all tools, including imports) have empty `pushed_at`
- [ ] `add_aliases` empties it only when something was added
- [ ] Tests read `pushed_at` from Mongo after tool calls (user stories 18–23)
