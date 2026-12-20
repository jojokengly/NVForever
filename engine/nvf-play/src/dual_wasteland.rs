//! Native TTW dual-wasteland session state, Character Passport application, cross-game
//! combat form projection, in-world transit kiosks, and seamless travel dispatch
//! (`docs/design/native-ttw.md`) [design].

use crate::combat::Combat;
use crate::corner_messages::CornerMessages;
use crate::script::{with_world, Runtime, ScriptState};
use crate::script_events::Note;
use crate::sim::SimState;
use crate::ui_pointer::{Button, PointerState};
use crate::{Location, PlaySet, PlayState, PlayWorld};
use bevy::prelude::*;
use fnv_combat::data::{AmmoStats, ArmorStats, CombatForms, WeaponStats};
use fnv_game::actor_values as av;
use fnv_game::data::GameData;
use fnv_game::dual_transit::{
    self, apply_travel_time_skip, buy_rail_ticket, check_transit_ticket, compute_travel_time_skip,
    ensure_transit_stations_with_ground, hack_rail_ticket, has_rail_pass, set_rail_pass,
    transit_station_by_id, TransitStation, TransitTicketResult, TravelTimeSkip,
};
use fnv_game::dual_wasteland::{
    apply_passport, apply_returning_companions, dismiss_cross_game_companion, export_passport,
    register_cross_game_companion_sim_and_meta, register_cross_game_sim_and_meta,
    PortableModelInfo,
};
use fnv_install::{DualRuleset, DualWastelandInstalls, EngineHome, GameKind, MojaveFirstArrival};
use fnv_save::{
    default_arrival, dual_passport_path, dual_returning_path, dual_save_path, dual_stash_path,
    new_playthrough_id, read_returning_companions, read_stash, write_passport,
    write_returning_companions, write_stash, CharacterPassport, CrossGameCompanionBinding,
    CrossGameCompanionsSection, CrossGameItemBinding, CrossGameItemsSection, DualWastelandHeader,
    PortableItemKind, ReturningCompanion, SaveKind,
};
use fnv_sim::FormId;
use std::path::PathBuf;
use std::sync::Arc;

/// Callback populated by `nvforever` to look up 3D weapon & armor model paths from
/// `ActorWorld::actors` when exporting a [`CharacterPassport`].
#[derive(Resource, Clone, Default)]
pub struct ActorModelLookup(pub Option<Arc<dyn Fn(FormId) -> PortableModelInfo + Send + Sync>>);

/// Emitted by `activate.rs` when the player presses `E` on a physical Native TTW train
/// station door, rail car, or ticket kiosk.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct TransitStationActivated {
    pub station_id: &'static str,
    pub is_kiosk: bool,
    pub ref_id: u32,
}

/// Request to travel to `destination` wasteland (or start a New Game there).
#[derive(Message, Debug, Clone)]
pub struct WastelandTravelRequest {
    pub destination: GameKind,
    /// `true` when chosen from the Main Menu New Game wasteland selector; `false` for
    /// in-game character transit (saves current wasteland + exports Character Passport).
    pub new_game: bool,
}

/// Prepared handoff instruction consumed by `engine/nvforever/src/handoff.rs` to launch
/// the destination wasteland behind a seamless loading screen.
#[derive(Message, Debug, Clone)]
pub struct WastelandHandoffRequest {
    pub target_install: PathBuf,
    pub destination: GameKind,
    pub load_save: Option<PathBuf>,
    pub passport_path: Option<PathBuf>,
    pub playthrough_id: String,
    pub ruleset: DualRuleset,
    pub new_game: bool,
    pub arrival_world: Option<String>,
    pub arrival_cell: Option<String>,
    /// Optional narration banner shown on both departing and arriving loading screens.
    pub transit_banner: Option<String>,
    /// `true` when booting Doc Mitchell's opening with a passport applied after chargen.
    pub post_chargen_passport: bool,
}

/// Active mode of the Native TTW Transit Boarding Modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitModalState {
    pub station_id: &'static str,
    pub station_name: String,
    pub destination: GameKind,
    pub companions: Vec<String>,
    pub has_pass: bool,
    pub fare_caps: i32,
    pub player_caps: i32,
    pub science: i32,
    pub science_req: u8,
    pub first_mojave_ask: bool,
    pub status_note: Option<String>,
}

/// Format the cross-country rail narration card displayed during handoff loading screens.
pub fn transit_banner_text(
    origin: GameKind,
    destination: GameKind,
    skip: TravelTimeSkip,
) -> String {
    match (origin, destination) {
        (GameKind::Fallout3, GameKind::FalloutNV) if skip.first_mojave_visit && skip.years > 0.0 => {
            let yrs = skip.years.round() as i32;
            format!("Crossing the Wasteland by Rail — {yrs} Years Later — Arriving in the Mojave...")
        }
        (GameKind::Fallout3, GameKind::FalloutNV) => {
            let days = skip.days.round().max(0.0) as i32;
            if days > 0 {
                format!("Crossing the Wasteland by Rail — {days} Days Later — Arriving in the Mojave...")
            } else {
                "Crossing the Wasteland by Rail — Arriving in the Mojave...".to_string()
            }
        }
        (GameKind::FalloutNV, GameKind::Fallout3) => {
            let days = skip.days.round().max(0.0) as i32;
            if days > 0 {
                format!("Crossing the Wasteland by Rail — {days} Days Later — Returning to the Capital Wasteland...")
            } else {
                "Crossing the Wasteland by Rail — Returning to the Capital Wasteland...".to_string()
            }
        }
        _ => format!("Traveling to the {}...", destination.wasteland_label()),
    }
}

/// Pure helper computing arrival CLI arguments for a Native TTW transition (unit-tested
/// here rather than inside `nvforever`!).
pub fn build_arrival_cli_args(
    destination: GameKind,
    arrival_mode: Option<MojaveFirstArrival>,
    first_mojave_visit: bool,
    banner: &str,
) -> Vec<String> {
    let mut args = Vec::new();
    match (destination, arrival_mode, first_mojave_visit) {
        (GameKind::FalloutNV, Some(MojaveFirstArrival::DocMitchellOpening), _) => {
            args.push("--new-game".to_string());
        }
        (GameKind::FalloutNV, Some(MojaveFirstArrival::DirectTrain), _) => {
            args.extend([
                "--world".to_string(),
                "FreesideNorthWorld".to_string(),
                "--cell".to_string(),
                "FreesideNorthBodyguards".to_string(),
            ]);
        }
        (GameKind::FalloutNV, _, true) => {
            args.extend([
                "--world".to_string(),
                "FreesideNorthWorld".to_string(),
                "--cell".to_string(),
                "FreesideNorthBodyguards".to_string(),
            ]);
        }
        (GameKind::FalloutNV, _, false) => {
            args.extend([
                "--world".to_string(),
                "WastelandNV".to_string(),
                "--cell".to_string(),
                "Goodsprings".to_string(),
            ]);
        }
        (GameKind::Fallout3, _, _) => {
            args.extend([
                "--world".to_string(),
                "Wasteland".to_string(),
                "--cell".to_string(),
                "MegatonTown".to_string(),
            ]);
        }
    }
    if !banner.trim().is_empty() {
        args.extend(["--transit-banner".to_string(), banner.trim().to_string()]);
    }
    args
}

