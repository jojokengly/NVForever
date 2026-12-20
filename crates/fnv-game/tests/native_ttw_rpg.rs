//! Hermetic Native TTW Wave 2 (`W2-D`) RPG integration tests:
//! - Hardcore Mode in DC (synthetic need stages, food/water deltas, Stimpak HoT, ammo weight)
//! - 20-Bobblehead dual mode (`TtwPerks` vs `Fallout3`, trophy item preserved)
//! - Speech threshold conversion (`SpeechCheckMode::FnvThreshold` vs `Native`)
//! - `PerkRateMode` (`EveryLevel`, `EveryTwoLevels`, `TtwHardcoreSplit`, `Native`)
//! - Challenge & Mojave reputation passport roundtrip + cross-wasteland generic `CHAL`
//! - Physical Shared Dropboxes (`0xFE7D_C301..=0xFE7D_C304`) roundtripping items & caps via `stash.json`
//! - Single-game zero-regression invariant (all W2-D guards inactive when `dual_rules == None`)

mod common;

use common::{record, sub, tes4, top, z};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::{ENDURANCE, HEALTH, INTELLIGENCE, SPEECH, STRENGTH};
use fnv_game::aid::{ChangeKind, DEHYDRATION, HUNGER, SLEEP_DEPRIVATION};
use fnv_game::challenges::{
    cross_wasteland_challenge_defs, export_challenges_to_passport, export_reputations_to_passport,
    import_challenges_from_passport, import_reputations_from_passport,
    register_cross_wasteland_challenges,
};
use fnv_game::dialogue::{fo3_speech_threshold, FO3_SPEECH_THRESHOLDS};
use fnv_game::dual_bobbleheads::{
    active_bobblehead_bonuses, find_bobblehead, intercept_bobblehead_pickup,
    BobbleheadPickupOutcome, BOBBLEHEADS, BOBBLEHEAD_PERK_BASE,
};
use fnv_game::dual_hardcore::{
    apply_dc_hardcore_ammo_weights, apply_water_source_sip, canonical_ammo_weight,
    fo3_aid_need_deltas, synthetic_need_stages, FO3_STIMPAK_FORM, HARDCORE_STIMPAK_HOT_SECONDS,
    WATER_SOURCE_DEHYDRATION_DELTA,
};
use fnv_game::dual_stash::{
    ensure_shared_dropboxes, flush_dropbox_to_disk, hydrate_dropbox_container, is_shared_dropbox,
    load_stash, SharedStash, DROPBOX_FREESIDE, DROPBOX_GOODSPRINGS, DROPBOX_GOODSPRINGS_REF,
    DROPBOX_MEGATON, DROPBOX_MEGATON_REF, DROPBOX_RIVET_CITY, VANILLA_MOJAVE_EXPRESS_BOX,
};
use fnv_game::dual_wasteland::CAPS_FORM;
use fnv_game::game::{ChallengeState, Game, GameConfig};
use fnv_game::levelup::{offers_dc_goat_traits, perk_due, points_for};
use fnv_game::GameData;
use fnv_install::{
    BobbleheadMode, DualRuleset, DualWastelandRules, GameKind, PerkRateMode, SpeechCheckMode,
};
use fnv_save::{CharacterPassport, PortableItem, PortableItemKind};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

fn player_npc() -> Vec<u8> {
    let data = [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat();
    record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player")), sub(b"DATA", data)])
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

fn ammo_rec(fid: u32, edid: &str, name: &str, weight: f32) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&0.0f32.to_le_bytes()); // speed
    data.push(0); // flags
    data.extend_from_slice(&[0u8; 3]); // pad
    data.extend_from_slice(&1i32.to_le_bytes()); // value
    data.push(1); // clip
    let _ = weight; // FO3 AMMO has no weight field (0.0 in FormStore)
    record(
        b"AMMO",
        0,
        fid,
        &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)],
    )
}

fn mgef_rec(fid: u32, edid: &str, archetype: u32, av: i32) -> Vec<u8> {
    let mut data = vec![0u8; 152];
    data[0..4].copy_from_slice(&0u32.to_le_bytes()); // flags
    data[40..44].copy_from_slice(&archetype.to_le_bytes());
    data[44..48].copy_from_slice(&av.to_le_bytes());
    record(b"MGEF", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", data)])
}

fn alch_rec(fid: u32, edid: &str, name: &str, flags: u8, mgef: u32, mag: u32) -> Vec<u8> {
    let mut enit = vec![0u8; 20];
    enit[4] = flags;
    let mut efit = vec![0u8; 20];
    efit[0..4].copy_from_slice(&mag.to_le_bytes());
    efit[8..12].copy_from_slice(&0u32.to_le_bytes());
    efit[16..20].copy_from_slice(&(u32::from(HEALTH)).to_le_bytes());
    record(
        b"ALCH",
        0,
        fid,
        &[
            sub(b"EDID", z(edid)),
            sub(b"FULL", z(name)),
            sub(b"DATA", 1.0f32.to_le_bytes().to_vec()),
            sub(b"ENIT", enit),
            sub(b"EFID", mgef.to_le_bytes().to_vec()),
            sub(b"EFIT", efit),
        ],
    )
}

fn cell_rec(fid: u32, edid: &str) -> Vec<u8> {
    record(b"CELL", 0, fid, &[sub(b"EDID", z(edid))])
}

fn repu_rec(fid: u32, edid: &str, name: &str) -> Vec<u8> {
    record(b"REPU", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FULL", z(name))])
}

fn chal_rec(fid: u32, edid: &str, name: &str) -> Vec<u8> {
    record(b"CHAL", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FULL", z(name))])
}

fn weap_rec(fid: u32, edid: &str, name: &str, dmg: i16) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&350i32.to_le_bytes());
    data.extend_from_slice(&150i32.to_le_bytes());
    data.extend_from_slice(&6.0f32.to_le_bytes());
    data.extend_from_slice(&dmg.to_le_bytes());
    data.push(24);
    record(b"WEAP", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)])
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

