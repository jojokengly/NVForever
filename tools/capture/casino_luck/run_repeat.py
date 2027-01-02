"""Prepare a copy of the original game and play the small casino Luck run in it (Windows).

Usage: python run_repeat.py COPY            (COPY: the folder of the copy, README.md says how to make it)
       python run_repeat.py COPY --prepare  (settings and scripts only, starts nothing)

Starts the game as often as it takes: a crash is counted, and the next start goes on where the
last one stopped. Ctrl+C stops the script; close the game yourself, and run the same line again
to go on. Nothing outside COPY is written.
"""
import hashlib
import re
import subprocess
import sys
import time
from pathlib import Path

if sys.version_info < (3, 11):
    sys.exit(f"This needs Python 3.11 or newer, and this is {sys.version.split()[0]}. If a newer one is installed too, start it with: py -3.11 (or py -3.12, ...)")

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import make_scripts  # noqa: E402
import plans  # noqa: E402

# FalloutNV.exe 1.4.0.525 as Steam ships it: the first run's.
STEAM_EXE = "3a87f92f011e5dc9179ddf733cf08be2b39ea6e5b7a8a9e3a9a72dafcc1b104d"
RUNS = ("repeat", "crashes")
# Files with which graphics and input add-ons load into the game: Steam ships none of them, and
# verifying the files leaves them in place.
ADD_ONS = ("d3d9.dll", "dxgi.dll", "dinput8.dll")
# The game's own settings: its files stay in the copy, it keeps running in the background, every
# frame passes a third of a second of game time (the fast pace of the first run), a small window.
SETTINGS = {"General": {"bUseMyGamesDirectory": "0", "iFPSClamp": "3", "bAlwaysActive": "1", "SIntroMovie": ""},
            "Display": {"bFull Screen": "0", "iSize W": "800", "iSize H": "600", "iPresentInterval": "0"}}


def with_settings(text, settings):
    """An INI text with the settings put in: a key that is there is changed, any other goes under its section."""
    out, section, left = [], None, {s: dict(v) for s, v in settings.items()}
    for line in text.splitlines():
        head = re.match(r"\s*\[(.+?)\]", line)
        if head:
            out.append(line)
            section = next((s for s in settings if s.lower() == head[1].lower()), None)
            # A section can stand in the file twice: its keys go in at the first.
            out += [f"{k}={v}" for k, v in left.pop(section, {}).items()]
            continue
        key = line.split("=")[0].strip().lower()
        if section and key in (k.lower() for k in settings[section]):
            continue
        out.append(line)
    for s, v in left.items():
        out += ["", f"[{s}]", *(f"{k}={x}" for k, x in v.items())]
    return "\r\n".join(out) + "\r\n"


def problems(game):
    """What is wrong with the folder, in words."""
    if any(p.lower() == "steamapps" for p in game.resolve().parts):
        return ["this is Steam's own folder: make a copy of it elsewhere, the run changes its settings"]
    need = ("FalloutNV.exe", "Fallout_default.ini", "nvse_loader.exe", "Data/FalloutNV.esm", "Data/NVSE/Plugins/jip_nvse.dll")
    out = [f"{x} is missing" for x in need if not (game / x).is_file()]
    out += [f"another plugin is there: {p.name} (the run wants JIP LN alone)" for p in (game / "Data/NVSE/Plugins").glob("*.dll") if p.name.lower() != "jip_nvse.dll"]
    out += [f"an add-on is there: {x} (Steam ships no such file: take it out of the copy)" for x in ADD_ONS if (game / x).is_file()]
    exe = game / "FalloutNV.exe"
    if exe.is_file() and hashlib.sha256(exe.read_bytes()).hexdigest() != STEAM_EXE:
        out.append("FalloutNV.exe is not the one Steam ships (a 4 GB patch changes it too): let Steam verify the files, then copy it again")
    return out


def prepare(game, plan):
    default = game / "Fallout_default.ini"
    kept = game / "Fallout_default.ini.before-casino-luck"
    if not kept.exists():
        kept.write_bytes(default.read_bytes())
    text = with_settings(kept.read_text("cp1252"), SETTINGS)
    for name in ("Fallout_default.ini", "Fallout.ini", "FalloutPrefs.ini"):
        (game / name).write_bytes(text.encode("cp1252"))
    for old in (game / "Data/NVSE/user_defined_functions").glob("lk_*.gek"):
        old.unlink()
    make_scripts.write(plan, game)


def running():
    out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq FalloutNV.exe", "/NH"], capture_output=True, text=True).stdout
    return "falloutnv.exe" in out.lower()


def done(game, plan):
    """The blocks finished so far."""
    state = game / f"{plan['name']}_state.log"
    found = re.findall(r"\d+", state.read_text("latin-1")) if state.exists() else []
    return int(found[-1]) if found else 0


def play(game, plan):
    n, stuck, starts = len(plan["order"]), 0, 0
    while done(game, plan) < n:
        before, starts = done(game, plan), starts + 1
        print(f"{plan['name']}: start {starts}, {before} of {n} blocks done", flush=True)
        subprocess.Popen([str(game / "nvse_loader.exe")], cwd=game)
        for _ in range(60):
            if running():
                break
            time.sleep(1)
        else:
            sys.exit("The game did not start. Is Steam running?")
        while running():
            time.sleep(2)
        stuck = 0 if done(game, plan) > before else stuck + 1
        if stuck == 3:
            sys.exit(f"Three starts in a row finished no block. Please send nvse.log and {plan['name']}.log.")
    print(f"{plan['name']}: all {n} blocks done", flush=True)


def main(args):
    if not args:
        sys.exit(__doc__)
    game = Path(args[0])
    wrong = problems(game)
    if wrong:
        sys.exit("Not started:\n- " + "\n- ".join(wrong))
    todo = [plans.plans()[name] for name in RUNS]
    if "--prepare" in args[1:]:
        prepare(game, todo[0])
        return
    if running():
        sys.exit("Fallout: New Vegas is running already. Close it first.")
    for plan in todo:
        if done(game, plan) < len(plan["order"]):
            prepare(game, plan)
            play(game, plan)
    print("Done. The logs:", *(game / f"{p['name']}.log" for p in todo))


if __name__ == "__main__":
    main(sys.argv[1:])
