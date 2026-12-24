#!/usr/bin/env bash
# End-to-end test of `ferrite resourcepack` and `ferrite shader` against
# fake Modrinth and CurseForge servers on 127.0.0.1 (see fake_mod_api.py).
# No game is started, so only python3 and cargo are needed.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
port="${FERRITE_E2E_PACK_PORT:-8768}"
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
game="$work/root/instances/fab"
plain="$work/root/instances/plain"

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
exists() { [ -e "$1" ] || { echo "FAILED: $1 missing" >&2; exit 1; }; }
absent() { [ ! -e "$1" ] || { echo "FAILED: $1 should not exist" >&2; exit 1; }; }
contains() {
    grep -qF -- "$2" "$1" || { echo "FAILED: $1 should contain: $2" >&2; cat "$1" >&2; exit 1; }
}

run profile create Fab 1.21.1 --loader fabric --select
run profile create Plain 1.21.1

echo "== resource packs: search, add an older version, switch on, update"
run resourcepack search pixel
check "Pixel Pack"
run resourcepack versions pixel-pack
check "r2"
if grep -q "r3" <<<"$out"; then echo "FAILED: the 1.21.4 version was listed" >&2; exit 1; fi
run resourcepack add pixel-pack --version r1
check "Add Pixel Pack 1.0"
exists "$game/resourcepacks/Pixel Pack 1.0.zip"
contains "$game/options.txt" 'resourcePacks:["file/Pixel Pack 1.0.zip"]'
run resourcepack update --check
check "Update Pixel Pack 1.0 -> 2.0"
exists "$game/resourcepacks/Pixel Pack 1.0.zip"
run resourcepack update
absent "$game/resourcepacks/Pixel Pack 1.0.zip"
exists "$game/resourcepacks/Pixel Pack 2.0.zip"
contains "$game/options.txt" 'resourcePacks:["file/Pixel Pack 2.0.zip"]'
run resourcepack list
check "on .*Pixel Pack .*2.0"

echo "== resource packs: any Minecraft version, local zip, wrong content"
run resourcepack search pixel --any-version
check "Pixel Pack"
python3 -I - "$work/Mine.zip" "$work/Shady.zip" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("pack.mcmeta", "{}")
with zipfile.ZipFile(sys.argv[2], "w") as z:
    z.writestr("shaders/final.fsh", "")
PY
run resourcepack add "$work/Mine.zip"
check "Copied Mine.zip"
exists "$game/resourcepacks/Mine.zip"
contains "$game/options.txt" '"file/Pixel Pack 2.0.zip","file/Mine.zip"'
run resourcepack add "$work/Shady.zip" --no-enable
check "looks like a shader pack"
run resourcepack list
check "Mine.zip .*added by hand"
check "On, highest priority first: Mine.zip, Pixel Pack 2.0.zip"
fails resourcepack add "$work/Mine.zip"
check "already exists"
run resourcepack disable pixel-pack
check "is off"
run resourcepack remove Shady.zip
absent "$game/resourcepacks/Shady.zip"
fails resourcepack remove shady.zip
check "no installed resource pack"

echo "== resource packs from CurseForge need a key"
fails resourcepack search cf --source curseforge
check "CurseForge needs an API key"
export FERRITE_CURSEFORGE_API_KEY=test-key
run resourcepack search "" --source curseforge
check "CF Resource Pack"
run resourcepack add curseforge:cf-rp
exists "$game/resourcepacks/cf-rp-1.0.zip"
fails shader add curseforge:cf-rp
check 'shader pack "cf-rp" was not found'
unset FERRITE_CURSEFORGE_API_KEY

echo "== shaders: the Iris version is taken, Iris is added, Iris settings pick it"
run shader search sky
check "Sky Shader"
run shader add sky-shader
check "Add Sky Shader 1.0"
check "Add mod Iris Shaders 1.8.0"
check "Added Iris"
exists "$game/shaderpacks/Sky_v1.zip"
absent "$game/shaderpacks/Sky_canvas.zip"
exists "$game/mods/iris-1.8.0.jar"
contains "$game/config/iris.properties" "shaderPack=Sky_v1.zip"
contains "$game/config/iris.properties" "enableShaders=true"
run shader list
check "Shader mod: Iris"
check "on .*Sky Shader"
run shader disable
contains "$game/config/iris.properties" "enableShaders=false"
run shader enable sky-shader
contains "$game/config/iris.properties" "enableShaders=true"
run shader remove sky-shader
absent "$game/shaderpacks/Sky_v1.zip"
if grep -q "shaderPack=" "$game/config/iris.properties"; then
    echo "FAILED: the removed shader pack is still picked" >&2
    exit 1
fi

echo "== shaders in a profile without a loader"
run shader add sky-shader --profile plain
check "has no mod loader"
exists "$plain/shaderpacks/Sky_v1.zip"
absent "$plain/mods"

echo "== a modpack's resource pack is recorded"
run modpack import modrinth:mr-pack --name Packed
run resourcepack list --profile packed
check "Pack RP"

echo "OK"
