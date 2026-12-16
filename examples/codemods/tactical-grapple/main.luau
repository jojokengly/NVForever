-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Tactical Grapple | Code Mods 0.3
local PLAYER_REF = 0x14
local UNITS_PER_METER = 70.0

local WAV_FIRE = "assets/grapple_fire.wav"
local WAV_LATCH = "assets/grapple_latch.wav"
local WAV_REEL = "assets/grapple_reel.wav"
local WAV_RELEASE = "assets/grapple_release.wav"

local LAYER_CAMERA = "tactical-grapple-cam"
local LAYER_AIR = "tactical-grapple-air"
local WAV_WIND = "assets/grapple_wind.wav"
local UP = { x = 0, y = 0, z = 1 }
local AMBER = { r = 1, g = 0.71, b = 0.25, a = 1 }
local STEEL = { r = 0.32, g = 0.34, b = 0.35 }
local SILVER = { r = 0.88, g = 0.83, b = 0.71 }
local clamp = math.clamp
type ModeKind = "spring" | "pendulum"

-- Configurable settings (loaded from config.toml, live-tuned in Grapple_Panel)
local active_mode: ModeKind = "spring"
local max_range = 2400.0
local pull_strength = 125.0
local swing_stiffness = 65.0
local cooldown_secs = 0.75
local fall_cushion_secs = 3.5
local fov_boost_deg = 14.0
local show_hud = true
local auto_demo = false

-- Interactive ui_menus panel state
local panel: any = nil
local panel_visible = false

-- Console function IDs
local fn_mode = 0
local fn_panel = 0
local fn_fire = 0
local fn_demo = 0

local function mode_label(m: ModeKind): string
    return if m == "spring" then "ZIP-PULL" else "SWING"
end

local function read_config()
    local dm = config.get_text("default_mode")
    if dm == "pendulum" or dm == "swing" then
        active_mode = "pendulum"
    elseif dm == "spring" or dm == "zip" then
        active_mode = "spring"
    end

    local mr = config.get_float("max_range")
    if mr ~= nil then
        max_range = clamp(mr, 700.0, 4500.0)
    end

    local ps = config.get_float("pull_strength")
    if ps ~= nil then
        pull_strength = clamp(ps, 30.0, 250.0)
    end

    local ss = config.get_float("swing_stiffness")
    if ss ~= nil then
        swing_stiffness = clamp(ss, 15.0, 160.0)
    end

    local cd = config.get_float("cooldown_secs")
    if cd ~= nil then
        cooldown_secs = clamp(cd, 0.1, 5.0)
    end

    local fc = config.get_float("fall_cushion_secs")
    if fc ~= nil then
        fall_cushion_secs = clamp(fc, 0.0, 10.0)
    end

    local fb = config.get_float("fov_boost_deg")
    if fb ~= nil then
        fov_boost_deg = clamp(fb, 0.0, 28.0)
    end

    local sh = config.get_bool("show_hud")
    if sh ~= nil then
        show_hud = sh
    end

    local ad = config.get_bool("auto_demo")
    if ad ~= nil then
        auto_demo = ad
    end
end

-- Camera projection is normalized, with depth measured along the view axis.
-- Differencing depth * screen offset recovers the two other axes, including roll.
local function v(x, y, z)
    return { x = x, y = y, z = z }
end
local function add(a, b, scale)
    return v(a.x + b.x * scale, a.y + b.y * scale, a.z + b.z * scale)
end
local function sub(a, b)
    return add(a, b, -1)
end
local function dot(a, b)
    return a.x * b.x + a.y * b.y + a.z * b.z
end
local function length(a)
    return math.sqrt(dot(a, a))
end
local function unit(a)
    local n = length(a)
    if n < 0.00001 then
        return nil
    end
    return v(a.x / n, a.y / n, a.z / n)
end
local function view(eye)
    local project = hud_overlay.world_to_screen
    local a = add(eye, v(37, 29, 17), 1)
    local s = project(a)
    local x = project(add(a, v(160, 0, 0), 1))
    local y = project(add(a, v(0, 160, 0), 1))
    local z = project(add(a, v(0, 0, 160), 1))
    if not (s and x and y and z) then
        return nil
    end
    local function axis(key)
        local function component(p)
            return p.depth * (key and (p[key] - 0.5) or 1)
        end
        local base = component(s)
        local gradient = v(component(x) - base, component(y) - base, component(z) - base)
        return unit(gradient), base * 160 / math.max(0.00001, length(gradient))
    end
    local f, df = axis(nil)
    local r, dr = axis("x")
    local down, dd = axis("y")
    if not (f and r and down) then
        return nil
    end
    local origin = add(add(add(a, f, -df), r, -dr), down, -dd)
    if length(sub(origin, eye)) > 650 then
        return nil
    end
    return { origin = origin, forward = f, right = r, down = down }
