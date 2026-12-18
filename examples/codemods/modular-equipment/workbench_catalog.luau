--!strict
-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Data-driven weapons, slots, attachment mods, and compatibility rules for
-- the Modular Equipment Workbench example (Code Mods API 0.6).
--
-- Weapon coordinates calibrated from Fallout - Meshes.bsa via `fnvtool nif decode`:
--   * Service Rifle (`ServiceRifle.NIF`, 0x000E9C3B):
--       Carry handle top: x in [-2, 12], y ~ 9.29..10.06
--       ProjectileNode (muzzle): x = 50.624, y = 5.172, z = 0.0
--       Handguard underside: x in [14, 32], y ~ 2.45..3.06
--   * 9mm Pistol (`9mm.NIF`, 0x000E3778):
--       Slide top (`##nmBar:0`): x in [2, 8], y_max = 6.18
--       ProjectileNode (muzzle): x = 15.440, y = 5.155, z = 0.0
--       Dust cover underside: x in [8, 14], y ~ 3.15
--
-- All item FormIDs reference existing FalloutNV.esm records (`fnvtool esm decode`),
-- with zero overlap with Service Rifle or 9mm Pistol native WMI1-3 weapon mods.

WorkbenchCatalog = {}

WorkbenchCatalog.SAMPLE_WEAPONS = {
    service_rifle = { editor_id = "WeapNVServiceRifle", plugin = "FalloutNV.esm", local_id = 0x000E9C3B, name = "Service Rifle" },
    pistol_9mm = { editor_id = "WeapNV9mmPistol", plugin = "FalloutNV.esm", local_id = 0x000E3778, name = "9mm Pistol" },
}

WorkbenchCatalog.SAMPLE_PARTS = {
    { mod_id = "acog_4x", name = "4x Tactical Scope (Trail Carbine Scope)", item = { editor_id = "ModNVTrailCarbineScope", plugin = "FalloutNV.esm", local_id = 0x000EEA70 } },
    { mod_id = "reflex_sight", name = "Open-Frame Reflex Sight (Hunting Rifle Scope)", item = { editor_id = "ModNVHuntingRifleScope", plugin = "FalloutNV.esm", local_id = 0x0010C860 } },
    { mod_id = "pistol_scope", name = "Scout Pistol Scope (.44 Revolver Scope)", item = { editor_id = "ModNV44RevolverScope", plugin = "FalloutNV.esm", local_id = 0x0010C85B } },
    { mod_id = "rifle_suppressor", name = "5.56mm Titanium Suppressor (Sniper Suppressor)", item = { editor_id = "ModNVSniperRifleSuppressor", plugin = "FalloutNV.esm", local_id = 0x0010C864 } },
    { mod_id = "pistol_suppressor", name = "9mm Compact Suppressor (10mm Silencer)", item = { editor_id = "ModNV10mmPistolSilencer", plugin = "FalloutNV.esm", local_id = 0x00129878 } },
    { mod_id = "muzzle_brake", name = "Tactical Compensator (10mm SMG Recoil Comp)", item = { editor_id = "ModNV10mmSMGRecoilCompensator", plugin = "FalloutNV.esm", local_id = 0x0010C85E } },
    { mod_id = "vertical_grip", name = "Tactical Vertical Foregrip (Minigun Subframe)", item = { editor_id = "ModNVMinigunDampedSubframe", plugin = "FalloutNV.esm", local_id = 0x0010C866 } },
    { mod_id = "angled_grip", name = "Ergonomic Angled Foregrip (Cby. Rep. Stock)", item = { editor_id = "ModNVCowboyRepeaterMapleStock", plugin = "FalloutNV.esm", local_id = 0x000EED3B } },
    { mod_id = "underbarrel_laser", name = "Underbarrel Laser Module (10mm Laser Sight)", item = { editor_id = "ModNV10mmPistolLaserSight", plugin = "FalloutNV.esm", local_id = 0x0010C859 } },
    { mod_id = "match_receiver", name = "CNC Match Rail Riser (Brush Gun Receiver)", item = { editor_id = "ModNVBrushGunForgedReceiver", plugin = "FalloutNV.esm", local_id = 0x000EEA72 } },
    { mod_id = "tactical_rangefinder", name = "Side Rail Rangefinder Pod (Sensor Module)", item = { editor_id = "SensorModule", plugin = "FalloutNV.esm", local_id = 0x00022109 } },
}

