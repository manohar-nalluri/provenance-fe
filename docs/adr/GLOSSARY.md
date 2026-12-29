# Glossary

Official terms for this project. An ADR's `Concepts` field uses only these terms.

Term: User
Description: A person signed in to the app with a foxsense.io Google account.

Term: Sign in
Description: Obtaining a Google ID token through the system browser, and keeping Google's refresh token in the macOS Keychain.

Term: Sign out
Description: Ending the Session on purpose and forgetting the stored refresh token.

Term: Session
Description: The signed-in state of the User. It ends on Sign out, on expiry of the stored credential, or when the backend rejects the User.

Term: Remote URL
Description: A `url` value under a `[remote "..."]` section of a repository's `.git/config`. Shown to the User without embedded credentials.

Term: Repository
Description: A local folder that contains a `.git` directory and at least one Remote URL. Folders with no Remote URL are not Repositories for this app.

Term: Repository scan
Description: The search of the home folder for Repositories. It runs in the background. The startup screen calls it "Scanning repositories".

Term: First batch
Description: The number of Repositories (10) after which the Main window opens while the Repository scan keeps running.

Term: Startup screen
Description: The full-window screen shown after Sign in that reports the real progress of startup steps.

Term: Main window
Description: The window shown after the Startup screen. It lists the Repositories found so far and updates as the Repository scan continues.

Term: Selected repository
Description: The Repository the User clicked in the Main window's left list. Identified by its path. None is selected when the Main window first opens.

Term: Dev signing identity
Description: The self-signed code-signing certificate (default name `provenance-dev`) that developers use to sign debug builds so the macOS Keychain keeps trusting the app across rebuilds.

Term: Cargo runner
Description: The program cargo runs in place of the built binary (`scripts/sign-and-run.sh`). It signs the binary with the Dev signing identity and then runs it.

Term: Bitbucket repository
Description: A Repository whose Remote URL host is `bitbucket.org` or contains `bitbucket`. Only Bitbucket repositories are kept by the Repository scan.

Term: Write access probe
Description: The check that the User can push to a Bitbucket repository, run as `git push --dry-run origin HEAD` when the Import popup opens. A repository that fails it is not listed.

Term: Import
Description: The User action, started from the `+ Import` pill in the Main window's middle pane, that opens a popup listing Bitbucket repositories the User can push to and links the chosen ones to the backend.

Term: Imported repository
Description: A Bitbucket repository the User imported and whose Project link succeeded. Also called "Saved repository". Remembered in a local file per signed-in email.

Term: Project link
Description: The one-time backend call `POST /projects/link` with a repository's Remote URL, made when the User imports it. It returns the project id and the ADRs.

Term: Mock data
Description: Placeholder content with no backend source (the Conflicts card and the Conflicts tab). Every visible string carries the prefix `Mock:` and the constants are named `MOCK_*`.

Term: Theme tokens
Description: The named colour, spacing and radius values in `theme/mod.rs`. UI code reads them from there and never uses literal values.

Term: Profile card
Description: The block at the bottom of the Main window's left panel showing the Google photo (letter avatar when there is none) and the Google name. Clicking it opens a menu with the email and Sign out.

Term: Chat input
Description: The text box in the chat pane. It takes text from the macOS text system, keeps a caret, sends on Enter and grows up to 6 lines. Its send button becomes a stop button while a reply runs.

Term: Sync
Description: Replacing or updating the ADRs of each Imported repository with the current ADRs from the global DB, by re-running the Project link. It also brings Specs and Concepts. The global DB wins; an ADR that clashes with an unsent local ADR becomes a Conflict instead.

Term: Sync interval
Description: The 10 minutes between automatic Syncs while the Main window is open.

Term: Refresh
Description: The button in the Main window's middle pane that runs a Sync at once instead of waiting for the Sync interval.

Term: Conflict
Description: A hub ADR pulled by Sync that overrides an unsent local ADR: the same ADR id with different content, or different ADRs whose Affects overlap and whose Rules contradict. The Agent tries to resolve it first; otherwise the User chooses Theirs or Superseded choice.

Term: Theirs
Description: The User's choice on a Conflict to keep the hub ADR and not apply the local one.

Term: Superseded choice
Description: The User's choice on a Conflict to keep the local ADR as a new ADR that supersedes the hub's. No record is edited or deleted.

Term: Connection
Description: The way the app talks to an Agent: Headless or ACP. A Conversation stays on the Connection it started with.

Term: Access level
Description: What an Agent may do in a Conversation. Read-only is the only level today.

Term: Import conflict
Description: A file in the repo that the Agent could not decide on while Reconciling, left with its reason for the User to settle.
