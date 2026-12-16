-- Zero-ESP Goodsprings Saloon Cellar interior, exterior hatch, lighting, destructible wall & ledger screen

GSRatCellar = {}

local function paint_ledger_canvas(tex)
    -- Draw an authentic amber-on-dark pre-War bootlegger ledger onto the 256x256 procedural texture
    local ops = {
        { kind = "clear", color = { r = 14, g = 11, b = 5, a = 255 } },
        { kind = "rect", x = 8, y = 8, w = 240, h = 240, color = { r = 215, g = 148, b = 38, a = 255 }, filled = false },
        { kind = "rect", x = 14, y = 14, w = 228, h = 28, color = { r = 195, g = 128, b = 28, a = 255 }, filled = true },
        -- Decorative ledger rows (bars representing 2077 whiskey shipments & tunnel diagram)
        { kind = "rect", x = 22, y = 56, w = 150, h = 8, color = { r = 230, g = 165, b = 45, a = 255 }, filled = true },
        { kind = "rect", x = 22, y = 74, w = 195, h = 6, color = { r = 185, g = 125, b = 32, a = 255 }, filled = true },
        { kind = "rect", x = 22, y = 88, w = 172, h = 6, color = { r = 185, g = 125, b = 32, a = 255 }, filled = true },
        { kind = "rect", x = 22, y = 102, w = 206, h = 6, color = { r = 185, g = 125, b = 32, a = 255 }, filled = true },
        -- Mini floorplan of cellar + hidden north tunnel
        { kind = "rect", x = 64, y = 132, w = 128, h = 92, color = { r = 220, g = 152, b = 42, a = 255 }, filled = false },
        { kind = "rect", x = 104, y = 120, w = 48, h = 14, color = { r = 255, g = 92, b = 40, a = 255 }, filled = true },
        { kind = "rect", x = 84, y = 170, w = 88, h = 42, color = { r = 130, g = 88, b = 22, a = 255 }, filled = false },
    }
    pcall(procedural_gfx.draw_canvas_ops, tex, ops)
end

