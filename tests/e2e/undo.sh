#!/usr/bin/env bash
# End-to-end test of undoing an update of mods after the game failed with
# it: the fake game of run.sh, which can end in a crash as in crash.sh, and
# the mods of the fake Modrinth of mods.sh.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "undo.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8792}"
mod_port="${FERRITE_E2E_MOD_PORT:-8793}"
base="http://127.0.0.1:$port"
server_pid=""
mods_pid=""
source "$here/owner.sh"
cleanup() {
    show_failure $?
    for pid in "$server_pid" "$mods_pid" "$keyring_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    done
    rm -rf "$work"
}
trap cleanup EXIT

start_keyring
python3 -I "$here/fake_mod_api.py" "$mod_port" >"$work/mods.log" 2>&1 &
mods_pid=$!
source "$here/fake_mirror.sh"
wait_for_server "$mod_port" "$mods_pid"
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"
samples="$repo/crates/ferrite-process/fixtures/crash"

export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"
export FERRITE_FABRIC_META_URL="$base/fabric/"
export FERRITE_MODRINTH_URL="http://127.0.0.1:$mod_port/modrinth/v2"
sign_in_owner

out=""
run() { out="$("$ferrite" "$@" 2>&1)" || { echo "$out"; echo "FAILED: ferrite $*" >&2; exit 1; }; echo "$out"; }
check() {
    if ! grep -qF -- "$1" <<<"$out"; then
        echo "FAILED: expected output to contain: $1" >&2
        exit 1
    fi
}
checknot() {
    if grep -qF -- "$1" <<<"$out"; then
        echo "FAILED: expected output not to contain: $1" >&2
        exit 1
    fi
}
fails() {
    if out="$("$ferrite" "$@" 2>&1)"; then
        echo "$out"
        echo "FAILED: expected 'ferrite $*' to fail" >&2
        exit 1
    fi
    echo "$out"
}
jars() {
    local found
    found="$(cd "$game/mods" && echo *)"
    [ "$found" = "$*" ] || { echo "FAILED: expected the jars $*, found $found" >&2; exit 1; }
}
# play_ok, play_crash: play with a game that ends well, or in a crash.
play_ok() {
    rm -rf "$game/crash-reports" "$game/logs"
    run profile edit play --jvm-arg=-Dferrite.e2e.plain=1 >/dev/null
    run profile launch play --offline Steve >/dev/null
    checknot "ferrite mod undo"
}
play_crash() {
    rm -rf "$game/crash-reports" "$game/logs"
    run profile edit play "--jvm-arg=-Dferrite.e2e.end=$samples/fabric-mixin-method.txt" \
        "--jvm-arg=-Dferrite.e2e.code=255" >/dev/null
    fails profile launch play --offline Steve >/dev/null
    out="$(sed -n '/^Game exited/,$p' <<<"$out")"
    echo "$out"
}
# What going back must leave alone.
others() { (cd "$game" && find saves config -type f -exec sha1sum {} + | sort); }

# The fake game reads the samples of crashes, which a sandbox keeps from it.
run profile create Play e2e-1.0 --loader fabric --loader-version 0.1.0 --select --sandbox-files off
game="$work/root/instances/play"
offer='1 mod was updated since the game last ran well. `ferrite mod undo`'

echo "== nothing to undo yet"
run mod add fastmod --version v1
jars fablib-1.0.jar fastmod-1.0.jar
fails mod undo
check "no update of the mods of Play is kept to undo"
fails mod redo
check "no update of the mods of Play was undone"
play_ok

echo "== a crash without an update offers nothing"
play_crash
checknot "ferrite mod undo"
play_ok

echo "== a crash after an update offers the way back"
run mod update
check '`ferrite mod undo` brings the old ones back'
jars fablib-1.0.jar fastmod-2.0.jar
play_crash
check "$offer"
run crash
check "$offer"

echo "== only showing it changes nothing"
mkdir -p "$game/config"
echo "made by 2.0" >"$game/config/fastmod.json"
python3 -I "$here/level_dat.py" "$game/saves" Old "Old world" 1000
python3 -I "$here/level_dat.py" "$game/saves" New "New world" "$(($(date +%s) + 60))"
others >"$work/before"
run mod undo --check
check "Fast Mod 2.0 -> 1.0"
check "opened since the update: New world."
checknot "Old world"
jars fablib-1.0.jar fastmod-2.0.jar

echo "== going back works without the network, and leaves worlds and settings"
kill "$mods_pid"
run mod undo
check "The mods of Play are as before the update."
jars fablib-1.0.jar fastmod-1.0.jar
run mod list
check "Fast Mod                     1.0"
others | diff "$work/before" -
run crash
checknot "ferrite mod undo"
fails mod undo
play_ok

echo "== and forward again"
run mod redo
check "Fast Mod 1.0 -> 2.0"
jars fablib-1.0.jar fastmod-2.0.jar
others | diff "$work/before" -
fails mod redo

echo "== an update that worked is not blamed for a later crash, but can be undone"
play_ok
play_crash
checknot "ferrite mod undo"
run mod undo
jars fablib-1.0.jar fastmod-1.0.jar

echo "== an update that the mods check does not let start"
python3 -I "$here/fake_mod_api.py" "$mod_port" >"$work/mods.log" 2>&1 &
mods_pid=$!
wait_for_server "$mod_port" "$mods_pid"
python3 -I - "$game/mods/old-friend.jar" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("fabric.mod.json", json.dumps({"schemaVersion": 1, "id": "old_friend", "version": "1.0",
        "depends": {"fastmod": "<2.0"}}))
PY
play_ok
run mod update
fails profile launch play --offline Steve
check "old_friend"
check "$offer"
check "the game was not started"
run mod undo
jars fablib-1.0.jar fastmod-1.0.jar old-friend.jar
play_ok

echo "== going forward again would break that mod, and says so"
run mod redo --check
check "warning: then old_friend requires fastmod"

echo "== a deleted profile takes the kept jars with it"
[ -d "$work/root/mod-updates/play" ]
run profile delete play
[ ! -e "$work/root/mod-updates/play" ] || { echo "FAILED: the kept jars are still there" >&2; exit 1; }

echo "OK"
