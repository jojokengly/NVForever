//! Use Item At packages: what is found, with which search flags and where, and what is
//! done with it (#7376, gap 1); a work spot nobody gets onto (#7147).

use super::*;
use fnv_game::trace::EventKind;
use fnv_sim::furniture_facts::WorkSpot;

const LEVER: u32 = 0x900;
const BREW: u32 = 0x901;
const P_LEVER: u32 = 0x910;
const P_BREW: u32 = 0x911;
const P_BREW_STEAL: u32 = 0x912;
const P_BREW_AWAY: u32 = 0x913;
const P_BREW_BUY: u32 = 0x914;
const P_BREW_KILL: u32 = 0x915;
const N_USER: u32 = 0x920;
const N_HOLDER: u32 = 0x921;
const N_STOCKED: u32 = 0x922;
const R_LEVER: u32 = 0x930;
const R_BREW: u32 = 0x931;
const TABLE: u32 = 0x932;
const AWAY: u32 = 0x933;
const R_USER: u32 = 0x940;
const R_HOLDER: u32 = 0x941;
const R_SELLER: u32 = 0x942;
const R_CELLAR: u32 = 0x943;

const TABLE_AT: [f32; 3] = [1000.0, 1000.0, 0.0];
const BREW_AT: [f32; 3] = [600.0, 300.0, 0.0];

/// What a test changes of the cell.
#[derive(Clone, Copy)]
struct Setup {
    package: u32,
    /// How many the user carries.
    carries: i32,
    /// Whose the brew that lies about is; `None`: none lies about.
    brew: Option<Option<u32>>,
}

