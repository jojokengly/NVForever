# Mojave Atmospherics 0.3

A **100% Zero-ESP** Code Mods `0.3` volumetric weather and atmospherics showcase for NVForever — built entirely from Luau scripts, a Naga-validated sandboxed WGSL post-process shader, layered PBR surface overrides, synchronized world lighting & RTGI bounce, forked 3D lightning, and procedural spatial `.wav` audio. No `.esp` / `.esm` plugins or Rust edits required.

## 6 Weather Presets

Cycle live in-game with **`G`** (configurable in `config.toml`), enable timed `auto_cycle`, or lock any preset directly in `config.toml`:

1. **`golden_cumulus` — Golden Hour Cumulus**
   Towering 3D sunlit Mojave cumulus billows with cool slate-violet undersides, blazing amber Henyey-Greenstein silver linings, radial crepuscular sun god-rays past Goodsprings landmarks, and warm golden RTGI desert bounce.
2. **`monsoon_supercell` — Monsoon Supercell**
   Brooding dark-slate cumulonimbus storm wall, angled torrential rain, layered global PBR wetness sheen on outdoor surfaces, forked 3D electric blue-white lightning bolts that illuminate the clouds from within, dynamic 3D storm flash lights, and rolling spatial 3D canyon thunder.
3. **`mojave_haboob` — Mojave Haboob**
   Towering burnt-ochre sandstorm wall with backlit golden-amber Mie sun shafts, layered horizon dust haze, swirling 3D sand plumes, dense close fog, and howling Mojave wind audio.
4. **`rad_storm` — Glowing Sea Rad-Storm**
   Bruised dark-teal storm deck lit internally by Cherenkov emerald-lime radiation lightning, forked 3D plasma lightning arcs, drifting glowing rad spores, eerie emerald RTGI ground bounce, damp PBR sheen, and ionized Geiger-thunder audio.
5. **`nuclear_ashfall` — Nuclear Ashfall**
   Deep pyroclastic charcoal-crimson ash canopy glowing molten fiery orange along cloud undersides, drifting incandescent ember sparks and ash precipitation, apocalyptic dusk RTGI lighting, and hollow volcanic wind audio.
6. **`aurora_snow` — Sierra Aurora & Snow**
   Deep midnight-sapphire Mojave sky painted with undulating multi-ribbon emerald, electric-cyan, and royal-violet 3D Aurora Borealis curtains and twinkling stars, casting cool bioluminescent skylight and gentle PBR frost sheen over softly falling snow flurries.

## Technical Highlights (Code Mods `0.3`)

- **Camera-Locked 3D Sky & Cloud Dome (`render.shader`):** Reads live player yaw/pitch and auto-calibrates exact vertical FOV and pitch sign via `hud_overlay.world_to_screen`, reconstructing a world-space 3D view ray per pixel so clouds, silver linings, internal lightning flashes, stars, and Aurora curtains remain locked in 3D space as you look around.
- **Silhouette-Preserving Conservative Sky Mask:** Clears vanilla flat clouds (`cloud_opacity = 0.0`, `cloud_coverage = 0.0`) and combines horizon elevation, local `scene_tex` cross-gradient smoothness, and per-weather sky luminance/chroma gating so buildings, roofs, utility poles, and terrain silhouettes remain razor sharp.
- **Naga Sandbox Compliant WGSL:** Zero loops, zero recursion, zero `var<private>` / `override` / `discard`, 7 functions (`<= 8`), exact-integer vectorized 2D value noise (zero FP32 cell-seam discontinuities), 3-slab perspective volumetric clouds with Beer-Lambert & Powder self-shadowing, and blue-noise-jittered screen-space crepuscular god-rays — all well within NVForever's Naga static/dynamic IR limits (`< 8 KiB` source).
- **Multi-System Synchronization:** Every preset coordinates `weather.set_layer` (directional sun, ambient, `rtgi_tint`, `rtgi_bounce_multiplier`, fog, wind, precipitation), `vfx.set_post_process_layer`, `render_fx.set_material_override_layer` (`global-wetness` / `snow_amount`), `vfx.set_rope` / `draw_beam` / `spawn_dynamic_light` / `burst_particles`, `hud_overlay`, and `audio` — and automatically suspends indoors or retires cleanly on mod unload/reload.

## Installation & Quick Start

Run directly with NVForever's `--codemod` flag:

```bash
nvforever --play --codemod examples/codemods/mojave-atmospherics
```

Or copy the `mojave-atmospherics/` folder into your NVForever codemods directory.

## Controls

| Key (default) | Action |
|---|---|
| `G` | Cycle to the next volumetric weather preset (`1/6` -> `6/6`) |
| `H` | Toggle the compact top-left atmospheric status HUD pill |

## Configuration (`config.toml`)

| Key | Type | Default | Description |
|---|---|---|---|
| `preset` | string | `"golden_cumulus"` | Starting preset (`golden_cumulus`, `monsoon_supercell`, `mojave_haboob`, `rad_storm`, `nuclear_ashfall`, `aurora_snow`, or `cycle`) |
| `auto_cycle` | bool | `false` | Automatically cycle through all 6 weather presets on a timer |
| `cycle_interval_secs` | float | `28.0` | Seconds per preset when `auto_cycle` is enabled |
| `cycle_key` | string | `"KeyG"` | Hotkey to advance to the next weather preset |
| `toggle_hud_key` | string | `"KeyH"` | Hotkey to toggle the compact status HUD pill |
| `show_hud` | bool | `true` | Show the compact top-left weather status HUD pill |
| `enable_audio` | bool | `true` | Enable procedural spatial thunder and weather ambiance `.wav` beds |
| `enable_pbr_surface` | bool | `true` | Enable global PBR wetness sheen in storms and frost sheen in Sierra Aurora Snow |
| `cloud_detail` | float | `1.0` | Volumetric cloud contrast & silver-lining intensity multiplier (`0.25..1.5`) |
| `godray_intensity` | float | `1.0` | Radial crepuscular sun-shaft strength (`0.0..1.5`) |
| `lightning_showcase` | bool | `false` | Frequent showcase-framed lightning strikes during storm presets |

## License

Dual-licensed under MIT OR Apache-2.0. All `.wav` audio files in `assets/audio/` are procedurally synthesized.