end

local function release(group)
    for k, handle in pairs(group) do
        mod_scope.release_handle(handle)
        group[k] = nil
    end
end

local function overlay(group, id, spec)
    local handle = group[id]
    local draw = spec.text and hud_overlay.draw_text or hud_overlay.draw_rect
    local update = spec.text and hud_overlay.update_text or hud_overlay.update_rect
    if handle and update(handle, spec) then
        return
    end
    group[id] = draw(spec)
end

local feet, velocity = nil, v(0, 0, 0)
local grounded, swimming = false, false
local line, demo = nil, nil
local cooldown, cushion, heat, bank = 0, 0, 0, 0
local lock, focus, probe_time = nil, 0, 0
local brackets, gauge = {}, {}
local wind, camera_live, demo_started = nil, false, false
local clock, last_mantle, coast = 0, -1, 0
local function free_air(seconds)
    -- Native steering also damps the no-input tangent. Bypass it while the line
    -- is out and briefly on release, then return control on touchdown.
    coast = seconds
    physics.set_air_control({ name = LAYER_AIR, priority = 12, mode = "override" }, 0)
end
local function eye()
    return add(feet, UP, 114)
end
-- Default controller height * native tether attachment ratio.
local function harness()
    return add(feet, UP, 92.8)
end
local function smooth(t)
    t = clamp(t, 0, 1)
    return t * t * (3 - 2 * t)
end
local function level(d)
    return unit(v(d.x, d.y, 0))
end

local function sight()
    if not feet or swimming or cooldown > 0 then
        return nil
    end
    local cam = view(eye())
    if not cam then
        return nil
    end
    -- Start just ahead of the player plane, even with the camera over a shoulder.
    local offset = math.max(0, dot(sub(eye(), cam.origin), cam.forward))
    local start = add(cam.origin, cam.forward, offset + 32)
    local hit = spatial.raycast(start, add(cam.origin, cam.forward, offset + max_range))
    if not hit or hit.hit_ref == PLAYER_REF then
        return nil
    end
    local dist = length(sub(hit.point, eye()))
    if dist < 210 or dist > max_range then
        return nil
    end
    if active_mode == "pendulum" and hit.point.z < eye().z + 65 then
        return nil
    end
    return hit
end

local function draw_hud(dt)
    if not show_hud or panel_visible or not feet then
        release(brackets)
        release(gauge)
        return
    end
    if lock and not line and cooldown <= 0 then
        focus = math.min(1, focus + dt / 0.18)
        local f = smooth(focus)
        local x, y = 0.016 - 0.006 * f, 0.028 - 0.011 * f
        local gold = { r = 1, g = 0.74, b = 0.29, a = 0.48 + 0.46 * f }
        local i = 0
        for sx = -1, 1, 2 do
            for sy = -1, 1, 2 do
                local px, py = 0.5 + sx * x, 0.5 + sy * y
                i += 1
                overlay(
                    brackets,
                    i,
                    {
                        x = px - (sx > 0 and 0.004 or 0),
                        y = py - 0.001,
                        w = 0.004,
                        h = 0.002,
                        fill = gold,
                        z_order = 13,
                    }
                )
                i += 1
                overlay(
                    brackets,
                    i,
                    {
                        x = px - 0.00055,
                        y = py - (sy > 0 and 0.007 or 0),
                        w = 0.0011,
                        h = 0.007,
                        fill = gold,
                        z_order = 13,
                    }
                )
            end
        end
        local range =
            string.format("[%dm]", math.floor(length(sub(lock.point, eye())) / UNITS_PER_METER + 0.5))
        -- HUD text is positioned at its left edge even when justification is centered.
        overlay(
            brackets,
            "range",
            {
                x = 0.5 - #range * 0.00265,
                y = 0.528,
                text = range,
                font_size = 13,
                color = gold,
                shadow = true,
                z_order = 14,
            }
        )
    else
        focus = 0
        release(brackets)
    end
    if line or cushion > 0 or cooldown > 0 then
        local fraction = line and line.tension or clamp(cushion / math.max(0.01, fall_cushion_secs), 0, 1)
        local alpha = line and 1 or smooth(math.max(cushion, cooldown) / 0.3)
        overlay(
            gauge,
            1,
            {
                x = 0.477,
                y = 0.564,
                w = 0.046,
                h = 0.003,
                fill = { r = 0.09, g = 0.06, b = 0.03, a = 0.55 * alpha },
                z_order = 11,
            }
        )
        overlay(
            gauge,
            2,
            {
                x = 0.477,
                y = 0.564,
                w = math.max(0.0001, 0.046 * fraction),
                h = 0.003,
                fill = { r = 1, g = 0.74, b = 0.32, a = 0.9 * alpha },
                z_order = 12,
            }
        )
        if cooldown > 0 then
            overlay(
                gauge,
                3,
                {
                    x = 0.477,
                    y = 0.57,
                    w = 0.046 * clamp(cooldown / cooldown_secs, 0.01, 1),
                    h = 0.002,
                    fill = { r = 1, g = 0.45, b = 0.12, a = alpha },
                    z_order = 12,
                }
            )
        elseif gauge[3] then
            mod_scope.release_handle(gauge[3])
            gauge[3] = nil
        end
    else
        release(gauge)
    end
