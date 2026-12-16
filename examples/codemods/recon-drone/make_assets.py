#!/usr/bin/env python3
"""Generate clean-room procedural 3D glTF (.glb) models and WAV audio for recon-drone.

Contains zero game-derived meshes, textures, or audio. Deterministic stdlib-only
generation:

    python make_assets.py
"""

from __future__ import annotations

import json
import math
import pathlib
import struct
import wave

SAMPLE_RATE = 22050


# ---------------------------------------------------------------------------
# Procedural WAV synthesis
# ---------------------------------------------------------------------------

def write_mono_wav(path: pathlib.Path, samples: list[float]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(SAMPLE_RATE)
        frames = bytearray()
        for s in samples:
            clamped = max(-1.0, min(1.0, s))
            frames.extend(struct.pack("<h", int(clamped * 32767.0)))
        wf.writeframes(bytes(frames))


def synth_drone_deploy(duration_s: float = 0.65) -> list[float]:
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    phase = 0.0
    for i in range(count):
        t = i / SAMPLE_RATE
        env = min(1.0, t * 28.0) * min(1.0, (duration_s - t) * 10.0)
        # Turbine spin-up sweep
        sweep_hz = 120.0 + 420.0 * min(1.0, t / 0.45) ** 1.3
        phase += 2.0 * math.pi * sweep_hz / SAMPLE_RATE
        whirr = 0.28 * math.sin(phase) + 0.14 * math.sin(phase * 2.0)
        # Ascending Pip-Tech telemetry lock chime
        chime = 0.0
        if 0.18 <= t < 0.34:
            lt = t - 0.18
            chime = 0.36 * math.sin(2.0 * math.pi * 740.0 * lt) * math.exp(-lt * 10.0)
        elif t >= 0.34:
            lt = t - 0.34
            chime = 0.42 * math.sin(2.0 * math.pi * 1110.0 * lt) * math.exp(-lt * 7.5)
        out.append((whirr + chime) * env * 0.8)
    return out


def synth_drone_recall(duration_s: float = 0.50) -> list[float]:
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    phase = 0.0
    for i in range(count):
        t = i / SAMPLE_RATE
        env = min(1.0, t * 30.0) * min(1.0, (duration_s - t) * 8.0)
        sweep_hz = 460.0 - 340.0 * (t / duration_s)
        phase += 2.0 * math.pi * sweep_hz / SAMPLE_RATE
        whirr = 0.32 * math.sin(phase) + 0.12 * math.sin(phase * 0.5)
        latch = 0.0
        if t < 0.18:
            latch = 0.32 * math.sin(2.0 * math.pi * 620.0 * t) * math.exp(-t * 14.0)
        out.append((whirr + latch) * env * 0.8)
    return out


def synth_rotor_hum(duration_s: float = 1.50) -> list[float]:
    count = int(SAMPLE_RATE * duration_s)
    # Exact integer cycles over duration_s so the loop is click-free
    f0 = 110.0  # 110 * 1.5 = 165.0 cycles
    flutter_hz = 8.0  # 8 * 1.5 = 12.0 cycles
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        base = (
            0.44 * math.sin(2.0 * math.pi * f0 * t)
            + 0.24 * math.sin(2.0 * math.pi * (f0 * 2.0) * t)
            + 0.14 * math.sin(2.0 * math.pi * (f0 * 3.0) * t)
            + 0.08 * math.sin(2.0 * math.pi * (f0 * 4.0) * t)
        )
        mod = 0.86 + 0.14 * math.sin(2.0 * math.pi * flutter_hz * t)
        out.append(base * mod * 0.55)
    return out


def synth_mode_chirp(duration_s: float = 0.18) -> list[float]:
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        if t < 0.08:
            s = math.sin(2.0 * math.pi * 880.0 * t) * math.exp(-t * 22.0)
        else:
            lt = t - 0.08
            s = math.sin(2.0 * math.pi * 1320.0 * lt) * math.exp(-lt * 18.0)
        fade = min(1.0, t * 80.0) * min(1.0, (duration_s - t) * 40.0)
        out.append(s * fade * 0.52)
    return out


# ---------------------------------------------------------------------------
# Procedural Clean-Room glTF 2.0 (.glb) Geometry Builder (+Y up, -Z forward)
# ---------------------------------------------------------------------------

def _vsub(a, b):
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _vcross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def _vnorm(v):
    l = math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
    if l < 1e-8:
        return (0.0, 1.0, 0.0)
    return (v[0] / l, v[1] / l, v[2] / l)


def _rot_pt(pt, yaw=0.0, pitch=0.0):
    x, y, z = pt
    # Pitch around +X
    cp, sp = math.cos(pitch), math.sin(pitch)
    y1 = y * cp - z * sp
    z1 = y * sp + z * cp
    # Yaw around +Y
    cy, sy = math.cos(yaw), math.sin(yaw)
    x2 = x * cy + z1 * sy
    z2 = -x * sy + z1 * cy
    return (x2, y1, z2)


class MeshBuilder:
    def __init__(self):
        self.positions: list[tuple[float, float, float]] = []
        self.normals: list[tuple[float, float, float]] = []
        self.uvs: list[tuple[float, float]] = []
        self.indices: list[int] = []

    def add_quad(self, p0, p1, p2, p3, u_scale=1.0, v_scale=1.0):
        n = _vnorm(_vcross(_vsub(p1, p0), _vsub(p2, p0)))
        base = len(self.positions)
        self.positions.extend([p0, p1, p2, p3])
        self.normals.extend([n, n, n, n])
        self.uvs.extend([(0.0, 0.0), (u_scale, 0.0), (u_scale, v_scale), (0.0, v_scale)])
        self.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3])

    def add_box(self, center, size, yaw=0.0, pitch=0.0):
        cx, cy, cz = center
        hx, hy, hz = size[0] * 0.5, size[1] * 0.5, size[2] * 0.5

        def xform(dx, dy, dz):
            rx, ry, rz = _rot_pt((dx, dy, dz), yaw, pitch)
            return (cx + rx, cy + ry, cz + rz)

        # 6 outward-wound faces
        self.add_quad(xform(-hx, hy, hz), xform(hx, hy, hz), xform(hx, hy, -hz), xform(-hx, hy, -hz))     # +Y
        self.add_quad(xform(-hx, -hy, -hz), xform(hx, -hy, -hz), xform(hx, -hy, hz), xform(-hx, -hy, hz)) # -Y
        self.add_quad(xform(hx, -hy, hz), xform(hx, -hy, -hz), xform(hx, hy, -hz), xform(hx, hy, hz))     # +X
        self.add_quad(xform(-hx, -hy, -hz), xform(-hx, -hy, hz), xform(-hx, hy, hz), xform(-hx, hy, -hz)) # -X
        self.add_quad(xform(-hx, -hy, hz), xform(hx, -hy, hz), xform(hx, hy, hz), xform(-hx, hy, hz))     # +Z
        self.add_quad(xform(hx, -hy, -hz), xform(-hx, -hy, -hz), xform(-hx, hy, -hz), xform(hx, hy, -hz)) # -Z

    def add_ring_duct(self, center, r_inner, r_outer, height, segs=12):
        cx, cy, cz = center
        hy = height * 0.5
        for i in range(segs):
            a0 = -2.0 * math.pi * i / segs
            a1 = -2.0 * math.pi * (i + 1) / segs
            c0, s0 = math.cos(a0), math.sin(a0)
            c1, s1 = math.cos(a1), math.sin(a1)

            # Outer wall
            self.add_quad(
                (cx + r_outer * c0, cy - hy, cz + r_outer * s0),
                (cx + r_outer * c1, cy - hy, cz + r_outer * s1),
                (cx + r_outer * c1, cy + hy, cz + r_outer * s1),
                (cx + r_outer * c0, cy + hy, cz + r_outer * s0),
            )
            # Inner wall (facing inward)
            self.add_quad(
                (cx + r_inner * c1, cy - hy, cz + r_inner * s1),
                (cx + r_inner * c0, cy - hy, cz + r_inner * s0),
                (cx + r_inner * c0, cy + hy, cz + r_inner * s0),
                (cx + r_inner * c1, cy + hy, cz + r_inner * s1),
            )
            # Top cap
            self.add_quad(
                (cx + r_inner * c0, cy + hy, cz + r_inner * s0),
                (cx + r_outer * c0, cy + hy, cz + r_outer * s0),
                (cx + r_outer * c1, cy + hy, cz + r_outer * s1),
                (cx + r_inner * c1, cy + hy, cz + r_inner * s1),
            )
            # Bottom cap
            self.add_quad(
                (cx + r_outer * c0, cy - hy, cz + r_outer * s0),
                (cx + r_inner * c0, cy - hy, cz + r_inner * s0),
                (cx + r_inner * c1, cy - hy, cz + r_inner * s1),
                (cx + r_outer * c1, cy - hy, cz + r_outer * s1),
            )

    def add_cylinder(self, center, radius, height, segs=12, axis="y"):
        cx, cy, cz = center
        hh = height * 0.5

        def pt(ca, sa, h):
            if axis == "y":
                return (cx + radius * ca, cy + h, cz + radius * sa)
            return (cx + radius * ca, cy + radius * sa, cz + h)

        for i in range(segs):
            a0 = 2.0 * math.pi * i / segs
            a1 = 2.0 * math.pi * (i + 1) / segs
            c0, s0 = math.cos(a0), math.sin(a0)
            c1, s1 = math.cos(a1), math.sin(a1)
            side = (pt(c0, s0, -hh), pt(c1, s1, -hh), pt(c1, s1, hh), pt(c0, s0, hh))
            self.add_quad(*(side[::-1] if axis == "y" else side))

        # Caps
        c_top = pt(0.0, 0.0, hh)
        c_bot = pt(0.0, 0.0, -hh)
        n_top = (0.0, 1.0, 0.0) if axis == "y" else (0.0, 0.0, 1.0)
        n_bot = (0.0, -1.0, 0.0) if axis == "y" else (0.0, 0.0, -1.0)
        for i in range(segs):
            a0 = 2.0 * math.pi * i / segs
            a1 = 2.0 * math.pi * (i + 1) / segs
            c0, s0 = math.cos(a0), math.sin(a0)
            c1, s1 = math.cos(a1), math.sin(a1)
            b = len(self.positions)
            self.positions.extend([c_top, pt(c1, s1, hh), pt(c0, s0, hh)])
            self.normals.extend([n_top, n_top, n_top])
            self.uvs.extend([(0.5, 0.5), (1.0, 0.5), (0.5, 1.0)])
            self.indices.extend([b, b + 1, b + 2] if axis == "y" else [b, b + 2, b + 1])

            b2 = len(self.positions)
            self.positions.extend([c_bot, pt(c0, s0, -hh), pt(c1, s1, -hh)])
            self.normals.extend([n_bot, n_bot, n_bot])
            self.uvs.extend([(0.5, 0.5), (1.0, 0.5), (0.5, 1.0)])
            self.indices.extend([b2, b2 + 1, b2 + 2] if axis == "y" else [b2, b2 + 2, b2 + 1])


