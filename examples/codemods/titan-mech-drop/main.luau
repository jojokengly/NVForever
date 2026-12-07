-- Mojave Titan Mech Drop-In — 100% Zero-ESP Code Mods 0.2 Showcase
-- Features:
--   * [G] STANDBY FOR TITANFALL: Orbital drop-pod plummeting from +1200u sky in a
--     blazing orange/white re-entry flame pillar -> ground impact dust shockwave & sparks
--   * Towering 4.2m articulated Mojave Vanguard Titan Mech (mojave_titan.glb):
--     left_leg, right_leg, left_arm, right_arm, shoulder_pod_l, shoulder_pod_r
--   * [F] EMBARK TITAN: Pilot the mech with bipedal stride animation & jump-jet glow
--   * Live Mech Cockpit / Combat HUD + world_to_screen red [LOCKED] target brackets
--     around 3 hostile Raider Combat Drones in Goodsprings
--   * [1] SHOULDER MISSILE SALVO: 6 glowing HDR missile streaks + fiery impacts + damage popups
--   * [2] JUMP-JET BOOST: apply_force vertical burst + thruster flames
--   * 100% clean teardown on `codemod reload titan-mech-drop`

local PLAYER = 0x14

-- Goodsprings showcase clearing (~heading 35 deg)
local BASE_X, BASE_Y, FALLBACK_Z = -68250.0, 5020.0, 8560.0
local FWD_X, FWD_Y = 0.574, 0.819
local RGT_X, RGT_Y = 0.819, -0.574
local MECH_YAW = -0.61

-- Entities & state
local drones_spawned = false
local drones = {} -- { mesh, name, pos, base_z, hp, max_hp, dmg_timer, dmg_text }

local drop_active = false
local drop_pod_mesh = nil
local drop_pos = nil
local drop_ground_z = FALLBACK_Z
local drop_vel_z = 0.0
local drop_flame_emitter = nil
local drop_light = nil
local drop_impact_fx_timer = 0.0
local drop_freeze_impact = false

local titan = nil
local titan_landed = false
local embarked = false
local cam_mode = "none" -- "none" | "drop" | "stand" | "cockpit"
local sim_time = 0.0
local tick_idx = 0
local walk_phase = 0.0
local stomp_cooldown = 0.0

local armor_pct = 100.0
local shield_pct = 100.0
local core_pct = 86.0

local jet_l = nil
local jet_r = nil
local jet_boost_timer = 0.0

local salvo_timer = 0.0
local salvo_light = nil
local salvo_targets = {}

-- HUD groups
local mech_hud = {}
local weapon_hud = {}
local lock_hud = {}
local prompt_hud = {}
local banner_hud = {}
local banner_timer = 0.0

-- Console script functions
local fn_drop = nil
local fn_drop_impact_shot = nil
local fn_stand_ready = nil
local fn_embark = nil
local fn_salvo = nil
local fn_jumpjet = nil

-- ---------------------------------------------------------------------------
-- Math & handle helpers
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

local function ground_at(x, y)
    local h = spatial.sample_terrain_height(x, y)
    if h ~= nil then return h end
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
-- HUD Panels
-- ---------------------------------------------------------------------------

local function show_banner(title_txt, sub_txt, duration, border_col)
    release_group(banner_hud)
    local bc = border_col or { r = 0.22, g = 0.88, b = 1.0, a = 0.96 }
    banner_hud.bg = hud_overlay.draw_rect({
        x = 0.245, y = 0.025, w = 0.485, h = 0.095,
        fill = { r = 0.04, g = 0.07, b = 0.11, a = 0.90 },
        border_color = bc,
        border_width = 2.2,
        z_order = 28,
    })
    banner_hud.title = hud_overlay.draw_text({
        x = 0.26, y = 0.038, text = title_txt,
        font_size = 18.0,
        color = { r = 1.0, g = 0.86, b = 0.28, a = 1.0 },
        shadow = true,
        z_order = 30,
    })
    banner_hud.sub = hud_overlay.draw_text({
        x = 0.26, y = 0.078, text = sub_txt,
        font_size = 13.0,
        color = { r = 0.88, g = 0.96, b = 1.0, a = 0.96 },
        shadow = true,
        z_order = 30,
    })
    banner_timer = duration or 4.5
end

