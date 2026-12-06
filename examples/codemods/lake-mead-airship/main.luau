-- Zero-ESP Lake Mead Piracy & Flying Airship Mobile Base (Code Mods 0.2 / Luau)
-- Location: Lake Mead (Boulder Beach shore looking East across shimmering Lake Mead water, Z = 2600)
-- Features:
--   - Lake Mead Pirate Hover-Skiff Gunboat (HoverBoat) skimming right on Lake Mead's water surface
--     with glowing blue hover-skirt thrusters, white foam/wake spray particles, and Marine HUD ([G])
--   - Massive Mojave Sky-Barge Airship (VtolAircraft, ~16m long) hovering over Lake Mead with
--     4 articulated spinning rotors (rotor_fl/rotor_fr/rotor_rl/rotor_rr via set_part_transform),
--     warm bridge lights, persistent cargo trunk ([K]), Zero-ESP crew mate Quartermaster Vance,
--     and [B] Broadside Cannon Barrage blasting floating Lake Mead salvage targets ([F] / [B])
--   - 100% clean teardown on `codemod reload lake-mead-airship`.

local PLAYER = 0x00000014

-- Boulder Beach shore looking East (+X) across Lake Mead (water plane Z = 2600.0)
local SHORE_X, SHORE_Y, SHORE_Z = 56992.0, 37536.0, 2745.0
local WATER_Z = 2600.0

local LAYER_CAM = "airship-cam"

-- Console function IDs
local fn_setup = nil
local fn_skiff_skim = nil
local fn_broadside = nil
local fn_trunk = nil

-- Runtime forms & entities
local vance_npc_base = nil
local vance_ref = nil

local fleet_spawned = false
local sim_time = 0.0
local tick_n = 0
local rotor_angle = 0.0
local fan_angle = 0.0

local skiff_veh = nil
local skiff_mounted = false
local skiff_demo_skim = false
local skiff_wake_l = nil
local skiff_wake_r = nil
local skiff_glow = nil
local skiff_sound = nil

local barge_veh = nil
local barge_mounted = false
local barge_deck_light = nil
local barge_engine_light = nil

local buoy_mesh = nil
local buoy_pos = { x = 58180.0, y = 37160.0, z = WATER_Z + 4.0 }
local buoy_beacon = nil

-- Broadside barrage state
local broadside_active = false
local broadside_timer = 0.0
local broadside_fired_count = 0
local trunk_loot_count = 12
local cannon_trail_a = nil
local cannon_trail_b = nil
local cannon_boom_fire = nil
local cannon_boom_splash = nil
local cannon_boom_light = nil
local muzzle_flash_light = nil

-- HUD handle groups
local hud = {}
local banner = {}

-- ---------------------------------------------------------------------------
-- Math & Handle Helpers
-- ---------------------------------------------------------------------------

local function quat_axis_angle(ax, ay, az, angle)
    local half = angle * 0.5
    local s = math.sin(half)
    return { x = ax * s, y = ay * s, z = az * s, w = math.cos(half) }
end

local function rotate_vec(q, vx, vy, vz)
    local tx = 2.0 * (q.y * vz - q.z * vy)
    local ty = 2.0 * (q.z * vx - q.x * vz)
    local tz = 2.0 * (q.x * vy - q.y * vx)
    return {
        x = vx + q.w * tx + (q.y * tz - q.z * ty),
        y = vy + q.w * ty + (q.z * tx - q.x * tz),
        z = vz + q.w * tz + (q.x * ty - q.y * tx),
    }
end

local function release_one(h)
    if h ~= nil then mod_scope.release_handle(h) end
    return nil
end

local function release_group(tbl)
    for k, h in pairs(tbl) do
        if h ~= nil then mod_scope.release_handle(h) end
        tbl[k] = nil
    end
end

local function clear_broadside_vfx()
    cannon_trail_a = release_one(cannon_trail_a)
    cannon_trail_b = release_one(cannon_trail_b)
    cannon_boom_fire = release_one(cannon_boom_fire)
    cannon_boom_splash = release_one(cannon_boom_splash)
    cannon_boom_light = release_one(cannon_boom_light)
    muzzle_flash_light = release_one(muzzle_flash_light)
end

-- ---------------------------------------------------------------------------
-- 2D Sky-Barge / Lake Mead Piracy HUD
-- ---------------------------------------------------------------------------

local function show_banner(title_txt, sub_txt, border_col)
    release_group(banner)
    banner.bg = hud_overlay.draw_rect({
        x = 0.22, y = 0.035, w = 0.56, h = 0.11,
        fill = { r = 0.05, g = 0.08, b = 0.12, a = 0.90 },
        border_color = border_col,
        border_width = 2.4, z_order = 26,
    })
    banner.title = hud_overlay.draw_text({
        x = 0.24, y = 0.050, text = title_txt,
        font_size = 19.5, color = { r = 1.0, g = 0.86, b = 0.28, a = 1.0 },
        shadow = true, z_order = 28,
    })
    banner.sub = hud_overlay.draw_text({
        x = 0.24, y = 0.095, text = sub_txt,
        font_size = 13.5, color = { r = 0.90, g = 0.96, b = 1.0, a = 1.0 },
        shadow = true, z_order = 28,
    })
