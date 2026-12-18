-- Mojave A-Life Warfare v0.4.0 — Core Authoritative Simulation Engine (Astra Audit Rebuild)
-- Key guarantees:
--   1. Cooperative round-robin tick scheduler (1 subsystem per frame, zero 10M fuel traps).
--   2. Stable persistent Soldier IDs & conserved populations (NPC budget limits representation,
--      NEVER deletes living unmaterialized soldiers or resurrects KIA soldiers).
--   3. Line-of-sight verified combat (spatial.raycast), clean retreat disengagement (clears target_ref
--      + attack orders + transitions retreat -> travel on safety), and civilian/Brahmin role exclusion.
--   4. Zero fake local encounter spawner — every squad, raid, and caravan is paid for from real
--      conserved manpower, follows faction doctrine & Mojave highway splines, and uses identical
--      online/offline arrival & cargo rules.
--   5. Full campaign save persistence (storage v2: zones, factions, active squads, persistent rosters,
--      caravans/cargo, wildlife, contracts, capture progress, PRNG state).

WarfareSim = {}

local S = {
    initialized = false,
    sim_tempo = 1.0,
    hud_ticker_enabled = true,
    wildlife_enabled = true,
    player_faction = "none",
    player_pos = { x = -70992.0, y = 2560.0, z = 9344.0 },
    player_kills = 0,
    player_rep = 0,
    caravans_delivered = 0,
    caravans_raided = 0,
    war_ticks = 0,
    next_squad_seq = 1,
    next_soldier_uid = 1,

    zones = {},          -- key -> authoritative zone record (with persistent garrison roster!)
    factions = {},       -- fid -> { manpower, kills, captures, losses, zones_held }
    squads = {},         -- key -> authoritative squad / caravan / wildlife record
    actor_to_unit = {},  -- ref_id -> { soldier, squad_key, zone_key, faction, is_escort }
    escort_members = {}, -- player-called allied escort troopers
    corpses = {},        -- persistent lootable dead bodies (up to MAX_CORPSES)
    strikes = {},        -- active artillery flare strikes
    temp_vfx = {},       -- { handle, ttl } auto-released VFX handles
    active_contract = nil,
    radio_feed = {},

    active_zone_key = nil,
    nearest_zone_key = "goodsprings",
    nearest_zone_dist = 0.0,

    -- Cooperative scheduler state (never stack heavy subsystems in the same tick!)
    sched_phase = 0,
    accum_move = 0.0,
    accum_combat = 0.0,
    accum_nav = 0.0,
    accum_strategic = 0.0,
    accum_save = 0.0,
    gunfire_cooldown = 0.0,
    pending_marker_idx = 1,
    just_initialized = false,
    rng_state = 2463534242,
}

WarfareSim.state = S

-- === DETERMINISTIC PRNG & SPATIAL HELPERS ===

local function rand_u32()
    local x = S.rng_state
    x = bit32.bxor(x, bit32.lshift(x, 13))
    x = bit32.bxor(x, bit32.rshift(x, 17))
    x = bit32.bxor(x, bit32.lshift(x, 5))
    S.rng_state = x
    return x
end

local function rand_float()
    return (rand_u32() % 10000) / 10000.0
end

local function rand_int(lo, hi)
    if hi <= lo then return lo end
    return lo + (rand_u32() % (hi - lo + 1))
end

local function dist2d(a, b)
    local dx = a.x - b.x
    local dy = a.y - b.y
    return math.sqrt(dx * dx + dy * dy)
end

local function safe_get_pos(ref_id)
    if actors and actors.get_position then
        local ok, p = pcall(actors.get_position, ref_id)
        if ok and p then return p end
    end
    if refs and refs.position then
        local ok, p = pcall(refs.position, ref_id)
        if ok and p then return p end
    end
    if ref_id == WarfareData.PLAYER_REF and camera and camera.player_view then
        local ok, pv = pcall(camera.player_view)
        if ok and pv and pv.position then return pv.position end
    end
    return nil
end

local function safe_get_heading(ref_id)
    if actors and actors.get_heading then
        local ok, h = pcall(actors.get_heading, ref_id)
        if ok and h then return h end
    end
    return 0.0
end

local function ground_pos(x, y, fallback_z)
    local gz = nil
    if spatial and spatial.sample_terrain_height then
        gz = spatial.sample_terrain_height(x, y)
    end
    return { x = x, y = y, z = (gz or fallback_z or 6000.0) + 12.0 }
end

local function has_line_of_sight(pos_a, pos_b)
    if math.abs((pos_a.z or 0) - (pos_b.z or 0)) > 650.0 then
        return false
    end
    if not spatial or not spatial.raycast then
        return true
    end
    local from = { x = pos_a.x, y = pos_a.y, z = (pos_a.z or 0) + 95.0 }
    local to   = { x = pos_b.x, y = pos_b.y, z = (pos_b.z or 0) + 95.0 }
    local ok, hit = pcall(spatial.raycast, from, to)
    if not ok then
        return true
    end
    if not hit then
        return true
    end
    local d = dist2d(pos_a, pos_b)
    if hit.distance and hit.distance >= d - 90.0 then
        return true
    end
    return false
end

local function add_temp_vfx(handle, ttl)
    if handle then
        table.insert(S.temp_vfx, { handle = handle, ttl = ttl })
    end
end

function WarfareSim.push_radio(text, faction_id)
    local col = WarfareData.faction_color(faction_id)
    table.insert(S.radio_feed, 1, { text = text, color = col, tick = S.war_ticks })
    while #S.radio_feed > 16 do
        table.remove(S.radio_feed)
    end
    log.info("mojave-warfare [RADIO]: " .. text)
end

-- === PERSISTENT SOLDIER RECORDS (CONSERVED POPULATION ACCOUNTING) ===

