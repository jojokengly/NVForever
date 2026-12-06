-- Mad Max Convoy Raid — 100% Zero-ESP Code Mods 0.2 Showcase
-- Features:
--   * Armored 6x6 War Rig (6 articulated wheels, rotating roof twin autocannon turret,
--     spiked steel cowcatcher, twin vertical chrome exhaust flame stacks, dynamic headlights)
--   * Hitched Fuel Tanker Trailer joined via real Rapier `hitch` vehicle joint
--   * 2 Chasing Raider Interceptor Buggies with world-to-screen red target markers
--   * [F] Mount/Drive War Rig (W/A/S/D + Space turbo flames)
--   * [G] Fire Roof Twin Autocannons (HDR tracer beams + fiery impact explosion + audio)
--   * [H] Fire Harpoon Winch Tether onto Raider Buggy (Rapier `winch` joint + steel cable + sparks)
--   * [J] Sound War Horn (`war_horn.wav` + HUD alert)
--   * 100% clean teardown on `codemod reload mad-max-convoy`

local PLAYER = 0x14

-- Wide-open flat Mojave desert straightaway just east of Goodsprings (zero sheds, zero fences, miles of runway!)
local BASE_X, BASE_Y, FALLBACK_Z = -65200.0, 5200.0, 8500.0
-- Heading East-Southeast across wide-open flat desert
local ROAD_YAW = -2.05
local ROAD_FX = -math.sin(ROAD_YAW)
local ROAD_FY = math.cos(ROAD_YAW)
local ROAD_RX = ROAD_FY
local ROAD_RY = -ROAD_FX

-- Vehicles & joints
local spawned = false
local war_rig = nil
local fuel_tanker = nil
local hitch_joint = nil
local raiders = {} -- { handle, name, hp, max_hp, dust, side_offset, fwd_offset }
local winch_joint = nil
local winch_target_idx = nil
local winch_rope = nil
local winch_length = 340.0

-- Player / showcase state
local mounted = false
local demo_chase = false
local hero_cam_mode = "none" -- "none" | "hero" | "chase" | "winch"
local sim_time = 0.0
local tick_idx = 0
local last_steer = 0.0
local turret_angle = 0.0
local tanker_hp = 100.0
local turret_heat = 0.15
local turbo_active = false

-- VFX & audio handles
local exhaust_l = nil
local exhaust_r = nil
local rig_dust = nil
local tanker_dust = nil
local headlight_l = nil
local headlight_r = nil
local impact_light = nil
local impact_timer = 0.0
local beam_timer = 0.0
local beam_start_l = nil
local beam_start_r = nil
local beam_end = nil
local winch_spark_timer = 0.0

-- HUD handle groups
local convoy_hud = {}
local status_hud = {}
local target_hud = {}
local alert_hud = {}
local alert_timer = 0.0

-- Script console functions
local fn_setup = nil
local fn_mount = nil
local fn_fire = nil
local fn_harpoon = nil
local fn_horn = nil
local fn_chase = nil
local fn_winch_shot = nil

-- ---------------------------------------------------------------------------
-- Math & handle helpers
-- ---------------------------------------------------------------------------

local function quat_mul(a, b)
    return {
        x = a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        y = a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        z = a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        w = a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    }
end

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

local function ground_at(x, y)
    local h = spatial.sample_terrain_height(x, y)
    if h ~= nil then
        return h
    end
    return FALLBACK_Z
end

local function dist3(a, b)
    local dx, dy, dz = a.x - b.x, a.y - b.y, a.z - b.z
    return math.sqrt(dx * dx + dy * dy + dz * dz)
end

local function release_group(tbl)
    for k, h in pairs(tbl) do
        if h ~= nil then
            mod_scope.release_handle(h)
        end
        tbl[k] = nil
    end
end

-- ---------------------------------------------------------------------------
-- HUD: Alert Banner, Convoy Raid Telemetry, Status Panel & Raider Markers
-- ---------------------------------------------------------------------------

local function show_alert(title_txt, sub_txt, duration, border_col)
    release_group(alert_hud)
    local bc = border_col or { r = 1.0, g = 0.62, b = 0.14, a = 0.96 }
    alert_hud.bg = hud_overlay.draw_rect({
        x = 0.285, y = 0.025, w = 0.465, h = 0.095,
        fill = { r = 0.07, g = 0.05, b = 0.05, a = 0.90 },
        border_color = bc,
        border_width = 2.2,
        z_order = 28,
    })
    alert_hud.title = hud_overlay.draw_text({
        x = 0.30, y = 0.038, text = title_txt,
        font_size = 17.5,
        color = { r = 1.0, g = 0.86, b = 0.26, a = 1.0 },
        shadow = true,
        z_order = 30,
    })
    alert_hud.sub = hud_overlay.draw_text({
        x = 0.30, y = 0.078, text = sub_txt,
        font_size = 13.0,
        color = { r = 0.96, g = 0.94, b = 0.90, a = 0.96 },
        shadow = true,
        z_order = 30,
    })
    alert_timer = duration or 4.5
end

