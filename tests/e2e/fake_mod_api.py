"""Fake Modrinth (API v2) and CurseForge (Core API v1) servers for the
end-to-end tests of `ferrite mod`, `ferrite modpack`, `ferrite resourcepack`
and `ferrite shader`.

Usage: python3 -I fake_mod_api.py <port>

Modrinth lives under /modrinth/v2, CurseForge under /cf, jar files under
/files and project icons under /icons. Only the endpoints and fields the launcher uses are served, with
the filtering the real services do (loader, game version, API key).
"""

import hashlib
import io
import json
import os
import struct
import sys
import zipfile
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from socketserver import TCPServer
from urllib.parse import parse_qs, quote, unquote, urlsplit

PORT = int(sys.argv[1])
BASE = f"http://127.0.0.1:{PORT}"
CF_KEY = "test-key"

FILES = {}
ICONS = {}


def png(size, pixel):
    """A PNG of size x size RGBA pixels, pixel(x, y) -> (r, g, b, a)."""
    raw = b"".join(b"\0" + bytes(c for x in range(size) for c in pixel(x, y)) for y in range(size))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def icon(key, size=128):
    """Serve a picture for `key` under /icons and return its address: a
    disc in a colour picked from the key, on a darker square (128 px), or
    a small pixel-art block (16 px)."""
    h = hashlib.sha1(key.encode()).digest()
    fg = (64 + h[0] % 160, 64 + h[1] % 160, 64 + h[2] % 160)
    bg = tuple(c // 3 for c in fg)

    def pixel(x, y):
        if size <= 16:
            edge = x in (0, size - 1) or y in (0, size - 1)
            check = (x // 4 + y // 4) % 2 == 0
            return (*(bg if edge else fg if check else tuple(min(255, c + 50) for c in fg)), 255)
        r = ((x - size / 2) ** 2 + (y - size / 2) ** 2) ** 0.5
        return (*(fg if r < size * 0.36 else bg), 255)
    ICONS[f"{key}.png"] = png(size, pixel)
    return f"{BASE}/icons/{key}.png"


def fabric_jar(mod_id, version, depends=None, with_icon=False, environment=None):
    """A jar with a fabric.mod.json, so the launcher can read its mod id
    and the mods it requires; with_icon puts a picture in it too, and
    environment says where it loads (`client`, `server`, `*`)."""
    buf = io.BytesIO()
    meta = {"schemaVersion": 1, "id": mod_id, "version": version, "depends": depends or {}}
    if environment:
        meta["environment"] = environment
    if with_icon:
        meta["icon"] = f"assets/{mod_id}/icon.png"
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("fabric.mod.json", json.dumps(meta))
        if with_icon:
            icon(f"jar-{mod_id}", 16)
            z.writestr(meta["icon"], ICONS.pop(f"jar-{mod_id}.png"))
    return buf.getvalue()


def jar(name, body=None):
    """Serve a file under /files/<name>; by default a mod jar whose id is
    the file name without its version."""
    if body is None:
        body = fabric_jar(name.rsplit("-", 1)[0].lower(), "1.0")
    FILES[name] = body
    return body


def mr_version(vid, project, number, date, filename, loaders=("fabric",), deps=(), sha1=None, vtype="release", body=None,
               games=("1.21.1",)):
    data = jar(filename.replace("/", "_"), body)
    return {
        "id": vid,
        "project_id": project,
        "name": f"{project} {number}",
        "version_number": number,
        "version_type": vtype,
        "game_versions": list(games),
        "loaders": list(loaders),
        "date_published": date,
        "files": [{
            "url": f"{BASE}/files/{quote(filename.replace('/', '_'))}",
            "filename": filename,
            "primary": True,
            "size": len(data),
            "hashes": {"sha1": sha1 or hashlib.sha1(data).hexdigest(), "sha512": hashlib.sha512(data).hexdigest()},
        }],
        "dependencies": list(deps),
    }


MR_PROJECTS = {
    "P1": {"id": "P1", "slug": "fastmod", "title": "Fast Mod", "description": "Makes it fast", "downloads": 500, "project_type": "mod"},
    "P2": {"id": "P2", "slug": "fablib", "title": "Fab Lib", "description": "Library", "downloads": 900, "project_type": "mod"},
    "P3": {"id": "P3", "slug": "badhash", "title": "Bad Hash", "description": "Wrong checksum", "downloads": 1, "project_type": "mod"},
    "P4": {"id": "P4", "slug": "evil", "title": "Evil Name", "description": "Escapes the folder", "downloads": 1, "project_type": "mod"},
    "P5": {"id": "P5", "slug": "jardeps", "title": "Jar Deps", "description": "Needs mods only its jar names", "downloads": 1, "project_type": "mod"},
    "P6": {"id": "P6", "slug": "cloth-config", "title": "Cloth Config", "description": "Config library", "downloads": 1, "project_type": "mod"},
    "P7": {"id": "P7", "slug": "fabric-api", "title": "Fabric API", "description": "API", "downloads": 1, "project_type": "mod"},
    "P8": {"id": "P8", "slug": "lantern", "title": "Lantern", "description": "Light", "downloads": 1, "project_type": "mod"},
    "P9": {"id": "P9", "slug": "mirror", "title": "Mirror", "description": "What Lantern needs", "downloads": 1, "project_type": "mod"},
    "P10": {"id": "P10", "slug": "moss", "title": "Moss", "description": "Green", "downloads": 1, "project_type": "mod"},
}
MR_VERSIONS = [
    # Only for an older Minecraft: a mod list made there names it.
    mr_version("v0", "P1", "0.9", "2023-06-01T00:00:00Z", "fastmod-0.9.jar", games=("1.20.1",),
               body=fabric_jar("fastmod", "0.9"),
               deps=[{"project_id": "P2", "version_id": None, "dependency_type": "required"}]),
    # Also for the fake game, which undo.sh starts.
    mr_version("v1", "P1", "1.0", "2024-01-01T00:00:00Z", "fastmod-1.0.jar", games=("1.21.1", "e2e-1.0"),
               deps=[{"project_id": "P2", "version_id": None, "dependency_type": "required"}]),
    mr_version("v2", "P1", "2.0", "2024-02-01T00:00:00Z", "fastmod-2.0.jar", games=("1.21.1", "e2e-1.0"),
               body=fabric_jar("fastmod", "2.0"),
               deps=[{"project_id": "P2", "version_id": None, "dependency_type": "required"}]),
    mr_version("l1", "P2", "1.0", "2024-01-01T00:00:00Z", "fablib-1.0.jar", games=("1.21.1", "e2e-1.0")),
    # For the older Minecraft, so Fast Mod 0.9 can be installed there.
    mr_version("l0", "P2", "0.9", "2023-06-01T00:00:00Z", "fablib-0.9.jar", games=("1.20.1",)),
    mr_version("b1", "P3", "1.0", "2024-01-01T00:00:00Z", "badhash-1.0.jar", sha1="0" * 40),
    mr_version("e1", "P4", "1.0", "2024-01-01T00:00:00Z", "../evil.jar"),
    # Declares only Fabric API on the service; its jar also needs Cloth
    # Config (Modrinth), cf_only_lib (CurseForge only) and a mod nobody has.
    mr_version("j1", "P5", "1.0", "2024-01-01T00:00:00Z", "jardeps-1.0.jar",
               deps=[{"project_id": "P7", "version_id": None, "dependency_type": "required"}],
               body=fabric_jar("jardeps", "1.0", {"fabricloader": ">=0.15", "minecraft": "1.21.1",
                                                  "fabric-api": "*", "cloth_config": ">=15",
                                                  "cf_only_lib": "*", "ghost_mod": "*"})),
    mr_version("c1", "P6", "15.0.140", "2024-01-01T00:00:00Z", "cloth-config-15.0.140.jar",
               body=fabric_jar("cloth_config", "15.0.140")),
    mr_version("f1", "P7", "0.116.7", "2024-01-01T00:00:00Z", "fabric-api-0.116.7.jar",
               body=fabric_jar("fabric-api", "0.116.7")),
    # Lantern 2.0 does not work with Mirror 1.0, as only its jar says.
    mr_version("la1", "P8", "1.0", "2024-01-01T00:00:00Z", "lantern-1.0.jar",
               deps=[{"project_id": "P9", "version_id": None, "dependency_type": "required"}]),
    mr_version("la2", "P8", "2.0", "2024-02-01T00:00:00Z", "lantern-2.0.jar",
               deps=[{"project_id": "P9", "version_id": None, "dependency_type": "required"}],
               body=fabric_jar("lantern", "2.0", {"mirror": ">=2.0"})),
    mr_version("mi1", "P9", "1.0", "2024-01-01T00:00:00Z", "mirror-1.0.jar"),
    mr_version("mi2", "P9", "2.0", "2024-02-01T00:00:00Z", "mirror-2.0.jar", body=fabric_jar("mirror", "2.0")),
    mr_version("mo1", "P10", "1.0", "2024-01-01T00:00:00Z", "moss-1.0.jar"),
    mr_version("mo2", "P10", "2.0", "2024-02-01T00:00:00Z", "moss-2.0.jar", body=fabric_jar("moss", "2.0")),
    # Not finished yet, and not for the Minecraft version that the tests use.
    mr_version("mo3", "P10", "3.0-beta", "2024-03-01T00:00:00Z", "moss-3.0-beta.jar", vtype="beta",
               body=fabric_jar("moss", "3.0-beta")),
    mr_version("mo4", "P10", "4.0", "2024-04-01T00:00:00Z", "moss-4.0.jar", games=("1.21.4",),
               body=fabric_jar("moss", "4.0", {"minecraft": "1.21.4"})),
]


def cf_file(fid, mod, name, deps=(), url=True, body=None, games=("1.21.1", "Fabric", "Client")):
    data = jar(name, body)
    return {
        "id": fid, "gameId": 432, "modId": mod, "isAvailable": True,
        "displayName": name[:-4], "fileName": name, "releaseType": 1, "fileStatus": 4,
        "hashes": [{"value": hashlib.sha1(data).hexdigest(), "algo": 1},
                   {"value": hashlib.md5(data).hexdigest(), "algo": 2}],
        "fileDate": "2024-03-01T00:00:00Z", "fileLength": len(data),
        "downloadUrl": f"{BASE}/files/{name}" if url else None,
        "gameVersions": list(games),
        "dependencies": [{"modId": d, "relationType": 3} for d in deps],
    }


def cf_mod(mid, slug, name, allow=True, logo=True):
    return {"id": mid, "gameId": 432, "classId": 6, "name": name, "slug": slug,
            "summary": f"{name} summary", "downloadCount": 1000.0,
            "authors": [{"id": 1, "name": "someone", "url": ""}],
            "links": {"websiteUrl": f"https://www.curseforge.com/minecraft/mc-mods/{slug}"},
            "logo": {"id": mid, "url": icon(f"cf-{slug}-full"), "thumbnailUrl": icon(f"cf-{slug}", 16)}
            if logo else None,
            "allowModDistribution": allow}


CF_MODS = {100: cf_mod(100, "cf-mod", "CF Mod"), 200: cf_mod(200, "cf-lib", "CF Lib"),
           300: cf_mod(300, "locked", "Locked Mod", allow=False, logo=False),
           400: cf_mod(400, "cf-only-lib", "CF Only Lib")}
CF_FILES = {100: [cf_file(1001, 100, "cf-mod-1.0.jar", deps=[200])],
            200: [cf_file(2001, 200, "cf-lib-1.0.jar")],
            300: [cf_file(3001, 300, "locked-1.0.jar", url=False)],
            400: [cf_file(4001, 400, "cf-only-lib-2.0.jar", body=fabric_jar("cf_only_lib", "2.0"))]}
CF_LOADER = {"4": "fabric", "6": "neoforge"}


def fingerprint(data):
    """CurseForge's file fingerprint: MurmurHash2 (seed 1) of the bytes
    without tabs, line feeds, carriage returns and spaces."""
    data = bytes(b for b in data if b not in (9, 10, 13, 32))
    m, mask = 0x5BD1E995, 0xFFFFFFFF
    h = (1 ^ len(data)) & mask
    i = 0
    while len(data) - i >= 4:
        k = struct.unpack_from("<I", data, i)[0]
        k = (k * m) & mask
        k ^= k >> 24
        k = (k * m) & mask
        h = ((h * m) & mask) ^ k
        i += 4
    rest = data[i:]
    if rest:
        for j in reversed(range(len(rest))):
            h ^= rest[j] << (8 * j)
        h = (h * m) & mask
    h ^= h >> 13
    h = (h * m) & mask
    h ^= h >> 15
    return h


def zip_bytes(entries):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for name, body in entries.items():
            z.writestr(name, body)
    return buf.getvalue()


def mr_pack_file(path, name, client="required"):
    data = FILES[name]
    return {"path": path, "hashes": {"sha1": hashlib.sha1(data).hexdigest(),
                                     "sha512": hashlib.sha512(data).hexdigest()},
            "env": {"client": client, "server": "required"},
            "downloads": [f"{BASE}/files/{name}"], "fileSize": len(data)}


# A Modrinth modpack: two mods Modrinth knows (found again by hash), an
# optional and a server-only file, a resource pack and overrides.
jar("extra-1.0.jar")
jar("server-only-1.0.jar")
FILES["pack-rp.zip"] = b"resource pack"
MR_PACK = zip_bytes({
    "modrinth.index.json": json.dumps({
        "formatVersion": 1, "game": "minecraft", "versionId": "1.0", "name": "MR Pack",
        "summary": "Test pack",
        "files": [mr_pack_file("mods/fastmod-1.0.jar", "fastmod-1.0.jar"),
                  mr_pack_file("mods/fablib-1.0.jar", "fablib-1.0.jar"),
                  mr_pack_file("mods/extra-1.0.jar", "extra-1.0.jar", "optional"),
                  mr_pack_file("mods/server-only-1.0.jar", "server-only-1.0.jar", "unsupported"),
                  mr_pack_file("resourcepacks/pack-rp.zip", "pack-rp.zip")],
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.14"}}),
    "overrides/config/fastmod.toml": "speed = 1",
    "overrides/options.txt": "lang:en_us",
    "client-overrides/config/fastmod.toml": "speed = 2",
})
FILES["mr-pack-1.0.mrpack"] = MR_PACK
MR_PROJECTS["PK"] = {"id": "PK", "slug": "mr-pack", "title": "MR Pack", "description": "pack",
                     "downloads": 1, "project_type": "modpack"}
MR_VERSIONS.append({
    "id": "pk1", "project_id": "PK", "name": "MR Pack 1.0", "version_number": "1.0",
    "version_type": "release", "game_versions": ["1.21.1"], "loaders": ["fabric"],
    "date_published": "2024-05-01T00:00:00Z",
    "files": [{"url": f"{BASE}/files/mr-pack-1.0.mrpack", "filename": "mr-pack-1.0.mrpack",
               "primary": True, "size": len(MR_PACK),
               "hashes": {"sha1": hashlib.sha1(MR_PACK).hexdigest()}}],
    "dependencies": []})

# A CurseForge modpack: a mod, a mod whose author forbids other launchers,
# a switched-off file and overrides.
CF_PACK = zip_bytes({
    "manifest.json": json.dumps({
        "minecraft": {"version": "1.21.1", "modLoaders": [{"id": "fabric-0.16.14", "primary": True}],
                      "recommendedRam": 4096},
        "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "CF Pack", "version": "2.0",
        "author": "someone",
        "files": [{"projectID": 100, "fileID": 1001, "required": True},
                  {"projectID": 300, "fileID": 3001, "required": True},
                  {"projectID": 200, "fileID": 2001, "required": False}],
        "overrides": "overrides"}),
    "overrides/config/cf.toml": "x = 1",
})
FILES["cf-pack-2.0.zip"] = CF_PACK
CF_MODS[500] = dict(cf_mod(500, "cf-pack", "CF Pack"), classId=4471)
CF_FILES[500] = [dict(cf_file(5001, 500, "cf-pack-2.0.zip", body=CF_PACK), gameVersions=["1.21.1"])]


def trail_pack(n, files, overrides, minecraft="1.21.1", fabric="0.16.14"):
    """Version `n` of Trail Pack, which modpack_update.sh updates."""
    body = zip_bytes({
        "modrinth.index.json": json.dumps({
            "formatVersion": 1, "game": "minecraft", "versionId": n, "name": "Trail Pack",
            "files": [mr_pack_file(f"mods/{f}", f) for f in files],
            "dependencies": {"minecraft": minecraft, "fabric-loader": fabric}}),
        **{f"overrides/{path}": text for path, text in overrides.items()}})
    FILES[f"trail-{n}.mrpack"] = body
    month = int(n.split(".")[0])
    MR_VERSIONS.append({
        "id": f"tp{month}", "project_id": "TP", "name": f"Trail Pack {n}", "version_number": n,
        "version_type": "release", "game_versions": [minecraft], "loaders": ["fabric"],
        "date_published": f"2024-0{month}-01T00:00:00Z",
        "files": [{"url": f"{BASE}/files/trail-{n}.mrpack", "filename": f"trail-{n}.mrpack",
                   "primary": True, "size": len(body), "hashes": {"sha1": hashlib.sha1(body).hexdigest()}}],
        "dependencies": []})


MR_PROJECTS["TP"] = {"id": "TP", "slug": "trail-pack", "title": "Trail Pack", "description": "Grows",
                     "downloads": 1, "project_type": "modpack"}
trail_pack("1.0", ["fastmod-1.0.jar", "fablib-1.0.jar", "moss-1.0.jar", "extra-1.0.jar"],
           {"config/a.toml": "a 1", "config/b.toml": "b 1", "options.txt": "lang:en_us"})
trail_pack("2.0", ["fastmod-2.0.jar", "fablib-1.0.jar", "moss-2.0.jar", "mirror-1.0.jar"],
           {"config/a.toml": "a 2", "config/b.toml": "b 2", "options.txt": "lang:ja_jp"}, fabric="0.16.20")
trail_pack("3.0", ["moss-4.0.jar"], {}, minecraft="1.21.4")

# The same for CurseForge, with a mod that has to be downloaded by hand.
CF_MODS[700] = cf_mod(700, "cf-trail-mod", "CF Trail Mod")
CF_FILES[700] = [cf_file(7000 + n, 700, f"cf-trail-mod-{n}.0.jar", body=fabric_jar("cf_trail", f"{n}.0"))
                 for n in (1, 2)]
CF_MODS[800] = dict(cf_mod(800, "cf-trail", "CF Trail"), classId=4471)
CF_FILES[800] = []
for n in (1, 2):
    name = f"cf-trail-{n}.0.zip"
    body = zip_bytes({"manifest.json": json.dumps({
        "minecraft": {"version": "1.21.1", "modLoaders": [{"id": "fabric-0.16.14", "primary": True}]},
        "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "CF Trail", "version": f"{n}.0",
        "files": [{"projectID": 700, "fileID": 7000 + n, "required": True}]
        + ([{"projectID": 300, "fileID": 3001, "required": True}] if n == 2 else []),
        "overrides": "overrides"}), "overrides/config/cf.toml": f"x = {n}"})
    CF_FILES[800].append(dict(cf_file(8000 + n, 800, name, body=body), gameVersions=["1.21.1", "Fabric"],
                              fileDate=f"2024-0{n}-01T00:00:00Z"))


def pack_zip(*names):
    """A zip with these (empty) files: `pack.mcmeta` makes a resource pack,
    `shaders/...` a shader pack."""
    return zip_bytes({n: "{}" for n in names})


# Resource packs and shaders. Pixel Pack has an older and a newer version
# for 1.21.1 and one for 1.21.4 only; Sky Shader has an Iris version and a
# newer Canvas-only one (not for Iris). Iris is the shader mod.
MR_PROJECTS["R1"] = {"id": "R1", "slug": "pixel-pack", "title": "Pixel Pack", "description": "Textures",
                     "downloads": 10, "project_type": "resourcepack"}
MR_PROJECTS["S1"] = {"id": "S1", "slug": "sky-shader", "title": "Sky Shader", "description": "Shiny",
                     "downloads": 20, "project_type": "shader"}
MR_PROJECTS["IR"] = {"id": "IR", "slug": "iris", "title": "Iris Shaders", "description": "Shader mod",
                     "downloads": 30, "project_type": "mod"}
MR_VERSIONS += [
    mr_version("r1", "R1", "1.0", "2024-01-01T00:00:00Z", "Pixel Pack 1.0.zip", loaders=("minecraft",),
               body=pack_zip("pack.mcmeta")),
    mr_version("r2", "R1", "2.0", "2024-02-01T00:00:00Z", "Pixel Pack 2.0.zip", loaders=("minecraft",),
               body=pack_zip("pack.mcmeta", "assets/x")),
    mr_version("r3", "R1", "3.0", "2024-03-01T00:00:00Z", "Pixel Pack 3.0.zip", loaders=("minecraft",),
               body=pack_zip("pack.mcmeta", "assets/y"), games=("1.21.4",)),
    mr_version("s1", "S1", "1.0", "2024-01-01T00:00:00Z", "Sky_v1.zip", loaders=("iris", "optifine"),
               body=pack_zip("shaders/final.fsh")),
    mr_version("s2", "S1", "2.0", "2024-06-01T00:00:00Z", "Sky_canvas.zip", loaders=("canvas",),
               body=pack_zip("pipelines/x.json")),
    mr_version("i1", "IR", "1.8.0", "2024-01-01T00:00:00Z", "iris-1.8.0.jar",
               body=fabric_jar("iris", "1.8.0")),
    # The resource pack of the Modrinth modpack below, so the import can
    # record it.
    mr_version("rp1", "R2", "1.0", "2024-01-01T00:00:00Z", "pack-rp.zip", loaders=("minecraft",),
               body=b"resource pack"),
]
MR_PROJECTS["R2"] = {"id": "R2", "slug": "pack-rp", "title": "Pack RP", "description": "From a pack",
                     "downloads": 1, "project_type": "resourcepack"}
CF_MODS[600] = dict(cf_mod(600, "cf-rp", "CF Resource Pack"), classId=12)
CF_FILES[600] = [cf_file(6001, 600, "cf-rp-1.0.zip", body=pack_zip("pack.mcmeta"), games=("1.21.1",))]


# Mods for a profile's server: Zoomy is for the client only (says
# Modrinth and its jar); Server Tools is for servers only and is added to
# the server alone.
MR_PROJECTS["ZM"] = {"id": "ZM", "slug": "zoomy", "title": "Zoomy", "description": "Zoom in",
                     "downloads": 5, "project_type": "mod", "client_side": "required",
                     "server_side": "unsupported"}
MR_PROJECTS["SV"] = {"id": "SV", "slug": "server-tools", "title": "Server Tools",
                     "description": "Backups", "downloads": 5, "project_type": "mod",
                     "client_side": "unsupported", "server_side": "required"}
MR_VERSIONS += [
    mr_version("z1", "ZM", "1.0", "2024-01-01T00:00:00Z", "zoomy-1.0.jar",
               body=fabric_jar("zoomy", "1.0", environment="client")),
    mr_version("sv1", "SV", "1.0", "2024-01-01T00:00:00Z", "server-tools-1.0.jar",
               body=fabric_jar("server_tools", "1.0", {"fabric-api": "*"}, environment="server"),
               deps=[{"project_id": "P7", "version_id": None, "dependency_type": "required"}]),
]


# Just enough of Mojang's version list and Fabric's metadata for the
# version check of a new profile (FERRITE_MANIFEST_URL and
# FERRITE_FABRIC_META_URL pointing here). 1.21.5 has no Fabric.
MOJANG_GAMES = ["1.21.5", "1.21.4", "1.21.1", "1.20.1"]
FABRIC_GAMES = ["1.21.4", "1.21.1", "1.20.1"]
MOJANG_MANIFEST = {
    "latest": {"release": MOJANG_GAMES[0], "snapshot": MOJANG_GAMES[0]},
    "versions": [{"id": g, "type": "release", "url": f"http://127.0.0.1:{PORT}/mojang/{g}.json",
                  "time": "2024-01-01T00:00:00+00:00", "releaseTime": "2024-01-01T00:00:00+00:00"}
                 for g in MOJANG_GAMES],
}


# Server files for `ferrite server` (server.sh): fake server jars built
# from tests/e2e/fake-server, in the folder FERRITE_E2E_SERVER_FILES
# names. Served under /server-files, the Fabric loader also under /maven,
# the NeoForge installer under /neo.
SERVER_FILES = {}
NEOFORGE_VERSION = "21.1.77"
_server_dir = os.environ.get("FERRITE_E2E_SERVER_FILES")
if _server_dir:
    for _name in os.listdir(_server_dir):
        with open(os.path.join(_server_dir, _name), "rb") as _f:
            SERVER_FILES[_name] = _f.read()


def version_json(game):
    out = {"id": game, "type": "release", "mainClass": "net.minecraft.client.main.Main",
           "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21},
           "libraries": [], "downloads": {}}
    if "server.jar" in SERVER_FILES:
        body = SERVER_FILES["server.jar"]
        out["downloads"]["server"] = {"url": f"{BASE}/server-files/server.jar", "size": len(body),
                                      "sha1": hashlib.sha1(body).hexdigest()}
    return out


def fabric_server_json(game, loader):
    body = SERVER_FILES.get("fabric-loader.jar", b"")
    return {"id": f"fabric-loader-{loader}-{game}", "inheritsFrom": game, "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotServer",
            "arguments": {"game": []},
            "libraries": [{"name": f"net.fabricmc:fabric-loader:{loader}", "url": f"{BASE}/maven/",
                           "sha1": hashlib.sha1(body).hexdigest(), "size": len(body)}]}


NEOFORGE_METADATA = (
    "<metadata><groupId>net.neoforged</groupId><artifactId>neoforge</artifactId><versioning>"
    f"<latest>{NEOFORGE_VERSION}</latest><release>{NEOFORGE_VERSION}</release>"
    f"<versions><version>{NEOFORGE_VERSION}</version></versions></versioning></metadata>"
).encode()


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        sys.stderr.write("%s\n" % (args[0] % args[1:]))

    def send(self, status, body, ctype="application/json"):
        if not isinstance(body, bytes):
            body = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        url = urlsplit(self.path)
        q = {k: v[0] for k, v in parse_qs(url.query).items()}
        parts = [unquote(p) for p in url.path.split("/") if p]
        if parts[:1] == ["files"] and len(parts) == 2 and parts[1] in FILES:
            return self.send(200, FILES[parts[1]], "application/java-archive")
        if parts[:1] == ["icons"] and len(parts) == 2 and parts[1] in ICONS:
            return self.send(200, ICONS[parts[1]], "image/png")
        if parts == ["mojang", "version_manifest_v2.json"]:
            return self.send(200, MOJANG_MANIFEST)
        if len(parts) == 2 and parts[0] == "mojang" and parts[1][:-5] in MOJANG_GAMES:
            return self.send(200, version_json(parts[1][:-5]))
        if parts[:1] == ["server-files"] and len(parts) == 2 and parts[1] in SERVER_FILES:
            return self.send(200, SERVER_FILES[parts[1]], "application/java-archive")
        if parts[:4] == ["fabric-meta", "v2", "versions", "loader"] and parts[6:] == ["server", "json"]:
            return self.send(200, fabric_server_json(parts[4], parts[5]))
        if parts[:3] == ["maven", "net", "fabricmc"] and parts[-1].startswith("fabric-loader-"):
            return self.send(200, SERVER_FILES["fabric-loader.jar"], "application/java-archive")
        if parts == ["neo", "net", "neoforged", "neoforge", "maven-metadata.xml"]:
            return self.send(200, NEOFORGE_METADATA, "text/xml")
        if parts[:4] == ["neo", "net", "neoforged", "neoforge"] and parts[-1].endswith("-installer.jar"):
            return self.send(200, SERVER_FILES["neoforge-installer.jar"], "application/java-archive")
        if parts[:4] == ["fabric-meta", "v2", "versions", "loader"] and len(parts) == 5:
            if parts[4] not in FABRIC_GAMES:
                return self.send(404, b"", "text/plain")
            return self.send(200, [{"loader": {"version": "0.16.14", "stable": True}}])
        if parts[:2] == ["modrinth", "v2"]:
            if not self.headers.get("User-Agent", "").startswith("ferrite/"):
                return self.send(400, {"error": "bad_request", "description": "set a User-Agent"})
            return self.modrinth(parts[2:], q)
        if parts[:2] == ["cf", "v1"]:
            if self.headers.get("x-api-key") != CF_KEY:
                return self.send(403, b"Forbidden", "text/plain")
            return self.curseforge(parts[2:], q)
        self.send(404, {"error": "not_found"})

    def do_POST(self):
        url = urlsplit(self.path)
        parts = [unquote(p) for p in url.path.split("/") if p]
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"null")
        if parts == ["modrinth", "v2", "version_files"]:
            assert body["algorithm"] == "sha1"
            out = {}
            for v in MR_VERSIONS:
                for f in v["files"]:
                    if f["hashes"]["sha1"] in body["hashes"]:
                        out[f["hashes"]["sha1"]] = v
            return self.send(200, out)
        if parts == ["modrinth", "v2", "version_files", "update"]:
            assert body["algorithm"] == "sha1"
            out = {}
            for v in MR_VERSIONS:
                for f in v["files"]:
                    if f["hashes"]["sha1"] not in body["hashes"]:
                        continue
                    newer = [n for n in MR_VERSIONS if n["project_id"] == v["project_id"]
                             and n["version_type"] in body["version_types"]
                             and any(l in body.get("loaders", n["loaders"]) for l in n["loaders"])
                             and any(g in body.get("game_versions", n["game_versions"])
                                     for g in n["game_versions"])]
                    if newer:
                        out[f["hashes"]["sha1"]] = max(newer, key=lambda n: n["date_published"])
            return self.send(200, out)
        if parts[:2] == ["cf", "v1"]:
            if self.headers.get("x-api-key") != CF_KEY:
                return self.send(403, b"Forbidden", "text/plain")
            if parts[2:] == ["mods", "files"]:
                files = [f for fs in CF_FILES.values() for f in fs if f["id"] in body["fileIds"]]
                return self.send(200, {"data": files})
            if parts[2:] == ["mods"]:
                return self.send(200, {"data": [m for mid, m in CF_MODS.items() if mid in body["modIds"]]})
            if parts[2:] == ["fingerprints", "432"]:
                matches = []
                for fs in CF_FILES.values():
                    for f in fs:
                        fp = fingerprint(FILES[f["fileName"]])
                        if fp in body["fingerprints"]:
                            matches.append({"id": f["modId"], "file": dict(f, fileFingerprint=fp),
                                            "latestFiles": []})
                return self.send(200, {"data": {"isCacheBuilt": True, "exactMatches": matches,
                                                "exactFingerprints": [m["file"]["fileFingerprint"]
                                                                      for m in matches]}})
        self.send(404, {"error": "not_found"})

    def modrinth(self, p, q):
        if p == ["projects"]:
            ids = json.loads(q["ids"])
            return self.send(200, [x for x in MR_PROJECTS.values() if x["id"] in ids])
        if p == ["search"]:
            facets = json.loads(q["facets"])
            flat = [f for group in facets for f in group]
            kind = next(f.split(":", 1)[1] for f in flat if f.startswith("project_type:"))
            loaders = [f.split(":", 1)[1] for f in flat if f.startswith("categories:")]
            game = next((f.split(":", 1)[1] for f in flat if f.startswith("versions:")), None)
            text = q.get("query", "").lower()
            hits = []
            for proj in MR_PROJECTS.values():
                vs = [v for v in MR_VERSIONS if v["project_id"] == proj["id"]
                      and (not loaders or any(l in v["loaders"] for l in loaders))
                      and (game is None or game in v["game_versions"])]
                if proj["project_type"] == kind and vs and text in proj["title"].lower():
                    hits.append({"project_id": proj["id"], "slug": proj["slug"], "title": proj["title"],
                                 "description": proj["description"], "author": "dev",
                                 "downloads": proj["downloads"], "icon_url": proj.get("icon_url", ""),
                                 **({"server_side": proj["server_side"]} if "server_side" in proj else {})})
            return self.send(200, {"hits": hits, "total_hits": len(hits), "offset": 0, "limit": 10})
        if len(p) >= 2 and p[0] == "project":
            proj = MR_PROJECTS.get(p[1]) or next((x for x in MR_PROJECTS.values() if x["slug"] == p[1]), None)
            if proj is None:
                return self.send(404, {"error": "not_found", "description": "project not found"})
            if len(p) == 2:
                return self.send(200, proj)
            if p[2:] == ["version"]:
                loaders = json.loads(q.get("loaders", "[]"))
                games = json.loads(q.get("game_versions", "[]"))
                vs = [v for v in MR_VERSIONS if v["project_id"] == proj["id"]
                      and (not loaders or any(l in v["loaders"] for l in loaders))
                      and all(g in v["game_versions"] for g in games)]
                return self.send(200, vs)
        if len(p) == 2 and p[0] == "version":
            v = next((v for v in MR_VERSIONS if v["id"] == p[1]), None)
            return self.send(200, v) if v else self.send(404, {"error": "not_found"})
        self.send(404, {"error": "not_found"})

    def curseforge(self, p, q):
        if p == ["mods", "search"]:
            assert q["gameId"] == "432" and q["classId"] in ("6", "12", "4471", "6552")
            if "slug" in q:
                data = [m for m in CF_MODS.values() if m["slug"] == q["slug"]
                        and str(m["classId"]) == q["classId"]]
                return self.send(200, {"data": data, "pagination": {"totalCount": len(data)}})
            loader = CF_LOADER.get(q.get("modLoaderType", ""), "")
            text = q.get("searchFilter", "").lower()
            data = [m for mid, m in CF_MODS.items() if text in m["name"].lower()
                    and str(m["classId"]) == q["classId"]
                    and any(("gameVersion" not in q or q["gameVersion"] in f["gameVersions"])
                            and (not loader or loader in [g.lower() for g in f["gameVersions"]])
                            for f in CF_FILES[mid])]
            return self.send(200, {"data": data, "pagination": {"index": 0, "pageSize": 50,
                                                                 "resultCount": len(data), "totalCount": len(data)}})
        if len(p) >= 2 and p[0] == "mods" and p[1].isdigit() and int(p[1]) in CF_MODS:
            mid = int(p[1])
            if len(p) == 2:
                return self.send(200, {"data": CF_MODS[mid]})
            if p[2:] == ["description"] and mid in CF_DESCRIPTIONS:
                return self.send(200, {"data": CF_DESCRIPTIONS[mid]})
            if p[2:] == ["files"]:
                loader = CF_LOADER.get(q.get("modLoaderType", ""), "")
                files = [f for f in CF_FILES[mid]
                         if ("gameVersion" not in q or q["gameVersion"] in f["gameVersions"])
                         and (not loader or loader in [g.lower() for g in f["gameVersions"]])]
                return self.send(200, {"data": files, "pagination": {"totalCount": len(files)}})
            if len(p) == 4 and p[2] == "files":
                f = next((f for f in CF_FILES[mid] if str(f["id"]) == p[3]), None)
                return self.send(200, {"data": f}) if f else self.send(404, b"", "text/plain")
        self.send(404, b"", "text/plain")


# What the panel beside the search results shows (project_details.rs):
# Fast Mod and CF Mod have everything, the others nothing but an empty
# description. CurseForge has no description for Locked Mod, so its
# look-up fails.
MR_PROJECTS["P1"].update(
    body="# Fast Mod\n\nMakes the game **fast**. See the [wiki][1] or the\n<a href=\"/mod/fablib\">library</a>.\n\n"
         f"- Chunks\n- Entities\n\n![Chunks]({icon('gallery-chunks')})\n\n"
         "![A badge](https://badges.example/badge.png)\n\n[1]: https://example.com/wiki \"Wiki\"\n",
    source_url="https://example.com/fastmod", issues_url="https://example.com/fastmod/issues",
    wiki_url=None, discord_url="https://example.com/chat",
    donation_urls=[{"id": "ko-fi", "platform": "Ko-fi", "url": "https://example.com/coffee"}],
    license={"id": "MIT", "name": "MIT License", "url": None},
    published="2023-06-01T00:00:00Z", updated="2024-02-01T00:00:00Z",
    categories=["optimization"], loaders=["fabric"], game_versions=["1.20.1", "1.21.1"],
    gallery=[{"url": icon("gallery-chunks"), "title": "Chunks", "featured": True, "ordering": 0},
             {"url": icon("gallery-entities"), "title": "Entities", "featured": False, "ordering": 1}])
CF_MODS[100].update(
    links=dict(CF_MODS[100]["links"], sourceUrl="https://example.com/cf-mod", issuesUrl="", wikiUrl=None),
    categories=[{"id": 1, "name": "Performance"}],
    screenshots=[{"id": 1, "title": "Screen", "description": "", "url": icon("cf-screen")}],
    latestFilesIndexes=[{"gameVersion": "1.21.1", "fileId": 1001, "filename": "cf-mod-1.0.jar", "modLoader": 4}],
    dateCreated="2023-01-01T00:00:00Z", dateModified="2024-03-01T00:00:00Z", dateReleased="2024-03-01T00:00:00Z")
CF_DESCRIPTIONS = {mid: "" for mid in CF_MODS if mid != 300}
CF_DESCRIPTIONS[100] = (
    "<h2>CF Mod</h2><p>Does <strong>many</strong> things, says the "
    "<a href=\"/linkout?remoteUrl=https%253a%252f%252fexample.com%252fcf\">site</a>.</p>"
    f"<ul><li>One</li><li>Two</li></ul><p><img src=\"{icon('cf-screen')}\" alt=\"Screen\"></p>")


# Modrinth icons; Bad Hash has none (Modrinth sends an empty string).
for _proj in MR_PROJECTS.values():
    _proj["icon_url"] = "" if _proj["id"] == "P3" else icon(f"mr-{_proj['slug']}")

class Server(ThreadingHTTPServer):
    def server_bind(self):
        # HTTPServer looks its address up in DNS here, which takes macOS
        # many seconds, and nothing can connect until it is done.
        TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address


Server(("127.0.0.1", PORT), Handler).serve_forever()
