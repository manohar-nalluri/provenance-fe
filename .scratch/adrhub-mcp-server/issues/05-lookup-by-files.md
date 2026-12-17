# 05: Lookup by Files

**What to build:** An Agent about to change some files calls `get_adrs_for_files` with their paths and gets every Decision Record whose Affects cover them, so it follows decisions governing those files even when no comment or Concept points to them.

**Blocked by:** 03

**Status:** ready-for-agent

Spec: user stories 27–32, 37–39.

- [ ] Accepts absolute or repo-relative paths; made repo-relative against the resolved repo root; paths outside the repo → clear error
- [ ] An Affects entry matches when equal to the path or the path starts with the entry followed by `/`; trailing slashes on entries ignored; no globs
- [ ] Affects `billing/tax` matches `billing/tax/rate.rs` but not `billing/taxes.rs`
- [ ] Each record returned once even when several paths match it
- [ ] Default Results with `include_rejected` / `include_superseded` flags
