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
