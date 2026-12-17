# Adds fake Fabric and NeoForge servers to the mirror built by
# make_mirror.py: Fabric's metadata API, and a NeoForge maven repository
# with maven-metadata.xml and an installer jar (install_profile.json,
# version.json, bundled libraries, a binary patch file and a processor).
# Usage: make_loaders.py <output dir> <base url> <jars dir>
import hashlib, io, json, os, sys, zipfile
www, base, jars = sys.argv[1], sys.argv[2], sys.argv[3]
GAME = "e2e-1.0"
def put(rel, data):
    p = os.path.join(www, rel); os.makedirs(os.path.dirname(p), exist_ok=True)
    open(p, "wb").write(data)
    return {"sha1": hashlib.sha1(data).hexdigest(), "size": len(data), "url": f"{base}/{rel}"}
rd = lambda n: open(os.path.join(jars, n), "rb").read()
sha1 = lambda b: hashlib.sha1(b).hexdigest()

# ---- Fabric ---------------------------------------------------------------
loader = rd("fabric-loader.jar")
put("fabric-maven/net/fabricmc/fabric-loader/0.1.0/fabric-loader-0.1.0.jar", loader)
# Served as .../loader/<game>/ via index.html, because the same path is
# also a directory (http.server redirects to the trailing slash).
put(f"fabric/v2/versions/loader/{GAME}/index.html", json.dumps([
    {"loader": {"separator": ".", "build": 2, "maven": "net.fabricmc:fabric-loader:0.2.0-beta.1", "version": "0.2.0-beta.1", "stable": False}},
    {"loader": {"separator": ".", "build": 1, "maven": "net.fabricmc:fabric-loader:0.1.0", "version": "0.1.0", "stable": True}},
]).encode())
put(f"fabric/v2/versions/loader/{GAME}/0.1.0/profile/json", json.dumps({
    "id": f"fabric-loader-0.1.0-{GAME}", "inheritsFrom": GAME, "type": "release",
    "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
    "arguments": {"game": [], "jvm": ["-DFabricMcEmu= net.minecraft.client.main.Main "]},
    "libraries": [{"name": "net.fabricmc:fabric-loader:0.1.0", "url": f"{base}/fabric-maven/", "sha1": sha1(loader), "size": len(loader)}],
}).encode())

# ---- NeoForge -------------------------------------------------------------
V = "99.0.1"
dep = rd("patch-dep.jar")
dep_info = put("neo-maven/com/example/patch-dep/1.0/patch-dep-1.0.jar", dep)
client = rd("client.jar")
patched = "[net.neoforged:neoforge:%s:client]" % V
profile = {
    "spec": 1, "profile": "NeoForge", "version": f"neoforge-{V}", "minecraft": GAME,
    "json": "/version.json", "path": None, "icon": "", "logo": "/big_logo.png",
    "data": {
        "PATCHED": {"client": patched, "server": "[net.neoforged:neoforge:%s:server]" % V},
        "PATCHED_SHA": {"client": "'%s'" % sha1(client), "server": "'0'"},
        "BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"},
    },
    "processors": [
        {"sides": ["server"], "jar": "net.neoforged.installertools:server-only:1.0", "args": ["--fail"]},
        {"jar": "net.neoforged.installertools:fake-patcher:1.0", "classpath": ["com.example:patch-dep:1.0"],
         "args": ["--input", "{MINECRAFT_JAR}", "--patch", "{BINPATCH}", "--output", "{PATCHED}", "--side", "{SIDE}"],
         "outputs": {"{PATCHED}": "{PATCHED_SHA}"}},
    ],
    "libraries": [
        {"name": "net.neoforged.installertools:fake-patcher:1.0",
         "downloads": {"artifact": {"path": "net/neoforged/installertools/fake-patcher/1.0/fake-patcher-1.0.jar", "url": ""}}},
        {"name": "com.example:patch-dep:1.0",
         "downloads": {"artifact": {"path": "com/example/patch-dep/1.0/patch-dep-1.0.jar", **dep_info}}},
    ],
}
universal_path = f"net/neoforged/neoforge/{V}/neoforge-{V}-universal.jar"
version = {
    "id": f"neoforge-{V}", "inheritsFrom": GAME, "type": "release",
    "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
    "arguments": {
        "game": ["--launchTarget", "forgeclient"],
        "jvm": ["-DlibraryDirectory=${library_directory}", "-DignoreList=client-extra,${version_name}.jar",
                "-p", "${library_directory}/" + universal_path],
    },
    "libraries": [
        {"name": f"net.neoforged:neoforge:{V}:universal", "downloads": {"artifact": {"path": universal_path, "url": ""}}},
        {"name": f"net.neoforged:neoforge:{V}:client",
         "downloads": {"artifact": {"path": f"net/neoforged/neoforge/{V}/neoforge-{V}-client.jar", "url": ""}}},
    ],
}
buf = io.BytesIO()
with zipfile.ZipFile(buf, "w") as z:
    z.writestr("install_profile.json", json.dumps(profile))
    z.writestr("version.json", json.dumps(version))
    z.writestr("data/client.lzma", "binary-patches")
    z.writestr("data/server.lzma", "server-patches")
    z.writestr("maven/net/neoforged/installertools/fake-patcher/1.0/fake-patcher-1.0.jar", rd("patcher.jar"))
    z.writestr("maven/" + universal_path, rd("neoforge-universal.jar"))
installer = buf.getvalue()
irel = f"neo-maven/net/neoforged/neoforge/{V}/neoforge-{V}-installer.jar"
put(irel, installer)
put(irel + ".sha1", sha1(installer).encode())
put("neo-maven/net/neoforged/neoforge/maven-metadata.xml", f"""<?xml version="1.0" encoding="UTF-8"?>
<metadata><groupId>net.neoforged</groupId><artifactId>neoforge</artifactId>
<versioning><latest>{V}</latest><release>{V}</release>
<versions><version>21.1.77</version><version>{V}</version></versions></versioning></metadata>""".encode())
print("ok")