local function update_convoy_hud(speed_kmh)
    if not spawned then
        release_group(convoy_hud)
        release_group(status_hud)
        return
    end

    local active_raiders = 0
    for _, r in ipairs(raiders) do
        if r.hp > 0 then active_raiders = active_raiders + 1 end
    end

    local speed_int = math.floor(speed_kmh + 0.5)
    local turbo_tag = turbo_active and "  [TURBO BOOST]" or ""
    local speed_txt = string.format("%02d KM/H%s   |   HITCH: TANKER LOCKED", speed_int, turbo_tag)
    local tanker_frac = math.max(0.0, math.min(1.0, tanker_hp / 100.0))
    local heat_frac = math.max(0.05, math.min(1.0, turret_heat))
    local tanker_lbl = string.format("TANKER INTEGRITY  %d%%", math.floor(tanker_hp + 0.5))
    local heat_lbl = string.format("TWIN AUTOCANNON HEAT  %d%%", math.floor(heat_frac * 100.0 + 0.5))

    if convoy_hud.bg == nil then
        convoy_hud.bg = hud_overlay.draw_rect({
            x = 0.025, y = 0.610, w = 0.43, h = 0.245,
            fill = { r = 0.06, g = 0.06, b = 0.07, a = 0.88 },
            border_color = { r = 0.96, g = 0.56, b = 0.14, a = 0.96 },
            border_width = 2.2,
            z_order = 12,
        })
        convoy_hud.title = hud_overlay.draw_text({
            x = 0.04, y = 0.624, text = "WAR RIG  //  CONVOY RAID",
            font_size = 18.0, color = { r = 1.0, g = 0.76, b = 0.20, a = 1.0 },
            shadow = true, z_order = 14,
        })
        convoy_hud.speed = hud_overlay.draw_text({
            x = 0.04, y = 0.660, text = speed_txt,
            font_size = 17.5, color = { r = 0.98, g = 0.98, b = 0.95, a = 1.0 },
            shadow = true, z_order = 14,
        })
        convoy_hud.tanker_lbl = hud_overlay.draw_text({
            x = 0.04, y = 0.696, text = tanker_lbl,
            font_size = 12.5, color = { r = 0.88, g = 0.92, b = 0.86, a = 0.95 },
            shadow = true, z_order = 14,
        })
        convoy_hud.tanker_bar = hud_overlay.draw_bar({
            x = 0.04, y = 0.720, w = 0.395, h = 0.017,
            value = tanker_frac,
            fill = { r = 0.24, g = 0.86, b = 0.42, a = 0.96 },
            bg = { r = 0.16, g = 0.16, b = 0.18, a = 0.88 },
            border_color = { r = 0.82, g = 0.64, b = 0.20, a = 0.90 },
            z_order = 14,
        })
        convoy_hud.heat_lbl = hud_overlay.draw_text({
            x = 0.04, y = 0.748, text = heat_lbl,
            font_size = 12.5, color = { r = 0.98, g = 0.78, b = 0.42, a = 0.95 },
            shadow = true, z_order = 14,
        })
        convoy_hud.heat_bar = hud_overlay.draw_bar({
            x = 0.04, y = 0.772, w = 0.395, h = 0.017,
            value = heat_frac,
            fill = { r = 0.98, g = 0.44, b = 0.12, a = 0.96 },
            bg = { r = 0.16, g = 0.14, b = 0.14, a = 0.88 },
            border_color = { r = 0.90, g = 0.46, b = 0.16, a = 0.90 },
            z_order = 14,
        })
        convoy_hud.hint = hud_overlay.draw_text({
            x = 0.04, y = 0.806, text = "[F] Drive  [G] Autocannon  [H] Harpoon Winch  [J] War Horn",
            font_size = 12.0, color = { r = 0.86, g = 0.89, b = 0.92, a = 0.94 },
            shadow = true, z_order = 14,
        })
    else
        hud_overlay.update_text(convoy_hud.speed, {
            x = 0.04, y = 0.660, text = speed_txt,
            font_size = 17.5, color = { r = 0.98, g = 0.98, b = 0.95, a = 1.0 },
            shadow = true, z_order = 14,
        })
        hud_overlay.update_text(convoy_hud.tanker_lbl, {
            x = 0.04, y = 0.696, text = tanker_lbl,
            font_size = 12.5, color = { r = 0.88, g = 0.92, b = 0.86, a = 0.95 },
            shadow = true, z_order = 14,
        })
        hud_overlay.update_bar(convoy_hud.tanker_bar, {
            x = 0.04, y = 0.720, w = 0.395, h = 0.017,
            value = tanker_frac,
            fill = { r = 0.24, g = 0.86, b = 0.42, a = 0.96 },
            bg = { r = 0.16, g = 0.16, b = 0.18, a = 0.88 },
            border_color = { r = 0.82, g = 0.64, b = 0.20, a = 0.90 },
            z_order = 14,
        })
        hud_overlay.update_text(convoy_hud.heat_lbl, {
            x = 0.04, y = 0.748, text = heat_lbl,
            font_size = 12.5, color = { r = 0.98, g = 0.78, b = 0.42, a = 0.95 },
            shadow = true, z_order = 14,
        })
        hud_overlay.update_bar(convoy_hud.heat_bar, {
            x = 0.04, y = 0.772, w = 0.395, h = 0.017,
            value = heat_frac,
            fill = { r = 0.98, g = 0.44 - heat_frac * 0.25, b = 0.12, a = 0.96 },
            bg = { r = 0.16, g = 0.14, b = 0.14, a = 0.88 },
            border_color = { r = 0.90, g = 0.46, b = 0.16, a = 0.90 },
            z_order = 14,
        })
    end

    -- Top-right compact Raider Pack & Winch Status panel
    local pack_txt = string.format("RAIDER PACK: %d ACTIVE", active_raiders)
    local winch_txt = (winch_joint ~= nil) and "HARPOON WINCH: TETHERED!" or "HARPOON WINCH: READY [H]"
    local winch_col = (winch_joint ~= nil) and { r = 1.0, g = 0.36, b = 0.24, a = 1.0 } or { r = 0.78, g = 0.86, b = 0.92, a = 0.95 }
    local rig_mode = mounted and "DRIVER: PLAYER AT WHEEL" or "DRIVER: CONVOY AUTOPILOT"

    if status_hud.bg == nil then
        status_hud.bg = hud_overlay.draw_rect({
            x = 0.765, y = 0.025, w = 0.215, h = 0.125,
            fill = { r = 0.06, g = 0.06, b = 0.08, a = 0.86 },
            border_color = { r = 0.92, g = 0.24, b = 0.18, a = 0.95 },
            border_width = 2.0,
            z_order = 12,
        })
        status_hud.pack = hud_overlay.draw_text({
            x = 0.778, y = 0.040, text = pack_txt,
            font_size = 15.0, color = { r = 1.0, g = 0.38, b = 0.26, a = 1.0 },
            shadow = true, z_order = 14,
        })
        status_hud.winch = hud_overlay.draw_text({
            x = 0.778, y = 0.075, text = winch_txt,
            font_size = 13.0, color = winch_col,
            shadow = true, z_order = 14,
        })
        status_hud.mode = hud_overlay.draw_text({
            x = 0.778, y = 0.108, text = rig_mode,
            font_size = 12.0, color = { r = 0.86, g = 0.90, b = 0.94, a = 0.92 },
            shadow = true, z_order = 14,
        })
    else
        hud_overlay.update_text(status_hud.pack, {
            x = 0.778, y = 0.040, text = pack_txt,
            font_size = 15.0, color = { r = 1.0, g = 0.38, b = 0.26, a = 1.0 },
            shadow = true, z_order = 14,
        })
        hud_overlay.update_text(status_hud.winch, {
            x = 0.778, y = 0.075, text = winch_txt,
            font_size = 13.0, color = winch_col,
            shadow = true, z_order = 14,
        })
        hud_overlay.update_text(status_hud.mode, {
            x = 0.778, y = 0.108, text = rig_mode,
            font_size = 12.0, color = { r = 0.86, g = 0.90, b = 0.94, a = 0.92 },
            shadow = true, z_order = 14,
        })
    end
end

