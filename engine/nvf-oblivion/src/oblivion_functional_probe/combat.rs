//! Correlate player casts and impacts using their spell IDs.
use super::*;
use crate::oblivion_combat::{OblivionArrowImpact, OblivionArrowSpawnRequest};
use crate::oblivion_magic::{
    OblivionMagicImpactEvent, OblivionMagicRuntime, OblivionSpellCastRequest,
};
use fnv_game::oblivion_magic::{MagicSchool, OblivionMagicData, SpellDef};

/// Prefer standard playable spells, then affordable known and loaded spells.
fn select_probe_spell<'a>(
    data: &'a OblivionMagicData,
    known: &[FormId],
    school: &str,
) -> Option<&'a SpellDef> {
    let matches_school = |s: &&SpellDef| {
        (10..=60).contains(&s.cost)
            && s.spell_type == fnv_game::oblivion_magic::SpellType::Spell
            && s.effects
                .first()
                .and_then(|e| data.effect_by_sig(e.effect_sig))
                .is_some_and(|m| format!("{:?}", m.school) == school)
    };
    // [observed: Remastered Oblivion.esm SPEL EDID/SPIT scan] Real costs
    // 43, 11, 10 and 45. Flash Bolt exercises projectile impact on the rat.
    let preferred = match school {
        "Destruction" => "StandardFireDamageTarget2Apprentice",
        "Restoration" => "StandardRestoreHealth1Novice",
        "Alteration" => "StandardShield1Novice",
        "Conjuration" => "StandardSummonSkeletonApprentice",
        _ => return None,
    };
    data.spells.values().filter(matches_school).min_by_key(|s| {
        (!s.edid.eq_ignore_ascii_case(preferred), !known.contains(&s.form_id), s.cost, s.form_id.0)
    })
}

/// Ensures the player can honestly execute the requested school cast through the
/// real `live_cast_and_summon_hotkeys` -> `cast_oblivion_spell` pipeline:
/// - closes any open menus so `PlayState::Playing` and `world_unheld` are true;
/// - ensures a real `Oblivion.esm` spell for `school` is in `known_spells`;
/// - ensures sufficient magicka and mastery for that real spell;
/// - wounds the player before `cast_Restoration` so healing produces `hp_delta > 0`;
/// - stages a real `CreatureRat` ahead if needed for `cast_Destruction`.
pub(super) fn prepare(world: &mut World, id: &str) {
    let Some(school) = id.strip_prefix("cast_") else {
        return;
    };
    super::close_all_menus(world);
    let Some(data) = world
        .get_resource::<OblivionMagicRuntime>()
        .and_then(|m| m.data.clone())
    else {
        warn!("functional probe: {id} skipped, OblivionMagicRuntime data not loaded");
        return;
    };
    let known = world
        .get_resource::<nvf_play::script::ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
        .map(|o| o.known_spells.clone())
        .unwrap_or_default();
    let Some(spell) = select_probe_spell(&data, &known, school).cloned() else {
        warn!("functional probe: {id} found no spell in school {school}");
        return;
    };
    let dom_school = spell
        .effects
        .first()
        .and_then(|e| data.effect_by_sig(e.effect_sig))
        .map(|m| m.school)
        .unwrap_or(MagicSchool::Destruction);
    let req_skill = match spell.mastery {
        fnv_game::oblivion_rpg::MasteryTier::Novice => 5,
        fnv_game::oblivion_rpg::MasteryTier::Apprentice => 25,
        fnv_game::oblivion_rpg::MasteryTier::Journeyman => 50,
        fnv_game::oblivion_rpg::MasteryTier::Expert => 75,
        fnv_game::oblivion_rpg::MasteryTier::Master => 100,
    };
    let needed_mp = (spell.cost as f32).max(40.0) + 10.0;
    let player_pos = world
        .get_resource::<nvf_play::player::Player>()
        .map(|p| (p.feet, p.heading));
    let staged_rat = super::interactions::live(world, |g| {
        if let Some(o) = g.player.oblivion.as_mut() {
            if !o.known_spells.contains(&spell.form_id) {
                o.known_spells.push(spell.form_id);
            }
            let sk = dom_school.as_skill();
            if o.skill(sk) < req_skill {
                o.skills[sk.index()] = req_skill;
            }
            let max_mp = o.max_magicka();
            if max_mp < needed_mp {
                o.magicka_bonus += needed_mp - max_mp;
            }
            o.magicka = o.max_magicka();
            if school == "Restoration" {
                let target_hp = (o.max_health * 0.5).max(1.0);
                if o.health > target_hp {
                    o.health = target_hp;
                }
            }
        }
        if school == "Destruction" {
            let (feet, heading) = player_pos?;
            let (s, c) = heading.sin_cos();
            let rat_base = g.world.forms.by_edid("CreatureRat")?;
            let cell = g.world.peek(FormId::PLAYER_REF)?.cell?;
            let actor = g
                .world
                .place(
                    rat_base,
                    Some(cell),
                    [feet[0] + s * 110., feet[1] + c * 110., feet[2]],
                    [0.; 3],
                    1,
                )
                .ok()?;
            return Some((actor, [feet[0] + s * 110., feet[1] + c * 110., feet[2]]));
        }
        None
    })
    .flatten();
    if let Some((rat, pos)) = staged_rat {
        world.write_message(nvf_play::RefChanged::new(rat.0));
        if let Some(mut p) = world.get_resource_mut::<nvf_play::player::Player>() {
            let (h, pitch) = nvf_play::dialogue_look::aim(p.eye(), [pos[0], pos[1], pos[2] + 32.]);
            p.heading = h;
            p.pitch = pitch;
        }
    }
    if let Some(mut menu) = world.get_resource_mut::<crate::oblivion_menu::OblivionMenuState>() {
        menu.active_spell = Some(spell.form_id);
    }
}