end

local function impact(hit)
    local p = add(hit.point, hit.normal, 3)
    vfx.burst_particles({
        position = p,
        velocity = add(v(0, 0, 48), hit.normal, 126),
        spread_angle = 1.1,
        lifetime = 0.23,
        size_start = 2.1,
        size_end = 0.45,
        color_start = SILVER,
        color_end = AMBER,
        alpha = 0.89,
        gravity = -410,
        burst_count = 9,
        additive = true,
        emit_radius = 2,
    })
    vfx.burst_particles({
        position = p,
        velocity = add(v(0, 0, 18), hit.normal, 34),
        spread_angle = 1.35,
        lifetime = 0.43,
        size_start = 4,
        size_end = 13,
        color_start = { r = 0.61, g = 0.48, b = 0.34 },
        color_end = STEEL,
        alpha = 0.2,
        gravity = -48,
        burst_count = 5,
        additive = false,
        emit_radius = 4,
    })
    audio.play_sound_3d(WAV_LATCH, p, 0.74, 1, 260, 4100)
end

local function cable(cam)
    local l = line
    if not l or not cam then
        return
    end
    local origin = add(add(add(cam.origin, cam.forward, 28), cam.right, 19), cam.down, 21)
    local tip = add(l.hit.point, l.hit.normal, 3)
    local axis = unit(sub(origin, tip))
    if not axis then
        return
    end
    local sag = (1 - l.tension) * math.min(32, l.rest * 0.025)
    local function strand(i, a, b, width, color, droop, glint)
        local h = vfx.set_rope(
            l.ropes[i],
            {
                start = a,
                ["end"] = b,
                width = width,
                color = color,
                sag = droop,
                segments = droop > 0 and 10 or 1,
                alpha = 1,
                emissive = glint,
            }
        )
        if h then
            l.ropes[i] = h
        end
    end
    strand(1, origin, tip, 1.45, STEEL, sag, false)
    strand(2, add(origin, cam.right, 0.46), add(tip, cam.right, 0.46), 0.36, SILVER, sag, true)
    -- Two barbs and a crossed steel winding on the ferrule.
    local end_cap = add(tip, axis, 24)
    strand(3, tip, end_cap, 3.6, STEEL, 0, false)
    for side = -1, 1, 2 do
        local hook = add(add(tip, axis, 12), cam.right, side * 8)
        strand(4 + (side + 1), tip, hook, 1.8, SILVER, 0, false)
        strand(5 + (side + 1), hook, add(add(tip, axis, 5), cam.right, side * 9), 1.25, AMBER, 0, true)
        strand(
            8 + (side + 1) / 2,
            add(add(tip, axis, 13), cam.right, side * 2),
            add(end_cap, cam.right, -side * 2),
            0.92,
            SILVER,
            0,
            true
        )
    end
end

local function reset_camera()
    if camera_live then
        camera.clear_layer(LAYER_CAMERA)
    end
    if wind then
        audio.stop_sound(wind)
    end
    camera_live, wind, heat, bank = false, nil, 0, 0
end

local function feedback(dt, cam)
    if not line and not camera_live then
        return
    end
    local speed = length(velocity)
    local target = line and smooth((speed - 90) / 1140) or 0
    local blend = 1 - math.exp(-dt * 9)
    heat += (target - heat) * blend
    local roll = line and cam and line.mode == "pendulum" and clamp(-dot(velocity, cam.right) * 0.012, -8, 8)
        or 0
    bank += (roll - bank) * blend
    if not line and heat < 0.012 and math.abs(bank) < 0.08 then
        reset_camera()
        return
    end
    local patch = { fov_offset = fov_boost_deg * heat, roll_deg = bank }
    if demo and line then
        local d = sub(line.hit.point, eye())
        local facing = unit(d)
        if facing then
            local t = smooth(line.age / 0.36)
            local aim = add(add(v(0, 0, 0), demo.start, 1 - t), facing, t)
            -- Look through the crest instead of pitching down at the hook.
            if line.mode == "spring" then
                aim.z = math.max(0.04, aim.z)
            end
            patch.world_target = add(eye(), aim, 1400)
        end
    end
    camera.set_layer({ name = LAYER_CAMERA, priority = 16, mode = "override" }, patch)
    camera_live = true
    if wind then
        audio.update_sound(wind, 0.32 * heat, 0.83 + 0.33 * heat)
    end
