-- Bunker Rounds: round-based zombie survival, built and run by a code mod.
--
-- `Rounds_Start` (console) takes the player into a Zero-ESP interior and builds the bunker
-- of layout.luau there from the game's Utility kit pieces (`content.spawn_world_ref`), with
-- a baked navmesh per room (`world_builder.bake_navmesh_region`). Then rounds of feral
-- ghouls come through the windows. Points come from hits, kills and nailing boards back;
-- they buy doors, wall weapons and a spin of the mystery crate. Everything is used by
-- standing next to it and pressing (or holding) F; the HUD says what F does there.
--
-- Console: Rounds_Start, Rounds_Stop, Rounds_Status, and for tests Rounds_Points <n>,
-- Rounds_Use <key> (use a door, wall weapon, window or the crate by its key, as if F was
-- pressed next to it) and Rounds_Warp <key> (stand next to it).

local P = 0x14
local CELL = "bunker-rounds"
local T = Layout.TILE
local RAD = math.pi / 180

-- ------------------------------------------------------------------ small helpers

local function v3(x, y, z)
    return { x = x, y = y, z = z }
end

local SIDE = { N = { 0, 1 }, E = { 1, 0 }, S = { 0, -1 }, W = { -1, 0 } }
-- The angle (degrees, clockwise from above) that turns a piece's +y wall to `side`.
local SIDE_DEG = { N = 0, E = 90, S = 180, W = 270 }

local function tile_center(t)
    return t[1] * T, t[2] * T
end

-- (x, y) turned clockwise by `deg`, the way a reference's z angle turns its model.
local function turn(x, y, deg)
    local a = deg * RAD
    local c, s = math.cos(a), math.sin(a)
    return x * c + y * s, -x * s + y * c
end

local form_ids = {} -- entry -> its id in this load order, looked up once

local function form(entry)
    -- entry = { editor id or nil, FormID in FalloutNV.esm }
    local known = form_ids[entry]
    if known then
        return known
    end
    local id
    if entry[1] then
        id = forms.by_editor_id(entry[1])
    end
    if not id then
        local ok, resolved = pcall(forms.resolve, "FalloutNV.esm", entry[2])
        id = ok and resolved or entry[2]
    end
    form_ids[entry] = id
    return id
end

local function dist2(ax, ay, bx, by)
    return (ax - bx) ^ 2 + (ay - by) ^ 2
end

-- ------------------------------------------------------------------ state

local S = {
    active = false,
    built = false,
    phase = "idle", -- idle, arriving, building, playing, between, over
    timer = 0,
    round = 0,
    points = 0,
    to_spawn = 0,
    spawn_clock = 0,
    kills = 0,
    total_kills = 0,
    board_points = 0,
    player = { x = 0, y = 0, z = 0 },
    handles = {}, -- every spawned map piece, released on stop
    open_rooms = {},
    doors = {}, -- key -> { def, open, barricade, center }
    windows = {}, -- key -> { def, boards = { handle... }, inner, outer, spawn }
    wallbuys = {}, -- key -> { def, at, show }
    zombies = {}, -- list of { ref, handle, window, state, clock }
    crate = nil, -- { spot, handle, at, state, clock, offer, show, uses }
    lights = {},
    nav = {},
    hud = {},
    use_held = false,
    use_clock = 0,
    notice_clock = 0,
    rng_seed = 0,
}

local fns = {}

local function notice(text)
    S.notice_clock = 4
    if S.hud.notice then
        hud_overlay.update_text(S.hud.notice, {
            x = 0.5, y = 0.30, text = text, font_size = 22, align = "center", shadow = true,
            color = { r = 1.0, g = 0.85, b = 0.45, a = 1.0 }, z_order = 21,
        })
    end
    log.info("bunker-rounds: " .. text)
end

local function rand(n)
    return (random.next_u32() % n) + 1
end

-- ------------------------------------------------------------------ building

-- Building runs over several frames (a call has a fuel budget): while it does, every few
-- spawns hand the frame back.
local spawned_this_frame = 0
local function pace()
    spawned_this_frame += 1
    if spawned_this_frame >= 12 and coroutine.isyieldable() then
        spawned_this_frame = 0
        coroutine.yield()
    end
end

local function spawn(base, x, y, z, rot)
    pace()
    local r, e = content.spawn_world_ref({
        base = base,
        position = v3(x, y, z),
        rotation = rot or v3(0, 0, 0),
    })
    if not r then
        log.warn("bunker-rounds: spawn failed: " .. tostring(e and e.message))
        return nil
    end
    return r
end

local function spawn_piece(base, x, y, deg)
    local r = spawn(base, x, y, 0, v3(0, 0, deg * RAD))
    if r then
        table.insert(S.handles, r.handle)
    end
    return r