pub(super) fn keys(
    r: Option<Res<ProbeRunner>>,
    play: Option<Res<State<nvf_play::PlayState>>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    runtime: Option<Res<OblivionMagicRuntime>>,
    menu: Option<ResMut<crate::oblivion_menu::OblivionMenuState>>,
    mut sent: Local<bool>,
) {
    if std::mem::take(&mut *sent) {
        keys.release(KeyCode::KeyC);
    }
    let Some(r) = r.filter(|r| {
        r.stage == StepStage::Drive
            && !r.step_fields.contains_key("spell")
            && (r.ticks == 0 || (r.ticks <= 30 && r.ticks % 10 == 0))
    }) else {
        return;
    };
    if play.is_some_and(|p| *p.get() != nvf_play::PlayState::Playing) {
        return;
    }
    let Some(school) = r.request.steps[r.cursor].id.strip_prefix("cast_") else {
        return;
    };
    let Some(data) = runtime.as_deref().and_then(|m| m.data.as_ref()) else {
        return;
    };
    let Some(mut menu) = menu else { return };
    if let Some(spell) = select_probe_spell(data, &r.before.spells, school) {
        menu.active_spell = Some(spell.form_id);
        keys.press(KeyCode::KeyC);
        *sent = true;
    } else if r.ticks == 0 {
        warn!("functional probe: cast_{school} has no castable spell");
    }
}

pub(super) fn results(
    r: Option<ResMut<ProbeRunner>>,
    mut casts: MessageReader<OblivionSpellCastRequest>,
    mut impacts: MessageReader<OblivionMagicImpactEvent>,
    mut arrows: MessageReader<OblivionArrowSpawnRequest>,
    mut hits: MessageReader<OblivionArrowImpact>,
) {
    let Some(mut r) = r.filter(|r| r.stage == StepStage::Drive) else {
        casts.clear();
        impacts.clear();
        arrows.clear();
        hits.clear();
        return;
    };
    let id = &r.request.steps[r.cursor].id;
    if id.starts_with("cast_") {
        for e in casts.read().filter(|e| e.caster == FormId::PLAYER_REF) {
            r.step_fields
                .insert("school".into(), json!(format!("{:?}", e.school)));
            r.step_fields.insert("spell".into(), json!(e.spell_id.0));
        }
        for e in impacts.read() {
            if e.caster != FormId::PLAYER_REF
                || r.step_fields.get("spell") != Some(&json!(e.spell_id.0))
            {
                continue;
            }
            r.step_fields
                .insert("hp_delta".into(), json!(e.outcome.target_health_delta));
            r.step_fields.insert(
                "altered".into(),
                json!(e.outcome.effective_magnitude > 0. && e.outcome.kind.is_some()),
            );
        }
    } else if id == "release" {
        if arrows.read().count() > 0 {
            r.step_fields.insert("projectile".into(), json!(true));
        }
        for e in hits.read() {
            r.step_fields
                .insert("hit".into(), json!(e.target.is_some() && e.damage > 0.));
            r.step_fields
                .insert("impact_damage".into(), json!(e.damage));
        }
    }
}