end

local function update_hud(vessel_title, stats_line, bar_val, bar_col, hint_line, accent_col)
    if hud.bg == nil then
        hud.bg = hud_overlay.draw_rect({
            x = 0.03, y = 0.64, w = 0.48, h = 0.18,
            fill = { r = 0.04, g = 0.07, b = 0.11, a = 0.88 },
            border_color = accent_col,
            border_width = 2.2, z_order = 12,
        })
        hud.title = hud_overlay.draw_text({
            x = 0.045, y = 0.656, text = vessel_title,
            font_size = 17.5, color = accent_col,
            shadow = true, z_order = 14,
        })
        hud.stats = hud_overlay.draw_text({
            x = 0.045, y = 0.698, text = stats_line,
            font_size = 15.5, color = { r = 0.98, g = 0.98, b = 0.98, a = 1.0 },
            shadow = true, z_order = 14,
        })
        hud.bar = hud_overlay.draw_bar({
            x = 0.045, y = 0.742, w = 0.445, h = 0.018,
            value = bar_val,
            fill = bar_col,
            bg = { r = 0.14, g = 0.18, b = 0.24, a = 0.88 },
            border_color = accent_col,
            z_order = 14,
        })
        hud.hint = hud_overlay.draw_text({
            x = 0.045, y = 0.774, text = hint_line,
            font_size = 12.2, color = { r = 0.84, g = 0.92, b = 0.96, a = 0.94 },
            shadow = true, z_order = 14,
        })
    else
        hud_overlay.update_rect(hud.bg, {
            x = 0.03, y = 0.64, w = 0.48, h = 0.18,
            fill = { r = 0.04, g = 0.07, b = 0.11, a = 0.88 },
            border_color = accent_col,
            border_width = 2.2, z_order = 12,
        })
        hud_overlay.update_text(hud.title, {
            x = 0.045, y = 0.656, text = vessel_title,
            font_size = 17.5, color = accent_col,
            shadow = true, z_order = 14,
        })
        hud_overlay.update_text(hud.stats, {
            x = 0.045, y = 0.698, text = stats_line,
            font_size = 15.5, color = { r = 0.98, g = 0.98, b = 0.98, a = 1.0 },
            shadow = true, z_order = 14,
        })
        hud_overlay.update_bar(hud.bar, {
            x = 0.045, y = 0.742, w = 0.445, h = 0.018,
            value = bar_val,
            fill = bar_col,
            bg = { r = 0.14, g = 0.18, b = 0.24, a = 0.88 },
            border_color = accent_col,
            z_order = 14,
        })
        hud_overlay.update_text(hud.hint, {
            x = 0.045, y = 0.774, text = hint_line,
            font_size = 12.2, color = { r = 0.84, g = 0.92, b = 0.96, a = 0.94 },
            shadow = true, z_order = 14,
        })
    end
end

-- ---------------------------------------------------------------------------
-- Fleet Spawn at Lake Mead (Hover-Skiff + Sky-Barge Airship + Salvage Buoy + Crew)
-- ---------------------------------------------------------------------------

