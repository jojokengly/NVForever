"""Test plugins for the original game: each changes one value of one light, nothing else.

    python tools/capture/emittance_fade/make_plugins.py <folder with FalloutNV.esm> <output folder>

The plugins hold an altered copy of a game record: keep them out of the repository and out of
posts, and remove them from the Data folder after the pictures.
"""
import struct
import sys
import zlib
from pathlib import Path

# Name: light, subrecord, offset in it, struct format, new value (made up, not a record's).
PLUGINS = {
    "L2_fade0": (0x001759D6, b"FNAM", 0, "<f", (0.0,)),  # FreesideLight
    "L6_fade4": (0x001759D6, b"FNAM", 0, "<f", (4.0,)),
    "L5_blue": (0x001759D6, b"DATA", 8, "<4B", (40, 80, 254, 0)),
}


def light(plugin, form):
    """A LIGH's flags, the rest of its header and its body, from its top-level group."""
    at, end = 24 + struct.unpack_from("<I", plugin, 4)[0], len(plugin)
    while at < end:
        size = struct.unpack_from("<I", plugin, at + 4)[0]
        if plugin[at + 8 : at + 12] == b"LIGH":
            p = at + 24
            while p < at + size:
                n, flags, fid = struct.unpack_from("<III", plugin, p + 4)
                if fid == form:
                    body = plugin[p + 24 : p + 24 + n]
                    if flags & 0x40000:
                        body, flags = zlib.decompress(body[4:]), flags & ~0x40000
                    return flags, plugin[p + 12 : p + 24], bytearray(body)
                p += 24 + n
        at += size
    raise SystemExit(f"light {form:08X} not found")


def change(body, name, offset, fmt, new):
    at = 0
    while at < len(body):
        n = struct.unpack_from("<H", body, at + 4)[0]
        if body[at : at + 4] == name:
            struct.pack_into(fmt, body, at + 6 + offset, *new)
            return
        at += 6 + n
    raise SystemExit(f"{name.decode()} not found")


def sub(name, data):
    return name + struct.pack("<H", len(data)) + data


def main(data, out):
    plugin = (Path(data) / "FalloutNV.esm").read_bytes()
    for name, (form, field, offset, fmt, new) in PLUGINS.items():
        flags, tail, body = light(plugin, form)
        change(body, field, offset, fmt, new)
        record = b"LIGH" + struct.pack("<II", len(body), flags) + tail + body
        group = b"GRUP" + struct.pack("<I4siII", 24 + len(record), b"LIGH", 0, 0, 0) + record
        head = sub(b"HEDR", struct.pack("<fiI", 1.34, 2, 0x800)) + sub(b"CNAM", b"test\0")
        head += sub(b"MAST", b"FalloutNV.esm\0") + sub(b"DATA", bytes(8))
        (Path(out) / f"{name}.esp").write_bytes(b"TES4" + struct.pack("<IIIIHH", len(head), 0, 0, 0, 15, 0) + head + group)
        print(f"{name}: light {form:08X} {field.decode()}+{offset}: {new}")


if __name__ == "__main__":
    main(*sys.argv[1:])
