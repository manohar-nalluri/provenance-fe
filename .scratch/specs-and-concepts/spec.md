# Spec: Specs and Concepts in the Local DB and MCP server

Status: ready-for-agent

Companion spec for the hub: `provenance-be/.scratch/specs-and-concepts/spec.md`.

## Problem Statement

The Local DB already holds a Project's Decision Records, Specs and Concept Glossary, but it was shaped before the hub could store Specs and Concepts, and it treats the Concept Glossary as a side effect. `create_adr` silently adds any unknown tag as a new Concept, so near-duplicates such as "tax-rounding" and "Tax rounding" pile up and split Lookup by Concept. There is no way for an Agent to create a Concept on purpose. The rule that an Alias belongs to one Concept is checked in code before writing, so two writers can race past it. The collection is called `glossary` while the hub calls it `concepts`. And nothing records which local Specs, Concepts and Decision Records the hub has not yet accepted, so the Mac app's sync loop, being built separately, has nothing to push from.

## Solution

An Agent creates Concepts deliberately with a new `create_concept` tool, and `create_adr` refuses a tag that is neither a Concept nor an Alias, pointing the Agent at the closest existing Concepts. The Local DB's Concept Glossary moves to a `concepts` collection whose unique index enforces the shared namespace of names and Aliases, the same scheme as the hub. Every local Spec, Concept and Decision Record carries a `pushed_at` marker that says whether the hub has it, giving the sync loop a clear list of what to send. The spec documents the push and pull contract that the sync loop must follow.

## User Stories

### Creating and using Concepts

1. As an Agent, I want a `create_concept` tool taking a name and optional Aliases, so that I can add a Concept to the Project's Concept Glossary on purpose.
2. As an Agent, I want `create_concept` to refuse a name that is already a Concept, in any case or spacing, and tell me which Concept it is, so that I use the existing one instead of duplicating it.
3. As an Agent, I want `create_concept` to refuse a name or Alias that is already another Concept's Alias, and tell me which Concept owns it, so that every Alias resolves to one Concept.
4. As an Agent, I want `create_adr` to refuse a tag that is neither a Concept nor an Alias, listing the closest existing Concepts, so that I either reuse one or create a new one deliberately.
5. As an Agent, I want `create_adr` to accept an Alias as a tag and store the Concept's name, so that Lookup by Concept finds the record under any of its names.
6. As an Agent, I want `create_adr` to refuse a record if any tag is unknown, without creating anything, so that I never get a half-made record.
7. As an Agent, I want `add_aliases` to keep refusing an Alias owned by another Concept, now enforced by the database, so that two writers can't both win.
8. As an Agent, I want `get_concepts` to keep returning every Concept with its Aliases, so that I can choose tags before creating a record.
9. As an Agent, I want the guidance text to tell me to check `get_concepts` and call `create_concept` before tagging a record with a new idea, so that I follow the workflow without trial and error.
10. As an Agent reconciling existing ADR files, I want `import_adr_file` to keep adding unknown tags as Concepts, so that importing history before the Initial Upload isn't blocked, as the hub exempts the Initial Upload too.
11. As a developer, I want Concept names and Aliases limited to 1–100 characters and at most 50 Aliases per Concept, matching the hub, so that the hub never refuses what the Local DB accepted.

### The Local DB

12. As a developer upgrading the Mac app, I want my existing `glossary` collection renamed to `concepts` with all its Concepts kept, so that I lose nothing.
13. As a developer, I want the rename to happen once, on its own, when the MCP server starts, so that I don't run a migration by hand.
14. As a developer, I want each Concept to hold the normalized forms of its name and Aliases in one indexed list, so that the database refuses any collision even under concurrent writes.
15. As a developer, I want the normalization rule (trim, collapse whitespace, lowercase) to be exactly the hub's, so that the two never disagree about whether two names are the same.
16. As a developer, I want existing Concepts that already collide (from before the namespace was enforced) reported at startup rather than crashing the server, so that I can clean them up.
17. As a developer, I want a Concept to record who last added Aliases and when, matching the hub's fields, so that synced and local Concepts have the same shape.

### What the hub has not seen yet

18. As the sync loop, I want every local Spec, Concept and Decision Record to carry `pushed_at`, empty until the hub accepts it, so that I know exactly what to upload.
19. As the sync loop, I want records an Agent creates through the MCP to start with an empty `pushed_at`, so that new work is always picked up.
20. As the sync loop, I want adding Aliases to a Concept to empty its `pushed_at` again, so that new Aliases are uploaded.
21. As the sync loop, I want records that existed before this change to have an empty `pushed_at`, so that the Initial Upload sends them.
22. As the sync loop, I want to write records received from the hub with `pushed_at` already set, so that they are never sent back.
23. As the sync loop, I want an index that finds unsent records cheaply, so that each loop doesn't scan the whole Local DB.

### Contract for the sync loop (implemented elsewhere)

