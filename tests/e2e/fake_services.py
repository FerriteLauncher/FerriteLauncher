#!/usr/bin/env python3
"""A fake of the Minecraft services profile calls, for tests.

Serves one player (token "test-token") with a skin and two owned capes:

  GET    /minecraft/profile
  POST   /minecraft/profile/skins           multipart: variant, file
  DELETE /minecraft/profile/skins/active
  PUT    /minecraft/profile/capes/active    {"capeId": ...}
  DELETE /minecraft/profile/capes/active
  GET    /textures/<name>                   the pictures

And of what the game itself asks them:

  GET    /player/attributes
  POST   /session/minecraft/join            {"accessToken": ...}

Usage: fake_services.py PORT [DEFAULT_SKIN_PNG [CAPE_PNG...]]
Without pictures, plain generated ones are served. Each change is
appended to the log on stderr.

With FAKE_SERVICES_LIST_EARLIER=1 in the environment, the profile also
lists the own skins uploaded before as INACTIVE, newest first. Whether
the real services ever do is not known; by default only the skin in use
is listed.
"""

import hashlib
import json
import os
import struct
import sys
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from socketserver import TCPServer

TOKEN = "test-token"
PLAYER = {"id": "069a79f444e94726a5befca90e38aaf5", "name": "Alex"}


def png(width, height, color_at):
    rows = b"".join(
        b"\0" + b"".join(bytes(color_at(x, y)) for x in range(width)) for y in range(height)
    )

    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
        )

    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


def png_size(data):
    if data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
        return None
    return struct.unpack(">II", data[16:24])


def cape_png(rgb):
    def color(x, y):
        if 1 <= x < 11 and 1 <= y < 17:
            return (*rgb, 255)
        if 12 <= x < 22 and 1 <= y < 17:
            return (90, 90, 90, 255)
        if (x in (0, 11) and 1 <= y < 17) or (y in (0,) and 1 <= x < 22):
            return (60, 60, 60, 255)
        return (0, 0, 0, 0)

    return png(64, 32, color)


textures = {}


def texture(data):
    name = hashlib.sha256(data).hexdigest()[:24]
    textures[name] = data
    return name


args = sys.argv[1:]
port = int(args[0])
default_skin = (
    open(args[1], "rb").read()
    if len(args) > 1
    else png(64, 64, lambda x, y: (200, 150, 110, 255) if y < 16 else (40, 120, 200, 255))
)
cape_files = [open(p, "rb").read() for p in args[2:]]
capes = [
    {"id": "cape-migrator", "alias": "Migrator", "picture": cape_files[0] if cape_files else cape_png((40, 140, 220))},
    {"id": "cape-vanilla", "alias": "Vanilla", "picture": cape_files[1] if len(cape_files) > 1 else cape_png((230, 200, 60))},
]
for c in capes:
    c["texture"] = texture(c["picture"])
default_texture = texture(default_skin)
state = {"skin": None, "variant": "SLIM", "cape": "cape-migrator", "changes": 0, "earlier": []}
LIST_EARLIER = os.environ.get("FAKE_SERVICES_LIST_EARLIER") == "1"


def profile(base):
    if state["skin"] is None:
        skin = {
            "id": "default-skin",
            "state": "ACTIVE",
            "url": f"{base}/textures/{default_texture}",
            "textureKey": default_texture,
            "variant": state["variant"],
            "alias": "ALEX" if state["variant"] == "SLIM" else "STEVE",
        }
    else:
        skin = {
            "id": "own-skin-" + str(state["changes"]),
            "state": "ACTIVE",
            "url": f"{base}/textures/{state['skin']}",
            "textureKey": state["skin"],
            "variant": state["variant"],
        }
    earlier = [
        {
            "id": f"earlier-skin-{i}",
            "state": "INACTIVE",
            "url": f"{base}/textures/{key}",
            "textureKey": key,
            "variant": variant,
        }
        for i, (key, variant) in enumerate(state["earlier"] if LIST_EARLIER else [])
        if key != state["skin"]
    ]
    return {
        **PLAYER,
        "skins": [skin, *earlier],
        "capes": [
            {
                "id": c["id"],
                "state": "ACTIVE" if state["cape"] == c["id"] else "INACTIVE",
                "url": f"{base}/textures/{c['texture']}",
                "alias": c["alias"],
            }
            for c in capes
        ],
        "profileActions": {},
    }