local function pick_npc_form(faction_id, is_elite, wildlife_pack)
    if faction_id == "wildlife" and wildlife_pack then
        return wildlife_pack.forms[rand_int(1, #wildlife_pack.forms)]
    end
    local f = WarfareData.FACTIONS[faction_id]
    if not f then return 0x00166DF6 end
    local pool = (is_elite and f.elites and #f.elites > 0) and f.elites or f.regulars
    return pool[rand_int(1, #pool)]
end

local function create_soldier(faction_id, role, is_elite, wildlife_pack, job)
    local uid = S.next_soldier_uid
    S.next_soldier_uid += 1
    local name, rank_idx, form = "", 1, 0x00166DF6

    if role == "merchant" then
        name = "Caravan Merchant"
        form = WarfareData.CARAVAN_MERCHANT_FORMS[rand_int(1, #WarfareData.CARAVAN_MERCHANT_FORMS)]
    elseif role == "brahmin" then
        name = "Pack Brahmin"
        form = WarfareData.PACK_BRAHMIN_FORMS[rand_int(1, #WarfareData.PACK_BRAHMIN_FORMS)]
    elseif faction_id == "wildlife" and wildlife_pack then
        name = wildlife_pack.label
        form = pick_npc_form("wildlife", false, wildlife_pack)
    else
        local names = WarfareData.SOLDIER_NAMES[faction_id]
        local ranks = WarfareData.SOLDIER_RANKS[faction_id]
        rank_idx = is_elite and math.min(3, ranks and #ranks or 1) or rand_int(1, ranks and math.min(2, #ranks) or 1)
        local r_str = ranks and ranks[rank_idx] or "Trooper"
        local n_str = names and names[rand_int(1, #names)] or ("Unit-" .. tostring(uid))
        name = r_str .. " " .. n_str
        form = pick_npc_form(faction_id, is_elite, nil)
    end

    return {
        uid = uid,
        name = name,
        rank_idx = rank_idx,
        role = role, -- "combat" | "merchant" | "brahmin"
        job = job,
        base_form = form,
        kills = 0,
        alive = true,
        -- Transient online engine state (nil when offline/unmaterialized)
        ref = nil,
        handle = nil,
        order_handle = nil,
        target_ref = nil,
        last_pos = nil,
        stuck_secs = 0.0,
    }
end

local function count_alive_roster(roster, role_filter)
    local n = 0
    if not roster then return 0 end
    for _, s in ipairs(roster) do
        if s.alive and (not role_filter or s.role == role_filter) then
            n += 1
        end
    end
    return n
end

local function count_online_npcs()
    local total = 0
    for _, sq in pairs(S.squads) do
        if sq.online and sq.roster then
            for _, s in ipairs(sq.roster) do
                if s.alive and s.ref then total += 1 end
            end
        end
    end
    for _, z in pairs(S.zones) do
        if z.garrison_online and z.garrison_roster then
            for _, s in ipairs(z.garrison_roster) do
                if s.alive and s.ref then total += 1 end
            end
        end
    end
    for _, s in ipairs(S.escort_members) do
        if s.alive and s.ref then total += 1 end
    end
    return total
end

local function count_squads()
    local n = 0
    for _ in pairs(S.squads) do n += 1 end
    return n
end

local function count_faction_squads(fid)
    local n = 0
    for _, sq in pairs(S.squads) do
        if sq.faction == fid and sq.sim_kind ~= "caravan" then n += 1 end
    end
    return n
end

local function count_faction_caravans(fid)
    local n = 0
    for _, sq in pairs(S.squads) do
        if sq.faction == fid and sq.sim_kind == "caravan" then n += 1 end
    end
    return n
end

local function count_wildlife_packs()
    local n = 0
    for _, sq in pairs(S.squads) do
        if sq.faction == "wildlife" then n += 1 end
    end
    return n
end

local function recompute_zone_counts()
    for _, fid in ipairs(WarfareData.FACTION_ORDER) do
        S.factions[fid].zones_held = 0
    end
    for _, z in pairs(S.zones) do
        z.garrison = count_alive_roster(z.garrison_roster, "combat")
        if z.owner and S.factions[z.owner] then
            S.factions[z.owner].zones_held += 1
        end
    end
end

-- === DYNAMIC PIP-BOY MAP MARKERS ===

local function sync_zone_marker(z)
    if not quests_world or not quests_world.register_map_marker then return end
    if z.marker_handle then
        pcall(mod_scope.release_handle, z.marker_handle)
        z.marker_handle = nil
    end
    local tag = WarfareData.faction_short(z.owner)
    local status = z.contested and " [CONTESTED]" or ((z.owner ~= "neutral" and z.supplied == false) and " [CUT OFF]" or "")
    local icon = (z.kind == "hq") and 2 or ((z.kind == "base") and 1 or 0)
    local h = quests_world.register_map_marker({
        marker_key = "warfare_zone_" .. z.key,
        worldspace = WarfareData.WASTELAND_NV,
        position = z.pos,
        name = string.format("[%s] %s%s", tag, z.name, status),
        icon_kind = icon,
        discovered = true,
        fast_travel_enabled = (z.kind == "hq" or z.owner == S.player_faction),
    })
    z.marker_handle = h
end

-- === STRATEGIC ROAD GRAPH ROUTING ===

local function build_route(p1, p2, orig_key, dst_key)
    local pts = {}
    if orig_key and dst_key and WarfareData.ROAD_CORRIDORS then
        local fwd = WarfareData.ROAD_CORRIDORS[orig_key .. ":" .. dst_key]
        local rev = WarfareData.ROAD_CORRIDORS[dst_key .. ":" .. orig_key]
        if fwd then
            for _, wp in ipairs(fwd) do
                table.insert(pts, ground_pos(wp.x, wp.y, wp.z))
            end
        elseif rev then
            for i = #rev, 1, -1 do
                local wp = rev[i]
                table.insert(pts, ground_pos(wp.x, wp.y, wp.z))
            end
        end
    end
    if #pts == 0 then
        local d = dist2d(p1, p2)
        if d <= 4500.0 and spatial and spatial.find_navmesh_path then
            local ok, nav = pcall(spatial.find_navmesh_path, p1, p2)
            if ok and nav and #nav >= 2 then
                local step = math.max(1, math.floor(#nav / 4))
                for i = step, #nav - 1, step do
                    table.insert(pts, ground_pos(nav[i].x, nav[i].y, nav[i].z))
                end
            end
        end
        if #pts == 0 then
            table.insert(pts, ground_pos(p1.x + (p2.x - p1.x) * 0.35, p1.y + (p2.y - p1.y) * 0.35, p1.z + (p2.z - p1.z) * 0.35))
            table.insert(pts, ground_pos(p1.x + (p2.x - p1.x) * 0.70, p1.y + (p2.y - p1.y) * 0.70, p1.z + (p2.z - p1.z) * 0.70))
        end
    end
    table.insert(pts, ground_pos(p2.x, p2.y, p2.z))
    return pts
end

-- === ENGINE ACTOR SPAWNING & LOOTABLE CORPSE PRESERVATION ===

local function preserve_corpse(soldier, pos)
    if not soldier or not soldier.handle then return end
    table.insert(S.corpses, { handle = soldier.handle, pos = pos or S.player_pos })
    soldier.handle = nil
    while #S.corpses > WarfareData.MAX_CORPSES do
        local oldest = table.remove(S.corpses, 1)
        if oldest and oldest.handle then
            pcall(mod_scope.release_handle, oldest.handle)
        end
    end
end

-- Dematerializes ONLY spawned engine handles; NEVER deletes unmaterialized living soldiers!
local function release_roster_handles(roster, keep_dead_corpses)
    if not roster then return end
    for _, s in ipairs(roster) do
        if s.ref then
            local ok_d, d = pcall(actors.is_dead, s.ref)
            if ok_d and d then s.alive = false end
            S.actor_to_unit[s.ref] = nil
        end
        if s.order_handle then
            pcall(mod_scope.release_handle, s.order_handle)
            s.order_handle = nil
        end
        if s.handle then
            if (not s.alive) and keep_dead_corpses then
                preserve_corpse(s, s.ref and safe_get_pos(s.ref) or S.player_pos)
            else
                pcall(mod_scope.release_handle, s.handle)
                s.handle = nil
            end
        end
        s.ref = nil
        s.target_ref = nil
        s.last_pos = nil
        s.stuck_secs = 0.0
    end
end

local function spawn_soldier_actor(soldier, faction_id, pos, squad_key, zone_key, is_escort)
    if not soldier or not soldier.alive or soldier.ref then
        return false
    end
    local res, err = content.spawn_world_ref({
        base = soldier.base_form,
        position = pos,
        rotation = { x = 0.0, y = 0.0, z = rand_float() * 6.283 },
        scale = 1.0,
    })
    if not res or not res.ref_id then
        log.warn("mojave-warfare: spawn_world_ref failed for " .. tostring(soldier.name) .. ": " .. tostring(err and err.message))
        return false
    end
    local ref = res.ref_id
    soldier.ref = ref
    soldier.handle = res.handle
    soldier.last_pos = pos
    soldier.stuck_secs = 0.0

    if soldier.role == "combat" then
        -- CRITICAL: Allied faction soldiers & escorts MUST use Aggression = 0 (Unaggressive) so vanilla FNV
        -- faction hostility (BoS patrols, Legion, Enclave, Fiends, Powder, Khans) NEVER auto-aggros on the player!
        -- Our A-Life combat AI still orders them to attack hostile squads/mutants via ai.order_attack().
        local is_ally = is_escort or (S.player_faction ~= "none" and faction_id == S.player_faction)
        local agg = is_ally and 0 or ((faction_id == "fiends" or faction_id == "wildlife") and 2 or 1)
        pcall(ai.set_aggression, { name = "wf_" .. tostring(ref), priority = 30 }, ref, agg)
        pcall(ai.set_confidence, { name = "wf_c_" .. tostring(ref), priority = 20 }, ref, 3)
    else
        -- Merchants & Pack Brahmin are non-combatants!
        pcall(ai.set_aggression, { name = "wf_" .. tostring(ref), priority = 20 }, ref, 0)
        pcall(ai.set_confidence, { name = "wf_c_" .. tostring(ref), priority = 20 }, ref, 1)
    end

    S.actor_to_unit[ref] = {
        soldier = soldier,
        squad_key = squad_key,
        zone_key = zone_key,
        faction = faction_id,
        is_escort = is_escort == true,
    }
    return true
end

local function issue_order(soldier, kind, a, b, c)
    if not soldier or not soldier.ref then return false end
    if soldier.order_handle then
        pcall(mod_scope.release_handle, soldier.order_handle)
        soldier.order_handle = nil
    end
    local h = nil
    if kind == "move" then
        h = ai.order_move_to(soldier.ref, a, b or "jog")
    elseif kind == "attack" then
        h = ai.order_attack(soldier.ref, a)
    elseif kind == "follow" then
        h = ai.order_follow(soldier.ref, a, b or 180.0)
    elseif kind == "guard" then
        h = ai.order_guard(soldier.ref, a, b or 650.0)
    elseif kind == "patrol" then
        h = ai.order_patrol(soldier.ref, a, true, b or "walk", c or 3.0)
    elseif kind == "sandbox" then
        h = ai.order_sandbox(soldier.ref, a, b or 280.0)
    end
    if h then
        soldier.order_handle = h
        return true
    end
    return false
end

-- === ONLINE MATERIALIZATION / DEMATERIALIZATION (LOSSLESS POPULATION!) ===

function WarfareSim.materialize_squad(sq, pos)
    if sq.online then return end
    local alive_total = count_alive_roster(sq.roster, nil)
    if alive_total <= 0 then return end

    local budget = WarfareData.MAX_ONLINE_NPCS - count_online_npcs()
    if budget <= 0 then return end

    sq.online = true
    sq.online_age = 0.0
    local dst_zone = S.zones[sq.target_zone]
    local wp = (sq.route and sq.route[sq.wp_idx or 1]) or (dst_zone and ground_pos(dst_zone.pos.x, dst_zone.pos.y, dst_zone.pos.z)) or pos
    local move_spd = (sq.mission == "assault" or sq.ai_state == "retreat") and "run" or ((sq.sim_kind == "caravan") and "walk" or "jog")

    local spawned = 0
    local lead_ref = nil

    for idx, s in ipairs(sq.roster) do
        if spawned >= budget then break end
        if s.alive then
            local ang = (idx / math.max(#sq.roster, 1)) * 6.28318
            local rad = (s.role == "merchant") and 0.0 or ((s.role == "brahmin") and 140.0 or (120.0 + idx * 25.0))
            local sp = ground_pos(pos.x + math.cos(ang) * rad, pos.y + math.sin(ang) * rad, pos.z)
            if spawn_soldier_actor(s, sq.faction, sp, sq.key, nil, false) then
                spawned += 1
                if sq.sim_kind == "caravan" and s.role == "merchant" then
                    lead_ref = s.ref
                    issue_order(s, "move", wp, "walk")
                elseif sq.sim_kind == "caravan" and lead_ref then
                    issue_order(s, "follow", lead_ref, (s.role == "brahmin") and 160.0 or 220.0)
                else
                    issue_order(s, "move", wp, move_spd)
                end
            end
        end
    end

    if spawned == 0 then
        sq.online = false
        return
    end
    log.info(string.format(
        "mojave-warfare: materialized %s [%s %d/%d alive] (%s -> %s)",
        sq.label, WarfareData.faction_short(sq.faction), spawned, alive_total, sq.origin_zone, sq.target_zone
    ))
end

function WarfareSim.dematerialize_squad(sq, pos)
    if not sq.online then return end
    local last_pos = pos
    for _, s in ipairs(sq.roster) do
        if s.ref then
            local ok_d, d = pcall(actors.is_dead, s.ref)
            if ok_d and d then
                s.alive = false
            else
                local p = safe_get_pos(s.ref)
                if p then last_pos = p end
            end
        end
    end
    release_roster_handles(sq.roster, true)
    sq.online = false
    sq.online_age = 0.0
    sq.demat_cooldown = 4.0
    if last_pos then sq.pos = last_pos end

    -- Update conserved combat strength from ACTUAL living roster (including unmaterialized reserves!)
    sq.strength = count_alive_roster(sq.roster, "combat")
    local any_alive = count_alive_roster(sq.roster, nil)

    if sq.strength <= 0 or any_alive <= 0 then
        if sq.sim_kind == "caravan" and sq.last_attacker_faction and S.factions[sq.last_attacker_faction] then
            S.caravans_raided += 1
            S.factions[sq.last_attacker_faction].manpower += (sq.cargo_mp or WarfareData.CARAVAN_REWARD)
            WarfareSim.push_radio(
                string.format("[%s] Raided %s! +%d MP looted!", WarfareData.faction_short(sq.last_attacker_faction), sq.label, sq.cargo_mp or WarfareData.CARAVAN_REWARD),
                sq.last_attacker_faction
            )
        end
        WarfareSim.destroy_squad(sq.key, "wiped out in combat")
    end
end

function WarfareSim.destroy_squad(agent_key, reason)
    local sq = S.squads[agent_key]
    if not sq then return end
    if sq.online then
        release_roster_handles(sq.roster, true)
        sq.online = false
    end
    S.squads[agent_key] = nil
    if reason then
        log.info("mojave-warfare: disbanded " .. sq.label .. " (" .. reason .. ")")
    end
end

-- === SQUAD, CARAVAN & WILDLIFE DISPATCH ===

function WarfareSim.dispatch_squad(faction_id, origin_key, target_key, mission, strength_override)
    if count_squads() >= WarfareData.MAX_SIM_SQUADS then return nil end
    local f = WarfareData.FACTIONS[faction_id]
    local orig = S.zones[origin_key]
    local dst = S.zones[target_key]
    if not f or not orig or not dst then return nil end

    local seq = S.next_squad_seq
    S.next_squad_seq += 1
    local key = string.format("wf_%s_%d", faction_id, seq)
    local label = string.format("%s %s #%d", f.short, f.squad_names[rand_int(1, #f.squad_names)], seq)
    local count = strength_override or rand_int(3, 4)
    local roster = {}
    for i = 1, count do
        table.insert(roster, create_soldier(faction_id, "combat", i == 1, nil, nil))
    end

    local start_pos = ground_pos(orig.pos.x + rand_int(-250, 250), orig.pos.y + rand_int(-250, 250), orig.pos.z)
    local sq = {
        key = key,
        label = label,
        faction = faction_id,
        sim_kind = "squad",
        mission = mission,
        ai_state = "travel",
        origin_zone = origin_key,
        target_zone = target_key,
        strength = count,
        max_strength = count,
        roster = roster,
        veterancy = 1.0 + rand_float() * 0.30,
        speed = f.squad_speed,
        pos = start_pos,
        route = build_route(start_pos, dst.pos, origin_key, target_key),
        wp_idx = 1,
        online = false,
    }
    S.squads[key] = sq
    if mission == "assault" then
        WarfareSim.push_radio(string.format("[%s] %s marching %s -> %s", f.short, label, orig.name, dst.name), faction_id)
    end
    return sq
end

function WarfareSim.dispatch_caravan(faction_id, origin_key, target_key)
    if count_squads() >= WarfareData.MAX_SIM_SQUADS then return nil end
    local f = WarfareData.FACTIONS[faction_id]
    local orig = S.zones[origin_key]
    local dst = S.zones[target_key]
    if not f or not orig or not dst then return nil end

    local seq = S.next_squad_seq
    S.next_squad_seq += 1
    local key = string.format("wf_car_%s_%d", faction_id, seq)
    local label = string.format("%s Pack Brahmin Caravan #%d", f.short, seq)

    -- Conserved caravan manifest: 1 merchant (civilian), 1 Pack Brahmin (animal), 2 armed guards (combat)
    local roster = {
        create_soldier(faction_id, "merchant", false, nil, nil),
        create_soldier(faction_id, "brahmin", false, nil, nil),
        create_soldier(faction_id, "combat", true, nil, nil),
        create_soldier(faction_id, "combat", false, nil, nil),
    }

    local start_pos = ground_pos(orig.pos.x + rand_int(-200, 200), orig.pos.y + rand_int(-200, 200), orig.pos.z)
    local sq = {
        key = key,
        label = label,
        faction = faction_id,
        sim_kind = "caravan",
        mission = "caravan",
        ai_state = "travel",
        cargo_mp = WarfareData.CARAVAN_REWARD,
        origin_zone = origin_key,
        target_zone = target_key,
        strength = 2,
        max_strength = 2,
        roster = roster,
        veterancy = 1.0,
        speed = math.max(85.0, f.squad_speed * 0.72),
        pos = start_pos,
        route = build_route(start_pos, dst.pos, origin_key, target_key),
        wp_idx = 1,
        online = false,
    }
    S.squads[key] = sq
    WarfareSim.push_radio(string.format("[%s] %s departed %s -> %s", f.short, label, orig.name, dst.name), faction_id)
    return sq
end

function WarfareSim.dispatch_wildlife_pack(pack_index)
    if not S.wildlife_enabled or count_squads() >= WarfareData.MAX_SIM_SQUADS then return nil end
    local pack = WarfareData.WILDLIFE_PACKS[pack_index or rand_int(1, #WarfareData.WILDLIFE_PACKS)]
    if not pack or #pack.zones < 2 then return nil end

    local orig_key = pack.zones[rand_int(1, #pack.zones)]
    local dst_key = pack.zones[rand_int(1, #pack.zones)]
    if dst_key == orig_key then dst_key = pack.zones[(rand_int(1, #pack.zones) % #pack.zones) + 1] end
    local orig, dst = S.zones[orig_key], S.zones[dst_key]
    if not orig or not dst then return nil end

    local seq = S.next_squad_seq
    S.next_squad_seq += 1
    local key = string.format("wf_wild_%s_%d", pack.id, seq)
    local count = rand_int(pack.size_min, pack.size_max)
    local roster = {}
    for i = 1, count do
        table.insert(roster, create_soldier("wildlife", "combat", false, pack, nil))
    end

    local start_pos = ground_pos(orig.pos.x + rand_int(-600, 600), orig.pos.y + rand_int(-600, 600), orig.pos.z)
    local sq = {
        key = key,
        label = string.format("%s #%d", pack.label, seq),
        faction = "wildlife",
        sim_kind = "creature",
        mission = "roam",
        ai_state = "travel",
        wildlife_pack = pack,
        wildlife_pack_id = pack.id,
        origin_zone = orig_key,
        target_zone = dst_key,
        strength = count,
        max_strength = count,
        roster = roster,
        veterancy = 1.0,
        speed = pack.speed,
        pos = start_pos,
        route = build_route(start_pos, dst.pos, orig_key, dst_key),
        wp_idx = 1,
        online = false,
    }
    S.squads[key] = sq
    return sq
end

-- === SMART-TERRAIN ZONE GARRISON MATERIALIZATION (CONSERVED!) ===

local function sync_zone_garrison_online(z, should_be_online)
    if should_be_online and not z.garrison_online and z.owner ~= "neutral" then
        local alive_g = count_alive_roster(z.garrison_roster, "combat")
        if alive_g <= 0 then return end
        local budget = WarfareData.MAX_ONLINE_NPCS - count_online_npcs()
        if budget <= 0 then return end

        z.garrison_online = true
        z.online_props = z.online_props or {}

        -- Physical Smart-Terrain Base Props: lit Campfire + Sandbag Barricades + Faction Beacon Light
        local camp_pos = ground_pos(z.pos.x + 180.0, z.pos.y + 120.0, z.pos.z)
        local cf = content.spawn_world_ref({ base = WarfareData.PROP_CAMPFIRE, position = camp_pos, rotation = { x = 0, y = 0, z = 0 }, scale = 1.0 })
        if cf and cf.handle then table.insert(z.online_props, cf.handle) end
        local sb1 = content.spawn_world_ref({ base = WarfareData.PROP_SANDBAG, position = ground_pos(z.pos.x + 420.0, z.pos.y, z.pos.z), rotation = { x = 0, y = 0, z = 1.57 }, scale = 1.0 })
        if sb1 and sb1.handle then table.insert(z.online_props, sb1.handle) end
        local sb2 = content.spawn_world_ref({ base = WarfareData.PROP_SANDBAG, position = ground_pos(z.pos.x - 420.0, z.pos.y, z.pos.z), rotation = { x = 0, y = 0, z = 1.57 }, scale = 1.0 })
        if sb2 and sb2.handle then table.insert(z.online_props, sb2.handle) end
        if vfx then
            local fc = WarfareData.faction_color(z.owner)
            local bl = vfx.spawn_dynamic_light({
                position = { x = camp_pos.x, y = camp_pos.y, z = camp_pos.z + 110.0 },
                color = { r = fc.r, g = fc.g, b = fc.b },
                intensity = 3.2,
                radius = 750.0,
                flicker_amplitude = 0.18,
                flicker_hz = 5.0,
            })
            if bl then table.insert(z.online_props, bl) end
        end

        local cap = math.min(4, budget)
        local spawned = 0
        for idx, s in ipairs(z.garrison_roster) do
            if spawned >= cap then break end
            if s.alive then
                local ang = (idx / math.max(#z.garrison_roster, 1)) * 6.28318
                local rad = 280.0 + (idx * 75.0)
                local sp = ground_pos(z.pos.x + math.cos(ang) * rad, z.pos.y + math.sin(ang) * rad, z.pos.z)
                if spawn_soldier_actor(s, z.owner, sp, nil, z.key, false) then
                    spawned += 1
                    if idx == 1 then
                        s.job = "PATROL"
                        local r = math.min(z.radius * 0.45, 780.0)
                        issue_order(s, "patrol", {
                            ground_pos(z.pos.x + r, z.pos.y, z.pos.z),
                            ground_pos(z.pos.x, z.pos.y + r, z.pos.z),
                            ground_pos(z.pos.x - r, z.pos.y, z.pos.z),
                            ground_pos(z.pos.x, z.pos.y - r, z.pos.z),
                        }, "walk", 3.0)
                    elseif idx == 3 then
                        s.job = "CAMP"
                        issue_order(s, "sandbox", camp_pos, 260.0)
                    else
                        s.job = "SENTRY"
                        issue_order(s, "guard", sp, math.min(z.radius * 0.5, 900.0))
                    end
                end
            end
        end
        if spawned == 0 then
            z.garrison_online = false
        else
            -- Faction beacon light above captured outpost so ownership is visible from afar!
            if vfx and z.owner ~= "neutral" then
                local fcol = WarfareData.faction_color(z.owner)
                local beacon = vfx.spawn_dynamic_light({
                    position = { x = z.pos.x, y = z.pos.y, z = z.pos.z + 320.0 },
                    color = { r = fcol.r, g = fcol.g, b = fcol.b },
                    intensity = 4.2,
                    radius = 1100.0,
                    flicker_amplitude = 0.18,
                    flicker_hz = 2.0,
                })
                if beacon then table.insert(z.online_props, beacon) end
            end
        end
    elseif not should_be_online and z.garrison_online then
        -- LOSSLESS dematerialization: unmaterialized reserves stay alive!
        release_roster_handles(z.garrison_roster, true)
        if z.online_props then
            for _, ph in ipairs(z.online_props) do pcall(mod_scope.release_handle, ph) end
            z.online_props = {}
        end
        z.garrison_online = false
        z.garrison = count_alive_roster(z.garrison_roster, "combat")
    end
end

-- === ZONE OWNERSHIP FLIP & CONTRACT CHECK ===

local function populate_zone_roster(z, faction_id, count)
    z.garrison_roster = {}
    if faction_id == "neutral" or count <= 0 then
        z.garrison = 0
        return
    end
    for i = 1, count do
        table.insert(z.garrison_roster, create_soldier(faction_id, "combat", i == 1, nil, "SENTRY"))
    end
    z.garrison = count
end

function WarfareSim.capture_zone(z, new_owner, by_label)
    local old_owner = z.owner
    if old_owner == new_owner or new_owner == "wildlife" then return end
    if z.garrison_online then
        sync_zone_garrison_online(z, false)
    end

    z.owner = new_owner
    populate_zone_roster(z, new_owner, math.min(z.max_garrison, 3))
    z.capture_progress = 0.0
    z.capture_faction = nil
    z.contested = false

    if S.factions[new_owner] then S.factions[new_owner].captures += 1 end
    if old_owner ~= "neutral" and S.factions[old_owner] then S.factions[old_owner].losses += 1 end
    recompute_zone_counts()
    sync_zone_marker(z)

    local msg = string.format("[%s] %s captured %s (from %s)!", WarfareData.faction_short(new_owner), by_label or WarfareData.faction_short(new_owner), z.name, WarfareData.faction_short(old_owner))
    WarfareSim.push_radio(msg, new_owner)
    pcall(ui.show_message, msg)

    -- Post-battle capture flare & smoke plume visible across the wasteland when player is nearby!
    if vfx and dist2d(S.player_pos, z.pos) <= 9000.0 then
        local fc = WarfareData.faction_color(new_owner)
        add_temp_vfx(vfx.spawn_particle_emitter({
            position = ground_pos(z.pos.x, z.pos.y, z.pos.z),
            velocity = { x = 0, y = 0, z = 140 }, spread_angle = 0.32, rate = 12, lifetime = 4.2,
            size_start = 24, size_end = 115,
            color_start = { r = fc.r, g = fc.g, b = fc.b },
            color_end = { r = 0.25, g = 0.24, b = 0.22 },
            alpha = 0.80, gravity = -6,
        }), 35.0)
    end

    if new_owner == S.player_faction and dist2d(S.player_pos, z.pos) <= 4500.0 then
        WarfareSim.add_player_rep(60, "capturing " .. z.name)
    end

    if S.active_contract and not S.active_contract.completed and S.active_contract.target_zone == z.key and new_owner == S.active_contract.faction then
        S.active_contract.completed = true
        pcall(inventory.add, WarfareData.PLAYER_REF, 0x0000000F, S.active_contract.reward_caps, false)
        if S.factions[new_owner] then S.factions[new_owner].manpower += S.active_contract.reward_mp end
        local cmsg = string.format("CONTRACT COMPLETE: %s secured! (+%d Caps, +%d MP)", z.name, S.active_contract.reward_caps, S.active_contract.reward_mp)
        WarfareSim.push_radio(cmsg, new_owner)
        pcall(ui.show_message, cmsg)
    end
end

-- === UNIFIED ONLINE / OFFLINE ARRIVAL & CLASH RESOLUTION ===

local function unit_power(sq)
    local c_alive = count_alive_roster(sq.roster, "combat")
    if sq.faction == "wildlife" and sq.wildlife_pack then
        return c_alive * sq.wildlife_pack.power
    end
    local f = WarfareData.FACTIONS[sq.faction]
    return c_alive * sq.veterancy * (f and f.power or 1.0)
end

local function kill_n_combatants(roster, n)
    local killed = 0
    for _, s in ipairs(roster) do
        if killed >= n then break end
        if s.alive and s.role == "combat" then
            s.alive = false
            killed += 1
        end
    end
    return killed
end

local function reroute_squad(sq, from_key, to_key)
    sq.origin_zone = from_key
    sq.target_zone = to_key
    local dst = S.zones[to_key]
    if dst then
        sq.route = build_route(sq.pos, dst.pos, from_key, to_key)
        sq.wp_idx = 1
    end
end

local function resolve_zone_arrival(sq, z)
    -- 1. Wildlife packs roam between hunting grounds
    if sq.faction == "wildlife" then
        if not sq.online and z.owner ~= "neutral" and z.garrison > 1 and rand_float() < 0.30 then
            kill_n_combatants(z.garrison_roster, 1)
            z.garrison = count_alive_roster(z.garrison_roster, "combat")
            WarfareSim.push_radio(
                string.format("[MUTANTS] %s prowled near %s — %s garrison took casualties!", sq.label, z.name, WarfareData.faction_short(z.owner)),
                "wildlife"
            )
        end
        local pack = sq.wildlife_pack
        local next_k = (pack and pack.zones[rand_int(1, #pack.zones)]) or sq.origin_zone
        if next_k == z.key and #z.neighbors > 0 then next_k = z.neighbors[rand_int(1, #z.neighbors)] end
        reroute_squad(sq, z.key, next_k)
        return
    end

    -- 2. UNIFIED Supply Caravan delivery (identical whether witnessed online or simulated offline!)
    if sq.sim_kind == "caravan" then
        if sq.faction == z.owner then
            local reward = sq.cargo_mp or WarfareData.CARAVAN_REWARD
            if S.factions[sq.faction] then S.factions[sq.faction].manpower += reward end
            if z.garrison < z.max_garrison then
                table.insert(z.garrison_roster, create_soldier(z.owner, "combat", false, nil, "SENTRY"))
                z.garrison = count_alive_roster(z.garrison_roster, "combat")
            end
            S.caravans_delivered += 1
            WarfareSim.push_radio(
                string.format("[%s] %s delivered supplies to %s (+%d MP)!", WarfareData.faction_short(sq.faction), sq.label, z.name, reward),
                sq.faction
            )
            -- Player Caravan Escort Bonus if Courier escorted an allied caravan to its destination!
            if (sq.faction == S.player_faction or S.player_faction == "none") and dist2d(S.player_pos, z.pos) <= 2800.0 then
                pcall(inventory.add, WarfareData.PLAYER_REF, 0x0000000F, 450, false) -- 450 Caps
                pcall(inventory.add, WarfareData.PLAYER_REF, 0x00015169, 3, false)   -- 3 Stimpaks
                WarfareSim.add_player_rep(40, "escorting " .. sq.label)
                pcall(ui.show_message, "CARAVAN ESCORT BONUS: +450 Caps, +3 Stimpaks!")
            end
            -- Pick next friendly trade leg instead of deleting if friendly neighbor exists
            local next_k = nil
            for _, nk in ipairs(z.neighbors) do
                if nk ~= sq.origin_zone and S.zones[nk] and S.zones[nk].owner == sq.faction then
                    next_k = nk; break
                end
            end
            if next_k then
                sq.cargo_mp = WarfareData.CARAVAN_REWARD
                reroute_squad(sq, z.key, next_k)
            else
                WarfareSim.destroy_squad(sq.key, "caravan completed route")
            end
        else
            local hq = WarfareData.FACTIONS[sq.faction] and WarfareData.FACTIONS[sq.faction].hq
            if hq and hq ~= z.key and S.zones[hq] and S.zones[hq].owner == sq.faction then
                reroute_squad(sq, z.key, hq)
            else
                WarfareSim.destroy_squad(sq.key, "caravan turned back")
            end
        end
        return
    end

    -- 3. Friendly zone arrival: return from retreat, reinforce, or continue patrol
    if sq.faction == z.owner then
        if sq.ai_state == "retreat" then
            sq.ai_state = "travel"
        end
        local need = z.max_garrison - z.garrison
        if need > 0 and (sq.mission == "reinforce" or sq.strength <= need) then
            for _, s in ipairs(sq.roster) do
                if need <= 0 then break end
                if s.alive and s.role == "combat" then
                    if sq.online then release_roster_handles({ s }, false) end
                    table.insert(z.garrison_roster, s)
                    s.alive = false -- moved out of squad roster
                    need -= 1
                end
            end
            z.garrison = count_alive_roster(z.garrison_roster, "combat")
            sq.strength = count_alive_roster(sq.roster, "combat")
            if sq.strength <= 0 then
                WarfareSim.destroy_squad(sq.key, "reinforced " .. z.name)
                return
            end
        end
        local next_k = (#z.neighbors > 0) and z.neighbors[rand_int(1, #z.neighbors)] or sq.origin_zone
        reroute_squad(sq, z.key, next_k)
        return
    end

    -- 4. Neutral or undefended zone capture
    if z.owner == "neutral" or z.garrison <= 0 then
        WarfareSim.capture_zone(z, sq.faction, sq.label)
        if not sq.online then
            WarfareSim.destroy_squad(sq.key, "garrisoned " .. z.name)
        else
            local next_k = (#z.neighbors > 0) and z.neighbors[rand_int(1, #z.neighbors)] or sq.origin_zone
            reroute_squad(sq, z.key, next_k)
        end
        return
    end

    -- 5. Non-hostile transit
    if not WarfareData.are_hostile(sq.faction, z.owner) then
        reroute_squad(sq, z.key, sq.origin_zone)
        return
    end

    -- 6. Hostile assault: if online (player near), real-time firefight + capture decides!
    if sq.online or dist2d(S.player_pos, z.pos) <= WarfareData.STREAM_IN_RADIUS then
        if not z.contested then
            z.contested = true
            sync_zone_marker(z)
        end
        return
    end

    -- Offline battle resolution
    local atk_power = unit_power(sq) * (0.85 + rand_float() * 0.35)
    local def_f = WarfareData.FACTIONS[z.owner]
    local def_power = z.garrison * (def_f and def_f.power or 1.0) * z.defense * (0.85 + rand_float() * 0.35)
    if atk_power > def_power then
        local losses = math.max(1, math.floor(sq.strength * (def_power / math.max(atk_power, 0.1)) * 0.65))
        if S.factions[sq.faction] then S.factions[sq.faction].kills += z.garrison end
        if S.factions[z.owner] then S.factions[z.owner].kills += losses end
        kill_n_combatants(sq.roster, losses)
        WarfareSim.capture_zone(z, sq.faction, sq.label)
        WarfareSim.destroy_squad(sq.key, "garrisoned " .. z.name)
    else
        local def_losses = math.max(1, math.floor(z.garrison * (atk_power / math.max(def_power, 0.1)) * 0.60))
        kill_n_combatants(z.garrison_roster, def_losses)
        z.garrison = count_alive_roster(z.garrison_roster, "combat")
        if S.factions[z.owner] then S.factions[z.owner].kills += sq.strength end
        if S.factions[sq.faction] then S.factions[sq.faction].kills += def_losses end
        WarfareSim.push_radio(
            string.format("[%s] %s garrison repelled %s assault!", WarfareData.faction_short(z.owner), z.name, WarfareData.faction_short(sq.faction)),
            z.owner
        )
        WarfareSim.destroy_squad(sq.key, "repelled at " .. z.name)
    end
end

-- Multi-tick offline road skirmishes (lasts 2-4 ticks so player sees flashing skirmish on PDA & can intercept!)
local function resolve_offline_squad_clash(sq_a, sq_b)
    if sq_a.ai_state ~= "skirmish" or sq_b.ai_state ~= "skirmish" then
        sq_a.ai_state = "skirmish"; sq_a.skirmish_with = sq_b.key
        sq_b.ai_state = "skirmish"; sq_b.skirmish_with = sq_a.key
        WarfareSim.push_radio(
            string.format("[SKIRMISH] %s engaged %s on the Mojave road!", sq_a.label, sq_b.label),
            sq_a.faction
        )
    end

    local pa = unit_power(sq_a) * (0.85 + rand_float() * 0.30)
    local pb = unit_power(sq_b) * (0.85 + rand_float() * 0.30)
    local loss_a = (pb >= pa) and math.min(sq_a.strength, math.max(1, math.floor(sq_a.strength * 0.45))) or (rand_float() < 0.45 and 1 or 0)
    local loss_b = (pa >= pb) and math.min(sq_b.strength, math.max(1, math.floor(sq_b.strength * 0.45))) or (rand_float() < 0.45 and 1 or 0)

    if loss_a > 0 then kill_n_combatants(sq_a.roster, loss_a) end
    if loss_b > 0 then kill_n_combatants(sq_b.roster, loss_b) end
    sq_a.strength = count_alive_roster(sq_a.roster, "combat")
    sq_b.strength = count_alive_roster(sq_b.roster, "combat")

    if S.factions[sq_a.faction] then S.factions[sq_a.faction].kills += loss_b end
    if S.factions[sq_b.faction] then S.factions[sq_b.faction].kills += loss_a end

    local function award(winner, loser)
        winner.ai_state = "travel"; winner.skirmish_with = nil
        if loser.sim_kind == "caravan" then
            S.caravans_raided += 1
            local loot = loser.cargo_mp or WarfareData.CARAVAN_REWARD
            if S.factions[winner.faction] then S.factions[winner.faction].manpower += loot end
            WarfareSim.push_radio(
                string.format("[%s] %s raided %s (+%d MP)!", WarfareData.faction_short(winner.faction), winner.label, loser.label, loot),
                winner.faction
            )
        else
            WarfareSim.push_radio(
                string.format("[%s] %s defeated %s after a road firefight!", WarfareData.faction_short(winner.faction), winner.label, loser.label),
                winner.faction
            )
        end
    end

    if sq_a.strength <= 0 and sq_b.strength > 0 then
        award(sq_b, sq_a)
        WarfareSim.destroy_squad(sq_a.key, "ambushed")
    elseif sq_b.strength <= 0 and sq_a.strength > 0 then
        award(sq_a, sq_b)
        WarfareSim.destroy_squad(sq_b.key, "ambushed")
    elseif sq_a.strength <= 0 and sq_b.strength <= 0 then
        WarfareSim.destroy_squad(sq_a.key, "mutual wipe")
        WarfareSim.destroy_squad(sq_b.key, "mutual wipe")
    end
end

-- Helper for Vertibird door-gunners to acquire nearest online hostile
function WarfareSim.find_hostile_near(faction_id, pos, max_dist)
    local best, best_d = nil, max_dist or 2600.0
    for _, u in ipairs(collect_online_combatants()) do
        if WarfareData.are_hostile(faction_id, u.faction) then
            local d = dist2d(pos, u.pos)
            if d < best_d then best_d = d; best = u end
        end
    end
    return best
end

-- === ONLINE PERCEPTION (LOS-CHECKED), REAL RETREAT & UNIFIED CAPTURE ===

local function collect_online_combatants()
    local list = {}
    for _, sq in pairs(S.squads) do
        if sq.online and sq.roster then
            for _, s in ipairs(sq.roster) do
                if s.alive and s.ref and s.role == "combat" then
                    local ok_d, d = pcall(actors.is_dead, s.ref)
                    if ok_d and d then
                        s.alive = false
                    else
                        local p = safe_get_pos(s.ref)
                        if p then table.insert(list, { soldier = s, faction = sq.faction, pos = p, squad = sq }) end
                    end
                end
            end
        end
    end
    for _, z in pairs(S.zones) do
        if z.garrison_online and z.garrison_roster then
            for _, s in ipairs(z.garrison_roster) do
                if s.alive and s.ref and s.role == "combat" then
                    local ok_d, d = pcall(actors.is_dead, s.ref)
                    if ok_d and d then
                        s.alive = false
                    else
                        local p = safe_get_pos(s.ref)
                        if p then table.insert(list, { soldier = s, faction = z.owner, pos = p, zone = z }) end
                    end
                end
            end
        end
    end
    for _, s in ipairs(S.escort_members) do
        if s.alive and s.ref then
            local ok_d, d = pcall(actors.is_dead, s.ref)
            if ok_d and d then
                s.alive = false
            else
                local p = safe_get_pos(s.ref)
                if p then table.insert(list, { soldier = s, faction = s.faction, pos = p, is_escort = true }) end
            end
        end
    end
    return list
end

local function trigger_squad_retreat(sq)
    sq.ai_state = "retreat"
    local hq_k = (WarfareData.FACTIONS[sq.faction] and WarfareData.FACTIONS[sq.faction].hq) or sq.origin_zone
    local rz = S.zones[hq_k] or S.zones[sq.origin_zone]
    if rz then
        reroute_squad(sq, sq.origin_zone, rz.key)
        local goal = (sq.route and sq.route[1]) or rz.pos
        -- CRITICAL FIX (Astra P0): explicitly clear target_ref + attack orders so retreat ACTUALLY runs!
        for _, s in ipairs(sq.roster) do
            if s.alive and s.ref then
                s.target_ref = nil
                pcall(ai.clear_orders, s.ref)
                issue_order(s, "move", goal, "run")
            end
        end
        WarfareSim.push_radio(
            string.format("[%s] %s broke contact and is retreating to %s!", WarfareData.faction_short(sq.faction), sq.label, rz.name),
            sq.faction
        )
    end
end

local function tick_online_combat(dt)
    local pp = safe_get_pos(WarfareData.PLAYER_REF)
    if pp then S.player_pos = pp end

    local best_z, best_d, active_z = nil, 1e12, nil
    for _, z in pairs(S.zones) do
        local d = dist2d(S.player_pos, z.pos)
        if d < best_d then best_d = d; best_z = z end
        if d <= z.radius then active_z = z end
        if d <= WarfareData.STREAM_IN_RADIUS then
            sync_zone_garrison_online(z, true)
        elseif d >= WarfareData.STREAM_OUT_RADIUS then
            sync_zone_garrison_online(z, false)
        end
    end
    S.nearest_zone_key = best_z and best_z.key or "goodsprings"
    S.nearest_zone_dist = best_d
    S.active_zone_key = active_z and active_z.key or nil

    -- Only combat-role units enter tactical combat (Merchants & Pack Brahmin NEVER attack!)
    local units = collect_online_combatants()
    local squad_threats = {}
    for _, sq in pairs(S.squads) do
        if sq.online then
            squad_threats[sq.key] = {
                enemies = 0,
                closest = nil,
                closest_d = 3400.0,
                friendly = count_alive_roster(sq.roster, "combat"),
            }
        end
    end

    local los_checks_left = 14 -- strict per-tick raycast budget to prevent fuel spikes
    for i = 1, #units do
        local a = units[i]
        local best_enemy, best_ed, enemies_near = nil, 3400.0, 0
        for j = 1, #units do
            if i ~= j then
                local b = units[j]
                if WarfareData.are_hostile(a.faction, b.faction) then
                    local d = dist2d(a.pos, b.pos)
                    if d < 3400.0 then
                        enemies_near += 1
                        if d < best_ed then
                            -- Verify real line of sight (no psychic fighting through walls!)
                            local can_see = true
                            if d > 550.0 and los_checks_left > 0 then
                                los_checks_left -= 1
                                can_see = has_line_of_sight(a.pos, b.pos)
                            end
                            if can_see then
                                best_ed = d
                                best_enemy = b
                            end
                        end
                    end
                end
            end
        end

        if a.squad and squad_threats[a.squad.key] then
            local st = squad_threats[a.squad.key]
            st.enemies = math.max(st.enemies, enemies_near)
            if best_enemy and best_ed < st.closest_d then
                st.closest_d = best_ed
                st.closest = best_enemy
            end
        end

        -- Engage only if NOT retreating and order succeeds!
        local retreating = (a.squad and a.squad.ai_state == "retreat")
        if best_enemy and not retreating and a.soldier.target_ref ~= best_enemy.soldier.ref then
            if issue_order(a.soldier, "attack", best_enemy.soldier.ref) then
                a.soldier.target_ref = best_enemy.soldier.ref
            end
        end
    end

    -- State transitions (including clean retreat -> travel exit!)
    for sk, st in pairs(squad_threats) do
        local sq = S.squads[sk]
        if sq and sq.online then
            sq.ai_state = sq.ai_state or "travel"
            if st.enemies > 0 then
                if sq.ai_state ~= "retreat" and ((st.friendly <= 1 and st.enemies >= 3) or (sq.sim_kind == "caravan" and st.enemies >= 3)) then
                    trigger_squad_retreat(sq)
                elseif sq.ai_state ~= "retreat" and sq.ai_state ~= "combat" then
                    sq.ai_state = "combat"
                    for _, s in ipairs(sq.roster) do
                        if s.alive and s.ref and s.role == "combat" and st.closest and not s.target_ref then
                            if issue_order(s, "attack", st.closest.soldier.ref) then
                                s.target_ref = st.closest.soldier.ref
                            end
                        end
                    end
                end
            else
                if sq.ai_state == "retreat" then
                    -- Safe! Cleanly exit retreat back to normal travel!
                    sq.ai_state = "travel"
                elseif sq.ai_state == "combat" then
                    sq.ai_state = "loot_rest"
                    sq.rest_timer = 7.0
                    for _, s in ipairs(sq.roster) do
                        if s.alive and s.ref then
                            s.target_ref = nil
                            if s.role == "combat" then issue_order(s, "sandbox", sq.pos, 260.0) end
                        end
                    end
                elseif sq.ai_state == "loot_rest" then
                    sq.rest_timer = (sq.rest_timer or 0.0) - dt
                    if sq.rest_timer <= 0.0 then
                        sq.ai_state = "travel"
                    end
                end
            end
        end
    end

    -- Unified live zone capture (only HOSTILE or neutral capture, only COMBAT roles count!)
    if active_z then
        local counts = {}
        for _, u in ipairs(units) do
            if u.faction ~= "wildlife" and dist2d(u.pos, active_z.pos) <= active_z.radius * 1.15 then
                counts[u.faction] = (counts[u.faction] or 0) + 1
            end
        end
        if S.player_faction ~= "none" then
            counts[S.player_faction] = (counts[S.player_faction] or 0) + 2
        end

        local top_f, top_n = nil, 0
        local def_n = counts[active_z.owner] or 0
        for fid, n in pairs(counts) do
            if fid ~= active_z.owner and (active_z.owner == "neutral" or WarfareData.are_hostile(fid, active_z.owner)) and n > top_n then
                top_n = n; top_f = fid
            end
        end

        local was_contested = active_z.contested
        if top_f and top_n > def_n then
            active_z.contested = true
            if active_z.capture_faction ~= top_f then
                active_z.capture_faction = top_f
                active_z.capture_progress = 0.0
            end
            active_z.capture_progress = math.min(1.0, active_z.capture_progress + 0.045 * (top_n - def_n) * dt)
            if active_z.capture_progress >= 1.0 then
                local by = (top_f == S.player_faction) and ("Courier & " .. WarfareData.faction_short(top_f)) or WarfareData.faction_short(top_f)
                WarfareSim.capture_zone(active_z, top_f, by)
            end
        else
            active_z.capture_progress = math.max(0.0, active_z.capture_progress - 0.03 * dt)
            if active_z.capture_progress <= 0.0 then
                active_z.contested = (top_n > 0 and def_n > 0)
                active_z.capture_faction = nil
            end
        end
        if was_contested ~= active_z.contested then sync_zone_marker(active_z) end
    end
end

-- === ONLINE NAVIGATION WITH STUCK DETECTION (NO BLIND ORDER CHURN!) ===

local function tick_online_navigation(dt)
    local keys = {}
    for k, sq in pairs(S.squads) do
        if sq.online then table.insert(keys, k) end
    end

    for _, k in ipairs(keys) do
        local sq = S.squads[k]
        if sq and sq.online and sq.ai_state ~= "combat" and sq.ai_state ~= "loot_rest" then
            local dst = S.zones[sq.target_zone]
            local route = sq.route
            local wp = route and route[sq.wp_idx or 1]
            local wp_changed = false

            if wp and dist2d(sq.pos, wp) <= 650.0 and sq.wp_idx < #route then
                sq.wp_idx += 1
                wp = route[sq.wp_idx]
                wp_changed = true
            end

            if dst and dist2d(sq.pos, dst.pos) <= 950.0 then
                resolve_zone_arrival(sq, dst)
                if not S.squads[k] then continue end
                wp = sq.route and sq.route[sq.wp_idx or 1]
                wp_changed = true
            end

            local goal = wp or (dst and ground_pos(dst.pos.x, dst.pos.y, dst.pos.z)) or sq.pos
            local move_spd = (sq.mission == "assault" or sq.ai_state == "retreat") and "run" or ((sq.sim_kind == "caravan") and "walk" or "jog")

            local lead_ref = nil
            if sq.sim_kind == "caravan" then
                for _, s in ipairs(sq.roster) do
                    if s.alive and s.ref and s.role == "merchant" then lead_ref = s.ref; break end
                end
            end

            for idx, s in ipairs(sq.roster) do
                if s.alive and s.ref then
                    -- Clear dead target refs
                    if s.target_ref then
                        local ok_d, d = pcall(actors.is_dead, s.target_ref)
                        if ok_d and d then s.target_ref = nil end
                    end

                    -- Stuck watchdog: only reissue order if waypoint changed, no order exists, or stuck > 8s!
                    local cur_p = safe_get_pos(s.ref)
                    if cur_p and s.last_pos then
                        if dist2d(cur_p, s.last_pos) < 55.0 then
                            s.stuck_secs = (s.stuck_secs or 0.0) + dt
                        else
                            s.stuck_secs = 0.0
                            s.last_pos = cur_p
                        end
                    end

                    if (not s.target_ref) and (wp_changed or (not s.order_handle) or (s.stuck_secs >= 8.0)) then
                        s.stuck_secs = 0.0
                        if sq.sim_kind == "caravan" and lead_ref and s.ref ~= lead_ref then
                            issue_order(s, "follow", lead_ref, (s.role == "brahmin") and 160.0 or 220.0)
                        else
                            local ang = (idx / math.max(#sq.roster, 1)) * 6.28318
                            local spread = (sq.sim_kind == "caravan") and 0.0 or 130.0
                            local dest = ground_pos(goal.x + math.cos(ang) * spread, goal.y + math.sin(ang) * spread, goal.z)
                            issue_order(s, "move", dest, move_spd)
                        end
                    end
                end
            end
        end
    end
end

-- === OFFLINE A-LIFE MOVEMENT & STREAMING ===

local function step_alife_movement(dt)
    local keys = {}
    for k in pairs(S.squads) do table.insert(keys, k) end

    for _, k in ipairs(keys) do
        local sq = S.squads[k]
        if sq then
            if sq.online then
                sq.online_age = (sq.online_age or 0.0) + dt
                local alive_spawned, pos_n, sx, sy, sz = 0, 0, 0.0, 0.0, 0.0
                for _, s in ipairs(sq.roster) do
                    if s.alive and s.ref then
                        local ok_d, d = pcall(actors.is_dead, s.ref)
                        if ok_d and d then
                            s.alive = false
                        else
                            alive_spawned += 1
                            local p = safe_get_pos(s.ref)
                            if p then sx += p.x; sy += p.y; sz += p.z; pos_n += 1 end
                        end
                    end
                end
                if pos_n > 0 then
                    sq.pos = { x = sx / pos_n, y = sy / pos_n, z = sz / pos_n }
                end
                if alive_spawned == 0 and sq.online_age >= 5.0 then
                    WarfareSim.dematerialize_squad(sq, sq.pos)
                elseif S.squads[k] and sq.online_age >= 3.0 and dist2d(S.player_pos, sq.pos) >= WarfareData.STREAM_OUT_RADIUS then
                    WarfareSim.dematerialize_squad(sq, sq.pos)
                end
            else
                if sq.demat_cooldown and sq.demat_cooldown > 0.0 then
                    sq.demat_cooldown = math.max(0.0, sq.demat_cooldown - dt)
                end
                -- Clear stale skirmish if opponent is gone or moved away
                if sq.ai_state == "skirmish" then
                    local opp = sq.skirmish_with and S.squads[sq.skirmish_with]
                    if not opp or opp.online then
                        sq.ai_state = "travel"; sq.skirmish_with = nil
                    end
                end
                -- Hold position when locked in an offline skirmish or player Hold order!
                if sq.ai_state ~= "skirmish" and sq.ai_state ~= "hold" then
                    local route = sq.route
                    local wp = route and route[sq.wp_idx or 1]
                    if wp then
                        local dx, dy = wp.x - sq.pos.x, wp.y - sq.pos.y
                        local d = math.sqrt(dx * dx + dy * dy)
                        local move_d = (sq.speed or 130.0) * 1.6 * dt * S.sim_tempo
                        if d <= move_d + 25.0 then
                            sq.pos = { x = wp.x, y = wp.y, z = wp.z }
                            if sq.wp_idx < #route then sq.wp_idx += 1 end
                        elseif d > 0.001 then
                            sq.pos = { x = sq.pos.x + (dx / d) * move_d, y = sq.pos.y + (dy / d) * move_d, z = wp.z }
                        end
                    end
                end

                if (not sq.demat_cooldown or sq.demat_cooldown <= 0.0) and dist2d(S.player_pos, sq.pos) <= WarfareData.STREAM_IN_RADIUS then
                    WarfareSim.materialize_squad(sq, sq.pos)
                else
                    local dst = S.zones[sq.target_zone]
                    if dst and dist2d(sq.pos, dst.pos) <= WarfareData.ZONE_ARRIVAL_DIST then
                        resolve_zone_arrival(sq, dst)
                    end
                end
            end
        end
    end
end

-- === FACTION DOCTRINES & CONSERVED STRATEGIC ECONOMY (ZERO FAKE LOCAL SPAWNER!) ===

local function recompute_supply_lines()
    for _, z in pairs(S.zones) do z.supplied = (z.owner == "neutral") end
    for _, fid in ipairs(WarfareData.FACTION_ORDER) do
        local hq_k = WarfareData.FACTIONS[fid] and WarfareData.FACTIONS[fid].hq
        local queue = {}
        if hq_k and S.zones[hq_k] and S.zones[hq_k].owner == fid then
            S.zones[hq_k].supplied = true; table.insert(queue, hq_k)
        end
        for rk in pairs(WarfareData.RESOURCE_ZONES) do
            if S.zones[rk] and S.zones[rk].owner == fid and not S.zones[rk].supplied then
                S.zones[rk].supplied = true; table.insert(queue, rk)
            end
        end
        local head = 1
        while head <= #queue do
            local cur = S.zones[queue[head]]; head += 1
            if cur then
                for _, nk in ipairs(cur.neighbors) do
                    local nz = S.zones[nk]
                    if nz and nz.owner == fid and not nz.supplied then
                        nz.supplied = true; table.insert(queue, nk)
                    end
                end
            end
        end
    end
end

local function pick_doctrine_order(fid)
    local candidates = {}
    for _, z in pairs(S.zones) do
        if z.owner == fid then
            for _, nk in ipairs(z.neighbors) do
                local nz = S.zones[nk]
                if nz then
                    if nz.owner == "neutral" then
                        local w = WarfareData.RESOURCE_ZONES[nz.key] and 7 or 4
                        table.insert(candidates, { from = z.key, to = nz.key, mission = "assault", weight = w })
                    elseif WarfareData.are_hostile(fid, nz.owner) then
                        local w = 3
                        -- Distinct faction operational doctrines!
                        if fid == "bos" and (nz.key == "helios_one" or nz.key == "repconn_hq" or nz.key == "el_dorado_substation") then w = 9
                        elseif fid == "legion" and (nz.key == "novac" or nz.key == "camp_forlorn_hope" or nz.key == "hoover_dam") then w = 7
                        elseif fid == "fiends" and (nz.key == "camp_mccarran" or nz.key == "sharecropper_farms") then w = 6
                        elseif fid == "powder" and (nz.key == "primm" or nz.key == "goodsprings" or nz.key == "sloan") then w = 6
                        elseif fid == "ncr" and WarfareData.RESOURCE_ZONES[nz.key] then w = 6
                        end
                        table.insert(candidates, { from = z.key, to = nz.key, mission = "assault", weight = w })
                    elseif nz.owner == fid and nz.garrison < nz.max_garrison then
                        local w = (fid == "ncr" or fid == "khans") and 4 or 2
                        table.insert(candidates, { from = z.key, to = nz.key, mission = "reinforce", weight = w })
                    elseif nz.owner == fid then
                        table.insert(candidates, { from = z.key, to = nz.key, mission = "patrol", weight = 1 })
                    end
                end
            end
        end
    end
    if #candidates == 0 then return nil end
    local tw = 0; for _, c in ipairs(candidates) do tw += c.weight end
    local roll, acc = rand_int(1, tw), 0
    for _, c in ipairs(candidates) do acc += c.weight; if roll <= acc then return c end end
    return candidates[1]
end

local function pick_caravan_route(fid)
    local owned = {}
    for _, z in pairs(S.zones) do if z.owner == fid then table.insert(owned, z) end end
    if #owned < 2 then return nil end
    local a = owned[rand_int(1, #owned)]
    local b = owned[rand_int(1, #owned)]
    if a.key == b.key then b = owned[(rand_int(1, #owned) % #owned) + 1] end
    if a.key == b.key then return nil end
    return a.key, b.key
end

function WarfareSim.strategic_tick()
    S.war_ticks += 1
    recompute_supply_lines()

    -- 1. Conserved economy: only supplied zones produce manpower; cut-off outposts starve!
    for _, z in pairs(S.zones) do
        if z.owner ~= "neutral" and S.factions[z.owner] then
            if z.supplied ~= false then
                local mult = WarfareData.RESOURCE_ZONES[z.key] and 1.5 or 1.0
                S.factions[z.owner].manpower += math.floor(z.income * mult)
                if z.kind == "hq" and z.garrison < z.max_garrison and (S.war_ticks % 2 == 0) then
                    table.insert(z.garrison_roster, create_soldier(z.owner, "combat", false, nil, "SENTRY"))
                    z.garrison = count_alive_roster(z.garrison_roster, "combat")
                end
            elseif z.garrison > 1 and (S.war_ticks % 3 == 0) then
                kill_n_combatants(z.garrison_roster, 1)
                z.garrison = count_alive_roster(z.garrison_roster, "combat")
                WarfareSim.push_radio(string.format("[%s] %s is CUT OFF — garrison starving!", WarfareData.faction_short(z.owner), z.name), z.owner)
            end
        end
    end

    -- 2. Faction commanders spend REAL manpower to dispatch patrols, assaults, and caravans
    for _, fid in ipairs(WarfareData.FACTION_ORDER) do
        local fs = S.factions[fid]
        local fd = WarfareData.FACTIONS[fid]
        if fs.zones_held > 0 then
            if fs.manpower >= fd.squad_cost and count_faction_squads(fid) < 4 then
                local order = pick_doctrine_order(fid)
                if order then
                    local sq = WarfareSim.dispatch_squad(fid, order.from, order.to, order.mission)
                    if sq then fs.manpower -= fd.squad_cost end
                end
            elseif fs.zones_held >= 2 and fs.manpower >= WarfareData.CARAVAN_COST and count_faction_caravans(fid) < 1 and rand_float() < 0.45 then
                local fk, tk = pick_caravan_route(fid)
                if fk and tk then
                    local car = WarfareSim.dispatch_caravan(fid, fk, tk)
                    if car then fs.manpower -= WarfareData.CARAVAN_COST end
                end
            end
        end
    end

    -- 3. Keep natural Mojave wildlife ecosystem populated
    if S.wildlife_enabled and count_wildlife_packs() < WarfareData.MAX_WILDLIFE_PACKS then
        WarfareSim.dispatch_wildlife_pack(nil)
    end

    -- 4. Offline squad clashes (bounded to max 2 resolutions per tick)
    local keys = {}
    for k, sq in pairs(S.squads) do if not sq.online then table.insert(keys, k) end end
    local clashes = 0
    for i = 1, #keys do
        if clashes >= 2 then break end
        local a = S.squads[keys[i]]
        if a and not a.online then
            for j = i + 1, #keys do
                local b = S.squads[keys[j]]
                if b and not b.online and WarfareData.are_hostile(a.faction, b.faction) and dist2d(a.pos, b.pos) <= WarfareData.ENGAGE_OFFLINE_DIST then
                    resolve_offline_squad_clash(a, b)
                    clashes += 1
                    break
                end
            end
        end
    end
end

-- === PLAYER COMMANDER SUPPORT (VALIDATED TRANSACTIONS — NO MP LEAKS!) ===

function WarfareSim.launch_vertibird(faction_id, lz_pos, target_zone_key, free_ai)
    local fid = faction_id
    if not fid or not WarfareData.VERTIBIRD_FACTIONS[fid] then
        fid = (S.player_faction ~= "none" and WarfareData.VERTIBIRD_FACTIONS[S.player_faction]) and S.player_faction or "ncr"
    end
    -- VALIDATE capacity BEFORE charging manpower!
    if WarfareVertibird.count() >= 2 then
        WarfareSim.push_radio("Airspace busy: maximum 2 Vertibirds already in flight.", fid)
        return false
    end
    if not free_ai then
        local fs = S.factions[fid]
        if not fs or fs.manpower < WarfareData.VERTIBIRD_COST then
            WarfareSim.push_radio(string.format("[%s] Need %d MP for Vertibird air-drop (have %d).", WarfareData.faction_short(fid), WarfareData.VERTIBIRD_COST, fs and fs.manpower or 0), fid)
            return false
        end
    end

    local pp = safe_get_pos(WarfareData.PLAYER_REF) or S.player_pos
    local lz = lz_pos and ground_pos(lz_pos.x, lz_pos.y, lz_pos.z)
        or ground_pos(pp.x + math.sin(safe_get_heading(WarfareData.PLAYER_REF)) * 1150.0, pp.y + math.cos(safe_get_heading(WarfareData.PLAYER_REF)) * 1150.0, pp.z)

    local ok = WarfareVertibird.launch(fid, lz, target_zone_key or S.active_zone_key or S.nearest_zone_key, function(dep_fid, drop_pos, dst_k)
        local orig_k = WarfareData.FACTIONS[dep_fid] and WarfareData.FACTIONS[dep_fid].hq or dst_k
        local sq = WarfareSim.dispatch_squad(dep_fid, orig_k, dst_k, "assault", 4)
        if sq then
            sq.veterancy = 1.35
            sq.label = WarfareData.faction_short(dep_fid) .. " Vertibird Shock Squad"
            sq.pos = drop_pos
            reroute_squad(sq, orig_k, dst_k)
            WarfareSim.materialize_squad(sq, drop_pos)
            local spawned_n = 0
            for _, s in ipairs(sq.roster) do if s.ref then spawned_n += 1 end end
            if spawned_n > 0 then
                WarfareSim.push_radio(string.format("[%s] Vertibird deployed %d shock troopers at LZ!", WarfareData.faction_short(dep_fid), spawned_n), dep_fid)
            else
                WarfareSim.push_radio(string.format("[%s] Vertibird touched down (shock squad queued in reserve — NPC cap reached).", WarfareData.faction_short(dep_fid)), dep_fid)
            end
        end
    end)

    if ok then
        if not free_ai then S.factions[fid].manpower -= WarfareData.VERTIBIRD_COST end
        local msg = string.format("[%s] VERTIBIRD INBOUND — look to the sky!", WarfareData.faction_short(fid))
        WarfareSim.push_radio(msg, fid)
        pcall(ui.show_message, msg)
    end
    return ok
end

function WarfareSim.call_reinforcements(mode)
    local fid = (S.player_faction ~= "none") and S.player_faction or "ncr"
    local fs = S.factions[fid]
    if not fs or fs.manpower < WarfareData.REINFORCE_COST then
        WarfareSim.push_radio(string.format("[%s] Need %d MP for reinforcements (have %d).", WarfareData.faction_short(fid), WarfareData.REINFORCE_COST, fs and fs.manpower or 0), fid)
        return false
    end

    local pp = safe_get_pos(WarfareData.PLAYER_REF) or S.player_pos
    S.player_pos = pp
    while #S.escort_members >= 4 do
        local old = table.remove(S.escort_members, 1)
        release_roster_handles({ old }, true)
    end

    local spawned = 0
    for i = 1, 3 do
        local ang = (i / 3.0) * 6.28318
        local sp = ground_pos(pp.x + math.cos(ang) * 260.0, pp.y + math.sin(ang) * 260.0, pp.z)
        local s = create_soldier(fid, "combat", i == 1, nil, "ESCORT")
        s.faction = fid
        if spawn_soldier_actor(s, fid, sp, nil, nil, true) then
            issue_order(s, "follow", WarfareData.PLAYER_REF, 220.0)
            table.insert(S.escort_members, s)
            spawned += 1
        end
    end

    if spawned > 0 then
        fs.manpower -= WarfareData.REINFORCE_COST
        if vfx then
            pcall(vfx.burst_particles, {
                position = ground_pos(pp.x + 180.0, pp.y + 180.0, pp.z),
                velocity = { x = 0, y = 0, z = 140 }, spread_angle = 0.35, lifetime = 3.0,
                size_start = 18, size_end = 64, color_start = { r = 0.25, g = 0.95, b = 0.42 },
                color_end = { r = 0.55, g = 0.75, b = 0.58 }, alpha = 0.85, gravity = -12, burst_count = 32,
            })
        end
        local msg = string.format("[%s] %d allied escort troopers deployed!", WarfareData.faction_short(fid), spawned)
        WarfareSim.push_radio(msg, fid)
        pcall(ui.show_message, msg)
        return true
    end
    return false
end

local function detonate_shell(impact_pos, caller_faction)
    if vfx then
        pcall(vfx.burst_particles, {
            position = impact_pos, velocity = { x = 0, y = 0, z = 260 }, spread_angle = 1.15, lifetime = 1.4,
            size_start = 42, size_end = 155, color_start = { r = 1, g = 0.65, b = 0.15 },
            color_end = { r = 0.25, g = 0.08, b = 0.04 }, alpha = 0.95, gravity = -90, burst_count = 50,
        })
        add_temp_vfx(vfx.spawn_dynamic_light({
            position = { x = impact_pos.x, y = impact_pos.y, z = impact_pos.z + 90 },
            color = { r = 1, g = 0.58, b = 0.14 }, intensity = 14, radius = 1800,
        }), 0.45)
    end
    if physics and physics.apply_radial_impulse then
        pcall(physics.apply_radial_impulse, impact_pos, 950.0, 480.0, "linear", 180.0, true)
    end
    if camera and camera.add_camera_trauma then
        local dp = dist2d(S.player_pos, impact_pos)
        if dp < 3500.0 then pcall(camera.add_camera_trauma, math.max(0.18, 0.85 * (1.0 - dp / 3500.0)), 0.55) end
    end
    for _, u in ipairs(collect_online_combatants()) do
        if WarfareData.are_hostile(caller_faction, u.faction) or u.faction == "wildlife" then
            local d = dist2d(u.pos, impact_pos)
            if d <= 780.0 then
                local ok, hp = pcall(actors.get_av, u.soldier.ref, "Health")
                if ok and hp then pcall(actors.set_av, u.soldier.ref, "Health", math.max(0.0, hp - 165.0 * (1.0 - d / 850.0))) end
            end
        end
    end
end

function WarfareSim.call_artillery_strike(target_pos)
    local fid = (S.player_faction ~= "none") and S.player_faction or "ncr"
    local fs = S.factions[fid]
    if not fs or fs.manpower < WarfareData.STRIKE_COST then
        WarfareSim.push_radio(string.format("[%s] Need %d MP for artillery strike (have %d).", WarfareData.faction_short(fid), WarfareData.STRIKE_COST, fs and fs.manpower or 0), fid)
        return false
    end
    fs.manpower -= WarfareData.STRIKE_COST

    local pp = safe_get_pos(WarfareData.PLAYER_REF) or S.player_pos
    local tgt = target_pos and ground_pos(target_pos.x, target_pos.y, target_pos.z)
        or ground_pos(pp.x + math.sin(safe_get_heading(WarfareData.PLAYER_REF)) * 900.0, pp.y + math.cos(safe_get_heading(WarfareData.PLAYER_REF)) * 900.0, pp.z)

    local fl, fs_em = nil, nil
    if vfx then
        fl = vfx.spawn_dynamic_light({ position = { x = tgt.x, y = tgt.y, z = tgt.z + 25 }, color = { r = 1, g = 0.16, b = 0.1 }, intensity = 6, radius = 900, flicker_amplitude = 0.35, flicker_hz = 12 })
        fs_em = vfx.spawn_particle_emitter({ position = tgt, velocity = { x = 0, y = 0, z = 155 }, spread_angle = 0.25, rate = 18, lifetime = 2.8, size_start = 16, size_end = 72, color_start = { r = 1, g = 0.18, b = 0.12 }, color_end = { r = 0.35, g = 0.14, b = 0.12 }, alpha = 0.88, gravity = -8 })
    end
    table.insert(S.strikes, { faction = fid, center = tgt, countdown = 3.5, shells_left = 5, shell_timer = 0.0, flare_light = fl, flare_smoke = fs_em })
    local msg = string.format("[%s] ARTILLERY FLARE POPPED — barrage in 3.5s!", WarfareData.faction_short(fid))
    WarfareSim.push_radio(msg, fid)
    pcall(ui.show_message, msg)
    return true
end

local function tick_strikes_and_vfx(dt)
    if WarfareVertibird and WarfareVertibird.tick then
        WarfareVertibird.tick(dt, S.player_pos)
    end
    for i = #S.temp_vfx, 1, -1 do
        local tv = S.temp_vfx[i]
        tv.ttl -= dt
        if tv.ttl <= 0.0 then pcall(mod_scope.release_handle, tv.handle); table.remove(S.temp_vfx, i) end
    end
    for i = #S.strikes, 1, -1 do
        local st = S.strikes[i]
        if st.countdown > 0.0 then
            st.countdown -= dt
        else
            st.shell_timer -= dt
            if st.shell_timer <= 0.0 and st.shells_left > 0 then
                st.shells_left -= 1; st.shell_timer = 0.65
                local ang, rad = rand_float() * 6.28318, rand_float() * 480.0
                detonate_shell(ground_pos(st.center.x + math.cos(ang) * rad, st.center.y + math.sin(ang) * rad, st.center.z), st.faction)
            end
            if st.shells_left <= 0 then
                if st.flare_light then pcall(mod_scope.release_handle, st.flare_light) end
                if st.flare_smoke then pcall(mod_scope.release_handle, st.flare_smoke) end
                table.remove(S.strikes, i)
            end
        end
    end
end

-- === EVENTS & COOPERATIVE SCHEDULER ===

function WarfareSim.on_actor_death(data)
    if not data or not data.actor then return end
    local info = S.actor_to_unit[data.actor]
    if not info then return end
    local s = info.soldier
    if s then s.alive = false end

    local killer_fid = nil
    if data.killer == WarfareData.PLAYER_REF then
        S.player_kills += 1
        killer_fid = (S.player_faction ~= "none") and S.player_faction or nil
        if killer_fid and S.factions[killer_fid] then S.factions[killer_fid].kills += 1 end
        if info.faction and (not killer_fid or WarfareData.are_hostile(killer_fid, info.faction)) then
            WarfareSim.add_player_rep(15, "eliminating hostile")
        end
    elseif data.killer and S.actor_to_unit[data.killer] then
        local ki = S.actor_to_unit[data.killer]
        killer_fid = ki.faction
        if ki.soldier then ki.soldier.kills += 1 end
        if S.factions[killer_fid] then S.factions[killer_fid].kills += 1 end
    end

    if info.squad_key and S.squads[info.squad_key] then
        local sq = S.squads[info.squad_key]
        if killer_fid then sq.last_attacker_faction = killer_fid end
        if s and s.role == "combat" then
            local nz = S.zones[S.active_zone_key or S.nearest_zone_key]
            WarfareSim.push_radio(
                string.format("[OBITUARY] %s (%s) KIA near %s.", s.name, WarfareData.faction_short(sq.faction), nz and nz.name or "the Mojave"),
                sq.faction
            )
            -- Player Caravan Ambush Loot Stash when wiping an enemy caravan's guards!
            if sq.sim_kind == "caravan" and data.killer == WarfareData.PLAYER_REF and count_alive_roster(sq.roster, "combat") == 0 and not sq.loot_awarded then
                sq.loot_awarded = true
                S.caravans_raided += 1
                pcall(inventory.add, WarfareData.PLAYER_REF, 0x0000000F, 650, false) -- 650 Caps
                pcall(inventory.add, WarfareData.PLAYER_REF, 0x00015169, 5, false)   -- 5 Stimpaks
                if killer_fid and S.factions[killer_fid] then S.factions[killer_fid].manpower += 25 end
                WarfareSim.add_player_rep(35, "raiding " .. sq.label)
                pcall(ui.show_message, "CARAVAN AMBUSHED: +650 Caps, +5 Stimpaks, +25 MP!")
            end
        end
    end
end

function WarfareSim.on_gunfire(pos)
    if not S.initialized then return end
    local sp = pos or S.player_pos
    -- Anti-air: player gunfire can damage & shoot down nearby hostile Vertibirds!
    if WarfareVertibird and WarfareVertibird.damage_near then
        WarfareVertibird.damage_near(sp, (S.player_faction ~= "none") and S.player_faction or nil, 35)
    end
    if S.gunfire_cooldown > 0.0 then return end
    S.gunfire_cooldown = 6.0
    for _, sq in pairs(S.squads) do
        if sq.online and sq.ai_state == "travel" and sq.sim_kind ~= "caravan" and dist2d(sq.pos, sp) <= 4200.0 then
            for _, s in ipairs(sq.roster) do
                if s.alive and s.ref and s.role == "combat" and not s.target_ref then
                    issue_order(s, "move", ground_pos(sp.x, sp.y, sp.z), "run")
                end
            end
        end
    end
end

function WarfareSim.consume_just_initialized()
    if S.just_initialized then
        S.just_initialized = false
        return true
    end
    return false
end

-- Cooperative round-robin tick: AT MOST ONE heavy subsystem runs per frame!
function WarfareSim.on_tick(dt)
    if not S.initialized then return end
    S.just_initialized = false
    local step = math.min(dt, 0.25)
    if S.gunfire_cooldown > 0.0 then S.gunfire_cooldown = math.max(0.0, S.gunfire_cooldown - step) end

    -- Always tick lightweight smooth 60-FPS Vertibirds & VFX timers
    tick_strikes_and_vfx(step)

    S.accum_move += step
    S.accum_combat += step
    S.accum_nav += step
    S.accum_strategic += step * S.sim_tempo
    S.accum_save += step

    S.sched_phase = (S.sched_phase + 1) % 6
    if S.sched_phase == 0 then
        if WarfareTopo and not WarfareTopo.RGBA and WarfareTopo.step_build then
            WarfareTopo.step_build()
        elseif S.pending_marker_idx <= #WarfareData.ZONES then
            local last = math.min(#WarfareData.ZONES, S.pending_marker_idx + 2)
            for i = S.pending_marker_idx, last do
                local z = S.zones[WarfareData.ZONES[i].key]
                if z then sync_zone_marker(z) end
            end
            S.pending_marker_idx = last + 1
        else
            -- Lazily refine restored squad routes (at most 2 squads per phase-0 cycle, zero startup/load spike!)
            local refined = 0
            for _, sq in pairs(S.squads) do
                if sq.route_pending then
                    sq.route_pending = nil
                    local dst = S.zones[sq.target_zone]
                    if dst then
                        sq.route = build_route(sq.pos, dst.pos, sq.origin_zone, sq.target_zone)
                        sq.wp_idx = 1
                    end
                    refined += 1
                    if refined >= 2 then break end
                end
            end
        end
    elseif S.sched_phase == 1 and S.accum_move >= 0.5 then
        local d = S.accum_move; S.accum_move = 0.0
        step_alife_movement(d)
    elseif S.sched_phase == 2 and S.accum_combat >= 1.4 then
        local d = S.accum_combat; S.accum_combat = 0.0
        tick_online_combat(d)
    elseif S.sched_phase == 3 and S.accum_nav >= 2.0 then
        local d = S.accum_nav; S.accum_nav = 0.0
        tick_online_navigation(d)
    elseif S.sched_phase == 4 and S.accum_strategic >= 15.0 then
        S.accum_strategic = 0.0
        WarfareSim.strategic_tick()
    elseif S.sched_phase == 5 and S.accum_save >= 45.0 then
        S.accum_save = 0.0
        WarfareSim.save_state()
    end
end

-- === PLAYER RANK, REPUTATION & DIRECT SQUAD COMMAND ===

local PLAYER_RANKS = {
    { min = 0,   title = "Recruit",    bonus = 0 },
    { min = 100, title = "Trooper",    bonus = 300 },
    { min = 260, title = "Sergeant",   bonus = 600 },
    { min = 500, title = "Lieutenant", bonus = 1000 },
    { min = 850, title = "Commander",  bonus = 2000 },
}

function WarfareSim.get_player_rank()
    local best = PLAYER_RANKS[1].title
    for _, r in ipairs(PLAYER_RANKS) do
        if (S.player_rep or 0) >= r.min then best = r.title end
    end
    return best
end

function WarfareSim.add_player_rep(amount, _reason)
    if S.player_faction == "none" or not amount or amount <= 0 then return end
    local old_rank = WarfareSim.get_player_rank()
    S.player_rep = (S.player_rep or 0) + amount
    local new_rank = WarfareSim.get_player_rank()
    if new_rank ~= old_rank then
        local bonus = 500
        for _, r in ipairs(PLAYER_RANKS) do if r.title == new_rank then bonus = r.bonus end end
        if bonus > 0 then pcall(inventory.add, WarfareData.PLAYER_REF, 0x0000000F, bonus, false) end
        local msg = string.format("[%s] PROMOTED to %s! (+%d Caps bonus)", WarfareData.faction_short(S.player_faction), new_rank, bonus)
        WarfareSim.push_radio(msg, S.player_faction)
        pcall(ui.show_message, msg)
    end
end

-- Direct PDA command for friendly A-Life squads: "redirect" | "hold" | "follow"
function WarfareSim.command_squad(squad_key, order_kind, target_zone_key)
    local sq = squad_key and S.squads[squad_key]
    if not sq then return false end
    local pf = (S.player_faction ~= "none") and S.player_faction or sq.faction
    if sq.faction ~= pf and S.player_faction ~= "none" then
        WarfareSim.push_radio("Cannot command hostile/foreign squad " .. sq.label .. ".", S.player_faction)
        return false
    end
    if order_kind == "hold" then
        sq.ai_state = "hold"
        sq.skirmish_with = nil
        if sq.online and sq.roster then
            for _, s in ipairs(sq.roster) do
                if s.alive and s.ref and s.role == "combat" then
                    s.target_ref = nil
                    issue_order(s, "guard", sq.pos, 350.0)
                end
            end
        end
        WarfareSim.push_radio(string.format("[%s] %s ordered to HOLD POSITION.", WarfareData.faction_short(sq.faction), sq.label), sq.faction)
        return true
    elseif order_kind == "follow" then
        sq.ai_state = "travel"
        sq.skirmish_with = nil
        local near_k = S.active_zone_key or S.nearest_zone_key
        if near_k and S.zones[near_k] then reroute_squad(sq, sq.origin_zone, near_k) end
        if sq.online and sq.roster then
            for _, s in ipairs(sq.roster) do
                if s.alive and s.ref and s.role == "combat" then
                    issue_order(s, "follow", WarfareData.PLAYER_REF, 240.0)
                end
            end
        end
        WarfareSim.push_radio(string.format("[%s] %s converging on Courier's position!", WarfareData.faction_short(sq.faction), sq.label), sq.faction)
        return true
    elseif order_kind == "redirect" and target_zone_key and S.zones[target_zone_key] then
        sq.ai_state = "travel"
        sq.skirmish_with = nil
        reroute_squad(sq, sq.origin_zone, target_zone_key)
        WarfareSim.push_radio(string.format("[%s] %s redirected -> %s.", WarfareData.faction_short(sq.faction), sq.label, S.zones[target_zone_key].name), sq.faction)
        return true
    end
    return false
end

-- === PLAYER COMMANDS, KITS & CONTRACTS ===

function WarfareSim.set_player_faction(fid)
    if fid == "none" or fid == "freelancer" then
        S.player_faction = "none"
        WarfareSim.push_radio("Courier is now an independent Freelancer.", "neutral")
        return true
    end
    if not WarfareData.FACTIONS[fid] then return false end
    S.player_faction = fid
    for _, z in pairs(S.zones) do
        if z.owner == fid then
            sync_zone_marker(z)
        end
        if z.garrison_online and z.garrison_roster then
            local z_ally = (z.owner == fid)
            local z_agg = z_ally and 0 or ((z.owner == "fiends") and 2 or 1)
            for _, s in ipairs(z.garrison_roster) do
                if s.alive and s.ref and s.role == "combat" then
                    pcall(ai.set_aggression, { name = "wf_" .. tostring(s.ref), priority = 30 }, s.ref, z_agg)
                    if z_ally then
                        s.target_ref = nil
                        pcall(ai.clear_orders, s.ref)
                        issue_order(s, "guard", z.pos, 450.0)
                    end
                end
            end
        end
    end
    for _, sq in pairs(S.squads) do
        if sq.online and sq.roster then
            local sq_ally = (sq.faction == fid)
            local sq_agg = sq_ally and 0 or ((sq.faction == "fiends" or sq.faction == "wildlife") and 2 or 1)
            for _, s in ipairs(sq.roster) do
                if s.alive and s.ref and s.role == "combat" then
                    pcall(ai.set_aggression, { name = "wf_" .. tostring(s.ref), priority = 30 }, s.ref, sq_agg)
                    if sq_ally then
                        s.target_ref = nil
                        pcall(ai.clear_orders, s.ref)
                    end
                end
            end
        end
    end
    WarfareSim.push_radio(
        string.format("Courier joined %s as %s! (Note: vanilla base-game patrols follow FalloutNV reputation.)", WarfareData.FACTIONS[fid].name, WarfareSim.get_player_rank()),
        fid
    )
    pcall(ui.show_message, "Warfare Allegiance: " .. WarfareData.FACTIONS[fid].name .. " (" .. WarfareSim.get_player_rank() .. ")")
    WarfareSim.save_state()
    return true
end

function WarfareSim.issue_faction_kit(override_fid)
    local key = (override_fid and override_fid ~= "") and override_fid or S.player_faction
    if key == "freelancer" then key = "none" end
    local kit = WarfareData.FACTION_KITS[key] or WarfareData.FACTION_KITS.none
    for _, item in ipairs(kit.items) do pcall(inventory.add, WarfareData.PLAYER_REF, item.form, item.count, false) end
    for _, item in ipairs(WarfareData.BASE_SUPPLIES) do pcall(inventory.add, WarfareData.PLAYER_REF, item.form, item.count, false) end
    local msg = "Issued " .. kit.label .. " (+25 Stimpaks, 10 RadAway, 2500 Caps)!"
    WarfareSim.push_radio(msg, (key ~= "none") and key or "neutral")
    pcall(ui.show_message, msg)
    return true
end

function WarfareSim.accept_contract()
    local fid = (S.player_faction ~= "none") and S.player_faction or "ncr"
    if S.active_contract and not S.active_contract.completed then
        local msg = string.format("ACTIVE CONTRACT: Capture %s for %s (+%d Caps, +%d MP)", S.active_contract.target_name, WarfareData.faction_short(S.active_contract.faction), S.active_contract.reward_caps, S.active_contract.reward_mp)
        WarfareSim.push_radio(msg, S.active_contract.faction); pcall(ui.show_message, msg); return true
    end
    local best_z, best_d = nil, 1e12
    for _, z in pairs(S.zones) do
        if z.owner ~= fid and z.owner ~= "neutral" then
            local d = dist2d(S.player_pos, z.pos)
            if d < best_d then best_d = d; best_z = z end
        end
    end
    if not best_z then return false end
    S.active_contract = { faction = fid, target_zone = best_z.key, target_name = best_z.name, reward_caps = 1500, reward_mp = 50, completed = false }
    local msg = string.format("[%s] NEW CONTRACT: Capture %s! Reward: 1,500 Caps + 50 MP", WarfareData.faction_short(fid), best_z.name)
    WarfareSim.push_radio(msg, fid); pcall(ui.show_message, msg); return true
end

function WarfareSim.trigger_flashpoint()
    local z = S.zones[S.active_zone_key or S.nearest_zone_key]
    if not z then return false end
    local f1 = (z.owner ~= "neutral") and z.owner or "ncr"
    local f2 = (f1 == "legion") and "ncr" or "legion"
    if f1 == "powder" or f1 == "fiends" then f2 = "ncr" end
    local sq1 = WarfareSim.dispatch_squad(f1, z.neighbors[1] or z.key, z.key, "assault", 4)
    local sq2 = WarfareSim.dispatch_squad(f2, z.neighbors[2] or z.neighbors[1] or z.key, z.key, "assault", 4)
    if sq1 then sq1.pos = ground_pos(z.pos.x + 1200, z.pos.y + 400, z.pos.z); WarfareSim.materialize_squad(sq1, sq1.pos) end
    if sq2 then sq2.pos = ground_pos(z.pos.x - 1200, z.pos.y - 400, z.pos.z); WarfareSim.materialize_squad(sq2, sq2.pos) end
    z.contested = true; sync_zone_marker(z)
    local msg = string.format("FLASHPOINT at %s: %s vs %s!", z.name, WarfareData.faction_short(f1), WarfareData.faction_short(f2))
    WarfareSim.push_radio(msg, f2); pcall(ui.show_message, msg); return true
end

-- === FULL CAMPAIGN SAVE PERSISTENCE (v2: ZONES, FACTIONS, ACTIVE SQUADS, ROSTERS, CARAVANS, CONTRACTS!) ===

function WarfareSim.save_state()
    local parts = {
        "V=2",
        "PF=" .. S.player_faction,
        "PK=" .. tostring(S.player_kills),
        "PR=" .. tostring(S.player_rep or 0),
        "WT=" .. tostring(S.war_ticks),
        "CD=" .. tostring(S.caravans_delivered),
        "CR=" .. tostring(S.caravans_raided),
        "RNG=" .. tostring(S.rng_state),
        "NS=" .. tostring(S.next_squad_seq),
        "NU=" .. tostring(S.next_soldier_uid),
    }
    if S.active_contract and not S.active_contract.completed then
        table.insert(parts, string.format("CT=%s,%s,%d,%d", S.active_contract.faction, S.active_contract.target_zone, S.active_contract.reward_caps, S.active_contract.reward_mp))
    end
    for _, fid in ipairs(WarfareData.FACTION_ORDER) do
        local fs = S.factions[fid]
        table.insert(parts, string.format("F:%s=%d,%d,%d,%d", fid, fs.manpower, fs.kills, fs.captures, fs.losses))
    end
    for _, zdef in ipairs(WarfareData.ZONES) do
        local z = S.zones[zdef.key]
        table.insert(parts, string.format("Z:%s=%s,%d,%.2f", z.key, z.owner, count_alive_roster(z.garrison_roster, "combat"), z.capture_progress or 0.0))
    end
    -- Serialize active squads, caravans & wildlife with their exact positions, routes & living named rosters!
    for _, sq in pairs(S.squads) do
        local r_items = {}
        for _, s in ipairs(sq.roster) do
            if s.alive then
                table.insert(r_items, string.format("%d|%s|%s|%d|%d", s.uid, s.role, s.name, s.base_form, s.kills))
            end
        end
        if #r_items > 0 then
            table.insert(parts, string.format(
                "SQ:%s=%s,%s,%s,%s,%s,%.0f,%.0f,%.0f,%s,%d~%s",
                sq.key, sq.faction, sq.sim_kind, sq.mission, sq.origin_zone, sq.target_zone,
                sq.pos.x, sq.pos.y, sq.pos.z, sq.wildlife_pack_id or "", sq.cargo_mp or 0,
                table.concat(r_items, "^")
            ))
        end
    end
    pcall(storage.set, "mojave_warfare_v2", table.concat(parts, ";"))
end

function WarfareSim.load_state()
    local ok, raw = pcall(storage.get, "mojave_warfare_v2")
    if not ok or not raw or #raw == 0 then return false end

    local loaded_squads = false
    local new_squads = {}

    -- Fast zero-regex Luau string.split parser (~20-50x lower WASM fuel than string.gmatch/match!)
    local entries = string.split(raw, ";")
    for _, entry in ipairs(entries) do
        local eq = string.find(entry, "=", 1, true)
        if eq then
            local k = string.sub(entry, 1, eq - 1)
            local v = string.sub(entry, eq + 1)
            if k == "PF" then S.player_faction = v
            elseif k == "PK" then S.player_kills = tonumber(v) or 0
            elseif k == "PR" then S.player_rep = tonumber(v) or 0
            elseif k == "WT" then S.war_ticks = tonumber(v) or 0
            elseif k == "CD" then S.caravans_delivered = tonumber(v) or 0
            elseif k == "CR" then S.caravans_raided = tonumber(v) or 0
            elseif k == "RNG" then S.rng_state = tonumber(v) or S.rng_state
            elseif k == "NS" then S.next_squad_seq = tonumber(v) or S.next_squad_seq
            elseif k == "NU" then S.next_soldier_uid = tonumber(v) or S.next_soldier_uid
            elseif k == "CT" then
                local flds = string.split(v, ",")
                local cf, tz = flds[1], flds[2]
                if cf and tz and S.zones[tz] then
                    S.active_contract = { faction = cf, target_zone = tz, target_name = S.zones[tz].name, reward_caps = tonumber(flds[3]) or 1500, reward_mp = tonumber(flds[4]) or 50, completed = false }
                end
            elseif string.sub(k, 1, 2) == "F:" then
                local fid = string.sub(k, 3)
                local flds = string.split(v, ",")
                if S.factions[fid] and flds[1] then
                    S.factions[fid].manpower = tonumber(flds[1]) or 120
                    S.factions[fid].kills = tonumber(flds[2]) or 0
                    S.factions[fid].captures = tonumber(flds[3]) or 0
                    S.factions[fid].losses = tonumber(flds[4]) or 0
                end
            elseif string.sub(k, 1, 2) == "Z:" then
                local zk = string.sub(k, 3)
                local flds = string.split(v, ",")
                local own = flds[1]
                if S.zones[zk] and own then
                    S.zones[zk].owner = own
                    populate_zone_roster(S.zones[zk], own, tonumber(flds[2]) or 0)
                    S.zones[zk].capture_progress = tonumber(flds[3]) or 0.0
                end
            elseif string.sub(k, 1, 3) == "SQ:" then
                local sk = string.sub(k, 4)
                local tilde = string.find(v, "~", 1, true)
                if tilde then
                    local head_str = string.sub(v, 1, tilde - 1)
                    local ros_str = string.sub(v, tilde + 1)
                    local flds = string.split(head_str, ",")
                    local fid, skind, miss, orig, dst = flds[1], flds[2], flds[3], flds[4], flds[5]
                    if fid and orig and dst and S.zones[orig] and S.zones[dst] then
                        local roster = {}
                        for _, rtok in ipairs(string.split(ros_str, "^")) do
                            local rf = string.split(rtok, "|")
                            local uid = tonumber(rf[1])
                            if uid and rf[2] and rf[3] then
                                table.insert(roster, {
                                    uid = uid, role = rf[2], name = rf[3], base_form = tonumber(rf[4]) or 0x00166DF6,
                                    kills = tonumber(rf[5]) or 0, rank_idx = 1, alive = true,
                                })
                            end
                        end
                        if #roster > 0 then
                            local wpid = flds[9] or ""
                            local wpack = nil
                            if wpid ~= "" then
                                for _, wp in ipairs(WarfareData.WILDLIFE_PACKS) do if wp.id == wpid then wpack = wp; break end end
                            end
                            local pos = { x = tonumber(flds[6]) or S.zones[orig].pos.x, y = tonumber(flds[7]) or S.zones[orig].pos.y, z = tonumber(flds[8]) or S.zones[orig].pos.z }
                            local spd = (wpack and wpack.speed) or (WarfareData.FACTIONS[fid] and WarfareData.FACTIONS[fid].squad_speed) or 130.0
                            if skind == "caravan" then spd = math.max(85.0, spd * 0.72) end
                            local dst_pos = S.zones[dst].pos
                            new_squads[sk] = {
                                key = sk,
                                label = (WarfareData.faction_short(fid) .. " " .. string.upper(miss)),
                                faction = fid, sim_kind = skind, mission = miss, ai_state = "travel",
                                wildlife_pack = wpack, wildlife_pack_id = (wpid ~= "" and wpid or nil),
                                cargo_mp = tonumber(flds[10]) or 0,
                                origin_zone = orig, target_zone = dst,
                                strength = count_alive_roster(roster, "combat"),
                                max_strength = count_alive_roster(roster, "combat"),
                                roster = roster, veterancy = 1.0, speed = spd,
                                -- Defer navmesh/terrain build_route() lazily to on_tick phase 0 so load_state NEVER hits 10M fuel!
                                pos = pos, route = { { x = dst_pos.x, y = dst_pos.y, z = dst_pos.z } }, route_pending = true, wp_idx = 1, online = false,
                            }
                            loaded_squads = true
                        end
                    end
                end
            end
        end
    end

    if loaded_squads then
        local old_keys = {}
        for k in pairs(S.squads) do table.insert(old_keys, k) end
        for _, k in ipairs(old_keys) do WarfareSim.destroy_squad(k, nil) end
        S.squads = new_squads
    end
    recompute_zone_counts()
    recompute_supply_lines()
    S.pending_marker_idx = 1
    return true
end

-- === INITIALIZATION & RESET ===

function WarfareSim.reset(clear_save)
    local squad_keys = {}
    for k in pairs(S.squads) do table.insert(squad_keys, k) end
    for _, k in ipairs(squad_keys) do WarfareSim.destroy_squad(k, nil) end

    for _, z in pairs(S.zones) do
        if z.garrison_online then sync_zone_garrison_online(z, false) end
        if z.marker_handle then pcall(mod_scope.release_handle, z.marker_handle) end
    end
    release_roster_handles(S.escort_members, false)
    S.escort_members = {}
    for _, st in ipairs(S.strikes) do
        if st.flare_light then pcall(mod_scope.release_handle, st.flare_light) end
        if st.flare_smoke then pcall(mod_scope.release_handle, st.flare_smoke) end
    end
    S.strikes = {}
    for _, tv in ipairs(S.temp_vfx) do pcall(mod_scope.release_handle, tv.handle) end
    S.temp_vfx = {}
    for _, c in ipairs(S.corpses) do if c.handle then pcall(mod_scope.release_handle, c.handle) end end
    S.corpses = {}
    if WarfareVertibird and WarfareVertibird.clear_all then WarfareVertibird.clear_all() end

    S.actor_to_unit = {}
    S.radio_feed = {}
    S.active_contract = nil
    S.war_ticks = 0
    S.player_kills = 0
    S.caravans_delivered = 0
    S.caravans_raided = 0

    for _, fid in ipairs(WarfareData.FACTION_ORDER) do
        S.factions[fid] = { manpower = 120, kills = 0, captures = 0, losses = 0, zones_held = 0 }
    end

    S.zones = {}
    for _, zdef in ipairs(WarfareData.ZONES) do
        local z = {
            key = zdef.key, name = zdef.name, kind = zdef.kind, owner = zdef.owner,
            pos = { x = zdef.pos.x, y = zdef.pos.y, z = zdef.pos.z },
            radius = zdef.radius, income = zdef.income, defense = zdef.defense,
            max_garrison = zdef.max_garrison, neighbors = zdef.neighbors,
            capture_progress = 0.0, capture_faction = nil, contested = false,
            supplied = true, garrison_online = false, garrison_roster = {}, online_props = {}, marker_handle = nil,
        }
        populate_zone_roster(z, zdef.owner, zdef.garrison)
        S.zones[zdef.key] = z
    end
    recompute_zone_counts()
    recompute_supply_lines()

    local restored = false
    if clear_save then
        pcall(storage.remove, "mojave_warfare_v2")
    else
        restored = WarfareSim.load_state()
    end

    S.pending_marker_idx = 1

    -- Seed initial campaign ONLY on a fresh campaign (never mix fresh squads into a restored save!)
    if not restored or count_squads() == 0 then
        WarfareSim.dispatch_squad("ncr", "primm", "goodsprings", "patrol", 3)
        WarfareSim.dispatch_squad("powder", "ncrcf", "primm", "assault", 4)
        WarfareSim.dispatch_squad("legion", "nelson", "novac", "assault", 4)
        WarfareSim.dispatch_squad("ncr", "camp_forlorn_hope", "nelson", "assault", 4)
        WarfareSim.dispatch_squad("fiends", "south_vegas_ruins", "camp_mccarran", "assault", 4)
        WarfareSim.dispatch_squad("bos", "hidden_valley", "helios_one", "assault", 3)
        WarfareSim.dispatch_squad("enclave", "remnants_bunker", "red_rock_canyon", "patrol", 3)
        WarfareSim.dispatch_squad("khans", "red_rock_canyon", "bonnie_springs", "patrol", 3)

        WarfareSim.dispatch_caravan("ncr", "mojave_outpost", "primm")
        WarfareSim.dispatch_caravan("ncr", "camp_mccarran", "camp_forlorn_hope")
        WarfareSim.dispatch_caravan("legion", "cottonwood_cove", "nelson")

        if S.wildlife_enabled then
            for i = 1, #WarfareData.WILDLIFE_PACKS do
                WarfareSim.dispatch_wildlife_pack(i)
            end
        end
    end

    S.initialized = true
    S.just_initialized = true
    WarfareSim.push_radio(
        string.format("Mojave A-Life Warfare v0.4.1 ONLINE — %d factions, %d sectors (%s).", #WarfareData.FACTION_ORDER, #WarfareData.ZONES, restored and "campaign restored" or "new campaign"),
        "ncr"
    )
end
