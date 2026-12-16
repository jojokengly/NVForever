-- Vanilla NPC dialogue hook on Trudy (API 0.2 dialogue-audio) + 0.4 modal dialogue scene for the cellar ledger

GSRatDialogue = {}

-- Fallout: New Vegas ActorValue indices for checks (Speech = 43, Perception = 1, Survival = 44)
local AV_PERCEPTION = 1
local AV_SPEECH = 43

function GSRatDialogue.register_trudy()
    local trudy_base = GSRat.resolve_form("GSTrudy")
    if not trudy_base then
        log.warn("Could not resolve GSTrudy; dialogue hook deferred.")
        return
    end

    local choices = {
        {
            id = "ask_cellar",
            text = "I heard scratching under the saloon. Got a rat problem?",
            goodbye = false,
        },
        {
            id = "ask_cellar_per",
            text = "[Perception 6] You keep glancing at the back cellar hatch. Something down there?",
            check = { kind = "special", av = AV_PERCEPTION, threshold = 6 },
            goodbye = false,
        },
        {
            id = "report_back",
            text = "About your cellar...",
            goodbye = false,
        },
        {
            id = "goodbye",
            text = "Never mind, Trudy.",
            goodbye = true,
        },
    }

    pcall(dialogue_audio.register_dialogue_root,
        { actor_base = trudy_base },
        "gs_rat_root",
        "Easy there, partner. Drinks are on the bar, and if you heard thumping under the floorboards... just ignore it.",
        choices
    )
end

function GSRatDialogue.handle_trudy_choice(ev)
    local cid = ev.choice_id

    if cid == "ask_cellar" or cid == "ask_cellar_per" then
        if GSRat.stage >= GSRat.STAGE_COMPLETE then
            return {
                text = "Cellar's been quiet as a church since you patched that tunnel. Drinks are still on the house.",
                close = true,
            }
        end
        local per_pass = ev.check_passed and (cid == "ask_cellar_per")
        local extra = per_pass
            and "Sharp eyes. Look — I'm not ashamed to admit I've been tossing scraps to three little mole rats down there. Kept the radroaches away. "
            or "Look, there's been a terrible racket down in the storm cellar behind the saloon. "
        return {
            next_node_id = "gs_rat_offer",
            text = extra .. "Something big got in last night and cornered my poor critters. Head down through the back bulkhead and see what's tearing up my whiskey kegs — just DON'T hurt the little guys, alright?",
            audio_asset = per_pass and "assets/audio/voice/trudy_offer_per.ogg" or "assets/audio/voice/trudy_offer.ogg",
            duration_secs = per_pass and 21.5 or 18.5,
            choices = {
                { id = "accept_quest", text = "I'll check the cellar and handle whatever broke in.", goodbye = false },
                {
                    id = "accept_speech",
                    text = "[Speech 25] Sounds dangerous. Throw in a bottle of that pre-War reserve and you've got a deal.",
                    check = { kind = "skill", av = AV_SPEECH, threshold = 25 },
                    goodbye = false,
                },
                { id = "decline", text = "Not my problem right now.", goodbye = true },
            },
            close = false,
        }
    end

    if cid == "accept_quest" or cid == "accept_speech" then
        GSRatQuest.start_quest(cid == "accept_speech" and ev.check_passed)
        return {
            text = "Much obliged. The rusted bulkhead door is right around the back of the saloon. Watch the north brick wall — mortar's been crumbling for years.",
            audio_asset = "assets/audio/voice/trudy_accept.ogg",
            duration_secs = 12.2,
            close = true,
        }
    end

    if cid == "report_back" then
        if GSRat.stage == GSRat.STAGE_NONE then
            return {
                text = "Nothing to report yet — ask me about that scratching if you're looking for work.",
                close = true,
            }
        elseif GSRat.stage == GSRat.STAGE_RATS_KILLED and not GSRat.predator_dead then
            GSRatQuest.complete("angry_trudy")
            return {
                text = "You KILLED them?! Those mole rats were practically family! Get out of my sight — here's 25 caps for the trouble, and don't touch my cellar again!",
                audio_asset = "assets/audio/voice/trudy_finish_angry.ogg",
                duration_secs = 12.5,
                close = true,
            }
        elseif GSRat.predator_dead then
            return {
                next_node_id = "gs_rat_finish",
                text = "A Nightstalker?! Crawled straight through an old bootlegger tunnel behind the brick wall? Well I'll be damned — and my little mole rats made it?",
                audio_asset = "assets/audio/voice/trudy_report_done.ogg",
                duration_secs = 11.5,
                choices = {
                    {
                        id = "finish_honest",
                        text = GSRat.rats_killed == 0
                            and "All three are safe and sound. Tunnel's clear."
                            or "Nightstalker's dead, though... one of your rats got caught in the crossfire.",
                        goodbye = false,
                    },
                    {
                        id = "finish_hazard",
                        text = "[Speech 35] That thing nearly took my arm off. I want double the caps.",
                        check = { kind = "skill", av = AV_SPEECH, threshold = 35 },
                        goodbye = false,
                    },
                },
                close = false,
            }
        else
            return {
                text = "Still hearing growling down there. Check that cracked north brick wall in the cellar.",
                close = true,
            }
        end
    end

    if cid == "finish_honest" then
        GSRatQuest.complete(GSRat.rats_killed == 0 and "honest" or "angry_trudy")
        return {
            text = GSRat.rats_killed == 0
                and "You're a lifesaver, partner. Take these caps and whatever pre-War whiskey you find down in that smuggling tunnel."
                or "Well... at least the beast is dead. Here's your pay.",
            audio_asset = GSRat.rats_killed == 0 and "assets/audio/voice/trudy_finish_good.ogg" or "assets/audio/voice/trudy_finish_angry.ogg",
            duration_secs = GSRat.rats_killed == 0 and 9.5 or 12.5,
            close = true,
        }
    end

    if cid == "finish_hazard" then
        GSRatQuest.complete(ev.check_passed and "hazard_pay" or "honest")
        return {
            text = ev.check_passed
                and "Fine, fine — hard bargain, courier. Here's the full hazard pay from the saloon safe."
                or "Nice try, slick. You're getting the standard rate — and be glad for it.",
            audio_asset = ev.check_passed and "assets/audio/voice/trudy_finish_hazard.ogg" or "assets/audio/voice/trudy_finish_good.ogg",
            duration_secs = ev.check_passed and 8.6 or 9.5,
            close = true,
        }
    end

    return { close = true }
