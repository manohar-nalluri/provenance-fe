# A change to only Affects, Concepts or Rules updates the record in place

Amends [ADR 0004](0004-decision-records-are-never-edited.md). When `create_adr` Supersedes exactly one record and the new record repeats its decision (same title, problem statement, decisions taken, alternate decisions, consequences and Spec; an omitted Spec keeps the old one), the server mints nothing. It updates the old record's Affects, Concepts and Rules in place, keeps its ADR ID and marks it unsent so the change is pushed. If those match too, the call is refused, so the Agent notices that it changed nothing. The rest of a record's content is still never edited.

Affects and Concepts say where a decision applies and how to find it; Rules are the checkable statements derived from it. None of them is the decision itself. Superseding to change them filled the Supersede Chain with steps that recorded no change of reasoning, gave every such change a new ADR ID, and made the Agent copy the whole record to change one field.

## Considered Options

- **Supersede on every change** (ADR 0004 as written): rejected for these fields, for the reasons above.
- **A separate update tool**: rejected; the Agent already revises through `create_adr`, and the server can tell an update from a revision by comparing the two records.

## Consequences

Records merged into one (several `supersedes`) and records imported by `import_adr_file` still go through Supersede: a merge is always a new decision, and an import must create one record per ADR file for the reconciliation change log. A Rule or Affects change can change what a decision requires or where it applies without a new ADR ID or a history step; if it is a change of decision, the Agent should also change the decisions taken so it Supersedes.
