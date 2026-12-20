//! Physical in-game cross-country train stations, ticket/Science bypass flow,
//! first-visit time-skip math, and arrival metadata for Native TTW (`W2-A`) [design].
//!
//! - **Strictly gated on `g.dual_rules().is_some()`**: zero base forms or references are
//!   created in single-game Fallout: New Vegas, single-game Fallout 3, or classic MPI TTW.
//! - **Zero copyrighted TTW assets**: every station piece uses a verified native Bethesda
//!   `.nif` mesh from `Fallout - Meshes.bsa`.
//! - **Collision-free FormID layout**:
//!   - Runtime base forms (`ACTI`/`STAT` + `TTWRailPass` item) live in
//!     `[TRANSIT_FORM_START, TRANSIT_FORM_END)` (`0xFE7D_A000..0xFE7D_B000`).
//!   - Engine-placed world references mirror the logical slots `0xFE7D_A001..=0xFE7D_A014`
//!     in the dynamic range `[TRANSIT_REF_BASE, TRANSIT_REF_END)` (`0xFF7E_A000..0xFF7E_B000`)
//!     so `FormId::is_dynamic()` holds (required by `fnv_sim::World::place_as`), while
//!     staying strictly disjoint from `CROSS_GAME_COMPANION_REF_BASE` (`0xFF7D_0000..0xFF7E_0000`),
//!     `armwrestle_table`/`drink_table` (`0xFF7F_A000+`), and ordinary `0xFF00_0000+` drops.
//! - **Verified ESM cells & anchors** (read-only scan of `Fallout3.esm` & `FalloutNV.esm`):
//!   - Megaton: `MegatonTown` (`0x0000_10EC`), anchor `MegatonGateHouse01Dest` (`0x0006_D4AD`)
//!   - Rivet City: `RivetCityExterior04` (`0x0000_0DAE`), anchor `MetroSignGeneric01` (`0x0006_AC45`)
//!   - DC Metro plaza (`DCworld06`): `MVSHotelEntrance` (`0x0002_5B9A`)
//!   - Freeside North (`FreesideNorthWorld`): `FreesideNorthBodyguards` (`0x0012_DA68`),
//!     anchor `RRSign` (`0x0012_DE03`)
//!   - Goodsprings: `Goodsprings` (`0x000D_AEBB`), anchor `SignStop01` (`0x0010_5A65`)

use crate::actor_values as av;
use crate::dual_wasteland::CAPS_FORM;
use crate::functions::actor;
use crate::game::Game;
use fnv_install::{DualWastelandRules, GameKind};
use fnv_save::{CharacterPassport, TRANSIT_FORM_START};
use fnv_sim::forms::{BaseData, BaseForm, Item, ItemKind};
use fnv_sim::FormId;

// ---------------------------------------------------------------------------
// Collision-free FormID windows & logical slots
// ---------------------------------------------------------------------------

/// Exclusive dynamic world-reference mirror window matching `TRANSIT_FORM_START..TRANSIT_FORM_END`
/// (`0xFE7D_A000..0xFE7D_B000`). Dynamic `0xFF` high byte is required by `World::place_as`.
pub const TRANSIT_REF_BASE: u32 = 0xFF7E_A000;
pub const TRANSIT_REF_END: u32 = 0xFF7E_B000;

/// Logical slot IDs inside `TRANSIT_FORM_START..TRANSIT_FORM_END` (`0xFE7D_A000..0xFE7D_B000`).
pub const SLOT_MEGATON_DOOR: u32 = TRANSIT_FORM_START + 0x001; // 0xFE7D_A001
pub const SLOT_MEGATON_KIOSK: u32 = TRANSIT_FORM_START + 0x002; // 0xFE7D_A002
pub const SLOT_MEGATON_ARCH: u32 = TRANSIT_FORM_START + 0x003; // 0xFE7D_A003
pub const SLOT_RIVET_DOOR: u32 = TRANSIT_FORM_START + 0x004; // 0xFE7D_A004
pub const SLOT_RIVET_KIOSK: u32 = TRANSIT_FORM_START + 0x005; // 0xFE7D_A005
pub const SLOT_DC06_FACADE: u32 = TRANSIT_FORM_START + 0x006; // 0xFE7D_A006
pub const SLOT_DC06_TURNSTILE: u32 = TRANSIT_FORM_START + 0x007; // 0xFE7D_A007
pub const SLOT_DC06_KIOSK: u32 = TRANSIT_FORM_START + 0x008; // 0xFE7D_A008
pub const SLOT_FREESIDE_CAR: u32 = TRANSIT_FORM_START + 0x011; // 0xFE7D_A011
pub const SLOT_FREESIDE_KIOSK: u32 = TRANSIT_FORM_START + 0x012; // 0xFE7D_A012
pub const SLOT_FREESIDE_LAMP: u32 = TRANSIT_FORM_START + 0x013; // 0xFE7D_A013
pub const SLOT_GOODSPRINGS_KIOSK: u32 = TRANSIT_FORM_START + 0x014; // 0xFE7D_A014