local function update_raider_markers(rig_pos)
    if not spawned or rig_pos == nil then
        release_group(target_hud)
        return
    end
    for idx, r in ipairs(raiders) do
        local k_bg = "bg_" .. idx
        local k_lbl = "lbl_" .. idx
        local k_bar = "bar_" .. idx
        local st = vehicles.get_vehicle_state(r.handle)
        if st ~= nil and r.hp > 0 then
            local sp = hud_overlay.world_to_screen({ x = st.pos.x, y = st.pos.y, z = st.pos.z + 112.0 })
            if sp ~= nil and sp.on_screen and sp.x > 0.04 and sp.x < 0.96 and sp.y > 0.06 and sp.y < 0.86 then
                local dist_m = math.floor(dist3(rig_pos, st.pos) / 70.0 + 0.5)
                local tethered = (winch_target_idx == idx and winch_joint ~= nil) and " [HARPOONED]" or ""
                local lbl_txt = string.format("%s - %dm%s", r.name, dist_m, tethered)
                local w_box = (tethered ~= "") and 0.245 or 0.195
                local bx = math.max(0.02, math.min(0.98 - w_box, sp.x - w_box * 0.5))
                local by = math.max(0.02, sp.y - 0.055)
                local hp_frac = math.max(0.0, math.min(1.0, r.hp / r.max_hp))
                if target_hud[k_bg] == nil then
                    target_hud[k_bg] = hud_overlay.draw_rect({
                        x = bx, y = by, w = w_box, h = 0.056,
                        fill = { r = 0.10, g = 0.03, b = 0.03, a = 0.84 },
                        border_color = { r = 1.0, g = 0.22, b = 0.18, a = 0.96 },
                        border_width = 1.8, z_order = 16,
                    })
                    target_hud[k_lbl] = hud_overlay.draw_text({
                        x = bx + 0.009, y = by + 0.007, text = lbl_txt,
                        font_size = 12.5, color = { r = 1.0, g = 0.36, b = 0.28, a = 1.0 },
                        shadow = true, z_order = 18,
                    })
                    target_hud[k_bar] = hud_overlay.draw_bar({
                        x = bx + 0.009, y = by + 0.033, w = w_box - 0.018, h = 0.013,
                        value = hp_frac,
                        fill = { r = 1.0, g = 0.20, b = 0.16, a = 0.96 },
                        bg = { r = 0.18, g = 0.08, b = 0.08, a = 0.88 },
                        border_color = { r = 0.95, g = 0.35, b = 0.25, a = 0.88 },
                        z_order = 18,
                    })
                else
                    hud_overlay.update_rect(target_hud[k_bg], {
                        x = bx, y = by, w = w_box, h = 0.056,
                        fill = { r = 0.10, g = 0.03, b = 0.03, a = 0.84 },
                        border_color = { r = 1.0, g = 0.22, b = 0.18, a = 0.96 },
                        border_width = 1.8, z_order = 16,
                    })
                    hud_overlay.update_text(target_hud[k_lbl], {
                        x = bx + 0.009, y = by + 0.007, text = lbl_txt,
                        font_size = 12.5, color = { r = 1.0, g = 0.36, b = 0.28, a = 1.0 },
                        shadow = true, z_order = 18,
                    })
                    hud_overlay.update_bar(target_hud[k_bar], {
                        x = bx + 0.009, y = by + 0.033, w = w_box - 0.018, h = 0.013,
                        value = hp_frac,
                        fill = { r = 1.0, g = 0.20, b = 0.16, a = 0.96 },
                        bg = { r = 0.18, g = 0.08, b = 0.08, a = 0.88 },
                        border_color = { r = 0.95, g = 0.35, b = 0.25, a = 0.88 },
                        z_order = 18,
                    })
                end
            else
                if target_hud[k_bg] ~= nil then mod_scope.release_handle(target_hud[k_bg]); target_hud[k_bg] = nil end
                if target_hud[k_lbl] ~= nil then mod_scope.release_handle(target_hud[k_lbl]); target_hud[k_lbl] = nil end
                if target_hud[k_bar] ~= nil then mod_scope.release_handle(target_hud[k_bar]); target_hud[k_bar] = nil end
            end
        end
    end
end

-- ---------------------------------------------------------------------------
-- Convoy Spawning & Vehicle Actions
-- ---------------------------------------------------------------------------

local function spawn_convoy()
    if spawned then return end

    -- Spawn War Rig on the wide-open Goodsprings Southeast flat
    local rig_x = BASE_X
    local rig_y = BASE_Y
    local rig_z = ground_at(rig_x, rig_y) + 46.0
    local rig_rot = quat_axis_angle(0.0, 0.0, 1.0, ROAD_YAW)

    local h_rig, err_rig = vehicles.spawn_vehicle("war-rig", { x = rig_x, y = rig_y, z = rig_z }, rig_rot)
    if h_rig == nil then
        log.warn("mad-max-convoy: war-rig spawn failed: " .. tostring(err_rig and err_rig.message or "unknown"))
        return
    end
    war_rig = h_rig

    -- Spawn Fuel Tanker directly behind the War Rig and couple via Rapier Hitch joint
    local tank_x = rig_x - ROAD_FX * 432.0
    local tank_y = rig_y - ROAD_FY * 432.0
    local tank_z = ground_at(tank_x, tank_y) + 44.0
    local h_tank, err_tank = vehicles.spawn_vehicle("fuel-tanker", { x = tank_x, y = tank_y, z = tank_z }, rig_rot)
    if h_tank ~= nil then
        fuel_tanker = h_tank
        local jh, jerr = vehicles.attach_vehicle_joint({
            kind = "hitch",
            vehicle_a = war_rig,
            vehicle_b = fuel_tanker,
            anchor_a = { x = 0.0, y = -212.0, z = -4.0 },
            anchor_b = { x = 0.0, y = 212.0, z = -4.0 },
            rest_length = 0.0,
            break_force = 0.0,
        })
        if jh ~= nil then
            hitch_joint = jh
        else
            log.warn("mad-max-convoy: hitch joint failed: " .. tostring(jerr and jerr.message or "unknown"))
        end
    else
        log.warn("mad-max-convoy: fuel-tanker spawn failed: " .. tostring(err_tank and err_tank.message or "unknown"))
    end

    -- Spawn 2 flanking Raider Interceptor Buggies cleanly upright on open ground
    local specs = {
        { name = "RAIDER 01", side = -215.0, fwd = 85.0 },
        { name = "RAIDER 02", side = 225.0, fwd = -185.0 },
    }
    for i, sp in ipairs(specs) do
        local rx = rig_x + ROAD_FX * sp.fwd + ROAD_RX * sp.side
        local ry = rig_y + ROAD_FY * sp.fwd + ROAD_RY * sp.side
        local rz = ground_at(rx, ry) + 28.0
        local hr = vehicles.spawn_vehicle("raider-buggy", { x = rx, y = ry, z = rz }, rig_rot)
        if hr ~= nil then
            local dust = vfx.spawn_particle_emitter({
                anchor = { world = { x = rx, y = ry, z = rz - 22.0 } },
                rate = 0.0,
                lifetime = 0.85,
                size_start = 12.0,
                size_end = 40.0,
                velocity = { x = 0.0, y = 0.0, z = 26.0 },
                gravity = -14.0,
                color_start = { r = 0.84, g = 0.68, b = 0.46 },
                color_end = { r = 0.56, g = 0.44, b = 0.30 },
                alpha = 0.48,
                additive = true,
                emit_radius = 22.0,
            })
            raiders[#raiders + 1] = {
                handle = hr,
                name = sp.name,
                hp = 100.0,
                max_hp = 100.0,
                dust = dust,
                side_offset = sp.side,
                fwd_offset = sp.fwd,
            }
        end
    end

    -- Twin vertical exhaust stack flame emitters!
    exhaust_l = vfx.spawn_particle_emitter({
        anchor = { world = { x = rig_x, y = rig_y, z = rig_z + 165.0 } },
        rate = 42.0,
        lifetime = 0.55,
        size_start = 14.0,
        size_end = 36.0,
        velocity = { x = 0.0, y = 0.0, z = 145.0 },
        spread_angle = 0.30,
        gravity = 40.0,
        color_start = { r = 1.0, g = 0.78, b = 0.22 },
        color_end = { r = 0.95, g = 0.22, b = 0.04 },
        alpha = 0.92,
        additive = true,
        emit_radius = 8.0,
    })
    exhaust_r = vfx.spawn_particle_emitter({
        anchor = { world = { x = rig_x, y = rig_y, z = rig_z + 165.0 } },
        rate = 42.0,
        lifetime = 0.55,
        size_start = 14.0,
        size_end = 36.0,
        velocity = { x = 0.0, y = 0.0, z = 145.0 },
        spread_angle = 0.30,
        gravity = 40.0,
        color_start = { r = 1.0, g = 0.78, b = 0.22 },
        color_end = { r = 0.95, g = 0.22, b = 0.04 },
        alpha = 0.92,
        additive = true,
        emit_radius = 8.0,
    })

    -- War Rig & Tanker tire dust emitters
    rig_dust = vfx.spawn_particle_emitter({
        anchor = { world = { x = rig_x, y = rig_y, z = rig_z - 30.0 } },
        rate = 0.0,
        lifetime = 1.1,
        size_start = 18.0,
        size_end = 56.0,
        velocity = { x = 0.0, y = 0.0, z = 34.0 },
        gravity = -12.0,
        color_start = { r = 0.85, g = 0.70, b = 0.50 },
        color_end = { r = 0.60, g = 0.48, b = 0.34 },
        alpha = 0.52,
        additive = true,
        emit_radius = 40.0,
    })
    tanker_dust = vfx.spawn_particle_emitter({
        anchor = { world = { x = tank_x, y = tank_y, z = tank_z - 30.0 } },
        rate = 0.0,
        lifetime = 1.2,
        size_start = 20.0,
        size_end = 62.0,
        velocity = { x = 0.0, y = 0.0, z = 30.0 },
        gravity = -10.0,
        color_start = { r = 0.82, g = 0.68, b = 0.48 },
        color_end = { r = 0.56, g = 0.44, b = 0.30 },
        alpha = 0.50,
        additive = true,
        emit_radius = 44.0,
    })

    -- Dynamic amber War Rig headlights
    headlight_l = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = rig_x, y = rig_y, z = rig_z + 32.0 } },
        color = { r = 1.0, g = 0.78, b = 0.34 },
        intensity = 150.0,
        radius = 280.0,
        casts_shadows = false,
    })
    headlight_r = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = rig_x, y = rig_y, z = rig_z + 32.0 } },
        color = { r = 1.0, g = 0.78, b = 0.34 },
        intensity = 150.0,
        radius = 280.0,
        casts_shadows = false,
    })

    spawned = true
    hero_cam_mode = "hero"
    show_alert("WAR RIG CONVOY DEPLOYED", "6x6 Armored War Rig + Fuel Tanker + Raider Pack. Press [F] to Drive!", 5.0)
    ui.show_message("Mad Max Convoy Raid active! [F] Drive  [G] Autocannon  [H] Harpoon  [J] War Horn")
    log.info("mad-max-convoy: spawned 6x6 war-rig, hitched fuel-tanker, and 2 raider-buggies")
