#!/usr/bin/env bash
# End-to-end test of the game's server list (servers.dat) and of joining a
# server when the game starts, with the fake game of run.sh.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "multiplayer.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8785}"
base="http://127.0.0.1:$port"
server_pid=""
status_pid=""
source "$here/owner.sh"
cleanup() {
    show_failure $?
    for pid in "$server_pid" "$status_pid" "$keyring_pid"; do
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
export FERRITE_FABRIC_META_URL="$base/fabric/"
sign_in_owner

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
checknot() {
    if grep -q -- "$1" <<<"$out"; then
        echo "FAILED: expected output not to contain: $1" >&2
        exit 1
    fi
}
# The entries in the file, read by other code than Ferrite's.
file_is() {
    local now
    now="$(python3 -I "$here/servers_dat.py" show "$list")"
    if [ "$now" != "$1" ]; then
        printf 'FAILED: servers.dat has\n%s\ninstead of\n%s\n' "$now" "$1" >&2
        exit 1
    fi
}

run profile create Play e2e-1.0 --select
list="$work/root/instances/play/servers.dat"

echo "== a profile that never ran has no servers; adding makes the file"
run multiplayer list
check "No servers in Play"
run multiplayer add first.example
check "Added first.example to Play"
file_is "first.example | first.example"

echo "== the game's own list: everything an edit is not about stays"
python3 -I "$here/servers_dat.py" game "$list"
run multiplayer list
check "1  Home  *home.example"
check "2  Friends  *friends.example:25570"
checknot "direct.example"
run multiplayer list --json
check '"address": "friends.example:25570"'
run multiplayer edit home --name Base
run multiplayer add new.example:25571 --name "New one"
run multiplayer move "New one" 1
file_is "New one | new.example:25571
Base | home.example | acceptTextures=1 | acceptedCodeOfConduct=1234 | hidden=0 | icon=...
Friends | friends.example:25570 | hidden=0
Minecraft Server | direct.example | hidden=1"
echo "== another address drops the old server's icon and answers"
run multiplayer edit 2 --address moved.example
run multiplayer remove friends.example:25570
file_is "New one | new.example:25571
Base | moved.example | hidden=0
Minecraft Server | direct.example | hidden=1"
echo "== a server joined through Direct Connect moves into the list"
run multiplayer add direct.example --name Direct
file_is "New one | new.example:25571
Base | moved.example | hidden=0
Direct | direct.example"
test -f "${list}_old" || { echo "FAILED: no servers.dat_old" >&2; exit 1; }

echo "== what is refused"
fails multiplayer add https://a.example
check "is not a server address"
fails multiplayer add a.example:99999
check "is not a port"
fails multiplayer edit nobody --name X
check 'no server "nobody" in the list'
fails multiplayer move 1 4
check "no place 4"
fails multiplayer edit 1

echo "== joining by name, with the address as the list has it"
run profile launch --offline Steve --server base
check "Joining Base (moved.example)"
check "FAKE-GAME started"
check "--quickPlayMultiplayer moved.example"
checknot "--server"
echo "== joining a server that is not in the list"
run profile launch --offline Steve --server other.example:25599
check "not in the list of Play"
check "--quickPlayMultiplayer other.example:25599"
fails profile launch --offline Steve --server "no such server"
check 'no server "no such server" in the list of Play'
checknot "FAKE-GAME"
echo "== a launch without --server joins nothing"
run profile launch --offline Steve
checknot "quickPlay"

echo "== with a mod loader"
run profile create Modded e2e-1.0 --loader fabric --loader-version 0.1.0
run multiplayer add m.example --profile modded
run profile launch modded --offline Steve --server 1
check "FAKE-FABRIC started"
check "--quickPlayMultiplayer m.example"

echo "== a version from before Quick Play gets --server and --port"
run profile create Old e2e-server-option
run profile launch old --offline Steve --server old.example
check "--server old.example --port 25565"
run launch e2e-server-option --offline Steve --server "[::1]:25570"
check "--server ::1 --port 25570"
echo "== a version from before that says it cannot join"
fails launch e2e-name-first --offline Steve --server old.example
check "Minecraft e2e-name-first cannot join a server when it starts"
checknot "FAKE-GAME"

echo "== the strict sandbox has no network"
fails profile launch --offline Steve --server base --sandbox strict
check "the strict sandbox blocks the network"
checknot "FAKE-GAME"

echo "== asking servers for their message, players, version and ping"
python3 -I "$here/fake_status_server.py" "$work/status-port" &
status_pid=$!
for _ in $(seq 50); do [ -s "$work/status-port" ] && break; sleep 0.1; done
status_port="$(cat "$work/status-port")"
run profile create Asked e2e-1.0
run multiplayer add "127.0.0.1:$status_port" --name Here --profile asked
# Nothing listens on the port that is for one service only.
run multiplayer add 127.0.0.1:1 --name Off --profile asked
run multiplayer status --profile asked
check "Here (127.0.0.1:$status_port)"
check "^    Hello \[31mthere$"
check "^    Second line$"
check "3/20 players, [0-9]* ms, Fake 1.21.1"
check "Off (127.0.0.1:1)"
check "the server cannot be reached"
run multiplayer status here --profile asked --json
check '"online": 3'
check '"has_icon": true'
checknot '"error"'
echo "== the list of a profile without network is not asked, an address is"
run profile edit asked --sandbox strict
fails multiplayer status --profile asked
check "are not asked"
run multiplayer status "127.0.0.1:$status_port" --profile play
check "3/20 players"

echo "== a damaged list is left alone, and an address still works"
head -c 40 "$list" >"$work/cut" && cp "$work/cut" "$list"
fails multiplayer list
check "is damaged"
fails multiplayer add a.example
cmp "$work/cut" "$list"
run profile launch --offline Steve --server a.example
check "warning: the server list"
check "--quickPlayMultiplayer a.example"
cmp "$work/cut" "$list"

echo "OK"
