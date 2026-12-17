Status: pending

id: Sam-ADR-002

title: Repository scan reads .git/config directly in adrhub-git

Affects: Cargo.toml, crates/adrhub-git/

Concepts: Repository, Repository scan, Remote URL

Problem statement: The app must find every git folder under the home folder that has a remote, and keep the remote URLs so each one can later be linked to a backend project by URL. The scan walks a large tree, so it must be fast, testable without git installed, and must not add a heavy build dependency.

Decisions taken: `adrhub-git` walks folders with `std::fs` and reads each `.git/config` as text to extract the `url` values under `[remote "..."]` sections. It skips every hidden (dot) folder at any depth, because tool caches and plugin clones such as `~/.cache/pre-commit/` and `~/.claude/plugins/` hold git clones that are not the User's projects. It also skips `node_modules` and `target` at any depth and `Library` and `.Trash` at the scan root, does not follow symlinks, does not search inside a found repository, skips a `.git` file (worktree or submodule), and counts folders it cannot read instead of failing. Credentials embedded in a remote URL (`user:password@`, or a token before `@` on `http(s)`) are removed by the scanner before the Repository is stored, so no consumer sees them; a bare `git@` user on `ssh://` is kept. `.git/config` section and key names are matched case-insensitively, trailing `#`/`;` comments and surrounding double quotes are dropped from values.

Alternate decisions: Scanning hidden folders was rejected because the first real run listed pre-commit and Claude plugin clones as repositories. Skipping only a named list of tool folders was rejected as a list that never ends. The `git2` crate was rejected because it adds a heavy C build dependency for a read-only need. Running `git remote -v` per repository was rejected because it spawns hundreds of processes and needs git installed.

Consequences: A repository kept inside a hidden folder is not listed (the option `skip_hidden_folders` can be turned off in code). Unusual configs (`includeIf`, a `[remote "x"] url=...` written on one line, worktrees, submodule `.git` files, a symlinked `.git`) are not followed, so those repositories are not listed. A password containing an unencoded `/` is not recognised as a credential (git requires it percent-encoded). The parser is small and fully tested on temporary folders. macOS may ask for permission on Desktop, Documents and Downloads on the first scan; a denied folder is counted as unreadable.

Superseded: none

Superseded by: none

Rules: Code that needs the list of Repositories reads it from the scan result and never walks the disk itself. Remote URLs are never stored, shown or logged with credentials.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-repo-scan-design.md
