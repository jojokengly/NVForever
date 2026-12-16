#!/usr/bin/env python3
"""Generate clean-room procedural WAV audio cues for tactical-grapple.

Synthesizes five 22050 Hz 16-bit mono PCM WAV files under assets/:
  - assets/grapple_fire.wav     (pneumatic launcher snap + coil whine)
  - assets/grapple_latch.wav    (metallic anchor piton lock + spark chime)
  - assets/grapple_reel.wav     (high-RPM mechanical winch servo hum)
  - assets/grapple_release.wav  (pneumatic unlatch hiss + tension drop)

  - assets/grapple_wind.wav     (looping, filtered slipstream)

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


def synth_grapple_fire(duration_s: float = 0.21) -> list[float]:
    rng = random.Random(0x7AC7_1CA1)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    phase = 0.0
    for i in range(count):
        t = i / SAMPLE_RATE
        env = math.exp(-t * 13.0)
        freq = 1450.0 * math.exp(-t * 10.5) + 210.0
        phase += 2.0 * math.pi * freq / SAMPLE_RATE
        coil = math.sin(phase) * 0.48 + math.sin(phase * 2.03) * 0.16
        snap = rng.uniform(-1.0, 1.0) * math.exp(-t * 28.0) * 0.52
        out.append((coil + snap) * env * 0.92)
    return out


def synth_grapple_latch(duration_s: float = 0.19) -> list[float]:
    rng = random.Random(0x1A7C_4001)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        attack = min(1.0, t / 0.004)
        clang = (
            math.sin(2.0 * math.pi * 880.0 * t) * 0.36 * math.exp(-t * 19.0)
            + math.sin(2.0 * math.pi * 1320.0 * t) * 0.28 * math.exp(-t * 15.0)
            + math.sin(2.0 * math.pi * 2460.0 * t) * 0.20 * math.exp(-t * 26.0)
        )
        spark = rng.uniform(-1.0, 1.0) * math.exp(-t * 34.0) * 0.42
        out.append(attack * (clang + spark) * 0.95)
    return out


def synth_grapple_reel(duration_s: float = 0.48) -> list[float]:
    rng = random.Random(0x5EE1_9002)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    phase = 0.0
    for i in range(count):
        t = i / SAMPLE_RATE
        fade_in = min(1.0, t / 0.03)
        fade_out = min(1.0, max(0.0, (duration_s - t) / 0.08))
        env = fade_in * fade_out
        freq = 320.0 + 460.0 * (t / duration_s)
        phase += 2.0 * math.pi * freq / SAMPLE_RATE
        motor = math.sin(phase) * 0.32 + math.sin(phase * 2.0) * 0.14
        ratchet = (0.5 + 0.5 * math.sin(2.0 * math.pi * 42.0 * t)) * rng.uniform(-0.28, 0.28)
        out.append((motor + ratchet) * env * 0.78)
    return out


def synth_grapple_release(duration_s: float = 0.16) -> list[float]:
    rng = random.Random(0x0E1E_A5E3)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    phase = 0.0
    for i in range(count):
        t = i / SAMPLE_RATE
        env = math.exp(-t * 16.0)
        freq = 760.0 * math.exp(-t * 12.0) + 140.0
        phase += 2.0 * math.pi * freq / SAMPLE_RATE
        unlatch = math.sin(phase) * 0.35
        hiss = rng.uniform(-1.0, 1.0) * math.exp(-t * 14.0) * 0.42
        out.append((unlatch + hiss) * env * 0.88)
    return out


def synth_wind() -> list[float]:
    """Loop two bands of filtered noise with a soft crossfade at the splice."""
    rng = random.Random(0xCE11)
    length, overlap = 2 * SAMPLE_RATE, SAMPLE_RATE // 6
    low = mid = high = 0.0
    signal = []
    for _ in range(length + overlap):
        sample = rng.uniform(-1, 1)
        low += 0.015 * (sample - low)
        mid += 0.084 * (sample - mid)
        high += 0.31 * (sample - high)
        signal.append(1.42 * (mid - low) + 0.22 * (high - mid))
    for i in range(overlap):
        angle = i * math.pi / (2 * overlap)
        signal[i] = signal[length+i] * math.cos(angle) + signal[i] * math.sin(angle)
    return signal[:length]


def main() -> None:
    assets_dir = pathlib.Path(__file__).resolve().parent / "assets"
    write_mono_wav(assets_dir / "grapple_fire.wav", synth_grapple_fire())
    write_mono_wav(assets_dir / "grapple_latch.wav", synth_grapple_latch())
    write_mono_wav(assets_dir / "grapple_reel.wav", synth_grapple_reel())
    write_mono_wav(assets_dir / "grapple_release.wav", synth_grapple_release())
    write_mono_wav(assets_dir / "grapple_wind.wav", synth_wind())
    print(f"Generated 5 tactical-grapple WAV assets in {assets_dir}")


if __name__ == "__main__":
    main()