end

local function detach(quiet)
    if not line then
        return
    end
    physics.detach_tether(line.handle)
    if not quiet then
        free_air(0.72)
    end
    release(line.ropes)
    if not quiet then
        cooldown, cushion = cooldown_secs, fall_cushion_secs
        audio.play_sound_2d(WAV_RELEASE, 0.49, 1)
    end
    line, lock = nil, nil
end

local function cancel()
    demo = nil
    detach(false)
end

local function latch(hit, mode)
    if not hit or line or not feet or swimming or panel_visible then
        return false
    end
    local dist = length(sub(hit.point, harness()))
    local zip = mode == "spring"
    local k = zip and pull_strength or swing_stiffness
    local handle = physics.attach_tether(PLAYER_REF, hit.point, dist, k, zip and 3.5 or 0.45, mode)
    if not handle then
        return false
    end
    line = {
        handle = handle,
        hit = hit,
        mode = mode,
        age = 0,
        rest = dist,
        initial = dist,
        k = k,
        tension = 0.1,
        ropes = {},
        launched = grounded,
        rise = hit.point.z - feet.z,
        high = hit.point.z > eye().z + 40,
    }
    lock, cooldown, cushion = nil, 0, 0
    free_air(0)
    if grounded then
        physics.add_impulse(PLAYER_REF, v(0, 0, zip and 165 or 310))
    end
    if not zip and (grounded or demo) then
        -- Start across the line. Free airborne catches retain their incoming tangent.
        local side = level(sub(hit.point, feet)) or v(0, 1, 0)
        local tangent = v(side.y, -side.x, 0)
        -- Pick the open side of the street for the showcase launch.
        if demo then
            local street = v(-68300, 1850, feet.z)
            if length(sub(street, feet)) < 3800 and dot(tangent, sub(street, feet)) < 0 then
                tangent = add(v(0, 0, 0), tangent, -1)
            end
        end
        local lateral = dot(velocity, tangent)
        local sign = lateral < 0 and -1 or 1
        local kick = math.max(0, (demo and 510 or 295) - math.abs(lateral))
        physics.add_impulse(PLAYER_REF, add(v(0, 0, 0), tangent, sign * kick))
    end
    audio.play_sound_2d(WAV_FIRE, 0.61, 1)
    if not wind then
        wind = audio.attach_sound_to_ref(WAV_WIND, PLAYER_REF, 0.01, 0.9, 220, 1700, true)
    end
    log.info(
        string.format(
            "Tactical Grapple %s %.1fm, rise %.1fm",
            mode_label(mode),
            dist / UNITS_PER_METER,
            (hit.point.z - feet.z) / UNITS_PER_METER
        )
    )
    return true
end

local function mantle(fwd, reach)
    if not fwd or clock - last_mantle < 0.48 or swimming then
        return false
    end
    local ledge = physics.find_ledge(feet, fwd, 195, reach)
    if not ledge or ledge.ledge_height <= 0 or ledge.surface_normal.z < 0.60 then
        return false
    end
    local dir = level(sub(ledge.target_point, feet))
    if not dir then
        return false
    end
    local vz = math.sqrt(2 * 687 * (ledge.ledge_height + 26))
    local horizontal = clamp(dot(velocity, dir), 235, 410)
    local boost = add(v(0, 0, math.max(0, vz - velocity.z)), dir, horizontal - dot(velocity, dir))
    detach(false)
    free_air(0.6)
    physics.add_impulse(PLAYER_REF, boost)
    last_mantle, cushion = clock, fall_cushion_secs
    return true
end

