# Writes a world as the game leaves it, for worlds.sh, with NBT code of its
# own so that Ferrite's is not checked against itself.
#   level_dat.py <saves folder> <folder> <name in the game> <last played, seconds> [version]
import gzip, os, struct, sys

def text(s): b = s.encode(); return struct.pack(">H", len(b)) + b
def tag(kind, name, data): return bytes([kind]) + text(name) + data
def group(name, *fields): return tag(10, name, b"".join(fields) + b"\0")

saves, folder, name, played = sys.argv[1:5]
data = [
    tag(8, "LevelName", text(name)),
    tag(4, "LastPlayed", struct.pack(">q", int(played) * 1000)),
    tag(3, "GameType", struct.pack(">i", 0)),
    tag(1, "hardcore", b"\0"),
    group("Player", tag(9, "Pos", bytes([6]) + struct.pack(">iddd", 3, 0.5, 64.0, 0.5))),
]
if len(sys.argv) > 5:
    data.append(group("Version", tag(8, "Name", text(sys.argv[5])), tag(3, "Id", struct.pack(">i", 3955))))
world = os.path.join(saves, folder)
os.makedirs(world, exist_ok=True)
with gzip.open(os.path.join(world, "level.dat"), "wb") as f:
    f.write(group("", group("Data", *data)))