/// Dynamic world-reference FormIDs (`0xFF7E_A0xx`) used with `World::place_as`.
pub const MEGATON_DOOR_REF: FormId = FormId(TRANSIT_REF_BASE + 0x001);
pub const MEGATON_KIOSK_REF: FormId = FormId(TRANSIT_REF_BASE + 0x002);
pub const MEGATON_ARCH_REF: FormId = FormId(TRANSIT_REF_BASE + 0x003);
pub const RIVET_DOOR_REF: FormId = FormId(TRANSIT_REF_BASE + 0x004);
pub const RIVET_KIOSK_REF: FormId = FormId(TRANSIT_REF_BASE + 0x005);
pub const DC06_FACADE_REF: FormId = FormId(TRANSIT_REF_BASE + 0x006);
pub const DC06_TURNSTILE_REF: FormId = FormId(TRANSIT_REF_BASE + 0x007);
pub const DC06_KIOSK_REF: FormId = FormId(TRANSIT_REF_BASE + 0x008);
pub const FREESIDE_CAR_REF: FormId = FormId(TRANSIT_REF_BASE + 0x011);
pub const FREESIDE_KIOSK_REF: FormId = FormId(TRANSIT_REF_BASE + 0x012);
pub const FREESIDE_LAMP_REF: FormId = FormId(TRANSIT_REF_BASE + 0x013);
pub const GOODSPRINGS_KIOSK_REF: FormId = FormId(TRANSIT_REF_BASE + 0x014);

/// Runtime `ACTI`/`STAT` base forms inside `0xFE7D_A100..0xFE7D_A200`.
pub const BASE_DOOR_TO_MOJAVE: FormId = FormId(TRANSIT_FORM_START + 0x101); // 0xFE7D_A101
pub const BASE_DOOR_TO_CAPITAL: FormId = FormId(TRANSIT_FORM_START + 0x102); // 0xFE7D_A102
pub const BASE_KIOSK_TO_MOJAVE: FormId = FormId(TRANSIT_FORM_START + 0x103); // 0xFE7D_A103
pub const BASE_KIOSK_TO_CAPITAL: FormId = FormId(TRANSIT_FORM_START + 0x104); // 0xFE7D_A104
pub const BASE_ARCH_STAT: FormId = FormId(TRANSIT_FORM_START + 0x105); // 0xFE7D_A105
pub const BASE_FACADE_STAT: FormId = FormId(TRANSIT_FORM_START + 0x106); // 0xFE7D_A106
pub const BASE_TURNSTILE_STAT: FormId = FormId(TRANSIT_FORM_START + 0x107); // 0xFE7D_A107
pub const BASE_BOXCAR_DOOR: FormId = FormId(TRANSIT_FORM_START + 0x108); // 0xFE7D_A108
pub const BASE_LAMP_STAT: FormId = FormId(TRANSIT_FORM_START + 0x109); // 0xFE7D_A109

/// Zero-weight inventory item representing a paid or Science-hacked Cross-Country Rail Pass.
/// Lives inside `TRANSIT_FORM_START..TRANSIT_FORM_END` and persists automatically through
/// `.nvfsave` and `CharacterPassport` without touching `PlayerState` [design].
pub const RAIL_PASS_BASE: FormId = FormId(TRANSIT_FORM_START + 0x110); // 0xFE7D_A110
pub const RAIL_PASS_EDID: &str = "TTWRailPass";
pub const RAIL_PASS_NAME: &str = "Cross-Country Rail Pass";

// ---------------------------------------------------------------------------
// Verified native Bethesda BSA mesh paths (0 TTW assets)
// ---------------------------------------------------------------------------

/// Verified in `Fallout3` `Fallout - Meshes.bsa`.
pub const MESH_METRO_DOOR: &str = r"meshes\architecture\urban\metro\metroentrancedoor01.nif";
/// Verified in both `Fallout3` and `FalloutNV` `Fallout - Meshes.bsa`.
pub const MESH_TICKET_KIOSK: &str = r"meshes\architecture\urban\metro\metroparkingticketdispensor01.nif";
/// Verified in `Fallout3` `Fallout - Meshes.bsa`.
pub const MESH_METRO_ARCH: &str = r"meshes\architecture\urban\metro\metroentrance01.nif";
/// Verified in `Fallout3` `Fallout - Meshes.bsa`.
pub const MESH_STATION_FACADE: &str = r"meshes\architecture\urban\metro\metrotrainstation01.nif";
/// Verified in `Fallout3` `Fallout - Meshes.bsa`.
pub const MESH_TURNSTILE: &str = r"meshes\dungeons\metro\clutter\metturnstile01.nif";
/// Verified in both `Fallout3` and `FalloutNV` `Fallout - Meshes.bsa`.
pub const MESH_BOXCAR: &str = r"meshes\vehicles\boxcar.nif";
/// Verified in `FalloutNV` `Fallout - Meshes.bsa`.
pub const MESH_TRAIN_LAMP: &str = r"meshes\architecture\trainstation\trainstationinterior\nv_trainstation_lamp.nif";