24. As the sync loop, I want to push in the order Specs, then Concepts, then Decision Records, so that the hub never sees a record that cites something it lacks.
25. As the sync loop, when the hub answers `alias_taken`, I want to drop the local Alias, keep the hub's Concept, and log it to `reconciliation_log`, so that the hub stays the source of truth.
26. As the sync loop, when the hub answers `spec_conflict`, I want to leave the Spec unsent, log it and surface it in the app, so that a human resolves a Spec ID clash instead of me retrying forever.
27. As the sync loop, when the hub answers `spec_not_found` or `unknown_concept`, I want to retry the Decision Record on the next loop, so that a dependency still uploading doesn't lose the record.
28. As the sync loop, on network errors and 5xx, I want to retry with backoff, so that outages heal on their own.
29. As the sync loop, when a pulled Concept matches a local one by normalized name, I want to merge their Aliases, and when a pulled Alias belongs to a different local Concept, keep the hub's version and log it, so that the Local DB converges on the hub.

## Implementation Decisions

- **Collection rename.** At startup, if `glossary` exists and `concepts` does not, rename it. Then backfill `keys[]` on every Concept that lacks it and drop the old collation index on (`project_id`, `concept`). If a backfill exposes a pre-existing collision, keep the server running and warn, as index-creation conflicts are handled today.
- **Concept shape** becomes `project_id`, `concept`, `aliases[]`, `keys[]`, `created_by`, `updated_by`, `created_at`, `updated_at`, `pushed_at`, matching the hub plus `pushed_at`. `keys[]` is the normalized name followed by every normalized Alias, with a unique multikey index on (`project_id`, `keys`). This replaces the collation index and the code-level Alias check; a duplicate-key error maps to the existing AliasTaken error (or a new ConceptExists error when the clashing key is the requested name of an existing Concept).
- **Normalization** stays the existing concept-key rule and is the one used for `keys[]`, lookups and tag resolution.
- **`create_concept(concept, aliases[])`**: new MCP tool, optional `repo_path` like every other tool. Validates the limits, inserts one Concept with empty `pushed_at`, and returns the created Concept. Refuses ConceptExists or AliasTaken naming the owning Concept.
- **`create_adr`**: replace the auto-add of unknown Concepts with a refusal, UnknownConcept, listing every unknown tag and up to five closest existing Concepts by normalized similarity (substring or small edit distance on names and Aliases). Known tags resolve to the owning Concept's name, de-duplicated. This runs inside the existing creation transaction, so a refusal writes nothing.
- **`import_adr_file`** keeps auto-adding unknown tags, consistent with the Initial Upload exemption in MCP ADR 0007 and hub ADR 0003. The Concepts it adds have empty `pushed_at`.
- **`add_aliases`**: same behaviour as today, now enforced by the index; it sets `updated_by`, `updated_at`, and empties `pushed_at` when at least one Alias was added.
- **`pushed_at`** (optional timestamp) on Specs, Concepts and Decision Records, with a sparse-friendly index on (`project_id`, `pushed_at`). The MCP server only ever writes it empty; only the sync loop sets it.
- **Guidance**: update the ground rules and the `authoring` topic, plus the `create_adr` and `get_concepts` tool descriptions, to describe the new Concept workflow.
- **Specs** need no shape change: the Local DB already stores them as the hub will, and `create_adr` already requires `spec` to be an existing Spec ID.
- Hub error codes the sync loop relies on: `spec_conflict` (409), `alias_taken` (409), `spec_not_found` (422), `unknown_concept` (422), `invalid_spec_id` (422). See the companion spec.

## Testing Decisions

- Test only through MCP tool calls against a real Local Mongo, the existing seam in `crates/adrhub-mcp/tests` (`common` starts the server against a per-test database). No unit tests of normalization or store functions; normalization is exercised by sending names that differ in case and spacing.
- Prior art: `create_and_get_adr.rs` (creation rules and errors), `lookup_by_concept.rs` (Alias resolution), `specs.rs`, `reconciliation.rs` (imports), `guidance.rs` (guide text).
- Cases that must exist: `create_concept` happy path, duplicate name in other case, Alias that is another Concept's name, name that is another Concept's Alias; `create_adr` with an unknown tag is refused, names close matches, and creates nothing; `create_adr` with an Alias stores the Concept's name; `import_adr_file` with an unknown tag still adds it; `add_aliases` empties `pushed_at`; new records have empty `pushed_at`; a database seeded with an old `glossary` collection is readable through `get_concepts` after startup; limits are enforced.
- `pushed_at` is observable through the Local DB itself (the sync loop's only interface), so tests may read it directly from Mongo after a tool call.

## Out of Scope

- The sync loop itself: scheduling (planned every 10 minutes), calling the hub, setting `pushed_at`, merging pulled records, and the failure handling in stories 24–29. Someone else is building it; this spec defines the contract it relies on.
- Hub changes: companion spec in `provenance-be`.
- Renaming or deleting Concepts, removing Aliases, editing Specs.
- Cleaning up Concepts that already collide; they are only reported.

## Further Notes

- MCP ADR 0007 (`crates/adrhub-mcp/docs/adr/0007-concepts-are-created-on-purpose.md`) records why `create_adr` stopped auto-adding Concepts.
- The MCP glossary (`crates/adrhub-mcp/GLOSSARY.md`) is already updated for Concept, Alias and Concept Glossary.
- The Local DB is meant to mirror the hub's collections, holding only Projects the User has a Link to.
