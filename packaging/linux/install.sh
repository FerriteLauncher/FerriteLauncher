#!/usr/bin/env bash
# Installs Ferrite's window and command on Linux: the two programs, the
# .desktop entry and the icons, so the app shows up in the desktop's
# launcher with its icon.
#
#   packaging/linux/install.sh              # build, then install into ~/.local
#   PREFIX=/usr/local sudo -E packaging/linux/install.sh
#   DESTDIR=/tmp/stage PREFIX=/usr packaging/linux/install.sh --no-build
#   packaging/linux/install.sh --uninstall  # remove what it installed
#
# --no-build installs binaries already built in $CARGO_TARGET_DIR (or
# ./target, ui/target) instead of running cargo. DESTDIR stages the files
# for a distribution package and skips the cache refresh.
set -euo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
prefix=${PREFIX:-$HOME/.local}
dest=${DESTDIR:-}
build=1
uninstall=0
for arg in "$@"; do
    case $arg in
        --no-build) build=0 ;;
        --uninstall) uninstall=1 ;;
        -h | --help) sed -n '2,13p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done

bin_dir=$dest$prefix/bin
apps_dir=$dest$prefix/share/applications
icons_dir=$dest$prefix/share/icons/hicolor

refresh_caches() {
    [ -n "$dest" ] && return 0
    command -v update-desktop-database >/dev/null && update-desktop-database -q "$apps_dir" || true
    command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$icons_dir" || true
}

if [ "$uninstall" = 1 ]; then
    rm -f "$bin_dir/ferrite-ui" "$bin_dir/ferrite" "$apps_dir/ferrite.desktop"
    for icon in "$repo"/assets/icons/linux/hicolor/*/apps/ferrite.*; do
        rel=${icon#"$repo"/assets/icons/linux/hicolor/}
        rm -f "$icons_dir/$rel"
    done
    refresh_caches
    echo "Removed Ferrite from $dest$prefix (your profiles and games are kept)."
    exit 0
fi

find_binary() {
    local name=$1 dir
    for dir in "${CARGO_TARGET_DIR:-}" "$repo/ui/target" "$repo/target"; do
        [ -n "$dir" ] && [ -x "$dir/release/$name" ] && { echo "$dir/release/$name"; return; }
    done
    echo "no release build of $name found; build it first or drop --no-build" >&2
    exit 1
}

if [ "$build" = 1 ]; then
    cargo build --release --manifest-path "$repo/ui/Cargo.toml"
    cargo build --release --manifest-path "$repo/Cargo.toml" -p ferrite-cli
fi
ui_bin=$(find_binary ferrite-ui)
cli_bin=$(find_binary ferrite)

install -Dm755 "$ui_bin" "$bin_dir/ferrite-ui"
install -Dm755 "$cli_bin" "$bin_dir/ferrite"
# Point Exec at the installed program, so the entry starts it even when
# $prefix/bin is not on the desktop session's PATH.
mkdir -p "$apps_dir"
sed "s|^Exec=.*|Exec=$prefix/bin/ferrite-ui|" "$repo/ui/linux/ferrite.desktop" >"$apps_dir/ferrite.desktop"
chmod 644 "$apps_dir/ferrite.desktop"
for icon in "$repo"/assets/icons/linux/hicolor/*/apps/ferrite.*; do
    rel=${icon#"$repo"/assets/icons/linux/hicolor/}
    install -Dm644 "$icon" "$icons_dir/$rel"
done
refresh_caches

echo "Installed Ferrite into $dest$prefix."
case ":$PATH:" in
    *":$prefix/bin:"*) ;;
    *) [ -z "$dest" ] && echo "Note: $prefix/bin is not on your PATH, so the ferrite command needs its full path." ;;
esac