/// Parse an incoming transit narration banner from CLI arguments (`--transit-banner`)
/// or the `NVF_TRANSIT_BANNER` environment variable.
pub fn parse_transit_banner(
    args: impl IntoIterator<Item = String>,
    env_val: Option<String>,
) -> Option<String> {
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        if let Some(val) = arg.strip_prefix("--transit-banner=") {
            let v = val.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        } else if arg == "--transit-banner" {
            if let Some(val) = it.next() {
                let v = val.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    env_val
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Check whether the player is still inside Doc Mitchell's opening intro (`VCG00`), so a
/// `DocMitchellOpening` passport waits to apply until wake-up/chargen finishes.
pub fn should_defer_post_chargen_passport(
    active: GameKind,
    passport: &CharacterPassport,
    cell_edid: Option<&str>,
    player_level: i32,
) -> bool {
    active == GameKind::FalloutNV
        && passport.arrival_mode == Some(MojaveFirstArrival::DocMitchellOpening)
        && player_level <= 1
        && cell_edid.is_some_and(|c| {
            let lc = c.to_ascii_lowercase();
            lc.contains("docmitchell") || lc.contains("gsdocmitchell")
        })
}

/// Active Native TTW dual-wasteland session resource. Absent in single-game FNV,
/// single-game FO3, and classic MPI TTW runs so they remain 100% unchanged.
#[derive(Resource, Clone)]
pub struct DualWastelandSession {
    pub active: GameKind,
    pub installs: DualWastelandInstalls,
    pub playthrough_id: String,
    pub ruleset: DualRuleset,
    /// Cross-game portable items projected into `[0xFE7D_0000, 0xFE7D_A000)` in this
    /// wasteland (persisted in `.nvfsave` `cross_game_items_v1` and carried on return).
    pub cross_game_items: Vec<CrossGameItemBinding>,
    /// Active cross-wasteland companions projected into `[0xFE7D_E000, 0xFE7E_0000)`
    /// (persisted in `.nvfsave` `cross_game_companions_v1` and carried on return).
    pub cross_game_companions: Vec<CrossGameCompanionBinding>,
    /// Passport waiting to be applied once `ScriptState::rt` is ready (and after any
    /// `--load` save finishes restoring).
    pub pending_passport: Option<CharacterPassport>,
    /// Passport parked while Doc Mitchell's opening intro (`VCG00`) runs; applied
    /// automatically once the player finishes waking up / exits Doc Mitchell's house.
    pub pending_post_chargen_passport: Option<CharacterPassport>,
    /// Whether the player holds a paid or Science-hacked Cross-Country Rail Pass.
    pub rail_pass: bool,
    /// Whether the player has visited the Mojave Wasteland at least once.
    pub visited_mojave: bool,
    /// Whether the player has visited the Capital Wasteland at least once.
    pub visited_capital: bool,
    /// Newly projected cross-game items awaiting `ActorWorld::actors` 3D model sync in
    /// `nvforever`.
    pub pending_actor_sync: Vec<CrossGameItemBinding>,
    /// Newly projected cross-game companions awaiting `ActorWorld::actors` NPC/Creature
    /// mesh sync in `nvforever`.
    pub pending_companion_sync: Vec<CrossGameCompanionBinding>,
    /// Active in-world transit kiosk confirmation state (`None` when closed).
    pub transit_confirm: Option<TransitHub>,
    /// Active Transit Boarding Modal state (`None` when closed).
    pub transit_modal: Option<TransitModalState>,
    /// Selected first-visit Mojave arrival mode waiting for `handle_wasteland_travel`.
    pub pending_arrival_mode: Option<MojaveFirstArrival>,
    /// Narration banner text inherited from the departing process via CLI / env.
    pub active_transit_banner: Option<String>,
}

impl DualWastelandSession {
    pub fn new(
        active: GameKind,
        installs: DualWastelandInstalls,
        playthrough_id: Option<String>,
        ruleset: DualRuleset,
        pending_passport: Option<CharacterPassport>,
    ) -> Self {
        let playthrough_id = pending_passport
            .as_ref()
            .map(|p| p.playthrough_id.clone())
            .or(playthrough_id)
            .unwrap_or_else(new_playthrough_id);
        let rail_pass = pending_passport.as_ref().is_some_and(|p| p.rail_pass);
        let visited_mojave = active == GameKind::FalloutNV
            || pending_passport.as_ref().is_some_and(|p| p.visited_mojave);
        let visited_capital = active == GameKind::Fallout3
            || pending_passport.as_ref().is_some_and(|p| p.visited_capital);
        let active_transit_banner =
            parse_transit_banner(std::env::args(), std::env::var("NVF_TRANSIT_BANNER").ok());
        Self {
            active,
            installs,
            playthrough_id,
            ruleset,
            cross_game_items: Vec::new(),
            cross_game_companions: Vec::new(),
            pending_passport,
            pending_post_chargen_passport: None,
            rail_pass,
            visited_mojave,
            visited_capital,
            pending_actor_sync: Vec::new(),
            pending_companion_sync: Vec::new(),
            transit_confirm: None,
            transit_modal: None,
            pending_arrival_mode: None,
            active_transit_banner,
        }
    }

    pub fn header(&self) -> DualWastelandHeader {
        DualWastelandHeader {
            playthrough_id: self.playthrough_id.clone(),
            wasteland: self.active,
            ruleset: self.ruleset,
        }
    }

    pub fn export_cross_game_section(&self) -> Option<CrossGameItemsSection> {
        if self.cross_game_items.is_empty() {
            return None;
        }
        Some(CrossGameItemsSection {
            version: CrossGameItemsSection::CURRENT_VERSION,
            bindings: self.cross_game_items.clone(),
        })
    }

    pub fn export_cross_game_companions_section(&self) -> Option<CrossGameCompanionsSection> {
        if self.cross_game_companions.is_empty() {
            return None;
        }
        Some(CrossGameCompanionsSection {
            version: CrossGameCompanionsSection::CURRENT_VERSION,
            bindings: self.cross_game_companions.clone(),
        })
    }

    pub fn record_cross_game_bindings(&mut self, bindings: &[CrossGameItemBinding]) {
        for b in bindings {
            if let Some(slot) = self.cross_game_items.iter_mut().find(|x| x.form_id == b.form_id) {
                *slot = b.clone();
            } else {
                self.cross_game_items.push(b.clone());
            }
            if !self.pending_actor_sync.iter().any(|x| x.form_id == b.form_id) {
                self.pending_actor_sync.push(b.clone());
            }
        }
    }

    pub fn record_cross_game_companions(&mut self, bindings: &[CrossGameCompanionBinding]) {
        for b in bindings {
            if let Some(slot) = self
                .cross_game_companions
                .iter_mut()
                .find(|x| x.ref_form_id == b.ref_form_id)
            {
                *slot = b.clone();
            } else {
                self.cross_game_companions.push(b.clone());
            }
            if !self
                .pending_companion_sync
                .iter()
                .any(|x| x.ref_form_id == b.ref_form_id)
            {
                self.pending_companion_sync.push(b.clone());
            }
        }
    }
}

/// A zero-ESP bidirectional cross-country train/transit hub placed by the engine at
/// canonical Capital Wasteland & Mojave Wasteland arrival towns [design].
#[derive(Debug, Clone, PartialEq)]
pub struct TransitHub {
    pub name: &'static str,
    pub wasteland: GameKind,
    pub destination: GameKind,
    pub cell_edid: &'static str,
    /// Optional center position in game units (`None` matches anywhere in the named cell
    /// near its entrance/default hub radius).
    pub pos: Option<[f32; 3]>,
    pub radius: f32,
}

/// Built-in zero-ESP transit kiosks connecting Capital Wasteland and Mojave Wasteland.
pub const TRANSIT_HUBS: [TransitHub; 4] = [
    TransitHub {
        name: "Megaton Cross-Country Rail Kiosk",
        wasteland: GameKind::Fallout3,
        destination: GameKind::FalloutNV,
        cell_edid: "MegatonTown",
        pos: None,
        radius: 650.0,
    },
    TransitHub {
        name: "Rivet City Cross-Country Rail Kiosk",
        wasteland: GameKind::Fallout3,
        destination: GameKind::FalloutNV,
        cell_edid: "RivetCityExterior",
        pos: None,
        radius: 900.0,
    },
    TransitHub {
        name: "Goodsprings Cross-Country Rail Kiosk",
        wasteland: GameKind::FalloutNV,
        destination: GameKind::Fallout3,
        cell_edid: "Goodsprings",
        pos: None,
        radius: 650.0,
    },
    TransitHub {
        name: "Freeside Union Transit Kiosk",
        wasteland: GameKind::FalloutNV,
        destination: GameKind::Fallout3,
        cell_edid: "FreesideNorthWorld",
        pos: None,
        radius: 900.0,
    },
];

/// Look up whether the player's current cell/position is within an active Native TTW
/// transit hub.
pub fn nearby_transit_hub(
    active: GameKind,
    cell_edid: Option<&str>,
    feet: [f32; 3],
) -> Option<&'static TransitHub> {
    let cell = cell_edid?;
    TRANSIT_HUBS.iter().find(|h| {
        if h.wasteland != active || !h.cell_edid.eq_ignore_ascii_case(cell) {
            return false;
        }
        match h.pos {
            Some(c) => {
                let dx = feet[0] - c[0];
                let dy = feet[1] - c[1];
                let dz = feet[2] - c[2];
                (dx * dx + dy * dy + dz * dz).sqrt() <= h.radius
            }
            None => true,
        }
    })
}

fn skill_name_for_combat(code: Option<u16>) -> Option<String> {
    let s = match code? {
        av::BIG_GUNS => "Big Guns",
        av::ENERGY_WEAPONS => "Energy Weapons",
        av::EXPLOSIVES => "Explosives",
        av::MELEE_WEAPONS => "Melee Weapons",
        av::GUNS => "Guns",
        av::UNARMED => "Unarmed",
        _ => return None,
    };
    Some(s.into())
}

/// Project a cross-game portable item into `fnv_combat::CombatForms` so foreign weapons
/// fire/deal damage, foreign armor applies DR/DT, and foreign ammo resolves natively.
pub fn register_cross_game_combat_form(
    combat: &mut CombatForms,
    binding: &CrossGameItemBinding,
    data: Option<&GameData>,
) {
    let fid = FormId(binding.form_id);
    let item = &binding.item;
    match item.kind {
        PortableItemKind::Weapon => {
            if let Some(ref w) = item.weapon {
                let ammo = w.ammo_edid.as_deref().and_then(|e| data?.by_edid(e));
                let projectile = w.projectile_edid.as_deref().and_then(|e| data?.by_edid(e));
                let stats = WeaponStats {
                    edid: (!item.edid.is_empty()).then(|| item.edid.clone()),
                    name: item.name.clone(),
                    value: item.value.unwrap_or(0),
                    health: item.health.unwrap_or(100),
                    weight: item.weight.unwrap_or(1.0),
                    base_damage: w.damage.max(1),
                    clip_size: u32::from(w.clip_size),
                    anim_type: w.anim_type.clone(),
                    anim_mult: 1.0,
                    attack_mult: if w.attack_mult > 0.0 { w.attack_mult } else { 1.0 },
                    reach: 1.0,
                    automatic: w.automatic,
                    ammo_use: if ammo.is_some() { 1 } else { 0 },
                    projectile,
                    projectile_count: 1,
                    max_range: if w.max_range > 0.0 { w.max_range } else { 2048.0 },
                    fire_rate: if w.fire_rate > 0.0 { w.fire_rate } else { 2.0 },
                    attack_shots_per_sec: if w.shots_per_sec > 0.0 { w.shots_per_sec } else { 2.0 },
                    skill: skill_name_for_combat(w.skill),
                    ammo,
                    playable: true,
                    ..WeaponStats::default()
                };
                combat.upsert_runtime_weapon(fid, stats);
            }
        }
        PortableItemKind::Armor => {
            if let Some(ref a) = item.armor {
                let stats = ArmorStats {
                    edid: (!item.edid.is_empty()).then(|| item.edid.clone()),
                    name: item.name.clone(),
                    health: item.health.unwrap_or(100),
                    dt: a.dt,
                    dr_raw: (a.dr * 100.0).round() as i32,
                    slots: a.slots,
                };
                combat.upsert_runtime_armor(fid, stats);
            }
        }
        PortableItemKind::Ammo => {
            let stats = AmmoStats {
                edid: (!item.edid.is_empty()).then(|| item.edid.clone()),
                name: item.name.clone(),
                value: item.value.unwrap_or(1),
                clip_rounds: 20,
                weight: item.weight.unwrap_or(0.0),
                ..AmmoStats::default()
            };
            combat.upsert_runtime_ammo(fid, stats);
        }
        _ => {}
    }
}

/// Apply saved `cross_game_items_v1` bindings from a loaded `.nvfsave` BEFORE
/// `World::restore` runs so saved cross-game inventory stacks resolve cleanly.
pub(crate) fn restore_cross_game_section(
    g: &fnv_game::game::Game<'_>,
    section: &CrossGameItemsSection,
    combat: Option<&mut Combat>,
    session: Option<&mut DualWastelandSession>,
) {
    let mut combat = combat;
    for binding in &section.bindings {
        register_cross_game_sim_and_meta(g, binding);
        if let Some(ref mut c) = combat {
            register_cross_game_combat_form(&mut c.forms, binding, Some(g.data));
        }
    }
    if let Some(s) = session {
        s.record_cross_game_bindings(&section.bindings);
    }
    info!(
        "dual wasteland: restored {} cross-game portable item definition(s) from save",
        section.bindings.len()
    );
}

/// Apply saved `cross_game_companions_v1` bindings from a loaded `.nvfsave` BEFORE
/// `World::restore` runs so saved cross-wasteland companions restore cleanly.
pub(crate) fn restore_cross_game_companions_section(
    g: &fnv_game::game::Game<'_>,
    section: &CrossGameCompanionsSection,
    session: Option<&mut DualWastelandSession>,
) {
    for binding in &section.bindings {
        register_cross_game_companion_sim_and_meta(g, binding);
    }
    if let Some(s) = session {
        s.record_cross_game_companions(&section.bindings);
    }
    info!(
        "dual wasteland: restored {} cross-wasteland companion(s) from save",
        section.bindings.len()
    );
}

/// Dismiss a cross-wasteland companion by name or ref ID, queuing their return to their
/// home wasteland in `returning_companions.json`.
pub fn dismiss_companion_home(
    session: &mut DualWastelandSession,
    g: &mut fnv_game::game::Game<'_>,
    query: &str,
    lookup: Option<&Arc<dyn Fn(FormId) -> PortableModelInfo + Send + Sync>>,
) -> Result<String, String> {
    let q = query.trim().to_ascii_lowercase();
    let idx = session
        .cross_game_companions
        .iter()
        .position(|b| {
            q.is_empty()
                || b.companion.name.to_ascii_lowercase().contains(&q)
                || b.companion.edid.to_ascii_lowercase().contains(&q)
        })
        .ok_or_else(|| format!("no active cross-wasteland companion matching {query:?}"))?;
    let binding = session.cross_game_companions.remove(idx);
    let ret = dismiss_cross_game_companion(g, &binding, &session.cross_game_items, |fid| {
        lookup.map_or_else(PortableModelInfo::default, |f| f(fid))
    });
    if let Some(home) = EngineHome::user() {
        if let Ok(path) = dual_returning_path(&home, &session.playthrough_id) {
            let mut list = read_returning_companions(&path).unwrap_or_default();
            list.push(ret.clone());
            if let Err(e) = write_returning_companions(&path, &list) {
                warn!("dual wasteland: failed to queue returning companion {}: {e}", ret.name);
            }
        }
    }
    Ok(format!(
        "{} is heading back to the {}.",
        ret.name,
        ret.origin.wasteland_label()
    ))
}

/// Inspect or deposit caps in the cross-wasteland shared dropbox/stash (`stash.json`).
pub fn stash_summary(playthrough_id: &str) -> Result<String, String> {
    let home = EngineHome::user().ok_or("no NVForever home folder")?;
    let path = dual_stash_path(&home, playthrough_id).map_err(|e| e.to_string())?;
    let stash = read_stash(&path).map_err(|e| e.to_string())?;
    let mut lines = vec![format!(
        "Cross-Wasteland Stash ({playthrough_id}): {} caps, {} item stack(s)",
        stash.caps,
        stash.items.len()
    )];
    for item in &stash.items {
        lines.push(format!(
            "  - {} x{} ({})",
            item.name.as_deref().unwrap_or(&item.edid),
            item.count,
            item.origin.wasteland_label()
        ));
    }
    Ok(lines.join("\n"))
}

/// Deposit or withdraw caps from the cross-wasteland shared dropbox/stash.
pub fn stash_caps(
    playthrough_id: &str,
    g: &mut fnv_game::game::Game<'_>,
    delta: i32,
) -> Result<String, String> {
    let home = EngineHome::user().ok_or("no NVForever home folder")?;
    let path = dual_stash_path(&home, playthrough_id).map_err(|e| e.to_string())?;
    let mut stash = read_stash(&path).map_err(|e| e.to_string())?;
    if delta > 0 {
        let have = g
            .world
            .peek(FormId::PLAYER_REF)
            .and_then(|r| r.inventory.as_ref())
            .map_or(0, |inv| inv.count(fnv_game::dual_wasteland::CAPS_FORM));
        if have < delta {
            return Err(format!("not enough caps (have {have}, need {delta})"));
        }
        let _ = g.world.remove_item(FormId::PLAYER_REF, fnv_game::dual_wasteland::CAPS_FORM, delta);
        stash.caps = stash.caps.saturating_add(delta);
    } else if delta < 0 {
        let take = (-delta).min(stash.caps);
        if take <= 0 {
            return Err("stash has 0 caps".into());
        }
        stash.caps -= take;
        let _ = g.world.add_item(FormId::PLAYER_REF, fnv_game::dual_wasteland::CAPS_FORM, take);
    }
    write_stash(&path, &stash).map_err(|e| e.to_string())?;
    Ok(format!("Cross-Wasteland Stash now holds {} caps.", stash.caps))
}

#[derive(Component)]
struct TransitOverlay;

#[derive(Component)]
enum TransitButton {
    Primary,
    Secondary,
    Cancel,
}

pub struct DualWastelandPlugin;

impl Plugin for DualWastelandPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActorModelLookup>()
            .add_message::<TransitStationActivated>()
            .add_message::<WastelandTravelRequest>()
            .add_message::<WastelandHandoffRequest>()
            .add_systems(Startup, seed_transit_loading_banner)
            .add_systems(
                Update,
                (
                    apply_pending_passport.in_set(PlaySet::Scripts),
                    bootstrap_dual_wasteland.in_set(PlaySet::Scripts),
                    ensure_stations_on_cell_load.in_set(PlaySet::Scripts),
                    sync_dual_companions_on_change.in_set(PlaySet::Scripts),
                    handle_dual_companion_ui.in_set(PlaySet::Ui),
                    handle_transit_activation.in_set(PlaySet::Ui),
                    transit_kiosk_input.in_set(PlaySet::Ui),
                    transit_modal_ui.in_set(PlaySet::Ui),
                    handle_wasteland_travel.in_set(PlaySet::Sync),
                ),
            );
    }
}

