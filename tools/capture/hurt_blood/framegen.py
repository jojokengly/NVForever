"""Compare generated frames with the real ones around them: does the blood keep its red, and is the HUD the same?

Usage: python framegen.py FRAMESDIR
FRAMESDIR holds what NVForever writes with NVF_FRAME_GEN_CAPTURE_DIR (NNN-0-hudless.png, NNN-1-generated.png, NNN-2-real.png). Values are 0 to 255.
  cores  pixels the blood leaves red and nothing else (real: red over 40, green under 5, and darker than without the interface): their mean red in both
  HUD    pixels of the bottom sixth that the interface makes brighter by more than 40: the mean and the 99th percentile of the largest channel's difference
"""
import sys
from pathlib import Path

import numpy as np
from PIL import Image


def main(folder):
    print("pair | cores: pixels, red real, red generated | HUD: pixels, difference, 99th percentile")
    for p in sorted(Path(folder).glob("*-2-real.png")):
        n = p.name[:3]
        bare, made, real = (np.asarray(Image.open(p.with_name(f"{n}-{k}.png")).convert("RGB")).astype(float) for k in ("0-hudless", "1-generated", "2-real"))
        core = (bare.sum(2) - real.sum(2) > 90) & (real[..., 0] > 40) & (real[..., 1] < 5)
        hud = (real - bare).max(2) > 40
        hud[: hud.shape[0] * 5 // 6] = False
        off = np.abs(real - made).max(2)[hud]
        red = f"{core.sum():6} {real[core][:, 0].mean():5.1f} {made[core][:, 0].mean():5.1f}" if core.any() else "     0     -     -"
        print(f" {n} | {red} | {hud.sum():6} {off.mean():5.2f} {np.percentile(off, 99):4.0f}")


if __name__ == "__main__":
    main(sys.argv[1])
