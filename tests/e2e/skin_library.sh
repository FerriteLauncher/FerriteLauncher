#!/usr/bin/env bash
# End-to-end test of the skin library: `ferrite skin library` and
# `ferrite skin use`, against the fake Minecraft services of
# fake_services.py.
#
# Like skins.sh it runs in a D-Bus session of its own with a throwaway
# GNOME Keyring (gnome-keyring-daemon and secret-tool from
# libsecret-tools) and puts the Microsoft account in by hand. The fake
# services list earlier skins here (FAKE_SERVICES_LIST_EARLIER=1), to see
# that skins Minecraft services list but no longer use come in too.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool curl; do
        command -v "$tool" >/dev/null || { echo "skin_library.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_SERVICES_PORT:-8772}"
services="http://127.0.0.1:$port"
server_pid=""
keyring_pid=""
cleanup() {
    show_failure $?
    if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
    if [ -n "$keyring_pid" ]; then kill "$keyring_pid" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

export HOME="$work/home" XDG_DATA_HOME="$work/home/.local/share"
mkdir -p "$HOME"
eval "$(printf 'e2e' | gnome-keyring-daemon --unlock --components=secrets 2>/dev/null)"
keyring_pid="${GNOME_KEYRING_PID:-}"
sleep 0.5

FAKE_SERVICES_LIST_EARLIER=1 python3 -I "$here/fake_services.py" "$port" 2>"$work/services.log" &
server_pid=$!
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"
wait_for_server "$port" "$server_pid"

export FERRITE_ROOT="$work/root"
export FERRITE_SERVICES_URL="$services"
uuid=069a79f444e94726a5befca90e38aaf5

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
count() { grep -c "^  [0-9a-f]\{8\}  " <<<"$out" || true; }
# A 64 x 64 skin of one colour; "slim" leaves the outer arm columns empty.
picture() {
    python3 -I - "$@" <<'EOF'
import struct, sys, zlib
path, r, g, b = sys.argv[1], *map(int, sys.argv[2:5])
slim = len(sys.argv) > 5
def px(x, y):
    if slim and 54 <= x < 56 and 16 <= y < 32:
        return bytes(4)
    return bytes([r, g, b, 255])
rows = b"".join(b"\0" + b"".join(px(x, y) for x in range(64)) for y in range(64))
def chunk(k, d):
    return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d) & 0xffffffff)
open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 6, 0, 0, 0))
    + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
EOF
}
# Another launcher or the Minecraft website uploads a skin.
elsewhere() {
    curl -sf -H "Authorization: Bearer test-token" -F variant="$2" -F "file=@$1;type=image/png" \
        "$services/minecraft/profile/skins" >/dev/null
}

echo "== a Microsoft account (put in by hand)"
mkdir -p "$FERRITE_ROOT"
cat >"$FERRITE_ROOT/accounts.json" <<EOF
{"accounts":[{"kind":"microsoft","session":{"name":"Alex","uuid":"$uuid","expires_at":4000000000},
"client_id":"test","ownership_service":"https://api.minecraftservices.com"}],"selected":"$uuid"}
EOF
printf 'test-token' | secret-tool store --label=e2e service ferrite username "$uuid/access-token" \
    target default application rust-keyring

echo "== empty at first; the default skin stays out"
run skin library
check "The skin library is empty"
run skin show
check "the default skin Alex"
run skin library
check "The skin library is empty"

echo "== skins chosen elsewhere come in when Ferrite reads the account"
picture "$work/green.png" 30 160 90
picture "$work/purple.png" 120 40 160 slim
elsewhere "$work/green.png" classic
elsewhere "$work/purple.png" slim
run skin show
check "Skin:  your own, slim arms"
run skin library
[ "$(count)" = 2 ] || { echo "FAILED: expected the skin in use and the earlier one" >&2; exit 1; }
check "skin of Alex *slim arms *seen on Alex"
check "skin of Alex *classic arms *seen on Alex"
before="$(grep -c 'GET /textures' "$work/services.log")"
run skin show
run skin library
[ "$(count)" = 2 ] || { echo "FAILED: a skin seen again came in twice" >&2; exit 1; }
# Only the picture in use is fetched again; the earlier one is known.
[ "$(grep -c 'GET /textures' "$work/services.log")" -le "$((before + 3))" ] \
    || { echo "FAILED: known pictures were fetched again" >&2; exit 1; }

echo "== add files"
picture "$work/Red Knight.png" 200 20 20 slim
picture "$work/blue.png" 20 20 200
run skin library add "$work/Red Knight.png" "$work/blue.png"
check "Added Red Knight (slim arms)"
check "Added blue (classic arms)"
run skin library rename blue Ocean
check "Renamed to Ocean."
run skin library
[ "$(count)" = 4 ] || { echo "FAILED: expected four skins" >&2; exit 1; }
run skin library add "$work/blue.png"
run skin library
[ "$(count)" = 4 ] || { echo "FAILED: the same picture came in twice" >&2; exit 1; }
check "Ocean"
fails skin library add --name x "$work/blue.png" "$work/green.png"
check "give one file with it"
picture "$work/bad.png" 1 2 3
printf 'nope' >"$work/bad.png"
fails skin library add "$work/bad.png"
check "is not a usable skin"

echo "== use one: it is uploaded with its arms and stays one entry"
run skin use "red knight"
check "Skin changed to Red Knight."
check "Skin:  your own, slim arms"
grep '^CHANGE' "$work/services.log" | tail -n 1 | grep -q "skin uploaded slim"
run skin library
[ "$(count)" = 4 ] || { echo "FAILED: using a skin added an entry" >&2; exit 1; }
check "Red Knight *slim arms *added .*; seen on Alex"
run skin use ocean --model slim
grep '^CHANGE' "$work/services.log" | tail -n 1 | grep -q "skin uploaded slim"
fails skin use Founder
check 'no skin "Founder" in the library'

echo "== with the look kept for every launch, the skin chosen is the one kept"
run skin keep
check "Kept for every launch: skin your own, slim arms"
run skin use "Red Knight"
check "Ferrite keeps this for every launch."
cmp -s "$FERRITE_ROOT/kept-looks/$uuid.png" "$work/Red Knight.png" \
    || { echo "FAILED: the kept skin is not Red Knight" >&2; exit 1; }

echo "== remove"
run skin library remove ocean
check "Removed Ocean from the skin library."
run skin library
[ "$(count)" = 3 ] || { echo "FAILED: expected three skins" >&2; exit 1; }
lacks "Ocean"
fails skin library remove ocean
check 'no skin "ocean" in the library'

echo "OK"
