#!/bin/sh
# Tests for sign-and-run.sh using fake `security` and `codesign` commands.
set -u
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failures=0

mkdir -p "$work/bin"
cat > "$work/bin/security" <<'STUB'
#!/bin/sh
[ -n "${FAKE_IDENTITY:-}" ] && echo "  1) 0000000000000000000000000000000000000000 \"$FAKE_IDENTITY\""
exit 0
STUB
cat > "$work/bin/codesign" <<'STUB'
#!/bin/sh
echo "$@" >> "$FAKE_CODESIGN_LOG"
[ "${FAKE_CODESIGN_EXIT:-0}" != 0 ] && echo "ambiguous identity" >&2
exit "${FAKE_CODESIGN_EXIT:-0}"
STUB
cat > "$work/binary" <<'STUB'
#!/bin/sh
for argument in "$@"; do echo "arg:$argument"; done
exit "${FAKE_BINARY_EXIT:-0}"
STUB
chmod +x "$work/bin/security" "$work/bin/codesign" "$work/binary"

run() {
  : > "$work/codesign.log"
  PATH="$work/bin:$PATH" FAKE_CODESIGN_LOG="$work/codesign.log" \
    "$here/sign-and-run.sh" "$work/binary" "$@" > "$work/out" 2> "$work/err"
  status=$?
}

check() {
  if [ "$2" = "yes" ]; then echo "PASS $1"; else echo "FAIL $1"; failures=$((failures + 1)); fi
}

contains() { grep -q -F -- "$2" "$1" && echo yes || echo no; }

# missing_identity_should_warn_and_still_run
FAKE_IDENTITY="" run one
check missing_identity_should_warn_and_still_run \
  "$([ "$(contains "$work/err" provenance-dev)" = yes ] && [ "$(contains "$work/out" arg:one)" = yes ] && [ ! -s "$work/codesign.log" ] && echo yes || echo no)"

# present_identity_should_sign_with_fixed_identifier
FAKE_IDENTITY="provenance-dev" run one
check present_identity_should_sign_with_fixed_identifier \
  "$([ "$(contains "$work/codesign.log" "--force --sign provenance-dev --identifier io.foxsense.provenance.dev $work/binary")" = yes ] && [ "$(contains "$work/out" arg:one)" = yes ] && echo yes || echo no)"

# codesign_failure_should_warn_and_still_run
FAKE_IDENTITY="provenance-dev" FAKE_CODESIGN_EXIT=1 run one
check codesign_failure_should_warn_and_still_run \
  "$([ "$(contains "$work/err" "could not sign")" = yes ] && [ "$(contains "$work/out" arg:one)" = yes ] && echo yes || echo no)"

# exit_code_should_be_preserved
FAKE_IDENTITY="provenance-dev" FAKE_BINARY_EXIT=3 run one
check exit_code_should_be_preserved "$([ "$status" = 3 ] && echo yes || echo no)"

# arguments_with_spaces_should_survive
FAKE_IDENTITY="provenance-dev" run "two words" "x"
check arguments_with_spaces_should_survive \
  "$([ "$(contains "$work/out" "arg:two words")" = yes ] && echo yes || echo no)"

# identity_override_should_be_used
FAKE_IDENTITY="my-cert" PROVENANCE_SIGNING_IDENTITY="my-cert" run one
check identity_override_should_be_used \
  "$([ "$(contains "$work/codesign.log" "--sign my-cert")" = yes ] && echo yes || echo no)"

# Prefix assignments persist in sh after a function call: reset them.
unset PROVENANCE_SIGNING_IDENTITY FAKE_IDENTITY FAKE_CODESIGN_EXIT FAKE_BINARY_EXIT

# codesign_failure_should_show_the_reason
FAKE_IDENTITY="provenance-dev" FAKE_CODESIGN_EXIT=1 run one
check codesign_failure_should_show_the_reason "$(contains "$work/err" "ambiguous identity")"

# app_binary_should_run_from_a_registered_signed_bundle
mkdir -p "$work/target/debug"
cp "$work/binary" "$work/target/debug/provenance-fe"
cat > "$work/bin/lsregister" <<'STUB'
#!/bin/sh
echo "$@" >> "$FAKE_LSREGISTER_LOG"
STUB
chmod +x "$work/bin/lsregister"
: > "$work/codesign.log"
: > "$work/lsregister.log"
PATH="$work/bin:$PATH" FAKE_CODESIGN_LOG="$work/codesign.log" FAKE_IDENTITY="provenance-dev" \
  FAKE_LSREGISTER_LOG="$work/lsregister.log" PROVENANCE_LSREGISTER="$work/bin/lsregister" \
  "$here/sign-and-run.sh" "$work/target/debug/provenance-fe" one > "$work/out" 2> "$work/err"
bundle="$work/target/debug/Provenance.app"
check app_binary_should_run_from_a_registered_signed_bundle \
  "$([ -x "$bundle/Contents/MacOS/provenance-fe" ] \
    && [ "$(contains "$bundle/Contents/Info.plist" "<string>provenance</string>")" = yes ] \
    && [ "$(contains "$work/codesign.log" "--identifier io.foxsense.provenance.dev $bundle")" = yes ] \
    && [ "$(contains "$work/lsregister.log" "-f $bundle")" = yes ] \
    && [ "$(contains "$work/out" arg:one)" = yes ] && echo yes || echo no)"

# no_binary_should_fail_with_usage
PATH="$work/bin:$PATH" "$here/sign-and-run.sh" > "$work/out" 2> "$work/err"
check no_binary_should_fail_with_usage \
  "$([ $? != 0 ] && [ "$(contains "$work/err" usage)" = yes ] && echo yes || echo no)"

[ "$failures" = 0 ] && echo "all passed" || { echo "$failures failed"; exit 1; }
