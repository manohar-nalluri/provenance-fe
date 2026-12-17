# 06: List and search Decision Records

**What to build:** An Agent at the start of an interview calls `list_adrs` and gets one-line summaries (ID · status · title) of the Project's Decision Records, narrowed by keyword, Concept or Alias, status, or only its own, capped, and told how many matched in total.

**Blocked by:** 03

**Status:** done

Spec: user stories 33–39, 71.

- [x] One line per record: ID · status · title
- [x] `query`: case-insensitive match on title, problem statement and decisions taken
- [x] `concept` filter accepts a Concept or Alias (same matching as Lookup by Concept)
- [x] `status` filter; `mine` filter (records whose author is the caller's git email)
- [x] `limit` defaults to 20, with a hard maximum; response states "showing N of M"
- [x] Default Results with `include_rejected` / `include_superseded` flags

## Comments

- Done. Newest first. `status` names one status and overrides the include flags. `mine` matches `created_by` to the caller's git email, ignoring case. `limit` defaults to 20, hard maximum 50 (larger values are clamped, 0 is an error); a cut-off list tells the Agent to narrow its search. Tests: `crates/adrhub-mcp/tests/list_adrs.rs`.
