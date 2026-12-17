# 03: Supersede, chain-following lookup and history

**What to build:** An Agent revising a decision creates a new Decision Record that Supersedes one or more old ones. The old records become Superseded immediately, even while the new one is Pending. Looking up an old ADR ID (e.g. from a stale code comment) returns the latest record in its Supersede Chain with a note, and `get_adr_history` shows the whole chain as a tree.

**Blocked by:** 02

**Status:** done

Spec: user stories 16, 17, 19–21, 52–59; ADR 0003.

- [x] `create_adr` accepts `supersedes: [ids]`; creating the record and Superseding its targets happen in one MongoDB transaction
- [x] Each target gets status `superseded` and `superseded_by` = new ID; the new record lists its targets in `supersedes`
- [x] One record can Supersede several; targets may be Pending, Accepted or Rejected, by any author
- [x] Target already Superseded → error naming the record that replaced it; target missing → error; in both cases nothing changes (verified through later tool calls)
- [x] `get_adr` on a Superseded ID follows `superseded_by` to the end of the chain (cycle-guarded) and notes the ID asked for; shows the status so a Rejected tip is visible
- [x] `get_adr_history(id)` walks forward to the latest record, then backward through `supersedes` recursively; returns an indented tree oldest → newest with each record's ID, status, title and what it Supersedes; merges (one record superseding several) shown correctly
- [x] Test harness gains a setup helper that sets a record's status (mimicking the Mac app) so Rejected/Accepted cases are testable; it is setup only, never used to verify

## Comments

- Done (uncommitted, branch `feat/adrhub-mcp`). `create_adr` takes `supersedes`; new tool `get_adr_history`; `get_adr` follows the chain.
- `store::create_adr`'s transaction now first checks every target (exists in this Project, not already Superseded), then mints, adds Concepts, inserts, and sets each target to `superseded` with `superseded_by`, `updated_by`, `updated_at`. Any failure aborts the whole transaction. The target update is guarded on `status != superseded`, so when two creates race for the same target the loser gets a write conflict. It retries and then fails with "already Superseded by <winner>".
- Chain walks (`latest_in_chain`, `supersede_tree`) guard against cycles and stop after 1000 records. A `supersedes` entry missing from the DB shows as "missing from the Local DB" in history. There is no automated test for cycles: tools can't create one, and the harness only sets statuses.
- History format: one `- \`ID\` · status · title · supersedes ...` line per record, oldest first. A record's older records come before it, indented one level deeper; the latest record sits at indent 0, and the asked record is marked "← asked".
- `get_adr` on a Superseded ID starts with a `> \`ID\` was Superseded; ...` note line, then the latest record.
- Tests: `tests/supersede_and_history.rs` (12, all green, including a race test that passed 10/10 runs). The harness has a new `TestEnv::set_status`, for setup only.
