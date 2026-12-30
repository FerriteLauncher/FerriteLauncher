# Builds a fake download mirror (manifest, version JSON, jars, assets,
# Java runtime) that mimics the layout of the official servers.
# Usage: make_mirror.py <real java> <output dir> <base url> <jars dir>
import hashlib, json, os, shutil, sys
base = sys.argv[3]
www = sys.argv[2]
real_java = sys.argv[1]
jars = sys.argv[4]
# As Mojang names this system, and another one.
system = {"win32": "windows", "darwin": "osx"}.get(sys.platform, "linux")
elsewhere = "linux" if system == "windows" else "windows"
def put(rel, data):
    p = os.path.join(www, rel); os.makedirs(os.path.dirname(p), exist_ok=True)
    open(p, "wb").write(data)
    return {"sha1": hashlib.sha1(data).hexdigest(), "size": len(data), "url": f"{base}/{rel}"}
rd = lambda p: open(p, "rb").read()
client = put("objects/client.jar", rd(os.path.join(jars, "client.jar")))
lib = put("maven/com/example/lib/1.0/lib-1.0.jar", rd(os.path.join(jars, "lib.jar")))
nat = put(f"maven/com/example/natives/1.0/natives-1.0-natives-{system}.jar", rd(os.path.join(jars, "natives.jar")))
log = put("objects/client-1.12.xml", b"<Configuration/>")
obj = b"{\"menu.singleplayer\": \"Singleplayer\"}"
h = hashlib.sha1(obj).hexdigest()
put(f"resources/{h[:2]}/{h}", obj)
index = json.dumps({"objects": {"minecraft/lang/en_us.json": {"hash": h, "size": len(obj)}}}).encode()
idx = put("indexes/e2e.json", index)
version = {
  "id": "e2e-1.0", "type": "release", "mainClass": "net.minecraft.client.main.Main",
  "assetIndex": {"id": "e2e", **idx, "totalSize": len(obj)}, "assets": "e2e",
  "downloads": {"client": client},
  "javaVersion": {"component": "fake-runtime", "majorVersion": 99},
  "logging": {"client": {"argument": "-Dlog4j.configurationFile=${path}", "file": {"id": "client-1.12.xml", **log}, "type": "log4j2-xml"}},
  "arguments": {
    "game": ["--username", "${auth_player_name}", "--version", "${version_name}", "--gameDir", "${game_directory}",
             "--assetsDir", "${assets_root}", "--assetIndex", "${assets_index_name}", "--uuid", "${auth_uuid}",
             "--accessToken", "${auth_access_token}", "--userType", "${user_type}", "--versionType", "${version_type}",
             {"rules": [{"action": "allow", "features": {"has_custom_resolution": True}}], "value": ["--width", "${resolution_width}", "--height", "${resolution_height}"]},
             {"rules": [{"action": "allow", "features": {"is_quick_play_singleplayer": True}}], "value": ["--quickPlaySingleplayer", "${quickPlaySingleplayer}"]},
             {"rules": [{"action": "allow", "features": {"is_quick_play_multiplayer": True}}], "value": ["--quickPlayMultiplayer", "${quickPlayMultiplayer}"]}],
    "jvm": [{"rules": [{"action": "allow", "os": {"name": "osx"}}], "value": ["-XstartOnFirstThread"]},
            "-Djava.library.path=${natives_directory}", "-Dminecraft.launcher.brand=${launcher_name}", "-cp", "${classpath}"]},
  "libraries": [
    {"name": "com.example:lib:1.0", "downloads": {"artifact": {"path": "com/example/lib/1.0/lib-1.0.jar", **lib}}},
    {"name": "com.example:natives:1.0", "downloads": {"classifiers": {f"natives-{system}": {"path": f"com/example/natives/1.0/natives-1.0-natives-{system}.jar", **nat}}},
     "natives": {system: f"natives-{system}"}, "extract": {"exclude": ["META-INF/"]}},
    {"name": f"com.example:{elsewhere}-only:1.0", "rules": [{"action": "allow", "os": {"name": elsewhere}}],
     "downloads": {"artifact": {"path": "x.jar", "url": f"{base}/does-not-exist.jar", "sha1": "0"*40, "size": 1}}}
  ]
}
vbytes = json.dumps(version).encode()
v = put("versions/e2e-1.0.json", vbytes)
# A second game version (same files), for changing a profile's version.
v2 = put("versions/e2e-2.0.json", json.dumps({**version, "id": "e2e-2.0"}).encode())
# Versions without Quick Play, for joining a server: one that takes --server
# (as 1.6 to 1.19.4) and one that takes the player's name first (before 1.6).
before = [a for a in version["arguments"]["game"] if "quickPlay" not in json.dumps(a)]
v_server = put("versions/e2e-server-option.json", json.dumps({**version, "id": "e2e-server-option",
    "arguments": {**version["arguments"], "game": before}}).encode())
