#!/usr/bin/env bash
# End-to-end test of `ferrite mod` against fake Modrinth and CurseForge
# servers on 127.0.0.1 (see fake_mod_api.py). No game is started, so only
# python3 and cargo are needed.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
port="${FERRITE_E2E_MOD_PORT:-8766}"
base="http://127.0.0.1:$port"
server_pid=""
cleanup() {
    show_failure $?
    if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

python3 -I "$here/fake_mod_api.py" "$port" >"$work/http.log" 2>&1 &
server_pid=$!

echo "== building ferrite"
[ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"
wait_for_server "$port" "$server_pid"

export FERRITE_ROOT="$work/root"
export FERRITE_MODRINTH_URL="$base/modrinth/v2"
export FERRITE_CURSEFORGE_URL="$base/cf"
unset FERRITE_CURSEFORGE_API_KEY
mods="$work/root/instances/fab/mods"

out=""
run() { out="$("$ferrite" "$@" 2>&1)"; echo "$out"; }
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
exists() { [ -f "$mods/$1" ] || { echo "FAILED: $mods/$1 missing" >&2; exit 1; }; }
lacks() {
    if grep -q -- "$1" <<<"$out"; then
        echo "FAILED: expected output not to contain: $1" >&2
        exit 1
    fi
}
absent() { [ ! -e "$mods/$1" ] || { echo "FAILED: $mods/$1 should not exist" >&2; exit 1; }; }

echo "== a profile without a loader has no mods"
run profile create Plain 1.21.1
fails mod search fast --profile plain
check "has no mod loader"

echo "== Modrinth: search, add with dependency, update, remove"
run profile create Fab 1.21.1 --loader fabric --select
run mod search fast
check "Fast Mod"
check "fastmod"
run mod add fastmod --version v1
check "Add Fast Mod 1.0"
check "Add Fab Lib 1.0 \[release\] fablib-1.0.jar (required by Fast Mod)"
exists fastmod-1.0.jar
exists fablib-1.0.jar
run mod list
check "Fab Lib .*(required by Fast Mod)"
lacks "(dependency)"
run mod update --check
check "Update Fast Mod 1.0 -> 2.0"
exists fastmod-1.0.jar
run mod update
exists fastmod-2.0.jar
absent fastmod-1.0.jar
fails mod remove fablib
check "required by Fast Mod"

echo "== downloads are checked"
fails mod add badhash
check "sha1 mismatch"
absent badhash-1.0.jar
fails mod add evil
check "unsafe file"
[ ! -e "$work/root/instances/fab/evil.jar" ] || { echo "FAILED: file escaped the mods folder" >&2; exit 1; }

echo "== several mods are one plan: nothing is added unless all of them can be"
fails mod add cloth-config badhash
check "sha1 mismatch"
absent cloth-config-15.0.140.jar
run mod add cloth-config fastmod
check "Fast Mod 2.0 is already installed"
check "Add Cloth Config 15.0.140"
check "1 mod(s) added"
exists cloth-config-15.0.140.jar
run mod remove cloth-config

echo "== CurseForge needs an API key"
fails mod search cf --source curseforge
check "FERRITE_CURSEFORGE_API_KEY"
grep -q '/cf/' "$work/http.log" && { echo "FAILED: a CurseForge request was sent without a key" >&2; exit 1; }
FERRITE_CURSEFORGE_API_KEY=wrong fails mod search cf --source curseforge
check "refused the API key"
export FERRITE_CURSEFORGE_API_KEY=test-key
run mod search cf --source curseforge
check "CF Mod"
run mod add curseforge:cf-mod
exists cf-mod-1.0.jar
exists cf-lib-1.0.jar

echo "== dependencies declared inside jars, across sources, and hand-added jars"
python3 -I - "$mods/my-fabric-api.jar" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("fabric.mod.json", json.dumps({"schemaVersion": 1, "id": "fabric-api", "version": "0.116.0"}))
PY
run mod add jardeps
check "Add Jar Deps 1.0"
check "Add Cloth Config 15.0.140 \[release\] cloth-config-15.0.140.jar (required by Jar Deps)"
check "Add CF Only Lib .* cf-only-lib-2.0.jar (required by Jar Deps)"
check "Fabric API (needed by Jar Deps) is not installed: my-fabric-api.jar already contains it"
check 'warning: Jar Deps needs the mod `ghost_mod`, which is not installed and was not found on Modrinth or CurseForge'
exists jardeps-1.0.jar
exists cloth-config-15.0.140.jar
exists cf-only-lib-2.0.jar
absent fabric-api-0.116.7.jar
[ -z "$(ls -A "$work/root/cache/mods")" ] || { echo "FAILED: the mod cache was not emptied" >&2; exit 1; }
fails mod remove cf-only-lib
check "required by Jar Deps"
run mod remove jardeps --with-unused
absent cloth-config-15.0.140.jar
absent cf-only-lib-2.0.jar
exists my-fabric-api.jar

fails mod add curseforge:locked
check "does not allow downloads outside CurseForge"
check "https://www.curseforge.com/minecraft/mc-mods/locked"
absent locked-1.0.jar

echo "== a NeoForge profile only gets NeoForge files"
run profile create Neo 1.21.1 --loader neoforge
fails mod add fastmod --profile neo
check "no release or more stable version for NeoForge 1.21.1"

echo "== a mod is switched off, and on again"
fails mod off fablib
check "Fast Mod needs Fab Lib"
check "nothing was switched off"
exists fablib-1.0.jar
run mod off fablib my-fabric-api.jar --with-needed
check "Switched off: fastmod-2.0.jar"
check "3 mod(s) switched off"
absent fablib-1.0.jar
exists fablib-1.0.jar.disabled
exists my-fabric-api.jar.disabled
run mod list
check "Fab Lib .*(required by Fast Mod, off)"
check "not managed): my-fabric-api.jar.disabled"
run mod add fastmod
check "Switch on Fast Mod"
check "Switch on Fab Lib (required by Fast Mod)"
exists fastmod-2.0.jar
exists fablib-1.0.jar
absent fablib-1.0.jar.disabled
run mod off fablib --only
check "1 mod(s) switched off"
fails mod on nothing
run mod on fablib my-fabric-api.jar
check "2 mod(s) switched on"

echo "== remove keeps what the mod pulled in unless asked"
run mod remove "Fast Mod"
check "Kept Fab Lib, which no other mod needs now"
absent fastmod-2.0.jar
exists fablib-1.0.jar
run mod add fastmod
run mod remove "Fast Mod" --with-unused
check "Removed Fab Lib 1.0 (no longer needed)"
absent fastmod-2.0.jar
absent fablib-1.0.jar
run mod list
check "CF Mod"

echo "== mod check reads every jar in the mods folder"
python3 -I - "$mods/needs-things.jar" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("fabric.mod.json", json.dumps({
        "schemaVersion": 1, "id": "needs_things", "version": "1.0", "name": "Needs Things",
        "depends": {"minecraft": ">=1.21.2", "missing_lib": "*", "fabric-api": ">=0.100"},
        "breaks": {"cf-mod": "*"}}))
PY
fails mod check
check "needs-things.jar"
check "requires missing_lib, which is not installed"
check "requires minecraft >=1.21.2, but Minecraft 1.21.1 is installed"
check "is incompatible with cf-mod"
check "4 jar(s) checked: 3 errors"
if "$ferrite" mod check --json >"$work/check.json"; then echo "FAILED: mod check --json should fail" >&2; exit 1; fi
python3 -I -c 'import json,sys; r=json.load(open(sys.argv[1])); assert any(p["kind"]=="missing" and p["mod_id"]=="needs_things" for p in r["problems"]), r' "$work/check.json"
rm "$mods/needs-things.jar"
run mod check
check "3 jar(s) checked: no problems"

echo "== one mod is updated by itself, or with what its new version needs"
run profile create One 1.21.1 --loader fabric
one="$work/root/instances/one/mods"
jars() {
    local now
    now="$(ls "$one" | tr '\n' ' ')"
    [ "$now" = "$* " ] || { echo "FAILED: expected the jars $*, found $now" >&2; exit 1; }
}
run mod add mirror --version mi1 --profile one
run mod add lantern --version la1 --profile one
run mod add moss --version mo1 --profile one
run mod update moss --profile one
lacks "Mirror"
check "1 mod(s) updated or added in One"
jars lantern-1.0.jar mirror-1.0.jar moss-2.0.jar
run mod update lantern --check --profile one
check "these are updated too: Mirror"
check "Update Mirror 1.0 -> 2.0 .*(required by Lantern)"
jars lantern-1.0.jar mirror-1.0.jar moss-2.0.jar
run mod update lantern --profile one
jars lantern-2.0.jar mirror-2.0.jar moss-2.0.jar
run mod check --profile one
# None of the updates ran yet, so they are undone together.
run mod undo --profile one
jars lantern-1.0.jar mirror-1.0.jar moss-1.0.jar
python3 -I - "$one/old-friend.jar" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("fabric.mod.json", json.dumps({"schemaVersion": 1, "id": "old_friend", "version": "1.0",
        "depends": {"moss": "<2.0"}}))
PY
run mod update moss --check --profile one
check "warning: then old_friend requires moss"

rm "$one/old-friend.jar"

echo "== choosing a version: newer, older, unfinished, and for another Minecraft"
run mod versions moss --profile one
check "^mo3 .*beta"
lacks "^mo4"
run mod versions moss --incompatible --profile one
check "^mo4 .*(for fabric 1.21.4)"
run mod update moss --channel beta --check --profile one
check "Update Moss 1.0 -> 3.0-beta"
run mod change moss --version 3.0-beta --profile one
jars lantern-1.0.jar mirror-1.0.jar moss-3.0-beta.jar
# The last release is older than that.
run mod update moss --profile one
check "up to date"
run mod change moss --version 1.0 --profile one
jars lantern-1.0.jar mirror-1.0.jar moss-1.0.jar
run mod change moss --incompatible --check --profile one
check "Update Moss 1.0 -> 4.0 .*(not made for Fabric 1.21.1)"
check "warning: then moss requires minecraft"
run mod change moss --profile one
jars lantern-1.0.jar mirror-1.0.jar moss-2.0.jar
fails mod change moss --version 9 --profile one
check 'Moss has no version "9"'
fails mod add moss --version mo4
check "does not support Fabric 1.21.1"

echo "== jars on the computer are added as they are"
run profile create Hand 1.21.1 --loader fabric
hand="$work/root/instances/hand/mods"
dl="$work/downloads"
mkdir "$dl"
in_hand() {
    [ "$(ls "$hand" | paste -sd' ' -)" = "$*" ] || { ls "$hand"; echo "FAILED: expected $*" >&2; exit 1; }
}
curl -fsS "$base/files/fastmod-1.0.jar" -o "$dl/fastmod (1).jar"
own_jar() { # FILE VERSION DEPENDS
    python3 -I - "$dl/$1" "$2" "$3" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("fabric.mod.json", json.dumps({"schemaVersion": 1, "id": "own_mod", "name": "Own Mod",
        "version": sys.argv[2], "depends": json.loads(sys.argv[3])}))
PY
}
own_jar own.jar 1.0 '{"cloth_config": "*"}'
run mod add "$dl/fastmod (1).jar" "$dl/own.jar" --dry-run --profile hand
[ ! -e "$hand" ] || [ -z "$(ls -A "$hand")" ] || { echo "FAILED: a dry run added something" >&2; exit 1; }
run mod add "$dl/fastmod (1).jar" "$dl/own.jar" --profile hand
check "Add Fast Mod 1.0"
check "Add Fab Lib 1.0 .*(required by Fast Mod)"
check "Add Own Mod 1.0 own.jar (no source knows it"
check "Add Cloth Config 15.0.140 .*(required by Own Mod)"
check "4 mod(s) added"
in_hand cloth-config-15.0.140.jar fablib-1.0.jar fastmod-1.0.jar own.jar
[ -f "$dl/own.jar" ] && [ -f "$dl/fastmod (1).jar" ] || { echo "FAILED: a file was moved away" >&2; exit 1; }
run mod add "$dl/own.jar" --profile hand
check "installed already"
run mod update fastmod --profile hand
in_hand cloth-config-15.0.140.jar fablib-1.0.jar fastmod-2.0.jar own.jar

echo "== a new build takes the place of the old one, and undo brings that back"
own_jar own-new.jar 1.1 '{}'
run mod add "$dl/own-new.jar" --profile hand
check "Replaces 1.0, which is installed"
check "Take out Own Mod 1.0 own.jar"
in_hand cloth-config-15.0.140.jar fablib-1.0.jar fastmod-2.0.jar own-new.jar
run mod undo --profile hand
in_hand cloth-config-15.0.140.jar fablib-1.0.jar fastmod-1.0.jar own.jar

echo "== what does not fit is told, and changes nothing"
own_jar old.jar 0.9 '{"minecraft": "~1.20"}'
printf 'not a jar' >"$dl/broken.jar"
fails mod add "$dl/old.jar" "$dl/broken.jar" --profile hand
check "old.jar: It requires minecraft ~1.20, but Minecraft 1.21.1 is installed"
check "old.jar: --incompatible adds the file all the same"
check "broken.jar: This file cannot be read"
check "2 file(s) cannot be added; nothing was changed"
in_hand cloth-config-15.0.140.jar fablib-1.0.jar fastmod-1.0.jar own.jar

echo "mods e2e: OK"
