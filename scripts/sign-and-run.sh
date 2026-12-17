#!/bin/sh
# ADR: Sam-ADR-005
# Cargo runner: signs the built binary with the dev certificate, then runs it.
# Usage: sign-and-run.sh <binary> [args...]
identity="${PROVENANCE_SIGNING_IDENTITY:-provenance-dev}"
if [ $# -eq 0 ]; then
  echo "usage: sign-and-run.sh <binary> [args...]" >&2
  exit 2
fi
binary="$1"

if security find-identity -v -p codesigning 2>/dev/null | grep -q -F "\"$identity\""; then
  if ! sign_error=$(codesign --force --sign "$identity" --identifier io.foxsense.provenance.dev "$binary" 2>&1); then
    echo "warning: could not sign with '$identity' ($sign_error); the Keychain may ask for its password again" >&2
  fi
else
  echo "warning: no '$identity' code-signing certificate; the Keychain will ask for its password after every rebuild (see README: Keychain prompts)" >&2
fi

exec "$@"
