"""Generate the authored Royal Crimson & Gold cape NIF + DDS and optionally stage its armor in a smoke home."""

import argparse
import math
from pathlib import Path
from struct import pack

HERE = Path(__file__).resolve().parent
MODEL = "nvf_smoke/cape.nif"
TEXTURE = "nvf_smoke/cape_crimson_gold.dds"
TEXTURE_NIF_PATH = r"textures\nvf_smoke\cape_crimson_gold.dds"
PLUGIN = "NVFCapeSmoke.esp"
NONE = 0xFFFFFFFF
IDENTITY = (1, 0, 0, 0, 1, 0, 0, 0, 1)
# In FNV Bip01 Spine2 local coordinates: +X = UP (shoulders), -X = DOWN (feet),
# -Y = BACK (behind the wearer), +Y = FRONT (chest), +-Z = left/right across shoulders.
HANG = (-15.0, -3.8, 0.0)
STRINGS = (
    "Cape root", "Bip01 Spine2", "Cape1", "Cape2", "Cape3", "Cape4",
    "Cape mesh", "stiffness", "damping", "gravity", "material", "cloth", "segments",
)


def words(*values):
    return pack(f"<{len(values)}I", *values)


def shorts(*values):
    return pack(f"<{len(values)}H", *values)


def floats(*values):
    return pack(f"<{len(values)}f", *values)


def text(value):
    value = value.encode("ascii")
    return words(len(value)) + value


def cape_dds(size: int = 512) -> bytes:
    """Paint a 512x512 Royal Crimson & Gold woven cape with trim borders and a Mojave gear emblem (RGBA8 DDS)."""
    pixels = bytearray(size * size * 4)
    cx, cy = 0.5, 0.44
    for y in range(size):
        v = y / (size - 1)
        for x in range(size):
            u = x / (size - 1)
            weave = 0.94 + 0.06 * math.sin(x * 1.15) * math.cos(y * 1.15)
            fold = 0.88 + 0.12 * math.cos((u - 0.5) * math.pi * 6.0)
            hem_darken = 1.0 - 0.30 * (v ** 2.2)

            r = 165.0 * weave * fold * hem_darken
            g = 24.0 * weave * fold * hem_darken
            b = 30.0 * weave * fold * hem_darken

            border_side = u < 0.075 or u > 0.925
            inner_piping = (0.095 < u < 0.115 or 0.885 < u < 0.905) and v < 0.90
            border_bottom = v > 0.915
            bottom_piping = (0.875 < v < 0.895) and (0.075 <= u <= 0.925)
            collar_trim = v < 0.055

            dx = u - cx
            dy = v - cy
            dist = math.hypot(dx, dy)
            ang = math.atan2(dy, dx)
            gear_teeth = 0.155 + 0.024 * (1.0 if math.sin(ang * 10.0) > 0.15 else -0.6)
            emblem_ring = 0.115 < dist < gear_teeth
            emblem_core = dist < 0.055
            emblem_rays = (0.065 < dist < 0.105) and (abs(math.sin(ang * 5.0)) < 0.22)

            if (
                border_side
                or border_bottom
                or collar_trim
                or inner_piping
                or bottom_piping
                or emblem_ring
                or emblem_core
                or emblem_rays
            ):
                gold_shade = (0.90 + 0.10 * weave) * fold * (1.0 - 0.18 * v)
                r = 224.0 * gold_shade
                g = 178.0 * gold_shade
                b = 62.0 * gold_shade
            elif dist < 0.115:
                med = 0.88 * fold
                r = 28.0 * med
                g = 34.0 * med
                b = 54.0 * med

            idx = (y * size + x) * 4
            pixels[idx] = max(0, min(255, int(r)))
            pixels[idx + 1] = max(0, min(255, int(g)))
            pixels[idx + 2] = max(0, min(255, int(b)))
            pixels[idx + 3] = 255

    ddsd_flags = 0x1 | 0x2 | 0x4 | 0x8 | 0x1000
    pitch = size * 4
    pf = pack("<8I", 32, 0x41, 0, 32, 0x000000FF, 0x0000FF00, 0x00FF0000, 0xFF000000)
    header = (
        b"DDS "
        + pack("<7I11I", 124, ddsd_flags, size, size, pitch, 0, 1, *([0] * 11))
        + pf
        + pack("<5I", 0x1000, 0, 0, 0, 0)
    )
    return header + bytes(pixels)


def av_object(name, position=(0, 0, 0), extras=(), props=()):
    return (
        words(name, len(extras), *extras, NONE, 14)  # controller, flags
        + floats(*position, *IDENTITY, 1)
        + words(len(props), *props, NONE)  # properties, collision
    )


def node(name, children=(), position=(0, 0, 0), extras=()):
    return av_object(name, position, extras) + words(len(children), *children, 0)


def geometry():
    rows = 5
    vertices = []
    uvs = []
    for row in range(rows):
        t = row / (rows - 1)
        half_w = 15.5 + 7.5 * t
        x = 12.0 + row * HANG[0]
        y = -10.5 + row * HANG[1]
        vertices.append((x, y, -half_w))
        uvs.append((0.0, t))
        vertices.append((x, y, half_w))
        uvs.append((1.0, t))
    return (
        words(0) + shorts(len(vertices)) + bytes((0, 0, 1))   # group, flags, vertices
        + b"".join(floats(*point) for point in vertices)
        + shorts(1) + bytes((1,))                              # num_uv_sets = 1, normals
        + floats(*((0.15, -1.0, 0.0) * len(vertices)))
        + floats(-18.0, -18.0, 0.0, 65.0) + bytes((1,))        # bounds, vertex colors
        + floats(*((1.0, 1.0, 1.0, 1.0) * len(vertices)))
        + b"".join(floats(u, v) for u, v in uvs)               # UV set 0
        + shorts(0) + words(NONE)                              # consistency, other data
        + shorts(len(vertices) - 2, 1, len(vertices))
        + bytes((1,)) + shorts(*range(len(vertices)))          # one triangle strip
    )


