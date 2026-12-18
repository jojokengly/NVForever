#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Reproducible procedural glTF 2.0 (.glb) generator for modular-equipment.

Generates original clean-room PBR 3D weapon attachment models in NIF weapon
model units (where 1.0 glTF unit == 1.0 weapon NIF unit) oriented to match
NVForever's `scene.bind("prop", ...)` frame (`follow_props` in
`engine/nvforever/src/codemod_scene.rs`):

  - `-Z` = socket `forward` (+X down the weapon barrel)
  - `+Z` = rearward toward the shooter's eye
  - `+Y` = socket `up`
  - `+X` = socket `right` (`forward x up`)

Every scope, optic, suppressor, and muzzle device is constructed as a genuinely
hollow 3D mesh (outer shell + inner bore + front/rear annular bevel rims) with
zero internal cap faces blocking the optical path or bore.

Usage:
  python make_assets.py
  python make_assets.py --verify
"""

import argparse
import hashlib
import json
import math
import struct
from pathlib import Path

ASSETS_DIR = Path(__file__).resolve().parent / "assets"


def _sub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _cross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def _norm(v):
    l = math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
    if l < 1e-8:
        return (0.0, 1.0, 0.0)
    return (v[0] / l, v[1] / l, v[2] / l)


class MeshBuilder:
    """Accumulates triangles grouped by material index."""

    def __init__(self):
        self.groups = {}  # mat_idx -> (positions, normals, uvs, indices)

    def _bucket(self, mat_idx):
        if mat_idx not in self.groups:
            self.groups[mat_idx] = ([], [], [], [])
        return self.groups[mat_idx]

    def add_tri(self, p0, p1, p2, mat_idx=0, n_override=None):
        pos, nrm, uvs, idx = self._bucket(mat_idx)
        face = _cross(_sub(p1, p0), _sub(p2, p0))
        n = n_override if n_override is not None else _norm(face)
        if sum(a * b for a, b in zip(face, n)) < 0:
            p1, p2 = p2, p1
        base = len(pos)
        pos.extend((p0, p1, p2))
        nrm.extend((n, n, n))
        uvs.extend(((0.0, 0.0), (1.0, 0.0), (0.5, 1.0)))
        idx.extend((base, base + 1, base + 2))

    def add_quad(self, p0, p1, p2, p3, mat_idx=0, smooth_normals=None):
        pos, nrm, uvs, idx = self._bucket(mat_idx)
        base = len(pos)
        if smooth_normals is not None:
            ns = smooth_normals
            face = _cross(_sub(p1, p0), _sub(p2, p0))
            if sum(a * b for a, b in zip(face, ns[0])) < 0:
                p1, p3 = p3, p1
                ns = (ns[0], ns[3], ns[2], ns[1])
        else:
            n = _norm(_cross(_sub(p1, p0), _sub(p2, p0)))
            ns = (n, n, n, n)
        pos.extend((p0, p1, p2, p3))
        nrm.extend(ns)
        uvs.extend(((0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)))
        idx.extend((base, base + 1, base + 2, base, base + 2, base + 3))

    def add_box(self, cx, cy, cz, sx, sy, sz, mat_idx=0, tilt_yz=0.0):
        """Axis-aligned (or YZ-sheared) box centered at (cx, cy, cz)."""
        hx, hy, hz = sx * 0.5, sy * 0.5, sz * 0.5
        c, s = math.cos(tilt_yz), math.sin(tilt_yz)

        def xf(x, y, z):
            ry = y * c - z * s
            rz = y * s + z * c
            return (cx + x, cy + ry, cz + rz)

        faces = [
            # +Z, -Z, +X, -X, +Y, -Y
            ((-hx, -hy, hz), (hx, -hy, hz), (hx, hy, hz), (-hx, hy, hz)),
            ((hx, -hy, -hz), (-hx, -hy, -hz), (-hx, hy, -hz), (hx, hy, -hz)),
            ((hx, -hy, hz), (hx, -hy, -hz), (hx, hy, -hz), (hx, hy, hz)),
            ((-hx, -hy, -hz), (-hx, -hy, hz), (-hx, hy, hz), (-hx, hy, -hz)),
            ((-hx, hy, hz), (hx, hy, hz), (hx, hy, -hz), (-hx, hy, -hz)),
            ((-hx, -hy, -hz), (hx, -hy, -hz), (hx, -hy, hz), (-hx, -hy, hz)),
        ]
        for q in faces:
            self.add_quad(xf(*q[0]), xf(*q[1]), xf(*q[2]), xf(*q[3]), mat_idx=mat_idx)

    def add_hollow_lathe(self, cy, outer_profile, inner_profile, segs=32,
                         outer_mat=0, inner_mat=1, rim_mat=0):
        """Builds a watertight hollow tube along Z centered at (0, cy, z).

        `outer_profile` and `inner_profile` are lists of `(z, radius)` ordered
        from rear (+Z) to front (-Z). Front and rear annular rims connect outer
        and inner profiles so the bore is completely open front-to-back.
        """
        ring = [(math.cos(2.0 * math.pi * i / segs), math.sin(2.0 * math.pi * i / segs))
                for i in range(segs)]

        def pt(r, z, cs, sn):
            return (r * cs, cy + r * sn, z)

        # Outer surface (outward normals)
        for k in range(len(outer_profile) - 1):
            z0, r0 = outer_profile[k]
            z1, r1 = outer_profile[k + 1]
            dz = z1 - z0
            dr = r1 - r0
            for i in range(segs):
                j = (i + 1) % segs
                c0, s0 = ring[i]
                c1, s1 = ring[j]
                p00 = pt(r0, z0, c0, s0)
                p10 = pt(r0, z0, c1, s1)
                p11 = pt(r1, z1, c1, s1)
                p01 = pt(r1, z1, c0, s0)
                n0 = _norm((c0 * (-dz), s0 * (-dz), dr))
                n1 = _norm((c1 * (-dz), s1 * (-dz), dr))
                # Winding: (p00, p01, p11, p10) faces outward when z0 > z1
                self.add_quad(p00, p01, p11, p10, mat_idx=outer_mat,
                              smooth_normals=(n0, n0, n1, n1))

        # Inner bore surface (inward normals facing optical axis)
        for k in range(len(inner_profile) - 1):
            z0, r0 = inner_profile[k]
            z1, r1 = inner_profile[k + 1]
            dz = z1 - z0
            dr = r1 - r0
            for i in range(segs):
                j = (i + 1) % segs
                c0, s0 = ring[i]
                c1, s1 = ring[j]
                p00 = pt(r0, z0, c0, s0)
                p10 = pt(r0, z0, c1, s1)
                p11 = pt(r1, z1, c1, s1)
                p01 = pt(r1, z1, c0, s0)
                n0 = _norm((-c0 * (-dz), -s0 * (-dz), -dr))
                n1 = _norm((-c1 * (-dz), -s1 * (-dz), -dr))
                self.add_quad(p00, p10, p11, p01, mat_idx=inner_mat,
                              smooth_normals=(n0, n1, n1, n0))

        # Rear rim (+Z, connects outer[0] -> inner[0], facing +Z)
        zr_o, rr_o = outer_profile[0]
        zr_i, rr_i = inner_profile[0]
        for i in range(segs):
            j = (i + 1) % segs
            c0, s0 = ring[i]
            c1, s1 = ring[j]
            po0 = pt(rr_o, zr_o, c0, s0)
            po1 = pt(rr_o, zr_o, c1, s1)
            pi1 = pt(rr_i, zr_i, c1, s1)
            pi0 = pt(rr_i, zr_i, c0, s0)
            self.add_quad(pi0, po0, po1, pi1, mat_idx=rim_mat)

        # Front rim (-Z, connects outer[-1] -> inner[-1], facing -Z)
        zf_o, rf_o = outer_profile[-1]
        zf_i, rf_i = inner_profile[-1]
        for i in range(segs):
            j = (i + 1) % segs
            c0, s0 = ring[i]
            c1, s1 = ring[j]
            po0 = pt(rf_o, zf_o, c0, s0)
            po1 = pt(rf_o, zf_o, c1, s1)
            pi1 = pt(rf_i, zf_i, c1, s1)
            pi0 = pt(rf_i, zf_i, c0, s0)
            self.add_quad(po0, pi0, pi1, po1, mat_idx=rim_mat)

    def add_solid_cylinder_y(self, cx, y0, y1, cz, r0, r1, segs=24, mat_idx=0, cap_bottom=True, cap_top=True):
        """Solid cylinder/frustum along Y from y0 to y1."""
        ring = [(math.cos(2.0 * math.pi * i / segs), math.sin(2.0 * math.pi * i / segs))
                for i in range(segs)]
        dy = y1 - y0
        dr = r1 - r0
        for i in range(segs):
            j = (i + 1) % segs
            c0, s0 = ring[i]
            c1, s1 = ring[j]
            p00 = (cx + r0 * c0, y0, cz + r0 * s0)
            p10 = (cx + r0 * c1, y0, cz + r0 * s1)
            p11 = (cx + r1 * c1, y1, cz + r1 * s1)
            p01 = (cx + r1 * c0, y1, cz + r1 * s0)
            n0 = _norm((c0 * dy, -dr, s0 * dy))
            n1 = _norm((c1 * dy, -dr, s1 * dy))
            self.add_quad(p00, p10, p11, p01, mat_idx=mat_idx, smooth_normals=(n0, n1, n1, n0))
            if cap_bottom and r0 > 1e-5:
                self.add_tri((cx, y0, cz), p10, p00, mat_idx=mat_idx, n_override=(0.0, -1.0, 0.0))
            if cap_top and r1 > 1e-5:
                self.add_tri((cx, y1, cz), p01, p11, mat_idx=mat_idx, n_override=(0.0, 1.0, 0.0))

    def add_solid_cylinder_z(self, cx, cy, z_rear, z_front, r0, r1, segs=20, mat_idx=0):
        """Solid cylinder/frustum along Z (z_rear > z_front)."""
        ring = [(math.cos(2.0 * math.pi * i / segs), math.sin(2.0 * math.pi * i / segs))
                for i in range(segs)]
        dz = z_front - z_rear
        dr = r1 - r0
        for i in range(segs):
            j = (i + 1) % segs
            c0, s0 = ring[i]
            c1, s1 = ring[j]
            p00 = (cx + r0 * c0, cy + r0 * s0, z_rear)
            p10 = (cx + r0 * c1, cy + r0 * s1, z_rear)
            p11 = (cx + r1 * c1, cy + r1 * s1, z_front)
            p01 = (cx + r1 * c0, cy + r1 * s0, z_front)
            n0 = _norm((c0 * (-dz), s0 * (-dz), dr))
            n1 = _norm((c1 * (-dz), s1 * (-dz), dr))
            self.add_quad(p00, p01, p11, p10, mat_idx=mat_idx, smooth_normals=(n0, n0, n1, n1))
            if r0 > 1e-5:
                self.add_tri((cx, cy, z_rear), p00, p10, mat_idx=mat_idx, n_override=(0.0, 0.0, 1.0))
            if r1 > 1e-5:
                self.add_tri((cx, cy, z_front), p11, p01, mat_idx=mat_idx, n_override=(0.0, 0.0, -1.0))

    def add_solid_cylinder_x(self, x0, x1, cy, cz, r, segs=18, mat_idx=0):
        """Solid cylinder along X (for windage turrets / cross-bolts)."""
        ring = [(math.cos(2.0 * math.pi * i / segs), math.sin(2.0 * math.pi * i / segs))
                for i in range(segs)]
        for i in range(segs):
            j = (i + 1) % segs
            c0, s0 = ring[i]
            c1, s1 = ring[j]
            p00 = (x0, cy + r * c0, cz + r * s0)
            p10 = (x0, cy + r * c1, cz + r * s1)
            p11 = (x1, cy + r * c1, cz + r * s1)
            p01 = (x1, cy + r * c0, cz + r * s0)
            n0 = (0.0, c0, s0)
            n1 = (0.0, c1, s1)
            self.add_quad(p00, p01, p11, p10, mat_idx=mat_idx, smooth_normals=(n0, n0, n1, n1))
            self.add_tri((x0, cy, cz), p00, p10, mat_idx=mat_idx, n_override=(-1.0, 0.0, 0.0))
            self.add_tri((x1, cy, cz), p11, p01, mat_idx=mat_idx, n_override=(1.0, 0.0, 0.0))


def pack_glb(builder: MeshBuilder, materials, node_name="attachment"):
    """Packs a MeshBuilder and material list into a deterministic glTF 2.0 GLB."""
    binary = bytearray()
    views = []
    accessors = []

    def add_view(data, target=None):
        while len(binary) % 4:
            binary.append(0)
        off = len(binary)
        binary.extend(data)
        view = {"buffer": 0, "byteOffset": off, "byteLength": len(data)}
        if target is not None:
            view["target"] = target
        views.append(view)
        return len(views) - 1

    def add_acc(bv, comp_type, count, acc_type, min_v=None, max_v=None):
        acc = {"bufferView": bv, "componentType": comp_type, "count": count, "type": acc_type}
        if min_v is not None:
            acc["min"] = min_v
        if max_v is not None:
            acc["max"] = max_v
        accessors.append(acc)
        return len(accessors) - 1

    primitives = []
    for mat_idx in sorted(builder.groups.keys()):
        pos, nrm, uvs, idx = builder.groups[mat_idx]
        pos_b = b"".join(struct.pack("<3f", *p) for p in pos)
        nrm_b = b"".join(struct.pack("<3f", *n) for n in nrm)
        uv_b = b"".join(struct.pack("<2f", *u) for u in uvs)
        idx_b = b"".join(struct.pack("<I", i) for i in idx)

        min_p = [min(p[k] for p in pos) for k in range(3)]
        max_p = [max(p[k] for p in pos) for k in range(3)]

        a_pos = add_acc(add_view(pos_b, 34962), 5126, len(pos), "VEC3", min_p, max_p)
        a_nrm = add_acc(add_view(nrm_b, 34962), 5126, len(nrm), "VEC3")
        a_uv = add_acc(add_view(uv_b, 34962), 5126, len(uvs), "VEC2")
        a_idx = add_acc(add_view(idx_b, 34963), 5125, len(idx), "SCALAR")
        primitives.append({
            "attributes": {"POSITION": a_pos, "NORMAL": a_nrm, "TEXCOORD_0": a_uv},
            "indices": a_idx,
            "material": mat_idx,
        })

    while len(binary) % 4:
        binary.append(0)

    doc = {
        "asset": {
            "version": "2.0",
            "generator": "NVForever modular-equipment procedural asset generator",
        },
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": node_name, "mesh": 0}],
        "meshes": [{"name": node_name, "primitives": primitives}],
        "materials": materials,
        "buffers": [{"byteLength": len(binary)}],
        "bufferViews": views,
        "accessors": accessors,
    }
    json_bytes = json.dumps(doc, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")
    while len(json_bytes) % 4:
        json_bytes += b" "

    total_len = 12 + 8 + len(json_bytes) + 8 + len(binary)
    return (
        struct.pack("<4sII", b"glTF", 2, total_len)
        + struct.pack("<I4s", len(json_bytes), b"JSON")
        + json_bytes
        + struct.pack("<I4s", len(binary), b"BIN\0")
        + bytes(binary)
    )


def mat(name, rgba, metallic=0.72, roughness=0.42, emissive=None, double_sided=False):
    m = {
        "name": name,
        "pbrMetallicRoughness": {
            "baseColorFactor": list(rgba),
            "metallicFactor": metallic,
            "roughnessFactor": roughness,
        },
    }
    if emissive is not None:
        m["emissiveFactor"] = list(emissive)
    if double_sided:
        m["doubleSided"] = True
    return m


# Shared clean-room PBR palette
MAT_GUNMETAL = mat("AnodizedGunmetal", (0.14, 0.15, 0.17, 1.0), 0.78, 0.42)
MAT_BORE_DARK = mat("MatteBore", (0.025, 0.025, 0.03, 1.0), 0.15, 0.92, double_sided=True)
MAT_BRASS = mat("TurretBrass", (0.68, 0.54, 0.22, 1.0), 0.85, 0.34)
MAT_POLYMER = mat("MattePolymer", (0.10, 0.11, 0.12, 1.0), 0.08, 0.78)
MAT_TITANIUM = mat("ParkerizedTitanium", (0.20, 0.21, 0.22, 1.0), 0.82, 0.48)
MAT_STEEL = mat("MachinedSteel", (0.32, 0.34, 0.36, 1.0), 0.88, 0.32)
MAT_RED_EMIT = mat("OpticEmitterRed", (0.85, 0.12, 0.08, 1.0), 0.10, 0.25, emissive=(0.95, 0.12, 0.06))
MAT_GREEN_EMIT = mat("FiberStripAmber", (0.95, 0.45, 0.08, 1.0), 0.10, 0.22, emissive=(0.85, 0.36, 0.04))


def build_acog_scope():
    """Real hollow 4x tactical scope tube with carry-handle mount saddle.

    Socket origin (0,0,0) sits on top of the Service Rifle carry handle
    (`pos = { x=3.5, y=9.45, z=0 }`). Optical centerline sits at y = +2.05
    (NIF y = 11.50). Rear ocular rim at z = +5.80 (NIF x = -2.30), front
    objective sunshade at z = -5.70 (NIF x = 9.20). Inner bore radius = 0.92
    so B42 RTT LensMount (`radius = 0.90` at NIF `x = -2.15`) sits cleanly
    inside the rear rim with zero blocking faces.
    """
    b = MeshBuilder()
    cy = 2.05
    outer = [
        (5.80, 1.18),   # rear ocular rim
        (4.00, 1.18),   # ocular housing
        (3.40, 0.98),   # taper to main tube
        (0.80, 0.98),   # main tube rear
        (-2.20, 0.98),  # main tube mid
        (-3.20, 1.26),  # objective flare
        (-5.70, 1.32),  # objective sunshade rim
    ]
    inner = [
        (5.80, 0.92),   # rear aperture (matches optic radius 0.90)
        (3.50, 0.92),
        (2.80, 0.84),
        (-2.40, 0.84),
        (-3.20, 1.08),
        (-5.70, 1.12),  # front objective aperture
    ]
    b.add_hollow_lathe(cy, outer, inner, segs=36, outer_mat=0, inner_mat=1, rim_mat=0)

    # Rubber eyecup, stepped retaining ring and ribbed diopter adjustment.
    b.add_hollow_lathe(cy, [(6.02, 1.22), (5.91, 1.31), (5.26, 1.31), (5.11, 1.19)],
                       [(6.02, 1.02), (5.81, 0.92), (5.11, 0.92)], segs=56,
                       outer_mat=3, inner_mat=1, rim_mat=3)
    for z in (5.0, 4.77, 4.54, 4.31):
        b.add_hollow_lathe(cy, [(z, 1.20), (z-0.05, 1.25), (z-0.15, 1.25)],
                           [(z, 1.17), (z-0.15, 1.17)], segs=48,
                           outer_mat=4, inner_mat=0, rim_mat=0)

    # Carry-handle / Picatinny mounting base & dual scope rings (y=0.0..cy)
    b.add_box(0.0, 0.28, 0.0, 1.30, 0.72, 5.20, mat_idx=0)          # saddle rail base
    b.add_box(0.0, 0.95, 1.85, 1.50, 1.15, 1.05, mat_idx=0)         # rear riser stanchion
    b.add_box(0.0, 0.95, -1.85, 1.50, 1.15, 1.05, mat_idx=0)        # front riser stanchion
    b.add_solid_cylinder_x(-0.85, 0.85, 0.32, 1.85, 0.22, segs=14, mat_idx=5)  # thumbscrew rear
    b.add_solid_cylinder_x(-0.85, 0.85, 0.32, -1.85, 0.22, segs=14, mat_idx=5) # thumbscrew front

    # Fiber-optic light-pipe rib on top of tube + elevation/windage turrets
    b.add_box(0.0, cy + 1.06, -0.40, 0.40, 0.22, 3.60, mat_idx=6)   # amber fiber tube
    b.add_solid_cylinder_y(0.0, cy + 0.92, cy + 1.48, 0.30, 0.42, 0.40, segs=20, mat_idx=2)
    b.add_solid_cylinder_x(0.92, 1.45, cy, 0.30, 0.38, segs=20, mat_idx=2)
    return pack_glb(
        b,
        [MAT_GUNMETAL, MAT_BORE_DARK, MAT_BRASS, MAT_POLYMER, MAT_TITANIUM, MAT_STEEL, MAT_GREEN_EMIT],
        node_name="acog_scope",
    )


def build_pistol_scope():
    """Compact hollow scout pistol scope for 9mm Pistol slide rail."""
    b = MeshBuilder()
    cy = 1.45
    outer = [
        (3.40, 0.84),
        (2.10, 0.84),
        (1.60, 0.72),
        (-1.60, 0.72),
        (-2.20, 0.92),
        (-3.60, 0.95),
    ]
    inner = [
        (3.40, 0.68),
        (1.80, 0.68),
        (-2.00, 0.62),
        (-3.60, 0.78),
    ]
    b.add_hollow_lathe(cy, outer, inner, segs=32, outer_mat=0, inner_mat=1, rim_mat=0)
    b.add_hollow_lathe(cy, [(3.56, 0.90), (3.46, 0.96), (2.85, 0.96), (2.72, 0.85)],
                       [(3.56, 0.73), (3.40, 0.68), (2.72, 0.68)], segs=48,
                       outer_mat=0, inner_mat=1, rim_mat=0)
    b.add_box(0.0, 0.22, 0.0, 1.05, 0.50, 3.40, mat_idx=0)
    b.add_box(0.0, 0.72, 1.10, 1.15, 0.85, 0.75, mat_idx=0)
    b.add_box(0.0, 0.72, -1.10, 1.15, 0.85, 0.75, mat_idx=0)
    b.add_solid_cylinder_y(0.0, cy + 0.68, cy + 1.05, 0.0, 0.28, 0.26, segs=16, mat_idx=2)
    b.add_solid_cylinder_x(0.68, 1.02, cy, 0.0, 0.26, segs=16, mat_idx=2)
    return pack_glb(
        b,
        [MAT_GUNMETAL, MAT_BORE_DARK, MAT_BRASS],
        node_name="pistol_scope",
    )


def build_reflex_sight():
    """Open-frame hollow reflex sight with a luminous aiming dot."""
    b = MeshBuilder()
    # Rail clamp + emitter base deck
    b.add_box(0.0, 0.20, 0.0, 1.50, 0.52, 3.20, mat_idx=0)
    b.add_box(0.0, 0.58, 0.0, 1.66, 0.30, 3.40, mat_idx=3)
    # Left, right, and top armored hood framing an open hollow window
    b.add_box(-0.74, 1.38, -0.15, 0.20, 1.35, 2.35, mat_idx=0)
    b.add_box(0.74, 1.38, -0.15, 0.20, 1.35, 2.35, mat_idx=0)
    b.add_box(0.0, 2.02, -0.15, 1.68, 0.20, 2.35, mat_idx=0)
    # Side brightness dial + rear emitter housing (below sightline)
    b.add_solid_cylinder_x(0.78, 1.06, 0.68, 0.45, 0.28, segs=16, mat_idx=2)
    b.add_box(0.0, 0.80, 1.18, 0.56, 0.20, 0.44, mat_idx=0)
    b.add_box(0.0, 0.88, 1.00, 0.16, 0.10, 0.14, mat_idx=4)  # red emitter diode
    # Luminous dot located at the aiming point of the open sight. It moves with the hood.
    b.add_solid_cylinder_z(0.0, 1.40, 1.05, 1.035, 0.043, 0.043, segs=12, mat_idx=4)
    return pack_glb(
        b,
        [MAT_GUNMETAL, MAT_BORE_DARK, MAT_BRASS, MAT_POLYMER, MAT_RED_EMIT],
        node_name="reflex_sight",
    )


def build_suppressor(length, outer_r, bore_r, node_name):
    """Hollow-bore cylindrical suppressor extending along -Z from rear collar (z=+0.4)."""
    b = MeshBuilder()
    z0 = 0.40
    z1 = -length + 0.40
    r_collar = outer_r * 0.78
    outer = [
        (z0, r_collar),
        (z0 - 0.85, r_collar),
        (z0 - 1.15, outer_r),
        (z1 + 0.45, outer_r),
        (z1, outer_r * 0.94),
    ]
    inner = [
        (z0, bore_r),
        (z1, bore_r),
    ]
    b.add_hollow_lathe(0.0, outer, inner, segs=32, outer_mat=0, inner_mat=1, rim_mat=2)
    # Knurled heat-dissipation rings around outer tube (hollow rings so bore stays open)
    n_ribs = 4
    span = abs(z1 - z0) * 0.55
    start_z = z0 - 2.0
    for k in range(n_ribs):
        rz = start_z - k * (span / n_ribs)
        b.add_hollow_lathe(
            0.0,
            [(rz, outer_r * 1.05), (rz - 0.30, outer_r * 1.05)],
            [(rz, outer_r * 0.99), (rz - 0.30, outer_r * 0.99)],
            segs=24,
            outer_mat=2,
            inner_mat=2,
            rim_mat=2,
        )
    return pack_glb(b, [MAT_TITANIUM, MAT_BORE_DARK, MAT_GUNMETAL], node_name=node_name)


def build_muzzle_brake():
    """Slotted tactical compensator with hollow bore and dual baffle chambers."""
    b = MeshBuilder()
    outer = [
        (0.35, 0.76),
        (-0.55, 0.76),
        (-0.75, 0.94),
        (-3.65, 0.94),
        (-3.85, 0.82),
    ]
    inner = [
        (0.35, 0.36),
        (-3.85, 0.36),
    ]
    b.add_hollow_lathe(0.0, outer, inner, segs=28, outer_mat=0, inner_mat=1, rim_mat=0)
    # Top/side compensator rib bridges
    b.add_box(0.0, 0.95, -1.60, 0.65, 0.16, 0.50, mat_idx=2)
    b.add_box(0.0, 0.95, -2.75, 0.65, 0.16, 0.50, mat_idx=2)
    return pack_glb(b, [MAT_STEEL, MAT_BORE_DARK, MAT_GUNMETAL], node_name="muzzle_brake")


def build_vertical_grip():
    """Tactical vertical foregrip: rail clamp at y=0, fluted shaft extending to y=-5.6."""
    b = MeshBuilder()
    b.add_box(0.0, 0.05, 0.0, 1.56, 0.62, 2.50, mat_idx=0)  # upper rail clamp
    b.add_solid_cylinder_x(-0.92, 0.92, 0.02, 0.0, 0.18, segs=14, mat_idx=2)
    b.add_box(0.0, -0.52, 0.0, 1.28, 0.56, 1.90, mat_idx=1)  # neck collar
    b.add_solid_cylinder_y(0.0, -5.20, -0.78, 0.0, 0.78, 0.84, segs=24, mat_idx=1)
    # Grip rib rings + flared end cap
    for ry in (-1.6, -2.4, -3.2, -4.0):
        b.add_solid_cylinder_y(0.0, ry - 0.16, ry + 0.16, 0.0, 0.88, 0.88, segs=24, mat_idx=0)
    b.add_solid_cylinder_y(0.0, -5.65, -5.20, 0.0, 0.92, 0.80, segs=24, mat_idx=0)
    return pack_glb(b, [MAT_GUNMETAL, MAT_POLYMER, MAT_STEEL], node_name="vertical_grip")


def build_angled_grip():
    """Ergonomic angled foregrip hugging the underside of the handguard."""
    b = MeshBuilder()
    b.add_box(0.0, 0.02, 0.0, 1.50, 0.54, 4.60, mat_idx=0)   # long rail mount
    b.add_box(0.0, -0.95, 0.20, 1.26, 1.55, 3.60, mat_idx=1, tilt_yz=0.38)
    b.add_box(0.0, -1.75, -1.55, 1.32, 0.85, 0.78, mat_idx=0)  # front hand-stop lip
    return pack_glb(b, [MAT_GUNMETAL, MAT_POLYMER], node_name="angled_grip")


def build_underbarrel_laser():
    """Compact tactical laser/light module with glowing red emitter lens."""
    b = MeshBuilder()
    b.add_box(0.0, 0.02, 0.0, 1.32, 0.44, 2.60, mat_idx=0)    # rail clamp
    b.add_box(0.0, -0.68, -0.15, 1.28, 0.92, 2.85, mat_idx=1) # main housing
    b.add_solid_cylinder_z(0.0, -0.72, -0.40, -1.78, 0.46, 0.46, segs=20, mat_idx=0)
    b.add_solid_cylinder_z(0.0, -0.72, -1.75, -1.84, 0.26, 0.24, segs=16, mat_idx=2)
    return pack_glb(b, [MAT_GUNMETAL, MAT_POLYMER, MAT_RED_EMIT], node_name="underbarrel_laser")


def build_match_receiver():
    """CNC machined top Picatinny riser / tactical rail adapter block."""
    b = MeshBuilder()
    b.add_box(0.0, 0.15, 0.0, 1.44, 0.46, 6.40, mat_idx=0)
    for k in range(7):
        rz = -2.7 + k * 0.90
        b.add_box(0.0, 0.48, rz, 1.50, 0.22, 0.42, mat_idx=1)
    return pack_glb(b, [MAT_GUNMETAL, MAT_STEEL], node_name="match_receiver")


SPECS = {
    "acog_scope.glb": build_acog_scope,
    "pistol_scope.glb": build_pistol_scope,
    "reflex_sight.glb": build_reflex_sight,
    "suppressor_rifle.glb": lambda: build_suppressor(10.5, 1.04, 0.36, "suppressor_rifle"),
    "suppressor_pistol.glb": lambda: build_suppressor(6.4, 0.72, 0.28, "suppressor_pistol"),
    "muzzle_brake.glb": build_muzzle_brake,
    "vertical_grip.glb": build_vertical_grip,
    "angled_grip.glb": build_angled_grip,
    "underbarrel_laser.glb": build_underbarrel_laser,
    "match_receiver.glb": build_match_receiver,
}


def verify_glb(path: Path, expected_bytes: bytes):
    raw = path.read_bytes()
    if raw != expected_bytes:
        raise AssertionError(f"{path.name}: byte mismatch against reproducible generator")
    magic, version, length = struct.unpack("<4sII", raw[:12])
    assert magic == b"glTF" and version == 2 and length == len(raw), f"{path.name}: bad GLB header"
    jlen, jtag = struct.unpack("<I4s", raw[12:20])
    assert jtag == b"JSON"
    doc = json.loads(raw[20 : 20 + jlen].decode("ascii"))
    assert len(doc["nodes"]) <= 256 and len(doc["meshes"][0]["primitives"]) <= 256
    blen, btag = struct.unpack("<I4s", raw[20 + jlen : 28 + jlen])
    assert btag == b"BIN\0" and blen == doc["buffers"][0]["byteLength"]
    assert len(raw) < 16 * 1024 * 1024


def main():
    parser = argparse.ArgumentParser(description="Generate or verify modular-equipment GLB models.")
    parser.add_argument("--verify", action="store_true", help="Verify checked-in GLBs match bit-for-bit.")
    args = parser.parse_args()

    ASSETS_DIR.mkdir(parents=True, exist_ok=True)
    for filename, fn in SPECS.items():
        data = fn()
        out_path = ASSETS_DIR / filename
        if args.verify:
            verify_glb(out_path, data)
            digest = hashlib.sha256(data).hexdigest()[:12]
            print(f"OK   {filename:<24s} {len(data):7d} B  sha256={digest}")
        else:
            out_path.write_bytes(data)
            verify_glb(out_path, data)
            digest = hashlib.sha256(data).hexdigest()[:12]
            print(f"WROTE {filename:<24s} {len(data):7d} B  sha256={digest}")


if __name__ == "__main__":
    main()