local function spawn_lake_mead_fleet()
    if fleet_spawned then return end
    fleet_spawned = true

    -- 1. Spawn Pirate Hover-Skiff Gunboat right on shimmering Lake Mead water!
    --    Oriented ~Northeast/East so its armored bow, swivel turret, and glowing blue hover-skirt
    --    sit prominently on the open shimmering water in front of the Boulder Beach camera.
    local skiff_pos = { x = 57620.0, y = 37820.0, z = WATER_Z + 22.0 }
    local skiff_rot = quat_axis_angle(0.0, 0.0, 1.0, -0.85)
    local sh, serr = vehicles.spawn_vehicle("lake-skiff", skiff_pos, skiff_rot)
    if sh == nil then
        log.warn("lake-mead-airship: skiff spawn failed: " .. tostring(serr and serr.message))
    else
        skiff_veh = sh
        vehicles.set_controls(skiff_veh, { throttle = 0.0, steer = 0.0 })
    end

    skiff_glow = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = skiff_pos.x, y = skiff_pos.y, z = WATER_Z + 12.0 } },
        color = { r = 0.18, g = 0.86, b = 1.0 },
        intensity = 340.0,
        radius = 380.0,
        casts_shadows = false,
    })
    skiff_wake_l = vfx.spawn_particle_emitter({
        anchor = { world = { x = skiff_pos.x - 40.0, y = skiff_pos.y - 40.0, z = WATER_Z + 8.0 } },
        rate = 24.0,
        lifetime = 0.75,
        size_start = 12.0,
        size_end = 42.0,
        velocity = { x = -60.0, y = -20.0, z = 48.0 },
        spread_angle = 0.65,
        gravity = -45.0,
        color_start = { r = 0.86, g = 0.96, b = 1.0 },
        color_end = { r = 0.58, g = 0.84, b = 0.96 },
        alpha = 0.72,
        additive = true,
        emit_radius = 22.0,
    })
    skiff_wake_r = vfx.spawn_particle_emitter({
        anchor = { world = { x = skiff_pos.x - 40.0, y = skiff_pos.y + 40.0, z = WATER_Z + 8.0 } },
        rate = 24.0,
        lifetime = 0.75,
        size_start = 12.0,
        size_end = 42.0,
        velocity = { x = -60.0, y = 20.0, z = 48.0 },
        spread_angle = 0.65,
        gravity = -45.0,
        color_start = { r = 0.86, g = 0.96, b = 1.0 },
        color_end = { r = 0.58, g = 0.84, b = 0.96 },
        alpha = 0.72,
        additive = true,
        emit_radius = 22.0,
    })

    -- 2. Spawn Massive Mojave Sky-Barge Airship hovering majestically over Lake Mead!
    --    Angled broadside-3/4 to the Boulder Beach shoreline so the dirigible hull, brass ribs,
    --    lit gondola bridge, 4 spinning rotors, and crimson ensign fill the Lake Mead sky!
    local barge_pos = { x = 58620.0, y = 38160.0, z = WATER_Z + 520.0 }
    local barge_rot = quat_axis_angle(0.0, 0.0, 1.0, 0.25)
    local bh, berr = vehicles.spawn_vehicle("mojave-sky-barge", barge_pos, barge_rot)
    if bh == nil then
        log.warn("lake-mead-airship: sky-barge spawn failed: " .. tostring(berr and berr.message))
    else
        barge_veh = bh
        vehicles.set_controls(barge_veh, { throttle = 0.0, steer = 0.0, lift = 0.0 })
    end

    barge_deck_light = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = barge_pos.x, y = barge_pos.y, z = barge_pos.z - 40.0 } },
        color = { r = 1.0, g = 0.78, b = 0.34 },
        intensity = 650.0,
        radius = 820.0,
        casts_shadows = false,
    })
    barge_engine_light = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = barge_pos.x, y = barge_pos.y, z = barge_pos.z + 20.0 } },
        color = { r = 1.0, g = 0.56, b = 0.16 },
        intensity = 420.0,
        radius = 650.0,
        casts_shadows = false,
    })

    -- 3. Spawn Rival Floating Salvage Buoy Target on Lake Mead water
    buoy_pos = { x = 58220.0, y = 37740.0, z = WATER_Z + 2.0 }
    buoy_mesh = vfx.spawn_mesh_instance({
        asset = "assets/pirate_buoy.glb",
        transform = {
            translation = buoy_pos,
            rotation = quat_axis_angle(0.0, 0.0, 1.0, 0.35),
            scale = 1.25,
        },
        visible = true,
    })
    buoy_beacon = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = buoy_pos.x, y = buoy_pos.y, z = buoy_pos.z + 150.0 } },
        color = { r = 1.0, g = 0.20, b = 0.10 },
        intensity = 380.0,
        radius = 450.0,
        casts_shadows = false,
        flicker_amplitude = 0.45,
        flicker_hz = 3.5,
    })

    -- 4. Spawn Zero-ESP Deck Crew Mate: Quartermaster Vance on the shore overlook
    if vance_npc_base ~= nil then
        local gnd_v = spatial.sample_terrain_height(SHORE_X + 120.0, SHORE_Y - 110.0) or SHORE_Z
        local spawned_v = content.spawn_world_ref({
            base = vance_npc_base.form_id,
            position = { x = SHORE_X + 120.0, y = SHORE_Y - 110.0, z = gnd_v },
            rotation = { x = 0.0, y = 0.0, z = 4.2 },
            scale = 1.0,
        })
        if spawned_v ~= nil then
            vance_ref = spawned_v.ref_id
            dialogue_audio.register_dialogue_root(
                { actor_ref = vance_ref },
                "root",
                "Ahoy, Captain! The Hover-Skiff is idling on Lake Mead and the Mojave Sky-Barge is armed for broadside runs!",
                {
                    { id = "status", text = "Report Sky-Barge status and cargo trunk.", goodbye = false },
                    { id = "dismiss", text = "Stand by at the helm, Vance.", goodbye = true },
                }
            )
        end
    end

    audio.play_sound_2d("assets/audio/airship_horns.wav", 0.72, 1.0)
    update_hud(
        "LAKE MEAD FLEET  [SKY-BARGE & HOVER-SKIFF]",
        string.format("VESSELS: 2 READY  |  CREW: VANCE  |  TRUNK LOOT: %d", trunk_loot_count),
        0.50,
        { r = 0.24, g = 0.86, b = 1.0, a = 0.96 },
        "[G] Pilot Hover-Skiff  [F] Captain Sky-Barge  [B] Broadside  [K] Cargo Trunk",
        { r = 0.96, g = 0.76, b = 0.24, a = 0.98 }
    )
    ui.show_message("Lake Mead Pirate Fleet deployed! [G] Hover-Skiff  [F] Sky-Barge  [B] Broadside  [K] Trunk")
    log.info("lake-mead-airship: spawned Hover-Skiff, Mojave Sky-Barge Airship, Salvage Buoy & Quartermaster Vance at Lake Mead")
