#!/usr/bin/env bash
# End-to-end test of `ferrite migrate` with made-up folders of the other
# launchers, against the fake Modrinth and CurseForge servers on 127.0.0.1
# (see fake_mod_api.py). No game is started.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
source "$here/common.sh"
work="$(mktemp -d)"
port="${FERRITE_E2E_MIGRATE_PORT:-8796}"
base="http://127.0.0.1:$port"
server_pid=""
cleanup() {
    show_failure $?
    if [ -n "$server_pid" ]; then kill "$server_pid" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

python3 -I "$here/fake_mod_api.py" "$port" >"$work/http.log" 2>&1 &
server_pid=$!

echo "== building ferrite"
[ -n "${FERRITE_E2E_BIN:-}" ] || cargo build --quiet --manifest-path "$repo/Cargo.toml" -p ferrite-cli
ferrite="${FERRITE_E2E_BIN:-${CARGO_TARGET_DIR:-$repo/target}/debug/ferrite}"
wait_for_server "$port" "$server_pid"

export FERRITE_ROOT="$work/root"
export FERRITE_MODRINTH_URL="$base/modrinth/v2"
export FERRITE_CURSEFORGE_URL="$base/cf"
export FERRITE_MANIFEST_URL="http://127.0.0.1:9/version_manifest_v2.json"
unset FERRITE_CURSEFORGE_API_KEY
# The launchers of the computer running the test are not looked at.
export HOME="$work/home"
unset XDG_CONFIG_HOME XDG_DATA_HOME PRISMLAUNCHER_DATA_DIR THESEUS_CONFIG_DIR GDL_RUNTIME_PATH
instances="$work/root/instances"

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
exists() { [ -f "$1" ] || { echo "FAILED: $1 missing" >&2; exit 1; }; }
absent() { [ ! -e "$1" ] || { echo "FAILED: $1 should not exist" >&2; exit 1; }; }
put() { mkdir -p "$(dirname "$1")"; cat >"$1"; }

echo "== nothing there"
mkdir -p "$HOME"
run migrate list
check "No other launcher was found"

case "$(uname -s)" in
    Darwin) data="$HOME/Library/Application Support"; official="$data/minecraft" ;;
    *) data="$HOME/.local/share"; official="$HOME/.minecraft" ;;
esac

# The official launcher: two installations in one folder, with accounts.
put "$official/launcher_profiles.json" <<'EOF'
{"profiles": {
  "a": {"name": "", "type": "latest-release", "lastVersionId": "latest-release", "lastUsed": "2024-01-01T00:00:00.000Z"},
  "b": {"name": "Friends", "type": "custom", "lastVersionId": "fabric-loader-0.16.14-1.21.1", "lastUsed": "2025-01-01T00:00:00.000Z",
        "javaArgs": "-Xmx3G -XX:+UseZGC -javaagent:/x.jar"}}}
EOF
echo '{"accounts": "SECRET-TOKEN"}' | put "$official/launcher_accounts.json"
echo x | put "$official/assets/indexes/17.json"
echo gamma:1 | put "$official/options.txt"
echo level | put "$official/saves/Our World/level.dat"

# Prism Launcher: one with a mod the fake Modrinth knows, one with Forge.
prism="$data/PrismLauncher"
put "$prism/prismlauncher.cfg" <<<"[General]"
echo SECRET-TOKEN | put "$prism/accounts.json"
one="$prism/instances/One"
printf '[General]\nname=Modded\nOverrideMemory=true\nMaxMemAlloc=4000\ntotalTimePlayed=7500\n' | put "$one/instance.cfg"
put "$one/mmc-pack.json" <<'EOF'
{"components": [{"uid": "net.minecraft", "version": "1.21.1"}, {"uid": "net.fabricmc.fabric-loader", "version": "0.16.14"}]}
EOF
mkdir -p "$one/minecraft/mods"
python3 -I -c 'import sys, urllib.request
with urllib.request.urlopen(sys.argv[1]) as r, open(sys.argv[2], "wb") as f:
    f.write(r.read())' "$base/files/fastmod-1.0.jar" "$one/minecraft/mods/fastmod-1.0.jar"
