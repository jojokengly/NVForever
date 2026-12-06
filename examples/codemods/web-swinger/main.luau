--!strict
-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Zero-ESP Spider-Man Web-Swinging, Ledge-Mantle Parkour & Sandevistan Demo (Code Mods 0.2 / Luau)

local PLAYER_REF = 0x14
local THWIP_WAV = "assets/audio/thwip.wav"
local LAYER_CAMERA = "webswing-cam"
local LAYER_AIR = "webswing-air"
local LAYER_SANDY_TIME = "webswing-sandevistan"
local LAYER_SANDY_POST = "webswing-sandevistan-post"

local swing_stiffness = 55.0
local swing_fov_boost = 14.0
local swing_bank_deg = 11.0
local sandevistan_scale = 0.25
local auto_demo_swing = false

local fn_demo_swing = 0
local tick_count = 0
local swing_active = false
local swing_anchor: { x: number, y: number, z: number }? = nil
local tether_handle: OwnedHandle? = nil
local web_core_handle: OwnedHandle? = nil
local web_sheath_handle: OwnedHandle? = nil
local sandevistan_active = false
local demo_triggered = false
local swing_bank_sign = 1.0

local function read_config()
    local st = config.get_float("swing_stiffness")
    if st ~= nil then
        swing_stiffness = math.clamp(st, 10.0, 150.0)
    end
    local fov = config.get_float("swing_fov_boost")
    if fov ~= nil then
        swing_fov_boost = math.clamp(fov, 0.0, 30.0)
    end
    local bank = config.get_float("swing_bank_deg")
    if bank ~= nil then
        swing_bank_deg = math.clamp(bank, 0.0, 25.0)
    end
    local ts = config.get_float("sandevistan_scale")
    if ts ~= nil then
        sandevistan_scale = math.clamp(ts, 0.1, 1.0)
    end
    local ad = config.get_bool("auto_demo_swing")
    if ad ~= nil then
        auto_demo_swing = ad
    end
end

local function player_pose(): (number, number, number, number)
    local ok_x, px = pcall(script.call, "GetPos", PLAYER_REF, { "X" })
    local ok_y, py = pcall(script.call, "GetPos", PLAYER_REF, { "Y" })
    local ok_z, pz = pcall(script.call, "GetPos", PLAYER_REF, { "Z" })
    local ok_a, heading = pcall(script.call, "GetAngle", PLAYER_REF, { "Z" })
    local x = if ok_x and type(px) == "number" then px else 0.0
    local y = if ok_y and type(py) == "number" then py else 0.0
    local z = if ok_z and type(pz) == "number" then pz else 0.0
    local deg = if ok_a and type(heading) == "number" then heading else 0.0
    return x, y, z, deg
end

local function heading_vectors(deg: number): (number, number, number, number)
    local rad = math.rad(deg)
    local fwd_x = math.sin(rad)
    local fwd_y = math.cos(rad)
    local right_x = math.cos(rad)
    local right_y = -math.sin(rad)
    return fwd_x, fwd_y, right_x, right_y
end

local function update_web_beam(px: number, py: number, pz: number, deg: number)
    local anchor = swing_anchor
    if anchor == nil then
        return
    end
    local fwd_x, fwd_y, right_x, right_y = heading_vectors(deg)
    -- Anchor the start slightly forward & right of the player's upper torso so the
    -- crisp white 3D web cable is clearly visible in both 1st- and 3rd-person views.
    local hand_pos = {
        x = px + fwd_x * 38.0 + right_x * 16.0,
        y = py + fwd_y * 38.0 + right_y * 16.0,
        z = pz + 96.0,
    }
    local sheath_h, _ = vfx.set_rope(web_sheath_handle, {
        start = hand_pos,
        ["end"] = anchor,
        width = 7.5,
        color = { r = 0.85, g = 0.92, b = 1.0 },
        alpha = 0.42,
        sag = 6.0,
        segments = 10,
        emissive = true,
    })
    if sheath_h ~= nil then
        web_sheath_handle = sheath_h
    end

    local core_h, _ = vfx.set_rope(web_core_handle, {
        start = hand_pos,
        ["end"] = anchor,
        width = 3.2,
        color = { r = 2.4, g = 2.4, b = 2.6 },
        alpha = 1.0,
        sag = 6.0,
        segments = 10,
        emissive = true,
    })
    if core_h ~= nil then
        web_core_handle = core_h
    end
end

local function stop_swing()
    if tether_handle ~= nil then
        physics.detach_tether(tether_handle)
        tether_handle = nil
    end
    if web_core_handle ~= nil then
        mod_scope.release_handle(web_core_handle)
        web_core_handle = nil
    end
    if web_sheath_handle ~= nil then
        mod_scope.release_handle(web_sheath_handle)
        web_sheath_handle = nil
    end
    if swing_active then
        camera.clear_layer(LAYER_CAMERA)
        mod_scope.clear_layer(LAYER_AIR)
        swing_active = false
        swing_anchor = nil
        log.info("web-swinger: web released")
    end
end

