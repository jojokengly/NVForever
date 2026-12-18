-- Mojave A-Life Warfare — Phase 1: Real 60-FPS Flying, Banking, Tilt-Rotor-Spinning & Landing Vertibirds
-- Drives multi-part PBR Vertibirds (assets/vertibird_hull.glb + twin assets/vertibird_rotor.glb)
-- along real 3D Bezier approach/flare/landing/takeoff/departure trajectories with spatial 3D rotor audio,
-- faction liveries, rotor-wash dust storms, camera rumble, and 4-man elite shock-troop deployment.

WarfareVertibird = {}

local active = {} -- list of flying Vertibird instances

local FACTION_TINTS = {
    ncr     = { r = 1.00, g = 0.98, b = 0.88 }, -- NCR Olive-Tan
    enclave = { r = 0.68, g = 0.72, b = 0.80 }, -- Enclave Stealth Gunmetal
    bos     = { r = 0.78, g = 0.92, b = 1.00 }, -- Brotherhood Steel-Blue
    legion  = { r = 1.00, g = 0.62, b = 0.58 }, -- Legion Crimson
}

-- Quaternion math (Bevy/glTF Y-up convention for mesh rotation)
local function q_mul(a, b)
    return {
        x = a.w * b.x + a.x * b.w + a.y * b.z - a.z * b.y,
        y = a.w * b.y - a.x * b.z + a.y * b.w + a.z * b.x,
        z = a.w * b.z + a.x * b.y - a.y * b.x + a.z * b.w,
        w = a.w * b.w - a.x * b.x - a.y * b.y - a.z * b.z,
    }
end

local function q_axis(ax, ay, az, angle)
    local h = angle * 0.5
    local s = math.sin(h)
    return { x = ax * s, y = ay * s, z = az * s, w = math.cos(h) }
end

-- Fallout Z-up quaternion (game_transform_to_bevy conjugates Z-up -> Bevy Y-up cleanly!)
local function q_from_zup(yaw, pitch, roll)
    local qz = q_axis(0, 0, 1, yaw)
    local qx = q_axis(1, 0, 0, pitch)
    local qy = q_axis(0, 1, 0, roll)
    return q_mul(q_mul(qz, qx), qy)
end

-- Exact quaternion vector rotation: rotates Fallout-space vector v by quaternion q (zero Euler drift!)
local function q_rotate_vec(q, v)
    local tx = 2.0 * (q.y * v.z - q.z * v.y)
    local ty = 2.0 * (q.z * v.x - q.x * v.z)
    local tz = 2.0 * (q.x * v.y - q.y * v.x)
    return {
        x = v.x + q.w * tx + (q.y * tz - q.z * ty),
        y = v.y + q.w * ty + (q.z * tx - q.x * tz),
        z = v.z + q.w * tz + (q.x * ty - q.y * tx),
    }
end

local function smoothstep(t)
    local c = math.max(0.0, math.min(1.0, t))
    return c * c * (3.0 - 2.0 * c)
end

local function quad_bezier(p0, p1, p2, t)
    local u = 1.0 - t
    return {
        x = u * u * p0.x + 2.0 * u * t * p1.x + t * t * p2.x,
        y = u * u * p0.y + 2.0 * u * t * p1.y + t * t * p2.y,
        z = u * u * p0.z + 2.0 * u * t * p1.z + t * t * p2.z,
    }
end

local function spawn_dust(pos, heavy)
    if not vfx then return end
    pcall(vfx.burst_particles, {
        position = { x = pos.x, y = pos.y, z = pos.z + 24.0 },
        velocity = { x = 0.0, y = 0.0, z = heavy and 130.0 or 65.0 },
        spread_angle = 1.45,
        lifetime = heavy and 2.3 or 1.3,
        size_start = heavy and 38.0 or 20.0,
        size_end = heavy and 155.0 or 90.0,
        color_start = { r = 0.72, g = 0.62, b = 0.46 },
        color_end = { r = 0.46, g = 0.40, b = 0.32 },
        alpha = 0.78,
        gravity = -14.0,
        burst_count = heavy and 44 or 18,
    })
