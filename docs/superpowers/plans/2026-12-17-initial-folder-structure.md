# Initial Folder Structure Implementation Plan

Status: executed and verified on 2026-12-17, then revised to match the current design (the `adrhub-hr` and `sync-api` crates and `data/hr-mock` were removed because the app follows the existing backend, and a `features/auth` folder was added for Google sign-in). The checkbox steps are left unticked as the record of the steps.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Create the empty workspace folder tree, then replace `.gitignore`, with no Rust code and no commits.

**Architecture:** Pure file operations, each verified by a shell command whose output is the pass condition.

**Tech Stack:** Git and POSIX shell.

**Spec:** `docs/superpowers/specs/2026-12-17-initial-folder-structure-design.md`

## Global Constraints

- Never commit, stage, push, merge, rebase, reset or switch branches.
- Before editing, run `git status --short` and `git stash list`. Do not overwrite tracked changes.
- No Cargo manifests, Rust code or dependencies. Leave `src/main.rs`, `Cargo.toml` and `Cargo.lock` untouched.
- `.gitignore` content is copied verbatim from the `gitignore` fenced block in the spec.
- Every empty leaf folder holds an empty `.gitkeep`. Folders with files (`docs/adr`, `docs/superpowers/*`) and parent folders get none.
- Never read or print `.env` or key material. Do not touch `.claude/`, `CLAUDE.md` or the docs.

## Review Focus

- Running the folder creation twice must not fail or duplicate anything (Task 1).
- No ignore rule may hide a `.gitkeep` or the docs: `logs/`, `dist/`, `*.app`, `data/db/` must not match them (Task 2).
- `.env.example` stays un-ignored while `.env` and `.env.local` are ignored (Task 2).
- `.claude/settings.local.json` is ignored but `.claude/skills/**` is not (Task 2).
- No tracked file changes (both tasks end with `git status`).

---

### Task 1: Create the folder tree

**Files:**
- Create: an empty `.gitkeep` in each of these 27 folders:
  - `crates/{adrhub-domain,adrhub-store,adrhub-git,adrhub-sync-client,adrhub-mcp}/{src,tests}`
  - `crates/adrhub-app/{assets,tests,src/theme}`
  - `crates/adrhub-app/src/features/{auth,repo_scan,project_match,access,sync,conflicts,adr_browser,chat,mcp_server,menu_bar,search,status}`
  - `packaging/macos`, `scripts`

**Interfaces:**
- Produces: the tree the later workspace ticket fills in.

- [ ] **Step 1: Write the failing check.** `find . -name .gitkeep -not -path './.claude/*' | wc -l` must print `27`.
- [ ] **Step 2: Run it and confirm it fails.** Expected: `0`.
- [ ] **Step 3: Create the folders and files** with `mkdir -p` and `touch` for each path above.
- [ ] **Step 4: Verify.** Re-run the Step 1 command. Expected: `27`.
- [ ] **Step 5: Verify idempotence.** Re-run Step 3, then the Step 1 command. Expected: no errors and still `27`.
- [ ] **Step 6: Verify nothing else was created.** `find . -type f -not -path './.git/*' -not -path './.claude/*' -not -name .gitkeep` lists only `./.gitignore`, `./CLAUDE.md`, `./README.md`, `./Cargo.toml`, `./Cargo.lock`, `./src/main.rs` (the hello-world scaffold, still present) and the files under `./docs/` (excluding `target/` and `.superpowers/`, which are ignored).

### Task 2: Replace `.gitignore`

**Files:**
- Modify: `.gitignore` (currently only `/target`)

**Interfaces:**
- Consumes: the `gitignore` block in the spec, and the `.gitkeep` files from Task 1.

- [ ] **Step 1: Write the failing check.**

```bash
SCRATCH=/private/tmp/claude-502/s/354146642541/scratchpad
awk '/^## .gitignore/{f=1} f&&/^```gitignore/{g=1;next} g&&/^```$/{exit} g' docs/superpowers/specs/2026-12-17-initial-folder-structure-design.md > "$SCRATCH/expected.gitignore"
diff "$SCRATCH/expected.gitignore" .gitignore
```

- [ ] **Step 2: Run it and confirm it fails.** Expected: `diff` prints differences, exit 1.
- [ ] **Step 3: Overwrite `.gitignore`:** `cp "$SCRATCH/expected.gitignore" .gitignore`.
- [ ] **Step 4: Verify the file matches.** Re-run the `diff`. Expected: no output, exit 0.
- [ ] **Step 5: Verify ignored paths.**

```bash
for p in target/x .DS_Store .idea/x .vscode/x .zed/x .env .env.local a.pem a.key secrets/x a.sqlite a.db .adrhub-dev/x data/db/x mongod.lock a.log logs/x A.app/x a.dmg a.pkg dist/x vendor/mongod/mongod lcov.info a.profraw coverage/x .claude/settings.local.json .claude/skills/x CLAUDE.md CLAUDE.local.md .superpowers/sdd/x; do git check-ignore -q "$p" || echo "NOT IGNORED: $p"; done
```

Expected: no output.

- [ ] **Step 6: Verify kept paths.**

```bash
for p in .env.example docs/adr/Sam-ADR-001_claude-code.md scripts/.gitkeep packaging/macos/.gitkeep crates/adrhub-store/tests/.gitkeep crates/adrhub-app/src/features/sync/.gitkeep; do git check-ignore -q "$p" && echo "WRONGLY IGNORED: $p"; done
```

Expected: no output.

- [ ] **Step 7: Verify visibility and hand off.** `find crates packaging scripts -name .gitkeep | git check-ignore --stdin` prints nothing, which proves no ignore rule hides a `.gitkeep`. Report `git status --short`. The developer commits and pushes.