end

local function toggle_mount()
    if not spawned then spawn_convoy() end
    if war_rig == nil then return end
    if not mounted then
        local ok = vehicles.mount_actor(war_rig, 0, PLAYER)
        if ok then
            mounted = true
            hero_cam_mode = "chase"
            ui.show_message("Mounted War Rig! [W/A/S/D] Drive  [Space] Turbo  [G] Fire  [H] Harpoon  [J] Horn")
            log.info("mad-max-convoy: player mounted War Rig driver seat")
        end
    else
        mounted = false
        demo_chase = false
        hero_cam_mode = "none"
        vehicles.set_controls(war_rig, { throttle = 0.0, steer = 0.0, brake = 1.0, handbrake = true })
        vehicles.dismount_actor(war_rig, PLAYER)
        camera.clear_layer("convoy-chase")
        ui.show_message("Exited War Rig")
        log.info("mad-max-convoy: player dismounted War Rig")
    end
end

local function find_nearest_raider(rig_pos)
    -- Prefer RAIDER 01 (left-flank primary target) if active and within range
    if raiders[1] ~= nil and raiders[1].hp > 0 then
        local st1 = vehicles.get_vehicle_state(raiders[1].handle)
        if st1 ~= nil and dist3(rig_pos, st1.pos) < 900.0 then
            return 1, st1
        end
    end
    local best_i, best_d, best_st = nil, 1e9, nil
    for i, r in ipairs(raiders) do
        local st = vehicles.get_vehicle_state(r.handle)
        if st ~= nil and r.hp > 0 then
            local d = dist3(rig_pos, st.pos)
            if d < best_d then
                best_d = d
                best_i = i
                best_st = st
            end
        end
    end
    return best_i, best_st
end

local function fire_autocannon()
    if not spawned or war_rig == nil then return end
    local rig_st = vehicles.get_vehicle_state(war_rig)
    if rig_st == nil then return end

    local idx, target_st = find_nearest_raider(rig_st.pos)
    local muzzle_l_off = rotate_vec(rig_st.rot, -14.0, 95.0, 134.0)
    local muzzle_r_off = rotate_vec(rig_st.rot, 14.0, 95.0, 134.0)
    local m_l = { x = rig_st.pos.x + muzzle_l_off.x, y = rig_st.pos.y + muzzle_l_off.y, z = rig_st.pos.z + muzzle_l_off.z }
    local m_r = { x = rig_st.pos.x + muzzle_r_off.x, y = rig_st.pos.y + muzzle_r_off.y, z = rig_st.pos.z + muzzle_r_off.z }

    local hit_pos = nil
    if target_st ~= nil then
        hit_pos = { x = target_st.pos.x, y = target_st.pos.y, z = target_st.pos.z + 28.0 }
        -- Aim turret toward target
        local dx = hit_pos.x - rig_st.pos.x
        local dy = hit_pos.y - rig_st.pos.y
        local fwd = rotate_vec(rig_st.rot, 0.0, 1.0, 0.0)
        local rgt = rotate_vec(rig_st.rot, 1.0, 0.0, 0.0)
        local local_y = dx * fwd.x + dy * fwd.y
        local local_x = dx * rgt.x + dy * rgt.y
        turret_angle = -math.atan2(local_x, local_y)
        -- Apply damage & impact impulse
        raiders[idx].hp = math.max(15.0, raiders[idx].hp - 28.0)
        vehicles.apply_force(raiders[idx].handle, { x = (dx / math.max(1.0, dist3(rig_st.pos, hit_pos))) * 45000.0, y = 0.0, z = 18000.0 }, { x = 0.0, y = 0.0, z = 10.0 })
    else
        local fwd = rotate_vec(rig_st.rot, 0.0, 720.0, 0.0)
        hit_pos = { x = m_l.x + fwd.x, y = m_l.y + fwd.y, z = m_l.z - 25.0 }
    end

    beam_start_l = m_l
    beam_start_r = m_r
    beam_end = hit_pos
    beam_timer = 1.6
    turret_heat = math.min(0.95, turret_heat + 0.28)

    -- Fiery explosion & sparks at Raider impact!
    vfx.burst_particles({
        anchor = { world = hit_pos },
        rate = 0.0,
        burst_count = 60,
        lifetime = 1.0,
        size_start = 26.0,
        size_end = 74.0,
        velocity = { x = 0.0, y = 0.0, z = 120.0 },
        spread_angle = 1.4,
        gravity = -90.0,
        color_start = { r = 1.0, g = 0.88, b = 0.30 },
        color_end = { r = 1.0, g = 0.22, b = 0.04 },
        alpha = 0.96,
        additive = true,
        emit_radius = 24.0,
    })
    vfx.burst_particles({
        anchor = { world = m_l },
        rate = 0.0,
        burst_count = 20,
        lifetime = 0.35,
        size_start = 14.0,
        size_end = 4.0,
        velocity = { x = 0.0, y = 0.0, z = 40.0 },
        spread_angle = 0.8,
        gravity = -120.0,
        color_start = { r = 1.0, g = 0.92, b = 0.45 },
        color_end = { r = 1.0, g = 0.40, b = 0.08 },
        alpha = 0.95,
        additive = true,
        emit_radius = 8.0,
    })

    if impact_light ~= nil then
        mod_scope.release_handle(impact_light)
        impact_light = nil
    end
    impact_light = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = hit_pos },
        color = { r = 1.0, g = 0.56, b = 0.14 },
        intensity = 340.0,
        radius = 420.0,
        casts_shadows = false,
    })
    impact_timer = 1.2

    audio.play_sound_2d({ asset = "assets/audio/cannon_burst.wav" }, 0.85, 1.0)
    audio.play_sound_3d({ asset = "assets/audio/boom.wav" }, hit_pos, 0.95, 1.0, 200.0, 2200.0)
    log.info("mad-max-convoy: fired roof twin autocannons at raider")
