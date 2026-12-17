# 04: Lookup by Concept and Aliases

**What to build:** An Agent starting an interview lists the Project's Concepts with their Aliases, fetches the Decision Records tagged with a Concept using either its name or an Alias, and can add Aliases to a Concept so teammates' other names find the same records.

**Blocked by:** 03

**Status:** done

Spec: user stories 22–26, 37–39, 62–64.

- [x] `get_concepts` shows each Concept with its Aliases
- [x] `get_adrs_by_concept(concept)` resolves input against Concept names first, then Aliases, trimmed and case-insensitive; returns records whose concepts include the resolved Concept
- [x] No match → error naming the known Concepts
- [x] Default Results: only Pending and Accepted; `include_rejected` and `include_superseded` flags widen it
- [x] `add_aliases(concept, aliases)`: Alias owned by a different Concept → error naming the owner; Alias the Concept already has → quiet success

## Comments

- Done (uncommitted, branch `feat/adrhub-mcp`). New tools `get_adrs_by_concept` and `add_aliases`; `get_concepts` already showed Aliases as `- Name (aliases: A, B)`.
- Resolution uses `store::find_concept` (Concept names first, then Aliases, compared as `concept_key`: trimmed, inner spaces collapsed, lowercased). `create_adr`'s Concept matching now calls the same function. `add_aliases` also accepts an Alias as its `concept`.
- `get_adrs_by_concept` lists one `- \`ID\` · status · title` line per record, oldest first (`render::adr_lines`, for 05/06 to reuse). Records are matched on their stored concepts compared as `concept_key`, so a differently cased spelling from the hub still matches. When nothing passes the status filter, the reply says so and names both flags. `store::result_statuses(include_rejected, include_superseded)` holds Default Results, for 05/06 to reuse.
- `add_aliases`: the whole batch is checked first. An Alias equal to another Concept's name or Alias (any case) is an error naming that Concept, and nothing is added. Names the Concept already has (its own name, existing Aliases, repeats within the batch) are skipped quietly. Aliases are stored with spaces tidied. An empty `aliases` list is an error, and so is an unknown `concept` (it names the known Concepts).
- Known gap: the check and the write are not atomic. Two Agents adding the same Alias to different Concepts at the same instant could both succeed. A unique multikey index on `aliases` would wrongly treat every Concept with no Aliases as a duplicate, so it is left as is. This is low risk for a single-laptop Local DB.
- Tests: `tests/lookup_by_concept.rs` (7, all green). Full suite 44 green.
