-- Mojave-mon: Catch, Fly & Battle in the Mojave
-- 100% Zero-ESP Code Mods 0.2 Luau showcase:
--   1. Wild Sparkgecko encounter + world-to-screen nameplate + Mojave Ball capture ([G])
--   2. Flyable Ignisaur flame drake (VtolAircraft) with articulated flapping wings,
--      tail-flame particles & dynamic light, chase camera, Flight HUD, and Fireball ([F] / [B])
--   3. Ace Trainer Rex (Zero-ESP NPC + dialogue) & Cactosaur rival battle with
--      4-move 2D Battle HUD, super-effective Flamethrower VFX, and Ember Badge ([T] / [E] / [1-4])
--   4. Mojave-mon PC Box RobCo Terminal ([P]) & Zero-ESP Pip-Boy Quest ("Mojave-mon: Mojave League")
--   5. 100% clean teardown on `codemod reload mojave-mon`

local PLAYER = 0x00000014
local WORLD_MOJAVE = 0x000DA726

-- Goodsprings showcase clearing (facing ~35 deg toward Prospector Saloon / road)
local BASE_X, BASE_Y, FALLBACK_Z = -68250.0, 5020.0, 8560.0
local FX, FY = 0.574, 0.819
local RX, RY = 0.819, -0.574

-- Runtime forms & console function IDs
local rex_npc_base = nil
local fn_setup = nil
local fn_catch = nil
local fn_fly = nil
local fn_fireball = nil
local fn_battle = nil
local fn_attack1 = nil
local fn_pc_box = nil

-- World entities & handles
local world_spawned = false
local ignisaur = nil
local ignisaur_mounted = false
local demo_fly_active = false
local demo_fly_timer = 0.0

local spark_mesh = nil
local spark_pos = nil
local spark_caught = false
local spark_emitter = nil

local ball_mesh = nil
local ball_anim_t = 0.0
local ball_active = false
local ball_start = nil
local ball_target = nil
local ball_flash_light = nil

local rex_ref = nil
local rex_pos = nil
local cacto_mesh = nil
local cacto_pos = nil

local drake_flame_emitter = nil
local drake_flame_light = nil
local battle_flash_light = nil
local battle_vfx_timer = 0.0
local battle_beam_a = nil
local battle_beam_b = nil

local active_terminal = nil
local sim_time = 0.0
local wing_phase = 0.0

-- Trainer Battle state
local battle_active = false
local battle_victory = false
local ember_badge_earned = false
local igni_hp = 120
local igni_max_hp = 120
local cacto_hp = 45
local cacto_max_hp = 45
local battle_log_1 = "Ace Trainer Rex sent out CACTOSAUR Lv.14!"
local battle_log_2 = "Choose a move: [1] Flamethrower  [2] Thunderbolt  [3] Wing Slash  [4] Mojave Ball"

-- HUD handle groups
local party_hud = {}
local world_hud = {}
local flight_hud = {}
local battle_hud = {}
local banner_hud = {}
local banner_timer = 0.0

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
    if h ~= nil then
        return h
    end
    return FALLBACK_Z
end

local function release_group(tbl)
    for k, h in pairs(tbl) do
        if h ~= nil then
            mod_scope.release_handle(h)
        end
        tbl[k] = nil
    end
end

local function set_banner(title_text, sub_text, duration)
    release_group(banner_hud)
    banner_hud.bg = hud_overlay.draw_rect({
        x = 0.23, y = 0.785, w = 0.54, h = 0.11,
        fill = { r = 0.06, g = 0.08, b = 0.12, a = 0.90 },
        border_color = { r = 1.0, g = 0.82, b = 0.22, a = 0.96 },
        border_width = 2.5,
        z_order = 30,
    })
    banner_hud.title = hud_overlay.draw_text({
        x = 0.25, y = 0.800, text = title_text,
        font_size = 19.0,
        color = { r = 1.0, g = 0.88, b = 0.28, a = 1.0 },
        shadow = true, z_order = 32,
    })
    banner_hud.sub = hud_overlay.draw_text({
        x = 0.25, y = 0.844, text = sub_text,
        font_size = 14.0,
        color = { r = 0.92, g = 0.96, b = 1.0, a = 1.0 },
        shadow = true, z_order = 32,
    })
    banner_timer = duration or 5.0
end

