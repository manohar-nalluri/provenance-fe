Status: pending

id: Manohar-ADR-003

title: Guardrails are installed per laptop and never committed to the repository

Affects: crates/adrhub-app/src/features/

Concepts: Guardrails, Citation Check, Decision Review, Imported repository

Problem statement: An Imported repository should be checked against its Decision Records: deterministically by the Citation Check and its Rule Checks, and by the Agent through Decision Review. The files that set this up have to live somewhere.

Decisions taken: Add Guardrails writes `.provenance/guardrails.md` and lists it in `.git/info/exclude`. It also installs a pre-commit hook in `.git/hooks` that runs `adrhub check`. The User can opt out of the hook in the dialog; if the Local DB is not running, the hook refuses the commit. Nothing is committed. The app owns the `.md` file and rewrites it when it changes; a version line lets the repository header warn when it is out of date. Remove Guardrails undoes every step. Decision Review re-runs `adrhub check` over the whole branch, because any Agent can skip the hook with `git commit --no-verify`.

Alternate decisions: Committing the guardrail files and a CI job was rejected for v1. Decision Records live in each laptop's Local DB, not in the repository (adrhub-mcp ADR 0001), so CI has nothing to check against. A hook that lets the commit through when the Local DB is down was rejected, because the deterministic check would then be silently skipped.

Consequences: Each developer installs Guardrails for themselves, and nothing stops a commit from someone who has not. The hook slows a commit down but cannot block it outright; Decision Review is the backstop. A true hard block needs a server-side check, which is out of v1.

Superseded: none

Superseded by: none

Rules: Add Guardrails never writes a file that git would commit. Remove Guardrails leaves the repository exactly as it was before Add Guardrails.

Project: provenance-fe (.git)

Spec: none
