# Future spec: accounts and shared workspaces

Status: parked. Not part of v1. To be followed up once the current UI work is done.

## Original idea

Each user signs up with an account and invites other people into a shared workspace.

## What v1 does instead

- No sign-up, invite or workspace screens in the UI.
- The only account step is a minimal "Sign in with Google", because the backend verifies a Google ID token. It is built (PR #1); see `docs/superpowers/specs/2026-12-17-signin-and-startup-design.md`.
- Project access is the caller's project links on the backend (`POST /projects/link` by git remote URL).
- The sidebar keeps its "You · N projects with access" line.

## To decide when this is picked up

- Whether a workspace replaces or sits on top of the backend's per-user project links.
- How inviting someone maps onto linking them to a project.
- Whether sign-up needs more than Google sign-in.
