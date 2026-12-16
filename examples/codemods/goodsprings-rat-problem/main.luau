-- Main entry point & lifecycle router for Goodsprings: A Rat Problem (Code Mods API 0.4)

function on_init()
    GSRat.load()

    -- Subscribe to API 0.1, 0.3.1, and 0.4 events (guarding optional tables)
    if events and events.subscribe then
        pcall(events.subscribe, "game-loaded", nil, nil)
        pcall(events.subscribe, "death", nil, nil)
        pcall(events.subscribe, "tick", nil, nil)
    end
    if events_v031 and events_v031.subscribe_v031 then
        pcall(events_v031.subscribe_v031, "interactable-activated")
        pcall(events_v031.subscribe_v031, "travel-finished")
    end
    if events_v04 then
        local sub04 = events_v04.subscribe_v04 or events_v04.subscribe
        if sub04 then
            pcall(sub04, "prop-fractured")
            pcall(sub04, "vats-part-destroyed")
            pcall(sub04, "dialogue-choice")
            pcall(sub04, "dialogue-closed")
        end
    end

    -- Register world, quest, and Trudy dialogue
    GSRatCellar.setup_world()
    GSRatQuest.register()
    GSRatDialogue.register_trudy()

    -- Auto-start 'A Rat Problem' immediately so playtesters don't need any intro quest first!
    if GSRat.stage == GSRat.STAGE_NONE then
        GSRatQuest.start_quest(false)
    end

    -- Register console helper functions for quick testing & showcase demos
    GSRat.cmd_ids.status = script.register_function("GSRat_Status", {}, "text")
    GSRat.cmd_ids.enter  = script.register_function("GSRat_EnterCellar", {}, "int")
    GSRat.cmd_ids.breach = script.register_function("GSRat_BreachWall", {}, "int")
    GSRat.cmd_ids.tape   = script.register_function("GSRat_PlayHolotape", {}, "int")
    GSRat.cmd_ids.reset  = script.register_function("GSRat_Reset", {}, "int")

    log.info("Goodsprings: A Rat Problem (API 0.4) initialized at stage " .. tostring(GSRat.stage))
end

function on_event(kind, data)
    if kind == "game-loaded" then
        GSRat.load()
        -- Check 0.4 PlaceKey so loading a save made inside the cellar restores cellar props & lighting
        if world_builder_v04 then
            local ok, place = pcall(world_builder_v04.current_place)
            if ok and place and place.cell_key == GSRat.CELL_KEY then
                GSRat.in_cellar = true
                GSRatCellar.populate_interior()
                GSRatEncounter.on_enter_cellar()
            end
        end
    elseif kind == "death" and data and data.target then
        GSRatEncounter.on_actor_death(data.target)
    elseif kind == "tick" then
        GSRat.tick_accum = GSRat.tick_accum + ((data and data.dt) or 0.016)
        if GSRat.tick_accum >= 0.45 then
            GSRat.tick_accum = 0.0
            local inside = false
            -- Primary check: API 0.2 spatial.actors_in_radius around the cellar interior center
            if spatial and spatial.actors_in_radius then
                local ok_s, list = pcall(spatial.actors_in_radius, GSRat.vec(0, 120, 40), 750.0, 16)
                if ok_s and type(list) == "table" then
                    for _, aid in ipairs(list) do
                        if aid == GSRat.PLAYER then
                            inside = true
                        elseif GSRat.in_cellar and aid ~= GSRat.predator_ref and not GSRat.pacified_rats[aid] then
                            -- Pacify live 0xFF... Mole Rat refs once spawned so Aggression=0 takes effect!
                            GSRat.pacified_rats[aid] = true
                            pcall(actors.set_av, aid, "Aggression", 0)
                            pcall(script.call, "SetAV", aid, { "Aggression", 0 })
                            pcall(script.call, "StopCombat", aid, {})
                        end
                    end
                end
            end
            if inside and not GSRat.in_cellar then
                log.info("[goodsprings-rat-problem] Player entered Prospector Saloon Cellar — populating interior!")
                GSRat.in_cellar = true
                GSRatCellar.populate_interior()
                GSRatEncounter.on_enter_cellar()
                GSRatQuest.on_enter_cellar()
            elseif (not inside) and GSRat.in_cellar then
                GSRat.in_cellar = false
                GSRat.interior_populated = false
                GSRatEncounter.stop_music()
            end
        end
    end
end

function on_event_v031(kind, data)
    if kind == "interactable-activated" and data then
        if data.key == GSRat.LEDGER_INTERACT then
            GSRatDialogue.open_ledger_scene()
        elseif data.key == "gs_cracked_brick_wall" then
            GSRatCellar.force_breach()
        elseif data.key == "gs_loot_locker" or data.key == "gs_loot_drinks" or data.key == "gs_loot_stash" then
            GSRatCellar.collect_loot(data.key)
        end
    elseif kind == "travel-finished" and data then
        if data.state == "committed" then
            GSRat.in_cellar = true
            GSRatCellar.populate_interior()
            GSRatEncounter.on_enter_cellar()
            GSRatQuest.on_enter_cellar()
        end
    end
end

function on_event_v04(kind, data)
    if kind == "prop-fractured" and data and data.breached then
        GSRatEncounter.on_wall_breached()
    elseif kind == "vats-part-destroyed" and data then
        if data.part_id == "venom_sac" then
            GSRat.notify("Critical Breach! The Nightstalker's Venom Sac ruptured!")
        elseif data.part_id == "scarred_flank" then
            GSRat.notify("Weak point shattered — the Nightstalker staggers!")
        end
    elseif kind == "dialogue-choice" and data then
        if data.choice_id == "play_holotape" then
            GSRatDialogue.play_bootlegger_holotape()
        elseif data.choice_id == "breach_hint" then
            GSRat.notify("Look for the cracked brick masonry on the north wall of the cellar.")
        elseif data.choice_id == "take_notes" then
            GSRat.notify("Holotape logged: Old Man Harlan's 2077 Bootlegger Tape.")
        end
    elseif kind == "dialogue-closed" then
        GSRat.active_scene = nil
    end
end

function on_dialogue_choice(ev)
    return GSRatDialogue.handle_trudy_choice(ev)
end

function on_call(id, _args, _ctx)
    if id == GSRat.cmd_ids.status then
        return string.format("stage=%d rats_killed=%d breached=%s predator_dead=%s ending=%s",
            GSRat.stage, GSRat.rats_killed, tostring(GSRat.wall_breached), tostring(GSRat.predator_dead), GSRat.ending)
    elseif id == GSRat.cmd_ids.enter then
        GSRatCellar.enter()
        return 1
    elseif id == GSRat.cmd_ids.breach then
        GSRatCellar.force_breach()
        return 1
    elseif id == GSRat.cmd_ids.tape then
        GSRatDialogue.play_bootlegger_holotape()
        return 1
    elseif id == GSRat.cmd_ids.reset then
        GSRat.stage = 0
        GSRat.rats_killed = 0
        GSRat.wall_breached = false
        GSRat.predator_dead = false
        GSRat.ledger_read = false
        GSRat.ending = "none"
        GSRat.save()
        GSRat.notify("Goodsprings: A Rat Problem state reset.")
        return 1
    end
    return nil
end
