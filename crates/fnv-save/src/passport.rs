//! Native TTW dual-wasteland Character Passport, cross-game portable item definitions,
//! and paired dual-world save slot helpers (`docs/design/native-ttw.md`) [design].
//!
//! Each wasteland keeps its own native `Data` + `LoadOrder` + `GameKind` (`Fallout3` in
//! Capital Wasteland, `FalloutNV` in Mojave Wasteland) with zero FormID collisions and
//! zero ESM/BSA patching. Traveling between wastelands serializes the player's identity,
//! stats, all 14 skills (preserving both Big Guns and Survival), perks, caps, and carried
//! items into a [`CharacterPassport`], persists the departing wasteland's world state in
//! `<home>/saves/dual/<playthrough_id>/<wasteland>.nvfsave`, and applies the passport onto
//! the destination wasteland.

use crate::{SaveError, EXTENSION};
use fnv_install::{guard_write, DualRuleset, EngineHome, GameKind, MojaveFirstArrival};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Format tag for serialized [`CharacterPassport`] files.
pub const PASSPORT_FORMAT: &str = "nvf.passport/1";

/// Dedicated collision-free engine-local FormID window for Native TTW cross-game portable
/// items (`[CROSS_GAME_FORM_BASE, CROSS_GAME_FORM_END)` = 40,960 IDs), strictly disjoint
/// from plugin indices (`0x00..=0xFD`), `CLONE_BASE`, `COMPILED_BASE`, `TEMP_REF_BASE`
/// low slots, Wave 2 synthetic sub-windows (`0xFE7D_A000..0xFE7D_E000`), cross-game
/// companions (`0xFE7D_E000..0xFE7E_0000`), `BULLET_SNAP_SOUND_BASE` (`0xFE7E_0000`),
/// `CAMERA_OVERLAY_BASE` (`0xFE7F_0000`), `CODEMOD_RUNTIME_FORM_BASE` (`0xFE7F_8000`),
/// `LAMBDA_BASE`, and `FormId::FIRST_DYNAMIC` [design].
pub const CROSS_GAME_FORM_BASE: u32 = 0xFE7D_0000;
/// Exclusive upper bound of the Native TTW cross-game item FormID window [design].
pub const CROSS_GAME_FORM_END: u32 = 0xFE7D_A000;
/// Collision-free base FormID window for W2-A engine-placed Transit Stations, Doors,
/// Ticket Terminals & Props (4,096 slots) [design].
pub const TRANSIT_FORM_START: u32 = 0xFE7D_A000;
pub const TRANSIT_FORM_END: u32 = 0xFE7D_B000;
/// Collision-free base FormID window for W2-C cross-wasteland synthetic Recipes (`RCPE`),
/// Categories (`RCCT`), Reloading Benches & Campfires (4,096 slots) [design].
pub const CRAFTING_FORM_START: u32 = 0xFE7D_B000;
pub const CRAFTING_FORM_END: u32 = 0xFE7D_C000;
/// Collision-free base FormID window for W2-B/W2-D synthetic Companion Perks, Bobblehead
/// Perks, Cross-Wasteland Challenges & Shared Dropbox Containers (4,096 slots) [design].
pub const RPG_FORM_START: u32 = 0xFE7D_C000;
pub const RPG_FORM_END: u32 = 0xFE7D_D000;
/// Reserved collision-free base FormID window for future Native TTW / DLC expansion
/// (4,096 slots) [design].
pub const RESERVED_FORM_START: u32 = 0xFE7D_D000;
pub const RESERVED_FORM_END: u32 = 0xFE7D_E000;
/// Collision-free base FormID window for cross-wasteland companion base forms (`NPC_`/`CREA`,
/// 4,096 slots) [design].
pub const CROSS_GAME_COMPANION_BASE: u32 = 0xFE7D_E000;
pub const CROSS_GAME_COMPANION_END: u32 = 0xFE7D_F000;
/// Collision-free dynamic (`0xFF...`) world-reference FormID window for spawned
/// cross-wasteland companion references (`ACHR`/`ACRE`, 65,536 slots) [design].
/// Using `0xFF7D_0000..0xFF7E_0000` satisfies `FormId::is_dynamic()`, so
/// `World::place_as`, physics, rendering, and save persistence treat cross-game
/// companions as first-class spawned actors while staying clear of standard
/// `0xFF00_0000+` dynamic refs and `0xFF7F_A000+` table refs.
pub const CROSS_GAME_COMPANION_REF_BASE: u32 = 0xFF7D_0000;
pub const CROSS_GAME_COMPANION_REF_END: u32 = 0xFF7E_0000;

/// Maximum cross-game item definitions allowed in a single save or passport.
pub const MAX_CROSS_GAME_ITEMS: usize = 4096;
/// Maximum active cross-wasteland companions allowed in a single save or passport.
pub const MAX_CROSS_GAME_COMPANIONS: usize = 64;

/// Returns `true` if `id` lies in the Native TTW cross-game portable item range.
pub const fn is_cross_game_form(id: u32) -> bool {
    id >= CROSS_GAME_FORM_BASE && id < CROSS_GAME_FORM_END
}