local function move(dt)
    local l = line
    l.age += dt
    local delta = sub(l.hit.point, harness())
    local distance = length(delta)
    local dir = unit(delta)
    if not dir or swimming or l.age > 12 then
        cancel()
        return
    end
    if not l.struck and l.age >= 0.065 then
        l.struck = true
        impact(l.hit)
        if l.mode == "spring" then
            audio.play_sound_2d(WAV_REEL, 0.24, 1)
        end
    end
    local horizontal = math.sqrt(delta.x ^ 2 + delta.y ^ 2)
    if l.mode == "spring" then
        -- Carry through open air above a roof. Pulling back down toward the
        -- anchor here would reverse the arc and slam the player into the lip.
        if l.high and horizontal < 245 and delta.z < -128 and velocity.z > -200 then
            if demo then
                local f = level(delta)
                if f then
                    physics.add_impulse(PLAYER_REF, add(v(0, 0, 0), f, math.min(0, 590 - dot(velocity, f))))
                end
            end
            detach(false)
            return
        end
        if l.high and horizontal < 190 and l.age > 0.16 and math.abs(delta.z) < 160 then
            if mantle(level(delta), 190) then
                return
            end
        end
        if distance < 104 or (horizontal < 65 and math.abs(delta.z) < 145) or l.age > 5 then
            detach(false)
            return
        end
        -- The native spring pulls only when stretched. Command a bounded extension
        -- from the closing speed error instead of preloading half the rope at fire.
        local ramp = smooth((l.age - 0.04) / 0.37)
        local cruise = (765 + 3.65 * l.k) * ramp
        local desired = math.min(cruise, math.sqrt(2 * 1480 * math.max(0, distance - 85)) + 115)
        local closing = dot(velocity, dir)
        local accel = clamp((desired - closing) * 5, 0, 2650)
        l.rest = math.max(55, distance - accel / l.k)
        l.tension = 0.48 + 0.52 * clamp(accel / 2000, 0, 1)
        local brake = clamp((closing - desired) * 6, 0, 2100)
        local travel = clamp(1 - distance / l.initial, 0, 1)
        local lift = (1 - smooth(travel / 0.72)) * math.sin(math.pi * clamp(l.age / 0.78, 0, 1))
        local upward = 465 + 620 * lift
        if l.high and horizontal < 380 and delta.z > -115 then
            upward += clamp((290 - velocity.z) * 5, 0, 1450)
        end
        physics.add_impulse(PLAYER_REF, add(v(0, 0, upward * dt), dir, -brake * dt))
    else
        -- Native pendulum projects only outward radial velocity. For a ground
        -- start take up slack gradually, then hold a fixed radius through the arc.
        if l.launched or demo then
            local drop = math.max(0, l.rise)
            if not l.radius then
                l.radius = math.max(145, math.min(l.initial, drop - 215))
            end
            local winch = demo and 1040 or 625
            l.rest = math.max(l.radius, l.rest - dt * winch * smooth(l.age / 0.42))
            if l.rest > l.radius + 50 and l.launched then
                -- Support the takeoff only until the winch clears street level.
                local lift = clamp(650 + (l.hit.point.z - feet.z - 180) * 1.2 - velocity.z, 0, 1050)
                physics.add_impulse(PLAYER_REF, v(0, 0, lift * dt))
            end
        end
        l.tension = clamp(1 - (l.rest - distance) / 85, 0.06, 1)
        if demo and (l.age > 3.65 or (l.age > 1.4 and velocity.z > 65 and distance < l.initial * 0.42)) then
            detach(false)
            return
        end
    end
    if not physics.update_tether(l.handle, l.hit.point, l.rest) then
        cancel()
    end
end

-- [design] The stock Goodsprings building origins guide a search, never an
-- attachment. Only an actual elevated collision can win. Search across the
-- street first, then around the camera for other settlements and modded maps.
local function showcase_hit(cam, mode)
    local start = eye()
    local best, score = nil, -math.huge
    local range = math.max(max_range, 3400)
    -- From one roof, an adjacent high lip may be below eye level. Only
    -- accept it if we can also measure a genuine drop to the ground below.
    local terrain = mode == "pendulum" and spatial.sample_terrain_height(start.x, start.y)
    local rooftop = terrain and feet.z - terrain >= 145
    local slopes = rooftop and { -0.18, -0.12, -0.075, -0.04, 0, 0.08, 0.18, 0.32 }
        or { 0.065, 0.095, 0.13, 0.165, 0.21, 0.31, 0.49, 0.75 }
    local function scan(axis, bonus)
        if not axis then
            return
        end
        for _, slope in ipairs(slopes) do
            local d = unit(add(axis, UP, slope))
            local hit = spatial.raycast(add(start, d, 32), add(start, d, range))
            if hit and hit.hit_ref ~= PLAYER_REF then
                local rise = hit.point.z - start.z
                local dist = length(sub(hit.point, start))
                local overhead = rise >= 112
                if rooftop and not overhead and rise >= -235 and dist >= 640 then
                    local ground = spatial.sample_terrain_height(hit.point.x, hit.point.y)
                    overhead = ground and hit.point.z - ground >= 260
                end
                if overhead and dist >= 640 and dist <= range then
                    local s = bonus + rise + math.min(dist, 2100) * 0.11 + dot(axis, cam.forward) * 65
                    if s > score then
                        best, score = hit, s
                    end
                end
            end
        end
    end
    for _, building in ipairs({ v(-67970, 3904, 8368), v(-69290, 3875, 8362) }) do
        local delta = sub(building, start)
        if length(delta) < 4200 then
            for _, offset in ipairs({ 0, 280, -280 }) do
                scan(level(add(delta, v(1, 0, 0), offset)), 420)
            end
        end
    end
    if not best then
        local f = level(cam.forward) or v(0, 1, 0)
        for i = 0, 11 do
            local yaw = i * math.pi / 6
            scan(add(add(v(0, 0, 0), f, math.cos(yaw)), v(f.y, -f.x, 0), math.sin(yaw)), 0)
        end
    end
    -- Walk the winning ray up to the eaves, keeping the same facade.
    if best then
        local target = best.point
        local low, high = 0, 172
        for _ = 1, 5 do
            local lift = (low + high) / 2
            local d = unit(sub(add(target, UP, lift), start))
            local edge = spatial.raycast(add(start, d, 32), add(start, d, range))
            if
                edge
                and edge.hit_ref ~= PLAYER_REF
                and edge.point.z > best.point.z
                and length(sub(edge.point, target)) < 240
            then
                low, best = lift, edge
            else
                high = lift
            end
        end
    end
    return best
