"""Fake Modrinth (API v2) and CurseForge (Core API v1) servers for the
end-to-end test of `ferrite mod`.

Usage: python3 -I fake_mod_api.py <port>

Modrinth lives under /modrinth/v2, CurseForge under /cf, jar files under
/files. Only the endpoints and fields the launcher uses are served, with
the filtering the real services do (loader, game version, API key).
"""

import hashlib
import io
import json
import sys
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlsplit

PORT = int(sys.argv[1])
BASE = f"http://127.0.0.1:{PORT}"
CF_KEY = "test-key"

FILES = {}


def fabric_jar(mod_id, version, depends=None):
    """A jar with a fabric.mod.json, so the launcher can read its mod id
    and the mods it requires."""
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        z.writestr("fabric.mod.json", json.dumps({
            "schemaVersion": 1, "id": mod_id, "version": version, "depends": depends or {}}))
    return buf.getvalue()


def jar(name, body=None):
    """Serve a file under /files/<name>; by default a mod jar whose id is
    the file name without its version."""
    if body is None:
        body = fabric_jar(name.rsplit("-", 1)[0].lower(), "1.0")
    FILES[name] = body
    return body


def mr_version(vid, project, number, date, filename, loaders=("fabric",), deps=(), sha1=None, vtype="release", body=None):
    data = jar(filename.replace("/", "_"), body)
    return {
        "id": vid,
        "project_id": project,
        "name": f"{project} {number}",
        "version_number": number,
        "version_type": vtype,
        "game_versions": ["1.21.1"],
        "loaders": list(loaders),
        "date_published": date,
        "files": [{
            "url": f"{BASE}/files/{filename.replace('/', '_')}",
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
}
MR_VERSIONS = [
    mr_version("v1", "P1", "1.0", "2024-01-01T00:00:00Z", "fastmod-1.0.jar",
               deps=[{"project_id": "P2", "version_id": None, "dependency_type": "required"}]),
    mr_version("v2", "P1", "2.0", "2024-02-01T00:00:00Z", "fastmod-2.0.jar",
               deps=[{"project_id": "P2", "version_id": None, "dependency_type": "required"}]),
    mr_version("l1", "P2", "1.0", "2024-01-01T00:00:00Z", "fablib-1.0.jar"),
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
]


def cf_file(fid, mod, name, deps=(), url=True, body=None):
    data = jar(name, body)
    return {
        "id": fid, "gameId": 432, "modId": mod, "isAvailable": True,
        "displayName": name[:-4], "fileName": name, "releaseType": 1, "fileStatus": 4,
        "hashes": [{"value": hashlib.sha1(data).hexdigest(), "algo": 1},
                   {"value": hashlib.md5(data).hexdigest(), "algo": 2}],
        "fileDate": "2024-03-01T00:00:00Z", "fileLength": len(data),
        "downloadUrl": f"{BASE}/files/{name}" if url else None,
        "gameVersions": ["1.21.1", "Fabric", "Client"],
        "dependencies": [{"modId": d, "relationType": 3} for d in deps],
    }


def cf_mod(mid, slug, name, allow=True):
    return {"id": mid, "gameId": 432, "classId": 6, "name": name, "slug": slug,
            "summary": f"{name} summary", "downloadCount": 1000.0,
            "authors": [{"id": 1, "name": "someone", "url": ""}],
            "links": {"websiteUrl": f"https://www.curseforge.com/minecraft/mc-mods/{slug}"},
            "allowModDistribution": allow}


CF_MODS = {100: cf_mod(100, "cf-mod", "CF Mod"), 200: cf_mod(200, "cf-lib", "CF Lib"),
           300: cf_mod(300, "locked", "Locked Mod", allow=False),
           400: cf_mod(400, "cf-only-lib", "CF Only Lib")}
CF_FILES = {100: [cf_file(1001, 100, "cf-mod-1.0.jar", deps=[200])],
            200: [cf_file(2001, 200, "cf-lib-1.0.jar")],
            300: [cf_file(3001, 300, "locked-1.0.jar", url=False)],
            400: [cf_file(4001, 400, "cf-only-lib-2.0.jar", body=fabric_jar("cf_only_lib", "2.0"))]}
CF_LOADER = {"4": "fabric", "6": "neoforge"}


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
        if parts[:2] == ["modrinth", "v2"]:
            if not self.headers.get("User-Agent", "").startswith("ferrite/"):
                return self.send(400, {"error": "bad_request", "description": "set a User-Agent"})
            return self.modrinth(parts[2:], q)
        if parts[:2] == ["cf", "v1"]:
            if self.headers.get("x-api-key") != CF_KEY:
                return self.send(403, b"Forbidden", "text/plain")
            return self.curseforge(parts[2:], q)
        self.send(404, {"error": "not_found"})

    def modrinth(self, p, q):
        if p == ["search"]:
            facets = json.loads(q["facets"])
            flat = [f for group in facets for f in group]
            loader = next(f.split(":", 1)[1] for f in flat if f.startswith("categories:"))
            game = next(f.split(":", 1)[1] for f in flat if f.startswith("versions:"))
            text = q.get("query", "").lower()
            hits = []
            for proj in MR_PROJECTS.values():
                vs = [v for v in MR_VERSIONS if v["project_id"] == proj["id"]
                      and loader in v["loaders"] and game in v["game_versions"]]
                if vs and text in proj["title"].lower():
                    hits.append({"project_id": proj["id"], "slug": proj["slug"], "title": proj["title"],
                                 "description": proj["description"], "author": "dev",
                                 "downloads": proj["downloads"]})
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
                      and all(l in v["loaders"] for l in loaders)
                      and all(g in v["game_versions"] for g in games)]
                return self.send(200, vs)
        if len(p) == 2 and p[0] == "version":
            v = next((v for v in MR_VERSIONS if v["id"] == p[1]), None)
            return self.send(200, v) if v else self.send(404, {"error": "not_found"})
        self.send(404, {"error": "not_found"})

    def curseforge(self, p, q):
        if p == ["mods", "search"]:
            assert q["gameId"] == "432" and q["classId"] == "6"
            if "slug" in q:
                data = [m for m in CF_MODS.values() if m["slug"] == q["slug"]]
                return self.send(200, {"data": data, "pagination": {"totalCount": len(data)}})
            loader = CF_LOADER[q["modLoaderType"]]
            text = q.get("searchFilter", "").lower()
            data = [m for mid, m in CF_MODS.items() if text in m["name"].lower()
                    and any(q["gameVersion"] in f["gameVersions"]
                            and loader in [g.lower() for g in f["gameVersions"]] for f in CF_FILES[mid])]
            return self.send(200, {"data": data, "pagination": {"index": 0, "pageSize": 50,
                                                                 "resultCount": len(data), "totalCount": len(data)}})
        if len(p) >= 2 and p[0] == "mods" and p[1].isdigit() and int(p[1]) in CF_MODS:
            mid = int(p[1])
            if len(p) == 2:
                return self.send(200, {"data": CF_MODS[mid]})
            if p[2:] == ["files"]:
                loader = CF_LOADER.get(q.get("modLoaderType", ""), "")
                files = [f for f in CF_FILES[mid] if q.get("gameVersion") in f["gameVersions"]
                         and loader in [g.lower() for g in f["gameVersions"]]]
                return self.send(200, {"data": files, "pagination": {"totalCount": len(files)}})
            if len(p) == 4 and p[2] == "files":
                f = next((f for f in CF_FILES[mid] if str(f["id"]) == p[3]), None)
                return self.send(200, {"data": f}) if f else self.send(404, b"", "text/plain")
        self.send(404, b"", "text/plain")


ThreadingHTTPServer(("127.0.0.1", PORT), Handler).serve_forever()