-- ---------------------------------------------------------------------------
-- Party HUD (top-right compact roster — clear of Fallout's top-left toast)
-- ---------------------------------------------------------------------------

local function refresh_party_hud()
    if not world_spawned or battle_active then
        release_group(party_hud)
        return
    end
    local slot2 = spark_caught and "2. SPARKGECKO Lv.12 [ELEC]  CAUGHT!" or "2. [Wild Sparkgecko nearby - Press G]"
    local slot2_col = spark_caught and { r = 0.35, g = 0.96, b = 1.0, a = 1.0 } or { r = 0.78, g = 0.82, b = 0.86, a = 0.92 }
    local badge_txt = ember_badge_earned and "BADGES: Goodsprings Ember Badge" or "KEYS: [G] Catch  [F] Fly  [T] Battle  [P] PC"

    if party_hud.bg == nil then
        party_hud.bg = hud_overlay.draw_rect({
            x = 0.615, y = 0.025, w = 0.365, h = 0.145,
            fill = { r = 0.05, g = 0.07, b = 0.11, a = 0.86 },
            border_color = { r = 0.96, g = 0.56, b = 0.16, a = 0.95 },
            border_width = 2.0,
            z_order = 10,
        })
        party_hud.title = hud_overlay.draw_text({
            x = 0.628, y = 0.038, text = "MOJAVE-MON PARTY",
            font_size = 15.5, color = { r = 1.0, g = 0.82, b = 0.24, a = 1.0 },
            shadow = true, z_order = 12,
        })
        party_hud.s1 = hud_overlay.draw_text({
            x = 0.628, y = 0.070, text = "1. IGNISAUR Lv.36 [FIRE/FLY]  HP 120/120",
            font_size = 13.5, color = { r = 1.0, g = 0.64, b = 0.26, a = 1.0 },
            shadow = true, z_order = 12,
        })
        party_hud.s2 = hud_overlay.draw_text({
            x = 0.628, y = 0.100, text = slot2,
            font_size = 13.5, color = slot2_col,
            shadow = true, z_order = 12,
        })
        party_hud.hint = hud_overlay.draw_text({
            x = 0.628, y = 0.132, text = badge_txt,
            font_size = 11.5, color = { r = 0.85, g = 0.90, b = 0.95, a = 0.92 },
            shadow = true, z_order = 12,
        })
    else
        hud_overlay.update_text(party_hud.s2, {
            x = 0.628, y = 0.100, text = slot2,
            font_size = 13.5, color = slot2_col,
            shadow = true, z_order = 12,
        })
        hud_overlay.update_text(party_hud.hint, {
            x = 0.628, y = 0.132, text = badge_txt,
            font_size = 11.5, color = { r = 0.85, g = 0.90, b = 0.95, a = 0.92 },
            shadow = true, z_order = 12,
        })
    end
end

-- ---------------------------------------------------------------------------
-- World-to-screen nameplates (Sparkgecko HP bar & Ace Trainer Rex "!" badge)
-- ---------------------------------------------------------------------------

local function update_world_nameplates()
    if not world_spawned or ignisaur_mounted or battle_active then
        release_group(world_hud)
        return
    end

    -- 1. Wild Sparkgecko floating nameplate & HP bar (left-aligned inside box)
    if spark_pos ~= nil and not spark_caught then
        local sp = hud_overlay.world_to_screen({ x = spark_pos.x, y = spark_pos.y, z = spark_pos.z + 108.0 })
        if sp ~= nil and sp.on_screen and sp.x > 0.06 and sp.x < 0.94 and sp.y > 0.08 and sp.y < 0.88 then
            local bx = math.max(0.02, math.min(0.73, sp.x - 0.125))
            local by = sp.y - 0.058
            if world_hud.sp_bg == nil then
                world_hud.sp_bg = hud_overlay.draw_rect({
                    x = bx, y = by, w = 0.25, h = 0.068,
                    fill = { r = 0.06, g = 0.08, b = 0.12, a = 0.86 },
                    border_color = { r = 1.0, g = 0.86, b = 0.18, a = 0.95 },
                    border_width = 1.8, z_order = 14,
                })
                world_hud.sp_lbl = hud_overlay.draw_text({
                    x = bx + 0.012, y = by + 0.008, text = "SPARKGECKO  Lv.12 [ELEC]",
                    font_size = 13.0,
                    color = { r = 1.0, g = 0.92, b = 0.30, a = 1.0 },
                    shadow = true, z_order = 16,
                })
                world_hud.sp_bar = hud_overlay.draw_bar({
                    x = bx + 0.012, y = by + 0.038, w = 0.226, h = 0.016,
                    value = 1.0,
                    fill = { r = 0.25, g = 0.90, b = 0.38, a = 0.96 },
                    bg = { r = 0.14, g = 0.16, b = 0.18, a = 0.88 },
                    border_color = { r = 0.95, g = 0.85, b = 0.30, a = 0.90 },
                    z_order = 16,
                })
            else
                hud_overlay.update_rect(world_hud.sp_bg, {
                    x = bx, y = by, w = 0.25, h = 0.068,
                    fill = { r = 0.06, g = 0.08, b = 0.12, a = 0.86 },
                    border_color = { r = 1.0, g = 0.86, b = 0.18, a = 0.95 },
                    border_width = 1.8, z_order = 14,
                })
                hud_overlay.update_text(world_hud.sp_lbl, {
                    x = bx + 0.012, y = by + 0.008, text = "SPARKGECKO  Lv.12 [ELEC]",
                    font_size = 13.0,
                    color = { r = 1.0, g = 0.92, b = 0.30, a = 1.0 },
                    shadow = true, z_order = 16,
                })
                hud_overlay.update_bar(world_hud.sp_bar, {
                    x = bx + 0.012, y = by + 0.038, w = 0.226, h = 0.016,
                    value = 1.0,
                    fill = { r = 0.25, g = 0.90, b = 0.38, a = 0.96 },
                    bg = { r = 0.14, g = 0.16, b = 0.18, a = 0.88 },
                    border_color = { r = 0.95, g = 0.85, b = 0.30, a = 0.90 },
                    z_order = 16,
                })
            end
        end
    else
        if world_hud.sp_bg ~= nil then mod_scope.release_handle(world_hud.sp_bg); world_hud.sp_bg = nil end
        if world_hud.sp_lbl ~= nil then mod_scope.release_handle(world_hud.sp_lbl); world_hud.sp_lbl = nil end
        if world_hud.sp_bar ~= nil then mod_scope.release_handle(world_hud.sp_bar); world_hud.sp_bar = nil end
    end

    -- 2. Ace Trainer Rex floating "!" Challenge badge (left-aligned inside box)
    if rex_pos ~= nil then
        local rp = hud_overlay.world_to_screen({ x = rex_pos.x, y = rex_pos.y, z = rex_pos.z + 148.0 })
        if rp ~= nil and rp.on_screen and rp.x > 0.06 and rp.x < 0.94 and rp.y > 0.08 and rp.y < 0.88 then
            local rx_box = math.max(0.02, math.min(0.76, rp.x - 0.11))
            local ry_box = rp.y - 0.060
            local ex_box = rx_box + 0.092
            if world_hud.rex_badge == nil then
                world_hud.rex_badge = hud_overlay.draw_rect({
                    x = ex_box, y = ry_box - 0.044, w = 0.036, h = 0.040,
                    fill = { r = 0.92, g = 0.16, b = 0.16, a = 0.94 },
                    border_color = { r = 1.0, g = 0.95, b = 0.80, a = 1.0 },
                    border_width = 2.0, z_order = 15,
                })
                world_hud.rex_excl = hud_overlay.draw_text({
                    x = ex_box + 0.013, y = ry_box - 0.040, text = "!",
                    font_size = 24.0,
                    color = { r = 1.0, g = 0.98, b = 0.90, a = 1.0 },
                    shadow = true, z_order = 17,
                })
                world_hud.rex_bg = hud_overlay.draw_rect({
                    x = rx_box, y = ry_box, w = 0.22, h = 0.044,
                    fill = { r = 0.08, g = 0.06, b = 0.12, a = 0.86 },
                    border_color = { r = 0.96, g = 0.30, b = 0.35, a = 0.95 },
                    border_width = 1.6, z_order = 14,
                })
                world_hud.rex_lbl = hud_overlay.draw_text({
                    x = rx_box + 0.014, y = ry_box + 0.010, text = "ACE TRAINER REX  [T]",
                    font_size = 13.0,
                    color = { r = 1.0, g = 0.86, b = 0.86, a = 1.0 },
                    shadow = true, z_order = 16,
                })
            else
                hud_overlay.update_rect(world_hud.rex_badge, {
                    x = ex_box, y = ry_box - 0.044, w = 0.036, h = 0.040,
                    fill = { r = 0.92, g = 0.16, b = 0.16, a = 0.94 },
                    border_color = { r = 1.0, g = 0.95, b = 0.80, a = 1.0 },
                    border_width = 2.0, z_order = 15,
                })
                hud_overlay.update_text(world_hud.rex_excl, {
                    x = ex_box + 0.013, y = ry_box - 0.040, text = "!",
                    font_size = 24.0,
                    color = { r = 1.0, g = 0.98, b = 0.90, a = 1.0 },
                    shadow = true, z_order = 17,
                })
                hud_overlay.update_rect(world_hud.rex_bg, {
                    x = rx_box, y = ry_box, w = 0.22, h = 0.044,
                    fill = { r = 0.08, g = 0.06, b = 0.12, a = 0.86 },
                    border_color = { r = 0.96, g = 0.30, b = 0.35, a = 0.95 },
                    border_width = 1.6, z_order = 14,
                })
                hud_overlay.update_text(world_hud.rex_lbl, {
                    x = rx_box + 0.014, y = ry_box + 0.010, text = "ACE TRAINER REX  [T]",
                    font_size = 13.0,
                    color = { r = 1.0, g = 0.86, b = 0.86, a = 1.0 },
                    shadow = true, z_order = 16,
                })
            end
        end
    end
end

-- ---------------------------------------------------------------------------
-- Flight HUD (while mounted on Ignisaur)
-- ---------------------------------------------------------------------------

local function update_flight_hud(alt_m, speed_kmh)
    if not ignisaur_mounted then
        release_group(flight_hud)
        return
    end
    local telemetry = string.format("ALT: %d m   |   SPD: %d KM/H   |   WINGS: ACTIVE", math.floor(alt_m + 0.5), math.floor(speed_kmh + 0.5))
    local alt_norm = math.max(0.05, math.min(1.0, alt_m / 60.0))
    if flight_hud.bg == nil then
        flight_hud.bg = hud_overlay.draw_rect({
            x = 0.03, y = 0.64, w = 0.44, h = 0.165,
            fill = { r = 0.06, g = 0.05, b = 0.08, a = 0.88 },
            border_color = { r = 1.0, g = 0.48, b = 0.12, a = 0.96 },
            border_width = 2.2, z_order = 14,
        })
        flight_hud.title = hud_overlay.draw_text({
            x = 0.045, y = 0.655, text = "IGNISAUR Lv.36  [FIRE / FLYING]",
            font_size = 18.0, color = { r = 1.0, g = 0.68, b = 0.18, a = 1.0 },
            shadow = true, z_order = 16,
        })
        flight_hud.stats = hud_overlay.draw_text({
            x = 0.045, y = 0.694, text = telemetry,
            font_size = 17.0, color = { r = 0.98, g = 0.98, b = 0.96, a = 1.0 },
            shadow = true, z_order = 16,
        })
        flight_hud.bar = hud_overlay.draw_bar({
            x = 0.045, y = 0.736, w = 0.405, h = 0.018,
            value = alt_norm,
            fill = { r = 1.0, g = 0.45, b = 0.10, a = 0.95 },
            bg = { r = 0.18, g = 0.14, b = 0.14, a = 0.86 },
            border_color = { r = 0.98, g = 0.72, b = 0.22, a = 0.90 },
            z_order = 16,
        })
        flight_hud.hint = hud_overlay.draw_text({
            x = 0.045, y = 0.766, text = "[W/A/S/D] Fly  [Space/C] Climb/Descend  [B] Fireball  [F] Dismount",
            font_size = 12.5, color = { r = 0.86, g = 0.90, b = 0.94, a = 0.94 },
            shadow = true, z_order = 16,
        })
    else
        hud_overlay.update_text(flight_hud.stats, {
            x = 0.045, y = 0.694, text = telemetry,
            font_size = 17.0, color = { r = 0.98, g = 0.98, b = 0.96, a = 1.0 },
            shadow = true, z_order = 16,
        })
        hud_overlay.update_bar(flight_hud.bar, {
            x = 0.045, y = 0.736, w = 0.405, h = 0.018,
            value = alt_norm,
            fill = { r = 1.0, g = 0.45, b = 0.10, a = 0.95 },
            bg = { r = 0.18, g = 0.14, b = 0.14, a = 0.86 },
            border_color = { r = 0.98, g = 0.72, b = 0.22, a = 0.90 },
            z_order = 16,
        })
    end
end

-- ---------------------------------------------------------------------------
-- 4-Move Trainer Battle HUD
-- ---------------------------------------------------------------------------

local function refresh_battle_hud()
    if not battle_active then
        release_group(battle_hud)
        return
    end
    local c_frac = math.max(0.0, cacto_hp / cacto_max_hp)
    local c_col = (c_frac > 0.5) and { r = 0.22, g = 0.88, b = 0.42, a = 1.0 }
        or (c_frac > 0.22 and { r = 0.98, g = 0.76, b = 0.18, a = 1.0 } or { r = 0.95, g = 0.22, b = 0.22, a = 1.0 })
    local i_frac = math.max(0.0, igni_hp / igni_max_hp)

    local c_hp_txt = string.format("HP  %d / %d", cacto_hp, cacto_max_hp)
    local i_hp_txt = string.format("HP  %d / %d   |   XP +320", igni_hp, igni_max_hp)

    if battle_hud.enemy_bg == nil then
        -- Top-right Enemy Cactosaur status card
        local eb, eerr = hud_overlay.draw_rect({
            x = 0.575, y = 0.030, w = 0.395, h = 0.125,
            fill = { r = 0.05, g = 0.08, b = 0.09, a = 0.90 },
            border_color = { r = 0.28, g = 0.88, b = 0.48, a = 0.96 },
            border_width = 2.2, z_order = 20,
        })
        if eb == nil then
            log.warn("mojave-mon: battle_hud.enemy_bg failed: " .. tostring(eerr and eerr.message))
            return
        end
        battle_hud.enemy_bg = eb
        log.info("mojave-mon: battle_hud created successfully")
        battle_hud.enemy_name = hud_overlay.draw_text({
            x = 0.598, y = 0.048, text = "ACE TRAINER REX'S  CACTOSAUR  Lv.14 [GRASS]",
            font_size = 15.0, color = { r = 0.42, g = 0.98, b = 0.58, a = 1.0 },
            shadow = true, z_order = 22,
        })
        battle_hud.enemy_bar = hud_overlay.draw_bar({
            x = 0.598, y = 0.088, w = 0.352, h = 0.024,
            value = c_frac, fill = c_col,
            bg = { r = 0.14, g = 0.16, b = 0.18, a = 0.90 },
            border_color = { r = 0.82, g = 0.94, b = 0.86, a = 0.90 },
            z_order = 22,
        })
        battle_hud.enemy_hp = hud_overlay.draw_text({
            x = 0.598, y = 0.122, text = c_hp_txt,
            font_size = 14.0, color = { r = 0.96, g = 0.98, b = 0.96, a = 1.0 },
            shadow = true, z_order = 22,
        })

        -- Top-left Player Ignisaur status card
        battle_hud.ally_bg = hud_overlay.draw_rect({
            x = 0.03, y = 0.035, w = 0.39, h = 0.125,
            fill = { r = 0.07, g = 0.06, b = 0.09, a = 0.88 },
            border_color = { r = 1.0, g = 0.56, b = 0.16, a = 0.96 },
            border_width = 2.2, z_order = 20,
        })
        battle_hud.ally_name = hud_overlay.draw_text({
            x = 0.048, y = 0.048, text = "YOUR  IGNISAUR  Lv.36  [FIRE / FLYING]",
            font_size = 15.5, color = { r = 1.0, g = 0.72, b = 0.24, a = 1.0 },
            shadow = true, z_order = 22,
        })
        battle_hud.ally_bar = hud_overlay.draw_bar({
            x = 0.048, y = 0.088, w = 0.352, h = 0.024,
            value = i_frac,
            fill = { r = 0.24, g = 0.90, b = 0.42, a = 1.0 },
            bg = { r = 0.14, g = 0.16, b = 0.18, a = 0.90 },
            border_color = { r = 1.0, g = 0.82, b = 0.32, a = 0.90 },
            z_order = 22,
        })
        battle_hud.ally_hp = hud_overlay.draw_text({
            x = 0.048, y = 0.122, text = i_hp_txt,
            font_size = 14.0, color = { r = 0.98, g = 0.96, b = 0.92, a = 1.0 },
            shadow = true, z_order = 22,
        })

        -- Bottom Battle Console (Left: Battle Log, Right: 4-Move Selector)
        battle_hud.log_bg = hud_overlay.draw_rect({
            x = 0.03, y = 0.725, w = 0.50, h = 0.23,
            fill = { r = 0.05, g = 0.06, b = 0.10, a = 0.90 },
            border_color = { r = 0.98, g = 0.82, b = 0.28, a = 0.95 },
            border_width = 2.2, z_order = 20,
        })
        battle_hud.log_hdr = hud_overlay.draw_text({
            x = 0.048, y = 0.742, text = "MOJAVE-MON TRAINER BATTLE",
            font_size = 15.0, color = { r = 1.0, g = 0.82, b = 0.24, a = 1.0 },
            shadow = true, z_order = 22,
        })
        battle_hud.log_1 = hud_overlay.draw_text({
            x = 0.048, y = 0.788, text = battle_log_1,
            font_size = 17.5, color = { r = 1.0, g = 0.96, b = 0.86, a = 1.0 },
            shadow = true, z_order = 22,
        })
        battle_hud.log_2 = hud_overlay.draw_text({
            x = 0.048, y = 0.848, text = battle_log_2,
            font_size = 14.5, color = { r = 0.48, g = 0.94, b = 1.0, a = 1.0 },
            shadow = true, z_order = 22,
        })
        battle_hud.log_foot = hud_overlay.draw_text({
            x = 0.048, y = 0.908, text = "Press [1]-[4] to attack  |  [T] Exit Battle  |  [P] PC Box",
            font_size = 12.5, color = { r = 0.78, g = 0.82, b = 0.88, a = 0.92 },
            shadow = true, z_order = 22,
        })

        -- Right 4-Move Grid
        battle_hud.moves_bg = hud_overlay.draw_rect({
            x = 0.545, y = 0.725, w = 0.425, h = 0.23,
            fill = { r = 0.06, g = 0.07, b = 0.11, a = 0.90 },
            border_color = { r = 1.0, g = 0.52, b = 0.18, a = 0.95 },
            border_width = 2.2, z_order = 20,
        })
        battle_hud.m1_bg = hud_overlay.draw_rect({
            x = 0.560, y = 0.745, w = 0.192, h = 0.088,
            fill = { r = 0.48, g = 0.14, b = 0.06, a = 0.90 },
            border_color = { r = 1.0, g = 0.55, b = 0.18, a = 1.0 },
            border_width = 1.8, z_order = 21,
        })
        battle_hud.m1 = hud_overlay.draw_text({
            x = 0.572, y = 0.766, text = "[1] FLAMETHROWER",
            font_size = 14.0, color = { r = 1.0, g = 0.92, b = 0.78, a = 1.0 },
            shadow = true, z_order = 23,
        })
        battle_hud.m1_sub = hud_overlay.draw_text({
            x = 0.572, y = 0.798, text = "FIRE  |  2x vs GRASS",
            font_size = 11.5, color = { r = 1.0, g = 0.76, b = 0.32, a = 1.0 },
            shadow = true, z_order = 23,
        })

        battle_hud.m2_bg = hud_overlay.draw_rect({
            x = 0.764, y = 0.745, w = 0.192, h = 0.088,
            fill = { r = 0.36, g = 0.30, b = 0.05, a = 0.88 },
            border_color = { r = 1.0, g = 0.90, b = 0.24, a = 0.95 },
            border_width = 1.6, z_order = 21,
        })
        battle_hud.m2 = hud_overlay.draw_text({
            x = 0.776, y = 0.766, text = "[2] THUNDERBOLT",
            font_size = 14.0, color = { r = 1.0, g = 0.98, b = 0.80, a = 1.0 },
            shadow = true, z_order = 23,
        })
        battle_hud.m2_sub = hud_overlay.draw_text({
            x = 0.776, y = 0.798, text = "ELECTRIC  |  90 PWR",
            font_size = 11.5, color = { r = 0.65, g = 0.96, b = 1.0, a = 1.0 },
            shadow = true, z_order = 23,
        })

        battle_hud.m3_bg = hud_overlay.draw_rect({
            x = 0.560, y = 0.848, w = 0.192, h = 0.088,
            fill = { r = 0.10, g = 0.24, b = 0.34, a = 0.88 },
            border_color = { r = 0.40, g = 0.85, b = 1.0, a = 0.95 },
            border_width = 1.6, z_order = 21,
        })
        battle_hud.m3 = hud_overlay.draw_text({
            x = 0.572, y = 0.869, text = "[3] WING SLASH",
            font_size = 14.0, color = { r = 0.90, g = 0.98, b = 1.0, a = 1.0 },
            shadow = true, z_order = 23,
        })
        battle_hud.m3_sub = hud_overlay.draw_text({
            x = 0.572, y = 0.901, text = "FLYING  |  2x vs GRASS",
            font_size = 11.5, color = { r = 0.58, g = 0.94, b = 1.0, a = 1.0 },
            shadow = true, z_order = 23,
        })

        battle_hud.m4_bg = hud_overlay.draw_rect({
            x = 0.764, y = 0.848, w = 0.192, h = 0.088,
            fill = { r = 0.32, g = 0.08, b = 0.12, a = 0.88 },
            border_color = { r = 0.96, g = 0.34, b = 0.36, a = 0.95 },
            border_width = 1.6, z_order = 21,
        })
        battle_hud.m4 = hud_overlay.draw_text({
            x = 0.776, y = 0.869, text = "[4] MOJAVE BALL",
            font_size = 14.0, color = { r = 1.0, g = 0.90, b = 0.90, a = 1.0 },
            shadow = true, z_order = 23,
        })
        battle_hud.m4_sub = hud_overlay.draw_text({
            x = 0.776, y = 0.901, text = "ITEM  |  CAPTURE",
            font_size = 11.5, color = { r = 0.95, g = 0.78, b = 0.78, a = 1.0 },
            shadow = true, z_order = 23,
        })
    else
        hud_overlay.update_bar(battle_hud.enemy_bar, {
            x = 0.598, y = 0.088, w = 0.352, h = 0.024,
            value = c_frac, fill = c_col,
            bg = { r = 0.14, g = 0.16, b = 0.18, a = 0.90 },
            border_color = { r = 0.82, g = 0.94, b = 0.86, a = 0.90 },
            z_order = 22,
        })
        hud_overlay.update_text(battle_hud.enemy_hp, {
            x = 0.598, y = 0.122, text = c_hp_txt,
            font_size = 14.0, color = { r = 0.96, g = 0.98, b = 0.96, a = 1.0 },
            shadow = true, z_order = 22,
        })
        hud_overlay.update_text(battle_hud.log_1, {
            x = 0.048, y = 0.788, text = battle_log_1,
            font_size = 17.5, color = { r = 1.0, g = 0.96, b = 0.86, a = 1.0 },
            shadow = true, z_order = 22,
        })
        hud_overlay.update_text(battle_hud.log_2, {
            x = 0.048, y = 0.848, text = battle_log_2,
            font_size = 14.5, color = { r = 0.48, g = 0.94, b = 1.0, a = 1.0 },
            shadow = true, z_order = 22,
        })
    end
end

-- ---------------------------------------------------------------------------
-- RobCo Mojave-mon PC Box Terminal ([P])
-- ---------------------------------------------------------------------------

local function open_pc_box()
    local caught_count = spark_caught and 2 or 1
    local spark_line = spark_caught and "  [02] SPARKGECKO  Lv.12  [ELECTRIC]  HP 48/48  (Caught in Goodsprings)"
        or "  [02] --- EMPTY SLOT --- (Press [G] near wild Sparkgecko to catch!)"
    local badge_line = ember_badge_earned and "Goodsprings Ember Badge [EARNED]" or "None yet (Challenge Ace Trainer Rex with [T]!)"
    local h, err = rpg_economy.open_terminal({
        page_id = "pc_box",
        title = "ROBCO INDUSTRIES // MOJAVE-MON STORAGE SYSTEM",
        header = string.format("TRAINER PC BOX  |  CREATURES: %d/6  |  BADGES: %s", caught_count, badge_line),
        body = "ACTIVE PARTY ROSTER:\n"
            .. "  [01] IGNISAUR    Lv.36  [FIRE/FLY]  HP " .. tostring(igni_hp) .. "/120  (Flyable Mount)\n"
            .. spark_line .. "\n\nSelect an option below:",
        entries = {
            { id = "heal", label = "Restore All Party Creatures to Full HP", enabled = true },
            { id = "close", label = "Log Off Mojave-mon PC Box", enabled = true },
        },
    })
    if h ~= nil then
        active_terminal = h
    elseif err ~= nil then
        log.warn("mojave-mon: open_terminal failed: " .. tostring(err.message))
    end
end

-- ---------------------------------------------------------------------------
-- Core World Spawning (Goodsprings Showcase Arena)
-- ---------------------------------------------------------------------------

local function spawn_mojave_mon_world()
    if world_spawned then return end
    world_spawned = true

    -- 1. Wild Sparkgecko front-left on Goodsprings road
    local sx = BASE_X + FX * 225.0 - RX * 92.0
    local sy = BASE_Y + FY * 225.0 - RY * 92.0
    local sz = ground_at(sx, sy)
    spark_pos = { x = sx, y = sy, z = sz }
    spark_caught = false
    spark_mesh = assert(vfx.spawn_mesh_instance({
        asset = "assets/sparkgecko.glb",
        transform = {
            translation = spark_pos,
            rotation = quat_axis_angle(0.0, 0.0, 1.0, 2.55),
            scale = 1.0,
        },
        visible = true,
    }))
    spark_emitter = vfx.spawn_particle_emitter({
        anchor = { world = { x = sx, y = sy, z = sz + 52.0 } },
        rate = 14.0,
        lifetime = 0.55,
        size_start = 5.5,
        size_end = 1.2,
        velocity = { x = 0.0, y = 0.0, z = 42.0 },
        spread_angle = 1.2,
        gravity = -20.0,
        color_start = { r = 0.25, g = 0.95, b = 1.0 },
        color_end = { r = 1.0, g = 0.94, b = 0.25 },
        alpha = 0.92,
        additive = true,
        emit_radius = 24.0,
    })

    -- 2. Flyable Ignisaur Flame Drake hovering center-back in majestic 3/4 pose
    local ix = BASE_X + FX * 395.0 + RX * 12.0
    local iy = BASE_Y + FY * 395.0 + RY * 12.0
    local iz = ground_at(ix, iy) + 96.0
    local i_rot = quat_axis_angle(0.0, 0.0, 1.0, 1.85)
    local ih, ierr = vehicles.spawn_vehicle("ignisaur-drake", { x = ix, y = iy, z = iz }, i_rot)
    if ih == nil then
        log.error("mojave-mon: ignisaur spawn failed: " .. tostring(ierr and ierr.message))
    else
        ignisaur = ih
        vehicles.set_controls(ignisaur, { throttle = 0.0, steer = 0.0, lift = 0.0 })
    end

    drake_flame_emitter = vfx.spawn_particle_emitter({
        anchor = { world = { x = ix, y = iy, z = iz + 30.0 } },
        rate = 32.0,
        lifetime = 0.55,
        size_start = 12.0,
        size_end = 2.5,
        velocity = { x = 0.0, y = 0.0, z = 68.0 },
        spread_angle = 0.55,
        gravity = 18.0,
        color_start = { r = 1.0, g = 0.82, b = 0.16 },
        color_end = { r = 1.0, g = 0.22, b = 0.02 },
        alpha = 0.95,
        additive = true,
        emit_radius = 10.0,
    })
    drake_flame_light = vfx.spawn_dynamic_light({
        kind = "point",
        anchor = { world = { x = ix, y = iy, z = iz + 30.0 } },
        color = { r = 1.0, g = 0.54, b = 0.12 },
        intensity = 420.0,
        radius = 480.0,
        casts_shadows = false,
        flicker_amplitude = 0.16,
        flicker_hz = 11.0,
    })

    -- 3. Ace Trainer Rex (Zero-ESP NPC) & his Cactosaur front-right
    local rx_w = BASE_X + FX * 275.0 + RX * 150.0
    local ry_w = BASE_Y + FY * 275.0 + RY * 150.0
    local rz_w = ground_at(rx_w, ry_w)
    rex_pos = { x = rx_w, y = ry_w, z = rz_w }
    local spawned_rex = assert(content.spawn_world_ref({
        base = rex_npc_base.form_id,
        position = rex_pos,
        rotation = { x = 0.0, y = 0.0, z = 3.6 },
        scale = 1.0,
    }))
    rex_ref = spawned_rex.ref_id

    dialogue_audio.register_dialogue_root(
        { actor_ref = rex_ref },
        "root",
        "Hey! Our eyes met — that means a Mojave-mon Trainer Battle! My Cactosaur is undefeated in Goodsprings!",
        {
            { id = "start_battle", text = "[Battle!] Accept Ace Trainer Rex's challenge", goodbye = true },
            { id = "ask_badges", text = "[Info] Ask about Mojave Gym Badges", goodbye = false },
            { id = "bye", text = "Maybe later, Rex.", goodbye = true },
        }
    )

    local cx = BASE_X + FX * 250.0 + RX * 88.0
    local cy = BASE_Y + FY * 250.0 + RY * 88.0
    local cz = ground_at(cx, cy)
    cacto_pos = { x = cx, y = cy, z = cz }
    cacto_mesh = assert(vfx.spawn_mesh_instance({
        asset = "assets/cactosaur.glb",
        transform = {
            translation = cacto_pos,
            rotation = quat_axis_angle(0.0, 0.0, 1.0, 3.35),
            scale = 1.0,
        },
        visible = true,
    }))

    -- Zero-ESP Quest objective
    quests_world.set_quest_objective(
        "mojave_mon_league",
        10,
        "Catch wild Sparkgecko [G], fly Ignisaur [F], or battle Ace Trainer Rex [T]",
        { worldspace = WORLD_MOJAVE, position = { x = sx, y = sy, z = sz + 60.0 } },
        "active"
    )

    refresh_party_hud()
    ui.show_message("Mojave-mon active in Goodsprings! [G] Catch  [F] Fly Ignisaur  [T] Battle Rex  [P] PC Box")
    log.info("mojave-mon: spawned Sparkgecko, Ignisaur flame drake, Ace Trainer Rex & Cactosaur in Goodsprings")
end

-- ---------------------------------------------------------------------------
-- Action 1: Throw Mojave Ball & Catch Sparkgecko ([G] / Mmon_Catch)
-- ---------------------------------------------------------------------------

local function trigger_catch_sparkgecko()
    if not world_spawned then spawn_mojave_mon_world() end
    if spark_pos == nil then return end

    ball_start = { x = BASE_X + FX * 55.0 - RX * 15.0, y = BASE_Y + FY * 55.0 - RY * 15.0, z = FALLBACK_Z + 115.0 }
    ball_target = { x = spark_pos.x, y = spark_pos.y, z = spark_pos.z + 36.0 }
    ball_anim_t = 0.0
    ball_active = true

    if ball_mesh ~= nil then
        mod_scope.release_handle(ball_mesh)
        ball_mesh = nil
    end
    ball_mesh = vfx.spawn_mesh_instance({
        asset = "assets/mojave_ball.glb",
        transform = { translation = ball_start, rotation = { x = 0, y = 0, z = 0, w = 1 }, scale = 1.35 },
        visible = true,
    })

    -- Also fire a real 0.2 projectile along the throw direction
    local dx = ball_target.x - ball_start.x
    local dy = ball_target.y - ball_start.y
    local dz = ball_target.z - ball_start.z + 35.0
    local dlen = math.max(1.0, math.sqrt(dx * dx + dy * dy + dz * dz))
    combat.spawn_projectile({
        visual = "assets/mojave_ball.glb",
        origin = ball_start,
        direction = { x = dx / dlen, y = dy / dlen, z = dz / dlen },
        speed = 540.0,
        gravity_scale = 0.35,
        damage = 0.0,
        shooter = PLAYER,
        impact_radius = 16.0,
        impact_color = { r = 0.35, g = 0.95, b = 1.0, a = 1.0 },
        lifetime_secs = 0.65,
    })

    audio.play_sound_2d("assets/audio/ball_catch.wav", 0.90, 1.0)
    log.info("mojave-mon: threw Mojave Ball at wild Sparkgecko")
end

-- ---------------------------------------------------------------------------
-- Action 2: Mount & Fly Ignisaur Flame Drake ([F] / [B] Fireball)
-- ---------------------------------------------------------------------------

local function fire_drake_fireball()
    if ignisaur == nil then return end
    local st = vehicles.get_vehicle_state(ignisaur)
    if st == nil then return end
    local snout = rotate_vec(st.rot, 0.0, 68.0, 96.0)
    local fwd = rotate_vec(st.rot, 0.0, 1.0, -0.08)
    local origin = { x = st.pos.x + snout.x, y = st.pos.y + snout.y, z = st.pos.z + snout.z }
    combat.spawn_projectile({
        visual = "assets/mojave_ball.glb",
        origin = origin,
        direction = fwd,
        speed = 1150.0,
        gravity_scale = 0.08,
        damage = 65.0,
        shooter = PLAYER,
        impact_radius = 72.0,
        impact_color = { r = 1.0, g = 0.45, b = 0.08, a = 1.0 },
        lifetime_secs = 2.5,
    })
    vfx.burst_particles({
        anchor = { world = origin },
        rate = 0.0,
        burst_count = 30,
        lifetime = 0.65,
        size_start = 18.0,
        size_end = 4.0,
        velocity = { x = fwd.x * 320.0, y = fwd.y * 320.0, z = fwd.z * 320.0 + 30.0 },
        spread_angle = 0.45,
        gravity = 12.0,
        color_start = { r = 1.0, g = 0.88, b = 0.20 },
        color_end = { r = 1.0, g = 0.18, b = 0.02 },
        alpha = 0.96,
        additive = true,
        emit_radius = 12.0,
    })
    audio.play_sound_2d("assets/audio/battle_hit.wav", 0.85, 0.95)
    log.info("mojave-mon: Ignisaur launched Fireball!")
end

local function toggle_mount_ignisaur(enable_demo_climb)
    if not world_spawned then spawn_mojave_mon_world() end
    if ignisaur == nil then return end
    if battle_active then
        battle_active = false
        camera.clear_layer("mmon-battle")
        release_group(battle_hud)
    end
    if not ignisaur_mounted then
        local ok = vehicles.mount_actor(ignisaur, 0, PLAYER)
        if ok then
            ignisaur_mounted = true
            demo_fly_active = enable_demo_climb == true
            demo_fly_timer = 0.0
            release_group(world_hud)
            release_group(banner_hud)
            banner_timer = 0.0
            audio.play_sound_2d("assets/audio/drake_roar.wav", 0.92, 1.0)
            ui.show_message("Mounted IGNISAUR! [W/A/S/D] Fly  [Space] Climb  [C] Descend  [B] Fireball  [F] Dismount")
            log.info("mojave-mon: player mounted Ignisaur flame drake")
        end
    else
        ignisaur_mounted = false
        demo_fly_active = false
        vehicles.set_controls(ignisaur, { throttle = 0.0, steer = 0.0, lift = 0.0 })
        vehicles.dismount_actor(ignisaur, PLAYER)
        camera.clear_layer("mmon-flight")
        release_group(flight_hud)
        refresh_party_hud()
        ui.show_message("Dismounted Ignisaur")
        log.info("mojave-mon: player dismounted Ignisaur")
    end
end

-- ---------------------------------------------------------------------------
-- Action 3: Trainer Battle vs Ace Trainer Rex & Cactosaur ([T] / [1]-[4])
-- ---------------------------------------------------------------------------

local function start_trainer_battle()
    if not world_spawned then spawn_mojave_mon_world() end
    if ignisaur_mounted then
        toggle_mount_ignisaur(false)
    end
    release_group(party_hud)
    release_group(world_hud)
    release_group(banner_hud)

    battle_active = true
    battle_victory = false
    cacto_hp = cacto_max_hp
    igni_hp = igni_max_hp
    battle_log_1 = "Ace Trainer Rex sent out CACTOSAUR Lv.14!"
    battle_log_2 = "Your IGNISAUR Lv.36 steps up! Press [1] Flamethrower!"

    -- Frame both Ignisaur and Cactosaur cleanly in a cinematic Trainer Battle camera!
    local ix, iy, iz = BASE_X + FX * 395.0 + RX * 12.0, BASE_Y + FY * 395.0 + RY * 12.0, FALLBACK_Z + 96.0
    if ignisaur ~= nil then
        local st = vehicles.get_vehicle_state(ignisaur)
        if st ~= nil then
            ix, iy, iz = st.pos.x, st.pos.y, st.pos.z
        end
    end
    -- Reposition Cactosaur & battle camera relative to where Ignisaur is or back to arena
    if cacto_pos ~= nil then
        local mid_x = (ix + cacto_pos.x) * 0.5
        local mid_y = (iy + cacto_pos.y) * 0.5
        local mid_z = math.min(iz, cacto_pos.z + 75.0)
        -- If Ignisaur flew far away, respawn/recenter battle camera on Goodsprings arena with Cactosaur & Rex
        local dx = ix - cacto_pos.x
        local dy = iy - cacto_pos.y
        if (dx * dx + dy * dy) > (450.0 * 450.0) or true then
            -- Position Ignisaur cleanly on the left side of the battle arena facing Cactosaur on the right!
            if ignisaur ~= nil then
                mod_scope.release_handle(ignisaur)
                ignisaur = nil
            end
            local ax = BASE_X + FX * 290.0 - RX * 145.0
            local ay = BASE_Y + FY * 290.0 - RY * 145.0
            local az = ground_at(ax, ay) + 86.0
            local rot_face = quat_axis_angle(0.0, 0.0, 1.0, -1.95)
            ignisaur = vehicles.spawn_vehicle("ignisaur-drake", { x = ax, y = ay, z = az }, rot_face)
            if ignisaur ~= nil then
                vehicles.set_controls(ignisaur, { throttle = 0.0, steer = 0.0, lift = 0.0 })
            end
            ix, iy, iz = ax, ay, az
            mid_x = (ix + cacto_pos.x) * 0.5
            mid_y = (iy + cacto_pos.y) * 0.5
            mid_z = cacto_pos.z + 65.0
        end
        camera.set_layer(
            { name = "mmon-battle", priority = 60, weight = 1.0, mode = "override" },
            {
                override_pos = {
                    x = mid_x - FX * 355.0 + RX * 15.0,
                    y = mid_y - FY * 355.0 + RY * 15.0,
                    z = mid_z + 62.0,
                },
                look_at = { x = mid_x, y = mid_y, z = mid_z + 18.0 },
                fov_offset = 6.0,
            }
        )
    end

    audio.play_sound_2d("assets/audio/drake_roar.wav", 0.78, 1.08)
    refresh_battle_hud()
    log.info("mojave-mon: started Trainer Battle vs Ace Trainer Rex & Cactosaur")
end

local function execute_battle_move(move_idx)
    if not battle_active then
        start_trainer_battle()
    end
    if cacto_pos == nil then return end

    local origin = { x = BASE_X + FX * 290.0 - RX * 110.0, y = BASE_Y + FY * 290.0 - RY * 110.0, z = FALLBACK_Z + 175.0 }
    if ignisaur ~= nil then
        local st = vehicles.get_vehicle_state(ignisaur)
        if st ~= nil then
            local snout = rotate_vec(st.rot, 0.0, 62.0, 98.0)
            origin = { x = st.pos.x + snout.x, y = st.pos.y + snout.y, z = st.pos.z + snout.z }
        end
    end
    local target = { x = cacto_pos.x, y = cacto_pos.y, z = cacto_pos.z + 62.0 }

    if move_idx == 1 then
        -- FLAMETHROWER (Fire vs Grass = 2x SUPER EFFECTIVE!)
        local dmg = 37
        cacto_hp = math.max(0, cacto_hp - dmg)
        battle_log_1 = "Ignisaur used FLAMETHROWER! It's SUPER EFFECTIVE! (-37 HP)"
        if cacto_hp == 0 then
            battle_victory = true
            ember_badge_earned = true
            battle_log_2 = "CACTOSAUR fainted! Earned GOODSPRINGS EMBER BADGE!"
            status_effects.apply_effect(PLAYER, "ember_badge", 300.0, 1.0)
            quests_world.set_quest_stage(
                "mojave_mon_league",
                30,
                "Defeated Ace Trainer Rex and earned the Goodsprings Ember Badge!"
            )
        else
            battle_log_2 = "CACTOSAUR is scorched! Press [1] again to finish or [P] for PC Box!"
            ember_badge_earned = true
            status_effects.apply_effect(PLAYER, "ember_badge", 300.0, 1.0)
        end

        battle_beam_a = origin
        battle_beam_b = target
        battle_vfx_timer = 1.6

        local dx, dy, dz = target.x - origin.x, target.y - origin.y, target.z - origin.z
        local dlen = math.max(1.0, math.sqrt(dx * dx + dy * dy + dz * dz))
        combat.spawn_projectile({
            visual = "assets/mojave_ball.glb",
            origin = origin,
            direction = { x = dx / dlen, y = dy / dlen, z = dz / dlen },
            speed = 820.0,
            gravity_scale = 0.0,
            damage = 0.0,
            shooter = PLAYER,
            impact_radius = 48.0,
            impact_color = { r = 1.0, g = 0.42, b = 0.08, a = 1.0 },
            lifetime_secs = 0.6,
        })
        vfx.burst_particles({
            anchor = { world = target },
            rate = 0.0,
            burst_count = 48,
            lifetime = 0.95,
            size_start = 24.0,
            size_end = 5.0,
            velocity = { x = 0.0, y = 0.0, z = 95.0 },
            spread_angle = 1.4,
            gravity = -35.0,
            color_start = { r = 1.0, g = 0.92, b = 0.24 },
            color_end = { r = 1.0, g = 0.16, b = 0.02 },
            alpha = 0.98,
            additive = true,
            emit_radius = 28.0,
        })
        if battle_flash_light ~= nil then
            mod_scope.release_handle(battle_flash_light)
        end
        battle_flash_light = vfx.spawn_dynamic_light({
            kind = "point",
            anchor = { world = target },
            color = { r = 1.0, g = 0.48, b = 0.10 },
            intensity = 1600.0,
            radius = 650.0,
            casts_shadows = false,
            flicker_amplitude = 0.25,
            flicker_hz = 18.0,
        })
        audio.play_sound_2d("assets/audio/battle_hit.wav", 0.95, 1.0)
    elseif move_idx == 2 then
        cacto_hp = math.max(0, cacto_hp - 16)
        battle_log_1 = "Sparkgecko assisted with THUNDERBOLT! (-16 HP)"
        battle_log_2 = "It's not very effective against Grass — try [1] FLAMETHROWER!"
        vfx.burst_particles({
            anchor = { world = target },
            rate = 0.0, burst_count = 32, lifetime = 0.6,
            size_start = 14.0, size_end = 2.0,
            velocity = { x = 0.0, y = 0.0, z = 70.0 },
            color_start = { r = 0.35, g = 0.95, b = 1.0 },
            color_end = { r = 1.0, g = 0.95, b = 0.25 },
            alpha = 0.95, additive = true, emit_radius = 22.0,
        })
        audio.play_sound_2d("assets/audio/battle_hit.wav", 0.82, 1.35)
    elseif move_idx == 3 then
        cacto_hp = math.max(0, cacto_hp - 28)
        battle_log_1 = "Ignisaur used WING SLASH! It's SUPER EFFECTIVE! (-28 HP)"
        battle_log_2 = "Gusts tear across the Goodsprings arena!"
        audio.play_sound_2d("assets/audio/battle_hit.wav", 0.85, 1.15)
    elseif move_idx == 4 then
        battle_log_1 = "You can't catch Ace Trainer Rex's CACTOSAUR!"
        battle_log_2 = "Trainer Rex: 'Hey! Hands off my partner!'"
        audio.play_sound_2d("assets/audio/ball_catch.wav", 0.65, 0.75)
    end

    refresh_battle_hud()
    log.info(string.format("mojave-mon: battle move %d executed (Cactosaur HP=%d/%d)", move_idx, cacto_hp, cacto_max_hp))
end

-- ---------------------------------------------------------------------------
-- Per-Tick Update Loop
-- ---------------------------------------------------------------------------

local function tick_mojave_mon(dt)
    sim_time = sim_time + dt

    if banner_timer > 0.0 then
        banner_timer = banner_timer - dt
        if banner_timer <= 0.0 then
            release_group(banner_hud)
        end
    end

    if not world_spawned then return end

    -- 1. Wild Sparkgecko lively idle bounce
    if spark_mesh ~= nil and spark_pos ~= nil and not spark_caught then
        local hop = math.abs(math.sin(sim_time * 3.6)) * 10.0
        local yaw = 2.55 + math.sin(sim_time * 1.4) * 0.22
        vfx.update_mesh_instance(spark_mesh, {
            translation = { x = spark_pos.x, y = spark_pos.y, z = spark_pos.z + hop },
            rotation = quat_axis_angle(0.0, 0.0, 1.0, yaw),
            scale = 1.0,
        }, true)
    end

    -- 2. Cactosaur lively stance sway
    if cacto_mesh ~= nil and cacto_pos ~= nil then
        local sway = 3.35 + math.sin(sim_time * 2.1) * 0.14
        local hop = battle_active and (math.abs(math.sin(sim_time * 5.0)) * 5.0) or 0.0
        vfx.update_mesh_instance(cacto_mesh, {
            translation = { x = cacto_pos.x, y = cacto_pos.y, z = cacto_pos.z + hop },
            rotation = quat_axis_angle(0.0, 0.0, 1.0, sway),
            scale = 1.0,
        }, true)
    end

    -- 3. Mojave Ball parabolic capture animation + sparkle burst
    if ball_active and ball_mesh ~= nil and ball_start ~= nil and ball_target ~= nil then
        ball_anim_t = ball_anim_t + dt
        local flight_dur = 0.55
        if ball_anim_t < flight_dur then
            local u = ball_anim_t / flight_dur
            local arc_z = math.sin(u * math.pi) * 85.0
            local bx = ball_start.x + (ball_target.x - ball_start.x) * u
            local by = ball_start.y + (ball_target.y - ball_start.y) * u
            local bz = ball_start.z + (ball_target.z - ball_start.z) * u + arc_z
            vfx.update_mesh_instance(ball_mesh, {
                translation = { x = bx, y = by, z = bz },
                rotation = quat_axis_angle(1.0, 0.0, 0.0, u * math.pi * 4.0),
                scale = 1.4,
            }, true)
        else
            -- Ball landed on Sparkgecko: capture flash, hide wild Sparkgecko, wobble & sparkle!
            if not spark_caught then
                spark_caught = true
                if spark_mesh ~= nil then
                    vfx.update_mesh_instance(spark_mesh, {
                        translation = spark_pos,
                        rotation = { x = 0, y = 0, z = 0, w = 1 },
                        scale = 0.01,
                    }, false)
                end
                if spark_emitter ~= nil then
                    mod_scope.release_handle(spark_emitter)
                    spark_emitter = nil
                end
                vfx.burst_particles({
                    anchor = { world = ball_target },
                    rate = 0.0,
                    burst_count = 46,
                    lifetime = 1.4,
                    size_start = 15.0,
                    size_end = 3.0,
                    velocity = { x = 0.0, y = 0.0, z = 88.0 },
                    spread_angle = 1.5,
                    gravity = -22.0,
                    color_start = { r = 1.0, g = 0.94, b = 0.25 },
                    color_end = { r = 0.25, g = 0.96, b = 1.0 },
                    alpha = 0.98,
                    additive = true,
                    emit_radius = 16.0,
                })
                if ball_flash_light ~= nil then
                    mod_scope.release_handle(ball_flash_light)
                end
                ball_flash_light = vfx.spawn_dynamic_light({
                    kind = "point",
                    anchor = { world = ball_target },
                    color = { r = 0.45, g = 0.95, b = 1.0 },
                    intensity = 1100.0,
                    radius = 480.0,
                    casts_shadows = false,
                })
                quests_world.set_quest_stage(
                    "mojave_mon_league",
                    20,
                    "Caught wild Sparkgecko Lv.12 in Goodsprings! Fly Ignisaur [F] or battle Ace Trainer Rex [T]."
                )
                refresh_party_hud()
                set_banner("GOTCHA!  SPARKGECKO Lv.12 WAS CAUGHT!", "Added to Party Roster & Mojave-mon PC Box [P]", 6.0)
                log.info("mojave-mon: Sparkgecko Lv.12 caught!")
            end

            -- Celebratory wobble on the ground with periodic sparkles
            local wobble = math.sin((ball_anim_t - flight_dur) * 9.0) * 0.32
            local rest_z = spark_pos.z + 20.0 + math.abs(math.sin((ball_anim_t - flight_dur) * 4.5)) * 8.0
            vfx.update_mesh_instance(ball_mesh, {
                translation = { x = spark_pos.x, y = spark_pos.y, z = rest_z },
                rotation = quat_axis_angle(0.0, 1.0, 0.0, wobble),
                scale = 1.55,
            }, true)
            if ball_anim_t > 5.0 then
                ball_active = false
                if ball_flash_light ~= nil then
                    mod_scope.release_handle(ball_flash_light)
                    ball_flash_light = nil
                end
            end
        end
    end

    -- 4. Ignisaur VTOL flight, wing flapping, tail flame & chase camera
    if ignisaur ~= nil then
        local st = vehicles.get_vehicle_state(ignisaur)
        if st ~= nil then
            local flap_rate = 3.2
            local flap_amp = 0.28

            if ignisaur_mounted then
                local throttle = 0.0
                local steer = 0.0
                local lift = 0.0
                if demo_fly_active then
                    demo_fly_timer = demo_fly_timer + dt
                    throttle = 0.55
                    steer = -0.18
                    lift = (demo_fly_timer < 2.2) and 0.92 or 0.10
                    flap_rate = 7.8
                    flap_amp = 0.56
                else
                    throttle = input.axis("move-y") or 0.0
                    steer = input.axis("move-x") or 0.0
                    if input.is_pressed("mmon.climb") then
                        lift = 0.95
                    elseif input.is_pressed("mmon.descend") then
                        lift = -0.55
                    end
                    flap_rate = (lift > 0.1 or math.abs(throttle) > 0.1) and 7.4 or 4.2
                    flap_amp = (lift > 0.1) and 0.54 or 0.36
                end
                vehicles.set_controls(ignisaur, {
                    throttle = throttle,
                    steer = steer,
                    lift = lift,
                    pitch = -throttle * 0.18,
                    roll = -steer * 0.30,
                })

                -- Dramatic 3/4 rear-chase flight camera showing Ignisaur's wingspan & Goodsprings below
                local cam_off = rotate_vec(st.rot, 110.0, -340.0, 145.0)
                local aim_off = rotate_vec(st.rot, 0.0, 80.0, 28.0)
                camera.set_layer(
                    { name = "mmon-flight", priority = 55, weight = 1.0, mode = "override" },
                    {
                        override_pos = { x = st.pos.x + cam_off.x, y = st.pos.y + cam_off.y, z = st.pos.z + cam_off.z },
                        look_at = { x = st.pos.x + aim_off.x, y = st.pos.y + aim_off.y, z = st.pos.z + aim_off.z },
                        fov_offset = 10.0,
                    }
                )

                local gz = ground_at(st.pos.x, st.pos.y)
                local alt_m = math.max(0.0, (st.pos.z - gz) / 70.0)
                update_flight_hud(alt_m, st.speed_kmh)
            else
                -- Maintain gentle hover at spawn altitude when unmounted
                local gz = ground_at(st.pos.x, st.pos.y)
                local target_z = gz + 94.0
                local err_z = target_z - st.pos.z
                local hover_lift = math.max(-0.35, math.min(0.45, err_z * 0.012 - st.linear_vel.z * 0.01))
                vehicles.set_controls(ignisaur, { throttle = 0.0, steer = 0.0, lift = hover_lift })
                if battle_active then
                    flap_rate = 5.4
                    flap_amp = 0.42
                end
            end

            -- Articulated left_wing & right_wing flapping via set_part_transform!
            wing_phase = wing_phase + dt * flap_rate
            local flap = math.sin(wing_phase) * flap_amp
            vehicles.set_part_transform(
                ignisaur, "left_wing",
                { x = 0.0, y = 0.0, z = 0.0 },
                quat_axis_angle(0.0, 1.0, 0.0, flap),
                { x = 1.0, y = 1.0, z = 1.0 }
            )
            vehicles.set_part_transform(
                ignisaur, "right_wing",
                { x = 0.0, y = 0.0, z = 0.0 },
                quat_axis_angle(0.0, 1.0, 0.0, -flap),
                { x = 1.0, y = 1.0, z = 1.0 }
            )

            -- Sync tail flame emitter & warm orange point light to Ignisaur's tail tip!
            -- glTF tail tip is at (0, +48, +156) => game-local (0, -156, +48)
            local tail_off = rotate_vec(st.rot, 0.0, -156.0, 48.0)
            local tail_w = { x = st.pos.x + tail_off.x, y = st.pos.y + tail_off.y, z = st.pos.z + tail_off.z }
            if drake_flame_emitter ~= nil then
                vfx.update_particle_emitter(drake_flame_emitter, {
                    anchor = { world = tail_w },
                    rate = ignisaur_mounted and 52.0 or 32.0,
                    lifetime = 0.55,
                    size_start = 13.0,
                    size_end = 2.5,
                    velocity = { x = 0.0, y = 0.0, z = 72.0 },
                    spread_angle = 0.55,
                    gravity = 16.0,
                    color_start = { r = 1.0, g = 0.85, b = 0.18 },
                    color_end = { r = 1.0, g = 0.22, b = 0.02 },
                    alpha = 0.95,
                    additive = true,
                    emit_radius = 10.0,
                })
            end
            if drake_flame_light ~= nil then
                vfx.update_light(drake_flame_light, {
                    kind = "point",
                    anchor = { world = tail_w },
                    color = { r = 1.0, g = 0.54, b = 0.12 },
                    intensity = 460.0,
                    radius = 520.0,
                    casts_shadows = false,
                    flicker_amplitude = 0.16,
                    flicker_hz = 11.0,
                })
            end
        end
    end

    -- 5. Active Flamethrower battle beam VFX
    if battle_vfx_timer > 0.0 and battle_beam_a ~= nil and battle_beam_b ~= nil then
        battle_vfx_timer = battle_vfx_timer - dt
        local pulse = 0.65 + 0.35 * math.sin(sim_time * 32.0)
        vfx.draw_beam({
            start = { world = battle_beam_a },
            ["end"] = { world = battle_beam_b },
            width = 24.0 * pulse,
            color = { r = 4.2, g = 1.6, b = 0.18 },
            alpha = 0.92,
            sag = 0.0,
            segments = 4,
            emissive = true,
        })
        vfx.draw_beam({
            start = { world = battle_beam_a },
            ["end"] = { world = battle_beam_b },
            width = 11.0 * pulse,
            color = { r = 6.0, g = 5.2, b = 1.2 },
            alpha = 1.0,
            sag = 0.0,
            segments = 4,
            emissive = true,
        })
        if battle_vfx_timer <= 0.0 and battle_flash_light ~= nil then
            mod_scope.release_handle(battle_flash_light)
            battle_flash_light = nil
        end
    end

    -- 6. World-to-screen floating nameplates & ensure Battle HUD stays drawn
    update_world_nameplates()
    if battle_active and battle_hud.enemy_bg == nil then
        refresh_battle_hud()
    end
end

-- ---------------------------------------------------------------------------
-- Lifecycle & Event Callbacks
-- ---------------------------------------------------------------------------

function on_init()
    events_v02.subscribe("movement-tick")
    events_v02.subscribe("input-action")
    events_v02.subscribe("terminal-choice")

    -- Feather-fall protection so dismounting a flying Ignisaur never causes fall death!
    combat.on_pre_damage(function(ev)
        if ev.target == PLAYER and ev.damage_kind == "fall" then
            return { cancel = true }
        end
        return { scale = 1.0 }
    end)

    -- Define flyable Ignisaur VTOL Flame Drake (neutral hover at lift=0.0: 0.5 * 8250N ≈ 420kg * 9.81)
    assert(vehicles.define_vehicle({
        vehicle_key = "ignisaur-drake",
        name = "Ignisaur Flame Drake",
        asset = "assets/ignisaur.glb",
        drive_kind = "vtol-aircraft",
        mass = 420.0,
        half_extents = { x = 48.0, y = 64.0, z = 72.0 },
        com_offset = { x = 0.0, y = 0.0, z = -10.0 },
        wheels = {},
        seats = {
            { role = "driver", local_pos = { x = 0.0, y = -12.0, z = 44.0 }, exit_offset = { x = -96.0, y = 0.0, z = -20.0 } },
        },
        tuning = {
            vtol_lift_force = 8250.0,
            vtol_torque = 2600.0,
            engine_force = 7800.0,
            max_speed_units = 1500.0,
            linear_drag = 0.32,
            angular_drag = 2.6,
        },
    }))

    -- Define Ace Trainer Rex (Zero-ESP NPC)
    local sunny_tpl = forms.by_editor_id("GSSunnySmiles") or 0x00104E83
    rex_npc_base = assert(content.define_npc({
        key = "ace_trainer_rex",
        clone_from = sunny_tpl,
        name = "Ace Trainer Rex",
        female = false,
        level = 14,
        health = 260.0,
        factions = {},
        inventory = {},
    }))

    -- Define Zero-ESP Quest ("Mojave-mon: Mojave League")
    quests_world.register_quest({
        quest_key = "mojave_mon_league",
        title = "Mojave-mon: Mojave League",
        description = "Catch wild Sparkgecko in Goodsprings, ride your Ignisaur flame drake, and defeat Ace Trainer Rex for the Goodsprings Ember Badge.",
        priority = 65,
        active = true,
    })
    quests_world.set_quest_stage(
        "mojave_mon_league",
        10,
        "Wild Mojave-mon have been spotted in Goodsprings! Press [F6] to summon the encounter."
    )

    -- Define Goodsprings Ember Badge status buff
    status_effects.define_effect({
        effect_key = "ember_badge",
        name = "Goodsprings Ember Badge",
        category = "buff",
        tint = 0xFF7722FF,
        modifiers = {
            { av = 11, delta = 2.0 },  -- Luck +2
            { av = 12, delta = 15.0 }, -- ActionPoints +15
        },
        tick_interval_secs = 15.0,
    })

    -- Register gameplay hotkeys
    input.register_action("mmon.setup", "F6")
    input.register_action("mmon.catch", "KeyG")
    input.register_action("mmon.fly", "KeyF")
    input.register_action("mmon.fireball", "KeyB")
    input.register_action("mmon.battle", "KeyT")
    input.register_action("mmon.pcbox", "KeyP")
    input.register_action("mmon.climb", "Space")
    input.register_action("mmon.descend", "KeyC")
    input.register_action("mmon.move1", "Digit1")
    input.register_action("mmon.move2", "Digit2")
    input.register_action("mmon.move3", "Digit3")
    input.register_action("mmon.move4", "Digit4")

    -- Register console / smoke functions
    fn_setup = script.register_function("Mmon_Setup", {}, "int")
    fn_catch = script.register_function("Mmon_Catch", {}, "int")
    fn_fly = script.register_function("Mmon_Fly", {}, "int")
    fn_fireball = script.register_function("Mmon_Fireball", {}, "int")
    fn_battle = script.register_function("Mmon_Battle", {}, "int")
    fn_attack1 = script.register_function("Mmon_Attack1", {}, "int")
    fn_pc_box = script.register_function("Mmon_PcBox", {}, "int")

    log.info("mojave-mon: initialized (Press [F6] or run Mmon_Setup in Goodsprings)")
end

function on_call(id, _args, _ctx)
    if id == fn_setup then
        spawn_mojave_mon_world()
        return 1
    elseif id == fn_catch then
        trigger_catch_sparkgecko()
        return 1
    elseif id == fn_fly then
        if not ignisaur_mounted then
            toggle_mount_ignisaur(true)
        end
        return 1
    elseif id == fn_fireball then
        fire_drake_fireball()
        return 1
    elseif id == fn_battle then
        start_trainer_battle()
        return 1
    elseif id == fn_attack1 then
        execute_battle_move(1)
        return 1
    elseif id == fn_pc_box then
        open_pc_box()
        return 1
    end
    return 0
end

function on_event_v02(kind, data)
    if kind == "movement-tick" then
        if data.actor == PLAYER then
            tick_mojave_mon(data.dt or 0.016)
        end
    elseif kind == "input-action" and data.pressed then
        local n = data.name
        if n == "mmon.setup" then
            spawn_mojave_mon_world()
        elseif n == "mmon.catch" then
            trigger_catch_sparkgecko()
        elseif n == "mmon.fly" then
            toggle_mount_ignisaur(false)
        elseif n == "mmon.fireball" then
            if ignisaur_mounted then fire_drake_fireball() end
        elseif n == "mmon.battle" then
            if battle_active then
                battle_active = false
                camera.clear_layer("mmon-battle")
                release_group(battle_hud)
                refresh_party_hud()
            else
                start_trainer_battle()
            end
        elseif n == "mmon.pcbox" then
            open_pc_box()
        elseif n == "mmon.move1" and battle_active then
            execute_battle_move(1)
        elseif n == "mmon.move2" and battle_active then
            execute_battle_move(2)
        elseif n == "mmon.move3" and battle_active then
            execute_battle_move(3)
        elseif n == "mmon.move4" and battle_active then
            execute_battle_move(4)
        end
    elseif kind == "terminal-choice" then
        if data.page_id == "pc_box" then
            if data.choice_id == "heal" then
                igni_hp = igni_max_hp
                audio.play_sound_2d("assets/audio/ball_catch.wav", 0.85, 1.15)
                ui.show_message("Mojave-mon Party restored to full HP!")
            end
            if active_terminal ~= nil then
                rpg_economy.close_terminal(active_terminal)
                active_terminal = nil
            end
        end
    end
end

function on_dialogue_choice(ev)
    if ev.choice_id == "start_battle" then
        start_trainer_battle()
        return { next_node_id = "end", text = "", choices = {}, close = true, duration_secs = 0.0 }
    elseif ev.choice_id == "ask_badges" then
        return {
            next_node_id = "badges",
            text = "Beat me here in Goodsprings and I'll hand over the Goodsprings Ember Badge! Watch out for Cactosaur's desert bloom.",
            choices = {
                { id = "start_battle", text = "[Battle!] Let's do this, Rex!", goodbye = true },
                { id = "bye", text = "I'll train up first.", goodbye = true },
            },
            close = false,
            duration_secs = 3.0,
        }
    end
    return { next_node_id = "end", text = "", choices = {}, close = true, duration_secs = 0.0 }
end
