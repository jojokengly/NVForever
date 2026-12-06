-- Zero-ESP Just Cause / ODM Gear + Wingsuit + Explosive Tether (Code Mods 0.2 / Luau)
-- Features:
--   [G] Dual ODM Grapple Sling: twin glowing steel grapple cables + hip-gas steam bursts + tether physics
--   [F] Wingsuit Glide: deployed crimson/graphite wingsuit frame + glide lift + wind streaks + telemetry HUD
--   [T] Explosive Tether / [R] Reel-In & Detonate: tethers a hazard-red fuel barrel onto the hovering
--       Raider Patrol Drone, reels it violently into the hull, and detonates for CHAOS +500!
--   Feather-fall protection via combat.on_pre_damage + fall-damage hook.
--   100% clean teardown on `codemod reload just-cause-odm`.

local PLAYER = 0x00000014

-- Goodsprings showcase clearing (facing ~35 deg toward Prospector Saloon & Water Tower)
local BASE_X, BASE_Y, FALLBACK_Z = -68250.0, 5020.0, 8560.0
local FX, FY = 0.574, 0.819
local RX, RY = 0.819, -0.574

-- Layers
local LAYER_CAM = "odm-cam"
local LAYER_GRAV = "odm-grav"
local LAYER_AIR = "odm-air"
local LAYER_DRAG = "odm-drag"
local LAYER_POST = "odm-post"

-- Console function IDs
local fn_setup = nil
local fn_dual_sling = nil
local fn_wingsuit = nil
local fn_tether_boom = nil

-- World entities & state
local arena_spawned = false
local sim_time = 0.0
local rotor_angle = 0.0
local chaos_score = 0

local drone_veh = nil
local drone_pos = { x = BASE_X + FX * 520.0 + RX * 40.0, y = BASE_Y + FY * 520.0 + RY * 40.0, z = FALLBACK_Z + 380.0 }
local drone_destroyed = false
local drone_glow = nil

local barrel_mesh = nil
local barrel_pos = { x = BASE_X + FX * 290.0 - RX * 95.0, y = BASE_Y + FY * 290.0 - RY * 95.0, z = FALLBACK_Z + 12.0 }
local barrel_alive = true

local wingsuit_mesh = nil

-- Mode state: "idle" | "odm_sling" | "wingsuit" | "tether_reel" | "tether_boom"
local mode = "idle"
local mode_timer = 0.0

-- Dual ODM Grapple state
local tether_handle = nil
local cable_l_core = nil
local cable_l_glow = nil
local cable_r_core = nil
local cable_r_glow = nil
local gas_emitter_l = nil
local gas_emitter_r = nil
local odm_anchor_l = nil
local odm_anchor_r = nil
local sling_origin = nil

-- Wingsuit state
local wind_emitter_l = nil
local wind_emitter_r = nil
local wing_pos = nil

-- Explosive Tether state
local exp_tether_core = nil
local exp_tether_glow = nil
local exp_spark_emitter = nil
local boom_fire_emitter = nil
local boom_smoke_emitter = nil
local boom_light = nil
local boom_center = nil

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

local function quat_mul(a, b)
    return {
        x = a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        y = a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        z = a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        w = a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    }
end

local function ground_at(x, y)
    local h = spatial.sample_terrain_height(x, y)
    if h ~= nil then return h end
    return FALLBACK_Z
end

local function release_one(h)
    if h ~= nil then
        mod_scope.release_handle(h)
    end
    return nil
end

local function release_group(tbl)
    for k, h in pairs(tbl) do
        if h ~= nil then mod_scope.release_handle(h) end
        tbl[k] = nil
    end
end

local function player_pose()
    local ok_x, px = pcall(script.call, "GetPos", PLAYER, { "X" })
    local ok_y, py = pcall(script.call, "GetPos", PLAYER, { "Y" })
    local ok_z, pz = pcall(script.call, "GetPos", PLAYER, { "Z" })
    local ok_a, deg = pcall(script.call, "GetAngle", PLAYER, { "Z" })
    return
        (ok_x and type(px) == "number") and px or BASE_X,
        (ok_y and type(py) == "number") and py or BASE_Y,
        (ok_z and type(pz) == "number") and pz or FALLBACK_Z,
        (ok_a and type(deg) == "number") and deg or 35.0
end

local function clear_active_vfx()
    if tether_handle ~= nil then
        physics.detach_tether(tether_handle)
        tether_handle = nil
    end
    cable_l_core = release_one(cable_l_core)
    cable_l_glow = release_one(cable_l_glow)
    cable_r_core = release_one(cable_r_core)
    cable_r_glow = release_one(cable_r_glow)
    gas_emitter_l = release_one(gas_emitter_l)
    gas_emitter_r = release_one(gas_emitter_r)
    wind_emitter_l = release_one(wind_emitter_l)
    wind_emitter_r = release_one(wind_emitter_r)
    exp_tether_core = release_one(exp_tether_core)
    exp_tether_glow = release_one(exp_tether_glow)
    exp_spark_emitter = release_one(exp_spark_emitter)
    boom_fire_emitter = release_one(boom_fire_emitter)
    boom_smoke_emitter = release_one(boom_smoke_emitter)
    boom_light = release_one(boom_light)
    camera.clear_layer(LAYER_CAM)
    mod_scope.clear_layer(LAYER_GRAV)
    mod_scope.clear_layer(LAYER_AIR)
    mod_scope.clear_layer(LAYER_DRAG)
    vfx.clear_post_process_layer(LAYER_POST)
end

-- ---------------------------------------------------------------------------
-- 2D Tactical ODM / Wingsuit / Chaos HUD
-- ---------------------------------------------------------------------------

