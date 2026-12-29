# Files a Task cannot decide become Import conflicts for the developer

Amends ADR 0006, ADR 0013 and Manohar-ADR-002. A reconciliation Task running over ACP cannot ask questions. When it is unsure about an ADR file it calls a new tool, `mark_conflict`, with its reason, the record it would create from the file and, if there is one, the ADR Hub record the file clashes with. Nothing is imported. The Mac app shows each Import conflict, and only the developer settles it, through the app:

- **Clashes with a record**: keep ADR Hub's (the file is left out), use the repo's (imported, Superseding the record), or keep both (imported as it is).
- **Stands alone**: import it or leave it out.

The Task supplies the full record up front, so the developer's choice takes effect without running the Agent again. An open Import conflict is not a decision: the Project is not marked Reconciled and its Initial Upload stays held until all are settled.

A file is decided once. Importing, leaving out or marking a file that already has a decision or an open Import conflict changes nothing and says so, so a retried Task cannot create the same record twice.

The Headless Connection's Tasks are not offered `mark_conflict` and keep their current flow.

## Considered Options

- **Reuse the Sync conflict**: rejected; it needs a record on both sides, and its choices do not include keeping both or a file that stands alone.
- **Import unsure files as Pending**: rejected; Pending means the work is not merged yet, and the record would reach the hub with the Initial Upload.
- **Leave the file undecided with no record of why**: rejected; the developer would have to repeat the Agent's reading.
