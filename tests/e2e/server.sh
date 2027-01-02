#!/usr/bin/env bash
# End-to-end test of `ferrite server`: a vanilla, a Fabric and a NeoForge
# profile get a server each, against fake_mod_api.py (Mojang's version
# list, Fabric metadata, the NeoForge repository, Modrinth) and fake
# server jars built from fake-server/ with the system JDK. The fake
# server stops at the EULA like the real one; the test agrees for its
# own fake servers only.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
# A sandboxed game may use the folder for temporary files on macOS.
private="$work"
if [ "$(uname)" = Darwin ]; then private="$(mktemp -d "$HOME/ferrite-e2e.XXXXXX")"; fi
port="${FERRITE_E2E_SERVER_PORT:-8774}"
base="http://127.0.0.1:$port"
server_pid=""
cleanup() {
    show_failure $?
    if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
    rm -rf "$work" "$private"
}
trap cleanup EXIT

echo "== building the fake server jars"
files="$work/server-files"
classes="$work/classes"
mkdir -p "$files" "$classes"
javac -d "$classes" $(find "$here/fake-server" -name '*.java')
( cd "$classes" && jar --create --file "$files/server.jar" --main-class FakeServer FakeServer.class )
( cd "$classes" && jar --create --file "$files/fabric-loader.jar" net )
( cd "$classes" && jar --create --file "$files/neoforge-installer.jar" --main-class FakeNeoForgeInstaller \
    FakeNeoForgeInstaller.class FakeServer.class )

FERRITE_E2E_SERVER_FILES="$files" python3 -I "$here/fake_mod_api.py" "$port" >"$work/http.log" 2>&1 &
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
export FERRITE_NEOFORGE_MAVEN_URL="$base/neo/"
unset FERRITE_CURSEFORGE_API_KEY
servers="$work/root/servers"

out=""
run() { out="$("$ferrite" "$@" 2>&1)"; echo "$out"; }
feed() {
    local input="$1"
    shift
    if ! out="$(printf '%b' "$input" | "$ferrite" "$@" 2>&1)"; then
        echo "$out"
        echo "FAILED: 'ferrite $*' failed" >&2
        exit 1
    fi
    echo "$out"
}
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
exists() { [ -e "$servers/$1" ] || { echo "FAILED: $servers/$1 missing" >&2; exit 1; }; }
absent() { [ ! -e "$servers/$1" ] || { echo "FAILED: $servers/$1 should not exist" >&2; exit 1; }; }
contains() { grep -qF -- "$2" "$servers/$1" || { echo "FAILED: $servers/$1 lacks $2" >&2; cat "$servers/$1" >&2; exit 1; }; }

echo "== a vanilla profile's server waits for the EULA"
run profile create Vanilla 1.21.1
fails server start --profile vanilla
check "profile Vanilla has no server"
run server create --profile vanilla --memory 512
check "Profile Vanilla has a server now"
fails server start --profile vanilla
check "only starts once you agree to the Minecraft EULA"
check "https://aka.ms/MinecraftEULA"
absent vanilla/server.jar
absent vanilla/eula.txt
run server eula --profile vanilla
check "Read it at https://aka.ms/MinecraftEULA"
run server show --profile vanilla
check "EULA: not agreed yet"
check "Installed: not yet"

echo "== after agreeing, it installs, starts and takes console commands"
run server eula --profile vanilla --agree
check "Recorded that you agree to the Minecraft EULA"
contains vanilla/eula.txt "eula=true"
feed 'list\nstop\n' server start --profile vanilla
check "Downloading the server files"
check "Started the server (Minecraft 1.21.1"
check "Starting minecraft server version fake (args: nogui)"
check "There are 0 of a max of 20 players online"
check "Stopping the server"
check "The server stopped."
exists vanilla/server.jar
exists vanilla/.ferrite/server.json
contains vanilla/server.properties "server-port=25565"
run server set --profile vanilla --port 25570 --motd "Yuko's server" --memory 1024
check "Saved the server settings"
contains vanilla/server.properties "server-port=25570"
contains vanilla/server.properties "motd=Yuko's server"
contains vanilla/server.properties "#Minecraft server properties"
run server show --profile vanilla
check "Installed: Minecraft 1.21.1"
check "EULA: you agreed"
check "Port: 25570"
check "Memory: 1024 MiB"