end

local function fire_harpoon_winch()
    if not spawned or war_rig == nil then return end
    local rig_st = vehicles.get_vehicle_state(war_rig)
    if rig_st == nil then return end

    -- Release any existing winch first
    if winch_joint ~= nil then
        vehicles.detach_vehicle_joint(winch_joint)
        winch_joint = nil
        winch_target_idx = nil
        if winch_rope ~= nil then
            mod_scope.release_handle(winch_rope)
            winch_rope = nil
        end
    end

    local idx, target_st = find_nearest_raider(rig_st.pos)
    if idx == nil or target_st == nil then return end

    local init_dist = math.max(180.0, dist3(rig_st.pos, target_st.pos))
    winch_length = init_dist
    local jh, jerr = vehicles.attach_vehicle_joint({
        kind = "winch",
        vehicle_a = war_rig,
        vehicle_b = raiders[idx].handle,
        anchor_a = { x = -64.0, y = 20.0, z = 44.0 },
        anchor_b = { x = 0.0, y = 85.0, z = 24.0 },
        rest_length = init_dist,
        break_force = 0.0,
        winch_speed = 90.0,
    })
    if jh ~= nil then
        winch_joint = jh
        winch_target_idx = idx
        vehicles.set_winch_length(winch_joint, math.max(195.0, init_dist - 120.0))
        audio.play_sound_2d({ asset = "assets/audio/war_horn.wav" }, 0.88, 1.0)
        show_alert(
            "HARPOON WINCH LOCKED  //  WAR HORN SOUNDED!",
            "Reeling in " .. raiders[idx].name .. " -- steel cable under high tension!",
            5.5,
            { r = 1.0, g = 0.28, b = 0.16, a = 0.98 }
        )
        log.info("mad-max-convoy: harpoon winch tethered to " .. raiders[idx].name)
    else
        log.warn("mad-max-convoy: winch attach failed: " .. tostring(jerr and jerr.message or "unknown"))
    end
end

local function sound_war_horn()
    audio.play_sound_2d({ asset = "assets/audio/war_horn.wav" }, 0.92, 1.0)
    show_alert("WAR RIG HORN  //  WITNESS THE CONVOY!", "All Raider interceptors alerted along Goodsprings highway.", 3.8)
    log.info("mad-max-convoy: sounded war horn")
end

-- ---------------------------------------------------------------------------
-- Per-Tick Physics, Articulation, AI Raiders, VFX & Cameras
-- ---------------------------------------------------------------------------

local function animate_wheels(v_handle, st, names, steer_rad)
    for i = 1, #names do
        local w = st.wheels[i]
        local dz = (w ~= nil and (w.travel - 10.0)) or 0.0
        local spin = (w ~= nil and w.spin_rad) or 0.0
        local q_spin = quat_axis_angle(1.0, 0.0, 0.0, -spin)
        local q_rot = q_spin
        if i <= 2 and steer_rad ~= 0.0 then
            local q_steer = quat_axis_angle(0.0, 0.0, 1.0, -steer_rad)
            q_rot = quat_mul(q_steer, q_spin)
        end
        vehicles.set_part_transform(v_handle, names[i], { x = 0.0, y = 0.0, z = dz }, q_rot, { x = 1.0, y = 1.0, z = 1.0 })
    end
end

