#!/usr/bin/env bash
# End-to-end test of profile templates: `ferrite template` and
# `ferrite profile create --template`, against the fake Modrinth server,
# version list and Fabric metadata of fake_mod_api.py. No game is started.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
port="${FERRITE_E2E_TEMPLATE_PORT:-8772}"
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
export FERRITE_MANIFEST_URL="$base/mojang/version_manifest_v2.json"
export FERRITE_FABRIC_META_URL="$base/fabric-meta"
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
exists() { [ -e "$inst/$1" ] || { echo "FAILED: $inst/$1 missing" >&2; exit 1; }; }
absent() { [ ! -e "$inst/$1" ] || { echo "FAILED: $inst/$1 should not exist" >&2; exit 1; }; }
contains() { grep -qF -- "$2" "$inst/$1" || { echo "FAILED: $inst/$1 lacks $2" >&2; cat "$inst/$1" >&2; exit 1; }; }

echo "== a profile set up by hand"
run profile create Base 1.21.1 --loader fabric --memory 3072 --select
run mod add fastmod iris
check "Add Fab Lib 1.0 .*(required by Fast Mod)"
run resourcepack add pixel-pack
run shader add sky-shader
printf 'self built' >"$inst/base/mods/own-tool.jar"

echo "== a template from it keeps only the mods added on purpose"
run template new "My Fabric" --from Base --description "Fast and shiny"
check 'Created template "My Fabric" (id my-fabric): Fabric · 2 mods · 1 resource pack · 1 shader pack'
check "note: mod own-tool.jar was added by hand"
check "note: not kept, because they were only installed for other mods (they are found again for each new profile): Fab Lib"
run template show my-fabric
check "Fast and shiny"
check "Mod loader: Fabric"
check "Fast Mod .*modrinth:fastmod"
check "Iris Shaders"
lacks "Fab Lib"
check "Pixel Pack .*(on)"
check "Sky Shader .*(in use)"
check "Memory: 3072 MiB"
run template list
check "My Fabric .*my-fabric"

echo "== templates are edited"
run template add "My Fabric" cloth-config
check "Added Cloth Config (Modrinth)"
run template add "My Fabric" cloth-config
check "Cloth Config is already in the template"
fails template add "My Fabric" no-such-mod
fails template remove "My Fabric" "Sky Shader"
check 'has no mod "Sky Shader"'
run template edit "My Fabric" --memory 4096 --jvm-arg=-XX:+UseZGC
check "Updated template"
fails template edit "My Fabric"
check "nothing to change"
run template new Bare
check "Vanilla"
fails template add Bare fastmod
check "has no mod loader"
run template add Bare --kind resource-pack pixel-pack --on
run template delete Bare
check 'Deleted template "Bare"'

echo "== versions that cannot work are refused before anything is looked up"
fails profile create NoFabric 1.21.5 --template "My Fabric"
check "Fabric does not support Minecraft 1.21.5"
check "nothing was saved"
absent nofabric

echo "== an older Minecraft gets the versions that fit, the rest is named"
run profile create Old 1.20.1 --template "My Fabric" --dry-run
check "Profile \"Old\" from template \"My Fabric\" for Minecraft 1.20.1 with Fabric"
check "mod  *Fast Mod 0.9"
check "Iris Shaders: no version for Minecraft 1.20.1 with Fabric; left out"
check "Cloth Config: no version"
check "Pixel Pack: no version"
check "dependency  *Fab Lib 0.9 (required by Fast Mod)"
check "4 of the template's mods and packs have no version"
absent old
run profile create Old 1.20.1 --template "My Fabric"
check 'Created profile "Old" (id old) from template "My Fabric"'
check "Installed 2 mods and 0 packs"
exists old/mods/fastmod-0.9.jar
exists old/mods/fablib-0.9.jar
absent old/mods/iris-1.8.0.jar
run profile show Old
check "4096"
check "UseZGC"
run mod list --profile Old
check "Fast Mod"

echo "== the version the template was made for gets everything, packs switched on"
run profile create New 1.21.1 --template "My Fabric" --group "From templates" --select
check "Installed 4 mods and 2 packs (2 switched on)"
exists new/mods/fastmod-2.0.jar
exists new/mods/fablib-1.0.jar
exists new/mods/iris-1.8.0.jar
exists new/mods/cloth-config-15.0.140.jar
absent new/mods/own-tool.jar
exists "new/resourcepacks/Pixel Pack 2.0.zip"
exists new/shaderpacks/Sky_v1.zip
contains new/options.txt "file/Pixel Pack 2.0.zip"
contains new/config/iris.properties "shaderPack=Sky_v1.zip"
run profile list
check "From templates:"
check "\\* New"

echo "== a newer Minecraft with only the resource pack"
run profile create Newest 1.21.4 --template "My Fabric"
check "Pixel Pack 3.0"
check "Installed 0 mods and 1 packs (1 switched on)"
exists "newest/resourcepacks/Pixel Pack 3.0.zip"

echo "== a template holds modpacks, and a profile made from it gets them"
run profile create "With pack" 1.21.1 --loader fabric
run modpack add modrinth:mr-pack --profile with-pack
run mod add modrinth:cloth-config --profile with-pack
run mod off "Fast Mod" --profile with-pack
run template new "Pack and more" --from with-pack
check "1 modpack · 1 mod"
run template show pack-and-more
check "MR Pack .* modrinth:mr-pack"
if grep -q "Fast Mod" <<<"$out"; then
    echo "FAILED: a mod of the modpack is listed by itself" >&2
    exit 1
fi
run profile create "From pack" 1.21.1 --template "Pack and more"
check "Installed 1 modpack(s)"
run modpack status --profile from-pack
check "MR Pack 1.0 in From pack"
check "1 of them off"
run profile create "Too old" 1.20.1 --template "Pack and more" --dry-run
check "MR Pack: no version for Minecraft 1.20.1 with Fabric; left out"

echo "== deleting a template leaves its profiles alone"
run template delete my-fabric
run profile list
check "New"
fails template show my-fabric

echo "OK"