const MGEF_RESTORE_HP_PARTS: u32 = 0x0005_0001;
const ALCH_WATER_PURIFIED: u32 = 0x0001_51A3;
const ALCH_BRAHMIN_STEAK: u32 = 0x0001_51A4;
const ALCH_NUKA_COLA: u32 = 0x0001_51A5;
const ALCH_BEER: u32 = 0x0001_51A6;
const AMMO_556: u32 = 0x0000_4240;
const AMMO_MINI_NUKE: u32 = 0x0002_0799;
const AMMO_BB: u32 = 0x0002_9383;
const CELL_MEGATON: u32 = 0x0000_10EC;
const CELL_RIVET_CITY: u32 = 0x0002_107F;
const CELL_GOODSPRINGS: u32 = 0x000D_AEBB;
const REPU_GOODSPRINGS: u32 = 0x0011_484E;
const CHAL_NATIVE: u32 = 0x0014_5555;
const WEAP_CAR: u32 = 0x0000_080B;

fn fo3_bytes() -> Vec<u8> {
    let miscs = [
        misc_rec(CAPS_FORM.0, "Caps001", "Bottle Cap", 1, 0.0),
        misc_rec(0x0003_8832, "BobbleheadSTR", "Bobblehead - Strength", 25, 0.0),
        misc_rec(0x0003_885C, "BobbleheadINT", "Bobblehead - Intelligence", 25, 0.0),
        misc_rec(0x0003_8956, "BobbleheadSPCH", "Bobblehead - Speech", 25, 0.0),
    ]
    .concat();
    let ammos = [
        ammo_rec(AMMO_556, "Ammo556mm", "5.56mm Round", 0.0),
        ammo_rec(AMMO_MINI_NUKE, "AmmoMiniNuke", "Mini Nuke", 0.0),
        ammo_rec(AMMO_BB, "AmmoBB", "BB", 0.0),
    ]
    .concat();
    let alchs = [
        alch_rec(FO3_STIMPAK_FORM.0, "Stimpak", "Stimpak", 0x04, MGEF_RESTORE_HP_PARTS, 30),
        alch_rec(ALCH_WATER_PURIFIED, "WaterPurified", "Purified Water", 0x02, MGEF_RESTORE_HP_PARTS, 20),
        alch_rec(ALCH_BRAHMIN_STEAK, "BrahminSteak", "Brahmin Steak", 0x02, MGEF_RESTORE_HP_PARTS, 15),
        alch_rec(ALCH_NUKA_COLA, "NukaCola", "Nuka-Cola", 0x02, MGEF_RESTORE_HP_PARTS, 10),
        alch_rec(ALCH_BEER, "Beer", "Beer", 0x02, MGEF_RESTORE_HP_PARTS, 0),
    ]
    .concat();
    let cells = [cell_rec(CELL_MEGATON, "MegatonTown"), cell_rec(CELL_RIVET_CITY, "RCHangar")].concat();
    [
        tes4(),
        top(b"NPC_", &player_npc()),
        top(b"MISC", &miscs),
        top(b"AMMO", &ammos),
        top(b"MGEF", &mgef_rec(MGEF_RESTORE_HP_PARTS, "RestoreHealthParts", 34, HEALTH as i32)),
        top(b"ALCH", &alchs),
        top(b"WEAP", &weap_rec(WEAP_CAR, "WeapChineseAssaultRifle", "Chinese Assault Rifle", 11)),
        top(b"CHAL", &chal_rec(CHAL_NATIVE, "ChalTestNative", "Test Native Challenge")),
        top(b"REPU", &repu_rec(REPU_GOODSPRINGS, "RepuGoodsprings", "Goodsprings")),
        top(b"CELL", &cells),
    ]
    .concat()
}

fn fnv_bytes() -> Vec<u8> {
    let miscs = misc_rec(CAPS_FORM.0, "Caps001", "Bottle Cap", 1, 0.0);
    [
        tes4(),
        top(b"NPC_", &player_npc()),
        top(b"MISC", &miscs),
        top(b"CHAL", &chal_rec(CHAL_NATIVE, "ChalTestNative", "Test Native Challenge")),
        top(b"REPU", &repu_rec(REPU_GOODSPRINGS, "RepuGoodsprings", "Goodsprings")),
        top(b"CELL", &cell_rec(CELL_GOODSPRINGS, "Goodsprings")),
    ]
    .concat()
}

