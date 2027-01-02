#!/usr/bin/env bash
# End-to-end test of mods that are built from a project of the user's
# (`ferrite mod project`), with the fake game of run.sh and a project whose
# "compiler" packs a jar.
#
# Runs in a D-Bus session of its own with a throwaway keyring (see
# owner.sh). Needs what run.sh needs, and git.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar git; do
        command -v "$tool" >/dev/null || { echo "mod_project.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8797}"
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
# in_mods <file...>: these, and nothing else, are in the mods folder.
in_mods() {
    local found
    found="$(find "$game/mods" -maxdepth 1 -type f -printf '%f\n' | sort | paste -sd' ')"
    [ "$found" = "$*" ] || { echo "FAILED: in mods: $found, expected: $*" >&2; exit 1; }
}
# play: start the game as a user does.
play() { run profile launch play --offline Steve "$@"; check "Launching"; }

project="$work/my mod"
mkdir -p "$project/src"
cat >"$project/build.py" <<'PY'
# The "compiler": a jar named after the version, and one with the source.
import json, pathlib, sys, zipfile
about = json.loads(pathlib.Path("src/about.json").read_text())
with open("builds.txt", "a") as f:
    f.write(about["version"] + "\n")
if "broken" in about:
    sys.exit("src/about.json:1: error: " + about["broken"])
libs = pathlib.Path("build/libs")
libs.mkdir(parents=True, exist_ok=True)
for name in ("", "-sources"):
    with zipfile.ZipFile(libs / f"my-mod-{about['version']}{name}.jar", "w") as z:
        z.writestr("fabric.mod.json", json.dumps(
            {"schemaVersion": 1, "id": "my-mod", "name": "My Mod", "version": about["version"]}))
        z.writestr("text.txt", about.get("text", ""))
PY
printf 'build/\nbuilds.txt\n' >"$project/.gitignore"
# source_is <version> [text]
source_is() { printf '{"version": "%s", "text": "%s"}' "$1" "${2:-}" >"$project/src/about.json"; }
# built <version...>: what was built since the last look.
built() {
    local found=""
    [ ! -e "$project/builds.txt" ] || found="$(paste -sd' ' "$project/builds.txt")"
    rm -f "$project/builds.txt"
    [ "$found" = "$*" ] || { echo "FAILED: built: $found, expected: $*" >&2; exit 1; }
}
in_git() { git -C "$project" -c user.name=Test -c user.email=test@example.com "$@"; }
source_is 1.0
in_git init -q
in_git add .
in_git commit -q -m first

run profile create Play e2e-1.0 --loader fabric --loader-version 0.1.0 --select
game="$work/root/instances/play"

echo "== a project is added and built"
fails mod project add "$project"
check "give the command that builds it with --command"
run mod project add "$project" --command "python3 -I build.py" --jar "build/libs/*.jar"
check "Built My Mod 1.0 -> my-mod-1.0.jar"
in_mods my-mod-1.0.jar
built 1.0
run mod project list
check "up to date"
run mod list
check "My Mod"

echo "== it is not built again while nothing changed"
play
built
in_git commit -q --allow-empty -m nothing
play
built

echo "== a change is built before the game starts, committed or not"
source_is 1.1
run mod project list
check "changed since the last build"
play
built 1.1
in_mods my-mod-1.1.jar
in_git commit -qam second
play
built
echo new >"$project/src/new.txt"
play
built 1.1
in_mods my-mod-1.1.jar

echo "== a build that fails starts nothing and keeps the jar"
echo '{"version": "1.2", "broken": "no such class"}' >"$project/src/about.json"
before="$(sha256sum "$game/mods/my-mod-1.1.jar")"
fails profile launch play --offline Steve
check "src/about.json:1: error: no such class"
check "My Mod was not built, so nothing was started"
checknot "Launching"
built 1.2
[ "$before" = "$(sha256sum "$game/mods/my-mod-1.1.jar")" ] || { echo "FAILED: the jar changed" >&2; exit 1; }
play --no-build
built
source_is 1.2
play
built 1.2
in_mods my-mod-1.2.jar

echo "== one that is off is left alone"
run mod off my-mod-1.2.jar
source_is 1.3
play
built
run mod project build
built 1.3
in_mods my-mod-1.3.jar.disabled
run mod on my-mod-1.3.jar

echo "== the command stays with the profile"
grep -rqF "build.py" "$FERRITE_ROOT/mod-projects/play"
if grep -rlF "build.py" "$game"; then echo "FAILED: the command is in the game's folder" >&2; exit 1; fi
run profile copy play "Play 2"
source_is 1.4
run profile launch "Play 2" --offline Steve
built
run mod project list --profile "Play 2"
checknot "My Mod"
run template new Start --from play
run profile create Third e2e-1.0 --template Start
run mod project list --profile third
checknot "My Mod"
fails mod project add "$game" --command true --jar "*.jar"

echo "== without git it is built when told"
mv "$project/.git" "$work/kept.git"
play
built
run mod project list
check "no git"
run mod project build
built 1.4
in_mods my-mod-1.4.jar

echo "== removing it leaves the project alone"
run mod project remove "my mod"
in_mods
[ -e "$project/src/about.json" ] || { echo "FAILED: the project is gone" >&2; exit 1; }
source_is 1.5
play
built
run profile delete play --delete-game-dir
[ ! -e "$FERRITE_ROOT/mod-projects/play" ] || { echo "FAILED: the projects of the profile were not deleted" >&2; exit 1; }

echo "mod projects end-to-end test passed"
