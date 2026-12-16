-- RobCo Recon-Link / Code Mods 0.3.1, Luau
-- Game space is Z up, +Y forward. All display work belongs to the wrist camera.
local PLAYER = 0x14
local HERO_TIME, CLIMB_TIME = 1.5, 1.65
local ORBIT, FOLLOW, PILOT = 1, 2, 3
local modes = { "orbit", "follow", "pilot" }
local visions = { "optical", "amber", "thermal" }
local pages = { [1002] = true, [1003] = true, [1023] = true }
local mounts = {
    { -18.5,  15.5,  1 }, { 18.5,  15.5, -1 },
    { -18.5, -15.5, -1 }, { 18.5, -15.5,  1 },
}

-- The pass starts as an identity even if the host refuses the camera assignment.
-- A 3x5 phosphor stencil carries flight and lens IDs inside the camera texture.
local VISOR = [[
fn stencil(p: vec2f, code: vec3f) -> bool {
    if (any(p < vec2f(0.0)) || p.x >= 11.0 || p.y >= 5.0) { return false; }
    let x = u32(p.x) % 4u;
    let bit = 14u - (u32(p.y) * 3u + min(x, 2u));
    return x < 3u && ((u32(code[u32(p.x) / 4u]) >> bit) & 1u) != 0u;
}

fn mod_post(uv: vec2f, scene: vec4f, u: ModPostUniforms) -> vec4f {
    let mode = u.params[0].x;
    if (mode < 0.5) { return scene; }
    let px = uv * u.resolution;
    let amber = vec3f(1.0, 0.51, 0.085);
    let luma = max(dot(scene.rgb, vec3f(0.2126, 0.7152, 0.0722)), 0.0);
    var color = scene.rgb;
    if (mode > 2.5) {
        // Pseudo-thermal. Some RTT views have no depth prepass.
        let depth = mod_depth(uv);
        let near = smoothstep(0.0, 0.03, depth);
        let heat = clamp(pow(luma, 0.58) * 0.93 + 0.19 * near, 0.0, 1.0);
        let cold = mix(vec3f(0.009, 0.016, 0.052), vec3f(0.23, 0.08, 0.35),
                       smoothstep(0.0, 0.38, heat));
        let hot = mix(cold, vec3f(1.0, 0.24, 0.04), smoothstep(0.29, 0.7, heat));
        color = mix(hot, vec3f(1.0, 0.97, 0.78), smoothstep(0.65, 0.98, heat));
    } else if (mode > 1.5) {
        let sweep = 0.045 * pow(max(0.0, cos(uv.y * 6.28318 - u.time * 1.6)), 12.0);
        let scan = 0.93 + 0.07 * cos(floor(px.y) * 3.14159);
        let vignette = 1.0 - 0.34 * smoothstep(0.27, 0.72, length(uv - vec2f(0.5)));
        let glow = pow(clamp(luma * 1.3, 0.0, 1.0), 0.69);
        color = vec3f(0.022, 0.011, 0.002) + amber * (glow + sweep) * scan * vignette;
    }
    let cell = max(1.0, round(u.resolution.x / 174.0));
    let p = px / cell;
    let width = u.resolution.x / cell;
    let left = p - vec2f(9.0, 8.0);
    let right = p - vec2f(width - 20.0, 8.0);
    if (stencil(left, u.params[1].xyz) || stencil(right, u.params[2].xyz)) {
        color = amber;
    } else if (stencil(left - vec2f(0.4), u.params[1].xyz) ||
               stencil(right - vec2f(0.4), u.params[2].xyz)) {
        color *= 0.12;
    }
    let bar = p - vec2f(9.0, u.resolution.y / cell - 10.0);
    if (bar.x >= 0.0 && bar.x < 20.0 && bar.y >= 0.0 && bar.y < 1.5 && fract(bar.x * 0.5) < 0.79) {
        color = select(color * 0.18, amber, floor(bar.x * 0.5) < u.params[0].y);
    }
    return vec4f(color, scene.a);
}
]]

local function glyph(bits) return tonumber(bits, 2) end
local O, R, B = glyph("111101101101111"), glyph("110101110101101"), glyph("110101110101110")
local F, L, P = glyph("111100110100100"), glyph("100100100100111"), glyph("111101111100100")
local C, T, H, M = glyph("111100100100111"), glyph("111010010010010"), glyph("101101111101101"), glyph("101111111101101")
local flightTags = { { O, R, B }, { F, O, L }, { P, L, T } }
local lensTags = { { O, P, T }, { C, R, T }, { T, H, M } }

