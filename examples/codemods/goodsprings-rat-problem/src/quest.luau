-- Real tracked quest stages, objectives, map marker, and rewards (API 0.2 quests-world)

GSRatQuest = {}

function GSRatQuest.register()
    pcall(quests_world.register_quest, {
        quest_key = GSRat.QUEST_KEY,
        title = "A Rat Problem",
        description = "Trudy at the Prospector Saloon wants you to investigate the racket in her cellar — and warned you not to harm her 'little guys.'",
        priority = 60,
        active = GSRat.stage > GSRat.STAGE_NONE and GSRat.stage < GSRat.STAGE_COMPLETE,
    })

    -- Register the clean-room voiced Bootlegger Holotape note (API 0.2 rpg_economy)
    pcall(rpg_economy.define_note, {
        note_key = "gs_bootlegger_holotape",
        title = "Old Man Harlan's 2077 Bootlegger Tape",
        text = "Oct 14, 2077 — Bricked over the north smuggling shaft under the Prospector Saloon. Two crates of uncut Mojave rye are stashed in the rock tunnel beyond. Watch the thin canyon sandstone.",
        audio_asset = "assets/audio/voice/bootlegger_holotape.ogg",
    })

    -- Register a real Mojave map marker for the Saloon Cellar entrance
    local wasteland = GSRat.resolve_form("WastelandNV") or 0x000DA726
    pcall(quests_world.register_map_marker, {
        marker_key = "gs_saloon_cellar_marker",
        worldspace = wasteland,
        position = GSRat.EXTERIOR_HATCH_POS,
        name = "Prospector Saloon Cellar",
        icon_kind = 4,
        discovered = true,
        fast_travel_enabled = true,
    })
end

function GSRatQuest.start_quest(promised_bonus)
    if GSRat.stage >= GSRat.STAGE_ACCEPTED then
        return
    end
    GSRat.stage = GSRat.STAGE_ACCEPTED
    GSRat.save()

    pcall(quests_world.set_quest_stage, GSRat.QUEST_KEY, 10,
        promised_bonus
            and "Trudy asked me to check the storm cellar behind the Prospector Saloon and promised pre-War reserve whiskey if I spare her pet mole rats."
            or "Trudy asked me to check the storm cellar behind the Prospector Saloon — and warned me not to hurt her pet mole rats."
    )
    local wasteland = GSRat.resolve_form("WastelandNV") or 0x000DA726
    pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 10,
        "Enter the Prospector Saloon Cellar behind the saloon",
        { world_pos = { wasteland, GSRat.EXTERIOR_HATCH_POS } },
        "active"
    )
    GSRat.notify("Quest Started: A Rat Problem")
end

function GSRatQuest.on_enter_cellar()
    if GSRat.stage < GSRat.STAGE_ACCEPTED then
        GSRatQuest.start_quest(false)
    end
    if GSRat.stage < GSRat.STAGE_IN_CELLAR then
        GSRat.stage = GSRat.STAGE_IN_CELLAR
        GSRat.save()
        pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 10,
            "Enter the Prospector Saloon Cellar behind the saloon", "none", "completed")
        pcall(quests_world.set_quest_stage, GSRat.QUEST_KEY, 20,
            "I entered the cellar. Trudy's mole rats are docile, huddled away from a cracked brick wall on the north side.")
        pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 20,
            "Investigate and breach the cracked north brick wall (or inspect the ledger)",
            "none", "active")
    end
end

function GSRatQuest.on_wall_breached()
    if GSRat.stage < GSRat.STAGE_PREDATOR then
        GSRat.stage = GSRat.STAGE_PREDATOR
        GSRat.save()
        pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 20,
            "Investigate and breach the cracked north brick wall", "none", "completed")
        pcall(quests_world.set_quest_stage, GSRat.QUEST_KEY, 40,
            "Smashing through the brick wall exposed a pre-War bootlegger tunnel — and a vicious Nightstalker hunting Trudy's mole rats!")
        pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 40,
            "Kill the Tunnel Nightstalker (use VATS on its Venom Sac)",
            "none", "active")
    end
end

function GSRatQuest.on_pet_rat_killed()
    if GSRat.stage < GSRat.STAGE_COMPLETE and GSRat.rats_killed >= 3 then
        GSRat.stage = GSRat.STAGE_RATS_KILLED
        GSRat.save()
        pcall(quests_world.set_quest_stage, GSRat.QUEST_KEY, 45,
            "I wiped out Trudy's pet mole rats by mistake. She is going to be furious.")
        pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 45,
            "Break the bad news to Trudy", "none", "active")
    end
end

function GSRatQuest.on_predator_killed()
    if GSRat.stage < GSRat.STAGE_REPORT then
        GSRat.stage = GSRat.STAGE_REPORT
        GSRat.save()
        pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 40,
            "Kill the Tunnel Nightstalker", "none", "completed")
        pcall(quests_world.set_quest_stage, GSRat.QUEST_KEY, 50,
            "The Tunnel Nightstalker is dead. Time to head back up to Trudy at the Prospector Saloon.")
        pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 50,
            "Report back to Trudy at the Prospector Saloon", "none", "active")
    end
end

function GSRatQuest.complete(ending_kind)
    if GSRat.stage >= GSRat.STAGE_COMPLETE then
        return
    end
    GSRat.stage = GSRat.STAGE_COMPLETE
    GSRat.ending = ending_kind
    GSRat.save()

    pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 45, "Break the bad news to Trudy", "none", "completed")
    pcall(quests_world.set_quest_objective, GSRat.QUEST_KEY, 50, "Report back to Trudy at the Prospector Saloon", "none", "completed")
    pcall(quests_world.set_quest_stage, GSRat.QUEST_KEY, 100,
        ending_kind == "angry_trudy"
            and "Trudy was furious about her pet mole rats, though she begrudgingly tossed me a few caps."
            or "I cleared the Tunnel Nightstalker and saved Trudy's cellar beneath the Prospector Saloon."
    )

    -- Real cap + whiskey reward via API 0.1 inventory
    local caps_id = GSRat.resolve_form("Caps001") or 0x0000000F
    local whiskey_id = GSRat.resolve_form("DrinkWhiskey")
    local reward_caps = (ending_kind == "hazard_pay") and 350 or (ending_kind == "honest" and 200 or 25)
    pcall(inventory.add, GSRat.PLAYER, caps_id, reward_caps, false)
    if whiskey_id and ending_kind ~= "angry_trudy" then
        pcall(inventory.add, GSRat.PLAYER, whiskey_id, 3, false)
    end
    GSRat.notify(string.format("Quest Completed: A Rat Problem (+%d Caps)", reward_caps))
end
