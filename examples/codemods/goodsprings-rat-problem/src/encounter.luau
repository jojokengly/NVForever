-- Cellar encounter: Oblivion-homage docile pet Mole Rats, Nightstalker breach, VATS parts & adaptive stems

GSRatEncounter = {}

function GSRatEncounter.start_music(combat_weight)
    if not radio_audio then return end
    local exp_w = combat_weight > 0.5 and 0.15 or 0.90
    local cbt_w = combat_weight > 0.5 and 0.90 or 0.0
    if not GSRat.music_handle then
        local ok, h = pcall(radio_audio.set_music_stems, {
            key = "gs_cellar_adaptive_music",
            crossfade_ms = 900,
            volume = 0.72,
            stems = {
                { name = "explore", asset = "assets/audio/stem_explore.ogg", weight = exp_w },
                { name = "combat",  asset = "assets/audio/stem_combat.ogg",  weight = cbt_w },
            },
        })
        if ok and h then
            GSRat.music_handle = h
        end
    else
        pcall(radio_audio.update_music_stem_weights, GSRat.music_handle, {
            { "explore", exp_w },
            { "combat",  cbt_w },
        }, 900)
    end
end

function GSRatEncounter.stop_music()
    if GSRat.music_handle and radio_audio then
        pcall(radio_audio.clear_music_stems, GSRat.music_handle, 800)
        GSRat.music_handle = nil
    end
end

function GSRatEncounter.on_enter_cellar()
    GSRatEncounter.start_music(0.0)

    -- Spawn Trudy's 3 docile "pet" Mole Rats (Oblivion Arvena Thelas homage!)
    if GSRat.rats_killed == 0 and next(GSRat.pet_rats) == nil then
        local rat_base = GSRat.resolve_form("CrMoleRat")
            or GSRat.resolve_form("CrMoleRat01")
            or GSRat.resolve_form("CrMoleRatBaby")
            or GSRat.resolve_form("CrGiantRat")
            or GSRat.resolve_form("CrMoleRat02")
        if rat_base then
            local count = 0
            for i, pos in ipairs(GSRat.RAT_SPOTS) do
                local ok, res = pcall(content.spawn_world_ref, {
                    base = rat_base,
                    position = pos,
                    scale = 1.0,
                })
                if ok and res and res.ref_id and res.ref_id ~= 0 then
                    local ref_id = res.ref_id
                    -- Make Trudy's pet mole rats 100% docile/friendly (remove hostile MoleRatFaction + Aggression 0!)
                    pcall(actors.set_av, ref_id, "Aggression", 0)
                    pcall(ai_patrols.set_aggression, { name = "gs_pet_rat_" .. i, priority = 90 }, ref_id, 0)
                    local mr_fac = GSRat.resolve_form("MoleRatFaction")
                    if mr_fac then
                        pcall(script.call, "RemoveFromFaction", ref_id, { { form = mr_fac } })
                    end
                    local gs_fac = GSRat.resolve_form("GoodspringsFaction") or GSRat.resolve_form("PlayerFaction")
                    if gs_fac then
                        pcall(script.call, "AddToFaction", ref_id, { { form = gs_fac }, 0 })
                    end
                    pcall(script.call, "StopCombat", ref_id, {})
                    pcall(ai_patrols.order_sandbox, ref_id, pos, 95.0)
                    GSRat.pet_rats[ref_id] = true
                    count = count + 1
                end
            end
            log.info(string.format("[goodsprings-rat-problem] Spawned %d docile pet mole rats (base=0x%X)", count, rat_base))
        else
            log.warn("[goodsprings-rat-problem] Could not resolve any MoleRat EditorID!")
        end
    end
end