local cfg, commands = {}, {}
local drone, screen, page, hourId
local mode, vision, battery = ORBIT, 1, 100
local autoStarted = false
local function configure()
    cfg.radius = config.get_float("orbit_radius") or 240
    cfg.altitude = config.get_float("orbit_altitude") or 210
    cfg.omega = math.rad(config.get_float("orbit_speed_deg") or 38)
    cfg.speed = config.get_float("pilot_speed") or 320
    cfg.range = (config.get_float("scan_radius") or 1800) * 1.4
    cfg.fov = config.get_float("camera_fov_deg") or 68
    cfg.width = config.get_int("pip_resolution") or 512
    cfg.drain = (config.get_float("battery_drain_per_min") or 6) / 60
    cfg.auto = config.get_bool("auto_demo_deploy")
end

local function vec(x, y, z) return { x = x, y = y, z = z } end
local function add(a, b) return vec(a.x + b.x, a.y + b.y, a.z + b.z) end
local function diff(a, b) return vec(a.x - b.x, a.y - b.y, a.z - b.z) end
local function scale(a, s) return vec(a.x * s, a.y * s, a.z * s) end
local function length(a) return math.sqrt(a.x*a.x + a.y*a.y + a.z*a.z) end
local function mix(a, b, t) return add(a, scale(diff(b, a), t)) end
local function ease(t)
    t = math.clamp(t, 0, 1)
    return t*t*(3 - 2*t)
end
local function turn(a, goal, t)
    return a + math.atan2(math.sin(goal-a), math.cos(goal-a)) * t
end
local function forward(yaw) return vec(-math.sin(yaw), math.cos(yaw), 0) end
local function angle(v) return math.atan2(-v.x, v.y) end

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

local function rotation(yaw, pitch, bank)
    return quat_mul(quat_axis_angle(0, 0, 1, yaw),
        quat_mul(quat_axis_angle(1, 0, 0, pitch), quat_axis_angle(0, 1, 0, bank)))
end

local function report(label, err)
    log.warn("recon-drone: " .. label .. " - " .. tostring(type(err) == "table" and err.message or err))
end

local function cue(name, pitch)
    audio.play_sound_2d("assets/audio/" .. name .. ".wav", 0.48, pitch or 1)
end

-- Disconnect in reverse ownership order. Closing the link leaves the drone flying.
local function disconnect()
    if not screen then return end
    if screen.bound then
        pipboy.capture_input(false)
        render_fx.unbind_pipboy_camera()
    end
    if screen.shader then render_fx.remove_post_shader(screen.shader) end
    render_fx.destroy_render_camera(screen.camera)
    screen = nil
end

local function refreshPass()
    if not screen or not screen.shader then return end
    local f, v = flightTags[mode], lensTags[vision]
    local bars = math.ceil(battery / 10)
    local ok, err = render_fx.update_post_shader_uniforms(screen.shader,
        { vision, bars, 0, 0, f[1], f[2], f[3], 0, v[1], v[2], v[3], 0 }, true)
    if not ok then
        report("visor update", err)
        render_fx.remove_post_shader(screen.shader)
        screen.shader = nil
    end
    screen.bars = bars
end

local function connect()
    if not drone or not page then return false end
    if screen then return true end
    local cam, err = render_fx.create_render_camera({
        camera_key = "recon_wrist", pos = drone.lens, rot = drone.view,
        fov_deg = cfg.fov, width = cfg.width, height = math.floor(cfg.width * 0.75),
        update_hz = 60,
    })
    if not cam then report("camera", err) return false end
    screen = { camera = cam }
    local ok, reason = render_fx.bind_render_camera_to_pipboy(cam)
    if not ok then
        report("wrist binding", reason)
        disconnect()
        return false
    end
    screen.bound = true
    ok, reason = pipboy.capture_input(true)
    if not ok then
        report("input capture", reason)
        disconnect()
        return false
    end

    -- Register neutral, target this owned camera in this callback, then enable color.
    local pass, failure = render_fx.register_post_shader({
        shader_key = "recon_wrist_visor", wgsl_source = VISOR, priority = 12, params = { 0 },
    })
    if pass then
        local assigned, why = render_fx.set_camera_post_shader(cam, pass)
        if assigned then
            screen.shader = pass
            refreshPass()
        else
            render_fx.remove_post_shader(pass)
            report("camera shader", why)
        end
    else
        report("optical feed only", failure)
    end
    return true
end

local function raiseWrist()
    if not drone then return false end
    if page then return connect() end
    -- The 0.3.1 declaration includes script.call, but some hosts omit it.
    -- Never bind or capture until the actual wrist menu opens, including via Tab.
    if type(script.call) ~= "function" then
        log.info("recon-drone: this host needs Tab to raise the Pip-Boy")
        return false
    end
    local ok, err = pcall(function()
        return script.call("TogglePipBoy", nil, { 1003 })
    end)
    if not ok then report("TogglePipBoy", err) end
    return ok