local function tick_convoy(dt)
    sim_time = sim_time + dt
    tick_idx = tick_idx + 1
    if alert_timer > 0.0 then
        alert_timer = alert_timer - dt
        if alert_timer <= 0.0 then
            release_group(alert_hud)
        end
    end

    if not spawned or war_rig == nil then return end
    local rig_st = vehicles.get_vehicle_state(war_rig)
    if rig_st == nil then return end

    local phase = tick_idx % 4

    -- Staggered uprighting gyro-stabilizer on War Rig (up x (0,0,1) = (+up.y, -up.x, 0))
    if phase == 0 or phase == 2 then
        local rig_up = rotate_vec(rig_st.rot, 0.0, 0.0, 1.0)
        vehicles.apply_torque(war_rig, {
            x = rig_up.y * 420000.0 - rig_st.angular_vel.x * 80000.0,
            y = -rig_up.x * 420000.0 - rig_st.angular_vel.y * 80000.0,
            z = 0.0,
        })
    end

    -- Controls for War Rig
    local steer_in = 0.0
    turbo_active = false
    if mounted then
        local throttle = 0.0
        local brake = 0.0
        local handbrake = false
        if demo_chase then
            throttle = 1.0
            steer_in = 0.0
            turbo_active = true
            -- Release Tanker trailer brakes so it rolls freely behind the War Rig at 40+ KM/H!
            if fuel_tanker ~= nil then
                vehicles.set_controls(fuel_tanker, { throttle = 0.0, steer = 0.0, brake = 0.0, handbrake = false })
            end
            -- Strong turbo V8 thrust so War Rig + Tanker roar at 38-48 KM/H!
            if rig_st.speed_kmh < 48.0 then
                local fwd_dir = rotate_vec(rig_st.rot, 0.0, 1.0, 0.0)
                vehicles.apply_force(war_rig, { x = fwd_dir.x * 165000.0, y = fwd_dir.y * 165000.0, z = 0.0 }, { x = 0.0, y = 0.0, z = 0.0 })
            end
        else
            if fuel_tanker ~= nil then
                vehicles.set_controls(fuel_tanker, { throttle = 0.0, steer = 0.0, brake = 0.0, handbrake = false })
            end
            local move_y = input.axis("move-y") or 0.0
            steer_in = input.axis("move-x") or 0.0
            turbo_active = input.is_pressed("convoy.turbo") or false
            if move_y >= 0.0 then
                throttle = move_y
            else
                if rig_st.speed_kmh > 3.0 then
                    brake = -move_y
                else
                    throttle = move_y * 0.6
                end
            end
            if turbo_active and throttle > 0.1 then
                local fwd_dir = rotate_vec(rig_st.rot, 0.0, 1.0, 0.0)
                vehicles.apply_force(war_rig, { x = fwd_dir.x * 55000.0, y = fwd_dir.y * 55000.0, z = 0.0 }, { x = 0.0, y = 0.0, z = 0.0 })
            end
        end
        vehicles.set_controls(war_rig, { throttle = throttle, steer = steer_in, brake = brake, handbrake = handbrake })
        last_steer = steer_in
    else
        last_steer = last_steer * 0.85
    end

    -- Staggered wheel & part articulation (keeps per-tick Wasm fuel super lean!)
    if phase == 0 then
        if rig_st.speed_kmh > 0.4 or math.abs(last_steer) > 0.02 then
            animate_wheels(war_rig, rig_st, { "wheel_fl", "wheel_fr", "wheel_ml", "wheel_mr", "wheel_rl", "wheel_rr" }, last_steer * 0.50)
        end
        vehicles.set_part_transform(
            war_rig,
            "turret_yaw",
            { x = 0.0, y = 0.0, z = 0.0 },
            quat_axis_angle(0.0, 0.0, 1.0, turret_angle),
            { x = 1.0, y = 1.0, z = 1.0 }
        )
    elseif phase == 1 and fuel_tanker ~= nil then
        local t_st = vehicles.get_vehicle_state(fuel_tanker)
        if t_st ~= nil then
            local tup = rotate_vec(t_st.rot, 0.0, 0.0, 1.0)
            vehicles.apply_torque(fuel_tanker, {
                x = tup.y * 280000.0 - t_st.angular_vel.x * 55000.0,
                y = -tup.x * 280000.0 - t_st.angular_vel.y * 55000.0,
                z = 0.0,
            })
            if t_st.speed_kmh > 0.4 then
                animate_wheels(fuel_tanker, t_st, { "wheel_fl", "wheel_fr", "wheel_rl", "wheel_rr" }, 0.0)
            end
            if tanker_dust ~= nil then
                local trear = rotate_vec(t_st.rot, 0.0, -140.0, -34.0)
                local trate = (t_st.speed_kmh > 3.0) and math.min(75.0, t_st.speed_kmh * 2.2) or 0.0
                vfx.update_particle_emitter(tanker_dust, {
                    anchor = { world = { x = t_st.pos.x + trear.x, y = t_st.pos.y + trear.y, z = t_st.pos.z + trear.z } },
                    rate = trate,
                    lifetime = 1.2,
                    size_start = 20.0,
                    size_end = 64.0,
                    velocity = { x = 0.0, y = 0.0, z = 34.0 },
                    gravity = -10.0,
                    color_start = { r = 0.84, g = 0.70, b = 0.50 },
                    color_end = { r = 0.56, g = 0.44, b = 0.30 },
                    alpha = 0.52,
                    additive = true,
                    emit_radius = 42.0,
                })
            end
        end
    end

    -- Raider Interceptor AI pursuit alongside the War Rig!
    local rig_fwd = rotate_vec(rig_st.rot, 0.0, 1.0, 0.0)
    local rig_rgt = rotate_vec(rig_st.rot, 1.0, 0.0, 0.0)
    for idx, r in ipairs(raiders) do
        local rst = vehicles.get_vehicle_state(r.handle)
        if rst ~= nil then
            -- Active anti-roll uprighting torque: rup x (0,0,1) = (+rup.y, -rup.x, 0) keeps Raider Buggies 100% upright!
            local rup = rotate_vec(rst.rot, 0.0, 0.0, 1.0)
            vehicles.apply_torque(r.handle, {
                x = rup.y * 160000.0 - rst.angular_vel.x * 28000.0,
                y = -rup.x * 160000.0 - rst.angular_vel.y * 28000.0,
                z = 0.0,
            })
            if phase == (idx + 1) and rst.speed_kmh > 0.4 then
                animate_wheels(r.handle, rst, { "wheel_fl", "wheel_fr", "wheel_rl", "wheel_rr" }, 0.0)
            end
            if demo_chase or mounted then
                local desired_fwd = (idx == 1) and 90.0 or -145.0
                local desired_side = (idx == 1) and -240.0 or 255.0
                local goal_x = rig_st.pos.x + rig_fwd.x * desired_fwd + rig_rgt.x * desired_side
                local goal_y = rig_st.pos.y + rig_fwd.y * desired_fwd + rig_rgt.y * desired_side
                local dx = goal_x - rst.pos.x
                local dy = goal_y - rst.pos.y
                local rfwd = rotate_vec(rst.rot, 0.0, 1.0, 0.0)
                local rrgt = rotate_vec(rst.rot, 1.0, 0.0, 0.0)
                local along = dx * rfwd.x + dy * rfwd.y
                local across = dx * rrgt.x + dy * rrgt.y
                local r_steer = math.max(-0.55, math.min(0.55, across / 180.0))
                local r_thr = (along > -40.0) and 1.0 or 0.35
                vehicles.set_controls(r.handle, { throttle = r_thr, steer = r_steer, brake = 0.0, handbrake = false })
                if along > 30.0 and rst.speed_kmh < rig_st.speed_kmh + 16.0 then
                    vehicles.apply_force(r.handle, { x = rfwd.x * 48000.0, y = rfwd.y * 48000.0, z = 0.0 }, { x = 0.0, y = 0.0, z = 0.0 })
                end
            end
            if phase == (idx + 1) and r.dust ~= nil then
                local rrear = rotate_vec(rst.rot, 0.0, -90.0, -24.0)
                local rrate = (rst.speed_kmh > 3.0) and math.min(55.0, rst.speed_kmh * 1.8) or 0.0
                vfx.update_particle_emitter(r.dust, {
                    anchor = { world = { x = rst.pos.x + rrear.x, y = rst.pos.y + rrear.y, z = rst.pos.z + rrear.z } },
                    rate = rrate,
                    lifetime = 0.85,
                    size_start = 12.0,
                    size_end = 42.0,
                    velocity = { x = 0.0, y = 0.0, z = 26.0 },
                    gravity = -12.0,
                    color_start = { r = 0.84, g = 0.68, b = 0.46 },
                    color_end = { r = 0.56, g = 0.44, b = 0.30 },
                    alpha = 0.48,
                    additive = true,
                    emit_radius = 22.0,
                })
            end
        end
    end

    -- Exhaust flame stacks, tire dust & headlights (staggered every 2 ticks)
    if phase == 0 or phase == 2 then
        local flame_rate = turbo_active and 95.0 or (mounted and 65.0 or 44.0)
        local flame_vel = turbo_active and 215.0 or 150.0
        if exhaust_l ~= nil then
            local el = rotate_vec(rig_st.rot, -68.0, -52.0, 162.0)
            vfx.update_particle_emitter(exhaust_l, {
                anchor = { world = { x = rig_st.pos.x + el.x, y = rig_st.pos.y + el.y, z = rig_st.pos.z + el.z } },
                rate = flame_rate,
                lifetime = 0.55,
                size_start = 14.0,
                size_end = 38.0,
                velocity = { x = 0.0, y = 0.0, z = flame_vel },
                spread_angle = 0.30,
                gravity = 45.0,
                color_start = { r = 1.0, g = 0.82, b = 0.24 },
                color_end = { r = 0.96, g = 0.20, b = 0.03 },
                alpha = 0.94,
                additive = true,
                emit_radius = 8.0,
            })
        end
        if exhaust_r ~= nil then
            local er = rotate_vec(rig_st.rot, 68.0, -52.0, 162.0)
            vfx.update_particle_emitter(exhaust_r, {
                anchor = { world = { x = rig_st.pos.x + er.x, y = rig_st.pos.y + er.y, z = rig_st.pos.z + er.z } },
                rate = flame_rate,
                lifetime = 0.55,
                size_start = 14.0,
                size_end = 38.0,
                velocity = { x = 0.0, y = 0.0, z = flame_vel },
                spread_angle = 0.30,
                gravity = 45.0,
                color_start = { r = 1.0, g = 0.82, b = 0.24 },
                color_end = { r = 0.96, g = 0.20, b = 0.03 },
                alpha = 0.94,
                additive = true,
                emit_radius = 8.0,
            })
        end
    else
        if rig_dust ~= nil then
            local rear = rotate_vec(rig_st.rot, 0.0, -145.0, -34.0)
            local drate = (rig_st.speed_kmh > 3.0) and math.min(80.0, rig_st.speed_kmh * 2.3) or 0.0
            vfx.update_particle_emitter(rig_dust, {
                anchor = { world = { x = rig_st.pos.x + rear.x, y = rig_st.pos.y + rear.y, z = rig_st.pos.z + rear.z } },
                rate = drate,
                lifetime = 1.1,
                size_start = 18.0,
                size_end = 58.0,
                velocity = { x = 0.0, y = 0.0, z = 34.0 },
                gravity = -12.0,
                color_start = { r = 0.85, g = 0.70, b = 0.50 },
                color_end = { r = 0.60, g = 0.48, b = 0.34 },
                alpha = 0.54,
                additive = true,
                emit_radius = 40.0,
            })
        end
        if headlight_l ~= nil then
            local hl = rotate_vec(rig_st.rot, -44.0, 212.0, 32.0)
            vfx.update_light(headlight_l, {
                kind = "point",
                anchor = { world = { x = rig_st.pos.x + hl.x, y = rig_st.pos.y + hl.y, z = rig_st.pos.z + hl.z } },
                color = { r = 1.0, g = 0.78, b = 0.34 },
                intensity = 150.0,
                radius = 280.0,
                casts_shadows = false,
            })
        end
        if headlight_r ~= nil then
            local hr = rotate_vec(rig_st.rot, 44.0, 212.0, 32.0)
            vfx.update_light(headlight_r, {
                kind = "point",
                anchor = { world = { x = rig_st.pos.x + hr.x, y = rig_st.pos.y + hr.y, z = rig_st.pos.z + hr.z } },
                color = { r = 1.0, g = 0.78, b = 0.34 },
                intensity = 150.0,
                radius = 280.0,
                casts_shadows = false,
            })
        end
    end

    -- Active Autocannon HDR Tracer Beams! (every tick for flicker-free glow)
    if beam_timer > 0.0 then
        beam_timer = beam_timer - dt
        local idx, target_st = find_nearest_raider(rig_st.pos)
        local m_l_off = rotate_vec(rig_st.rot, -14.0, 95.0, 134.0)
        local m_r_off = rotate_vec(rig_st.rot, 14.0, 95.0, 134.0)
        local a_l = { x = rig_st.pos.x + m_l_off.x, y = rig_st.pos.y + m_l_off.y, z = rig_st.pos.z + m_l_off.z }
        local a_r = { x = rig_st.pos.x + m_r_off.x, y = rig_st.pos.y + m_r_off.y, z = rig_st.pos.z + m_r_off.z }
        local b_pt = (target_st ~= nil) and { x = target_st.pos.x, y = target_st.pos.y, z = target_st.pos.z + 28.0 } or beam_end
        if b_pt ~= nil then
            local pulse = 0.75 + 0.25 * math.sin(sim_time * 42.0)
            vfx.draw_beam({
                start = { world = a_l },
                ["end"] = { world = b_pt },
                width = 16.0 * pulse,
                color = { r = 4.6, g = 1.8, b = 0.22 },
                alpha = 0.94,
                sag = 0.0,
                segments = 2,
                emissive = true,
            })
            vfx.draw_beam({
                start = { world = a_r },
                ["end"] = { world = b_pt },
                width = 9.0 * pulse,
                color = { r = 6.5, g = 5.4, b = 1.6 },
                alpha = 1.0,
                sag = 0.0,
                segments = 2,
                emissive = true,
            })
        end
    end

    if impact_timer > 0.0 then
        impact_timer = impact_timer - dt
        if impact_timer <= 0.0 and impact_light ~= nil then
            mod_scope.release_handle(impact_light)
            impact_light = nil
        end
    end

    -- Active Harpoon Winch steel cable & tension sparks!
    if winch_joint ~= nil and winch_target_idx ~= nil then
        local r = raiders[winch_target_idx]
        local rst = r ~= nil and vehicles.get_vehicle_state(r.handle) or nil
        if rst ~= nil then
            local anchor_a_w = rotate_vec(rig_st.rot, -64.0, 20.0, 44.0)
            local anchor_b_w = rotate_vec(rst.rot, 0.0, 85.0, 24.0)
            local p_a = { x = rig_st.pos.x + anchor_a_w.x, y = rig_st.pos.y + anchor_a_w.y, z = rig_st.pos.z + anchor_a_w.z }
            local p_b = { x = rst.pos.x + anchor_b_w.x, y = rst.pos.y + anchor_b_w.y, z = rst.pos.z + anchor_b_w.z }
            winch_rope = vfx.set_rope(winch_rope, {
                start = { world = p_a },
                ["end"] = { world = p_b },
                width = 7.5,
                color = { r = 1.4, g = 1.15, b = 0.78 },
                alpha = 1.0,
                sag = 14.0,
                segments = 10,
                emissive = true,
            })
            winch_spark_timer = winch_spark_timer - dt
            if winch_spark_timer <= 0.0 then
                winch_spark_timer = 0.16
                vfx.burst_particles({
                    anchor = { world = p_b },
                    rate = 0.0,
                    burst_count = 22,
                    lifetime = 0.48,
                    size_start = 8.0,
                    size_end = 2.0,
                    velocity = { x = 0.0, y = 0.0, z = 110.0 },
                    spread_angle = 1.2,
                    gravity = -280.0,
                    color_start = { r = 1.0, g = 0.90, b = 0.35 },
                    color_end = { r = 1.0, g = 0.32, b = 0.05 },
                    alpha = 0.96,
                    additive = true,
                    emit_radius = 10.0,
                })
                vfx.burst_particles({
                    anchor = { world = p_a },
                    rate = 0.0,
                    burst_count = 14,
                    lifetime = 0.38,
                    size_start = 7.0,
                    size_end = 2.0,
                    velocity = { x = 0.0, y = 0.0, z = 80.0 },
                    spread_angle = 1.0,
                    gravity = -240.0,
                    color_start = { r = 1.0, g = 0.86, b = 0.30 },
                    color_end = { r = 1.0, g = 0.30, b = 0.05 },
                    alpha = 0.94,
                    additive = true,
                    emit_radius = 8.0,
                })
            end
        end
    end

    -- Cool turret heat gently
    turret_heat = math.max(0.12, turret_heat - dt * 0.06)

    -- Camera framing modes (projected horizontal axes + terrain-height clamp so camera never clips!)
    local f_len = math.max(0.001, math.sqrt(rig_fwd.x * rig_fwd.x + rig_fwd.y * rig_fwd.y))
    local fx, fy = rig_fwd.x / f_len, rig_fwd.y / f_len
    local rx, ry = fy, -fx
    local function set_cam_rel(sx, sf, sz, ax, af, az, fov)
        local cx = rig_st.pos.x + rx * sx + fx * sf
        local cy = rig_st.pos.y + ry * sx + fy * sf
        local cz = math.max(rig_st.pos.z + sz, ground_at(cx, cy) + 65.0)
        local lx = rig_st.pos.x + rx * ax + fx * af
        local ly = rig_st.pos.y + ry * ax + fy * af
        local lz = rig_st.pos.z + az
        camera.set_layer(
            { name = "convoy-chase", priority = 55, weight = 1.0, mode = "override" },
            { override_pos = { x = cx, y = cy, z = cz }, look_at = { x = lx, y = ly, z = lz }, fov_offset = fov }
        )
    end
    if hero_cam_mode == "hero" then
        set_cam_rel(-480.0, 460.0, 235.0, 0.0, -165.0, 40.0, 8.0)
    elseif hero_cam_mode == "chase" and mounted then
        set_cam_rel(-215.0, -560.0, 240.0, -55.0, 140.0, 48.0, math.min(16.0, 6.0 + rig_st.speed_kmh * 0.25))
    elseif hero_cam_mode == "winch" then
        set_cam_rel(-435.0, 235.0, 260.0, -95.0, 10.0, 44.0, 10.0)
    end

    -- Stagger HUD updates across ticks so no single tick ever spikes fuel!
    if phase == 2 then
        update_convoy_hud(rig_st.speed_kmh)
    elseif phase == 3 then
        update_raider_markers(rig_st.pos)
    end