end

local function update_vertibird_visuals(vb)
    -- Fallout Z-up rotation: nose points along +Z glTF (-Y Fallout), so add +pi to fly NOSE-FIRST!
    local fly_yaw = vb.yaw + math.pi
    local hull_rot = q_from_zup(-fly_yaw, vb.pitch, vb.roll)

    if vb.hull_h then
        pcall(vfx.update_mesh_instance, vb.hull_h, {
            translation = vb.pos,
            rotation = hull_rot,
            scale = 1.0,
        }, true)
    end

    -- Exact real FNV Vertibird wingtip hub positions in Fallout Z-up local space:
    -- glTF (+-367.3 right, +329.0 up, +152.7) -> Fallout (+-367.3 X, -152.7 Y, +329.0 Z)
    -- Rotated by the EXACT same hull_rot quaternion so rotors never drift off the nacelles!
    local rotor_tilt = vb.rotor_tilt or 0.0
    local spin_l = q_mul(hull_rot, q_mul(q_axis(1, 0, 0, rotor_tilt), q_axis(0, 0, 1, vb.rotor_angle)))
    local spin_r = q_mul(hull_rot, q_mul(q_axis(1, 0, 0, rotor_tilt), q_axis(0, 0, 1, -vb.rotor_angle)))

    local off_l = q_rotate_vec(hull_rot, { x = -367.3, y = -152.7, z = 329.0 })
    local off_r = q_rotate_vec(hull_rot, { x =  367.3, y = -152.7, z = 329.0 })

    if vb.rotor_l then
        pcall(vfx.update_mesh_instance, vb.rotor_l, {
            translation = { x = vb.pos.x + off_l.x, y = vb.pos.y + off_l.y, z = vb.pos.z + off_l.z },
            rotation = spin_l,
            scale = 1.0,
        }, true)
    end
    if vb.rotor_r then
        pcall(vfx.update_mesh_instance, vb.rotor_r, {
            translation = { x = vb.pos.x + off_r.x, y = vb.pos.y + off_r.y, z = vb.pos.z + off_r.z },
            rotation = spin_r,
            scale = 1.0,
        }, true)
    end
    if vb.strobe then
        pcall(vfx.update_dynamic_light, vb.strobe, {
            position = { x = vb.pos.x, y = vb.pos.y, z = vb.pos.z + 260.0 },
            color = vb.strobe_color,
            intensity = 6.5,
            radius = 1200.0,
            flicker_amplitude = 0.45,
            flicker_hz = 5.0,
        })
    end
    if vb.sound_h and audio and audio.update_sound then
        pcall(audio.update_sound, vb.sound_h, 0.85, vb.sound_pitch or 1.0, vb.pos)
    end
end

function WarfareVertibird.count()
    return #active
end

function WarfareVertibird.get_active()
    return active
end

-- Allows player/enemy gunfire to damage an airborne hostile Vertibird & shoot it down!
function WarfareVertibird.damage_near(shooter_pos, shooter_faction, dmg)
    if not shooter_pos then return false end
    for _, vb in ipairs(active) do
        if vb.phase ~= "crashing" and (not shooter_faction or WarfareData.are_hostile(shooter_faction, vb.faction)) then
            local dx, dy, dz = vb.pos.x - shooter_pos.x, vb.pos.y - shooter_pos.y, vb.pos.z - shooter_pos.z
            if dx * dx + dy * dy + dz * dz <= 4200.0 * 4200.0 then
                vb.hp = (vb.hp or 350) - (dmg or 35)
                if vfx then
                    pcall(vfx.burst_particles, {
                        position = vb.pos,
                        velocity = { x = 0, y = 0, z = 60 },
                        spread_angle = 1.2,
                        lifetime = 0.7,
                        size_start = 18, size_end = 58,
                        color_start = { r = 1.0, g = 0.65, b = 0.18 },
                        color_end = { r = 0.18, g = 0.16, b = 0.14 },
                        alpha = 0.9, gravity = -20, burst_count = 14,
                    })
                end
                if vb.hp <= 0 then
                    vb.phase = "crashing"
                    vb.t = 0.0
                    vb.crash_start = { x = vb.pos.x, y = vb.pos.y, z = vb.pos.z }
                    if WarfareSim and WarfareSim.push_radio then
                        WarfareSim.push_radio(string.format("[%s] MAYDAY! Vertibird shot down and going in hot!", WarfareData.faction_short(vb.faction)), vb.faction)
                    end
                    pcall(ui.show_message, "VERTIBIRD SHOT DOWN!")
                end
                return true
            end
        end
    end
    return false