end

local function recall(silent)
    disconnect()
    if not drone then return end
    if drone.hum then audio.stop_sound_fade(drone.hum, 180) end
    if drone.light then mod_scope.release_handle(drone.light) end
    for _, rotor in ipairs(drone.rotors) do mod_scope.release_handle(rotor) end
    if drone.hull then mod_scope.release_handle(drone.hull) end
    drone = nil
    mode = ORBIT
    if not silent then cue("drone_recall") end
end

local function rotorPose(d, i)
    local m = mounts[i]
    return {
        translation = add(d.pos, rotate_vec(d.body, m[1], m[2], 2.35)),
        rotation = quat_mul(d.body, quat_axis_angle(0, 0, 1, d.spin * m[3] + i * 0.41)),
    }
end

local function twilight()
    if not hourId then return 0.25 end
    local ok, hour = pcall(globals.get, hourId)
    if not ok or type(hour) ~= "number" then return 0.25 end
    return ease((math.abs(hour - 12) - 4.75) / 2.6)
end

local function searchlight(d)
    -- Hold back the lamp during the face-to-face shot, then fade in with altitude.
    return {
        kind = "spot", position = add(d.lens, vec(0, 0, -2)),
        direction = rotate_vec(d.view, 0, 1, 0),
        color = { r = 1, g = 0.84, b = 0.61 },
        intensity = (35 + 865 * d.dark) * (0.012 + 0.988 * ease((d.age - HERO_TIME) / CLIMB_TIME)),
        radius = 920, inner_angle = 0.18, outer_angle = 0.40, cast_shadows = true,
    }
end

local function updateLens(d)
    d.view = rotation(d.yaw, d.pitch, 0)
    d.lens = add(d.pos, rotate_vec(d.body, 0, 16, -5.2))
end

local function startHum(d)
    d.hum = audio.play_sound_3d("assets/audio/rotor_hum.wav", d.pos, 0.31, 1, 80, 1400)
end

local function deploy()
    if drone then return true end
    if battery < 1 and cfg.drain > 0 then return false end
    local feet = actors.get_position(PLAYER)
    local view = input_camera.player_view()
    if not feet and not view then return false end
    local eye = view and view.eye or add(feet, vec(0, 0, 68))
    feet = feet or add(eye, vec(0, 0, -68))
    local yaw = -math.rad(actors.get_heading(PLAYER) or 0)
    if view and math.abs(view.forward.z) < 0.999 then yaw = angle(view.forward) end
    local aim = view and view.forward or forward(yaw)
    local target = add(eye, scale(aim, 116))
    local hit = spatial.raycast(eye, target)
    if hit then
        if hit.distance < 80 then return false end
        target = add(eye, scale(aim, hit.distance - 34))
    end
    target.z = math.max(target.z, (spatial.sample_terrain_height(target.x, target.y) or feet.z) + 26)
    if hourId == nil then hourId = forms.by_editor_id("GameHour") or false end
    local d = {
        pos = target, launch = diff(target, feet), feet = feet, heading = yaw, orbit = yaw,
        yaw = yaw + math.pi, pitch = -math.asin(math.clamp(aim.z, -1, 1)),
        age = 0, spin = 0, rotors = {}, dark = twilight(), poll = 1,
        radius = cfg.radius, offset = 0, lift = 0, bank = 0,
        goal = target, bearing = yaw + math.pi,
    }
    d.body = rotation(d.yaw, -0.06, 0)
    updateLens(d)
    drone = d
    local hull, err = vfx.spawn_mesh_instance({
        asset = "assets/recon_drone.glb", transform = { translation = d.pos, rotation = d.body },
        visible = true,
    })
    if not hull then report("chassis", err) recall(true) return false end
    d.hull = hull
    for i = 1, 4 do
        local rotor, reason = vfx.spawn_mesh_instance({
            asset = "assets/recon_rotor.glb", transform = rotorPose(d, i), visible = true,
        })
        if not rotor then report("rotor", reason) recall(true) return false end
        d.rotors[i] = rotor
    end
    d.light, err = vfx.spawn_dynamic_light(searchlight(d))
    if not d.light then report("searchlight", err) end
    startHum(d)
    autoStarted = true
    cue("drone_deploy")
    if page then connect() end
    return true
end

