# A new Decision Record needs a Spec; a revision may omit it

The team works Spec first: the Concepts are named, the Spec is agreed, and only then are the Decision Records that come out of it recorded. `create_adr` enforces this. A new Decision Record (one that Supersedes nothing) must cite the Spec ID of an existing Spec in its Project; without one the call fails and tells the Agent to `create_spec` first. A revision (a record that Supersedes others) may omit `spec`, so that records made before this rule can still be revised. The Concept Glossary needs no step of its own: Concepts named on a record join it when the record is created.

When the Agent revises a record, the new record replaces the old one whole. The server does not copy fields across; the guidance tells the Agent to read the old record with `get_adr` and carry over every field it is not changing, including `spec`. The link between the two records never depends on the Agent: the server sets `supersedes` and `superseded_by` in the same transaction (ADR 0003), and the old record stays readable (ADR 0004).

## Considered Options

- **Spec stays optional** (the original user story 48): rejected; decisions were recorded with no Spec behind them, which breaks the team's Spec-first flow.
- **Spec required on every record, revisions included**: rejected; a record made before this rule could never be revised.
- **The server copies the old record's fields into the revision**: not done for now; the Agent sends the whole record, guided by the `authoring` guide.