end

function WarfareVertibird.clear_all()
    for _, vb in ipairs(active) do
        if vb.hull_h then pcall(mod_scope.release_handle, vb.hull_h) end
        if vb.rotor_l then pcall(mod_scope.release_handle, vb.rotor_l) end
        if vb.rotor_r then pcall(mod_scope.release_handle, vb.rotor_r) end
        if vb.strobe then pcall(mod_scope.release_handle, vb.strobe) end
        if vb.sound_h and audio and audio.stop_sound then pcall(audio.stop_sound, vb.sound_h) end
    end
    active = {}
end

function WarfareVertibird.launch(faction_id, lz_pos, target_zone_key, on_deploy_cb)
    if #active >= 2 then
        return false
    end
    local tint = FACTION_TINTS[faction_id] or FACTION_TINTS.ncr
    local fcol = WarfareData.faction_color(faction_id)
    local strobe_color = { r = fcol.r, g = fcol.g, b = fcol.b }

    -- Pick a sweeping approach direction across the Mojave sky
    local approach_ang = (math.random() * 6.28318)
    local depart_ang = approach_ang + 2.55 -- sweeping banking climb-out

    local start_pos = {
        x = lz_pos.x + math.cos(approach_ang) * 9000.0,
        y = lz_pos.y + math.sin(approach_ang) * 9000.0,
        z = lz_pos.z + 2300.0,
    }
    local mid_approach = {
        x = lz_pos.x + math.cos(approach_ang - 0.55) * 3800.0,
        y = lz_pos.y + math.sin(approach_ang - 0.55) * 3800.0,
        z = lz_pos.z + 850.0,
    }
    local hover_pos = {
        x = lz_pos.x,
        y = lz_pos.y,
        z = lz_pos.z + 520.0,
    }
    local mid_depart = {
        x = lz_pos.x + math.cos(depart_ang - 0.4) * 3600.0,
        y = lz_pos.y + math.sin(depart_ang - 0.4) * 3600.0,
        z = lz_pos.z + 1100.0,
    }
    local end_pos = {
        x = lz_pos.x + math.cos(depart_ang) * 9500.0,
        y = lz_pos.y + math.sin(depart_ang) * 9500.0,
        z = lz_pos.z + 2600.0,
    }

    local init_t = { translation = start_pos, rotation = { x = 0, y = 0, z = 0, w = 1 }, scale = 1.0 }
    local hull_h = vfx.spawn_mesh_instance({ asset = "assets/vertibird_hull.glb", transform = init_t, tint = tint, visible = true })
    local rotor_l = vfx.spawn_mesh_instance({ asset = "assets/vertibird_rotor.glb", transform = init_t, visible = true })
    local rotor_r = vfx.spawn_mesh_instance({ asset = "assets/vertibird_rotor.glb", transform = init_t, visible = true })

    local strobe = vfx.spawn_dynamic_light({
        position = { x = start_pos.x, y = start_pos.y, z = start_pos.z + 260.0 },
        color = strobe_color,
        intensity = 6.5,
        radius = 1200.0,
        flicker_amplitude = 0.45,
        flicker_hz = 5.0,
    })

    local sound_h = nil
    if audio and audio.play_sound_3d then
        local ok_s, sh = pcall(audio.play_sound_3d, "assets/vertibird_rotor.wav", start_pos, 0.85, 1.05, 600.0, 9500.0, { loop_audio = true })
        if ok_s and sh then sound_h = sh end
    end

    local vb = {
        faction = faction_id,
        lz = lz_pos,
        target_zone = target_zone_key,
        on_deploy = on_deploy_cb,
        deployed = false,

        p_start = start_pos,
        p_mid_in = mid_approach,
        p_hover = hover_pos,
        p_mid_out = mid_depart,
        p_end = end_pos,

        pos = start_pos,
        yaw = 0.0,
        pitch = -0.15,
        roll = 0.0,
        rotor_angle = 0.0,
        rotor_tilt = 0.42,
        sound_pitch = 1.05,

        phase = "approach",
        t = 0.0,
        hp = 350,
        dust_accum = 0.0,
        gun_accum = 0.0,
        smoke_accum = 0.0,

        hull_h = hull_h,
        rotor_l = rotor_l,
        rotor_r = rotor_r,
        strobe = strobe,
        strobe_color = strobe_color,
        sound_h = sound_h,
    }

    update_vertibird_visuals(vb)
    table.insert(active, vb)
    return true
