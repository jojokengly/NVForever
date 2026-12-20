//! Hermetic Native TTW Character Passport, cross-game portable items, 14-skill
//! preservation (Big Guns <-> Survival), perk mapping, and ruleset toggle tests.

mod common;

use common::{record, sub, tes4, top, z};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::{BIG_GUNS, SURVIVAL};
use fnv_game::chargen::{Look, SpecialSheet};
use fnv_game::dual_wasteland::{
    apply_passport, apply_returning_companions, dismiss_cross_game_companion, export_passport,
    PortableModelInfo, CAPS_FORM,
};
use fnv_game::experience;
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_install::{DualRuleset, GameKind};
use fnv_save::{is_cross_game_companion_base, is_cross_game_companion_ref, is_cross_game_form, PortableItemKind};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

fn player_npc() -> Vec<u8> {
    let data = [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat();
    record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player")), sub(b"DATA", data)])
}

fn race_rec(fid: u32, edid: &str) -> Vec<u8> {
    record(b"RACE", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FULL", z(edid))])
}

fn perk_rec(fid: u32, edid: &str) -> Vec<u8> {
    record(b"PERK", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FULL", z(edid))])
}

fn misc_rec(fid: u32, edid: &str, name: &str, value: i32, weight: f32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&value.to_le_bytes());
    data.extend_from_slice(&weight.to_le_bytes());
    record(
        b"MISC",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn weap_rec(fid: u32, edid: &str, name: &str, value: i32, health: i32, weight: f32, damage: i16) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&value.to_le_bytes());
    data.extend_from_slice(&health.to_le_bytes());
    data.extend_from_slice(&weight.to_le_bytes());
    data.extend_from_slice(&damage.to_le_bytes());
    data.push(24); // clip size
    record(
        b"WEAP",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn armo_rec(fid: u32, edid: &str, name: &str, value: i32, health: i32, weight: f32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&value.to_le_bytes());
    data.extend_from_slice(&health.to_le_bytes());
    data.extend_from_slice(&weight.to_le_bytes());
    let bmdt = [0x04u32.to_le_bytes(), 0u32.to_le_bytes()].concat(); // Upper Body
    record(
        b"ARMO",
        0,
        fid,
        &[
            sub(b"EDID", z(edid)),
            sub(b"FULL", z(name)),
            sub(b"DATA", data),
            sub(b"BMDT", bmdt),
        ],
    )
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn build_fixture(master_name: &str, bytes: Vec<u8>) -> Fixture {
    let plugin = Plugin::parse(&bytes, master_name.into()).unwrap();
    let plugins = vec![plugin];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let table_json: Json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let table = FunctionTable::load(&path).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &table_json, &refs);
    Fixture { data, forms, refs }
}

fn fo3_plugin() -> Vec<u8> {
    let miscs = [
        misc_rec(0x0000_000F, "Caps001", "Bottle Cap", 1, 0.0),
        misc_rec(0x0000_000A, "BobbyPin", "Bobby Pin", 1, 0.0),
    ]
    .concat();
    let weaps = weap_rec(0x0000_080B, "WeapChineseAssaultRifle", "Chinese Assault Rifle", 500, 125, 7.0, 11);
    let armos = armo_rec(0x0001_CBDC, "ArmorVault101Suit", "Vault 101 Jumpsuit", 20, 100, 1.0);
    let perks = [
        perk_rec(0x0003_1DE2, "BloodyMess"),
        perk_rec(0x0003_1DBC, "SizeMatters"),
        perk_rec(0x0003_1DD9, "FO3OnlyUniquePerk"),
    ]
    .concat();
    [
        tes4(),
        top(b"NPC_", &player_npc()),
        top(b"RACE", &race_rec(0x0000_0019, "Caucasian")),
        top(b"MISC", &miscs),
        top(b"WEAP", &weaps),
        top(b"ARMO", &armos),
        top(b"PERK", &perks),
    ]
    .concat()
}

fn fnv_plugin() -> Vec<u8> {
    let miscs = [
        misc_rec(0x0000_000F, "Caps001", "Bottle Cap", 1, 0.0),
        misc_rec(0x0000_000A, "BobbyPin", "Bobby Pin", 1, 0.0),
    ]
    .concat();
    let weaps = weap_rec(0x000E_9C3B, "WeapNVServiceRifle", "Service Rifle", 520, 200, 8.5, 18);
    let perks = [
        perk_rec(0x0009_4EBA, "BloodyMess"),
        perk_rec(0x0013_5EC4, "Heavyweight"),
    ]
    .concat();
    [
        tes4(),
        top(b"NPC_", &player_npc()),
        top(b"RACE", &race_rec(0x0000_0019, "Caucasian")),
        top(b"MISC", &miscs),
        top(b"WEAP", &weaps),
        top(b"PERK", &perks),
    ]
    .concat()
}

#[test]
fn dc_to_mojave_to_dc_roundtrip_preserves_skills_perks_caps_and_cross_game_items() {
    let fo3_fx = build_fixture("Fallout3.esm", fo3_plugin());
    let fnv_fx = build_fixture("FalloutNV.esm", fnv_plugin());

    // 1. Start in Capital Wasteland (Fallout 3).
    let mut fo3_game = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert!(fo3_game.is_fallout3());
    fo3_game.player.name = Some("Lone Wanderer".into());
    fo3_game.player.female = Some(true);
    fo3_game.player.level = Some(12);
    fo3_game.player.xp = 9800.0;
    fo3_game.player.power_armor = true;
    fo3_game.player.look = Some(Look {
        race: FormId(0x0000_0019),
        female: true,
        hair: None,
        hair_color: Some([40, 25, 15]),
        eyes: None,
        head_parts: Vec::new(),
        fggs: vec![0.25; 50],
        fgga: vec![-0.1; 30],
        fgts: vec![0.5; 50],
    });
    // Set SPECIAL S=8, I=9.
    SpecialSheet::new([8, 5, 5, 5, 9, 5, 5]).apply(&mut fo3_game);
    // Set BOTH Big Guns (33) and Survival (44) so round-trip proves 0 loss of either.
    fo3_game.player.skill_points.insert(BIG_GUNS, 42.0);
    fo3_game.player.skill_points.insert(SURVIVAL, 17.0);
    fo3_game.player.tag_skills.insert(BIG_GUNS);
    fo3_game.player.tag_skills.insert(SURVIVAL);
    fo3_game
        .extra
        .entry(FormId::PLAYER_REF)
        .or_default()
        .av_permanent
        .insert(BIG_GUNS, 10.0);
    // Perks: shared (BloodyMess), alias-mapped (SizeMatters -> Heavyweight), and FO3-only.
    fo3_game.player.perks.insert(FormId(0x0003_1DE2), 1);
    fo3_game.player.perks.insert(FormId(0x0003_1DBC), 2);
    fo3_game.player.perks.insert(FormId(0x0003_1DD9), 1);
    // Caps + native-shared BobbyPin + FO3-only Chinese Assault Rifle & Vault 101 Jumpsuit.
    fo3_game.world.add_item(FormId::PLAYER_REF, CAPS_FORM, 1337).unwrap();
    fo3_game.world.add_item(FormId::PLAYER_REF, FormId(0x0000_000A), 12).unwrap();
    fo3_game.world.add_item(FormId::PLAYER_REF, FormId(0x0000_080B), 1).unwrap();
    fo3_game.world.add_item(FormId::PLAYER_REF, FormId(0x0001_CBDC), 1).unwrap();
    let _ = fo3_game.world.equip(FormId::PLAYER_REF, FormId(0x0001_CBDC));

    let passport_to_nv = export_passport(
        &mut fo3_game,
        "dw-roundtrip-01",
        GameKind::FalloutNV,
        DualRuleset::Native,
        3600.0,
        14.0,
        &[],
        &[],
        |fid| {
            if fid == FormId(0x0000_080B) {
                PortableModelInfo {
                    weapon_model: Some("meshes\\weapons\\2handautomatic\\chineseassaultrifle.nif".into()),
                    weapon_first_person_model: Some("meshes\\weapons\\2handautomatic\\1stpersonchineseassaultrifle.nif".into()),
                    weapon_anim_type: Some("Rifle - Automatic (2 Hand)".into()),
                    weapon_hand_grip: Some(2),
                    weapon_clip_size: 24,
                    ..Default::default()
                }
            } else if fid == FormId(0x0001_CBDC) {
                PortableModelInfo {
                    armor_worn_male: Some("meshes\\armor\\vaultsuit101\\outfitm.nif".into()),
                    armor_worn_female: Some("meshes\\armor\\vaultsuit101\\outfitf.nif".into()),
                    ..Default::default()
                }
            } else {
                PortableModelInfo::default()
            }
        },
    );
    assert_eq!(passport_to_nv.caps, 1337);
    assert_eq!(passport_to_nv.skill_points.get(&BIG_GUNS), Some(&42.0));
    assert_eq!(passport_to_nv.skill_points.get(&SURVIVAL), Some(&17.0));

    // 2. Arrive in Mojave Wasteland (Fallout: New Vegas).
    let mut fnv_game = Game::new(
        &fnv_fx.data,
        World::new(&fnv_fx.forms, &fnv_fx.refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert!(!fnv_game.is_fallout3());
    let applied_nv = apply_passport(&mut fnv_game, &passport_to_nv, &[], &[]);
    assert_eq!(applied_nv.caps, 1337);
    assert_eq!(applied_nv.applied_native_items, 1, "BobbyPin maps to native FNV FormID");
    assert_eq!(applied_nv.cross_game_bindings.len(), 2, "Chinese Assault Rifle + Vault 101 Jumpsuit projected");
    assert_eq!(applied_nv.mapped_perks, 2, "BloodyMess direct + SizeMatters->Heavyweight alias");
    assert_eq!(applied_nv.deferred_perks, 1, "FO3OnlyUniquePerk preserved in foreign_perks");

    assert_eq!(fnv_game.player.name.as_deref(), Some("Lone Wanderer"));
    assert_eq!(fnv_game.player.level, Some(12));
    assert_eq!(fnv_game.player.xp, 9800.0);
    assert!(fnv_game.player.power_armor);
    let fnv_special = SpecialSheet::of_player(&mut fnv_game).values;
    assert_eq!(fnv_special[0], 8);
    assert_eq!(fnv_special[4], 9);
    // Big Guns AND Survival both preserved in Mojave!
    assert_eq!(fnv_game.player.skill_points.get(&BIG_GUNS), Some(&42.0));
    assert_eq!(fnv_game.player.skill_points.get(&SURVIVAL), Some(&17.0));
    assert!(fnv_game.player.tag_skills.contains(&BIG_GUNS));
    assert!(fnv_game.player.tag_skills.contains(&SURVIVAL));
    assert_eq!(fnv_game.extra[&FormId::PLAYER_REF].av_permanent.get(&BIG_GUNS), Some(&10.0));
    assert_eq!(fnv_game.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().count(CAPS_FORM), 1337);

    // Cross-game items are registered in [0xFE7D_0000, 0xFE7E_0000) and present in inventory + FormStore + GameData.
    for binding in &applied_nv.cross_game_bindings {
        assert!(is_cross_game_form(binding.form_id));
        let fid = FormId(binding.form_id);
        assert_eq!(fnv_game.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().count(fid), 1);
        assert!(fnv_game.world.forms.get(fid).is_some());
        assert!(fnv_game.data.sig(fid).is_some());
    }
    let suit_binding = applied_nv
        .cross_game_bindings
        .iter()
        .find(|b| b.item.kind == PortableItemKind::Armor)
        .unwrap();
    assert!(fnv_game.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().is_equipped(FormId(suit_binding.form_id)));

    // Pick up a Mojave-only Service Rifle & spend more Survival points + earn caps in Mojave.
    fnv_game.world.add_item(FormId::PLAYER_REF, FormId(0x000E_9C3B), 1).unwrap();
    fnv_game.world.add_item(FormId::PLAYER_REF, CAPS_FORM, 500).unwrap();
    fnv_game.player.skill_points.insert(SURVIVAL, 35.0);

    // 3. Travel back Mojave -> Capital Wasteland (Fallout 3).
    let passport_to_dc = export_passport(
        &mut fnv_game,
        "dw-roundtrip-01",
        GameKind::Fallout3,
        DualRuleset::Native,
        5400.0,
        14.0,
        &applied_nv.cross_game_bindings,
        &applied_nv.cross_game_companions,
        |fid| {
            if fid == FormId(0x000E_9C3B) {
                PortableModelInfo {
                    weapon_model: Some("meshes\\weapons\\2handautomatic\\servicerifle.nif".into()),
                    weapon_anim_type: Some("Rifle - Ballistic (2 Hand)".into()),
                    weapon_clip_size: 20,
                    ..Default::default()
                }
            } else {
                PortableModelInfo::default()
            }
        },
    );
    assert_eq!(passport_to_dc.caps, 1837);
    assert_eq!(passport_to_dc.skill_points.get(&BIG_GUNS), Some(&42.0));
    assert_eq!(passport_to_dc.skill_points.get(&SURVIVAL), Some(&35.0));

    let applied_dc = apply_passport(&mut fo3_game, &passport_to_dc, &[], &[]);
    // Chinese Assault Rifle + Vault 101 Jumpsuit + BobbyPin all re-bound back to native FO3 FormIDs!
    assert_eq!(applied_dc.applied_native_items, 3);
    // Only the Mojave Service Rifle is cross-game in DC.
    assert_eq!(applied_dc.cross_game_bindings.len(), 1);
    assert_eq!(applied_dc.cross_game_bindings[0].item.edid, "WeapNVServiceRifle");
    assert_eq!(fo3_game.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().count(CAPS_FORM), 1837);
    assert_eq!(fo3_game.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().count(FormId(0x0000_080B)), 1);
    assert_eq!(fo3_game.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().count(FormId(0x0001_CBDC)), 1);
    // FO3-only perk restored cleanly on return!
    assert_eq!(fo3_game.player.perks.get(&FormId(0x0003_1DD9)), Some(&1));
    // Both Big Guns (42) and Survival (35) still intact!
    assert_eq!(fo3_game.player.skill_points.get(&BIG_GUNS), Some(&42.0));
    assert_eq!(fo3_game.player.skill_points.get(&SURVIVAL), Some(&35.0));
}

#[test]
fn unified_fnv_ruleset_switches_gameplay_rules_without_breaking_fo3_data_kind() {
    let fo3_fx = build_fixture("Fallout3.esm", fo3_plugin());
    let native = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert!(native.data.is_fallout3());
    assert!(native.is_fallout3());

    let unified = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        GameConfig { unified_fnv_rules: true, ..GameConfig::default() },
    );
    assert!(unified.data.is_fallout3(), "data kind stays Fallout3 for FO3 rendering/asset guards");
    assert!(!unified.is_fallout3(), "gameplay rules switch to Unified FNV Rules");
    // Unified level cap 50 override in dual-wasteland mode.
    let capped = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        GameConfig { dual_max_level: Some(50), ..GameConfig::default() },
    );
    assert_eq!(experience::max_level(&capped), 50);
}

#[test]
fn cross_wasteland_companions_traverse_dc_to_mojave_to_dc_and_dismiss_cleanly() {
    let fo3_fx = build_fixture("Fallout3.esm", fo3_plugin());
    let fnv_fx = build_fixture("FalloutNV.esm", fnv_plugin());

    let mut fo3_game = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        GameConfig::default(),
    );
    fo3_game.player.hardcore = Some(true);

    // Spawn Dogmeat (CREA) and Charon (NPC_) as active teammates in Fallout 3.
    let dogmeat_base = FormId(0x0006_A772);
    fo3_game.world.forms.upsert_runtime_base(fnv_sim::forms::BaseForm {
        id: dogmeat_base,
        sig: *b"CREA",
        edid: Some("Dogmeat".into()),
        name: Some("Dogmeat".into()),
        script: None,
        prompt: None,
        voice_filter: false,
        data: fnv_sim::forms::BaseData::Actor(fnv_sim::forms::ActorBase { entries: Vec::new(), attributes: None }),
    });
    fo3_game.data.upsert_runtime_form_meta(
        dogmeat_base,
        *b"CREA",
        Some("Dogmeat".into()),
        Some("Dogmeat".into()),
        Some(fnv_game::data::ActorDef { sig: *b"CREA", essential: true, base_health: 500, level_raw: 10, ..Default::default() }),
    );
    let dogmeat_ref = fo3_game.world.place(dogmeat_base, None, [100.0, 200.0, 0.0], [0.0; 3], 1).unwrap();
    fo3_game.extra.entry(dogmeat_ref).or_default().teammate = true;

    let charon_base = FormId(0x0001_56F6);
    fo3_game.world.forms.upsert_runtime_base(fnv_sim::forms::BaseForm {
        id: charon_base,
        sig: *b"NPC_",
        edid: Some("Charon".into()),
        name: Some("Charon".into()),
        script: None,
        prompt: None,
        voice_filter: false,
        data: fnv_sim::forms::BaseData::Actor(fnv_sim::forms::ActorBase { entries: Vec::new(), attributes: Some([7, 6, 7, 4, 5, 6, 5]) }),
    });
    fo3_game.data.upsert_runtime_form_meta(
        charon_base,
        *b"NPC_",
        Some("Charon".into()),
        Some("Charon".into()),
        Some(fnv_game::data::ActorDef { sig: *b"NPC_", essential: false, base_health: 220, level_raw: 12, ..Default::default() }),
    );
    let charon_ref = fo3_game.world.place(charon_base, None, [150.0, 200.0, 0.0], [0.0; 3], 1).unwrap();
    fo3_game.extra.entry(charon_ref).or_default().teammate = true;
    fo3_game.world.add_item(charon_ref, FormId(0x0000_080B), 1).unwrap();
    let _ = fo3_game.world.equip(charon_ref, FormId(0x0000_080B));

    // 1. Export passport DC -> Mojave with both companions!
    let p_to_nv = export_passport(
        &mut fo3_game,
        "dw-comp-01",
        GameKind::FalloutNV,
        DualRuleset::UnifiedFnv,
        1200.0,
        14.0,
        &[],
        &[],
        |fid| {
            if fid == dogmeat_base {
                PortableModelInfo {
                    actor_skeleton: Some("creatures\\dog\\skeleton.nif".into()),
                    creature_models: vec!["dogvicious.nif".into()],
                    creature_kind: Some("Animal".into()),
                    actor_base_scale: Some(1.0),
                    ..Default::default()
                }
            } else {
                PortableModelInfo::default()
            }
        },
    );
    assert_eq!(p_to_nv.companions.len(), 2);
    assert_eq!(p_to_nv.hardcore, Some(true));

    // 2. Arrive in Mojave: both Dogmeat and Charon spawn live beside the player!
    let mut fnv_game = Game::new(
        &fnv_fx.data,
        World::new(&fnv_fx.forms, &fnv_fx.refs, SimConfig::default()),
        GameConfig::default(),
    );
    let applied_nv = apply_passport(&mut fnv_game, &p_to_nv, &[], &[]);
    assert_eq!(fnv_game.player.hardcore, Some(true));
    assert_eq!(applied_nv.cross_game_companions.len(), 2);
    for b in &applied_nv.cross_game_companions {
        assert!(is_cross_game_companion_base(b.base_form_id));
        assert!(is_cross_game_companion_ref(b.ref_form_id));
        assert!(fnv_game.is_teammate(FormId(b.ref_form_id)), "{} must be active teammate in Mojave", b.companion.name);
        assert!(fnv_game.world.peek(FormId(b.ref_form_id)).is_some());
    }
    let charon_nv = applied_nv.cross_game_companions.iter().find(|b| b.companion.name == "Charon").unwrap();
    let car_binding = applied_nv.cross_game_bindings.iter().find(|b| b.item.edid == "WeapChineseAssaultRifle").unwrap();
    assert_eq!(
        fnv_game.world.peek(FormId(charon_nv.ref_form_id)).unwrap().inventory.as_ref().unwrap().count(FormId(car_binding.form_id)),
        1,
        "Charon keeps his FO3 rifle in Mojave"
    );

    // Repeat arrival in Mojave must NOT duplicate Charon's carried items.
    let applied_nv_repeat = apply_passport(
        &mut fnv_game,
        &p_to_nv,
        &applied_nv.cross_game_bindings,
        &applied_nv.cross_game_companions,
    );
    assert_eq!(
        fnv_game.world.peek(FormId(charon_nv.ref_form_id)).unwrap().inventory.as_ref().unwrap().count(FormId(car_binding.form_id)),
        1,
        "repeat Mojave arrival must not duplicate Charon's FO3 rifle"
    );

    // Dismiss Charon in Mojave -> returns ReturningCompanion targeting Fallout3 & disables proxy ref.
    let returning = dismiss_cross_game_companion(
        &mut fnv_game,
        charon_nv,
        &applied_nv_repeat.cross_game_bindings,
        |_| PortableModelInfo::default(),
    );
    assert_eq!(returning.origin, GameKind::Fallout3);
    assert_eq!(returning.origin_ref_id, charon_ref.0);
    assert!(!fnv_game.is_teammate(FormId(charon_nv.ref_form_id)));

    // 3. Travel back Mojave -> DC with Dogmeat still active: Dogmeat re-binds to native dogmeat_ref,
    // and queued ReturningCompanion restores dismissed Charon back to non-teammate with his gear!
    let p_to_dc = export_passport(
        &mut fnv_game,
        "dw-comp-01",
        GameKind::Fallout3,
        DualRuleset::UnifiedFnv,
        2400.0,
        14.0,
        &applied_nv_repeat.cross_game_bindings,
        &applied_nv_repeat.cross_game_companions,
        |_| PortableModelInfo::default(),
    );
    assert_eq!(p_to_dc.companions.len(), 1);
    assert_eq!(p_to_dc.companions[0].name, "Dogmeat");

    let mut applied_dc = apply_passport(&mut fo3_game, &p_to_dc, &[], &[]);
    assert_eq!(applied_dc.restored_native_companions, 1);
    assert!(applied_dc.cross_game_companions.is_empty());
    assert!(fo3_game.is_teammate(dogmeat_ref));

    let returned_count = apply_returning_companions(
        &mut fo3_game,
        GameKind::Fallout3,
        &[returning],
        &[],
        &mut applied_dc.cross_game_bindings,
    );
    assert_eq!(returned_count, 1);
    assert!(!fo3_game.is_teammate(charon_ref), "dismissed Charon must no longer be an active teammate");
    assert_eq!(
        fo3_game.world.peek(charon_ref).unwrap().inventory.as_ref().unwrap().count(FormId(0x0000_080B)),
        1,
        "dismissed Charon keeps his native FO3 rifle on return"
    );

    // Returning to Mojave without Charon in the passport must disable any stale Charon proxy.
    let mut p_nv_dogmeat_only = p_to_nv.clone();
    p_nv_dogmeat_only.companions.retain(|c| c.name == "Dogmeat");
    let _ = apply_passport(
        &mut fnv_game,
        &p_nv_dogmeat_only,
        &applied_nv_repeat.cross_game_bindings,
        &applied_nv_repeat.cross_game_companions,
    );
    assert!(!fnv_game.is_teammate(FormId(charon_nv.ref_form_id)));
    assert!(!fnv_game.world.peek(FormId(charon_nv.ref_form_id)).unwrap().enabled());
}

#[test]
fn game_config_dual_rules_is_none_in_single_game_and_propagates_preset() {
    let fo3_fx = build_fixture("Fallout3.esm", fo3_plugin());
    let single = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert!(single.dual_rules().is_none());

    let mut rules = fnv_install::DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.max_level = Some(60);
    let dual = Game::new(
        &fo3_fx.data,
        World::new(&fo3_fx.forms, &fo3_fx.refs, SimConfig::default()),
        GameConfig {
            unified_fnv_rules: true,
            dual_rules: Some(rules),
            ..GameConfig::default()
        },
    );
    assert_eq!(dual.dual_rules(), Some(&rules));
    assert!(dual.dual_rules().unwrap().companion_wheel_in_dc);
    assert_eq!(dual.dual_rules().unwrap().big_guns_mode, fnv_install::BigGunsMode::Keep);
    assert_eq!(experience::max_level(&dual), 60);
}