/// Default rail fare in bottle caps when `dual_rules` isn't passed to a pure prompt helper.
pub const DEFAULT_RAIL_FARE_CAPS: i32 = 500;

/// Default ground-snap probe window (game units above / below target z).
const SNAP_UP: f32 = 256.0;
const SNAP_DOWN: f32 = 512.0;

// ---------------------------------------------------------------------------
// Station & prop descriptors
// ---------------------------------------------------------------------------

/// One physical piece of a Native TTW transit station.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitProp {
    /// Logical slot ID in `0xFE7D_A000..0xFE7D_B000`.
    pub slot_id: u32,
    /// Dynamic world-reference FormID in `0xFF7E_A000..0xFF7E_B000`.
    pub ref_id: FormId,
    /// Runtime base form in `0xFE7D_A100..0xFE7D_A200`.
    pub base_id: FormId,
    /// Record signature (`ACTI` for interactive doors/kiosks, `STAT` for scenery).
    pub sig: [u8; 4],
    /// Display name shown on the crosshair prompt (for interactive pieces) and logs.
    pub name: &'static str,
    /// Editor ID registered in `GameData` runtime overlay.
    pub edid: &'static str,
    /// Verified native Bethesda BSA mesh path.
    pub model_path: &'static str,
    /// Offset relative to the station's anchor landmark `[dx, dy, dz]`.
    pub offset: [f32; 3],
    /// Heading relative to Z (radians; 0 faces +Y north).
    pub heading_rad: f32,
    /// Whether activating with `E` opens the transit boarding / ticket modal.
    pub interactive: bool,
    /// `true` for ticket kiosks, `false` for boarding doors / rail cars / scenery.
    pub is_kiosk: bool,
    /// Whether this piece's collision is fixed in place.
    pub scale: f32,
}

/// A bidirectional cross-country train/transit hub placed in a canonical exterior cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransitStation {
    pub id: &'static str,
    pub name: &'static str,
    pub wasteland: GameKind,
    pub destination: GameKind,
    /// Canonical cell EditorID verified in the real ESM.
    pub cell_edid: &'static str,
    /// Alternate cell EditorID alias (e.g. `RivetCityExterior` prefix) matched by hub helpers.
    pub cell_alias: Option<&'static str>,
    /// Verified cell FormID in `wasteland`'s master ESM.
    pub cell_form_id: FormId,
    /// Optional verified landmark reference FormID for anchor-relative placement.
    pub anchor_ref: Option<FormId>,
    /// Verified landmark coordinates used when `anchor_ref` is absent (e.g. synthetic tests).
    pub fallback_anchor_pos: [f32; 3],
    /// Primary interactive door / train-car ref.
    pub door_ref: FormId,
    /// Primary interactive ticket-kiosk ref.
    pub kiosk_ref: FormId,
    /// All physical pieces belonging to this station.
    pub props: &'static [TransitProp],
}

const MEGATON_PROPS: &[TransitProp] = &[
    TransitProp {
        slot_id: SLOT_MEGATON_DOOR,
        ref_id: MEGATON_DOOR_REF,
        base_id: BASE_DOOR_TO_MOJAVE,
        sig: *b"ACTI",
        name: "Cross-Country Rail Station (To Mojave)",
        edid: "TTWMegatonRailDoor",
        model_path: MESH_METRO_DOOR,
        offset: [220.0, 320.0, 0.0],
        heading_rad: std::f32::consts::PI,
        interactive: true,
        is_kiosk: false,
        scale: 1.0,
    },
    TransitProp {
        slot_id: SLOT_MEGATON_KIOSK,
        ref_id: MEGATON_KIOSK_REF,
        base_id: BASE_KIOSK_TO_MOJAVE,
        sig: *b"ACTI",
        name: "Cross-Country Rail Ticket Kiosk",
        edid: "TTWMegatonTicketKiosk",
        model_path: MESH_TICKET_KIOSK,
        offset: [110.0, 220.0, 0.0],
        heading_rad: std::f32::consts::PI,
        interactive: true,
        is_kiosk: true,
        scale: 1.0,
    },
    TransitProp {
        slot_id: SLOT_MEGATON_ARCH,
        ref_id: MEGATON_ARCH_REF,
        base_id: BASE_ARCH_STAT,
        sig: *b"STAT",
        name: "Metro Station Arch",
        edid: "TTWMegatonStationArch",
        model_path: MESH_METRO_ARCH,
        offset: [220.0, 360.0, 0.0],
        heading_rad: std::f32::consts::PI,
        interactive: false,
        is_kiosk: false,
        scale: 1.0,
    },
];

