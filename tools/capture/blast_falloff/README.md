# How a blast's damage falls off with distance

What share of an explosion's damage is left at each distance, and from which point of the body the
original measures: the second measurement named in [combat-rules.md](../../../docs/spec-notes/combat-rules.md) §11.1.
The rule is the explosion's damage × (1 − (distance ÷ radius)²), to the target's feet, nothing from the radius on. The printed output behind it is in [counts/](counts/).

| File | What it is |
|---|---|
| `make_scripts.py` | writes the in-game scripts of a job; its header explains every log line |
| `run_original.py` | plays them in a copy of the original, with [creature_dt](../creature_dt/README.md)'s runner |
| `analyze.py` | prints every blast of a log and how far it is from the rule |
| `counts/original-1.txt` | its output with `--public` for the first run |
| `counts/original-2-own.txt` | the same for the second run, in the original |

The scripts use script functions only. They read and patch no game program, nor its memory.

**The plugin that ran the steps is JIP LN NVSE itself.** Its script runner starts `Data\NVSE\Plugins\Scripts\gr_casino_luck.txt` (the name is
from the first use), which calls our script functions in `Data\NVSE\user_defined_functions` through xNVSE. `make_scripts.py` writes all of them.
No plugin of our own was loaded, so neither was the LuckDriver of #11178: xNVSE's log of both runs lists `jip_nvse.dll` alone.

## The first run

December 31, 2026, 3:56 to 4:02 PM US Eastern, one Windows 11 PC that nobody was using. Fallout: New Vegas
1.4.0.525 (Steam, unmodified), English, xNVSE 6.4.8, JIP LN NVSE 57.30 with every game patch off, no other plugin.
Place: the Searchlight Airport runway, WastelandNV 37000, -117160, Normal. Three starts of the game (job `falloff`),
one for each target: the player, an NCR trooper (FE239) and a giant radscorpion (14F401), the last two held 1,000
units north of the player. Each stands still with nothing worn.

An invisible marker is moved to an offset from the target's feet; 0.7 seconds later the explosion is placed on it with `PlaceAtMe`,
and the script reads the Health lost and JIP's `GetHitBaseWeaponDamage`, the damage before armor. `SetExplosionTraitNumeric` gives
the frag grenade's explosion a damage and a radius of our own for that session, and no push. The log has the
explosion's own place, which was the marker's every time.

| Sweep | Direction | Radius | Damage |
|---|---|---|---|
| 0 | east, 60 units up | 400 | 100 |
| 1 | straight up from the feet | 400 | 100 |
| 2, 3, 4 | north, west, northeast, 60 up | 400 | 100 |
| 5 | east, 10 up | 400 | 100 |
| 6, 7 | east, 60 up | 200, 800 | 100 |
| 8 | east, 60 up | 400 | 50 |
| 9, 10 | east, 60 up: the frag grenade, the frag mine | their own | their own |

- `counts/original-1.txt` gives sweeps 9 and 10 as parts of the radius, without lengths, and leaves out the check lines and the Health the
  radscorpion lost after its armor, because they would give values of the game's records away (CONTRIBUTING rule 8). The line under
  each target counts every blast: the largest gap from the rule and the number on the wrong side of the radius.
- The radscorpion was still being moved when its first blast went off. That blast is marked and not counted.
- A first try started nothing: a file was missing from the folder the scripts were copied to.
- `FalloutNV.exe` SHA-256: `3a87f92f011e5dc9179ddf733cf08be2b39ea6e5b7a8a9e3a9a72dafcc1b104d`

## The second run: center to past the edge

December 31, 2026, 8:09 to 8:10 PM US Eastern, the same PC, place, targets and setup, nobody using it. Job `own`: the frag grenade's explosion and
the frag mine's at their own damage and radius, with no push, 10 units above the feet and eastward; 7 and 6 blasts for each target, 39 in all.

| Target | Hits | Misses | Largest gap from the rule | Wrong side of the radius |
|---|---|---|---|---|
| Player | 11 | 2 | 0.00000 | 0 |
| NCR trooper | 11 | 2 | 0.00000 | 0 |
| Giant radscorpion | 11 | 2 | **0.00142** | 0 |

**The radscorpion misses the limit of 0.001 set below before the run**, with one blast: the mine's at 0.842 of its radius.
It did not stand quite still, a few units to either side from one blast to the next. Having moved by less than a thousandth of the radius between
the script's reading and the hit would be enough for that gap. That this is the cause is a guess; it was not checked. The limit stays as it was.

The column `old` in the output is NVForever's line from before #11176, for comparison, measured from the feet.

## Repeating it

In the original, with a copy of the game as [casino_luck](../casino_luck/README.md) describes (steps 1 to 4), about 6 minutes:

```
python tools/capture/blast_falloff/run_original.py C:\BlastFalloff try falloff
python tools/capture/blast_falloff/analyze.py C:\BlastFalloff\creaturedt-falloff-1.log C:\BlastFalloff\creaturedt-falloff-2.log C:\BlastFalloff\creaturedt-falloff-3.log
```

**What counts as agreement**: the largest gap from the rule is under 0.001, and no blast is on the wrong side of the radius.

In NVForever, whose blasts don't take `SetExplosionTraitNumeric`'s damage and radius, use the job `own`, the frag grenade and the frag mine
on the same three targets, from the center to past the edge, about a minute and a half. It also runs in the original, with `run_original.py`:

```
python tools/capture/blast_falloff/make_scripts.py OUT own moveto
nvforever.exe --play --cell 9,-29 --data "<Data>" --mod-layer "OUT\Data" --window windowed --size 1280x720
```

with the environment creature_dt's README gives. The log is `<home>\mods\GameRoot\creaturedt.log`.