/// Propagate an incoming `--transit-banner` / `NVF_TRANSIT_BANNER` into `Loading` so the
/// arriving process displays the same cross-country rail narration card immediately.
fn seed_transit_loading_banner(
    loading: Option<ResMut<crate::loading::Loading>>,
    session: Option<Res<DualWastelandSession>>,
) {
    let Some(mut loading) = loading else { return };
    if loading.transit_banner.is_some() {
        return;
    }
    let banner = session
        .and_then(|s| s.active_transit_banner.clone())
        .or_else(|| parse_transit_banner(std::env::args(), std::env::var("NVF_TRANSIT_BANNER").ok()));
    if banner.is_some() {
        loading.transit_banner = banner;
    }
}

/// Push bridged W2-C ammo effects, ammo defs, and FO3 weapon ammo lists from
/// `DualCraftingData` into `CombatForms` so DC weapons can use bridged FNV ammo types.
fn push_dual_crafting_to_combat(g: &fnv_game::game::Game<'_>, combat: &mut Combat) {
    let Some(data) = fnv_game::dual_crafting::dual_crafting_data(g) else {
        return;
    };
    let mut effects_pushed = 0usize;
    for ef in &data.ammo_effects {
        let kind = match ef.effect_type {
            0 => Some("Damage Mod"),
            1 => Some("DR Mod"),
            2 => Some("DT Mod"),
            3 => Some("Spread Mod"),
            4 => Some("Weapon Condition Mod"),
            5 => Some("Fatigue Mod"),
            _ => None,
        };
        let operation = match ef.operation {
            0 => Some("Add"),
            1 => Some("Multiply"),
            2 => Some("Subtract"),
            _ => None,
        };
        combat.forms.ammo_effects.insert(
            ef.form,
            fnv_combat::data::AmmoEffect {
                edid: ef.edid.clone(),
                name: ef.name.clone(),
                kind: kind.map(str::to_string),
                operation: operation.map(str::to_string),
                value: ef.value,
            },
        );
        effects_pushed += 1;
    }
    let mut ammo_pushed = 0usize;
    for a in &data.ammo_defs {
        combat.forms.upsert_runtime_ammo(
            a.form,
            AmmoStats {
                edid: a.edid.clone(),
                name: a.name.clone(),
                short_name: a.short_name.clone(),
                abbrev: a.abbrev.clone(),
                value: a.value,
                clip_rounds: a.clip_rounds,
                weight: a.weight,
                effects: a.effects.clone(),
                ..AmmoStats::default()
            },
        );
        ammo_pushed += 1;
    }
    if !data.ammo_lists.is_empty() {
        for (&list_id, members) in &data.ammo_lists {
            combat.forms.form_lists.insert(list_id, members.clone());
        }
    }
    if !data.fo3_weapon_ammo_lists.is_empty() {
        for (&weap_id, ws) in combat.forms.weapons.iter_mut() {
            let Some(base_ammo) = ws.ammo else { continue };
            let Some(edid) = g.data.edid_of.get(&base_ammo) else { continue };
            if let Some(&list_id) = data.fo3_weapon_ammo_lists.get(&edid.to_ascii_lowercase()) {
                ws.ammo = Some(list_id);
                let _ = weap_id;
            }
        }
    }
    if effects_pushed > 0 || ammo_pushed > 0 || !data.ammo_lists.is_empty() {
        info!(
            "dual crafting: pushed {effects_pushed} ammo effect(s), {ammo_pushed} ammo def(s), {} ammo list(s) to CombatForms",
            data.ammo_lists.len()
        );
    }
}