function GSRatCellar.setup_world()
    -- Snap exterior storm-cellar bulkhead cleanly onto Goodsprings terrain ground!
    if spatial and spatial.sample_terrain_height then
        local ok_h, ground_z = pcall(spatial.sample_terrain_height, GSRat.EXTERIOR_HATCH_POS.x, GSRat.EXTERIOR_HATCH_POS.y)
        if ok_h and type(ground_z) == "number" and ground_z > 1000 and ground_z < 20000 then
            GSRat.EXTERIOR_HATCH_POS.z = ground_z - 4.0
            GSRat.EXTERIOR_RETURN_POS.z = ground_z + 12.0
            log.info(string.format("[goodsprings-rat-problem] Snapped cellar hatch to Goodsprings terrain z=%.1f", ground_z))
        end
    end

    -- 1. Register 0.4 streaming worldspace + interior cell definition (PlaceKey save persistence)
    if world_builder_v04 then
        pcall(world_builder_v04.define_worldspace, {
            key = GSRat.WORLD_KEY,
            name = "Goodsprings Saloon Cellar",
            default_cell_key = GSRat.CELL_KEY,
        })
        pcall(world_builder_v04.define_cell, {
            world_key = GSRat.WORLD_KEY,
            key = GSRat.CELL_KEY,
            aliases = { "ProspectorSaloonCellar", "GSCellar" },
            name = "Prospector Saloon Cellar",
            is_interior = true,
            spawn_pos = GSRat.CELLAR_SPAWN_POS,
            spawn_yaw_deg = 180.0,
        })
    end

    -- 2. Define the playable interior cell shell + ambience (API 0.3 world_builder)
    local h, err = world_builder.define_interior_cell({
        cell_key = GSRat.CELL_KEY,
        name = "Prospector Saloon Cellar",
        bounds_min = GSRat.vec(-460, -400, -40),
        bounds_max = GSRat.vec(460, 1020, 280),
        ambient_color = { r = 0.24, g = 0.17, b = 0.11, a = 1.0 },
        ambient_intensity = 0.45,
        fog_color = { r = 0.09, g = 0.07, b = 0.05, a = 1.0 },
        fog_near = 320.0,
        fog_far = 1450.0,
        ambient_audio = "assets/audio/cellar_ambience.ogg",
        default_spawn = { pos = GSRat.CELLAR_SPAWN_POS, yaw = 3.14159 },
        shell_asset = "assets/meshes/cellar_shell.glb",
        allow_fast_travel = false,
    })
    if h then
        GSRat.cell_handle = h
    else
        log.warn("define_interior_cell failed: " .. tostring(err))
    end

    -- 3. Bake walkable navmesh quads for main cellar + hidden tunnel
    pcall(world_builder.bake_navmesh_region, {
        region_key = "gs_cellar_main_nav",
        cell = GSRat.CELL_KEY,
        bounds_min = GSRat.vec(-410, -340, -10),
        bounds_max = GSRat.vec(410, 350, 80),
        surfaces = {
            {
                p0 = GSRat.vec(-390, -330, 0),
                p1 = GSRat.vec(390, -330, 0),
                p2 = GSRat.vec(390, 340, 0),
                p3 = GSRat.vec(-390, 340, 0),
            },
        },
    })
    pcall(world_builder.bake_navmesh_region, {
        region_key = "gs_cellar_tunnel_nav",
        cell = GSRat.CELL_KEY,
        bounds_min = GSRat.vec(-220, 350, -10),
        bounds_max = GSRat.vec(220, 940, 80),
        surfaces = {
            {
                p0 = GSRat.vec(-200, 350, 0),
                p1 = GSRat.vec(200, 350, 0),
                p2 = GSRat.vec(200, 930, 0),
                p3 = GSRat.vec(-200, 930, 0),
            },
        },
    })

    -- 4. Register Exterior Bulkhead Door Portal behind the Prospector Saloon in Goodsprings
    pcall(world_builder.register_door_portal, {
        portal_key = GSRat.PORTAL_ENTER,
        src_cell = nil, -- Mojave Wasteland exterior
        src_pos = GSRat.EXTERIOR_HATCH_POS,
        src_radius = 150.0,
        dst_cell = GSRat.CELL_KEY,
        dst_pos = GSRat.CELLAR_SPAWN_POS,
        dst_yaw = 3.14159,
        prompt_text = "Enter Prospector Saloon Cellar",
        visual_asset = "assets/meshes/cellar_hatch.glb",
    })

    -- 5. Register Interior Exit Portal at the top of the wooden cellar stairs
    pcall(world_builder.register_door_portal, {
        portal_key = GSRat.PORTAL_EXIT,
        src_cell = GSRat.CELL_KEY,
        src_pos = GSRat.vec(325, -310, 185),
        src_radius = 130.0,
        dst_cell = nil,
        dst_pos = GSRat.EXTERIOR_RETURN_POS,
        dst_yaw = 0.0,
        prompt_text = "Exit to Goodsprings",
        visual_asset = nil,
    })

    -- 6. 0.4 Blending Lighting Volumes & Reflection Probe for rich warm Fallout cellar atmosphere
    if world_builder_v04 then
        pcall(world_builder_v04.register_lighting_volume, {
            key = "gs_cellar_warm_light",
            shape = "box",
            center = GSRat.vec(0, 0, 120),
            half_extents = GSRat.vec(430, 360, 130),
            priority = 10,
            feather = 45.0,
            ambient_color = { r = 0.34, g = 0.22, b = 0.12 },
            ambient_intensity = 0.55,
            fog_color = { r = 0.11, g = 0.08, b = 0.05 },
            fog_near = 260.0,
            fog_far = 1100.0,
        })
        pcall(world_builder_v04.register_lighting_volume, {
            key = "gs_tunnel_cool_light",
            shape = "box",
            center = GSRat.vec(0, 660, 110),
            half_extents = GSRat.vec(250, 310, 120),
            priority = 12,
            feather = 60.0,
            ambient_color = { r = 0.14, g = 0.17, b = 0.22 },
            ambient_intensity = 0.35,
            fog_color = { r = 0.05, g = 0.06, b = 0.08 },
            fog_near = 180.0,
            fog_far = 750.0,
        })
    end
    if vfx_render_v04 then
        pcall(vfx_render_v04.register_reflection_probe, {
            key = "gs_cellar_probe",
            center = GSRat.vec(0, 150, 120),
            half_extents = GSRat.vec(460, 620, 160),
            priority = 10,
            feather = 40.0,
            sky_tint = { r = 0.38, g = 0.26, b = 0.14 },
            ground_tint = { r = 0.18, g = 0.13, b = 0.09 },
            intensity = 0.75,
        })
    end
end

