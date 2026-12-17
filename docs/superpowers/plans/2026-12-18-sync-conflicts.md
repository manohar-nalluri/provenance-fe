# Sync conflicts Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Seed the hub's Docker Mongo with mock ADRs, specs and concepts; sync all three to the Local DB; detect ADR conflicts on pull, let the Agent try first, and show the rest in the UI for the user to pick Theirs or Superseded.

**Architecture:** `provenance-be` already serves specs and concepts through `GET /sync`; a seed binary fills them. In `provenance-fe`, `apply_hub_adrs` stops silently skipping unsent local ADRs: it returns conflict candidates, a resolver (headless Agent, fakeable) decides, unresolved ones land in a Local DB `conflicts` table that the Conflicts card/tab render.

**Tech Stack:** Rust, axum + mongodb (`provenance-be`), gpui + SQLite file DB (`provenance-fe`), `adrhub-agent` headless Agent.

**Spec:** `docs/superpowers/specs/2026-12-18-sync-conflicts-design.md`

## Global Constraints
- No `unwrap()`/`expect()` in non-test code; return `Result`. Names are whole words.
- Comments: none unless needed, Google-style Args/Returns (code-comments skill). Code following an ADR carries `// ADR: Sam-ADR-014`, one line per ADR id, in each file or function that follows it.
- The hub already names the glossary collection `concepts` and the `/sync` field `concepts` (also the Local DB table); the spec's word `glossary` is updated in Task 9.
- `provenance-be` work happens on `develop` as fast-forwarded to `origin/develop` (user instruction, 2026-12-18); nothing there is committed unless the user asks.
- Specs and concepts: pull only, hub wins, never conflict. ADRs only conflict.
- Mock UI strings keep the `Mock:` prefix only for data that is still mock; real conflicts show real text.
- Seed never hard-codes an email, is idempotent, local Docker only.
- No commits, staging, branch switches or pushes unless the user asks (user rule overrides "frequent commits"). 
- Check before finishing each task: `cargo check`, `cargo test` (FE: `cargo clippy --all-targets --all-features --locked -- -D warnings`, `cargo fmt`; BE: same commands in its root). BE tests need the Docker Mongo up (`docker compose up -d` in `provenance-be`).
- Coverage standard 85% on changed code with the repo's own tool.

## Review Focus
- Hub returns an ADR whose `adr_id` matches a local ADR that is already pushed and differs: normal update, must NOT be a conflict.
- Local ADR unsent and identical to the hub's: no conflict, mark pushed.
- Hub ADR with overlapping Affects against a local ADR that is Superseded or Rejected: must not raise a conflict.
- `/sync` called by an older client or with `since` set: new `specs`/`concepts` arrays are present (possibly empty) and filtered by `updated_at`.
- Resolving the same conflict twice (double click), or after the hub changed again: second call is a no-op error, not a duplicate ADR.
- Seed run twice, or with an email whose domain is not allowed: no duplicates, clear error.

---

## File structure
- `provenance-be/src/seed/{mod,data}.rs`, `src/bin/seed.rs`: seed logic (testable lib) and CLI.
- `provenance-fe/crates/adrhub-sync-client/src/sync.rs`: `HubSpec`, `HubConcept`, `SyncPage` extended.
- `provenance-fe/crates/adrhub-mcp/src/conflict.rs` (new): pure detection; `src/store.rs` + `db/schema.sql`: `conflicts` table; `src/reconciliation.rs`: `apply_hub_adrs` outcome, `apply_hub_specs`, `apply_hub_concepts`, `resolve_conflict`.
- `provenance-fe/crates/adrhub-app/src/features/sync/`: cycle calls the resolver; `features/conflicts/resolver.rs` (new): Agent-backed resolver behind a trait.
- `provenance-fe/crates/adrhub-app/src/features/home/{mod,mock}.rs`: Conflicts card/tab from real data.
- `provenance-fe/crates/adrhub-mcp/src/bin/seed_local.rs` (new): local mock ADRs.
- `provenance-fe/docs/adr/Sam-ADR-014_claude-code.md`, `docs/adr/GLOSSARY.md`, `provenance-be/README.md`.

---

### Task 1: (dropped) Hub specs, concepts and `/sync`
Already on `provenance-be` `develop` (specs, concepts, `GET /sync` returning `adrs`, `specs`, `concepts`; ADRs also carry `rule_checks`). Nothing to build; Task 2 uses these models.

### Task 2: Seed binary and README (provenance-be)
**Files:** create `src/seed/mod.rs`, `src/seed/data.rs`, `src/bin/seed.rs`, `tests/seed.rs`; modify `src/lib.rs`, `README.md` (create if missing).

