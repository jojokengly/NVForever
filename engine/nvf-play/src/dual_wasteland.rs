//! Native TTW dual-wasteland session state, Character Passport application, cross-game
//! combat form projection, in-world transit kiosks, and seamless travel dispatch
//! (`docs/design/native-ttw.md`) [design].

use crate::combat::Combat;
use crate::corner_messages::CornerMessages;
use crate::script::{with_world, ScriptState};
use crate::script_events::Note;
use crate::sim::SimState;
use crate::{Location, PlaySet, PlayState, PlayWorld};
use bevy::prelude::*;
use fnv_combat::data::{AmmoStats, ArmorStats, CombatForms, WeaponStats};
use fnv_game::actor_values as av;
use fnv_game::data::GameData;
use fnv_game::dual_wasteland::{
    apply_passport, apply_returning_companions, dismiss_cross_game_companion, export_passport,
    register_cross_game_companion_sim_and_meta, register_cross_game_sim_and_meta,
    PortableModelInfo,
};
use fnv_install::{DualRuleset, DualWastelandInstalls, EngineHome, GameKind};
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
}

/// Active Native TTW dual-wasteland session resource. Absent in single-game FNV,
/// single-game FO3, and classic MPI TTW runs so they remain 100% unchanged.
#[derive(Resource, Clone)]
pub struct DualWastelandSession {
    pub active: GameKind,
    pub installs: DualWastelandInstalls,
    pub playthrough_id: String,
    pub ruleset: DualRuleset,
    /// Cross-game portable items projected into `[0xFE7D_0000, 0xFE7D_E000)` in this
    /// wasteland (persisted in `.nvfsave` `cross_game_items_v1` and carried on return).
    pub cross_game_items: Vec<CrossGameItemBinding>,
    /// Active cross-wasteland companions projected into `[0xFE7D_E000, 0xFE7E_0000)`
    /// (persisted in `.nvfsave` `cross_game_companions_v1` and carried on return).
    pub cross_game_companions: Vec<CrossGameCompanionBinding>,
    /// Passport waiting to be applied once `ScriptState::rt` is ready (and after any
    /// `--load` save finishes restoring).
    pub pending_passport: Option<CharacterPassport>,
    /// Newly projected cross-game items awaiting `ActorWorld::actors` 3D model sync in
    /// `nvforever`.
    pub pending_actor_sync: Vec<CrossGameItemBinding>,
    /// Newly projected cross-game companions awaiting `ActorWorld::actors` NPC/Creature
    /// mesh sync in `nvforever`.
    pub pending_companion_sync: Vec<CrossGameCompanionBinding>,
    /// Active in-world transit kiosk confirmation state (`None` when closed).
    pub transit_confirm: Option<TransitHub>,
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
        Self {
            active,
            installs,
            playthrough_id,
            ruleset,
            cross_game_items: Vec::new(),
            cross_game_companions: Vec::new(),
            pending_passport,
            pending_actor_sync: Vec::new(),
            pending_companion_sync: Vec::new(),
            transit_confirm: None,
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

pub struct DualWastelandPlugin;

impl Plugin for DualWastelandPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActorModelLookup>()
            .add_message::<WastelandTravelRequest>()
            .add_message::<WastelandHandoffRequest>()
            .add_systems(
                Update,
                (
                    apply_pending_passport.in_set(PlaySet::Scripts),
                    transit_kiosk_input.in_set(PlaySet::Ui),
                    handle_wasteland_travel.in_set(PlaySet::Sync),
                ),
            );
    }
}

/// Apply an incoming `--dual-passport` once the runtime is booted and any `--load` save
/// has finished restoring.
fn apply_pending_passport(
    mut session: Option<ResMut<DualWastelandSession>>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    mut combat: Option<ResMut<Combat>>,
    mut corner: Option<ResMut<CornerMessages>>,
    pending_engine: Option<Res<crate::save::PendingEngine>>,
) {
    if pending_engine.is_some() && script.as_ref().is_none_or(|s| s.off.is_none()) {
        return;
    }
    let Some(session) = session.as_deref_mut() else {
        return;
    };
    if session.pending_passport.is_none() {
        return;
    }
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };
    let Some(passport) = session.pending_passport.take() else {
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
    let (mut applied, returned_home_count) = with_world(rt, &mut sim, |rt| {
        let mut applied = apply_passport(&mut rt.game, &passport, &existing_items, &existing_companions);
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
    mut commands: Commands,
    overlays: Query<Entity, With<TransitOverlay>>,
    mut corner: Option<ResMut<CornerMessages>>,
) {
    let Some(session) = session.as_deref_mut() else {
        return;
    };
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
    if let Some(hub) = nearby_transit_hub(session.active, cell_edid.as_deref(), feet) {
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
    let passport = {
        let mut script = world.remove_resource::<ScriptState>();
        let mut sim = world.remove_resource::<SimState>();
        let out = match (script.as_mut().and_then(|s| s.rt.as_mut()), sim.as_mut()) {
            (Some(rt), Some(sim)) => {
                let play_seconds = rt.game.time;
                Some(with_world(rt, sim, |rt| {
                    export_passport(
                        &mut rt.game,
                        &playthrough_id,
                        req.destination,
                        session.ruleset,
                        play_seconds,
                        train_days,
                        &active_cross,
                        &active_cross_companions,
                        |fid| lookup.as_ref().map_or_else(PortableModelInfo::default, |f| f(fid)),
                    )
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
    let Some(passport) = passport else {
        warn!("dual wasteland: cannot export passport while script runtime is not running");
        return;
    };
    if let Err(e) = write_passport(&passport_path, &passport) {
        warn!("dual wasteland: failed to write passport {}: {e}", passport_path.display());
        return;
    }
    info!(
        "dual wasteland: exported passport to {} (level={}, caps={}, items={}, perks={})",
        passport_path.display(),
        passport.level,
        passport.caps,
        passport.items.len(),
        passport.perks.len()
    );

    // 3. Dispatch handoff: reload existing paired save if destination was visited before,
    //    otherwise arrive cleanly at destination's default arrival hub!
    let load_save = dest_save.is_file().then_some(dest_save);
    let arrival = default_arrival(req.destination);
    world.write_message(WastelandHandoffRequest {
        target_install,
        destination: req.destination,
        load_save,
        passport_path: Some(passport_path),
        playthrough_id,
        ruleset: session.ruleset,
        new_game: false,
        arrival_world: Some(arrival.world_edid),
        arrival_cell: arrival.cell_edid,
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
}