/// One-time dual-wasteland boot wiring: mounts W2-C unified crafting, syncs W2-B active
/// companion perks, and applies W2-D DC Hardcore ammo weights when active.
fn bootstrap_dual_wasteland(
    session: Option<Res<DualWastelandSession>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    mut combat: Option<ResMut<Combat>>,
    mut done: Local<bool>,
) {
    if *done {
        return;
    }
    let Some(session) = session else {
        return;
    };
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };
    if rt.game.dual_rules().is_none() {
        return;
    }
    *done = true;

    let fnv_esm = (session.active == GameKind::Fallout3)
        .then(|| session.installs.fallout_nv.root.join("Data").join("FalloutNV.esm"))
        .filter(|p| p.is_file());
    let (craft_report, ammo_weights) = with_world(rt, &mut sim, |rt| {
        let report = fnv_game::dual_crafting::mount_dual_crafting(&mut rt.game, fnv_esm.as_deref());
        fnv_game::dual_companions::sync_dual_companion_perks(&mut rt.game);
        let ammo_w = fnv_game::dual_hardcore::apply_dc_hardcore_ammo_weights(&rt.game);
        (report, ammo_w)
    });
    if craft_report.mounted {
        info!(
            "dual crafting: mounted ({} categories, {} recipes, {} items, {} ammo effects, {} ammo defs, {} schematics)",
            craft_report.bridged_categories,
            craft_report.bridged_recipes,
            craft_report.projected_items,
            craft_report.bridged_ammo_effects,
            craft_report.bridged_ammo_defs,
            craft_report.schematic_recipes,
        );
        if let Some(ref mut c) = combat {
            push_dual_crafting_to_combat(&rt.game, c);
        }
    }
    if ammo_weights > 0 {
        info!("dual hardcore: assigned canonical weights to {ammo_weights} zero-weight FO3 AMMO record(s)");
    }
}

/// Keep W2-B active companion perks in sync whenever the teammate set changes.
fn sync_dual_companions_on_change(
    session: Option<Res<DualWastelandSession>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    mut last_key: Local<Option<(usize, u64)>>,
) {
    if session.is_none() {
        return;
    }
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };
    if rt.game.dual_rules().is_none() {
        return;
    }
    let mates = rt.game.teammates();
    let hash = mates
        .iter()
        .fold(0u64, |acc, id| acc.wrapping_mul(31).wrapping_add(u64::from(id.0)));
    let key = (mates.len(), hash);
    if *last_key == Some(key) {
        return;
    }
    *last_key = Some(key);
    with_world(rt, &mut sim, |rt| {
        fnv_game::dual_companions::sync_dual_companion_perks(&mut rt.game);
    });
}

/// Consume confirmed dismissals from `DualCompanionUiState` and persist them atomically
/// to `<saves>/dual/<playthrough_id>/dismissed_companions.json`.
fn handle_dual_companion_ui(
    mut session: Option<ResMut<DualWastelandSession>>,
    mut ui: Option<ResMut<crate::dual_companion_ui::DualCompanionUiState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    lookup: Option<Res<ActorModelLookup>>,
) {
    let (Some(session), Some(ui), Some(rt)) = (
        session.as_deref_mut(),
        ui.as_deref_mut(),
        script.as_deref_mut().and_then(|s| s.rt.as_mut()),
    ) else {
        return;
    };
    let Some((comp_ref, dest)) = ui.pending_dismiss.take() else {
        return;
    };
    let (origin, origin_ref_id) = session
        .cross_game_companions
        .iter()
        .find(|b| b.ref_form_id == comp_ref.0)
        .map_or((session.active, comp_ref.0), |b| (b.companion.origin, b.companion.origin_ref_id));
    let active_cross = session.cross_game_items.clone();
    let lk = lookup.as_ref().and_then(|l| l.0.clone());
    let rec = with_world(rt, &mut sim, |rt| {
        fnv_game::dual_companions::dismiss_companion_to(
            &mut rt.game,
            comp_ref,
            origin,
            origin_ref_id,
            dest,
            &active_cross,
            |fid| lk.as_ref().map_or_else(PortableModelInfo::default, |f| f(fid)),
        )
    });
    if let Some(rec) = rec {
        session
            .cross_game_companions
            .retain(|b| b.ref_form_id != comp_ref.0);
        if let Some(home) = EngineHome::user() {
            if let Ok(path) = fnv_game::dual_companions::dual_dismissed_path(&home, &session.playthrough_id) {
                let mut list = fnv_game::dual_companions::read_dismissed_companions(&path).unwrap_or_default();
                list.retain(|r| {
                    !(r.companion.origin == rec.companion.origin
                        && r.companion.origin_ref_id == rec.companion.origin_ref_id)
                });
                list.push(rec.clone());
                if let Err(e) = fnv_game::dual_companions::write_dismissed_companions(&path, &list) {
                    warn!("dual companions: failed to persist dismissed_companions.json: {e}");
                }
            }
        }
        info!("dual companions: dismissed {} to {}", rec.companion.name, dest.label());
    }
}

/// Hydrate a physical Shared Dropbox container from `<saves>/dual/<id>/stash.json` before
/// the Container Menu opens. No-op outside dual-wasteland mode or when `shared_dropboxes` is off.
pub(crate) fn hydrate_shared_dropbox(
    session: Option<&mut DualWastelandSession>,
    rt: &mut Runtime,
    sim: &mut SimState,
    combat: Option<&mut Combat>,
    container: FormId,
) {
    let Some(session) = session else {
        return;
    };
    if !fnv_game::dual_stash::is_shared_dropbox(container)
        || !rt.game.dual_rules().is_some_and(|r| r.shared_dropboxes)
    {
        return;
    }
    let Some(home) = EngineHome::user() else {
        return;
    };
    let Ok(path) = dual_stash_path(&home, &session.playthrough_id) else {
        return;
    };
    let stash = match fnv_game::dual_stash::load_stash(&path) {
        Ok(s) => s,
        Err(e) => {
            warn!("dual stash: {e}");
            return;
        }
    };
    let res = with_world(rt, sim, |rt| {
        fnv_game::dual_stash::hydrate_dropbox_container(&mut rt.game, &stash, container)
    });
    match res {
        Ok(bindings) => {
            if let Some(c) = combat {
                for b in &bindings {
                    register_cross_game_combat_form(&mut c.forms, b, Some(rt.game.data));
                }
            }
            if !bindings.is_empty() {
                session.record_cross_game_bindings(&bindings);
            }
            info!(
                "dual stash: hydrated dropbox {container} ({} caps, {} item stack(s))",
                stash.caps,
                stash.items.len()
            );
        }
        Err(e) => warn!("dual stash: failed to hydrate dropbox {container}: {e}"),
    }
}

/// Flush a physical Shared Dropbox container back to `<saves>/dual/<id>/stash.json` when
/// the Container Menu closes. No-op outside dual-wasteland mode or when `shared_dropboxes` is off.
pub(crate) fn flush_shared_dropbox(
    session: Option<&DualWastelandSession>,
    rt: &mut Runtime,
    sim: &mut SimState,
    container: FormId,
) {
    let Some(session) = session else {
        return;
    };
    if !fnv_game::dual_stash::is_shared_dropbox(container)
        || !rt.game.dual_rules().is_some_and(|r| r.shared_dropboxes)
    {
        return;
    }
    let Some(home) = EngineHome::user() else {
        return;
    };
    let Ok(path) = dual_stash_path(&home, &session.playthrough_id) else {
        return;
    };
    let mut stash = fnv_game::dual_stash::load_stash(&path).unwrap_or_default();
    let cross = session.cross_game_items.clone();
    let res = with_world(rt, sim, |rt| {
        fnv_game::dual_stash::flush_dropbox_to_disk(&rt.game, &mut stash, container, &cross, &path)
    });
    match res {
        Ok(()) => info!(
            "dual stash: flushed dropbox {container} to disk ({} caps, {} item stack(s))",
            stash.caps,
            stash.items.len()
        ),
        Err(e) => warn!("dual stash: failed to flush dropbox {container}: {e}"),
    }
}