function GSRatEncounter.play_breach_cutscene()
    if not camera_cinematic then return end
    pcall(camera_cinematic.play_cutscene, {
        key = "gs_cellar_breach_reveal",
        duration_secs = 4.0,
        letterbox = true,
        body_visibility = "hide-third-person",
        skippable = true,
        lock_movement = true,
        priority = 20,
        camera_track = {
            {
                time_secs = 0.0,
                position = GSRat.vec(0, 120, 125),
                look_at = GSRat.vec(0, 380, 95),
                fov_deg = 68.0,
                roll_deg = 0.0,
            },
            {
                time_secs = 2.0,
                position = GSRat.vec(-45, 310, 115),
                look_at = GSRat.vec(0, 680, 75),
                fov_deg = 60.0,
                roll_deg = 0.0,
            },
            {
                time_secs = 4.0,
                position = GSRat.vec(35, 220, 120),
                look_at = GSRat.vec(0, 560, 85),
                fov_deg = 66.0,
                roll_deg = 0.0,
            },
        },
    })
end

function GSRatEncounter.spawn_predator()
    if GSRat.predator_dead or GSRat.predator_ref then
        return
    end
    local stalker_base = GSRat.resolve_form("CrNightstalker") or GSRat.resolve_form("CrMoleRat")
    if not stalker_base then
        return
    end
    local ok, res = pcall(content.spawn_world_ref, {
        base = stalker_base,
        position = GSRat.NIGHTSTALKER_POS,
        scale = 1.0,
    })
    if ok and res and res.ref_id and res.ref_id ~= 0 then
        local ref_id = res.ref_id
        GSRat.predator_ref = ref_id
        pcall(actors.start_combat, ref_id, GSRat.PLAYER)

        -- Attach 2 custom API 0.4 VATS weak points onto the Tunnel Nightstalker
        if combat_vats then
            local ok1, p1 = pcall(combat_vats.register_vats_part, { kind = "actor-ref", id = ref_id }, {
                part_id = "venom_sac",
                display_name = "Swollen Venom Sac",
                bone_or_node = "Bip01 Head",
                local_offset = GSRat.vec(0, 12, -6),
                hit_radius = 18.0,
                hit_chance_mod = -10.0,
                damage_mult = 2.25,
                max_hp = 65.0,
                destructible = true,
            })
            if ok1 and p1 then table.insert(GSRat.vats_parts, p1) end

            local ok2, p2 = pcall(combat_vats.register_vats_part, { kind = "actor-ref", id = ref_id }, {
                part_id = "scarred_flank",
                display_name = "Scarred Flank",
                bone_or_node = "Bip01 Spine1",
                local_offset = GSRat.vec(14, 0, 4),
                hit_radius = 22.0,
                hit_chance_mod = 5.0,
                damage_mult = 1.65,
                max_hp = 85.0,
                destructible = true,
            })
            if ok2 and p2 then table.insert(GSRat.vats_parts, p2) end
        end
    end
end

function GSRatEncounter.on_wall_breached()
    if GSRat.wall_breached then
        return
    end
    GSRat.wall_breached = true
    GSRat.save()

    GSRat.notify("The old brick partition collapses — revealing a hidden pre-War bootlegger tunnel!")
    GSRatEncounter.play_breach_cutscene()
    GSRatEncounter.spawn_predator()
    GSRatEncounter.start_music(1.0)
    GSRatQuest.on_wall_breached()
end

function GSRatEncounter.on_actor_death(victim_ref)
    if GSRat.pet_rats[victim_ref] then
        GSRat.pet_rats[victim_ref] = nil
        GSRat.rats_killed = GSRat.rats_killed + 1
        GSRat.save()
        if GSRat.rats_killed == 1 then
            GSRat.notify("Wait... that mole rat wasn't even hostile. Trudy is NOT going to be happy.")
        end
        GSRatQuest.on_pet_rat_killed()
    elseif GSRat.predator_ref and victim_ref == GSRat.predator_ref then
        GSRat.predator_dead = true
        GSRat.predator_ref = nil
        GSRat.save()
        GSRatEncounter.start_music(0.0)
        GSRat.notify("The Tunnel Nightstalker is dead. Report back to Trudy at the Prospector Saloon.")
        GSRatQuest.on_predator_killed()
    end
end
