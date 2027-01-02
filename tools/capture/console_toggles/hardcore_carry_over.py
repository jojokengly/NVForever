"""Does the original game's Hardcore setting reach a new game or another save?

Uses console_toggles.py's driver (same folder; read its notes first). `player.IsHardcore` prints
1 for on, 0 for off. A new game plays its opening film in full, about 5 minutes, and is read in
Doc Mitchell's house while the screen is still black, before Doc speaks.

    python hardcore_carry_over.py --game <test copy> --save <test save> --out <folder> [job ...]

Jobs: saves, fresh, same-session, restart-1, restart-2, load-over-load. The only saves it writes
are `nvfhcoff` and `nvfhcon`. The clicks fit an 800x600 window and need JIP LN's SetCursorPos.
A new game overwrites the autosave, so use a test copy with a save folder of its own.
"""
import argparse
from pathlib import Path

from console_toggles import CONSOLE, ESCAPE, click, key, load, run


def read(tag):
    return [f'PrintToConsole "## {tag}"', "player.IsHardcore", "!wait 40"]


TO_MENU = key(CONSOLE, 40) + key(ESCAPE, 90) + click(751, 375, 90) + click(485, 337, 500)  # Quit, Main Menu
NEW_GAME = (click(751, 240, 150) + click(495, 202, 1000) + key(CONSOLE, 40)  # New, Yes
            + read("new game") + ["player.getincell GSDocMitchellHouse", "!wait 40"])


def jobs(save):
    on, off = "nvfhcon", "nvfhcoff"
    return {
        "saves": load(save) + read("test save") + [f"save {off}", "!wait 120", "player.SetHardcore 1", "!wait 20"]
        + read("after SetHardcore 1") + [f"save {on}", "!wait 120"],
        "fresh": ["!wait 9000"] + NEW_GAME,
        "same-session": load(on) + read("Hardcore save loaded") + TO_MENU + NEW_GAME,
        "restart-1": load(on) + read("Hardcore save loaded"),
        "restart-2": ["!wait 9000"] + NEW_GAME,
        "load-over-load": load(on) + read("Hardcore save") + [f"load {off}", "!wait 290"] + read("other save")
        + [f"load {on}", "!wait 290"] + read("Hardcore save again"),
    }


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--game", type=Path, required=True)
    ap.add_argument("--save", required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("job", nargs="*")
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    todo = jobs(a.save)
    for name in a.job or todo:
        any(run(a.game, a.out, name, todo[name], limit=700) for _ in range(3))  # again if the game was not in front