/// Returns `true` if `id` lies in the W2-A transit FormID sub-window.
pub const fn is_transit_form(id: u32) -> bool {
    id >= TRANSIT_FORM_START && id < TRANSIT_FORM_END
}

/// Returns `true` if `id` lies in the W2-C crafting FormID sub-window.
pub const fn is_crafting_form(id: u32) -> bool {
    id >= CRAFTING_FORM_START && id < CRAFTING_FORM_END
}

/// Returns `true` if `id` lies in the W2-B/W2-D RPG FormID sub-window.
pub const fn is_rpg_form(id: u32) -> bool {
    id >= RPG_FORM_START && id < RPG_FORM_END
}

/// Returns `true` if `id` lies in the reserved Native TTW FormID sub-window.
pub const fn is_reserved_dual_form(id: u32) -> bool {
    id >= RESERVED_FORM_START && id < RESERVED_FORM_END
}

/// Returns `true` if `id` lies in the Native TTW cross-game companion base range.
pub const fn is_cross_game_companion_base(id: u32) -> bool {
    id >= CROSS_GAME_COMPANION_BASE && id < CROSS_GAME_COMPANION_END
}

/// Returns `true` if `id` lies in any Native TTW engine-local base FormID window
/// (`0xFE7D_0000..0xFE7D_F000`).
pub const fn is_dual_wasteland_base_form(id: u32) -> bool {
    id >= CROSS_GAME_FORM_BASE && id < CROSS_GAME_COMPANION_END
}

/// Returns `true` if `id` lies in the Native TTW cross-game companion world-ref range.
pub const fn is_cross_game_companion_ref(id: u32) -> bool {
    id >= CROSS_GAME_COMPANION_REF_BASE && id < CROSS_GAME_COMPANION_REF_END
}

/// Summary stored in [`crate::SaveHeader::dual_wasteland`] so loading any save from a
/// Native TTW playthrough knows its playthrough ID, active wasteland, and ruleset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DualWastelandHeader {
    pub playthrough_id: String,
    pub wasteland: GameKind,
    #[serde(default)]
    pub ruleset: DualRuleset,
}

/// Optional spawn target when arriving in a wasteland for the first time (or overriding
/// spawn on transit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArrivalSpot {
    pub world_edid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_edid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<[f32; 3]>,
    #[serde(default)]
    pub heading_deg: f32,
    #[serde(default)]
    pub label: String,
}

/// Default arrival destination when entering `destination` for the first time via Native
/// TTW transit [design].
pub fn default_arrival(destination: GameKind) -> ArrivalSpot {
    match destination {
        GameKind::FalloutNV => ArrivalSpot {
            world_edid: "WastelandNV".into(),
            cell_edid: Some("Goodsprings".into()),
            pos: None,
            heading_deg: 0.0,
            label: "Mojave Wasteland — Goodsprings".into(),
        },
        GameKind::Fallout3 => ArrivalSpot {
            world_edid: "Wasteland".into(),
            cell_edid: Some("MegatonTown".into()),
            pos: None,
            heading_deg: 0.0,
            label: "Capital Wasteland — Megaton".into(),
        },
    }
}

/// A portable perk entry carried across wastelands by EditorID + rank.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortablePerk {
    pub origin: GameKind,
    pub origin_form_id: u32,
    pub edid: String,
    pub rank: u8,
}

/// Inventory item record type carried across wastelands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortableItemKind {
    Weapon,
    Armor,
    Ammo,
    Aid,
    Book,
    Key,
    Misc,
    Note,
    Light,
    ItemMod,
    CasinoChip,
    CaravanCard,
    CaravanMoney,
}

impl PortableItemKind {
    pub fn record_sig(self) -> [u8; 4] {
        match self {
            PortableItemKind::Weapon => *b"WEAP",
            PortableItemKind::Armor => *b"ARMO",
            PortableItemKind::Ammo => *b"AMMO",
            PortableItemKind::Aid => *b"ALCH",
            PortableItemKind::Book => *b"BOOK",
            PortableItemKind::Key => *b"KEYM",
            PortableItemKind::Misc => *b"MISC",
            PortableItemKind::Note => *b"NOTE",
            PortableItemKind::Light => *b"LIGH",
            PortableItemKind::ItemMod => *b"IMOD",
            PortableItemKind::CasinoChip => *b"CHIP",
            PortableItemKind::CaravanCard => *b"CCRD",
            PortableItemKind::CaravanMoney => *b"CMNY",
        }
    }
}

/// Self-contained weapon traits & model paths so a Fallout 3 weapon renders, equips, and
/// fires in the Mojave (and vice versa) via the secondary fallback VFS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortableWeaponData {
    pub damage: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<u16>,
    #[serde(default)]
    pub automatic: bool,
    #[serde(default)]
    pub fire_rate: f32,
    #[serde(default)]
    pub shots_per_sec: f32,
    #[serde(default = "default_one_f32")]
    pub attack_mult: f32,
    #[serde(default)]
    pub max_range: f32,
    #[serde(default)]
    pub clip_size: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ammo_edid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projectile_edid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_person_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hand_grip: Option<u8>,
}

