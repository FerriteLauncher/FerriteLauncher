#!/usr/bin/env bash
# Serve the fake mirror of run.sh until interrupted, for trying the desktop
# UI (or the CLI) by hand against the fake game:
#
#   bash tests/e2e/serve.sh /tmp/ferrite-fake
#   # then, in another shell, source /tmp/ferrite-fake/env and start
#   # ferrite-ui or ferrite.
#
# The first argument is a work directory (created; kept afterwards). Its
# `env` file exports FERRITE_ROOT ($work/root) and the mirror variables.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
source "$here/common.sh"
work="${1:?usage: serve.sh <work dir>}"
mkdir -p "$work"
work="$(cd "$work" && pwd)"
port="${FERRITE_E2E_PORT:-8765}"
base="http://127.0.0.1:$port"
server_pid=""
trap '[ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null' EXIT

source "$here/fake_mirror.sh"

cat >"$work/env" <<ENV
export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"
export FERRITE_FABRIC_META_URL="$base/fabric/"
export FERRITE_NEOFORGE_MAVEN_URL="$base/neo-maven/"
ENV
echo "== serving $base; variables in $work/env"
wait "$server_pid"
