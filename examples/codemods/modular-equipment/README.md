# Modular Equipment Workbench (Code Mods API 0.6)

A complete, data-driven modular weapon attachment framework (`modular_equipment.luau`), calibrated catalog (`workbench_catalog.luau`), interactive `ui_menus` workbench (`main.luau`), and reproducible procedural `.glb` asset generator (`make_assets.py`) for NVForever Code Mods `0.6`.

## Key Features

- **Reusable Luau Module (`modular_equipment.luau`):** Drop-in `ModularEquipment` manager supporting arbitrary user-defined slots, mods, and weapon calibrations within host binding and handle budgets.
- **Native Mod Mask Preservation:** Passes `mods = m.mods` verbatim to `equipment.set(...)` and stores modular slot assignments in save `storage`, so vanilla weapon mods (e.g., Service Rifle Upgraded Springs / Forged Receiver, 9mm Extended Mags) are never overwritten.
- **Data-Driven Compatibility Rules:** Supports per-weapon whitelists, weapon tags, cross-slot conflict rules (e.g., `CNC Match Rail Riser` conflicts with the carry-handle `4x Tactical ACOG Tube`), and slot prerequisites (e.g., `Side Rail Rangefinder Pod` requires `CNC Match Rail Riser`).
- **Anti-Duplication Inventory & Save Isolation:**
  - Zero item grants on ordinary load or `on_init`.
  - `install` validates compatibility and `inventory.count(0x14, item) >= 1`, removes 1 item and verifies the count decreased, persists to `storage` before refunding any swapped-out part, and rolls back on storage failure.
  - `uninstall` persists removal to `storage` before returning 1 item to inventory.
  - Loadout state is isolated per equipped weapon identity (`inst:<token>`) and per save file.
- **On-Change Visual Props & Equipment Sync:** Calls `equipment.set(...)` / `equipment.clear()` and rebuilds `scene.define` + `vfx.spawn_mesh_instance` + `scene.bind("prop", ...)` strictly when the equipped weapon, native `mods` mask, or loadout changes — never every frame. Swaps and unequips release the previous visuals. Save loads reset the contribution and shutdown relies on automatic owner cleanup.
- **B42 Dual-Render Scope Compatible:** Designed to run alongside `examples/codemods/dual-render-scope/` (`dual-render-scope` installed separately). When a magnified hollow scope (`acog_4x` or `pistol_scope`) is installed, `equipment.set` supplies the calibrated `optic` eyepiece inside the hollow scope rim and `sight_fov`, allowing B42 to bind its live RTT camera directly into the 3D tube.

On the 9mm, installing the native scope suspends the workbench optic. Removing the native scope restores the stored part without consuming another item. The workbench can also remove the stored part for a refund. B42 controls the active zoom tier for both magnified models. The open reflex sight uses a mesh-mounted red dot and keeps the open window clear of B42 glass.

## Procedural 3D Assets (`make_assets.py`)

All `.glb` models in `assets/` are original, clean-room procedural PBR meshes generated deterministically by `make_assets.py` (stdlib-only Python, no game geometry or textures). Every tube/muzzle attachment is genuinely hollow front-to-back with an inner bore and annular bevel rims:

| Asset | Description | Target Calibration |
| --- | --- | --- |
| `assets/acog_scope.glb` | Hollow 4x tactical scope tube + carry-handle saddle + fiber rib + turrets | Service Rifle (`0x000E9C3B`, `ServiceRifle.NIF`) |
| `assets/pistol_scope.glb` | Compact hollow scout scope + slide mount | 9mm Pistol (`0x000E3778`, `9mm.NIF`) |
| `assets/reflex_sight.glb` | Open-frame hollow reflex sight hood + emitter diode | Universal (`Service Rifle` / `9mm Pistol`) |
| `assets/suppressor_rifle.glb` | Hollow-bore 5.56mm titanium suppressor with heat ribs | Service Rifle (`ProjectileNode` `[50.624, 5.172, 0]`) |
| `assets/suppressor_pistol.glb` | Compact hollow-bore 9mm suppressor | 9mm Pistol (`ProjectileNode` `[15.440, 5.155, 0]`) |
| `assets/muzzle_brake.glb` | Slotted hollow-bore tactical compensator | Universal |
| `assets/vertical_grip.glb` | Fluted vertical foregrip (`grip` pose enabled) | Service Rifle handguard underside |
| `assets/angled_grip.glb` | Ergonomic angled foregrip (`grip` pose enabled) | Service Rifle handguard underside |
| `assets/underbarrel_laser.glb` | Underbarrel tactical laser/light module | Universal |
| `assets/match_receiver.glb` | CNC Picatinny rail riser (`conflicts = {"acog_4x"}`) | Universal |

