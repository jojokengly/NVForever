# Mojave Titan Mech Drop-In (`titan-mech-drop`)

A 100% Zero-ESP Code Mods `0.2` showcase bringing orbital Titan mech drops, articulated bipedal combat piloting, multi-target `world_to_screen` lock-on brackets, shoulder missile salvos, and jump-jet boosts to Goodsprings in pure Luau.

## Features

- **Orbital Drop-Pod Sky Strike (`[G]`)**: Launches `assets/drop_pod.glb` from `+1200 u` overhead in a blazing orange/white re-entry flame pillar, slamming into Goodsprings dirt with a shockwave dust ring, sparks, and `titan_drop.wav`.
- **Towering 4.2m Mojave Vanguard Titan (`assets/mojave_titan.glb`)**: Multi-node articulated PBR mech with glowing cyan visor slit, chest reactor, `left_leg`/`right_leg` bipedal stride animation, `left_arm` heavy autocannon, `right_arm` plasma blade, twin 6-cell `shoulder_pod_l`/`shoulder_pod_r` missile launchers, and glowing orange back jump-jet thrusters.
- **Cockpit Embark & Combat (`[F]`, `[1]`, `[2]`)**:
  - `[G]` Standby for Titanfall (Orbital Drop-In)
  - `[F]` Embark / Disembark Titan (`W/A/S/D` articulated bipedal walk)
  - `[1]` Shoulder Missile Salvo (6 glowing HDR missile streaks hitting locked Raider Drones with explosions, damage popups, and `missile_salvo.wav`)
  - `[2]` Jump-Jet Boost (`vehicles.apply_force` vertical thrust burst + thruster flames)
- **Live Mech Combat HUD**: Armor, Shield, and Reactor Core bars + glowing red `world_to_screen` `[LOCKED: RAIDER DRONE 01 - XXm]` target brackets around hostile `assets/raider_drone.glb` units.
- **Clean Hot-Reload**: `codemod reload titan-mech-drop` cleanly tears down all meshes, vehicles, VFX, audio, camera overrides, and HUD widgets.

## Running

```text
nvforever --data "<Fallout New Vegas Data>" --plugins FalloutNV.esm --play --cell Goodsprings --codemod examples/codemods/titan-mech-drop
```

Console helpers: `Titan_Drop`, `Titan_DropImpactShot`, `Titan_StandReady`, `Titan_Embark`, `Titan_Salvo`, `Titan_JumpJet`.
