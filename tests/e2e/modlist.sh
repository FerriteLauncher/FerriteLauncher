#!/usr/bin/env bash
# End-to-end test of `ferrite mod export` and `ferrite mod import` (mod
# lists in the Modrinth and CurseForge formats) against the fake Modrinth
# and CurseForge servers of fake_mod_api.py. No game is started.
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
# Every profile pins its loader, so no loader metadata is needed.
export FERRITE_FABRIC_META_URL="$base/no-fabric-meta"
unset FERRITE_CURSEFORGE_API_KEY
inst="$work/root/instances"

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
lacks() {
    if grep -q -- "$1" <<<"$out"; then
        echo "FAILED: expected output not to contain: $1" >&2
        exit 1
    fi
}
exists() { [ -f "$inst/$1" ] || { echo "FAILED: $inst/$1 missing" >&2; exit 1; }; }
absent() { [ ! -e "$inst/$1" ] || { echo "FAILED: $inst/$1 should not exist" >&2; exit 1; }; }
# The names of the entries of a zip, one per line.
entries() { python3 -I -c 'import sys, zipfile; print("\n".join(zipfile.ZipFile(sys.argv[1]).namelist()))' "$1"; }
fetch() { python3 -I -c 'import sys, urllib.request; open(sys.argv[2], "wb").write(urllib.request.urlopen(sys.argv[1]).read())' "$1" "$2"; }

echo "== a profile with mods from both sources and two jars added by hand"
run profile create Src 1.21.1 --loader fabric --loader-version 0.16.14 --select --force
run mod add fastmod cloth-config
FERRITE_CURSEFORGE_API_KEY=test-key run mod add curseforge:cf-mod
check "Add CF Lib"
# One hand-added jar Modrinth knows (Fab Lib's file under another name),
# one CurseForge knows (by fingerprint), and one nobody knows.
fetch "$base/files/cf-only-lib-2.0.jar" "$inst/src/mods/cf-only-lib-2.0.jar"
cp "$inst/src/mods/fablib-1.0.jar" "$inst/src/mods/my-fablib-copy.jar"
printf 'self built' >"$inst/src/mods/own-tool.jar"

echo "== export as a Modrinth list"
cd "$work"
run mod export --dry-run
check "Fast Mod"
check "left out: own-tool.jar (own-tool.jar): Modrinth does not know this file"
check "left out: CF Mod (cf-mod-1.0.jar): Modrinth does not know this file"
[ ! -e "$work/Src.mrpack" ] || { echo "FAILED: --dry-run wrote a file" >&2; exit 1; }
run mod export
check "Wrote 4 mod(s) to Src.mrpack"
[ "$(entries "$work/Src.mrpack")" = "modrinth.index.json" ] \
    || { echo "FAILED: the list holds more than its index" >&2; entries "$work/Src.mrpack"; exit 1; }
python3 -I - "$work/Src.mrpack" <<'EOF'
import json, sys, zipfile
index = json.loads(zipfile.ZipFile(sys.argv[1]).read("modrinth.index.json"))
assert index["dependencies"] == {"minecraft": "1.21.1", "fabric-loader": "0.16.14"}, index["dependencies"]
paths = sorted(f["path"] for f in index["files"])
assert paths == ["mods/cloth-config-15.0.140.jar", "mods/fablib-1.0.jar", "mods/fastmod-2.0.jar",
                 "mods/my-fablib-copy.jar"], paths
for f in index["files"]:
    assert set(f["hashes"]) == {"sha1", "sha512"} and len(f["downloads"]) == 1, f
EOF

echo "== the Modrinth list reads back as a modpack"
run modpack import "$work/Src.mrpack" --force --name "From List"
check "Imported"
exists from-list/mods/fastmod-2.0.jar
exists from-list/mods/cloth-config-15.0.140.jar
absent from-list/mods/own-tool.jar

