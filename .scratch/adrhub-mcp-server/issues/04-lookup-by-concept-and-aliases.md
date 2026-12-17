# 04: Lookup by Concept and Aliases

**What to build:** An Agent starting an interview lists the Project's Concepts with their Aliases, fetches the Decision Records tagged with a Concept using either its name or an Alias, and can add Aliases to a Concept so teammates' other names find the same records.

**Blocked by:** 03

**Status:** ready-for-agent

Spec: user stories 22–26, 37–39, 62–64.

- [ ] `get_concepts` shows each Concept with its Aliases
- [ ] `get_adrs_by_concept(concept)` resolves input against Concept names first, then Aliases, trimmed and case-insensitive; returns records whose concepts include the resolved Concept
- [ ] No match → error naming the known Concepts
- [ ] Default Results: only Pending and Accepted; `include_rejected` and `include_superseded` flags widen it
- [ ] `add_aliases(concept, aliases)`: Alias owned by a different Concept → error naming the owner; Alias the Concept already has → quiet success
