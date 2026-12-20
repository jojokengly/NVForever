//! Hermetic tests for the 4 opt-in classic-TTW balance tweaks (`dual_balance`):
//! - Tweak 1: Broken Steel bullet-sponge HP & Point Lookout unblockable `+35` damage fix
//! - Tweak 2: 2-game XP curve multiplier (`xp_scale`) & clamped `train_fare_caps` (`0..=5000`)
//! - Tweak 3: Charisma Bobblehead companion recruitment Karma bypass scoped strictly to the
//!   6 Karma-gated FO3 companion recruitment quests + `Followers` re-hire lines.

mod common;

use common::{record, sub, tes4, top, z};
use fnv_esm::raw::Subrecord;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::{HEALTH, KARMA};
use fnv_game::dual_balance::{
    broken_steel_health_mult, companion_karma_override, point_lookout_hit_damage_mult,
    POINT_LOOKOUT_BONUS_DAMAGE_MULT, POINT_LOOKOUT_DAMAGE_ENCH_EDID,
};
use fnv_game::dual_bobbleheads::{
    intercept_bobblehead_pickup, BobbleheadPickupOutcome, BOBBLEHEAD_PERK_BASE,
};
use fnv_game::dual_transit::{buy_rail_ticket, configured_fare, TransitTicketResult};
use fnv_game::dual_wasteland::CAPS_FORM;
use fnv_game::experience::{award, Source};
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_install::{BobbleheadMode, DualRuleset, DualWastelandRules};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture(name: &str, bytes: &[u8]) -> Fixture {
    let schema = Schema::load_dir(std::path::Path::new("../../schemas/fnv")).unwrap();
    let plugin = Plugin::parse(bytes, name.to_string()).unwrap();
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let table_json: Json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let table = FunctionTable::load(&path).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &table_json, &refs);
    Fixture { data, forms, refs }
}

const CREA_ALBINO: u32 = 0x0010_AD89;
const CREA_REAVER: u32 = 0x0010_103E;
const CREA_OVERLORD: u32 = 0x0010_1041;
const CREA_LIBERTY_PRIME: u32 = 0x0010_1FCC;
const CREA_CURIE_BOSS: u32 = 0x0010_B81E;
const REF_ALBINO: u32 = 0x0020_0001;
const REF_REAVER: u32 = 0x0020_0002;
const REF_OVERLORD: u32 = 0x0020_0003;
const REF_LIBERTY_PRIME: u32 = 0x0020_0004;
const REF_CURIE_BOSS: u32 = 0x0020_0005;

const MGEF_DMG_HEALTH: u32 = 0x0003_3595;
const ENCH_PL_BONUS: u32 = 0x0011_25F3;
const ENCH_OTHER: u32 = 0x0011_25F4;
const CELL_TEST: u32 = 0x0000_10EC;

const NPC_TARGET: u32 = 0x0005_0100;
const REF_TARGET: u32 = 0x0020_0100;
const NPC_JERICHO: u32 = 0x0000_0A71;
const REF_JERICHO: u32 = 0x0020_0A71;
const NPC_CROSS: u32 = 0x0001_56E5;
const REF_CROSS: u32 = 0x0020_56E5;
const NPC_BUTCH: u32 = 0x0002_7F65;
const REF_BUTCH: u32 = 0x0020_7F65;
const NPC_CLOVER: u32 = 0x0001_56A2;
const REF_CLOVER: u32 = 0x0020_56A2;
const CREA_FAWKES: u32 = 0x0003_D34E;
const REF_FAWKES: u32 = 0x0020_D34E;
const CREA_RL3: u32 = 0x0009_426E;
const REF_RL3: u32 = 0x0020_426E;
const NPC_UNRELATED: u32 = 0x0005_0200;
const REF_UNRELATED: u32 = 0x0020_0200;

const QUST_FOLLOWERS: u32 = 0x0003_71D1;
const QUST_HIRE_FAWKES: u32 = 0x0009_43EE;
const QUST_HIRE_CROSS: u32 = 0x0006_2736;
const QUST_HIRE_JERICHO: u32 = 0x0002_FA33;
const QUST_HIRE_CLOVER: u32 = 0x0009_43EC;
const QUST_HIRE_RL3: u32 = 0x0009_43EB;
const QUST_HIRE_BUTCH: u32 = 0x0009_426D;
const QUST_UNRELATED: u32 = 0x0005_0999;

const DIAL_JERICHO: u32 = 0x0006_0001;
const INFO_JERICHO_REJECT: u32 = 0x0006_0002;
const INFO_JERICHO_ACCEPT: u32 = 0x0006_0003;
const DIAL_UNRELATED: u32 = 0x0006_0010;
const INFO_UNRELATED_GOOD: u32 = 0x0006_0011;

