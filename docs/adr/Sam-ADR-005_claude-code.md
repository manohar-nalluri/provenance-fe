Status: pending

id: Sam-ADR-005

title: Dev builds are signed with a stable local certificate through a cargo runner

Affects: .cargo/config.toml, scripts/sign-and-run.sh, README.md

Concepts: Dev signing identity, Cargo runner, Session

Problem statement: The app keeps Google's refresh token in the macOS Keychain. The Keychain trusts an app by its code signature. A debug build is signed ad hoc, which identifies the binary only by a hash of its bytes, so every rebuild looks like a new app and macOS asks for the Keychain password again even after "Always Allow".

Decisions taken: A cargo runner (`scripts/sign-and-run.sh`, set in `.cargo/config.toml` for both macOS targets) signs the built binary with a stable Dev signing identity, then runs it. The identity is a self-signed "Code Signing" certificate named `provenance-dev` that each developer creates once in Keychain Access; its name can be overridden with `PROVENANCE_SIGNING_IDENTITY`. The signature uses the fixed identifier `io.foxsense.provenance.dev`, so its identity (identifier plus certificate) is the same on every rebuild and "Always Allow" persists. With no such certificate the runner prints a one-line warning with the setup step and runs the binary unsigned.

Alternate decisions: Failing when the certificate is missing was rejected because it blocks teammates who have not set it up yet. Storing the refresh token in a file was rejected because the Keychain is the safer store. A script that creates and trusts the certificate was rejected because it changes the developer's keychain trust settings. A paid Apple Development certificate is supported through the same variable but is not required.

Consequences: The first run after creating the certificate asks for the Keychain password once more, then stops asking. Developers without the certificate keep the repeated prompt. The runner also wraps `cargo test`, so test binaries are signed too. A shipped app needs a real Developer ID signature, which is not part of this decision.

Superseded: none

Superseded by: none

Rules: The runner never prints, stores or passes any secret. Signing failure never blocks running the binary.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-dev-signing-design.md