end

-- ---------------------------------------------------------------------------
-- Action 1: [G] Pilot Lake Mead Pirate Hover-Skiff Gunboat
-- ---------------------------------------------------------------------------

local function start_skiff_skim(is_demo)
    if not fleet_spawned then spawn_lake_mead_fleet() end
    if skiff_veh == nil then return end

    if barge_mounted and barge_veh ~= nil then
        vehicles.dismount_actor(barge_veh, PLAYER)
        barge_mounted = false
    end
    broadside_active = false
    clear_broadside_vfx()
    release_group(banner)

    if not skiff_mounted then
        vehicles.mount_actor(skiff_veh, 0, PLAYER)
        skiff_mounted = true
    end
    skiff_demo_skim = is_demo or false
    audio.play_sound_2d("assets/audio/water_skim.wav", 0.85, 1.0)
    log.info("lake-mead-airship: piloting Pirate Hover-Skiff across Lake Mead!")
end

-- ---------------------------------------------------------------------------
-- Action 2: [F] Captain Mojave Sky-Barge Airship & [B] Broadside Cannon Barrage
-- ---------------------------------------------------------------------------

local function fire_broadside_barrage()
    if not fleet_spawned then spawn_lake_mead_fleet() end
    if barge_veh == nil then return end

    if skiff_mounted and skiff_veh ~= nil then
        vehicles.set_controls(skiff_veh, { throttle = 0.0, steer = 0.0 })
        vehicles.dismount_actor(skiff_veh, PLAYER)
        skiff_mounted = false
        skiff_demo_skim = false
    end
    if not barge_mounted then
        vehicles.mount_actor(barge_veh, 0, PLAYER)
        barge_mounted = true
    end

    clear_broadside_vfx()
    broadside_active = true
    broadside_timer = 0.0
    broadside_fired_count = broadside_fired_count + 1
    trunk_loot_count = trunk_loot_count + 4

    local st = vehicles.get_vehicle_state(barge_veh)
    if st == nil then return end

    -- Twin broadside cannon muzzle origins on port side facing the floating salvage buoy
    local m1 = rotate_vec(st.rot, -138.0, 80.0, -38.0)
    local m2 = rotate_vec(st.rot, -138.0, -40.0, -38.0)
    local p1 = { x = st.pos.x + m1.x, y = st.pos.y + m1.y, z = st.pos.z + m1.z }
    local p2 = { x = st.pos.x + m2.x, y = st.pos.y + m2.y, z = st.pos.z + m2.z }

    -- Aim straight at the Lake Mead floating salvage buoy target!
    local tgt1 = { x = buoy_pos.x - 18.0, y = buoy_pos.y + 12.0, z = buoy_pos.z + 28.0 }
    local tgt2 = { x = buoy_pos.x + 22.0, y = buoy_pos.y - 16.0, z = buoy_pos.z + 18.0 }

    -- Spawn real 0.2 blazing cannonball projectiles
    for _, pair in ipairs({ { p1, tgt1 }, { p2, tgt2 } }) do
        local orig, tgt = pair[1], pair[2]
        local dx, dy, dz = tgt.x - orig.x, tgt.y - orig.y, tgt.z - orig.z
        local dlen = math.max(1.0, math.sqrt(dx * dx + dy * dy + dz * dz))
        combat.spawn_projectile({
            visual = "assets/pirate_buoy.glb",
            origin = orig,
            direction = { x = dx / dlen, y = dy / dlen, z = dz / dlen },
            speed = 1100.0,
            gravity_scale = 0.15,
            damage = 85.0,
            shooter = PLAYER,
            impact_radius = 96.0,
            impact_color = { r = 1.0, g = 0.52, b = 0.08, a = 1.0 },
            lifetime_secs = 2.0,
        })
    end

    -- Blazing golden-orange broadside cannonball tracer arcs down onto Lake Mead
    cannon_trail_a = vfx.set_rope(cannon_trail_a, {
        start = p1, ["end"] = tgt1,
        width = 16.0, color = { r = 1.0, g = 0.58, b = 0.10 }, alpha = 0.85,
        sag = -24.0, segments = 12, emissive = true,
    })
    cannon_trail_b = vfx.set_rope(cannon_trail_b, {
        start = p2, ["end"] = tgt2,
        width = 16.0, color = { r = 1.0, g = 0.68, b = 0.16 }, alpha = 0.85,
        sag = -18.0, segments = 12, emissive = true,
    })

    -- Muzzle blast light at the Sky-Barge gun deck
    muzzle_flash_light = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = p1 },
        color = { r = 1.0, g = 0.65, b = 0.18 },
        intensity = 1400.0,
        radius = 850.0,
        casts_shadows = false,
    })

    -- Huge fiery water-plume explosion at the Lake Mead buoy target!
    cannon_boom_fire = vfx.spawn_particle_emitter({
        anchor = { world = { x = buoy_pos.x, y = buoy_pos.y, z = WATER_Z + 38.0 } },
        rate = 180.0,
        lifetime = 0.85,
        size_start = 48.0,
        size_end = 155.0,
        velocity = { x = 0.0, y = 0.0, z = 175.0 },
        spread_angle = 1.25,
        gravity = 22.0,
        color_start = { r = 1.0, g = 0.92, b = 0.30 },
        color_end = { r = 1.0, g = 0.22, b = 0.02 },
        alpha = 0.98,
        additive = true,
        emit_radius = 65.0,
        burst_count = 95,
    })
    cannon_boom_splash = vfx.spawn_particle_emitter({
        anchor = { world = { x = buoy_pos.x, y = buoy_pos.y, z = WATER_Z + 12.0 } },
        rate = 120.0,
        lifetime = 1.10,
        size_start = 32.0,
        size_end = 115.0,
        velocity = { x = 0.0, y = 0.0, z = 230.0 },
        spread_angle = 0.95,
        gravity = -90.0,
        color_start = { r = 0.85, g = 0.96, b = 1.0 },
        color_end = { r = 0.55, g = 0.82, b = 0.96 },
        alpha = 0.82,
        additive = true,
        emit_radius = 75.0,
        burst_count = 75,
    })
    cannon_boom_light = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = buoy_pos.x, y = buoy_pos.y, z = WATER_Z + 55.0 } },
        color = { r = 1.0, g = 0.58, b = 0.12 },
        intensity = 2400.0,
        radius = 1400.0,
        casts_shadows = false,
        flicker_amplitude = 0.22,
        flicker_hz = 14.0,
    })

    audio.play_sound_2d("assets/audio/cannon_broadside.wav", 1.0, 1.0)
    show_banner(
        "BROADSIDE CANNON BARRAGE - DIRECT HIT!",
        string.format("SALVAGE BUOY OBLITERATED  |  CARGO TRUNK LOOT: %d CRATES", trunk_loot_count),
        { r = 1.0, g = 0.52, b = 0.12, a = 0.98 }
    )
    log.info("lake-mead-airship: BROADSIDE CANNON BARRAGE fired from Mojave Sky-Barge onto Lake Mead!")
