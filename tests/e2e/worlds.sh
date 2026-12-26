#!/usr/bin/env bash
# End-to-end test of opening a singleplayer world when the game starts,
# with the fake game of run.sh.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "worlds.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8786}"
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
put_world() { python3 -I "$here/level_dat.py" "$saves" "$@"; }

run profile create Play e2e-1.0 --select
saves="$work/root/instances/play/saves"

echo "== a profile that never ran has no worlds"
fails profile launch --offline Steve --world "New World"
check 'no world "New World" in .*saves; there are no worlds yet'
checknot "FAKE-GAME"

put_world "New World" "Castle" 1700000300 1.21.1
put_world "New World (1)" "New World" 1700000200 1.21.1
put_world "New World (2)" "Farm" 1700000100
put_world "New World (3)" "farm" 1700000000

echo "== the folder wins over another world's name in the game"
run profile launch --offline Steve --world "New World"
check 'Opening "Castle" (folder "New World")'
check "FAKE-GAME started"
check "--quickPlaySingleplayer New World"
checknot "New World (1)"
echo "== by the name in the game, the game gets the folder"
run profile launch --offline Steve --world castle
check "--quickPlaySingleplayer New World"
run profile launch --offline Steve --world Farm
check "--quickPlaySingleplayer New World (2)"
echo "== a launch without --world opens nothing"
run profile launch --offline Steve
checknot "quickPlay"

echo "== what is refused, before the game starts"
fails profile launch --offline Steve --world FARM
check 'the name of more than one world; use the folder: New World (2), New World (3)'
checknot "FAKE-GAME"
fails profile launch --offline Steve --world Fort
check 'no world "Fort" in .*; there are: "Castle" (folder "New World"), "New World" (folder "New World (1)")'
checknot "FAKE-GAME"
fails profile launch --offline Steve --world "../saves/New World"
check "no world"
checknot "FAKE-GAME"

echo "== a damaged world can be opened: the game offers to repair it"
mkdir -p "$saves/Broken" && echo x >"$saves/Broken/level.dat"
run profile launch --offline Steve --world Broken
check "--quickPlaySingleplayer Broken"

echo "== the strict sandbox needs no network for a world"
run profile launch --offline Steve --world castle --sandbox strict
check "--quickPlaySingleplayer New World"

echo "== a world from a zip or a folder is added beside the others"
downloads="$work/downloads"
saves="$downloads/zipped" put_world Island "The island" 1700000500
mkdir -p "$downloads/zipped/Island/region" && echo chunks >"$downloads/zipped/Island/region/r.0.0.mca"
(cd "$downloads/zipped" && python3 -Im zipfile -c "$downloads/map.zip" Island/)
run world add "$downloads/map.zip"
check 'Added "The island" (folder "Island")'
cmp "$downloads/zipped/Island/region/r.0.0.mca" "$saves/Island/region/r.0.0.mca"
run world add "$downloads/zipped/Island"
check "There is a world with this name. It stays"
check 'folder "Island (1)"'
run profile launch --offline Steve --world "Island (1)"
check "--quickPlaySingleplayer Island (1)"
fails world add "$saves/Island"
check "one of the profile's worlds already"
echo text >"$downloads/text.zip"
fails world add "$downloads/text.zip"
check "cannot be read"

echo "== with a mod loader"
run profile create Modded e2e-1.0 --loader fabric --loader-version 0.1.0
saves="$work/root/instances/modded/saves" put_world Base Base 1700000000
run profile launch modded --offline Steve --world Base
check "FAKE-FABRIC started"
check "--quickPlaySingleplayer Base"

echo "== without a profile, from the game directory given"
saves="$work/game/saves" put_world "新しい世界" "みんなの島" 1700000000
run launch e2e-1.0 --offline Steve --game-dir "$work/game" --world "みんなの島"
check "FAKE-GAME started"
check 'Opening "みんなの島" (folder "新しい世界")'
echo "== versions from 1.20.2 on read escapes"
run launch e2e-escapes --offline Steve --game-dir "$work/game" --world "みんなの島"
check '--quickPlaySingleplayer \\u65b0\\u3057\\u3044\\u4e16\\u754c'

echo "== a version from before Quick Play says it cannot"
fails launch e2e-server-option --offline Steve --game-dir "$work/game" --world "みんなの島"
check "Minecraft e2e-server-option cannot open a world when it starts"
checknot "FAKE-GAME"

echo "== a world opens for owners of the game only"
clear_owner_token
fails profile launch --offline Steve --world castle
checknot "FAKE-GAME"

echo "OK"
