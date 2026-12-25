#!/usr/bin/env bash
# End-to-end test of `ferrite modpack update` against the fake Modrinth and
# CurseForge servers on 127.0.0.1 (see fake_mod_api.py). Packs are
# imported, not started, so only python3 and cargo are needed.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
port="${FERRITE_E2E_MODPACK_UPDATE_PORT:-8784}"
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
# No Downloads folder of the machine running the test is searched.
export HOME="$work/home"
unset XDG_CONFIG_HOME
mkdir -p "$HOME"
instances="$work/root/instances"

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
exists() { [ -f "$1" ] || { echo "FAILED: $1 missing" >&2; exit 1; }; }
absent() { [ ! -e "$1" ] || { echo "FAILED: $1 should not exist" >&2; exit 1; }; }
fetch() {
    python3 -I -c 'import sys, urllib.request
with urllib.request.urlopen(sys.argv[1]) as r, open(sys.argv[2], "wb") as f:
    f.write(r.read())' "$1" "$2"
}

# The checksum of everything in the folder, apart from the records.
all_of() { (cd "$1" && find . -type f -not -path './.ferrite/*' -print0 | sort -z | xargs -0 sha1sum); }
holds() { [ "$(cat "$1")" = "$2" ] || { echo "FAILED: $1 holds $(cat "$1")" >&2; exit 1; }; }

echo "== mods of a pack are not updated one by one, only the pack is"
run modpack import modrinth:trail-pack --version 1.0 --force --select
game="$instances/trail-pack"
mods="$game/mods"
run mod add modrinth:lantern --version la1
run mod update --check
check "Lantern"
if grep -q "Moss\|Fast Mod" <<<"$out"; then echo "FAILED: a mod of the pack is offered" >&2; exit 1; fi
run modpack update --check
check "Trail Pack 1.0 -> 2.0"
check "update  Fast Mod 1.0 -> 2.0"
check "update  Moss 1.0 -> 2.0"
check "remove  extra-1.0.jar"
check "loader  0.16.14 -> 0.16.20"
exists "$mods/fastmod-1.0.jar"

echo "== what the user did stays"
run mod change moss --version 3.0-beta --channel beta
exists "$mods/moss-3.0-beta.jar"
run mod off "Fast Mod"
echo "mine" >"$game/config/a.toml"
echo "mine" >"$game/options.txt"
mkdir -p "$game/saves/World"
echo "world" >"$game/saves/World/level.dat"
before="$(all_of "$game")"
run modpack update
check "yours   Moss 3.0-beta stays (the pack has 2.0)"
check "yours   config/a.toml stays"
check "Updated Trail Pack to Trail Pack 2.0."
exists "$mods/fastmod-2.0.jar.disabled"
absent "$mods/fastmod-1.0.jar.disabled"
exists "$mods/moss-3.0-beta.jar"
exists "$mods/lantern-1.0.jar"
absent "$mods/extra-1.0.jar"
# Lantern had brought it, so it stays that way.
exists "$mods/mirror-2.0.jar"
absent "$mods/mirror-1.0.jar"
holds "$game/config/a.toml" mine
holds "$game/config/b.toml" "b 2"
holds "$game/options.txt" mine
holds "$game/saves/World/level.dat" world
run modpack status
check "Trail Pack 2.0 in Trail Pack"
run profile show trail-pack
check "Fabric 0.16.20"

echo "== it is taken back, and made again"
after="$(all_of "$game")"
run modpack undo --check
check "Trail Pack 2.0 -> 1.0"
run modpack undo
check "Trail Pack has Trail Pack 1.0 now."
[ "$(all_of "$game")" = "$before" ] || { echo "FAILED: not as before" >&2; exit 1; }
run profile show trail-pack
check "Fabric 0.16.14"
fails modpack undo
check "is kept to undo"
run modpack redo
[ "$(all_of "$game")" = "$after" ] || { echo "FAILED: not as after" >&2; exit 1; }

echo "== a version for another Minecraft is told about, and not put in place"
run modpack update
check "No newer version of a modpack of Trail Pack was found."
run modpack update --incompatible
check "Trail Pack 3.0 is for Minecraft 1.21.4"
check "ferrite modpack import modrinth:TP --version tp3"
fails modpack update "Trail Pack" --version 3.0
check "is for Minecraft 1.21.4 with Fabric, and this is Minecraft 1.21.1 with Fabric"
[ "$(all_of "$game")" = "$after" ] || { echo "FAILED: something changed" >&2; exit 1; }

echo "== the pack's own can be asked for, and an older version, too"
run modpack update "Trail Pack" --version 1.0 --take-mods --take-files
check "yours   Moss 3.0-beta the pack's comes"
exists "$mods/moss-1.0.jar"
absent "$mods/moss-3.0-beta.jar"
holds "$game/config/a.toml" "a 1"
holds "$game/options.txt" mine

echo "== a download that fails changes nothing"
before="$(all_of "$game")"
FERRITE_MODRINTH_URL="http://127.0.0.1:1/modrinth/v2" fails modpack update "Trail Pack" --version 2.0
[ "$(all_of "$game")" = "$before" ] || { echo "FAILED: something changed" >&2; exit 1; }

echo "== a pack from a file has no newer versions"
fetch "$base/files/trail-1.0.mrpack" "$work/trail.mrpack"
run modpack import "$work/trail.mrpack" --name "From File" --force
run modpack update --profile from-file
check "Trail Pack 1.0 was added from a file"
fails modpack update "Trail Pack" --version 2.0 --profile from-file
check "added from a file"

echo "== one that was added beside other mods"
run profile create Mine 1.21.1 --loader fabric
run mod add modrinth:moss --version mo1 --profile mine
run modpack add modrinth:trail-pack --version 1.0 --profile mine
run modpack update --profile mine
check "Updated Mine to Trail Pack 2.0."
exists "$instances/mine/mods/moss-1.0.jar"
absent "$instances/mine/mods/moss-2.0.jar"
exists "$instances/mine/mods/fastmod-2.0.jar"

echo "== a CurseForge pack, with a new file to download by hand"
export FERRITE_CURSEFORGE_API_KEY=test-key
run modpack import curseforge:cf-trail --version 8001 --force
run modpack update --profile cf-trail
check "update  CF Trail Mod"
check "1 file(s) have to be downloaded by hand"
check "Locked Mod: locked-1.0.jar"
exists "$instances/cf-trail/mods/cf-trail-mod-2.0.jar"
absent "$instances/cf-trail/mods/cf-trail-mod-1.0.jar"
holds "$instances/cf-trail/config/cf.toml" "x = 2"

echo "modpack update e2e: OK"
