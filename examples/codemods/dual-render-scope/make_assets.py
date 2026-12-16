#!/usr/bin/env python3
"""Generate clean-room 3D B42 Optics scope asset (`assets/b42_scope.glb`).

Produces a binary glTF 2.0 (`.glb`) with two named mesh nodes:
  - `ScopeHousing`: matte dark anodized aluminum ocular housing, inner baffle,
    machined chamfer bevels, main tube, and windage/elevation turret caps.
  - `ScopeLens`: 48-segment circular flat disc recessed inside the ocular bell
    with planar 0..1 UVs facing `+Z` (toward the player's eye) for
    `render_fx.bind_render_camera_to_mesh(cam, mesh, "ScopeLens")`.

Usage:
    python make_assets.py
"""

from __future__ import annotations

import json
import math
import pathlib
import struct
from typing import Sequence

Vec3 = tuple[float, float, float]
Vec2 = tuple[float, float]


def add_lathe_ring_strip(
    positions: list[Vec3],
    normals: list[Vec3],
    uvs: list[Vec2],
    indices: list[int],
    profile: Sequence[tuple[float, float]],
    segments: int = 48,
) -> None:
    """Revolve a 2D (radius, z) profile around the Z axis (+Z toward viewer)."""
    for k in range(len(profile) - 1):
        r0, z0 = profile[k]
        r1, z1 = profile[k + 1]
        dr = r1 - r0
        dz = z1 - z0
        seg_len = math.hypot(dr, dz)
        if seg_len < 1e-6:
            continue
        # Profile runs up the bore and back down the exterior.
        nr = -dz / seg_len
        nz = dr / seg_len
        base = len(positions)
        for i in range(segments + 1):
            theta = (2.0 * math.pi * i) / segments
            ct = math.cos(theta)
            st = math.sin(theta)
            u = i / segments
            positions.append((r0 * ct, r0 * st, z0))
            normals.append((nr * ct, nr * st, nz))
            uvs.append((u, 0.0))
            positions.append((r1 * ct, r1 * st, z1))
            normals.append((nr * ct, nr * st, nz))
            uvs.append((u, 1.0))
        for i in range(segments):
            v0 = base + i * 2
            v1 = v0 + 1
            v2 = v0 + 2
            v3 = v0 + 3
            indices.extend((v0, v1, v2))
            indices.extend((v1, v3, v2))


def add_cylinder_part(
    positions: list[Vec3],
    normals: list[Vec3],
    uvs: list[Vec2],
    indices: list[int],
    center: Vec3,
    axis: str,
    radius: float,
    half_len: float,
    segments: int = 16,
) -> None:
    """Add a closed cylindrical turret cap along X or Y axis."""
    cx, cy, cz = center
    base = len(positions)
    for i in range(segments + 1):
        theta = (2.0 * math.pi * i) / segments
        ct = math.cos(theta)
        st = math.sin(theta)
        if axis == "y":
            p0 = (cx + radius * ct, cy - half_len, cz + radius * st)
            p1 = (cx + radius * ct, cy + half_len, cz + radius * st)
            n = (ct, 0.0, st)
        else:
            p0 = (cx - half_len, cy + radius * ct, cz + radius * st)
            p1 = (cx + half_len, cy + radius * ct, cz + radius * st)
            n = (0.0, ct, st)
        positions.extend((p0, p1))
        normals.extend((n, n))
        uvs.extend(((i / segments, 0.0), (i / segments, 1.0)))
    for i in range(segments):
        v0 = base + i * 2
        a, b = (v0 + 1, v0 + 2) if axis == "y" else (v0 + 2, v0 + 1)
        indices.extend((v0, a, b, a, v0 + 3, b))

    # End cap on the outer tip
    cap_center_idx = len(positions)
    if axis == "y":
        positions.append((cx, cy + half_len, cz))
        normals.append((0.0, 1.0, 0.0))
    else:
        positions.append((cx + half_len, cy, cz))
        normals.append((1.0, 0.0, 0.0))
    uvs.append((0.5, 0.5))
    ring_base = len(positions)
    for i in range(segments + 1):
        theta = (2.0 * math.pi * i) / segments
        ct = math.cos(theta)
        st = math.sin(theta)
        if axis == "y":
            positions.append((cx + radius * ct, cy + half_len, cz + radius * st))
            normals.append((0.0, 1.0, 0.0))
        else:
            positions.append((cx + half_len, cy + radius * ct, cz + radius * st))
            normals.append((1.0, 0.0, 0.0))
        uvs.append((0.5 + 0.5 * ct, 0.5 + 0.5 * st))
    for i in range(segments):
        a = ring_base + i
        indices.extend((cap_center_idx, a + 1, a) if axis == "y" else (cap_center_idx, a, a + 1))


