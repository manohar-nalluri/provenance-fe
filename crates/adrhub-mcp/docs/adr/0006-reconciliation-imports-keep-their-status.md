# Reconciliation imports keep their status and can join an existing Supersede Chain

_Amended by [ADR 0013](0013-enforcement-starts-only-after-everything-is-reconciled.md): reconciliation also imports Specs and glossary files, and records Blocked Paths._

Before a Project's Initial Upload, the Mac app's reconciliation Task imports the ADR files still in the repo. These decisions usually predate ADR Hub and were merged long ago, so an imported record is created in the status its file records (Pending, Accepted or Rejected) instead of Pending; the Initial Upload stores Status as the client sends it (backend ADR 0003). Records created any other way still start Pending.

When a record already in the Local DB replaces an imported file's decision, the imported record is created Superseded, with `superseded_by` pointing at that record, and that record gains the imported one in `supersedes`. This is the only change reconciliation makes to an existing record, an exception to ADR 0004: its content is untouched, only the link is added, the same kind of change Supersede already makes to `status` and `superseded_by`. Without it, Lookup by ID on the imported record would reach its replacement, but the replacement's history would not show it.

## Considered Options

- **Leave the replaced file out**: rejected; its reasoning would be lost from ADR Hub.
- **Link one way only**: rejected; the Supersede Chain would differ depending on which end it is read from.
- **Import everything as Pending**: rejected; old decisions would wait for a merge that never comes.
