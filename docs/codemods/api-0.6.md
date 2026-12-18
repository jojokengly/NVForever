# Code Mods 0.6 · Modular weapon equipment

An equipment mod can give two copies of a gun different loadouts. For example, a Service Rifle can have a scope, suppressor and vertical grip while another Service Rifle keeps its original sights. The [Modular Equipment Workbench](../../examples/codemods/modular-equipment/README.md) implements the inventory and menu side in Luau. Its catalog defines which parts can go together.

## Contract

Set `api = "0.6"` and request `game.read`, `game.write` and `anim.play`. Each equipment operation requires all three. These are gameplay calls. The [WIT interface](../../schemas/codemod/wit-v06/world.wit) is additive. The Rust SDK exposes `v06::equipment` with feature `v06` and retains the existing 0.4 lifecycle. Luau exposes both `equipment` and `nvf.equipment`. Earlier manifests do not receive the module.

- `equipment.identity(weapon)` reads or assigns an opaque string on the player's single equipped inventory unit. Keep the full string. Native save serialization retains the key with the item through ordinary inventory moves, damage and native modification changes. Existing saves and ordinary items without a key keep their previous representation. Request the key only for weapons your package manages.
- `equipment.set(parts)` replaces this owner's active contribution. Supply the current weapon FormID, the opaque key and the actual native mod bitmask. A stale key, wrong form or changed bitmask fails before commit. Damage, recoil and spread are finite multipliers in 0 through 10, default 1. Only an optical mount overrides sight FOV, in degrees from 1 through 120. Use `clear` when no contribution remains.
- `equipment.clear()` removes only this owner's contribution. Effects also expire on owner retirement and when the equipped identity or native mask changes. The package re-applies the desired parts on equip or save restoration. The engine orders owners deterministically, combines their multipliers with a cap of 10 and uses the last supplied optic and grip independently.
- Success returns the identity string or `true`. A rejected call returns `nil` and an error with a message. Check that return before updating your UI.

## Mount a grip

Read the current model with `scene.model(0x14)` on gameplay ticks. The first query requests tracking. Wait until a snapshot exists. This example uses a Service Rifle calibration. Call it when the player installs the part.

```luau
local function applyGrip(model)
    if model.editor_id ~= "WeapNVServiceRifle" then return end
    local token, err = equipment.identity(model.form)
    if not token then return nil, err end
    return equipment.set({
        weapon = model.form, instance = token, mods = model.mods,
        recoil = 0.78, spread = 0.86,
        grip = {
            pos = {x = 21, y = -0.5, z = 0},
            forward = {x = 1, y = 0, z = 0},
            up = {x = 0, y = 1, z = 0},
            radius = 0.85,
        },
    })
end
```

The grip position targets the support hand. The arm solver uses the animated pose and yields to reload and busy animations. For visuals, define a socket in the weapon's native model coordinates using `scene.define`. After the socket appears, spawn the model with `vfx.spawn_mesh_instance` and bind it with `scene.bind("prop", ...)`. This also needs `vfx.draw`. Release the handle and remove the socket on removal. The first-person renderer uses the weapon's current pose and field of view. Calibrate other NIFs with F8 Model Inspector.

## Add a scope

Provide an `optic` with the same coordinates as the rear glass of your own mesh. Its radius is the inner opening. A new mount can make a previously unscoped weapon eligible for B42 while installed. The B42 mod supplies the lens camera and reticle. Set `open_sight = true` for a reflex sight. Its window remains clear and the weapon aligns to the mount with the requested field of view. With B42 disabled, a scope uses the aligned bore and regular sight zoom. An ordinary grip or muzzle attachment cannot enable an optic by itself.

## Ownership and limits

The reusable example manages slot names, item costs, dependencies and exclusions in its own catalog. It uses the save-backed `storage` API to store assignments by weapon key. Its example inventory costs use existing game items. Name as many logical slots as the catalog requires within normal host budgets. Each visible prop consumes a handle and a scene binding. The 0.5 limits of 32 bindings and 128 defined sockets per owner still apply.

The workbench targets the local player's first-person weapon. Calibrations are specific to the model used. Network replication of custom assignments, conversion of third-party save formats and a general armor editor are outside this interface. The example suppressor, laser and rangefinder illustrate visible attachments and stat changes. They do not implement sound occlusion, beam tracing or an independent range display.