end

local function begin_demo(mode, chain)
    if not feet or swimming or panel_visible or line then
        return false
    end
    local cam = view(eye())
    if not cam then
        demo = nil
        return false
    end
    local hit = showcase_hit(cam, mode)
    if not hit then
        demo = nil
        return false
    end
    demo = { start = cam.forward, chain = chain, wait = 0 }
    if not latch(hit, mode) then
        demo = nil
        return false
    end
    return true
end

local function fire()
    if line or demo then
        cancel()
        return "released"
    end
    return latch(sight(), active_mode) and "latched" or "missed"
end

local function sync_panel_widgets()
    if panel == nil then
        return
    end
    ui_menus.set_widget_value(panel, "status_lbl", {
        kind = "text",
        value = string.format(
            "%s     /     %.0f m reach     /     %.1f s landing cushion",
            mode_label(active_mode),
            max_range / UNITS_PER_METER,
            fall_cushion_secs
        ),
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "mode_btn",
        kind = "button",
        order = 1,
        grid_span = 1,
        label = "MODE: " .. mode_label(active_mode) .. " (SWITCH)",
        enabled = true,
        accent = true,
    })
    ui_menus.set_widget_value(panel, "hud_toggle", { kind = "toggle", value = show_hud })
    ui_menus.set_widget_value(panel, "range_slider", { kind = "slider", value = max_range })
    ui_menus.set_widget_value(panel, "pull_slider", { kind = "slider", value = pull_strength })
    ui_menus.set_widget_value(panel, "swing_slider", { kind = "slider", value = swing_stiffness })
    ui_menus.set_widget_value(panel, "cushion_slider", { kind = "slider", value = fall_cushion_secs })
end

local function build_panel()
    if panel ~= nil then
        ui_menus.destroy_panel(panel)
        panel = nil
    end

    local p, err = ui_menus.create_panel({
        panel_key = "tactical_grapple_config",
        title = "TRAIL RIG   /   GRAPPLE SETTINGS",
        x = 0.16,
        y = 0.14,
        w = 0.68,
        h = 0.70,
        modal = true,
        layout = "grid",
        grid_columns = 2,
        bg_color = { r = 0.07, g = 0.06, b = 0.04, a = 0.88 },
        border_color = { r = 0.95, g = 0.68, b = 0.20, a = 0.95 },
        accent_color = { r = 1.0, g = 0.74, b = 0.28, a = 1.0 },
        visible = false,
    })
    if not p then
        log.warn("tactical-grapple: create_panel failed: " .. tostring(err and err.message))
        return
    end
    panel = p

    ui_menus.upsert_widget(panel, {
        widget_id = "status_lbl",
        kind = "label",
        order = 0,
        grid_span = 2,
        text = "MODE: ZIP-PULL",
        font_size = 13.5,
        color = { r = 1.0, g = 0.74, b = 0.28, a = 1.0 },
        align = "left",
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "mode_btn",
        kind = "button",
        order = 1,
        grid_span = 1,
        label = "MODE: ZIP-PULL (SWITCH)",
        enabled = true,
        accent = true,
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "hud_toggle",
        kind = "toggle",
        order = 2,
        grid_span = 1,
        label = "Show sight brackets",
        checked = show_hud,
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "range_slider",
        kind = "slider",
        order = 3,
        grid_span = 2,
        label = "Max Grapple Range (game units)",
        min = 700.0,
        max = 4500.0,
        step = 100.0,
        value = max_range,
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "pull_slider",
        kind = "slider",
        order = 4,
        grid_span = 1,
        label = "Zip-Pull Strength",
        min = 30.0,
        max = 250.0,
        step = 5.0,
        value = pull_strength,
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "swing_slider",
        kind = "slider",
        order = 5,
        grid_span = 1,
        label = "Pendulum Stiffness",
        min = 15.0,
        max = 160.0,
        step = 5.0,
        value = swing_stiffness,
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "cushion_slider",
        kind = "slider",
        order = 6,
        grid_span = 2,
        label = "Landing cushion (seconds)",
        min = 0.0,
        max = 10.0,
        step = 0.5,
        value = fall_cushion_secs,
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "reset_btn",
        kind = "button",
        order = 7,
        grid_span = 1,
        label = "RESET DEFAULTS",
        enabled = true,
        accent = false,
    })
    ui_menus.upsert_widget(panel, {
        widget_id = "close_btn",
        kind = "button",
        order = 8,
        grid_span = 1,
        label = "CLOSE [F8]",
        enabled = true,
        accent = true,
    })

    sync_panel_widgets()
