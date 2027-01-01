#!/usr/bin/env bash
# End-to-end test of the launch path against a local fake mirror.
#
# It compiles a tiny stand-in for the game (a `net.minecraft.client.main.Main`
# that prints what it received), serves a fake manifest / version JSON /
# libraries / natives / assets / Java runtime over HTTP on 127.0.0.1, then
# runs `ferrite launch` against it and checks the game's output.
#
# The game is played offline, which needs a signed-in owner of Minecraft
# (see owner.sh), so the test runs in a D-Bus session of its own with a
# throwaway keyring.
#
# Requirements: Linux x86_64, a JDK (javac, jar, java), python3, cargo,
# dbus-run-session, gnome-keyring-daemon, secret-tool (libsecret-tools).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool; do
        command -v "$tool" >/dev/null || { echo "run.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8765}"
base="http://127.0.0.1:$port"
server_pid=""
source "$here/owner.sh"
cleanup() {
    show_failure $?
    if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
    if [ -n "$keyring_pid" ]; then kill "$keyring_pid" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

# Builds the fake game and loaders, generates the mirror and serves it
# (sets server_pid).
source "$here/fake_mirror.sh"

ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"

export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"
export FERRITE_FABRIC_META_URL="$base/fabric/"
export FERRITE_NEOFORGE_MAVEN_URL="$base/neo-maven/"

start_keyring
sign_in_owner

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
# The game logs XML events; they are shown as plain lines.
check "^\[[0-9:]\{8\}\] \[Render thread/INFO\]: Setting user: Steve$"
check "^\[[0-9:]\{8\}\] \[Render thread/ERROR\]: FAKE-GAME two$"
check "^lines$"
check "^java.lang.Exception: <fake>$"
check "^	at a.B.c(B.java:1)$"
if grep -q "log4j:Event\|CDATA" <<<"$out"; then echo "FAILED: the log is shown as XML" >&2; exit 1; fi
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
# New profiles start in the sandbox on Linux, and only there.
if [ "$(uname -s)" = Linux ]; then
    check "Sandbox: files limited"
elif grep -q "Sandbox: " <<<"$out"; then
    echo "FAILED: a new profile is sandboxed on $(uname -s)" >&2
    exit 1
fi
check "Game exited with exit status: 0"
out="$("$ferrite" profile show e2e-fabric 2>&1)"
if grep -q "Last played  never" <<<"$out"; then echo "FAILED: launch was not recorded" >&2; exit 1; fi

echo "== the memory of a profile, and the default for those without"
"$ferrite" profile defaults --memory 700 >/dev/null
memory() { "$ferrite" profile launch --offline Steve --dry-run 2>/dev/null | grep -- "-Xm" | tr -d ' ' | tr '\n' ' '; }
[ "$(memory)" = "-Xmx512M " ] || { echo "FAILED: the profile's own memory is not used: $(memory)" >&2; exit 1; }
"$ferrite" profile edit e2e-fabric --memory default --min-memory 900 >/dev/null 2>&1
[ "$(memory)" = "-Xmx700M -Xms700M " ] || { echo "FAILED: the default memory is not used: $(memory)" >&2; exit 1; }
out="$("$ferrite" profile show e2e-fabric 2>&1)"
check "max 700 MiB (the default for all profiles)"
"$ferrite" profile defaults --memory default >/dev/null
[ "$(memory)" = "-Xms900M " ] || { echo "FAILED: Java does not decide: $(memory)" >&2; exit 1; }
"$ferrite" profile edit e2e-fabric --memory 512 --min-memory default >/dev/null 2>&1

echo "== the tab the desktop app opens a profile on, and the log at a start"
check "Opens on     the tab left last"
"$ferrite" profile edit e2e-fabric --open-tab mods >/dev/null 2>&1
out="$("$ferrite" profile show e2e-fabric 2>&1)"
check "Opens on     mods"
if out="$("$ferrite" profile edit e2e-fabric --open-tab console 2>&1)"; then echo "FAILED: an unknown tab was saved" >&2; exit 1; fi
check "unknown tab \"console\""
"$ferrite" profile edit e2e-fabric --open-tab last >/dev/null 2>&1
out="$("$ferrite" profile show e2e-fabric --json 2>&1)"
if grep -q "open_tab" <<<"$out"; then echo "$out"; echo "FAILED: the tab was not reset" >&2; exit 1; fi
"$ferrite" profile edit e2e-fabric --no-log-on-play >/dev/null 2>&1
out="$("$ferrite" profile show e2e-fabric 2>&1)"
check "On play      stays on the tab"
"$ferrite" profile edit e2e-fabric --log-on-play >/dev/null 2>&1
out="$("$ferrite" profile show e2e-fabric 2>&1)"
check "On play      goes to the log"

echo "== damaged game files, with and without comparing checksums"
check "Game files   checksums compared at each launch"
library="$work/root/libraries/com/example/lib/1.0/lib-1.0.jar"
good="$(sha256sum "$library")"
# Changes the time of the jar's first entry: the size stays, and Java still
# reads the jar.
damage() {
    python3 -I - "$1" <<'PY'
import sys
with open(sys.argv[1], "r+b") as f:
    f.seek(10)
    time = f.read(2)
    f.seek(10)
    f.write(bytes(b ^ 1 for b in time))
PY
}
damage "$library"
"$ferrite" profile edit e2e-fabric --no-verify-files >/dev/null 2>&1
out="$("$ferrite" profile show e2e-fabric 2>&1)"
check "Game files   checksums not compared at a launch"
out="$("$ferrite" profile launch --offline Steve 2>&1)"
check "FAKE-GAME started"
[ "$(sha256sum "$library")" != "$good" ] || { echo "FAILED: the file was verified" >&2; exit 1; }
"$ferrite" profile install e2e-fabric >/dev/null 2>&1
[ "$(sha256sum "$library")" = "$good" ] || { echo "FAILED: installing did not repair the file" >&2; exit 1; }
rm "$library"
out="$("$ferrite" profile launch --offline Steve 2>&1)"
check "FAKE-GAME started"
[ "$(sha256sum "$library")" = "$good" ] || { echo "FAILED: a missing file was not downloaded" >&2; exit 1; }
damage "$library"
"$ferrite" profile edit e2e-fabric --verify-files >/dev/null 2>&1
out="$("$ferrite" profile launch --offline Steve 2>&1)"
check "FAKE-GAME started"
[ "$(sha256sum "$library")" = "$good" ] || { echo "FAILED: the damaged file was not replaced" >&2; exit 1; }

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
[ -f "$work/root/instances/e2e-fabric/.ferrite/dependency-overrides.json" ] || { echo "FAILED: no state file" >&2; exit 1; }
[ "$(sha256sum "$pmods/strict.jar")" = "$jar_sum" ] || { echo "FAILED: the mod jar changed" >&2; exit 1; }
"$ferrite" mod override remove strict_mod:missing_lib --profile e2e-fabric
out="$("$ferrite" profile launch --offline Steve --skip-mod-check 2>&1)"
echo "$out"
check "FAKE-GAME started"
if grep -q "missing_lib" "$overrides_file"; then cat "$overrides_file"; echo "FAILED: override was not removed" >&2; exit 1; fi
if [ -e "$work/root/instances/e2e-fabric/.ferrite/dependency-overrides.json" ]; then echo "FAILED: state file left" >&2; exit 1; fi
rm -r "$pmods" "$work/root/instances/e2e-fabric/config"

echo "== launching sandboxed profiles"
echo "do not read" > "$work/secret.txt"
export FERRITE_E2E_SECRET=leaked
# A library folder of the Nix package is given to the game only when the
# system lacks a library in it that the game opens.
mkdir "$work/game-libs"
touch "$work/game-libs/libpipewire-0.3.so.0"
export FERRITE_GAME_LIBRARY_PATH="$work/game-libs" LD_LIBRARY_PATH="$work/inherited"
if ldconfig -p 2>/dev/null | grep -q "libpipewire-0\.3\.so\.0 "; then
    game_libs="env.LD_LIBRARY_PATH=$work/inherited$"
else
    game_libs="env.LD_LIBRARY_PATH=$work/game-libs:$work/inherited$"
fi
probe_args=(--jvm-arg "-Dferrite.probe.secret=$work/secret.txt" --jvm-arg "-Dferrite.probe.outside=$work/outside.txt"
    --jvm-arg "-Dferrite.probe.libs=$work/root/libraries" --jvm-arg "-Dferrite.probe.port=$port"
    --jvm-arg "-Dferrite.probe.bus=$DBUS_SESSION_BUS_ADDRESS" --jvm-arg "-Dferrite.probe.secretName=$owner_uuid/access-token")
for level in off filesystem strict; do
    "$ferrite" profile create "Sandbox $level" e2e-1.0 --sandbox "$level" "${probe_args[@]}" >/dev/null
    out="$("$ferrite" profile launch "sandbox-$level" --offline Steve 2>&1)"
    echo "$out"
    check "FAKE-GAME started"
    check "probe.gameWrite=ok"
    check "probe.tmpWrite=ok"
    check "$game_libs"
    check "Game exited with exit status: 0"
    if [ "$level" = off ]; then
        check "probe.secretRead=ok"
        check "probe.librariesWrite=ok"
        check "probe.env.secret=leaked"
        check "probe.tcp=ok"
        check "probe.keychain=ok"
        rm -f "$work/outside.txt" "$work/root/libraries/planted.jar"
        continue
    fi
    check "Sandbox: "
    check "probe.secretRead=denied"
    check "probe.outsideWrite=denied"
    check "probe.librariesWrite=denied"
    check "probe.librariesRead=true"
    check "probe.env.secret=null"
    check "probe.keychain=denied"
    check "probe.tmpdir=$work/root/instances/sandbox-$level/.ferrite/sandbox/tmp"
    if [ "$level" = strict ]; then check "probe.tcp=denied"; else check "probe.tcp=ok"; fi
    # What the sandbox refused is said, once each.
    check "Sandbox: refused writing $work/outside.txt"
    if [ "$(grep -c "Sandbox: refused writing $work/outside.txt" <<<"$out")" != 1 ]; then
        echo "FAILED: a refusal was said more than once" >&2
        exit 1
    fi
done
unset FERRITE_E2E_SECRET FERRITE_GAME_LIBRARY_PATH LD_LIBRARY_PATH

echo "== a sandboxed game uses the folders chosen for it, and only as chosen"
mkdir -p "$work/schematics" "$work/screenshots"
echo "a schematic" >"$work/schematics/house.txt"
folder_args=(--jvm-arg "-Dferrite.probe.secret=$work/schematics/house.txt"
    --jvm-arg "-Dferrite.probe.outside=$work/screenshots/shot.txt"
    --jvm-arg "-Dferrite.probe.libs=$work/root/libraries" --jvm-arg "-Dferrite.probe.port=$port"
    --jvm-arg "-Dferrite.probe.bus=$DBUS_SESSION_BUS_ADDRESS" --jvm-arg "-Dferrite.probe.secretName=$owner_uuid/access-token")
"$ferrite" profile create "Sandbox folders" e2e-1.0 --sandbox strict "${folder_args[@]}" \
    --sandbox-folder "$work/schematics" --sandbox-folder-rw "$work/screenshots" >/dev/null
out="$("$ferrite" profile show "Sandbox folders" 2>&1)"
check "$work/schematics (read), $work/screenshots (read and write)"
out="$("$ferrite" profile launch "Sandbox folders" --offline Steve 2>&1)"
echo "$out"
check "probe.secretRead=ok"
check "probe.outsideWrite=ok"
check "probe.librariesWrite=denied"
"$ferrite" profile edit "Sandbox folders" --sandbox-folder "$work/schematics" \
    --sandbox-folder "$work/screenshots" >/dev/null
rm "$work/screenshots/shot.txt"
out="$("$ferrite" profile launch "Sandbox folders" --offline Steve 2>&1)"
check "probe.secretRead=ok"
check "probe.outsideWrite=denied"
[ ! -e "$work/screenshots/shot.txt" ] || { echo "FAILED: a read-only folder was written" >&2; exit 1; }
for broad in "$work/root" "$work/root/instances/e2e-fabric" "$work" /; do
    if out="$("$ferrite" profile edit "Sandbox folders" --sandbox-folder "$broad" 2>&1)"; then
        echo "FAILED: $broad was given to the sandbox" >&2
        exit 1
    fi
    check "the sandbox cannot let the game use"
done
rm -r "$work/schematics"
out="$("$ferrite" profile launch "Sandbox folders" --offline Steve 2>&1)" && {
    echo "FAILED: the game started without a folder of its list" >&2
    exit 1
}
check "is not there"
"$ferrite" profile edit "Sandbox folders" --clear-sandbox-folders >/dev/null
out="$("$ferrite" profile show "Sandbox folders" 2>&1)"
check "Files  *only the game.s own; other programs are kept from it too"

echo "== what a sandboxed game changes in its mods folder is said and put back"
"$ferrite" profile create "Sandbox mods" e2e-1.0 --sandbox strict \
    --jvm-arg "-Dferrite.e2e.write=mods/a.jar,mods/planted.jar" >/dev/null
smods="$work/root/instances/sandbox-mods/mods"
mkdir -p "$smods"
echo "mod a" >"$smods/a.jar"
echo "mod b" >"$smods/b.jar.disabled"
out="$("$ferrite" profile launch "Sandbox mods" --offline Steve 2>&1)"
echo "$out"
check "the game changed its mods folder while it ran"
check "changed: a.jar"
check "added: planted.jar"
if grep -q "b.jar" <<<"$out"; then echo "FAILED: an unchanged mod was named" >&2; exit 1; fi
out="$("$ferrite" mod restore --profile "Sandbox mods" --check 2>&1)"
check "a.jar comes back as it was"
check "planted.jar is moved out"
[ -e "$smods/planted.jar" ] || { echo "FAILED: --check changed something" >&2; exit 1; }
out="$("$ferrite" mod restore --profile "Sandbox mods" 2>&1)"
check "are as they were when its game last started"
[ "$(cat "$smods/a.jar")" = "mod a" ] || { echo "FAILED: a.jar was not put back" >&2; exit 1; }
[ ! -e "$smods/planted.jar" ] || { echo "FAILED: planted.jar is still there" >&2; exit 1; }
ls "$work/root/mod-guard/taken-out/sandbox-mods"/*/planted.jar >/dev/null
# Without the sandbox, nothing is watched.
out="$("$ferrite" profile launch "Sandbox mods" --offline Steve --sandbox off 2>&1)"
if grep -q "changed its mods folder" <<<"$out"; then echo "FAILED: watched without the sandbox" >&2; exit 1; fi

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
check "^.ferrite/profile.json$"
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

echo "== changing the versions of a profile"
"$ferrite" profile create "E2E Change" e2e-1.0 --loader fabric >/dev/null
if out="$("$ferrite" profile edit "E2E Change" --version e2e-9.9 2>&1)"; then echo "$out"; echo "FAILED: an unknown version was saved" >&2; exit 1; fi
echo "$out"
check "error: Minecraft e2e-9.9 does not exist"
check "nothing was saved"
if out="$("$ferrite" profile edit "E2E Change" --loader-version 0.9.9 2>&1)"; then echo "$out"; echo "FAILED: an unknown loader version was saved" >&2; exit 1; fi
check "error: Fabric loader 0.9.9 is not available for Minecraft e2e-1.0"
if out="$("$ferrite" profile edit "E2E Change" --version e2e-2.0 2>&1)"; then echo "$out"; echo "FAILED: Fabric without support was saved" >&2; exit 1; fi
check "error: Fabric does not support Minecraft e2e-2.0"
out="$("$ferrite" profile show "E2E Change" 2>&1)"
check "Version      e2e-1.0"
out="$("$ferrite" profile edit "E2E Change" --version e2e-2.0 --loader none 2>&1)"
echo "$out"
check "Updated profile"
check "installed at the next launch, or now with \`ferrite profile install e2e-change\`"
out="$("$ferrite" profile install "E2E Change" 2>&1)"
echo "$out"
check "Installed e2e-2.0 for profile \"E2E Change\""
out="$("$ferrite" profile launch "E2E Change" --offline Steve 2>&1)"
check "--version e2e-2.0"
check "Game exited with exit status: 0"
"$ferrite" profile create "E2E Neo" e2e-1.0 --loader neoforge --loader-version 99.0.1 >/dev/null
out="$("$ferrite" profile edit "E2E Neo" --version e2e-2.0 --force 2>&1)"
echo "$out"
check "error: NeoForge has no version for Minecraft e2e-2.0"
check "NeoForge 99.0.1 was made for Minecraft e2e-1.0; the profile now uses the newest NeoForge for e2e-2.0."
out="$("$ferrite" profile show "E2E Neo" 2>&1)"
check "Loader       NeoForge (latest)"

echo "== a Java version for a profile"
sysmajor="$(java -XshowSettings:properties -version 2>&1 | sed -n 's/^ *java.specification.version = //p')"
out="$("$ferrite" profile edit "E2E Change" --java "$sysmajor" 2>&1)"
echo "$out"
check "warning: this version needs Java 99; the profile is set to Java $sysmajor"
out="$("$ferrite" profile show "E2E Change" 2>&1)"
check "Java         Java $sysmajor"
out="$("$ferrite" profile launch "E2E Change" --offline Steve 2>&1)"
echo "$out"
check "java.version=$sysmajor"
check "Game exited with exit status: 0"
"$ferrite" profile edit "E2E Change" --java 98 >/dev/null 2>&1
if out="$("$ferrite" profile launch "E2E Change" --offline Steve 2>&1)"; then echo "$out"; echo "FAILED: started without Java 98" >&2; exit 1; fi
echo "$out"
check "Mojang publishes no Java 98 runtime for linux"
"$ferrite" profile edit "E2E Change" --java auto >/dev/null 2>&1

echo "== library overrides"
"$ferrite" profile create "E2E Libs" e2e-1.0 >/dev/null
"$ferrite" profile install "E2E Libs" >/dev/null 2>&1
out="$("$ferrite" profile library list --profile "E2E Libs" 2>&1)"
check "Libraries of E2E Libs (e2e-1.0):"
check "^  com.example:lib:1.0$"
check "No library overrides."
out="$("$ferrite" profile library set com.example:lib 2.0 --profile "E2E Libs" 2>&1)"
echo "$out"
check "E2E Libs: com.example:lib -> 2.0"
"$ferrite" profile library add com.example:extra:1.0 --repo "$base/maven/" --profile "E2E Libs" >/dev/null 2>&1
"$ferrite" profile library remove com.example:natives --profile "E2E Libs" >/dev/null 2>&1
out="$("$ferrite" profile library list --profile "E2E Libs" 2>&1)"
echo "$out"
check "^\* com.example:lib:2.0$"
check "^\* com.example:extra:1.0$"
check "com.example:natives 1.0 removed"
if grep -q "com.example:natives:1.0" <<<"$out"; then echo "FAILED: removed library listed" >&2; exit 1; fi
out="$("$ferrite" profile launch "E2E Libs" --offline Steve 2>&1)" || { echo "$out"; echo "FAILED: launch failed" >&2; exit 1; }
echo "$out"
check "Library overrides:"
check "com.example:lib 1.0 -> 2.0"
check "warning: no checksum for com/example/extra/1.0/extra-1.0.jar"
check "lib=library-2"
check "classpath=.*com/example/lib/2.0/lib-2.0.jar"
check "classpath=.*com/example/extra/1.0/extra-1.0.jar"
check "natives.present=false"
check "Game exited with exit status: 0"
if grep -q "classpath=.*lib-1.0.jar" <<<"$out"; then echo "FAILED: the old library is still used" >&2; exit 1; fi
out="$("$ferrite" profile library set com.example:lib 9.9 --profile "E2E Libs" 2>&1)"
echo "$out"
check "warning: com.example:lib:9.9 cannot be downloaded from $base/maven/com/example/lib/9.9/lib-9.9.jar"
out="$("$ferrite" profile library set com.example:nothere 1.0 --profile "E2E Libs" 2>&1)"
check "does nothing: e2e-1.0 has no library com.example:nothere"
"$ferrite" profile library reset com.example:nothere --profile "E2E Libs" >/dev/null
out="$("$ferrite" profile library set com.example:lib --file "$work/jars/lib2.jar" --profile "E2E Libs" 2>&1)"
echo "$out"
check "com.example:lib -> local file lib2.jar"
out="$("$ferrite" profile launch "E2E Libs" --offline Steve 2>&1)" || { echo "$out"; echo "FAILED: launch failed" >&2; exit 1; }
check "lib=library-2"
check "classpath=.*ferrite-local/[0-9a-f]*/lib2.jar"
out="$("$ferrite" profile library reset --all --profile "E2E Libs" 2>&1)"
check "Dropped 3 library override(s)"
out="$("$ferrite" profile launch "E2E Libs" --offline Steve 2>&1)" || { echo "$out"; echo "FAILED: launch failed" >&2; exit 1; }
check "lib=library-on-classpath"
check "natives.present=true"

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

only_own_folder "$work/root/instances"/*
echo "== OK"