const RIVET_CITY_PROPS: &[TransitProp] = &[
    TransitProp {
        slot_id: SLOT_RIVET_DOOR,
        ref_id: RIVET_DOOR_REF,
        base_id: BASE_DOOR_TO_MOJAVE,
        sig: *b"ACTI",
        name: "Cross-Country Rail Station (To Mojave)",
        edid: "TTWRivetCityRailDoor",
        model_path: MESH_METRO_DOOR,
        offset: [-140.0, 120.0, 0.0],
        heading_rad: std::f32::consts::FRAC_PI_2,
        interactive: true,
        is_kiosk: false,
        scale: 1.0,
    },
    TransitProp {
        slot_id: SLOT_RIVET_KIOSK,
        ref_id: RIVET_KIOSK_REF,
        base_id: BASE_KIOSK_TO_MOJAVE,
        sig: *b"ACTI",
        name: "Cross-Country Rail Ticket Kiosk",
        edid: "TTWRivetCityTicketKiosk",
        model_path: MESH_TICKET_KIOSK,
        offset: [-60.0, 60.0, 0.0],
        heading_rad: std::f32::consts::FRAC_PI_2,
        interactive: true,
        is_kiosk: true,
        scale: 1.0,
    },
];

const DC06_PLAZA_PROPS: &[TransitProp] = &[
    TransitProp {
        slot_id: SLOT_DC06_FACADE,
        ref_id: DC06_FACADE_REF,
        base_id: BASE_FACADE_STAT,
        sig: *b"STAT",
        name: "Union Rail Station",
        edid: "TTWDC06StationFacade",
        model_path: MESH_STATION_FACADE,
        offset: [0.0, 0.0, 0.0],
        heading_rad: 0.0,
        interactive: false,
        is_kiosk: false,
        scale: 1.0,
    },
    TransitProp {
        slot_id: SLOT_DC06_TURNSTILE,
        ref_id: DC06_TURNSTILE_REF,
        base_id: BASE_TURNSTILE_STAT,
        sig: *b"STAT",
        name: "Station Turnstile",
        edid: "TTWDC06Turnstile",
        model_path: MESH_TURNSTILE,
        offset: [-90.0, -140.0, 0.0],
        heading_rad: 0.0,
        interactive: false,
        is_kiosk: false,
        scale: 1.0,
    },
    TransitProp {
        slot_id: SLOT_DC06_KIOSK,
        ref_id: DC06_KIOSK_REF,
        base_id: BASE_KIOSK_TO_MOJAVE,
        sig: *b"ACTI",
        name: "Cross-Country Rail Ticket Kiosk",
        edid: "TTWDC06TicketKiosk",
        model_path: MESH_TICKET_KIOSK,
        offset: [110.0, -140.0, 0.0],
        heading_rad: 0.0,
        interactive: true,
        is_kiosk: true,
        scale: 1.0,
    },
];

const FREESIDE_NORTH_PROPS: &[TransitProp] = &[
    TransitProp {
        slot_id: SLOT_FREESIDE_CAR,
        ref_id: FREESIDE_CAR_REF,
        base_id: BASE_BOXCAR_DOOR,
        sig: *b"ACTI",
        name: "Cross-Country Rail Car (To Capital Wasteland)",
        edid: "TTWFreesideRailCar",
        model_path: MESH_BOXCAR,
        offset: [480.0, -160.0, -64.0],
        heading_rad: -0.68,
        interactive: true,
        is_kiosk: false,
        scale: 1.0,
    },
    TransitProp {
        slot_id: SLOT_FREESIDE_KIOSK,
        ref_id: FREESIDE_KIOSK_REF,
        base_id: BASE_KIOSK_TO_CAPITAL,
        sig: *b"ACTI",
        name: "Cross-Country Rail Ticket Kiosk",
        edid: "TTWFreesideTicketKiosk",
        model_path: MESH_TICKET_KIOSK,
        offset: [160.0, -60.0, 0.0],
        heading_rad: 0.0,
        interactive: true,
        is_kiosk: true,
        scale: 1.0,
    },
    TransitProp {
        slot_id: SLOT_FREESIDE_LAMP,
        ref_id: FREESIDE_LAMP_REF,
        base_id: BASE_LAMP_STAT,
        sig: *b"STAT",
        name: "Train Station Lamp",
        edid: "TTWFreesideStationLamp",
        model_path: MESH_TRAIN_LAMP,
        offset: [210.0, -90.0, 0.0],
        heading_rad: 0.0,
        interactive: false,
        is_kiosk: false,
        scale: 1.0,
    },
];

