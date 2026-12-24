#!/usr/bin/env bash
# End-to-end test of profile groups: `ferrite profile group`, `--group`
# and `profile list`. Needs no server (the versions are not looked up) and
# starts no game.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
trap 'show_failure $?; rm -rf "$work"' EXIT

echo "== building ferrite"
[ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"

export FERRITE_ROOT="$work/root"
# Nothing answers there.
export FERRITE_MANIFEST_URL="http://127.0.0.1:9/version_manifest_v2.json"
profiles="$work/root/profiles"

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
# The first column of `profile list`, without the mark, on one line.
order() {
    local now
    now="$("$ferrite" profile list "${@:2}" | sed -E 's/^[* ] ([^ ]+) .*/\1/' | paste -sd' ' -)"
    if [ "$now" != "$1" ]; then
        echo "FAILED: expected the list '$1', got '$now'" >&2
        exit 1
    fi
}

echo "== profiles without groups are listed as before"
for name in Delta Alpha Charlie Bravo; do run profile create "$name" 1.21.1 --force; done
run profile group
check "No groups"
order "Alpha Bravo Charlie Delta"
if grep -l group "$profiles"/*.json; then echo "FAILED: a group was written" >&2; exit 1; fi

echo "== into groups, and the list follows"
run profile group add "Zoo" delta
check 'In group "Zoo" now: Delta'
run profile group add "Friends server" Alpha charlie
order "Bravo Friends server: Alpha Charlie Zoo: Delta"
run profile show alpha
check "Friends server"
order "Friends server: Alpha Charlie" --group "FRIENDS SERVER"
run profile list --group zoo --json
check '"group": "Zoo"'
fails profile list --group nope
check 'no group "nope"'

echo "== another case is the same group"
run profile edit bravo --group "friends SERVER"
order "Friends server: Alpha Bravo Charlie Zoo: Delta"

echo "== an unknown profile moves nobody"
fails profile group add Zoo alpha nobody
check 'no profile "nobody"'
order "Friends server: Alpha Bravo Charlie Zoo: Delta"

echo "== a new profile and a copy"
run profile create Echo 1.21.1 --force --group zoo
run profile copy echo Foxtrot
order "Friends server: Alpha Bravo Charlie Zoo: Delta Echo Foxtrot"

echo "== out again; an empty group is gone"
run profile edit bravo --no-group
run profile group remove delta echo foxtrot
order "Bravo Delta Echo Foxtrot Friends server: Alpha Charlie"
run profile group add Zoo delta

echo "== renaming"
fails profile group rename zoo "Friends Server"
check 'a group named "Friends server" already exists'
fails profile group rename nope Other
fails profile group rename zoo " "
run profile group rename zoo Animals
run profile group
check "Animals: Delta"
check "Friends server: Alpha, Charlie"

echo "== dissolving keeps the profiles"
run profile group dissolve "friends server"
order "Alpha Bravo Charlie Echo Foxtrot Animals: Delta"

echo "== a group that cannot be used does not hide the profile"
sed -i.bak 's/"group": "Animals"/"group": 7/' "$profiles/delta.json"
rm "$profiles/delta.json.bak"
order "Alpha Bravo Charlie Delta Echo Foxtrot"

echo "OK"