fn default_one_f32() -> f32 {
    1.0
}

/// Self-contained armor traits & biped model paths so a Fallout 3 outfit renders and
/// equips in the Mojave (and vice versa) via the secondary fallback VFS.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortableArmorData {
    #[serde(default)]
    pub dr: f32,
    #[serde(default)]
    pub dt: f32,
    #[serde(default)]
    pub slots: u32,
    /// `0` = Light, `1` = Medium, `2` = Heavy.
    #[serde(default)]
    pub armor_class: u8,
    #[serde(default)]
    pub power_armor: bool,
    #[serde(default)]
    pub modulates_voice: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worn_male: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worn_female: Option<String>,
}

/// One carried inventory item exported into a [`CharacterPassport`] or persisted in a
/// save's `cross_game_items_v1` section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortableItem {
    pub origin: GameKind,
    pub origin_form_id: u32,
    pub edid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub kind: PortableItemKind,
    pub count: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<f32>,
    #[serde(default)]
    pub mods: u8,
    #[serde(default)]
    pub equipped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon: Option<PortableWeaponData>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub armor: Option<PortableArmorData>,
}

/// Durable binding of a foreign [`PortableItem`] to its assigned collision-free FormID in
/// `[CROSS_GAME_FORM_BASE, CROSS_GAME_FORM_END)` inside the current wasteland.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossGameItemBinding {
    pub form_id: u32,
    pub item: PortableItem,
}

/// Versioned `cross_game_items_v1` section persisted in `.nvfsave` so manual/quick/auto
/// saves made in a destination wasteland restore carried cross-game items cleanly on reload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CrossGameItemsSection {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<CrossGameItemBinding>,
}

impl CrossGameItemsSection {
    pub const CURRENT_VERSION: u32 = 1;
}

/// Portable companion snapshot allowing active companions (Dogmeat, Fawkes, Charon,
/// Jericho, Star Paladin Cross, RL-3, Butch, Clover, Boone, ED-E, Veronica, Cass, Rex,
/// Arcade, Raul, Lily, and mod companions) to traverse between wastelands WITH the player
/// with their full appearance, stats, inventory, and equipped gear [design].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortableCompanion {
    /// Home wasteland where this companion natively lives.
    pub origin: GameKind,
    /// Native world-reference FormID in `origin` wasteland (`ACHR`/`ACRE`).
    pub origin_ref_id: u32,
    /// Native base FormID in `origin` wasteland (`NPC_`/`CREA`).
    pub origin_base_id: u32,
    pub edid: String,
    pub name: String,
    /// `true` for creature/robot/super-mutant companions (`CREA`: Dogmeat, Fawkes, RL-3,
    /// ED-E, Rex); `false` for humanoid companions (`NPC_`: Charon, Boone, Veronica, etc.).
    pub is_creature: bool,
    #[serde(default)]
    pub female: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub race_edid: Option<String>,
    /// Skeleton NIF path relative to `meshes\` (e.g. `creatures\dog\skeleton.nif`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skeleton: Option<String>,
    /// Creature `NIFZ` body-part mesh names (empty for humanoid NPCs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub creature_models: Vec<String>,
    /// Creature `KFFZ` extra animation names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub creature_anims: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creature_kind: Option<String>,
    #[serde(default = "default_one_f64")]
    pub base_scale: f64,
    /// Serialized `PortableLook` (FaceGen, hair, eyes, head parts) for humanoid companions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<serde_json::Value>,
    pub level: i32,
    pub base_health: f32,
    #[serde(default)]
    pub health_damage: f64,
    #[serde(default)]
    pub essential: bool,
    #[serde(default)]
    pub waiting: bool,
    #[serde(default = "default_special")]
    pub special: [u8; 7],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PortableItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_cell_edid: Option<String>,
    #[serde(default)]
    pub home_pos: [f32; 3],
}

fn default_one_f64() -> f64 {
    1.0
}

fn default_special() -> [u8; 7] {
    [5; 7]
}

/// Durable binding of an active foreign companion to its collision-free base & world-ref
/// FormIDs inside `[CROSS_GAME_COMPANION_BASE, CROSS_GAME_COMPANION_REF_END)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossGameCompanionBinding {
    pub base_form_id: u32,
    pub ref_form_id: u32,
    pub companion: PortableCompanion,
}

/// Versioned `cross_game_companions_v1` section persisted in `.nvfsave` so reloading a
/// manual/quick/auto save in the destination wasteland restores cross-wasteland companions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CrossGameCompanionsSection {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<CrossGameCompanionBinding>,
}

impl CrossGameCompanionsSection {
    pub const CURRENT_VERSION: u32 = 1;
}

/// Record of a cross-wasteland companion dismissed while abroad, waiting to return home
/// when the player next visits `origin` wasteland [design].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReturningCompanion {
    pub origin: GameKind,
    pub origin_ref_id: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_cell_edid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_pos: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PortableItem>,
}

