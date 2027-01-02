"""The color a lamp's beam adds to the sky, in the original and in NVForever.

    python tools/capture/script_beams/measure.py <folder with the pictures>

Reads `<set>-<place>-off.png`, `-on.png` and `-on2.png` (README.md) and prints the mean of on minus
off in display values (0 to 255): first over a box of open sky inside the beam, then the green alone
along a line across the Tops' beam, which falls to about 0 on both sides of it.
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image

SETS = ("orig", "before", "after", "both")
# Left, top, right, bottom in the 2560x1440 picture.
BOXES = {"tops": (1230, 260, 1330, 380), "gate": (1690, 260, 1740, 330)}
# Across the Tops' beam: rows, then the first, last and width of the steps.
LINE = ("tops", 300, 330, 1080, 1420, 20)


def added(folder, name, place, when):
    """The lit picture minus the dark one."""
    pair = []
    for state in (when, "off"):
        with Image.open(folder / f"{name}-{place}-{state}.png") as image:
            if image.size != (2560, 1440):
                raise SystemExit(f"{name}-{place}-{state}: {image.size}, not 2560x1440")
            pair.append(np.asarray(image.convert("RGB"), dtype=float))
    return pair[0] - pair[1]


def main(folder):
    folder = Path(folder)
    print("place picture set      red  green   blue")
    for place, (left, top, right, bottom) in BOXES.items():
        for name in SETS:
            for when in ("on", "on2"):
                r, g, b = added(folder, name, place, when)[top:bottom, left:right].mean((0, 1))
                print(f"{place:5} {when:7} {name:6} {r:6.1f} {g:6.1f} {b:6.1f}")
    place, top, bottom, first, last, step = LINE
    print(f"{place}, green across the beam, x {first} to {last} in steps of {step}, y {top} to {bottom}")
    for name in SETS:
        row = added(folder, name, place, "on")[top:bottom, :, 1].mean(0)
        print(f"{name:6}", *(f"{row[x : x + step].mean():3.0f}" for x in range(first, last, step)))


if __name__ == "__main__":
    main(*sys.argv[1:])
