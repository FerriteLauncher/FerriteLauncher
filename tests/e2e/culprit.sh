#!/usr/bin/env bash
# End-to-end test of `ferrite mod culprit`, with the fake game of run.sh,
# which has a problem with the mods it is told to.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "culprit.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8790}"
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

# Everything in the game directory, with contents and times.
snapshot() { (cd "$game" && find . -type f -printf '%p %T@ ' -exec sha256sum {} \; | sort); }
untouched() {
    if ! diff <(snapshot) "$work/before"; then
        echo "FAILED: the search changed the game directory" >&2
        exit 1
    fi
}
# putmod <id> [required id...]
putmod() {
    python3 -I - "$game/mods/$1.jar" "$@" <<'PY'
import json, sys, zipfile
path, mod, *needs = sys.argv[1:]
with zipfile.ZipFile(path, "w") as z:
    z.writestr("fabric.mod.json", json.dumps({"schemaVersion": 1, "id": mod, "version": "1.0",
        "name": mod.capitalize(), "depends": {n: "*" for n in needs}}))
PY
}
# game_does <JVM argument...>
game_does() {
    local args=()
    for a in "$@"; do args+=("--jvm-arg=$a"); done
    run profile edit play "${args[@]}" >/dev/null
}

run profile create Play e2e-1.0 --loader fabric --loader-version 0.1.0 --select
game="$work/root/instances/play"
echo "== nothing to search, nothing to show"
fails mod culprit find --offline Steve
check "has no mods to search"
run mod culprit status
check "No search in Play."

mkdir -p "$game/mods" "$game/config"
echo mine >"$game/config/kept.txt"
putmod lib
putmod app lib
for m in one two three; do putmod "$m"; done
python3 -I "$here/level_dat.py" "$game/saves" Home Home 1700000000
snapshot >"$work/before"

echo "== a crash at start is found by itself"
game_does -Dferrite.e2e.culprits=app -Dferrite.e2e.stayMillis=60000
run mod culprit find --offline Steve </dev/null
check "Start 1: with all 5 mods, to see the problem"
check "The game crashed: java.lang.IllegalStateException: at "
check "Start 2: without mods"
check "Found: App 1.0 (app.jar)"
check "The problem was gone without: App 1.0 (app.jar)"
checknot "Is the problem there?"
untouched
[ ! -e "$work/root/culprit/play/game" ] || { echo "FAILED: the copy is left" >&2; exit 1; }
run mod culprit status
check "Found: App 1.0"

echo "== a problem only the player sees, of two mods together, in a world"
game_does -Dferrite.e2e.culprits=one+two -Dferrite.e2e.problem=line
fails mod culprit find --offline Steve --problem other
check "has a search already"
count() { { grep -o -- "$1" "$work/log" || true; } | wc -l; }
# Answers as a player would: from what the game showed in the last start.
player() {
    rm -f "$work/log" "$work/replies"
    mkfifo "$work/replies"
    "$ferrite" mod culprit find --offline Steve --log "$@" >"$work/log" 2>&1 <"$work/replies" &
    local pid=$! asked=0 now shown
    exec 3>"$work/replies"
    while kill -0 "$pid" 2>/dev/null; do
        now="$(count 'Is the problem there?')"
        if [ "$now" -gt "$asked" ] && [ "$(count 'FAKE-GAME mods')" -ge "$now" ]; then
            # The fake game shows the problem, if at all, before it has loaded.
            # (`tac` fails when `sed` has read enough and closes the pipe.)
            shown="$({ tac "$work/log" || true; } | sed '/FAKE-GAME mods/q')"
            if grep -q "sky is green" <<<"$shown"; then
                asked="$now"
                echo y >&3
            elif grep -q "Sound engine started\|The game crashed" <<<"$shown"; then
                asked="$now"
                echo n >&3
            fi
        fi
        sleep 0.1
    done
    exec 3>&-
    wait "$pid" || { cat "$work/log"; echo "FAILED: the search" >&2; exit 1; }
    out="$(cat "$work/log")"
}
player --start-over --problem other --world Home
grep -E '^(Start|->|Found|  |The problem)' <<<"$out"
check "Opening \"Home\""
check "--quickPlaySingleplayer Home"
check "Found: these cause it together:"
check "  One 1.0 (one.jar)"
check "  Two 1.0 (two.jar)"
checknot "Three 1.0"
untouched

echo "== stopped after each answer, it goes on where it was"
echo y | "$ferrite" mod culprit find --offline Steve --start-over --problem other --keep three >"$work/log" 2>&1
out="$(cat "$work/log")"
check "-> the problem is there"
check "Paused."
run mod culprit status --json
python3 -I - "$out" <<'PY'
import json, sys
s = json.loads(sys.argv[1])
assert s["search"]["rules"]["keep"] == ["three.jar"], s
assert len(s["search"]["starts"]) == 1 and s["search"]["starts"][0]["outcome"] == "happens"
assert s["next"]["state"] == "try" and s["next"]["purpose"] == "without_mods"
assert s["next"]["mods"] == ["three.jar"]
PY
run mod culprit undo
check "Took back the last answer (the problem is there)"
echo y | "$ferrite" mod culprit find --offline Steve >"$work/log" 2>&1
player
check "Found: these cause it together:"
untouched

echo "== a requirement no mod declares"
game_does -Dferrite.e2e.culprits=three -Dferrite.e2e.undeclared=one:two -Dferrite.e2e.problem=line
player --start-over --problem other --needs one=two
check "Found: Three 1.0"
checknot "NoClassDefFoundError"
untouched

echo "== not of the mods; and changed mods"
game_does -Dferrite.e2e.culprits=one -Dferrite.e2e.problem=line
printf 'y\ny\n' | "$ferrite" mod culprit find --offline Steve --start-over --problem other >"$work/log" 2>&1
out="$(cat "$work/log")"
check "no mod causes it"
mv "$game/mods/one.jar" "$work/one.jar"
run mod culprit status
check "no mod causes it"
mv "$work/one.jar" "$game/mods/one.jar"
printf 'y\n' | "$ferrite" mod culprit find --offline Steve --start-over --problem other >/dev/null 2>&1
putmod four
fails mod culprit find --offline Steve
check "the mods changed since the search began (four.jar added)"
run mod culprit status
check "It cannot go on"
run mod culprit forget
[ ! -e "$work/root/culprit/play" ] || { echo "FAILED: the search is left" >&2; exit 1; }

echo "== mods that do not go together are for the mods check"
putmod five nowhere
fails mod culprit find --offline Steve
check "requires nowhere, which is not installed"
check "--skip-mod-check"
run mod culprit status
check "No search in Play."
fails mod culprit find
check "error:"

echo "OK"