fn player_npc() -> Vec<u8> {
    let data = [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat();
    record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player")), sub(b"DATA", data)])
}

fn npc_rec(fid: u32, edid: &str, hp: i32) -> Vec<u8> {
    let data = [hp.to_le_bytes().to_vec(), vec![5; 7]].concat();
    record(b"NPC_", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", data)])
}

fn crea_rec(fid: u32, edid: &str, hp: u16) -> Vec<u8> {
    let mut data = vec![0u8; 17];
    data[4..6].copy_from_slice(&hp.to_le_bytes());
    record(b"CREA", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", data)])
}

fn placed_ref(sig: &[u8; 4], fid: u32, base: u32) -> Vec<u8> {
    record(sig, 0, fid, &[sub(b"NAME", base.to_le_bytes().to_vec())])
}

fn misc_rec(fid: u32, edid: &str, name: &str) -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&1i32.to_le_bytes());
    data.extend_from_slice(&0.0f32.to_le_bytes());
    record(b"MISC", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"DATA", data)])
}

fn mgef_rec(fid: u32, edid: &str, archetype: u32, av: i32) -> Vec<u8> {
    let mut data = vec![0u8; 152];
    data[0..4].copy_from_slice(&0x0000_0075u32.to_le_bytes()); // hostile + detrimental (real DamageHealth flags)
    data[40..44].copy_from_slice(&archetype.to_le_bytes());
    data[44..48].copy_from_slice(&av.to_le_bytes());
    record(b"MGEF", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", data)])
}

fn ench_rec(fid: u32, edid: &str, mgef: u32, mag: u32) -> Vec<u8> {
    let mut enit = vec![0u8; 16];
    enit[0..4].copy_from_slice(&2u32.to_le_bytes()); // weapon enchantment
    let mut efit = vec![0u8; 20];
    efit[0..4].copy_from_slice(&mag.to_le_bytes());
    efit[16..20].copy_from_slice(&(u32::from(HEALTH)).to_le_bytes());
    record(
        b"ENCH",
        0,
        fid,
        &[
            sub(b"EDID", z(edid)),
            sub(b"ENIT", enit),
            sub(b"EFID", mgef.to_le_bytes().to_vec()),
            sub(b"EFIT", efit),
        ],
    )
}

fn qust_rec(fid: u32, edid: &str) -> Vec<u8> {
    record(b"QUST", 0, fid, &[sub(b"EDID", z(edid))])
}

/// CTDA comparing `player.GetActorValue(Karma)` against a float constant (`cmp`: 0 ==, 2 >, 3 >=, 4 <, 5 <=).
fn ctda_player_karma(cmp: u8, rhs: f32) -> Subrecord {
    let mut b = vec![0u8; 28];
    b[0] = cmp << 5;
    b[4..8].copy_from_slice(&rhs.to_le_bytes());
    b[8..10].copy_from_slice(&14u16.to_le_bytes()); // GetActorValue
    b[12..16].copy_from_slice(&u32::from(KARMA).to_le_bytes());
    b[20..24].copy_from_slice(&2u32.to_le_bytes()); // RunOn Reference
    b[24..28].copy_from_slice(&0x14u32.to_le_bytes()); // PlayerRef
    sub(b"CTDA", b)
}

fn info_rec(fid: u32, quest: u32, cond: Subrecord, text: &str) -> Vec<u8> {
    record(
        b"INFO",
        0,
        fid,
        &[
            sub(b"DATA", vec![0, 0, 0, 0]),
            sub(b"QSTI", quest.to_le_bytes().to_vec()),
            cond,
            sub(b"NAM1", z(text)),
        ],
    )
}

fn dial_group(dial_id: u32, edid: &str, infos: &[Vec<u8>]) -> Vec<u8> {
    let dial = record(b"DIAL", 0, dial_id, &[sub(b"EDID", z(edid)), sub(b"DATA", vec![0])]);
    let body = infos.concat();
    let mut grup = Vec::with_capacity(24 + body.len());
    grup.extend_from_slice(b"GRUP");
    grup.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
    grup.extend_from_slice(&dial_id.to_le_bytes());
    grup.extend_from_slice(&7u32.to_le_bytes()); // Topic children
    grup.extend_from_slice(&[0u8; 8]);
    grup.extend_from_slice(&body);
    [dial, grup].concat()
}

fn cell_with_refs(fid: u32, edid: &str, refs: &[Vec<u8>]) -> Vec<u8> {
    let cell = record(b"CELL", 0, fid, &[sub(b"EDID", z(edid))]);
    let body = refs.concat();
    let mut pers = Vec::with_capacity(24 + body.len());
    pers.extend_from_slice(b"GRUP");
    pers.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
    pers.extend_from_slice(&fid.to_le_bytes());
    pers.extend_from_slice(&8u32.to_le_bytes()); // Persistent children
    pers.extend_from_slice(&[0u8; 8]);
    pers.extend_from_slice(&body);

    let mut block = Vec::with_capacity(24 + pers.len());
    block.extend_from_slice(b"GRUP");
    block.extend_from_slice(&((24 + pers.len()) as u32).to_le_bytes());
    block.extend_from_slice(&fid.to_le_bytes());
    block.extend_from_slice(&6u32.to_le_bytes()); // Cell children
    block.extend_from_slice(&[0u8; 8]);
    block.extend_from_slice(&pers);
    [cell, block].concat()
}

fn fo3_bytes() -> Vec<u8> {
    let npcs = [
        player_npc(),
        npc_rec(NPC_TARGET, "TestTarget", 200),
        npc_rec(NPC_JERICHO, "Jericho", 100),
        npc_rec(NPC_CROSS, "StarPaladinCross", 100),
        npc_rec(NPC_BUTCH, "Butch", 100),
        npc_rec(NPC_CLOVER, "Clover", 100),
        npc_rec(NPC_UNRELATED, "UnrelatedNPC", 100),
    ]
    .concat();
    let creas = [
        crea_rec(CREA_ALBINO, "DLC03CrRadscorpion3Albino", 1500),
        crea_rec(CREA_REAVER, "DLC03CrFeralGhoul4A", 1100),
        crea_rec(CREA_OVERLORD, "DLC03CrSuperMutant4GunA", 1250),
        crea_rec(CREA_LIBERTY_PRIME, "DLC03LibertyPrime", 19264),
        crea_rec(CREA_CURIE_BOSS, "DLC03WQ03MotherCurieGhoul", 1500),
        crea_rec(CREA_FAWKES, "MQ08Fawkes", 500),
        crea_rec(CREA_RL3, "RL3Follower", 300),
    ]
    .concat();
    let qusts = [
        qust_rec(QUST_FOLLOWERS, "Followers"),
        qust_rec(QUST_HIRE_FAWKES, "FollowersHireFawkes"),
        qust_rec(QUST_HIRE_CROSS, "FollowersHireCross"),
        qust_rec(QUST_HIRE_JERICHO, "FollowersHireJericho"),
        qust_rec(QUST_HIRE_CLOVER, "FollowersHireClover"),
        qust_rec(QUST_HIRE_RL3, "FollowersHireRL3"),
        qust_rec(QUST_HIRE_BUTCH, "FollowersHireButch"),
        qust_rec(QUST_UNRELATED, "UnrelatedKarmaQuest"),
    ]
    .concat();
    let dials = [
        dial_group(
            DIAL_JERICHO,
            "FollowersJerichoHire",
            &[
                info_rec(INFO_JERICHO_REJECT, QUST_HIRE_JERICHO, ctda_player_karma(2, -250.0), "Too good"),
                info_rec(INFO_JERICHO_ACCEPT, QUST_HIRE_JERICHO, ctda_player_karma(5, -250.0), "Ready to roll"),
            ],
        ),
        dial_group(
            DIAL_UNRELATED,
            "UnrelatedTopic",
            &[info_rec(INFO_UNRELATED_GOOD, QUST_UNRELATED, ctda_player_karma(3, 250.0), "Saint only")],
        ),
    ]
    .concat();
    let refs = [
        placed_ref(b"ACRE", REF_ALBINO, CREA_ALBINO),
        placed_ref(b"ACRE", REF_REAVER, CREA_REAVER),
        placed_ref(b"ACRE", REF_OVERLORD, CREA_OVERLORD),
        placed_ref(b"ACRE", REF_LIBERTY_PRIME, CREA_LIBERTY_PRIME),
        placed_ref(b"ACRE", REF_CURIE_BOSS, CREA_CURIE_BOSS),
        placed_ref(b"ACHR", REF_TARGET, NPC_TARGET),
        placed_ref(b"ACHR", REF_JERICHO, NPC_JERICHO),
        placed_ref(b"ACHR", REF_CROSS, NPC_CROSS),
        placed_ref(b"ACHR", REF_BUTCH, NPC_BUTCH),
        placed_ref(b"ACHR", REF_CLOVER, NPC_CLOVER),
        placed_ref(b"ACRE", REF_FAWKES, CREA_FAWKES),
        placed_ref(b"ACRE", REF_RL3, CREA_RL3),
        placed_ref(b"ACHR", REF_UNRELATED, NPC_UNRELATED),
    ];
    let miscs = [
        misc_rec(CAPS_FORM.0, "Caps001", "Bottle Cap"),
        misc_rec(0x0003_8850, "BobbleheadCHA", "Bobblehead - Charisma"),
    ]
    .concat();
    let enchs = [
        ench_rec(ENCH_PL_BONUS, POINT_LOOKOUT_DAMAGE_ENCH_EDID, MGEF_DMG_HEALTH, 35),
        ench_rec(ENCH_OTHER, "OtherWeaponDamageEnch", MGEF_DMG_HEALTH, 35),
    ]
    .concat();
    [
        tes4(),
        top(b"NPC_", &npcs),
        top(b"CREA", &creas),
        top(b"MISC", &miscs),
        top(b"MGEF", &mgef_rec(MGEF_DMG_HEALTH, "DamageHealth", 0, i32::from(HEALTH))),
        top(b"ENCH", &enchs),
        top(b"QUST", &qusts),
        top(b"DIAL", &dials),
        top(b"CELL", &cell_with_refs(CELL_TEST, "TestCell", &refs)),
    ]
    .concat()
}

fn make_game<'a>(fx: &'a Fixture, rules: Option<DualWastelandRules>) -> Game<'a> {
    let world = World::new(
        &fx.forms,
        &fx.refs,
        SimConfig {
            seed: 7,
            player_level: 1,
            hardcore: false,
            respawn_hours: None,
        },
    );
    Game::new(&fx.data, world, GameConfig { dual_rules: rules, ..GameConfig::default() })
}

