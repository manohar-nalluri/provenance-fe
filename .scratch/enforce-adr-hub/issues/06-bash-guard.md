# 06: Bash guard

**What to build:** The `pre-tool-use` endpoint denies a Bash call whose command names a Blocked Path, repo-relative or absolute, with the same redirect reasons.

**Blocked by:** 05

**Status:** done

Spec: user story 8.

- [x] `cat docs/adr/x.md`, `echo ... > CONTEXT.md`, `sed -i ... specs/001/spec.md` denied
- [x] Commands not naming a Blocked Path pass (no false match on a path that only shares a prefix, e.g. `docs/adrs-old` vs `docs/adr/`)
- [x] README documents that paths built at run time are not caught

## Comments

- 2026-12-18: Done. A command is denied when it names a Blocked Path as a whole path (repo-relative, `./`-relative or absolute under the root); look-alikes such as `docs/adrs-old`, `src/docs/adr.rs` or `CONTEXT.md.bak` pass. Paths built at run time or relative to a `cd` are not caught (README).