local function setMode(index)
    if index == mode then return end
    mode = index
    local d = drone
    if d then
        if mode == PILOT then
            d.goal = d.pos
            d.bearing = d.yaw
        elseif mode == ORBIT then
            d.orbit = angle(diff(d.pos, d.feet))
        end
        refreshPass()
        cue("mode_chirp", 0.85 + 0.1 * mode)
    end
end

local function setVision(index)
    vision = index
    refreshPass()
    if drone then cue("mode_chirp", 1.15 + 0.1 * vision) end
end

local function steer(action)
    if not screen or not drone then return end
    local d = drone
    if action == "back" then
        recall(false)
        return
    elseif action == "accept" then
        setVision(vision % 3 + 1)
        return
    elseif action == "prev-tab" or action == "next-tab" then
        setMode((mode - 1 + (action == "next-tab" and 1 or -1)) % 3 + 1)
        return
    end

    local stride = ({ up = 1, down = -1 })[action] or 0
    local yaw = ({ left = 1, right = -1 })[action] or 0
    local lift = ({ ["scroll-up"] = 1, ["scroll-down"] = -1 })[action] or 0
    if mode == PILOT then
        -- The capture interface sends edges, never held states. Queue a bounded
        -- distance per click and let the motion controller ease into the waypoint.
        d.bearing = d.bearing + yaw * math.rad(12)
        local move = scale(forward(d.bearing), stride * cfg.speed * 0.26)
        move.z = lift * 24
        d.goal = add(d.goal, move)
    else
        d.lift = math.clamp(d.lift + lift * 24, -cfg.altitude + 65, 420)
        if mode == ORBIT then
            d.orbit = d.orbit + yaw * math.rad(15)
            d.radius = math.clamp(d.radius - stride * 32, 85, 800)
        else
            d.offset = math.clamp(d.offset - yaw * 35, -245, 150)
            d.trail = math.clamp((d.trail or 155) - stride * 30, 65, 480)
        end
    end
end

local function pilotStep(d, dt)
    local delta = diff(d.goal, d.feet)
    local range = length(delta)
    if range > cfg.range then d.goal = add(d.feet, scale(delta, cfg.range / range)) end
    local path = diff(d.goal, d.pos)
    local distance = length(path)
    if distance < 0.05 then return end
    local step = math.min(distance * (1 - math.exp(-9 * dt)), cfg.speed * dt)
    local dir = scale(path, 1 / distance)
    local hit = spatial.raycast(d.pos, add(d.pos, scale(dir, step + 32)))
    if hit then
        step = math.clamp(hit.distance - 32, 0, step)
        d.goal = add(d.pos, scale(dir, step))
    end
    d.pos = add(d.pos, scale(dir, step))
    local floor = (spatial.sample_terrain_height(d.pos.x, d.pos.y) or d.feet.z) + 28
    d.pos.z = math.max(d.pos.z, floor)
    d.goal.z = math.max(d.goal.z, floor)
end

local function fly(d, dt)
    local old = d.pos
    d.age = d.age + dt
    d.feet = actors.get_position(PLAYER) or d.feet
    if mode == FOLLOW then
        local heading = actors.get_heading(PLAYER)
        if heading then d.heading = -math.rad(heading) end
    end
    local climb = ease((d.age - HERO_TIME) / CLIMB_TIME)
    local bob = 2.3 * math.sin(d.age * 2.6)
    local yaw, pitch, bank = d.yaw, d.pitch, 0
    if mode == PILOT then
        pilotStep(d, dt)
        yaw, pitch = d.bearing, -0.23
    else
        local aim, offset
        if mode == ORBIT then
            d.orbit = (d.orbit + cfg.omega * dt * climb) % (2 * math.pi)
            offset = scale(forward(d.orbit), d.radius)
            offset.z = cfg.altitude + d.lift
            offset = mix(d.launch, offset, climb)
            aim = add(d.feet, vec(0, 0, 64 - 24 * climb))
            bank = -math.min(0.15, cfg.omega * 0.15) * climb
        else
            local facing = forward(d.heading)
            local right = vec(facing.y, -facing.x, 0)
            offset = add(scale(facing, -(d.trail or 155)), scale(right, 68 + d.offset))
            offset.z = math.max(70, 138 + d.lift)
            aim = add(d.feet, scale(facing, 390))
            aim.z = d.feet.z + 50
        end
        local goal = add(d.feet, offset)
        local floor = spatial.sample_terrain_height(goal.x, goal.y) or d.feet.z
        goal.z = math.max(goal.z + bob, floor + 26 + 42 * climb)
        d.pos = mix(d.pos, goal, 1 - math.exp(-5.6 * dt))
        local line = diff(aim, d.pos)
        yaw = angle(line)
        pitch = math.atan2(line.z, math.max(0.01, math.sqrt(line.x^2 + line.y^2)))
    end
    local damping = 1 - math.exp(-10 * dt)
    d.yaw = turn(d.yaw, yaw, damping)
    d.pitch = d.pitch + (pitch - d.pitch) * damping
    d.bank = d.bank + (bank - d.bank) * damping
    d.body = rotation(d.yaw, -0.06 + 0.018 * math.sin(d.age * 3.2), d.bank)
    updateLens(d)
    local speed = length(diff(d.pos, old)) / dt
    local rpm = 0.8 + 0.2 * ease(d.age / 0.52) + math.min(0.22, speed / 1450)
    d.spin = (d.spin + dt * 54 * rpm) % (2 * math.pi)
    vfx.update_mesh_instance(d.hull, { translation = d.pos, rotation = d.body }, true)
    for i, rotor in ipairs(d.rotors) do
        vfx.update_mesh_instance(rotor, rotorPose(d, i), true)
    end
    if d.light then
        d.poll = d.poll - dt
        if d.poll <= 0 then d.dark, d.poll = twilight(), 1 end
        vfx.update_dynamic_light(d.light, searchlight(d))
    end
    if d.hum then
        if audio.is_playing(d.hum) then
            audio.update_sound(d.hum, 0.31, rpm, d.pos)
        else
            startHum(d)
        end
    end
    if screen then
        local ok, err = render_fx.update_render_camera(screen.camera, d.lens, d.view, cfg.fov, true)
        if not ok then
            report("camera update", err)
            disconnect()
        elseif screen.bars ~= math.ceil(battery / 10) then
            refreshPass()
        end
    end
