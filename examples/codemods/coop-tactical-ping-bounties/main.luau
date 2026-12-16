-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Mojave Dispatch | Code Mods 0.3
local PLAYER_REF = 0x14
local UP = { x = 0, y = 0, z = 1 }
local ROT = { x = 0, y = 0, z = 0, w = 1 }
local ZERO = { x = 0, y = 0, z = 0 }
local clamp = math.clamp
local AUDIO_DANGER = "assets/audio/ping_danger.wav"
local AUDIO_LOOT = "assets/audio/ping_loot.wav"
local AUDIO_MOVE = "assets/audio/ping_move.wav"
local AUDIO_ACCEPT = "assets/audio/bounty_accept.wav"
local AUDIO_COMPLETE = "assets/audio/bounty_complete.wav"

local AMBER = { r = 1, g = 0.71, b = 0.26, a = 1 }
local PAPER = { r = 0.98, g = 0.88, b = 0.66, a = 1 }
local MUTED = { r = 0.81, g = 0.69, b = 0.47, a = 1 }
local COAL = { r = 0.067, g = 0.066, b = 0.055, a = 0.98 }
local PING_ORDER = { "danger", "loot", "move" }

local PING_DEFS: {
    [string]: {
        label: string,
        color: { r: number, g: number, b: number },
        audio: string,
        pitch: number,
    },
} =
    {
        danger = {
            label = "HOSTILE",
            color = { r = 0.851, g = 0.290, b = 0.220 },
            audio = AUDIO_DANGER,
            pitch = 1.0,
        },
        loot = {
            label = "LOOT",
            color = { r = 1.0, g = 0.714, b = 0.259 },
            audio = AUDIO_LOOT,
            pitch = 1.04,
        },
        move = {
            label = "MOVE",
            color = { r = 0.392, g = 0.784, b = 0.706 },
            audio = AUDIO_MOVE,
            pitch = 1.0,
        },
    }

-- [design] Original notices. Issuers provide flavor, not location restrictions.
-- Faction editor IDs and Caps001 are from the stock FalloutNV.esm FACT/MISC records.
local jobs = {
    {
        id = "fiend_sweep",
        name = "Westside Run",
        issuer = "Westside Co-op",
        target = 5,
        reward = 250,
        brief = "Our brahmin are spooking at every bend. Clear five hostile Fiends, Vipers or Jackals.",
        factions = { "FiendsFactionNV", "VWastelandNVBanditViperFaction", "VJackalsGangFaction" },
    },
    {
        id = "goodsprings_gecko_cull",
        name = "Trouble at the Wells",
        issuer = "Goodsprings",
        target = 4,
        reward = 300,
        brief = "The water's good. The walk isn't. Put down four attacking geckos or radscorpions.",
        factions = {
            "GeckoFaction",
            "VCrGoldenGeckoFaction",
            "VCrFireGeckoFaction",
            "RadscorpionFaction",
            "VCrGiantRadscorpionFaction",
        },
    },
    {
        id = "powder_roadblock",
        name = "The Primm Toll",
        issuer = "Mojave Express",
        target = 6,
        reward = 450,
        brief = "Powder Gangers are taxing the mail twice. Take out six who turn hostile.",
        factions = {
            "PowderGangerFactionNV",
            "NCRCFPowderGangerFaction",
            "vNCRCFPowderGangerFaction",
            "GoodspringsPowderGangFaction",
        },
    },
    {
        id = "mojave_hostile_sweep",
        name = "Last Caravan Out",
        issuer = "Crimson Caravan",
        target = 8,
        reward = 750,
        brief = "Night crew needs an escort. Stop eight attackers. No credit for bystanders.",
    },
}
local by_id = {}
for _, job in ipairs(jobs) do
    by_id[job.id] = job
end

-- Config values (loaded in read_config)
local cfg_ping_duration = 18.0
local cfg_ping_range = 4800.0
local cfg_beam_height = 185.0
local cfg_sound_volume = 0.85
local cfg_show_hud = true
local cfg_auto_demo = false
local cfg_callsign = "Courier-1"

local function sanitize_token(s)
    local name = string.sub(string.gsub(s or "", "[^A-Za-z0-9_.%-]", ""), 1, 16)
    return name ~= "" and name or "Courier"
end

local function safe_lobby_status()
    local ok, st = pcall(function()
        return coop_net.get_lobby_status()
    end)
    if ok and type(st) == "table" then
        return st
    end
    return {
        connected = false,
        is_host = true,
        local_peer_id = 0,
        peers = {},
        mod_sync = {},
    }
end

local function read_config()
    local d = config.get_float("ping_duration_secs")
    if d ~= nil then
        cfg_ping_duration = clamp(d, 4.0, 120.0)
    end
    local r = config.get_float("ping_range_units")
    if r ~= nil then
        cfg_ping_range = clamp(r, 500.0, 12000.0)
    end
    local bh = config.get_float("beam_height_units")
    if bh ~= nil then
        cfg_beam_height = clamp(bh, 100.0, 1200.0)
    end
    local vol = config.get_float("sound_volume")
    if vol ~= nil then
        cfg_sound_volume = clamp(vol, 0.0, 1.0)
    end
    local hud = config.get_bool("show_hud_telemetry")
    if hud ~= nil then
        cfg_show_hud = hud
    end
    local ad = config.get_bool("auto_demo_on_boot")
    if ad ~= nil then
        cfg_auto_demo = ad
    end
    local cs = config.get_text("callsign")
    if cs ~= nil and #cs > 0 then
        cfg_callsign = sanitize_token(cs)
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