local function show_chaos_banner(title_txt, sub_txt)
    release_group(banner)
    banner.bg = hud_overlay.draw_rect({
        x = 0.21, y = 0.018, w = 0.58, h = 0.105,
        fill = { r = 0.10, g = 0.04, b = 0.04, a = 0.90 },
        border_color = { r = 1.0, g = 0.42, b = 0.10, a = 0.98 },
        border_width = 2.6, z_order = 28,
    })
    banner.title = hud_overlay.draw_text({
        x = 0.23, y = 0.030, text = title_txt,
        font_size = 20.5, color = { r = 1.0, g = 0.84, b = 0.22, a = 1.0 },
        shadow = true, z_order = 30,
    })
    banner.sub = hud_overlay.draw_text({
        x = 0.23, y = 0.076, text = sub_txt,
        font_size = 13.8, color = { r = 1.0, g = 0.94, b = 0.88, a = 1.0 },
        shadow = true, z_order = 30,
    })
end

local function update_hud(title_txt, stats_txt, bar_val, bar_col, hint_txt, accent_col)
    if hud.bg == nil then
        hud.bg = hud_overlay.draw_rect({
            x = 0.03, y = 0.65, w = 0.46, h = 0.175,
            fill = { r = 0.05, g = 0.06, b = 0.09, a = 0.88 },
            border_color = accent_col,
            border_width = 2.2, z_order = 12,
        })
        hud.title = hud_overlay.draw_text({
            x = 0.045, y = 0.665, text = title_txt,
            font_size = 17.5, color = accent_col,
            shadow = true, z_order = 14,
        })
        hud.stats = hud_overlay.draw_text({
            x = 0.045, y = 0.706, text = stats_txt,
            font_size = 16.5, color = { r = 0.98, g = 0.98, b = 0.98, a = 1.0 },
            shadow = true, z_order = 14,
        })
        hud.bar = hud_overlay.draw_bar({
            x = 0.045, y = 0.750, w = 0.425, h = 0.018,
            value = bar_val,
            fill = bar_col,
            bg = { r = 0.16, g = 0.18, b = 0.22, a = 0.88 },
            border_color = accent_col,
            z_order = 14,
        })
        hud.hint = hud_overlay.draw_text({
            x = 0.045, y = 0.780, text = hint_txt,
            font_size = 12.2, color = { r = 0.84, g = 0.90, b = 0.95, a = 0.94 },
            shadow = true, z_order = 14,
        })
    else
        hud_overlay.update_rect(hud.bg, {
            x = 0.03, y = 0.65, w = 0.46, h = 0.175,
            fill = { r = 0.05, g = 0.06, b = 0.09, a = 0.88 },
            border_color = accent_col,
            border_width = 2.2, z_order = 12,
        })
        hud_overlay.update_text(hud.title, {
            x = 0.045, y = 0.665, text = title_txt,
            font_size = 17.5, color = accent_col,
            shadow = true, z_order = 14,
        })
        hud_overlay.update_text(hud.stats, {
            x = 0.045, y = 0.706, text = stats_txt,
            font_size = 16.5, color = { r = 0.98, g = 0.98, b = 0.98, a = 1.0 },
            shadow = true, z_order = 14,
        })
        hud_overlay.update_bar(hud.bar, {
            x = 0.045, y = 0.750, w = 0.425, h = 0.018,
            value = bar_val,
            fill = bar_col,
            bg = { r = 0.16, g = 0.18, b = 0.22, a = 0.88 },
            border_color = accent_col,
            z_order = 14,
        })
        hud_overlay.update_text(hud.hint, {
            x = 0.045, y = 0.780, text = hint_txt,
            font_size = 12.2, color = { r = 0.84, g = 0.90, b = 0.95, a = 0.94 },
            shadow = true, z_order = 14,
        })
    end
end

-- ---------------------------------------------------------------------------
-- Arena Setup: Hovering Raider Drone + Explosive Fuel Drum + Wingsuit Pack
-- ---------------------------------------------------------------------------

local function setup_arena()
    if arena_spawned then return end
    arena_spawned = true
    drone_destroyed = false
    barrel_alive = true

    -- 1. Spawn hovering Raider Patrol Drone (VtolAircraft) over Goodsprings clearing
    local dx = BASE_X + FX * 540.0 + RX * 45.0
    local dy = BASE_Y + FY * 540.0 + RY * 45.0
    local dz = ground_at(dx, dy) + 330.0
    drone_pos = { x = dx, y = dy, z = dz }
    local drot = quat_axis_angle(0.0, 0.0, 1.0, 2.35)
    local dh, derr = vehicles.spawn_vehicle("raider-drone", drone_pos, drot)
    if dh == nil then
        log.warn("just-cause-odm: drone spawn failed: " .. tostring(derr and derr.message))
    else
        drone_veh = dh
        vehicles.set_controls(drone_veh, { throttle = 0.0, steer = 0.0, lift = 0.0 })
    end

    drone_glow = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = dx, y = dy, z = dz - 18.0 } },
        color = { r = 1.0, g = 0.32, b = 0.12 },
        intensity = 380.0,
        radius = 480.0,
        casts_shadows = false,
        flicker_amplitude = 0.14,
        flicker_hz = 12.0,
    })

    -- 2. Spawn bright hazard-red Explosive Fuel Drum on Goodsprings road
    local bx = BASE_X + FX * 285.0 - RX * 85.0
    local by = BASE_Y + FY * 285.0 - RY * 85.0
    local bz = ground_at(bx, by) + 4.0
    barrel_pos = { x = bx, y = by, z = bz }
    barrel_mesh = vfx.spawn_mesh_instance({
        asset = "assets/boom_barrel.glb",
        transform = {
            translation = barrel_pos,
            rotation = quat_axis_angle(0.0, 0.0, 1.0, 0.4),
            scale = 1.25,
        },
        visible = true,
    })

    -- 3. Pre-spawn wingsuit pack mesh (hidden until ODM/Wingsuit flight)
    wingsuit_mesh = vfx.spawn_mesh_instance({
        asset = "assets/wingsuit_pack.glb",
        transform = {
            translation = { x = BASE_X, y = BASE_Y, z = FALLBACK_Z + 120.0 },
            rotation = { x = 0.0, y = 0.0, z = 0.0, w = 1.0 },
            scale = 1.35,
        },
        visible = false,
    })

    update_hud(
        "ODM GEAR & WINGSUIT RIG  [STANDBY]",
        string.format("CHAOS: %d  |  DRONE: ACTIVE  |  FEATHER-FALL: ON", chaos_score),
        0.25,
        { r = 0.28, g = 0.86, b = 1.0, a = 0.95 },
        "[G] Dual ODM Sling  [F] Wingsuit Glide  [T] Tether Barrel  [R] Reel & Detonate",
        { r = 0.32, g = 0.90, b = 1.0, a = 0.96 }
    )
    ui.show_message("ODM Gear & Wingsuit Rig armed! [G] Dual Grapple  [F] Wingsuit  [T/R] Explosive Tether")
    log.info("just-cause-odm: Goodsprings stunt arena ready (Raider Drone + Explosive Barrel)")