**Interfaces:**
- Consumes: `develop`'s `specs::{SpecDoc, store}`, `concepts::{ConceptDoc, normalize, store}`, `adrs::AdrDoc` (including `rule_checks`, empty in the mock data); Spec ids follow `specs/spec_id.rs`; `projects::store::{find_or_create_project, ensure_link}`; `adrs::AdrDoc`.
- Produces: `pub async fn run(db: &Database, user_email: &str, project_identifier: &str) -> Result<SeedReport, SeedError>` where `SeedReport { adrs: usize, specs: usize, concepts: usize }`; CLI `cargo run --bin seed -- <email> [project-identifier]` (default identifier `example.com/acme/payments`; reads Mongo config like `main.rs`).

Mock data in `data.rs` (hub side; the local side is Task 8). All ADR ids use the form `Sam_ADR_0NN`:

| Hub ADR | Purpose | Local pair (Task 8) |
|---|---|---|
| `Sam_ADR_001` same text but reworded Decisions | Agent can resolve | local unsent `Sam_ADR_001`, wording differs |
| `Sam_ADR_002` Decisions and status differ | unresolved | local unsent `Sam_ADR_002`, status `pending` vs hub `accepted` |
| `Sam_ADR_003` Affects `src/payments/`, Rules "retries use exponential backoff" | unresolved overlap | local unsent `Sam_ADR_020`, Affects `src/payments/`, Rules "retries use fixed delay" |
| `Sam_ADR_004` Affects `src/reports/` | no conflict | none |