end

-- ---------------------------------------------------------------------------
-- Mod Lifecycle & Events
-- ---------------------------------------------------------------------------

function on_init()
    local function mk_wheel(x, y, z, r, steerable, driven, stiff)
        return {
            mount = { x = x, y = y, z = z },
            radius = r,
            travel = 28.0,
            stiffness = stiff or 56000.0,
            damping = 6400.0,
            steerable = steerable,
            driven = driven,
            max_steer_rad = 0.52,
            grip = 2.4,
        }
    end

    -- 1. 6x6 Armored War Rig
    assert(vehicles.define_vehicle({
        vehicle_key = "war-rig",
        name = "Armored 6x6 War Rig",
        asset = "assets/war_rig.glb",
        drive_kind = "wheeled",
        mass = 2600.0,
        half_extents = { x = 66.0, y = 195.0, z = 26.0 },
        com_offset = { x = 0.0, y = 0.0, z = -14.0 },
        wheels = {
            mk_wheel(-74.0, 142.0, -24.0, 34.0, true, true, 68000.0),
            mk_wheel(74.0, 142.0, -24.0, 34.0, true, true, 68000.0),
            mk_wheel(-74.0, -62.0, -24.0, 34.0, false, true, 68000.0),
            mk_wheel(74.0, -62.0, -24.0, 34.0, false, true, 68000.0),
            mk_wheel(-74.0, -146.0, -24.0, 34.0, false, true, 68000.0),
            mk_wheel(74.0, -146.0, -24.0, 34.0, false, true, 68000.0),
        },
        seats = {
            { role = "driver", local_pos = { x = -22.0, y = 4.0, z = 54.0 }, exit_offset = { x = -132.0, y = 0.0, z = 32.0 } },
            { role = "gunner", local_pos = { x = 0.0, y = -10.0, z = 122.0 }, exit_offset = { x = 132.0, y = 0.0, z = 32.0 } },
        },
        trunk_capacity = 800.0,
        tuning = {
            engine_force = 92000.0,
            brake_force = 68000.0,
            max_speed_units = 1750.0,
            anti_roll = 12000.0,
            linear_drag = 0.10,
            angular_drag = 2.0,
        },
    }))

    -- 2. Hitched Fuel Tanker Trailer
    assert(vehicles.define_vehicle({
        vehicle_key = "fuel-tanker",
        name = "Armored Fuel Tanker",
        asset = "assets/fuel_tanker.glb",
        drive_kind = "wheeled",
        mass = 1350.0,
        half_extents = { x = 60.0, y = 165.0, z = 24.0 },
        com_offset = { x = 0.0, y = 0.0, z = -14.0 },
        wheels = {
            mk_wheel(-68.0, 96.0, -24.0, 32.0, false, false, 48000.0),
            mk_wheel(68.0, 96.0, -24.0, 32.0, false, false, 48000.0),
            mk_wheel(-68.0, -118.0, -24.0, 32.0, false, false, 48000.0),
            mk_wheel(68.0, -118.0, -24.0, 32.0, false, false, 48000.0),
        },
        seats = {
            { role = "gunner", local_pos = { x = 0.0, y = -20.0, z = 118.0 }, exit_offset = { x = -110.0, y = 0.0, z = 24.0 } },
        },
        tuning = {
            engine_force = 100.0,
            brake_force = 18000.0,
            max_speed_units = 1750.0,
            anti_roll = 9500.0,
            linear_drag = 0.06,
            angular_drag = 1.6,
        },
    }))

    -- 3. Raider Interceptor Buggy (low COM + high anti-roll so it stays 100% upright in desert chases!)
    assert(vehicles.define_vehicle({
        vehicle_key = "raider-buggy",
        name = "Raider Interceptor Buggy",
        asset = "assets/raider_buggy.glb",
        drive_kind = "wheeled",
        mass = 880.0,
        half_extents = { x = 52.0, y = 104.0, z = 16.0 },
        com_offset = { x = 0.0, y = 0.0, z = -24.0 },
        wheels = {
            mk_wheel(-58.0, 76.0, -14.0, 25.0, true, true, 42000.0),
            mk_wheel(58.0, 76.0, -14.0, 25.0, true, true, 42000.0),
            mk_wheel(-60.0, -74.0, -14.0, 28.0, false, true, 42000.0),
            mk_wheel(60.0, -74.0, -14.0, 28.0, false, true, 42000.0),
        },
        seats = {
            { role = "driver", local_pos = { x = 0.0, y = -8.0, z = 26.0 }, exit_offset = { x = -96.0, y = 0.0, z = 24.0 } },
        },
        tuning = {
            engine_force = 48000.0,
            brake_force = 28000.0,
            max_speed_units = 1850.0,
            anti_roll = 18000.0,
            linear_drag = 0.10,
            angular_drag = 3.6,
        },
    }))

    events_v02.subscribe("movement-tick")
    events_v02.subscribe("input-action")
    events_v02.subscribe("vehicle-impact")

    input.register_action("convoy.mount", "KeyF")
    input.register_action("convoy.fire", "KeyG")
    input.register_action("convoy.harpoon", "KeyH")
    input.register_action("convoy.horn", "KeyJ")
    input.register_action("convoy.turbo", "Space")

    fn_setup = script.register_function("Convoy_Setup", {}, "int")
    fn_mount = script.register_function("Convoy_Mount", {}, "int")
    fn_fire = script.register_function("Convoy_Fire", {}, "int")
    fn_harpoon = script.register_function("Convoy_Harpoon", {}, "int")
    fn_horn = script.register_function("Convoy_Horn", {}, "int")
    fn_chase = script.register_function("Convoy_Chase", {}, "int")
    fn_winch_shot = script.register_function("Convoy_WinchShot", {}, "int")

    log.info("mad-max-convoy: initialized (Code Mods 0.2 Zero-ESP Convoy Raid ready)")
