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
