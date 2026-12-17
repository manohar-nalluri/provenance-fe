Status: pending

id: Sam-ADR-009

title: Link each chosen repository once at import and remember it in a local file per email

Affects: crates/adrhub-sync-client/, crates/adrhub-app/src/features/saved_repositories/, crates/adrhub-app/src/features/repo_import/

Concepts: Project link, Imported repository, Import, Remote URL, Session

Problem statement: Each repository must be linked to a backend project by its Remote URL, but linking on every launch would repeat backend calls and the app has no list of what the User already imported. The backend list endpoint is not the source of truth the User wants to rely on.

Decisions taken: On confirm in the Import popup the app calls `POST /projects/link` with `{ "remote_url": "<origin, credentials removed>" }` once per newly chosen repository, 4 at a time, through `call_with_auth`. `adrhub-sync-client` gets `link_project(base_url, token, remote_url) -> Result<LinkedProject, ApiFailure>` with `LinkedProject { project_id, identifier, adrs }`. Each success is remembered in `features/saved_repositories` as `SavedRepository { path, remote_url, project_id, identifier, adrs }` in a JSON file in the app data folder, one file per signed-in email, written atomically (temp file, then rename). A missing file is an empty list; a corrupt file is an empty list plus a visible message. A repository that failed to link is not saved, and its row shows a retry. Later launches load the file and open the Main window with no scan and no link call. The `+ Import` pill reopens the popup, which leaves out Imported repositories (matched by normalized origin URL, not by path) and links only the newly chosen ones. A 401 or 403 ends the Session; 422 shows "Backend could not recognize this remote URL"; the base URL comes from `PROVENANCE_API_URL` and unset is a visible error.

Alternate decisions: `GET /projects` as the source of the list was rejected because the User wants the app to remember its own imports. The empty `adrhub-store` crate was rejected because it has no `Cargo.toml` and a small module is enough. A database was rejected as more than a list needs. Linking on every launch was rejected because the link is a one-time action.

Consequences: Imports made on another machine or with another email do not appear until imported again. The ADR list shown is the one returned at link time and is not refreshed until a later slice adds `GET /sync`. A moved or deleted folder keeps its saved row, shown dimmed with "Folder not found". If the file write fails, an error is shown and the in-memory list is kept.

Superseded: none

Superseded by: none

Rules: Never call `POST /projects/link` for an Imported repository and never on launch. Saved files and link requests never contain a Remote URL with credentials.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-bitbucket-repo-import-design.md