end

local function set_panel_open(open: boolean)
    if panel == nil then
        build_panel()
    end
    if panel == nil then
        return
    end
    if not ui_menus.set_panel_visible(panel, open) then
        return
    end
    if open then
        cancel()
        release(brackets)
        release(gauge)
    end
    panel_visible = open
    if open then
        sync_panel_widgets()
    end
end

local function switch_mode(requested: string?)
    if requested == "spring" or requested == "zip" or requested == "zip-pull" then
        active_mode = "spring"
    elseif requested == "pendulum" or requested == "swing" then
        active_mode = "pendulum"
    else
        active_mode = if active_mode == "spring" then "pendulum" else "spring"
    end
    audio.play_sound_2d(WAV_RELEASE, 0.45, if active_mode == "spring" then 1.35 else 0.85)
    sync_panel_widgets()
    lock, focus, probe_time = nil, 0, 0
end

function on_init()
    read_config()

    input.register_action("grapple_fire", "KeyG")
    input.register_action("grapple_mode", "KeyX")
    input.register_action("parkour_mantle", "KeyC")
    input.register_action("grapple_panel", "F8")

    input.register_action("grapple_launch", "Space")
    events.subscribe("game-loaded")
    events.subscribe("new-game")
    events.subscribe("death")
    hooks.register("fall-damage")

    events.subscribe("tick")
    events_v02.subscribe("movement-tick")
    events_v02.subscribe("input-action")
    events_v02.subscribe("jump")
    events_v03.subscribe("ui-menu")

    fn_mode = script.register_function(
        "Grapple_Mode",
        { { name = "mode", kind = "text", optional = true } },
        "text"
    )
    fn_panel = script.register_function(
        "Grapple_Panel",
        { { name = "visible", kind = "int", optional = true } },
        "int"
    )
    fn_fire = script.register_function("Grapple_Fire", {}, "text")
    fn_demo = script.register_function(
        "Grapple_Demo",
        { { name = "mode", kind = "text", optional = true } },
        "text"
    )
end

function on_call(id, args)
    local arg = args[1]
    if id == fn_mode then
        switch_mode(arg)
        return active_mode
    elseif id == fn_panel then
        if type(arg) == "number" then
            set_panel_open(arg ~= 0)
        else
            set_panel_open(not panel_visible)
        end
        return panel_visible and 1 or 0
    elseif id == fn_fire then
        return fire()
    elseif id == fn_demo then
        if demo or line then
            cancel()
            return "released"
        end
        local mode = (arg == "pendulum" or arg == "swing") and "pendulum" or "spring"
        if begin_demo(mode, arg == nil or arg == "") then
            return "demo-active"
        end
        return "no elevated surface"
    end
end

function on_hook(kind, data)
    if kind == "fall-damage" and data.actor == PLAYER_REF and (line or cushion > 0) then
        return 0
    end
    return nil
end

local function jump_out()
    if not line or line.mode ~= "pendulum" then
        return
    end
    local dir = level(velocity)
    cancel()
    physics.add_impulse(PLAYER_REF, add(v(0, 0, 255), dir or v(0, 0, 0), 96))
end

