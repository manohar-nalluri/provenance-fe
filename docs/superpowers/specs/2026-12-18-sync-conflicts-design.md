# Sync conflicts: mock data, Agent-first resolution, user choice

## Intent
Show end to end what happens when Sync pulls an ADR from the global DB that clashes with a local ADR. The Agent tries to resolve the clash; if it cannot, the user decides in the UI. Mock data on both sides makes every path demonstrable.

## Goals
1. `provenance-be`: a seed binary fills the Docker Mongo with mock ADRs, specs and concepts for one Project, including ADRs built to conflict with local ones.
2. `provenance-fe`: the Local DB (tables `adrs`, `specs`, `concepts`) holds mock local ADRs, including the local side of each conflict. Specs and concepts arrive through Sync.
3. On pull, each hub ADR is compared with the local ADR before `apply_hub_adrs` writes it. A Conflict is one ADR overriding another:
   - same ADR id with different content (title, decisions, status, Affects, Rules, other fields), or
   - different ADRs whose Affects overlap and whose Rules contradict.
4. Specs and concepts sync hub to local so the Agent sees them when it builds a feature. `GET /sync` returns `adrs`, `specs` and `concepts`; the app upserts specs into `specs` and concepts into `concepts`. They never conflict.
5. The Agent (headless Task, as in reconciliation) tries first. A resolved conflict is applied and logged with the Agent's reason.
6. An unresolved conflict is stored in a Local DB `conflicts` table and shown in the Conflicts card and tab, replacing the `MOCK_*` constants. The user picks:
   - **Theirs:** the hub ADR is kept; the local one is not applied.
   - **Superseded:** the local ADR is kept as a new ADR that Supersedes the hub's. Nothing is edited or deleted (Sam-ADR-004).

## Non-goals
- Conflict handling for specs and glossary entries: a pull overwrites the local copy (hub wins).
- Pushing specs or glossary entries from the app to the hub (pull only in this task).
- Deleting ADRs on either side.

## Constraints
- `provenance-be` changes: collections `specs` and `concepts`, `/sync` response extended (additive, old clients ignore the new fields), `openapi.json` regenerated.
- The hub already serves specs and concepts on `provenance-be` `develop`, so the backend API change is only the seed.
- Seed is idempotent, takes the sign-in email as an argument, never hard-codes it, and is for local Docker only.
- No `unwrap`/`expect` in non-test code; network, agent and DB work off the UI thread.
- Mock strings in the UI carry the `Mock:` prefix until real data replaces them.

## Approaches
1. Seed: Rust binary next to `gen-openapi` (chosen: reuses `AdrDoc`, `find_or_create_project`, `ensure_link`). `mongosh` script rejected: duplicates the schema.
2. Specs and concepts reach the app through the existing `/sync` call (chosen: one cycle, one `synced_at`). Separate endpoints rejected: second cursor, second round trip.
3. Detection: in the app after each pull, Agent first (chosen: sees unsent local data, no API change for detection itself). Server-side detection in `GET /sync` rejected: cannot see local state, changes the contract. Asking the user for every conflict rejected: ignores Agent-first.

## Mock data (hub side, with the local pairing)
| Hub ADR | Local counterpart | Expected |
|---|---|---|
| same id, only wording differs | local copy | Agent resolves |
| same id, decisions and status differ | local copy | unresolved, UI |
| new id, Affects overlap, Rules contradict | local ADR | unresolved, UI |
| new id, no overlap | none | no conflict |

Plus a few specs and glossary entries on the hub; the local copies start empty or stale and are filled by Sync. The glossary entries seeded include terms the ADRs use in Concepts.

## Documentation
This spec, one ADR (`Sam-ADR-014`, replacing the "global DB wins" line of the Sync Glossary entry), and a README section in `provenance-be` on running the seed.

## Left to the builder
How the local mock data is loaded (dev-only helper in `adrhub-mcp`), the exact overlap test for Affects and Rules, `conflicts` table columns, the Agent prompt.
