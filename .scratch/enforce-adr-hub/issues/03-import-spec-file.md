# 03: `import_spec_file`

**What to build:** A Task-only tool that stores a repo Spec file as a Spec with a minted Spec ID and `source_path`, logged like `import_adr_file`; skipping accepts Spec files too.

**Blocked by:** 01

**Status:** done

Spec: user stories 3, 5.

- [x] Minted Spec ID, content kept, `source_path` recorded, empty `pushed_at`
- [x] Logged with its reason under the Task id; counts as accounted for in `mark_reconciled`
- [x] Skipping a Spec file is logged and counts as accounted for

## Comments

- 2026-12-18: Done. `import_spec_file`: the server reads the file's text as the Spec content and stores `source_path`; logged as `spec_imported`. `skip_adr_file` already accepts any file and now says so. Tests: `tests/reconciliation_files.rs`.
