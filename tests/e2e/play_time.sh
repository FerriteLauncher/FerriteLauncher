#!/usr/bin/env bash
# End-to-end test of the play time of profiles, with the fake game of
# run.sh: games that end, crash or are left behind by a killed launcher.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs. Takes a little longer than the time
# a game runs before its play time is written for the first time.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "play_time.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8794}"
base="http://127.0.0.1:$port"
server_pid=""
launcher_pid=""
source "$here/owner.sh"
cleanup() {
    show_failure $?
    pkill -f "$work/root/instances" 2>/dev/null || true
    for pid in "$server_pid" "$launcher_pid" "$keyring_pid"; do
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
sign_in_owner

# played <profile> <games> <least seconds> <most seconds>
played() {
    "$ferrite" profile show "$1" --json | python3 -I -c '
import json, sys
games, least, most = map(int, sys.argv[1:])
time = json.load(sys.stdin)["play_time"]
print("play time:", time)
assert time["games"] == games and least <= time["seconds"] <= most, sys.argv[1:]
' "$2" "$3" "$4"
}

"$ferrite" profile create Play e2e-1.0
echo "== nothing recorded"
"$ferrite" profile show play | grep -F "Play time    none recorded"
played play 0 0 0

echo "== a game that ends"
"$ferrite" profile edit play --jvm-arg=-Dferrite.e2e.stayMillis=3000 >/dev/null
"$ferrite" profile launch play --offline Steve >/dev/null 2>&1
played play 1 3 15
"$ferrite" profile show play | grep -F "Play time    under 1 min in 1 game"

echo "== settings changed while the game runs"
"$ferrite" profile launch play --offline Steve >/dev/null 2>&1 &
launcher_pid=$!
sleep 1
"$ferrite" profile edit play --memory 512 >/dev/null
wait "$launcher_pid"
launcher_pid=""
played play 2 6 30
"$ferrite" profile show play | grep -F "max 512 MiB"

echo "== a start with --dry-run is no game"
"$ferrite" profile launch play --offline Steve --dry-run >/dev/null 2>&1
played play 2 6 30

echo "== a crash counts too"
"$ferrite" profile create Crash e2e-1.0 >/dev/null
"$ferrite" profile edit crash "--jvm-arg=-Dferrite.e2e.end=$repo/crates/ferrite-process/fixtures/crash/fabric-mixin.log" >/dev/null
if "$ferrite" profile launch crash --offline Steve >/dev/null 2>&1; then echo "FAILED: no crash" >&2; exit 1; fi
played crash 1 0 15

echo "== a copy starts at nothing, and so does a new profile with an old name"
"$ferrite" profile copy play "Play 2" >/dev/null
played "Play 2" 0 0 0
"$ferrite" profile delete play --delete-game-dir >/dev/null
[ ! -e "$FERRITE_ROOT/play-time/play" ] || { echo "FAILED: the play time was not deleted" >&2; exit 1; }
"$ferrite" profile create Play e2e-1.0 >/dev/null
played play 0 0 0

echo "== the launcher is killed while the game runs"
"$ferrite" profile edit play --jvm-arg=-Dferrite.e2e.stayMillis=60000 >/dev/null
"$ferrite" profile launch play --offline Steve >/dev/null 2>&1 &
launcher_pid=$!
for _ in $(seq 60); do
    sleep 1
    if ls "$FERRITE_ROOT"/play-time/play/*.running >/dev/null 2>&1; then break; fi
done
kill -9 "$launcher_pid"
wait "$launcher_pid" 2>/dev/null || true
launcher_pid=""
played play 1 30 32

echo "play time end-to-end test passed"