/// Idempotently place physical Native TTW train stations, crafting benches, shared
/// dropboxes, and dismissed player-home companions whenever loaded cells change,
/// ground-snapping every piece against live physics terrain/walkway collision.
fn ensure_stations_on_cell_load(
    session: Option<Res<DualWastelandSession>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    mut phys: Option<ResMut<crate::phys::PhysState>>,
    location: Option<Res<Location>>,
    mut last_key: Local<Option<(usize, u64)>>,
) {
    let Some(session) = session else {
        return;
    };
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };
    if rt.game.dual_rules().is_none() {
        return;
    }
    let count = rt.game.loaded_cells.len();
    let hash = rt
        .game
        .loaded_cells
        .iter()
        .fold(0u64, |acc, c| acc.wrapping_mul(31).wrapping_add(u64::from(c.0)));
    let key = (count, hash);
    if *last_key == Some(key) {
        return;
    }
    *last_key = Some(key);
    let active_cell = location.as_ref().and_then(|l| l.interior).map(FormId);
    let dismissed_records = EngineHome::user()
        .and_then(|h| fnv_game::dual_companions::dual_dismissed_path(&h, &session.playthrough_id).ok())
        .and_then(|p| fnv_game::dual_companions::read_dismissed_companions(&p).ok())
        .unwrap_or_default();
    let (made_stations, made_benches, made_dropboxes, made_dismissed) = with_world(rt, &mut sim, |rt| {
        let stations = ensure_transit_stations_with_ground(&mut rt.game, active_cell, |probe| {
            phys.as_mut()
                .and_then(|p| p.ground_below(probe, 64.0, 768.0))
                .map(|hit| hit.point[2])
        });
        let benches = fnv_game::dual_crafting::ensure_crafting_benches(&mut rt.game, active_cell);
        for &bid in &benches {
            if let Some(pos) = rt.game.world.peek(bid).map(|s| s.pos) {
                if let Some(hit) = phys.as_mut().and_then(|p| p.ground_below(pos, 256.0, 768.0)) {
                    if let Ok(s) = rt.game.world.get(bid) {
                        s.pos[2] = hit.point[2];
                    }
                }
            }
        }
        let dropboxes = fnv_game::dual_stash::ensure_shared_dropboxes(&mut rt.game, active_cell);
        for &did in &dropboxes {
            if let Some(pos) = rt.game.world.peek(did).map(|s| s.pos) {
                if let Some(hit) = phys.as_mut().and_then(|p| p.ground_below(pos, 256.0, 768.0)) {
                    if let Ok(s) = rt.game.world.get(did) {
                        s.pos[2] = hit.point[2];
                    }
                }
            }
        }
        let mut spawned_dismissed = Vec::new();
        if !dismissed_records.is_empty() {
            for dest in fnv_game::dual_companions::DismissDestination::ALL {
                let Some(home_cell) = dest.esm_cell_edid() else { continue };
                let cell_id = rt.game.data.by_edid(home_cell).or_else(|| {
                    dest.cell_edid().and_then(|alias| rt.game.data.by_edid(alias))
                });
                let loaded = cell_id.is_some_and(|cid| {
                    active_cell == Some(cid) || rt.game.loaded_cells.contains(&cid)
                });
                if loaded {
                    spawned_dismissed.extend(fnv_game::dual_companions::spawn_dismissed_in_cell(
                        &mut rt.game,
                        home_cell,
                        &dismissed_records,
                    ));
                }
            }
        }
        (stations, benches, dropboxes, spawned_dismissed)
    });
    if !made_stations.is_empty() {
        info!("dual transit: placed {} station ref(s)", made_stations.len());
    }
    if !made_benches.is_empty() {
        info!("dual crafting: placed {} bench/campfire ref(s)", made_benches.len());
    }
    if !made_dropboxes.is_empty() {
        info!("dual stash: placed {} shared dropbox ref(s)", made_dropboxes.len());
    }
    if !made_dismissed.is_empty() {
        info!("dual companions: spawned {} dismissed companion(s) at player home", made_dismissed.len());
    }
}

/// Build the snapshot used by the Transit Boarding Modal from live game state.
fn build_modal_state(
    session: &DualWastelandSession,
    station: &TransitStation,
    rt: &mut Runtime,
    sim: &mut SimState,
) -> TransitModalState {
    let rules = session.installs.rules;
    let (ticket, companions) = with_world(rt, sim, |rt| {
        let t = check_transit_ticket(&mut rt.game);
        let comps: Vec<String> = rt
            .game
            .extra
            .iter()
            .filter(|(id, ex)| ex.teammate && **id != FormId::PLAYER_REF)
            .filter_map(|(id, _)| {
                let base = rt.game.world.peek(*id)?.base;
                let name = rt.game.data.name(base);
                (!name.is_empty()).then(|| name.to_string())
            })
            .collect();
        (t, comps)
    });
    let (has_pass, fare_caps, player_caps, science, science_req) = match ticket {
        TransitTicketResult::AlreadyHasPass => (
            true,
            rules.train_fare_caps,
            0,
            0,
            rules.train_science_bypass,
        ),
        TransitTicketResult::BoardNow { cost, .. } => {
            (true, cost, 0, 0, rules.train_science_bypass)
        }
        TransitTicketResult::NeedTicket {
            cost,
            player_caps,
            science,
            science_req,
        } => (false, cost, player_caps, science, science_req),
    };
    let has_pass = has_pass || session.rail_pass;
    let first_mojave_ask = session.active == GameKind::Fallout3
        && station.destination == GameKind::FalloutNV
        && !session.visited_mojave
        && rules.mojave_first_arrival == MojaveFirstArrival::AskOnArrival;
    TransitModalState {
        station_id: station.id,
        station_name: station.name.to_string(),
        destination: station.destination,
        companions,
        has_pass,
        fare_caps,
        player_caps,
        science,
        science_req,
        first_mojave_ask,
        status_note: None,
    }
}

/// Handle `E` activations emitted by `activate.rs` on physical station doors/kiosks.
fn handle_transit_activation(
    mut events: MessageReader<TransitStationActivated>,
    mut session: Option<ResMut<DualWastelandSession>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    mut commands: Commands,
    overlays: Query<Entity, With<TransitOverlay>>,
) {
    let Some(ev) = events.read().last().cloned() else {
        return;
    };
    let (Some(session), Some(rt)) = (
        session.as_deref_mut(),
        script.as_deref_mut().and_then(|s| s.rt.as_mut()),
    ) else {
        return;
    };
    let Some(station) = transit_station_by_id(ev.station_id) else {
        return;
    };
    let modal = build_modal_state(session, station, rt, &mut sim);
    for e in &overlays {
        commands.entity(e).despawn();
    }
    spawn_transit_modal(&mut commands, &modal);
    session.transit_modal = Some(modal);
}

fn spawn_transit_modal(commands: &mut Commands, modal: &TransitModalState) {
    let accent = Color::srgb(0.96, 0.72, 0.24);
    let dim = Color::srgb(0.76, 0.68, 0.50);
    let panel_bg = Color::srgba(0.04, 0.04, 0.03, 0.96);

    let comp_line = if modal.companions.is_empty() {
        "Traveling solo".to_string()
    } else {
        format!("Boarding with: {}", modal.companions.join(", "))
    };
    let fare_line = if modal.has_pass || modal.fare_caps <= 0 {
        "Fare: Rail Pass Held".to_string()
    } else {
        format!(
            "Fare: {} Caps (Have: {} | Science: {}/{})",
            modal.fare_caps, modal.player_caps, modal.science, modal.science_req
        )
    };

    let (subtitle, buttons): (&str, Vec<(TransitButton, String)>) =
        if modal.has_pass && modal.first_mojave_ask {
            (
                "First journey to the Mojave Wasteland. Choose your arrival:",
                vec![
                    (
                        TransitButton::Primary,
                        "1. Classic TTW Opening (Doc Mitchell's House — VCG00)".to_string(),
                    ),
                    (
                        TransitButton::Secondary,
                        "2. Direct Train Arrival (Freeside North Station)".to_string(),
                    ),
                    (TransitButton::Cancel, "Esc. Cancel".to_string()),
                ],
            )
        } else if !modal.has_pass && modal.fare_caps > 0 {
            let hack_label = if modal.science >= i32::from(modal.science_req) {
                format!("2. [Science {}] Hack Free Pass", modal.science_req)
            } else {
                format!(
                    "2. [Science {}/{}] Hack Free Pass (Locked)",
                    modal.science, modal.science_req
                )
            };
            (
                "A Cross-Country Rail Pass is required to board.",
                vec![
                    (
                        TransitButton::Primary,
                        format!("1. Buy Rail Ticket ({} Caps)", modal.fare_caps),
                    ),
                    (TransitButton::Secondary, hack_label),
                    (TransitButton::Cancel, "Esc. Cancel".to_string()),
                ],
            )
        } else {
            (
                "Ready to depart across the wasteland.",
                vec![
                    (
                        TransitButton::Primary,
                        format!("1. Board Train to {}", modal.destination.wasteland_label()),
                    ),
                    (TransitButton::Cancel, "Esc. Cancel".to_string()),
                ],
            )
        };

    commands
        .spawn((
            TransitOverlay,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.72)),
            GlobalZIndex(150),
        ))
        .with_children(|bg| {
            bg.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::all(Val::Px(26.0)),
                    row_gap: Val::Px(12.0),
                    border: UiRect::all(Val::Px(2.0)),
                    min_width: Val::Px(540.0),
                    ..default()
                },
                BackgroundColor(panel_bg),
                BorderColor::all(accent),
            ))
            .with_children(|panel| {
                panel.spawn((
                    Text::new(modal.station_name.to_ascii_uppercase()),
                    TextFont { font_size: FontSize::Px(21.0), ..default() },
                    TextColor(accent),
                ));
                panel.spawn((
                    Text::new(format!(
                        "Destination: {}  |  {fare_line}",
                        modal.destination.wasteland_label()
                    )),
                    TextFont { font_size: FontSize::Px(14.0), ..default() },
                    TextColor(dim),
                ));
                panel.spawn((
                    Text::new(comp_line),
                    TextFont { font_size: FontSize::Px(13.0), ..default() },
                    TextColor(dim),
                ));
                panel.spawn((
                    Text::new(subtitle),
                    TextFont { font_size: FontSize::Px(14.0), ..default() },
                    TextColor(accent),
                ));
                if let Some(ref note) = modal.status_note {
                    panel.spawn((
                        Text::new(note.clone()),
                        TextFont { font_size: FontSize::Px(13.0), ..default() },
                        TextColor(Color::srgb(1.0, 0.55, 0.35)),
                    ));
                }
                for (btn, label) in buttons {
                    panel
                        .spawn((
                            Button,
                            btn,
                            Node {
                                padding: UiRect::axes(Val::Px(14.0), Val::Px(9.0)),
                                border: UiRect::all(Val::Px(1.0)),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.14, 0.11, 0.05, 0.92)),
                            BorderColor::all(accent),
                        ))
                        .with_children(|b| {
                            b.spawn((
                                Text::new(label),
                                TextFont { font_size: FontSize::Px(14.0), ..default() },
                                TextColor(accent),
                            ));
                        });
                }
            });
        });
}

