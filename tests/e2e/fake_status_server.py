#!/usr/bin/env python3
"""A Minecraft server that only answers the game's server list.

    fake_status_server.py PORT_FILE

Listens on a free port of this computer and writes its number to PORT_FILE.
"""
import base64
import json
import socket
import struct
import sys
import zlib


def png(edge):
    def chunk(kind, data):
        crc = zlib.crc32(kind + data)
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)

    header = struct.pack(">IIBBBBB", edge, edge, 8, 2, 0, 0, 0)
    rows = (b"\0" + b"\x40\xa0\x40" * edge) * edge
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


STATUS = {
    "version": {"name": "Fake 1.21.1", "protocol": 767},
    "players": {"online": 3, "max": 20, "sample": [{"name": "Alex", "id": ""}]},
    # An escape sequence, which must not reach the terminal.
    "description": {
        "text": "Hello \x1b[31m",
        "extra": [{"text": "there", "color": "gold"}, "\n§aSecond line"],
    },
    "favicon": "data:image/png;base64," + base64.b64encode(png(64)).decode(),
}


def var_int(n):
    out = b""
    while n >= 0x80:
        out += bytes([n & 0x7F | 0x80])
        n >>= 7
    return out + bytes([n])


def packet(body):
    return var_int(len(body)) + body


def read_packet(stream):
    length = shift = 0
    while True:
        b = stream.read(1)[0]
        length |= (b & 0x7F) << shift
        shift += 7
        if not b & 0x80:
            return stream.read(length)


def serve(stream):
    hello = read_packet(stream)
    assert hello[0] == 0 and hello[-1] == 1, hello
    assert read_packet(stream) == b"\0"
    text = json.dumps(STATUS).encode()
    stream.write(packet(b"\0" + var_int(len(text)) + text))
    stream.flush()
    stream.write(packet(read_packet(stream)))
    stream.flush()


with socket.create_server(("127.0.0.1", 0)) as server:
    with open(sys.argv[1], "w", newline="\n") as f:
        print(server.getsockname()[1], file=f)
    while True:
        connection, _ = server.accept()
        with connection, connection.makefile("rwb") as both:
            try:
                serve(both)
            except (OSError, IndexError) as e:
                print("fake status server:", repr(e), file=sys.stderr)
