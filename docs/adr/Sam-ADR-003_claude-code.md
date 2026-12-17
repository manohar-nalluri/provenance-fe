Status: pending

id: Sam-ADR-003

title: Repository scan runs in the background and the Main window opens after the First batch

Affects: crates/adrhub-app/src/app.rs, crates/adrhub-app/src/features/repo_scan/, crates/adrhub-app/src/features/startup/, crates/adrhub-app/src/features/home/, crates/adrhub-app/src/features/mod.rs, crates/adrhub-app/Cargo.toml, crates/adrhub-git/, Cargo.toml

Concepts: Repository scan, First batch, Startup screen, Main window

Problem statement: Scanning a whole home folder can take long enough that a Startup screen which waits for the end of the Repository scan looks hung. The User needs to reach the Main window quickly and see real results arrive.

Decisions taken: The Repository scan is a shared model (`RepositoryScan`) that runs on a background executor and streams each Repository to its observers. The Startup screen and the Main window both observe it. The Startup screen hands over to the Main window as soon as the First batch (10 Repositories) is found, or when the scan ends with fewer, or when it fails. The Main window keeps updating live and shows a note while the scan is still running. Ending the Session drops the scan and stops its work.

Alternate decisions: Waiting for the whole scan before opening the Main window was rejected because it can look hung on large home folders. Opening the Main window immediately with an empty list was rejected because the User sees nothing real for the first seconds and cannot tell whether the scan found anything.

Consequences: The list changes while the User reads it, so the Main window sorts it on every render. The First batch count is a fixed constant until the User asks for another value. The Startup screen no longer owns the scan result.

Superseded: none

Superseded by: none

Rules: The scan runs only on a background executor, never on the UI thread. UI code reads Repositories from `RepositoryScan` and does not start its own scan.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-repo-scan-design.md
