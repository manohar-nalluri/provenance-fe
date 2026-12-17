# Dev Signing Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans (or subagent-driven-development). Steps use checkbox syntax.

**Goal:** `cargo run` signs the debug binary with a stable local certificate so the macOS Keychain stops asking after every rebuild.

**Architecture:** A cargo runner script signs the built binary, then execs it. Missing certificate or failed signing only warns.

**Tech Stack:** POSIX sh, `codesign`, `security`, cargo `runner`.

**Spec:** `docs/superpowers/specs/2026-12-17-dev-signing-design.md`. ADR: `docs/adr/Sam-ADR-005_claude-code.md`.

## Global Constraints

- The script never prints, stores or passes any secret, and never creates certificates or changes keychain trust.
- Signing problems never block running the binary; the binary's exit code is preserved.
- Do not touch `crates/`. No commit, stage or push.

## Review Focus

- Missing certificate: warning, binary still runs. Task 1.
- `codesign` failure: warning, binary still runs. Task 1.
- Arguments containing spaces and the binary's exit code survive. Task 1.
- `cargo run` and `cargo test` still work with the runner configured. Task 2.

### Task 1: Runner script

**Files:** Create `scripts/sign-and-run.sh`, `scripts/test-sign-and-run.sh`.

- [ ] **Step 1: Write `scripts/test-sign-and-run.sh`** with fake `security` and `codesign` on `PATH` and a fake binary. Cases: `missing_identity_should_warn_and_still_run`, `present_identity_should_sign_with_fixed_identifier`, `codesign_failure_should_warn_and_still_run`, `exit_code_should_be_preserved`, `arguments_with_spaces_should_survive`, `identity_override_should_be_used`.
- [ ] **Step 2: Run it; expect FAIL (script missing).**
- [ ] **Step 3: Implement `scripts/sign-and-run.sh`** per the spec (executable bit set).
- [ ] **Step 4: Run it; expect every case PASS.**

### Task 2: Cargo wiring and docs

**Files:** Create `.cargo/config.toml`; modify `README.md`.

- [ ] **Step 1: Add runners for `aarch64-apple-darwin` and `x86_64-apple-darwin`.**
- [ ] **Step 2: Run `cargo test --workspace`; expect the same results as before and the runner warning once per test binary.**
- [ ] **Step 3: Add the README section with the certificate steps.**
- [ ] **Step 4: User check:** create the certificate, run `cargo run`, `codesign -dv --verbose=4 target/debug/provenance-fe` shows the certificate authority (not `adhoc`); rebuild and confirm no new prompt. Unverified until the user does this.