function WorkbenchCatalog.populate(eq: any)
    -- 1. Named attachment slots (arbitrary additional slots can be added at runtime).
    eq:register_slot({
        id = "optic",
        label = "Optic / Sight",
        order = 10,
        description = "Top carry-handle or slide optic mount (supports B42 3D RTT scopes and hollow reflex sights).",
    })
    eq:register_slot({
        id = "muzzle",
        label = "Muzzle Device",
        order = 20,
        description = "Barrel-tip suppressor or recoil compensator aligned to ProjectileNode.",
    })
    eq:register_slot({
        id = "underbarrel",
        label = "Underbarrel",
        order = 30,
        description = "Foregrip or underbarrel laser/light module (drives optional grip pose & recoil).",
    })
    eq:register_slot({
        id = "receiver",
        label = "Upper Rail / Receiver",
        order = 40,
        description = "Precision receiver rail/riser upgrade; unlocks side-rail accessories.",
    })
    eq:register_slot({
        id = "rail_side",
        label = "Side Rail (Accessory)",
        order = 50,
        allow_any_weapon = true,
        default_socket = { pos = { x = 18.0, y = 5.4, z = 1.9 }, forward = { x = 1, y = 0, z = 0 }, up = { x = 0, y = 1, z = 0 }, radius = 0.6 },
        description = "Side-mounted tactical accessory slot (demonstrates prerequisite rule requiring Match Rail).",
    })

    -- 2. Calibrated weapon mounts.
    eq:register_weapon({
        id = "service_rifle",
        name = "Service Rifle",
        editor_id = "WeapNVServiceRifle",
        form_id = 0x000E9C3B,
        base_sight_fov = 45.0,
        asset_match = "servicerifle",
        tags = { rifle = true, two_hand = true, ballistic = true },
        slots = {
            optic = {
                pos = { x = 3.5, y = 9.45, z = 0.0 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 1.0,
                scale = 1.0,
            },
            muzzle = {
                pos = { x = 50.2, y = 5.172, z = 0.0 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 1.05,
                scale = 1.0,
            },
            underbarrel = {
                pos = { x = 21.0, y = 2.60, z = 0.0 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 1.0,
                scale = 1.0,
            },
            receiver = {
                pos = { x = 4.2, y = 9.30, z = 0.0 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 0.85,
                scale = 1.0,
            },
            rail_side = {
                pos = { x = 22.0, y = 5.2, z = 1.85 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 0.65,
                scale = 0.72,
            },
        },
    })

    eq:register_weapon({
        id = "pistol_9mm",
        name = "9mm Pistol",
        editor_id = "WeapNV9mmPistol",
        form_id = 0x000E3778,
        base_sight_fov = 65.0,
        asset_match = "9mm",
        tags = { pistol = true, one_hand = true, ballistic = true },
        slots = {
            optic = {
                native_mask = 2,
                pos = { x = -0.70, y = 6.15, z = 0.0 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 0.75,
                scale = 0.78,
            },
            muzzle = {
                pos = { x = 15.2, y = 5.155, z = 0.0 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 0.72,
                scale = 1.0,
            },
            underbarrel = {
                pos = { x = 10.6, y = 3.15, z = 0.0 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 0.70,
                scale = 0.72,
            },
            receiver = {
                pos = { x = 3.5, y = 6.08, z = 0.0 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 0.60,
                scale = 0.62,
            },
            rail_side = {
                pos = { x = 10.5, y = 4.0, z = 1.05 },
                forward = { x = 1, y = 0, z = 0 },
                up = { x = 0, y = 1, z = 0 },
                radius = 0.50,
                scale = 0.55,
            },
        },
    })

    -- 3. Attachment mods.
    eq:register_mod({
        id = "acog_4x",
        name = "4x Tactical ACOG Tube",
        slot = "optic",
        item = WorkbenchCatalog.SAMPLE_PARTS[1].item,
        asset = "assets/acog_scope.glb",
        scale = 1.0,
        compatible_weapons = { "service_rifle" },
        stats = { damage = 1.05, spread = 0.84, recoil = 0.96, sight_fov = 24 },
        -- Ocular lens disc sits just inside the hollow rear tube rim (local z=+5.80 -> -5.65 along +forward)
        optic = { local_pos = { x = -5.65, y = 2.05, z = 0.0 }, radius = 0.90 },
        description = "Hollow-bore 4x tactical optic calibrated for Service Rifle carry handle; B42 RTT ready.",
    })

    eq:register_mod({
        id = "reflex_sight",
        name = "Open-Frame Reflex Sight",
        slot = "optic",
        item = WorkbenchCatalog.SAMPLE_PARTS[2].item,
        asset = "assets/reflex_sight.glb",
        scale = 1.0,
        compatible_weapons = "any",
        stats = { damage = 1.0, spread = 0.90, recoil = 0.95, sight_fov = 52 },
        optic = { local_pos = { x = -1.05, y = 1.40, z = 0.0 }, radius = 0.53, open_sight = true },
        description = "Unobstructed hollow reflex hood for rapid CQB acquisition on rifles or pistols.",
    })

    eq:register_mod({
        id = "pistol_scope",
        name = "Compact Pistol Scope",
        slot = "optic",
        item = WorkbenchCatalog.SAMPLE_PARTS[3].item,
        asset = "assets/pistol_scope.glb",
        scale = 1.0,
        compatible_weapons = { "pistol_9mm" },
        stats = { damage = 1.04, spread = 0.82, recoil = 0.95, sight_fov = 32 },
        optic = { local_pos = { x = -3.35, y = 1.45, z = 0.0 }, radius = 0.68 },
        description = "Compact hollow-bore 2.5x scout scope calibrated for the 9mm Pistol slide.",
    })

    eq:register_mod({
        id = "rifle_suppressor",
        name = "5.56mm Titanium Suppressor",
        slot = "muzzle",
        item = WorkbenchCatalog.SAMPLE_PARTS[4].item,
        asset = "assets/suppressor_rifle.glb",
        scale = 1.0,
        compatible_weapons = { "service_rifle" },
        stats = { damage = 1.08, spread = 0.90, recoil = 0.82 },
        description = "Hollow-bore rifle suppressor; cuts recoil by 18% and tightens shot dispersion.",
    })

    eq:register_mod({
        id = "pistol_suppressor",
        name = "9mm Compact Suppressor",
        slot = "muzzle",
        item = WorkbenchCatalog.SAMPLE_PARTS[5].item,
        asset = "assets/suppressor_pistol.glb",
        scale = 1.0,
        compatible_weapons = { "pistol_9mm" },
        stats = { damage = 1.06, spread = 0.92, recoil = 0.84 },
        description = "Compact hollow-bore 9mm suppressor calibrated to 9mm.NIF ProjectileNode.",
    })

    eq:register_mod({
        id = "muzzle_brake",
        name = "Tactical Muzzle Compensator",
        slot = "muzzle",
        item = WorkbenchCatalog.SAMPLE_PARTS[6].item,
        asset = "assets/muzzle_brake.glb",
        scale = 1.0,
        compatible_weapons = "any",
        stats = { damage = 1.04, spread = 0.88, recoil = 0.74 },
        description = "Slotted dual-baffle compensator; maximum recoil reduction (-26%).",
    })

    eq:register_mod({
        id = "vertical_grip",
        name = "Tactical Vertical Foregrip",
        slot = "underbarrel",
        item = WorkbenchCatalog.SAMPLE_PARTS[7].item,
        asset = "assets/vertical_grip.glb",
        scale = 1.0,
        compatible_weapons = { "service_rifle" },
        stats = { damage = 1.0, spread = 0.86, recoil = 0.78 },
        grip = { local_pos = { x = 0.0, y = -3.1, z = 0.0 }, radius = 0.85 },
        description = "Fluted vertical foregrip mounted under Service Rifle handguard (-22% recoil).",
    })

    eq:register_mod({
        id = "angled_grip",
        name = "Ergonomic Angled Foregrip",
        slot = "underbarrel",
        item = WorkbenchCatalog.SAMPLE_PARTS[8].item,
        asset = "assets/angled_grip.glb",
        scale = 1.0,
        compatible_weapons = { "service_rifle" },
        stats = { damage = 1.02, spread = 0.82, recoil = 0.85 },
        grip = { local_pos = { x = 0.2, y = -1.2, z = 0.0 }, radius = 0.85 },
        description = "Low-profile angled foregrip prioritizing stability and tight spread (-18% spread).",
    })

    eq:register_mod({
        id = "underbarrel_laser",
        name = "Underbarrel Laser Module",
        slot = "underbarrel",
        item = WorkbenchCatalog.SAMPLE_PARTS[9].item,
        asset = "assets/underbarrel_laser.glb",
        scale = 1.0,
        compatible_weapons = "any",
        stats = { damage = 1.0, spread = 0.76, recoil = 0.94 },
        description = "Compact laser sight pod; cuts hipfire & aimed spread by 24% on rifles or pistols.",
    })

    eq:register_mod({
        id = "match_receiver",
        name = "CNC Match Rail Riser",
        slot = "receiver",
        item = WorkbenchCatalog.SAMPLE_PARTS[10].item,
        asset = "assets/match_receiver.glb",
        scale = 1.0,
        compatible_weapons = "any",
        -- Demonstrate cross-slot rule: riser elevates optic rail, so it conflicts with carry-handle ACOG saddle.
        conflicts = { "acog_4x" },
        stats = { damage = 1.12, spread = 0.93, recoil = 0.95 },
        description = "Precision Picatinny riser (+12% damage, unlocks Side Rail Rangefinder; conflicts with 4x ACOG carry-handle mount).",
    })

    eq:register_mod({
        id = "tactical_rangefinder",
        name = "Side Rail Rangefinder Pod",
        slot = "rail_side",
        item = WorkbenchCatalog.SAMPLE_PARTS[11].item,
        asset = "assets/underbarrel_laser.glb",
        scale = 0.85,
        compatible_weapons = "any",
        requires = { { slot = "receiver", mod = "match_receiver" } },
        stats = { damage = 1.05, spread = 0.88, recoil = 0.98 },
        description = "Requires CNC Match Rail Riser in Upper Rail; adds +5% damage and -12% spread.",
    })
end