/// Cross-wasteland shared dropbox/stash persisted in `<saves>/dual/<id>/stash.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CrossWastelandStash {
    pub format: String,
    #[serde(default)]
    pub caps: i32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PortableItem>,
}

impl CrossWastelandStash {
    pub const FORMAT: &'static str = "nvf.dual_stash/1";

    pub fn new() -> Self {
        Self { format: Self::FORMAT.into(), caps: 0, items: Vec::new() }
    }
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

/// Portable challenge progress mirroring `fnv_game::game::ChallengeState`, keyed by
/// challenge EditorID in [`CharacterPassport::challenges`] [design].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PassportChallenge {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlocked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub completed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_recurring: bool,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub progress: u32,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub carry: f64,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub times: u32,
}

/// Portable faction reputation entry mirroring `fnv_game::game::PlayerState::reputation`
/// (`[infamy, fame]`), keyed by reputation EditorID in
/// [`CharacterPassport::mojave_reputations`] [design].
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PassportReputation {
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub infamy: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub fame: f64,
}

/// Full portable player state transferred between the Capital Wasteland (`Fallout3`) and
/// Mojave Wasteland (`FalloutNV`) during Native TTW transit [design].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterPassport {
    pub format: String,
    pub playthrough_id: String,
    pub origin: GameKind,
    pub destination: GameKind,
    #[serde(default)]
    pub ruleset: DualRuleset,
    #[serde(default)]
    pub play_seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<ArrivalSpot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub female: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub race_edid: Option<String>,
    /// Serialized `fnv_game::chargen::Look` (FaceGen weights, hair, eyes, skin tint).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<serde_json::Value>,
    pub level: i32,
    #[serde(default)]
    pub xp: f64,
    #[serde(default)]
    pub karma: f64,
    #[serde(default)]
    pub caps: i32,
    #[serde(default)]
    pub power_armor_training: bool,
    /// S, P, E, C, I, A, L base attributes.
    pub special: [u8; 7],
    #[serde(default)]
    pub health_damage: f64,
    #[serde(default)]
    pub rads: f64,
    /// Level-up spent points across ALL 14 skills (explicitly preserving both `Big Guns`
    /// [AV 33] and `Survival` [AV 44] across every DC <-> Mojave transfer).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skill_points: BTreeMap<u16, f64>,
    /// Permanent actor-value modifiers across ALL 14 skills (books, bobbleheads, implants,
    /// perk bonuses).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub skill_permanent: BTreeMap<u16, f64>,
    /// Tag skills across ALL 14 skills.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tag_skills: BTreeSet<u16>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub perks: Vec<PortablePerk>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PortableItem>,
    /// Active companions traversing WITH the player across wastelands [design].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub companions: Vec<PortableCompanion>,
    /// Preserved Hardcore Mode toggle across both wastelands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardcore: Option<bool>,
    /// Game days to advance on arrival for cross-country rail travel (`0.0` for instant).
    #[serde(default)]
    pub train_travel_days: f32,
    /// Whether the player holds a paid or hacked cross-country rail pass (W2-A).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rail_pass: bool,
    /// Whether the player has visited the Mojave Wasteland at least once (W2-A).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub visited_mojave: bool,
    /// Whether the player has visited the Capital Wasteland at least once (W2-A).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub visited_capital: bool,
    /// Selected first-visit Mojave arrival mode (W2-A).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival_mode: Option<MojaveFirstArrival>,
    /// Years to skip on the first DC -> Mojave rail trip (`0.0` for no year skip, W2-A).
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub travel_years_skip: f32,
    /// Learned Fallout 3 schematic tiers keyed by schematic name/EditorID (W2-C).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fo3_schematics: BTreeMap<String, u8>,
    /// Cross-wasteland challenge progress keyed by challenge EditorID (W2-D).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub challenges: BTreeMap<String, PassportChallenge>,
    /// Mojave faction reputations keyed by `REPU` EditorID (W2-D).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mojave_reputations: BTreeMap<String, PassportReputation>,
    #[serde(default)]
    pub saved_unix: u64,
}