local function update_mech_hud()
    if not embarked then
        release_group(mech_hud)
        release_group(weapon_hud)
        return
    end

    local alive_drones = 0
    for _, d in ipairs(drones) do
        if d.hp > 0 then alive_drones = alive_drones + 1 end
    end

    local armor_lbl = string.format("HULL ARMOR   %d%%", math.floor(armor_pct + 0.5))
    local shield_lbl = string.format("VANGUARD SHIELD   %d%%", math.floor(shield_pct + 0.5))
    local core_lbl = string.format("REACTOR CORE   %d%%   |   JUMP-JET: %s", math.floor(core_pct + 0.5), (jet_boost_timer > 0.0) and "FIRING!" or "READY")

    if mech_hud.bg == nil then
        mech_hud.bg = hud_overlay.draw_rect({
            x = 0.025, y = 0.595, w = 0.41, h = 0.260,
            fill = { r = 0.04, g = 0.07, b = 0.10, a = 0.88 },
            border_color = { r = 0.20, g = 0.90, b = 1.0, a = 0.96 },
            border_width = 2.2,
            z_order = 14,
        })
        mech_hud.title = hud_overlay.draw_text({
            x = 0.04, y = 0.608, text = "MOJAVE VANGUARD TITAN  //  OS v4.2",
            font_size = 16.5, color = { r = 0.28, g = 0.95, b = 1.0, a = 1.0 },
            shadow = true, z_order = 16,
        })
        mech_hud.armor_lbl = hud_overlay.draw_text({
            x = 0.04, y = 0.646, text = armor_lbl,
            font_size = 12.5, color = { r = 0.86, g = 0.96, b = 0.88, a = 0.96 },
            shadow = true, z_order = 16,
        })
        mech_hud.armor_bar = hud_overlay.draw_bar({
            x = 0.04, y = 0.670, w = 0.375, h = 0.016,
            value = armor_pct / 100.0,
            fill = { r = 0.24, g = 0.88, b = 0.44, a = 0.96 },
            bg = { r = 0.12, g = 0.16, b = 0.18, a = 0.88 },
            border_color = { r = 0.24, g = 0.82, b = 0.92, a = 0.90 },
            z_order = 16,
        })
        mech_hud.shield_lbl = hud_overlay.draw_text({
            x = 0.04, y = 0.698, text = shield_lbl,
            font_size = 12.5, color = { r = 0.55, g = 0.94, b = 1.0, a = 0.96 },
            shadow = true, z_order = 16,
        })
        mech_hud.shield_bar = hud_overlay.draw_bar({
            x = 0.04, y = 0.722, w = 0.375, h = 0.016,
            value = shield_pct / 100.0,
            fill = { r = 0.18, g = 0.86, b = 1.0, a = 0.96 },
            bg = { r = 0.10, g = 0.14, b = 0.20, a = 0.88 },
            border_color = { r = 0.24, g = 0.82, b = 0.92, a = 0.90 },
            z_order = 16,
        })
        mech_hud.core_lbl = hud_overlay.draw_text({
            x = 0.04, y = 0.752, text = core_lbl,
            font_size = 12.5, color = { r = 1.0, g = 0.78, b = 0.26, a = 0.98 },
            shadow = true, z_order = 16,
        })
        mech_hud.core_bar = hud_overlay.draw_bar({
            x = 0.04, y = 0.776, w = 0.375, h = 0.016,
            value = core_pct / 100.0,
            fill = { r = 1.0, g = 0.56, b = 0.14, a = 0.96 },
            bg = { r = 0.16, g = 0.14, b = 0.12, a = 0.88 },
            border_color = { r = 0.96, g = 0.64, b = 0.20, a = 0.90 },
            z_order = 16,
        })
        mech_hud.hint = hud_overlay.draw_text({
            x = 0.04, y = 0.812, text = "[W/A/S/D] Walk  [1] Missile Salvo  [2] Jump-Jet  [F] Disembark",
            font_size = 11.8, color = { r = 0.85, g = 0.92, b = 0.96, a = 0.95 },
            shadow = true, z_order = 16,
        })
    else
        hud_overlay.update_text(mech_hud.core_lbl, {
            x = 0.04, y = 0.752, text = core_lbl,
            font_size = 12.5, color = { r = 1.0, g = 0.78, b = 0.26, a = 0.98 },
            shadow = true, z_order = 16,
        })
        hud_overlay.update_bar(mech_hud.core_bar, {
            x = 0.04, y = 0.776, w = 0.375, h = 0.016,
            value = core_pct / 100.0,
            fill = { r = 1.0, g = 0.56, b = 0.14, a = 0.96 },
            bg = { r = 0.16, g = 0.14, b = 0.12, a = 0.88 },
            border_color = { r = 0.96, g = 0.64, b = 0.20, a = 0.90 },
            z_order = 16,
        })
    end

    local lock_txt = string.format("MULTI-LOCK: %d / 3 LOCKED", alive_drones)
    local salvo_txt = (salvo_timer > 0.0) and "SHOULDER SALVO: LAUNCHING!" or "SHOULDER PODS: ARMED [1]"
    local salvo_col = (salvo_timer > 0.0) and { r = 1.0, g = 0.42, b = 0.18, a = 1.0 } or { r = 0.32, g = 0.96, b = 1.0, a = 1.0 }

    if weapon_hud.bg == nil then
        weapon_hud.bg = hud_overlay.draw_rect({
            x = 0.745, y = 0.025, w = 0.235, h = 0.125,
            fill = { r = 0.05, g = 0.06, b = 0.09, a = 0.88 },
            border_color = { r = 1.0, g = 0.24, b = 0.20, a = 0.96 },
            border_width = 2.0,
            z_order = 14,
        })
        weapon_hud.lock = hud_overlay.draw_text({
            x = 0.76, y = 0.040, text = lock_txt,
            font_size = 14.5, color = { r = 1.0, g = 0.32, b = 0.24, a = 1.0 },
            shadow = true, z_order = 16,
        })
        weapon_hud.salvo = hud_overlay.draw_text({
            x = 0.76, y = 0.075, text = salvo_txt,
            font_size = 13.0, color = salvo_col,
            shadow = true, z_order = 16,
        })
        weapon_hud.mode = hud_overlay.draw_text({
            x = 0.76, y = 0.108, text = "NEURAL LINK: PILOT EMBARKED",
            font_size = 11.8, color = { r = 0.84, g = 0.94, b = 0.98, a = 0.94 },
            shadow = true, z_order = 16,
        })
    else
        hud_overlay.update_text(weapon_hud.lock, {
            x = 0.76, y = 0.040, text = lock_txt,
            font_size = 14.5, color = { r = 1.0, g = 0.32, b = 0.24, a = 1.0 },
            shadow = true, z_order = 16,
        })
        hud_overlay.update_text(weapon_hud.salvo, {
            x = 0.76, y = 0.075, text = salvo_txt,
            font_size = 13.0, color = salvo_col,
            shadow = true, z_order = 16,
        })
    end
end

