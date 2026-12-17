# Concepts are created on purpose; create_adr refuses unknown ones

A Decision Record may only be tagged with a Concept that already exists in the Project's Concept Glossary, either by its name or by an Alias. An Agent adds a Concept with `create_concept`, and `create_adr` refuses an unknown tag, listing the closest existing Concepts so the Agent either reuses one or creates a new one deliberately. The global hub applies the same rule. The Concept Glossary is shared by everyone on the Project, so it has to be a check, not a side effect: auto-adding let near-duplicates such as "tax-rounding" and "Tax rounding" creep in, which split Lookup by Concept.

## Considered Options

- **Auto-add unknown Concepts in `create_adr`** (the previous behaviour): rejected. It is convenient, but every typo or rewording became a permanent, synced Concept.

## Consequences

Creating the first Decision Record about a new idea takes two calls. The Initial Upload is exempt, as for every other hub write rule.