def export_glb(path: pathlib.Path, primitives: list[tuple[MeshBuilder, dict]], node_name: str) -> None:
    bin_buf = bytearray()
    buffer_views = []
    accessors = []
    gltf_prims = []
    materials = []

    def add_view(data: bytes, target: int) -> int:
        while len(bin_buf) % 4 != 0:
            bin_buf.append(0)
        off = len(bin_buf)
        bin_buf.extend(data)
        idx = len(buffer_views)
        buffer_views.append({"buffer": 0, "byteOffset": off, "byteLength": len(data), "target": target})
        return idx

    def add_acc(bv: int, comp_type: int, count: int, acc_type: str, min_v=None, max_v=None) -> int:
        acc = {"bufferView": bv, "componentType": comp_type, "count": count, "type": acc_type}
        if min_v is not None:
            acc["min"] = min_v
        if max_v is not None:
            acc["max"] = max_v
        idx = len(accessors)
        accessors.append(acc)
        return idx

    for mat_idx, (mesh, mat) in enumerate(primitives):
        materials.append(mat)
        pos_b = b"".join(struct.pack("<3f", *p) for p in mesh.positions)
        nrm_b = b"".join(struct.pack("<3f", *n) for n in mesh.normals)
        uv_b = b"".join(struct.pack("<2f", *u) for u in mesh.uvs)
        idx_b = b"".join(struct.pack("<H", i) for i in mesh.indices)

        min_p = [min(p[k] for p in mesh.positions) for k in range(3)]
        max_p = [max(p[k] for p in mesh.positions) for k in range(3)]

        a_pos = add_acc(add_view(pos_b, 34962), 5126, len(mesh.positions), "VEC3", min_p, max_p)
        a_nrm = add_acc(add_view(nrm_b, 34962), 5126, len(mesh.normals), "VEC3")
        a_uv = add_acc(add_view(uv_b, 34962), 5126, len(mesh.uvs), "VEC2")
        a_idx = add_acc(add_view(idx_b, 34963), 5123, len(mesh.indices), "SCALAR")

        gltf_prims.append({
            "attributes": {"POSITION": a_pos, "NORMAL": a_nrm, "TEXCOORD_0": a_uv},
            "indices": a_idx,
            "material": mat_idx,
        })

    while len(bin_buf) % 4 != 0:
        bin_buf.append(0)

    doc = {
        "asset": {"version": "2.0", "generator": "NVForever recon-drone clean-room generator"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": node_name, "mesh": 0}],
        "meshes": [{"name": node_name, "primitives": gltf_prims}],
        "materials": materials,
        "buffers": [{"byteLength": len(bin_buf)}],
        "bufferViews": buffer_views,
        "accessors": accessors,
    }
    j = json.dumps(doc, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")
    while len(j) % 4 != 0:
        j += b" "

    glb = (
        struct.pack("<4sII", b"glTF", 2, 12 + 8 + len(j) + 8 + len(bin_buf))
        + struct.pack("<I4s", len(j), b"JSON")
        + j
        + struct.pack("<I4s", len(bin_buf), b"BIN\x00")
        + bytes(bin_buf)
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(glb)


def build_recon_drone_glb(path: pathlib.Path) -> None:
    """Build sleek clean-room Pip-Drone quad-ducted chassis (+Y up, -Z forward)."""
    hull = MeshBuilder()
    trim = MeshBuilder()
    optic = MeshBuilder()
    beacon = MeshBuilder()
    recess = MeshBuilder()
    oxide = MeshBuilder()

    # Central armored fuselage + upper sensor deck + ventral gimbal pod
    hull.add_box((0.0, 0.0, 0.0), (14.0, 7.5, 22.0))
    hull.add_box((0.0, 4.6, 1.0), (9.5, 3.0, 14.0))
    hull.add_box((0.0, -5.2, -5.5), (7.5, 4.0, 8.0))  # Gimbal turret mount

    # Nose cowl framing the optical sensor (-Z forward)
    hull.add_box((0.0, -0.5, -12.0), (9.0, 5.5, 4.0))

    # 4 swept X-frame outrigger arms + shrouded rotor ducts
    duct_mounts = [
        (-18.5, 1.5, -15.5),
        (18.5, 1.5, -15.5),
        (-18.5, 1.5, 15.5),
        (18.5, 1.5, 15.5),
    ]
    for dx, dy, dz in duct_mounts:
        yaw = math.atan2(dx, dz)
        hull.add_box((dx * 0.5, -0.3, dz * 0.5), (3.2, 1.7, 22.0), yaw=yaw)
        hull.add_ring_duct((dx, dy, dz), r_inner=8.2, r_outer=10.4, height=4.4, segs=32)
        trim.add_cylinder((dx, dy, dz), radius=2.2, height=4.8, segs=10, axis="y")
        # Rolled rim, riveted service tabs and a thin recessed cyan light guide.
        trim.add_ring_duct((dx, dy + 2.15, dz), 8.17, 10.46, 0.35, 32)
        recess.add_ring_duct((dx, dy - 1.35, dz), 8.05, 10.46, 0.47, 32)
        for k in range(8):
            theta = k * math.pi / 4
            x, z = dx + 9.3 * math.cos(theta), dz + 9.3 * math.sin(theta)
            recess.add_cylinder((x, dy + 2.4, z), 0.32, 0.18, 6)
        sign = 1 if dx > 0 else -1
        for k in range(3):
            oxide.add_box((dx + sign * (9.8 - k * 0.29), dy + 2.36, dz - 1 + k),
                          (1.0 + 0.42 * k, 0.08, 0.35), yaw=0.18)
        beacon.add_box((dx, dy + 0.6, dz + math.copysign(10.39, dz)), (2.6, 0.65, 0.35))
        optic.add_ring_duct((dx, dy - 1.2, dz), r_inner=7.6, r_outer=8.1, height=0.42, segs=32)

    # Brushed titanium dorsal spine, twin comms whip antennas, & landing skids
    trim.add_box((0.0, 6.6, 2.5), (3.2, 1.6, 10.5))
    trim.add_cylinder((-3.0, 11.5, 6.5), radius=0.45, height=12.0, segs=6, axis="y")
    trim.add_cylinder((3.0, 10.2, 6.5), radius=0.40, height=9.5, segs=6, axis="y")
    trim.add_box((-6.2, -7.8, 1.0), (1.4, 1.2, 16.0))
    trim.add_box((6.2, -7.8, 1.0), (1.4, 1.2, 16.0))
    trim.add_box((-5.2, -5.8, -3.5), (1.2, 4.0, 1.2))
    trim.add_box((5.2, -5.8, -3.5), (1.2, 4.0, 1.2))
    trim.add_box((-5.2, -5.8, 5.5), (1.2, 4.0, 1.2))
    trim.add_box((5.2, -5.8, 5.5), (1.2, 4.0, 1.2))

    # Bolted cheek plates, cooling fins and exposed undercoat at the leading edges.
    for side in (-1, 1):
        recess.add_box((side * 5.64, 0.2, -11.08), (2.55, 5.4, 0.46))
        for i in range(5):
            trim.add_box((side * 5.64, 1.92 - i * 0.88, -11.45), (2.12, 0.28, 0.55), pitch=-0.21)
        for i in range(8):
            recess.add_box((side * 3.15, 6.14, -4.4 + i * 1.48), (2.35, 0.22, 0.58))
        for i in range(5):
            oxide.add_box((side * (6.88 - (i % 3) * 0.12), 3.76, -9.6 + i * 4.7),
                          (0.28 + i * 0.04, 0.1, 0.85 + (i % 2) * 1.25), yaw=side * 0.07)
        trim.add_box((side * 6.82, -3.42, 0), (0.5, 0.9, 21.8))
        beacon.add_box((side * 3.5, 1.32, -14.12), (0.72, 0.72, 0.34))

    # Concentric lamp bezel and louvered optical strip (-Z forward).
    trim.add_cylinder((0, -5.2, -10.0), 3.42, 2.35, 32, "z")
    recess.add_cylinder((0, -5.2, -11.28), 2.97, 0.42, 32, "z")
    beacon.add_cylinder((0, -5.2, -11.53), 2.52, 0.24, 32, "z")
    recess.add_cylinder((0, -5.2, -11.7), 2.15, 0.23, 32, "z")
    recess.add_box((0, 0.2, -14.1), (7.3, 2.5, 0.55))
    optic.add_cylinder((0.0, -5.2, -10.0), radius=1.88, height=4.1, segs=32, axis="z")
    optic.add_box((0.0, 0.2, -14.2), (6.2, 1.6, 0.8))

    # Rear and dorsal amber telemetry beacons
    beacon.add_box((-4.5, 4.8, 8.8), (1.8, 1.4, 1.8))
    beacon.add_box((4.5, 4.8, 8.8), (1.8, 1.4, 1.8))
    beacon.add_box((0.0, 0.5, 11.4), (5.5, 1.4, 0.9))

    mat_hull = {
        "name": "RobCoOliveArmor",
        "pbrMetallicRoughness": {
            "baseColorFactor": [0.24, 0.26, 0.20, 1.0],
            "metallicFactor": 0.68,
            "roughnessFactor": 0.42,
        },
    }
    mat_trim = {
        "name": "WeatheredSteel",
        "pbrMetallicRoughness": {
            "baseColorFactor": [0.56, 0.54, 0.47, 1.0],
            "metallicFactor": 0.84,
            "roughnessFactor": 0.30,
        },
    }
    mat_optic = {
        "name": "RobCoCyanGlass",
        "pbrMetallicRoughness": {
            "baseColorFactor": [0.055, 0.42, 0.53, 1.0],
            "metallicFactor": 0.12,
            "roughnessFactor": 0.20,
        },
        "emissiveFactor": [0.035, 0.65, 0.82],
    }
    mat_beacon = {
        "name": "RobCoHazardAmber",
        "pbrMetallicRoughness": {
            "baseColorFactor": [1.0, 0.38, 0.10, 1.0],
            "metallicFactor": 0.10,
            "roughnessFactor": 0.24,
        },
        "emissiveFactor": [0.92, 0.36, 0.035],
    }

    mat_dark = {
        "name": "BlackenedMotor",
        "pbrMetallicRoughness": {"baseColorFactor": [0.025, 0.032, 0.032, 1.0],
                                 "metallicFactor": 0.38, "roughnessFactor": 0.67},
    }
    mat_oxide = {
        "name": "ChippedPrimer",
        "pbrMetallicRoughness": {"baseColorFactor": [0.35, 0.13, 0.038, 1.0],
                                 "metallicFactor": 0.13, "roughnessFactor": 0.91},
    }
    export_glb(
        path,
        [(hull, mat_hull), (trim, mat_trim), (optic, mat_optic), (beacon, mat_beacon),
         (recess, mat_dark), (oxide, mat_oxide)],
        "ReconDroneChassis",
    )


def build_rotor_glb(path: pathlib.Path) -> None:
    """Build a single centered four-blade ducted rotor spinner (+Y up)."""
    blades = MeshBuilder()
    blades.add_cylinder((0.0, 0.0, 0.0), radius=1.5, height=1.2, segs=8, axis="y")
    blades.add_box((0.0, 0.1, 0.0), (14.6, 0.35, 1.7), yaw=0.0, pitch=0.14)
    blades.add_box((0.0, 0.1, 0.0), (14.6, 0.35, 1.7), yaw=math.pi / 2, pitch=0.14)
    mat_blade = {
        "name": "CarbonRotorBlade",
        "pbrMetallicRoughness": {
            "baseColorFactor": [0.72, 0.78, 0.82, 1.0],
            "metallicFactor": 0.82,
            "roughnessFactor": 0.22,
        },
    }
    export_glb(path, [(blades, mat_blade)], "ReconDroneRotor")


def main() -> None:
    root = pathlib.Path(__file__).resolve().parent
    assets_dir = root / "assets"
    audio_dir = assets_dir / "audio"

    build_recon_drone_glb(assets_dir / "recon_drone.glb")
    build_rotor_glb(assets_dir / "recon_rotor.glb")

    write_mono_wav(audio_dir / "drone_deploy.wav", synth_drone_deploy())
    write_mono_wav(audio_dir / "drone_recall.wav", synth_drone_recall())
    write_mono_wav(audio_dir / "rotor_hum.wav", synth_rotor_hum())
    write_mono_wav(audio_dir / "mode_chirp.wav", synth_mode_chirp())
    print(f"Generated clean-room recon-drone GLB + WAV assets in {assets_dir}")


if __name__ == "__main__":
    main()