const GOODSPRINGS_PROPS: &[TransitProp] = &[TransitProp {
    slot_id: SLOT_GOODSPRINGS_KIOSK,
    ref_id: GOODSPRINGS_KIOSK_REF,
    base_id: BASE_KIOSK_TO_CAPITAL,
    sig: *b"ACTI",
    name: "Cross-Country Rail Ticket Kiosk",
    edid: "TTWGoodspringsTicketKiosk",
    model_path: MESH_TICKET_KIOSK,
    offset: [120.0, -60.0, 0.0],
    heading_rad: 0.0,
    interactive: true,
    is_kiosk: true,
    scale: 1.0,
}];

/// All Native TTW physical train stations across Capital & Mojave Wastelands.
pub const TRANSIT_STATIONS: &[TransitStation] = &[
    TransitStation {
        id: "megaton",
        name: "Megaton Cross-Country Rail Station",
        wasteland: GameKind::Fallout3,
        destination: GameKind::FalloutNV,
        cell_edid: "MegatonTown",
        cell_alias: None,
        cell_form_id: FormId(0x0000_10EC),
        anchor_ref: Some(FormId(0x0001_FB3A)), // MegatonGateProtectronREF (open plaza outside main gate)
        fallback_anchor_pos: [-3055.1, -20861.6, 12919.1],
        door_ref: MEGATON_DOOR_REF,
        kiosk_ref: MEGATON_KIOSK_REF,
        props: MEGATON_PROPS,
    },
    TransitStation {
        id: "rivet_city",
        name: "Rivet City Cross-Country Rail Station",
        wasteland: GameKind::Fallout3,
        destination: GameKind::FalloutNV,
        cell_edid: "RivetCityExterior04",
        cell_alias: Some("RivetCityExterior"),
        cell_form_id: FormId(0x0000_0DAE),
        anchor_ref: Some(FormId(0x0006_AC45)), // MetroSignGeneric01 beside MailDropbox01New
        fallback_anchor_pos: [78540.0, -66932.0, 11039.7],
        door_ref: RIVET_DOOR_REF,
        kiosk_ref: RIVET_KIOSK_REF,
        props: RIVET_CITY_PROPS,
    },
    TransitStation {
        id: "dc_metro_plaza",
        name: "Columbus Circle Rail Plaza",
        wasteland: GameKind::Fallout3,
        destination: GameKind::FalloutNV,
        cell_edid: "MVSHotelEntrance",
        cell_alias: Some("DCworld06"),
        cell_form_id: FormId(0x0002_5B9A),
        anchor_ref: None,
        fallback_anchor_pos: [75776.0, -24576.0, 1024.0],
        door_ref: DC06_KIOSK_REF,
        kiosk_ref: DC06_KIOSK_REF,
        props: DC06_PLAZA_PROPS,
    },
    TransitStation {
        id: "freeside_north",
        name: "Freeside Union Transit Yard",
        wasteland: GameKind::FalloutNV,
        destination: GameKind::Fallout3,
        cell_edid: "FreesideNorthBodyguards",
        cell_alias: Some("FreesideNorthWorld"),
        cell_form_id: FormId(0x0012_DA68),
        anchor_ref: Some(FormId(0x0012_DE03)), // RRSign beside MetroExtRailsStrait01
        fallback_anchor_pos: [6892.5, 4754.5, 1039.2],
        door_ref: FREESIDE_CAR_REF,
        kiosk_ref: FREESIDE_KIOSK_REF,
        props: FREESIDE_NORTH_PROPS,
    },
    TransitStation {
        id: "goodsprings",
        name: "Goodsprings Cross-Country Rail Kiosk",
        wasteland: GameKind::FalloutNV,
        destination: GameKind::Fallout3,
        cell_edid: "Goodsprings",
        cell_alias: None,
        cell_form_id: FormId(0x000D_AEBB),
        anchor_ref: Some(FormId(0x0010_5A65)), // SignStop01 along main road
        fallback_anchor_pos: [-71765.1, 2640.1, 8344.6],
        door_ref: GOODSPRINGS_KIOSK_REF,
        kiosk_ref: GOODSPRINGS_KIOSK_REF,
        props: GOODSPRINGS_PROPS,
    },
];

// ---------------------------------------------------------------------------
// Lookup helpers
// ---------------------------------------------------------------------------

/// Whether `id` is any engine-placed transit station reference (dynamic ref range
/// `0xFF7E_A000..0xFF7E_B000` or logical slot range `0xFE7D_A000..0xFE7D_B000`).
pub fn is_transit_ref(id: FormId) -> bool {
    transit_prop_of(id).is_some()
}