end

function GSRatDialogue.play_bootlegger_holotape()
    pcall(audio.play_sound, "assets/audio/voice/bootlegger_holotape.ogg", { volume = 0.95 })
    GSRat.notify("Playing Holotape: Old Man Harlan's 2077 Bootlegger Recording")
end

function GSRatDialogue.open_ledger_scene()
    if not dialogue_v04 then
        GSRatDialogue.play_bootlegger_holotape()
        return
    end
    local ok, scene_id = pcall(dialogue_v04.open_dialogue_scene, {
        key = "gs_bootlegger_ledger_scene",
        modal_input = true,
        allow_escape = true,
        stage = {
            speaker = "Old Man Harlan's 2077 Bootlegger Holotape",
            lines = {
                "\"Oct 14, 2077 — Bricked over the north smuggling shaft after the sheriff snooped around. Left two crates of uncut Mojave rye down in the rock tunnel.\"",
                "\"Word to the wise: the sandstone back there is thin. If anything from the canyon ever digs through... hope you brought a big gun.\"",
            },
            layout = "wheel",
            voice_asset = "assets/audio/voice/bootlegger_holotape.ogg",
            voice_duration_secs = 29.0,
            choices = {
                { id = "play_holotape", label = "Replay Bootlegger Holotape Audio", enabled = true, closes_scene = false },
                { id = "breach_hint",   label = "Inspect the cracked north brick wall (Breach it!)", enabled = not GSRat.wall_breached, closes_scene = true },
                { id = "take_notes",    label = "Pocket the bootlegger holotape", enabled = true, closes_scene = true },
                { id = "close",         label = "Step back from the ledger", enabled = true, closes_scene = true },
            },
        },
    })
    if ok and scene_id then
        GSRat.active_scene = scene_id
        GSRat.ledger_read = true
        GSRat.save()
    end
end
