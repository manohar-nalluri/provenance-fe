Status: pending

id: Sam-ADR-007

title: Write access is probed with git push --dry-run when the Import popup opens

Affects: crates/adrhub-git/

Concepts: Bitbucket repository, Write access probe, Import, Remote URL

Problem statement: Only repositories the User can push to should be offered for Import. The backend has no endpoint that returns writable repositories, and the app holds no Bitbucket credentials of its own.

Decisions taken: `adrhub-git` gets a `write_access` module with `check_write_access(path, runner) -> WriteAccess { Writable, Denied(String), Unavailable(String) }`. The probe runs `git push --dry-run origin HEAD` in the repository folder, using the User's own git credentials. It runs when the Import popup opens, for each Bitbucket repository, 4 at a time, with a 10 second timeout, `GIT_TERMINAL_PROMPT=0` and SSH `BatchMode=yes` so it never prompts. `runner` is a trait so tests use a fake instead of git. Exit 0 means Writable; non-zero or timeout means Denied and the repository is hidden; a missing `git` binary means Unavailable and a visible error row. Each repository appears in the popup as soon as it passes. If `--dry-run` runs `pre-push` hooks, `--no-verify` is added.

Alternate decisions: A backend endpoint returning writable repositories was rejected because it does not exist and the User ruled it out. Bitbucket OAuth was rejected because it adds a second sign-in and token storage for one yes or no. Probing during the Repository scan was rejected because it sends network traffic from sign-in for every candidate whether or not the User opens Import.

Consequences: Branch protection is not detected: a repository where the User may push in general but not to the protected branch passes the probe. Opening the popup costs one network round trip per candidate, so rows appear gradually. A User with no git credentials configured sees no repositories, and the empty state says so. The probe depends on the `git` binary being installed.

Superseded: none

Superseded by: none

Rules: The Write access probe never prompts and never pushes (always `--dry-run`). It runs only when the Import popup opens, never during the Repository scan. Output that may contain a Remote URL is shown without credentials.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-bitbucket-repo-import-design.md