end

-- ---------------------------------------------------------------------------
-- Per-Tick Update Loop
-- ---------------------------------------------------------------------------

local function tick_fleet(dt)
    sim_time = sim_time + dt
    tick_n = tick_n + 1
    rotor_angle = rotor_angle + dt * 16.0
    fan_angle = fan_angle + dt * 24.0
    if broadside_active then
        broadside_timer = broadside_timer + dt
    end

    local phase = tick_n % 4

    -- 1. Update Pirate Hover-Skiff Gunboat (HoverBoat)
    if skiff_veh ~= nil and (skiff_mounted or (not barge_mounted and phase == 0)) then
        local st = vehicles.get_vehicle_state(skiff_veh)
        if st ~= nil then
            -- Spin twin rear ducted propulsion fans
            if phase == 0 or phase == 2 then
                vehicles.set_part_transform(skiff_veh, "fan_l", { x = 0, y = 0, z = 0 }, quat_axis_angle(0.0, 1.0, 0.0, fan_angle), { x = 1, y = 1, z = 1 })
                vehicles.set_part_transform(skiff_veh, "fan_r", { x = 0, y = 0, z = 0 }, quat_axis_angle(0.0, 1.0, 0.0, -fan_angle), { x = 1, y = 1, z = 1 })
            end

            if skiff_mounted then
                local throttle = skiff_demo_skim and 0.95 or (input.axis("move-y") or 0.0)
                local steer = skiff_demo_skim and -0.06 or (input.axis("move-x") or 0.0)
                vehicles.set_controls(skiff_veh, { throttle = throttle, steer = steer })

                -- Dynamic low water-skimming chase camera showing shimmering Lake Mead, wake spray, and Sky-Barge ahead!
                local back = rotate_vec(st.rot, -65.0, -420.0, 125.0)
                local aim = rotate_vec(st.rot, 20.0, 260.0, 38.0)
                camera.set_layer(
                    { name = LAYER_CAM, priority = 55, weight = 1.0, mode = "override" },
                    {
                        override_pos = { x = st.pos.x + back.x, y = st.pos.y + back.y, z = math.max(WATER_Z + 65.0, st.pos.z + back.z) },
                        look_at = { x = st.pos.x + aim.x, y = st.pos.y + aim.y, z = st.pos.z + aim.z },
                        fov_offset = math.min(14.0, st.speed_kmh * 0.25),
                    }
                )

                if phase == 1 then
                    local knots = math.max(12.0, st.speed_kmh * 0.54)
                    update_hud(
                        "LAKE SKIFF GUNBOAT  [HOVER-SKIM ACTIVE]",
                        string.format("SPEED: %d KNOTS  |  SURFACE: LAKE MEAD  |  SKIRT: 100%%", math.floor(knots + 0.5)),
                        math.min(1.0, knots / 42.0),
                        { r = 0.16, g = 0.88, b = 1.0, a = 0.96 },
                        "[W/A/S/D] Skim Lake Mead  [F] Captain Sky-Barge  [B] Broadside  [G] Dismount",
                        { r = 0.24, g = 0.92, b = 1.0, a = 0.98 }
                    )
                end
            end

            -- Update glowing blue hover-skirt light & twin white wake spray emitters (staggered for low Wasm fuel)
            if phase == 3 then
                if skiff_glow ~= nil then
                    vfx.update_light(skiff_glow, {
                        kind = "point",
                        anchor = { world = { x = st.pos.x, y = st.pos.y, z = st.pos.z - 8.0 } },
                        color = { r = 0.18, g = 0.86, b = 1.0 },
                        intensity = skiff_mounted and 520.0 or 320.0,
                        radius = 440.0,
                        casts_shadows = false,
                    })
                end
                local rear_l = rotate_vec(st.rot, -62.0, -135.0, -14.0)
                local rear_r = rotate_vec(st.rot, 62.0, -135.0, -14.0)
                local back_v = rotate_vec(st.rot, 0.0, -180.0, 58.0)
                local wake_rate = skiff_mounted and 95.0 or 26.0
                if skiff_wake_l ~= nil then
                    vfx.update_particle_emitter(skiff_wake_l, {
                        anchor = { world = { x = st.pos.x + rear_l.x, y = st.pos.y + rear_l.y, z = WATER_Z + 8.0 } },
                        rate = wake_rate, lifetime = 0.85, size_start = 16.0, size_end = 56.0,
                        velocity = back_v, spread_angle = 0.55, gravity = -55.0,
                        color_start = { r = 0.92, g = 0.98, b = 1.0 }, color_end = { r = 0.56, g = 0.84, b = 0.98 },
                        alpha = 0.82, additive = true, emit_radius = 20.0,
                    })
                end
                if skiff_wake_r ~= nil then
                    vfx.update_particle_emitter(skiff_wake_r, {
                        anchor = { world = { x = st.pos.x + rear_r.x, y = st.pos.y + rear_r.y, z = WATER_Z + 8.0 } },
                        rate = wake_rate, lifetime = 0.85, size_start = 16.0, size_end = 56.0,
                        velocity = back_v, spread_angle = 0.55, gravity = -55.0,
                        color_start = { r = 0.92, g = 0.98, b = 1.0 }, color_end = { r = 0.56, g = 0.84, b = 0.98 },
                        alpha = 0.82, additive = true, emit_radius = 20.0,
                    })
                end
            end
        end
    end

    -- 2. Update Mojave Sky-Barge Airship (VtolAircraft + 4 Spinning Rotors)
    if barge_veh ~= nil and (barge_mounted or phase == 1 or phase == 2) then
        local st = vehicles.get_vehicle_state(barge_veh)
        if st ~= nil then
            -- Spin all 4 separately named rotor nodes via set_part_transform (2 per tick staggered)!
            if phase == 1 then
                vehicles.set_part_transform(barge_veh, "rotor_fl", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(0.0, 0.0, 1.0, -rotor_angle), { x = 1.0, y = 1.0, z = 1.0 })
                vehicles.set_part_transform(barge_veh, "rotor_fr", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(0.0, 0.0, 1.0, rotor_angle), { x = 1.0, y = 1.0, z = 1.0 })
            elseif phase == 2 then
                vehicles.set_part_transform(barge_veh, "rotor_rl", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(0.0, 0.0, 1.0, -rotor_angle), { x = 1.0, y = 1.0, z = 1.0 })
                vehicles.set_part_transform(barge_veh, "rotor_rr", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(0.0, 0.0, 1.0, rotor_angle), { x = 1.0, y = 1.0, z = 1.0 })
            end

            -- Rock-steady altitude hold over Lake Mead (plus pilot controls when mounted)
            if barge_mounted or phase == 1 then
                local target_z = WATER_Z + 520.0 + math.sin(sim_time * 0.9) * 14.0
                local lift_cmd = math.max(-0.35, math.min(0.35, (target_z - st.pos.z) * 0.008))
                local throttle = 0.0
                local steer = 0.0
                if barge_mounted and not broadside_active then
                    throttle = input.axis("move-y") or 0.0
                    steer = input.axis("move-x") or 0.0
                    if input.is_pressed("airship.climb") then lift_cmd = 0.55 end
                    if input.is_pressed("airship.descend") then lift_cmd = -0.45 end
                end
                vehicles.set_controls(barge_veh, { throttle = throttle, steer = steer, lift = lift_cmd })
            end

            if barge_mounted then
                -- Dramatic cinematic Airship Broadside chase camera framing the massive Sky-Barge,
                -- spinning rotors, blazing cannonball arcs, AND the fiery Lake Mead explosion below!
                local cam_off = rotate_vec(st.rot, -620.0, -820.0, 260.0)
                local look_pt = broadside_active
                    and { x = (st.pos.x + buoy_pos.x) * 0.5, y = (st.pos.y + buoy_pos.y) * 0.5, z = (st.pos.z + WATER_Z + 40.0) * 0.5 }
                    or { x = st.pos.x, y = st.pos.y, z = st.pos.z + 40.0 }
                camera.set_layer(
                    { name = LAYER_CAM, priority = 55, weight = 1.0, mode = "override" },
                    {
                        override_pos = { x = st.pos.x + cam_off.x, y = st.pos.y + cam_off.y, z = st.pos.z + cam_off.z },
                        look_at = look_pt,
                        fov_offset = 12.0,
                        trauma_shake = broadside_active and math.max(0.0, 0.25 - broadside_timer * 0.15) or 0.0,
                    }
                )

                if phase == 3 then
                    local alt_m = math.max(1.0, (st.pos.z - WATER_Z) / 70.0)
                    local knots = math.max(8.0, st.speed_kmh * 0.54)
                    local bs_txt = broadside_active and "BROADSIDE: FIRING!" or "BROADSIDE: READY"
                    update_hud(
                        "MOJAVE SKY-BARGE AIRSHIP  [CAPTAIN]",
                        string.format("%d KNOTS  |  ALT %d m  |  %s  |  TRUNK: %d", math.floor(knots + 0.5), math.floor(alt_m + 0.5), bs_txt, trunk_loot_count),
                        broadside_active and 1.0 or 0.72,
                        broadside_active and { r = 1.0, g = 0.45, b = 0.10, a = 0.98 } or { r = 0.96, g = 0.74, b = 0.22, a = 0.96 },
                        "[W/A/S/D] Steer  [Space/C] Alt  [B] Broadside  [K] Cargo Trunk  [G] Hover-Skiff",
                        { r = 1.0, g = 0.76, b = 0.22, a = 0.98 }
                    )
                end
            end

            if not barge_mounted and phase == 3 and barge_deck_light ~= nil then
                vfx.update_light(barge_deck_light, {
                    kind = "point",
                    anchor = { world = { x = st.pos.x, y = st.pos.y, z = st.pos.z - 40.0 } },
                    color = { r = 1.0, g = 0.78, b = 0.34 },
                    intensity = 650.0,
                    radius = 820.0,
                    casts_shadows = false,
                })
            end
        end
    end