def skin_data():
    def transform(row):
        return floats(*IDENTITY, *(row * v for v in HANG), 1)

    return (
        transform(0) + words(5) + bytes((1,))
        + b"".join(
            transform(-row) + floats(0, 0, 0, 28) + shorts(2)
            + shorts(row * 2) + floats(1) + shorts(row * 2 + 1) + floats(1)
            for row in range(5)
        )
    )


def bs_shader_texture_set(diffuse_path: str):
    slots = [diffuse_path, "", "", "", "", ""]
    return words(len(slots)) + b"".join(text(s) for s in slots)


def bs_shader_pp_lighting_property(tex_set_idx: int):
    # SF_Skinned (bit 1) | SF_ZBuffer_Test (bit 31); SF2_ZBuffer_Write (bit 0)
    shader_flags = (1 << 1) | (1 << 31)
    shader_flags_2 = 1 << 0
    return (
        words(NONE, 0, NONE)
        + shorts(1)
        + words(1, shader_flags, shader_flags_2)
        + floats(1.0)
        + words(3)                 # texture_clamp_mode = WRAP_S_WRAP_T
        + words(tex_set_idx)
        + floats(0.0)
        + words(0)
        + floats(0.0, 1.0)
    )


def ni_stencil_property():
    # NIF 20.2.0.7: NiObjectNET + flags (DRAW_BOTH = 19840 / 0x4D80) + ref + mask
    return words(NONE, 0, NONE) + shorts(19840) + words(0, 0xFFFFFFFF)


def cape_nif():
    blocks = [
        ("NiNode", node(0, (1, 6), extras=(10, 11, 12, 13, 14))),
        ("NiNode", node(1, (2,))),
        *[("NiNode", node(i, (i + 1,) if i < 5 else (), HANG)) for i in range(2, 6)],
        ("NiTriStrips", av_object(6, props=(15, 17)) + words(7, 8, 0, NONE) + bytes((0,))),
        ("NiTriStripsData", geometry()),
        ("NiSkinInstance", words(9, NONE, 0, 5, 1, 2, 3, 4, 5)),
        ("NiSkinData", skin_data()),
        ("NiFloatExtraData", words(7) + floats(0.75)),
        ("NiFloatExtraData", words(8) + floats(0.125)),
        ("NiFloatExtraData", words(9) + floats(368)),
        ("NiStringExtraData", words(10, 11)),
        ("NiIntegerExtraData", words(12, 4)),
        ("BSShaderPPLightingProperty", bs_shader_pp_lighting_property(16)),
        ("BSShaderTextureSet", bs_shader_texture_set(TEXTURE_NIF_PATH)),
        ("NiStencilProperty", ni_stencil_property()),
    ]
    types = sorted({kind for kind, _ in blocks})
    return (
        b"Gamebryo File Format, Version 20.2.0.7\n"
        + words(0x14020007) + bytes((1,)) + words(11, len(blocks), 34)
        + bytes((1, 0)) * 3                                  # Bethesda header strings
        + shorts(len(types)) + b"".join(map(text, types))
        + shorts(*(types.index(kind) for kind, _ in blocks))
        + words(*(len(payload) for _, payload in blocks))
        + words(len(STRINGS), max(map(len, STRINGS)))
        + b"".join(map(text, STRINGS)) + words(0)            # groups
        + b"".join(payload for _, payload in blocks)
        + words(1, 0)                                        # one root, block zero
    )


def cape_plugin():
    def sub(signature, payload):
        return signature + shorts(len(payload)) + payload

    def record(signature, form_id, payload):
        return signature + words(len(payload), 0, form_id, 0) + shorts(15, 0) + payload

    header = record(
        b"TES4", 0,
        sub(b"HEDR", floats(1.34) + words(1, 0x801))
        + sub(b"MAST", b"FalloutNV.esm\0") + sub(b"DATA", bytes(8)),
    )
    armor = record(
        b"ARMO", 0x01000800,
        sub(b"EDID", b"NVFSmokeCape\0")
        + sub(b"FULL", b"Synthetic Smoke Cape\0")
        + sub(b"BMDT", words(1 << 7, 0))                    # backpack slot
        + sub(b"MODL", MODEL.encode("ascii") + b"\0")
        + sub(b"MOD3", MODEL.encode("ascii") + b"\0")
        + sub(b"DATA", words(1, 100) + floats(1))
        + sub(b"DNAM", pack("<H2xfI", 0, 0.0, 0)),
    )
    return header + b"GRUP" + words(len(armor) + 24) + b"ARMO" + words(0, 0, 0) + armor


def stage(home):
    """Write only to a dedicated NVForever home, never into game Data."""
    home.mkdir(parents=True)
    mods = home / "mods"
    model = mods / "meshes" / MODEL
    model.parent.mkdir(parents=True)
    model.write_bytes(cape_nif())
    texture = mods / "textures" / TEXTURE
    texture.parent.mkdir(parents=True)
    texture.write_bytes(cape_dds())
    (mods / PLUGIN).write_bytes(cape_plugin())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--stage-home", type=Path)
    args = parser.parse_args()
    if args.stage_home:
        stage(args.stage_home.resolve())
    else:
        (HERE / "cape.nif").write_bytes(cape_nif())
        (HERE / "cape_crimson_gold.dds").write_bytes(cape_dds())
