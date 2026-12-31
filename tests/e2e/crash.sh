#!/usr/bin/env bash
# End-to-end test of what Ferrite says about a crash, after a launch and
# with `ferrite crash`. The fake game of run.sh ends as the real one did:
# with the crash reports and logs that the unit tests of ferrite-process
# have as samples.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "crash.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8791}"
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
samples="$repo/crates/ferrite-process/fixtures/crash"

export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"
export FERRITE_FABRIC_META_URL="$base/fabric/"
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
# putmod <id> <file in the jar...>
putmod() {
    python3 -I - "$game/mods/$1.jar" "$@" <<'PY'
import json, sys, zipfile
path, mod, *files = sys.argv[1:]
with zipfile.ZipFile(path, "w") as z:
    z.writestr("fabric.mod.json", json.dumps({"schemaVersion": 1, "id": mod, "version": "1.0",
        "name": mod.capitalize()}))
    for f in files:
        z.writestr(f, b"")
PY
}
# ends_as <sample> [exit code]: play, with a game that ends like that.
ends_as() {
    rm -rf "$game/crash-reports" "$game/logs"
    run profile edit play "--jvm-arg=-Dferrite.e2e.end=$samples/$1" "--jvm-arg=-Dferrite.e2e.code=${2:-255}" >/dev/null
    out="$("$ferrite" profile launch play --offline Steve 2>&1)" && code=0 || code=$?
    if [ "$code" != "${2:-255}" ]; then
        echo "$out"
        echo "FAILED: exit code $code" >&2
        exit 1
    fi
    out="$(sed -n '/^Game exited/,$p' <<<"$out")"
    echo "$out"
}

# The fake game reads the samples of crashes, which a sandbox keeps from it.
run profile create Play e2e-1.0 --loader fabric --loader-version 0.1.0 --select --sandbox-files off
game="$work/root/instances/play"
mkdir -p "$game/mods"
echo "== nothing crashed yet"
run crash
check 'No crash of "Play" was found.'

putmod oldcaller ex/oldcaller/Init.class
putmod libby ex/libby/Api.class
putmod rendermixin
putmod badmixin badmixin.mixins.json

echo "== a mod that does not fit another one"
ends_as fabric-missing-method.txt
check "What the crash says:"
check "Oldcaller 1.0 uses newer() of ex.libby.Api, which Libby 1.0 does not have."
check "    - Update Oldcaller."
check "Crash report: $game/crash-reports/crash-"
checknot "guess"
checknot "mod culprit find"
echo "== the same, asked for later"
run crash
check "Oldcaller 1.0 uses newer() of ex.libby.Api, which Libby 1.0 does not have."
run crash --json
python3 -I - "$out" <<'PY'
import json, sys
crash = json.loads(sys.argv[1])
cause, = crash["causes"]
assert cause["basis"] == "record" and cause["kind"] == "missing", cause
assert cause["mod"]["file"] == "oldcaller.jar" and cause["of"]["file"] == "libby.jar", cause
assert cause["fixes"][0] == {"kind": "update", "name": "Oldcaller"}, cause
PY

echo "== whose code was running is a guess, and the search goes on from it"
ends_as fabric-mixin-method.txt
checknot "What the crash says:"
check "What may be behind it (a guess):"
check "The error came from Rendermixin 1.0."
check "Error: java.lang.NullPointerException"
check '`ferrite mod culprit find`'

echo "== without a crash report, from the log"
ends_as fabric-mixin.log 1
check "A change that Badmixin 1.0 makes to the class net.minecraft.class_442 could not be made."

echo "== a game that ends as if all was well"
ends_as fabric-no-opengl.log 0
check "The game could not open its window: GLFW error 65542"
check "Update the graphics driver."
ends_as neoforge-missing-method.txt 0
check "Oldcaller 1.0 uses newer()"

echo "== a crash that tells nothing"
echo "bye" >"$work/bye.log"
samples="$work" ends_as bye.log 3
check "The crash does not say what caused it."
check "Last error in the log: java.lang.Exception: <fake>"
check '`ferrite mod culprit find`'

echo "== a report from somewhere else"
run crash --file "$samples/fabric-newer-java.txt"
check "A mod needs Java 25, and the game ran with Java 21."
run crash --file "$samples/java-crash.log"
check "Java itself crashed in libjvm.so."

echo "== a game that ends well is no crash"
rm -rf "$game/crash-reports" "$game/logs"
run profile edit play --jvm-arg=-Dferrite.e2e.plain=1
run profile launch play --offline Steve >/dev/null
checknot "The crash"
checknot "What the crash says"
run crash
check "No crash of"

echo "OK"