end

-- ---------------------------------------------------------------------------
-- Lifecycle & Events
-- ---------------------------------------------------------------------------

function on_init()
    -- 1. Define Pirate Hover-Skiff Gunboat (HoverBoat)
    assert(vehicles.define_vehicle({
        vehicle_key = "lake-skiff",
        name = "Lake Mead Pirate Hover-Skiff",
        asset = "assets/lake_skiff.glb",
        drive_kind = "hover-boat",
        mass = 820.0,
        half_extents = { x = 68.0, y = 140.0, z = 18.0 },
        com_offset = { x = 0.0, y = 0.0, z = -6.0 },
        wheels = {},
        seats = {
            { role = "driver", local_pos = { x = 0.0, y = -12.0, z = 28.0 }, exit_offset = { x = -110.0, y = 0.0, z = 36.0 } },
        },
        trunk_capacity = 200.0,
        tuning = {
            engine_force = 26000.0,
            brake_force = 18000.0,
            max_speed_units = 1300.0,
            hover_height = 24.0,
            buoyancy_strength = 2.4,
            vtol_torque = 4800.0,
            linear_drag = 0.22,
            angular_drag = 2.2,
        },
    }))

    -- 2. Define Massive Mojave Sky-Barge Airship (VtolAircraft)
    assert(vehicles.define_vehicle({
        vehicle_key = "mojave-sky-barge",
        name = "Mojave Sky-Barge Airship",
        asset = "assets/sky_barge.glb",
        drive_kind = "vtol-aircraft",
        mass = 2400.0,
        half_extents = { x = 180.0, y = 420.0, z = 140.0 },
        com_offset = { x = 0.0, y = 0.0, z = 0.0 },
        wheels = {},
        seats = {
            { role = "driver", local_pos = { x = 0.0, y = 180.0, z = -18.0 }, exit_offset = { x = 0.0, y = -280.0, z = -32.0 } },
        },
        trunk_capacity = 800.0,
        tuning = {
            engine_force = 32000.0,
            max_speed_units = 950.0,
            vtol_lift_force = 2400.0 * 9.81 * 2.0,
            vtol_torque = 12000.0,
            linear_drag = 0.45,
            angular_drag = 2.6,
        },
    }))

    -- 3. Define Zero-ESP Crew Mate: Quartermaster Vance
    local tpl = forms.by_editor_id("GSSunnySmiles") or 0x00104E83
    vance_npc_base = assert(content.define_npc({
        key = "airship_quartermaster_vance",
        clone_from = tpl,
        name = "Quartermaster Vance",
        female = false,
        level = 18,
        health = 240.0,
        factions = {},
        inventory = {},
    }))

    input.register_action("airship.skiff", "KeyG")
    input.register_action("airship.barge", "KeyF")
    input.register_action("airship.broadside", "KeyB")
    input.register_action("airship.trunk", "KeyK")
    input.register_action("airship.climb", "Space")
    input.register_action("airship.descend", "KeyC")

    events_v02.subscribe("movement-tick")
    events_v02.subscribe("input-action")

    fn_setup = script.register_function("Airship_Setup", {}, "int")
    fn_skiff_skim = script.register_function("Airship_SkiffSkim", {}, "int")
    fn_broadside = script.register_function("Airship_Broadside", {}, "int")
    fn_trunk = script.register_function("Airship_Trunk", {}, "int")

    log.info("lake-mead-airship: initialized ([G] Hover-Skiff, [F] Sky-Barge, [B] Broadside, [K] Trunk)")
