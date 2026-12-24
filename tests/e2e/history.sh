#!/usr/bin/env bash
# End-to-end test of the commits of a profile's git history and of going
# back to one, with the mods of the fake Modrinth of mods.sh. No game is
# started. Needs git, python3 and a JDK (java).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
port="${FERRITE_E2E_MOD_PORT:-8795}"
base="http://127.0.0.1:$port"
server_pid=""
lock_pid=""
cleanup() {
    show_failure $?
    for pid in "$server_pid" "$lock_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    done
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
export GIT_CONFIG_GLOBAL="$work/gitconfig" GIT_CONFIG_NOSYSTEM=1
touch "$GIT_CONFIG_GLOBAL"

out=""
run() { out="$("$ferrite" "$@" 2>&1)" || { echo "$out"; echo "FAILED: ferrite $*" >&2; exit 1; }; echo "$out"; }
fails() {
    if out="$("$ferrite" "$@" 2>&1)"; then
        echo "$out"
        echo "FAILED: expected 'ferrite $*' to fail" >&2
        exit 1
    fi
    echo "$out"
}
check() {
    if ! grep -qF -- "$1" <<<"$out"; then
        echo "FAILED: expected output to contain: $1" >&2
        exit 1
    fi
}
lacks() {
    if grep -qF -- "$1" <<<"$out"; then
        echo "FAILED: expected output not to contain: $1" >&2
        exit 1
    fi
}
is() { [ "$1" = "$2" ] || { echo "FAILED: expected $2, found $1" >&2; exit 1; }; }
jars() { is "$(cd "$game/mods" && echo *)" "$*"; }
git_of() { "$ferrite" profile git run -- "$@"; }
head_of() { git_of rev-parse --short=10 HEAD; }
# Everything in the game folder besides the copy of the settings.
files() { (cd "$game" && find . -type f ! -path ./.ferrite/profile.json | LC_ALL=C sort | xargs -I{} shasum "{}"); }

run profile create Play 1.21.1 --loader fabric --loader-version 0.16.10 --select
game="$work/root/instances/play"
fails profile git log
check "no git history"

echo "== a list of commits, with what each changed"
run mod add fastmod --version v1
echo "fov:70" >"$game/options.txt"
python3 -I "$here/level_dat.py" "$game/saves" Base "My base" 1000
run profile git enable
then="$(head_of)"
run mod update
echo "fov:90" >"$game/options.txt"
python3 -I "$here/level_dat.py" "$game/saves" Base "My base" "$(($(date +%s) + 60))"
run profile git commit -m "Played with the update"
python3 -I "$here/level_dat.py" "$game/saves" Newer "Newer world" 3000
mkdir -p "$game/screenshots"
echo "picture" >"$game/screenshots/1.png"
run profile git log
check "Played with the update"
check 'mods (3 files), settings (1 file), world "Base" (1 file)'
check "Start history of Play"
is "$(grep -c '^[0-9a-f]\{10\}  2[0-9-]\{9\} [0-9:]\{5\}  ' <<<"$out")" 2
run profile git log -n 1
lacks "Start history of Play"
run profile git show "$(head_of)"
check "Fast Mod 1.0 -> 2.0"
check "options.txt (changed)"
check "My base changed"

echo "== only showing what would go back changes nothing"
files >"$work/before"
commits="$(git_of rev-list --count HEAD)"
run profile git restore "$then" --check
check "Fast Mod 2.0 -> 1.0"
check "options.txt (changed)"
check "warning: played since then: My base."
check 'stays: world "My base" (--world), other files (--other)'
check "made since then, and stays: Newer world"
files | diff "$work/before" -
is "$(git_of rev-list --count HEAD)" "$commits"

echo "== mods and settings go back, worlds and pictures stay"
run profile git restore "$then"
check "Everything as it was before is in commit"
jars fablib-1.0.jar fastmod-1.0.jar
is "$(cat "$game/options.txt")" "fov:70"
is "$(cat "$game/screenshots/1.png")" "picture"
(cd "$game" && [ -f saves/Base/level.dat ] && [ -f saves/Newer/level.dat ])
run mod list
check "Fast Mod                     1.0"
fails mod undo
check "no update of the mods of Play is kept to undo"
is "$(git_of rev-list --count HEAD)" "$((commits + 2))"
run profile git status
check "none since the last commit"
run profile git restore "$then"
check "Mods, packs and settings are as they were then"
is "$(git_of rev-list --count HEAD)" "$((commits + 2))"
fails profile git restore "$then" --mods
check "nothing of what was chosen is different from then"

echo "== and all of it can be taken back"
before="$(git_of rev-parse --short=10 HEAD~1)"
run profile git log -n 2
check "Go back to $then ("
check "): mods, settings"
check "$before  "
check "Before going back to $then ("
run profile git restore "$before"
files | diff "$work/before" -
run mod undo --check
check "Fast Mod 2.0 -> 1.0"

echo "== a world by itself, and not while a game has it open"
java "$here/HoldLock.java" "$game/saves/Base/session.lock" >"$work/lock.log" 2>&1 &
lock_pid=$!
for _ in $(seq 100); do ! grep -q locked "$work/lock.log" || break; sleep 0.2; done
fails profile git restore "$then" --world "my base"
check "the game of \"Play\" is running"
kill "$lock_pid"
wait "$lock_pid" 2>/dev/null || true
lock_pid=""
run profile git restore "$then" --world "my base"
check "My base goes back"
lacks "Fast Mod 2.0 -> 1.0"
jars fablib-1.0.jar fastmod-2.0.jar
fails profile git restore "$then" --world "Newer world"
check "did not exist then"

echo "== the version goes back with the mods"
run profile edit play --version 1.21.4
run profile git restore "$then" --mods
check "1.21.4, Fabric 0.16.10 -> 1.21.1, Fabric 0.16.10"
run profile show play
check "1.21.1"

echo "== a commit that is not there"
fails profile git restore 0123456789
check 'there is no commit "0123456789" in the history'

only_own_folder "$game"
echo "OK"
