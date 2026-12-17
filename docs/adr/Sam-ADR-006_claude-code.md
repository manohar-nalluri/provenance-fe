Status: pending

id: Sam-ADR-006

title: Repository scan keeps only Bitbucket repositories

Affects: crates/adrhub-git/

Concepts: Repository, Repository scan, Remote URL, Bitbucket repository

Problem statement: Sam-ADR-002 lists every git folder under the home folder that has a Remote URL. The product only links Bitbucket projects, so listing GitHub, GitLab or internal clones shows repositories the User can never import, and stores URLs the app has no use for.

Decisions taken: `adrhub-git` gains `is_bitbucket_remote(url)`, true when the host is `bitbucket.org` or contains `bitbucket`. `ScanOptions` gains `keep_only_bitbucket`, on by default, applied before `on_found`, so a Repository whose `origin` remote is not on Bitbucket is never stored or reported. Only the `origin` remote decides; a Repository records `origin_url`. The rest of the scan (hidden folders skipped, credentials removed from the Remote URL, no symlinks) stays as Sam-ADR-002 decided.

Alternate decisions: Filtering in the Import popup was rejected because every non-Bitbucket Repository would still be held in memory and passed around. Matching only `bitbucket.org` was rejected because self-hosted Bitbucket servers use other hosts. Asking the backend which hosts are supported was rejected because no such endpoint exists.

Consequences: A repository whose only remote is not on Bitbucket is invisible to the app. A host that contains the word `bitbucket` but is not Bitbucket would pass the filter and is then caught by the Write access probe. The option can be switched off in code for tests.

Superseded: Sam-ADR-002

Superseded by: none

Rules: Code that needs Repositories reads them from the Repository scan result and never sees a non-Bitbucket repository. The host check lives only in `is_bitbucket_remote`.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-bitbucket-repo-import-design.md
