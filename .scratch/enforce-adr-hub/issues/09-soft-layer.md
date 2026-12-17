# 09: Soft layer: session-start hook and guidance

**What to build:** `POST /hooks/session-start` returns `additionalContext` with the ground rules and the Project's Blocked Paths; `INSTRUCTIONS` and `GROUND_RULES` say Blocked Paths are off limits and Lookup by Files is automatic.

**Blocked by:** 05

**Status:** done

Spec: user stories 14, 15.

- [x] Context returned for a Reconciled Project, empty otherwise
- [x] Fires on `startup`, `resume` and `compact` sources
- [x] `guidance.rs` tests updated for the new wording

## Comments

- 2026-12-18: Done. `POST /hooks/session-start` answers `additionalContext` (ground rules plus the Project's Blocked Paths) on every source. Instructions and ground rules now say Blocked Paths are refused and that Lookup by Files runs before edits.