def build_housing_mesh() -> tuple[list[Vec3], list[Vec3], list[Vec2], list[int]]:
    pos: list[Vec3] = []
    nrm: list[Vec3] = []
    uv: list[Vec2] = []
    idx: list[int] = []

    # Lathe profile around Z (+Z = rear ocular bell facing player eye, -Z = objective forward).
    # Note: ordering profile so outward/inward normals face cleanly toward the eye and exterior.
    profile = [
        (4.15, -0.4),   # Inner baffle lip behind lens
        (4.30, 0.5),    # Lens seating step
        (4.32, 0.7),
        (4.40, 0.8),    # Recessed annular light traps
        (4.40, 1.3),
        (4.32, 1.4),
        (4.32, 1.6),
        (4.40, 1.7),
        (4.40, 2.2),
        (4.32, 2.3),
        (4.32, 3.2),    # Inner matte ocular tube wall
        (4.62, 3.65),   # Inner ocular chamfer
        (4.70, 3.72),   # Concentric cut around the rear face
        (4.74, 3.72),
        (4.78, 3.65),
        (4.84, 3.65),
        (4.88, 3.72),
        (4.98, 3.72),
        (5.18, 3.55),   # Outer ocular chamfer
        (5.18, 0.8),    # Ocular bell outer cylinder
        (4.78, 0.1),    # Ocular-to-tube taper
        (4.78, -4.4),   # Main rifle scope body
        (4.35, -4.4),   # Front objective lip
        (4.15, -4.2),
        (4.15, -0.4),
    ]
    add_lathe_ring_strip(pos, nrm, uv, idx, profile, segments=48)

    # Top elevation turret cap (+Y) and right windage turret cap (+X)
    add_cylinder_part(pos, nrm, uv, idx, (0.0, 5.10, -2.0), "y", radius=1.05, half_len=0.70, segments=16)
    add_cylinder_part(pos, nrm, uv, idx, (5.10, 0.0, -2.0), "x", radius=1.05, half_len=0.70, segments=16)
    return pos, nrm, uv, idx


def build_lens_mesh(radius: float = 4.34, z_pos: float = 0.50, segments: int = 48) -> tuple[list[Vec3], list[Vec3], list[Vec2], list[int]]:
    """Circular flat disc facing +Z with planar 0..1 UVs (top=+Y -> v=0, right=+X -> u=1)."""
    pos: list[Vec3] = [(0.0, 0.0, z_pos)]
    nrm: list[Vec3] = [(0.0, 0.0, 1.0)]
    uv: list[Vec2] = [(0.5, 0.5)]
    idx: list[int] = []

    for i in range(segments + 1):
        theta = (2.0 * math.pi * i) / segments
        x = radius * math.cos(theta)
        y = radius * math.sin(theta)
        pos.append((x, y, z_pos))
        nrm.append((0.0, 0.0, 1.0))
        uv.append((0.5 + x / (2.0 * radius), 0.5 - y / (2.0 * radius)))

    for i in range(1, segments + 1):
        idx.extend((0, i, i + 1))

    return pos, nrm, uv, idx