end

-- ---------------------------------------------------------------------------
-- Action 1: [G] Dual ODM Grapple Sling
-- ---------------------------------------------------------------------------

local function start_dual_odm_sling()
    if not arena_spawned then setup_arena() end
    clear_active_vfx()
    release_group(banner)
    mode = "odm_sling"
    mode_timer = 0.0

    local px, py, pz, _ = player_pose()
    -- High-energy mid-air launch point looking right across Goodsprings toward Water Tower & Raider Drone
    sling_origin = {
        x = BASE_X + FX * 110.0,
        y = BASE_Y + FY * 110.0,
        z = ground_at(BASE_X + FX * 110.0, BASE_Y + FY * 110.0) + 340.0,
    }
    odm_anchor_l = {
        x = BASE_X + FX * 760.0 - RX * 260.0,
        y = BASE_Y + FY * 760.0 - RY * 260.0,
        z = FALLBACK_Z + 760.0,
    }
    odm_anchor_r = {
        x = drone_pos.x,
        y = drone_pos.y,
        z = drone_pos.z + 18.0,
    }

    -- Attach real 0.2 physics pendulum tether + upward launch impulse
    local mid_anchor = {
        x = (odm_anchor_l.x + odm_anchor_r.x) * 0.5,
        y = (odm_anchor_l.y + odm_anchor_r.y) * 0.5,
        z = (odm_anchor_l.z + odm_anchor_r.z) * 0.5,
    }
    tether_handle = physics.attach_tether(PLAYER, mid_anchor, 420.0, 65.0, 3.0, "pendulum")
    physics.set_air_control({ name = LAYER_AIR, priority = 12, weight = 1.0, mode = "override" }, 2.6)
    physics.add_impulse(PLAYER, { x = RX * 60.0, y = RY * 60.0, z = 220.0 })

    -- Pressurized white ODM hip-gas steam bursts trailing cleanly behind the player
    gas_emitter_l = vfx.spawn_particle_emitter({
        anchor = { world = { x = sling_origin.x - RX * 28.0 - FX * 36.0, y = sling_origin.y - RY * 28.0 - FY * 36.0, z = sling_origin.z - 16.0 } },
        rate = 28.0,
        lifetime = 0.50,
        size_start = 4.5,
        size_end = 13.0,
        velocity = { x = -FX * 260.0 - RX * 32.0, y = -FY * 260.0 - RY * 32.0, z = -35.0 },
        spread_angle = 0.18,
        gravity = 8.0,
        color_start = { r = 0.78, g = 0.94, b = 1.0 },
        color_end = { r = 0.42, g = 0.76, b = 0.96 },
        alpha = 0.42,
        additive = true,
        emit_radius = 4.0,
    })
    gas_emitter_r = vfx.spawn_particle_emitter({
        anchor = { world = { x = sling_origin.x + RX * 28.0 - FX * 36.0, y = sling_origin.y + RY * 28.0 - FY * 36.0, z = sling_origin.z - 16.0 } },
        rate = 28.0,
        lifetime = 0.50,
        size_start = 4.5,
        size_end = 13.0,
        velocity = { x = -FX * 260.0 + RX * 32.0, y = -FY * 260.0 + RY * 32.0, z = -35.0 },
        spread_angle = 0.18,
        gravity = 8.0,
        color_start = { r = 0.78, g = 0.94, b = 1.0 },
        color_end = { r = 0.42, g = 0.76, b = 0.96 },
        alpha = 0.42,
        additive = true,
        emit_radius = 4.0,
    })

    audio.play_sound_2d("assets/audio/grapple_zip.wav", 0.92, 1.04)
    log.info("just-cause-odm: DUAL ODM GRAPPLE SLING engaged!")
end

-- ---------------------------------------------------------------------------
-- Action 2: [F] Wingsuit Glide High Above Goodsprings
-- ---------------------------------------------------------------------------

