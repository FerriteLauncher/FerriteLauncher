#!/usr/bin/env bash
# Runs the end-to-end tests one after another and lists the ones that
# failed, with the output of each.
#
#   tests/e2e/all.sh               # all of them
#   tests/e2e/all.sh mods server   # only these
#
# With FERRITE_E2E_BIN set to a `ferrite` program, every script tests that
# one instead of building its own.
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
if [ $# -eq 0 ]; then
    set -- mods modlist modpack modpack_update migrate packs templates groups folders history server run sandbox_rules offline token multiplayer worlds culprit crash undo mod_project play_time skins kept_skin skin_library
fi

log="$(mktemp)"
trap 'rm -f "$log"' EXIT
failed=""
for name in "$@"; do
    start=$SECONDS
    if bash "$here/$name.sh" >"$log" 2>&1; then
        echo "ok      $name ($((SECONDS - start)) s)"
    else
        echo "FAILED  $name ($((SECONDS - start)) s)"
        sed 's/^/    /' "$log"
        failed="$failed $name"
    fi
done
[ -z "$failed" ] || { echo "failed:$failed" >&2; exit 1; }