local function update_world_prompts_and_locks(ref_pos)
    -- 1. Floating [F] EMBARK TITAN world prompt when Titan has landed & player not yet embarked
    if titan_landed and not embarked and titan ~= nil then
        local tst = vehicles.get_vehicle_state(titan)
        if tst ~= nil then
            local sp = hud_overlay.world_to_screen({ x = tst.pos.x, y = tst.pos.y, z = tst.pos.z + 208.0 })
            if sp ~= nil and sp.on_screen then
                local w = 0.22
                local bx = math.max(0.04, math.min(0.96 - w, sp.x - w * 0.5))
                local by = math.max(0.14, sp.y - 0.03)
                if prompt_hud.bg == nil then
                    prompt_hud.bg = hud_overlay.draw_rect({
                        x = bx, y = by, w = w, h = 0.056,
                        fill = { r = 0.04, g = 0.08, b = 0.12, a = 0.90 },
                        border_color = { r = 0.24, g = 0.95, b = 1.0, a = 0.98 },
                        border_width = 2.2, z_order = 20,
                    })
                    prompt_hud.txt = hud_overlay.draw_text({
                        x = bx + 0.016, y = by + 0.013, text = "[F] EMBARK TITAN",
                        font_size = 17.5, color = { r = 0.36, g = 0.98, b = 1.0, a = 1.0 },
                        shadow = true, z_order = 22,
                    })
                else
                    hud_overlay.update_rect(prompt_hud.bg, {
                        x = bx, y = by, w = w, h = 0.056,
                        fill = { r = 0.04, g = 0.08, b = 0.12, a = 0.90 },
                        border_color = { r = 0.24, g = 0.95, b = 1.0, a = 0.98 },
                        border_width = 2.2, z_order = 20,
                    })
                    hud_overlay.update_text(prompt_hud.txt, {
                        x = bx + 0.016, y = by + 0.013, text = "[F] EMBARK TITAN",
                        font_size = 17.5, color = { r = 0.36, g = 0.98, b = 1.0, a = 1.0 },
                        shadow = true, z_order = 22,
                    })
                end
            end
        end
    else
        release_group(prompt_hud)
    end

    -- 2. Glowing red [LOCKED] target brackets around all 3 hostile Raider Drones (only when Titan is active, not during drop)!
    if not drones_spawned or ref_pos == nil or drop_active then
        release_group(lock_hud)
        return
    end
    for idx, d in ipairs(drones) do
        local k_bg = "bg_" .. idx
        local k_lbl = "lbl_" .. idx
        local k_bar = "bar_" .. idx
        local k_dmg = "dmg_" .. idx
        local sp = hud_overlay.world_to_screen({ x = d.pos.x, y = d.pos.y, z = d.pos.z + 148.0 })
        if sp ~= nil and sp.on_screen and sp.x > 0.04 and sp.x < 0.96 and sp.y > 0.06 and sp.y < 0.85 then
            local dist_m = math.floor(dist3(ref_pos, d.pos) / 70.0 + 0.5)
            local prefix = embarked and "[LOCKED: " or "[HOSTILE: "
            local lbl_txt = string.format("%s%s - %dm]", prefix, d.name, dist_m)
            local w_box = embarked and 0.245 or 0.235
            local bx = math.max(0.02, math.min(0.98 - w_box, sp.x - w_box * 0.5))
            local by = math.max(0.14, sp.y - 0.055)
            local hp_frac = math.max(0.05, math.min(1.0, d.hp / d.max_hp))
            if lock_hud[k_bg] == nil then
                lock_hud[k_bg] = hud_overlay.draw_rect({
                    x = bx, y = by, w = w_box, h = 0.058,
                    fill = { r = 0.12, g = 0.02, b = 0.02, a = 0.82 },
                    border_color = { r = 1.0, g = 0.18, b = 0.16, a = 0.98 },
                    border_width = 2.0, z_order = 16,
                })
                lock_hud[k_lbl] = hud_overlay.draw_text({
                    x = bx + 0.008, y = by + 0.007, text = lbl_txt,
                    font_size = 12.2, color = { r = 1.0, g = 0.32, b = 0.26, a = 1.0 },
                    shadow = true, z_order = 18,
                })
                lock_hud[k_bar] = hud_overlay.draw_bar({
                    x = bx + 0.008, y = by + 0.034, w = w_box - 0.016, h = 0.013,
                    value = hp_frac,
                    fill = { r = 1.0, g = 0.18, b = 0.14, a = 0.96 },
                    bg = { r = 0.20, g = 0.06, b = 0.06, a = 0.88 },
                    border_color = { r = 1.0, g = 0.34, b = 0.24, a = 0.90 },
                    z_order = 18,
                })
            else
                hud_overlay.update_rect(lock_hud[k_bg], {
                    x = bx, y = by, w = w_box, h = 0.058,
                    fill = { r = 0.12, g = 0.02, b = 0.02, a = 0.82 },
                    border_color = { r = 1.0, g = 0.18, b = 0.16, a = 0.98 },
                    border_width = 2.0, z_order = 16,
                })
                hud_overlay.update_text(lock_hud[k_lbl], {
                    x = bx + 0.008, y = by + 0.007, text = lbl_txt,
                    font_size = 12.2, color = { r = 1.0, g = 0.32, b = 0.26, a = 1.0 },
                    shadow = true, z_order = 18,
                })
                hud_overlay.update_bar(lock_hud[k_bar], {
                    x = bx + 0.008, y = by + 0.034, w = w_box - 0.016, h = 0.013,
                    value = hp_frac,
                    fill = { r = 1.0, g = 0.18, b = 0.14, a = 0.96 },
                    bg = { r = 0.20, g = 0.06, b = 0.06, a = 0.88 },
                    border_color = { r = 1.0, g = 0.34, b = 0.24, a = 0.90 },
                    z_order = 18,
                })
            end

            -- Damage popup when hit by Missile Salvo!
            if d.dmg_timer > 0.0 then
                local dy = math.max(0.06, by - 0.036)
                if lock_hud[k_dmg] == nil then
                    lock_hud[k_dmg] = hud_overlay.draw_text({
                        x = bx + 0.055, y = dy, text = d.dmg_text,
                        font_size = 17.0, color = { r = 1.0, g = 0.88, b = 0.22, a = 1.0 },
                        shadow = true, z_order = 22,
                    })
                else
                    hud_overlay.update_text(lock_hud[k_dmg], {
                        x = bx + 0.055, y = dy, text = d.dmg_text,
                        font_size = 17.0, color = { r = 1.0, g = 0.88, b = 0.22, a = 1.0 },
                        shadow = true, z_order = 22,
                    })
                end
            elseif lock_hud[k_dmg] ~= nil then
                mod_scope.release_handle(lock_hud[k_dmg])
                lock_hud[k_dmg] = nil
            end
        else
            if lock_hud[k_bg] ~= nil then mod_scope.release_handle(lock_hud[k_bg]); lock_hud[k_bg] = nil end
            if lock_hud[k_lbl] ~= nil then mod_scope.release_handle(lock_hud[k_lbl]); lock_hud[k_lbl] = nil end
            if lock_hud[k_bar] ~= nil then mod_scope.release_handle(lock_hud[k_bar]); lock_hud[k_bar] = nil end
            if lock_hud[k_dmg] ~= nil then mod_scope.release_handle(lock_hud[k_dmg]); lock_hud[k_dmg] = nil end
        end
    end
end

-- ---------------------------------------------------------------------------
-- Hostile Raider Drones, Orbital Drop & Titan Actions
-- ---------------------------------------------------------------------------

