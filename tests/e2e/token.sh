#!/usr/bin/env bash
# End-to-end test of the account's access token: a sandboxed game gets a
# stand-in that works for what the game does and for nothing else, against
# the fake Minecraft services of fake_services.py.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "token.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8797}"
base="http://127.0.0.1:$port"
services_port="${FERRITE_E2E_SERVICES_PORT:-8798}"
services="http://127.0.0.1:$services_port"
server_pid=""
services_pid=""
source "$here/owner.sh"
cleanup() {
    show_failure $?
    for pid in "$server_pid" "$services_pid" "$keyring_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    done
    rm -rf "$work"
}
trap cleanup EXIT

start_keyring
source "$here/fake_mirror.sh"
python3 -I "$here/fake_services.py" "$services_port" 2>"$work/services.log" &
services_pid=$!
wait_for_server "$services_port" "$services_pid"
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"

export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"
export FERRITE_SERVICES_URL="$services"

out=""
run() { out="$("$ferrite" "$@" 2>&1)" || { echo "$out"; echo "FAILED: ferrite $*" >&2; exit 1; }; echo "$out"; }
check() {
    if ! grep -q -- "$1" <<<"$out"; then
        echo "FAILED: expected output to contain: $1" >&2
        exit 1
    fi
}
lacks() {
    if grep -q -- "$1" <<<"$out"; then
        echo "FAILED: expected output not to contain: $1" >&2
        exit 1
    fi
}
# The whole of what a game with the token itself can do with it.
has_the_token() {
    check "token.isReal=true"
    check "token.join=204"
    check "token.skin=200"
    check "token.elsewhere=200"
}

write_accounts "$services_address" 4000000000
store_owner_token
probe="--jvm-arg=-Dferrite.e2e.services=$services"
run profile create Kept e2e-authlib --sandbox-files on --no-real-token "$probe"

echo "== a sandboxed game"
run profile launch Kept
check "FAKE-GAME started"
check "token.isReal=false"
check "token.join=204"
check "token.attributes=200"
check "token.skin=403"
check "token.elsewhere=401"
check "\[Ferrite\] The account was used to join a server"
check "Ferrite does not allow: DELETE /minecraft/profile/skins/active"
lacks "test-token"
grep -q "^JOIN accepted" "$work/services.log"
if grep -q "^CHANGE" "$work/services.log"; then echo "FAILED: the skin was changed" >&2; exit 1; fi

echo "== a game that reaches only chosen servers still reaches Ferrite"
run profile edit Kept --sandbox-network rules --sandbox-others block
run profile launch Kept
check "token.isReal=false"
check "token.join=204"
check "token.skin=403"
check "token.elsewhere=failed"
run profile edit Kept --sandbox-network allowed

echo "== the profile hands the token over"
run profile edit Kept --real-token
run profile show Kept
check "given to the game"
run profile launch Kept
has_the_token
lacks "Realms\|sandbox: the game gets"
run profile edit Kept --no-real-token
run profile show Kept
check "kept from the game"

echo "== only the token is kept from the game"
run profile edit Kept --sandbox-files off
run profile show Kept
check "a mod may read it where the system keeps it"
run profile launch Kept
lacks "Sandbox: "
check "token.isReal=false"
check "token.join=204"
check "token.skin=403"
lacks "test-token"
echo "== and its network is limited"
run profile launch Kept --sandbox-network rules
check "Sandbox: the network follows the rules"
check "token.isReal=false"
check "token.join=204"
run profile edit Kept --sandbox-files on

echo "== nothing is kept from the game"
run profile launch Kept --sandbox off
has_the_token

echo "== a version whose addresses cannot be changed"
run profile create Old e2e-1.0 --sandbox filesystem
run profile launch Old
check "sandbox: the game gets the account's token, because only Minecraft 1.16"

echo "== without a network the token is of no use"
run profile launch Kept --sandbox-network blocked
check "token.isReal=false"
check "token.join=failed"

echo "== OK"
