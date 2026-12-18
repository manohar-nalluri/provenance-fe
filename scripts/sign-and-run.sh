#!/bin/sh
# ADR: Sam-ADR-005
# Cargo runner: signs the built binary with the dev certificate, then runs it.
# The app binary (provenance-fe) runs from a dev Provenance.app bundle beside it,
# so macOS knows its provenance:// URL scheme (the browser hands focus back after sign-in).
# Usage: sign-and-run.sh <binary> [args...]
identity="${PROVENANCE_SIGNING_IDENTITY:-provenance-dev}"
here=$(cd "$(dirname "$0")" && pwd)
info_plist="$here/../packaging/macos/Info.plist"
lsregister="${PROVENANCE_LSREGISTER:-/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister}"
if [ $# -eq 0 ]; then
  echo "usage: sign-and-run.sh <binary> [args...]" >&2
  exit 2
fi
binary="$1"
shift
target="$binary"

if [ "$(basename "$binary")" = "provenance-fe" ]; then
  bundle="$(dirname "$binary")/Provenance.app"
  mkdir -p "$bundle/Contents/MacOS"
  cp "$info_plist" "$bundle/Contents/Info.plist"
  app_icon="$(dirname "$info_plist")/AppIcon.icns"
  if [ -f "$app_icon" ]; then
    mkdir -p "$bundle/Contents/Resources"
    cp "$app_icon" "$bundle/Contents/Resources/AppIcon.icns"
  fi
  # Replace, never overwrite in place: a running copy would crash.
  rm -f "$bundle/Contents/MacOS/provenance-fe"
  cp "$binary" "$bundle/Contents/MacOS/provenance-fe"
  target="$bundle/Contents/MacOS/provenance-fe"
fi

if security find-identity -v -p codesigning 2>/dev/null | grep -q -F "\"$identity\""; then
  sign_path="${bundle:-$binary}"
  if ! sign_error=$(codesign --force --sign "$identity" --identifier io.foxsense.provenance.dev "$sign_path" 2>&1); then
    echo "warning: could not sign with '$identity' ($sign_error); the Keychain may ask for its password again" >&2
  fi
else
  echo "warning: no '$identity' code-signing certificate; the Keychain will ask for its password after every rebuild (see README: Keychain prompts)" >&2
fi

if [ -n "${bundle:-}" ]; then
  "$lsregister" -f "$bundle" >/dev/null 2>&1 ||
    echo "warning: could not register $bundle with Launch Services; after sign-in, switch back to the app by hand" >&2
fi

exec "$target" "$@"