def multipart(content_type, body):
    marker = "boundary="
    if not content_type.startswith("multipart/form-data") or marker not in content_type:
        return None
    boundary = b"--" + content_type.split(marker, 1)[1].strip().encode()
    fields = {}
    for part in body.split(boundary)[1:]:
        if part.startswith(b"--"):
            break
        head, _, value = part.lstrip(b"\r\n").partition(b"\r\n\r\n")
        value = value[: -2] if value.endswith(b"\r\n") else value
        for line in head.decode("latin-1").split("\r\n"):
            if line.lower().startswith("content-disposition"):
                for item in line.split(";"):
                    item = item.strip()
                    if item.startswith('name="'):
                        fields[item[6:-1]] = value
    return fields


class Handler(BaseHTTPRequestHandler):
    def base(self):
        return f"http://{self.headers.get('Host')}"

    def send(self, status, value=None, data=None, kind="application/json"):
        if value is not None:
            data = json.dumps(value).encode()
        data = data or b""
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def authorized(self):
        if self.headers.get("Authorization") != f"Bearer {TOKEN}":
            self.send(401)
            return False
        return True

    def body(self):
        return self.rfile.read(int(self.headers.get("Content-Length") or 0))

    def refuse(self, message):
        self.send(400, {"path": self.path, "errorType": "CONSTRAINT_VIOLATION", "errorMessage": message})

    def do_GET(self):
        if self.path.startswith("/textures/"):
            data = textures.get(self.path[len("/textures/"):])
            return self.send(200, data=data, kind="image/png") if data else self.send(404)
        if self.path == "/minecraft/profile":
            if self.authorized():
                self.send(200, profile(self.base()))
            return
        if self.path == "/player/attributes":
            if self.authorized():
                self.send(200, {})
            return
        self.send(404)

    def do_POST(self):
        if self.path == "/session/minecraft/join":
            joins = json.loads(self.body())["accessToken"] == TOKEN
            print(f"JOIN {'accepted' if joins else 'refused'}", file=sys.stderr, flush=True)
            return self.send(204 if joins else 403)
        if self.path != "/minecraft/profile/skins":
            return self.send(404)
        if not self.authorized():
            return
        fields = multipart(self.headers.get("Content-Type", ""), self.body())
        if not fields or "file" not in fields or "variant" not in fields:
            return self.refuse("expected a multipart body with variant and file")
        variant = fields["variant"].decode().upper()
        if variant not in ("CLASSIC", "SLIM"):
            return self.refuse("variant must be classic or slim")
        if png_size(fields["file"]) not in ((64, 64), (64, 32)):
            return self.refuse("Could not validate image data.")
        if state["skin"] is not None:
            state["earlier"] = [(state["skin"], state["variant"])] + [
                e for e in state["earlier"] if e[0] != state["skin"]
            ][:4]
        state["skin"] = texture(fields["file"])
        state["variant"] = variant
        state["changes"] += 1
        print(f"CHANGE skin uploaded {variant.lower()} {len(fields['file'])} bytes", file=sys.stderr, flush=True)
        self.send(200, profile(self.base()))

    def do_PUT(self):
        if self.path != "/minecraft/profile/capes/active":
            return self.send(404)
        if not self.authorized():
            return
        try:
            cape_id = json.loads(self.body())["capeId"]
        except (ValueError, KeyError, TypeError):
            return self.refuse("expected {capeId}")
        if cape_id not in [c["id"] for c in capes]:
            return self.refuse("profile does not own cape")
        state["cape"] = cape_id
        print(f"CHANGE cape shown {cape_id}", file=sys.stderr, flush=True)
        self.send(200, profile(self.base()))

    def do_DELETE(self):
        if not self.authorized():
            return
        if self.path == "/minecraft/profile/skins/active":
            # The default picture served is Alex's (slim).
            state["skin"] = None
            state["variant"] = "SLIM"
            print("CHANGE skin reset", file=sys.stderr, flush=True)
        elif self.path == "/minecraft/profile/capes/active":
            state["cape"] = None
            print("CHANGE cape hidden", file=sys.stderr, flush=True)
        else:
            return self.send(404)
        self.send(200, profile(self.base()))

    def log_message(self, fmt, *a):
        print("REQUEST " + fmt % a, file=sys.stderr, flush=True)


class Server(ThreadingHTTPServer):
    def server_bind(self):
        # HTTPServer looks its address up in DNS here, which takes macOS
        # many seconds, and nothing can connect until it is done.
        TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address


Server(("127.0.0.1", port), Handler).serve_forever()