function GSRatCellar.collect_loot(key)
    if GSRat.looted_keys[key] then
        GSRat.notify("Already looted.")
        return
    end
    GSRat.looted_keys[key] = true
    local function give(edids, count)
        for _, edid in ipairs(edids) do
            local fid = GSRat.resolve_form(edid)
            if fid then
                pcall(inventory.add, GSRat.PLAYER, fid, count, false)
                return
            end
        end
    end
    if key == "gs_loot_locker" then
        give({ "Stimpak" }, 2)
        give({ "Ammo9mm", "Ammo10mm" }, 18)
        give({ "BobbyPin" }, 3)
        give({ "Caps001" }, 25)
        GSRat.notify("Looted Pre-War Supply Locker: 2x Stimpak, 18x 9mm, 3x Bobby Pin, 25 Caps!")
    elseif key == "gs_loot_drinks" then
        give({ "SunsetSarsaparilla", "NukaCola" }, 3)
        give({ "DrinkWhiskey", "Whiskey" }, 2)
        give({ "RadAway" }, 1)
        GSRat.notify("Grabbed Saloon Reserve: 3x Sunset Sarsaparilla, 2x Whiskey, 1x RadAway!")
    elseif key == "gs_loot_stash" then
        give({ "Caps001" }, 60)
        give({ "DrinkWhiskey", "Whiskey" }, 3)
        give({ "Stimpak" }, 2)
        GSRat.notify("Looted Old Man Harlan's Bootlegger Stash: 60 Caps, 3x Pre-War Whiskey, 2x Stimpak!")
    end
end

function GSRatCellar.spawn_loot()
    if GSRat.loot_spawned then
        return
    end
    GSRat.loot_spawned = true

    -- Interactive lootable spots anchored directly onto our solid visible cellar lockers, barrels & tunnel footlocker!
    pcall(world_builder.register_interactable, {
        key = "gs_loot_locker",
        label = "Pre-War Supply Locker",
        action = "Loot",
        world = 0,
        position = GSRat.vec(-345, -180, 75),
        radius = 135.0,
    })
    pcall(world_builder.register_interactable, {
        key = "gs_loot_drinks",
        label = "Saloon Whiskey & Sarsaparilla Crate",
        action = "Loot",
        world = 0,
        position = GSRat.vec(-330, 80, 60),
        radius = 135.0,
    })
    pcall(world_builder.register_interactable, {
        key = "gs_loot_stash",
        label = "Old Man Harlan's Bootlegger Stash",
        action = "Loot",
        world = 0,
        position = GSRat.vec(-145, 875, 45),
        radius = 145.0,
    })
    log.info("[goodsprings-rat-problem] Registered 3 interactive lootable cellar lockers/stashes")
end

