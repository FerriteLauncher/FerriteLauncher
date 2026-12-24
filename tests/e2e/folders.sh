#!/usr/bin/env bash
# End-to-end test of game folders that got another name: they are found
# again, and `ferrite profile folder` settles what is not certain. Needs
# no server (the versions are not looked up) and starts no game.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "== building ferrite"
[ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"

export FERRITE_ROOT="$work/root"
# Nothing answers there.
export FERRITE_MANIFEST_URL="http://127.0.0.1:9/version_manifest_v2.json"
folders="$work/root/instances"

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
    if ! grep -qF -- "$1" <<<"$out"; then
        echo "FAILED: expected output to contain: $1" >&2
        exit 1
    fi
}
there() { [ -e "$folders/$1" ] || { echo "FAILED: $1 is gone" >&2; exit 1; }; }
gone() { [ ! -e "$folders/$1" ] || { echo "FAILED: $1 is there" >&2; exit 1; }; }

echo "== a renamed folder is found, with what is in it"
run profile create "Modded" 1.21.1 --force
run profile create "Other" 1.21.1 --force
mkdir -p "$folders/modded/saves/World" "$folders/modded/mods"
touch "$folders/modded/saves/World/level.dat" "$folders/modded/mods/a.jar"
run profile git enable modded
mv "$folders/modded" "$folders/My pack"
run profile folder modded
check "$folders/My pack"
run profile show modded
check "$folders/My pack (own)"
run profile git commit modded
check "Nothing changed"
gone modded

echo "== its id is in it, and stays out of the history"
[ "$(cat "$folders/My pack/.ferrite-profile-id")" = modded ] || { echo "FAILED: the id file" >&2; exit 1; }
run profile git run --profile modded -- ls-files
if grep -q ferrite-profile-id <<<"$out"; then echo "FAILED: the id is in the history" >&2; exit 1; fi

echo "== a copy is not taken for it, and nothing empty is started"
cp -R "$folders/My pack" "$folders/Copy"
cp -R "$folders/My pack" "$folders/Copy 2"
mv "$folders/My pack" "$folders/My modpack"
run profile folder modded
check "$folders/My modpack"
mv "$folders/My modpack" "$folders/My pack"
run profile folder modded
check "$folders/My pack"
rm -r "${folders:?}/My pack"
run profile list
check 'it is not certain which folder is the game folder of "Modded"'
for command in "install" "launch"; do
    fails profile "$command" modded
    check "ferrite profile folder"
done
gone modded
gone "My pack"
run profile folder modded
check '"Copy"'
check "1 mod(s), 1 world(s)"

echo "== the user settles it"
fails profile folder modded --use other
check "another profile uses it"
run profile folder modded --use Copy
check "$folders/Copy"
mv "$folders/Copy" "$folders/Renamed copy"
run profile folder modded
check "$folders/Renamed copy"

echo "== another folder in its place is asked about, and never deleted"
mv "$folders/Renamed copy" "$folders/Old"
mkdir -p "$folders/Renamed copy/saves"
run profile folder modded
check "It is not certain which folder"
check "the one it used before"
run profile delete modded --delete-game-dir
check "No game files were deleted"
there "Old/saves/World/level.dat"
there "Renamed copy"

echo "== a folder put back from a backup, or moved elsewhere"
run profile create "Third" 1.21.1 --force
mkdir "$folders/third/saves"
cp -R "$folders/third" "$work/backup"
rm -r "${folders:?}/third"
fails profile install third
check 'the game folder of "Third" was not found'
cp -R "$work/backup" "$folders/From the backup"
run profile folder third
check "$folders/From the backup"
mv "$folders/From the backup" "$work/moved"
run profile folder third --use "$work/moved"
check "$work/moved"
run profile delete third --delete-game-dir
[ -d "$work/moved/saves" ] || { echo "FAILED: a custom folder was deleted" >&2; exit 1; }

echo "== a new, empty folder when the old one was deleted"
rm -r "${folders:?}/other"
run profile folder other --new
check "$folders/other"
there other
mv "$folders/other" "$folders/Last"
run profile delete other --delete-game-dir
gone Last

echo "OK"
