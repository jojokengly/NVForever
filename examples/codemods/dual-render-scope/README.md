# Dual-render scope

This standalone Luau showcase uses the engine expansion bindings exposed to
`api = "0.3.1"`. It requires a host with first-person RTT surfaces, viewmodel
offsets, player view snapshots and per-camera shaders. The model and sounds ship with
the mod. No ESP or B42 installation is required.

## Controls

- Aim with a drawn scoped weapon in first person to deploy automatically.
  The threshold is `aim_blend > 0.05`. Release aim to stow.
- B toggles a manual latch for previewing without a scoped weapon. Turn it
  off to return to automatic activation.
- Wheel up/down steps between 2x, 4x, 6x, 8x and 12x. Z cycles with wrap.
  The wheel stops at either end. The default is 4x.
- N cycles Optical, Night Vision, Amber and Thermal-Edge.
- F9 opens the amber settings panel. It starts closed. Choose the reticle,
  aperture size, zoom, automatic activation and color strength here.

Console functions are `DualScope_Toggle`, `DualScope_Zoom`, `DualScope_Mode`,
`DualScope_Config` and `DualScope_Demo`. The demo leaves manual preview on.
Use B to release it. Persistent defaults live in `config.toml`.

## Rendering

The host supplies the current first-person view and optional sight pose.
The mesh follows the published sight transform directly, including during
partial ADS and weapon swaps. An eye-relative preview covers missing or
reversed nodes. The host eases a single camera-local layer during scoped ADS.
The rig lifts briefly during the raise and settles 10 game units forward
with no vertical or lateral shift. The layer fades toward zero on release
and clears at the threshold, on stow or on view loss. Manual preview alone
does not move the rig. The engine removes owned layers on shutdown or reload.
Losing the view hides the mesh, disables the camera and shader, clears the
reticle and releases input and vanilla HUD overrides.

A single 512x512, 60 Hz camera binds to `viewmodel:ScopeLens`. The prefix
selects first-person depth for the 48-segment ScopeLens node in
`assets/b42_scope.glb`. ScopeHousing keeps its anodized world material. The camera,
mesh and pass persist across stowing, zoom changes and weapon switches.
Changing the camera resolution or refresh rate requires reallocation.

Zoom is relative to the main image at the center of the projected aperture.
Once the camera reaches its 15 degree vertical FOV limit, the lens shader
crops the center of the render texture. Higher zoom can therefore look softer.
Thermal-Edge uses luminance and contrast for false color. It has no heat data.
The optional tints and edge shading apply only to the lens camera.

The reticle uses projected HUD lines and circles. The dots are decorative.
Distance comes from the host crosshair pick at 70 game units per metre.
A missing pick displays `--m`. Only player fire triggers a brief camera kick.

## Local checks

Run `fnvtool codemod check .` from this folder. Regenerate the mesh with
`python make_assets.py` and the sound cues with `python make_audio.py`.
For visual acceptance, pan during ADS, switch weapons, test all zoom and
color modes, and verify that stowing restores the HUD and wheel behavior.
