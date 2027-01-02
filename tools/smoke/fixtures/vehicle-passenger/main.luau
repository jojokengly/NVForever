-- SPDX-License-Identifier: GPL-3.0-or-later
-- The smoke scenes codemod-vehicle-passenger and -load (#11266): an NPC called into a
-- car's seat is there, goes and turns with it, and stands beside it once let out.

local PETE = 0x00104C80
local PLAYER = 0x14
local SEAT = { x = 16, y = -6, z = 16 }

local car = nil
local clock = 0
local done = {}
local start = nil
local worst = 0

local function turned(q, v)
    local tx, ty, tz = 2 * (q.y * v.z - q.z * v.y), 2 * (q.z * v.x - q.x * v.z), 2 * (q.x * v.y - q.y * v.x)
    return {
        x = v.x + q.w * tx + (q.y * tz - q.z * ty),
        y = v.y + q.w * ty + (q.z * tx - q.x * tz),
        z = v.z + q.w * tz + (q.x * ty - q.y * tx),
    }
end

local function apart(a, b)
    return math.sqrt((a.x - b.x) ^ 2 + (a.y - b.y) ^ 2 + (a.z - b.z) ^ 2)
end

local function between(a, b)
    return math.abs((a - b + 180) % 360 - 180)
end

-- The car, and how far Pete's reference is from his seat and from the car's heading.
local function look()
    local st = vehicles.get_vehicle_state(car)
    local pos, heading = actors.get_position(PETE), actors.get_heading(PETE)
    if st == nil or pos == nil or heading == nil then return nil end
    local s, front = turned(st.rot, SEAT), turned(st.rot, { x = 0, y = 1, z = 0 })
    local way = math.deg(math.atan2(front.x, front.y)) % 360
    local seat = { x = st.pos.x + s.x, y = st.pos.y + s.y, z = st.pos.z + s.z }
    return { seat = seat, car = st.pos, way = way, off = apart(pos, seat), askew = between(heading, way) }
end

local function once(key, at)
    if done[key] or clock < at then return false end
    done[key] = true
    return true
end

function on_init()
    local function wheel(x, y, front)
        return { mount = { x = x, y = y, z = -18 }, radius = 22, travel = 26, stiffness = 38000, damping = 4200,
            steerable = front, driven = true, max_steer_rad = 0.55, grip = 2.2 }
    end
    assert(vehicles.define_vehicle({
        vehicle_key = "car", name = "Car", asset = "procedural:box", drive_kind = "wheeled", mass = 920,
        half_extents = { x = 42, y = 84, z = 14 }, com_offset = { x = 0, y = 0, z = -10 },
        wheels = { wheel(-46, 72, true), wheel(46, 72, true), wheel(-46, -68, false), wheel(46, -68, false) },
        seats = {
            { role = "driver", local_pos = { x = -16, y = -6, z = 16 }, exit_offset = { x = -98, y = 0, z = 28 } },
            { role = "passenger", local_pos = SEAT, exit_offset = { x = 98, y = 0, z = 28 } },
        },
        tuning = { engine_force = 36000, brake_force = 28000, max_speed_units = 1600, anti_roll = 5200 },
    }))
    car = assert(vehicles.spawn_vehicle("car", { x = -65700, y = 2350, z = 8425 }, { x = 0, y = 0, z = 0, w = 1 }))
    events_v02.subscribe("movement-tick")
end

function on_event_v02(kind, data)
    if kind ~= "movement-tick" or data.actor ~= PLAYER then return end
    clock += data.dt
    if not done.seated then
        local was = clock >= 1 and look() or nil
        if was == nil then return end
        -- Before the call he is in the seat only when a save put him there.
        if was.off < 1 then
            log.info(string.format("Pete is in his seat after the load, %.2f units off, %.2f degrees askew", was.off, was.askew))
        elseif vehicles.mount_actor(car, 1, PETE) then
            log.info(string.format("Pete is called in from %.0f units away", was.off))
        else
            return
        end
        done.seated, clock = true, 0
        return
    end
    local now = look()
    if now == nil then return end
    if once("in", 1) then
        log.info(string.format("seated: %.2f units off, %.2f degrees askew", now.off, now.askew))
        start = now
    end
    if clock > 1 and clock < 5 then
        local v = vehicles.get_vehicle_state(car).linear_vel
        -- No faster than 150 units a second: at full pace this turn tips the car over.
        vehicles.set_controls(car, { throttle = if math.sqrt(v.x ^ 2 + v.y ^ 2) < 150 then 0.6 else 0, steer = 0.5 })
        worst = math.max(worst, now.off)
    elseif once("brake", 5) then
        vehicles.set_controls(car, { brake = 1, handbrake = true })
    end
    if once("driven", 8) then
        log.info(string.format("drove %.0f units, turned %.0f degrees, at most %.1f units off on the way",
            apart(now.car, start.car), between(now.way, start.way), worst))
        log.info(string.format("still seated: %.2f units off, %.2f degrees askew", now.off, now.askew))
        local st, on = vehicles.get_vehicle_state(car), 0
        for _, w in ipairs(st.wheels) do if w.grounded then on += 1 end end
        log.info(string.format("the car stands on %d wheels", on))
        log.info(string.format("the seat is at (%.0f, %.0f, %.1f)", now.seat.x, now.seat.y, now.seat.z))
    end
    if once("out", 22) then
        assert(vehicles.dismount_actor(car, PETE))
    end
    if once("beside", 22.5) then
        local pos = actors.get_position(PETE)
        log.info(string.format("let out %.0f units from the car", apart(pos, now.car)))
    end
end