end

function on_call(id, args, ctx)
    if id == fn_setup then
        spawn_convoy()
        return 1
    elseif id == fn_mount then
        toggle_mount()
        return 1
    elseif id == fn_fire then
        if not spawned then spawn_convoy() end
        fire_autocannon()
        return 1
    elseif id == fn_harpoon then
        if not spawned then spawn_convoy() end
        fire_harpoon_winch()
        return 1
    elseif id == fn_horn then
        sound_war_horn()
        return 1
    elseif id == fn_chase then
        if not spawned then spawn_convoy() end
        if not mounted then toggle_mount() end
        demo_chase = true
        hero_cam_mode = "chase"
        return 1
    elseif id == fn_winch_shot then
        if not spawned then spawn_convoy() end
        fire_harpoon_winch()
        hero_cam_mode = "winch"
        return 1
    end
    return 0
end

function on_event_v02(kind, data)
    if kind == "movement-tick" then
        if data.actor == PLAYER then
            local dt = (data.dt ~= nil and data.dt > 0.0 and data.dt < 0.25) and data.dt or 0.016
            tick_convoy(dt)
        end
    elseif kind == "input-action" and data.pressed then
        if data.name == "convoy.mount" then
            toggle_mount()
        elseif data.name == "convoy.fire" then
            if not spawned then spawn_convoy() end
            fire_autocannon()
        elseif data.name == "convoy.harpoon" then
            if not spawned then spawn_convoy() end
            fire_harpoon_winch()
        elseif data.name == "convoy.horn" then
            sound_war_horn()
        end
    elseif kind == "vehicle-impact" then
        vfx.burst_particles({
            anchor = { world = data.point },
            rate = 0.0,
            burst_count = 20,
            lifetime = 0.45,
            size_start = 7.0,
            size_end = 2.0,
            velocity = { x = data.normal.x * 130.0, y = data.normal.y * 130.0, z = 95.0 },
            gravity = -360.0,
            color_start = { r = 1.0, g = 0.86, b = 0.35 },
            color_end = { r = 1.0, g = 0.24, b = 0.04 },
            alpha = 0.95,
            additive = true,
            emit_radius = 8.0,
        })
    end
end
