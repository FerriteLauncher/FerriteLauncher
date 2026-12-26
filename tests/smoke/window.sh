#!/usr/bin/env bash
# Starts the desktop app with an empty data directory, waits for its window
# and takes a picture of it. Fails when the app exits, shows no window
# within a minute, or shows one in which the words of the first page cannot
# be read. Then it starts the app once more, which has to end and leave the
# first one. On Linux it closes the window as well: there is no system tray in
# this session, so the app has to quit although its settings say to stay.
#
#   tests/smoke/window.sh path/to/ferrite-ui picture.png
#
# Linux: runs it in a sway session without a screen (needs sway, swaymsg,
# grim, tesseract and a Vulkan driver such as Mesa's lavapipe). macOS: needs a
# logged-in desktop and Xcode's swift. For Windows, see window.ps1.
set -euo pipefail

app=$1
picture=$2
work="$(mktemp -d)"
app_pid=""
sway_pid=""
cleanup() {
    if [ -n "$app_pid" ]; then kill "$app_pid" 2>/dev/null || true; fi
    if [ -n "$sway_pid" ]; then kill "$sway_pid" 2>/dev/null || true; fi
    wait 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

if [ "$(uname)" = Darwin ]; then
    cat >"$work/windows.swift" <<'SWIFT'
import CoreGraphics
import Foundation
let pid = Int(CommandLine.arguments[1])!
let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
let own = all.filter { $0[kCGWindowOwnerPID as String] as? Int == pid && $0[kCGWindowLayer as String] as? Int == 0 }
print(own.count)
SWIFT
    cat >"$work/read.swift" <<'SWIFT'
import Foundation
import Vision
let request = VNRecognizeTextRequest()
try VNImageRequestHandler(url: URL(fileURLWithPath: CommandLine.arguments[1])).perform([request])
for line in request.results ?? [] { print(line.topCandidates(1).first?.string ?? "") }
SWIFT
    swiftc -o "$work/windows" "$work/windows.swift"
    swiftc -o "$work/read" "$work/read.swift"
    has_window() { [ "$("$work/windows" "$app_pid")" != 0 ]; }
    take_picture() { screencapture -x "$picture"; }
    read_picture() { "$work/read" "$picture"; }
else
    export XDG_RUNTIME_DIR="$work/run"
    mkdir -m 700 "$XDG_RUNTIME_DIR"
    # Not the tray of the desktop that this may be run on.
    unset DBUS_SESSION_BUS_ADDRESS
    echo "output HEADLESS-1 resolution 1280x800" >"$work/sway.conf"
    env -u DISPLAY -u WAYLAND_DISPLAY WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
        SWAYSOCK="$work/sway.sock" sway -c "$work/sway.conf" >"$work/sway.log" 2>&1 &
    sway_pid=$!
    export SWAYSOCK="$work/sway.sock"
    for _ in $(seq 50); do
        WAYLAND_DISPLAY="$(cd "$XDG_RUNTIME_DIR" && find . -maxdepth 1 -name "wayland-?" | head -n1)" || true
        if [ -n "$WAYLAND_DISPLAY" ] && [ -S "$SWAYSOCK" ]; then break; fi
        sleep 0.2
    done
    [ -n "$WAYLAND_DISPLAY" ] || { cat "$work/sway.log"; echo "FAILED: sway did not start" >&2; exit 1; }
    export WAYLAND_DISPLAY
    has_window() { swaymsg -t get_tree | grep -q '"app_id": "ferrite"'; }
    take_picture() { grim "$picture"; }
    read_picture() { tesseract "$picture" - 2>/dev/null; }
fi

export FERRITE_ROOT="$work/root"
mkdir "$FERRITE_ROOT"
echo '{"on_close": "stay", "tray_explained": true}' >"$FERRITE_ROOT/settings.json"
"$app" >"$work/app.log" 2>&1 &
app_pid=$!

running() {
    if ! kill -0 "$app_pid" 2>/dev/null; then
        cat "$work/app.log"
        echo "FAILED: $app exited" >&2
        app_pid=""
        exit 1
    fi
}

shown=""
for second in $(seq 60); do
    running
    if has_window; then
        shown=$second
        break
    fi
    sleep 1
done
if [ -z "$shown" ]; then
    cat "$work/app.log"
    take_picture || true
    echo "FAILED: no window after a minute" >&2
    exit 1
fi

# Leave it time to draw and to load what it loads after the window shows.
sleep 5
running
cat "$work/app.log"
take_picture
words="$(read_picture)"
echo "$words"
if ! grep -q "New profile" <<<"$words"; then
    echo "FAILED: the window shows no readable text; see $picture" >&2
    exit 1
fi
echo "The window showed and is in $picture."

"$app" >"$work/second.log" 2>&1 &
second_pid=$!
for _ in $(seq 120); do
    kill -0 "$second_pid" 2>/dev/null || break
    sleep 0.25
done
if kill "$second_pid" 2>/dev/null; then
    cat "$work/second.log"
    echo "FAILED: a second start did not end" >&2
    exit 1
fi
if ! wait "$second_pid"; then
    cat "$work/second.log"
    echo "FAILED: a second start ended with an error" >&2
    exit 1
fi
running
echo "A second start ended and left the first one."

if [ "$(uname)" != Darwin ]; then
    swaymsg '[app_id="ferrite"] kill' >/dev/null
    for _ in $(seq 60); do
        kill -0 "$app_pid" 2>/dev/null || break
        sleep 0.25
    done
    if kill -0 "$app_pid" 2>/dev/null; then
        cat "$work/app.log"
        echo "FAILED: without a tray the app has to quit with its window" >&2
        exit 1
    fi
    app_pid=""
    echo "Without a tray the app quit with its window."
fi
