# A change to only Affects or Concepts updates the record in place

Amends [ADR 0004](0004-decision-records-are-never-edited.md). When `create_adr` Supersedes exactly one record and the new record repeats its decision (same title, problem statement, decisions taken, alternate decisions, consequences, Rules and Spec; an omitted Spec keeps the old one), the server mints nothing. It updates the old record's Affects and Concepts in place, keeps its ADR ID and marks it unsent so the change is pushed. If Affects and Concepts match too, the call is refused, so the Agent notices that it changed nothing. A record's content is still never edited.

Affects and Concepts say where a decision applies and how to find it, not what was decided. Superseding to change them filled the Supersede Chain with steps that recorded no change of reasoning, gave every retag a new ADR ID, and made the Agent copy the whole record to change one tag.

## Considered Options

- **Supersede on every change** (ADR 0004 as written): rejected for tag-only changes, for the reasons above.
- **A separate retag tool**: rejected; the Agent already revises through `create_adr`, and the server can tell a retag from a revision by comparing the two records.

## Consequences

Retags of records merged into one (several `supersedes`) and records imported by `import_adr_file` still go through Supersede: a merge is always a new decision, and an import must create one record per ADR file for the reconciliation change log. Narrowing a record's Affects may change where a decision applies without a new ADR ID; if that is a change of decision, the Agent should also change the content so it Supersedes.
