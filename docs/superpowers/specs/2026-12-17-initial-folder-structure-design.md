# ADR Hub: initial folder structure design

Status: approved in conversation on 2026-12-17 (re-created after the original docs were deleted by the developer).

## Intent

ADR Hub keeps one set of architecture decisions per team so every developer's agent builds on the same rules. This change lays the repository foundation for the Mac app: the empty folder tree and `.gitignore`. No application code is written.

## Goals

- Create the empty workspace folder tree below, each empty leaf folder held by a `.gitkeep`.
- Replace `.gitignore` with the full ignore set below.

## Non-goals

- No Cargo manifests, crates, Rust code or dependencies. The workspace conversion is a later ticket.
- The existing hello-world scaffold (`src/main.rs`, root `Cargo.toml`, `Cargo.lock`) is left untouched. Removing it is a later decision.
- No commit, stage or push by the assistant. The developer pushes.
- Not yet designed: ADR data model, MCP server, chat bot, menu bar, error handling, testing.

## Constraints

- Cargo workspace with one app process (approach A). Alternatives rejected: a single app crate (domain and MCP tangled with the UI, API cannot share types) and a workspace with a background daemon (two processes and IPC the spec does not need).
- The ADR file format and naming are in the repo `CLAUDE.md` and are final as drawn on the team whiteboard.
- The local ADR DB is a bundled `mongod`, and the hub is the existing backend `provenance-be`. MongoDB's server license (SSPL) needs a check before distribution beyond the organization.

## Structure

```text
.
├── .gitignore
├── CLAUDE.md
├── .claude/
├── crates/
│   ├── adrhub-domain/{src,tests}
│   ├── adrhub-store/{src,tests}
│   ├── adrhub-git/{src,tests}
│   ├── adrhub-sync-client/{src,tests}
│   ├── adrhub-mcp/{src,tests}
│   └── adrhub-app/
│       ├── assets/
│       ├── tests/
│       └── src/
│           ├── theme/
│           └── features/{auth,repo_scan,project_match,access,sync,conflicts,
│                         adr_browser,chat,mcp_server,menu_bar,search,status}/
├── docs/{adr,superpowers/specs,superpowers/plans}/
├── packaging/macos/
└── scripts/
```

Each feature folder is later filled with `mod.rs`, `state.rs`, `view.rs`, `service.rs` and `actions.rs` where needed.

## .gitignore

```gitignore
# Rust build output
/target/
**/*.rs.bk

# macOS
.DS_Store
.AppleDouble
.LSOverride
._*
.Spotlight-V100
.Trashes
.fseventsd
.DocumentRevisions-V100
.TemporaryItems

# Editors and IDEs
.idea/
.vscode/
.zed/
*.swp
*.swo
*~

# Local environment and secrets
.env
.env.*
!.env.example
*.pem
*.key
secrets/

# Local databases and mongod data
*.sqlite
*.sqlite3
*.db
.adrhub-dev/
data/db/
mongod.lock

# Logs
*.log
logs/

# Built bundles and downloaded binaries
*.app
*.dmg
*.pkg
dist/
vendor/mongod/

# Coverage and profiling
/coverage/
lcov.info
*.profraw
*.profdata
tarpaulin-report.html
flamegraph.svg

# Claude Code and Superpowers (personal, not shared)
.claude/
CLAUDE.md
CLAUDE.local.md
.superpowers/
```

`Cargo.lock` is committed once the workspace exists, because this is a binary app.

## Done when

- Every leaf folder above exists and is held by a `.gitkeep` (27 files; `adrhub-hr`, `sync-api` and `data/hr-mock` were removed because the app follows the existing backend, and `features/auth` was added for sign-in), and nothing else new exists besides the docs and the ADR.
- `.gitignore` matches the block above, and every `.gitkeep` shows in `git status`.
- No tracked file changed, and nothing is committed, staged or pushed by the assistant.

## Left to the builder

- How the folders and `.gitkeep` files are created.