# A version that reads escapes in a world's folder, as 1.20.2 and later
# (told by the number of the asset index).
v_escapes = put("versions/e2e-escapes.json", json.dumps({**version, "id": "e2e-escapes",
    "assetIndex": {**version["assetIndex"], "id": "17"}, "assets": "17"}).encode())
unstructured = {k: x for k, x in version.items() if k != "arguments"}
v_first = put("versions/e2e-name-first.json", json.dumps({**unstructured, "id": "e2e-name-first",
    "minecraftArguments": "${auth_player_name} ${auth_session} --gameDir ${game_directory}"}).encode())
# A version with a library of Mojang that asks Minecraft's services.
authlib = put("maven/com/mojang/authlib/9.0/authlib-9.0.jar", rd(os.path.join(jars, "authlib.jar")))
v_authlib = put("versions/e2e-authlib.json", json.dumps({**version, "id": "e2e-authlib", "libraries": version["libraries"] + [
    {"name": "com.mojang:authlib:9.0", "downloads": {"artifact": {"path": "com/mojang/authlib/9.0/authlib-9.0.jar", **authlib}}}]}).encode())
# Another version of the game's library (with its checksum, as Maven
# repositories publish it) and an extra library (without), for library
# overrides.
lib2 = rd(os.path.join(jars, "lib2.jar"))
put("maven/com/example/lib/2.0/lib-2.0.jar", lib2)
put("maven/com/example/lib/2.0/lib-2.0.jar.sha1", hashlib.sha1(lib2).hexdigest().encode())
put("maven/com/example/extra/1.0/extra-1.0.jar", rd(os.path.join(jars, "lib.jar")))
manifest = {"latest": {"release": "e2e-1.0", "snapshot": "e2e-1.0"},
            "versions": [{"id": "e2e-1.0", "type": "release", "url": v["url"], "sha1": v["sha1"], "time": "t", "releaseTime": "t"},
                         {"id": "e2e-2.0", "type": "release", "url": v2["url"], "sha1": v2["sha1"], "time": "t", "releaseTime": "t"},
                         {"id": "e2e-server-option", "type": "release", "url": v_server["url"], "sha1": v_server["sha1"], "time": "t", "releaseTime": "t"},
                         {"id": "e2e-escapes", "type": "release", "url": v_escapes["url"], "sha1": v_escapes["sha1"], "time": "t", "releaseTime": "t"},
                         {"id": "e2e-authlib", "type": "release", "url": v_authlib["url"], "sha1": v_authlib["sha1"], "time": "t", "releaseTime": "t"},
                         {"id": "e2e-name-first", "type": "release", "url": v_first["url"], "sha1": v_first["sha1"], "time": "t", "releaseTime": "t"}]}
put("manifest.json", json.dumps(manifest).encode())
# Fake Mojang runtime: bin/java is a wrapper around the system JVM.
wrapper = f"#!/bin/sh\nexec {real_java} \"$@\"\n".encode()
j = put("runtime/bin/java", wrapper)
rman = json.dumps({"files": {"bin": {"type": "directory"},
  "bin/java": {"type": "file", "executable": True, "downloads": {"raw": j}}}}).encode()
rm = put("runtime/manifest.json", rman)
put("runtime/all.json", json.dumps({"linux": {"fake-runtime": [{"availability": {"group": 1, "progress": 100}, "manifest": rm, "version": {"name": "fake", "released": "t"}}]}}).encode())
print("ok")
