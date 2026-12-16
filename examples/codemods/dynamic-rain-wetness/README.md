# Dynamic Rain & Wetness Overhaul

A Luau weather mod for NVForever with the Code Mods 0.4.1 engine expansion.
The manifest uses the 0.3.1 gameplay API. Start outdoors and press F10 for
the amber control panel, or run `RainOverhaul_Demo` for a 20-second preview.

## Follow Mojave

The default mode is `natural`. The panel, telemetry strip, demo and preset
cycle all start off. Fair weather leaves the vanilla sky alone. Existing rain
can wet the road and lens without this mod taking control of the sky.

Each elapsed hour outdoors in WastelandNV gives at most one weather roll.
A long wait or fast travel gets a single roll. Existing precipitation and
unfinished vanilla weather transitions suppress rolls. Base chances are
3% rain, 2% dust and 1% rad-storm. Cloud cover and twilight favor rain.
Dry, windy afternoons favor dust. Natural storms ease back to the vanilla
sky and start a six-game-hour cooldown by default.

## Preview and controls

- `RainOverhaul_Demo` opens with Mojave Sun. Clouds gather after two seconds.
  Rain builds to a downpour, with lightning at 7.4 and 10.4 seconds. Skies
  start clearing at 12 seconds. Water recedes over the last six seconds
  and control returns to Follow Mojave.
- `RainOverhaul_Panel` or F10 opens the weather controls. Use Follow Mojave
  to end a manual preset, demo or cycle. Auto Wetness releases the slider
  or Soak / Dry override. The mini HUD is optional.
- `RainOverhaul_Preset` accepts `natural`, `mojave_sun`, `gathering_storm`,
  `downpour`, `rad_storm` or `dust_squall`.
- `RainOverhaul_Lightning` requests an outdoor strike near the current view.
  Lightning uses brief flashes and camera shake. Set `lightning_frequency`
  to zero to stop random strikes. Manual and demo strikes still fire.

## Rendering and sound

The mod sends a continuous water level to the engine's `global-wetness`
material target. Above 0.25 the renderer fills shallow basins on level
surfaces. It handles darkening, reflected sky, rain-driven ripple normals
and receding edges. Reflection quality depends on the view's environment
lighting. The PBR puddles switch fades out this mod's contribution.
Other mods can keep the surface wet.

Three layers of refractive beads slide down the lens, leaving thin wakes
above the larger drops. The reticle stays clear. Cover fades the lens and
softens local audio while exposed roads continue collecting rain. Indoors
or underwater the lens fades out and storm effects stop.

The bolt uses the live camera direction and falls back to the player actor
when the camera snapshot is unavailable. Each strike requests one shadowed
light. The engine can omit shadows if the shared shadow budget is full.
A distance-based delay synchronizes the thunder and brief camera shock.

## Checks

Run `fnvtool codemod check .` in this folder. The package check does not
replace an in-game visual check. For that, face a flat road, run the demo,
watch the reflected sky during clearing, and step under cover in the
downpour preset. The included WAV files can be regenerated with
`python make_audio.py`.