Regenerate or verify bit-for-bit reproducibility:

```bash
python make_assets.py
python make_assets.py --verify
```

## Workbench Controls & Console Helpers

- **Hotkey:** Press `K` (configurable via `workbench_hotkey` in `config.toml`) to toggle the Modular Loadout Workbench UI.
- **Console Commands (`ModEquip_*`):**
  - `ModEquip_Toggle` / `ModEquip_Open` / `ModEquip_Close` — Toggle, open, or close the workbench UI.
  - `ModEquip_Status` — Print equipped weapon FormID, native `mods` mask, identity key, installed slots, stat multipliers, and `equipment` state.
  - `ModEquip_GiveSampleParts [count]` — **Opt-in test helper:** grants sample `FalloutNV.esm` attachment items (`IMOD` / `MISC`) to the player. Never called on ordinary load.
  - `ModEquip_TestFixture [service_rifle|9mm]` — **Opt-in test helper:** ensures the requested weapon + 2x sample parts are in inventory and equips the weapon.
  - `ModEquip_Install <slot> <mod_id>` — Install or swap `mod_id` into `slot` (enforces compatibility & inventory count).
  - `ModEquip_Remove <slot>` — Uninstall the mod in `slot` and return 1 item to inventory.
  - `ModEquip_Strip` — Remove all modular attachments from the equipped weapon.
  - `ModEquip_Rebuild` — Force a clean rebuild of sockets, bound props, and `equipment.set`.
  - `ModEquip_RegisterSlot <slot_id> [label]` — Register an arbitrary user-defined slot at runtime.
  - `ModEquip_RegisterMod <mod_id> <slot_id> <name> <form_hex> [dmg] [spread] [recoil]` — Register a custom mod at runtime.

## Reusable Module Quick Reference (`modular_equipment.luau`)

List `"modular_equipment.luau"` before your mod's script in `codemod.toml`:

```lua
local eq = ModularEquipment.new({ storage_prefix = "my_mod:", player_ref = 0x14 })
eq:register_slot({ id = "optic", label = "Optic", order = 10 })
eq:register_weapon({
    id = "service_rifle",
    form_id = 0x000E9C3B,
    slots = {
        optic = { pos = { x = 3.5, y = 9.45, z = 0.0 }, forward = { x = 1, y = 0, z = 0 }, up = { x = 0, y = 1, z = 0 }, radius = 1.0 },
    },
})
eq:register_mod({
    id = "acog_4x",
    name = "4x Tactical ACOG",
    slot = "optic",
    item = { editor_id = "ModNVTrailCarbineScope", plugin = "FalloutNV.esm", local_id = 0x000EEA70 },
    asset = "assets/acog_scope.glb",
    stats = { damage = 1.05, spread = 0.84, recoil = 0.96, sight_fov = 24 },
    optic = { local_pos = { x = -5.65, y = 2.05, z = 0.0 }, radius = 0.90 },
})
```

Call `eq:sync(scene.model(0x14))` in `on_event("tick")`, `eq:reload_from_storage()` on `"game-loaded"` / `"new-game"`, and `eq:shutdown()` in `on_shutdown()`.

## Host support

See [the equipment guide](../../../docs/codemods/api-0.6.md) for the gameplay contract, copy identity, ownership, bounds and permission checks. Use the API 0.6 build for this example. The bundled 0.5 B42 scope package handles the optical view.

The included preset uses existing game items as part costs. The generated models, compatibility rules and numerical effects are example content. Installing a part leaves the original weapon record and its three native modification bits unchanged.
