# 08: Guidance

**What to build:** Mid-task, an Agent fetches longer process guidance by topic with `get_guide`, and a developer can start the same workflows as MCP prompts. Every tool's description tells the Agent when to use it. All text is agnostic of any particular spec-driven skill set.

**Blocked by:** 01

**Status:** done

Spec: user stories 73–79.

- [x] `get_guide(topic)` serves `interview`, `authoring`, `review`; unknown topic → error listing the topics
- [x] MCP prompts `adr-interview`, `adr-authoring`, `adr-review` carry the same text as the guide topics
- [x] Guidance says repo ADR/glossary files are deprecated for this Project, gives the lookup order, says to cite ADR IDs in code comments and to Supersede rather than edit
- [x] Every registered tool has a description saying when to use it (re-check once the other tickets land)
