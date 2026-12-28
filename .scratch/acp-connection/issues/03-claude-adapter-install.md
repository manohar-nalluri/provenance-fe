# 03: Install the pinned Claude adapter

**What to build:** The app downloads one pinned version of `claude-agent-acp`, checks its SHA-256 and runs it with the User's own `claude`. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 02

**Status:** done

- [x] A wrong checksum is refused and nothing is run
- [x] Downloads only when ACP is first used, with progress and a clear failure message
- [x] Checks for the lowest `claude` version the adapter supports
- [x] Tells apart: not installed, too old, not signed in
- [x] Never reads or stores credentials

## Comments

2026-12-28: `crates/adrhub-agent/src/acp/adapter.rs`, installed in the app's data folder under `acp-adapter/`. The lowest `claude` is 2.1.327, from the adapter's own `package.json`; Headless keeps its own, higher minimum. Older adapter versions are left on disk when the pin changes.

Known limit: the download's progress is shown in the Chat only. A first Reconcile shows "Reconciling…" while it downloads.
