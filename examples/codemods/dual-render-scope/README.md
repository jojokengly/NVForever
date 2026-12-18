# B42 dual-render 3D scopes (API 0.5)

This standalone Luau code mod targets NVForever Code Mods `0.5` (`api = "0.5"`).
It uses `scene` to inspect the live first-person weapon model and bind an RTT
camera directly onto the engine's real `ScopeLens` / `LensMount` eyepiece with
no proxy `.glb` mesh, no hardcoded weapon offsets, and native `1°..=120°`
variable FOV. Leave the experimental built-in 3D scope option off so both
systems do not try to own the glass.

## Play

Copy the `dual-render-scope` folder into the NVForever home under `codemods/`
(or install under `examples/codemods/dual-render-scope` in developer mode),
choose **F8 → Refresh code mods**, and enable **B42 Dual-Render 3D Scopes** in
**Settings → Code Mods**. Run `python make_audio.py` first if `assets/*.wav`
have not been generated yet.

- Aim a drawn scoped weapon in first person. Release aim to stow.
- **B** switches the 3D effect off or on for equipped scopes only. An unscoped
  or bare weapon always retains its normal sights and never activates the scope.
- **Wheel** steps through `2×`, `4×`, `6×`, `8×`, and `12×` while active. **Z**
  wraps through the tiers.
- **N** cycles `Optical`, `Night Vision`, `Amber`, and `Thermal` while active.
- **O** opens settings (`Optic & ADS`, `Vision & Reticle`). Press **O** again or
  **Esc** to close. `F9` remains reserved and unbound.
- Use **Settings → Code Mods** configuration for persistent defaults (`1024` px
  RTT default, `128..=2048` supported).

Console helpers: `DualScope_Toggle`, `DualScope_Zoom`, `DualScope_Mode`,
`DualScope_Config`, and `DualScope_Demo`.

## How 0.5 Optic Binding Works

1. From the first tick (even before aiming), the script calls `scene.model(0x14)`
   to watch the first-person weapon model (`model.id`, `model.scoped`,
   `model.drawn`, `model.optic`, `model.radius`).
2. For scoped weapons with a live `model.optic`, it binds the RTT camera
   directly via `scene.bind("optic", camera_handle, model.id, model.optic, {x=0, y=0, z=0}, 0)`
   with zero proxy `.glb` geometry.
3. While hipfiring, the engine gates the optic disc off and pauses the RTT
   camera (spending zero GPU pixels). During ADS, `scene.node(model.id, model.optic)`
   supplies the live `world.pos` and `world.up` for angular FOV calculation
   (`atan(model.radius / dist) / magnification`, clamped to native `1.0..=120.0`
   degrees with zero digital cropping) and rangefinder readout placement.
4. If the weapon becomes unscoped, `model.optic` disappears, or
   `scene.bound("optic", camera_handle)` drops mid-aim, the mod cleanly
   unbinds, releases HUD/input overrides and scope suppression, and restores
   vanilla sights/2D scope fallback.

## Check a source checkout

Run `python make_audio.py` to generate the three procedural audio cues
(`assets/scope_toggle.wav`, `assets/scope_zoom.wav`, `assets/scope_mode.wav`,
omitted by Git's `*.wav` ignore rule), then run `fnvtool codemod check .` from
this folder.