local player, panel, visible = nil, nil, false
local selected, tab, channel = jobs[1], 0, 1
local time, notice, toast, notice_until, dirty = 0, "", {}, 0, false
local lobby, pings, serials = nil, {}, {}
local sequence, last_drop, poll, booted = 0, -1, 0, false
local state, scores, threats, deaths = {}, {}, {}, {}
local witnessed = {}
local pending, caps, synced = nil, nil, false
local function authority()
    return not lobby.connected or lobby.is_host
end
local function self_id()
    return lobby.connected and lobby.local_peer_id or 0
end
local function tell(message)
    notice, notice_until, dirty = message, time + 2.25, true
end

local function draw_notice()
    if visible or not cfg_show_hud or time >= notice_until then
        release(toast)
        return
    end
    local t = notice_until - time
    local fade = math.min(1, t / 0.40, (2.25 - t) / 0.10)
    local x = 0.066 - 0.005 * (1 - fade)
    overlay(
        toast,
        1,
        { x = x, y = 0.214, w = 0.0018, h = 0.023, fill = { r = 1, g = 0.7, b = 0.21, a = fade }, z_order = 18 }
    )
    overlay(
        toast,
        2,
        {
            x = x + 0.007,
            y = 0.213,
            text = notice,
            font_size = 14,
            color = { r = 1, g = 0.74, b = 0.3, a = fade },
            shadow = true,
            z_order = 19,
        }
    )
end

local function clear_ping(id)
    local p = pings[id]
    if not p then
        return
    end
    release(p.hud)
    release(p.rope)
    if p.entity then
        coop_net.remove_replicated_entity(p.entity)
    end
    pings[id], dirty = nil, true
end

