# 02: Create a Decision Record and look it up by ID

**What to build:** An Agent finishing an interview calls `create_adr` with a Functional Name and content, and gets back the record with its server-minted ADR ID, status Pending. It can then fetch that record with `get_adr` and read it as markdown in the team's field order. New Concepts named on the record appear in `get_concepts`.

**Blocked by:** 01

**Status:** done

Spec: user stories 15, 17, 18, 40–47, 48 (except Spec ID validation, see 07), 50, 51, 60, 61, 70, 72; ADRs 0002, 0004.

- [x] ADR ID = `<Author Hash>_ADR_<Number>_<Functional Name>`; Author Hash = first 8 lowercase hex of SHA-256 of trimmed, lowercased email (tested against a worked example email → known hash)
- [x] Functional Name normalised to lowercase kebab-case `a-z0-9-`, repeated hyphens collapsed, trimmed, ≤ 50 chars; empty result is an error
- [x] Number = author's highest existing ADR Number in the Project + 1, zero-padded to 3 digits; different authors have independent counters
- [x] Unique index on (Project, ID); on duplicate-key the server recomputes and retries a few times
- [x] Title, problem statement, decisions taken required; at least one Affects and one Concept required; alternate decisions, consequences, rules optional
- [x] New record stored as `pending`, `created_by` = plain email, using the backend's ADR document shape
- [x] New Concepts auto-added to the glossary; an existing Concept (any case/spacing) is reused, not duplicated
- [x] `get_adr(id)` returns markdown in field order: status, ID, title, Affects, Concepts, problem statement, decisions taken, alternate decisions, consequences, Supersedes, Superseded by, Rules, Project, Spec
- [x] Unknown ADR ID → "not found" tool error
- [x] No tool exists to edit a Decision Record or set accepted/rejected

## Comments

- Done (uncommitted, branch `feat/adrhub-mcp`). Tools `create_adr` and `get_adr`. New modules: `ids.rs` (Author Hash, Functional Name, Numbers), `render.rs` (ADR markdown in field order). `store.rs` holds the backend's `AdrDoc` shape, indexes (adrs unique on project_id+adr_id; glossary unique on project_id+concept, case-insensitive collation; created on the first write, an existing index with other options is kept) and `create_adr`: one transaction that mints the Number, adds new Concepts and inserts the record; retried up to 10 times on duplicate-key or TransientTransactionError. Tests: `tests/create_and_get_adr.rs` (14, all green; the concurrent-create test passed 15/15 runs).
- Concepts on a new record resolve against glossary names, then Aliases, comparing trimmed, space-collapsed, lowercased forms; the record stores the glossary's spelling. New Concepts are stored with spaces tidied.
- `spec` is stored as given; checking that the Spec ID exists is left to ticket 07. `supersedes` is left to ticket 03; `create_adr` has the single transaction ticket 03 needs.
- Missing (not blank) required args fail at the MCP protocol level (invalid params) because the schema marks them required; blank values return tool errors that name the field.