/// Drive keyboard (`1/2/3/Esc`) and mouse clicks for the Transit Boarding Modal.
#[allow(clippy::too_many_arguments)]
fn transit_modal_ui(
    keys: Res<ButtonInput<KeyCode>>,
    clicks: Query<(&PointerState, &TransitButton), Changed<PointerState>>,
    mut session: Option<ResMut<DualWastelandSession>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    mut commands: Commands,
    overlays: Query<Entity, With<TransitOverlay>>,
    mut travel: MessageWriter<WastelandTravelRequest>,
) {
    let Some(session) = session.as_deref_mut() else {
        return;
    };
    let Some(mut modal) = session.transit_modal.clone() else {
        return;
    };

    let mut action = None;
    for (ptr, btn) in &clicks {
        if *ptr == PointerState::Pressed {
            action = Some(match btn {
                TransitButton::Primary => 1,
                TransitButton::Secondary => 2,
                TransitButton::Cancel => 3,
            });
        }
    }
    if action.is_none() {
        if keys.just_pressed(KeyCode::Digit1) || keys.just_pressed(KeyCode::Enter) {
            action = Some(1);
        } else if keys.just_pressed(KeyCode::Digit2) {
            action = Some(2);
        } else if keys.just_pressed(KeyCode::Digit3) || keys.just_pressed(KeyCode::Escape) {
            action = Some(3);
        }
    }
    let Some(choice) = action else {
        return;
    };

    let close_modal = |commands: &mut Commands, overlays: &Query<Entity, With<TransitOverlay>>| {
        for e in overlays {
            commands.entity(e).despawn();
        }
    };

    if choice == 3 {
        close_modal(&mut commands, &overlays);
        session.transit_modal = None;
        return;
    }

    if modal.has_pass && modal.first_mojave_ask {
        let mode = if choice == 1 {
            MojaveFirstArrival::DocMitchellOpening
        } else {
            MojaveFirstArrival::DirectTrain
        };
        session.pending_arrival_mode = Some(mode);
        close_modal(&mut commands, &overlays);
        session.transit_modal = None;
        travel.write(WastelandTravelRequest {
            destination: modal.destination,
            new_game: false,
        });
        return;
    }

    if !modal.has_pass && modal.fare_caps > 0 {
        let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
            return;
        };
        let res = with_world(rt, &mut sim, |rt| {
            if choice == 1 {
                buy_rail_ticket(&mut rt.game)
            } else {
                hack_rail_ticket(&mut rt.game)
            }
        });
        match res {
            TransitTicketResult::BoardNow { .. } | TransitTicketResult::AlreadyHasPass => {
                session.rail_pass = true;
                modal.has_pass = true;
                modal.status_note = Some(if choice == 2 {
                    "Terminal bypassed! Cross-Country Rail Pass granted.".to_string()
                } else {
                    "Cross-Country Rail Pass purchased.".to_string()
                });
                close_modal(&mut commands, &overlays);
                if modal.first_mojave_ask {
                    spawn_transit_modal(&mut commands, &modal);
                    session.transit_modal = Some(modal);
                } else {
                    session.pending_arrival_mode = Some(session.installs.rules.mojave_first_arrival);
                    session.transit_modal = None;
                    travel.write(WastelandTravelRequest {
                        destination: modal.destination,
                        new_game: false,
                    });
                }
            }
            TransitTicketResult::NeedTicket {
                cost,
                player_caps,
                science,
                science_req,
            } => {
                modal.player_caps = player_caps;
                modal.science = science;
                modal.status_note = Some(if choice == 2 {
                    format!("Science too low (have {science}, need {science_req}).")
                } else {
                    format!("Not enough caps (have {player_caps}, need {cost}).")
                });
                close_modal(&mut commands, &overlays);
                spawn_transit_modal(&mut commands, &modal);
                session.transit_modal = Some(modal);
            }
        }
        return;
    }

    // Ready to board immediately.
    if choice == 1 {
        close_modal(&mut commands, &overlays);
        session.transit_modal = None;
        travel.write(WastelandTravelRequest {
            destination: modal.destination,
            new_game: false,
        });
    }
}

/// Apply an incoming `--dual-passport` once the runtime is booted and any `--load` save
/// has finished restoring.
#[allow(clippy::too_many_arguments)]
fn apply_pending_passport(
    mut session: Option<ResMut<DualWastelandSession>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    mut combat: Option<ResMut<Combat>>,
    mut corner: Option<ResMut<CornerMessages>>,
    location: Option<Res<Location>>,
    play: Option<Res<PlayWorld>>,
    pending_engine: Option<Res<crate::save::PendingEngine>>,
) {
    if pending_engine.is_some() && script.as_ref().is_none_or(|s| s.off.is_none()) {
        return;
    }
    let Some(session) = session.as_deref_mut() else {
        return;
    };
    let cell_edid = location
        .as_ref()
        .and_then(|loc| loc.interior)
        .or_else(|| sim.world.peek(FormId::PLAYER_REF).and_then(|r| r.cell).map(|c| c.0))
        .and_then(|cid| play.as_ref().map(|p| crate::console::place_name(&p.0, cid)));
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };
    // If Doc Mitchell's opening intro is running, hold the passport until wake-up/exit.
    if let Some(p) = session.pending_passport.take() {
        let player_level = rt.game.player.level.unwrap_or(1);
        if should_defer_post_chargen_passport(session.active, &p, cell_edid.as_deref(), player_level) {
            info!(
                "dual wasteland: deferring Doc Mitchell post-chargen passport until player leaves {}",
                cell_edid.as_deref().unwrap_or("VCG00")
            );
            session.pending_post_chargen_passport = Some(p);
            return;
        }
        session.pending_passport = Some(p);
    }
    let passport = if let Some(p) = session.pending_passport.take() {
        p
    } else if let Some(p) = session.pending_post_chargen_passport.as_ref() {
        let still_in_doc = cell_edid.as_deref().is_some_and(|c| {
            let lc = c.to_ascii_lowercase();
            lc.contains("docmitchell") || lc.contains("gsdocmitchell")
        });
        if still_in_doc {
            return;
        }
        let _ = p;
        session.pending_post_chargen_passport.take().unwrap()
    } else {
        return;
    };

    let existing_items = session.cross_game_items.clone();
    let existing_companions = session.cross_game_companions.clone();
    let active_wasteland = session.active;
    let returning_file = EngineHome::user()
        .and_then(|h| dual_returning_path(&h, &passport.playthrough_id).ok());
    let pending_returns: Vec<ReturningCompanion> = returning_file
        .as_deref()
        .and_then(|p| read_returning_companions(p).ok())
        .unwrap_or_default();
    let skip = TravelTimeSkip {
        years: passport.travel_years_skip,
        days: 0.0, // train_travel_days is already applied by apply_passport
        first_mojave_visit: passport.travel_years_skip > 0.0,
    };
    let (mut applied, returned_home_count) = with_world(rt, &mut sim, |rt| {
        let mut applied = apply_passport(&mut rt.game, &passport, &existing_items, &existing_companions);
        if skip.years > 0.0 {
            apply_travel_time_skip(&mut rt.game, skip);
        }
        if passport.rail_pass {
            set_rail_pass(&mut rt.game, true);
        }
        let returned_home = if pending_returns.iter().any(|r| r.origin == active_wasteland) {
            apply_returning_companions(
                &mut rt.game,
                active_wasteland,
                &pending_returns,
                &existing_items,
                &mut applied.cross_game_bindings,
            )
        } else {
            0
        };
        (applied, returned_home)
    });
    session.rail_pass |= passport.rail_pass;
    session.visited_mojave |= passport.visited_mojave || active_wasteland == GameKind::FalloutNV;
    session.visited_capital |= passport.visited_capital || active_wasteland == GameKind::Fallout3;
    if returned_home_count > 0 {
        if let Some(path) = returning_file.as_deref() {
            let remaining: Vec<ReturningCompanion> = pending_returns
                .into_iter()
                .filter(|r| r.origin != active_wasteland)
                .collect();
            if let Err(e) = write_returning_companions(path, &remaining) {
                warn!("dual wasteland: failed to update returning_companions.json: {e}");
            }
        }
        info!("dual wasteland: restored {returned_home_count} dismissed companion(s) back to their home wasteland");
    }
    // Replace active foreign companion list with the current passport's active set so
    // stale proxies from an earlier paired save are not re-serialized on next save.
    session.cross_game_companions.clear();
    if let Some(ref mut c) = combat {
        for binding in &applied.cross_game_bindings {
            register_cross_game_combat_form(&mut c.forms, binding, Some(rt.game.data));
        }
    }
    session.playthrough_id = passport.playthrough_id.clone();
    session.ruleset = passport.ruleset;
    session.record_cross_game_bindings(&applied.cross_game_bindings);
    session.record_cross_game_companions(&applied.cross_game_companions);
    let _ = &mut applied;

    info!(
        "dual wasteland: passport applied (playthrough={}, {} -> {}, level={}, caps={}, native_items={}, cross_game_items={}, native_companions={}, cross_game_companions={}, mapped_perks={}, deferred_perks={})",
        passport.playthrough_id,
        passport.origin.wasteland_label(),
        passport.destination.wasteland_label(),
        passport.level,
        applied.caps,
        applied.applied_native_items,
        applied.cross_game_bindings.len(),
        applied.restored_native_companions,
        applied.cross_game_companions.len(),
        applied.mapped_perks,
        applied.deferred_perks,
    );
    if let Some(c) = corner.as_deref_mut() {
        c.push(Note {
            text: format!("Arrived in the {} (Native TTW)", session.active.wasteland_label()),
            seconds: Some(6.0),
            ..Default::default()
        });
    }
}

