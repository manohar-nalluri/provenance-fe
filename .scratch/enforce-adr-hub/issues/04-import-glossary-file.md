# 04: `import_glossary_file`

**What to build:** A Task-only tool that adds a repo glossary file's terms as Concepts and Aliases, merging terms that match an existing Concept or Alias into it, logged like the other imports.

**Blocked by:** 01

**Status:** done

Spec: user stories 4, 5.

- [x] New terms become Concepts with their Aliases
- [x] A term matching an existing Concept or Alias (any case/spacing) adds only the missing Aliases; an Alias owned by another Concept is reported, not taken
- [x] Logged; counts as accounted for in `mark_reconciled`

## Comments

- 2026-12-18: Done. `import_glossary_file`: the term's own name decides which Concept it merges into (its Aliases never do); names owned by another Concept are reported and left out; logged as `glossary_imported` with the Concepts touched. Tests: `tests/reconciliation_files.rs`.
