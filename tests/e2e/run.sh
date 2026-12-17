#!/usr/bin/env bash
# End-to-end test of the launch path against a local fake mirror.
#
# It compiles a tiny stand-in for the game (a `net.minecraft.client.main.Main`
# that prints what it received), serves a fake manifest / version JSON /
# libraries / natives / assets / Java runtime over HTTP on 127.0.0.1, then
# runs `mcl launch` against it and checks the game's output.
#
# Requirements: Linux x86_64, a JDK (javac, jar, java), python3, cargo.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
work="$(mktemp -d)"
port="${MCL_E2E_PORT:-8765}"
base="http://127.0.0.1:$port"
server_pid=""
cleanup() {
    if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

echo "== building fake game in $work"
mkdir -p "$work/classes" "$work/jars" "$work/natives/META-INF" "$work/www"
javac -d "$work/classes" "$here/fake-game/com/example/Lib.java" "$here/fake-game/net/minecraft/client/main/Main.java"
(cd "$work/classes" && jar cf "$work/jars/lib.jar" com && jar cf "$work/jars/client.jar" net)
echo so > "$work/natives/libfake.so"
echo m > "$work/natives/META-INF/X.MF"
(cd "$work/natives" && jar cf "$work/jars/natives.jar" libfake.so META-INF)

echo "== generating mirror"
python3 -I "$here/make_mirror.py" "$(readlink -f "$(command -v java)")" "$work/www" "$base" "$work/jars"
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$work/www" >"$work/http.log" 2>&1 &
server_pid=$!
sleep 1

echo "== building mcl"
cargo build --quiet --manifest-path "$repo/Cargo.toml" -p mcl-cli
mcl="${CARGO_TARGET_DIR:-$repo/target}/debug/mcl"

export MCL_ROOT="$work/root"
export MCL_MANIFEST_URL="$base/manifest.json"
export MCL_ASSETS_URL="$base/resources/"
export MCL_RUNTIME_INDEX_URL="$base/runtime/all.json"

echo "== launching"
out="$("$mcl" launch latest-release --offline Steve --width 1280 --height 720 2>&1)"
echo "$out"

check() {
    if ! grep -q -- "$1" <<<"$out"; then
        echo "FAILED: expected output to contain: $1" >&2
        exit 1
    fi
}
check "FAKE-GAME started"
check "lib=library-on-classpath"
check "natives.present=true"
check "assetIndex.present=true"
check "--username Steve"
check "--width 1280 --height 720"
check "log4j=$work/root/assets/log_configs/client-1.12.xml"
check "Game exited with exit status: 0"

echo "== relaunching with the mirror offline"
kill "$server_pid"
server_pid=""
out="$("$mcl" launch e2e-1.0 --offline Alex 2>&1)"
check "using the cached version manifest"
check "--username Alex"
check "Game exited with exit status: 0"

echo "== OK"