local function start_swing()
    stop_swing()
    local px, py, pz, deg = player_pose()
    local fwd_x, fwd_y, right_x, right_y = heading_vectors(deg)

    -- Raycast forward and upward to latch onto Goodsprings rooftops, water towers, or cliffs.
    local eye = { x = px, y = py, z = pz + 110.0 }
    local probe_end = {
        x = px + fwd_x * 1600.0 + right_x * 120.0,
        y = py + fwd_y * 1600.0 + right_y * 120.0,
        z = pz + 850.0,
    }
    local hit, _ = spatial.raycast(eye, probe_end)
    local anchor: { x: number, y: number, z: number }
    if hit ~= nil and hit.distance > 180.0 then
        anchor = {
            x = hit.point.x,
            y = hit.point.y,
            z = math.max(hit.point.z, pz + 260.0),
        }
    else
        -- Sky-swing fallback: anchor high above the forward skyline so swings always feel responsive.
        anchor = {
            x = px + fwd_x * 520.0 + right_x * 90.0,
            y = py + fwd_y * 520.0 + right_y * 90.0,
            z = pz + 560.0,
        }
    end

    local dx = anchor.x - px
    local dy = anchor.y - py
    local dz = anchor.z - (pz + 96.0)
    local dist = math.sqrt(dx * dx + dy * dy + dz * dz)
    local rest_length = math.clamp(dist * 0.92, 160.0, 1400.0)

    local h, err = physics.attach_tether(
        PLAYER_REF,
        anchor,
        rest_length,
        swing_stiffness,
        3.5,
        "pendulum"
    )
    if h == nil then
        if err ~= nil then
            log.warn("web-swinger: attach_tether failed (" .. err.code .. "): " .. err.message)
        end
        return
    end

    tether_handle = h
    swing_anchor = anchor
    swing_active = true
    swing_bank_sign = -swing_bank_sign

    physics.set_air_control(
        { name = LAYER_AIR, priority = 10, weight = 1.0, mode = "override" },
        2.5
    )
    physics.add_impulse(PLAYER_REF, {
        x = fwd_x * 260.0,
        y = fwd_y * 260.0,
        z = 340.0,
    })

    camera.set_layer(
        { name = LAYER_CAMERA, priority = 15, weight = 1.0, mode = "override" },
        {
            fov_offset = swing_fov_boost,
            roll_deg = swing_bank_deg * swing_bank_sign,
            trauma_shake = 0.20,
        }
    )

    update_web_beam(px, py, pz, deg)

    audio.play_sound_3d(
        THWIP_WAV,
        { x = px, y = py, z = pz + 100.0 },
        0.9,
        0.96 + random.next_f32() * 0.12,
        150.0,
        2400.0
    )

    log.info(string.format(
        "web-swinger: THWIP! attached pendulum tether to (%.1f, %.1f, %.1f) len=%.1f",
        anchor.x,
        anchor.y,
        anchor.z,
        rest_length
    ))
end

local function try_ledge_mantle()
    local px, py, pz, deg = player_pose()
    local fwd_x, fwd_y = heading_vectors(deg)
    local ledge, _ = physics.find_ledge(
        { x = px, y = py, z = pz },
        { x = fwd_x, y = fwd_y, z = 0.0 },
        160.0,
        120.0
    )
    if ledge ~= nil then
        physics.set_velocity(PLAYER_REF, {
            x = fwd_x * 240.0,
            y = fwd_y * 240.0,
            z = math.clamp(ledge.ledge_height * 4.0 + 180.0, 260.0, 620.0),
        })
        log.info(string.format("web-swinger: ledge mantle vault (height=%.1f)", ledge.ledge_height))
    end
end

local function toggle_sandevistan()
    sandevistan_active = not sandevistan_active
    if sandevistan_active then
        physics.set_time_scale(
            { name = LAYER_SANDY_TIME, priority = 20, weight = 1.0, mode = "override" },
            sandevistan_scale,
            0.90
        )
        vfx.set_post_process_layer(
            { name = LAYER_SANDY_POST, priority = 20, weight = 0.65, mode = "override" },
            {
                chromatic_aberration = 0.12,
                vignette_intensity = 0.22,
                grade_tint = { r = 0.78, g = 0.96, b = 1.15 },
                saturation = 1.12,
            }
        )
        log.info("web-swinger: Sandevistan slow-motion ENGAGED")
    else
        mod_scope.clear_layer(LAYER_SANDY_TIME)
        vfx.clear_post_process_layer(LAYER_SANDY_POST)
        log.info("web-swinger: Sandevistan slow-motion disengaged")
    end
end

function on_init()
    read_config()
    input.register_action("web_swing", "KeyE")
    input.register_action("mantle", "KeyF")
    input.register_action("sandevistan_slowmo", "KeyG")
    hooks.register("fall-damage")
    events.subscribe("tick")
    events_v02.subscribe("input-action")
    fn_demo_swing = script.register_function("WebSwing_DemoSwing", {}, "text")
    log.info("Web-Swinger & Parkour 0.2 initialized (E=swing, F=mantle, G=Sandevistan, console WebSwing_DemoSwing)")
end

function on_call(id: number, _args: { any }, _ctx: any)
    if id == fn_demo_swing then
        start_swing()
        return "swinging"
    end
    return nil
end

function on_hook(kind: HookKind, _data: any): number?
    if kind == "fall-damage" and swing_active then
        return 0.0
    end
    return nil
end

function on_event_v02(kind: EventKindV02, data: any)
    if kind == "input-action" then
        if data.name == "web_swing" then
            if data.pressed then
                start_swing()
            else
                stop_swing()
            end
        elseif data.name == "mantle" and data.pressed then
            try_ledge_mantle()
        elseif data.name == "sandevistan_slowmo" and data.pressed then
            toggle_sandevistan()
        end
    end
end

function on_event(kind: EventKind, _data: any)
    if kind == "tick" then
        tick_count += 1
        if auto_demo_swing and not demo_triggered and tick_count >= 12 then
            demo_triggered = true
            start_swing()
        end
        if swing_active then
            local px, py, pz, deg = player_pose()
            update_web_beam(px, py, pz, deg)
        end
    end
end

function on_config_changed(_key: string)
    read_config()
    log.info("Web-Swinger & Parkour configuration updated")
end

function on_shutdown()
    log.info("Web-Swinger & Parkour shutting down; host will retire all tethers, beams, camera layers, and binds")
end