/// A cell with a table (the packages' location), a lever, a brew, the user, someone with a
/// brew in the pocket, and a vendor with three in the cellar.
fn setup(t: Setup) -> Fixture {
    let at_table = Some((0, TABLE, 1500));
    let brew = Some((1, BREW, 0));
    let packs = [
        pack(P_LEVER, "PullTheLever", 0, USE_ITEM_AT, 0, at_table, None, Some((2, 1, 0)), None),
        pack(P_BREW, "DrinkAtTheTable", 0, USE_ITEM_AT, 0, Some((0, TABLE, 0)), Some((0, TABLE, 1500)), brew, None),
        pack(P_BREW_STEAL, "StealAndDrink", 0, USE_ITEM_AT, type_flags::ALLOW_STEALING, Some((0, TABLE, 0)), Some((0, TABLE, 1500)), brew, None),
        // Drinks at the table, looks only round the far marker.
        pack(P_BREW_AWAY, "LookAwayAndDrink", 0, USE_ITEM_AT, 0, Some((0, TABLE, 1500)), Some((0, AWAY, 200)), brew, None),
        pack(P_BREW_BUY, "BuyAndDrink", 0, USE_ITEM_AT, type_flags::ALLOW_BUYING, Some((0, TABLE, 0)), Some((0, TABLE, 1500)), brew, None),
        pack(P_BREW_KILL, "KillAndDrink", 0, USE_ITEM_AT, type_flags::ALLOW_KILLING, Some((0, TABLE, 0)), Some((0, TABLE, 1500)), brew, None),
    ]
    .concat();
    let cnto = |item: u32, n: i32| sub(b"CNTO", [item.to_le_bytes(), n.to_le_bytes()].concat());
    let user = {
        let mut subs = vec![sub(b"EDID", z("User")), sub(b"PKID", t.package.to_le_bytes().to_vec()), cnto(CAPS, 100)];
        if t.carries > 0 {
            subs.push(cnto(BREW, t.carries));
        }
        record(b"NPC_", N_USER, &subs)
    };
    let holder = record(b"NPC_", N_HOLDER, &[sub(b"EDID", z("Holder")), cnto(BREW, 1)]);
    // Services: chems and aid, every category bit set.
    let seller = record(b"NPC_", N_VENDOR, &[sub(b"EDID", z("Seller")), sub(b"AIDT", [&[0u8; 8][..], &0x3FFFu32.to_le_bytes(), &[0u8; 8]].concat())]);
    let mut refs = [
        placed(b"REFR", TABLE, "TableMark", STAT, TABLE_AT, None),
        placed(b"REFR", AWAY, "AwayMark", STAT, [1800.0, 1800.0, 0.0], None),
        placed(b"REFR", R_LEVER, "LeverRef", LEVER, [600.0, 600.0, 0.0], None),
        placed(b"ACHR", R_USER, "UserRef", N_USER, [300.0, 300.0, 0.0], None),
        placed(b"ACHR", R_HOLDER, "HolderRef", N_HOLDER, [300.0, 700.0, 0.0], None),
        record(
            b"ACHR",
            R_SELLER,
            &[
                sub(b"EDID", z("SellerRef")),
                sub(b"NAME", N_VENDOR.to_le_bytes().to_vec()),
                sub(b"XMRC", R_CELLAR.to_le_bytes().to_vec()),
                sub(b"DATA", [700.0f32.to_le_bytes(), 300.0f32.to_le_bytes(), [0; 4], [0; 4], [0; 4], [0; 4]].concat()),
            ],
        ),
        placed(b"REFR", R_CELLAR, "CellarRef", N_STOCKED, [1900.0, 1900.0, -2000.0], None),
    ]
    .concat();
    if let Some(owner) = t.brew {
        refs.extend(placed(b"REFR", R_BREW, "BrewRef", BREW, BREW_AT, owner));
    }
    let cell = [record(b"CELL", CELL, &[sub(b"EDID", z("Hall"))]), group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 9, &refs))].concat();
    let top = |sig: &[u8; 4], body: &[u8]| group(*sig, 0, body);
    let bytes = [
        tes4(),
        top(b"STAT", &record(b"STAT", STAT, &[sub(b"EDID", z("Marker"))])),
        top(b"ACTI", &record(b"ACTI", LEVER, &[sub(b"EDID", z("Lever"))])),
        top(b"MISC", &record(b"MISC", CAPS, &[sub(b"EDID", z("Caps001")), sub(b"DATA", [1i32.to_le_bytes(), 0.0f32.to_le_bytes()].concat())])),
        top(b"ALCH", &record(b"ALCH", BREW, &[sub(b"EDID", z("Brew")), sub(b"DATA", 0.5f32.to_le_bytes().to_vec()), /* its Value counts: No Auto-Calculate */ sub(b"ENIT", [&5i32.to_le_bytes()[..], &[1], &[0; 15]].concat())])),
        top(b"CONT", &record(b"CONT", N_STOCKED, &[sub(b"EDID", z("Cellar")), cnto(BREW, 3)])),
        top(b"NPC_", &[npc(0x7, "Player", &[]), user, holder, seller].concat()),
        top(b"PACK", &packs),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell))),
    ]
    .concat();
    let plugins = vec![Plugin::parse(&bytes, "UseItemAt.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&p).unwrap(), &j, &refs);
    assert!(data.ingestibles.contains_key(&FormId(BREW)), "the brew is one to drink");
    Fixture { data, forms, refs }
}

/// Whether the user drank.
fn drank(s: &Sim) -> bool {
    s.game.events.iter().any(|e| matches!(e.kind, EventKind::Ingested { actor, item, .. } if actor.0 == R_USER && item.0 == BREW))
}

fn uses(s: &Sim) -> Vec<(u32, bool)> {
    s.events(R_USER).iter().filter_map(|e| if let AiEvent::UsesItem { item, had, .. } = e { Some((item.0, *had)) } else { None }).collect()
}

fn acts(s: &Sim) -> Vec<(u32, Act)> {
    s.events(R_USER).iter().filter_map(|e| if let AiEvent::Found { object, act, .. } = e { Some((object.0, *act)) } else { None }).collect()
}

/// Run until it drinks (or 40 s are over); whether it did, and how far from the table.
fn to_the_drink(s: &mut Sim) -> Option<f32> {
    for _ in 0..80 {
        s.run(0.5);
        if drank(s) {
            return Some(dist(s.feet(R_USER), TABLE_AT));
        }
    }
    None
}

#[test]
fn use_item_at_activates_the_activator() {
    let f = setup(Setup { package: P_LEVER, carries: 0, brew: None });
    let mut s = sim(&f, &[R_USER]);
    s.run(15.0);
    let pulled = s.game.events.iter().filter(|e| matches!(e.kind, EventKind::Activated { reference, by, .. } if reference.0 == R_LEVER && by.0 == R_USER)).count();
    assert_eq!(pulled, 1, "{:?}", s.events(R_USER));
    assert_eq!(s.game.extra[&FormId(R_USER)].used_item, Some(FormId(LEVER)));
    assert!(s.goal_met(R_USER));
}

/// An item it carries is taken to the package's location and used there, not on the spot;
/// the one that lies about is left alone.
#[test]
fn a_carried_item_is_used_at_the_location() {
    let f = setup(Setup { package: P_BREW, carries: 2, brew: Some(None) });
    let mut s = sim(&f, &[R_USER]);
    s.run(2.0);
    assert!(!drank(&s) && !s.goal_met(R_USER), "on its way first");
    let away = to_the_drink(&mut s).expect("drinks");
    assert!(away < 40.0, "{away}");
    assert_eq!(uses(&s), [(BREW, true)]);
    assert_eq!(s.game.world.item_count(FormId(R_USER), FormId(BREW)).unwrap(), 1);
    assert!(acts(&s).is_empty());
    assert!(s.goal_met(R_USER));
}

/// With none on it, it takes one that lies in the search area to the location.
#[test]
fn an_item_it_has_not_got_is_fetched_first() {
    let f = setup(Setup { package: P_BREW, carries: 0, brew: Some(None) });
    let mut s = sim(&f, &[R_USER]);
    let away = to_the_drink(&mut s).expect("drinks");
    assert!(away < 40.0, "{away}");
    assert_eq!(acts(&s), [(R_BREW, Act::Takes)]);
    assert!(!s.game.present(FormId(R_BREW)));
    assert_eq!(uses(&s), [(BREW, true)]);
}

/// Another's is left alone without Allow Stealing (the flag was not read before #7376),
/// and nobody is robbed or bought from without their flags: it goes to the location and
/// has none.
#[test]
fn without_the_search_flags_only_what_is_free_is_taken() {
    let f = setup(Setup { package: P_BREW, carries: 0, brew: Some(Some(N_HOLDER)) });
    let mut s = sim(&f, &[R_USER]);
    s.run(25.0);
    assert!(!drank(&s) && acts(&s).is_empty(), "{:?}", s.events(R_USER));
    assert!(s.game.present(FormId(R_BREW)));
    assert_eq!(uses(&s), [(BREW, false)]);
    assert!(dist(s.feet(R_USER), TABLE_AT) < 40.0);
    assert!(s.goal_met(R_USER));

    let f = setup(Setup { package: P_BREW_STEAL, carries: 0, brew: Some(Some(N_HOLDER)) });
    let mut s = sim(&f, &[R_USER]);
    assert!(to_the_drink(&mut s).is_some());
    assert_eq!(acts(&s), [(R_BREW, Act::Takes)]);
}

/// Location 2 is where it looks: the brew near the table is not within 200 of the marker
/// it names, though location 1's own radius would take it in.
#[test]
fn location_2_is_the_search_area() {
    let f = setup(Setup { package: P_BREW_AWAY, carries: 0, brew: Some(None) });
    let mut s = sim(&f, &[R_USER]);
    s.run(25.0);
    assert!(acts(&s).is_empty(), "{:?}", s.events(R_USER));
    assert_eq!(uses(&s), [(BREW, false)]);
}

#[test]
fn with_allow_buying_it_buys_one_from_a_vendor() {
    let f = setup(Setup { package: P_BREW_BUY, carries: 0, brew: None });
    let mut s = sim(&f, &[R_USER]);
    let away = to_the_drink(&mut s).expect("drinks");
    assert!(away < 40.0, "{away}");
    assert_eq!(acts(&s), [(R_SELLER, Act::Buys)]);
    assert!(s.events(R_USER).iter().any(|e| matches!(e, AiEvent::Bought { vendor, item, .. } if vendor.0 == R_SELLER && item.0 == BREW)));
    assert!(s.game.world.item_count(FormId(R_USER), FormId(CAPS)).unwrap() < 100, "paid for");
    assert_eq!(s.game.world.item_count(FormId(R_CELLAR), FormId(BREW)).unwrap(), 2);
}

/// With Allow Killing it attacks the one who carries a brew; the package is not done, and
/// after the fight it takes the brew from the body and drinks it at the location.
#[test]
fn with_allow_killing_it_fights_for_one_and_takes_it_from_the_body() {
    let f = setup(Setup { package: P_BREW_KILL, carries: 0, brew: None });
    let mut s = sim(&f, &[R_USER]);
    let (user, holder) = (FormId(R_USER), FormId(R_HOLDER));
    for _ in 0..30 {
        s.run(0.5);
        if s.game.combat_target_of(user).is_some() {
            break;
        }
    }
    assert_eq!(acts(&s), [(R_HOLDER, Act::Attacks)], "{:?}", s.events(R_USER));
    assert_eq!(s.game.combat_target_of(user), Some(holder));
    assert!(!s.goal_met(R_USER));
    s.game.extra.entry(holder).or_default().dead = true;
    s.game.stop_combat(user);
    assert!(to_the_drink(&mut s).is_some_and(|away| away < 40.0), "{:?}", s.events(R_USER));
    assert_eq!(acts(&s), [(R_HOLDER, Act::Attacks), (R_HOLDER, Act::Loots)]);
    assert_eq!(uses(&s), [(BREW, true)]);
}

/// The chair of the first fixture as a work spot nobody gets onto, turned a quarter.
struct Spot(WorkSpot);

fn no_clip() -> Arc<Spot> {
    Arc::new(Spot(WorkSpot { heading: std::f32::consts::FRAC_PI_2, ways: Vec::new() }))
}

impl FurnitureFacts for Spot {
    fn marker_ids(&self, _: FormId) -> Option<&[u8]> {
        Some(&[22])
    }
    fn fit(&self, _: ActorKind, _: &str, _: FormId) -> Fit {
        Fit::Supported
    }
    fn work_spot(&self, base: FormId) -> Option<&WorkSpot> {
        (base.0 == CHAIR).then_some(&self.0)
    }
}

/// #7147: named, it is stood at like a marker; searched for, it is passed over.
#[test]
fn a_work_spot_without_a_clip_is_stood_at_when_named_and_passed_over_when_searched_for() {
    let f = fixture();
    let mut s = sim(&f, &[R_SITTER_NAMED]);
    s.ai.set_furniture_facts(no_clip());
    s.run(15.0);
    let actor = FormId(R_SITTER_NAMED);
    assert_eq!(s.ai.agents[&actor].using, None);
    assert_eq!(s.ai.furniture_of(actor), None, "not kept for it");
    assert!(s.events(R_SITTER_NAMED).iter().any(|e| matches!(e, AiEvent::UsesAt { thing: Some(t), .. } if t.0 == R_CHAIR)));
    // The fixture's references are turned 1.5 themselves.
    assert!((s.ai.agents[&actor].walker.heading - 1.5 - std::f32::consts::FRAC_PI_2).abs() < 0.01);
    assert!(s.goal_met(R_SITTER_NAMED));

    let mut s = sim(&f, &[R_SITTER]);
    s.ai.set_furniture_facts(no_clip());
    s.run(15.0);
    assert_eq!(s.ai.agents[&FormId(R_SITTER)].using, Some(FormId(R_CHAIR_FAR)));
}