echo "== a Fabric profile's server shares the mods that work on servers"
run profile create Fab 1.21.1 --loader fabric --select
run mod add fastmod zoomy
# A jar put in by hand that names no loader: nobody says where it runs.
python3 -I -c 'import sys, zipfile; zipfile.ZipFile(sys.argv[1], "w").writestr("tool.txt", "built by hand")' \
    "$work/root/instances/fab/mods/own-tool.jar"
run server create
run server mod list
check "Profile mods (3 of 4 on the server)"
check "\[off\] Zoomy .*client only, says its source"
check "\[on \] Fast Mod"
check "\[on \] Fab Lib"
check "\[on \] own-tool.jar .*nobody says"

echo "== leaving a needed mod out is shown, and it can be put back"
run server mod leave-out "Fab Lib"
check "Fab Lib stays off the server"
run server mod list
check "\[off\] Fab Lib"
check "needs Fab Lib, which the server leaves out"
run server mod share fablib
check "Fab Lib goes onto the server"
run server mod share zoomy
check "Zoomy goes onto the server"
run server mod list
check "\[on \] Zoomy"
run server mod leave-out zoomy
run server mod list
check "\[off\] Zoomy"
lacks "needs Fab Lib"

echo "== mods for the server alone, with their dependencies"
run server mod add server-tools
check "Add Server Tools"
check "Add Fabric API .*(required by Server Tools)"
check "2 mod(s) added to the server of Fab"
run server mod list
check "Mods of the server alone (2):"
[ ! -e "$work/root/instances/fab/mods/server-tools-1.0.jar" ] || { echo "FAILED: the client got a server-only mod" >&2; exit 1; }

echo "== the Fabric server gets the shared and its own mods"
run server eula --agree
feed 'stop\n' server start
check "Picking the mod loader version"
check "Mods: 3 copied from the profile, 0 taken out"
check "Fabric (fake): loading the game from .*servers/fab/server.jar"
check "Mods: fablib-1.0.jar, fabric-api-0.116.7.jar, fastmod-2.0.jar, own-tool.jar, server-tools-1.0.jar"
lacks "zoomy"
check "The server stopped."
exists fab/mods/fastmod-2.0.jar
absent fab/mods/zoomy-1.0.jar
contains fab/.ferrite/server.json '"kind": "classpath"'

echo "== a mod project that changed is built before the server starts"
project="$work/tool"
mkdir "$project"
git -C "$project" init -q
putjar() {
    python3 -I - "$project/made.jar" "$1" <<'PY'
import json, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as z:
    z.writestr("fabric.mod.json", json.dumps({"schemaVersion": 1, "id": "tool", "version": sys.argv[2]}))
PY
}
putjar 1.0
run mod project add "$project" --command "mkdir -p out && cp made.jar out/tool.jar" --jar out
echo 'out/' >"$project/.gitignore"
putjar 1.1
feed 'stop\n' server start
check "Building tool"
check "Built tool 1.1"
check "own-tool.jar, server-tools-1.0.jar, tool.jar"
cmp "$project/made.jar" "$servers/fab/mods/tool.jar"
feed 'stop\n' server start
lacks "Building tool"
echo "error here" >"$project/made.jar"
fails server start
check "tool was not built, so nothing was started"
feed 'stop\n' server start --no-build
lacks "Building tool"
run mod project remove tool
feed 'stop\n' server start
absent fab/mods/tool.jar

echo "== leaving a mod out takes the copy out of the server again"
run server mod leave-out "Fast Mod"
check "Server mods folder: 0 copied, 1 taken out"
absent fab/mods/fastmod-2.0.jar
exists fab/mods/server-tools-1.0.jar
exists fab/mods/own-tool.jar

echo "== the server's own mod is removed, the profile keeps its mods"
run server mod remove "Server Tools"
check "Removed Server Tools 1.0 from the server"
absent fab/mods/server-tools-1.0.jar
[ -e "$work/root/instances/fab/mods/fastmod-2.0.jar" ] || { echo "FAILED: the profile lost a mod" >&2; exit 1; }

echo "== a NeoForge profile's server runs its installer"
# Without the sandbox that new profiles have on Linux, to see what it changes.
run profile create Neo 1.21.1 --loader neoforge --loader-version 21.1.77 --sandbox-files off
run server create --profile neo
run server eula --profile neo --agree
feed 'stop\n' server start --profile neo
check "Downloading the NeoForge installer"
check "Running the NeoForge installer"
check "Started the server (Minecraft 1.21.1 with NeoForge 21.1.77"
check "Stopping the server"
exists neo/libraries/net/neoforged/neoforge/21.1.77/unix_args.txt
contains neo/.ferrite/server.json '"kind": "argsfile"'

