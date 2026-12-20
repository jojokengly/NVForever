//! Synthetic Fallout 3 native save/load and `.fos` -> `.nvfsave` conversion tests.
//! No game data or machine-specific paths.

#[path = "common/mod.rs"]
mod common;

use common::{group, record, sub, top, z};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::{BIG_GUNS, GUNS, REPAIR};
use fnv_game::data::GameData;
use fnv_game::fos_convert::{convert_fos, ConvertOptions};
use fnv_game::game::{Game, GameConfig, GameSnapshot};
use fnv_save::fos::{Fos, PLAYER_BASE, PLAYER_CLASS, PLAYER_REF, TYPE_ACHR, TYPE_CLAS, TYPE_NPC, TYPE_QUST};
use fnv_save::{EngineSnapshot, PluginEntry, SaveBody, SaveHeader, SaveKind};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;
use std::path::Path;

const CG00: u32 = 0x0001_F388;
const VAULT101D: u32 = 0x0002_8138;
const BS_QUEST: u32 = 0x0300_1234;
const BAR: u8 = 0x7C;
const AV_COUNT: usize = 77;
const AV_ENTRIES: usize = 232;
const FO3_AV_COUNT: usize = 72;
const FO3_AV_ENTRIES: usize = 217;

const FO3_PLUGINS: [&str; 6] = [
    "Fallout3.esm",
    "Anchorage.esm",
    "ThePitt.esm",
    "BrokenSteel.esm",
    "PointLookout.esm",
    "Zeta.esm",
];

fn fo3_tes4(masters: &[&str]) -> Vec<u8> {
    let hedr = [0.94f32.to_le_bytes(), 0i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
    let mut subs = vec![sub(b"HEDR", hedr)];
    for m in masters {
        subs.push(sub(b"MAST", z(m)));
        subs.push(sub(b"DATA", 0u64.to_le_bytes().to_vec()));
    }
    record(b"TES4", 1, 0, &subs)
}

fn load_schema_and_table() -> (Schema, FunctionTable, Json) {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(repo.join("schemas/fnv")).expect("schema");
    let path = repo.join("schemas/script/functions.json");
    let table = FunctionTable::load(&path).expect("function table");
    let json: Json = serde_json::from_slice(&std::fs::read(&path).expect("read functions.json"))
        .expect("parse functions.json");
    (schema, table, json)
}

fn build_fo3_plugins() -> Vec<Plugin> {
    let mut base = fo3_tes4(&[]);
    base.extend(top(
        b"CLAS",
        &record(b"CLAS", 0, PLAYER_CLASS, &[sub(b"EDID", z("PlayerClass")), sub(b"FULL", z("Vault Dweller"))]),
    ));
    base.extend(top(
        b"NPC_",
        &record(b"NPC_", 0, PLAYER_BASE, &[sub(b"EDID", z("Player")), sub(b"FULL", z("Lone Wanderer"))]),
    ));
    // Interior cell Vault101d (DATA bit 0 = interior)
    let cell_rec = record(
        b"CELL",
        0,
        VAULT101D,
        &[sub(b"EDID", z("Vault101d")), sub(b"FULL", z("Vault 101")), sub(b"DATA", vec![1])],
    );
    let mut cell_block = cell_rec;
    cell_block.extend(group(VAULT101D.to_le_bytes(), 6, &[]));
    base.extend(top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell_block))));
    // CG00 quest with stage 100 and objective 10
    base.extend(top(
        b"QUST",
        &record(
            b"QUST",
            0,
            CG00,
            &[
                sub(b"EDID", z("CG00")),
                sub(b"INDX", 100i16.to_le_bytes().to_vec()),
                sub(b"QSDT", vec![0]),
                sub(b"QOBJ", 10i32.to_le_bytes().to_vec()),
                sub(b"NNAM", z("Escape Vault 101")),
            ],
        ),
    ));

    let empty_dlc = |name: &str| {
        Plugin::parse(&fo3_tes4(&["Fallout3.esm"]), name.to_string()).expect("parse empty dlc")
    };
    let mut bs = fo3_tes4(&["Fallout3.esm"]);
    bs.extend(top(
        b"QUST",
        &record(
            b"QUST",
            0,
            0x0100_1234,
            &[
                sub(b"EDID", z("DLC03SynthQuest")),
                sub(b"INDX", 10i16.to_le_bytes().to_vec()),
                sub(b"QSDT", vec![0]),
            ],
        ),
    ));

    vec![
        Plugin::parse(&base, "Fallout3.esm".into()).expect("parse Fallout3.esm"),
        empty_dlc("Anchorage.esm"),
        empty_dlc("ThePitt.esm"),
        Plugin::parse(&bs, "BrokenSteel.esm".into()).expect("parse BrokenSteel.esm"),
        empty_dlc("PointLookout.esm"),
        empty_dlc("Zeta.esm"),
    ]
}