echo "== export as a CurseForge list: without a key only CurseForge's own mods"
run mod export --format curseforge -o "$work/src-cf.zip"
check "CF Mod"
check "left out: Fast Mod (fastmod-2.0.jar): CurseForge could not be asked without an API key"
check "Wrote 2 mod(s) to $work/src-cf.zip"
[ "$(entries "$work/src-cf.zip")" = "manifest.json" ] || { echo "FAILED: extra entries" >&2; exit 1; }
echo "== with a key, other jars are found by fingerprint"
FERRITE_CURSEFORGE_API_KEY=test-key run mod export --format curseforge -o "$work/src-cf.zip"
check "CF Only Lib"
check "left out: Fast Mod (fastmod-2.0.jar): CurseForge does not know this file"
check "Wrote 3 mod(s)"
python3 -I - "$work/src-cf.zip" <<'EOF'
import json, sys, zipfile
m = json.loads(zipfile.ZipFile(sys.argv[1]).read("manifest.json"))
assert m["minecraft"]["modLoaders"] == [{"id": "fabric-0.16.14", "primary": True}], m["minecraft"]
assert sorted((f["projectID"], f["fileID"]) for f in m["files"]) == [(100, 1001), (200, 2001), (400, 4001)], m["files"]
EOF

echo "== import a Modrinth list into a profile that has some of its mods"
run profile create Dst 1.21.1 --loader fabric --loader-version 0.16.14 --select --force
run mod add fablib
run mod import "$work/Src.mrpack" --dry-run
check "Fab Lib 1.0 is already installed; kept."
check "Add Fast Mod 2.0"
check "Add Cloth Config 15.0.140"
absent dst/mods/fastmod-2.0.jar
run mod import "$work/Src.mrpack"
check "2 mod(s) added to Dst"
exists dst/mods/fastmod-2.0.jar
exists dst/mods/cloth-config-15.0.140.jar
run mod list
check "Fast Mod"

echo "== a list made for an older Minecraft gets fitting versions"
python3 -I - "$work/old.mrpack" "$base" <<'EOF'
import hashlib, json, sys, urllib.request, zipfile
data = urllib.request.urlopen(sys.argv[2] + "/files/fastmod-0.9.jar").read()
index = {"formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Old List",
         "files": [{"path": "mods/fastmod-0.9.jar",
                    "hashes": {"sha1": hashlib.sha1(data).hexdigest(), "sha512": hashlib.sha512(data).hexdigest()},
                    "downloads": [sys.argv[2] + "/files/fastmod-0.9.jar"], "fileSize": len(data)}],
         "dependencies": {"minecraft": "1.20.1", "fabric-loader": "0.15.0"}}
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("modrinth.index.json", json.dumps(index))
    z.writestr("overrides/mods/bundled.jar", "a jar the list carries itself")
EOF
run profile create Newer 1.21.1 --loader fabric --loader-version 0.16.14 --select --force
run mod import "$work/old.mrpack"
check "the list was made for Minecraft 1.20.1 with Fabric"
check "Fast Mod 0.9 does not fit Fabric 1.21.1; 2.0 is installed instead"
check "Add Fab Lib 1.0 .*(required by Fast Mod)"
check "the list carries 1 file(s) of its own (overrides); they are not copied"
exists newer/mods/fastmod-2.0.jar
absent newer/mods/bundled.jar

echo "== a CurseForge list needs the key, and names mods to download by hand"
run profile create CfDst 1.21.1 --loader fabric --loader-version 0.16.14 --select --force
fails mod import "$work/src-cf.zip"
check "FERRITE_CURSEFORGE_API_KEY"
export FERRITE_CURSEFORGE_API_KEY=test-key
run mod import "$work/src-cf.zip"
check "Add CF Mod"
check "3 mod(s) added"
exists cfdst/mods/cf-mod-1.0.jar
exists cfdst/mods/cf-only-lib-2.0.jar
fetch "$base/files/cf-pack-2.0.zip" "$work/cf-pack.zip"
run profile create Locked 1.21.1 --loader fabric --loader-version 0.16.14 --select --force
run mod import "$work/cf-pack.zip"
check "the author of Locked Mod does not allow downloads outside CurseForge"
check "note: left out CurseForge file 2001 (switched off)"
check "the list carries 1 file(s) of its own"
exists locked/mods/cf-mod-1.0.jar
absent locked/config/cf.toml

echo "== a profile without mods has nothing to export"
run profile create Empty 1.21.1 --loader fabric --loader-version 0.16.14 --select --force
fails mod export
check "none of the mods of Empty"

echo "OK"