end

function WarfareVertibird.tick(dt, player_pos)
    for i = #active, 1, -1 do
        local vb = active[i]
        vb.t += dt

        local prev_pos = { x = vb.pos.x, y = vb.pos.y, z = vb.pos.z }
        local rpm = (vb.phase == "deploy") and 14.0 or 26.0
        vb.rotor_angle = (vb.rotor_angle + rpm * dt) % 6.283185

        if vb.phase == "approach" then
            local dur = 8.0
            local u = smoothstep(vb.t / dur)
            vb.pos = quad_bezier(vb.p_start, vb.p_mid_in, vb.p_hover, u)
            vb.pitch = -0.14 * (1.0 - u) + 0.16 * u -- nose-down cruise -> nose-up flare!
            vb.roll = math.sin(u * math.pi) * 0.28  -- smooth bank into the curve
            vb.rotor_tilt = 0.45 * (1.0 - u)        -- tilt-rotors rotate vertical for hover!
            vb.sound_pitch = 1.08 - 0.12 * u

            local dx, dy = vb.pos.x - prev_pos.x, vb.pos.y - prev_pos.y
            if dx * dx + dy * dy > 1.0 then
                vb.yaw = math.atan2(dx, dy)
            end
            if vb.t >= dur then
                vb.phase = "flare_land"
                vb.t = 0.0
            end

        elseif vb.phase == "flare_land" then
            local dur = 4.2
            local u = smoothstep(vb.t / dur)
            vb.pos = {
                x = vb.lz.x,
                y = vb.lz.y,
                z = vb.p_hover.z * (1.0 - u) + vb.lz.z * u,
            }
            vb.pitch = 0.18 * (1.0 - u) -- level out onto landing skids
            vb.roll = 0.0
            vb.rotor_tilt = 0.0
            vb.sound_pitch = 0.96 - 0.14 * u

            vb.dust_accum += dt
            if vb.dust_accum >= 0.45 then
                vb.dust_accum = 0.0
                spawn_dust(vb.lz, u > 0.6)
            end
            if vb.t >= dur then
                vb.phase = "deploy"
                vb.t = 0.0
                spawn_dust(vb.lz, true)
                if camera and camera.add_camera_trauma and player_pos then
                    local dx, dy = player_pos.x - vb.lz.x, player_pos.y - vb.lz.y
                    if dx * dx + dy * dy < 3500.0 * 3500.0 then
                        pcall(camera.add_camera_trauma, 0.42, 0.65)
                    end
                end
                if not vb.deployed and vb.on_deploy then
                    vb.deployed = true
                    -- Spawn elite troops behind the real rear ramp using exact hull_rot!
                    local fly_yaw = vb.yaw + math.pi
                    local hull_rot = q_from_zup(-fly_yaw, 0.0, 0.0)
                    local ramp_off = q_rotate_vec(hull_rot, { x = 0.0, y = 340.0, z = 0.0 })
                    local drop_pos = { x = vb.lz.x + ramp_off.x, y = vb.lz.y + ramp_off.y, z = vb.lz.z }
                    pcall(vb.on_deploy, vb.faction, drop_pos, vb.target_zone)
                end
            end

        elseif vb.phase == "deploy" then
            local dur = 6.5
            vb.pos = { x = vb.lz.x, y = vb.lz.y, z = vb.lz.z }
            vb.pitch = 0.0
            vb.roll = 0.0
            vb.rotor_tilt = 0.0
            vb.sound_pitch = 0.82
            vb.dust_accum += dt
            if vb.dust_accum >= 1.2 then
                vb.dust_accum = 0.0
                spawn_dust(vb.lz, false)
            end
            if vb.t >= dur then
                vb.phase = "takeoff"
                vb.t = 0.0
                spawn_dust(vb.lz, true)
            end

        elseif vb.phase == "takeoff" then
            local dur = 4.0
            local u = smoothstep(vb.t / dur)
            vb.pos = {
                x = vb.lz.x,
                y = vb.lz.y,
                z = vb.lz.z * (1.0 - u) + vb.p_hover.z * u,
            }
            vb.pitch = -0.14 * u
            vb.roll = 0.0
            vb.rotor_tilt = 0.25 * u
            vb.sound_pitch = 0.85 + 0.28 * u
            vb.dust_accum += dt
            if vb.dust_accum >= 0.55 then
                vb.dust_accum = 0.0
                spawn_dust(vb.lz, u < 0.5)
            end
            if vb.t >= dur then
                vb.phase = "depart"
                vb.t = 0.0
            end

        elseif vb.phase == "depart" then
            local dur = 7.5
            local u = smoothstep(vb.t / dur)
            vb.pos = quad_bezier(vb.p_hover, vb.p_mid_out, vb.p_end, u)
            vb.pitch = -0.18
            vb.roll = -math.sin(u * math.pi) * 0.30
            vb.rotor_tilt = 0.45
            vb.sound_pitch = 1.12

            local dx, dy = vb.pos.x - prev_pos.x, vb.pos.y - prev_pos.y
            if dx * dx + dy * dy > 1.0 then
                vb.yaw = math.atan2(dx, dy)
            end
            if vb.t >= dur then
                if vb.hull_h then pcall(mod_scope.release_handle, vb.hull_h) end
                if vb.rotor_l then pcall(mod_scope.release_handle, vb.rotor_l) end
                if vb.rotor_r then pcall(mod_scope.release_handle, vb.rotor_r) end
                if vb.strobe then pcall(mod_scope.release_handle, vb.strobe) end
                if vb.sound_h and audio and audio.stop_sound_fade then pcall(audio.stop_sound_fade, vb.sound_h, 800) end
                table.remove(active, i)
            end

        elseif vb.phase == "crashing" then
            -- Spiraling flaming crash dive into the ground!
            local dur = 3.2
            local u = math.min(1.0, vb.t / dur)
            vb.yaw = vb.yaw + 2.6 * dt
            vb.pitch = -0.35 - 0.35 * u
            vb.roll = 0.65 * math.sin(vb.t * 4.0)
            vb.sound_pitch = math.max(0.45, 1.0 - 0.55 * u)
            vb.pos = {
                x = vb.crash_start.x + math.cos(vb.yaw) * 420.0 * u,
                y = vb.crash_start.y + math.sin(vb.yaw) * 420.0 * u,
                z = vb.crash_start.z * (1.0 - u * u) + vb.lz.z * (u * u),
            }
            vb.smoke_accum += dt
            if vb.smoke_accum >= 0.14 and vfx then
                vb.smoke_accum = 0.0
                pcall(vfx.burst_particles, {
                    position = vb.pos, velocity = { x = 0, y = 0, z = 95 },
                    spread_angle = 0.8, lifetime = 1.6, size_start = 28, size_end = 110,
                    color_start = { r = 1.0, g = 0.48, b = 0.10 }, color_end = { r = 0.12, g = 0.12, b = 0.12 },
                    alpha = 0.92, gravity = -15, burst_count = 16,
                })
            end
            if vb.t >= dur then
                -- Fiery crash detonation!
                if vfx then
                    pcall(vfx.burst_particles, {
                        position = vb.pos, velocity = { x = 0, y = 0, z = 280 },
                        spread_angle = 1.35, lifetime = 2.6, size_start = 60, size_end = 240,
                        color_start = { r = 1.0, g = 0.62, b = 0.14 }, color_end = { r = 0.18, g = 0.14, b = 0.12 },
                        alpha = 0.96, gravity = -65, burst_count = 65,
                    })
                end
                if camera and camera.add_camera_trauma and player_pos then
                    local dx, dy = player_pos.x - vb.pos.x, player_pos.y - vb.pos.y
                    if dx * dx + dy * dy < 4500.0 * 4500.0 then
                        pcall(camera.add_camera_trauma, 0.85, 0.9)
                    end
                end
                if vb.hull_h then pcall(mod_scope.release_handle, vb.hull_h) end
                if vb.rotor_l then pcall(mod_scope.release_handle, vb.rotor_l) end
                if vb.rotor_r then pcall(mod_scope.release_handle, vb.rotor_r) end
                if vb.strobe then pcall(mod_scope.release_handle, vb.strobe) end
                if vb.sound_h and audio and audio.stop_sound_fade then pcall(audio.stop_sound_fade, vb.sound_h, 300) end
                table.remove(active, i)
            end
        end

        -- Door-gunner suppressive fire during approach / flare / deploy / takeoff!
        if active[i] == vb and vb.phase ~= "depart" and vb.phase ~= "crashing" then
            if (vb.hp or 350) < 200 then
                vb.smoke_accum += dt
                if vb.smoke_accum >= 0.35 and vfx then
                    vb.smoke_accum = 0.0
                    pcall(vfx.burst_particles, {
                        position = vb.pos, velocity = { x = 0, y = 0, z = 50 },
                        spread_angle = 0.6, lifetime = 1.2, size_start = 20, size_end = 75,
                        color_start = { r = 0.25, g = 0.22, b = 0.20 }, color_end = { r = 0.10, g = 0.10, b = 0.10 },
                        alpha = 0.82, gravity = -8, burst_count = 10,
                    })
                end
            end
            vb.gun_accum += dt
            if vb.gun_accum >= 0.95 and WarfareSim and WarfareSim.find_hostile_near then
                vb.gun_accum = 0.0
                local tgt = WarfareSim.find_hostile_near(vb.faction, vb.pos, 2600.0)
                if tgt and tgt.pos and tgt.soldier and tgt.soldier.ref then
                    local dx, dy, dz = tgt.pos.x - vb.pos.x, tgt.pos.y - vb.pos.y, (tgt.pos.z + 55.0) - vb.pos.z
                    local d = math.max(1.0, math.sqrt(dx * dx + dy * dy + dz * dz))
                    if vfx then
                        -- Muzzle flash + tracer burst streaming toward the target!
                        pcall(vfx.burst_particles, {
                            position = { x = vb.pos.x, y = vb.pos.y, z = vb.pos.z + 40.0 },
                            velocity = { x = (dx / d) * 1450.0, y = (dy / d) * 1450.0, z = (dz / d) * 1450.0 },
                            spread_angle = 0.08, lifetime = math.min(0.65, d / 1450.0),
                            size_start = 10, size_end = 18,
                            color_start = { r = 1.0, g = 0.88, b = 0.35 }, color_end = { r = 1.0, g = 0.42, b = 0.12 },
                            alpha = 0.95, gravity = 0, burst_count = 10,
                        })
                    end
                    local ok_h, hp = pcall(actors.get_av, tgt.soldier.ref, "Health")
                    if ok_h and hp then
                        pcall(actors.set_av, tgt.soldier.ref, "Health", math.max(0.0, hp - 28.0))
                    end
                end
            end
        end

        if active[i] == vb then
            update_vertibird_visuals(vb)
        end
    end
end
