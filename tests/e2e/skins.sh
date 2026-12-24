#!/usr/bin/env bash
# End-to-end test of `ferrite skin` and `ferrite cape` against the fake
# Minecraft services of fake_services.py.
#
# A Microsoft account keeps its tokens in the keychain, so the test runs
# in a D-Bus session of its own with a throwaway GNOME Keyring
# (gnome-keyring-daemon and secret-tool from libsecret-tools) and puts
# the account in by hand: Microsoft's sign-in itself is not faked.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"

if [ -z "${FERRITE_E2E_IN_DBUS:-}" ]; then
    for tool in dbus-run-session gnome-keyring-daemon secret-tool; do
        command -v "$tool" >/dev/null || { echo "skins.sh needs $tool" >&2; exit 1; }
    done
    echo "== building ferrite"
    [ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
    FERRITE_E2E_IN_DBUS=1 exec dbus-run-session -- bash "$0" "$@"
fi

work="$(mktemp -d)"
port="${FERRITE_E2E_SERVICES_PORT:-8769}"
base="http://127.0.0.1:$port"
server_pid=""
keyring_pid=""
cleanup() {
    show_failure $?
    if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
    if [ -n "$keyring_pid" ]; then kill "$keyring_pid" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

# A keyring in the work folder, unlocked with a throwaway password.
export HOME="$work/home" XDG_DATA_HOME="$work/home/.local/share"
mkdir -p "$HOME"
eval "$(printf 'e2e' | gnome-keyring-daemon --unlock --components=secrets 2>/dev/null)"
keyring_pid="${GNOME_KEYRING_PID:-}"
sleep 0.5

python3 -I "$here/fake_services.py" "$port" 2>"$work/services.log" &
server_pid=$!
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"
wait_for_server "$port" "$server_pid"

export FERRITE_ROOT="$work/root"
export FERRITE_SERVICES_URL="$base"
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
changes() { grep -c '^CHANGE' "$work/services.log" || true; }
# A plain PNG of the given size.
picture() {
    python3 -I - "$1" "$2" "$3" <<'EOF'
import struct, sys, zlib
path, w, h = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
rows = b"".join(b"\0" + bytes([180, 90, 60, 255]) * w for _ in range(h))
def chunk(k, d):
    return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d) & 0xffffffff)
open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
    + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))
EOF
}

echo "== a Microsoft account (put in by hand) and an offline one"
mkdir -p "$FERRITE_ROOT"
cat >"$FERRITE_ROOT/accounts.json" <<EOF
{"accounts":[{"kind":"microsoft","session":{"name":"Alex","uuid":"$uuid","expires_at":4000000000},
"client_id":"test","ownership_service":"https://api.minecraftservices.com"},{"kind":"offline","name":"Steve"}],"selected":"$uuid"}
EOF
printf 'test-token' | secret-tool store --label=e2e service ferrite username "$uuid/access-token" \
    target default application rust-keyring

echo "== show"
run skin show
check "Alex (Microsoft account)"
check "Skin:  the default skin Alex, slim arms"
check "Cape:  Migrator"
check "Vanilla  \[cape-vanilla\]"

echo "== upload a skin, change its arms, reset it"
picture "$work/skin.png" 64 64
run skin set "$work/skin.png"
check "Skin changed."
check "Skin:  your own, classic arms"
run skin set --model slim
check "Skin:  your own, slim arms"
grep -q "CHANGE skin uploaded slim" "$work/services.log"
picture "$work/small.png" 32 32
before="$(changes)"
fails skin set "$work/small.png"
check "a skin must be 64 x 64 or 64 x 32 pixels; this picture is 32 x 32"
[ "$(changes)" = "$before" ] || { echo "FAILED: a bad skin reached the server" >&2; exit 1; }
run skin reset
check "Skin reset to the default."
check "the default skin Alex, slim arms"

echo "== capes"
run cape
check "Cape:  Migrator"
run cape use vanilla
check "Cape changed."
check "Vanilla (shown)"
fails cape use Founder
check "owns no cape \"Founder\"; it owns Migrator, Vanilla"
run cape hide
check "Cape:  none"

echo "== preview pictures"
run skin preview -o "$work/account.png" --yaw 180
check "Saved"
run skin preview "$work/skin.png" --model slim -o "$work/file.png" --height 200
python3 -I - "$work/account.png" "$work/file.png" <<'EOF'
import struct, sys
for path, size in zip(sys.argv[1:], [(240, 400), (120, 200)]):
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", path
    assert struct.unpack(">II", data[16:24]) == size, (path, struct.unpack(">II", data[16:24]))
EOF

echo "== an expired sign-in"
secret-tool clear service ferrite username "$uuid/access-token"
printf 'old-token' | secret-tool store --label=e2e service ferrite username "$uuid/access-token" \
    target default application rust-keyring
fails skin show
check 'did not accept the sign-in of Alex; run `ferrite login` again'

echo "== offline accounts have nothing to change"
run skin show --account Steve
check "Steve (offline account)"
check "Offline accounts cannot change their skin or wear a cape"
fails cape hide --account Steve
check "Steve is an offline account"

echo "OK"