end

local room_of_tile = {} -- "i,j" -> room key
local function tkey(i, j)
    return i .. "," .. j
end

local function index_layout()
    for _, room in Layout.rooms do
        for i = room.i0, room.i1 do
            for j = room.j0, room.j1 do
                room_of_tile[tkey(i, j)] = room.key
            end
        end
    end
end

-- Open edges of room tiles: to the same room, a doorway or a window pocket.
local function open_edges()
    local open = {}
    local function mark(i, j, side)
        open[tkey(i, j) .. side] = true
    end
    for _, door in Layout.doors do
        for _, t in door.tiles do
            local a = door.axis == "x" and { { -1, 0, "E" }, { 1, 0, "W" } } or { { 0, -1, "N" }, { 0, 1, "S" } }
            for _, n in a do
                local ni, nj = t[1] + n[1], t[2] + n[2]
                if room_of_tile[tkey(ni, nj)] then
                    mark(ni, nj, n[3])
                end
            end
        end
    end
    for _, w in Layout.windows do
        local d = SIDE[w.side]
        mark(w.pocket[1] - d[1], w.pocket[2] - d[2], w.side)
    end
    return open
end

local WALLS_TO_PIECE = {
    [""] = { "mid", 0 },
    N = { "wall", 0 }, E = { "wall", 90 }, S = { "wall", 180 }, W = { "wall", 270 },
    NW = { "corner", 0 }, NE = { "corner", 90 }, ES = { "corner", 180 }, SW = { "corner", 270 },
}

-- Two columns at the ends of the edge on `side` of tile (i, j): they close the seams
-- where the narrower alcove and doorway pieces meet the room's open edge.
local function columns_at(base, i, j, side)
    local cx, cy = tile_center({ i, j })
    local d = SIDE[side]
    local mx, my = cx + d[1] * T / 2, cy + d[2] * T / 2
    local tx, ty = -d[2], d[1]
    spawn_piece(base, mx + tx * T / 2, my + ty * T / 2, 0)
    spawn_piece(base, mx - tx * T / 2, my - ty * T / 2, 0)
end

local function quad(i, j)
    local x, y = tile_center({ i, j })
    local h = T / 2
    return { p0 = v3(x - h, y - h, 0), p1 = v3(x + h, y - h, 0), p2 = v3(x + h, y + h, 0), p3 = v3(x - h, y + h, 0) }
end

local function bake(key, tiles)
    local surfaces = {}
    local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
    for _, t in tiles do
        table.insert(surfaces, quad(t[1], t[2]))
        local x, y = tile_center(t)
        x0, y0 = math.min(x0, x - T / 2), math.min(y0, y - T / 2)
        x1, y1 = math.max(x1, x + T / 2), math.max(y1, y + T / 2)
    end
    local h, e = world_builder.bake_navmesh_region({
        region_key = key,
        cell = CELL,
        bounds_min = v3(x0, y0, -64),
        bounds_max = v3(x1, y1, 256),
        surfaces = surfaces,
    })
    if not h then
        log.warn("bunker-rounds: navmesh " .. key .. ": " .. tostring(e and e.message))
    else
        S.nav[key] = h
    end
end

local function window_points(w)
    local d = SIDE[w.side]
    local ri, rj = w.pocket[1] - d[1], w.pocket[2] - d[2]
    local cx, cy = tile_center({ ri, rj })
    local mx, my = cx + d[1] * T / 2, cy + d[2] * T / 2
    return {
        edge = { mx, my },
        inner = { mx - d[1] * 80, my - d[2] * 80 },
        outer = { mx + d[1] * 70, my + d[2] * 70 },
        spawn = { tile_center(w.pocket) },
    }
end

local function nail_board(win, k)
    local pts = win.pts
    local d = SIDE[win.def.side]
    local z = 30 + (k - 1) * 32
    local rot = (d[1] == 0) and v3(math.pi / 2, 0, 0) or v3(0, math.pi / 2, math.pi / 2)
    local r = spawn(win.plank_base, pts.edge[1] + d[1] * 6, pts.edge[2] + d[2] * 6, z, rot)
    win.boards[k] = r and r.handle or nil
end

local function boards_up(win)
    local n = 0
    for k = 1, Layout.BOARDS do
        if win.boards[k] then
            n += 1
        end
    end
    return n
end