/// Optional hotkey (`F8`) when standing in a canonical transit hub opens a confirmation
/// prompt to board the cross-country train to the opposite wasteland [design].
#[allow(clippy::too_many_arguments)]
fn transit_kiosk_input(
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<State<PlayState>>,
    mut session: Option<ResMut<DualWastelandSession>>,
    location: Option<Res<Location>>,
    play: Option<Res<PlayWorld>>,
    sim: Option<Res<SimState>>,
    player: Option<Res<crate::player::Player>>,
    mut travel: MessageWriter<WastelandTravelRequest>,
    mut transit_tx: MessageWriter<TransitStationActivated>,
    mut commands: Commands,
    overlays: Query<Entity, With<TransitOverlay>>,
    mut corner: Option<ResMut<CornerMessages>>,
) {
    let Some(session) = session.as_deref_mut() else {
        return;
    };
    if session.transit_modal.is_some() {
        return;
    }
    if let Some(hub) = session.transit_confirm.clone() {
        if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::KeyY) {
            session.transit_confirm = None;
            for e in &overlays {
                commands.entity(e).despawn();
            }
            info!("dual wasteland: boarding {} -> {}", hub.name, hub.destination.wasteland_label());
            travel.write(WastelandTravelRequest { destination: hub.destination, new_game: false });
        } else if keys.just_pressed(KeyCode::Escape) || keys.just_pressed(KeyCode::KeyN) {
            session.transit_confirm = None;
            for e in &overlays {
                commands.entity(e).despawn();
            }
        }
        return;
    }

    if *state.get() != PlayState::Playing || !keys.just_pressed(KeyCode::F8) {
        return;
    }
    let cell_id = location
        .as_ref()
        .and_then(|loc| loc.interior)
        .or_else(|| sim.as_ref().and_then(|s| s.world.peek(FormId::PLAYER_REF)).and_then(|r| r.cell).map(|c| c.0));
    let cell_edid = cell_id.and_then(|cid| play.as_ref().map(|p| crate::console::place_name(&p.0, cid)));
    let feet = player.as_ref().map_or([0.0; 3], |p| p.feet);
    if let Some(station) = cell_edid
        .as_deref()
        .and_then(|c| dual_transit::station_for_cell(session.active, c))
    {
        transit_tx.write(TransitStationActivated {
            station_id: station.id,
            is_kiosk: true,
            ref_id: station.kiosk_ref.0,
        });
    } else if let Some(hub) = nearby_transit_hub(session.active, cell_edid.as_deref(), feet) {
        session.transit_confirm = Some(hub.clone());
        if let Some(c) = corner.as_deref_mut() {
            c.push(Note {
                text: format!(
                    "{}: press Enter/Y to travel to {}, or Esc/N to cancel.",
                    hub.name,
                    hub.destination.wasteland_label()
                ),
                seconds: Some(8.0),
                ..Default::default()
            });
        }
    } else if let Some(c) = corner.as_deref_mut() {
        c.push(Note {
            text: "Native TTW transit: visit Megaton/Rivet City/Goodsprings/Freeside, or run `TravelWasteland` in console.".into(),
            seconds: Some(5.0),
            ..Default::default()
        });
    }
}

