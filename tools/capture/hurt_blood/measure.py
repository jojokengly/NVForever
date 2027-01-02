"""Count the blood splats in the pictures taken at the PIC lines of a hurtblood log, and follow their fade.

Usage: python measure.py FOLDER [fade]
FOLDER holds frames.csv (picture name, frame ms, line ms, log line) and the lossless pictures beside it (BMP or PNG). Each case is compared with its own last
picture before the hit. The window's frame is cut off (CUT); the numbers below are for a game window 998 pixels wide.
  (nothing)  per picture: how many splats. A splat has a sharp dark core, so each core is one local peak of the darkening (-ln of brightness / clean
             brightness, green), after taking away its wide surroundings; two peaks closer than MERGE are one splat (one of the shapes has two weak peaks).
             Splats on top of each other, or with their middle off the screen, are missed: the count is a lower limit, never too high in still pictures.
  fade       per picture: game clock since the case's first picture, and how dark the cores of its first splats still are (median; 1 = as in the fourth picture)
"""
import csv
import sys
from pathlib import Path

import numpy as np
from PIL import Image

CUT = (2, 33, 2, 3)  # left, top, right, bottom
NARROW, WIDE = 4, 14  # blur of the core and of its surroundings, pixels
LEAST = 0.02  # a peak's height
REACH, MERGE, EDGE = 9, 24, 40


def load(p):
    a = np.asarray(Image.open(p).convert("RGB"), dtype=float)[:, :, 1]
    return a[CUT[1]:a.shape[0] - CUT[3], CUT[0]:a.shape[1] - CUT[2]]


def blur(f, s, shape):
    fy, fx = np.fft.fftfreq(shape[0])[:, None], np.fft.rfftfreq(shape[1])[None]
    return np.fft.irfft2(f * np.exp(-2 * (np.pi * s) ** 2 * (fx * fx + fy * fy)), shape)


def splats(clean, now):
    """[(height, x, y)], the strongest first."""
    dark = np.pad(-np.log((now + .5) / (clean + .5)), EDGE, mode="reflect")
    f = np.fft.rfft2(dark)
    d = blur(f, NARROW, dark.shape) - blur(f, WIDE, dark.shape)
    view, n = np.lib.stride_tricks.sliding_window_view, 2 * REACH + 1
    top = view(view(np.pad(d, REACH, constant_values=-1), (n, 1)).max((2, 3)), (1, n)).max((2, 3))
    found = []
    for y, x in np.argwhere((d == top) & (d > LEAST)):
        if EDGE - 6 <= y < d.shape[0] - EDGE + 6 and EDGE - 6 <= x < d.shape[1] - EDGE + 6:
            found.append((float(d[y, x]), int(x) - EDGE, int(y) - EDGE))
    kept = []
    for v, x, y in sorted(found, reverse=True):
        if all((x - a) ** 2 + (y - b) ** 2 > MERGE ** 2 for _, a, b in kept):
            kept.append((v, x, y))
    return kept


def read(folder):
    """{(case, picture): (log fields, file)}; of the frames kept around a line, the last one, and of repeated lines the last."""
    lines = {}
    for r in csv.DictReader(open(Path(folder) / "frames.csv")):
        lines[r["name"].rsplit("_", 1)[0]] = r["line"].split("|")
    out = {}
    for name, f in sorted(lines.items()):
        files = sorted(p for p in Path(folder).glob(name + "_*") if p.suffix.lower() in (".bmp", ".png"))
        if files:
            out[int(f[2]), int(f[3])] = (f, files[-1])
    return out


def fade(pics, b):
    core = lambda a, x, y: a[y - 3:y + 4, x - 3:x + 4].mean() + .5
    shown = sorted(k for c, k in pics if c == b and k >= 0)
    clean, ref = load(pics[b, -1][1]), load(pics[b, shown[3]][1])
    first = [(x, y) for v, x, y in splats(clean, load(pics[b, shown[1]][1])) if v > .08 and 10 < x < clean.shape[1] - 10 and 10 < y < clean.shape[0] - 10]
    for k in shown:
        now = load(pics[b, k][1])
        left = [(1 - core(now, x, y) / core(clean, x, y)) / (1 - core(ref, x, y) / core(clean, x, y)) for x, y in first]
        print(f"{b:>3} {k:>3} {float(pics[b, k][0][7]) - float(pics[b, shown[0]][0][7]):6.2f} {np.median(left):5.2f}")


def main(folder, what=""):
    pics = read(folder)
    if what == "fade":
        print("case picture game_clock darkness")
        for b in sorted({b for b, k in pics if k > 3}):
            fade(pics, b)
        return
    print("case picture seconds_since_hit health splats")
    for (b, k), (f, p) in sorted(pics.items()):
        if k >= 0 and (b, -1) in pics:
            print(f"{b:>3} {k:>3} {float(f[4]):7.3f} {f[5]:>7} {len(splats(load(pics[b, -1][1]), load(p))):4d}")


if __name__ == "__main__":
    main(*sys.argv[1:])
