#!/usr/bin/env bash
# End-to-end test of a kept skin and cape: `ferrite skin keep`, and the
# put-back before a launch, against the fake Minecraft services of
# fake_services.py and the fake game and mirror of fake_mirror.sh.
#
# Like skins.sh it runs in a D-Bus session of its own with a throwaway
# GNOME Keyring (gnome-keyring-daemon and secret-tool from
# libsecret-tools) and puts the Microsoft account in by hand. It also
# needs what run.sh needs (a JDK and python3).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool javac jar; do
        command -v "$tool" >/dev/null || { echo "kept_skin.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_PORT:-8770}"
base="http://127.0.0.1:$port"
services_port="${FERRITE_E2E_SERVICES_PORT:-8771}"
services="http://127.0.0.1:$services_port"
server_pid=""
services_pid=""
keyring_pid=""
cleanup() {
    show_failure $?
    for pid in "$server_pid" "$services_pid" "$keyring_pid"; do
        if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    done
    rm -rf "$work"
}
trap cleanup EXIT

export HOME="$work/home" XDG_DATA_HOME="$work/home/.local/share"
mkdir -p "$HOME"
eval "$(printf 'e2e' | gnome-keyring-daemon --unlock --components=secrets 2>/dev/null)"
keyring_pid="${GNOME_KEYRING_PID:-}"

# The fake game and its mirror (sets server_pid).
source "$here/fake_mirror.sh"

python3 -I "$here/fake_services.py" "$services_port" 2>"$work/services.log" &
services_pid=$!
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"
wait_for_server "$services_port" "$services_pid"

export FERRITE_ROOT="$work/root"
export FERRITE_MANIFEST_URL="$base/manifest.json"
export FERRITE_ASSETS_URL="$base/resources/"
export FERRITE_RUNTIME_INDEX_URL="$base/runtime/all.json"
export FERRITE_SERVICES_URL="$services"
uuid=069a79f444e94726a5befca90e38aaf5

out=""
run() { out="$("$ferrite" "$@" 2>&1)"; echo "$out"; }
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
changes() { grep -c '^CHANGE' "$work/services.log" || true; }
same_changes() {
    if [ "$(changes)" != "$1" ]; then
        echo "FAILED: expected no change to reach the services" >&2
        grep '^CHANGE' "$work/services.log" >&2
        exit 1
    fi
}
# What another launcher or the Minecraft website would do.
elsewhere() {
    curl -sf -X DELETE -H "Authorization: Bearer test-token" "$services/minecraft/profile/$1/active" >/dev/null
}
token() {
    secret-tool clear service ferrite username "$uuid/access-token" 2>/dev/null || true
    printf '%s' "$1" | secret-tool store --label=e2e service ferrite username "$uuid/access-token" \
        target default application rust-keyring
}
picture() {
    python3 -I - "$1" <<'EOF'
import struct, sys, zlib
rows = b"".join(b"\0" + bytes([30, 160, 90, 255]) * 64 for _ in range(64))
def chunk(k, d):
    return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d) & 0xffffffff)
open(sys.argv[1], "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 6, 0, 0, 0))
    + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
EOF
}

echo "== a Microsoft account (put in by hand)"
mkdir -p "$FERRITE_ROOT"
cat >"$FERRITE_ROOT/accounts.json" <<EOF
{"accounts":[{"kind":"microsoft","session":{"name":"Alex","uuid":"$uuid","expires_at":4000000000},
"client_id":"test","ownership_service":"https://api.minecraftservices.com"},{"kind":"offline","name":"Steve"}],"selected":"$uuid"}
EOF
token test-token

echo "== nothing is kept at first, and a launch sends nothing"
run skin show
check "Kept for every launch: no"
run launch e2e-1.0
check "Started e2e-1.0 as Alex"
lacks "Put back"
same_changes 0

echo "== choose a skin and cape, and keep them"
picture "$work/skin.png"
run skin set "$work/skin.png"
run cape use vanilla
run skin keep
check "Kept for every launch: skin your own, classic arms; cape Vanilla"
[ -f "$FERRITE_ROOT/kept-looks/$uuid.png" ] || { echo "FAILED: no kept picture" >&2; exit 1; }

echo "== a launch with the look in place sends nothing"
before="$(changes)"
run launch e2e-1.0
check "Started e2e-1.0 as Alex"
lacks "Put back"
same_changes "$before"

echo "== changed elsewhere: the next launch puts both back, before the game starts"
elsewhere skins
elsewhere capes
run launch e2e-1.0
check "Put back the kept skin and cape"
grep -q "CHANGE skin uploaded classic" "$work/services.log"
grep '^CHANGE' "$work/services.log" | tail -n 2 | head -n 1 | grep -q "skin uploaded classic"
grep '^CHANGE' "$work/services.log" | tail -n 1 | grep -q "cape shown cape-vanilla"
# Put back before the game's own output.
[ "$(grep -n 'Put back' <<<"$out" | cut -d: -f1)" -lt "$(grep -n 'Started e2e-1.0' <<<"$out" | cut -d: -f1)" ] \
    || { echo "FAILED: the look was put back after the start" >&2; exit 1; }
run skin show
check "Skin:  your own, classic arms"
check "Vanilla (shown)"

echo "== only the cape changed elsewhere: only the cape goes back"
elsewhere capes
before="$(changes)"
run launch e2e-1.0
check "Put back the kept cape"
[ "$(changes)" = "$((before + 1))" ] || { echo "FAILED: expected one put-back" >&2; exit 1; }

echo "== changes saved with Ferrite become the kept look"
run skin reset
check "Ferrite keeps this for every launch."
run cape hide
run skin show
check "Kept for every launch: skin the default skin; cape none"
before="$(changes)"
run launch e2e-1.0
lacks "Put back"
same_changes "$before"

echo "== a refused sign-in is a warning; the game starts anyway"
run cape use migrator
token old-token
run launch e2e-1.0
check "warning: the kept skin and cape were not put back: Minecraft services did not accept the sign-in"
check "Started e2e-1.0 as Alex"
token test-token

echo "== an offline launch sends nothing"
before="$(changes)"
run launch e2e-1.0 --offline Steve
check "Started e2e-1.0 as Steve"
lacks "Put back"
same_changes "$before"

echo "== off: nothing is put back"
run skin keep --off
check "no longer puts a skin and cape back"
[ ! -e "$FERRITE_ROOT/kept-looks/$uuid.json" ] || { echo "FAILED: the kept look is still there" >&2; exit 1; }
elsewhere capes
before="$(changes)"
run launch e2e-1.0
lacks "Put back"
same_changes "$before"

echo "== removing the account forgets a kept look"
run skin keep
[ -e "$FERRITE_ROOT/kept-looks/$uuid.json" ] || { echo "FAILED: nothing kept" >&2; exit 1; }
run accounts remove Alex
[ ! -e "$FERRITE_ROOT/kept-looks/$uuid.json" ] || { echo "FAILED: the kept look outlived the account" >&2; exit 1; }

echo "OK"
