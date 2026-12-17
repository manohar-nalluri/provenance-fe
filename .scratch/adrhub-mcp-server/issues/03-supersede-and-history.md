# 03: Supersede, chain-following lookup and history

**What to build:** An Agent revising a decision creates a new Decision Record that Supersedes one or more old ones. The old records become Superseded immediately, even while the new one is Pending. Looking up an old ADR ID (e.g. from a stale code comment) returns the latest record in its Supersede Chain with a note, and `get_adr_history` shows the whole chain as a tree.

**Blocked by:** 02

**Status:** ready-for-agent

Spec: user stories 16, 17, 19–21, 52–59; ADR 0003.

- [ ] `create_adr` accepts `supersedes: [ids]`; creating the record and Superseding its targets happen in one MongoDB transaction
- [ ] Each target gets status `superseded` and `superseded_by` = new ID; the new record lists its targets in `supersedes`
- [ ] One record can Supersede several; targets may be Pending, Accepted or Rejected, by any author
- [ ] Target already Superseded → error naming the record that replaced it; target missing → error; in both cases nothing changes (verified through later tool calls)
- [ ] `get_adr` on a Superseded ID follows `superseded_by` to the end of the chain (cycle-guarded) and notes the ID asked for; shows the status so a Rejected tip is visible
- [ ] `get_adr_history(id)` walks forward to the latest record, then backward through `supersedes` recursively; returns an indented tree oldest → newest with each record's ID, status, title and what it Supersedes; merges (one record superseding several) shown correctly
- [ ] Test harness gains a setup helper that sets a record's status (mimicking the Mac app) so Rejected/Accepted cases are testable; it is setup only, never used to verify