local function ensure_drones()
    if drones_spawned then return end
    local specs = {
        { name = "RAIDER DRONE 01", fwd = 960.0, side = -460.0 },
        { name = "RAIDER DRONE 02", fwd = 1140.0, side = 30.0 },
        { name = "RAIDER DRONE 03", fwd = 960.0, side = 460.0 },
    }
    -- Face drones back toward Goodsprings drop zone
    local drone_rot = quat_axis_angle(0.0, 0.0, 1.0, MECH_YAW + math.pi)
    for _, sp in ipairs(specs) do
        local dx = BASE_X + FWD_X * sp.fwd + RGT_X * sp.side
        local dy = BASE_Y + FWD_Y * sp.fwd + RGT_Y * sp.side
        local dz = ground_at(dx, dy) + 6.0
        local mh = vfx.spawn_mesh_instance({
            asset = "assets/raider_drone.glb",
            transform = {
                translation = { x = dx, y = dy, z = dz },
                rotation = drone_rot,
                scale = 1.0,
            },
        })
        if mh ~= nil then
            drones[#drones + 1] = {
                mesh = mh,
                name = sp.name,
                pos = { x = dx, y = dy, z = dz },
                base_z = dz,
                hp = 100.0,
                max_hp = 100.0,
                dmg_timer = 0.0,
                dmg_text = "-65 CRIT!",
            }
        end
    end
    drones_spawned = true
    log.info("titan-mech-drop: spawned 3 hostile Raider Combat Drones downrange")
end

local function spawn_titan_at_dropzone()
    if titan ~= nil then return end
    local tx = drop_pos.x
    local ty = drop_pos.y
    local tz = drop_ground_z + 132.0
    local rot = quat_axis_angle(0.0, 0.0, 1.0, MECH_YAW)
    local h, err = vehicles.spawn_vehicle("mojave-titan", { x = tx, y = ty, z = tz }, rot)
    if h == nil then
        log.warn("titan-mech-drop: spawn_vehicle failed: " .. tostring(err and err.message or "unknown"))
        return
    end
    titan = h
    titan_landed = true

    -- Glowing orange back jump-jet idle/boost emitters
    jet_l = vfx.spawn_particle_emitter({
        anchor = { world = { x = tx, y = ty, z = tz + 40.0 } },
        rate = 28.0,
        lifetime = 0.45,
        size_start = 10.0,
        size_end = 26.0,
        velocity = { x = 0.0, y = 0.0, z = -95.0 },
        spread_angle = 0.25,
        gravity = -20.0,
        color_start = { r = 1.0, g = 0.80, b = 0.24 },
        color_end = { r = 1.0, g = 0.28, b = 0.04 },
        alpha = 0.90,
        additive = true,
        emit_radius = 6.0,
    })
    jet_r = vfx.spawn_particle_emitter({
        anchor = { world = { x = tx, y = ty, z = tz + 40.0 } },
        rate = 28.0,
        lifetime = 0.45,
        size_start = 10.0,
        size_end = 26.0,
        velocity = { x = 0.0, y = 0.0, z = -95.0 },
        spread_angle = 0.25,
        gravity = -20.0,
        color_start = { r = 1.0, g = 0.80, b = 0.24 },
        color_end = { r = 1.0, g = 0.28, b = 0.04 },
        alpha = 0.90,
        additive = true,
        emit_radius = 6.0,
    })

    -- Ground impact dust shockwave ring + fiery spark burst!
    for i = 0, 11 do
        local ang = (i / 12.0) * math.pi * 2.0
        local rx = math.cos(ang)
        local ry = math.sin(ang)
        vfx.burst_particles({
            anchor = { world = { x = tx + rx * 65.0, y = ty + ry * 65.0, z = drop_ground_z + 18.0 } },
            rate = 0.0,
            burst_count = 16,
            lifetime = 1.4,
            size_start = 24.0,
            size_end = 78.0,
            velocity = { x = rx * 260.0, y = ry * 260.0, z = 65.0 },
            spread_angle = 0.45,
            gravity = -35.0,
            color_start = { r = 0.92, g = 0.76, b = 0.54 },
            color_end = { r = 0.58, g = 0.46, b = 0.32 },
            alpha = 0.65,
            additive = true,
            emit_radius = 18.0,
        })
    end
    vfx.burst_particles({
        anchor = { world = { x = tx, y = ty, z = drop_ground_z + 32.0 } },
        rate = 0.0,
        burst_count = 85,
        lifetime = 1.1,
        size_start = 22.0,
        size_end = 5.0,
        velocity = { x = 0.0, y = 0.0, z = 240.0 },
        spread_angle = 1.35,
        gravity = -240.0,
        color_start = { r = 1.0, g = 0.90, b = 0.34 },
        color_end = { r = 1.0, g = 0.28, b = 0.04 },
        alpha = 0.98,
        additive = true,
        emit_radius = 45.0,
    })

    audio.play_sound_2d({ asset = "assets/audio/titan_drop.wav" }, 0.95, 1.0)
    show_banner("TITANFALL CONFIRMED  //  MOJAVE VANGUARD READY", "Press [F] to Embark Titan and engage hostile Raider Drones!", 5.0)
    log.info("titan-mech-drop: Mojave Vanguard Titan landed in Goodsprings")
end