local function start_wingsuit_glide()
    if not arena_spawned then setup_arena() end
    clear_active_vfx()
    release_group(banner)
    mode = "wingsuit"
    mode_timer = 0.0

    -- Low-gravity + aerodynamic glide lift physics layers
    physics.set_gravity_scale({ name = LAYER_GRAV, priority = 15, weight = 1.0, mode = "override" }, PLAYER, 0.22)
    physics.set_air_drag({ name = LAYER_DRAG, priority = 15, weight = 1.0, mode = "override" }, PLAYER, 0.14, 0.88)
    physics.set_air_control({ name = LAYER_AIR, priority = 15, weight = 1.0, mode = "override" }, 3.0)
    physics.add_impulse(PLAYER, { x = RX * 40.0, y = RY * 40.0, z = 140.0 })

    -- High-altitude glide position soaring right above Prospector Saloon & Goodsprings
    local gx = BASE_X + FX * 20.0
    local gy = BASE_Y + FY * 20.0
    local gz = ground_at(gx, gy) + 1540.0 -- ~22 m above Goodsprings rooftops!
    wing_pos = { x = gx, y = gy, z = gz }

    -- Wingtip wind-streak particle trails
    wind_emitter_l = vfx.spawn_particle_emitter({
        anchor = { world = { x = gx - RX * 115.0, y = gy - RY * 115.0, z = gz } },
        rate = 68.0,
        lifetime = 0.55,
        size_start = 7.0,
        size_end = 18.0,
        velocity = { x = -FX * 420.0, y = -FY * 420.0, z = 18.0 },
        spread_angle = 0.12,
        gravity = 0.0,
        color_start = { r = 0.94, g = 0.98, b = 1.0 },
        color_end = { r = 0.55, g = 0.85, b = 1.0 },
        alpha = 0.78,
        additive = true,
        emit_radius = 4.0,
    })
    wind_emitter_r = vfx.spawn_particle_emitter({
        anchor = { world = { x = gx + RX * 115.0, y = gy + RY * 115.0, z = gz } },
        rate = 68.0,
        lifetime = 0.55,
        size_start = 7.0,
        size_end = 18.0,
        velocity = { x = -FX * 420.0, y = -FY * 420.0, z = 18.0 },
        spread_angle = 0.12,
        gravity = 0.0,
        color_start = { r = 0.94, g = 0.98, b = 1.0 },
        color_end = { r = 0.55, g = 0.85, b = 1.0 },
        alpha = 0.78,
        additive = true,
        emit_radius = 4.0,
    })

    vfx.set_post_process_layer(
        { name = LAYER_POST, priority = 14, weight = 0.45, mode = "override" },
        { radial_blur_intensity = 0.08, saturation = 1.10 }
    )
    audio.play_sound_2d("assets/audio/wind_glide.wav", 0.85, 1.0)
    log.info("just-cause-odm: WINGSUIT GLIDE deployed above Goodsprings!")
end

-- ---------------------------------------------------------------------------
-- Action 3: [T] Explosive Tether & [R] Reel-In Detonation
-- ---------------------------------------------------------------------------

local function trigger_explosive_tether_boom()
    if not arena_spawned then setup_arena() end
    clear_active_vfx()
    release_group(banner)
    mode = "tether_reel"
    mode_timer = 0.0
    barrel_alive = true
    drone_destroyed = false

    -- Place barrel cleanly in view below the hovering Raider Drone so the glowing tether
    -- visibly yanks the explosive fuel drum straight up into the drone hull!
    local bx = BASE_X + FX * 320.0 - RX * 95.0
    local by = BASE_Y + FY * 320.0 - RY * 95.0
    local bz = ground_at(bx, by) + 18.0
    barrel_pos = { x = bx, y = by, z = bz }
    if barrel_mesh ~= nil then
        vfx.update_mesh_instance(barrel_mesh, {
            translation = barrel_pos,
            rotation = quat_axis_angle(0.0, 0.0, 1.0, 0.4),
            scale = 1.30,
        }, true)
    end
    if wingsuit_mesh ~= nil then
        vfx.update_mesh_instance(wingsuit_mesh, {
            translation = { x = BASE_X, y = BASE_Y, z = FALLBACK_Z + 120.0 },
            rotation = { x = 0.0, y = 0.0, z = 0.0, w = 1.0 },
            scale = 1.35,
        }, false)
    end

    exp_spark_emitter = vfx.spawn_particle_emitter({
        anchor = { world = { x = bx, y = by, z = bz + 70.0 } },
        rate = 55.0,
        lifetime = 0.45,
        size_start = 8.0,
        size_end = 2.0,
        velocity = { x = 0.0, y = 0.0, z = 95.0 },
        spread_angle = 0.9,
        gravity = -60.0,
        color_start = { r = 1.0, g = 0.88, b = 0.25 },
        color_end = { r = 1.0, g = 0.30, b = 0.04 },
        alpha = 0.95,
        additive = true,
        emit_radius = 12.0,
    })

    audio.play_sound_2d("assets/audio/grapple_zip.wav", 0.90, 0.82)
    log.info("just-cause-odm: EXPLOSIVE TETHER locked (boom_barrel -> raider_skiff_drone), reeling in!")
end