/// Look up the owning station and prop descriptor for a transit world reference (or its
/// logical slot ID).
pub fn transit_prop_of(id: FormId) -> Option<(&'static TransitStation, &'static TransitProp)> {
    TRANSIT_STATIONS.iter().find_map(|st| {
        st.props
            .iter()
            .find(|p| p.ref_id == id || p.slot_id == id.0)
            .map(|p| (st, p))
    })
}

/// Look up a transit station by its short ID (`"megaton"`, `"rivet_city"`,
/// `"dc_metro_plaza"`, `"freeside_north"`, `"goodsprings"`).
pub fn transit_station_by_id(id: &str) -> Option<&'static TransitStation> {
    TRANSIT_STATIONS.iter().find(|s| s.id.eq_ignore_ascii_case(id))
}

/// Look up a transit station matching `wasteland` and `cell_edid` (exact EDID, alias, or
/// cell-EDID prefix for exterior strips like `RivetCityExterior*` / `FreesideNorth*`).
pub fn station_for_cell(wasteland: GameKind, cell_edid: &str) -> Option<&'static TransitStation> {
    TRANSIT_STATIONS.iter().find(|s| {
        s.wasteland == wasteland
            && (s.cell_edid.eq_ignore_ascii_case(cell_edid)
                || s.cell_alias.is_some_and(|a| {
                    a.eq_ignore_ascii_case(cell_edid)
                        || cell_edid
                            .to_ascii_lowercase()
                            .starts_with(&a.to_ascii_lowercase())
                }))
    })
}

/// Crosshair prompt pair `(display_name, action_label)` for an interactive transit ref.
/// Returns `None` for decorative static props (`arch`, `facade`, `turnstile`, `lamp`).
pub fn transit_prompt(has_pass: bool, fare_caps: i32, id: FormId) -> Option<(&'static str, String)> {
    let (_, prop) = transit_prop_of(id)?;
    if !prop.interactive {
        return None;
    }
    let label = if has_pass || fare_caps <= 0 {
        "Board Cross-Country Train".to_string()
    } else {
        format!("Buy Rail Ticket ({fare_caps} Caps)")
    };
    Some((prop.name, label))
}

// ---------------------------------------------------------------------------
// Runtime base registration & idempotent cell-load placement
// ---------------------------------------------------------------------------

/// Register the zero-weight `TTWRailPass` item base form in `FormStore` & `GameData`.
pub fn ensure_rail_pass_base(g: &Game) {
    if g.world.forms.sig(RAIL_PASS_BASE).is_some() {
        return;
    }
    let item = Item::minimal(ItemKind::Misc, Some(0), Some(0.0));
    g.world.forms.upsert_runtime_base(BaseForm {
        id: RAIL_PASS_BASE,
        sig: *b"MISC",
        edid: Some(RAIL_PASS_EDID.to_string()),
        name: Some(RAIL_PASS_NAME.to_string()),
        script: None,
        prompt: None,
        voice_filter: false,
        data: BaseData::Item(item),
    });
    g.data.upsert_runtime_form_meta(
        RAIL_PASS_BASE,
        *b"MISC",
        Some(RAIL_PASS_EDID.to_string()),
        Some(RAIL_PASS_NAME.to_string()),
        None,
    );
}

fn ensure_prop_base(g: &Game, prop: &TransitProp) {
    if g.world.forms.sig(prop.base_id).is_some() {
        return;
    }
    g.world.forms.upsert_runtime_base(BaseForm {
        id: prop.base_id,
        sig: prop.sig,
        edid: Some(prop.edid.to_string()),
        name: Some(prop.name.to_string()),
        script: None,
        prompt: None,
        voice_filter: false,
        data: BaseData::Activator,
    });
    g.data.upsert_runtime_form_meta(
        prop.base_id,
        prop.sig,
        Some(prop.edid.to_string()),
        Some(prop.name.to_string()),
        None,
    );
}

/// Resolve the cell FormID for `station` in `g.data`, checking exact EDID, alias, and the
/// verified master FormID fallback.
fn resolve_station_cell(g: &Game, station: &TransitStation) -> Option<FormId> {
    if let Some(id) = g.data.by_edid(station.cell_edid) {
        return Some(id);
    }
    if let Some(alias) = station.cell_alias {
        if let Some(id) = g.data.by_edid(alias) {
            return Some(id);
        }
    }
    if g.loaded_cells.contains(&station.cell_form_id) {
        return Some(station.cell_form_id);
    }
    None
}

/// Compute anchor-relative `[x, y, z]` and `[0, 0, heading_rad]` for `prop` in `station`.
/// Uses the real anchor reference's position when present in `g.world`, otherwise falls
/// back cleanly to `station.fallback_anchor_pos`.
pub fn station_ref_placement(
    g: &Game,
    station: &TransitStation,
    prop: &TransitProp,
) -> ([f32; 3], [f32; 3]) {
    let anchor = station
        .anchor_ref
        .and_then(|aid| g.world.peek(aid).map(|s| s.pos))
        .unwrap_or(station.fallback_anchor_pos);
    let pos = [
        anchor[0] + prop.offset[0],
        anchor[1] + prop.offset[1],
        anchor[2] + prop.offset[2],
    ];
    (pos, [0.0, 0.0, prop.heading_rad])
}

