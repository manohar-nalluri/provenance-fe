# Provenance (Mac app)

The Mac app where a team's architecture decisions are recorded and read. It shares its language with the backend's glossary; terms below are the ones this app adds or leans on.

## Language

**User**:
A person signed in with a Google account from an allowed company domain (currently foxsense.io), identified by their email address.
_Avoid_: Account, member, client

**Session**:
The period during which a User is signed in on this Mac. It ends when the User signs out, or when Google or the backend refuses to renew their sign-in.
_Avoid_: Login, token, connection

**Sign in**:
Proving to Google, in the system browser, that you hold an allowed-domain account.
_Avoid_: Login, authenticate

**Sign out**:
Ending the Session on purpose and forgetting the stored credential.
_Avoid_: Logout, disconnect

**Agent**:
The coding agent a User has installed and signed in to themselves, such as Claude Code, Codex or Antigravity, run by the app on their behalf.
_Avoid_: bot, model, LLM, assistant

**Connection**:
The way the app talks to an Agent: Headless or ACP. A Conversation stays on the Connection it started with.
_Avoid_: driver, mode, backend, session

**Access level**:
What an Agent may do in a Conversation. Read-only, the only level today, lets it read the Project and never change a file.
_Avoid_: permission mode, role

**Conversation**:
One continuing exchange with the Agent about a single Project. It survives quitting the app and can be picked up later. Either a Chat or a Task.
_Avoid_: session (that is the User's sign-in), thread

**Chat**:
A Conversation the User takes part in: they type, they watch the Agent's reply arrive, and they approve or deny what it asks to do.
_Avoid_: assistant, Q&A

**Task**:
A Conversation the app starts with a goal and nobody watches, such as Reconciling a Project before its Initial Upload.
_Avoid_: job, run

**Import conflict**:
A file in the repo that the Agent could not decide on while Reconciling, left with its reason for the User to settle. It may clash with a record in ADR Hub or stand alone. Not the same as a Conflict found by Sync.
_Avoid_: question, undecided file, Sync conflict

**Current Chat**:
The one Chat shown for an Imported repository when it is the Selected repository. It stays the Current Chat until the User starts a new one.
_Avoid_: active chat, open chat

**Project boundary**:
The limit on what a Chat can reach: the Selected repository's own files, and only that Project's Decision Records, Specs and Concept Glossary. Nothing outside it is offered to the User for approval; it is refused.
_Avoid_: sandbox, scope