impl CharacterPassport {
    pub fn new(playthrough_id: impl Into<String>, origin: GameKind, destination: GameKind, ruleset: DualRuleset) -> Self {
        Self {
            format: PASSPORT_FORMAT.into(),
            playthrough_id: playthrough_id.into(),
            origin,
            destination,
            ruleset,
            play_seconds: 0.0,
            arrival: Some(default_arrival(destination)),
            name: None,
            female: None,
            race_edid: None,
            look: None,
            level: 1,
            xp: 0.0,
            karma: 0.0,
            caps: 0,
            power_armor_training: false,
            special: [5; 7],
            health_damage: 0.0,
            rads: 0.0,
            skill_points: BTreeMap::new(),
            skill_permanent: BTreeMap::new(),
            tag_skills: BTreeSet::new(),
            perks: Vec::new(),
            items: Vec::new(),
            companions: Vec::new(),
            hardcore: None,
            train_travel_days: 0.0,
            rail_pass: false,
            visited_mojave: false,
            visited_capital: false,
            arrival_mode: None,
            travel_years_skip: 0.0,
            fo3_schematics: BTreeMap::new(),
            challenges: BTreeMap::new(),
            mojave_reputations: BTreeMap::new(),
            saved_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.format != PASSPORT_FORMAT {
            return Err(format!("unsupported passport format {:?} (expected {PASSPORT_FORMAT})", self.format));
        }
        validate_playthrough_id(&self.playthrough_id)?;
        if self.items.len() > MAX_CROSS_GAME_ITEMS {
            return Err(format!("passport carries {} items, exceeding cap {MAX_CROSS_GAME_ITEMS}", self.items.len()));
        }
        if self.companions.len() > MAX_CROSS_GAME_COMPANIONS {
            return Err(format!(
                "passport carries {} companions, exceeding cap {MAX_CROSS_GAME_COMPANIONS}",
                self.companions.len()
            ));
        }
        Ok(())
    }
}

/// Validate a playthrough directory identifier (ASCII alphanumeric, `-`, `_`; 1..=64 chars).
pub fn validate_playthrough_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 64 {
        return Err(format!("invalid dual-wasteland playthrough ID {id:?}: must be 1..=64 chars"));
    }
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("invalid dual-wasteland playthrough ID {id:?}: ASCII letters, digits, '-' and '_' only"));
    }
    Ok(())
}

/// Generate a fresh filename-safe playthrough ID (`dw-<unix_secs>-<pid>`).
pub fn new_playthrough_id() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("dw-{secs}-{}", std::process::id())
}

/// File name of the paired world save inside `<home>/saves/dual/<playthrough_id>/`.
pub fn wasteland_save_filename(kind: GameKind) -> String {
    match kind {
        GameKind::Fallout3 => format!("capital.{EXTENSION}"),
        GameKind::FalloutNV => format!("mojave.{EXTENSION}"),
    }
}

/// Path to the paired save for `kind` under `home`.
pub fn dual_save_path(home: &EngineHome, playthrough_id: &str, kind: GameKind) -> Result<PathBuf, SaveError> {
    validate_playthrough_id(playthrough_id).map_err(|_| SaveError::BadName(playthrough_id.to_string()))?;
    Ok(home.dual_playthrough_dir(playthrough_id).join(wasteland_save_filename(kind)))
}

/// Path to the paired passport JSON under `home`.
pub fn dual_passport_path(home: &EngineHome, playthrough_id: &str) -> Result<PathBuf, SaveError> {
    validate_playthrough_id(playthrough_id).map_err(|_| SaveError::BadName(playthrough_id.to_string()))?;
    Ok(home.dual_playthrough_dir(playthrough_id).join("passport.json"))
}

/// Path to the cross-wasteland shared dropbox/stash JSON under `home`.
pub fn dual_stash_path(home: &EngineHome, playthrough_id: &str) -> Result<PathBuf, SaveError> {
    validate_playthrough_id(playthrough_id).map_err(|_| SaveError::BadName(playthrough_id.to_string()))?;
    Ok(home.dual_playthrough_dir(playthrough_id).join("stash.json"))
}

/// Path to the dismissed-companion return queue JSON under `home`.
pub fn dual_returning_path(home: &EngineHome, playthrough_id: &str) -> Result<PathBuf, SaveError> {
    validate_playthrough_id(playthrough_id).map_err(|_| SaveError::BadName(playthrough_id.to_string()))?;
    Ok(home.dual_playthrough_dir(playthrough_id).join("returning_companions.json"))
}

pub fn write_stash(path: &Path, stash: &CrossWastelandStash) -> Result<(), SaveError> {
    guard_write(path, None)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| SaveError::Io(parent.to_path_buf(), e))?;
    }
    let bytes = serde_json::to_vec_pretty(stash).map_err(|e| SaveError::Json(path.to_path_buf(), e))?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    {
        let mut f = fs::File::create(&tmp).map_err(|e| SaveError::Io(tmp.clone(), e))?;
        f.write_all(&bytes).map_err(|e| SaveError::Io(tmp.clone(), e))?;
        f.sync_all().map_err(|e| SaveError::Io(tmp.clone(), e))?;
    }
    fs::rename(&tmp, path).map_err(|e| SaveError::Io(path.to_path_buf(), e))?;
    Ok(())
}

pub fn read_stash(path: &Path) -> Result<CrossWastelandStash, SaveError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| SaveError::Json(path.to_path_buf(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CrossWastelandStash::new()),
        Err(e) => Err(SaveError::Io(path.to_path_buf(), e)),
    }
}

/// Read the pending returning-companions queue (`returning_companions.json`), returning
/// an empty list when absent.
pub fn read_returning_companions(path: &Path) -> Result<Vec<ReturningCompanion>, SaveError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| SaveError::Json(path.to_path_buf(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(SaveError::Io(path.to_path_buf(), e)),
    }
}

