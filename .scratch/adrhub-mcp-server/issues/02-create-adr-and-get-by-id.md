# 02: Create a Decision Record and look it up by ID

**What to build:** An Agent finishing an interview calls `create_adr` with a Functional Name and content, and gets back the record with its server-minted ADR ID, status Pending. It can then fetch that record with `get_adr` and read it as markdown in the team's field order. New Concepts named on the record appear in `get_concepts`.

**Blocked by:** 01

**Status:** ready-for-agent

Spec: user stories 15, 17, 18, 40–47, 48 (except Spec ID validation, see 07), 50, 51, 60, 61, 70, 72; ADRs 0002, 0004.

- [ ] ADR ID = `<Author Hash>_ADR_<Number>_<Functional Name>`; Author Hash = first 8 lowercase hex of SHA-256 of trimmed, lowercased email (tested against a worked example email → known hash)
- [ ] Functional Name normalised to lowercase kebab-case `a-z0-9-`, repeated hyphens collapsed, trimmed, ≤ 50 chars; empty result is an error
- [ ] Number = author's highest existing ADR Number in the Project + 1, zero-padded to 3 digits; different authors have independent counters
- [ ] Unique index on (Project, ID); on duplicate-key the server recomputes and retries a few times
- [ ] Title, problem statement, decisions taken required; at least one Affects and one Concept required; alternate decisions, consequences, rules optional
- [ ] New record stored as `pending`, `created_by` = plain email, using the backend's ADR document shape
- [ ] New Concepts auto-added to the glossary; an existing Concept (any case/spacing) is reused, not duplicated
- [ ] `get_adr(id)` returns markdown in field order: status, ID, title, Affects, Concepts, problem statement, decisions taken, alternate decisions, consequences, Supersedes, Superseded by, Rules, Project, Spec
- [ ] Unknown ADR ID → "not found" tool error
- [ ] No tool exists to edit a Decision Record or set accepted/rejected