echo mine | put "$one/minecraft/mods/mine.jar"
echo off | put "$one/minecraft/mods/off.jar.disabled"
echo log | put "$one/minecraft/logs/latest.log"
mkdir -p "$work/elsewhere"
echo photo >"$work/elsewhere/1.png"
ln -s "$work/elsewhere" "$one/minecraft/screenshots"
two="$prism/instances/Two"
echo "name=Forged" | put "$two/instance.cfg"
put "$two/mmc-pack.json" <<'EOF'
{"components": [{"uid": "net.minecraft", "version": "1.20.1"}, {"uid": "net.minecraftforge", "version": "47.2.0"}]}
EOF
echo mod | put "$two/minecraft/mods/forge-mod.jar"
echo level | put "$two/minecraft/saves/Old/level.dat"

# The Modrinth App, with its database as it is while the app runs.
modrinth="$data/ModrinthApp"
mkdir -p "$modrinth/profiles/Sodium & co/mods"
cp "$repo"/crates/ferrite-migrate/fixtures/modrinth/app.db* "$modrinth/"
printf 'sodium jar' >"$modrinth/profiles/Sodium & co/mods/sodium.jar"

# CurseForge.
curse="$HOME/Documents/curseforge/minecraft/Instances/Curse Pack"
put "$curse/minecraftinstance.json" <<'EOF'
{"name": "Curse Pack", "gameVersion": "1.21.1", "baseModLoader": {"name": "fabric-0.16.14-1.21.1"},
 "playedCount": 4, "timePlayed": 5400000,
 "installedAddons": [{"addonID": 100, "name": "CF Mod", "fileNameOnDisk": "cf-mod-1.0.jar",
   "installedFile": {"id": 1001, "fileName": "cf-mod-1.0.jar", "displayName": "CF Mod 1.0", "releaseType": 1}}]}
EOF
echo cf | put "$curse/mods/cf-mod-1.0.jar"

# Pandora Launcher, whose modpacks are single files that name what is in a
# store of its own. Its worlds are in a folder that instances share.
pandora="$data/PandoraLauncher"
echo '{"token": "SECRET-TOKEN"}' | put "$pandora/accounts.json"
box="$pandora/instances/Box"
echo '{"minecraft_version": "1.21.1", "loader": "fabric", "preferred_loader_version": "0.16.14"}' | put "$box/info_v1.json"
echo '{"total_playtime_secs": 4500, "session_count": 2, "last_played_unix_ms": 1735689600000}' | put "$box/stats_v1.json"
echo level | put "$pandora/synced/saves/Shared/level.dat"
mkdir -p "$box/.minecraft/mods"
ln -s "$pandora/synced/saves" "$box/.minecraft/saves"
echo own | put "$box/.minecraft/mods/own.jar"
echo '{"disabled_children": {"disabled_filenames": ["mods/lib-1.0.jar"]}}' | put "$box/.minecraft/mods/.Boxed.aux.json"
python3 -I - "$pandora" "$one/minecraft/mods/fastmod-1.0.jar" <<'EOF'
import hashlib, json, os, sys, zipfile
root, fast = sys.argv[1:]
files = []
def named(path, data, there=True):
    sha1 = hashlib.sha1(data).hexdigest()
    files.append({"path": path, "hashes": {"sha1": sha1, "sha512": "0" * 128},
                  "downloads": ["https://cdn.modrinth.com/x"], "fileSize": len(data)})
    if there:
        folder = os.path.join(root, "contentlibrary", sha1[:2])
        os.makedirs(folder, exist_ok=True)
        with open(os.path.join(folder, sha1 + ".jar"), "wb") as f:
            f.write(data)