/// Atomically write the returning-companions queue (`returning_companions.json`), guarded
/// against writing into any original game install or user directory.
pub fn write_returning_companions(path: &Path, list: &[ReturningCompanion]) -> Result<(), SaveError> {
    guard_write(path, None)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| SaveError::Io(parent.to_path_buf(), e))?;
    }
    let bytes = serde_json::to_vec_pretty(list).map_err(|e| SaveError::Json(path.to_path_buf(), e))?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    {
        let mut f = fs::File::create(&tmp).map_err(|e| SaveError::Io(tmp.clone(), e))?;
        f.write_all(&bytes).map_err(|e| SaveError::Io(tmp.clone(), e))?;
        f.sync_all().map_err(|e| SaveError::Io(tmp.clone(), e))?;
    }
    fs::rename(&tmp, path).map_err(|e| SaveError::Io(path.to_path_buf(), e))?;
    Ok(())
}

pub(crate) fn validate_cross_game_companions_section(section: &CrossGameCompanionsSection) -> Result<(), String> {
    if section.version != CrossGameCompanionsSection::CURRENT_VERSION {
        return Err(format!("unsupported cross_game_companions_v1 version {}", section.version));
    }
    if section.bindings.len() > MAX_CROSS_GAME_COMPANIONS {
        return Err(format!(
            "cross_game_companions_v1 bindings count {} exceeds cap {MAX_CROSS_GAME_COMPANIONS}",
            section.bindings.len()
        ));
    }
    let mut seen_bases = BTreeSet::new();
    let mut seen_refs = BTreeSet::new();
    for (idx, b) in section.bindings.iter().enumerate() {
        if !is_cross_game_companion_base(b.base_form_id) {
            return Err(format!(
                "cross_game_companions_v1 binding[{idx}] base_form_id {:#010X} is outside [{:#010X}, {:#010X})",
                b.base_form_id, CROSS_GAME_COMPANION_BASE, CROSS_GAME_COMPANION_END
            ));
        }
        if !is_cross_game_companion_ref(b.ref_form_id) {
            return Err(format!(
                "cross_game_companions_v1 binding[{idx}] ref_form_id {:#010X} is outside [{:#010X}, {:#010X})",
                b.ref_form_id, CROSS_GAME_COMPANION_REF_BASE, CROSS_GAME_COMPANION_REF_END
            ));
        }
        if !seen_bases.insert(b.base_form_id) {
            return Err(format!(
                "cross_game_companions_v1 duplicate base_form_id {:#010X}",
                b.base_form_id
            ));
        }
        if !seen_refs.insert(b.ref_form_id) {
            return Err(format!(
                "cross_game_companions_v1 duplicate ref_form_id {:#010X}",
                b.ref_form_id
            ));
        }
        if b.companion.items.len() > MAX_CROSS_GAME_ITEMS {
            return Err(format!(
                "cross_game_companions_v1 binding[{idx}] companion items count {} exceeds cap {MAX_CROSS_GAME_ITEMS}",
                b.companion.items.len()
            ));
        }
    }
    Ok(())
}

/// Atomically write a [`CharacterPassport`] JSON file, guarded against writing into any
/// original game install or user directory.
pub fn write_passport(path: &Path, passport: &CharacterPassport) -> Result<(), SaveError> {
    passport.validate().map_err(|_| SaveError::BadName(passport.playthrough_id.clone()))?;
    guard_write(path, None)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| SaveError::Io(parent.to_path_buf(), e))?;
    }
    let bytes = serde_json::to_vec_pretty(passport).map_err(|e| SaveError::Json(path.to_path_buf(), e))?;
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    {
        let mut f = fs::File::create(&tmp).map_err(|e| SaveError::Io(tmp.clone(), e))?;
        f.write_all(&bytes).map_err(|e| SaveError::Io(tmp.clone(), e))?;
        f.sync_all().map_err(|e| SaveError::Io(tmp.clone(), e))?;
    }
    fs::rename(&tmp, path).map_err(|e| SaveError::Io(path.to_path_buf(), e))?;
    Ok(())
}

/// Read and validate a [`CharacterPassport`] JSON file from disk.
pub fn read_passport(path: &Path) -> Result<CharacterPassport, SaveError> {
    let bytes = fs::read(path).map_err(|e| SaveError::Io(path.to_path_buf(), e))?;
    let passport: CharacterPassport = serde_json::from_slice(&bytes).map_err(|e| SaveError::Json(path.to_path_buf(), e))?;
    if let Err(msg) = passport.validate() {
        return Err(SaveError::Io(path.to_path_buf(), std::io::Error::new(std::io::ErrorKind::InvalidData, msg)));
    }
    Ok(passport)
}