local function beacon(p, right, used)
    local age = time - p.born
    local def = PING_DEFS[p.kind]
    local color = def.color
    local metres = length(sub(player, p.pos)) / 70
    local pulse = 0.5 + 0.5 * math.sin(age * 4.7)
    local radius = clamp(metres * 0.63, 8, 32) * (1 + 0.13 * pulse + 0.8 * math.exp(-age * 10))
    local center = add(p.pos, UP, 37 + radius + 4 * pulse)
    local function segment(i, a, b, width, alpha)
        local h = vfx.set_rope(
            p.rope[i],
            {
                start = a,
                ["end"] = b,
                width = width,
                segments = 1,
                color = color,
                emissive = true,
                alpha = alpha,
                sag = 0,
            }
        )
        if h then
            p.rope[i] = h
        end
    end
    local bottom, top = add(center, UP, -radius), add(center, UP, radius)
    local left, edge = add(center, right, -radius * 0.78), add(center, right, radius * 0.78)
    local weight = clamp(radius * 0.118, 0.95, 3.6)
    segment(1, bottom, left, weight, 0.94)
    segment(2, left, top, weight, 0.94)
    segment(3, top, edge, weight, 0.94)
    segment(4, edge, bottom, weight, 0.94)
    segment(5, p.pos, bottom, 0.84, 0.44)
    segment(6, top, add(top, UP, cfg_beam_height * (0.77 + 0.14 * pulse)), 0.68, 0.16)
    local s = hud_overlay.world_to_screen(top)
    if not cfg_show_hud or not s or not s.on_screen then
        release(p.hud)
        return
    end
    local size = clamp(17 - metres * 0.085, 12, 16)
    local text = string.format("%s %dm", def.label, math.floor(metres + 0.5))
    local y = s.y - 0.047
    if math.abs(s.x - 0.5) < 0.08 and y > 0.434 and y < 0.57 then
        y = 0.434
    end
    for _ = 1, #used do
        local previous = y
        for _, other in ipairs(used) do
            if math.abs(other.x - s.x) < 0.14 and math.abs(other.y - y) < 0.035 then
                y = other.y - 0.038
            end
        end
        if previous == y then
            break
        end
    end
    if y < 0.012 or s.x < 0.055 or s.x > 0.942 then
        release(p.hud)
        return
    end
    table.insert(used, { x = s.x, y = y })
    local opacity = math.min(1, p.expires - time)
    overlay(
        p.hud,
        "tag",
        {
            x = clamp(s.x - #text * size * 0.000208, 0.005, 0.866),
            y = y,
            text = text,
            font_size = size,
            shadow = true,
            z_order = 15,
            color = { r = math.min(1, color.r + 0.14), g = math.min(1, color.g + 0.13), b = color.b + 0.08, a = opacity },
        }
    )
end

local function ping_payload(p)
    return string.format(
        "%d|%s|%.2f|%.2f|%.2f|%s|%.2f",
        p.serial,
        p.kind,
        p.pos.x,
        p.pos.y,
        p.pos.z,
        p.sender,
        math.max(0, p.expires - time)
    )
end

local function replicate(id, p)
    if not lobby.connected or not lobby.is_host then
        return
    end
    local meta = ping_payload(p)
    if p.entity then
        if coop_net.update_replicated_entity(p.entity, p.pos, ROT, ZERO, meta) then
            return
        end
        coop_net.remove_replicated_entity(p.entity)
    end
    p.entity = coop_net.register_replicated_entity({
        entity_key = "tac_ping_" .. id,
        kind = "custom",
        pos = p.pos,
        rot = ROT,
        vel = ZERO,
        meta = meta,
    })
end

local function place(id, serial, kind, pos, name, ttl, silent)
    if serial <= (serials[id] or 0) then
        return
    end
    serials[id] = serial
    if kind == "clear" then
        clear_ping(id)
        return
    end
    local p = pings[id] or { rope = {}, hud = {} }
    release(p.rope)
    p.kind, p.pos, p.sender, p.serial = kind, pos, name, serial
    p.expires, p.born = time + ttl, time
    pings[id], dirty = p, true
    replicate(id, p)
    if silent then
        return
    end
    local def = PING_DEFS[kind]
    if cfg_sound_volume > 0 then
        audio.play_sound_3d(def.audio, pos, cfg_sound_volume, def.pitch, 720, math.max(5400, cfg_ping_range))
    end
    tell((id == self_id() and "Marked" or name) .. "  /  " .. def.label)
end

local function receive_ping(id, payload, silent)
    if not id or id < 0 or id > 255 or id == self_id() or type(payload) ~= "string" then
        return
    end
    local n, kind, x, y, z, name, life =
        payload:match("^(%d+)|(%a+)|([^|]+)|([^|]+)|([^|]+)|([^|]+)|([%d.]+)$")
    n, x, y, z, life = tonumber(n), tonumber(x), tonumber(y), tonumber(z), tonumber(life)
    if not n or n > 2147483647 or not (PING_DEFS[kind] or kind == "clear") then
        return
    end
    if not (x and y and z and life and math.abs(x) < 1e7 and math.abs(y) < 1e7 and math.abs(z) < 1e7) then
        return
    end
    if life <= 0 or life > 120 then
        return
    end
    place(id, n, kind, v(x, y, z), sanitize_token(name), life, silent)
end

local function broadcast_clear()
    sequence += 1
    clear_ping(self_id())
    if lobby.connected then
        coop_net.broadcast("tac_ping", sequence .. "|clear|0|0|0|Courier|1", true)
    end
end

local function drop(kind)
    if visible then
        return "radio busy"
    end
    if not player or time - last_drop < 0.16 then
        return "unavailable"
    end
    local eye = add(player, UP, 114)
    local cam = view(eye)
    if not cam then
        return "no view"
    end
    local start = add(cam.origin, cam.forward, math.max(0, dot(sub(eye, cam.origin), cam.forward)) + 32)
    local hit = spatial.raycast(start, add(start, cam.forward, cfg_ping_range - 32))
    local point = hit and hit.point
    if not point then
        local ahead = add(eye, cam.forward, math.min(cfg_ping_range * 0.7, 1470))
        local ground = spatial.sample_terrain_height(ahead.x, ahead.y)
        if not ground then
            return "no surface"
        end
        point = v(ahead.x, ahead.y, ground)
    end
    if kind == "hostile" then
        kind = "danger"
    end
    if not PING_DEFS[kind] then
        kind = PING_ORDER[channel]
    end
    last_drop, sequence = time, sequence + 1
    place(self_id(), sequence, kind, point, cfg_callsign, cfg_ping_duration, false)
    if lobby.connected then
        coop_net.broadcast("tac_ping", ping_payload(pings[self_id()]), true)
    end
    return string.format("%s %.1fm", kind, length(sub(player, point)) / 70)
end

local function cycle()
    channel = channel % #PING_ORDER + 1
    local def = PING_DEFS[PING_ORDER[channel]]
    tell("Channel  /  " .. def.label)
    if cfg_sound_volume > 0 then
        audio.play_sound_2d(def.audio, cfg_sound_volume * 0.35, 1.1)
    end
    return PING_ORDER[channel]
end

-- Save the order book as one record. Each new run gets a fresh receipt ID,
-- including repeat jobs on a host with the same callsign.
local BOOK, CHECK = "dispatch_book_v2", "dispatch_pending_v2"
local function active()
    for _, job in ipairs(jobs) do
        if state[job.id].status == "active" then
            return job
        end
    end
end
local function score(name)
    if not scores[name] then
        scores[name] = { kills = 0, completed = 0, caps = 0 }
    end
    return scores[name]
end
local function encode()
    local rows, names = {}, {}
    for _, job in ipairs(jobs) do
        local st = state[job.id]
        table.insert(rows, job.id .. "=" .. st.status .. ":" .. st.kills .. ":" .. st.ticket)
    end
    for name, sc in pairs(scores) do
        table.insert(names, string.format("%s=%d:%d:%d", name, sc.kills, sc.completed, sc.caps))
    end
    table.sort(names)
    return table.concat(rows, ";") .. "|" .. table.concat(names, ";", 1, math.min(48, #names))
end

local function decode(raw, legacy)
    if type(raw) ~= "string" then
        return false
    end
    local orders, ledger = raw:match("^([^|]+)|(.*)$")
    if not orders then
        return false
    end
    local parsed, roster, count, running = {}, {}, 0, false
    for row in orders:gmatch("[^;]+") do
        if legacy then
            row ..= ":0"
        end
        local id, status, k, ticket = row:match("^([%w_]+)=(%a+):(%d+):(%d+)$")
        local job = by_id[id]
        k = tonumber(k)
        if not job or parsed[id] or not k or k > job.target or #ticket > 22 then
            return false
        end
        if status == "active" then
            if running or k == job.target then
                return false
            end
            running = true
        elseif status == "completed" or status == "claimed" then
            if k ~= job.target then
                return false
            end
        elseif status ~= "available" then
            return false
        end
        if legacy and status ~= "available" then
            ticket = tostring(random.next_u32())
        end
        parsed[id] = { status = status, kills = k, ticket = ticket }
        count += 1
    end
    if count ~= #jobs then
        return false
    end
    for name, k, c, b in ledger:gmatch("([^=;]+)=(%d+):(%d+):(%d+)") do
        if #k < 10 and #c < 10 and #b < 10 then
            roster[sanitize_token(name)] =
                { kills = tonumber(k), completed = tonumber(c), caps = tonumber(b) }
        end
    end
    state, scores, dirty = parsed, roster, true
    return true
end
local function publish()
    if not authority() then
        return
    end
    local raw = encode()
    storage.set(BOOK, raw)
    if lobby.connected then
        coop_net.set_replicated_state("bounties", "dispatch", raw)
        coop_net.broadcast("tac_bounty_sync", raw, true)
    end
    dirty = true
end

local function load_book()
    state, scores, synced, dirty = {}, {}, false, true
    for _, job in ipairs(jobs) do
        state[job.id] = { status = "available", kills = 0, ticket = "0" }
    end
    if authority() then
        local book = storage.get(BOOK)
        if book then
            synced = decode(book, false)
        else
            local old = storage.get("bounty_state_v1")
            synced = not old
                or old == ""
                or decode(old .. "|" .. (storage.get("bounty_scores_v1") or ""), true)
        end
        if synced and lobby.connected then
            publish()
        end
    else
        synced = decode(coop_net.get_replicated_state("bounties", "dispatch"), false)
    end
    selected = active() or jobs[1]
end

-- Write intent *before* adding caps. A pending slip is exclusive across jobs.
-- An older amount-only slip lacks a baseline, so it never auto-confirms.
local function load_slip()
    pending = nil
    local raw = storage.get(CHECK)
    if raw and raw ~= "" then
        local id, ticket, base, name, role = raw:match("^([%w_]+)|(%d+)|(%d+)|([^|]+)|(%a+)$")
        pending = { job = by_id[id], ticket = ticket, base = tonumber(base), name = name, role = role }
    elseif (storage.get("bounty_reconcile_v1") or "") ~= "" then
        pending = { legacy = true }
    end
end

local function balance()
    if not caps then
        return nil
    end
    local ok, n = pcall(inventory.count, PLAYER_REF, caps)
    if ok and type(n) == "number" and n >= 0 then
        return n
    end
    return nil
end
local function reconcile()
    local slip = pending
    if not slip or not slip.job or not slip.base or not synced then
        return false
    end
    local job = slip.job
    local st = state[job.id]
    if slip.role ~= "issuer" and slip.role ~= "guest" then
        return false
    end
    if slip.role == "issuer" and (not authority() or st.ticket ~= slip.ticket) then
        return false
    end
    if balance() ~= slip.base + job.reward then
        return false
    end
    storage.set("dispatch_paid_" .. job.id, slip.ticket)
    if slip.role == "guest" then
        storage.remove("dispatch_due_" .. job.id)
    end
    if slip.role == "issuer" and st.status == "completed" then
        st.status = "claimed"
        local sc = score(slip.name)
        sc.completed += 1
        sc.caps += job.reward
        publish()
        if lobby.connected then
            coop_net.broadcast("tac_bounty_paid", job.id .. "|" .. slip.ticket, true)
        end
    end
    storage.remove(CHECK)
    pending = nil
    tell(string.format("Paid in full  /  %d caps", job.reward))
    if cfg_sound_volume > 0 then
        audio.play_sound_2d(AUDIO_COMPLETE, cfg_sound_volume, 1)
    end
    return true
end

local function payout(job, name, role)
    local st = state[job.id]
    if pending then
        tell("Payment under review")
        return
    end
    if storage.get("dispatch_paid_" .. job.id) == st.ticket then
        return
    end
    local before = balance()
    if not before then
        tell("Cap count unavailable")
        return
    end
    local raw = table.concat({ job.id, st.ticket, tostring(before), name, role }, "|")
    if not pcall(storage.set, CHECK, raw) then
        tell("Ledger unavailable")
        return
    end
    pending = { job = job, ticket = st.ticket, base = before, name = name, role = role }
    local ok, result = pcall(inventory.add, PLAYER_REF, caps, job.reward, true)
    if not ok or result == false then
        -- A rejected mutation with a known unchanged balance is safe to retry.
        if balance() == before then
            storage.remove(CHECK)
            pending = nil
            tell("Payment refused  /  retry")
        else
            tell("Payment under review")
        end
    elseif not reconcile() then
        tell("Verifying cap balance")
    end
end

-- Host payment messages and KV snapshots can arrive in either order. Only
-- an explicit host grant authorizes a guest, never a late joiner's snapshot.
local function collect_grant(job)
    if authority() or not synced or not job or pending then
        return
    end
    local st = state[job.id]
    if st.status ~= "claimed" or storage.get("dispatch_due_" .. job.id) ~= st.ticket then
        return
    end
    if storage.get("dispatch_paid_" .. job.id) == st.ticket then
        storage.remove("dispatch_due_" .. job.id)
        return
    end
    payout(job, cfg_callsign, "guest")
end

local function receive_book(raw)
    synced = decode(raw, false)
    if synced then
        for _, job in ipairs(jobs) do
            collect_grant(job)
        end
    end
end

local function apply(action, job, name)
    if not authority() or not synced or not job then
        return
    end
    local st = state[job.id]
    if action == "CLAIM" and st.status == "completed" then
        payout(job, name, "issuer")
        return
    elseif action == "ACCEPT" and (st.status == "available" or st.status == "claimed") then
        if pending and (not pending.job or pending.job == job) then
            tell("Payment under review")
            return
        end
        local running = active()
        if running then
            state[running.id].status = "available"
        end
        if st.status == "claimed" then
            st.kills = 0
        end
        st.status = "active"
        st.ticket = string.format("%.0f%010.0f", random.next_u32(), random.next_u32())
        if cfg_sound_volume > 0 then
            audio.play_sound_2d(AUDIO_ACCEPT, cfg_sound_volume * 0.77, 1)
        end
        tell("On the books  /  " .. job.name)
    elseif action == "ABANDON" and st.status == "active" then
        st.status, st.kills = "available", 0
        tell("Contract returned")
    else
        return
    end
    publish()
end

local function request(action)
    if not synced then
        return
    end
    if authority() then
        apply(action, selected, cfg_callsign)
        return
    end
    if
        state[selected.id].status == "claimed"
        and storage.get("dispatch_due_" .. selected.id) == state[selected.id].ticket
    then
        collect_grant(selected)
        return
    end
    local id = selected.id
    local sent = coop_net.send_to_host(
        "tac_bounty_cmd",
        table.concat({ action, id, state[id].ticket, cfg_callsign }, "|"),
        true
    )
    tell(sent and "Sent to dispatch" or "Dispatch unavailable")
end

local function valid_actor(id)
    return type(id) == "number" and id > 0 and id ~= PLAYER_REF and id <= 4294967295
end
local function targets_player(id)
    local ok, target = pcall(actors.combat_target, id)
    return ok and target == PLAYER_REF
end
local function qualifies(job, victim)
    if not valid_actor(victim) or deaths[victim] then
        return false
    end
    local found, level = pcall(actors.level, victim)
    if not found or type(level) ~= "number" then
        return false
    end
    local ok, dead = pcall(actors.is_dead, victim)
    if not ok or not dead then
        return false
    end
    if not job.factions then
        return true
    end
    for _, fid in ipairs(job.ids) do
        local readable, rank = pcall(actors.faction_rank, victim, fid)
        if readable and type(rank) == "number" and rank >= 0 then
            return true
        end
    end
    return false
end

local function credit(job, victim, name)
    if not synced or not authority() or active() ~= job or not qualifies(job, victim) then
        return
    end
    deaths[victim] = time
    local st, sc = state[job.id], score(name)
    st.kills += 1
    sc.kills += 1
    if st.kills >= job.target then
        st.status = "completed"
        tell("Contract filled  /  Collect at F7")
        if cfg_sound_volume > 0 then
            audio.play_sound_2d(AUDIO_ACCEPT, cfg_sound_volume, 1.13)
        end
    else
        tell(string.format("%s  /  %d of %d", job.name, st.kills, job.target))
    end
    publish()
end

local function on_death(ev)
    local id, job = ev.actor, active()
    if not valid_actor(id) then
        return
    end
    local hostile = (threats[id] or 0) > time or targets_player(id)
    threats[id] = nil
    if hostile and lobby.connected and lobby.is_host then
        witnessed[id] = time + 3
    end
    if ev.killer ~= PLAYER_REF or not hostile or not job or not synced then
        return
    end
    if authority() then
        credit(job, id, cfg_callsign)
    elseif qualifies(job, id) then
        -- A peer reports a particular death, never a quantity. The host also
        -- checks the dead actor, contract, faction and its own hostility evidence.
        deaths[id] = time
        coop_net.send_to_host(
            "tac_death",
            table.concat({ job.id, state[job.id].ticket, tostring(id), cfg_callsign }, "|"),
            true
        )
    end
end

-- Four two-column notice buttons leave the rest of the page for the selected
-- contract. Rebuild widgets on changes only, never on the beacon animation tick.
local function refresh()
    if not panel or not visible then
        return
    end
    dirty = false
    local order = 0
    local function put(widget, span, page)
        order += 1
        widget.order, widget.grid_span, widget.parent_tab = order, span or 2, page
        ui_menus.upsert_widget(panel, widget)
    end
    local function line(id, text, size, color, page, span)
        put({ widget_id = id, kind = "label", text = text, font_size = size, color = color }, span, page)
    end
    local function button(id, label, accent, enabled, page, span)
        put(
            { widget_id = id, kind = "button", label = label, enabled = enabled, accent = accent },
            span,
            page
        )
    end
    put({ widget_id = "board_tabs", kind = "tabs", labels = { "Notices", "Ledger", "Radio" }, active_index = tab })
    local mode = not lobby.connected and "LOCAL" or (lobby.is_host and "SQUAD HOST" or "SQUAD")
    line("identity", mode .. "   /   " .. cfg_callsign, 14, MUTED, nil, 1)
    local work = active()
    line("duty", work and ("On duty   /   " .. work.name) or "No active contract", 14, AMBER, nil, 1)
    for i, job in ipairs(jobs) do
        local st = state[job.id]
        local tag = ({ active = "ON DUTY", completed = "DUE", claimed = "PAID" })[st.status]
            or (job.reward .. " caps")
        button(job.id, string.format("%02d   %s    /    %s", i, job.name, tag), selected == job, true, 0, 1)
    end
    local st = state[selected.id]
    line("title", selected.name .. "    /    " .. selected.issuer, 21, AMBER, 0)
    line("brief", selected.brief, 15, PAPER, 0)
    line("progress", string.format("Verified   %d / %d", st.kills, selected.target), 16, PAPER, 0, 1)
    line("pay", string.format("Bounty   %d bottle caps", selected.reward), 16, AMBER, 0, 1)
    local label = ({ active = "Return contract", claimed = "Take again", completed = "Collect caps" })[st.status]
        or (work and "Switch contract" or "Take contract")
    if
        not authority()
        and st.status == "claimed"
        and storage.get("dispatch_due_" .. selected.id) == st.ticket
    then
        label = "Collect squad pay"
    end
    button(
        "action",
        label,
        true,
        synced and not (pending and (st.status == "completed" or st.status == "claimed")),
        0,
        1
    )
    button("back", "Back to the road   [F7]", false, true, 0, 1)
    local rows = {}
    for name, sc in pairs(scores) do
        table.insert(
            rows,
            {
                id = name,
                label = name,
                sublabel = string.format("%d verified   /   %d settled", sc.kills, sc.completed),
                badge = sc.caps .. " caps",
            }
        )
    end
    table.sort(rows, function(a, b)
        return a.id < b.id
    end)
    if #rows == 0 then
        table.insert(rows, { id = "empty", label = "No entries yet" })
    end
    line("account", "Caravan accounts", 20, AMBER, 1)
    put({ widget_id = "roster", kind = "scroll-list", items = rows, max_height_px = 184 }, 2, 1)
    line("terms", "Only confirmed hostiles count. A job pays once per signed run.", 14, PAPER, 1)
    button("verify", "Check payment", false, pending ~= nil, 1, 1)
    button("close_ledger", "Close ledger   [F7]", true, true, 1, 1)
    local channels = {}
    for _, kind in ipairs(PING_ORDER) do
        table.insert(channels, { id = kind, label = PING_DEFS[kind].label })
    end
    put(
        {
            widget_id = "frequencies",
            kind = "scroll-list",
            items = channels,
            selected_id = PING_ORDER[channel],
            max_height_px = 123,
        },
        1,
        2
    )
    put(
        { widget_id = "callsign", kind = "text-input", label = "Radio handle", text = cfg_callsign, max_len = 16 },
        1,
        2
    )
    put(
        {
            widget_id = "duration",
            kind = "slider",
            label = "Signal life (seconds)",
            min = 4,
            max = 120,
            step = 1,
            value = cfg_ping_duration,
        },
        1,
        2
    )
    put(
        { widget_id = "tags", kind = "toggle", label = "Show tags and notices", checked = cfg_show_hud },
        1,
        2
    )
    button("send", "Mark position   [Y]", true, player ~= nil, 2, 1)
    button("clear", "Recall marker", false, pings[self_id()] ~= nil, 2, 1)
    local footer = "Y / Mark     U / Channel     F7 / Close"
    if time < notice_until then
        footer = notice
    end
    if pending then
        footer = pending.legacy and "Old receipt lacks a balance. Payment on hold."
            or "Payment on hold  /  Checking balance"
    end
    if not synced then
        footer = authority() and "Ledger unavailable" or "Waiting for dispatch"
    end
    line("footer", footer, 13, MUTED, nil)
end

local function board(show)
    if show and not panel then
        panel = ui_menus.create_panel({
            panel_key = "mojave_dispatch",
            title = "MOJAVE DISPATCH    /    CARAVAN OFFICE",
            x = 0.18,
            y = 0.115,
            w = 0.64,
            h = 0.77,
            modal = true,
            layout = "grid",
            grid_columns = 2,
            bg_color = COAL,
            border_color = { r = 0.74, g = 0.48, b = 0.17, a = 1 },
            accent_color = AMBER,
            visible = false,
        })
    end
    if not panel then
        return
    end
    if not ui_menus.set_panel_visible(panel, show) then
        return
    end
    visible = show
    release(toast)
    notice_until = 0
    if visible then
        for _, p in pairs(pings) do
            release(p.hud)
            release(p.rope)
        end
        refresh()
    end
end

local function menu(ev)
    if ev.panel_key ~= "mojave_dispatch" or not visible then
        return
    end
    local id, kind = ev.widget_id, ev.event_kind
    if kind == "panel-closed" then
        visible = false
        notice_until = 0
        return
    end
    if kind == "clicked" then
        if by_id[id] then
            selected = by_id[id]
        elseif id == "action" then
            local status = state[selected.id].status
            request(status == "completed" and "CLAIM" or status == "active" and "ABANDON" or "ACCEPT")
        elseif id == "back" or id == "close_ledger" then
            board(false)
        elseif id == "verify" then
            reconcile()
        elseif id == "send" then
            board(false)
            drop(nil)
        elseif id == "clear" then
            broadcast_clear()
        end
    elseif kind == "tab-changed" then
        tab = ev.int_value
    elseif kind == "toggle-changed" and id == "tags" then
        cfg_show_hud = ev.int_value ~= 0
    elseif kind == "slider-changed" and id == "duration" then
        cfg_ping_duration = clamp(ev.float_value, 4, 120)
        return
    elseif kind == "text-submitted" and id == "callsign" then
        cfg_callsign = sanitize_token(ev.text_value)
    elseif kind == "list-selected" and id == "frequencies" then
        for i, k in ipairs(PING_ORDER) do
            if k == ev.text_value then
                channel = i
            end
        end
    end
    dirty = true
end

local function entity(key, s, removed)
    if authority() then
        return
    end
    local id = tonumber(key:match("^tac_ping_(%d+)$"))
    if not id or id == self_id() then
        return
    end
    if removed then
        clear_ping(id)
    elseif s and s.owner_mod == "coop-tactical-ping-bounties" then
        receive_ping(id, s.meta, true)
    end
end

local function reset_radio()
    for id in pairs(pings) do
        clear_ping(id)
    end
    serials, threats, deaths, witnessed = {}, {}, {}, {}
    release(toast)
    notice_until = 0
end

local function connect(status)
    reset_radio()
    lobby = status
    load_book()
    load_slip()
    if not authority() then
        for _, job in ipairs(jobs) do
            collect_grant(job)
        end
        for _, s in ipairs(coop_net.list_replicated_entities()) do
            entity(s.entity_key, s, false)
        end
    end
end

local function network(ev)
    local sender, body = ev.sender_peer, ev.payload
    if not lobby.connected or sender == self_id() or type(body) ~= "string" then
        return
    end
    if ev.channel == "tac_ping" then
        receive_ping(sender, body, false)
    elseif authority() then
        if ev.channel == "tac_bounty_cmd" then
            local action, id, ticket, name = body:match("^(%u+)|([%w_]+)|(%d+)|([^|]+)$")
            if state[id] and state[id].ticket == ticket then
                apply(action, by_id[id], sanitize_token(name))
            end
        elseif ev.channel == "tac_death" then
            local id, ticket, raw, name = body:match("^([%w_]+)|(%d+)|(%d+)|([^|]+)$")
            local victim = tonumber(raw)
            if
                state[id]
                and state[id].ticket == ticket
                and valid_actor(victim)
                and (
                    (threats[victim] or 0) > time
                    or (witnessed[victim] or 0) > time
                    or targets_player(victim)
                )
            then
                credit(by_id[id], victim, sanitize_token(name))
            end
        end
    elseif sender == 0 then
        if ev.channel == "tac_bounty_sync" then
            receive_book(body)
        elseif ev.channel == "tac_bounty_paid" then
            local id, ticket = body:match("^([%w_]+)|(%d+)$")
            local st = state[id]
            if
                st
                and #ticket <= 22
                and ticket ~= "0"
                and storage.get("dispatch_paid_" .. id) ~= ticket
                and (not synced or st.ticket == ticket)
            then
                storage.set("dispatch_due_" .. id, ticket)
                collect_grant(by_id[id])
            end
        end
    end
end

function on_event_v03(ev)
    if ev.kind == "ui-menu" then
        menu(ev)
    elseif ev.kind == "net-message" then
        network(ev)
    elseif
        ev.kind == "replicated-state-changed"
        and not authority()
        and ev.table_key == "bounties"
        and ev.entry_key == "dispatch"
    then
        receive_book(ev.value)
    elseif ev.kind == "replicated-entity-updated" then
        entity(ev.entity_key, ev.state, ev.removed)
    elseif ev.kind == "peer-left" then
        clear_ping(ev.peer_id)
        serials[ev.peer_id] = nil
        poll = 0
    elseif ev.kind == "peer-joined" then
        poll = 0
        if lobby.connected and lobby.is_host and synced then
            publish()
            for id, p in pairs(pings) do
                replicate(id, p)
            end
        end
    end
end

local function initialize()
    caps = forms.by_editor_id("Caps001")
    if caps == 0 then
        caps = nil
    end
    for _, job in ipairs(jobs) do
        job.ids = {}
        for _, key in ipairs(job.factions or {}) do
            local fid = forms.by_editor_id(key)
            if fid and fid > 0 then
                table.insert(job.ids, fid)
            end
        end
    end
    connect(safe_lobby_status())
end

local function demo()
    channel, tab = 1, 0
    selected = active() or jobs[1]
    drop("danger")
    board(true)
end

local fn_drop, fn_cycle, fn_board, fn_demo
function on_init()
    read_config()
    initialize()
    input.register_action("tactical_ping_drop", "KeyY")
    input.register_action("tactical_ping_drop_mmb", "MouseMiddle")
    input.register_action("tactical_ping_cycle", "KeyU")
    input.register_action("tactical_bounty_board", "F7")
    for _, k in ipairs({ "tick", "death", "combat-start", "combat-end", "hit", "game-loaded", "new-game" }) do
        events.subscribe(k)
    end
    events_v02.subscribe("input-action")
    events_v02.subscribe("movement-tick")
    for _, k in ipairs({
        "ui-menu",
        "net-message",
        "replicated-state-changed",
        "replicated-entity-updated",
        "peer-joined",
        "peer-left",
    }) do
        events_v03.subscribe(k)
    end
    fn_drop = script.register_function(
        "TacticalPing_Drop",
        { { name = "kind", kind = "text", optional = true } },
        "text"
    )
    fn_cycle = script.register_function("TacticalPing_Cycle", {}, "text")
    fn_board = script.register_function("TacticalPing_Board", {}, "int")
    fn_demo = script.register_function("TacticalPing_Demo", {}, "text")
end

function on_call(id, args)
    if id == fn_drop then
        return drop(args[1])
    elseif id == fn_cycle then
        return cycle()
    elseif id == fn_board then
        board(not visible)
        return visible and 1 or 0
    elseif id == fn_demo then
        demo()
        return "demo-active"
    end
end

function on_event_v02(kind, data)
    if kind == "movement-tick" and data.actor == PLAYER_REF then
        player = data.feet
    elseif kind == "input-action" and data.pressed then
        if data.name == "tactical_bounty_board" then
            board(not visible)
        elseif not visible then
            if data.name == "tactical_ping_drop" or data.name == "tactical_ping_drop_mmb" then
                drop(nil)
            elseif data.name == "tactical_ping_cycle" then
                cycle()
            end
        end
    end
end

function on_event(kind, data)
    if kind == "game-loaded" or kind == "new-game" then
        if visible then
            board(false)
        end
        player, time, last_drop, booted = nil, 0, -1, false
        initialize()
    elseif kind == "combat-start" and valid_actor(data.actor) and data.target == PLAYER_REF then
        threats[data.actor] = time + 30
    elseif kind == "combat-end" and valid_actor(data.actor) then
        threats[data.actor] = nil
    elseif kind == "hit" and data.target == PLAYER_REF and valid_actor(data.attacker) then
        if targets_player(data.attacker) then
            threats[data.attacker] = time + 30
        end
    elseif kind == "death" then
        on_death(data)
    elseif kind == "tick" then
        time += data.dt
        poll -= data.dt
        if poll <= 0 then
            poll = 0.75
            local status = safe_lobby_status()
            if
                status.connected ~= lobby.connected
                or status.is_host ~= lobby.is_host
                or status.local_peer_id ~= lobby.local_peer_id
            then
                connect(status)
            else
                lobby = status
            end
            if pending then
                reconcile()
            end
            for id, expiry in pairs(threats) do
                if expiry <= time then
                    threats[id] = nil
                end
            end
            for id, expiry in pairs(witnessed) do
                if expiry <= time then
                    witnessed[id] = nil
                end
            end
            for id, stamp in pairs(deaths) do
                if time - stamp > 180 then
                    deaths[id] = nil
                end
            end
        end
        if cfg_auto_demo and not booted and player and time > 1 then
            booted = true
            demo()
        end
        if notice_until > 0 and time >= notice_until then
            dirty = true
            notice_until = 0
        end
        draw_notice()
        local cam = player and not visible and next(pings) and view(add(player, UP, 114))
        local used, owners = {}, {}
        for id in pairs(pings) do
            table.insert(owners, id)
        end
        table.sort(owners)
        for _, id in ipairs(owners) do
            local p = pings[id]
            if p.expires <= time then
                clear_ping(id)
            elseif cam then
                beacon(p, cam.right, used)
            else
                release(p.hud)
                release(p.rope)
            end
        end
        if dirty and visible then
            refresh()
        end
    end
end

function on_config_changed(_key)
    read_config()
    dirty = true
end

function on_shutdown()
    reset_radio()
    if panel then
        ui_menus.destroy_panel(panel)
        panel = nil
    end
end
