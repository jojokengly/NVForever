#!/usr/bin/env python3
"""Generate clean-room procedural WAV assets for the dynamic-rain-wetness Code Mod.

Synthesizes seamless looping rain & wind beds, crackling thunder booms,
rad-storm discharge thunder, and a tactile UI click using only Python stdlib:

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


def make_seamless_loop(raw: list[float], fade_samples: int) -> list[float]:
    """Crossfade tail into head so looping audio never clicks at the boundary."""
    n = len(raw) - fade_samples
    if n <= fade_samples:
        return raw
    out = raw[:n]
    for i in range(fade_samples):
        alpha = i / float(fade_samples)
        out[i] = out[i] * alpha + raw[n + i] * (1.0 - alpha)
    return out


def synth_rain_loop(duration_s: float = 2.0) -> list[float]:
    rng = random.Random(0x2A1A_0001)
    fade = int(SAMPLE_RATE * 0.15)
    total = int(SAMPLE_RATE * duration_s) + fade
    raw: list[float] = []

    # 3-tap pink-ish filter + sparse droplet micro-pops
    b0 = b1 = b2 = 0.0
    drop_env = 0.0
    for i in range(total):
        t = i / SAMPLE_RATE
        white = rng.uniform(-1.0, 1.0)
        b0 = 0.996 * b0 + white * 0.045
        b1 = 0.975 * b1 + white * 0.095
        b2 = 0.860 * b2 + white * 0.160
        sheet = b0 * 0.65 + b1 * 0.45 + b2 * 0.30

        if rng.random() < 0.0045:
            drop_env = rng.uniform(0.35, 0.90)
        drop = drop_env * math.sin(2.0 * math.pi * (950.0 + 420.0 * math.sin(t * 7.0)) * t)
        drop_env *= 0.94

        shimmer = 0.92 + 0.08 * math.sin(2.0 * math.pi * 0.5 * t)
        raw.append((sheet * 0.82 + drop * 0.22 + white * 0.04) * shimmer * 0.58)
    return make_seamless_loop(raw, fade)


def synth_wind_howl(duration_s: float = 2.0) -> list[float]:
    rng = random.Random(0x511D_0002)
    fade = int(SAMPLE_RATE * 0.18)
    total = int(SAMPLE_RATE * duration_s) + fade
    raw: list[float] = []

    lp1 = lp2 = 0.0
    phase = 0.0
    for i in range(total):
        t = i / SAMPLE_RATE
        white = rng.uniform(-1.0, 1.0)
        lp1 = lp1 * 0.965 + white * 0.035
        lp2 = lp2 * 0.992 + lp1 * 0.008

        # Sweeping resonant howl (130..240 Hz)
        freq = 165.0 + 55.0 * math.sin(2.0 * math.pi * (t / duration_s))
        phase += 2.0 * math.pi * freq / SAMPLE_RATE
        howl = math.sin(phase) * (0.55 + 0.45 * lp1 * 4.0)
        gust = 0.65 + 0.35 * math.sin(2.0 * math.pi * (t / duration_s) + 0.7)
        raw.append((lp1 * 2.4 + lp2 * 3.0 + howl * 0.14) * gust * 0.52)
    return make_seamless_loop(raw, fade)


def synth_thunder_crack(duration_s: float = 2.2) -> list[float]:
    rng = random.Random(0x7401_0003)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    lp = lp_deep = 0.0
    for i in range(count):
        t = i / SAMPLE_RATE
        white = rng.uniform(-1.0, 1.0)
        # Initial sharp snap + secondary echo burst at 0.28s & 0.62s
        snap = white * math.exp(-t * 24.0)
        echo1 = white * math.exp(-((t - 0.28) * 9.0) ** 2) * 0.55
        echo2 = white * math.exp(-((t - 0.65) * 5.0) ** 2) * 0.35

        lp = lp * 0.94 + white * 0.06
        lp_deep = lp_deep * 0.988 + lp * 0.012
        sub_boom = math.sin(2.0 * math.pi * (44.0 - 8.0 * min(t, 1.5)) * t) * math.exp(-t * 1.9)
        body_env = math.exp(-t * 1.45)
        sample = snap * 0.75 + (echo1 + echo2) * 0.60 + (lp * 2.1 + lp_deep * 3.2) * body_env + sub_boom * 0.48
        out.append(sample * 0.75)
    return out


def synth_rad_thunder(duration_s: float = 2.0) -> list[float]:
    rng = random.Random(0x8AD7_0004)
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    lp = 0.0
    for i in range(count):
        t = i / SAMPLE_RATE
        white = rng.uniform(-1.0, 1.0)
        crack = white * math.exp(-t * 22.0)
        # Ionized plasma discharge whine sweeping down
        plasma_f = 680.0 * math.exp(-t * 3.2) + 85.0
        plasma = math.sin(2.0 * math.pi * plasma_f * t) * math.exp(-t * 4.5) * 0.24
        lp = lp * 0.955 + white * 0.045
        rumble = (math.sin(2.0 * math.pi * 54.0 * t) * 0.42 + lp * 2.5) * math.exp(-t * 1.7)
        out.append((crack * 0.68 + plasma + rumble) * 0.78)
    return out


def synth_ui_switch(duration_s: float = 0.08) -> list[float]:
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        env = math.exp(-t * 58.0)
        tone = math.sin(2.0 * math.pi * 1320.0 * t) * 0.55 + math.sin(2.0 * math.pi * 2480.0 * t) * 0.35
        out.append(tone * env * 0.45)
    return out


def main() -> None:
    audio_dir = pathlib.Path(__file__).resolve().parent / "assets" / "audio"
    write_mono_wav(audio_dir / "rain_loop.wav", synth_rain_loop())
    write_mono_wav(audio_dir / "wind_howl.wav", synth_wind_howl())
    write_mono_wav(audio_dir / "thunder_crack.wav", synth_thunder_crack())
    write_mono_wav(audio_dir / "rad_thunder.wav", synth_rad_thunder())
    write_mono_wav(audio_dir / "ui_switch.wav", synth_ui_switch())
    print(f"Generated procedural WAV assets in {audio_dir}")


if __name__ == "__main__":
    main()