#[cfg(test)]
#[test]
fn select_probe_spell_prefers_known_and_falls_back_to_school_spell() {
    use fnv_game::oblivion_magic::{CastDelivery, EffectItemDef, OblivionMagicEffectDef, SpellType};
    use fnv_game::oblivion_rpg::MasteryTier;
    let mut data = OblivionMagicData::default();
    for (fid, edid, sig, school) in [
        (0x1872, "FIDG", *b"FIDG", MagicSchool::Destruction),
        (0x188c, "REHE", *b"REHE", MagicSchool::Restoration),
        (0x189c, "SHLD", *b"SHLD", MagicSchool::Alteration),
        (0x18bc, "ZSKE", *b"ZSKE", MagicSchool::Conjuration),
    ] {
        data.magic_effects_by_sig.insert(sig, FormId(fid));
        data.magic_effects.insert(
            FormId(fid),
            OblivionMagicEffectDef {
                form_id: FormId(fid),
                edid: edid.into(),
                sig,
                name: edid.into(),
                description: String::new(),
                model_path: String::new(),
                icon_path: String::new(),
                flags: 0,
                base_cost: 1.0,
                associated_item: FormId(0),
                school,
                resist_value: -1,
                counter_effect_count: 0,
                counter_effects: Vec::new(),
                light_id: FormId(0),
                projectile_speed: 0.0,
                enchant_effect_id: FormId(0),
                enchant_shader_id: FormId(0),
                casting_sound_id: FormId(0),
                bolt_sound_id: FormId(0),
                hit_sound_id: FormId(0),
                area_sound_id: FormId(0),
                ce_enchant_factor: 1.0,
                ce_barter_factor: 1.0,
            },
        );
    }
    let mk = |fid, edid: &str, sig, cost, delivery| SpellDef {
        form_id: FormId(fid),
        edid: edid.into(),
        name: edid.into(),
        spell_type: SpellType::Spell,
        cost,
        mastery: MasteryTier::Novice,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: sig,
            magnitude: 10,
            area: 0,
            duration: 10,
            delivery,
            actor_value: -1,
        }],
    };
    data.spells.insert(
        FormId(0xa97df),
        mk(0xa97df, "Flare", *b"FIDG", 11, CastDelivery::OnTarget),
    );
    data.spells.insert(
        FormId(0x27442),
        mk(0x27442, "Heal", *b"REHE", 14, CastDelivery::OnSelf),
    );
    data.spells.insert(
        FormId(0xa97a7),
        mk(0xa97a7, "Protect", *b"SHLD", 10, CastDelivery::OnSelf),
    );
    data.spells.insert(
        FormId(0xaa05f),
        mk(0xaa05f, "SummonSkel", *b"ZSKE", 45, CastDelivery::OnSelf),
    );
    for cost in [0, 9, 61, 151] {
        data.spells.insert(
            FormId(cost),
            mk(cost, "Excluded", *b"REHE", cost, CastDelivery::OnSelf),
        );
    }
    let known = [
        FormId(0xa97df),
        FormId(0),
        FormId(9),
        FormId(61),
        FormId(151),
    ];
    assert_eq!(
        select_probe_spell(&data, &known, "Destruction").unwrap().form_id,
        FormId(0xa97df)
    );
    assert_eq!(
        select_probe_spell(&data, &known, "Restoration").unwrap().form_id,
        FormId(0x27442)
    );
    assert_eq!(
        select_probe_spell(&data, &known, "Alteration").unwrap().form_id,
        FormId(0xa97a7)
    );
    assert_eq!(
        select_probe_spell(&data, &known, "Conjuration").unwrap().form_id,
        FormId(0xaa05f)
    );
}

/// The restore system rehydrates render summons from the casting state.
/// Clear both copies before despawning every player-owned render root.
pub(super) fn dismiss_summons(world: &mut World) {
    use crate::magic_render::ActiveOblivionSummons;
    if let Some(mut magic) = world.get_resource_mut::<OblivionMagicRuntime>() {
        magic.state.active_summon = None;
        magic.active_summon = None;
    }
    let mut roots = Vec::new();
    if let Some(mut active) = world.get_resource_mut::<ActiveOblivionSummons>() {
        active.entries.retain(|(caster, _, _), entry| {
            if *caster != FormId::PLAYER_REF {
                return true;
            }
            roots.push(entry.entity);
            false
        });
    }
    info!(
        "functional probe: dismissing {} player summons",
        roots.len()
    );
    for entity in roots {
        if let Ok(e) = world.get_entity_mut(entity) {
            e.despawn();
        }
    }
}

