# Mad Max Convoy Raid (`mad-max-convoy`)

A 100% Zero-ESP Code Mods `0.2` showcase featuring a multi-vehicle wasteland convoy raid in Goodsprings using pure Luau, custom multi-node PBR `.glb` vehicles, Rapier vehicle joints (`hitch` + `winch`), HDR tracer beams, additive exhaust flame & tire-dust emitters, procedural `.wav` audio, and a live 2D Convoy Raid HUD.

## Features

- **Armored 6x6 War Rig (`assets/war_rig.glb`)**: 6 articulated wheels (`wheel_fl`, `wheel_fr`, `wheel_ml`, `wheel_mr`, `wheel_rl`, `wheel_rr`), rotating roof twin autocannon turret (`turret_yaw`), spiked steel cowcatcher plow, twin vertical chrome exhaust stacks with roaring fire emitters, and glowing headlights/taillights.
- **Hitched Fuel Tanker Trailer (`assets/fuel_tanker.glb`)**: Joined to the War Rig's rear hitch with a real Rapier `hitch` joint (`vehicles.attach_vehicle_joint`) and 4 rolling bogie wheels.
- **Chasing Raider Interceptor Buggies (`assets/raider_buggy.glb`)**: 2 spiked rust-orange Raider Interceptors flanking and pursuing the convoy with `world_to_screen` target markers.
- **Interactive Combat & Physics**:
  - `[F]` Mount / Drive the War Rig (`W/A/S/D` + `Space` turbo boost flames)
  - `[G]` Fire Roof Twin Autocannons (turret tracks nearest Raider, blazing HDR tracer beams, impact explosions, `cannon_burst.wav` + `boom.wav`)
  - `[H]` Fire Harpoon Winch Tether onto a Raider Buggy (real Rapier `winch` joint, sagging glowing steel cable via `vfx.set_rope`, sparks, reel-in via `vehicles.set_winch_length`)
  - `[J]` Sound War Horn (`war_horn.wav` + HUD alert banner)
- **Clean Hot-Reload**: `codemod reload mad-max-convoy` cleanly tears down all vehicles, joints, VFX, audio, camera overrides, and HUD widgets.

## Running

```text
nvforever --data "<Fallout New Vegas Data>" --plugins FalloutNV.esm --play --cell Goodsprings --codemod examples/codemods/mad-max-convoy
```

Console helpers: `Convoy_Setup`, `Convoy_Mount`, `Convoy_Fire`, `Convoy_Harpoon`, `Convoy_Horn`, `Convoy_Chase`, `Convoy_WinchShot`.
