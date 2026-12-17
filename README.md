# Provenance (Mac app)

A native macOS app (Rust + [GPUI](https://www.gpui.rs)) that keeps a team's architecture decisions (ADRs) in one place. It signs in with Google, foxsense.io accounts only, and talks to the [`provenance-be`](https://github.com/manohar-nalluri/provenance-be) backend.

## Prerequisites

- macOS with **Xcode** installed (GPUI needs the Metal toolchain: run `xcode-select --install` and open Xcode once).
- **Rust via [rustup](https://rustup.rs)**. The repo pins the toolchain in `rust-toolchain.toml` (`gpui` needs a recent compiler), and rustup installs it for you on the first build.
- The **Google OAuth client secret**: ask a teammate. It is not in the repo.

## Run it

```sh
git clone git@github.com:manohar-nalluri/provenance-fe.git
cd provenance-fe
git checkout dev

cp .env.local.example .env.local   # then paste the client secret into .env.local
cargo run
```

The first build compiles GPUI and takes a few minutes.

Instead of `.env.local` you can pass the secret inline:

```sh
PROVENANCE_GOOGLE_CLIENT_SECRET=... cargo run
```

### Why the secret?

Google's token endpoint requires the OAuth client secret even for desktop apps. It is compiled into the binary at build time (see `crates/adrhub-app/build.rs`) and read from the environment or from `.env.local`. `.env.local` is git-ignored: **never commit it, and don't share binaries you built**, since they contain the secret.

The OAuth **client ID** is public and already in the code (`crates/adrhub-app/src/features/auth/google.rs`); it is the same ID the backend uses as `GOOGLE_CLIENT_ID`.

## Signing in

1. Click **Continue with Google**. Your browser opens Google's consent page.
2. Pick your `@foxsense.io` account. Google redirects back to the app through a short-lived listener on `127.0.0.1`.
3. The app stores Google's refresh token in the **macOS Keychain**, so the next launch signs you in silently.

If your session expires or the backend rejects your account, you return to the sign-in screen with the reason.

## Troubleshooting

| Symptom | Cause / fix |
| --- | --- |
| "this build has no Google client secret" | `.env.local` is missing or empty. Create it as above and run `cargo run` again. |
| Compile error inside `gpui_util` or `gpui-macros` | Wrong Rust version. Use rustup (not Homebrew Rust) so `rust-toolchain.toml` applies. |
| Linker or Metal errors | Install Xcode and open it once to accept the license. |
| "Google refused the credential" | The stored token was revoked. Sign in again. |
| Only foxsense.io accounts can sign in | Use your company Google account. |

## Layout

```
crates/
  adrhub-app/          the app (one process)
    src/features/      one folder per feature; each exposes a single public surface
      auth/            Google sign-in, Session, login screen
      home/            Main window: the repositories found by the scan
      repo_scan/       background Repository scan model (shared by startup and home)
      startup/         startup screen: live scan progress, hands over after the first batch
    src/theme/         shared colors
  adrhub-git/          finds git repositories with a remote (reads .git/config)
  adrhub-sync-client/  Sync API client; defines TokenProvider and the 401 retry policy
docs/adr/              architecture decisions for this repo
GLOSSARY.md            the app's vocabulary (User, Session, Sign in, Sign out)
```

## Tests

```sh
cargo test --workspace
```

## Returning to the app after sign-in

`cargo run` runs the app from a dev bundle, `target/<profile>/Provenance.app`, that `scripts/sign-and-run.sh` writes around the binary from `packaging/macos/Info.plist` and registers with Launch Services. The bundle declares the `provenance://` URL scheme. After Google's redirect, the browser tab opens `provenance://signed-in`, which brings the app to the front. The first time, Chrome asks "Open Provenance.app?": tick **Always allow**. The scheme carries no credentials; the OAuth code still arrives on the `127.0.0.1` listener.

## Keychain prompts

The refresh token lives in the macOS Keychain, which trusts an app by its code signature. Debug builds are signed ad hoc, so every rebuild looks like a new app and the Keychain asks for its password again. `cargo run` therefore signs the binary through `scripts/sign-and-run.sh` (see `.cargo/config.toml`) with a stable local certificate. One-time setup:

1. Open **Keychain Access**, then menu **Keychain Access > Certificate Assistant > Create a Certificate...**
2. Name: `provenance-dev`. Identity Type: **Self Signed Root**. Certificate Type: **Code Signing**. Create.
3. `cargo run`, and choose **Always Allow** once more. Later rebuilds keep that trust.

Check with `codesign -dv --verbose=4 target/debug/provenance-fe` (it should name `provenance-dev`, not `adhoc`). Use another certificate name with `PROVENANCE_SIGNING_IDENTITY`. Without the certificate the app still runs and prints a warning.