local function start_titan_drop(freeze_near_impact)
    ensure_drones()
    if titan ~= nil then
        mod_scope.release_handle(titan)
        titan = nil
        titan_landed = false
        embarked = false
    end
    if drop_pod_mesh ~= nil then
        mod_scope.release_handle(drop_pod_mesh)
        drop_pod_mesh = nil
    end

    local dx = BASE_X + FWD_X * 390.0 + RGT_X * 12.0
    local dy = BASE_Y + FWD_Y * 390.0 + RGT_Y * 12.0
    drop_ground_z = ground_at(dx, dy)
    drop_freeze_impact = freeze_near_impact or false
    local start_z = drop_freeze_impact and (drop_ground_z + 235.0) or (drop_ground_z + 1200.0)
    drop_pos = { x = dx, y = dy, z = start_z }
    drop_vel_z = -780.0
    drop_active = true
    cam_mode = "drop"

    drop_pod_mesh = vfx.spawn_mesh_instance({
        asset = "assets/drop_pod.glb",
        transform = {
            translation = drop_pos,
            rotation = quat_axis_angle(0.0, 0.0, 1.0, MECH_YAW),
            scale = 1.0,
        },
    })
    if drop_flame_emitter ~= nil then mod_scope.release_handle(drop_flame_emitter) end
    drop_flame_emitter = vfx.spawn_particle_emitter({
        anchor = { world = { x = dx, y = dy, z = start_z - 55.0 } },
        rate = 110.0,
        lifetime = 0.85,
        size_start = 34.0,
        size_end = 92.0,
        velocity = { x = 0.0, y = 0.0, z = 240.0 },
        spread_angle = 0.65,
        gravity = 35.0,
        color_start = { r = 1.0, g = 0.86, b = 0.28 },
        color_end = { r = 1.0, g = 0.24, b = 0.04 },
        alpha = 0.96,
        additive = true,
        emit_radius = 42.0,
    })
    if drop_light ~= nil then mod_scope.release_handle(drop_light) end
    drop_light = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = drop_pos },
        color = { r = 1.0, g = 0.54, b = 0.14 },
        intensity = 420.0,
        radius = 640.0,
        casts_shadows = false,
    })

    if drop_freeze_impact then
        -- Dramatic shockwave dust ring erupting right as the drop-pod slams into Goodsprings!
        for i = 0, 11 do
            local ang = (i / 12.0) * math.pi * 2.0
            local rx, ry = math.cos(ang), math.sin(ang)
            vfx.burst_particles({
                anchor = { world = { x = dx + rx * 72.0, y = dy + ry * 72.0, z = drop_ground_z + 18.0 } },
                rate = 0.0,
                burst_count = 18,
                lifetime = 1.8,
                size_start = 28.0,
                size_end = 86.0,
                velocity = { x = rx * 220.0, y = ry * 220.0, z = 75.0 },
                spread_angle = 0.45,
                gravity = -30.0,
                color_start = { r = 0.96, g = 0.78, b = 0.48 },
                color_end = { r = 0.62, g = 0.48, b = 0.32 },
                alpha = 0.72,
                additive = true,
                emit_radius = 22.0,
            })
        end
    end

    audio.play_sound_2d({ asset = "assets/audio/titan_drop.wav" }, 0.90, 1.0)
    show_banner(
        "STANDBY FOR TITANFALL  //  ORBITAL DROP INBOUND!",
        "Mojave Vanguard Drop-Pod breaching atmosphere -- clear the Goodsprings LZ!",
        4.5,
        { r = 1.0, g = 0.56, b = 0.14, a = 0.98 }
    )
    log.info("titan-mech-drop: orbital drop launched from sky")
end

local function complete_drop_to_standing()
    if drop_pod_mesh ~= nil then
        mod_scope.release_handle(drop_pod_mesh)
        drop_pod_mesh = nil
    end
    if drop_flame_emitter ~= nil then
        mod_scope.release_handle(drop_flame_emitter)
        drop_flame_emitter = nil
    end
    if drop_light ~= nil then
        mod_scope.release_handle(drop_light)
        drop_light = nil
    end
    drop_active = false
    drop_freeze_impact = false
    ensure_drones()
    if drop_pos == nil then
        local dx = BASE_X + FWD_X * 390.0 + RGT_X * 12.0
        local dy = BASE_Y + FWD_Y * 390.0 + RGT_Y * 12.0
        drop_ground_z = ground_at(dx, dy)
        drop_pos = { x = dx, y = dy, z = drop_ground_z }
    end
    spawn_titan_at_dropzone()
    cam_mode = "stand"
end

local function toggle_embark()
    if not titan_landed then
        complete_drop_to_standing()
    end
    if titan == nil then return end
    if not embarked then
        local ok = vehicles.mount_actor(titan, 0, PLAYER)
        if ok then
            embarked = true
            cam_mode = "cockpit"
            release_group(prompt_hud)
            show_banner(
                "PILOT EMBARKED  //  ALL SYSTEMS ONLINE",
                "3 Raider Drones locked! Press [1] Shoulder Missile Salvo or [2] Jump-Jet Boost!",
                4.2
            )
            log.info("titan-mech-drop: player embarked Mojave Vanguard Titan")
        end
    else
        embarked = false
        cam_mode = "none"
        vehicles.set_controls(titan, { throttle = 0.0, steer = 0.0, brake = 1.0, handbrake = true })
        vehicles.dismount_actor(titan, PLAYER)
        camera.clear_layer("titan-cam")
        release_group(mech_hud)
        release_group(weapon_hud)
        ui.show_message("Disembarked Mojave Vanguard Titan")
        log.info("titan-mech-drop: player disembarked")
    end
end

local function fire_missile_salvo()
    if not titan_landed then complete_drop_to_standing() end
    if not embarked then toggle_embark() end
    if titan == nil then return end
    local tst = vehicles.get_vehicle_state(titan)
    if tst == nil then return end

    salvo_timer = 2.0
    salvo_targets = {}
    core_pct = math.max(25.0, core_pct - 18.0)

    for idx, d in ipairs(drones) do
        d.hp = math.max(15.0, d.hp - 65.0)
        d.dmg_timer = 2.2
        d.dmg_text = (idx == 2) and "-85 CRIT!" or "-65 HIT!"
        local hit_pt = { x = d.pos.x, y = d.pos.y, z = d.pos.z + 92.0 }
        salvo_targets[idx] = hit_pt

        -- Massive fiery explosion burst at each locked Raider Drone!
        vfx.burst_particles({
            anchor = { world = hit_pt },
            rate = 0.0,
            burst_count = 68,
            lifetime = 1.25,
            size_start = 28.0,
            size_end = 86.0,
            velocity = { x = 0.0, y = 0.0, z = 140.0 },
            spread_angle = 1.45,
            gravity = -90.0,
            color_start = { r = 1.0, g = 0.88, b = 0.30 },
            color_end = { r = 1.0, g = 0.22, b = 0.04 },
            alpha = 0.96,
            additive = true,
            emit_radius = 28.0,
        })
    end

    if salvo_light ~= nil then
        mod_scope.release_handle(salvo_light)
        salvo_light = nil
    end
    if salvo_targets[2] ~= nil then
        salvo_light = vfx.spawn_dynamic_light({
            kind = "point",
            anchor = { world = salvo_targets[2] },
            color = { r = 1.0, g = 0.56, b = 0.14 },
            intensity = 420.0,
            radius = 560.0,
            casts_shadows = false,
        })
    end

    audio.play_sound_2d({ asset = "assets/audio/missile_salvo.wav" }, 0.95, 1.0)
    show_banner(
        "SHOULDER MISSILE SALVO  //  FOX-3 MULTI-LOCK IMPACT!",
        "6 Vanguard Micro-Missiles impacting Raider Drones 01-03!",
        3.5,
        { r = 1.0, g = 0.38, b = 0.16, a = 0.98 }
    )
    log.info("titan-mech-drop: fired shoulder missile salvo at 3 locked targets")
