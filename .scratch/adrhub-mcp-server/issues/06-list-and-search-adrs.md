# 06: List and search Decision Records

**What to build:** An Agent at the start of an interview calls `list_adrs` and gets one-line summaries (ID · status · title) of the Project's Decision Records, narrowed by keyword, Concept or Alias, status, or only its own, capped, and told how many matched in total.

**Blocked by:** 03

**Status:** ready-for-agent

Spec: user stories 33–39, 71.

- [ ] One line per record: ID · status · title
- [ ] `query`: case-insensitive match on title, problem statement and decisions taken
- [ ] `concept` filter accepts a Concept or Alias (same matching as Lookup by Concept)
- [ ] `status` filter; `mine` filter (records whose author is the caller's git email)
- [ ] `limit` defaults to 20, with a hard maximum; response states "showing N of M"
- [ ] Default Results with `include_rejected` / `include_superseded` flags
