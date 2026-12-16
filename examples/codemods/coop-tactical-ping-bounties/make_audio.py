#!/usr/bin/env python3
"""Generate clean-room procedural WAV audio cues for coop-tactical-ping-bounties.

Uses only Python standard library modules (math, pathlib, struct, wave) to
synthesize 22050 Hz mono 16-bit PCM WAV assets under assets/audio/.

Usage:
    python make_audio.py
"""

from __future__ import annotations

import math
import pathlib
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


def envelope(t: float, attack: float, decay_rate: float, duration: float) -> float:
    att = min(1.0, t / max(attack, 1e-4))
    rel = min(1.0, max(0.0, (duration - t) / 0.025))
    return att * rel * math.exp(-t * decay_rate)


def synth_ping_danger(duration_s: float = 0.34) -> list[float]:
    """Urgent dual-pulse tactical danger alert chirp."""
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        # Two crisp pulses at t=0.00 and t=0.14
        p1 = math.exp(-t * 22.0) * math.sin(2.0 * math.pi * (1240.0 - 220.0 * t) * t)
        t2 = t - 0.14
        p2 = 0.0
        if t2 >= 0.0:
            p2 = math.exp(-t2 * 18.0) * math.sin(2.0 * math.pi * (1040.0 - 180.0 * t2) * t2)
        sub = 0.22 * math.sin(2.0 * math.pi * 310.0 * t) * math.exp(-t * 10.0)
        fade = min(1.0, t / 0.006) * min(1.0, (duration_s - t) / 0.02)
        out.append((0.55 * (p1 + p2) + sub) * fade)
    return out


def synth_ping_loot(duration_s: float = 0.36) -> list[float]:
    """Warm golden fifth-harmonic loot chime."""
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        env = envelope(t, 0.008, 7.5, duration_s)
        f1 = 880.0
        f2 = 1318.5  # E6 fifth shimmer
        tone1 = math.sin(2.0 * math.pi * f1 * t) * 0.45
        tone2 = 0.0
        if t >= 0.055:
            t2 = t - 0.055
            tone2 = math.sin(2.0 * math.pi * f2 * t2) * 0.48 * math.exp(-t2 * 8.0)
        shimmer = 0.14 * math.sin(2.0 * math.pi * 2637.0 * t) * math.exp(-t * 14.0)
        out.append((tone1 * env) + tone2 + shimmer)
    return out


def synth_ping_move(duration_s: float = 0.30) -> list[float]:
    """Clean ascending cyan waypoint sonar lock."""
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        freq = 620.0 if t < 0.09 else 930.0
        local_t = t if t < 0.09 else (t - 0.09)
        env = min(1.0, local_t / 0.006) * math.exp(-local_t * 12.0)
        fade_end = min(1.0, (duration_s - t) / 0.02)
        tone = math.sin(2.0 * math.pi * freq * local_t) * 0.55
        harmonic = math.sin(2.0 * math.pi * freq * 2.0 * local_t) * 0.14
        out.append((tone + harmonic) * env * fade_end)
    return out


def synth_bounty_accept(duration_s: float = 0.24) -> list[float]:
    """Tactical terminal confirmation click + lock tone."""
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        env = envelope(t, 0.005, 11.0, duration_s)
        f = 520.0 if t < 0.08 else 780.0
        body = 0.52 * math.sin(2.0 * math.pi * f * t)
        overtone = 0.18 * math.sin(2.0 * math.pi * f * 1.5 * t)
        out.append((body + overtone) * env)
    return out


def synth_bounty_complete(duration_s: float = 0.85) -> list[float]:
    """Celebratory Mojave bounty completion arpeggio chime."""
    notes = [
        (0.00, 523.25),   # C5
        (0.11, 659.25),   # E5
        (0.22, 783.99),   # G5
        (0.34, 1046.50),  # C6
    ]
    count = int(SAMPLE_RATE * duration_s)
    out: list[float] = []
    for i in range(count):
        t = i / SAMPLE_RATE
        val = 0.0
        for start, freq in notes:
            dt = t - start
            if dt >= 0.0:
                att = min(1.0, dt / 0.01)
                dec = math.exp(-dt * 4.8)
                val += 0.28 * att * dec * (
                    math.sin(2.0 * math.pi * freq * dt)
                    + 0.25 * math.sin(2.0 * math.pi * freq * 2.0 * dt)
                )
        fade_end = min(1.0, (duration_s - t) / 0.04)
        out.append(val * fade_end)
    return out


def main() -> None:
    audio_dir = pathlib.Path(__file__).resolve().parent / "assets" / "audio"
    write_mono_wav(audio_dir / "ping_danger.wav", synth_ping_danger())
    write_mono_wav(audio_dir / "ping_loot.wav", synth_ping_loot())
    write_mono_wav(audio_dir / "ping_move.wav", synth_ping_move())
    write_mono_wav(audio_dir / "bounty_accept.wav", synth_bounty_accept())
    write_mono_wav(audio_dir / "bounty_complete.wav", synth_bounty_complete())
    print(f"Generated 5 procedural WAV assets in {audio_dir}")


if __name__ == "__main__":
    main()