/// Idempotently place physical Native TTW transit stations for loaded cells when
/// `g.dual_rules().is_some()`. Returns the newly created reference FormIDs.
///
/// Strictly a no-op (returns empty `Vec`, places 0 forms) in single-game FNV, single-game
/// FO3, or classic MPI TTW.
pub fn ensure_transit_stations(g: &mut Game, active_cell: Option<FormId>) -> Vec<FormId> {
    ensure_transit_stations_with_ground(g, active_cell, |_| None)
}

/// Same as [`ensure_transit_stations`], but invokes `snap_z(pos)` (e.g. physics ground
/// raycast) so each placed door/kiosk/prop sits flush on terrain or walkway collision.
pub fn ensure_transit_stations_with_ground(
    g: &mut Game,
    active_cell: Option<FormId>,
    mut snap_z: impl FnMut([f32; 3]) -> Option<f32>,
) -> Vec<FormId> {
    if g.dual_rules().is_none() {
        return Vec::new();
    }
    let wasteland = g.data.game_kind();
    let mut made = Vec::new();
    for station in TRANSIT_STATIONS {
        if station.wasteland != wasteland {
            continue;
        }
        let Some(cell) = resolve_station_cell(g, station) else {
            continue;
        };
        let cell_loaded = g.loaded_cells.contains(&cell) || active_cell == Some(cell);
        if !cell_loaded {
            continue;
        }
        for prop in station.props {
            ensure_prop_base(g, prop);
            if let Some(existing) = g
                .world
                .peek(prop.ref_id)
                .filter(|s| s.base == prop.base_id && !s.deleted())
            {
                if !existing.enabled() {
                    let _ = g.world.set_enabled(prop.ref_id, true);
                }
                continue;
            }
            let (mut pos, rot) = station_ref_placement(g, station, prop);
            let probe = [pos[0], pos[1], pos[2] + SNAP_UP];
            if let Some(ground_z) = snap_z(probe) {
                if (ground_z - pos[2]).abs() <= SNAP_DOWN {
                    pos[2] = ground_z;
                }
            }
            match g.world.place_as(prop.ref_id, prop.base_id, Some(cell), pos, rot) {
                Ok(r) => {
                    tracing::info!(
                        "dual transit: placed {} {} ({}) at ({:.1}, {:.1}, {:.1})",
                        station.id,
                        prop.name,
                        r,
                        pos[0],
                        pos[1],
                        pos[2]
                    );
                    made.push(r);
                }
                Err(e) => {
                    tracing::warn!(
                        "dual transit: {} {} not placed under {}: {e}",
                        station.id,
                        prop.name,
                        prop.ref_id
                    );
                }
            }
        }
    }
    made
}

// ---------------------------------------------------------------------------
// Rail pass, ticket purchase & Science bypass
// ---------------------------------------------------------------------------

/// Result of checking, purchasing, or hacking a cross-country rail ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitTicketResult {
    BoardNow { cost: i32, via_science: bool },
    NeedTicket {
        cost: i32,
        player_caps: i32,
        science: i32,
        science_req: u8,
    },
    AlreadyHasPass,
}

/// Configured rail fare in caps (`0..=5000`, default `500`, `0` when free or outside dual mode).
pub fn configured_fare(g: &Game) -> i32 {
    g.dual_rules()
        .map_or(0, |r| fnv_install::clamp_train_fare_caps(r.train_fare_caps))
}

/// Configured Science skill threshold to hack a free rail pass (default `50`).
pub fn configured_science_req(g: &Game) -> u8 {
    g.dual_rules().map_or(50, |r| r.train_science_bypass)
}

/// Player's current bottle caps count.
pub fn player_caps(g: &Game) -> i32 {
    g.world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
        .map_or(0, |inv| inv.count(CAPS_FORM))
}

/// Player's current Science skill (rounded to nearest whole point).
pub fn player_science(g: &mut Game) -> i32 {
    actor::actor_value(g, FormId::PLAYER_REF, av::SCIENCE)
        .unwrap_or(0.0)
        .round() as i32
}

/// Whether the player holds the Cross-Country Rail Pass item.
pub fn has_rail_pass(g: &Game) -> bool {
    g.world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
        .is_some_and(|inv| inv.count(RAIL_PASS_BASE) > 0)
}