end

local function trigger_jumpjet()
    if titan == nil or not embarked then return end
    local tst = vehicles.get_vehicle_state(titan)
    if tst == nil then return end
    local fwd = rotate_vec(tst.rot, 0.0, 1.0, 0.0)
    vehicles.apply_force(titan, { x = fwd.x * 38000.0, y = fwd.y * 38000.0, z = 185000.0 }, { x = 0.0, y = 0.0, z = 0.0 })
    jet_boost_timer = 1.1
    audio.play_sound_2d({ asset = "assets/audio/mech_stomp.wav" }, 0.85, 1.25)
    log.info("titan-mech-drop: fired jump-jet boost")
end

-- ---------------------------------------------------------------------------
-- Per-Tick Update
-- ---------------------------------------------------------------------------

local function tick_mech(dt)
    sim_time = sim_time + dt
    tick_idx = tick_idx + 1
    local phase = tick_idx % 4
    if banner_timer > 0.0 then
        banner_timer = banner_timer - dt
        if banner_timer <= 0.0 then release_group(banner_hud) end
    end

    -- Subtle hover/combat sway on Raider Drones + damage timer decay (staggered)
    if phase == 0 then
        local drone_rot = quat_axis_angle(0.0, 0.0, 1.0, MECH_YAW + math.pi)
        for idx, d in ipairs(drones) do
            if d.dmg_timer > 0.0 then d.dmg_timer = d.dmg_timer - dt * 4.0 end
            local bob = math.sin(sim_time * 2.4 + idx * 1.3) * 4.0
            d.pos.z = d.base_z + bob
            vfx.update_mesh_instance(d.mesh, {
                translation = d.pos,
                rotation = drone_rot,
                scale = 1.0,
            }, true)
        end
    end

    -- 1. Orbital Drop-Pod Descent & Re-Entry Flame Pillar!
    if drop_active and drop_pos ~= nil then
        if not drop_freeze_impact then
            drop_pos.z = drop_pos.z + drop_vel_z * dt
        else
            -- Gentle shudder right before impact for crisp screenshot framing
            drop_pos.z = drop_ground_z + 185.0 + math.sin(sim_time * 28.0) * 6.0
        end

        if drop_pod_mesh ~= nil then
            vfx.update_mesh_instance(drop_pod_mesh, {
                translation = drop_pos,
                rotation = quat_axis_angle(0.0, 0.0, 1.0, MECH_YAW + sim_time * 1.4),
                scale = 1.0,
            }, true)
        end

        -- Blazing orange & white-hot vertical orbital re-entry pillar!
        local sky_top = { x = drop_pos.x, y = drop_pos.y, z = drop_pos.z + 1150.0 }
        local pod_nose = { x = drop_pos.x, y = drop_pos.y, z = drop_pos.z - 88.0 }
        local pulse = 0.85 + 0.15 * math.sin(sim_time * 36.0)
        vfx.draw_beam({
            start = { world = sky_top },
            ["end"] = { world = pod_nose },
            width = 78.0 * pulse,
            color = { r = 4.5, g = 1.65, b = 0.18 },
            alpha = 0.88,
            sag = 0.0,
            segments = 4,
            emissive = true,
        })
        vfx.draw_beam({
            start = { world = sky_top },
            ["end"] = { world = pod_nose },
            width = 34.0 * pulse,
            color = { r = 6.5, g = 5.4, b = 2.4 },
            alpha = 1.0,
            sag = 0.0,
            segments = 4,
            emissive = true,
        })

        if drop_flame_emitter ~= nil then
            vfx.update_particle_emitter(drop_flame_emitter, {
                anchor = { world = { x = drop_pos.x, y = drop_pos.y, z = drop_pos.z - 64.0 } },
                rate = 125.0,
                lifetime = 0.85,
                size_start = 36.0,
                size_end = 96.0,
                velocity = { x = 0.0, y = 0.0, z = 250.0 },
                spread_angle = 0.70,
                gravity = 35.0,
                color_start = { r = 1.0, g = 0.88, b = 0.30 },
                color_end = { r = 1.0, g = 0.24, b = 0.04 },
                alpha = 0.96,
                additive = true,
                emit_radius = 48.0,
            })
        end
        if drop_light ~= nil then
            vfx.update_light(drop_light, {
                kind = "point",
                anchor = { world = drop_pos },
                color = { r = 1.0, g = 0.56, b = 0.16 },
                intensity = 460.0,
                radius = 720.0,
                casts_shadows = false,
            })
        end

        -- Cinematic low-angle sky-strike camera framing the drop pillar & Goodsprings LZ
        if cam_mode == "drop" then
            local cam_p = {
                x = drop_pos.x - FWD_X * 430.0 - RGT_X * 140.0,
                y = drop_pos.y - FWD_Y * 430.0 - RGT_Y * 140.0,
                z = drop_ground_z + 115.0,
            }
            local aim_p = { x = drop_pos.x, y = drop_pos.y, z = drop_ground_z + 230.0 }
            camera.set_layer(
                { name = "titan-cam", priority = 55, weight = 1.0, mode = "override" },
                { override_pos = cam_p, look_at = aim_p, fov_offset = 10.0 }
            )
        end

        if not drop_freeze_impact and drop_pos.z <= drop_ground_z + 110.0 then
            complete_drop_to_standing()
        end
        update_world_prompts_and_locks(drop_pos)
        return
    end

    -- 2. Towering Articulated Mojave Vanguard Titan Mech
    if titan ~= nil and titan_landed then
        local tst = vehicles.get_vehicle_state(titan)
        if tst == nil then return end

        local move_y = 0.0
        local steer_x = 0.0
        if embarked then
            move_y = input.axis("move-y") or 0.0
            steer_x = input.axis("move-x") or 0.0
            vehicles.set_controls(titan, {
                throttle = move_y,
                steer = steer_x,
                brake = (math.abs(move_y) < 0.05 and math.abs(steer_x) < 0.05) and 0.70 or 0.0,
                handbrake = false,
            })
        else
            vehicles.set_controls(titan, { throttle = 0.0, steer = 0.0, brake = 1.0, handbrake = true })
        end

        -- Active bipedal gyro-stabilizer + crisp bipedal yaw pivot torque so the 4.2m Titan
        -- stays bolt upright and turns smoothly both in place and while striding.
        local up = rotate_vec(tst.rot, 0.0, 0.0, 1.0)
        local gx = up.y * 550000.0 - tst.angular_vel.x * 120000.0
        local gy = -up.x * 550000.0 - tst.angular_vel.y * 120000.0
        local gz = if embarked and math.abs(steer_x) > 0.05
            then (-steer_x * 260000.0 - tst.angular_vel.z * 95000.0)
            else (-tst.angular_vel.z * 110000.0)
        vehicles.apply_torque(titan, { x = gx, y = gy, z = gz })

        -- Bipedal leg & arm articulation!
        local speed_factor = math.min(1.0, tst.speed_kmh / 18.0)
        local turn_factor = math.min(1.0, math.abs(tst.angular_vel.z) / 1.2)
        local stride_factor = math.max(speed_factor, turn_factor * 0.6)
        if stride_factor > 0.08 then
            walk_phase = walk_phase + dt * (4.5 + stride_factor * 3.5)
            stomp_cooldown = stomp_cooldown - dt
            if stomp_cooldown <= 0.0 then
                stomp_cooldown = 0.65
                audio.play_sound_3d({ asset = "assets/audio/mech_stomp.wav" }, tst.pos, 0.72, 1.0, 120.0, 1200.0)
            end
        end
        local leg_swing = (stride_factor > 0.08) and (math.sin(walk_phase) * 0.42 * stride_factor) or 0.0
        local arm_idle = math.sin(sim_time * 1.8) * 0.05
        local pod_pitch = (salvo_timer > 0.0) and 0.28 or 0.06

        vehicles.set_part_transform(titan, "left_leg", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(1.0, 0.0, 0.0, leg_swing), { x = 1.0, y = 1.0, z = 1.0 })
        vehicles.set_part_transform(titan, "right_leg", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(1.0, 0.0, 0.0, -leg_swing), { x = 1.0, y = 1.0, z = 1.0 })
        vehicles.set_part_transform(titan, "left_arm", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(1.0, 0.0, 0.0, -leg_swing * 0.4 + arm_idle + 0.14), { x = 1.0, y = 1.0, z = 1.0 })
        vehicles.set_part_transform(titan, "right_arm", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(1.0, 0.0, 0.0, leg_swing * 0.4 - arm_idle + 0.14), { x = 1.0, y = 1.0, z = 1.0 })
        vehicles.set_part_transform(titan, "shoulder_pod_l", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(1.0, 0.0, 0.0, pod_pitch), { x = 1.0, y = 1.0, z = 1.0 })
        vehicles.set_part_transform(titan, "shoulder_pod_r", { x = 0.0, y = 0.0, z = 0.0 }, quat_axis_angle(1.0, 0.0, 0.0, pod_pitch), { x = 1.0, y = 1.0, z = 1.0 })

        -- Back jump-jet thruster flames
        if jet_boost_timer > 0.0 then jet_boost_timer = jet_boost_timer - dt end
        local j_rate = (jet_boost_timer > 0.0) and 115.0 or (embarked and 45.0 or 22.0)
        if jet_l ~= nil then
            local jl = rotate_vec(tst.rot, -42.0, -70.0, 42.0)
            vfx.update_particle_emitter(jet_l, {
                anchor = { world = { x = tst.pos.x + jl.x, y = tst.pos.y + jl.y, z = tst.pos.z + jl.z } },
                rate = j_rate,
                lifetime = 0.45,
                size_start = 11.0,
                size_end = 30.0,
                velocity = { x = 0.0, y = 0.0, z = -110.0 },
                spread_angle = 0.25,
                gravity = -20.0,
                color_start = { r = 1.0, g = 0.82, b = 0.26 },
                color_end = { r = 1.0, g = 0.26, b = 0.04 },
                alpha = 0.92,
                additive = true,
                emit_radius = 6.0,
            })
        end
        if jet_r ~= nil then
            local jr = rotate_vec(tst.rot, 42.0, -70.0, 42.0)
            vfx.update_particle_emitter(jet_r, {
                anchor = { world = { x = tst.pos.x + jr.x, y = tst.pos.y + jr.y, z = tst.pos.z + jr.z } },
                rate = j_rate,
                lifetime = 0.45,
                size_start = 11.0,
                size_end = 30.0,
                velocity = { x = 0.0, y = 0.0, z = -110.0 },
                spread_angle = 0.25,
                gravity = -20.0,
                color_start = { r = 1.0, g = 0.82, b = 0.26 },
                color_end = { r = 1.0, g = 0.26, b = 0.04 },
                alpha = 0.92,
                additive = true,
                emit_radius = 6.0,
            })
        end

        -- Active Shoulder Missile Salvo glowing HDR streaks!
        if salvo_timer > 0.0 then
            salvo_timer = salvo_timer - dt
            local pod_l_off = rotate_vec(tst.rot, -64.0, 12.0, 178.0)
            local pod_r_off = rotate_vec(tst.rot, 64.0, 12.0, 178.0)
            local p_l = { x = tst.pos.x + pod_l_off.x, y = tst.pos.y + pod_l_off.y, z = tst.pos.z + pod_l_off.z }
            local p_r = { x = tst.pos.x + pod_r_off.x, y = tst.pos.y + pod_r_off.y, z = tst.pos.z + pod_r_off.z }
            local pulse = 0.78 + 0.22 * math.sin(sim_time * 38.0)
            for idx, tgt in ipairs(salvo_targets) do
                local orig = (idx == 1) and p_l or ((idx == 3) and p_r or ((idx == 2) and p_l or p_r))
                -- Arcing missile streak (negative sag arcs UPWARD like a real missile salvo!)
                vfx.draw_beam({
                    start = { world = orig },
                    ["end"] = { world = tgt },
                    width = 16.0 * pulse,
                    color = { r = 4.6, g = 1.8, b = 0.20 },
                    alpha = 0.94,
                    sag = -65.0,
                    segments = 10,
                    emissive = true,
                })
                vfx.draw_beam({
                    start = { world = orig },
                    ["end"] = { world = tgt },
                    width = 7.5 * pulse,
                    color = { r = 6.5, g = 5.6, b = 2.0 },
                    alpha = 1.0,
                    sag = -65.0,
                    segments = 10,
                    emissive = true,
                })
                -- Second twin salvo from right shoulder to center target
                if idx == 2 then
                    vfx.draw_beam({
                        start = { world = p_r },
                        ["end"] = { world = tgt },
                        width = 14.0 * pulse,
                        color = { r = 4.2, g = 1.6, b = 0.22 },
                        alpha = 0.90,
                        sag = -85.0,
                        segments = 10,
                        emissive = true,
                    })
                end
            end
            if salvo_timer <= 0.0 and salvo_light ~= nil then
                mod_scope.release_handle(salvo_light)
                salvo_light = nil
            end
        end

        -- Camera framing modes (horizontal yaw-projected + terrain-clamped so it NEVER clips underground!)
        local tfwd = rotate_vec(tst.rot, 0.0, 1.0, 0.0)
        local flen = math.max(0.001, math.sqrt(tfwd.x * tfwd.x + tfwd.y * tfwd.y))
        local fx, fy = tfwd.x / flen, tfwd.y / flen
        local rx, ry = fy, -fx
        local function set_titan_cam(sx, sf, sz, ax, af, az, fov)
            local cx = tst.pos.x + rx * sx + fx * sf
            local cy = tst.pos.y + ry * sx + fy * sf
            local cz = math.max(tst.pos.z + sz, ground_at(cx, cy) + 75.0)
            local lx = tst.pos.x + rx * ax + fx * af
            local ly = tst.pos.y + ry * ax + fy * af
            local lz = tst.pos.z + az
            camera.set_layer(
                { name = "titan-cam", priority = 55, weight = 1.0, mode = "override" },
                { override_pos = { x = cx, y = cy, z = cz }, look_at = { x = lx, y = ly, z = lz }, fov_offset = fov }
            )
        end
        if cam_mode == "stand" then
            -- Hero front-3/4 framing of the towering 4.2m Mojave Titan with glowing cyan visor + [F] EMBARK prompt!
            set_titan_cam(-235.0, 380.0, 95.0, 10.0, 0.0, 68.0, 6.0)
        elseif cam_mode == "cockpit" and embarked then
            -- Dramatic over-the-shoulder Titan combat camera showing shoulders/missile pods + all 3 locked Raider Drones!
            set_titan_cam(-105.0, -340.0, 210.0, 15.0, 560.0, 75.0, 12.0)
        end

        if phase == 1 then
            update_mech_hud()
        elseif phase == 3 then
            update_world_prompts_and_locks(tst.pos)
        end
    end