echo "== the server keeps a git history of its own, apart from the profile's"
history="$work/root/repos/servers/vanilla.git"
remote="$work/server-history.git"
git init --quiet --bare "$remote"
run server show --profile vanilla
check "Git history: off"
run server git status vanilla
check "History  *off"
check "Server dir  *.*servers/vanilla"
check "Repository  *none yet"
fails server git enable Fab --push
check "has no URL; give one with --remote"
run server git enable vanilla --remote "$remote" --push
check "The server's git history is on for \"Vanilla\""
check "Committed .* \"Start history of the server of Vanilla\""
check "Pushes to origin"
[ -d "$history" ] || { echo "FAILED: no $history" >&2; exit 1; }
[ ! -e "$work/root/repos/vanilla.git" ] || { echo "FAILED: the profile got a history" >&2; exit 1; }
tracked="$(git --git-dir="$history" ls-tree -r --name-only HEAD)"
echo "$tracked"
for f in .gitignore eula.txt .ferrite/server.json .ferrite/server-setting.json server.properties; do
    grep -qx "$f" <<<"$tracked" || { echo "FAILED: $f is not in the server's history" >&2; exit 1; }
done
if grep -qE '^(server.jar|logs/)' <<<"$tracked"; then echo "FAILED: the history keeps server.jar or logs" >&2; exit 1; fi
run server show --profile vanilla
check "Git history: on, pushes to origin"
run server set --profile vanilla --motd "Kept in git"
feed 'stop\n' server start --profile vanilla
check "History: committed .* \"Before starting the server of Vanilla (1.21.1, Vanilla)\""
check "History: committed .* \"After the server of Vanilla stopped (exit code 0)\""
check "History: pushed to origin"
[ "$(git --git-dir="$history" rev-parse main)" = "$(git --git-dir="$remote" rev-parse main)" ] \
    || { echo "FAILED: the server's history was not pushed" >&2; exit 1; }
git --git-dir="$history" show main:world/level.dat | grep -qx 2 \
    || { echo "FAILED: the saved world is not in the history" >&2; exit 1; }
run server git status vanilla
check "Commits  *3, last"
check "Changes  *none since the last commit"
run server git run --profile vanilla -- log --format=%s
check "After the server of Vanilla stopped"
run server git commit vanilla
check "Nothing changed since the last commit"

echo "== the server of a sandboxed profile is in a sandbox"
echo "do not read" >"$private/secret.txt"
feed "probe $private/secret.txt\\nstop\\n" server start --profile neo
check "probe.secretRead=ok probe.listen=ok"
for profile in vanilla fab neo; do
    run profile edit "$profile" --sandbox-files on
    feed "probe $private/secret.txt\\nstop\\n" server start --profile "$profile"
    check "Sandbox: files limited"
    check "probe.secretRead=denied probe.listen=ok"
    check "The server stopped."
done
run profile edit fab --sandbox-network blocked
feed "probe $private/secret.txt\\nstop\\n" server start --profile fab
check "the setting for the network is about the game only"
check "probe.secretRead=denied probe.listen=ok"

echo "== the profile's own history is another repository"
run profile git enable vanilla
check "Git history is on for \"Vanilla\""
[ -d "$work/root/repos/vanilla.git" ] || { echo "FAILED: no profile history" >&2; exit 1; }
if git --git-dir="$work/root/repos/vanilla.git" ls-tree -r --name-only HEAD | grep -q server.properties; then
    echo "FAILED: the profile's history holds the server" >&2; exit 1
fi
run server git status vanilla
check "History  *on, pushes to origin"
run server git disable vanilla
check "The server's git history is off for \"Vanilla\"; the repository was kept"
run server show --profile vanilla
check "Git history: off"
run profile git status vanilla
check "History  *on"

echo "== deleting a server asks for the world explicitly"
fails server delete --profile vanilla
check "pass --delete-world"
exists vanilla/server.jar
run server delete --profile vanilla --delete-world
check "Removed the server of Vanilla"
check "Its git history was kept at .*repos/servers/vanilla.git"
absent vanilla
fails server show --profile vanilla
check "has no server"

only_own_folder "$servers"/* "$work/root/instances"/*

echo "== deleting a profile with its files takes its server"
run profile delete Neo --delete-game-dir
check "Deleted its server"
absent neo
run profile delete Vanilla --delete-game-dir
check "Deleted its server's git history"
[ ! -e "$history" ] || { echo "FAILED: $history is still there" >&2; exit 1; }

echo "server e2e: OK"
