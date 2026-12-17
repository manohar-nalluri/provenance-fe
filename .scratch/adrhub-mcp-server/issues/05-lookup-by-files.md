# 05: Lookup by Files

**What to build:** An Agent about to change some files calls `get_adrs_for_files` with their paths and gets every Decision Record whose Affects cover them, so it follows decisions governing those files even when no comment or Concept points to them.

**Blocked by:** 03

**Status:** done

Spec: user stories 27–32, 37–39.

- [x] Accepts absolute or repo-relative paths; made repo-relative against the resolved repo root; paths outside the repo → clear error
- [x] An Affects entry matches when equal to the path or the path starts with the entry followed by `/`; trailing slashes on entries ignored; no globs
- [x] Affects `billing/tax` matches `billing/tax/rate.rs` but not `billing/taxes.rs`
- [x] Each record returned once even when several paths match it
- [x] Default Results with `include_rejected` / `include_superseded` flags
