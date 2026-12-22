#!/usr/bin/env bash
# Builds Ferrite.app (and a zip of it) for macOS.
#
#   packaging/macos/bundle.sh                 # build and bundle into dist/macos
#   SIGN_IDENTITY="Developer ID Application: …" packaging/macos/bundle.sh
#   packaging/macos/bundle.sh --no-build      # bundle an existing release build
#
# Without SIGN_IDENTITY the bundle is signed ad hoc, which runs on this Mac
# but makes macOS ask again for keychain access after every rebuild and
# shows the "unidentified developer" warning on other Macs. BUNDLE_ID sets
# the bundle identifier (change it before signing with your own identity).
set -euo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
out=${OUT_DIR:-$repo/dist/macos}
bundle_id=${BUNDLE_ID:-local.ferrite.Ferrite}
build=1
for arg in "$@"; do
    case $arg in
        --no-build) build=0 ;;
        -h | --help) sed -n '2,12p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/ui/Cargo.toml" | head -n1)

if [ "$build" = 1 ]; then
    cargo build --release --manifest-path "$repo/ui/Cargo.toml"
    cargo build --release --manifest-path "$repo/Cargo.toml" -p ferrite-cli
fi
find_binary() {
    local name=$1 dir
    for dir in "${CARGO_TARGET_DIR:-}" "$repo/ui/target" "$repo/target"; do
        [ -n "$dir" ] && [ -x "$dir/release/$name" ] && { echo "$dir/release/$name"; return; }
    done
    echo "no release build of $name found; build it first or drop --no-build" >&2
    exit 1
}
ui_bin=$(find_binary ferrite-ui)
cli_bin=$(find_binary ferrite)

# The oldest macOS the window was built for.
minimum=11.0
if command -v otool >/dev/null; then
    minimum=$(otool -l "$ui_bin" | awk '$1 == "minos" && !found { print $2; found = 1 }')
fi

app=$out/Ferrite.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$ui_bin" "$app/Contents/MacOS/ferrite-ui"
# The command goes along, for use from a terminal:
#   /Applications/Ferrite.app/Contents/MacOS/ferrite
cp "$cli_bin" "$app/Contents/MacOS/ferrite"
cp "$repo/assets/icons/ferrite.icns" "$app/Contents/Resources/ferrite.icns"
cat >"$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Ferrite</string>
    <key>CFBundleDisplayName</key>
    <string>Ferrite</string>
    <key>CFBundleIdentifier</key>
    <string>$bundle_id</string>
    <key>CFBundleExecutable</key>
    <string>ferrite-ui</string>
    <key>CFBundleIconFile</key>
    <string>ferrite</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.games</string>
    <key>LSMinimumSystemVersion</key>
    <string>$minimum</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST
printf 'APPL????' >"$app/Contents/PkgInfo"

if command -v codesign >/dev/null; then
    codesign --force --options runtime --sign "${SIGN_IDENTITY:--}" "$app/Contents/MacOS/ferrite"
    codesign --force --options runtime --sign "${SIGN_IDENTITY:--}" "$app"
else
    echo "codesign not found; the bundle is not signed." >&2
fi

zip=$out/Ferrite-$version-macos.zip
rm -f "$zip"
if command -v ditto >/dev/null; then
    ditto -c -k --keepParent "$app" "$zip"
else
    (cd "$out" && zip -qry "$zip" Ferrite.app)
fi
echo "Built $app and $zip."
