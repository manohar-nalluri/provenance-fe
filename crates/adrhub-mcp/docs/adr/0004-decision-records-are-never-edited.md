# Decision Records are never edited; Supersede is the only change

_Amended by [ADR 0009](0009-a-change-to-only-affects-concepts-or-rules-updates-the-record-in-place.md): a change to only Affects, Concepts or Rules updates the record in place._

Once created, a Decision Record's content never changes, even while Pending. Any change, including a tweak during the interview, is a new Decision Record that Supersedes the old one. Lookup by ID on an old ADR ID returns the latest record in its Supersede chain, and a separate history lookup returns the whole chain. This keeps every step of the reasoning, and keeps code comments that cite an old ADR ID pointing at the current decision.

## Considered Options

- **Edit Pending records in place** (the hub's API allows it): rejected; the reasoning between drafts is lost, and IDs cited in code could silently change meaning.

## Consequences

Numbers grow quickly during an interview, because every revision mints a new ADR ID. Specs are the exception: they are never Superseded.
