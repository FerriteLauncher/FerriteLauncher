#!/usr/bin/env bash
# End-to-end test of `ferrite modpack` against the fake Modrinth and
# CurseForge servers on 127.0.0.1 (see fake_mod_api.py). Packs are
# imported, not started, so only python3 and cargo are needed.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
port="${FERRITE_E2E_MODPACK_PORT:-8767}"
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

# Version checks need the version lists, which these fakes do not serve;
# --force imports anyway.
echo "== a Modrinth pack by slug"
run modpack import modrinth:mr-pack --dry-run --force
check "MR Pack 1.0 (Modrinth modpack): Minecraft 1.21.1, Fabric 0.16.14"
check "4 file(s) to download"
check "1 optional file(s) installed"
check "not installed: mods/server-only-1.0.jar (only for servers)"
check 'Would create the profile "MR Pack" (1.21.1 Fabric 0.16.14)'
absent "$instances"
run modpack import modrinth:mr-pack --force --select
check 'Imported MR Pack 1.0 as the profile "MR Pack" (id mr-pack): 1.21.1 Fabric 0.16.14'
check "copied 3 file(s) from the pack's overrides"
game="$instances/mr-pack"
exists "$game/mods/fastmod-1.0.jar"
exists "$game/mods/fablib-1.0.jar"
exists "$game/mods/extra-1.0.jar"
absent "$game/mods/server-only-1.0.jar"
exists "$game/resourcepacks/pack-rp.zip"
exists "$game/options.txt"
grep -q "speed = 2" "$game/config/fastmod.toml" || { echo "FAILED: client-overrides did not win" >&2; exit 1; }
run profile show mr-pack
check "Fabric 0.16.14"
run mod list
check "Fast Mod"
check "Fab Lib"
run modpack status
check "MR Pack 1.0 in MR Pack"
check "from      Modrinth project PK"
check "missing   none"
ls "$work/root/tmp/modpacks" 2>/dev/null | grep -q . && { echo "FAILED: the downloaded pack was kept" >&2; exit 1; }

echo "== searching for modpacks"
run modpack search mr
check "MR Pack .* mr-pack"
check "modrinth:<slug>"
run modpack search https://modrinth.com/modpack/mr-pack/versions
check "MR Pack"
run modpack search mr --profile mr-pack
check "modpacks on Modrinth for Minecraft 1.21.1 with Fabric"

echo "== a pack is switched off as a whole, and on again without what was off"
mods="$game/mods"
run mod off "Fab Lib" --only
run modpack status
check "mods      3, 1 of them off"
run modpack off "MR Pack"
check "Switched MR Pack off in MR Pack: 2 mod(s)."
exists "$mods/fastmod-1.0.jar.disabled"
exists "$mods/extra-1.0.jar.disabled"
exists "$game/resourcepacks/pack-rp.zip"
run modpack status
check "the pack is off"
run modpack on mr-pack
check "Stays off: Fab Lib"
exists "$mods/fastmod-1.0.jar"
absent "$mods/fablib-1.0.jar"
run mod on "Fab Lib"

echo "== a pack is added to a profile that has mods"
run profile create Mine 1.21.1 --loader fabric
mine="$instances/mine"
mkdir -p "$mine/mods" "$mine/config"
printf 'mine' >"$mine/options.txt"
run modpack add modrinth:mr-pack --profile mine --dry-run
check "Would add MR Pack 1.0 to Mine"
absent "$mine/mods/fastmod-1.0.jar"
run mod add modrinth:fablib --profile mine
run modpack add modrinth:mr-pack --profile mine
check "Already there: Fab Lib"
check "Kept your own options.txt"
check "Added MR Pack 1.0 to Mine: 2 mod(s)."
[ "$(cat "$mine/options.txt")" = mine ] || { echo "FAILED: options.txt was replaced" >&2; exit 1; }
exists "$mine/config/fastmod.toml"
exists "$mine/mods/extra-1.0.jar"
fails modpack add modrinth:mr-pack --profile mine
check "MR Pack is in the profile already"
run profile create Other 1.20.1 --loader fabric
fails modpack add modrinth:mr-pack --profile other
check "MR Pack has no version for Minecraft 1.20.1 with Fabric"
run modpack remove "MR Pack" --profile mine --dry-run
check "Would remove MR Pack from Mine: 2 mod(s)"
exists "$mine/mods/extra-1.0.jar"
run modpack remove "MR Pack" --profile mine
absent "$mine/mods/extra-1.0.jar"
absent "$mine/config/fastmod.toml"
absent "$mine/resourcepacks/pack-rp.zip"
exists "$mine/mods/fablib-1.0.jar"
exists "$mine/options.txt"
run modpack status --profile mine
check "No modpack in Mine."

echo "== the same pack again gets its own profile, optional files can be left out"
run modpack import modrinth:mr-pack --force --no-optional --version 1.0
check 'as the profile "MR Pack (2)"'
absent "$instances/mr-pack-2/mods/extra-1.0.jar"
exists "$instances/mr-pack-2/mods/fastmod-1.0.jar"

