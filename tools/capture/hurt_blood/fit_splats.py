"""Fit the game's own splat shapes to the splats that stand alone in the original's pictures: which shape, which way up, how large, how opaque.

Usage: python fit_splats.py FOLDER ATLAS
FOLDER as for measure.py (lossless pictures). ATLAS is textures\\gore\\screenbloodalpha01opt.dds, taken out of your own copy's texture archive.
Model: a splat leaves (1 - min(1, opacity * alpha)) ** 2 of the shown green value, alpha being one of the atlas's four cells stretched over a square.
For every splat with no other within ALONE pixels the four shapes are tried as they are, turned by half a turn, and mirrored both ways; the best one is printed:
case, shape, way, error (rms of the darkening), middle x y, side as a share of the picture's width and height, opacity. Then a summary of those with an error
under GOOD (the others lie on a splat that measure.py missed, or on the creature).
"""
import sys
from multiprocessing import Pool

import numpy as np
from PIL import Image

from measure import load, read, splats

ALONE, AROUND, STEP, GOOD = 215, 140, 4, .008
WAYS = {"as it is": lambda q: q, "half a turn": lambda q: q[::-1, ::-1], "upside down": lambda q: q[::-1], "mirrored": lambda q: q[:, ::-1]}


def cells(atlas):
    a = np.asarray(Image.open(atlas).convert("RGBA"), dtype=float)[:, :, 3] / 255
    n = a.shape[0] // 2
    return [np.pad(a[i // 2 * n:i // 2 * n + n, i % 2 * n:i % 2 * n + n], 1) for i in range(4)]


def sample(q, u, v):
    n = q.shape[0] - 2
    u, v = np.clip(u * n + .5, 0, n + .999), np.clip(v * n + .5, 0, n + .999)
    x, y = u.astype(int), v.astype(int)
    a, b = u - x, v - y
    return (q[y, x] * (1 - a) + q[y, x + 1] * a) * (1 - b) + (q[y + 1, x] * (1 - a) + q[y + 1, x + 1] * a) * b


def fit(job):
    b, clean, now, x, y, shapes = job
    c, z = load(clean), load(now)
    box = np.s_[max(0, y - AROUND):y + AROUND:STEP, max(0, x - AROUND):x + AROUND:STEP]
    seen = 1 - (z[box] + .5) / (c[box] + .5)
    ys, xs = (a[box].astype(float) for a in np.mgrid[:c.shape[0], :c.shape[1]])
    best = None
    for i, shape in enumerate(shapes):
        for way, turn in WAYS.items():
            q = turn(shape)
            model = lambda p: 1 - (1 - np.clip(p[3] * sample(q, (xs - p[0]) / p[2] + .5, (ys - p[1]) / p[2] + .5), 0, 1)) ** 2
            p, damp = np.array([x, y, 220, .6], dtype=float), 1e-2
            m = model(p)
            err = ((seen - m) ** 2).sum()
            for _ in range(15):
                j = np.stack([((model(p + h * np.eye(4)[k]) - m) / h).ravel() for k, h in enumerate((.5, .5, .5, .01))], 1)
                jj, e, before = j.T @ j, (seen - m).ravel(), err
                for _ in range(5):
                    new = p + np.linalg.solve(jj + np.diag(damp * np.diag(jj) + 1e-9), j.T @ e)
                    new[2] = np.clip(new[2], 80, 400)
                    m2 = model(new)
                    if ((seen - m2) ** 2).sum() < err:
                        p, m, err, damp = new, m2, ((seen - m2) ** 2).sum(), damp / 6
                        break
                    damp *= 6
                if before - err < 1e-4 * before:
                    break
            r = ((err / seen.size) ** .5, i, way, p)
            best = r if best is None or r[0] < best[0] else best
    return (b, *best, c.shape)


def main(folder, atlas):
    pics, shapes, jobs = read(folder), cells(atlas), []
    for b in sorted({b for b, k in pics if k == 1 and (b, -1) in pics}):
        clean, now = pics[b, -1][1], pics[b, 1][1]
        c = load(clean)
        found = splats(c, load(now))
        jobs += [(b, clean, now, x, y, shapes) for v, x, y in found if v > .035 and 40 < x < c.shape[1] - 40 and 40 < y < c.shape[0] - 40
                 and all(np.hypot(x - p, y - q) > ALONE for _, p, q in found if (p, q) != (x, y))]
    print("case shape way error x y side/width side/height opacity")
    good = []
    with Pool() as pool:
        for b, err, i, way, p, (h, w) in pool.imap(fit, jobs):
            print(f"{b:>3} {i} {way:<11} {err:.4f} {p[0]:4.0f} {p[1]:4.0f} {p[2] / w:.3f} {p[2] / h:.3f} {p[3]:.2f}")
            if err < GOOD:
                good.append((i, way, p[2] / h, p[3]))
    side, opacity = (np.array([g[k] for g in good]) for k in (2, 3))
    print(f"{len(jobs)} alone, {len(good)} fitted; each shape {np.bincount([g[0] for g in good], minlength=4)}; " + ", ".join(f"{w} {sum(g[1] == w for g in good)}" for w in WAYS))
    print(f"side/height {side.min():.3f} to {side.max():.3f}, mean {side.mean():.3f}; opacity {opacity.min():.2f} to {opacity.max():.2f}, mean {opacity.mean():.2f}")


if __name__ == "__main__":
    main(*sys.argv[1:3])