with open(fast, "rb") as f:
    named("mods/fastmod-1.0.jar", f.read())
named("mods/lib-1.0.jar", b"lib")
named("mods/gone.jar", b"gone", there=False)
index = {"formatVersion": 1, "game": "minecraft", "versionId": "3.1", "name": "Boxed", "files": files,
         "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.14"}}
with zipfile.ZipFile(os.path.join(root, "instances/Box/.minecraft/mods/boxed.mrpack"), "w") as z:
    z.writestr("modrinth.index.json", json.dumps(index))
    z.writestr("overrides/config/boxed.txt", "x")
EOF

# What is in all of it, and when it was changed.
state() {
    (cd "$HOME" && python3 -I - <<'EOF'
import hashlib, os
for root, dirs, files in os.walk("."):
    dirs.sort()
    for name in sorted(dirs + files):
        p = os.path.join(root, name)
        s = os.lstat(p)
        body = hashlib.sha256(open(p, "rb").read()).hexdigest() if os.path.isfile(p) else ""
        print(p, s.st_mtime_ns, s.st_ino, body)
EOF
    )
}
state >"$work/before"

echo "== the list"
run migrate list
check "Minecraft Launcher ($official)"
check "Friends: Minecraft 1.21.1, Fabric 0.16.14"
check "Latest release: Latest release of Minecraft"
check "uses one folder together with 1 other(s)"
check "Modded: Minecraft 1.21.1, Fabric 0.16.14"
check "Ferrite does not support Forge 47.2.0; copy it with --without-mods"
check "Sodium and co: Minecraft 1.21.1, Fabric 0.16.9"
check "Curse Pack: Minecraft 1.21.1, Fabric 0.16.14"
check "played for 2 h 5 min"
check "played for 1 h 30 min"
check "Box: Minecraft 1.21.1, Fabric 0.16.14"
check "played for 1 h 15 min"
run migrate list --from prism
if grep -q "Friends" <<<"$out"; then echo "FAILED: another launcher is listed" >&2; exit 1; fi

echo "== what would be copied"
run migrate copy modded --dry-run --force
check 'becomes the profile "Modded", Minecraft 1.21.1, Fabric 0.16.14'
check "mods and their settings: 3 file(s)"
check "play time: 2 h 5 min"
check "Links to other places: screenshots"
check "Logs, caches and the launcher's own files: logs"
absent "$work/root/profiles/modded.json"

echo "== one profile, and its mods can be updated"
run migrate copy Modded --force
check 'Copied "Modded" as the profile "Modded" (id modded): 3 file(s)'
check "1 mod(s) and pack(s) can be updated"
check "Not known where these are from: mine.jar"
exists "$instances/modded/mods/off.jar.disabled"
absent "$instances/modded/screenshots"
absent "$instances/modded/logs"
run profile show modded
check "4000"
check "2 h 5 min, all in the launcher it was copied from"
run mod list --profile modded
check "fastmod-1.0.jar"
run mod update --profile modded
exists "$instances/modded/mods/fastmod-2.0.jar"

run migrate look-up --profile modded
check "2 mod(s) and pack(s) can be updated"

echo "== Forge: only without its mods, and only when that was said"
fails migrate copy Forged --force
check "Ferrite does not support Forge 47.2.0"
check "with --without-mods"
run migrate copy Forged --without-mods --force
check "lose the blocks and items of those mods"
exists "$instances/forged/saves/Old/level.dat"
absent "$instances/forged/mods"