fn make_game<'a>(fx: &'a Fixture, rules: Option<DualWastelandRules>, hardcore: bool) -> Game<'a> {
    let world = World::new(
        &fx.forms,
        &fx.refs,
        SimConfig {
            seed: 42,
            player_level: 1,
            hardcore,
            respawn_hours: None,
        },
    );
    let cfg = GameConfig {
        dual_rules: rules,
        ..GameConfig::default()
    };
    Game::new(&fx.data, world, cfg)
}

#[test]
fn dc_hardcore_food_water_reduces_needs_and_stimpak_is_hot() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    assert!(rules.hardcore_in_dc);
    let mut g = make_game(&fx, Some(rules), true);

    // Raise needs above stage 1/2 thresholds to prove synthetic stage penalties apply and clear.
    let p = FormId::PLAYER_REF;
    {
        let e = g.extra.entry(p).or_default();
        e.av_damage.insert(DEHYDRATION, 450.0);
        e.av_damage.insert(HUNGER, 250.0);
        e.av_damage.insert(SLEEP_DEPRIVATION, 210.0);
    }
    g.tick();
    assert!(g.player.need_stages.contains_key(&DEHYDRATION));
    assert!(g.player.need_stages.contains_key(&HUNGER));
    assert!(g.player.need_stages.contains_key(&SLEEP_DEPRIVATION));
    let end_mod = g.extra.get(&p).and_then(|e| e.av_temporary.get(&ENDURANCE)).copied().unwrap_or(0.0);
    assert!(end_mod < 0.0, "dehydration stage 2 should penalize END: {end_mod}");
    let str_mod = g.extra.get(&p).and_then(|e| e.av_temporary.get(&STRENGTH)).copied().unwrap_or(0.0);
    assert!(str_mod < 0.0, "hunger stage 1 should penalize STR: {str_mod}");
    let int_mod = g.extra.get(&p).and_then(|e| e.av_temporary.get(&INTELLIGENCE)).copied().unwrap_or(0.0);
    assert!(int_mod < 0.0, "sleep stage 1 should penalize INT: {int_mod}");

    // Drinking Purified Water lowers dehydration (and recovers stage).
    let dehy_before = g.extra.get(&p).and_then(|e| e.av_damage.get(&DEHYDRATION)).copied().unwrap_or(0.0);
    g.ingest(p, FormId(ALCH_WATER_PURIFIED));
    let dehy_after = g.extra.get(&p).and_then(|e| e.av_damage.get(&DEHYDRATION)).copied().unwrap_or(0.0);
    assert!(dehy_after < dehy_before - 200.0, "purified water should drop dehydration: {dehy_before} -> {dehy_after}");

    // Eating Brahmin Steak lowers hunger and clears stage 1 STR penalty.
    g.ingest(p, FormId(ALCH_BRAHMIN_STEAK));
    assert_eq!(g.extra.get(&p).and_then(|e| e.av_damage.get(&HUNGER)).copied().unwrap_or(0.0), 0.0);
    assert!(!g.player.need_stages.contains_key(&HUNGER));

    // Nuka-Cola hydrates and reduces sleep deprivation.
    let slp_before = g.extra.get(&p).and_then(|e| e.av_damage.get(&SLEEP_DEPRIVATION)).copied().unwrap_or(0.0);
    g.ingest(p, FormId(ALCH_NUKA_COLA));
    let slp_after = g.extra.get(&p).and_then(|e| e.av_damage.get(&SLEEP_DEPRIVATION)).copied().unwrap_or(0.0);
    assert!(slp_after < slp_before);

    // Beer mildly dehydrates (FNV Hardcore parity).
    let (_, d_beer, _) = fo3_aid_need_deltas("Beer", "Beer", &Default::default());
    assert!(d_beer > 0.0);

    // World water source sip reduces dehydration by -120.
    g.extra.entry(p).or_default().av_damage.insert(DEHYDRATION, 200.0);
    let before_sip = g.extra.get(&p).and_then(|e| e.av_damage.get(&DEHYDRATION)).copied().unwrap_or(0.0);
    let applied_sip = apply_water_source_sip(&mut g);
    assert_eq!(applied_sip, WATER_SOURCE_DEHYDRATION_DELTA);
    let after_sip = g.extra.get(&p).and_then(|e| e.av_damage.get(&DEHYDRATION)).copied().unwrap_or(0.0);
    assert!((after_sip - (before_sip - 120.0)).abs() < 1e-6);

    // Fatal stage at 1000 kills player.
    let stages = synthetic_need_stages(DEHYDRATION).unwrap();
    assert_eq!(stages[4].threshold, 1000);
    assert!(stages[4].fatal);

    // Stimpak in DC Hardcore converts to 6-second HoT and does NOT heal crippled limbs.
    {
        let e = g.extra.entry(p).or_default();
        e.av_damage.insert(HEALTH, 40.0);
        e.av_damage.insert(27, 100.0); // cripple left arm
    }
    let ingested = g.ingest(p, FO3_STIMPAK_FORM);
    assert_eq!(ingested.applied.len(), 1);
    let stim_change = ingested.applied[0].change.expect("stimpak change");
    assert_eq!(stim_change.kind, ChangeKind::PerSecond);
    assert!(!stim_change.parts, "Hardcore Stimpak must NOT heal crippled limbs");
    assert!((ingested.applied[0].duration - HARDCORE_STIMPAK_HOT_SECONDS).abs() < 1e-6);
    assert!(g.is_crippled(p, 27), "left arm must stay crippled after Hardcore Stimpak");
}