def pack_mesh_buffers(
    meshes: list[tuple[list[Vec3], list[Vec3], list[Vec2], list[int]]],
) -> tuple[bytes, list[dict], list[dict]]:
    buf = bytearray()
    buffer_views: list[dict] = []
    accessors: list[dict] = []

    def append_chunk(raw: bytes, target: int) -> tuple[int, int]:
        while len(buf) % 4 != 0:
            buf.append(0)
        offset = len(buf)
        buf.extend(raw)
        bv_idx = len(buffer_views)
        buffer_views.append({
            "buffer": 0,
            "byteOffset": offset,
            "byteLength": len(raw),
            "target": target,
        })
        return bv_idx, len(raw)

    for positions, normals, uvs, indices in meshes:
        pos_bytes = b"".join(struct.pack("<3f", *p) for p in positions)
        nrm_bytes = b"".join(struct.pack("<3f", *n) for n in normals)
        uv_bytes = b"".join(struct.pack("<2f", *t) for t in uvs)
        idx_bytes = b"".join(struct.pack("<H", i) for i in indices)

        min_p = [min(p[k] for p in positions) for k in range(3)]
        max_p = [max(p[k] for p in positions) for k in range(3)]

        bv_pos, _ = append_chunk(pos_bytes, 34962)
        accessors.append({
            "bufferView": bv_pos,
            "componentType": 5126,
            "count": len(positions),
            "type": "VEC3",
            "min": min_p,
            "max": max_p,
        })

        bv_nrm, _ = append_chunk(nrm_bytes, 34962)
        accessors.append({
            "bufferView": bv_nrm,
            "componentType": 5126,
            "count": len(normals),
            "type": "VEC3",
        })

        bv_uv, _ = append_chunk(uv_bytes, 34962)
        accessors.append({
            "bufferView": bv_uv,
            "componentType": 5126,
            "count": len(uvs),
            "type": "VEC2",
        })

        bv_idx, _ = append_chunk(idx_bytes, 34963)
        accessors.append({
            "bufferView": bv_idx,
            "componentType": 5123,
            "count": len(indices),
            "type": "SCALAR",
        })

    while len(buf) % 4 != 0:
        buf.append(0)
    return bytes(buf), buffer_views, accessors


def build_glb() -> bytes:
    housing = build_housing_mesh()
    lens = build_lens_mesh()
    bin_bytes, buffer_views, accessors = pack_mesh_buffers([housing, lens])

    gltf = {
        "asset": {
            "version": "2.0",
            "generator": "dual-render-scope/make_assets.py",
        },
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": [
            {"name": "ScopeHousing", "mesh": 0},
            {"name": "ScopeLens", "mesh": 1},
        ],
        "materials": [
            {
                "name": "AnodizedHousing",
                "doubleSided": True,
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.045, 0.048, 0.054, 1.0],
                    "metallicFactor": 0.78,
                    "roughnessFactor": 0.44,
                },
            },
            {
                "name": "OpticGlass",
                "doubleSided": False,
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.12, 0.14, 0.16, 1.0],
                    "metallicFactor": 0.05,
                    "roughnessFactor": 0.25,
                },
            },
        ],
        "meshes": [
            {
                "name": "ScopeHousingMesh",
                "primitives": [{
                    "attributes": {"POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2},
                    "indices": 3,
                    "material": 0,
                }],
            },
            {
                "name": "ScopeLensMesh",
                "primitives": [{
                    "attributes": {"POSITION": 4, "NORMAL": 5, "TEXCOORD_0": 6},
                    "indices": 7,
                    "material": 1,
                }],
            },
        ],
        "buffers": [{"byteLength": len(bin_bytes)}],
        "bufferViews": buffer_views,
        "accessors": accessors,
    }

    json_bytes = json.dumps(gltf, separators=(",", ":")).encode("utf-8")
    while len(json_bytes) % 4 != 0:
        json_bytes += b" "

    total_len = 12 + 8 + len(json_bytes) + 8 + len(bin_bytes)
    header = struct.pack("<3I", 0x46546C67, 2, total_len)
    chunk_json = struct.pack("<2I", len(json_bytes), 0x4E4F534A) + json_bytes
    chunk_bin = struct.pack("<2I", len(bin_bytes), 0x004E4942) + bin_bytes
    return header + chunk_json + chunk_bin


def main() -> None:
    out_path = pathlib.Path(__file__).resolve().parent / "assets" / "b42_scope.glb"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    glb = build_glb()
    out_path.write_bytes(glb)
    print(f"Generated {out_path} ({len(glb)} bytes)")


if __name__ == "__main__":
    main()
