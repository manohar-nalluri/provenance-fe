# Design: stable dev signing so the Keychain stops asking

Status: approved by the user ("current is recommended": developer creates the certificate; warn and run unsigned when it is missing). ADR: `Sam-ADR-005`.

## Intent

Signing in stores Google's refresh token in the macOS Keychain. Every `cargo build` makes a new ad-hoc-signed binary (`codesign -dv` shows `Signature=adhoc`, `linker-signed`), which the Keychain treats as a different app, so it asks for the password after every rebuild even after "Always Allow". The fix must hold across rebuilds for as long as the developer keeps the certificate.

## Goals

- After one-time setup, `cargo run` never asks for the Keychain password again after the first "Always Allow".
- Plain `cargo run` and `cargo test` keep working; signing happens automatically.
- A teammate without the certificate is not blocked.

## Non-goals

- No release signing, notarization or app bundle (separate slice).
- No change to where the token is stored (stays in the Keychain, `features/auth/store.rs` untouched).
- The scripts never create certificates or touch keychain trust settings.

## Constraints

- No secrets in the script, logs or docs. Existing `build.rs` secret handling is unchanged.
- Rust stable via rustup; macOS only (`aarch64-apple-darwin` and `x86_64-apple-darwin` runners).
- No commit, stage or push.

## Approaches

1. **Cargo runner that signs, then execs (chosen).** `.cargo/config.toml` sets `runner = "scripts/sign-and-run.sh"`; works with plain `cargo run`/`cargo test`.
2. A `scripts/dev-run.sh` wrapper developers must remember to use: easy to forget.
3. A `build.rs` post-build step: build scripts run before the binary exists, so they cannot sign it.

## Design

- `scripts/sign-and-run.sh <binary> [args...]`:
  1. identity = `$PROVENANCE_SIGNING_IDENTITY` or `provenance-dev`;
  2. if `security find-identity -p codesigning` lists that name, run `codesign --force --sign <identity> --identifier io.foxsense.provenance.dev <binary>`; on failure print a warning;
  3. if the identity is missing, print one line naming the setup step in `README.md`;
  4. always `exec "$@"` (the binary), so signing problems never block running.
- `.cargo/config.toml`: runner for both macOS targets.
- `README.md`: a section "Keychain asks for the password on every rebuild" with the Keychain Access steps (Certificate Assistant, Create a Certificate, Name `provenance-dev`, Identity Type Self Signed Root, Certificate Type Code Signing) and the note that the first run asks once more.
- Glossary: Dev signing identity, Cargo runner.

## Verification

- The script is tested with shell checks: missing identity warns and still execs the binary with its arguments and exit code; a failing `codesign` warns and still execs; arguments with spaces survive.
- The signed path with a real certificate cannot be verified without the developer's certificate; the user confirms with `codesign -dv --verbose=4 target/debug/provenance-fe` (should show the certificate authority, not `adhoc`).