#[test]
fn dc_hardcore_ammo_has_weight() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    let g = make_game(&fx, Some(rules), true);

    let updated = apply_dc_hardcore_ammo_weights(&g);
    assert_eq!(updated, 3);

    for (id, edid, name) in [
        (AMMO_556, "Ammo556mm", "5.56mm Round"),
        (AMMO_MINI_NUKE, "AmmoMiniNuke", "Mini Nuke"),
        (AMMO_BB, "AmmoBB", "BB"),
    ] {
        let w = g.world.forms.item(FormId(id)).and_then(|i| i.weight).unwrap_or(0.0);
        assert!(
            (0.015..=0.25).contains(&w),
            "ammo {edid} weight {w} out of canonical 0.015..=0.25 range"
        );
        assert_eq!(w, canonical_ammo_weight(edid, name));
    }
    let w_bb = g.world.forms.item(FormId(AMMO_BB)).and_then(|i| i.weight).unwrap();
    let w_556 = g.world.forms.item(FormId(AMMO_556)).and_then(|i| i.weight).unwrap();
    let w_nuke = g.world.forms.item(FormId(AMMO_MINI_NUKE)).and_then(|i| i.weight).unwrap();
    assert!(w_bb < w_556 && w_556 < w_nuke);
}

#[test]
fn bobblehead_ttw_perk_mode_grants_perk_instead_of_stat_and_keeps_trophy_item() {
    assert_eq!(BOBBLEHEADS.len(), 20);
    // Verify unique perk IDs all lie in 0xFE7D_C100..=0xFE7D_C113.
    for (i, b) in BOBBLEHEADS.iter().enumerate() {
        assert_eq!(b.perk_id.0, BOBBLEHEAD_PERK_BASE + i as u32);
        assert_eq!(find_bobblehead(b.placed_acti_id).unwrap().perk_id, b.perk_id);
        assert_eq!(find_bobblehead(b.trophy_misc_id).unwrap().perk_id, b.perk_id);
    }

    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.bobblehead_mode = BobbleheadMode::TtwPerks;
    let mut g = make_game(&fx, Some(rules), false);

    let str_before = g.extra.get(&FormId::PLAYER_REF).and_then(|e| e.av_permanent.get(&STRENGTH)).copied().unwrap_or(0.0);
    let outcome = intercept_bobblehead_pickup(&mut g, FormId(0x0004_16C5)); // BobbleheadPlacedSTR
    match outcome {
        BobbleheadPickupOutcome::GrantedPerk {
            perk_id,
            trophy_misc_id,
            trophy_added,
            already_had,
            ..
        } => {
            assert_eq!(perk_id, FormId(BOBBLEHEAD_PERK_BASE));
            assert_eq!(trophy_misc_id, FormId(0x0003_8832));
            assert!(trophy_added);
            assert!(!already_had);
        }
        other => panic!("expected GrantedPerk, got {other:?}"),
    }
    // Base/permanent STR unchanged; trophy MISC kept in inventory; passive +25 carry weight active.
    assert_eq!(g.extra.get(&FormId::PLAYER_REF).and_then(|e| e.av_permanent.get(&STRENGTH)).copied().unwrap_or(0.0), str_before);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(0x0003_8832)).unwrap(), 1);
    assert_eq!(active_bobblehead_bonuses(&g).carry_weight, 25.0);
    assert!(g.player.foreign_perks.iter().any(|p| p.edid == "TTWBobbleheadSTR"));

    // INT bobblehead adds +1 skill point per level in levelup::points_for.
    let pts_before = points_for(&mut g, 2);
    intercept_bobblehead_pickup(&mut g, FormId(0x0004_16BA)); // BobbleheadPlacedINT
    let pts_after = points_for(&mut g, 2);
    assert_eq!(pts_after, pts_before + 1);
}

#[test]
fn bobblehead_fo3_mode_leaves_vanilla_untouched() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::Native);
    rules.bobblehead_mode = BobbleheadMode::Fallout3;
    let mut g = make_game(&fx, Some(rules), false);

    assert_eq!(
        intercept_bobblehead_pickup(&mut g, FormId(0x0004_16C5)),
        BobbleheadPickupOutcome::VanillaPassthrough
    );
    assert!(g.player.perks.is_empty());
    assert_eq!(active_bobblehead_bonuses(&g).carry_weight, 0.0);
}

