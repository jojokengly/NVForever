"""Check the splat model against pictures it wasn't made from: the table of docs/spec-notes/screen-splatter.md section 5 (1920x1080, October 18, 2026).

Usage: python darkening.py ATLAS MINSIZE MAXSIZE MINOPACITY MAXOPACITY CHANCE MINOPACITY2 MAXOPACITY2
ATLAS as for fit_splats.py; the numbers are your own copy's game settings fBloodSplatterMinSize and so on (OpacityChance for CHANCE).
Puts the calls' splats on a small 16:9 screen many times and prints the mean darkening beside the table's, with a splat's side as a share of the height
(2 x the size setting) or of the width (1.5 x, the same at 4:3), and with the fade beginning at 40% of the time or at once.
"""
import sys

import numpy as np

from fit_splats import cells, sample

W, H = 240, 135
SEEN = [(10, 1, 1, .02), (100, 1, 1, .13), (10, 3, 1, .23), (10, 1, 2, .07), (10, 2, 2, .19), (50, 2, 2, .61), (100, 2, 2, .87)]
LATER = [(.5, .87), (5.5, .82), (10.5, .72), (15.5, .49), (21, .06)]


def darkening(shapes, settings, rng, count, size, opacity, unit, age=0., start=.4, time=20):
    left = 1 if age <= start * time else max(0, 1 - (age - start * time) / (time - start * time))
    low, high, dim, full, chance, dim2, full2 = settings
    out = []
    for _ in range(6 if count > 40 else 24):
        light = np.ones((H, W))
        for _ in range(count):
            x, y, s = rng.random() * W, rng.random() * H, rng.uniform(low, high) * size * unit
            o = (rng.uniform(dim2, full2) if rng.random() < chance else rng.uniform(dim, full)) * opacity * left
            box = np.s_[max(0, int(y - s / 2)):int(y + s / 2) + 1, max(0, int(x - s / 2)):int(x + s / 2) + 1]
            ys, xs = (a[box] for a in np.mgrid[:H, :W])
            light[box] *= (1 - np.clip(o * sample(shapes[rng.integers(4)], (xs - x) / s + .5, (ys - y) / s + .5), 0, 1)) ** 2
        out.append(1 - light.mean())
    return np.mean(out)


def main(atlas, *settings):
    shapes, settings, rng = cells(atlas), [float(v) for v in settings], np.random.default_rng(1)
    print("count size opacity | seen, by height, by width")
    for n, s, o, seen in SEEN:
        print(f"{n:>4} {s} {o} | {seen:.2f} {darkening(shapes, settings, rng, n, s, o, 2 * H):.2f} {darkening(shapes, settings, rng, n, s, o, 1.5 * W):.2f}")
    print("100 splats, size 2, opacity 2, seconds | seen, fade from 40%, fade from the start")
    for t, seen in LATER:
        print(f"{t:4} | {seen:.2f} {darkening(shapes, settings, rng, 100, 2, 2, 2 * H, t):.2f} {darkening(shapes, settings, rng, 100, 2, 2, 2 * H, t, 0):.2f}")


if __name__ == "__main__":
    main(*sys.argv[1:])