fn plugin_entries() -> Vec<PluginEntry> {
    FO3_PLUGINS
        .iter()
        .enumerate()
        .map(|(i, name)| PluginEntry { name: (*name).into(), size: 1000 + i as u64 })
        .collect()
}

struct FosBuf(Vec<u8>);

impl FosBuf {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn f32(&mut self, v: f32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn bar(&mut self) -> &mut Self {
        self.0.push(BAR);
        self
    }
    fn r(&mut self, index: u32) -> &mut Self {
        let be = index.to_be_bytes();
        self.0.extend_from_slice(&be[1..4]);
        self
    }
    fn vs(&mut self, v: u32) -> &mut Self {
        if v < 64 {
            self.u8((v << 2) as u8)
        } else {
            self.u16(((v << 2) | 1) as u16)
        }
    }
    fn s(&mut self, text: &str) -> &mut Self {
        self.u16(text.len() as u16).bar();
        self.0.extend_from_slice(text.as_bytes());
        if !text.is_empty() {
            self.bar();
        }
        self
    }
    fn changed(&mut self, ref_idx: u32, flags: u32, kind: u8, version: u8, data: &[u8]) {
        self.r(ref_idx).u32(flags);
        let (width, len_bytes): (u8, Vec<u8>) = if data.len() <= u8::MAX as usize {
            (0, vec![data.len() as u8])
        } else {
            (1, (data.len() as u16).to_le_bytes().to_vec())
        };
        self.u8((width << 6) | kind).u8(version);
        self.0.extend_from_slice(&len_bytes);
        self.0.extend_from_slice(data);
    }
}

fn synthetic_fo3_fos() -> Vec<u8> {
    synthetic_fo3_fos_with_av(AV_COUNT, AV_ENTRIES)
}

fn synthetic_fo3_fos_with_av(av_count: usize, av_entries: usize) -> Vec<u8> {
    let fids = [CG00, VAULT101D, PLAYER_REF, PLAYER_BASE, PLAYER_CLASS, BS_QUEST];
    let mut h = FosBuf::new();
    h.u32(0x28).bar();
    h.0.extend([0u8; 64]);
    h.bar()
        .u32(2)
        .bar()
        .u32(1)
        .bar()
        .u32(4)
        .bar()
        .s("Lone Wanderer")
        .s("Vault Dweller")
        .u32(2)
        .bar()
        .s("Vault 101");
    h.u16(9).bar();
    h.0.extend_from_slice(b"001.02.03");

    let mut b = b"FO3SAVEGAME".to_vec();
    b.extend((h.0.len() as u32).to_le_bytes());
    b.extend(&h.0);
    b.extend([0u8; 6]); // 2x1 RGB screenshot

    let mut pl = FosBuf::new();
    pl.u8(FO3_PLUGINS.len() as u8).bar();
    for name in FO3_PLUGINS {
        pl.s(name);
    }
    b.push(15); // FO3 form version
    b.extend((pl.0.len() as u32).to_le_bytes());
    b.extend(&pl.0);
    let table_at = b.len();
    b.extend([0u8; 32 + 78]);

    let g1 = b.len();
    let mut t1 = FosBuf::new();
    t1.u32(0xFF00_0001)
        .bar()
        .r(0)
        .bar()
        .u32(0)
        .bar()
        .u32(0)
        .bar()
        .r(2)
        .bar()
        .f32(-5275.89)
        .f32(-7148.17)
        .f32(7542.54)
        .bar()
        .r(1)
        .bar();
    b.extend(1u32.to_le_bytes());
    b.extend((t1.0.len() as u32).to_le_bytes());
    b.extend(&t1.0);

    let cf = b.len();
    let mut cfb = FosBuf::new();

    let mut q = FosBuf::new();
    q.u8(0x31).bar();
    q.vs(1).bar().u8(100).bar().u8(1).bar().vs(0).bar();
    q.vs(1).bar().u32(10).bar().u32(3).bar();
    cfb.changed(1, 1 << 1 | 1 << 31 | 1 << 29, TYPE_QUST, 15, &q.0);

    let mut bs_q = FosBuf::new();
    bs_q.u8(0x01).bar();
    cfb.changed(6, 1 << 1, TYPE_QUST, 15, &bs_q.0);

    let mut npc = FosBuf::new();
    npc.0.extend([5, 6, 5, 5, 7, 5, 6]);
    npc.bar();
    cfb.changed(4, 1 << 2, TYPE_NPC, 15, &npc.0);

    let mut clas = FosBuf::new();
    clas.u32(BIG_GUNS as u32)
        .bar()
        .u32(GUNS as u32)
        .bar()
        .u32(REPAIR as u32)
        .bar()
        .u32(u32::MAX)
        .bar();
    cfb.changed(5, 1 << 1, TYPE_CLAS, 15, &clas.0);

    let mut p = FosBuf::new();
    p.r(2);
    for v in [-5275.89f32, -7148.17, 7542.54, 0.0, 0.0, 1.5] {
        p.f32(v);
    }
    p.bar();
    for i in 0..av_entries {
        let v = if i == av_count + BIG_GUNS as usize { 10.0 } else { 0.0 };
        p.f32(v).bar();
    }
    p.u8(0).bar().f32(1.0).bar().vs(0).bar().vs(0).bar();
    p.vs(2).bar();
    p.u8(BIG_GUNS as u8).bar().f32(25.0).bar();
    p.u8(GUNS as u8).bar().f32(15.0).bar();
    p.0.extend_from_slice(b"\xFF\xFF\x7C\xFF\xFF\x7C\x00\x7C\x01\x01\x00\x00\x7C");
    cfb.changed(3, (1 << 4) | (1 << 5) | (1 << 22), TYPE_ACHR, 15, &p.0);

    b.extend(&cfb.0);
    let g2 = b.len();
    b.extend(1000u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    let fid = b.len();
    b.extend((fids.len() as u32).to_le_bytes());
    for f in fids {
        b.extend(f.to_le_bytes());
    }
    b.extend(0u32.to_le_bytes());
    let tail = b.len();
    b.extend([5, 0, 0, 0, 0, 0, 0, 0, BAR]);
    let table = [fid, tail, g1, cf, g2, 1, 1, 5];
    for (i, v) in table.iter().enumerate() {
        b[table_at + i * 4..table_at + i * 4 + 4].copy_from_slice(&(*v as u32).to_le_bytes());
    }
    b
}

#[test]
fn fallout3_native_save_load_round_trip_preserves_big_guns_cg00_and_empty_repu() {
    let (schema, table, fjson) = load_schema_and_table();
    let plugins = build_fo3_plugins();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let refs = RefTable::build(&lo, &schema);
    let forms = FormStore::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &fjson, &refs);
    assert!(data.reputations.is_empty(), "FO3 load order has 0 REPU records");

    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.player.name = Some("Lone Wanderer".into());
    g.player.level = Some(2);
    g.player.tag_skills.insert(BIG_GUNS);
    g.player.tag_skills.insert(GUNS);
    g.player.tag_skills.insert(REPAIR);
    g.player.skill_points.insert(BIG_GUNS, 25.0);
    g.player.skill_points.insert(GUNS, 15.0);
    assert!(g.start_quest(FormId(CG00)));
    g.quests.entry(FormId(CG00)).or_default().stages_done.insert(100);
    let obj = g.quests.entry(FormId(CG00)).or_default().objectives.entry(10).or_default();
    obj.displayed = true;
    obj.completed = true;
    g.ui.active_quest = Some(FormId(CG00));

    let snap = g.checked_snapshot().expect("checked snapshot");
    let mut header = SaveHeader::new(SaveKind::Manual);
    header.plugins = plugin_entries();
    header.player_name = "Lone Wanderer".into();
    header.level = 2;
    header.location = "Vault 101".into();
    header.place.interior = Some(VAULT101D);
    header.place.feet = [-5275.89, -7148.17, 7542.54];

    let mut engine = EngineSnapshot::new();
    engine.active_quest = Some(CG00);
    let body_bytes = serde_json::to_vec(&SaveBody::new(snap, engine)).expect("serialize body");

    let dir = std::env::temp_dir().join(format!("nvf-fo3-save-rt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let path = dir.join("fo3_roundtrip.nvfsave");
    fnv_save::write(&path, &header, &[], &body_bytes, false).expect("write nvfsave");

    let loaded_hdr = fnv_save::read_header(&path).expect("read header").header;
    let (_, _, loaded_body): (_, _, SaveBody<GameSnapshot>) =
        fnv_save::read_body(&path).expect("read body");
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(loaded_hdr.plugins.len(), 6);
    assert_eq!(loaded_hdr.plugins[0].name, "Fallout3.esm");
    assert_eq!(loaded_hdr.place.interior, Some(VAULT101D));
    assert_eq!(loaded_hdr.player_name, "Lone Wanderer");
    assert_eq!(loaded_body.engine.active_quest, Some(CG00));

    let restored = Game::restore(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
        &loaded_body.game,
    )
    .expect("restore");
    assert!(restored.player.tag_skills.contains(&BIG_GUNS));
    assert!(restored.player.tag_skills.contains(&GUNS));
    assert!(restored.player.tag_skills.contains(&REPAIR));
    assert_eq!(restored.player.skill_points.get(&BIG_GUNS).copied(), Some(25.0));
    assert_eq!(restored.player.skill_points.get(&GUNS).copied(), Some(15.0));
    assert!(restored.player.reputation.is_empty());
    assert!(restored.player.challenges.is_empty());
    assert!(restored.quest_state(FormId(CG00)).stages_done.contains(&100));
    assert!(restored.quest_state(FormId(CG00)).objectives[&10].completed);
    // `active_quest` is persisted in `EngineSnapshot` (asserted above), not `GameSnapshot`.
    assert_eq!(loaded_body.engine.active_quest, Some(CG00));
}

#[test]
fn fallout3_fos_converts_to_nvfsave_and_restores_cleanly() {
    let (schema, table, fjson) = load_schema_and_table();
    let plugins = build_fo3_plugins();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let refs = RefTable::build(&lo, &schema);
    let forms = FormStore::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &fjson, &refs);

    let fos = Fos::parse(&synthetic_fo3_fos()).expect("parse FO3 .fos");
    let opts = ConvertOptions {
        kind: SaveKind::Manual,
        plugins: plugin_entries(),
        include_thumbnail: true,
        cosave_present: false,
    };
    let converted = convert_fos(&fos, &data, &forms, &refs, &opts).expect("convert FO3 .fos");
    assert!(converted.report.missing_plugins.is_empty());
    assert_eq!(converted.header.player_name, "Lone Wanderer");
    assert_eq!(converted.header.location, "Vault 101");
    assert_eq!(converted.header.plugins.len(), 6);
    assert_eq!(converted.header.plugins[0].name, "Fallout3.esm");
    assert!(!converted.report.converted.contains_key("reputations"));
    assert!(!converted.report.converted.contains_key("challenges"));
    assert_eq!(converted.report.converted.get("player_tag_skills").copied(), Some(3));
    assert_eq!(converted.report.converted.get("player_skill_points").copied(), Some(2));
    assert_eq!(converted.body.engine.active_quest, Some(CG00));

    let restored = Game::restore(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
        &converted.body.game,
    )
    .expect("restore converted FO3 save");
    assert!(restored.player.tag_skills.contains(&BIG_GUNS));
    assert!(restored.player.tag_skills.contains(&GUNS));
    assert!(restored.player.tag_skills.contains(&REPAIR));
    assert_eq!(restored.player.skill_points.get(&BIG_GUNS).copied(), Some(25.0));
    assert_eq!(restored.player.skill_points.get(&GUNS).copied(), Some(15.0));
    assert!(restored.player.reputation.is_empty());
    assert!(restored.player.challenges.is_empty());
    assert!(restored.quest_state(FormId(CG00)).stages_done.contains(&100));
    assert!(restored.quest_state(FormId(BS_QUEST)).running);
}

#[test]
fn real_fallout3_217_entry_fos_converts_with_av_and_skill_points_intact() {
    let (schema, table, fjson) = load_schema_and_table();
    let plugins = build_fo3_plugins();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let refs = RefTable::build(&lo, &schema);
    let forms = FormStore::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &fjson, &refs);

    let fos = Fos::parse(&synthetic_fo3_fos_with_av(FO3_AV_COUNT, FO3_AV_ENTRIES)).expect("parse 217-entry FO3 .fos");
    assert!(fos.is_fallout3_save());
    assert!(fos.player().expect("parse 217-entry FO3 player").av_parsed, "217-entry FO3 save must parse player AVs");
    let opts = ConvertOptions {
        kind: SaveKind::Manual,
        plugins: plugin_entries(),
        include_thumbnail: true,
        cosave_present: false,
    };
    let converted = convert_fos(&fos, &data, &forms, &refs, &opts).expect("convert 217-entry FO3 .fos");
    assert_eq!(converted.report.converted.get("player_tag_skills").copied(), Some(3));
    assert_eq!(converted.report.converted.get("player_skill_points").copied(), Some(2));

    let restored = Game::restore(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
        &converted.body.game,
    )
    .expect("restore converted 217-entry FO3 save");
    assert_eq!(restored.player.skill_points.get(&BIG_GUNS).copied(), Some(25.0));
    assert_eq!(restored.player.skill_points.get(&GUNS).copied(), Some(15.0));
}