/// Handle [`WastelandTravelRequest`]: save departing wasteland synchronously, write
/// `CharacterPassport`, and emit [`WastelandHandoffRequest`] to `nvforever::handoff`.
fn handle_wasteland_travel(world: &mut World) {
    let reqs: Vec<WastelandTravelRequest> = world
        .resource_mut::<Messages<WastelandTravelRequest>>()
        .drain()
        .collect();
    let Some(req) = reqs.into_iter().last() else {
        return;
    };
    let Some(session) = world.get_resource::<DualWastelandSession>().cloned() else {
        warn!("dual wasteland: travel requested but DualWastelandSession is not active");
        return;
    };

    let target_install = session.installs.for_kind(req.destination).root.clone();
    if req.new_game {
        let playthrough_id = new_playthrough_id();
        info!(
            "dual wasteland: starting New Game in {} (playthrough={playthrough_id})",
            req.destination.wasteland_label()
        );
        world.write_message(WastelandHandoffRequest {
            target_install,
            destination: req.destination,
            load_save: None,
            passport_path: None,
            playthrough_id,
            ruleset: session.ruleset,
            new_game: true,
            arrival_world: None,
            arrival_cell: None,
            transit_banner: None,
            post_chargen_passport: false,
        });
        return;
    }

    if req.destination == session.active {
        warn!(
            "dual wasteland: already in {}; ignoring travel request",
            session.active.wasteland_label()
        );
        return;
    }

    let Some(home) = EngineHome::user() else {
        warn!("dual wasteland: cannot locate NVForever home for paired saves");
        return;
    };
    let playthrough_id = world
        .get_resource::<ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.dual_playthrough_id.clone())
        .unwrap_or_else(|| session.playthrough_id.clone());

    let origin_save = match dual_save_path(&home, &playthrough_id, session.active) {
        Ok(p) => p,
        Err(e) => {
            warn!("dual wasteland: invalid playthrough ID {playthrough_id:?}: {e}");
            return;
        }
    };
    let dest_save = match dual_save_path(&home, &playthrough_id, req.destination) {
        Ok(p) => p,
        Err(e) => {
            warn!("dual wasteland: invalid playthrough ID {playthrough_id:?}: {e}");
            return;
        }
    };
    let passport_path = match dual_passport_path(&home, &playthrough_id) {
        Ok(p) => p,
        Err(e) => {
            warn!("dual wasteland: invalid passport path: {e}");
            return;
        }
    };

    // 1. Save departing wasteland synchronously so its full world state is preserved on disk.
    if let Err(e) = crate::save::save_sync_to_path(world, &origin_save, SaveKind::Auto) {
        warn!("dual wasteland: failed to save departing wasteland ({}): {e}", origin_save.display());
        return;
    }
    info!(
        "dual wasteland: saved departing {} state to {}",
        session.active.wasteland_label(),
        origin_save.display()
    );

    // 2. Export live player into CharacterPassport and write atomically.
    let lookup = world
        .get_resource::<ActorModelLookup>()
        .and_then(|l| l.0.clone());
    let active_cross = session.cross_game_items.clone();
    let active_cross_companions = session.cross_game_companions.clone();
    let train_days = session.installs.train_travel_days;
    let rules = session.installs.rules;
    let arrival_mode = session
        .pending_arrival_mode
        .unwrap_or(rules.mojave_first_arrival);
    if let Some(mut ds) = world.get_resource_mut::<DualWastelandSession>() {
        ds.pending_arrival_mode = None;
    }
    let session_rail_pass = session.rail_pass;
    let session_visited_mojave = session.visited_mojave;
    let session_visited_capital = session.visited_capital;
    let passport = {
        let mut script = world.remove_resource::<ScriptState>();
        let mut sim = world.remove_resource::<SimState>();
        let out = match (script.as_mut().and_then(|s| s.rt.as_mut()), sim.as_mut()) {
            (Some(rt), Some(sim)) => {
                let play_seconds = rt.game.time;
                Some(with_world(rt, sim, |rt| {
                    let mut p = export_passport(
                        &mut rt.game,
                        &playthrough_id,
                        req.destination,
                        session.ruleset,
                        play_seconds,
                        train_days,
                        &active_cross,
                        &active_cross_companions,
                        |fid| lookup.as_ref().map_or_else(PortableModelInfo::default, |f| f(fid)),
                    );
                    p.rail_pass = session_rail_pass || has_rail_pass(&rt.game);
                    p.visited_mojave = session_visited_mojave || session.active == GameKind::FalloutNV;
                    p.visited_capital = session_visited_capital || session.active == GameKind::Fallout3;
                    p.arrival_mode = Some(arrival_mode);
                    let skip = compute_travel_time_skip(&p, session.active, req.destination, &rules);
                    p.travel_years_skip = skip.years;
                    p.train_travel_days = skip.days;
                    (p, skip)
                }))
            }
            _ => None,
        };
        if let Some(sim) = sim {
            world.insert_resource(sim);
        }
        if let Some(script) = script {
            world.insert_resource(script);
        }
        out
    };
    let Some((passport, skip)) = passport else {
        warn!("dual wasteland: cannot export passport while script runtime is not running");
        return;
    };
    if let Err(e) = write_passport(&passport_path, &passport) {
        warn!("dual wasteland: failed to write passport {}: {e}", passport_path.display());
        return;
    }
    info!(
        "dual wasteland: exported passport to {} (level={}, caps={}, items={}, perks={}, skip_years={}, skip_days={})",
        passport_path.display(),
        passport.level,
        passport.caps,
        passport.items.len(),
        passport.perks.len(),
        skip.years,
        skip.days,
    );

    // 3. Dispatch handoff: reload existing paired save if destination was visited before,
    //    otherwise honor Doc Mitchell Opening vs Direct Train Arrival at Freeside North!
    let banner = transit_banner_text(session.active, req.destination, skip);
    let load_save = dest_save.is_file().then_some(dest_save);
    let is_doc_opening = load_save.is_none()
        && req.destination == GameKind::FalloutNV
        && skip.first_mojave_visit
        && arrival_mode == MojaveFirstArrival::DocMitchellOpening;
    let arrival = if req.destination == GameKind::FalloutNV
        && load_save.is_none()
        && !is_doc_opening
    {
        fnv_save::ArrivalSpot {
            world_edid: "FreesideNorthWorld".into(),
            cell_edid: Some("FreesideNorthBodyguards".into()),
            pos: None,
            heading_deg: 0.0,
            label: "Freeside Union Transit Yard".into(),
        }
    } else {
        default_arrival(req.destination)
    };
    if let Some(mut loading) = world.get_resource_mut::<crate::loading::Loading>() {
        loading.transit_banner = Some(banner.clone());
    }
    world.write_message(WastelandHandoffRequest {
        target_install,
        destination: req.destination,
        load_save,
        passport_path: Some(passport_path),
        playthrough_id,
        ruleset: session.ruleset,
        new_game: is_doc_opening,
        arrival_world: (!is_doc_opening).then_some(arrival.world_edid),
        arrival_cell: (!is_doc_opening).then_some(arrival.cell_edid).flatten(),
        transit_banner: Some(banner),
        post_chargen_passport: is_doc_opening,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_save::{PortableArmorData, PortableItem, PortableWeaponData, CROSS_GAME_FORM_BASE};

    #[test]
    fn nearby_transit_hub_matches_canonical_towns() {
        let dc = nearby_transit_hub(GameKind::Fallout3, Some("MegatonTown"), [0.0; 3]).unwrap();
        assert_eq!(dc.destination, GameKind::FalloutNV);
        let nv = nearby_transit_hub(GameKind::FalloutNV, Some("Goodsprings"), [0.0; 3]).unwrap();
        assert_eq!(nv.destination, GameKind::Fallout3);
        assert!(nearby_transit_hub(GameKind::Fallout3, Some("Goodsprings"), [0.0; 3]).is_none());
    }

    #[test]
    fn cross_game_combat_projection_registers_weapon_and_armor_stats() {
        let mut combat = CombatForms::default();
        let weap_binding = CrossGameItemBinding {
            form_id: CROSS_GAME_FORM_BASE,
            item: PortableItem {
                origin: GameKind::Fallout3,
                origin_form_id: 0x0000_080B,
                edid: "WeapChineseAssaultRifle".into(),
                name: Some("Chinese Assault Rifle".into()),
                kind: PortableItemKind::Weapon,
                count: 1,
                condition: Some(1.0),
                mods: 0,
                equipped: true,
                value: Some(500),
                weight: Some(7.0),
                health: Some(125),
                icon: None,
                weapon: Some(PortableWeaponData {
                    damage: 11,
                    skill: Some(av::GUNS),
                    automatic: true,
                    fire_rate: 8.0,
                    shots_per_sec: 8.0,
                    attack_mult: 1.0,
                    max_range: 2048.0,
                    clip_size: 24,
                    anim_type: Some("Rifle - Automatic (2 Hand)".into()),
                    ammo_edid: None,
                    projectile_edid: None,
                    model: Some("meshes\\weapons\\2handautomatic\\chineseassaultrifle.nif".into()),
                    first_person_model: None,
                    hand_grip: Some(2),
                }),
                armor: None,
            },
        };
        let armo_binding = CrossGameItemBinding {
            form_id: CROSS_GAME_FORM_BASE + 1,
            item: PortableItem {
                origin: GameKind::Fallout3,
                origin_form_id: 0x0001_CBDC,
                edid: "ArmorVault101Suit".into(),
                name: Some("Vault 101 Jumpsuit".into()),
                kind: PortableItemKind::Armor,
                count: 1,
                condition: Some(1.0),
                mods: 0,
                equipped: true,
                value: Some(20),
                weight: Some(1.0),
                health: Some(100),
                icon: None,
                weapon: None,
                armor: Some(PortableArmorData {
                    dr: 2.0,
                    dt: 0.0,
                    slots: 0x04,
                    armor_class: 0,
                    power_armor: false,
                    modulates_voice: false,
                    worn_male: Some("meshes\\armor\\vaultsuit101\\outfitm.nif".into()),
                    worn_female: None,
                }),
            },
        };
        register_cross_game_combat_form(&mut combat, &weap_binding, None);
        register_cross_game_combat_form(&mut combat, &armo_binding, None);
        let w = combat.weapons.get(&FormId(CROSS_GAME_FORM_BASE)).expect("weapon registered");
        assert_eq!(w.base_damage, 11);
        assert!(w.automatic);
        assert_eq!(w.clip_size, 24);
        let a = combat.armor.get(&FormId(CROSS_GAME_FORM_BASE + 1)).expect("armor registered");
        assert_eq!(a.dr_raw, 200);
        assert_eq!(a.slots, 0x04);
    }

    #[test]
    fn transit_banner_formats_first_and_repeat_trips() {
        let first = transit_banner_text(
            GameKind::Fallout3,
            GameKind::FalloutNV,
            TravelTimeSkip {
                years: 9.0,
                days: 0.0,
                first_mojave_visit: true,
            },
        );
        assert!(first.contains("9 Years Later"), "unexpected banner: {first}");
        assert!(first.contains("Mojave"), "unexpected banner: {first}");

        let back = transit_banner_text(
            GameKind::FalloutNV,
            GameKind::Fallout3,
            TravelTimeSkip {
                years: 0.0,
                days: 14.0,
                first_mojave_visit: false,
            },
        );
        assert!(back.contains("14 Days Later"), "unexpected banner: {back}");
        assert!(back.contains("Capital Wasteland"), "unexpected banner: {back}");
    }

    #[test]
    fn arrival_cli_args_build_doc_mitchell_and_direct_train() {
        let doc = build_arrival_cli_args(
            GameKind::FalloutNV,
            Some(MojaveFirstArrival::DocMitchellOpening),
            true,
            "Nine Years Later",
        );
        assert!(doc.contains(&"--new-game".to_string()));
        assert!(doc.windows(2).any(|w| w == ["--transit-banner", "Nine Years Later"]));

        let direct = build_arrival_cli_args(
            GameKind::FalloutNV,
            Some(MojaveFirstArrival::DirectTrain),
            true,
            "Direct Arrival",
        );
        assert!(!direct.contains(&"--new-game".to_string()));
        assert!(direct.windows(2).any(|w| w == ["--world", "FreesideNorthWorld"]));
        assert!(direct.windows(2).any(|w| w == ["--cell", "FreesideNorthBodyguards"]));
        assert!(direct.windows(2).any(|w| w == ["--transit-banner", "Direct Arrival"]));
    }

    #[test]
    fn parse_transit_banner_prefers_cli_over_env() {
        let args = vec![
            "nvforever".to_string(),
            "--transit-banner".to_string(),
            "From CLI".to_string(),
        ];
        assert_eq!(
            parse_transit_banner(args, Some("From Env".to_string())).as_deref(),
            Some("From CLI")
        );
        let eq_args = vec!["--transit-banner=Eq Banner".to_string()];
        assert_eq!(parse_transit_banner(eq_args, None).as_deref(), Some("Eq Banner"));
        assert_eq!(
            parse_transit_banner(Vec::<String>::new(), Some("Env Only".to_string())).as_deref(),
            Some("Env Only")
        );
    }

    #[test]
    fn post_chargen_passport_defers_only_in_doc_mitchell_opening() {
        let mut p = CharacterPassport::new(
            "dw-test-post",
            GameKind::Fallout3,
            GameKind::FalloutNV,
            DualRuleset::UnifiedFnv,
        );
        p.arrival_mode = Some(MojaveFirstArrival::DocMitchellOpening);
        assert!(should_defer_post_chargen_passport(
            GameKind::FalloutNV,
            &p,
            Some("GSDocMitchellHouse"),
            1
        ));
        assert!(!should_defer_post_chargen_passport(
            GameKind::FalloutNV,
            &p,
            Some("Goodsprings"),
            1
        ));
        p.arrival_mode = Some(MojaveFirstArrival::DirectTrain);
        assert!(!should_defer_post_chargen_passport(
            GameKind::FalloutNV,
            &p,
            Some("GSDocMitchellHouse"),
            1
        ));
    }
}