end

function on_call(id, _args, _ctx)
    if id == fn_setup then
        spawn_lake_mead_fleet()
        return 1
    elseif id == fn_skiff_skim then
        start_skiff_skim(true)
        return 1
    elseif id == fn_broadside then
        fire_broadside_barrage()
        return 1
    elseif id == fn_trunk then
        if barge_veh ~= nil then vehicles.open_vehicle_trunk(barge_veh) end
        return 1
    end
    return 0
end

function on_event_v02(kind, data)
    if kind == "movement-tick" then
        local dt = (data and type(data.dt) == "number" and data.dt > 0.0) and math.min(data.dt, 0.05) or (1.0 / 60.0)
        tick_fleet(dt)
    elseif kind == "input-action" and data and data.pressed then
        if data.name == "airship.skiff" then
            if skiff_mounted then
                vehicles.set_controls(skiff_veh, { throttle = 0.0, steer = 0.0 })
                vehicles.dismount_actor(skiff_veh, PLAYER)
                skiff_mounted = false
                skiff_demo_skim = false
                camera.clear_layer(LAYER_CAM)
            else
                start_skiff_skim(false)
            end
        elseif data.name == "airship.barge" then
            if barge_mounted then
                vehicles.dismount_actor(barge_veh, PLAYER)
                barge_mounted = false
                broadside_active = false
                camera.clear_layer(LAYER_CAM)
            else
                if not fleet_spawned then spawn_lake_mead_fleet() end
                if skiff_mounted and skiff_veh ~= nil then
                    vehicles.dismount_actor(skiff_veh, PLAYER)
                    skiff_mounted = false
                end
                if barge_veh ~= nil then
                    vehicles.mount_actor(barge_veh, 0, PLAYER)
                    barge_mounted = true
                    audio.play_sound_2d("assets/audio/airship_horns.wav", 0.82, 1.0)
                end
            end
        elseif data.name == "airship.broadside" then
            fire_broadside_barrage()
        elseif data.name == "airship.trunk" then
            if barge_veh ~= nil then
                vehicles.open_vehicle_trunk(barge_veh)
            end
        end
    end
end

function on_dialogue_choice(ev)
    if ev and ev.choice_id == "status" then
        ui.show_message("Quartermaster Vance: All 4 Sky-Barge rotors nominal, 6 broadside cannons loaded, and " .. tostring(trunk_loot_count) .. " salvage crates secured!")
        return { text = "All 4 Sky-Barge rotors nominal, 6 broadside cannons loaded, and " .. tostring(trunk_loot_count) .. " salvage crates secured in the cargo trunk!", choices = { { id = "dismiss", text = "Carry on, Quartermaster.", goodbye = true } } }
    end
    return nil
end

function on_shutdown()
    camera.clear_layer(LAYER_CAM)
    clear_broadside_vfx()
    release_group(hud)
    release_group(banner)
    log.info("lake-mead-airship: clean shutdown complete")
end
