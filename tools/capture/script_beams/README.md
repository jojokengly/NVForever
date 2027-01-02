# Lamps and beams a script switches on

The numbers behind the Strip's street lamp beams in
[world.md](../../../docs/spec-notes/world.md) §8.

| File | What it is |
|---|---|
| `measure.py` | the color a beam adds to the sky: the picture with the lamp on minus the one with it off; `printed/measure.txt` is what it printed |
| `../../../crates/fnv-world/examples/dormant_emittance_survey.rs` | counts the most the fix can reach; `printed/survey.txt` is what it printed for the base game and its DLC at e4b328e139 |

The count is of placed references that start disabled, name an outside source (XEMI) and have a
shape that takes its color. Whether a script ever enables one, and with a fade, was not read.

The pictures are not in the repository.

## The places

2560x1440, no multisampling, level camera, 22:00, HUD hidden. Angles in degrees, `z` is the eye's.

| Place | World | Eye x, y, z | Heading | Beam | Enable parent, switched |
|---|---|---|---|---|---|
| `tops` | TheStripWorldNew | -590, 7900, 1268 | 180 | 0x0013BA1B | 0x0013BAE1 |
| `gate` | TheStripWorldNew | -97, 6600, 1268 | 180 | 0x0015DB0B | 0x0013BAE3 |

**The original** (`orig`), 2027-01-01: Steam's unmodified game (1.4.0.525, English, with its DLC and
no mods), xNVSE 6.4.8 and a small plugin of our own that types console commands. It loads a save
and types `tgm`, `set timescale to 1`, `set gamehour to 22`, `cow TheStripWorldNew` to the place,
`tcl`, `player.setpos` and `player.setangle` (the feet are 118 under the eye) and `tm`. Then
`"<parent>".disable`, 330 frames, the game's own screenshot key (`off`); `"<parent>".enable`, 330
frames, the key (`on`); about 650 frames more, the key (`on2`). No weather was set. By the Tops the
lamp was off before the first command too.

**NVForever**, 2026-12-31, default settings, a new home for each run, no mods: `--play --world
TheStripWorldNew --hour 22`, and `NVF_PLAY_TEST_CONSOLE` with `tcl`, `tfc`, `tm`, `set timescale to
1`, `tcai`, `settfcpos` and `settfcangle` for the eye, then `prid <parent>` and `disable`, and 6
seconds later `enable`. The pictures are about 5 seconds after each, and 15 after `enable` (`on2`).

| Set | Build |
|---|---|
| `before` | 9cb4cd860c, main without the fix |
| `after` | e4b328e139, the same with the fix |
| `both` | e4b328e139 merged with 85093f0f22 (#11162: a light's fade left out of its surfaces' color) |

A street lamp in New Vegas (WastelandNV, parent 0x0013A9EE) was pictured too but not measured: the
sky behind it is brighter and its clouds move in the original, so on minus off is not the glow alone.

## Repeating it

```
python tools/capture/script_beams/measure.py <folder with the pictures>
cargo run --release -p fnv-world --example dormant_emittance_survey -- <Data dir> schemas/fnv schemas/nif
```