echo "== a modpack of Pandora Launcher"
run migrate copy Box --from pandora --dry-run --force
check "Modpack: Boxed 3.1"
check "has not downloaded 1 file(s) of the modpack Boxed 3.1"
check "Named by a modpack, but never downloaded: mods/gone.jar"
run migrate copy Box --from pandora --force
exists "$instances/box/mods/fastmod-1.0.jar"
exists "$instances/box/mods/lib-1.0.jar.disabled"
exists "$instances/box/mods/own.jar"
exists "$instances/box/config/boxed.txt"
exists "$instances/box/saves/Shared/level.dat"
absent "$instances/box/mods/boxed.mrpack"
run profile show box
check "1 h 15 min, all in"
run modpack status --profile box
check "Boxed 3.1"
run modpack off Boxed --profile box
exists "$instances/box/mods/fastmod-1.0.jar.disabled"
exists "$instances/box/mods/own.jar"
run modpack on Boxed --profile box
exists "$instances/box/mods/fastmod-1.0.jar"
exists "$instances/box/mods/lib-1.0.jar.disabled"

echo "== the rest in one go"
run migrate copy --all --force
check 'Copied "Friends"'
check 'Copied "Sodium and co"'
check 'Copied "Curse Pack"'
check "Java arguments: -javaagent:/x.jar"
exists "$instances/friends/saves/Our World/level.dat"
absent "$instances/friends/assets"
absent "$instances/friends/launcher_accounts.json"
exists "$instances/sodium-and-co/mods/sodium.jar"
run mod list --profile curse-pack
check "CF Mod"
run migrate copy --all --force
check "There is nothing to copy"
run migrate list
check 'copied before, as "Friends"'
if grep -q "does not count" <<<"$out"; then echo "FAILED: play time is missing" >&2; exit 1; fi

echo "== play time of a profile that was copied by an older Ferrite"
rm -r "$work/root/play-time/modded"
echo '{"game":"1","started":1,"seconds":600}' | put "$work/root/play-time/modded/games.jsonl"
run migrate list
check "that profile does not count all of this time"
run migrate play-time
check '"Modded" counts 2 h 15 min of play now.'
run migrate play-time Modded
check "There is no play time to add."
run profile show modded
check "2 h 15 min: 10 min in 1 game, and 2 h 5 min in the launcher it was copied from"
run profile show curse-pack
check "1 h 30 min"
run profile show sodium-and-co
check "2 h, all in"

echo "== the same again, with links, under another name"
run migrate copy One --folder "$prism/instances" --name Again --follow-links --only screenshots --force
exists "$instances/again/screenshots/1.png"
absent "$instances/again/mods"

echo "== a folder of a launcher that is not known"
echo fov:1 | put "$HOME/Games/Some Pack/.minecraft/options.txt"
state >"$work/before"
fails migrate copy "Some Pack" --folder "$HOME/Games/Some Pack" --force
check "it is not known which Minecraft version"
check "with --version"
run migrate copy "Some Pack" --folder "$HOME/Games/Some Pack" --version 1.21.1 --force
exists "$instances/some-pack/options.txt"
fails migrate list --folder "$work/elsewhere"
check "is neither the folder of a launcher Ferrite knows nor a game folder"

echo "== a full disk is noticed before anything is copied"
if [ "$(uname -s)" = Linux ]; then
    truncate -s 15T "$HOME/Games/Some Pack/.minecraft/huge.bin"
    fails migrate copy "Some Pack" --folder "$HOME/Games/Some Pack" --version 1.21.1 --force
    check "there is not enough space on the disk"
    rm "$HOME/Games/Some Pack/.minecraft/huge.bin"
fi

echo "== nothing of the other launchers is different, and no secret came along"
state >"$work/after"
if ! diff <(grep -v "Some Pack" "$work/before") <(grep -v "Some Pack" "$work/after"); then
    echo "FAILED: files of another launcher were changed" >&2
    exit 1
fi
if grep -rl SECRET "$work/root"; then echo "FAILED: a sign-in was copied" >&2; exit 1; fi
if ls -d "$instances"/.importing-* 2>/dev/null; then echo "FAILED: a half copy is left" >&2; exit 1; fi
only_own_folder "$instances"/*

echo "OK"