Plus 3 specs and 6 concepts (terms used in the ADRs' `concepts` and `spec` fields).

- [ ] **Step 1: Failing tests (`tests/seed.rs`, harness from `tests/common`)** — `seed_creates_linked_project_with_adrs_specs_concepts` (counts 4/3/6; then `GET /sync` as the email returns them, specs and concepts included), `seed_twice_does_not_duplicate`, `seed_rejects_empty_email` (`SeedError::InvalidEmail`).
- [ ] **Step 2:** `cargo test --test seed` → FAIL.
- [ ] **Step 3:** Implement with upserts keyed on `(project_id, adr_id|spec_id|keys)`; `ensure_link` for the email; set `created_by`/`updated_by` to `seed@example.com`-style constant, not the user's email.
- [ ] **Step 4:** README section "Mock data": `docker compose up -d`, then the seed command, and the table above. Run: `cargo test`, clippy → clean.

### Task 3: Sync client reads specs and concepts
**Files:** modify `crates/adrhub-sync-client/src/sync.rs`; tests in `crates/adrhub-sync-client/tests/` (or the file's own test module, matching existing style).

**Interfaces:** Produces `HubSpec { spec_id, title, content, created_by, created_at, updated_at }`, `HubConcept { concept, aliases, created_by, updated_by, created_at, updated_at }`, `SyncPage { adrs, specs, concepts, synced_at }` with `#[serde(default)]` on `specs`/`concepts` so an older hub still parses.

- [ ] **Step 1: Failing tests** — `sync_page_parses_specs_and_concepts`, `sync_page_without_new_fields_defaults_to_empty`.
- [ ] **Step 2:** `cargo test -p adrhub-sync-client` → FAIL. **Step 3:** add the types (`// ADR: Sam-ADR-012` stays; add `// ADR: Sam-ADR-014`). **Step 4:** tests PASS.

### Task 4: Conflict detection (pure) and `conflicts` table
**Files:** create `crates/adrhub-mcp/src/conflict.rs`; modify `db/schema.sql`, `src/store.rs`, `src/lib.rs`.

**Interfaces:**
- Produces: `pub enum ConflictKind { SameIdDifferentContent, OverlappingAffects { local_adr_id: String } }`; `pub fn detect(hub: &AdrDoc, local: &[AdrDoc]) -> Option<(ConflictKind, AdrDoc /*the local ADR*/)>`; `pub struct ConflictDoc { project_id, hub: AdrDoc, local: AdrDoc, kind, state: ConflictState, agent_reason: Option<String>, created_at }`, `pub enum ConflictState { Open, ResolvedTheirs, ResolvedSuperseded }`; store fns `insert_conflict`, `open_conflicts(db, project_id)`, `find_conflict(db, id)`, `set_conflict_state`; table `conflicts` created like the other tables (JSON doc + generated `project_id`; unique `(project_id, hub_adr_id, local_adr_id)` while open).
- Detection rules: conflict only when the local ADR is unsent (`pushed_at` null) **and** its content fields (everything except `created_at`, `updated_at`, `updated_by`, `pushed_at`) differ from the hub's (same id), **or** ids differ, both are not `Superseded`/`Rejected`, Affects overlap (equal path or one is a folder prefix of the other) and Rules sets differ.

- [ ] **Step 1: Failing tests (in `conflict.rs`)** — `same_id_unsent_differs_is_conflict`, `same_id_pushed_and_differs_is_not_conflict`, `same_id_unsent_identical_is_not_conflict`, `different_id_overlap_rules_differ_is_conflict`, `different_id_overlap_same_rules_is_not_conflict`, `overlap_with_superseded_local_is_not_conflict`, `folder_prefix_counts_as_overlap`, `disjoint_affects_is_not_conflict`; store: `open_conflicts_round_trips_and_filters_by_project`, `duplicate_open_conflict_is_not_inserted_twice`.
- [ ] **Step 2:** `cargo test -p adrhub-mcp conflict` → FAIL. **Step 3:** implement (pure fn first, then schema + store for both `Db::Mongo` and `Db::File` as the other collections do). **Step 4:** PASS; clippy clean.

### Task 5: `apply_hub_*` produce conflicts; specs and concepts applied
**Files:** modify `crates/adrhub-mcp/src/reconciliation.rs` (and `store.rs` helpers), tests in the same file.

**Interfaces:**
- Consumes: Task 3 `HubSpec`/`HubConcept`, Task 4 `detect`/store.
- Produces: `pub struct ApplyOutcome { pub changed: usize, pub conflicts: Vec<ObjectId> }` (ids of the conflicts newly recorded); `LocalDb::apply_hub_adrs(&self, identifier, records) -> Result<ApplyOutcome, LocalDbError>` (replaces the `usize` return; update callers); `LocalDb::apply_hub_specs(&self, identifier, &[HubSpecRecord]) -> Result<usize, LocalDbError>`; `LocalDb::apply_hub_concepts(&self, identifier, &[HubConceptRecord]) -> Result<usize, LocalDbError>` (upsert, hub wins, stamped `pushed_at`); `LocalDb::open_conflicts(&self, identifier) -> Result<Vec<ConflictDoc>, LocalDbError>`.

- [ ] **Step 1: Failing tests** — update the existing `apply_hub_adrs` tests for the new return type; add `apply_hub_adrs_records_conflict_instead_of_skipping_unsent`, `apply_hub_adrs_still_applies_non_conflicting`, `apply_hub_specs_overwrites_local`, `apply_hub_concepts_overwrites_and_keeps_key_uniqueness` (alias clash with another concept returns `LocalDbError`, not a panic), `apply_hub_specs_rejects_bad_date`.
- [ ] **Step 2:** FAIL. **Step 3:** implement; the unsent-skip in `upsert_hub_adr` becomes: call `detect` first, on `Some` insert the conflict and leave the local record untouched. **Step 4:** `cargo test -p adrhub-mcp` PASS.

### Task 6: Resolving a conflict (Theirs / Superseded)
**Files:** modify `crates/adrhub-mcp/src/reconciliation.rs`, `src/ids.rs` (reuse its id generator), tests.

**Interfaces:** Produces `pub enum Choice { Theirs, Superseded }`; `LocalDb::resolve_conflict(&self, identifier, conflict_id: ObjectId, choice: Choice, reason: Option<&str>) -> Result<(), LocalDbError>`; errors `ConflictNotOpen`, `ConflictNotFound`.
- Theirs: the hub ADR overwrites the local record with the same id (or is inserted if ids differ), marked pushed; the local ADR is dropped only when ids are equal (it was replaced), otherwise kept as is.
- Superseded: the hub ADR is stored as received (pushed); a **new** ADR is created from the local content with a fresh id from `ids.rs`, `supersedes = [hub adr_id]`, unsent, so the next push sends it; the old local record with the clashing id is not edited. Every resolution is written to `reconciliation_log`.

- [ ] **Step 1: Failing tests** — `theirs_replaces_same_id_local_with_hub`, `theirs_keeps_local_when_ids_differ`, `superseded_creates_new_adr_superseding_hub_one`, `superseded_new_adr_is_unsent`, `resolve_twice_returns_conflict_not_open`, `resolve_unknown_conflict_is_not_found`, `resolution_is_logged_with_reason`.
- [ ] **Step 2:** FAIL. **Step 3:** implement. **Step 4:** PASS.

### Task 7: Agent-first resolver and cycle wiring
**Files:** create `crates/adrhub-app/src/features/conflicts/resolver.rs`; modify `features/conflicts/mod.rs`, `features/sync/mod.rs` (the `Store` trait: `apply` returns `ApplyOutcome`, add `specs`/`concepts` apply and `open_conflicts`/`resolve`), `agent_services.rs`.

**Interfaces:**
- Produces: `pub enum Verdict { Resolve { choice: Choice, reason: String }, Unresolved { reason: String } }`; `pub trait ConflictResolver: Send + Sync { fn decide(&self, conflict: &ConflictDoc) -> Verdict; }`; `AgentConflictResolver` (headless Agent, same launch path as `Reconciliation`, prompt: given both ADRs choose `theirs`, `superseded` or `unresolved`; reply parsed as JSON; anything unparsable or an Agent error is `Unresolved`). 
- Cycle step order: push, pull, apply specs, concepts, ADRs; for each new conflict ask the resolver; `Resolve` → `Store::resolve`; `Unresolved` → left open with `agent_reason` saved.

- [ ] **Step 1: Failing tests (fake resolver and fake store, as the existing cycle tests do)** — `cycle_auto_resolves_when_agent_decides`, `cycle_leaves_conflict_open_when_agent_unresolved`, `cycle_leaves_conflict_open_when_agent_errors`, `cycle_applies_specs_and_concepts`, `agent_reply_parsing_rejects_garbage` (unit test for the parser).
- [ ] **Step 2:** `cargo test -p adrhub-app sync` → FAIL. **Step 3:** implement. **Step 4:** PASS, clippy clean.

### Task 8: Conflicts card/tab from real data, buttons, local mock data
**Files:** modify `crates/adrhub-app/src/features/home/{mod,mock}.rs` and its tests; create `crates/adrhub-mcp/src/bin/seed_local.rs`.

**Interfaces:** Consumes `LocalDb::open_conflicts`, `resolve_conflict`. `ConflictCardModel` gets owned rows `{ id, title, summary, agent_reason }`; tab label `Conflicts <n>`; each row has two buttons labelled `Theirs` and `Superseded` that call `resolve_conflict` off the UI thread and refresh the list (disabled while running; failures shown as one notice). `MOCK_CONFLICTS*` are removed once nothing uses them (and from `MOCK_VISIBLE_STRINGS`). `seed_local`: `cargo run -p adrhub-mcp --bin seed_local -- <project-identifier>` inserts the four local ADRs of Task 2's table as unsent records (idempotent), no email needed.

- [ ] **Step 1: Failing tests** — model tests (`conflict_card_lists_open_conflicts`, `conflict_tab_label_counts_open_conflicts`, `no_conflicts_hides_card`), gpui test simulating a click on each button (see gpui-testing skill) asserting the right `Choice`, `seed_local_is_idempotent`.
- [ ] **Step 2:** FAIL. **Step 3:** implement. **Step 4:** `cargo test`, clippy, `cargo fmt --check` clean. Then run the app once against the seeded Docker hub (`cargo run`, Refresh) and confirm: ADR_001 auto-resolved or shown, ADR_002 and ADR_003 shown, ADR_004 applied silently.

### Task 9: ADR, glossary, spec touch-up
**Files:** create `docs/adr/Sam-ADR-014_claude-code.md`; modify `docs/adr/GLOSSARY.md`, `docs/superpowers/specs/2026-12-18-sync-conflicts-design.md` (`glossary` → `concepts`).

- [ ] **Step 1:** ADR fields in the CLAUDE.md order; `Status: pending`; `Superseded: none` (the old "global DB wins" Sync entry in the Glossary is not an ADR; note it in Consequences); `Affects` lists the files above; `Spec` points at the spec; `Rules`: "A pull never overwrites an unsent local ADR; a conflict is resolved by the Agent or by the user's choice of Theirs or Superseded."
- [ ] **Step 2:** Glossary: add Conflict, Theirs, Superseded choice; reword Sync to "replaces ... ADRs ... except conflicts; also pulls specs and concepts, hub wins." Only official terms in ADR `Concepts`.
- [ ] **Step 3:** Verify every file following the ADR has the `// ADR: Sam-ADR-014` tag (`grep -rn "Sam-ADR-014" crates`).

### Final verification
- [ ] `cargo test`, `cargo clippy --all-targets --all-features --locked -- -D warnings`, `cargo fmt --check` in both repos; coverage on changed code ≥ 85%.
- [ ] Remove debug output and scaffolding; run `pr-reviewer` and `/security-review`; finish with the change-summary.
