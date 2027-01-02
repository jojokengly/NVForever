"""What a street lamp's beam adds to the picture: the mean difference of two pictures of the
original from one camera, one with the flickering lamp by the Tops lit and one with it dark.

    python tools/capture/emittance_fade/cone.py FOLDER

FOLDER holds strip-lamps-orig.png (lit) and strip-lamps-orig-wait.png (dark); README.md says how
they were taken. Prints the mean in display values (0-255) in a box inside the cone.
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image

BOX = (1390, 720, 1500, 880)  # left, top, right, bottom on a picture of 2560 x 1440


def main(folder):
    lit, dark = (np.asarray(Image.open(Path(folder) / f"{n}.png").convert("RGB")).astype(int) for n in ("strip-lamps-orig", "strip-lamps-orig-wait"))
    left, top, right, bottom = BOX
    added = (lit - dark)[top:bottom, left:right].mean((0, 1))
    print("added by the cone: " + ", ".join(f"{c:.1f}" for c in added))


if __name__ == "__main__":
    main(*sys.argv[1:])