echo "== a local pack file, with a file from a host packs may not use"
python3 -I - "$work/evil.mrpack" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("modrinth.index.json", json.dumps({
        "formatVersion": 1, "game": "minecraft", "name": "Evil", "files": [{
            "path": "mods/x.jar", "hashes": {"sha1": "a" * 40, "sha512": "b" * 128},
            "downloads": ["https://evil.example/x.jar"]}],
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.14"}}))
PY
fails modpack import "$work/evil.mrpack" --force
check "mods/x.jar from https://evil.example"
absent "$instances/evil"
python3 -I - "$work/forge.zip" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("manifest.json", json.dumps({
        "minecraft": {"version": "1.20.1", "modLoaders": [{"id": "forge-47.2.0", "primary": True}]},
        "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "Forge Pack",
        "files": [], "overrides": "overrides"}))
PY
fails modpack import "$work/forge.zip"
check "the pack needs Forge 47.2.0, which Ferrite cannot run (it runs Fabric and NeoForge)"
python3 -I - "$work/escape.mrpack" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("modrinth.index.json", json.dumps({
        "formatVersion": 1, "game": "minecraft", "name": "Escape", "files": [],
        "dependencies": {"minecraft": "1.21.1"}}))
    z.writestr("overrides/../../escaped.txt", "x")
PY
fails modpack import "$work/escape.mrpack" --force
check "is not a plain relative path"
absent "$work/escaped.txt"
fails modpack import "$work/missing.mrpack"
check "is not a file"

echo "== CurseForge needs an API key"
fails modpack import curseforge:cf-pack --force
check "FERRITE_CURSEFORGE_API_KEY"
export FERRITE_CURSEFORGE_API_KEY=test-key

echo "== a CurseForge pack, with a file that must be downloaded by hand"
run modpack import curseforge:cf-pack --force
check "CF Pack 2.0 (CurseForge modpack): Minecraft 1.21.1, Fabric 0.16.14"
check "not installed: CurseForge file 2001 of project 200 (switched off by the pack's author)"
check "the pack recommends 4096 MiB of memory"
check "1 file(s) of the pack were NOT installed"
check "Locked Mod: locked-1.0.jar -> https://www.curseforge.com/minecraft/mc-mods/locked/files/3001"
check "ferrite modpack fill --profile cf-pack"
game="$instances/cf-pack"
exists "$game/mods/cf-mod-1.0.jar"
exists "$game/config/cf.toml"
absent "$game/mods/locked-1.0.jar"
absent "$game/mods/cf-lib-1.0.jar"
run profile show cf-pack
check "4096"
run mod list --profile cf-pack
check "CF Mod"
run modpack status --profile cf-pack
check "Locked Mod"

echo "== putting the hand-downloaded file in place"
mkdir -p "$work/dl"
fails modpack fill --profile cf-pack
check "no Downloads folder found"
printf 'not it' >"$work/dl/locked-1.0.jar"
run modpack fill --profile cf-pack --from "$work/dl"
check "has the name of mods/locked-1.0.jar but other contents"
check "1 file(s) of the pack were NOT installed"
fetch "$base/files/locked-1.0.jar" "$work/dl/locked-1.0 (1).jar"
mkdir -p "$HOME/Downloads"
mv "$work/dl/locked-1.0 (1).jar" "$HOME/Downloads/"
run modpack fill --profile cf-pack
check "Put mods/locked-1.0.jar in place"
check "All files are in place"
exists "$game/mods/locked-1.0.jar"
run modpack status --profile cf-pack
check "missing   none"

echo "== a local CurseForge pack with the hand-downloaded file already there"
fetch "$base/files/cf-pack-2.0.zip" "$work/cf-pack.zip"
run modpack import "$work/cf-pack.zip" --name "From File" --force
check "Put mods/locked-1.0.jar in place"
check "Start it with \`ferrite profile launch from-file\`"
exists "$instances/from-file/mods/locked-1.0.jar"

echo "== the default memory of all profiles is used when it is enough"
run profile defaults --memory 5120
check "CF Pack has its own: 4096 MiB"
run modpack import "$work/cf-pack.zip" --name "Default" --force --dry-run
check "the default for all profiles, 5120 MiB, is enough"
run profile defaults --memory default
check "Java decides"

echo "== files that arrive while a command watches the folder"
run modpack import "$work/cf-pack.zip" --name "Watched" --force --from "$work/dl"
check "1 file(s) of the pack were NOT installed"
check "with --watch"
watched="$work/browser"
mkdir -p "$watched"
"$ferrite" modpack fill --profile watched --from "$watched" --watch >"$work/watch.log" 2>&1 &
watch_pid=$!
# As a browser does: another name until all of it is there.
fetch "$base/files/locked-1.0.jar" "$work/whole.jar"
head -c 3 "$work/whole.jar" >"$watched/locked-1.0.jar.crdownload"
sleep 3
absent "$instances/watched/mods/locked-1.0.jar"
cp "$work/whole.jar" "$watched/locked-1.0.jar.crdownload"
mv "$watched/locked-1.0.jar.crdownload" "$watched/locked-1.0 (2).jar"
for _ in $(seq 100); do kill -0 "$watch_pid" 2>/dev/null || break; sleep 0.1; done
if kill "$watch_pid" 2>/dev/null; then
    cat "$work/watch.log"
    echo "FAILED: the watch did not end when all files were there" >&2
    exit 1
fi
wait "$watch_pid"
out="$(cat "$work/watch.log")"
echo "$out"
check "Watching $watched"
check "Put mods/locked-1.0.jar in place from $watched/locked-1.0 (2).jar"
check "All files are in place"
cmp "$work/whole.jar" "$instances/watched/mods/locked-1.0.jar"
cmp "$work/whole.jar" "$watched/locked-1.0 (2).jar"
only_own_folder "$instances"/*

echo "modpack e2e: OK"