local function detonate_tethered_barrel()
    mode = "tether_boom"
    mode_timer = 0.0
    barrel_alive = false
    drone_destroyed = true
    chaos_score = chaos_score + 500

    boom_center = {
        x = drone_pos.x - FX * 20.0,
        y = drone_pos.y - FY * 20.0,
        z = drone_pos.z - 8.0,
    }

    -- Keep the glowing tether stretched right into the fireball for dramatic visual clarity
    if barrel_mesh ~= nil then
        vfx.update_mesh_instance(barrel_mesh, {
            translation = { x = boom_center.x - RX * 36.0, y = boom_center.y - RY * 36.0, z = boom_center.z - 42.0 },
            rotation = quat_axis_angle(0.4, 0.8, 0.2, 1.15),
            scale = 1.30,
        }, true)
    end

    -- Massive fiery fireball + shockwave sparks + radial physics impulse!
    boom_fire_emitter = vfx.spawn_particle_emitter({
        anchor = { world = boom_center },
        rate = 160.0,
        lifetime = 0.72,
        size_start = 48.0,
        size_end = 135.0,
        velocity = { x = 0.0, y = 0.0, z = 110.0 },
        spread_angle = 1.55,
        gravity = 32.0,
        color_start = { r = 1.0, g = 0.94, b = 0.35 },
        color_end = { r = 1.0, g = 0.22, b = 0.02 },
        alpha = 0.98,
        additive = true,
        emit_radius = 52.0,
        burst_count = 90,
    })
    boom_smoke_emitter = vfx.spawn_particle_emitter({
        anchor = { world = { x = boom_center.x, y = boom_center.y, z = boom_center.z + 25.0 } },
        rate = 85.0,
        lifetime = 1.15,
        size_start = 34.0,
        size_end = 120.0,
        velocity = { x = 0.0, y = 0.0, z = 160.0 },
        spread_angle = 1.3,
        gravity = 22.0,
        color_start = { r = 1.0, g = 0.56, b = 0.12 },
        color_end = { r = 0.22, g = 0.18, b = 0.16 },
        alpha = 0.88,
        additive = true,
        emit_radius = 65.0,
        burst_count = 60,
    })
    boom_light = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = boom_center },
        color = { r = 1.0, g = 0.62, b = 0.14 },
        intensity = 2200.0,
        radius = 1200.0,
        casts_shadows = false,
        flicker_amplitude = 0.22,
        flicker_hz = 16.0,
    })

    physics.apply_radial_impulse(boom_center, 650.0, 950.0, "linear", 320.0, false)
    if drone_veh ~= nil then
        vehicles.apply_force(drone_veh, { x = RX * 4500.0, y = RY * 4500.0, z = 4200.0 }, { x = 0.0, y = 0.0, z = 0.0 })
        vehicles.apply_torque(drone_veh, { x = 3500.0, y = 2500.0, z = 5000.0 })
    end

    audio.play_sound_2d("assets/audio/barrel_boom.wav", 1.0, 1.0)
    show_chaos_banner(
        "CHAOS +500 - TETHER DETONATION!",
        "RAIDER PATROL DRONE DESTROYED  |  EXPLOSIVE BARREL WINCH IMPACT"
    )
    update_hud(
        "EXPLOSIVE TETHER  [DETONATED!]",
        string.format("CHAOS SCORE: %d  |  TARGET: RAIDER DRONE DOWN", chaos_score),
        1.0,
        { r = 1.0, g = 0.42, b = 0.08, a = 0.98 },
        "[G] Dual ODM Sling  [F] Wingsuit Glide  [T] Reset & Tether Again",
        { r = 1.0, g = 0.62, b = 0.14, a = 0.98 }
    )
    log.info("just-cause-odm: BOOM! CHAOS +500 — Explosive Tether Detonation!")
end

-- ---------------------------------------------------------------------------
-- Per-Tick Update Loop
-- ---------------------------------------------------------------------------