function GSRatCellar.populate_interior()
    if GSRat.interior_populated then
        return
    end
    GSRat.interior_populated = true
    -- (Barrels, shelves & lockers are baked into cellar_shell.glb with full Rapier static collision;
    --  no non-colliding vfx.spawn_mesh_instance barrel clones!)

    -- Warm flickering hanging cellar lantern lights (matching the 3 hanging iron lanterns in cellar_shell.glb)
    local lamp_spots = {
        { pos = GSRat.vec(-160, -80, 185), col = { r = 1.0, g = 0.72, b = 0.36 }, rad = 640, flick = 0.09 },
        { pos = GSRat.vec(160, 120, 185),  col = { r = 1.0, g = 0.68, b = 0.32 }, rad = 640, flick = 0.11 },
        { pos = GSRat.vec(0, 290, 175),    col = { r = 1.0, g = 0.64, b = 0.28 }, rad = 520, flick = 0.07 },
        { pos = GSRat.vec(0, 620, 175),    col = { r = 0.66, g = 0.80, b = 0.94 }, rad = 540, flick = 0.05 },
    }
    for _, ls in ipairs(lamp_spots) do
        local lh = vfx.spawn_dynamic_light({
            kind = "point",
            position = ls.pos,
            color = ls.col,
            intensity = 1.35,
            radius = ls.rad,
            casts_shadows = true,
            flicker_amplitude = ls.flick,
            flicker_hz = 6.5,
        })
        if lh then
            table.insert(GSRat.lights, lh)
        end
    end

    -- Spawn the destructible brick wall sealing the north archway
    local wall_asset = GSRat.wall_breached
        and "assets/meshes/brick_wall_breached.glb"
        or "assets/meshes/brick_wall_intact.glb"
    local wall_h = vfx.spawn_mesh_instance({
        asset = wall_asset,
        transform = { translation = GSRat.WALL_POS, scale = 1.0 },
        visible = true,
    })
    GSRat.wall_prop = wall_h

    if wall_h and not GSRat.wall_breached and world_destruct then
        -- Register 3-stage destructible wall with Rapier brick debris + navmesh breach
        local ok, dh = pcall(world_destruct.register_destructible,
            { kind = "prop-handle", id = tonumber(tostring(wall_h):match("%d+")) or 1 },
            {
                max_hp = 80.0,
                stages = {
                    {
                        hp_threshold = 45.0,
                        replacement_asset = "assets/meshes/brick_wall_cracked.glb",
                        sound_asset = "assets/audio/wall_crumble.ogg",
                    },
                    {
                        hp_threshold = 0.0,
                        replacement_asset = "assets/meshes/brick_wall_breached.glb",
                        sound_asset = "assets/audio/wall_crumble.ogg",
                    },
                },
                debris = {
                    chunk_count = 16,
                    chunk_asset = "assets/meshes/brick_chunk.glb",
                    impulse_scale = 240.0,
                    lifetime_secs = 14.0,
                },
                invalidate_navmesh = true,
                disable_collision_on_breach = true,
            }
        )
        if ok and dh then
            GSRat.wall_destruct_handle = dh
        end
    end

    -- Spawn the pre-War Bootlegger Ledger terminal & bind a live 0.4 procedural RGBA8 texture
    local ledger_h = vfx.spawn_mesh_instance({
        asset = "assets/meshes/ledger_screen.glb",
        transform = { translation = GSRat.LEDGER_POS, scale = 1.0 },
        visible = true,
    })
    GSRat.ledger_prop = ledger_h
    if procedural_gfx then
        local tex_id = procedural_gfx.create_dynamic_texture(256, 256)
        if tex_id then
            GSRat.ledger_tex = tex_id
            paint_ledger_canvas(tex_id)
            if ledger_h then
                pcall(procedural_gfx.bind_dynamic_texture, "prop", tonumber(tostring(ledger_h):match("%d+")) or 1, tex_id)
            end
        end
    end

    -- Register interactable on the Bootlegger Ledger terminal (triggers dialogue-v04 modal scene)
    local ih = world_builder.register_interactable({
        key = GSRat.LEDGER_INTERACT,
        label = "Pre-War Bootlegger Ledger",
        action = "Inspect",
        world = 0,
        position = GSRat.vec(GSRat.LEDGER_POS.x, GSRat.LEDGER_POS.y, GSRat.LEDGER_POS.z + 75),
        radius = 120.0,
    })
    if ih then
        GSRat.ledger_interact_handle = ih
    end

    -- Register interactive breach prompt on the cracked north brick wall so pressing [E] smashes it open!
    if not GSRat.wall_breached then
        pcall(world_builder.register_interactable, {
            key = "gs_cracked_brick_wall",
            label = "Cracked North Brick Wall",
            action = "Breach",
            world = 0,
            position = GSRat.vec(0, 340, 90),
            radius = 160.0,
        })
    end

    -- Spawn real lootable Fallout items & containers around the cellar
    GSRatCellar.spawn_loot()
end

function GSRatCellar.enter()
    GSRat.in_cellar = true
    pcall(world_builder.teleport_to_interior, GSRat.CELL_KEY, GSRat.CELLAR_SPAWN_POS, 3.14159)
    GSRatCellar.populate_interior()
    GSRatEncounter.on_enter_cellar()
    GSRatQuest.on_enter_cellar()
end

function GSRatCellar.force_breach()
    if GSRat.wall_breached then
        return
    end
    pcall(audio.play_sound, "assets/audio/wall_crumble.ogg", { volume = 1.0 })
    if GSRat.wall_destruct_handle and world_destruct then
        pcall(world_destruct.fracture_prop,
            GSRat.wall_destruct_handle,
            GSRat.vec(0, 362, 100),
            GSRat.vec(0, 180, 40),
            120.0
        )
    else
        -- Swap intact wall visual to breached archway cleanly even without 0.4 world_destruct
        if GSRat.wall_prop then
            pcall(vfx.update_mesh_instance, GSRat.wall_prop, {
                asset = "assets/meshes/brick_wall_breached.glb",
                transform = { translation = GSRat.WALL_POS, scale = 1.0 },
                visible = true,
            })
        end
    end
    GSRatEncounter.on_wall_breached()
end