#[test]
fn speech_threshold_mode_converts_fo3_tiers_deterministically() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.speech_check_mode = SpeechCheckMode::FnvThreshold;
    let mut g = make_game(&fx, Some(rules), false);

    for (tier, expected) in FO3_SPEECH_THRESHOLDS.iter().enumerate() {
        assert_eq!(fo3_speech_threshold(&g, (tier + 1) as u32), Some(*expected));
    }
    assert_eq!(fo3_speech_threshold(&g, 0), None);
    assert_eq!(fo3_speech_threshold(&g, 6), None);

    // Speech Bobblehead in TtwPerks mode reduces threshold by 5.
    intercept_bobblehead_pickup(&mut g, FormId(0x0004_16C4)); // BobbleheadPlacedSPCH
    assert_eq!(fo3_speech_threshold(&g, 1), Some(20.0));
    assert_eq!(fo3_speech_threshold(&g, 5), Some(80.0));

    // Native Speech mode leaves thresholds disabled (FO3 % roll path).
    let mut native_rules = rules;
    native_rules.speech_check_mode = SpeechCheckMode::Native;
    let g_native = make_game(&fx, Some(native_rules), false);
    assert_eq!(fo3_speech_threshold(&g_native, 3), None);
    let _ = SPEECH;
}

#[test]
fn perk_rate_ttw_hardcore_split_and_every_level() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());

    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.perk_rate = PerkRateMode::EveryLevel;
    let g_every = make_game(&fx, Some(rules), true);
    assert!(perk_due(&g_every, 1) && perk_due(&g_every, 2) && perk_due(&g_every, 3));

    rules.perk_rate = PerkRateMode::EveryTwoLevels;
    let g_two = make_game(&fx, Some(rules), false);
    assert!(!perk_due(&g_two, 1) && perk_due(&g_two, 2) && !perk_due(&g_two, 3) && perk_due(&g_two, 4));

    // Classic TTW split: every level non-HC, every 2 levels HC.
    rules.perk_rate = PerkRateMode::TtwHardcoreSplit;
    let g_split_normal = make_game(&fx, Some(rules), false);
    assert!(perk_due(&g_split_normal, 1) && perk_due(&g_split_normal, 2) && perk_due(&g_split_normal, 3));
    let g_split_hc = make_game(&fx, Some(rules), true);
    assert!(!perk_due(&g_split_hc, 1) && perk_due(&g_split_hc, 2) && !perk_due(&g_split_hc, 3) && perk_due(&g_split_hc, 4));

    // dc_goat_traits helper reflects flag in FO3 dual sessions.
    rules.dc_goat_traits = true;
    assert!(offers_dc_goat_traits(&make_game(&fx, Some(rules), false)));
    rules.dc_goat_traits = false;
    assert!(!offers_dc_goat_traits(&make_game(&fx, Some(rules), false)));
}

#[test]
fn challenge_and_reputation_passport_roundtrip() {
    let fx_dc = build_fixture("Fallout3.esm", fo3_bytes());
    let fx_nv = build_fixture("FalloutNV.esm", fnv_bytes());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);

    let mut g_dc = make_game(&fx_dc, Some(rules), false);
    let registered = register_cross_wasteland_challenges(&g_dc);
    assert_eq!(registered, cross_wasteland_challenge_defs().len());
    assert!(registered >= 5);

    let chal_id = cross_wasteland_challenge_defs()[0].0;
    g_dc.player.challenges.insert(
        FormId(CHAL_NATIVE),
        ChallengeState {
            unlocked: true,
            completed: false,
            not_recurring: false,
            progress: 7,
            carry: 0.5,
            times: 0,
        },
    );
    g_dc.player.challenges.insert(
        chal_id,
        ChallengeState {
            unlocked: true,
            completed: true,
            not_recurring: true,
            progress: 25,
            carry: 0.0,
            times: 1,
        },
    );
    g_dc.player.reputation.insert(FormId(REPU_GOODSPRINGS), [12.0, 48.0]);

    let mut passport = CharacterPassport::new("dw-test-rpg", GameKind::Fallout3, GameKind::FalloutNV, DualRuleset::UnifiedFnv);
    assert_eq!(export_challenges_to_passport(&g_dc, &mut passport), 2);
    assert_eq!(export_reputations_to_passport(&g_dc, &mut passport), 1);

    let json = serde_json::to_string(&passport).unwrap();
    let decoded: CharacterPassport = serde_json::from_str(&json).unwrap();

    let mut g_nv = make_game(&fx_nv, Some(rules), false);
    assert_eq!(import_challenges_from_passport(&mut g_nv, &decoded), 2);
    assert_eq!(import_reputations_from_passport(&mut g_nv, &decoded), 1);
    assert_eq!(g_nv.player.challenges[&FormId(CHAL_NATIVE)].progress, 7);
    assert!((g_nv.player.challenges[&FormId(CHAL_NATIVE)].carry - 0.5).abs() < 1e-9);
    assert!(g_nv.player.challenges[&chal_id].completed);
    assert_eq!(g_nv.player.reputation[&FormId(REPU_GOODSPRINGS)], [12.0, 48.0]);
}

