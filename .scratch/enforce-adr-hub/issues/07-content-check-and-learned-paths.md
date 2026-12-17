# 07: Content check and learned Blocked Paths

**What to build:** Write and Edit of a `.md` file not on the list are denied when the content looks like a Decision Record, Spec or glossary, and the path is added with source `learned`. Markers: `../spec.md` (Content check).

**Blocked by:** 05

**Status:** done

Spec: user story 9.

- [x] ADR-shaped, Spec-shaped and glossary-shaped writes denied and learned
- [x] A README, changelog or plan with one matching heading passes
- [x] A learned path then blocks Read too

## Comments

- 2026-12-18: Done. Markdown (`.md`/`.mdx`) only. Decision Record: two or more of the ADR headings, a Status line with a status word, or `ADR` in the title. Spec: a spec-named file (`*spec*`, `prd`, `requirements`) with a User Stories / Requirements / Acceptance Criteria heading. Glossary: `GLOSSARY`, `CONTEXT` (and `-MAP`) by name.
