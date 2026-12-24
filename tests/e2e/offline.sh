#!/usr/bin/env bash
# End-to-end test of who may play offline: only with a signed-in Microsoft
# account that Minecraft services confirmed to own the game, by every
# command that starts the game or prints its command line.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "offline.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8775}"
base="http://127.0.0.1:$port"
server_pid=""
source "$here/owner.sh"
cleanup() {
    show_failure $?
    for pid in "$server_pid" "$keyring_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    done
    rm -rf "$work"
}
trap cleanup EXIT

start_keyring
source "$here/fake_mirror.sh"
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"

export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"

out=""
run() { out="$("$ferrite" "$@" 2>&1)" || { echo "$out"; echo "FAILED: ferrite $*" >&2; exit 1; }; echo "$out"; }
fails() {
    if out="$("$ferrite" "$@" 2>&1)"; then
        echo "$out"
        echo "FAILED: expected 'ferrite $*' to fail" >&2
        exit 1
    fi
    echo "$out"
}
check() {
    if ! grep -q -- "$1" <<<"$out"; then
        echo "FAILED: expected output to contain: $1" >&2
        exit 1
    fi
}
needs_owner="offline play needs a signed-in Microsoft account that is confirmed to own Minecraft"
refused() {
    fails "$@"
    check "$needs_owner"
    check '`ferrite login`'
    if grep -q "FAKE-GAME\|--username" <<<"$out"; then
        echo "FAILED: a game or its command line got through" >&2
        exit 1
    fi
}
# Every way to play offline: under a name given here, as a stored offline
# account (also one stored before this rule), from a profile, printed.
all_refused() {
    refused launch e2e-1.0 --offline Steve
    refused launch e2e-1.0 --account Steve
    refused launch e2e-1.0 --demo --offline Steve
    refused launch e2e-1.0 --dry-run --offline Steve
    refused profile launch Plain --offline Steve
    refused profile launch Plain
    refused accounts add-offline Herobrine
}

run profile create Plain e2e-1.0 --account Steve

echo "== nobody signed in"
fails launch e2e-1.0
check 'no account; run `ferrite login`'
mkdir -p "$FERRITE_ROOT"
echo '{"accounts":[{"kind":"offline","name":"Steve"}],"selected":"offline:Steve"}' >"$FERRITE_ROOT/accounts.json"
all_refused
[ ! -e "$FERRITE_ROOT/versions/e2e-1.0" ] || { echo "FAILED: downloaded before the check" >&2; exit 1; }
run accounts
check 'Offline accounts cannot play until `ferrite login`'

echo "== an owner in accounts.json who is not signed in"
write_accounts "$services_address"
all_refused

echo "== signed in, but nothing confirmed the ownership"
store_owner_token
write_accounts ""
all_refused

echo "== confirmed by a replaced services address only"
write_accounts "http://127.0.0.1:9" 4000000000
all_refused
FERRITE_SERVICES_URL=http://127.0.0.1:9 all_refused
FERRITE_SERVICES_URL=http://127.0.0.1:9 fails launch e2e-1.0 --account Alex
check "the sign-in of Alex did not confirm that it owns Minecraft"

echo "== a signed-in owner"
sign_in_owner
run accounts
if grep -q "cannot play" <<<"$out"; then echo "FAILED: an owner may play" >&2; exit 1; fi
run launch e2e-1.0 --offline Steve
check "FAKE-GAME started"
check "--username Steve"
run launch e2e-1.0 --dry-run --offline Steve
check "--username"
run accounts add-offline Herobrine
run launch e2e-1.0
check "--username Herobrine"

echo "== without a network, the owner's own token expired"
kill "$server_pid"; wait "$server_pid" 2>/dev/null || true; server_pid=""
run profile launch Plain
check "FAKE-GAME started"
check "--username Steve"

echo "== the owner removed"
run accounts remove Alex
all_refused

echo "== OK"
