# Writes and shows a servers.dat for multiplayer.sh, with NBT code of its
# own so that Ferrite's is not checked against itself.
#   servers_dat.py game <file>   a list as the game writes it
#   servers_dat.py show <file>   one line per entry, hidden ones included
import struct, sys

def text(s): b = s.encode(); return struct.pack(">H", len(b)) + b
def tag(kind, name, data): return bytes([kind]) + text(name) + data
def string(name, value): return tag(8, name, text(value))
def byte(name, value): return tag(1, name, struct.pack(">b", value))
def number(name, value): return tag(3, name, struct.pack(">i", value))

def game():
    icon = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
    entries = [
        string("name", "§aHome") + string("ip", "home.example") + string("icon", icon)
            + byte("acceptTextures", 1) + number("acceptedCodeOfConduct", 1234) + byte("hidden", 0),
        string("name", "Friends") + string("ip", "friends.example:25570") + byte("hidden", 0),
        string("name", "Minecraft Server") + string("ip", "direct.example") + byte("hidden", 1),
    ]
    body = bytes([10]) + struct.pack(">i", len(entries)) + b"".join(e + b"\0" for e in entries)
    return bytes([10]) + text("") + tag(9, "servers", body) + b"\0"

def show(data):
    at = 0
    def take(n):
        nonlocal at
        at += n
        assert at <= len(data), "cut short"
        return data[at - n:at]
    def word(): return take(struct.unpack(">H", take(2))[0]).decode()
    def value(kind):
        if kind == 1: return struct.unpack(">b", take(1))[0]
        if kind == 3: return struct.unpack(">i", take(4))[0]
        if kind == 8: return word()
        if kind == 9:
            of, n = take(1)[0], struct.unpack(">i", take(4))[0]
            return [value(of) for _ in range(n)]
        if kind == 10:
            out = {}
            while (k := take(1)[0]) != 0:
                name = word()
                out[name] = value(k)
            return out
        raise SystemExit(f"unexpected type {kind}")
    assert take(1) == b"\x0a" and word() == ""
    root = value(10)
    assert at == len(data), "data after the end"
    for s in root["servers"]:
        rest = sorted(f"{k}={'...' if k == 'icon' else v}" for k, v in s.items() if k not in ("name", "ip"))
        print(" | ".join([s["name"], s["ip"], *rest]))

if sys.argv[1] == "game":
    open(sys.argv[2], "wb").write(game())
else:
    show(open(sys.argv[2], "rb").read())