end

local function reset()
    recall(true)
    page, hourId, autoStarted, battery, mode, vision = nil, nil, false, 100, ORBIT, 1
end

function on_init()
    configure()
    for _, event in ipairs({ "game-loaded", "new-game", "tick", "menu-open", "menu-close" }) do
        events.subscribe(event)
    end
    events_v02.subscribe("input-action")
    local binding, err = input.register_action("recon_drone.deploy", "F6")
    if binding then
        input.set_input_consumed("recon_drone.deploy", true)
    else
        report("F6 binding", err)
    end
    for _, name in ipairs({ "Deploy", "PipBoy", "Mode", "Vision", "Recall", "Demo" }) do
        local selectable = name == "Mode" or name == "Vision"
        local params = selectable and { { name = string.lower(name), kind = "int", optional = true } } or {}
        local result = (selectable or name == "Demo") and "text" or "int"
        commands[script.register_function("ReconDrone_" .. name, params, result)] = name
    end
end

function on_call(id, args, _ctx)
    local name = commands[id]
    if name == "Deploy" then return deploy() and 1 or 0 end
    if name == "PipBoy" then return raiseWrist() and 1 or 0 end
    if name == "Recall" then recall(false) return 1 end
    if name == "Demo" then
        setMode(ORBIT)
        setVision(2)
        return deploy() and "demo-active" or "unavailable"
    end
    local n = args and args[1]
    local choice = type(n) == "number" and n >= 1 and math.clamp(math.floor(n), 1, 3) or nil
    if name == "Mode" then
        setMode(choice or mode % 3 + 1)
        return modes[mode]
    elseif name == "Vision" then
        setVision(choice or vision % 3 + 1)
        return visions[vision]
    end
    return 0
end

function on_event_v02(kind, data)
    if kind == "input-action" and data.name == "recon_drone.deploy" and data.pressed then
        if drone then raiseWrist() else deploy() end
    end
end

function on_event(kind, data)
    if kind == "game-loaded" or kind == "new-game" then
        reset()
    elseif kind == "menu-open" and pages[data.code] then
        page = data.code
        connect()
    elseif kind == "menu-close" and page and data.code == page then
        disconnect()
        page = nil
    elseif kind == "pipboy-input" then
        steer(data.action)
    elseif kind == "tick" and data.dt > 0 then
        -- Gameplay ticks continue in menus. Do not integrate movement-tick as well.
        local dt = math.min(data.dt, 0.1)
        if cfg.auto and not autoStarted and not drone then
            autoStarted = true
            deploy()
        end
        if drone then
            battery = math.max(0, battery - cfg.drain * dt)
            if battery <= 0 and cfg.drain > 0 then recall(false) else fly(drone, dt) end
        else
            battery = math.min(100, battery + cfg.drain * 2 * dt)
        end
    end
end

function on_config_changed(_key)
    configure()
    if drone then drone.radius = cfg.radius end
end

function on_shutdown()
    reset()
end