pub(crate) fn validate_cross_game_items_section(section: &CrossGameItemsSection) -> Result<(), String> {
    if section.version != CrossGameItemsSection::CURRENT_VERSION {
        return Err(format!("unsupported cross_game_items_v1 version {}", section.version));
    }
    if section.bindings.len() > MAX_CROSS_GAME_ITEMS {
        return Err(format!(
            "cross_game_items_v1 bindings count {} exceeds cap {MAX_CROSS_GAME_ITEMS}",
            section.bindings.len()
        ));
    }
    let mut seen = BTreeSet::new();
    for (idx, b) in section.bindings.iter().enumerate() {
        if !is_cross_game_form(b.form_id) {
            return Err(format!(
                "cross_game_items_v1 binding[{idx}] form_id {:#010X} is outside [{:#010X}, {:#010X})",
                b.form_id, CROSS_GAME_FORM_BASE, CROSS_GAME_FORM_END
            ));
        }
        if !seen.insert(b.form_id) {
            return Err(format!(
                "cross_game_items_v1 duplicate form_id {:#010X}",
                b.form_id
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passport_roundtrip_preserves_all_14_skills_and_portable_items() {
        let dir = std::env::temp_dir().join(format!("nvf-passport-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let home = EngineHome::new(&dir);

        let mut p = CharacterPassport::new("dw-test-001", GameKind::Fallout3, GameKind::FalloutNV, DualRuleset::Native);
        p.name = Some("Lone Courier".into());
        p.female = Some(true);
        p.race_edid = Some("Caucasian".into());
        p.level = 14;
        p.xp = 12_345.0;
        p.karma = 450.0;
        p.caps = 2750;
        p.power_armor_training = true;
        p.special = [6, 7, 6, 5, 8, 6, 7];
        // Both Big Guns (33) and Survival (44) preserved simultaneously.
        p.skill_points.insert(33, 35.0);
        p.skill_points.insert(44, 22.0);
        p.skill_permanent.insert(33, 10.0);
        p.skill_permanent.insert(44, 5.0);
        p.tag_skills.insert(33);
        p.tag_skills.insert(44);
        p.perks.push(PortablePerk {
            origin: GameKind::Fallout3,
            origin_form_id: 0x0003_1DE2,
            edid: "BloodyMess".into(),
            rank: 1,
        });
        p.items.push(PortableItem {
            origin: GameKind::Fallout3,
            origin_form_id: 0x0000_080B,
            edid: "WeapChineseAssaultRifle".into(),
            name: Some("Chinese Assault Rifle".into()),
            kind: PortableItemKind::Weapon,
            count: 1,
            condition: Some(0.87),
            mods: 0,
            equipped: true,
            value: Some(500),
            weight: Some(7.0),
            health: Some(125),
            icon: Some("interface\\icons\\pipboyimages\\weapons\\weapons_chinese_assault_rifle.dds".into()),
            weapon: Some(PortableWeaponData {
                damage: 11,
                skill: Some(41),
                automatic: true,
                fire_rate: 8.0,
                shots_per_sec: 8.0,
                attack_mult: 1.0,
                max_range: 2048.0,
                clip_size: 24,
                anim_type: Some("Rifle - Automatic (2 Hand)".into()),
                ammo_edid: Some("Ammo556mm".into()),
                projectile_edid: Some("Projectile556mm".into()),
                model: Some("meshes\\weapons\\2handautomatic\\chineseassaultrifle.nif".into()),
                first_person_model: Some("meshes\\weapons\\2handautomatic\\1stpersonchineseassaultrifle.nif".into()),
                hand_grip: Some(2),
            }),
            armor: None,
        });

        let path = dual_passport_path(&home, "dw-test-001").unwrap();
        write_passport(&path, &p).unwrap();
        let back = read_passport(&path).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.skill_points.get(&33), Some(&35.0));
        assert_eq!(back.skill_points.get(&44), Some(&22.0));
        assert!(back.tag_skills.contains(&33) && back.tag_skills.contains(&44));

        assert_eq!(
            dual_save_path(&home, "dw-test-001", GameKind::Fallout3).unwrap().file_name().unwrap(),
            "capital.nvfsave"
        );
        assert_eq!(
            dual_save_path(&home, "dw-test-001", GameKind::FalloutNV).unwrap().file_name().unwrap(),
            "mojave.nvfsave"
        );
        assert!(validate_playthrough_id("../escape").is_err());

        // Returning companions queue round-trips through guarded atomic write.
        let ret_path = dual_returning_path(&home, "dw-test-001").unwrap();
        let ret = vec![ReturningCompanion {
            origin: GameKind::Fallout3,
            origin_ref_id: 0x0002_B8E1,
            name: "Charon".into(),
            home_cell_edid: Some("Underworld".into()),
            home_pos: Some([10.0, 20.0, 30.0]),
            items: Vec::new(),
        }];
        write_returning_companions(&ret_path, &ret).unwrap();
        assert_eq!(read_returning_companions(&ret_path).unwrap(), ret);

        // PluginRemap & is_gone preserve cross-game item and companion base FormIDs across load-order shifts.
        let pe = |name: &str| crate::PluginEntry { name: name.into(), size: 0 };
        let remap = crate::PluginRemap::new(
            &[pe("FalloutNV.esm"), pe("OldMod.esp")],
            &[pe("FalloutNV.esm"), pe("NewMod.esp"), pe("OldMod.esp")],
        );
        assert_eq!(remap.form(CROSS_GAME_FORM_BASE), crate::Remapped::Kept(CROSS_GAME_FORM_BASE));
        assert_eq!(remap.form(CROSS_GAME_COMPANION_BASE), crate::Remapped::Kept(CROSS_GAME_COMPANION_BASE));
        assert!(!crate::is_gone(CROSS_GAME_FORM_BASE));
        assert!(!crate::is_gone(CROSS_GAME_COMPANION_BASE));

        // Duplicate binding FormIDs are rejected by section validation.
        let dup_item = CrossGameItemsSection {
            version: CrossGameItemsSection::CURRENT_VERSION,
            bindings: vec![
                CrossGameItemBinding { form_id: CROSS_GAME_FORM_BASE, item: p.items[0].clone() },
                CrossGameItemBinding { form_id: CROSS_GAME_FORM_BASE, item: p.items[0].clone() },
            ],
        };
        assert!(validate_cross_game_items_section(&dup_item).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave2_form_windows_are_disjoint_and_preserved_by_remap() {
        const {
            assert!(CROSS_GAME_FORM_BASE < CROSS_GAME_FORM_END);
            assert!(CROSS_GAME_COMPANION_BASE < CROSS_GAME_COMPANION_END);
            assert!(CROSS_GAME_COMPANION_REF_BASE < CROSS_GAME_COMPANION_REF_END);
            assert!(MAX_CROSS_GAME_ITEMS <= (CROSS_GAME_FORM_END - CROSS_GAME_FORM_BASE) as usize);
        }
        assert_eq!(CROSS_GAME_FORM_END, TRANSIT_FORM_START);
        assert_eq!(TRANSIT_FORM_END, CRAFTING_FORM_START);
        assert_eq!(CRAFTING_FORM_END, RPG_FORM_START);
        assert_eq!(RPG_FORM_END, RESERVED_FORM_START);
        assert_eq!(RESERVED_FORM_END, CROSS_GAME_COMPANION_BASE);

        assert!(is_cross_game_form(CROSS_GAME_FORM_BASE));
        assert!(!is_cross_game_form(TRANSIT_FORM_START));
        assert!(is_transit_form(TRANSIT_FORM_START));
        assert!(is_transit_form(TRANSIT_FORM_END - 1));
        assert!(!is_transit_form(CRAFTING_FORM_START));
        assert!(is_crafting_form(CRAFTING_FORM_START));
        assert!(is_rpg_form(RPG_FORM_START));
        assert!(is_reserved_dual_form(RESERVED_FORM_START));
        assert!(is_cross_game_companion_base(CROSS_GAME_COMPANION_BASE));
        assert!(!is_dual_wasteland_base_form(CROSS_GAME_COMPANION_END));

        let pe = |name: &str| crate::PluginEntry { name: name.into(), size: 0 };
        let remap = crate::PluginRemap::new(
            &[pe("FalloutNV.esm"), pe("OldMod.esp")],
            &[pe("FalloutNV.esm"), pe("NewMod.esp"), pe("OldMod.esp")],
        );
        for id in [
            CROSS_GAME_FORM_BASE,
            TRANSIT_FORM_START,
            CRAFTING_FORM_START,
            RPG_FORM_START,
            RESERVED_FORM_START,
            CROSS_GAME_COMPANION_BASE,
        ] {
            assert!(is_dual_wasteland_base_form(id));
            assert_eq!(remap.form(id), crate::Remapped::Kept(id));
            assert!(!crate::is_gone(id));
        }
    }

    #[test]
    fn passport_wave1_json_backwards_compat_and_wave2_fields_roundtrip() {
        let wave1_json = serde_json::json!({
            "format": PASSPORT_FORMAT,
            "playthrough_id": "dw-w1-legacy",
            "origin": "fallout3",
            "destination": "fallout_n_v",
            "level": 12,
            "special": [5, 5, 5, 5, 5, 5, 5]
        });
        let legacy: CharacterPassport = serde_json::from_value(wave1_json).unwrap();
        assert!(!legacy.rail_pass);
        assert!(!legacy.visited_mojave);
        assert!(!legacy.visited_capital);
        assert_eq!(legacy.arrival_mode, None);
        assert_eq!(legacy.travel_years_skip, 0.0);
        assert!(legacy.fo3_schematics.is_empty());
        assert!(legacy.challenges.is_empty());
        assert!(legacy.mojave_reputations.is_empty());

        let mut w2 = CharacterPassport::new("dw-w2-001", GameKind::Fallout3, GameKind::FalloutNV, DualRuleset::UnifiedFnv);
        w2.rail_pass = true;
        w2.visited_mojave = true;
        w2.visited_capital = true;
        w2.arrival_mode = Some(MojaveFirstArrival::DocMitchellOpening);
        w2.travel_years_skip = 9.0;
        w2.fo3_schematics.insert("RailwayRifle".into(), 3);
        w2.challenges.insert(
            "LordDeath".into(),
            PassportChallenge {
                unlocked: true,
                completed: false,
                not_recurring: false,
                progress: 145,
                carry: 0.5,
                times: 0,
            },
        );
        w2.mojave_reputations.insert(
            "RepNVNCR".into(),
            PassportReputation { infamy: 2.0, fame: 15.0 },
        );
        let raw = serde_json::to_string(&w2).unwrap();
        let decoded: CharacterPassport = serde_json::from_str(&raw).unwrap();
        assert_eq!(decoded, w2);
    }
}