#[test]
fn broken_steel_sponges_and_point_lookout_damage_rebalance_only_when_enabled() {
    let fx = fixture("Fallout3.esm", &fo3_bytes());

    // Native preset (broken_steel_balance = false): untouched.
    let mut g_off = make_game(&fx, Some(DualWastelandRules::for_ruleset(DualRuleset::Native)));
    assert_eq!(g_off.max_health(FormId(REF_ALBINO)), 1500.0);
    assert_eq!(g_off.max_health(FormId(REF_REAVER)), 1100.0);
    assert_eq!(g_off.max_health(FormId(REF_OVERLORD)), 1250.0);
    assert_eq!(point_lookout_hit_damage_mult(&g_off, FormId(ENCH_PL_BONUS)), 1.0);
    let applied_off = g_off.apply_hit_effect(FormId(REF_TARGET), FormId(ENCH_PL_BONUS), None);
    assert_eq!(applied_off.len(), 1);
    assert_eq!(applied_off[0].change.unwrap().amount, -35.0);

    // Classic TTW preset (broken_steel_balance = true): sponges toned down, bosses untouched.
    let mut g_on = make_game(&fx, Some(DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv)));
    assert_eq!(g_on.max_health(FormId(REF_ALBINO)), 750.0);
    assert_eq!(g_on.max_health(FormId(REF_REAVER)), 550.0);
    assert_eq!(g_on.max_health(FormId(REF_OVERLORD)), 750.0);
    assert_eq!(g_on.max_health(FormId(REF_LIBERTY_PRIME)), 19264.0);
    assert_eq!(g_on.max_health(FormId(REF_CURIE_BOSS)), 1500.0);
    assert_eq!(broken_steel_health_mult("DLC03CrSuperMutant4GatlingLaserA"), 0.60);

    // Point Lookout flat +35 DamageHealth enchantment scaled to 12.25; unrelated ENCH untouched.
    assert_eq!(point_lookout_hit_damage_mult(&g_on, FormId(ENCH_PL_BONUS)), POINT_LOOKOUT_BONUS_DAMAGE_MULT);
    assert_eq!(point_lookout_hit_damage_mult(&g_on, FormId(ENCH_OTHER)), 1.0);
    let applied_pl = g_on.apply_hit_effect(FormId(REF_TARGET), FormId(ENCH_PL_BONUS), None);
    assert!((applied_pl[0].change.unwrap().amount - (-35.0 * POINT_LOOKOUT_BONUS_DAMAGE_MULT)).abs() < 1e-4);
    let applied_other = g_on.apply_hit_effect(FormId(REF_TARGET), FormId(ENCH_OTHER), None);
    assert_eq!(applied_other[0].change.unwrap().amount, -35.0);
}