#[test]
fn dismissal_removes_all_player_summon_roots() {
    use crate::magic_render::{ActiveOblivionSummons, ActiveSummonEntry};
    let mut world = World::new();
    let mut active = ActiveOblivionSummons::default();
    let mut roots = Vec::new();
    for id in 1..=3 {
        let caster = if id == 3 {
            FormId(9)
        } else {
            FormId::PLAYER_REF
        };
        let entity = world.spawn_empty().id();
        roots.push(entity);
        active.insert(
            (caster, FormId(id), FormId(4)),
            ActiveSummonEntry {
                entity,
                remaining_secs: 10.,
            },
        );
    }
    world.insert_resource(active);
    dismiss_summons(&mut world);
    assert_eq!(world.resource::<ActiveOblivionSummons>().entries.len(), 1);
    assert!(world.get_entity(roots[0]).is_err());
    assert!(world.get_entity(roots[1]).is_err());
    assert!(world.get_entity(roots[2]).is_ok());
}

#[test]
fn destruction_projectile_speed_and_results_emit_hp_delta() {
    use fnv_game::oblivion_magic::{
        resolve_delivery, CastDelivery, EffectExecOutcome, EffectItemDef, OblivionMagicEffectDef,
        DEFAULT_PROJECTILE_SPEED,
    };
    // Real Oblivion.esm FIDG stores projectile_speed = 1.0 (a multiplier on fMagicProjectileBaseSpeed).
    let fidg = OblivionMagicEffectDef {
        form_id: FormId(0x1872),
        edid: "FIDG".into(),
        sig: *b"FIDG",
        name: "Fire Damage".into(),
        description: String::new(),
        model_path: String::new(),
        icon_path: String::new(),
        flags: 0,
        base_cost: 1.0,
        associated_item: FormId(0),
        school: MagicSchool::Destruction,
        resist_value: -1,
        counter_effect_count: 0,
        counter_effects: Vec::new(),
        light_id: FormId(0),
        projectile_speed: 1.0,
        enchant_effect_id: FormId(0),
        enchant_shader_id: FormId(0),
        casting_sound_id: FormId(0),
        bolt_sound_id: FormId(0),
        hit_sound_id: FormId(0),
        area_sound_id: FormId(0),
        ce_enchant_factor: 1.0,
        ce_barter_factor: 1.0,
    };
    let eff = EffectItemDef {
        effect_sig: *b"FIDG",
        magnitude: 20,
        area: 0,
        duration: 0,
        delivery: CastDelivery::OnTarget,
        actor_value: -1,
    };
    let spec = resolve_delivery(&eff, Some(&fidg), false);
    assert!(
        (spec.projectile_speed - DEFAULT_PROJECTILE_SPEED).abs() < 1e-4,
        "expected multiplier 1.0 -> {DEFAULT_PROJECTILE_SPEED} u/s, got {}",
        spec.projectile_speed
    );

    // Verify combat::results records school, spell, hp_delta = -20.0, and altered = true.
    let mut app = App::new();
    app.add_message::<OblivionSpellCastRequest>()
        .add_message::<OblivionMagicImpactEvent>()
        .add_message::<OblivionArrowSpawnRequest>()
        .add_message::<OblivionArrowImpact>()
        .add_systems(Update, results);
    let mut runner = ProbeRunner::new(ProofRequest {
        version: 1,
        run: "unit".into(),
        phase: "functional".into(),
        steps: vec![ProofStep {
            id: "cast_Destruction".into(),
            action: String::new(),
            after: None,
        }],
    });
    runner.stage = StepStage::Drive;
    app.insert_resource(runner);
    let spell_id = FormId(0x000A_97E0);
    app.world_mut().write_message(OblivionSpellCastRequest {
        caster: FormId::PLAYER_REF,
        spell_id,
        school: MagicSchool::Destruction,
        delivery: CastDelivery::OnTarget,
        perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
        clip_path: "",
        cast_sound_path: String::new(),
        magicka_cost: 43.0,
    });
    app.world_mut().write_message(OblivionMagicImpactEvent {
        caster: FormId::PLAYER_REF,
        target: FormId(0x5555),
        spell_id,
        position: [0.0; 3],
        effect_sig: *b"FIDG",
        school: MagicSchool::Destruction,
        nif_path: String::new(),
        efsh: None,
        hit_sound_path: String::new(),
        area_sound_path: String::new(),
        outcome: EffectExecOutcome {
            kind: Some(fnv_game::oblivion_magic::MgefKind::FireDamage),
            effective_magnitude: 20.0,
            target_health_delta: -20.0,
            ..Default::default()
        },
    });
    app.update();
    let fields = &app.world().resource::<ProbeRunner>().step_fields;
    assert_eq!(fields.get("school"), Some(&json!("Destruction")));
    assert_eq!(fields.get("spell"), Some(&json!(spell_id.0)));
    assert_eq!(fields.get("hp_delta"), Some(&json!(-20.0)));
    assert_eq!(fields.get("altered"), Some(&json!(true)));
}
