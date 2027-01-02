"""How much red the original's splats keep, over what they leave of green and blue.

Usage: python red.py ALPHA COLOR FOLDER...
FOLDERs as for measure.py (lossless pictures). ALPHA and COLOR are textures\\gore\\screenbloodalpha01opt.dds and screenbloodcolor01opt.dds, out of your own copy.
A splat leaves (1 - a) ** 2 of the shown green, a = min(1, opacity * alpha) (fit_splats.py). For each one that stands alone and fits (error under GOOD) this takes
the red beyond that share, and its strength F: the least squares factor on a * c, c being the red of the color texture (0 to 1). Then it sets rules for F beside
each other, S being the clean picture's red at the splat's middle, x and y that middle from the top left (0 to 1): the factor, and the rms of what is left.
Also printed: the most any pixel's red, green or blue rose over the clean picture (a light of its own would show there; 1 to 2 is the sky's own noise), and
for every picture with 10 or more splats in it how much darker it is.
"""
import sys
from multiprocessing import Pool

import numpy as np
from PIL import Image

import fit_splats as fs
from measure import CUT, load, read, splats

APART, TINT = 190, .58


def rgb(path):
    a = np.asarray(Image.open(path).convert("RGB"), dtype=float)
    return a[CUT[1]:a.shape[0] - CUT[3], CUT[0]:a.shape[1] - CUT[2]]


def one(job):
    fit, color = job
    b, err, i, way, (x, y, side, opacity), (h, w) = fs.fit(fit)
    if not err < fs.GOOD:
        return None
    clean, now = rgb(fit[1]), rgb(fit[2])
    ys, xs = np.mgrid[int(max(0, y - side / 2)):int(min(h, y + side / 2)):2, int(max(0, x - side / 2)):int(min(w, x + side / 2)):2]
    turn, u, v = fs.WAYS[way], (xs - x) / side + .5, (ys - y) / side + .5
    a = np.clip(opacity * fs.sample(turn(fit[5][i]), u, v), 0, 1)
    c, n = turn(color[i]), color[i].shape[0]
    s, z = clean[ys, xs], now[ys, xs]
    more = z[..., 0] - z[..., 1] / np.maximum(s[..., 1], 1) * s[..., 0]
    f = a * fs.sample(c, u, v)
    return x / w, y / h, opacity, (f * more).sum() / (f * f).sum(), clean[int(min(h - 1, max(0, y))), int(min(w - 1, max(0, x))), 0]


def main(alpha, color, *folders):
    shapes = fs.cells(alpha)
    red = np.asarray(Image.open(color).convert("RGB"), dtype=float)[:, :, 0] / 255
    n = red.shape[0] // 2
    red = [np.pad(red[i // 2 * n:i // 2 * n + n, i % 2 * n:i % 2 * n + n], 1) for i in range(4)]
    jobs, rise = [], 0
    for folder in folders:
        pics = read(folder)
        for b in sorted({b for b, k in pics if k == 0 and (b, -1) in pics}):
            clean, now = pics[b, -1][1], pics[b, 0][1]
            c = load(clean)
            found = splats(c, load(now))
            if len(found) >= 10:
                print(f"case {b}: {len(found)} splats counted, {1 - rgb(now).mean() / rgb(clean).mean():.2f} darker")
            rise = max(rise, (rgb(now) - rgb(clean)).max())
            jobs += [((b, clean, now, x, y, shapes), red) for v, x, y in found if v > .05 and 60 < x < c.shape[1] - 60 and 60 < y < c.shape[0] - 60
                     and all(np.hypot(x - p, y - q) > APART for _, p, q in found if (p, q) != (x, y))]
    with Pool() as pool:
        seen = np.array([r for r in pool.imap(one, jobs) if r])
    x, y, opacity, f, s = seen.T
    print(f"most any pixel rose: {rise:.0f} of 255\n{len(jobs)} splats alone, {len(seen)} fitted; F {f.min():.0f} to {f.max():.0f}, mean {f.mean():.1f}, spread {f.std():.1f}")
    for name, q in {"the same everywhere": np.ones_like(s), "S": s, "S (x + y)": s * (x + y), "S x": s * x, "S y": s * y, "S max(x, y)": s * np.maximum(x, y), "S hypot(x, y)": s * np.hypot(x, y), "S (0.2 + x + y)": s * (.2 + x + y)}.items():
        k = (q * f).sum() / (q * q).sum()
        print(f"{name:20} factor {k:6.3f}, rms left {((f - k * q) ** 2).mean() ** .5:5.2f}")
    q = TINT * s * (x + y)
    print(f"{TINT} S (x + y), fixed: rms left {((f - q) ** 2).mean() ** .5:.2f}, mean of F / rule {(f / q).mean():.2f}, its correlation with the opacity {np.corrcoef(f / q, np.minimum(opacity, 1))[0, 1]:.2f}")


if __name__ == "__main__":
    main(*sys.argv[1:])