#[test]
fn xp_scale_and_clamped_train_fare_work_in_dual_mode() {
    let fx = fixture("Fallout3.esm", &fo3_bytes());

    let mut g_single = make_game(&fx, None);
    assert_eq!(award(&mut g_single, Source::Kill, 100.0), 100.0);
    assert_eq!(configured_fare(&g_single), 0);

    let mut g_native = make_game(&fx, Some(DualWastelandRules::for_ruleset(DualRuleset::Native)));
    assert_eq!(award(&mut g_native, Source::Kill, 100.0), 100.0);
    assert_eq!(configured_fare(&g_native), 500);

    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.xp_scale = 0.50;
    rules.train_fare_caps = 99_999;
    let mut g_custom = make_game(&fx, Some(rules));
    assert_eq!(award(&mut g_custom, Source::Kill, 200.0), 100.0);
    assert_eq!(award(&mut g_custom, Source::Script, -200.0), -100.0);
    assert_eq!(configured_fare(&g_custom), 5_000);

    // Free train fare (0) boards immediately without removing caps.
    rules.train_fare_caps = 0;
    let mut g_free = make_game(&fx, Some(rules));
    assert_eq!(configured_fare(&g_free), 0);
    assert!(matches!(
        buy_rail_ticket(&mut g_free),
        TransitTicketResult::BoardNow { cost: 0, via_science: false }
    ));
}