local function tick_sim(dt)
    sim_time = sim_time + dt
    mode_timer = mode_timer + dt
    rotor_angle = rotor_angle + dt * 20.0

    -- Spin Raider Drone's 4 articulated rotor blades & hover smoothly
    if drone_veh ~= nil then
        local st = vehicles.get_vehicle_state(drone_veh)
        if st ~= nil then
            drone_pos = st.pos
            local rotors = { "rotor_fl", "rotor_fr", "rotor_rl", "rotor_rr" }
            for i = 1, 4 do
                local dir = (i % 2 == 0) and 1.0 or -1.0
                vehicles.set_part_transform(
                    drone_veh,
                    rotors[i],
                    { x = 0.0, y = 0.0, z = 0.0 },
                    quat_axis_angle(0.0, 0.0, 1.0, rotor_angle * dir),
                    { x = 1.0, y = 1.0, z = 1.0 }
                )
            end
            if not drone_destroyed then
                -- Gentle altitude-hold patrol hover
                local target_z = ground_at(st.pos.x, st.pos.y) + 330.0 + math.sin(sim_time * 1.8) * 16.0
                local lift_cmd = math.max(-0.4, math.min(0.4, (target_z - st.pos.z) * 0.012))
                vehicles.set_controls(drone_veh, { throttle = 0.0, steer = 0.12, lift = lift_cmd })
            end
            if drone_glow ~= nil then
                vfx.update_light(drone_glow, {
                    kind = "point",
                    anchor = { world = { x = st.pos.x, y = st.pos.y, z = st.pos.z - 18.0 } },
                    color = { r = 1.0, g = 0.32, b = 0.12 },
                    intensity = 380.0,
                    radius = 480.0,
                    casts_shadows = false,
                })
            end
        end
    end

    if mode == "odm_sling" and sling_origin ~= nil and odm_anchor_l ~= nil and odm_anchor_r ~= nil then
        -- Advance dynamic sling position along the dual-cable trajectory toward Goodsprings
        local t = math.min(1.0, mode_timer * 0.38)
        local cur = {
            x = sling_origin.x + FX * (t * 210.0),
            y = sling_origin.y + FY * (t * 210.0),
            z = sling_origin.z + math.sin(t * math.pi) * 95.0 + t * 80.0,
        }
        -- Left & right hip winch anchor points on the player's ODM harness
        local hip_l = { x = cur.x - RX * 34.0 + FX * 22.0, y = cur.y - RY * 34.0 + FY * 22.0, z = cur.z - 6.0 }
        local hip_r = { x = cur.x + RX * 34.0 + FX * 22.0, y = cur.y + RY * 34.0 + FY * 22.0, z = cur.z - 6.0 }

        -- Twin glowing steel ODM grapple cables (sheath + bright emissive core)
        cable_l_glow = vfx.set_rope(cable_l_glow, {
            start = hip_l, ["end"] = odm_anchor_l,
            width = 9.0, color = { r = 0.38, g = 0.86, b = 1.0 }, alpha = 0.48,
            sag = 4.0, segments = 10, emissive = true,
        })
        cable_l_core = vfx.set_rope(cable_l_core, {
            start = hip_l, ["end"] = odm_anchor_l,
            width = 3.6, color = { r = 2.6, g = 2.8, b = 3.0 }, alpha = 1.0,
            sag = 4.0, segments = 10, emissive = true,
        })
        cable_r_glow = vfx.set_rope(cable_r_glow, {
            start = hip_r, ["end"] = drone_pos,
            width = 9.0, color = { r = 0.38, g = 0.86, b = 1.0 }, alpha = 0.48,
            sag = 4.0, segments = 10, emissive = true,
        })
        cable_r_core = vfx.set_rope(cable_r_core, {
            start = hip_r, ["end"] = drone_pos,
            width = 3.6, color = { r = 2.6, g = 2.8, b = 3.0 }, alpha = 1.0,
            sag = 4.0, segments = 10, emissive = true,
        })

        -- Show ODM harness/wingsuit pack right in front of the dynamic chase camera
        if wingsuit_mesh ~= nil then
            local yaw = math.rad(-35.0)
            local pitch = math.rad(16.0)
            local q = quat_mul(quat_axis_angle(0.0, 0.0, 1.0, yaw), quat_axis_angle(1.0, 0.0, 0.0, pitch))
            vfx.update_mesh_instance(wingsuit_mesh, {
                translation = cur,
                rotation = q,
                scale = 1.05,
            }, true)
        end

        if gas_emitter_l ~= nil then
            vfx.update_particle_emitter(gas_emitter_l, {
                anchor = { world = { x = hip_l.x - FX * 44.0, y = hip_l.y - FY * 44.0, z = hip_l.z - 10.0 } },
                rate = 28.0, lifetime = 0.48, size_start = 4.5, size_end = 13.0,
                velocity = { x = -FX * 260.0 - RX * 28.0, y = -FY * 260.0 - RY * 28.0, z = -30.0 },
                spread_angle = 0.18, gravity = 8.0,
                color_start = { r = 0.78, g = 0.94, b = 1.0 }, color_end = { r = 0.42, g = 0.76, b = 0.96 },
                alpha = 0.42, additive = true, emit_radius = 4.0,
            })
        end
        if gas_emitter_r ~= nil then
            vfx.update_particle_emitter(gas_emitter_r, {
                anchor = { world = { x = hip_r.x - FX * 44.0, y = hip_r.y - FY * 44.0, z = hip_r.z - 10.0 } },
                rate = 28.0, lifetime = 0.48, size_start = 4.5, size_end = 13.0,
                velocity = { x = -FX * 260.0 + RX * 28.0, y = -FY * 260.0 + RY * 28.0, z = -30.0 },
                spread_angle = 0.18, gravity = 8.0,
                color_start = { r = 0.78, g = 0.94, b = 1.0 }, color_end = { r = 0.42, g = 0.76, b = 0.96 },
                alpha = 0.42, additive = true, emit_radius = 4.0,
            })
        end

        -- Dynamic banked ODM chase camera framing twin cables + Water Tower + Raider Drone
        camera.set_layer(
            { name = LAYER_CAM, priority = 55, weight = 1.0, mode = "override" },
            {
                override_pos = { x = cur.x - FX * 195.0 - RX * 36.0, y = cur.y - FY * 195.0 - RY * 36.0, z = cur.z - 18.0 },
                look_at = { x = cur.x + FX * 460.0 + RX * 10.0, y = cur.y + FY * 460.0 + RY * 10.0, z = cur.z + 110.0 },
                fov_offset = 14.0,
                roll_deg = -7.5,
            }
        )

        local vel_kmh = math.floor(82.0 + t * 36.0)
        local tension_pct = math.floor(78.0 + math.sin(sim_time * 9.0) * 14.0)
        update_hud(
            "DUAL ODM GRAPPLE SLING  [LOCKED x2]",
            string.format("VEL: %d KM/H  |  TENSION: %d%%  |  GAS: 88%%", vel_kmh, tension_pct),
            tension_pct / 100.0,
            { r = 0.24, g = 0.92, b = 1.0, a = 0.96 },
            "[G] Re-Sling  [F] Wingsuit  [T/R] Tether  |  FEATHER-FALL",
            { r = 0.30, g = 0.92, b = 1.0, a = 0.98 }
        )

    elseif mode == "wingsuit" and wing_pos ~= nil then
        -- Soaring glide path over Prospector Saloon & Goodsprings
        local dist = mode_timer * 240.0
        local cur = {
            x = wing_pos.x + FX * dist,
            y = wing_pos.y + FY * dist,
            z = wing_pos.z - mode_timer * 32.0 + math.sin(mode_timer * 2.2) * 14.0,
        }
        local gnd = ground_at(cur.x, cur.y)
        local alt_m = math.max(8.0, (cur.z - gnd) / 70.0)
        local airspeed = math.floor(94.0 + math.sin(mode_timer * 1.8) * 6.0)

        -- Render deployed crimson/graphite wingsuit pack banking gracefully
        if wingsuit_mesh ~= nil then
            local yaw = math.rad(-35.0)
            local roll = math.rad(12.0 * math.sin(mode_timer * 1.4))
            local pitch = math.rad(-14.0)
            local q = quat_mul(quat_axis_angle(0.0, 0.0, 1.0, yaw), quat_mul(quat_axis_angle(0.0, 1.0, 0.0, roll), quat_axis_angle(1.0, 0.0, 0.0, pitch)))
            vfx.update_mesh_instance(wingsuit_mesh, {
                translation = cur,
                rotation = q,
                scale = 1.55,
            }, true)
        end

        if wind_emitter_l ~= nil then
            vfx.update_particle_emitter(wind_emitter_l, {
                anchor = { world = { x = cur.x - RX * 125.0, y = cur.y - RY * 125.0, z = cur.z + 8.0 } },
                rate = 70.0, lifetime = 0.55, size_start = 7.0, size_end = 18.0,
                velocity = { x = -FX * 420.0, y = -FY * 420.0, z = 16.0 },
                spread_angle = 0.10, gravity = 0.0,
                color_start = { r = 0.96, g = 0.98, b = 1.0 }, color_end = { r = 0.55, g = 0.85, b = 1.0 },
                alpha = 0.82, additive = true, emit_radius = 4.0,
            })
        end
        if wind_emitter_r ~= nil then
            vfx.update_particle_emitter(wind_emitter_r, {
                anchor = { world = { x = cur.x + RX * 125.0, y = cur.y + RY * 125.0, z = cur.z + 8.0 } },
                rate = 70.0, lifetime = 0.55, size_start = 7.0, size_end = 18.0,
                velocity = { x = -FX * 420.0, y = -FY * 420.0, z = 16.0 },
                spread_angle = 0.10, gravity = 0.0,
                color_start = { r = 0.96, g = 0.98, b = 1.0 }, color_end = { r = 0.55, g = 0.85, b = 1.0 },
                alpha = 0.82, additive = true, emit_radius = 4.0,
            })
        end

        -- Sweeping high-altitude chase camera looking over the crimson wingsuit down onto Goodsprings!
        camera.set_layer(
            { name = LAYER_CAM, priority = 55, weight = 1.0, mode = "override" },
            {
                override_pos = { x = cur.x - FX * 250.0 + RX * 28.0, y = cur.y - FY * 250.0 + RY * 28.0, z = cur.z + 78.0 },
                look_at = { x = cur.x + FX * 420.0, y = cur.y + FY * 420.0, z = cur.z - 210.0 },
                fov_offset = 16.0,
                roll_deg = 6.5,
            }
        )

        update_hud(
            "WINGSUIT GLIDE  [ACTIVE  |  GLIDE 4.2:1]",
            string.format("ALT %d m  |  %d KM/H  |  WINGSUIT ACTIVE", math.floor(alt_m + 0.5), airspeed),
            math.min(1.0, airspeed / 120.0),
            { r = 0.96, g = 0.24, b = 0.28, a = 0.96 },
            "[W/S] Pitch Dive/Climb  [A/D] Bank  [G] Grapple Boost  [F] Fold Wings",
            { r = 1.0, g = 0.38, b = 0.38, a = 0.98 }
        )

    elseif mode == "tether_reel" then
        -- Violently reel the hazard-red explosive fuel barrel up into the Raider Patrol Drone!
        local frac = math.min(1.0, mode_timer / 1.15)
        local start_x = BASE_X + FX * 320.0 - RX * 95.0
        local start_y = BASE_Y + FY * 320.0 - RY * 95.0
        local start_z = ground_at(start_x, start_y) + 18.0

        local bx = start_x + (drone_pos.x - start_x) * frac
        local by = start_y + (drone_pos.y - start_y) * frac
        local bz = start_z + (drone_pos.z - 24.0 - start_z) * frac
        barrel_pos = { x = bx, y = by, z = bz }

        if barrel_mesh ~= nil then
            vfx.update_mesh_instance(barrel_mesh, {
                translation = barrel_pos,
                rotation = quat_axis_angle(0.4, 0.7, 0.3, mode_timer * 6.5),
                scale = 1.30,
            }, true)
        end

        local b_top = { x = bx, y = by, z = bz + 34.0 }
        exp_tether_glow = vfx.set_rope(exp_tether_glow, {
            start = b_top, ["end"] = drone_pos,
            width = 14.0, color = { r = 1.0, g = 0.52, b = 0.08 }, alpha = 0.58,
            sag = 2.0, segments = 8, emissive = true,
        })
        exp_tether_core = vfx.set_rope(exp_tether_core, {
            start = b_top, ["end"] = drone_pos,
            width = 5.0, color = { r = 3.0, g = 2.4, b = 0.8 }, alpha = 1.0,
            sag = 2.0, segments = 8, emissive = true,
        })

        camera.set_layer(
            { name = LAYER_CAM, priority = 55, weight = 1.0, mode = "override" },
            {
                override_pos = { x = BASE_X + FX * 55.0 - RX * 45.0, y = BASE_Y + FY * 55.0 - RY * 45.0, z = FALLBACK_Z + 175.0 },
                look_at = { x = (bx + drone_pos.x) * 0.5, y = (by + drone_pos.y) * 0.5, z = (bz + drone_pos.z) * 0.5 + 10.0 },
                fov_offset = 6.0,
            }
        )

        update_hud(
            "EXPLOSIVE TETHER  [REELING IN...]",
            string.format("WINCH TENSION: %d%%  |  IMPACT IN %.1fs", math.floor(65 + frac * 35), math.max(0.0, 1.15 - mode_timer)),
            frac,
            { r = 1.0, g = 0.65, b = 0.12, a = 0.96 },
            "[R] Max Winch Reel-In  |  DETONATION IMMINENT!",
            { r = 1.0, g = 0.72, b = 0.18, a = 0.98 }
        )

        if frac >= 1.0 then
            detonate_tethered_barrel()
        end

    elseif mode == "tether_boom" and boom_center ~= nil then
        -- Hold dramatic explosion camera with subtle trauma shake & glowing tether into fireball
        local b_anchor = { x = boom_center.x - RX * 36.0, y = boom_center.y - RY * 36.0, z = boom_center.z - 22.0 }
        exp_tether_glow = vfx.set_rope(exp_tether_glow, {
            start = b_anchor, ["end"] = boom_center,
            width = 16.0, color = { r = 1.0, g = 0.45, b = 0.05 }, alpha = 0.72,
            sag = 0.0, segments = 6, emissive = true,
        })
        exp_tether_core = vfx.set_rope(exp_tether_core, {
            start = b_anchor, ["end"] = boom_center,
            width = 5.5, color = { r = 3.0, g = 2.6, b = 1.1 }, alpha = 1.0,
            sag = 0.0, segments = 6, emissive = true,
        })
        camera.set_layer(
            { name = LAYER_CAM, priority = 55, weight = 1.0, mode = "override" },
            {
                override_pos = { x = BASE_X + FX * 70.0 - RX * 55.0, y = BASE_Y + FY * 70.0 - RY * 55.0, z = FALLBACK_Z + 185.0 },
                look_at = { x = boom_center.x, y = boom_center.y, z = boom_center.z + 18.0 },
                fov_offset = 10.0,
                trauma_shake = math.max(0.0, 0.35 - mode_timer * 0.20),
            }
        )
    end
