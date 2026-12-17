# Enforcement starts only after every ADR, Spec and glossary file is in the Local DB

Amends ADR 0006 and Manohar-ADR-002. Blocking the repo's files is safe only when nothing in them is lost, so the order is fixed: link the repo, reconcile, mark the Project Reconciled, and only then do the hooks block. Reconciliation now imports Specs (`import_spec_file`) and glossary files (`import_glossary_file`, which adds Concepts and Aliases) as well as Decision Records, and records the Blocked Paths (ADR 0012). The Mac app marks a Project Reconciled only when every file under its Blocked Paths has an import or skip in the reconciliation log; otherwise the mark is refused and names the files still unaccounted for.

Specs and glossaries are blocked along with Decision Records. Framework steps that read their own Spec back from disk (Spec Kit's `/plan` and `/tasks`, for example) are denied and redirected to `get_spec`; the team accepts that, since ADR Hub is the one place Specs live.

Once the Project is Reconciled, the Mac app offers one commit, which the developer confirms, that deletes the imported files and adds the ADR Hub note to `CLAUDE.md`. Left-out files stay in the repo, as Manohar-ADR-002 requires, but are still blocked. A Task still never changes files.

## Considered Options

- **Block first, import later**: rejected; decisions still only in the repo would become unreadable.
- **Block Decision Records and glossaries but leave Specs on disk**: rejected; two copies of each Spec would drift.
- **Delete the files automatically after reconciliation**: rejected; deleting from the developer's working tree is hard to undo, so the developer confirms the commit.
