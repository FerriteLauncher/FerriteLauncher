#!/usr/bin/env bash
# End-to-end test of the launch path against a local fake mirror.
#
# It compiles a tiny stand-in for the game (a `net.minecraft.client.main.Main`
# that prints what it received), serves a fake manifest / version JSON /
# libraries / natives / assets / Java runtime over HTTP on 127.0.0.1, then
# runs `ferrite launch` against it and checks the game's output.
#
# Requirements: Linux x86_64, a JDK (javac, jar, java), python3, cargo.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8765}"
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

echo "== building fake mod loaders"
mkdir -p "$work/loader-classes" "$work/patcher-classes"
javac -cp "$work/classes" -d "$work/loader-classes" \
    "$here/fake-loaders/fabric/net/fabricmc/loader/impl/launch/knot/KnotClient.java" \
    "$here/fake-loaders/neoforge/cpw/mods/bootstraplauncher/BootstrapLauncher.java"
javac -d "$work/patcher-classes" "$here"/fake-loaders/patcher/com/example/patcher/*.java
(cd "$work/loader-classes" && jar cf "$work/jars/fabric-loader.jar" net/fabricmc && jar cf "$work/jars/neoforge-universal.jar" cpw)
(cd "$work/patcher-classes" && jar cfe "$work/jars/patcher.jar" com.example.patcher.Patcher com/example/patcher/Patcher.class \
    && jar cf "$work/jars/patch-dep.jar" com/example/patcher/Dep.class)

echo "== generating mirror"
python3 -I "$here/make_mirror.py" "$(readlink -f "$(command -v java)")" "$work/www" "$base" "$work/jars"
python3 -I "$here/make_loaders.py" "$work/www" "$base" "$work/jars"
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$work/www" >"$work/http.log" 2>&1 &
server_pid=$!
sleep 1

echo "== building ferrite"
cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
ferrite="${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite"

export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"
export FERRITE_FABRIC_META_URL="$base/fabric/"
export FERRITE_NEOFORGE_MAVEN_URL="$base/neo-maven/"

echo "== launching"
out="$("$ferrite" launch latest-release --offline Steve --width 1280 --height 720 2>&1)"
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

echo "== launching with Fabric"
out="$("$ferrite" launch e2e-1.0 --loader fabric --offline Steve 2>&1)"
echo "$out"
check "Installing Fabric 0.1.0 for Minecraft e2e-1.0"
check "FAKE-FABRIC started, mcEmu=net.minecraft.client.main.Main"
check "FAKE-GAME started"
check "--version fabric-loader-0.1.0-e2e-1.0"
check "lib=library-on-classpath"
check "Game exited with exit status: 0"

echo "== launching with NeoForge"
out="$("$ferrite" launch e2e-1.0 --loader neoforge --loader-version 99.0.1 --offline Steve 2>&1)"
echo "$out"
check "Installing NeoForge 99.0.1 for Minecraft e2e-1.0"
check "extracted 2 file(s) bundled in the installer"
check "installer step 1/1: com.example.patcher.Patcher"
check "FAKE-NEOFORGE started"
check "patched.present=true"
check "vanilla.jar.ignored=true"
check "launchTarget=forgeclient"
check "FAKE-GAME started"
check "--version neoforge-99.0.1"
check "Game exited with exit status: 0"
if grep -q -- "--fail" "$work/http.log"; then echo "FAILED: server-only step ran" >&2; exit 1; fi

echo "== launching a profile"
"$ferrite" profile create "E2E Fabric" e2e-1.0 --loader fabric --loader-version 0.1.0 \
    --resolution 800x600 --memory 512 --jvm-arg -Dferrite.e2e=profile --game-arg --e2eFlag --game-arg on
out="$("$ferrite" profile list 2>&1)"
check "\* E2E Fabric"
out="$("$ferrite" profile launch --offline Steve 2>&1)"
echo "$out"
check "Profile \"E2E Fabric\": e2e-1.0 Fabric 0.1.0"
check "FAKE-FABRIC started"
check "FAKE-GAME started"
check "--version fabric-loader-0.1.0-e2e-1.0"
check "--gameDir $work/root/instances/e2e-fabric"
check "cwd=$work/root/instances/e2e-fabric"
check "--width 800 --height 600"
check "--e2eFlag on"
check "prop.ferrite.e2e=profile"
check "Game exited with exit status: 0"
out="$("$ferrite" profile show e2e-fabric 2>&1)"
if grep -q "Last played  never" <<<"$out"; then echo "FAILED: launch was not recorded" >&2; exit 1; fi

echo "== the mods are checked before a profile launch"
pmods="$work/root/instances/e2e-fabric/mods"
mkdir -p "$pmods"
modjar() {
    python3 -I - "$pmods/$1" "$2" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("fabric.mod.json", sys.argv[2])
PY
}
modjar needs-new-loader.jar '{"schemaVersion": 1, "id": "needs_new_loader", "version": "1.0", "depends": {"fabricloader": ">=0.2.0"}}'
if out="$("$ferrite" profile launch --offline Steve 2>&1)"; then echo "$out"; echo "FAILED: launch should stop on mod errors" >&2; exit 1; fi
echo "$out"
check "requires fabricloader >=0.2.0, but Fabric Loader 0.1.0 is installed"
check "the game was not started"
if grep -q "FAKE-GAME started" <<<"$out"; then echo "FAILED: the game started" >&2; exit 1; fi
out="$("$ferrite" profile launch --offline Steve --skip-mod-check 2>&1)"
echo "$out"
check "FAKE-GAME started"
"$ferrite" profile edit e2e-fabric --mod-check warn
out="$("$ferrite" profile launch --offline Steve 2>&1)"
echo "$out"
check "requires fabricloader >=0.2.0"
check "FAKE-GAME started"
"$ferrite" profile edit e2e-fabric --mod-check strict
modjar needs-new-loader.jar '{"schemaVersion": 1, "id": "needs_new_loader", "version": "1.0", "depends": {"fabricloader": ">=0.1.0"}, "recommends": {"not_here": "*"}}'
out="$("$ferrite" profile launch --offline Steve 2>&1)"
echo "$out"
check "recommends not_here, which is not installed"
check "FAKE-GAME started"

echo "== dependency overrides"
modjar strict.jar '{"schemaVersion": 1, "id": "strict_mod", "version": "1.0", "depends": {"fabricloader": ">=0.1.0", "missing_lib": "*"}}'
jar_sum="$(sha256sum "$pmods/strict.jar")"
if out="$("$ferrite" profile launch --offline Steve 2>&1)"; then echo "$out"; echo "FAILED: launch should stop on the missing dependency" >&2; exit 1; fi
check "requires missing_lib, which is not installed"
"$ferrite" mod override add strict_mod:missing_lib --profile e2e-fabric
out="$("$ferrite" mod check --profile e2e-fabric 2>&1)"
echo "$out"
check "strict_mod:missing_lib"
check "dropped 1 relation (strict.jar)"
out="$("$ferrite" profile launch --offline Steve 2>&1)"
echo "$out"
check "Dependency overrides: strict_mod:missing_lib"
check "Fabric Loader 0.1.0 reads dependency overrides only from version 0.12.12"
check "FAKE-GAME started"
overrides_file="$work/root/instances/e2e-fabric/config/fabric_loader_dependencies.json"
head -c 30 "$overrides_file" | grep -q '"version": 1' || { echo "FAILED: version is not the first key" >&2; exit 1; }
grep -q '"missing_lib": "\*"' "$overrides_file" || { cat "$overrides_file"; echo "FAILED: override not written" >&2; exit 1; }
[ -f "$work/root/instances/e2e-fabric/ferrite-dependency-overrides.json" ] || { echo "FAILED: no state file" >&2; exit 1; }
[ "$(sha256sum "$pmods/strict.jar")" = "$jar_sum" ] || { echo "FAILED: the mod jar changed" >&2; exit 1; }
"$ferrite" mod override remove strict_mod:missing_lib --profile e2e-fabric
out="$("$ferrite" profile launch --offline Steve --skip-mod-check 2>&1)"
echo "$out"
check "FAKE-GAME started"
if grep -q "missing_lib" "$overrides_file"; then cat "$overrides_file"; echo "FAILED: override was not removed" >&2; exit 1; fi
if [ -e "$work/root/instances/e2e-fabric/ferrite-dependency-overrides.json" ]; then echo "FAILED: state file left" >&2; exit 1; fi
rm -r "$pmods" "$work/root/instances/e2e-fabric/config"

echo "== launching sandboxed profiles"
echo "do not read" > "$work/secret.txt"
export FERRITE_E2E_SECRET=leaked
probe_args=(--jvm-arg "-Dferrite.probe.secret=$work/secret.txt" --jvm-arg "-Dferrite.probe.outside=$work/outside.txt"
    --jvm-arg "-Dferrite.probe.libs=$work/root/libraries" --jvm-arg "-Dferrite.probe.port=$port")
for level in off filesystem strict; do
    "$ferrite" profile create "Sandbox $level" e2e-1.0 --sandbox "$level" "${probe_args[@]}" >/dev/null
    out="$("$ferrite" profile launch "sandbox-$level" --offline Steve 2>&1)"
    echo "$out"
    check "FAKE-GAME started"
    check "probe.gameWrite=ok"
    check "probe.tmpWrite=ok"
    check "Game exited with exit status: 0"
    if [ "$level" = off ]; then
        check "probe.secretRead=ok"
        check "probe.librariesWrite=ok"
        check "probe.env.secret=leaked"
        check "probe.tcp=ok"
        rm -f "$work/outside.txt" "$work/root/libraries/planted.jar"
        continue
    fi
    check "Sandbox: "
    check "probe.secretRead=denied"
    check "probe.outsideWrite=denied"
    check "probe.librariesWrite=denied"
    check "probe.librariesRead=true"
    check "probe.env.secret=null"
    check "probe.tmpdir=$work/root/instances/sandbox-$level/.ferrite-sandbox/tmp"
    if [ "$level" = strict ]; then check "probe.tcp=denied"; else check "probe.tcp=ok"; fi
done
unset FERRITE_E2E_SECRET

echo "== git history of a profile"
git init -q --bare "$work/history.git"
"$ferrite" profile create "E2E Git" e2e-1.0 --jvm-arg "-Dferrite.e2e.write=saves/World/level.dat,logs/latest.log" >/dev/null
gdir="$work/root/instances/e2e-git"
mkdir -p "$gdir/mods"
echo jar > "$gdir/mods/a.jar"
out="$("$ferrite" profile git enable "E2E Git" --remote "$work/history.git" --push 2>&1)"
echo "$out"
check 'Committed [0-9a-f]* "Start history of E2E Git"'
check "Pushes to origin ($work/history.git) after each commit"
if [ -e "$gdir/.git" ]; then echo "FAILED: the git directory is inside the game directory" >&2; exit 1; fi
echo "fov:90" > "$gdir/options.txt"
out="$("$ferrite" profile launch "E2E Git" --offline Steve 2>&1)"
echo "$out"
check 'History: committed [0-9a-f]* "Before launching E2E Git (e2e-1.0, Vanilla)"'
check "FAKE-GAME started"
check 'History: committed [0-9a-f]* "After E2E Git exited (exit code 0)"'
check "History: pushed to origin"
out="$(git --git-dir="$work/history.git" log --format=%s main)"
echo "$out"
check "^After E2E Git exited (exit code 0)$"
check "^Before launching E2E Git (e2e-1.0, Vanilla)$"
check "^Start history of E2E Git$"
out="$(git --git-dir="$work/history.git" ls-tree -r --name-only main)"
echo "$out"
check "^saves/World/level.dat$"
check "^options.txt$"
check "^mods/a.jar$"
check "^ferrite-profile.json$"
check "^.gitignore$"
if grep -q "^logs/" <<<"$out"; then echo "FAILED: logs were committed" >&2; exit 1; fi
out="$("$ferrite" profile launch "E2E Git" --offline Steve 2>&1)"
if [ "$(grep -c "History: nothing changed" <<<"$out")" != 2 ]; then echo "$out"; echo "FAILED: an unchanged session made a commit" >&2; exit 1; fi
out="$("$ferrite" profile git run "--profile=E2E Git" -- rev-list --count HEAD 2>&1)"
check "^3$"
"$ferrite" profile git enable "E2E Git" --remote "$work/no-such-remote.git" >/dev/null
echo "fov:100" > "$gdir/options.txt"
out="$("$ferrite" profile launch "E2E Git" --offline Steve 2>&1)"
echo "$out"
check "warning: git history: could not push"
check "FAKE-GAME started"
check "Game exited with exit status: 0"

echo "== relaunching with the mirror offline"
kill "$server_pid"
server_pid=""
out="$("$ferrite" launch e2e-1.0 --offline Alex 2>&1)"
check "using the cached version manifest"
check "--username Alex"
check "Game exited with exit status: 0"
out="$("$ferrite" launch e2e-1.0 --loader fabric --offline Alex 2>&1)"
check "Fabric metadata unavailable, using the installed fabric-loader-0.1.0-e2e-1.0"
check "FAKE-FABRIC started"
check "Game exited with exit status: 0"
out="$("$ferrite" launch e2e-1.0 --loader neoforge --offline Alex 2>&1)"
echo "$out"
check "NeoForge version list unavailable, using 99.0.1"
check "already installed"
check "FAKE-NEOFORGE started"
check "Game exited with exit status: 0"
out="$("$ferrite" profile launch "e2e fabric" --offline Alex 2>&1)"
check "FAKE-FABRIC started"
check "--username Alex"
check "Game exited with exit status: 0"

echo "== OK"
