"""Does a surface that names a light as its emittance source follow the light's fade?

    python tools/capture/emittance_fade/measure.py FOLDER [PICTURE ...]

FOLDER holds the pictures named in README.md, all from one camera. Prints the mean colour
(display values, 0-255) of three boxes in each. Without names: the original's four.

Needs Python 3.10, numpy and Pillow.
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image

# Box: left, top, right, bottom on a picture of 1920 x 1080.
BOXES = {
    "lamp head": (900, 190, 1000, 260),
    "beam": (910, 400, 960, 470),
    "wall": (1300, 260, 1400, 330),
}
PICTURES = ["lamp-L2", "lamp-nofw", "lamp-L6", "lamp-L5"]


def boxes(path):
    picture = Image.open(path).convert("RGB")
    k = picture.width / 1920
    a = np.asarray(picture).astype(np.float64)
    return {n: a[round(t * k):round(b * k), round(l * k):round(r * k)].mean((0, 1)) for n, (l, t, r, b) in BOXES.items()}


def main(folder, *pictures):
    for name in pictures or PICTURES:
        shown = "  ".join(f"{n} ({', '.join(f'{c:3.0f}' for c in v)})" for n, v in boxes(Path(folder) / f"{name}.png").items())
        print(f"{name:16} {shown}")


if __name__ == "__main__":
    main(*sys.argv[1:])
