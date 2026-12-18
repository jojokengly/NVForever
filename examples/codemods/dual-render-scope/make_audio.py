#!/usr/bin/env python3
"""Generate clean-room procedural WAV audio cues for dual-render-scope.

Synthesizes tactile mechanical optic latch, turret zoom detent, and electronic
vision-mode relay cues into `assets/*.wav` using only Python's standard library.

Usage:
    python make_audio.py
"""

from __future__ import annotations

import math
import pathlib
import random
import struct
import wave

SAMPLE_RATE = 22050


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


def synth_scope_toggle(duration_s: float = 0.16) -> list[float]:
    """Crisp mechanical flip-up optic latch click + glass housing thump."""
    rng = random.Random(0x5C09_E101)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        # Initial metallic latch snap
        latch = math.sin(2.0 * math.pi * (1650.0 * math.exp(-t * 36.0) + 420.0) * t) * math.exp(-t * 42.0) * 0.55
        # Secondary detent lock at t = 0.032s
        t2 = max(0.0, t - 0.032)
        lock_env = math.exp(-t2 * 38.0) if t >= 0.032 else 0.0
        lock = math.sin(2.0 * math.pi * (980.0 - t2 * 1400.0) * t2) * lock_env * 0.45
        # Short damped mechanical transient noise
        noise = rng.uniform(-1.0, 1.0) * math.exp(-t * 65.0) * 0.25
        out.append(latch + lock + noise)
    return out


def synth_scope_zoom(duration_s: float = 0.11) -> list[float]:
    """Precision knurled magnification turret detent click."""
    rng = random.Random(0x5C09_E202)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        env = math.exp(-t * 52.0)
        ping = math.sin(2.0 * math.pi * (2400.0 * math.exp(-t * 28.0) + 640.0) * t) * 0.50
        body = math.sin(2.0 * math.pi * 310.0 * t) * math.exp(-t * 34.0) * 0.25
        tick = rng.uniform(-1.0, 1.0) * math.exp(-t * 90.0) * 0.30
        out.append((ping + tick) * env + body)
    return out


def synth_scope_mode(duration_s: float = 0.19) -> list[float]:
    """Electronic NVG/FLIR optic relay click + subtle capacitor whine."""
    rng = random.Random(0x5C09_E303)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        relay = math.sin(2.0 * math.pi * 1350.0 * t) * math.exp(-t * 60.0) * 0.38
        sweep_freq = 760.0 + 1120.0 * (1.0 - math.exp(-t * 18.0))
        chirp = math.sin(2.0 * math.pi * sweep_freq * t) * math.exp(-t * 16.0) * 0.32
        snap = rng.uniform(-1.0, 1.0) * math.exp(-t * 85.0) * 0.18
        out.append(relay + chirp + snap)
    return out


def main() -> None:
    assets_dir = pathlib.Path(__file__).resolve().parent / "assets"
    write_mono_wav(assets_dir / "scope_toggle.wav", synth_scope_toggle())
    write_mono_wav(assets_dir / "scope_zoom.wav", synth_scope_zoom())
    write_mono_wav(assets_dir / "scope_mode.wav", synth_scope_mode())
    print(f"Generated 3 procedural WAV files in {assets_dir}")


if __name__ == "__main__":
    main()