/// Grant or revoke the Cross-Country Rail Pass item on the player.
pub fn set_rail_pass(g: &mut Game, held: bool) {
    ensure_rail_pass_base(g);
    let count = g
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
        .map_or(0, |inv| inv.count(RAIL_PASS_BASE));
    if held && count <= 0 {
        let _ = g.world.add_item(FormId::PLAYER_REF, RAIL_PASS_BASE, 1);
    } else if !held && count > 0 {
        let _ = g.world.remove_item(FormId::PLAYER_REF, RAIL_PASS_BASE, count);
    }
}

/// Inspect whether the player may board now or still needs to buy / hack a ticket.
pub fn check_transit_ticket(g: &mut Game) -> TransitTicketResult {
    let cost = configured_fare(g);
    if has_rail_pass(g) {
        return TransitTicketResult::AlreadyHasPass;
    }
    if cost <= 0 {
        return TransitTicketResult::BoardNow { cost: 0, via_science: false };
    }
    TransitTicketResult::NeedTicket {
        cost,
        player_caps: player_caps(g),
        science: player_science(g),
        science_req: configured_science_req(g),
    }
}

/// Attempt to buy a Cross-Country Rail Pass using bottle caps.
pub fn buy_rail_ticket(g: &mut Game) -> TransitTicketResult {
    let cost = configured_fare(g);
    if has_rail_pass(g) {
        return TransitTicketResult::AlreadyHasPass;
    }
    if cost <= 0 {
        set_rail_pass(g, true);
        return TransitTicketResult::BoardNow { cost: 0, via_science: false };
    }
    let caps = player_caps(g);
    let science = player_science(g);
    let science_req = configured_science_req(g);
    if caps < cost {
        return TransitTicketResult::NeedTicket {
            cost,
            player_caps: caps,
            science,
            science_req,
        };
    }
    let _ = g.world.remove_item(FormId::PLAYER_REF, CAPS_FORM, cost);
    set_rail_pass(g, true);
    TransitTicketResult::BoardNow { cost, via_science: false }
}

/// Attempt to bypass the ticket fare using Science (default threshold `50`).
pub fn hack_rail_ticket(g: &mut Game) -> TransitTicketResult {
    let cost = configured_fare(g);
    if has_rail_pass(g) {
        return TransitTicketResult::AlreadyHasPass;
    }
    let caps = player_caps(g);
    let science = player_science(g);
    let science_req = configured_science_req(g);
    if science < i32::from(science_req) {
        return TransitTicketResult::NeedTicket {
            cost,
            player_caps: caps,
            science,
            science_req,
        };
    }
    set_rail_pass(g, true);
    TransitTicketResult::BoardNow { cost: 0, via_science: true }
}

// ---------------------------------------------------------------------------
// Time-skip calculation & application
// ---------------------------------------------------------------------------

/// Clock advancement applied upon arriving in the destination wasteland.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TravelTimeSkip {
    pub years: f32,
    pub days: f32,
    pub first_mojave_visit: bool,
}

/// Compute canonical rail time-skip for `origin -> destination`:
/// - First-ever DC -> Mojave visit (`!passport.visited_mojave`): advances `GameYear` by
///   `rules.first_trip_time_skip_years` (default `9.0`, `0.0` = disabled).
/// - All subsequent DC <-> Mojave trips: advances `GameDaysPassed` by
///   `rules.repeat_trip_travel_days` (default `14.0`).
pub fn compute_travel_time_skip(
    passport: &CharacterPassport,
    origin: GameKind,
    destination: GameKind,
    rules: &DualWastelandRules,
) -> TravelTimeSkip {
    let first_mojave_visit =
        origin == GameKind::Fallout3 && destination == GameKind::FalloutNV && !passport.visited_mojave;
    if first_mojave_visit {
        let years = rules.first_trip_time_skip_years.max(0.0);
        if years > 0.0 {
            TravelTimeSkip {
                years,
                days: 0.0,
                first_mojave_visit: true,
            }
        } else {
            TravelTimeSkip {
                years: 0.0,
                days: rules.repeat_trip_travel_days.max(0.0),
                first_mojave_visit: true,
            }
        }
    } else {
        TravelTimeSkip {
            years: 0.0,
            days: rules.repeat_trip_travel_days.max(0.0),
            first_mojave_visit: false,
        }
    }
}

/// Apply `skip` to `GameYear` / `GameDaysPassed` globals in `g` (no-op for globals not
/// present in the current load order).
pub fn apply_travel_time_skip(g: &mut Game, skip: TravelTimeSkip) {
    if skip.years > 0.0 {
        if let Some(year_id) = g.data.by_edid("GameYear") {
            let cur = g.world.global(year_id).unwrap_or(2277.0);
            let _ = g.world.set_global(year_id, cur + skip.years);
        }
    }
    if skip.days > 0.0 {
        if let Some(days_id) = g.data.by_edid("GameDaysPassed") {
            let cur = g.world.global(days_id).unwrap_or(0.0);
            let _ = g.world.set_global(days_id, cur + skip.days);
        }
    }
}