end

-- ---------------------------------------------------------------------------
-- Lifecycle & Events
-- ---------------------------------------------------------------------------

function on_init()
    -- Define the hovering Raider Patrol Drone (VtolAircraft)
    assert(vehicles.define_vehicle({
        vehicle_key = "raider-drone",
        name = "Raider Patrol Drone",
        asset = "assets/raider_skiff_drone.glb",
        drive_kind = "vtol-aircraft",
        mass = 650.0,
        half_extents = { x = 80.0, y = 70.0, z = 34.0 },
        com_offset = { x = 0.0, y = 0.0, z = 0.0 },
        wheels = {},
        seats = {
            { role = "driver", local_pos = { x = 0.0, y = 0.0, z = 20.0 }, exit_offset = { x = 0.0, y = -90.0, z = 0.0 } },
        },
        tuning = {
            engine_force = 12000.0,
            max_speed_units = 900.0,
            vtol_lift_force = 650.0 * 9.81 * 2.0,
            vtol_torque = 4200.0,
            linear_drag = 0.45,
            angular_drag = 2.2,
        },
    }))

    -- Feather-fall & stunt explosion protection via combat.on_pre_damage + fall-damage hook
    combat.on_pre_damage(function(ev)
        if ev.target == PLAYER and (ev.damage_kind == "fall" or ev.damage_kind == "explosion") then
            return { scale = 0.0, cancel = true }
        end
        return { scale = 1.0, cancel = false }
    end)
    hooks.register("fall-damage")

    input.register_action("odm.grapple", "KeyG")
    input.register_action("odm.wingsuit", "KeyF")
    input.register_action("odm.tether", "KeyT")
    input.register_action("odm.reel", "KeyR")

    events_v02.subscribe("movement-tick")
    events_v02.subscribe("input-action")

    fn_setup = script.register_function("Odm_Setup", {}, "int")
    fn_dual_sling = script.register_function("Odm_DualSling", {}, "int")
    fn_wingsuit = script.register_function("Odm_Wingsuit", {}, "int")
    fn_tether_boom = script.register_function("Odm_TetherBoom", {}, "int")

    log.info("just-cause-odm: initialized ([G] Dual ODM Sling, [F] Wingsuit Glide, [T/R] Explosive Tether)")