end

-- ---------------------------------------------------------------------------
-- Mod Lifecycle & Events
-- ---------------------------------------------------------------------------

function on_init()
    -- Define the Mojave Vanguard Titan with wide rock-solid low-COM stance so it stays 100% upright!
    local function mk_foot(x, y, steerable)
        return {
            mount = { x = x, y = y, z = -102.0 },
            radius = 28.0,
            travel = 22.0,
            stiffness = 88000.0,
            damping = 14000.0,
            steerable = steerable,
            driven = true,
            max_steer_rad = 0.65,
            grip = 3.2,
        }
    end
    assert(vehicles.define_vehicle({
        vehicle_key = "mojave-titan",
        name = "Mojave Vanguard Titan",
        asset = "assets/mojave_titan.glb",
        drive_kind = "wheeled",
        mass = 3600.0,
        half_extents = { x = 84.0, y = 84.0, z = 28.0 },
        com_offset = { x = 0.0, y = 0.0, z = -96.0 },
        wheels = {
            mk_foot(-92.0, 82.0, true),
            mk_foot(92.0, 82.0, true),
            mk_foot(-92.0, -82.0, false),
            mk_foot(92.0, -82.0, false),
        },
        seats = {
            { role = "driver", local_pos = { x = 0.0, y = 10.0, z = 96.0 }, exit_offset = { x = 0.0, y = 145.0, z = -40.0 } },
        },
        tuning = {
            engine_force = 155000.0,
            brake_force = 110000.0,
            max_speed_units = 720.0,
            anti_roll = 140000.0,
            linear_drag = 0.35,
            angular_drag = 3.5,
        },
    }))

    events_v02.subscribe("movement-tick")
    events_v02.subscribe("input-action")

    input.register_action("titan.drop", "KeyG")
    input.register_action("titan.embark", "KeyF")
    input.register_action("titan.salvo", "Digit1")
    input.register_action("titan.jumpjet", "Digit2")

    fn_drop = script.register_function("Titan_Drop", {}, "int")
    fn_drop_impact_shot = script.register_function("Titan_DropImpactShot", {}, "int")
    fn_stand_ready = script.register_function("Titan_StandReady", {}, "int")
    fn_embark = script.register_function("Titan_Embark", {}, "int")
    fn_salvo = script.register_function("Titan_Salvo", {}, "int")
    fn_jumpjet = script.register_function("Titan_JumpJet", {}, "int")

    log.info("titan-mech-drop: initialized (Code Mods 0.2 Zero-ESP Mojave Titan ready)")
end

function on_call(id, args, ctx)
    if id == fn_drop then
        start_titan_drop(false)
        return 1
    elseif id == fn_drop_impact_shot then
        start_titan_drop(true)
        return 1
    elseif id == fn_stand_ready then
        complete_drop_to_standing()
        return 1
    elseif id == fn_embark then
        toggle_embark()
        return 1
    elseif id == fn_salvo then
        fire_missile_salvo()
        return 1
    elseif id == fn_jumpjet then
        trigger_jumpjet()
        return 1
    end
    return 0
end

function on_event_v02(kind, data)
    if kind == "movement-tick" then
        if data.actor == PLAYER then
            local dt = (data.dt ~= nil and data.dt > 0.0 and data.dt < 0.25) and data.dt or 0.016
            tick_mech(dt)
        end
    elseif kind == "input-action" and data.pressed then
        if data.name == "titan.drop" then
            start_titan_drop(false)
        elseif data.name == "titan.embark" then
            toggle_embark()
        elseif data.name == "titan.salvo" then
            fire_missile_salvo()
        elseif data.name == "titan.jumpjet" then
            trigger_jumpjet()
        end
    end
end
