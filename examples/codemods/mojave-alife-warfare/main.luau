-- Mojave A-Life Warfare v0.2.0: Main Entry Point, Event Router & Console Commands
--
-- Console commands:
--   Warfare_PDA                        Toggle the Tactical Warfare PDA panel
--   Warfare_Status                     Print faction territory, caravans & A-Life squad summary
--   Warfare_Join <faction>             Join ncr | legion | fiends | powder | bos | khans | none
--   Warfare_Raid <from> <to>           Launch an immediate assault squad between two zones
--   Warfare_Caravan <from> <to>        Dispatch a faction supply caravan between two zones
--   Warfare_Reinforce                  Call 3 allied escort troopers to your position (35 MP)
--   Warfare_Assault                    Deploy allied assault reinforcements to storm nearest enemy zone (35 MP)
--   Warfare_Strike                     Pop an artillery flare 900u ahead for a 5-shell barrage (45 MP)
--   Warfare_Wildlife                   Spawn a roaming Mojave mutant/wildlife pack
--   Warfare_Flashpoint                 Spawn an immediate live battle at the nearest zone
--   Warfare_Reset                      Reset all 33 Mojave zones & squads to starting ownership

local fns = {}
local hud_accum = 0.0
local pda_accum = 0.0

function on_init()
    events.subscribe("tick")
    events.subscribe("death")
    events.subscribe("before-save")
    events.subscribe("game-loaded")
    if events_v02 and events_v02.subscribe then
        pcall(events_v02.subscribe, "weapon-fire")
    end

    events_v03.subscribe("ui-menu")

    fns.pda = script.register_function("Warfare_PDA", {}, "int")
    fns.status = script.register_function("Warfare_Status", {}, "text")
    fns.join = script.register_function("Warfare_Join", { { name = "faction", kind = "text" } }, "int")
    fns.raid = script.register_function("Warfare_Raid", {
        { name = "from_zone", kind = "text" },
        { name = "to_zone", kind = "text" },
    }, "int")
    fns.caravan = script.register_function("Warfare_Caravan", {
        { name = "from_zone", kind = "text" },
        { name = "to_zone", kind = "text" },
    }, "int")
    fns.reinforce = script.register_function("Warfare_Reinforce", {}, "int")
    fns.assault = script.register_function("Warfare_Assault", {}, "int")
    fns.strike = script.register_function("Warfare_Strike", {}, "int")
    fns.wildlife = script.register_function("Warfare_Wildlife", {}, "int")
    fns.vertibird = script.register_function("Warfare_Vertibird", {}, "int")
    fns.contract = script.register_function("Warfare_Contract", {}, "int")
    fns.kit = script.register_function("Warfare_Kit", {}, "int")
    fns.flashpoint = script.register_function("Warfare_Flashpoint", {}, "int")
    fns.reset = script.register_function("Warfare_Reset", {}, "int")

    -- Direct hotkeys (F8 stays reserved for NVForever DevTools!)
    if input and input.register_action then
        pcall(input.register_action, "warfare_vertibird", "F5")
        pcall(input.register_action, "warfare_reinforce", "F6")
        pcall(input.register_action, "warfare_pda", "F7")
        pcall(input.register_action, "warfare_strike", "F9")
        pcall(input.register_action, "warfare_flashpoint", "F10")
        -- Map Inspector reticle controls (active only while PDA is open)
        pcall(input.register_action, "warfare_map_up", "Up")
        pcall(input.register_action, "warfare_map_down", "Down")
        pcall(input.register_action, "warfare_map_left", "Left")
        pcall(input.register_action, "warfare_map_right", "Right")
    end

    WarfareSim.reset(false)
    WarfareUI.init_hud()
    WarfareUI.init_pda()
    WarfareUI.update_hud()

    log.info(string.format("mojave-alife-warfare v0.5.1: initialized %d factions, %d Mojave zones, map markers, caravans, wildlife & artillery", #WarfareData.FACTION_ORDER, #WarfareData.ZONES))
end

function on_call(id, args, _ctx)
    if id == fns.pda then
        return WarfareUI.toggle_pda() and 1 or 0
    elseif id == fns.status then
        local S = WarfareSim.state
        local parts = {}
        for _, fid in ipairs(WarfareData.FACTION_ORDER) do
            local fs = S.factions[fid]
            table.insert(parts, string.format("%s=%d", WarfareData.faction_short(fid), fs.zones_held))
        end
        local sq_n = 0
        for _ in pairs(S.squads) do sq_n += 1 end
        return string.format(
            "Zones[%s] | A-Life=%d | Caravans=%d/%d | Allegiance=%s",
            table.concat(parts, " "), sq_n, S.caravans_delivered, S.caravans_raided, S.player_faction
        )
    elseif id == fns.join then
        local fid = args and args[1] and string.lower(tostring(args[1])) or "none"
        return WarfareSim.set_player_faction(fid) and 1 or 0
    elseif id == fns.raid then
        local from_k = args and args[1] and tostring(args[1]) or ""
        local to_k = args and args[2] and tostring(args[2]) or ""
        local orig = WarfareSim.state.zones[from_k]
        if not orig or orig.owner == "neutral" then return 0 end
        local sq = WarfareSim.dispatch_squad(orig.owner, from_k, to_k, "assault", 4)
        return sq and 1 or 0
    elseif id == fns.caravan then
        local from_k = args and args[1] and tostring(args[1]) or ""
        local to_k = args and args[2] and tostring(args[2]) or ""
        local orig = WarfareSim.state.zones[from_k]
        if not orig or orig.owner == "neutral" then return 0 end
        local car = WarfareSim.dispatch_caravan(orig.owner, from_k, to_k)
        return car and 1 or 0
    elseif id == fns.reinforce then
        return WarfareSim.call_reinforcements("escort") and 1 or 0
    elseif id == fns.assault then
        return WarfareSim.call_reinforcements("assault") and 1 or 0
    elseif id == fns.strike then
        return WarfareSim.call_artillery_strike(nil) and 1 or 0
    elseif id == fns.wildlife then
        return WarfareSim.dispatch_wildlife_pack(nil) and 1 or 0
    elseif id == fns.vertibird then
        return WarfareSim.launch_vertibird(nil, nil, nil, false) and 1 or 0
    elseif id == fns.contract then
        return WarfareSim.accept_contract() and 1 or 0
    elseif id == fns.kit then
        return WarfareSim.issue_faction_kit(nil) and 1 or 0
    elseif id == fns.flashpoint then
        return WarfareSim.trigger_flashpoint() and 1 or 0
    elseif id == fns.reset then
        WarfareSim.reset(true)
        WarfareUI.update_hud()
        WarfareUI.refresh_pda()
        return 1
    end
    return 0
end

function on_event(kind, data)
    if kind == "tick" then
        local dt = (data and data.dt) or 0.016
        if input and input.just_pressed then
            if input.just_pressed("warfare_pda") then
                WarfareUI.toggle_pda()
            elseif input.just_pressed("warfare_vertibird") then
                WarfareSim.launch_vertibird(nil, nil, nil, false)
                WarfareUI.refresh_pda()
            elseif input.just_pressed("warfare_reinforce") then
                WarfareSim.call_reinforcements("escort")
                WarfareUI.refresh_pda()
            elseif input.just_pressed("warfare_strike") then
                WarfareSim.call_artillery_strike(nil)
                WarfareUI.refresh_pda()
            elseif input.just_pressed("warfare_flashpoint") then
                WarfareSim.trigger_flashpoint()
                WarfareUI.refresh_pda()
            end
        end
        if input and input.is_pressed and WarfareUI.is_pda_open and WarfareUI.is_pda_open() then
            local mx, my = 0, 0
            if input.is_pressed("warfare_map_left") then mx -= 1 end
            if input.is_pressed("warfare_map_right") then mx += 1 end
            if input.is_pressed("warfare_map_up") then my -= 1 end
            if input.is_pressed("warfare_map_down") then my += 1 end
            if mx ~= 0 or my ~= 0 then
                WarfareUI.move_map_cursor(mx, my, dt)
            end
        end
        WarfareSim.on_tick(dt)
        hud_accum += dt
        if hud_accum >= 0.4 then
            hud_accum = 0.0
            WarfareUI.update_hud()
        end
        pda_accum += dt
        if pda_accum >= 2.5 then
            pda_accum = 0.0
            WarfareUI.refresh_pda(false)
        end
    elseif kind == "death" then
        WarfareSim.on_actor_death(data)
    elseif kind == "before-save" then
        WarfareSim.save_state()
    elseif kind == "game-loaded" then
        -- Skip redundant load_state() when F8 Refresh fires game-loaded right after on_init() already restored!
        if not WarfareSim.consume_just_initialized() then
            WarfareSim.load_state()
        end
        WarfareUI.update_hud()
    end
end

function on_event_v02(kind, _data)
    if kind == "weapon-fire" then
        WarfareSim.on_gunfire(nil)
    end
end

function on_event_v03(ev)
    if not ev then return end
    if ev.kind == "ui-menu" then
        WarfareUI.on_ui_event(ev)
    end
end
