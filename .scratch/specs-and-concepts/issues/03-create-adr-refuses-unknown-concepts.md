# 03: `create_adr` refuses unknown Concepts

**What to build:** Replace `create_adr`'s auto-add of unknown tags with an UnknownConcept refusal listing every unknown tag and up to five close matches; Aliases resolve to the Concept's name. `import_adr_file` keeps auto-adding. Update guidance and tool descriptions. See `../spec.md` (Implementation Decisions → `create_adr`, `import_adr_file`, Guidance) and `crates/adrhub-mcp/docs/adr/0007-concepts-are-created-on-purpose.md`.

**Blocked by:** 02

**Status:** ready-for-agent

- [x] UnknownConcept with unknown tags and close matches; nothing written on refusal
- [x] Alias tags stored as the Concept's name, de-duplicated
- [x] `import_adr_file` still adds unknown tags
- [x] Guidance ground rules, `authoring` topic, and `create_adr`/`get_concepts` descriptions updated
- [x] Existing tests updated to create Concepts first; new cases for user stories 4–6, 9, 10