local function build_map()
    local base = {}
    for name, entry in Layout.pieces do
        base[name] = form(entry)
    end
    local open = open_edges()
    local count = 0
    -- Rooms.
    local room_tiles = {}
    for _, room in Layout.rooms do
        room_tiles[room.key] = {}
        for i = room.i0, room.i1 do
            for j = room.j0, room.j1 do
                table.insert(room_tiles[room.key], { i, j })
                local walls = ""
                for _, side in { "N", "E", "S", "W" } do
                    local d = SIDE[side]
                    local same = room_of_tile[tkey(i + d[1], j + d[2])] == room.key
                    if not same and not open[tkey(i, j) .. side] then
                        walls ..= side
                    end
                end
                local piece = WALLS_TO_PIECE[walls]
                if not piece then
                    log.warn("bunker-rounds: no piece for walls " .. walls .. " at " .. tkey(i, j))
                    piece = { "mid", 0 }
                end
                local x, y = tile_center({ i, j })
                if spawn_piece(base[piece[1]], x, y, piece[2]) then
                    count += 1
                end
            end
        end
    end
    -- Doorways: connector pieces, a barricade, columns where they meet the rooms.
    for _, d in Layout.doors do
        local rec = { def = d, open = false }
        local deg = d.axis == "y" and 0 or 90
        local sx, sy = 0, 0
        for _, t in d.tiles do
            local x, y = tile_center(t)
            sx += x
            sy += y
            spawn_piece(base.connector, x, y, deg)
            count += 1
            local ends = d.axis == "x" and { { -1, 0, "E" }, { 1, 0, "W" } } or { { 0, -1, "N" }, { 0, 1, "S" } }
            for _, n in ends do
                if room_of_tile[tkey(t[1] + n[1], t[2] + n[2])] then
                    columns_at(base.column, t[1] + n[1], t[2] + n[2], n[3])
                end
            end
        end
        local cx, cy = sx / #d.tiles, sy / #d.tiles
        rec.center = { cx, cy }
        -- The barricade's panel lies 107 units along its -x; across the doorway.
        local bdeg = d.axis == "x" and 0 or 90
        local ox, oy = turn(-107, 0, bdeg)
        local r = spawn(base.barricade, cx - ox, cy - oy, 0, v3(0, 0, bdeg * RAD))
        rec.barricade = r and r.handle
        S.doors[d.key] = rec
    end
    -- Windows: alcove, columns, boards.
    for _, w in Layout.windows do
        local px, py = tile_center(w.pocket)
        spawn_piece(base.alcove, px, py, SIDE_DEG[w.side])
        count += 1
        local d = SIDE[w.side]
        columns_at(base.column, w.pocket[1] - d[1], w.pocket[2] - d[2], w.side)
        local win = { def = w, boards = {}, pts = window_points(w), plank_base = base.plank, clock = 0 }
        for k = 1, Layout.BOARDS do
            nail_board(win, k)
        end
        S.windows[w.key] = win
    end
    -- Navmesh: each room with its window pockets; doorways when they open.
    for _, room in Layout.rooms do
        local tiles = room_tiles[room.key]
        for _, w in Layout.windows do
            if w.room == room.key then
                table.insert(tiles, w.pocket)
            end
        end
        bake("room-" .. room.key, tiles)
    end
    -- Wall weapons: the weapon's first-person model on the wall.
    for _, wb in Layout.wallbuys do
        local weapon = Layout.weapons[wb.weapon]
        local cx, cy = tile_center(wb.tile)
        local shift = wb.shift or { 0, 0 }
        cx += shift[1]
        cy += shift[2]
        local d = SIDE[wb.side]
        local deg = SIDE_DEG[wb.side]
        local depth = Layout.WALL_DEPTH
        -- A weapon model lies flat with its length along x: turned with the wall it lies
        -- along it, and rolled a quarter turn about its length it hangs side on.
        local roll = (d[1] == 0) and v3(math.pi / 2, 0, deg * RAD) or v3(0, math.pi / 2, deg * RAD)
        local r = spawn(weapon.show, cx + d[1] * depth, cy + d[2] * depth, Layout.WALL_HEIGHT, roll)
        if r then
            table.insert(S.handles, r.handle)
        end
        -- A lamp on it, so it shows in the dark.
        local lamp = vfx.spawn_dynamic_light({
            kind = "point", position = v3(cx + d[1] * (depth - 40), cy + d[2] * (depth - 40), Layout.WALL_HEIGHT + 30),
            color = { r = 1.0, g = 0.9, b = 0.7 }, intensity = 1.6, radius = 180,
        })
        if lamp then
            table.insert(S.lights, lamp)
        end
        S.wallbuys[wb.key] = { def = wb, weapon = weapon, at = { cx + d[1] * 60, cy + d[2] * 60 } }
    end
    -- Lights: one warm lamp a room.
    for _, room in Layout.rooms do
        local x = (room.i0 + room.i1) / 2 * T
        local y = (room.j0 + room.j1) / 2 * T
        local h = vfx.spawn_dynamic_light({
            kind = "point", position = v3(x, y, 220), color = { r = 1.0, g = 0.78, b = 0.5 },
            intensity = 2.5, radius = 900, flicker_amplitude = 0.08, flicker_hz = 3,
        })
        if h then
            table.insert(S.lights, h)
        end
    end
    S.crate_base = base.crate
    log.info(string.format("bunker-rounds: built the bunker: %d room, doorway and window pieces, %d doors, %d windows, %d wall weapons",
        count, #Layout.doors, #Layout.windows, #Layout.wallbuys))
end

-- ------------------------------------------------------------------ the crate

local function crate_place(spot)
    local x, y = tile_center(spot.tile)
    -- The crate is long along its y: faced from the north or south it turns 90 degrees.
    local deg = (SIDE[spot.side][1] == 0) and 90 or 0
    local r = spawn(S.crate_base, x, y, 0, v3(0, 0, deg * RAD))
    return r, { x, y }, deg
end

local function crate_set(spot)
    if S.crate and S.crate.handle then
        mod_scope.release_handle(S.crate.handle)
    end
    local r, at, deg = crate_place(spot)
    S.crate = {
        spot = spot, handle = r and r.handle, at = at, deg = deg,
        state = "ready", clock = 0, uses = S.crate and S.crate.uses or 0,
    }
end

local function crate_show(weapon_key)
    local c = S.crate
    if c.show then
        mod_scope.release_handle(c.show)
        c.show = nil
    end
    if weapon_key then
        local r = spawn(Layout.weapons[weapon_key].show, c.at[1], c.at[2], 58, v3(0, 0, (c.deg + 90) * RAD))
        c.show = r and r.handle
    end
end

-- ------------------------------------------------------------------ zombies & rounds

local function zombie_count(round)
    return math.min(6 + (round - 1) * 4, 80)
end

local function zombie_health(round)
    if round < 10 then
        return 30 + (round - 1) * 25
    end
    return math.floor(255 * 1.1 ^ (round - 9))
end

local function pick_zombie_base()
    local total = 0
    for _, z in Layout.zombies do
        if S.round >= z.from_round then
            total += z.weight
        end
    end
    local roll = rand(total)
    for _, z in Layout.zombies do
        if S.round >= z.from_round then
            roll -= z.weight
            if roll <= 0 then
                return form(z)
            end
        end
    end
    return form(Layout.zombies[1])
end

local function open_windows()
    local list = {}
    for _, w in Layout.windows do
        if S.open_rooms[w.room] then
            table.insert(list, S.windows[w.key])
        end
    end
    return list
end

local function spawn_zombie()
    local list = open_windows()
    if #list == 0 then
        return
    end
    local win = list[rand(#list)]
    local sp = win.pts.spawn
    local r = spawn(pick_zombie_base(), sp[1], sp[2], 4, v3(0, 0, 0))
    if not r then
        return
    end
    local z = { ref = r.ref_id, handle = r.handle, window = win, state = "new", clock = 0 }
    table.insert(S.zombies, z)
    S.to_spawn -= 1
    log.info(string.format("bunker-rounds: a zombie comes in at %s (%d to come)", win.def.key, S.to_spawn))
end

local function start_round(n)
    S.round = n
    S.to_spawn = zombie_count(n)
    S.kills = 0
    S.board_points = 0
    S.spawn_clock = 1.5
    S.phase = "playing"
    notice("Round " .. n)
    log.info(string.format("bunker-rounds: round %d: %d zombies, %d health", n, S.to_spawn, zombie_health(n)))
end

local function zombie_step(z, dt)
    z.clock += dt
    if z.state == "new" then
        -- Its reference is made at the engine's next sync: give it a moment.
        if z.clock > 0.5 then
            local hp = zombie_health(S.round)
            pcall(actors.set_av, z.ref, "Health", hp)
            local outer = z.window.pts.outer
            ai.order_move_to(z.ref, v3(outer[1], outer[2], 0), "run")
            z.state = "approach"
            z.clock = 0
        end
    elseif z.state == "approach" then
        if z.clock > 4 then
            z.state = "breach"
            z.clock = 0
            log.info("bunker-rounds: a zombie tears at " .. z.window.def.key)
        end
    elseif z.state == "breach" then
        local win = z.window
        if boards_up(win) == 0 then
            ai.order_attack(z.ref, P)
            z.state = "hunt"
            log.info("bunker-rounds: a zombie is through " .. win.def.key)
        elseif z.clock > 1.6 then
            z.clock = 0
            for k = Layout.BOARDS, 1, -1 do
                if win.boards[k] then
                    mod_scope.release_handle(win.boards[k])
                    win.boards[k] = nil
                    break
                end
            end
        end
    end
end

local function check_dead()
    local keep = {}
    for _, z in S.zombies do
        if z.state ~= "new" and actors.is_dead(z.ref) then
            z.dead_clock = (z.dead_clock or 0)
            if not z.counted then
                z.counted = true
                S.kills += 1
                S.total_kills += 1
            end
            -- The body stays a few seconds, then goes.
            if z.dead_clock > 6 then
                mod_scope.release_handle(z.handle)
            else
                table.insert(keep, z)
            end
        else
            table.insert(keep, z)
        end
    end
    S.zombies = keep
end

local function alive_count()
    local n = 0
    for _, z in S.zombies do
        if not z.counted then
            n += 1
        end
    end
    return n
end

-- ------------------------------------------------------------------ using things

local function has(item)
    return inventory.count(P, item) > 0
end

local function give_weapon(wkey, equip)
    local w = Layout.weapons[wkey]
    local weap, ammo = form(w.weap), form(w.ammo)
    if not has(weap) then
        inventory.add(P, weap, 1, true)
    end
    inventory.add(P, ammo, math.max(w.clip * 6, 30), true)
    if equip then
        actors.equip(P, weap, true)
    end
end

local function spend(cost)
    if S.points < cost then
        notice(string.format("Not enough points (%d needed)", cost))
        return false
    end
    S.points -= cost
    return true
end

-- What F does where the player stands: { label, key, run(held, dt) }.
local function nearest_use()
    local px, py = S.player.x, S.player.y
    local best, bestd = nil, 150 * 150
    local function consider(d2, use)
        if d2 < bestd then
            best, bestd = use, d2
        end
    end
    for key, door in S.doors do
        if not door.open then
            consider(dist2(px, py, door.center[1], door.center[2]), {
                key = key, kind = "door",
                label = string.format("Press F to clear the doorway [%d]", door.def.cost),
            })
        end
    end
    for key, wb in S.wallbuys do
        if S.open_rooms[wb.def.room] then
            consider(dist2(px, py, wb.at[1], wb.at[2]), { key = key, kind = "wallbuy", wallbuy = wb })
        end
    end
    for key, win in S.windows do
        if S.open_rooms[win.def.room] and boards_up(win) < Layout.BOARDS then
            consider(dist2(px, py, win.pts.inner[1], win.pts.inner[2]), {
                key = key, kind = "window", label = "Hold F to rebuild the barrier",
            })
        end
    end
    local c = S.crate
    if c and S.open_rooms[c.spot.room] then
        local label
        if c.state == "ready" then
            label = string.format("Press F for a random weapon [%d]", Layout.CRATE_COST)
        elseif c.state == "offer" then
            label = "Press F to take the " .. Layout.weapons[c.offer].name
        end
        if label then
            consider(dist2(px, py, c.at[1], c.at[2]), { key = "crate", kind = "crate", label = label })
        end
    end
    -- Only the nearest wall weapon asks the inventory whether the player has it.
    if best and best.wallbuy then
        local wb = best.wallbuy
        best.label = has(form(wb.weapon.weap))
            and string.format("Press F for %s ammo [%d]", wb.weapon.name, math.floor(wb.def.price / 2))
            or string.format("Press F to buy the %s [%d]", wb.weapon.name, wb.def.price)
    end
    return best
end

local function open_door(door)
    door.open = true
    if door.barricade then
        mod_scope.release_handle(door.barricade)
        door.barricade = nil
    end
    bake("door-" .. door.def.key, door.def.tiles)
    for _, room in door.def.rooms do
        if not S.open_rooms[room] then
            S.open_rooms[room] = true
            for _, r in Layout.rooms do
                if r.key == room then
                    notice(r.name .. " is open")
                end
            end
        end
    end
end

local function use(kind, key, held_dt)
    if kind == "door" then
        local door = S.doors[key]
        if door and not door.open and spend(door.def.cost) then
            open_door(door)
            log.info("bunker-rounds: bought the doorway " .. key)
        end
    elseif kind == "wallbuy" then
        local wb = S.wallbuys[key]
        local owned = has(form(wb.weapon.weap))
        local cost = owned and math.floor(wb.def.price / 2) or wb.def.price
        if spend(cost) then
            give_weapon(wb.def.weapon, not owned)
            log.info("bunker-rounds: bought " .. (owned and "ammo for " or "") .. wb.weapon.name)
        end
    elseif kind == "window" then
        local win = S.windows[key]
        win.clock += held_dt or 1
        if win.clock >= 0.9 then
            win.clock = 0
            for k = 1, Layout.BOARDS do
                if not win.boards[k] then
                    nail_board(win, k)
                    if S.board_points < Layout.BOARD_POINTS_PER_ROUND then
                        S.points += Layout.POINTS_BOARD
                        S.board_points += Layout.POINTS_BOARD
                    end
                    log.info(string.format("bunker-rounds: nailed a board on %s (%d up)", key, boards_up(win)))
                    break
                end
            end
        end
    elseif kind == "crate" then
        local c = S.crate
        if c.state == "ready" and spend(Layout.CRATE_COST) then
            c.state = "spinning"
            c.clock = 0
            c.flip = 0
            c.uses += 1
            log.info("bunker-rounds: the crate spins")
        elseif c.state == "offer" then
            give_weapon(c.offer, true)
            log.info("bunker-rounds: took the " .. Layout.weapons[c.offer].name .. " from the crate")
            crate_show(nil)
            c.state = "ready"
        end
    end
end

local function crate_step(dt)
    local c = S.crate
    if not c then
        return
    end
    c.clock += dt
    if c.state == "spinning" then
        c.flip += dt
        if c.flip > 0.25 then
            c.flip = 0
            crate_show(Layout.crate_pool[rand(#Layout.crate_pool)])
        end
        if c.clock > 4 then
            -- After a few uses the crate may come up empty and move to another room.
            if c.uses > 4 and rand(6) == 1 then
                crate_show(nil)
                c.state = "leaving"
                c.clock = 0
                S.points += Layout.CRATE_COST
                notice("The crate is empty: it moves on (points back)")
            else
                c.offer = Layout.crate_pool[rand(#Layout.crate_pool)]
                crate_show(c.offer)
                c.state = "offer"
                c.clock = 0
                log.info("bunker-rounds: the crate offers the " .. Layout.weapons[c.offer].name)
            end
        end
    elseif c.state == "offer" and c.clock > 12 then
        crate_show(nil)
        c.state = "ready"
    elseif c.state == "leaving" and c.clock > 2 then
        local spots = {}
        for _, s in Layout.crate_spots do
            if s ~= c.spot then
                table.insert(spots, s)
            end
        end
        local spot = spots[rand(#spots)]
        crate_set(spot)
        S.crate.uses = 0
        log.info("bunker-rounds: the crate moved to the " .. spot.room)
    end
end

-- ------------------------------------------------------------------ HUD

local function hud_init()
    S.hud.round = hud_overlay.draw_text({
        x = 0.04, y = 0.74, text = "", font_size = 44, shadow = true,
        color = { r = 0.75, g = 0.08, b = 0.05, a = 1.0 }, z_order = 20,
    })
    S.hud.points = hud_overlay.draw_text({
        x = 0.96, y = 0.64, text = "", font_size = 26, align = "right", shadow = true,
        color = { r = 1.0, g = 0.92, b = 0.55, a = 1.0 }, z_order = 20,
    })
    S.hud.prompt = hud_overlay.draw_text({
        x = 0.5, y = 0.62, text = "", font_size = 20, align = "center", shadow = true,
        color = { r = 1.0, g = 1.0, b = 1.0, a = 1.0 }, z_order = 20,
    })
    S.hud.notice = hud_overlay.draw_text({
        x = 0.5, y = 0.30, text = "", font_size = 22, align = "center", shadow = true,
        color = { r = 1.0, g = 0.85, b = 0.45, a = 1.0 }, z_order = 21,
    })
end

local function hud_set(h, spec)
    if h then
        hud_overlay.update_text(h, spec)
    end
end

local last_hud = {}
local function hud_update(prompt)
    local round = S.round > 0 and tostring(S.round) or ""
    local points = tostring(S.points)
    local ptext = prompt and prompt.label or ""
    if round ~= last_hud.round then
        last_hud.round = round
        hud_set(S.hud.round, { x = 0.04, y = 0.74, text = round, font_size = 44, shadow = true,
            color = { r = 0.75, g = 0.08, b = 0.05, a = 1.0 }, z_order = 20 })
    end
    if points ~= last_hud.points then
        last_hud.points = points
        hud_set(S.hud.points, { x = 0.96, y = 0.64, text = points, font_size = 26, align = "right", shadow = true,
            color = { r = 1.0, g = 0.92, b = 0.55, a = 1.0 }, z_order = 20 })
    end
    if ptext ~= last_hud.prompt then
        last_hud.prompt = ptext
        hud_set(S.hud.prompt, { x = 0.5, y = 0.62, text = ptext, font_size = 20, align = "center", shadow = true,
            color = { r = 1.0, g = 1.0, b = 1.0, a = 1.0 }, z_order = 20 })
    end
end

-- ------------------------------------------------------------------ run

local function find_room_start()
    for _, r in Layout.rooms do
        if r.start then
            return r
        end
    end
    return Layout.rooms[1]
end

local function stop_run(why)
    for _, z in S.zombies do
        mod_scope.release_handle(z.handle)
    end
    for _, h in S.handles do
        mod_scope.release_handle(h)
    end
    for _, win in S.windows do
        for k = 1, Layout.BOARDS do
            if win.boards[k] then
                mod_scope.release_handle(win.boards[k])
            end
        end
    end
    for _, door in S.doors do
        if door.barricade then
            mod_scope.release_handle(door.barricade)
        end
    end
    if S.crate then
        crate_show(nil)
        if S.crate.handle then
            mod_scope.release_handle(S.crate.handle)
        end
    end
    for _, h in S.lights do
        mod_scope.release_handle(h)
    end
    for _, h in S.nav do
        world_builder.clear_navmesh_region(h)
    end
    S.handles, S.zombies, S.windows, S.doors, S.wallbuys, S.lights, S.nav = {}, {}, {}, {}, {}, {}, {}
    S.crate = nil
    S.builder = nil
    S.active = false
    S.phase = "idle"
    S.round = 0
    hud_update(nil)
    log.info("bunker-rounds: run over (" .. why .. ")")
end

local function start_run()
    if S.active then
        stop_run("restarted")
    end
    local room = find_room_start()
    local x = (room.i0 + room.i1) / 2 * T
    local y = (room.j0 + room.j1) / 2 * T
    S.start_pos = { x, y }
    local ok, e = world_builder.teleport_to_interior(CELL, v3(x, y, 8), 0)
    if not ok then
        log.warn("bunker-rounds: could not enter the bunker: " .. tostring(e and e.message))
        return 0
    end
    S.active = true
    S.phase = "arriving"
    S.timer = 0
    S.points = Layout.START_POINTS
    S.round = 0
    S.total_kills = 0
    S.open_rooms = { [room.key] = true }
    log.info("bunker-rounds: entering the bunker")
    return 1
end

-- Where to stand to use a thing, and the heading (degrees, 0 north, 90 east) facing it.
local function stand_at(key)
    local function off(at, side, back)
        local d = SIDE[side]
        return { at[1] - d[1] * back, at[2] - d[2] * back }, SIDE_DEG[side]
    end
    if S.doors[key] then
        local door = S.doors[key]
        local side = door.def.axis == "x" and "E" or "N"
        return off(door.center, side, 150)
    elseif S.wallbuys[key] then
        return off(S.wallbuys[key].at, S.wallbuys[key].def.side, 130)
    elseif S.windows[key] then
        local win = S.windows[key]
        return off(win.pts.inner, win.def.side, 20)
    elseif key == "crate" and S.crate then
        return off(S.crate.at, S.crate.spot.side, 110)
    end
    return nil
end

local function warp_to(key)
    local at, yaw = stand_at(key)
    if not at then
        return 0
    end
    world_builder.teleport_to_interior(CELL, v3(at[1], at[2], 8), yaw)
    return 1
end

-- Test aid: every zombie up dies, the player its killer (as if shot).
local function kill_all()
    local n = 0
    for _, z in S.zombies do
        if z.state ~= "new" and not z.counted and not actors.is_dead(z.ref) then
            actors.kill(z.ref, P)
            n += 1
        end
    end
    return n
end

local function use_by_key(key)
    if S.doors[key] then
        use("door", key)
    elseif S.wallbuys[key] then
        use("wallbuy", key)
    elseif S.windows[key] then
        use("window", key, 1)
    elseif key == "crate" then
        use("crate", "crate")
    else
        return 0
    end
    return 1
end

local function tick(dt)
    if not S.active then
        return
    end
    S.timer += dt
    if S.notice_clock > 0 then
        S.notice_clock -= dt
        if S.notice_clock <= 0 then
            hud_set(S.hud.notice, { x = 0.5, y = 0.30, text = "", font_size = 22, z_order = 21 })
        end
    end
    if S.phase == "arriving" then
        -- The references are made in the player's cell: wait until they are inside.
        if S.timer > 1.5 and dist2(S.player.x, S.player.y, S.start_pos[1], S.start_pos[2]) < 300 * 300 then
            S.phase = "building"
            S.builder = coroutine.create(function()
                build_map()
                crate_set(Layout.crate_spots[1])
                give_weapon(Layout.START_WEAPON, true)
            end)
        elseif S.timer > 20 then
            log.warn("bunker-rounds: never arrived in the bunker")
            stop_run("no arrival")
        end
        return
    end
    if S.phase == "building" then
        spawned_this_frame = 0
        local ok, err = coroutine.resume(S.builder)
        if not ok then
            log.warn("bunker-rounds: building failed: " .. tostring(err))
            stop_run("build failed")
        elseif coroutine.status(S.builder) == "dead" then
            S.builder = nil
            S.timer = 0
            S.phase = "between"
        end
        return
    end
    -- F: press to use, hold at a window.
    local prompt = nearest_use()
    local pressed = input.is_pressed("rounds_use")
    if prompt then
        if prompt.kind == "window" then
            if pressed then
                use("window", prompt.key, dt)
            end
        elseif pressed and not S.use_held then
            use(prompt.kind, prompt.key)
        end
    end
    S.use_held = pressed
    crate_step(dt)

    S.dead_clock = (S.dead_clock or 0) + dt
    if S.dead_clock > 0.5 then
        for _, z in S.zombies do
            if z.counted then
                z.dead_clock = (z.dead_clock or 0) + S.dead_clock
            end
        end
        S.dead_clock = 0
        check_dead()
        if actors.is_dead(P) then
            S.phase = "over"
            notice(string.format("Game over: you survived %d rounds, %d kills", math.max(S.round - 1, 0), S.total_kills))
            log.info(string.format("bunker-rounds: game over at round %d", S.round))
            S.active = false
            return
        end
    end

    if S.phase == "between" then
        if S.timer > (S.round == 0 and 3 or 8) then
            S.timer = 0
            start_round(S.round + 1)
        end
    elseif S.phase == "playing" then
        for _, z in S.zombies do
            if not z.counted then
                zombie_step(z, dt)
            end
        end
        S.spawn_clock -= dt
        if S.to_spawn > 0 and S.spawn_clock <= 0 and alive_count() < Layout.MAX_ALIVE then
            S.spawn_clock = math.max(0.6, 2.2 - S.round * 0.1)
            spawn_zombie()
        end
        if S.to_spawn <= 0 and alive_count() == 0 then
            log.info(string.format("bunker-rounds: round %d cleared (%d kills)", S.round, S.kills))
            S.phase = "between"
            S.timer = 0
        end
    end
    hud_update(prompt)
end

-- ------------------------------------------------------------------ callbacks

function on_init()
    index_layout()
    fns.start = script.register_function("Rounds_Start", {}, "int")
    fns.stop = script.register_function("Rounds_Stop", {}, "int")
    fns.status = script.register_function("Rounds_Status", {}, "text")
    fns.points = script.register_function("Rounds_Points", { { name = "points", kind = "int" } }, "int")
    fns.use = script.register_function("Rounds_Use", { { name = "key", kind = "text" } }, "int")
    fns.warp = script.register_function("Rounds_Warp", { { name = "key", kind = "text" } }, "int")
    fns.kill_all = script.register_function("Rounds_KillAll", {}, "int")
    events.subscribe("tick")
    events.subscribe("hit")
    events.subscribe("death")
    events_v02.subscribe("movement-tick")
    input.register_action("rounds_use", "KeyF")
    local start = find_room_start()
    local x = (start.i0 + start.i1) / 2 * T
    local y = (start.j0 + start.j1) / 2 * T
    local h, e = world_builder.define_interior_cell({
        cell_key = CELL,
        name = "Relay Bunker",
        bounds_min = v3(-3 * T, -3 * T, -256),
        bounds_max = v3(10 * T, 10 * T, 512),
        ambient_color = { r = 0.42, g = 0.40, b = 0.36, a = 1.0 },
        ambient_intensity = 0.8,
        fog_color = { r = 0.05, g = 0.05, b = 0.04, a = 1.0 },
        fog_near = 600,
        fog_far = 4000,
        default_spawn = { pos = v3(x, y, 0), yaw = 0 },
        allow_fast_travel = false,
    })
    if not h then
        log.warn("bunker-rounds: no bunker cell: " .. tostring(e and e.message))
    end
    hud_init()
    log.info("bunker-rounds: ready; Rounds_Start in the console starts a run")
end

function on_call(id, args, ctx)
    if id == fns.start then
        return start_run()
    elseif id == fns.stop then
        if S.active or S.phase == "over" then
            stop_run("stopped")
            world_builder.exit_interior()
        end
        return 1
    elseif id == fns.status then
        return string.format("round %d, %d points, %d zombies up, %d to come, phase %s",
            S.round, S.points, alive_count(), S.to_spawn, S.phase)
    elseif id == fns.points then
        S.points += args[1] or 0
        return S.points
    elseif id == fns.use then
        return use_by_key(args[1] or "")
    elseif id == fns.warp then
        return warp_to(args[1] or "")
    elseif id == fns.kill_all then
        return kill_all()
    end
    return nil
end

function on_event(kind, data)
    if kind == "tick" then
        tick(data.dt or 0)
    elseif not S.active then
        return
    elseif kind == "hit" then
        if data.attacker == P and data.target ~= P then
            S.points += Layout.POINTS_HIT
        end
    elseif kind == "death" then
        if data.killer == P and data.actor ~= P then
            S.points += Layout.POINTS_KILL
        end
    end
end

function on_event_v02(kind, data)
    if kind == "movement-tick" and data.actor == P and data.feet then
        S.player.x, S.player.y, S.player.z = data.feet.x, data.feet.y, data.feet.z
    end
end