end

function on_hook(kind, _data)
    if kind == "fall-damage" then
        return 0.0
    end
    return nil
end

function on_call(id, _args, _ctx)
    if id == fn_setup then
        setup_arena()
        return 1
    elseif id == fn_dual_sling then
        start_dual_odm_sling()
        return 1
    elseif id == fn_wingsuit then
        start_wingsuit_glide()
        return 1
    elseif id == fn_tether_boom then
        trigger_explosive_tether_boom()
        return 1
    end
    return 0
end

function on_event_v02(kind, data)
    if kind == "movement-tick" then
        local dt = (data and type(data.dt) == "number" and data.dt > 0.0) and math.min(data.dt, 0.05) or (1.0 / 60.0)
        tick_sim(dt)
    elseif kind == "input-action" and data and data.pressed then
        if data.name == "odm.grapple" then
            start_dual_odm_sling()
        elseif data.name == "odm.wingsuit" then
            if mode == "wingsuit" then
                clear_active_vfx()
                mode = "idle"
                if wingsuit_mesh ~= nil then
                    vfx.update_mesh_instance(wingsuit_mesh, {
                        translation = { x = BASE_X, y = BASE_Y, z = FALLBACK_Z + 120.0 },
                        rotation = { x = 0.0, y = 0.0, z = 0.0, w = 1.0 },
                        scale = 1.35,
                    }, false)
                end
            else
                start_wingsuit_glide()
            end
        elseif data.name == "odm.tether" or data.name == "odm.reel" then
            trigger_explosive_tether_boom()
        end
    end
end

function on_shutdown()
    clear_active_vfx()
    release_group(hud)
    release_group(banner)
    log.info("just-cause-odm: clean shutdown complete")
end
