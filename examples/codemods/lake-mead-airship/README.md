# Lake Mead Piracy & Flying Airship Mobile Base (Code Mods 0.2 / Luau)

100% Zero-ESP showcase at **Lake Mead** (Boulder Beach shore, water plane `Z = 2600`) featuring a water-skimming Pirate Hover-Skiff Gunboat and a massive Prydwen-style Mojave Sky-Barge Airship.

## Controls

| Key | Console Command | Action |
|---|---|---|
| `[G]` | `Airship_SkiffSkim` | Mount and pilot the **Lake Mead Pirate Hover-Skiff Gunboat** (`HoverBoat`) skimming across Lake Mead with glowing blue hover-skirt thrusters and white wake spray |
| `[F]` | — | Mount and captain the **Mojave Sky-Barge Airship** (`VtolAircraft`, `W/A/S/D` + `Space`/`C` altitude) with 4 articulated spinning rotors (`rotor_fl`, `rotor_fr`, `rotor_rl`, `rotor_rr`) |
| `[B]` | `Airship_Broadside` | Fire a blazing **Broadside Cannon Barrage** from the Sky-Barge down onto the floating Lake Mead salvage buoy target |
| `[K]` | `Airship_Trunk` | Open the Sky-Barge's persistent cargo trunk storage (`800` capacity) |
| — | `Airship_Setup` | Deploy the Lake Mead fleet (Hover-Skiff, Mojave Sky-Barge Airship, floating salvage buoy, and Zero-ESP crew mate Quartermaster Vance) |
| — | `codemod reload lake-mead-airship` | Cleanly teardown all vehicles, crew, VFX, camera layers, and HUD elements |

## Included Assets (100% Procedural Original)

- `assets/sky_barge.glb` — ~16m Mojave Sky-Barge Airship with armored olive-and-brass dirigible hull, warm lit gondola bridge, 4 separately named spinning rotor nodes (`rotor_fl`/`rotor_fr`/`rotor_rl`/`rotor_rr`), twin broadside cannon batteries, cargo deck, and crimson ensign
- `assets/lake_skiff.glb` — ~4.5m Pirate Hover-Skiff Gunboat with glowing blue hover-skirt thrusters, bow swivel turret, and twin articulated rear fans (`fan_l`/`fan_r`)
- `assets/pirate_buoy.glb` — Floating rival salvage raft / buoy target with glowing red radar beacon
- `assets/audio/airship_horns.wav`, `assets/audio/cannon_broadside.wav`, `assets/audio/water_skim.wav`