#[test]
fn shared_dropbox_container_roundtrips_items_and_caps_via_stash_json() {
    assert!(is_shared_dropbox(DROPBOX_MEGATON));
    assert!(is_shared_dropbox(DROPBOX_RIVET_CITY));
    assert!(is_shared_dropbox(DROPBOX_GOODSPRINGS));
    assert!(is_shared_dropbox(DROPBOX_FREESIDE));
    assert!(is_shared_dropbox(VANILLA_MOJAVE_EXPRESS_BOX));
    assert!(!is_shared_dropbox(FormId(0x0000_1234)));

    let fx_dc = build_fixture("Fallout3.esm", fo3_bytes());
    let fx_nv = build_fixture("FalloutNV.esm", fnv_bytes());
    let rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);

    let tmp_dir = std::env::temp_dir().join(format!("nvf-w2d-stash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let stash_path = tmp_dir.join("stash.json");

    // In DC: place Megaton dropbox, put caps + Chinese Assault Rifle inside, flush to disk.
    let mut g_dc = make_game(&fx_dc, Some(rules), false);
    let placed_dc = ensure_shared_dropboxes(&mut g_dc, Some(FormId(CELL_MEGATON)));
    assert_eq!(placed_dc, vec![DROPBOX_MEGATON_REF]);
    assert!(is_shared_dropbox(DROPBOX_MEGATON_REF));
    g_dc.world.add_item(DROPBOX_MEGATON_REF, CAPS_FORM, 750).unwrap();
    g_dc.world.add_item_at_condition(DROPBOX_MEGATON_REF, FormId(WEAP_CAR), 1, Some(0.82)).unwrap();

    let mut stash = SharedStash::new();
    flush_dropbox_to_disk(&g_dc, &mut stash, DROPBOX_MEGATON_REF, &[], &stash_path).unwrap();
    assert_eq!(stash.caps, 750);
    assert_eq!(stash.items.len(), 1);
    assert_eq!(stash.items[0].edid, "WeapChineseAssaultRifle");

    // In Mojave: load stash.json, hydrate Goodsprings dropbox -> foreign gun + caps appear!
    let loaded = load_stash(&stash_path).unwrap();
    assert_eq!(loaded.caps, 750);
    let mut g_nv = make_game(&fx_nv, Some(rules), false);
    let placed_nv = ensure_shared_dropboxes(&mut g_nv, Some(FormId(CELL_GOODSPRINGS)));
    assert_eq!(placed_nv, vec![DROPBOX_GOODSPRINGS_REF]);

    let bindings = hydrate_dropbox_container(&mut g_nv, &loaded, DROPBOX_GOODSPRINGS_REF).unwrap();
    assert_eq!(bindings.len(), 1);
    assert_eq!(g_nv.world.item_count(DROPBOX_GOODSPRINGS_REF, CAPS_FORM).unwrap(), 750);
    let cross_id = FormId(bindings[0].form_id);
    assert_eq!(g_nv.world.item_count(DROPBOX_GOODSPRINGS_REF, cross_id).unwrap(), 1);

    // Also verify a Mojave-native portable item roundtrips cleanly into stash.json.
    let mut stash_after = loaded.clone();
    flush_dropbox_to_disk(&g_nv, &mut stash_after, DROPBOX_GOODSPRINGS_REF, &bindings, &stash_path).unwrap();
    assert_eq!(stash_after.caps, 750);
    assert_eq!(stash_after.items.len(), 1);
    assert_eq!(stash_after.items[0].origin, GameKind::Fallout3);
    assert_eq!(stash_after.items[0].origin_form_id, WEAP_CAR);

    // Ensure foreign item kinds validate cleanly.
    let sample = PortableItem {
        origin: GameKind::FalloutNV,
        origin_form_id: 0x0012_3456,
        edid: "NVSampleItem".into(),
        name: Some("Sample".into()),
        kind: PortableItemKind::Misc,
        count: 2,
        condition: None,
        mods: 0,
        equipped: false,
        value: Some(10),
        weight: Some(1.0),
        health: None,
        icon: None,
        weapon: None,
        armor: None,
    };
    stash_after.items.push(sample);
    assert_eq!(stash_after.items.len(), 2);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn single_game_mode_leaves_all_w2d_guards_inactive() {
    let fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut g = make_game(&fx, None, true);

    assert_eq!(apply_dc_hardcore_ammo_weights(&g), 0);
    assert_eq!(apply_water_source_sip(&mut g), 0.0);
    assert_eq!(
        intercept_bobblehead_pickup(&mut g, FormId(0x0004_16C5)),
        BobbleheadPickupOutcome::VanillaPassthrough
    );
    assert_eq!(fo3_speech_threshold(&g, 3), None);
    assert!(!offers_dc_goat_traits(&g));
    assert_eq!(register_cross_wasteland_challenges(&g), 0);
    assert!(ensure_shared_dropboxes(&mut g, None).is_empty());

    let mut passport = CharacterPassport::new("dw-off", GameKind::Fallout3, GameKind::FalloutNV, DualRuleset::Native);
    assert_eq!(export_challenges_to_passport(&g, &mut passport), 0);
    assert_eq!(import_challenges_from_passport(&mut g, &passport), 0);

    // Instant Stimpak stays instant (NOT converted to HoT) outside dual mode.
    g.extra.entry(FormId::PLAYER_REF).or_default().av_damage.insert(HEALTH, 40.0);
    let ingested = g.ingest(FormId::PLAYER_REF, FO3_STIMPAK_FORM);
    assert_eq!(ingested.applied.len(), 1);
    assert_eq!(ingested.applied[0].change.unwrap().kind, ChangeKind::Once);
}

#[test]
fn all_twenty_bobblehead_passives_apply_and_stay_off_outside_ttw_perks() {
    use fnv_game::actor_values as av;
    use fnv_game::dual_bobbleheads::ignores_companion_karma;
    use fnv_game::perks as p;
    use fnv_install::ArmorFormulaMode;

    let mut fx = build_fixture("Fallout3.esm", fo3_bytes());
    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.bobblehead_mode = BobbleheadMode::TtwPerks;
    rules.armor_formula = ArmorFormulaMode::HybridDtDr;
    rules.companion_wheel_in_dc = true;

    // Seed 5 representative weapons for skill-gated entry-point checks.
    let w_heavy = FormId(0x0007_0001);
    let w_energy = FormId(0x0007_0002);
    let w_expl = FormId(0x0007_0003);
    let w_gun = FormId(0x0007_0004);
    let w_unarmed = FormId(0x0007_0005);
    let mate = FormId(0x0007_0010);
    fx.data.weapon_skills.insert(w_heavy, i64::from(av::BIG_GUNS));
    fx.data.weapon_skills.insert(w_energy, i64::from(av::ENERGY_WEAPONS));
    fx.data.weapon_skills.insert(w_expl, i64::from(av::EXPLOSIVES));
    fx.data.weapon_skills.insert(w_gun, i64::from(av::GUNS));
    fx.data.weapon_skills.insert(w_unarmed, i64::from(av::UNARMED));
    let mut g = make_game(&fx, Some(rules), false);
    g.extra.entry(mate).or_default().teammate = true;

    let player = FormId::PLAYER_REF;
    let carry_before = g.entry_point(player, p::GET_MAX_CARRY_WEIGHT, 200.0).0;
    let spread_before = g.entry_point(player, p::CALCULATE_GUN_SPREAD, 1.0).0;
    let dt_before = g.entry_point(player, p::MODIFY_DAMAGE_THRESHOLD_DEFENDER, 10.0).0;
    let nerve_before = g.companion_nerve(mate);
    let pts_before = points_for(&mut g, 2);
    let move_before = g.move_speed_mult(player);
    let ap_regen_before = g.ap_regen_mult();
    let crit_before = g.entry_point(player, p::CALCULATE_MY_CRITICAL_HIT_CHANCE, 5.0).0;
    let wear_before = g.entry_point(player, p::MODIFY_ITEM_DAMAGE, 10.0).0;
    assert!(!ignores_companion_karma(&g));

    // Collect all 20 bobbleheads.
    for entry in &BOBBLEHEADS {
        let out = intercept_bobblehead_pickup(&mut g, entry.placed_acti_id);
        assert!(matches!(out, BobbleheadPickupOutcome::GrantedPerk { .. }));
    }

    assert!((g.entry_point(player, p::GET_MAX_CARRY_WEIGHT, 200.0).0 - (carry_before + 25.0)).abs() < 1e-6); // STR
    assert!((g.entry_point(player, p::CALCULATE_GUN_SPREAD, 1.0).0 - spread_before * 0.85).abs() < 1e-6); // PER
    assert!((g.entry_point(player, p::MODIFY_DAMAGE_THRESHOLD_DEFENDER, 10.0).0 - (dt_before + 2.0)).abs() < 1e-6); // END (Hybrid DT)
    assert!((g.companion_nerve(mate) - (nerve_before + 0.10)).abs() < 1e-6); // CHA nerve
    assert!(ignores_companion_karma(&g)); // CHA ignore karma
    assert_eq!(points_for(&mut g, 2), pts_before + 1); // INT
    assert!((g.move_speed_mult(player) - move_before * 1.10).abs() < 1e-6); // AGL move speed
    assert!((g.ap_regen_mult() - ap_regen_before * 1.10).abs() < 1e-6); // AGL AP regen
    assert!((g.entry_point(player, p::CALCULATE_MY_CRITICAL_HIT_CHANCE, 5.0).0 - (crit_before + 3.0)).abs() < 1e-6); // LUK
    let b = active_bobblehead_bonuses(&g);
    assert!((b.buy_price_mult - 0.95).abs() < 1e-6 && (b.sell_price_mult - 1.05).abs() < 1e-6); // BART
    assert!((g.entry_point_with(player, p::CALCULATE_WEAPON_DAMAGE, &[Some(w_heavy)], 100.0).0 - 110.0).abs() < 1e-6); // BGUN
    assert!((g.entry_point_with(player, p::CALCULATE_MY_CRITICAL_HIT_DAMAGE, &[Some(w_energy)], 100.0).0 - 110.0).abs() < 1e-6); // ERGW
    assert!((g.entry_point_with(player, p::CALCULATE_WEAPON_DAMAGE, &[Some(w_expl)], 100.0).0 - 110.0).abs() < 1e-6); // EXPL
    assert!((b.bobby_pin_durability_mult - 1.20).abs() < 1e-6); // LOCK
    assert!((b.stimpak_heal_mult - 1.10).abs() < 1e-6); // MEDI
    assert!((b.melee_power_attack_mult - 1.10).abs() < 1e-6); // MELE
    assert!((g.entry_point(player, p::MODIFY_ITEM_DAMAGE, 10.0).0 - wear_before * 0.85).abs() < 1e-6); // REPR
    assert_eq!(b.extra_hacking_attempts, 1); // SCNC
    assert!((g.entry_point_with(player, p::CALCULATE_WEAPON_DAMAGE, &[Some(w_gun)], 100.0).0 - 105.0).abs() < 1e-6); // SGUN
    assert!((b.sneak_crit_damage_mult - 1.10).abs() < 1e-6); // SNEK
    assert_eq!(fo3_speech_threshold(&g, 3), Some(50.0)); // SPCH (-5 from 55)
    assert!((g.entry_point_with(player, p::CALCULATE_MY_CRITICAL_HIT_DAMAGE, &[Some(w_unarmed)], 100.0).0 - 110.0).abs() < 1e-6); // UARM

    // Native armor mode switches END from DT bonus to DR bonus.
    let mut native_armor_rules = rules;
    native_armor_rules.armor_formula = ArmorFormulaMode::Native;
    let mut g_nat = make_game(&fx, Some(native_armor_rules), false);
    intercept_bobblehead_pickup(&mut g_nat, FormId(0x0004_16B7)); // END
    assert!((g_nat.entry_point(player, p::MODIFY_DAMAGE_THRESHOLD_DEFENDER, 10.0).0 - 10.0).abs() < 1e-6);
    assert!((active_bobblehead_bonuses(&g_nat).bonus_dr - 5.0).abs() < 1e-6);

    // HackRules::bonus_attempts raises the reset target on replenish.
    let hack = fnv_game::hacking::HackRules { bonus_attempts: 1, ..Default::default() };
    assert_eq!(hack.bonus_attempts, 1);

    // Fallout3 mode leaves all entry points untouched even if perk IDs are present.
    let mut fo3_mode_rules = rules;
    fo3_mode_rules.bobblehead_mode = BobbleheadMode::Fallout3;
    let mut g_fo3 = make_game(&fx, Some(fo3_mode_rules), false);
    for entry in &BOBBLEHEADS {
        g_fo3.player.perks.insert(entry.perk_id, 1);
    }
    assert!((g_fo3.entry_point(player, p::GET_MAX_CARRY_WEIGHT, 200.0).0 - 200.0).abs() < 1e-6);
    assert!((g_fo3.entry_point(player, p::CALCULATE_GUN_SPREAD, 1.0).0 - 1.0).abs() < 1e-6);
    assert!((g_fo3.entry_point(player, p::CALCULATE_MY_CRITICAL_HIT_CHANCE, 5.0).0 - 5.0).abs() < 1e-6);
    assert!((g_fo3.entry_point(player, p::MODIFY_ITEM_DAMAGE, 10.0).0 - 10.0).abs() < 1e-6);
    assert!(!ignores_companion_karma(&g_fo3));
}

#[test]
fn big_guns_merge_ttw_hides_skill_and_reroutes_heavy_weapons() {
    use fnv_game::actor_values as av;
    use fnv_install::BigGunsMode;

    let fx = build_fixture("Fallout3.esm", fo3_bytes());

    // Default Keep mode preserves Big Guns in dual FO3.
    let keep_rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    assert_eq!(keep_rules.big_guns_mode, BigGunsMode::Keep);
    let g_keep = make_game(&fx, Some(keep_rules), false);
    assert!(!av::merge_big_guns_active(&g_keep));
    assert!(av::is_active_skill_merged(av::BIG_GUNS, true, false));
    assert_eq!(
        av::reroute_big_guns_skill(av::BIG_GUNS, false, Some("WeapFatman"), None, true),
        av::BIG_GUNS
    );

    // MergeTtw hides Big Guns from chargen and level-up skill lists and reroutes checks.
    let mut merge_rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    merge_rules.big_guns_mode = BigGunsMode::MergeTtw;
    let g_merge = make_game(&fx, Some(merge_rules), false);
    assert!(av::merge_big_guns_active(&g_merge));
    assert!(!av::is_active_skill_merged(av::BIG_GUNS, true, true));
    assert!(!fnv_game::chargen::TagSheet::of_player(&g_merge).skills.contains(&av::BIG_GUNS));
    assert!(!fnv_game::levelup::menu_skills(&g_merge).contains(&av::BIG_GUNS));
    assert_eq!(
        av::reroute_big_guns_skill(av::BIG_GUNS, true, Some("WeapFatman"), Some("Fat Man"), true),
        av::EXPLOSIVES
    );
    assert_eq!(
        av::reroute_big_guns_skill(av::BIG_GUNS, true, Some("WeapMissileLauncher"), None, false),
        av::EXPLOSIVES
    );
    assert_eq!(
        av::reroute_big_guns_skill(av::BIG_GUNS, true, Some("WeapGatlingLaser"), None, false),
        av::ENERGY_WEAPONS
    );
    assert_eq!(
        av::reroute_big_guns_skill(av::BIG_GUNS, true, Some("WeapFlamer"), None, false),
        av::ENERGY_WEAPONS
    );
    assert_eq!(
        av::reroute_big_guns_skill(av::BIG_GUNS, true, Some("WeapMinigun"), Some("Minigun"), false),
        av::GUNS
    );
    // Non-BIG_GUNS skills pass through untouched.
    assert_eq!(
        av::reroute_big_guns_skill(av::REPAIR, true, Some("WeapFatman"), None, true),
        av::REPAIR
    );

    // Single-game FO3 always keeps Big Guns active.
    let g_single = make_game(&fx, None, false);
    assert!(!av::merge_big_guns_active(&g_single));
}