#[test]
fn charisma_bobblehead_karma_bypass_is_strictly_scoped_to_six_fo3_companions() {
    let fx = fixture("Fallout3.esm", &fo3_bytes());
    let mut rules = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
    rules.bobblehead_mode = BobbleheadMode::TtwPerks;
    let mut g = make_game(&fx, Some(rules));

    // Player starts with Good Karma (+500), which normally fails Jericho's Evil check.
    g.change_karma(500.0, "test");
    g.start_quest(FormId(QUST_HIRE_JERICHO));
    g.start_quest(FormId(QUST_UNRELATED));

    // Without CHA Bobblehead perk: Jericho rejects Good Karma player.
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_HIRE_JERICHO)), FormId(REF_JERICHO)), None);
    assert!(g.can_say(FormId(REF_JERICHO), Some(FormId::PLAYER_REF), FormId(INFO_JERICHO_REJECT)));
    assert!(!g.can_say(FormId(REF_JERICHO), Some(FormId::PLAYER_REF), FormId(INFO_JERICHO_ACCEPT)));

    // Grant CHA Bobblehead perk (slot 3 = BobbleheadCHR).
    let outcome = intercept_bobblehead_pickup(&mut g, FormId(0x0003_8850));
    assert!(matches!(outcome, BobbleheadPickupOutcome::GrantedPerk { .. }));
    assert!(g.player.perks.contains_key(&FormId(BOBBLEHEAD_PERK_BASE + 3)));

    // All 6 Karma-gated companion hire quests + Followers re-hire resolve to exact Karma polarity.
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_HIRE_FAWKES)), FormId(REF_FAWKES)), Some(500.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_HIRE_CROSS)), FormId(REF_CROSS)), Some(500.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_HIRE_JERICHO)), FormId(REF_JERICHO)), Some(-500.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_HIRE_CLOVER)), FormId(REF_CLOVER)), Some(-500.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_HIRE_RL3)), FormId(REF_RL3)), Some(0.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_HIRE_BUTCH)), FormId(REF_BUTCH)), Some(0.0));

    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_FOLLOWERS)), FormId(REF_FAWKES)), Some(500.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_FOLLOWERS)), FormId(REF_CROSS)), Some(500.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_FOLLOWERS)), FormId(REF_JERICHO)), Some(-500.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_FOLLOWERS)), FormId(REF_CLOVER)), Some(-500.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_FOLLOWERS)), FormId(REF_RL3)), Some(0.0));
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_FOLLOWERS)), FormId(REF_BUTCH)), Some(0.0));

    // Unrelated quest & NPC are completely untouched.
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_UNRELATED)), FormId(REF_UNRELATED)), None);
    assert_eq!(companion_karma_override(&g, Some(FormId(QUST_FOLLOWERS)), FormId(REF_UNRELATED)), None);

    // Live dialogue evaluation: Good-Karma player now passes Jericho's accept line and skips reject line!
    assert!(!g.can_say(FormId(REF_JERICHO), Some(FormId::PLAYER_REF), FormId(INFO_JERICHO_REJECT)));
    assert!(g.can_say(FormId(REF_JERICHO), Some(FormId::PLAYER_REF), FormId(INFO_JERICHO_ACCEPT)));

    // Unrelated Karma quest still sees the player's REAL Karma (-500 fails >= 250).
    g.change_karma(-1000.0, "test");
    assert!(!g.can_say(FormId(REF_UNRELATED), Some(FormId::PLAYER_REF), FormId(INFO_UNRELATED_GOOD)));
}
