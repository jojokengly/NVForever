# A light as an emittance source: does its fade count?

The numbers behind "A light as the source" in
[world.md](../../../docs/spec-notes/world.md) §8.

| File | What it is |
|---|---|
| `make_plugins.py` | writes the test plugins, each with one value of one light changed; `printed/make_plugins.txt` is what it printed |
| `measure.py` | the mean color of the lamp head, its beam and a lit wall; `printed/measure.txt` is what it printed for the original, `printed/measure_nvforever.txt` for NVForever |
| `cone.py` | what a Strip street lamp's beam adds in the original; `printed/cone.txt` is what it printed |
| `../driven_glow/measure.py` | the Hoover Dam lamp, from the place in [its README](../driven_glow/README.md); `printed/hoover_lamp.txt` is what it printed for 6482a2872f (`before`) and the same with the change (`after`) |
| `../../../crates/fnv-world/examples/emittance_fade_survey.rs` | counts what the rule reaches in the game data; `printed/survey.txt` is what it printed for the base game and its DLC |

The pictures and the plugins are not in the repository.

## The place

A street lamp in Freeside at night: `FreesideWorld`, eye at (-900, 1350, 1120), pitch 30 degrees
up (`setangle x -30`), heading 341, 22:00, 2560×1440, no multisampling. The lamp's beam model is reference
0x00175A20, which names the light FreesideLight 0x001759D6 as its source (XEMI)
[documented: FalloutNV.esm].

**The original**, 2026-12-30: Steam's unmodified game (1.4.0.525, English), xNVSE 6.4.8
and a small plugin of our own that types console commands: `cow` to the place, `tgm`, `tcl`,
`set gamehour to 22`, `set timescale to 1`, `player.setpos` and `player.setangle` (the feet are
118 under the eye), `tm`, then the game's own screenshot key. One test plugin at a time, last in
the load order (`lamp-L6` and `lamp-L5` through `STestFile` lines in the ini, with FalloutNV.esm alone
before it).

| Picture | Test plugin |
|---|---|
| `lamp-nofw` | none |
| `lamp-L2` | `L2_fade0` |
| `lamp-L6` | `L6_fade4` |
| `lamp-L5` | `L5_blue` |

`fw NVTheStripWeather` was typed before `lamp-L2` only. It did nothing: a picture with it and
without a plugin is `lamp-nofw` again, 0.37 of 255 apart on average. Freeside's climate has one
weather, NVUrbanClear [documented: FalloutNV.esm].

**The Strip**, original, 2026-12-31, the same way and without a test plugin: `TheStripWorldNew`,
eye at (-250, 8600, 1268), level, heading 185, 22:00. `strip-lamps-orig` was taken 300 frames
after the camera was placed, `strip-lamps-orig-wait` 2400 frames after. A lamp by the Tops
flickers: it is lit in the first and dark in the second.

**NVForever** at the lamp in Freeside, from the same eye: `--play --world FreesideWorld --pos=-1033,1000,1100 --hour 22
--weather NVUrbanClear`, and `NVF_PLAY_TEST_CONSOLE` with `tcl`, `tfc`, `tm`, `settfcpos` and
`settfcangle`, on the default settings. Before the change is 1d0825dd83, with it is 6482a2872f and
this change.

| Picture | Build | Test plugin |
|---|---|---|
| `nvf-urban-base` | before the change | none |
| `nvf-urban-L2` | before the change | `L2_fade0` |
| `nvf-beam-after` | with the change | none |
| `nvf-beam-after-L2` | with the change | `L2_fade0` |
| `nvf-beam-after-L5` | with the change | `L5_blue` |

## Repeating it

```
python tools/capture/emittance_fade/make_plugins.py <Data dir> <output folder>
python tools/capture/emittance_fade/measure.py <folder with the pictures>
python tools/capture/driven_glow/measure.py <folder with the pictures> main before after
python tools/capture/emittance_fade/cone.py <folder with the pictures>
cargo run --release -p fnv-world --example emittance_fade_survey -- <Data dir> schemas/fnv schemas/nif
```