function on_event_v02(kind, data)
    if kind == "movement-tick" and data.actor == PLAYER_REF then
        feet, velocity, grounded, swimming = data.feet, data.velocity, data.grounded, data.swimming
        if (line or coast > 0) and not demo and not swimming then
            local x, y = input.axis("move-x"), input.axis("move-y")
            if math.abs(x) + math.abs(y) > 0.01 then
                local cam = view(eye())
                local f = cam and level(cam.forward)
                if f then
                    local push = add(v(f.y * x, -f.x * x, 0), f, y)
                    local strength = line and 515 or 355
                    physics.add_impulse(PLAYER_REF, add(v(0, 0, 0), push, strength * math.min(data.dt, 0.06)))
                end
            end
        end
        if line and data.dt > 0 then
            move(math.min(data.dt, 0.06))
        end
    elseif kind == "jump" and data.actor == PLAYER_REF then
        jump_out()
    elseif kind == "input-action" then
        if data.name == "grapple_panel" and data.pressed then
            set_panel_open(not panel_visible)
        elseif not panel_visible and data.pressed then
            if data.name == "grapple_fire" then
                fire()
            elseif data.name == "grapple_mode" then
                switch_mode(nil)
            elseif data.name == "grapple_launch" then
                jump_out()
            elseif data.name == "parkour_mantle" and feet and not line then
                local cam = view(eye())
                if cam then
                    mantle(level(cam.forward), 140)
                end
            end
        elseif data.name == "grapple_fire" and not data.pressed and line then
            cancel()
        end
    end
end

function on_event_v03(ev: any)
    if ev.kind ~= "ui-menu" or ev.panel_key ~= "tactical_grapple_config" or panel == nil then
        return
    end
    if ev.event_kind == "panel-closed" then
        panel_visible = false
    elseif ev.event_kind == "clicked" then
        if ev.widget_id == "mode_btn" then
            switch_mode(nil)
        elseif ev.widget_id == "reset_btn" then
            active_mode = "spring"
            max_range = 2400.0
            pull_strength = 125.0
            swing_stiffness = 65.0
            fall_cushion_secs = 3.5
            show_hud = true
            sync_panel_widgets()
        elseif ev.widget_id == "close_btn" then
            set_panel_open(false)
        end
    elseif ev.event_kind == "toggle-changed" and ev.widget_id == "hud_toggle" then
        show_hud = (ev.int_value ~= 0)
        sync_panel_widgets()
    elseif ev.event_kind == "slider-changed" then
        if ev.widget_id == "range_slider" then
            max_range = clamp(ev.float_value, 700.0, 4500.0)
        elseif ev.widget_id == "pull_slider" then
            pull_strength = clamp(ev.float_value, 30.0, 250.0)
        elseif ev.widget_id == "swing_slider" then
            swing_stiffness = clamp(ev.float_value, 15.0, 160.0)
        elseif ev.widget_id == "cushion_slider" then
            fall_cushion_secs = clamp(ev.float_value, 0.0, 10.0)
        end
        sync_panel_widgets()
    end
end

local function reset()
    detach(true)
    coast = 0
    mod_scope.clear_layer(LAYER_AIR)
    reset_camera()
    release(brackets)
    release(gauge)
    if panel_visible then
        set_panel_open(false)
    end
    feet, demo, lock = nil, nil, nil
    cooldown, cushion, focus, probe_time, clock, last_mantle = 0, 0, 0, 0, 0, -1
    demo_started = false
end

function on_event(kind, data)
    if kind == "new-game" or kind == "game-loaded" or (kind == "death" and data.actor == PLAYER_REF) then
        reset()
    elseif kind == "tick" and feet then
        local dt = math.max(0, data.dt)
        clock += dt
        if coast > 0 then
            coast = math.max(0, coast - dt)
            if coast <= 0 or swimming or (grounded and coast < 0.48) then
                mod_scope.clear_layer(LAYER_AIR)
                coast = 0
            end
        end
        cooldown = math.max(0, cooldown - dt)
        cushion = math.max(0, cushion - dt)
        if auto_demo and not demo_started and clock > 1.3 and not panel_visible and not line then
            demo_started = true
            begin_demo("spring", true)
        end
        if demo and not line then
            demo.wait += dt
            if demo.chain and demo.wait >= math.max(cooldown_secs, 0.8) and grounded then
                begin_demo("pendulum", false)
            elseif not demo.chain or demo.wait > math.max(3.4, cooldown_secs + 1) then
                demo = nil
            end
        end
        local cam = line and view(eye()) or nil
        feedback(dt, cam)
        if line then
            cable(cam)
        elseif not panel_visible and show_hud and cooldown <= 0 then
            probe_time -= dt
            if probe_time <= 0 then
                local hit = sight()
                if not hit or not lock or length(sub(hit.point, lock.point)) > 185 then
                    focus = 0
                end
                lock, probe_time = hit, 1 / 30
            end
        else
            lock = nil
        end
        draw_hud(dt)
    end
end

function on_config_changed(_key)
    read_config()
    sync_panel_widgets()
end

function on_shutdown()
    reset()
    if panel then
        ui_menus.destroy_panel(panel)
        panel = nil
    end
end
