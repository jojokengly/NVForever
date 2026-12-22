//! Native Oblivion Radiant AI state, PGRD A* pathfinding, faction hostility,
//! shop hours, essential knockout recovery, NPC chatter, and unit tests.

use bevy::prelude::*;
use fnv_game::oblivion_systems::{select_radiant_package, OblivionPackageType, RadiantPackageEntry};
use fnv_game::package::{Clock, Schedule};
use fnv_sim::FormId;
use fnv_world::pathgrid::PathGrid;
use std::collections::{BTreeMap, BTreeSet};

/// Default Oblivion shop opening hour (`08:00`).
pub const SHOP_OPEN_HOUR: f64 = 8.0;
/// Default Oblivion shop closing hour (`20:00`).
pub const SHOP_CLOSE_HOUR: f64 = 20.0;
/// Seconds an Essential NPC remains unconscious before recovering.
#[allow(dead_code)]
/// Default unconscious duration for knocked-out essential NPCs [design].
pub const ESSENTIAL_UNCONSCIOUS_SECS: f32 = 10.0;
/// Cooldown between ambient NPC-to-NPC chatter exchanges in seconds [design].
pub const DEFAULT_CHATTER_COOLDOWN_SECS: f32 = 18.0;
/// Maximum distance (game units) between two NPCs starting ambient chatter [design].
pub const CHATTER_MAX_DISTANCE: f32 = 384.0;
/// Default arrival distance (game units) when advancing along `PGRD` waypoints [design].
pub const WAYPOINT_ARRIVAL_RADIUS: f32 = 48.0;
/// Minimum bounty at which guards treat the player as hostile on sight
/// (`iCrimeGoldAttackMin`, `0x000C4A27`) [observed: `Oblivion.esm` GMST].
pub const GUARD_BOUNTY_HOSTILE_THRESHOLD: i32 = 500;



/// Shop operating hours window in game hours (`0.0..24.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OblivionShopHours {
    pub open_hour: f64,
    pub close_hour: f64,
}

impl Default for OblivionShopHours {
    fn default() -> Self {
        Self { open_hour: SHOP_OPEN_HOUR, close_hour: SHOP_CLOSE_HOUR }
    }
}

impl OblivionShopHours {
    /// Returns `true` when `hour` falls inside `[open_hour, close_hour]`, handling
    /// both daytime windows (`8.0..=20.0`) and overnight wrap-around windows.
    pub fn is_open(self, hour: f64) -> bool {
        if !hour.is_finite() || !self.open_hour.is_finite() || !self.close_hour.is_finite() {
            return false;
        }
        let h = hour.rem_euclid(24.0);
        let open = self.open_hour.rem_euclid(24.0);
        let close = self.close_hour.rem_euclid(24.0);
        if open <= close {
            h >= open && h <= close
        } else {
            h >= open || h <= close
        }
    }
}

/// Combat/hostility disposition derived purely from `FACT`, `AIDT`, bounty, and state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OblivionCombatDisposition {
    Neutral,
    Alert,
    Hostile,
    Flee,
    Unconscious,
}

/// Pending ambient NPC-to-NPC conversation request emitted by [`select_npc_chatter_pairs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionChatterIntent {
    pub speaker: FormId,
    pub listener: FormId,
}

/// Pending melee attack swing emitted by a hostile Oblivion NPC or creature in strike range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OblivionNpcMeleeAttack {
    pub attacker: FormId,
    pub damage: f32,
    pub is_creature: bool,
}

/// Detection range (game units) for hostile NPCs/creatures against a standing player.
pub const HOSTILE_DETECT_RANGE: f32 = 1400.0;
/// Detection range (game units) against a sneaking player.
pub const HOSTILE_SNEAK_DETECT_RANGE: f32 = 520.0;
/// Detection/pursuit range (game units) once provoked or already engaged.
pub const HOSTILE_PROVOKED_RANGE: f32 = 2400.0;
/// Melee strike range (game units) at which a pursuing enemy swings at the player.
pub const HOSTILE_MELEE_STRIKE_RANGE: f32 = 128.0;
/// Cooldown (seconds) between hostile enemy melee swings.
pub const HOSTILE_ATTACK_COOLDOWN_SECS: f32 = 1.25;
/// Interval (seconds) between combat pursuit path replans.
pub const HOSTILE_REPATH_INTERVAL_SECS: f32 = 0.45;

/// Per-NPC Oblivion AI runtime state tracked on entities and in [`OblivionAiSystemState`].
#[derive(Component, Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct OblivionNpcAiState {
    pub form_id: FormId,
    pub cell_id: u32,
    pub pos: [f32; 3],
    pub path_waypoints: Vec<[f32; 3]>,
    pub waypoint_idx: usize,
    pub aggression: u8,
    pub confidence: u8,
    pub energy: u8,
    pub responsibility: u8,
    pub factions: Vec<(FormId, i32)>,
    pub essential: bool,
    pub unconscious_timer: f32,
    pub escort_target: Option<FormId>,
    pub chatter_cooldown: f32,
    pub current_package: Option<OblivionPackageType>,
    pub is_guard: bool,
    pub authored_defaults_loaded: bool,
    pub guard_arrest_cooldown: f32,
    pub provoked: bool,
    pub hp_ratio: f32,
    pub move_speed: f32,
    pub packages: Vec<RadiantPackageEntry>,
    pub completed_daily_packages: BTreeSet<FormId>,
    pub last_escort_cell: Option<u32>,
    pub needs_door_follow: bool,
    /// `true` once packages/targets have been populated from authoritative `Game`
    /// `PACK` records rather than the synthetic fallback schedule.
    pub has_authored_packages: bool,
    /// Active `PACK` FormID owned by `Game::extra[actor].current_package`.
    pub authoritative_package_id: Option<FormId>,
    /// Target actor/object reference resolved from the active `Game` `PACK`.
    pub package_target_ref: Option<FormId>,
    /// Destination cell resolved from the active `Game` `PACK`.
    pub package_target_cell: Option<u32>,
    /// Concrete destination coordinates resolved from the active `Game` `PACK`
    /// so `Travel`/`Escort`/`Follow`/`Eat`/`UseItemAt`/`CastMagic` move to their
    /// authored goal instead of picking random wander waypoints.
    pub package_target_pos: Option<[f32; 3]>,
    pub follow_radius: Option<f32>,
    /// Latest consumed combat disposition produced by `evaluate_npc_combat_disposition`.
    pub current_disposition: OblivionCombatDisposition,
    /// Count of consumed ambient chatter exchanges involving this NPC.
    pub chatter_events_consumed: u32,
    /// Count of completed authored/scheduled packages consumed by the host.
    pub packages_completed: u32,
    /// Authoritative dead flag synced from `Game::is_dead`.
    pub is_dead: bool,
    /// True for `CREA` / `creatures\*` rigs.
    pub is_creature: bool,
    /// True while this hostile NPC/creature is actively pursuing/engaging the player.
    pub combat_target_player: bool,
    /// Remaining seconds before this enemy may launch its next melee swing.
    pub combat_attack_cooldown: f32,
    /// Remaining seconds before this pursuing enemy replans its path toward the player.
    pub combat_repath_cooldown: f32,
    /// Base melee damage dealt when this enemy strikes the player.
    pub attack_damage: f32,
    /// Last authoritative `PACK` FormID for which goal completion was already reported
    /// (prevents double-firing `OnPackageDone` while allowing repeatable packages after reset).
    pub reported_goal_met_pkg: Option<FormId>,
    /// Smoothed yaw heading (radians) to prevent violent frame-to-frame rotation jitter on stairs.
    pub heading: f32,
    pub has_heading: bool,
    /// When the active package targets another cell, the in-cell `XTEL` load door position
    /// to walk toward and the destination `(cell_id, pos)` on the other side.
    pub cross_cell_door_pos: Option<[f32; 3]>,
    pub cross_cell_dest: Option<(u32, [f32; 3])>,
    /// Persistent lateral obstacle-avoidance commitment (`+1.0` / `-1.0`) for `Hybrid` steering.
    pub nav_steer_side: f32,
    /// Telemetry tag of the navigation backend that produced the active route
    /// (`"classic_pgrd"`, `"hybrid"`, or `"runtime_navmesh"`).
    pub last_route_source: &'static str,
}

impl Default for OblivionNpcAiState {
    fn default() -> Self {
        Self {
            form_id: FormId(0),
            cell_id: 0,
            pos: [0.0; 3],
            path_waypoints: Vec::new(),
            waypoint_idx: 0,
            aggression: 5,
            confidence: 50,
            energy: 50,
            responsibility: 50,
            factions: Vec::new(),
            essential: false,
            unconscious_timer: 0.0,
            escort_target: None,
            chatter_cooldown: 0.0,
            current_package: None,
            is_guard: false,
            authored_defaults_loaded: false,
            guard_arrest_cooldown: 0.0,
            provoked: false,
            hp_ratio: 1.0,
            move_speed: 140.0,
            packages: Vec::new(),
            completed_daily_packages: BTreeSet::new(),
            last_escort_cell: None,
            needs_door_follow: false,
            has_authored_packages: false,
            authoritative_package_id: None,
            package_target_ref: None,
            package_target_cell: None,
            package_target_pos: None,
            follow_radius: None,
            current_disposition: OblivionCombatDisposition::Neutral,
            chatter_events_consumed: 0,
            packages_completed: 0,
            is_dead: false,
            is_creature: false,
            combat_target_player: false,
            combat_attack_cooldown: 0.0,
            combat_repath_cooldown: 0.0,
            attack_damage: 8.0,
            reported_goal_met_pkg: None,
            heading: 0.0,
            has_heading: false,
            cross_cell_door_pos: None,
            cross_cell_dest: None,
            nav_steer_side: 1.0,
            last_route_source: "classic_pgrd",
        }
    }
}

/// Drained per-tick AI outputs returned by [`consume_pending_ai_outputs`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConsumedAiOutputs {
    pub escort_transitions: Vec<(FormId, u32, u32)>,
    pub dispositions: BTreeMap<FormId, OblivionCombatDisposition>,
    pub chatter: Vec<OblivionChatterIntent>,
    pub completed_packages: Vec<(FormId, FormId)>,
    pub guard_arrests: Vec<FormId>,
    pub melee_attacks: Vec<OblivionNpcMeleeAttack>,
    pub package_activations: Vec<(FormId, FormId)>,
    pub door_transitions: Vec<(FormId, u32, [f32; 3])>,
}

/// Maps `fnv_game::package::PackageType` to `OblivionPackageType`.
pub fn map_package_type(ty: fnv_game::package::PackageType) -> Option<OblivionPackageType> {
    use fnv_game::package::PackageType as P;
    match ty {
        P::Find => Some(OblivionPackageType::Find),
        P::Follow => Some(OblivionPackageType::Follow),
        P::Escort => Some(OblivionPackageType::Escort),
        P::Eat => Some(OblivionPackageType::Eat),
        P::Sleep => Some(OblivionPackageType::Sleep),
        P::Wander => Some(OblivionPackageType::Wander),
        P::Travel => Some(OblivionPackageType::Travel),
        P::Accompany => Some(OblivionPackageType::Accompany),
        P::UseItemAt => Some(OblivionPackageType::UseItemAt),
        P::Ambush => Some(OblivionPackageType::Ambush),
        P::FleeNotCombat => Some(OblivionPackageType::FleeNonCombat),
        P::CastMagic => Some(OblivionPackageType::CastMagic),
        P::Dialogue => Some(OblivionPackageType::Dialogue),
        P::Sandbox | P::Patrol | P::Guard | P::UseWeapon | P::Other(_) => None,
    }
}

/// Synchronizes authoritative `Game` package ownership, target, and optional
/// authored schedule entries onto an [`OblivionNpcAiState`].
pub fn apply_authoritative_game_sync(
    npc: &mut OblivionNpcAiState,
    package_id: Option<FormId>,
    package_type: Option<OblivionPackageType>,
    target_ref: Option<FormId>,
    target_cell: Option<u32>,
    target_pos: Option<[f32; 3]>,
    authored_schedule: Option<Vec<RadiantPackageEntry>>,
) {
    if let Some(schedule) = authored_schedule {
        if !schedule.is_empty() {
            npc.packages = schedule;
            npc.has_authored_packages = true;
        }
    }
    if let Some(pid) = package_id {
        if npc.authoritative_package_id != Some(pid) {
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
            npc.escort_target = None;
            npc.last_escort_cell = None;
            npc.needs_door_follow = false;
            npc.reported_goal_met_pkg = None;
        }
        npc.authoritative_package_id = Some(pid);
        npc.has_authored_packages = true;
    } else if npc.has_authored_packages {
        npc.authoritative_package_id = None;
        npc.current_package = None;
        npc.escort_target = None;
        npc.last_escort_cell = None;
        npc.needs_door_follow = false;
        npc.path_waypoints.clear();
        npc.waypoint_idx = 0;
        npc.reported_goal_met_pkg = None;
    }
    if let Some(pt) = package_type {
        npc.current_package = Some(pt);
        if matches!(pt, OblivionPackageType::Escort | OblivionPackageType::Follow | OblivionPackageType::Accompany) {
            if npc.escort_target != target_ref {
                npc.last_escort_cell = None;
                npc.needs_door_follow = false;
            }
            npc.escort_target = target_ref;
        } else {
            npc.escort_target = None;
            npc.last_escort_cell = None;
            npc.needs_door_follow = false;
        }
    } else if package_id.is_none() || target_ref.is_none() {
        npc.escort_target = None;
        npc.last_escort_cell = None;
        npc.needs_door_follow = false;
    }
    npc.package_target_ref = if package_id.is_some() { target_ref } else { None };
    npc.package_target_cell = if package_id.is_some() { target_cell } else { None };
    npc.package_target_pos = if package_id.is_some() { target_pos } else { None };
}

/// Drains and consumes all pending escort cross-door transitions, combat
/// dispositions (updating `npc.current_disposition`), chatter intents, and
/// completed package notifications.
pub fn consume_pending_ai_outputs(state: &mut OblivionAiSystemState) -> ConsumedAiOutputs {
    let escort_transitions = std::mem::take(&mut state.pending_escort_transitions);
    let dispositions = std::mem::take(&mut state.pending_dispositions);
    let chatter = std::mem::take(&mut state.pending_chatter);
    let completed_packages = std::mem::take(&mut state.pending_completed_packages);
    let guard_arrests = std::mem::take(&mut state.pending_guard_arrests);
    let melee_attacks = std::mem::take(&mut state.pending_melee_attacks);
    let package_activations = std::mem::take(&mut state.pending_package_activations);
    let door_transitions = std::mem::take(&mut state.pending_door_transitions);
    for (&id, &disp) in &dispositions {
        if let Some(npc) = state.npcs.get_mut(&id) {
            npc.current_disposition = disp;
        }
    }
    for intent in &chatter {
        if let Some(npc) = state.npcs.get_mut(&intent.speaker) {
            npc.chatter_events_consumed = npc.chatter_events_consumed.saturating_add(1);
        }
        if let Some(npc) = state.npcs.get_mut(&intent.listener) {
            npc.chatter_events_consumed = npc.chatter_events_consumed.saturating_add(1);
        }
    }
    for &(npc_id, _pkg_id) in &completed_packages {
        if let Some(npc) = state.npcs.get_mut(&npc_id) {
            npc.packages_completed = npc.packages_completed.saturating_add(1);
        }
    }
    ConsumedAiOutputs {
        escort_transitions,
        dispositions,
        chatter,
        completed_packages,
        guard_arrests,
        melee_attacks,
        package_activations,
        door_transitions,
    }
}

/// Resource owning active Oblivion `PGRD` graphs, NPC AI states, faction relations,
/// shop operating hours, and pending intents produced each frame.
#[derive(Resource, Debug, Clone, Default)]
pub struct OblivionAiSystemState {
    pub prison_stage: Option<i32>,
    pub pathgrids: BTreeMap<u32, PathGrid>,
    pub npcs: BTreeMap<FormId, OblivionNpcAiState>,
    pub faction_reactions: BTreeMap<(FormId, FormId), i32>,
    #[allow(dead_code)]
    pub shop_hours: BTreeMap<FormId, OblivionShopHours>,
    pub player_factions: Vec<(FormId, i32)>,
    pub player_bounty: i32,
    pub last_synced_bounty: i32,
    pub player_cell_id: u32,
    pub player_pos: [f32; 3],
    pub player_sneaking: bool,
    pub world_initialized: bool,
    pub wander_tick_counter: u64,
    pub clock: Clock,
    /// Calendar day identity (`days_passed.floor()`) for `completed_daily_packages` (`P2-A2`).
    pub completed_daily_day: Option<i64>,
    /// Live authoritative calendar day synced from the world clock each frame.
    pub current_calendar_day: Option<i64>,
    pub pending_chatter: Vec<OblivionChatterIntent>,
    pub pending_dispositions: BTreeMap<FormId, OblivionCombatDisposition>,
    pub pending_escort_transitions: Vec<(FormId, u32, u32)>,
    pub pending_completed_packages: Vec<(FormId, FormId)>,
    pub pending_guard_arrests: Vec<FormId>,
    pub pending_melee_attacks: Vec<OblivionNpcMeleeAttack>,
    pub pending_package_activations: Vec<(FormId, FormId)>,
    pub pending_door_transitions: Vec<(FormId, u32, [f32; 3])>,
    pub applied_linked_pathpoints: BTreeMap<FormId, bool>,
    /// Delayed interior crime alarm `(interior_cell_id, remaining_secs)` so guards never
    /// teleport-pop instantaneously on the theft frame.
    pub pending_crime_alarm: Option<(u32, f32)>,
}

/// Returns `true` for TES4 placed actor record signatures (`ACHR` NPCs and `ACRE` creatures).
pub fn is_tes4_resident_sig(sig: &[u8; 4]) -> bool {
    matches!(sig, b"ACHR" | b"ACRE")
}

/// Synchronizes external cell changes or large position teleports (e.g., script `MoveTo` or
/// knockback) from `Game::world` into an [`OblivionNpcAiState`] without disturbing smooth
/// frame-to-frame PGRD walks.
pub fn sync_external_pose(npc: &mut OblivionNpcAiState, cell_id: u32, auth_pos: [f32; 3]) -> bool {
    let cell_changed = npc.cell_id != cell_id;
    let dx = auth_pos[0] - npc.pos[0];
    let dy = auth_pos[1] - npc.pos[1];
    let dz = auth_pos[2] - npc.pos[2];
    let jumped = dx * dx + dy * dy + dz * dz > 128.0 * 128.0;
    npc.cell_id = cell_id;
    if cell_changed || jumped {
        npc.pos = auth_pos;
        npc.path_waypoints.clear();
        npc.waypoint_idx = 0;
        return true;
    }
    false
}

/// Maximum distance (game units) at which a pursuing guard triggers arrest dialogue `[design]`.
pub const GUARD_ARREST_TRIGGER_DISTANCE: f32 = 155.0;
/// Delay (seconds) after an interior crime before a guard arrives at the entrance door.
pub const INTERIOR_CRIME_ALARM_DELAY_SECS: f32 = 2.2;

/// Smoothly interpolates an NPC's yaw heading toward `target` (bounded turn rate so narrow
/// stair/corner PGRD segments never snap or oscillate).
pub fn step_heading(current: f32, has_current: bool, target: f32, dt: f32) -> f32 {
    if !has_current || !current.is_finite() || !dt.is_finite() || dt <= 0.0 {
        return target;
    }
    let pi = std::f32::consts::PI;
    let tau = std::f32::consts::TAU;
    let diff = (target - current + pi).rem_euclid(tau) - pi;
    let max_step = (9.0 * dt).min(pi);
    current + diff.clamp(-max_step, max_step)
}

/// Returns `true` for package types that have a finite goal completion state (fire `OnPackageDone`).
/// Continuous packages (`Follow`, `Accompany`, `Sleep`, `Eat`, `Wander`) run until scheduled end.
pub const fn package_has_done_state(pkg: OblivionPackageType) -> bool {
    matches!(
        pkg,
        OblivionPackageType::Travel
            | OblivionPackageType::Escort
            | OblivionPackageType::Find
            | OblivionPackageType::UseItemAt
            | OblivionPackageType::Ambush
            | OblivionPackageType::FleeNonCombat
            | OblivionPackageType::CastMagic
            | OblivionPackageType::Dialogue
    )
}
/// Maximum distance (game units) at which an awake guard in the same cell pursues a wanted player `[design]`.
pub const GUARD_ARREST_PURSUIT_DISTANCE: f32 = 2048.0;
/// Cooldown (seconds) between guard arrest prompts from the same guard `[design]`.
pub const GUARD_ARREST_COOLDOWN_SECS: f32 = 15.0;

impl OblivionAiSystemState {
    /// Synchronizes the authoritative calendar day before schedule evaluation (`P2-A2`).
    ///
    /// - If `completed_daily_day` is `None` (fresh world or legacy save without day identity),
    ///   adopts `calendar_day` without clearing existing completions (backward-compatible restore).
    /// - If `calendar_day` differs from `completed_daily_day` (midnight rollover, wait, or
    ///   multi-day fast-travel jump), clears `completed_daily_packages` for every NPC and
    ///   returns `true`.
    /// - On the same calendar day (including cold reload), preserves completions and returns `false`.
    pub fn sync_calendar_day(&mut self, calendar_day: i64) -> bool {
        self.current_calendar_day = Some(calendar_day);
        match self.completed_daily_day {
            None => {
                self.completed_daily_day = Some(calendar_day);
                false
            }
            Some(prev) if prev == calendar_day => false,
            Some(_) => {
                self.completed_daily_day = Some(calendar_day);
                for npc in self.npcs.values_mut() {
                    npc.completed_daily_packages.clear();
                }
                true
            }
        }
    }
}

/// Applies authored `NPC_`/`CREA` faction and `AIDT` defaults onto `npc` before dynamic overrides,
/// refreshing `is_guard` and faction lists while preserving magic overrides on `aggression`/`confidence`.
pub fn sync_actor_authored_ai_profile(
    npc: &mut OblivionNpcAiState,
    is_guard: bool,
    authored_factions: &[(FormId, i8)],
    dynamic_factions: Option<&BTreeMap<FormId, i8>>,
    authored_aidt: (Option<i64>, Option<i64>, Option<u8>, Option<i64>),
    preserve_magic_combat_overrides: bool,
) {
    npc.is_guard = is_guard;
    let already_loaded = npc.authored_defaults_loaded;
    if !already_loaded {
        let (agg, conf, energy, resp) = authored_aidt;
        if !preserve_magic_combat_overrides {
            if let Some(a) = agg {
                npc.aggression = a.clamp(0, 100) as u8;
            }
            if let Some(c) = conf {
                npc.confidence = c.clamp(0, 100) as u8;
            }
        }
        if let Some(e) = energy {
            npc.energy = e.min(100);
        }
        if let Some(r) = resp {
            npc.responsibility = r.clamp(0, 100) as u8;
        }
        npc.authored_defaults_loaded = true;
    } else if dynamic_factions.is_none_or(|d| d.is_empty()) {
        // Steady-state fast path: authored factions are immutable once loaded when no
        // dynamic overrides exist, avoiding per-actor BTreeMap allocations every substep.
        return;
    }

    // Merge authored SNAM factions with dynamic `Game::extra.factions` overrides.
    let mut merged: BTreeMap<FormId, i32> = BTreeMap::new();
    for &(fid, rank) in authored_factions {
        if rank >= 0 {
            merged.insert(fid, i32::from(rank));
        }
    }
    if let Some(dyn_f) = dynamic_factions {
        for (&fid, &rank) in dyn_f {
            if rank < 0 {
                merged.remove(&fid);
            } else {
                merged.insert(fid, i32::from(rank));
            }
        }
    }
    if !merged.is_empty() || dynamic_factions.is_some_and(|d| !d.is_empty()) {
        npc.factions = merged.into_iter().collect();
    }
}

/// Plans an A* route across enabled nodes of a TES4 `PGRD` pathgrid.
pub fn plan_pgrd_route(grid: &PathGrid, from: [f32; 3], to: [f32; 3]) -> Option<Vec<[f32; 3]>> {
    grid.find_path(from, to)
}

/// Plans an NPC route in `cell_id`/`space` using the selected [`crate::nav::OblivionNavMode`].
///
/// Returns `(waypoints, route_source_tag)` where `route_source_tag` is `"classic_pgrd"`,
/// `"hybrid"`, or `"runtime_navmesh"` for live telemetry and tests.
#[allow(clippy::too_many_arguments)]
pub fn plan_npc_route_with_mode(
    mode: crate::nav::OblivionNavMode,
    grid: Option<&PathGrid>,
    space: fnv_nav::Space,
    from: [f32; 3],
    to: [f32; 3],
    phys: Option<&mut nvf_play::phys::PhysState>,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
) -> (Option<Vec<[f32; 3]>>, &'static str) {
    use crate::nav::OblivionNavMode;
    match mode {
        OblivionNavMode::ClassicPgrd => (
            grid.and_then(|g| plan_pgrd_route(g, from, to)),
            "classic_pgrd",
        ),
        OblivionNavMode::Hybrid => {
            let pgrd = grid.and_then(|g| plan_pgrd_route(g, from, to));
            let Some(phys) = phys else {
                return (pgrd, "hybrid");
            };
            let has_phys = phys.world.fixed_bounds().is_some();
            if let Some(pts) = pgrd {
                let smoothed = if has_phys {
                    crate::steering::shortcut_waypoints(phys, &pts, exclude_refs)
                } else {
                    pts
                };
                return (Some(smoothed), "hybrid");
            }
            let horiz = (to[0] - from[0]).hypot(to[1] - from[1]);
            let allow_local_phys = matches!(space, fnv_nav::Space::Interior(_))
                || horiz <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
            if has_phys && allow_local_phys {
                // Off-grid or missing-PGRD bridge: direct walkable LOS or local RuntimeNavMesh.
                if crate::steering::los_walkable_clear(phys, from, to, exclude_refs) {
                    return (Some(vec![from, to]), "hybrid");
                }
                if let Some(cache) = nav_cache {
                    if let Ok(res) = cache.route_in_space(space, from, to, phys, exclude_refs, 18_000) {
                        return (Some(res.points), "hybrid");
                    }
                }
            }
            (None, "hybrid")
        }
        OblivionNavMode::RuntimeNavMesh => {
            let horiz = (to[0] - from[0]).hypot(to[1] - from[1]);
            let allow_local_phys = matches!(space, fnv_nav::Space::Interior(_))
                || horiz <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
            if allow_local_phys {
                if let (Some(phys), Some(cache)) = (phys, nav_cache) {
                    if phys.world.fixed_bounds().is_some() {
                        if let Ok(res) = cache.route_in_space(space, from, to, phys, exclude_refs, 24_000) {
                            return (Some(res.points), "runtime_navmesh");
                        }
                    }
                }
            }
            // Fallback when live physics collision for the cell isn't streamed in yet or route is macro-exterior.
            (
                grid.and_then(|g| plan_pgrd_route(g, from, to)),
                "classic_pgrd",
            )
        }
    }
}

/// Applies live physics whisker obstacle avoidance and NPC crowd separation to an NPC's
/// stepped horizontal motion `prev_pos -> npc.pos` under the active [`crate::nav::OblivionNavMode`].
///
/// - `ClassicPgrd`: no-op (faithful 2006 PGRD baseline).
/// - `Hybrid`: full multi-whisker avoidance around pillars, furniture, doorframes, rocks,
///   and crowding NPCs.
/// - `RuntimeNavMesh`: lighter dynamic clearance guard for crowding NPCs and tight corners.
pub fn apply_npc_live_steering(
    mode: crate::nav::OblivionNavMode,
    npc: &mut OblivionNpcAiState,
    prev_pos: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    nearby_actors: &[[f32; 3]],
) -> bool {
    use crate::nav::OblivionNavMode;
    // Keep the CharacterGen crumble rat walking straight into `0003E31C` and keep the
    // Emperor/Blades crossing the narrow `CGPlayerCellDoor` doorway cleanly instead of
    // deflecting sideways off doorframes (B31).
    let prison_doorway_pkg = matches!(
        npc.authoritative_package_id,
        Some(FormId(0x32b16 | 0x4d84e | 0x2c2f0 | 0x4d84d | 0x32b17))
    );
    if mode == OblivionNavMode::ClassicPgrd || push_bricks(npc) || prison_doorway_pkg {
        return false;
    }
    let dx = npc.pos[0] - prev_pos[0];
    let dy = npc.pos[1] - prev_pos[1];
    let horiz = dx.hypot(dy);
    if !horiz.is_finite() || horiz <= 0.05 {
        return false;
    }
    let goal_pos = npc
        .path_waypoints
        .last()
        .copied()
        .or(npc.cross_cell_door_pos)
        .or(npc.package_target_pos);
    let goal_dist = goal_pos.map(|g| (g[0] - prev_pos[0]).hypot(g[1] - prev_pos[1]));
    let params = crate::steering::WhiskerParams {
        reach: if mode == OblivionNavMode::Hybrid { 64.0 } else { 44.0 },
        crowd_radius: 56.0,
        goal_dist,
        ..Default::default()
    };
    let decision = crate::steering::steer_around_obstacles(
        phys,
        prev_pos,
        [dx / horiz, dy / horiz],
        npc.nav_steer_side,
        nearby_actors,
        &params,
    );
    npc.nav_steer_side = decision.side_bias;
    if decision.deflected {
        npc.pos[0] = prev_pos[0] + decision.dir[0] * horiz;
        npc.pos[1] = prev_pos[1] + decision.dir[1] * horiz;
        return true;
    }
    false
}

/// Enables or disables all `PGRD` pathgrid points linked to `reference` via `PGRL`.
#[allow(dead_code)]
pub fn toggle_linked_pathpoints(grid: &mut PathGrid, reference: u32, enabled: bool) -> usize {
    grid.set_linked_points_enabled(reference, enabled)
}

/// Advances `pos` along `waypoints` at `speed` units/second for `dt` seconds.
///
/// Returns `true` when there are no remaining waypoints to traverse.
pub fn step_along_waypoints(
    pos: &mut [f32; 3],
    waypoints: &[[f32; 3]],
    waypoint_idx: &mut usize,
    speed: f32,
    dt: f32,
    arrival_radius: f32,
) -> bool {
    if *waypoint_idx >= waypoints.len() {
        return true;
    }
    if !dt.is_finite() || dt <= 0.0 || !speed.is_finite() || speed <= 0.0 {
        return false;
    }
    let radius = if arrival_radius.is_finite() { arrival_radius.max(0.0) } else { 0.0 };
    let mut budget = speed * dt;

    while let Some(&target) = waypoints.get(*waypoint_idx) {
        let dx = target[0] - pos[0];
        let dy = target[1] - pos[1];
        let dz = target[2] - pos[2];
        let dist_sq = dx * dx + dy * dy + dz * dz;
        if !dist_sq.is_finite() {
            return true;
        }
        let dist = dist_sq.sqrt();
        let horiz = dx.hypot(dy);
        // Stairway PGRD nodes can sit vertically offset from an actor's floor Z;
        // accept arrival once horizontally inside `radius` and within one stair step in Z.
        if dist <= radius || (horiz <= radius && dz.abs() <= radius.max(64.0)) {
            *waypoint_idx = waypoint_idx.saturating_add(1);
            continue;
        }
        if budget >= dist {
            *pos = target;
            budget -= dist;
            *waypoint_idx = waypoint_idx.saturating_add(1);
            continue;
        }
        let inv = budget / dist;
        pos[0] += dx * inv;
        pos[1] += dy * inv;
        pos[2] += dz * inv;
        return false;
    }
    true
}

/// Computes the lowest (most hostile) `FACT` reaction modifier between two faction lists.
///
/// Uses strictly numeric `FormId` pairs — zero name/keyword matching.
pub fn faction_reaction_modifier(
    npc_factions: &[(FormId, i32)],
    target_factions: &[(FormId, i32)],
    reactions: &BTreeMap<(FormId, FormId), i32>,
) -> i32 {
    let mut worst: Option<i32> = None;
    for &(src, _) in npc_factions {
        for &(dst, _) in target_factions {
            if let Some(&mod_val) = reactions.get(&(src, dst)) {
                worst = Some(match worst {
                    None => mod_val,
                    Some(cur) => cur.min(mod_val),
                });
            }
        }
    }
    worst.unwrap_or(0)
}

/// Evaluates whether `npc` is neutral, alert, hostile, fleeing, or unconscious against
/// `target_factions` using `FACT` reaction modifiers, `AIDT` aggression/confidence, HP ratio,
/// provocation state, and guard bounty thresholds.
pub fn evaluate_npc_combat_disposition(
    npc: &OblivionNpcAiState,
    target_factions: &[(FormId, i32)],
    reactions: &BTreeMap<(FormId, FormId), i32>,
    player_bounty: i32,
) -> OblivionCombatDisposition {
    if npc.essential && (npc.unconscious_timer > 0.0 || npc.hp_ratio <= 0.0) {
        return OblivionCombatDisposition::Unconscious;
    }

    let min_reaction = faction_reaction_modifier(&npc.factions, target_factions, reactions);
    let effective_aggression = i32::from(npc.aggression).saturating_sub(min_reaction);
    let guard_hostile = npc.is_guard && player_bounty >= GUARD_BOUNTY_HOSTILE_THRESHOLD;
    // Aligned with `fnv_game::oblivion_living_world::evaluate_hostility` (`<= -25` faction
    // hostility modifier, `>= iCrimeGoldAttackMin` guard bounty) [documented: CS Wiki].
    let hostile = npc.provoked
        || guard_hostile
        || min_reaction <= -25
        || npc.aggression >= 80
        || effective_aggression >= 75;

    let hp = if npc.hp_ratio.is_finite() { npc.hp_ratio.clamp(0.0, 1.0) } else { 1.0 };
    let conf = f32::from(npc.confidence.min(100));
    // Aligned with `fnv_game::oblivion_living_world::evaluate_hostility` [documented: CS Wiki].
    let flee_threshold = (1.0 - conf / 100.0).clamp(0.0, 1.0);

    if npc.confidence == 0 && (npc.provoked || min_reaction < 0 || guard_hostile) {
        return OblivionCombatDisposition::Flee;
    }
    if hostile && npc.confidence < 100 && hp <= flee_threshold {
        return OblivionCombatDisposition::Flee;
    }
    if hostile {
        return OblivionCombatDisposition::Hostile;
    }
    if npc.aggression >= 30 && min_reaction < 0 {
        return OblivionCombatDisposition::Alert;
    }
    OblivionCombatDisposition::Neutral
}

/// Knocks an Essential NPC unconscious for [`ESSENTIAL_UNCONSCIOUS_SECS`].
/// Returns `false` if the NPC is not Essential.
#[allow(dead_code)]
pub fn knock_out_essential(npc: &mut OblivionNpcAiState) -> bool {
    if !npc.essential {
        return false;
    }
    npc.unconscious_timer = ESSENTIAL_UNCONSCIOUS_SECS;
    npc.hp_ratio = 0.0;
    true
}

/// Ticks Essential knockout recovery. Returns `true` on the frame the NPC wakes up.
pub fn tick_essential_recovery(npc: &mut OblivionNpcAiState, dt: f32) -> bool {
    if !npc.essential || npc.unconscious_timer <= 0.0 {
        return false;
    }
    if !dt.is_finite() || dt <= 0.0 {
        return false;
    }
    npc.unconscious_timer = (npc.unconscious_timer - dt).max(0.0);
    if npc.unconscious_timer <= 0.0 {
        npc.hp_ratio = npc.hp_ratio.max(0.5);
        return true;
    }
    false
}

/// Returns `true` when `hour` lies within `shop_hours` (defaults to `08:00..=20:00`).
pub fn is_shop_open_at(shop_hours: Option<&OblivionShopHours>, hour: f64) -> bool {
    shop_hours.copied().unwrap_or_default().is_open(hour)
}

/// Selects and stores the active Radiant AI package for `npc` at `clock`.
pub fn update_npc_radiant_schedule(
    npc: &mut OblivionNpcAiState,
    clock: &Clock,
) -> Option<OblivionPackageType> {
    let selected = select_radiant_package(&npc.packages, clock, &npc.completed_daily_packages)
        .map(|entry| entry.package_type);
    npc.current_package = selected;
    selected
}

/// Returns `true` if `npc` can offer merchant/service interaction right now.
#[allow(dead_code)]
pub fn can_offer_services_now(
    npc: &OblivionNpcAiState,
    clock: &Clock,
    shop_hours: Option<&OblivionShopHours>,
) -> bool {
    if npc.essential && npc.unconscious_timer > 0.0 {
        return false;
    }
    let package_ok = npc.current_package.is_some_and(OblivionPackageType::allows_services);
    package_ok && is_shop_open_at(shop_hours, clock.hour)
}

/// Ticks ambient chatter cooldowns and pairs nearby awake NPCs in the same cell.
pub fn select_npc_chatter_pairs(
    npcs: &mut BTreeMap<FormId, OblivionNpcAiState>,
    dt: f32,
) -> Vec<OblivionChatterIntent> {
    select_enabled_chatter(npcs, dt, |_| true)
}

fn select_enabled_chatter(
    npcs: &mut BTreeMap<FormId, OblivionNpcAiState>,
    dt: f32,
    enabled: impl Fn(FormId) -> bool,
) -> Vec<OblivionChatterIntent> {
    let step = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    for npc in npcs.values_mut().filter(|n| enabled(n.form_id)) {
        if npc.chatter_cooldown > 0.0 {
            npc.chatter_cooldown = (npc.chatter_cooldown - step).max(0.0);
        }
    }

    let candidates: Vec<(FormId, u32, [f32; 3])> = npcs
        .values()
        .filter(|n| {
            enabled(n.form_id) && n.chatter_cooldown <= 0.0
                && n.energy > 0
                && !(n.essential && n.unconscious_timer > 0.0)
                && !matches!(n.current_package, Some(OblivionPackageType::Sleep))
        })
        .map(|n| (n.form_id, n.cell_id, n.pos))
        .collect();

    let max_dist_sq = CHATTER_MAX_DISTANCE * CHATTER_MAX_DISTANCE;
    let mut paired = BTreeSet::new();
    let mut intents = Vec::new();

    for i in 0..candidates.len() {
        let (a_id, a_cell, a_pos) = candidates[i];
        if paired.contains(&a_id) {
            continue;
        }
        for &(b_id, b_cell, b_pos) in candidates.iter().skip(i + 1) {
            if paired.contains(&b_id) || a_cell != b_cell {
                continue;
            }
            let dx = a_pos[0] - b_pos[0];
            let dy = a_pos[1] - b_pos[1];
            let dz = a_pos[2] - b_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2.is_finite() && d2 <= max_dist_sq {
                paired.insert(a_id);
                paired.insert(b_id);
                intents.push(OblivionChatterIntent { speaker: a_id, listener: b_id });
                if let Some(a) = npcs.get_mut(&a_id) {
                    a.chatter_cooldown = DEFAULT_CHATTER_COOLDOWN_SECS;
                }
                if let Some(b) = npcs.get_mut(&b_id) {
                    b.chatter_cooldown = DEFAULT_CHATTER_COOLDOWN_SECS;
                }
                break;
            }
        }
    }
    intents
}

/// Detects when an escorted target has changed cells across a load door.
pub fn update_escort_cross_door(
    npc: &mut OblivionNpcAiState,
    target_cell: u32,
) -> Option<(u32, u32)> {
    npc.escort_target?;
    let prev = npc.last_escort_cell.replace(target_cell);
    match prev {
        Some(old_cell) if old_cell != target_cell => {
            npc.needs_door_follow = true;
            Some((old_cell, target_cell))
        }
        _ => None,
    }
}

/// Returns `true` when `pkg` should cause the NPC to patrol or travel along `PGRD` nodes.
const fn package_wants_movement(pkg: OblivionPackageType) -> bool {
    matches!(
        pkg,
        OblivionPackageType::Find
            | OblivionPackageType::Follow
            | OblivionPackageType::Escort
            | OblivionPackageType::Eat
            | OblivionPackageType::Wander
            | OblivionPackageType::Travel
            | OblivionPackageType::Accompany
            | OblivionPackageType::UseItemAt
            | OblivionPackageType::Ambush
            | OblivionPackageType::FleeNonCombat
            | OblivionPackageType::CastMagic
    )
}

/// Selects a deterministic enabled `PGRD` wander destination in `grid` distinct from `from`.
fn pick_pgrd_wander_destination(grid: &PathGrid, from: [f32; 3], seed: u64) -> Option<[f32; 3]> {
    let enabled: Vec<[f32; 3]> = grid
        .points
        .iter()
        .filter(|p| p.enabled)
        .map(|p| p.pos)
        .collect();
    if enabled.len() < 2 {
        return None;
    }
    let start_idx = (seed as usize) % enabled.len();
    for offset in 0..enabled.len() {
        let cand = enabled[(start_idx + offset) % enabled.len()];
        let dx = cand[0] - from[0];
        let dy = cand[1] - from[1];
        let dz = cand[2] - from[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2.is_finite() && d2 > (WAYPOINT_ARRIVAL_RADIUS * 2.5).powi(2) {
            return Some(cand);
        }
    }
    None
}

/// Pure simulation tick driving all Oblivion AI subsystems on [`OblivionAiSystemState`].
pub fn step_oblivion_ai_state(state: &mut OblivionAiSystemState, dt: f32) {
    step_scripted_ai(state, dt, |_| (false, false));
}

/// Paused actors remain available as targets. Run overrides only the current step.
pub fn step_scripted_ai(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
) {
    step_scripted_ai_with_planner(state, dt, controls, |grids, cell_id, from, to| {
        (
            grids.get(&cell_id).and_then(|g| plan_pgrd_route(g, from, to)),
            "classic_pgrd",
        )
    });
}

/// Steps Oblivion Radiant AI using the active [`crate::nav::OblivionNavMode`] (`ClassicPgrd`,
/// `Hybrid`, or `RuntimeNavMesh`), sharing live physics & Runtime NavMesh cache with the host.
#[allow(clippy::too_many_arguments)]
pub fn step_scripted_ai_with_nav(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
    mode: crate::nav::OblivionNavMode,
    active_space: fnv_nav::Space,
    mut phys: Option<&mut nvf_play::phys::PhysState>,
    mut nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
) {
    step_scripted_ai_with_planner(state, dt, controls, |grids, cell_id, from, to| {
        let grid = grids.get(&cell_id);
        let (space, in_loaded_space) = match active_space {
            fnv_nav::Space::Interior(c) if c == cell_id => (active_space, true),
            fnv_nav::Space::World(_) => (active_space, true),
            _ => (fnv_nav::Space::Interior(cell_id), false),
        };
        plan_npc_route_with_mode(
            mode,
            grid,
            space,
            from,
            to,
            if in_loaded_space { phys.as_deref_mut() } else { None },
            if in_loaded_space { nav_cache.as_deref_mut() } else { None },
            exclude_refs,
        )
    });
}

fn step_scripted_ai_with_planner(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
    mut plan_route: impl FnMut(&BTreeMap<u32, PathGrid>, u32, [f32; 3], [f32; 3]) -> (Option<Vec<[f32; 3]>>, &'static str),
) {
    state.pending_dispositions.clear();
    state.pending_escort_transitions.clear();
    state.pending_completed_packages.clear();
    state.pending_guard_arrests.clear();
    state.pending_melee_attacks.clear();
    state.pending_package_activations.clear();
    state.pending_door_transitions.clear();
    if let Some(day) = state.current_calendar_day {
        state.sync_calendar_day(day);
    }
    state.wander_tick_counter = state.wander_tick_counter.wrapping_add(1);

    let mut actor_lookup: BTreeMap<FormId, (u32, [f32; 3])> = state
        .npcs
        .iter()
        .map(|(&id, npc)| (id, (npc.cell_id, npc.pos)))
        .collect();
    // Always include PLAYER_REF (0x14) so player-escort & follow packages transition cleanly across load doors.
    actor_lookup.insert(FormId::PLAYER_REF, (state.player_cell_id, state.player_pos));

    for (&id, npc) in state.npcs.iter_mut() {
        let (off, run) = controls(id);
        if off || npc.is_dead {
            npc.combat_target_player = false;
            continue;
        }
        let _ = tick_essential_recovery(npc, dt);
        if dt.is_finite() && dt > 0.0 {
            if npc.guard_arrest_cooldown > 0.0 {
                npc.guard_arrest_cooldown = (npc.guard_arrest_cooldown - dt).max(0.0);
            }
            if npc.combat_attack_cooldown > 0.0 {
                npc.combat_attack_cooldown = (npc.combat_attack_cooldown - dt).max(0.0);
            }
            if npc.combat_repath_cooldown > 0.0 {
                npc.combat_repath_cooldown = (npc.combat_repath_cooldown - dt).max(0.0);
            }
        }

        // Evaluate combat disposition FIRST so hostile detection and dynamic pursuit
        // break off passive patrol/wander schedules immediately.
        let disp = evaluate_npc_combat_disposition(
            npc,
            &state.player_factions,
            &state.faction_reactions,
            state.player_bounty,
        );
        npc.current_disposition = disp;
        state.pending_dispositions.insert(id, disp);

        let same_cell_as_player = npc.cell_id == state.player_cell_id;
        let pdx = state.player_pos[0] - npc.pos[0];
        let pdy = state.player_pos[1] - npc.pos[1];
        let pdz = state.player_pos[2] - npc.pos[2];
        let p_horiz = pdx.hypot(pdy);
        let p_dist_sq = pdx * pdx + pdy * pdy + pdz * pdz;

        // Hostile combat detection, dynamic pursuit, and melee swing emission.
        if disp == OblivionCombatDisposition::Hostile
            && !push_bricks(npc)
            && same_cell_as_player
            && npc.unconscious_timer <= 0.0
            && p_dist_sq.is_finite()
        {
            let detect_range = if npc.provoked || npc.combat_target_player {
                HOSTILE_PROVOKED_RANGE
            } else if state.player_sneaking {
                HOSTILE_SNEAK_DETECT_RANGE
            } else {
                HOSTILE_DETECT_RANGE
            };
            if p_dist_sq <= detect_range * detect_range {
                npc.combat_target_player = true;
                if p_horiz <= HOSTILE_MELEE_STRIKE_RANGE && pdz.abs() <= 112.0 {
                    npc.path_waypoints.clear();
                    npc.waypoint_idx = 0;
                    if npc.combat_attack_cooldown <= 0.0 {
                        state.pending_melee_attacks.push(OblivionNpcMeleeAttack {
                            attacker: id,
                            damage: npc.attack_damage.max(2.0),
                            is_creature: npc.is_creature,
                        });
                        npc.combat_attack_cooldown = HOSTILE_ATTACK_COOLDOWN_SECS;
                    }
                } else {
                    if npc.combat_repath_cooldown <= 0.0 || npc.path_waypoints.is_empty() {
                        let (route, src) = if p_horiz > 220.0 {
                            plan_route(&state.pathgrids, npc.cell_id, npc.pos, state.player_pos)
                        } else {
                            (None, npc.last_route_source)
                        };
                        npc.last_route_source = src;
                        let mut waypoints = route.unwrap_or_else(|| vec![state.player_pos]);
                        if waypoints
                            .last()
                            .is_some_and(|w| (w[0] - state.player_pos[0]).hypot(w[1] - state.player_pos[1]) > 72.0)
                        {
                            waypoints.push(state.player_pos);
                        }
                        npc.path_waypoints = waypoints;
                        npc.waypoint_idx = 0;
                        npc.combat_repath_cooldown = HOSTILE_REPATH_INTERVAL_SECS;
                    }
                    let combat_speed = (npc.move_speed * 1.55).max(185.0);
                    let _ = step_along_waypoints(
                        &mut npc.pos,
                        &npc.path_waypoints,
                        &mut npc.waypoint_idx,
                        combat_speed,
                        dt,
                        WAYPOINT_ARRIVAL_RADIUS * 0.75,
                    );
                }
                continue;
            }
        }
        npc.combat_target_player = false;

        // P1-A1: Only classified guards (`is_guard == true`) pursue and initiate bounty arrest
        // when the player carries an active bounty in the same cell; civilians never arrest.
        if npc.is_guard
            && state.player_bounty > 0
            && same_cell_as_player
            && npc.unconscious_timer <= 0.0
            && npc.guard_arrest_cooldown <= 0.0
        {
            if p_dist_sq.is_finite() && p_dist_sq <= GUARD_ARREST_TRIGGER_DISTANCE * GUARD_ARREST_TRIGGER_DISTANCE {
                state.pending_guard_arrests.push(id);
                npc.guard_arrest_cooldown = GUARD_ARREST_COOLDOWN_SECS;
            } else if p_dist_sq.is_finite()
                && p_dist_sq <= GUARD_ARREST_PURSUIT_DISTANCE * GUARD_ARREST_PURSUIT_DISTANCE
                && (npc.path_waypoints.is_empty() || npc.combat_repath_cooldown <= 0.0)
            {
                let (planned, src) =
                    plan_route(&state.pathgrids, npc.cell_id, npc.pos, state.player_pos);
                npc.last_route_source = src;
                let mut waypoints = planned.unwrap_or_else(|| vec![state.player_pos]);
                if waypoints
                    .last()
                    .is_some_and(|w| (w[0] - state.player_pos[0]).hypot(w[1] - state.player_pos[1]) > 96.0)
                {
                    waypoints.push(state.player_pos);
                }
                npc.path_waypoints = waypoints;
                npc.waypoint_idx = 0;
                npc.combat_repath_cooldown = 0.75;
            }
        }
        // Reconcile absent/completed authored packages without losing unloaded endpoints:
        // only fall back to local schedule selection when no authoritative package is active,
        // and only clear `escort_target` when a non-escort package actually replaces it (or
        // an authored package was explicitly removed via `apply_authoritative_game_sync`).
        let active_pkg = if npc.authoritative_package_id.is_some() && npc.current_package.is_some() {
            npc.current_package
        } else {
            let selected = update_npc_radiant_schedule(npc, &state.clock);
            if matches!(
                selected,
                Some(pkg)
                    if !matches!(
                        pkg,
                        OblivionPackageType::Escort
                            | OblivionPackageType::Follow
                            | OblivionPackageType::Accompany
                    )
            ) && npc.authoritative_package_id.is_none()
            {
                npc.escort_target = None;
                npc.last_escort_cell = None;
                npc.needs_door_follow = false;
            }
            selected
        };

        let escort_info = npc
            .escort_target
            .and_then(|target_id| actor_lookup.get(&target_id).copied());
        if let Some((target_cell, target_pos)) = escort_info {
            if let Some((from_cell, to_cell)) = update_escort_cross_door(npc, target_cell) {
                state.pending_escort_transitions.push((id, from_cell, to_cell));
                npc.cell_id = to_cell;
                npc.needs_door_follow = false;
                let (route, src) =
                    plan_route(&state.pathgrids, to_cell, npc.pos, target_pos);
                npc.last_route_source = src;
                if let Some(waypoints) = route {
                    npc.path_waypoints = waypoints;
                    npc.waypoint_idx = 0;
                } else {
                    npc.path_waypoints = vec![target_pos];
                    npc.waypoint_idx = 0;
                }
            } else if npc.unconscious_timer <= 0.0
                && target_cell == npc.cell_id
                && npc.path_waypoints.is_empty()
            {
                let dx = target_pos[0] - npc.pos[0];
                let dy = target_pos[1] - npc.pos[1];
                let dz = target_pos[2] - npc.pos[2];
                let dist_sq = dx * dx + dy * dy + dz * dz;
                if dist_sq.is_finite() && dist_sq > 160.0 * 160.0 {
                    let (planned, src) =
                        plan_route(&state.pathgrids, npc.cell_id, npc.pos, target_pos);
                    npc.last_route_source = src;
                    if let Some(waypoints) = planned {
                        npc.path_waypoints = waypoints;
                        npc.waypoint_idx = 0;
                    } else {
                        npc.path_waypoints = vec![target_pos];
                        npc.waypoint_idx = 0;
                    }
                }
            }
        }

        if npc.unconscious_timer <= 0.0 {
            if npc.waypoint_idx >= npc.path_waypoints.len() && !npc.path_waypoints.is_empty() {
                npc.path_waypoints.clear();
                npc.waypoint_idx = 0;
            }
            let mut arrived_now = false;
            // Route authored non-wander packages (`Eat`, `Travel`, `Escort`, `Follow`,
            // `UseItemAt`, `CastMagic`, etc.) toward their resolved `Game` destination
            // rather than a random wander waypoint.
            if npc.path_waypoints.is_empty()
                && active_pkg.is_some_and(package_wants_movement)
            {
                if active_pkg == Some(OblivionPackageType::FleeNonCombat) {
                    // FleeNonCombat: steer AWAY from `package_target_pos` (or player).
                    let threat = npc.package_target_pos.unwrap_or(state.player_pos);
                    let fx = npc.pos[0] - threat[0];
                    let fy = npc.pos[1] - threat[1];
                    let flen = fx.hypot(fy);
                    let (ux, uy) = if flen > 1e-3 { (fx / flen, fy / flen) } else { (1.0, 0.0) };
                    let dest = [npc.pos[0] + ux * 384.0, npc.pos[1] + uy * 384.0, npc.pos[2]];
                    let (planned, src) =
                        plan_route(&state.pathgrids, npc.cell_id, npc.pos, dest);
                    npc.last_route_source = src;
                    npc.path_waypoints = planned.unwrap_or_else(|| vec![dest]);
                    npc.waypoint_idx = 0;
                } else if active_pkg == Some(OblivionPackageType::Ambush) {
                    // Ambush: move to ambush hold spot (`package_target_pos`); once there, wait
                    // until the player or ambush target approaches within 320 units before completing.
                    if let Some(dest) = npc.package_target_pos {
                        let same_cell = npc.package_target_cell.is_none_or(|c| c == npc.cell_id);
                        if same_cell {
                            let horiz = (dest[0] - npc.pos[0]).hypot(dest[1] - npc.pos[1]);
                            let dz = (dest[2] - npc.pos[2]).abs();
                            if horiz > WAYPOINT_ARRIVAL_RADIUS || dz > 64.0 {
                                let (planned, src) =
                                    plan_route(&state.pathgrids, npc.cell_id, npc.pos, dest);
                                npc.last_route_source = src;
                                let mut waypoints = planned.unwrap_or_else(|| vec![dest]);
                                if waypoints
                                    .last()
                                    .is_some_and(|w| (w[0] - dest[0]).hypot(w[1] - dest[1]) > WAYPOINT_ARRIVAL_RADIUS)
                                {
                                    waypoints.push(dest);
                                }
                                npc.path_waypoints = waypoints;
                                npc.waypoint_idx = 0;
                            } else if same_cell_as_player && p_dist_sq.is_finite() && p_dist_sq <= 320.0 * 320.0 {
                                arrived_now = true;
                            }
                        }
                    } else if same_cell_as_player && p_dist_sq.is_finite() && p_dist_sq <= 320.0 * 320.0 {
                        arrived_now = true;
                    }
                } else if active_pkg != Some(OblivionPackageType::Wander) {
                    if let Some(dest) = npc.package_target_pos {
                        let same_cell = npc.package_target_cell.is_none_or(|c| c == npc.cell_id);
                        if same_cell {
                            let dx = dest[0] - npc.pos[0];
                            let dy = dest[1] - npc.pos[1];
                            let dz = dest[2] - npc.pos[2];
                            let dist_sq = dx * dx + dy * dy + dz * dz;
                            let horiz = dx.hypot(dy);
                            if dist_sq.is_finite()
                                && dist_sq > WAYPOINT_ARRIVAL_RADIUS.powi(2)
                                && !(horiz <= WAYPOINT_ARRIVAL_RADIUS && dz.abs() <= 64.0)
                            {
                                let (planned, src) =
                                    plan_route(&state.pathgrids, npc.cell_id, npc.pos, dest);
                                npc.last_route_source = src;
                                let mut waypoints = planned.unwrap_or_else(|| vec![dest]);
                                // Ensure the final authored target coordinate is reached even when
                                // the nearest PGRD node sits slightly short of the marker/switch.
                                if waypoints
                                    .last()
                                    .is_some_and(|w| (w[0] - dest[0]).hypot(w[1] - dest[1]) > WAYPOINT_ARRIVAL_RADIUS)
                                {
                                    waypoints.push(dest);
                                }
                                npc.path_waypoints = waypoints;
                                npc.waypoint_idx = 0;
                            } else if dist_sq.is_finite() {
                                arrived_now = true;
                            }
                        } else if let Some(door_pos) = npc.cross_cell_door_pos {
                            // Cross-cell travel: walk to the in-cell `XTEL` load door leading to
                            // `package_target_cell`, then transition cleanly across the door.
                            let horiz = (door_pos[0] - npc.pos[0]).hypot(door_pos[1] - npc.pos[1]);
                            let dz = (door_pos[2] - npc.pos[2]).abs();
                            if horiz <= WAYPOINT_ARRIVAL_RADIUS * 1.5 && dz <= 96.0 {
                                if let Some((dest_cell, dest_pos)) = npc.cross_cell_dest.take() {
                                    npc.cross_cell_door_pos = None;
                                    npc.cell_id = dest_cell;
                                    npc.pos = dest_pos;
                                    state.pending_door_transitions.push((id, dest_cell, dest_pos));
                                }
                            } else {
                                let (planned, src) =
                                    plan_route(&state.pathgrids, npc.cell_id, npc.pos, door_pos);
                                npc.last_route_source = src;
                                let mut waypoints = planned.unwrap_or_else(|| vec![door_pos]);
                                if waypoints
                                    .last()
                                    .is_some_and(|w| (w[0] - door_pos[0]).hypot(w[1] - door_pos[1]) > WAYPOINT_ARRIVAL_RADIUS)
                                {
                                    waypoints.push(door_pos);
                                }
                                npc.path_waypoints = waypoints;
                                npc.waypoint_idx = 0;
                            }
                        }
                    }
                } else if let Some(grid) = state.pathgrids.get(&npc.cell_id) {
                    let seed = state
                        .wander_tick_counter
                        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                        ^ u64::from(id.0);
                    if let Some(dest) = pick_pgrd_wander_destination(grid, npc.pos, seed) {
                        let (planned, src) =
                            plan_route(&state.pathgrids, npc.cell_id, npc.pos, dest);
                        npc.last_route_source = src;
                        if let Some(waypoints) = planned {
                            npc.path_waypoints = waypoints;
                            npc.waypoint_idx = 0;
                        }
                    }
                }
            }
            if npc.path_waypoints.len() > npc.waypoint_idx {
                let done = step_along_waypoints(
                    &mut npc.pos,
                    &npc.path_waypoints,
                    &mut npc.waypoint_idx,
                    if run { npc.move_speed * 2.0 } else { npc.move_speed },
                    dt,
                    WAYPOINT_ARRIVAL_RADIUS,
                );
                if done {
                    npc.path_waypoints.clear();
                    npc.waypoint_idx = 0;
                    arrived_now = true;
                }
            }
            let follow_done = active_pkg == Some(OblivionPackageType::Follow)
                && npc.package_target_cell == Some(npc.cell_id)
                && npc.follow_radius.zip(npc.package_target_pos).is_some_and(|(radius,pos)| {
                    bevy::math::Vec3::from(npc.pos).distance(pos.into()) <= radius.max(WAYPOINT_ARRIVAL_RADIUS)
                });
            if arrived_now || follow_done {
                if let Some(pkg_id) = npc.authoritative_package_id {
                    if (follow_done || active_pkg.is_some_and(package_has_done_state))
                        && npc.reported_goal_met_pkg != Some(pkg_id)
                    {
                        npc.reported_goal_met_pkg = Some(pkg_id);
                        if state.completed_daily_day.is_none() {
                            state.completed_daily_day = state.current_calendar_day;
                        }
                        if matches!(
                            active_pkg,
                            Some(OblivionPackageType::UseItemAt | OblivionPackageType::Find)
                        ) && pkg_id != FormId(0x4ea4c) { // Baurus speaks to Uriel on arrival instead.
                            if let Some(target_ref) = npc.package_target_ref {
                                state.pending_package_activations.push((id, target_ref));
                            }
                        }
                        state.pending_completed_packages.push((id, pkg_id));
                    }
                } else if let Some(entry) = npc
                    .packages
                    .iter()
                    .find(|p| Some(p.package_type) == active_pkg && p.once_per_day)
                {
                    if npc.completed_daily_packages.insert(entry.form_id) {
                        if state.completed_daily_day.is_none() {
                            state.completed_daily_day = state.current_calendar_day;
                        }
                        state.pending_completed_packages.push((id, entry.form_id));
                    }
                }
            }
        }
    }

    separate_overlapping_npcs(state, dt, |id| controls(id).0);
    state.pending_chatter = select_enabled_chatter(&mut state.npcs, dt, |id| !controls(id).0);
}

/// Minimum horizontal separation (game units) maintained between two living Oblivion NPCs
/// in the same cell so escorts and melee combatants (e.g. Glenroy, Baurus, Mythic Dawn
/// assassins in `MQ01`) never stack inside the exact same coordinate.
pub const NPC_MIN_SEPARATION: f32 = 46.0;

/// Non-combat gentle clearance (game units) for traveling authored-package NPCs so
/// narrow dungeon corridors and prison doorways never bounce NPCs off markers (B31).
pub const NPC_CORRIDOR_SEPARATION: f32 = 24.0;

/// Enforces smooth pairwise horizontal separation between living, unfrozen NPCs in the
/// same cell. Combatants maintain full [`NPC_MIN_SEPARATION`] (`46u`) so melee fights
/// (e.g. `MQ01` Mythic Dawn assassins & Blades) never stack, while standing/arrived
/// non-combat authored-package NPCs (e.g. Blades outside the prison cell door) are never
/// pushed off their markers or into doorway walls (B31).
pub fn separate_overlapping_npcs(
    state: &mut OblivionAiSystemState,
    dt: f32,
    mut is_frozen: impl FnMut(FormId) -> bool,
) {
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }
    struct Entry {
        id: FormId,
        cell: u32,
        pos: [f32; 3],
        in_combat: bool,
        authored: bool,
        near_goal_or_doorway: bool,
    }
    let active: Vec<Entry> = state
        .npcs
        .iter()
        .filter(|(&id, n)| !n.is_dead && n.unconscious_timer <= 0.0 && !is_frozen(id))
        .map(|(&id, n)| {
            let in_combat = n.combat_target_player
                || n.current_disposition == OblivionCombatDisposition::Hostile;
            let authored = n.authoritative_package_id.is_some();
            let doorway_pkg = matches!(
                n.authoritative_package_id,
                Some(FormId(0x32b16 | 0x4d84e | 0x2c2f0 | 0x4d84d | 0x32b17))
            );
            let near_goal = n.package_target_pos.is_some_and(|goal| {
                (goal[0] - n.pos[0]).hypot(goal[1] - n.pos[1]) <= 120.0
            }) || n.path_waypoints.is_empty();
            Entry {
                id,
                cell: n.cell_id,
                pos: n.pos,
                in_combat,
                authored,
                near_goal_or_doorway: !in_combat && authored && (doorway_pkg || near_goal),
            }
        })
        .collect();
    if active.len() < 2 {
        return;
    }
    let combat_max_step = (220.0 * dt).clamp(1.0, 24.0);
    let corridor_max_step = (60.0 * dt).clamp(0.5, 6.0);
    let mut deltas: BTreeMap<FormId, ([f32; 2], f32)> = BTreeMap::new();
    for i in 0..active.len() {
        let a = &active[i];
        for b in &active[i + 1..] {
            if a.cell != b.cell || (a.pos[2] - b.pos[2]).abs() > 72.0 {
                continue;
            }
            let combat_pair = a.in_combat || b.in_combat;
            let unauthored_pair = !a.authored && !b.authored;
            if !combat_pair && (a.near_goal_or_doorway || b.near_goal_or_doorway) {
                continue;
            }
            let (min_sep, max_step) = if combat_pair || unauthored_pair {
                (NPC_MIN_SEPARATION, combat_max_step)
            } else {
                (NPC_CORRIDOR_SEPARATION, corridor_max_step)
            };
            let dx = b.pos[0] - a.pos[0];
            let dy = b.pos[1] - a.pos[1];
            let dist = dx.hypot(dy);
            if !dist.is_finite() || dist >= min_sep {
                continue;
            }
            let (nx, ny) = if dist > 1e-3 {
                (dx / dist, dy / dist)
            } else {
                let angle = ((a.id.0 ^ b.id.0.rotate_left(7)) as f32 * 0.618_034)
                    % std::f32::consts::TAU;
                (angle.cos(), angle.sin())
            };
            let push = ((min_sep - dist) * 0.5).min(max_step);
            let da = deltas.entry(a.id).or_insert(([0.0; 2], max_step));
            da.0[0] -= nx * push;
            da.0[1] -= ny * push;
            da.1 = da.1.max(max_step);
            let db = deltas.entry(b.id).or_insert(([0.0; 2], max_step));
            db.0[0] += nx * push;
            db.0[1] += ny * push;
            db.1 = db.1.max(max_step);
        }
    }
    for (id, ([ox, oy], cap)) in deltas {
        if let Some(npc) = state.npcs.get_mut(&id) {
            let mag = ox.hypot(oy);
            if mag > 1e-4 && mag.is_finite() {
                let scale = (mag.min(cap)) / mag;
                npc.pos[0] += ox * scale;
                npc.pos[1] += oy * scale;
            }
        }
    }
}

/// Resolves all bound weapon and bound armor `FormId`s granted by an Oblivion NPC's
/// `SPLO` spells (e.g. Mythic Dawn `AbBoundArmorMaceMD`, `AbBoundArmorDaggerMD`,
/// `AbBoundDagger`) using `OblivionMagicData` without hardcoding any record IDs.
pub fn bound_combat_items_for_spells(
    spells: &[FormId],
    magic: &fnv_game::oblivion_magic::OblivionMagicData,
) -> Vec<FormId> {
    let mut items = Vec::new();
    for spell_id in spells {
        let Some(spell) = magic.spells.get(spell_id) else {
            continue;
        };
        for eff in &spell.effects {
            let Some(mgef_id) = magic.magic_effects_by_sig.get(&eff.effect_sig) else {
                continue;
            };
            let Some(mgef) = magic.magic_effects.get(mgef_id) else {
                continue;
            };
            let item = mgef.associated_item;
            if item.0 != 0 && magic.bound_items.contains_key(&item) && !items.contains(&item) {
                items.push(item);
            }
        }
    }
    items
}

/// Conjures and equips any bound weapons/armor from an Oblivion NPC's `SPLO` spells
/// when the NPC enters combat (so Mythic Dawn assassins wield their bound mace/dagger
/// and Mythic Dawn armor instead of fighting unarmed).
pub fn equip_npc_bound_combat_gear(
    actor: FormId,
    base_spells: &[FormId],
    extra_spells: &[FormId],
    magic: &fnv_game::oblivion_magic::OblivionMagicData,
    sim: &mut nvf_play::sim::SimState,
) -> usize {
    let mut all_spells = Vec::with_capacity(base_spells.len() + extra_spells.len());
    all_spells.extend_from_slice(base_spells);
    all_spells.extend_from_slice(extra_spells);
    let bound_items = bound_combat_items_for_spells(&all_spells, magic);
    if bound_items.is_empty() {
        return 0;
    }
    let equipped = sim.world.equipment(actor).unwrap_or_default();
    let mut newly_equipped = 0usize;
    for item in bound_items {
        if equipped.contains(&item) {
            continue;
        }
        let has_item = sim.world.item_count(actor, item).unwrap_or(0) > 0;
        if !has_item {
            let _ = sim.world.add_item(actor, item, 1);
        }
        if sim.world.equip(actor, item).is_ok() {
            newly_equipped += 1;
        }
    }
    newly_equipped
}

pub fn default_radiant_schedule(seed_id: u32) -> Vec<RadiantPackageEntry> {
    vec![
        RadiantPackageEntry {
            form_id: FormId(seed_id.wrapping_mul(2) | 1),
            package_type: OblivionPackageType::Wander,
            schedule: Schedule {
                month: -1,
                day_of_week: -1,
                date: 0,
                hour: 8,
                duration: 12,
            },
            priority: 5,
            must_complete: false,
            once_per_day: false,
            offers_services: true,
            conditions_pass: true,
        },
        RadiantPackageEntry {
            form_id: FormId(seed_id.wrapping_mul(2).wrapping_add(2)),
            package_type: OblivionPackageType::Sleep,
            schedule: Schedule {
                month: -1,
                day_of_week: -1,
                date: 0,
                hour: 20,
                duration: 12,
            },
            priority: 5,
            must_complete: false,
            once_per_day: false,
            offers_services: false,
            conditions_pass: true,
        },
    ]
}


#[cfg(test)]
mod tests {
    use super::*;
    use fnv_game::package::{Day, Schedule};
    use fnv_world::pathgrid::PathGridPoint;

    fn sample_pathgrid() -> PathGrid {
        PathGrid {
            form_id: 0x1001,
            cell: 0x2001,
            points: vec![
                PathGridPoint { pos: [0.0, 0.0, 0.0], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100.0, 0.0, 0.0], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100.0, 200.0, 0.0], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [200.0, 0.0, 0.0], connection_count: 2, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![1, 2], vec![0, 3], vec![0, 3], vec![1, 2]],
            inter_cell: Vec::new(),
            ref_links: vec![fnv_world::pathgrid::PathGridRefLink {
                reference: 0x5555,
                points: vec![1],
            }],
        }
    }

    #[test]
    fn pgrd_route_step_and_linked_toggle() {
        let mut grid = sample_pathgrid();
        let route = plan_pgrd_route(&grid, [0.0, 0.0, 0.0], [200.0, 0.0, 0.0]);
        assert_eq!(route, Some(vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [200.0, 0.0, 0.0]]));

        let waypoints = route.unwrap_or_default();
        let mut pos = [0.0, 0.0, 0.0];
        let mut idx = 0usize;
        assert!(!step_along_waypoints(&mut pos, &waypoints, &mut idx, 100.0, 0.5, 10.0));
        assert!(pos[0] > 40.0 && pos[0] < 60.0);
        assert!(step_along_waypoints(&mut pos, &waypoints, &mut idx, 200.0, 2.0, 10.0));
        assert_eq!(idx, waypoints.len());

        assert_eq!(toggle_linked_pathpoints(&mut grid, 0x5555, false), 1);
        let rerouted = plan_pgrd_route(&grid, [0.0, 0.0, 0.0], [200.0, 0.0, 0.0]);
        assert_eq!(
            rerouted,
            Some(vec![[0.0, 0.0, 0.0], [100.0, 200.0, 0.0], [200.0, 0.0, 0.0]])
        );
    }

    #[test]
    fn faction_and_aidt_hostility_without_keywords() {
        let f_npc = FormId(0x0100);
        let f_player = FormId(0x0200);
        let mut reactions = BTreeMap::new();
        reactions.insert((f_npc, f_player), -50);

        let mut npc = OblivionNpcAiState {
            form_id: FormId(0x0010),
            aggression: 35,
            confidence: 40,
            factions: vec![(f_npc, 0)],
            hp_ratio: 1.0,
            ..Default::default()
        };

        // Hostile purely through FACT reaction modifier + AIDT aggression (35 - (-50) = 85).
        assert_eq!(
            evaluate_npc_combat_disposition(&npc, &[(f_player, 0)], &reactions, 0),
            OblivionCombatDisposition::Hostile
        );

        // Low HP relative to confidence triggers flee.
        npc.hp_ratio = 0.2;
        assert_eq!(
            evaluate_npc_combat_disposition(&npc, &[(f_player, 0)], &reactions, 0),
            OblivionCombatDisposition::Flee
        );

        // Guard bounty threshold triggers hostility only at >= 500.
        let guard = OblivionNpcAiState {
            form_id: FormId(0x0011),
            is_guard: true,
            aggression: 5,
            confidence: 100,
            ..Default::default()
        };
        assert_eq!(
            evaluate_npc_combat_disposition(&guard, &[], &reactions, 499),
            OblivionCombatDisposition::Neutral
        );
        assert_eq!(
            evaluate_npc_combat_disposition(&guard, &[], &reactions, 500),
            OblivionCombatDisposition::Hostile
        );
    }

    #[test]
    fn shop_hours_and_radiant_schedule() {
        let hours = OblivionShopHours::default();
        assert!(!is_shop_open_at(Some(&hours), 7.99));
        assert!(is_shop_open_at(Some(&hours), 8.0));
        assert!(is_shop_open_at(Some(&hours), 14.5));
        assert!(is_shop_open_at(Some(&hours), 20.0));
        assert!(!is_shop_open_at(Some(&hours), 20.01));

        let overnight = OblivionShopHours { open_hour: 22.0, close_hour: 4.0 };
        assert!(overnight.is_open(23.5));
        assert!(overnight.is_open(2.0));
        assert!(!overnight.is_open(12.0));

        let mut npc = OblivionNpcAiState {
            packages: vec![
                RadiantPackageEntry {
                    form_id: FormId(1),
                    package_type: OblivionPackageType::Wander,
                    schedule: Schedule { month: -1, day_of_week: -1, date: 0, hour: 8, duration: 12 },
                    priority: 10,
                    must_complete: false,
                    once_per_day: false,
                    offers_services: true,
                    conditions_pass: true,
                },
                RadiantPackageEntry {
                    form_id: FormId(2),
                    package_type: OblivionPackageType::Sleep,
                    schedule: Schedule { month: -1, day_of_week: -1, date: 0, hour: 20, duration: 12 },
                    priority: 10,
                    must_complete: false,
                    once_per_day: false,
                    offers_services: false,
                    conditions_pass: true,
                },
            ],
            ..Default::default()
        };

        let noon = Clock { hour: 12.0, today: Day::default(), yesterday: Day::default() };
        assert_eq!(update_npc_radiant_schedule(&mut npc, &noon), Some(OblivionPackageType::Wander));
        assert!(can_offer_services_now(&npc, &noon, Some(&hours)));

        let midnight = Clock { hour: 23.0, today: Day::default(), yesterday: Day::default() };
        assert_eq!(update_npc_radiant_schedule(&mut npc, &midnight), Some(OblivionPackageType::Sleep));
        assert!(!can_offer_services_now(&npc, &midnight, Some(&hours)));
    }

    #[test]
    fn essential_recovery_and_chatter_cooldown() {
        let mut npc = OblivionNpcAiState {
            form_id: FormId(0x10),
            essential: true,
            hp_ratio: 0.0,
            ..Default::default()
        };
        assert!(knock_out_essential(&mut npc));
        assert_eq!(
            evaluate_npc_combat_disposition(&npc, &[], &BTreeMap::new(), 0),
            OblivionCombatDisposition::Unconscious
        );
        assert!(!tick_essential_recovery(&mut npc, 4.0));
        assert!(tick_essential_recovery(&mut npc, 6.5));
        assert!(npc.hp_ratio >= 0.5);

        let mut map = BTreeMap::new();
        map.insert(
            FormId(1),
            OblivionNpcAiState { form_id: FormId(1), cell_id: 10, pos: [0.0, 0.0, 0.0], ..Default::default() },
        );
        map.insert(
            FormId(2),
            OblivionNpcAiState { form_id: FormId(2), cell_id: 10, pos: [120.0, 0.0, 0.0], ..Default::default() },
        );
        let first = select_npc_chatter_pairs(&mut map, 0.016);
        assert_eq!(first.len(), 1);
        assert!(select_npc_chatter_pairs(&mut map, 1.0).is_empty());
        let after_cd = select_npc_chatter_pairs(&mut map, DEFAULT_CHATTER_COOLDOWN_SECS);
        assert_eq!(after_cd.len(), 1);
    }

    #[test]
    fn escort_cross_door_and_fnv_gate() {
        let mut npc = OblivionNpcAiState {
            form_id: FormId(7),
            escort_target: Some(FormId(9)),
            last_escort_cell: Some(100),
            ..Default::default()
        };
        assert_eq!(update_escort_cross_door(&mut npc, 100), None);
        assert_eq!(update_escort_cross_door(&mut npc, 200), Some((100, 200)));
        assert!(npc.needs_door_follow);

        // PLAYER_REF (0x14) must be in actor_lookup so player-escort door transitions fire!
        let mut sys = OblivionAiSystemState {
            player_cell_id: 100,
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        let mut grid200 = sample_pathgrid();
        grid200.cell = 200;
        sys.pathgrids.insert(200, grid200);
        sys.npcs.insert(
            FormId(0x23999),
            OblivionNpcAiState {
                form_id: FormId(0x23999),
                cell_id: 100,
                pos: [0.0, 0.0, 0.0],
                escort_target: Some(FormId::PLAYER_REF),
                last_escort_cell: Some(100),
                ..Default::default()
            },
        );
        sys.player_cell_id = 200;
        sys.player_pos = [200.0, 0.0, 0.0];
        step_oblivion_ai_state(&mut sys, 0.1);
        assert_eq!(sys.pending_escort_transitions, vec![(FormId(0x23999), 100, 200)]);
        let escort = sys.npcs.get(&FormId(0x23999)).unwrap();
        assert_eq!(escort.cell_id, 200);
        assert!(!escort.path_waypoints.is_empty());

        // Radiant AI Wander schedule plans a PGRD route automatically.
        let mut wander_sys = OblivionAiSystemState::default();
        wander_sys.clock.hour = 12.0;
        wander_sys.pathgrids.insert(0x2001, sample_pathgrid());
        wander_sys.npcs.insert(
            FormId(0x3001),
            OblivionNpcAiState {
                form_id: FormId(0x3001),
                cell_id: 0x2001,
                pos: [0.0, 0.0, 0.0],
                packages: default_radiant_schedule(0x3001),
                ..Default::default()
            },
        );
        step_oblivion_ai_state(&mut wander_sys, 0.25);
        let walker = wander_sys.npcs.get(&FormId(0x3001)).unwrap();
        assert_eq!(walker.current_package, Some(OblivionPackageType::Wander));
        assert!(walker.pos[0].abs() + walker.pos[1].abs() > 1.0);

        // FNV default must leave oblivion_game() false so Bevy Update system stays idle.
        assert!(!nvf_assets::data::oblivion_game());
    }

    #[test]
    fn p0_2_authored_pack_navigation_and_pending_output_consumption() {
        let mut sys = OblivionAiSystemState::default();
        sys.clock.hour = 12.0;
        sys.player_cell_id = 0x200;
        sys.player_pos = [320.0, 0.0, 0.0];
        sys.pathgrids.insert(0x200, sample_pathgrid());

        // Baurus starts with an authored Escort package targeting PLAYER_REF in cell 0x100,
        // NOT the synthetic Wander+Sleep schedule.
        let baurus = FormId(0x0002_3999);
        let mut npc = OblivionNpcAiState {
            form_id: baurus,
            cell_id: 0x100,
            pos: [0.0, 0.0, 0.0],
            is_guard: true,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x000A_0001)),
            map_package_type(fnv_game::package::PackageType::Escort),
            Some(FormId::PLAYER_REF),
            Some(0x100),
            Some([200.0, 0.0, 0.0]),
            None,
        );
        npc.last_escort_cell = Some(0x100);
        sys.npcs.insert(baurus, npc);

        // Travel NPC with authored destination must steer toward destination even without Wander.
        let traveler = FormId(0x000A_0002);
        let mut t_npc = OblivionNpcAiState {
            form_id: traveler,
            cell_id: 0x200,
            pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut t_npc,
            Some(FormId(0x000A_0003)),
            map_package_type(fnv_game::package::PackageType::Travel),
            None,
            Some(0x200),
            Some([200.0, 0.0, 0.0]),
            None,
        );
        sys.npcs.insert(traveler, t_npc);

        // Step 1: Escort crosses 0x100 -> 0x200; guard bounty triggers Hostile disposition.
        sys.player_bounty = GUARD_BOUNTY_HOSTILE_THRESHOLD;
        step_oblivion_ai_state(&mut sys, 0.25);

        assert_eq!(sys.pending_escort_transitions, vec![(baurus, 0x100, 0x200)]);
        assert_eq!(sys.pending_dispositions.get(&baurus), Some(&OblivionCombatDisposition::Hostile));
        assert_eq!(sys.npcs[&traveler].current_package, Some(OblivionPackageType::Travel));
        assert!(sys.npcs[&traveler].pos[0] > 1.0, "authored Travel must move toward destination");

        // Consume pending outputs and confirm queues are drained and NPC state updated.
        let consumed = consume_pending_ai_outputs(&mut sys);
        assert_eq!(consumed.escort_transitions, vec![(baurus, 0x100, 0x200)]);
        assert_eq!(consumed.dispositions.get(&baurus), Some(&OblivionCombatDisposition::Hostile));
        assert!(sys.pending_escort_transitions.is_empty());
        assert!(sys.pending_dispositions.is_empty());
        assert!(sys.pending_chatter.is_empty());
        assert_eq!(sys.npcs[&baurus].current_disposition, OblivionCombatDisposition::Hostile);
        assert_eq!(sys.npcs[&baurus].current_package, Some(OblivionPackageType::Escort));

        // Verify all required package types map cleanly.
        for ty in [
            fnv_game::package::PackageType::Eat,
            fnv_game::package::PackageType::Travel,
            fnv_game::package::PackageType::Escort,
            fnv_game::package::PackageType::Follow,
            fnv_game::package::PackageType::UseItemAt,
            fnv_game::package::PackageType::CastMagic,
        ] {
            assert!(map_package_type(ty).is_some(), "expected mapping for {ty:?}");
        }
    }
}

#[cfg(test)]
#[test]
fn script_pause_and_run_restore_package_speed() {
    let mut state = OblivionAiSystemState::default();
    let id = FormId(42);
    state.npcs.insert(
        id,
        OblivionNpcAiState {
            essential: true,
            unconscious_timer: 2.0,
            move_speed: 125.0,
            ..Default::default()
        },
    );
    step_scripted_ai(&mut state, 0.5, |_| (true, true));
    assert_eq!(state.npcs[&id].unconscious_timer, 2.0);
    step_scripted_ai(&mut state, 0.5, |_| (false, true));
    assert_eq!(state.npcs[&id].move_speed, 125.0);
    assert!(state.npcs[&id].unconscious_timer < 2.0);
    if let Some(npc) = state.npcs.get_mut(&id) {
        npc.unconscious_timer = 0.0;
        npc.authoritative_package_id = Some(FormId(123));
        npc.current_package = Some(OblivionPackageType::Wander);
        npc.path_waypoints.push([1000., 0., 0.]);
    }
    step_scripted_ai(&mut state, 0.5, |_| (false, true));
    assert_eq!(state.npcs[&id].pos[0], 125.);
    step_scripted_ai(&mut state, 0.5, |_| (false, false));
    assert_eq!(state.npcs[&id].pos[0], 187.5);
}

#[cfg(test)]
#[test]
fn tes4_resident_sigs_and_external_pose_sync() {
    assert!(is_tes4_resident_sig(b"ACHR"));
    assert!(is_tes4_resident_sig(b"ACRE"));
    assert!(!is_tes4_resident_sig(b"REFR"));

    let mut npc = OblivionNpcAiState {
        form_id: FormId(0x0001_FC43), // Valen Dreth
        cell_id: 0x0002_1F25,
        pos: [100.0, 200.0, 0.0],
        path_waypoints: vec![[150.0, 200.0, 0.0]],
        waypoint_idx: 0,
        ..Default::default()
    };
    // Small drift during normal PGRD walk does not wipe waypoints.
    assert!(!sync_external_pose(&mut npc, 0x0002_1F25, [112.0, 200.0, 0.0]));
    assert_eq!(npc.pos, [100.0, 200.0, 0.0]);
    assert_eq!(npc.path_waypoints.len(), 1);

    // Script MoveTo teleport adopts new pose and clears stale waypoints.
    assert!(sync_external_pose(&mut npc, 0x0002_1F25, [600.0, 200.0, 0.0]));
    assert_eq!(npc.pos, [600.0, 200.0, 0.0]);
    assert!(npc.path_waypoints.is_empty());

    // Cell change adopts new cell + pose.
    assert!(sync_external_pose(&mut npc, 0x0002_C108, [605.0, 200.0, 0.0]));
    assert_eq!(npc.cell_id, 0x0002_C108);
    assert_eq!(npc.pos, [605.0, 200.0, 0.0]);
}

#[cfg(test)]
#[test]
fn guard_vs_civilian_arrest_and_authored_profile_sync() {
    let mut state = OblivionAiSystemState::default();
    state.player_cell_id = 0x2001;
    state.player_pos = [100.0, 100.0, 0.0];
    state.player_bounty = 40;

    let guard_id = FormId(0x0001_1001);
    let civilian_id = FormId(0x0001_1002);
    let imperial_legion = FormId(0x0000_0034);
    let extra_fac = FormId(0x0000_0099);

    let mut guard = OblivionNpcAiState {
        form_id: guard_id,
        cell_id: 0x2001,
        pos: [160.0, 100.0, 0.0],
        ..Default::default()
    };
    let mut dyn_fac = BTreeMap::new();
    dyn_fac.insert(extra_fac, 1i8);
    sync_actor_authored_ai_profile(
        &mut guard,
        true,
        &[(imperial_legion, 2)],
        Some(&dyn_fac),
        (Some(15), Some(100), Some(60), Some(100)),
        false,
    );
    assert!(guard.is_guard);
    assert_eq!(guard.aggression, 15);
    assert_eq!(guard.confidence, 100);
    assert_eq!(guard.responsibility, 100);
    assert!(guard.factions.contains(&(imperial_legion, 2)));
    assert!(guard.factions.contains(&(extra_fac, 1)));

    // Magic combat override preserves modified aggression/confidence on initial load.
    let mut frenzied = OblivionNpcAiState {
        form_id: civilian_id,
        cell_id: 0x2001,
        pos: [140.0, 100.0, 0.0],
        aggression: 95,
        ..Default::default()
    };
    sync_actor_authored_ai_profile(
        &mut frenzied,
        false,
        &[],
        None,
        (Some(5), Some(50), Some(50), Some(50)),
        true,
    );
    assert!(!frenzied.is_guard);
    assert_eq!(frenzied.aggression, 95, "magic override must be preserved");

    state.npcs.insert(guard_id, guard);
    state.npcs.insert(civilian_id, frenzied);

    step_oblivion_ai_state(&mut state, 0.25);
    let out = consume_pending_ai_outputs(&mut state);
    assert_eq!(
        out.guard_arrests,
        vec![guard_id],
        "only classified guards initiate arrest for witnessed bounty"
    );
}

#[cfg(test)]
#[test]
fn daily_package_calendar_day_identity_and_rollover() {
    let mut state = OblivionAiSystemState::default();
    let npc_id = FormId(0x0002_2001);
    let daily_pkg = FormId(0x0002_2010);

    let mut npc = OblivionNpcAiState {
        form_id: npc_id,
        cell_id: 0x2001,
        pos: [0.0, 0.0, 0.0],
        packages: vec![RadiantPackageEntry {
            form_id: daily_pkg,
            package_type: OblivionPackageType::Travel,
            schedule: fnv_game::package::Schedule {
                month: -1,
                day_of_week: -1,
                date: 0,
                hour: 8,
                duration: 12,
            },
            priority: 10,
            must_complete: false,
            once_per_day: true,
            offers_services: false,
            conditions_pass: true,
        }],
        ..Default::default()
    };
    npc.completed_daily_packages.insert(daily_pkg);
    state.npcs.insert(npc_id, npc);
    state.clock.hour = 10.0;

    // 1. Legacy restore (completed_daily_day == None) adopts day 10 without wiping completions.
    assert!(!state.sync_calendar_day(10));
    assert_eq!(state.completed_daily_day, Some(10));
    assert!(state.npcs[&npc_id].completed_daily_packages.contains(&daily_pkg));

    // 2. Same-day tick/cold reload keeps once-per-day package rejected.
    step_oblivion_ai_state(&mut state, 0.1);
    assert_eq!(state.npcs[&npc_id].current_package, None);

    // 3. Midnight / Wait rollover to day 11 resets completions BEFORE schedule selection.
    state.current_calendar_day = Some(11);
    step_oblivion_ai_state(&mut state, 0.1);
    assert_eq!(state.completed_daily_day, Some(11));
    assert!(state.npcs[&npc_id].completed_daily_packages.is_empty());
    assert_eq!(
        state.npcs[&npc_id].current_package,
        Some(OblivionPackageType::Travel)
    );

    // 4. Multi-day fast travel jump (day 11 -> day 15) also resets completions.
    state.npcs.get_mut(&npc_id).unwrap().completed_daily_packages.insert(daily_pkg);
    assert!(state.sync_calendar_day(15));
    assert!(state.npcs[&npc_id].completed_daily_packages.is_empty());
}

#[test]
fn hostile_enemy_detects_pursues_and_emits_melee_attack() {
    let mut state = OblivionAiSystemState::default();
    let cell = 0x0001_FBB9;
    let bandit = FormId(0x0003_AA01);
    state.player_cell_id = cell;
    state.player_pos = [300.0, 0.0, 0.0];
    state.npcs.insert(
        bandit,
        OblivionNpcAiState {
            form_id: bandit,
            cell_id: cell,
            pos: [0.0, 0.0, 0.0],
            aggression: 90,
            confidence: 100,
            attack_damage: 14.0,
            ..Default::default()
        },
    );

    // Enemy starts 300u away: detects player and runs toward them instead of wandering.
    step_oblivion_ai_state(&mut state, 0.5);
    assert!(state.npcs[&bandit].combat_target_player);
    assert!(state.npcs[&bandit].pos[0] > 50.0, "hostile enemy should pursue player");
    assert!(state.pending_melee_attacks.is_empty(), "too far to swing on first step");

    // Advance until enemy closes into melee strike range (<= 128u) and swings.
    let mut swung = false;
    for _ in 0..8 {
        step_oblivion_ai_state(&mut state, 0.35);
        let out = consume_pending_ai_outputs(&mut state);
        if let Some(atk) = out.melee_attacks.first() {
            assert_eq!(atk.attacker, bandit);
            assert_eq!(atk.damage, 14.0);
            swung = true;
            break;
        }
    }
    assert!(swung, "hostile enemy must emit a melee attack once inside strike range");
}

#[test]
fn use_item_at_package_emits_target_activation_and_stair_z_arrival() {
    let mut state = OblivionAiSystemState::default();
    let cell = 0x0001_FBB9;
    let renote = FormId(0x0003_2A15);
    let pkg = FormId(0x0004_E90C);
    let switch_ref = FormId(0x0004_E90D);
    state.player_cell_id = cell;
    let mut npc = OblivionNpcAiState {
        form_id: renote,
        cell_id: cell,
        pos: [760.0, 128.0, -76.0], // 44u vertical stair offset from switch at z=-32
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(pkg),
        Some(OblivionPackageType::UseItemAt),
        Some(switch_ref),
        Some(cell),
        Some([800.0, 128.0, -32.0]),
        None,
    );
    state.npcs.insert(renote, npc);

    step_oblivion_ai_state(&mut state, 0.5);
    let out = consume_pending_ai_outputs(&mut state);
    assert_eq!(out.package_activations, vec![(renote, switch_ref)]);
    assert_eq!(out.completed_packages, vec![(renote, pkg)]);
}

#[test]
fn continuous_packages_do_not_complete_and_flee_ambush_door_work() {
    assert!(!package_has_done_state(OblivionPackageType::Follow));
    assert!(!package_has_done_state(OblivionPackageType::Accompany));
    assert!(!package_has_done_state(OblivionPackageType::Sleep));
    assert!(!package_has_done_state(OblivionPackageType::Eat));
    assert!(!package_has_done_state(OblivionPackageType::Wander));
    assert!(package_has_done_state(OblivionPackageType::Travel));
    assert!(package_has_done_state(OblivionPackageType::Escort));
    assert!(package_has_done_state(OblivionPackageType::Ambush));
    assert!(package_has_done_state(OblivionPackageType::FleeNonCombat));

    // Smooth yaw interpolation never snaps more than 9 rad/s * dt.
    let h = step_heading(0.0, true, std::f32::consts::PI * 0.9, 0.05);
    assert!(h > 0.0 && h <= 0.46, "expected bounded turn step, got {h}");

    // FleeNonCombat moves away from threat rather than toward it.
    let mut state = OblivionAiSystemState::default();
    let cell = 0x1001;
    let runner = FormId(0x2001);
    let mut npc = OblivionNpcAiState {
        form_id: runner,
        cell_id: cell,
        pos: [100.0, 0.0, 0.0],
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(FormId(0x3001)),
        Some(OblivionPackageType::FleeNonCombat),
        None,
        Some(cell),
        Some([0.0, 0.0, 0.0]),
        None,
    );
    state.npcs.insert(runner, npc);
    step_oblivion_ai_state(&mut state, 0.5);
    assert!(state.npcs[&runner].pos[0] > 120.0, "FleeNonCombat must move away from threat");

    // Cross-cell travel walks to the XTEL load door and emits a door transition.
    let mut state2 = OblivionAiSystemState::default();
    let traveler = FormId(0x2002);
    let mut npc2 = OblivionNpcAiState {
        form_id: traveler,
        cell_id: 0x1001,
        pos: [10.0, 0.0, 0.0],
        cross_cell_door_pos: Some([20.0, 0.0, 0.0]),
        cross_cell_dest: Some((0x1002, [500.0, 500.0, 0.0])),
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc2,
        Some(FormId(0x3002)),
        Some(OblivionPackageType::Travel),
        None,
        Some(0x1002),
        Some([800.0, 500.0, 0.0]),
        None,
    );
    state2.npcs.insert(traveler, npc2);
    step_oblivion_ai_state(&mut state2, 0.5);
    let out2 = consume_pending_ai_outputs(&mut state2);
    assert_eq!(out2.door_transitions, vec![(traveler, 0x1002, [500.0, 500.0, 0.0])]);
}


// Oblivion.esm CharacterGen stage 10 runs EVP on the three leaders. Baurus
// has his own later travel condition. Recheck on transitions, including a
// restored save, without restarting a package on every simulation step.
pub fn sync_prison_packages(game: &mut fnv_game::Game<'_>, state: &mut OblivionAiSystemState) {
    let stage = game.quests.get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN).map(|q| q.stage());
    if state.prison_stage != stage {
        state.prison_stage = stage;
        // [observed: Oblivion.esm CGAssassinsAmbushA1..4] Reconsider the
        // waiting package when the linked ambushers are enabled. The first
        // arrival starts stage 23 while the other three may still be travelling.
        if matches!(stage, Some(22 | 23)) {
            for id in [0x14a30, 0x14a2c, 0x178c3, 0x178c4].map(FormId) {
                if game.present(id)
                    && !game.is_dead(id)
                    && !game.ai_off(id)
                    && game.combat_target_of(id).is_none()
                {
                    game.evaluate_package(id);
                }
            }
        }
        if stage == Some(26) && game.present(FormId(0x32a17)) && !game.is_dead(FormId(0x32a17)) && !game.ai_off(FormId(0x32a17)) {
            game.evaluate_package(FormId(0x32a17));
        }
        if let Some(stage @ 10..=19) = stage {
            for id in [0x32a15, 0x32a16, 0x32a17, 0x32a18] {
                let actor = FormId(id);
                if game.present(actor) && !game.ai_off(actor) && !game.is_dead(actor) {
                    let package = game.evaluate_package(actor);
                    bevy::log::info!("CharacterGen {stage} actor {actor:?} selected {package:?}");
                }
            }
        }
    }
    // B31: At CharacterGen stage 14, Glenroy (`0x32a16`, package `CGGlenroyToMarkerB`
    // `0x32b16`) unlocks and opens `CGPlayerCellDoor` (`0x1fc44`) BEFORE crossing into
    // the player's cell so live door collision never traps the Blades outside the cell.
    if let Some(st @ 14..=18) = stage {
        const CELL_DOOR: FormId = FormId(0x1fc44);
        const GLENROY: FormId = FormId(0x32a16);
        let door_open = game.world.peek(CELL_DOOR).is_some_and(|r| r.open);
        if !door_open {
            let door_pos = game
                .world
                .placed
                .get(CELL_DOOR)
                .map_or([352.0, -64.0, 32.0], |p| p.pos);
            let glenroy_pos = state
                .npcs
                .get(&GLENROY)
                .map(|n| n.pos)
                .or_else(|| game.world.peek(GLENROY).map(|r| r.pos));
            let near_door = glenroy_pos.is_some_and(|p| {
                (p[0] - door_pos[0]).hypot(p[1] - door_pos[1]) <= 260.0
            });
            let glenroy_entering = game
                .extra
                .get(&GLENROY)
                .and_then(|e| e.current_package)
                == Some(FormId(0x32b16));
            if st >= 15 || (glenroy_entering && near_door) {
                let _ = game.world.unlock(CELL_DOOR);
                if let Err(err) = game.set_ref_open(CELL_DOOR, true) {
                    bevy::log::warn!("CGPlayerCellDoor unlock/open failed: {err}");
                } else {
                    bevy::log::info!(
                        "CharacterGen {st}: Glenroy unlocked and opened CGPlayerCellDoor (0x0001FC44)"
                    );
                }
            }
        }
    }
    // Re-check the crumble rats even when `prison_stage` is unchanged: live play
    // can enable `CGRatA1`/`CGRatA2` after the frame `CharacterGen` entered stage
    // 29 (or after jumping straight to stage 30+), so skipping them once would
    // leave `0003E31C` permanently blocking `MQ01`.
    if should_recheck_crumble_rats(game) {
        for rat in [FormId(0x37e41), FormId(0x37e42)] {
            if game.present(rat)
                && !game.is_dead(rat)
                && !game.ai_off(rat)
                && game.extra.get(&rat).and_then(|e| e.current_package) != Some(PUSH_BRICKS)
            {
                game.evaluate_package(rat);
            }
        }
    }
}

fn should_recheck_crumble_rats(game: &fnv_game::Game<'_>) -> bool {
    game.quests
        .get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN)
        .is_some_and(|q| q.stages_done.contains(&29) || q.stage() >= 29)
        && !collapsed(game, CRUMBLE_WALL, None)
}

#[cfg(test)]
#[test]
fn prison_marker_travel_moves_the_emperor_and_blades_downstairs() {
    let mut state = OblivionAiSystemState::default();
    let cell = 0x1fbb9;
    state.player_cell_id = cell;
    for (actor, package) in [(0x32a18, 0x32ae8), (0x32a15, 0x32ae9), (0x32a16, 0x32aea), (0x32a17, 0x32aeb)] {
        let mut npc = OblivionNpcAiState {
            form_id: FormId(actor), cell_id: cell, pos: [-500., 1100., 480.], ..Default::default()
        };
        apply_authoritative_game_sync(&mut npc, Some(FormId(package)), Some(OblivionPackageType::Travel),
            None, Some(cell), Some([0., 400., 0.]), None);
        state.npcs.insert(npc.form_id, npc);
    }
    for _ in 0..60 {
        step_oblivion_ai_state(&mut state, 1.0 / 60.0);
    }
    for npc in state.npcs.values() {
        assert!(npc.pos[1] < 1100. && npc.pos[2] < 480., "{:?}", npc.pos);
    }
}


// Oblivion.esm CGPrisonSecretWallSwitchSCRIPT requests Forward on this
// ACTI. CharacterGen 19 is the timer's completion, including on restored saves.
// Other activators (including the switch itself) retain their collision.
const PRISON_WALL: FormId = FormId(0x1fc41);
const CRUMBLE_WALL: FormId = FormId(0x3e31c);
const PUSH_BRICKS: FormId = FormId(0x7303d);

// Oblivion.esm CGCrumbleWall01SCRIPT plays Unequip on the masonry,
// Forward on the dust, and marks the wall destroyed. A generic Forward on
// a lever, dust cloud, trap or reversible door must not erase its physics.
pub(crate) fn collapsed(game: &fnv_game::Game<'_>, id: FormId, group: Option<&str>) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    let destroyed = game.extra.get(&id).is_some_and(|e| e.destroyed);
    if id == CRUMBLE_WALL {
        // Oblivion.esm CGCrumbleWall01SCRIPT sets MQ01 stage 24 when it crumbles
        // the wall; keep releasing collision on that stage even if the animation
        // request has expired or a cell reload cleared transient state.
        let mq01_crumbled = game
            .quests
            .get(&fnv_game::oblivion_chargen::QUEST_MQ01)
            .is_some_and(|q| q.stages_done.contains(&24));
        return destroyed
            || mq01_crumbled
            || group.is_some_and(|g| g.eq_ignore_ascii_case("Unequip"));
    }
    destroyed && group.is_some_and(|g| g.eq_ignore_ascii_case("Forward"))
}

fn release_collapsed(
    game: &fnv_game::Game<'_>,
    world: &mut fnv_phys::PhysWorld,
    id: FormId,
) -> bool {
    !world.ref_bodies(id.0).is_empty()
        && collapsed(game, id, game.anims.asked(id).map(|(_, name)| name))
        && world.remove_ref(id.0)
}

fn push_bricks(npc: &OblivionNpcAiState) -> bool {
    npc.authoritative_package_id == Some(PUSH_BRICKS)
        && npc.package_target_ref == Some(CRUMBLE_WALL)
        && npc.reported_goal_met_pkg != Some(PUSH_BRICKS)
}

fn wall_open(group: Option<&str>, stage: i32) -> bool {
    group.map_or(stage >= 19, |name| name.eq_ignore_ascii_case("Forward"))
}

pub(crate) fn sync_prison_wall(
    poses: Option<bevy::prelude::Res<nvf_play::phys::ObjectPoses>>,
    script: Option<bevy::prelude::Res<nvf_play::script::ScriptState>>,
    phys: Option<bevy::prelude::ResMut<nvf_play::phys::PhysState>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    mut nav_cache: Option<bevy::prelude::ResMut<crate::navmesh::OblivionRuntimeNavCache>>,
) {
    let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) else {
        return;
    };
    let Some(mut phys) = phys else { return };
    if !rt.game.is_oblivion() {
        return;
    }
    let game = &rt.game;
    let mut collision_changed = false;
    // The destroyed flag survives a save even if no animation is queued.
    if phys.ref_cell.contains_key(&CRUMBLE_WALL.0)
        && release_collapsed(game, &mut phys.world, CRUMBLE_WALL)
    {
        phys.animated.remove(&CRUMBLE_WALL.0);
        collision_changed = true;
        bevy::log::info!("CharacterGen crumble wall collision released");
    }
    // Prefer the clip actually playing over a queued PlayGroup. Retain
    // script state for streamed references without a drawn rig.
    let drawn = poses.as_deref().map(|p| &p.playing);
    let groups = drawn.into_iter().flatten().map(|(&id, (name, _))| (FormId(id), name.as_str()))
        .chain(game.anims.asked_all().iter()
            .filter(|(id, _)| !drawn.is_some_and(|p| p.contains_key(&id.0)))
            .map(|(&id, (_, name))| (id, name.as_str())));
    for (id, group) in groups {
        if id != PRISON_WALL && id != CRUMBLE_WALL && phys.ref_cell.contains_key(&id.0)
            && super::pilot::animated_object(game, id)
        {
            if let Some(open) = super::pilot::passage_open(group) {
                if phys.world.set_ref_solid(id.0, !open, false) > 0 {
                    collision_changed = true;
                    bevy::log::info!("animated passage {id:?} collision changed (open={open})");
                }
                continue;
            }
        }
        if id == CRUMBLE_WALL || !collapsed(game, id, Some(group)) || !phys.has_collision(id.0) {
            continue;
        }
        if let Some(base) = game
            .world
            .placed
            .get(id)
            .and_then(|r| game.world.forms.get(r.base))
        {
            if base.sig == *b"ACTI"
                && base
                    .edid
                    .as_deref()
                    .is_some_and(|e| e.to_ascii_lowercase().contains("wall"))
                && release_collapsed(game, &mut phys.world, id)
            {
                phys.animated.remove(&id.0);
                collision_changed = true;
            }
        }
    }
    if phys.ref_cell.contains_key(&PRISON_WALL.0) {
        let stage = rt
            .game
            .quests
            .get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN)
            .map_or(0, |q| q.stage());
        let group = rt.game.anims.asked(PRISON_WALL).map(|(_, name)| name);
        if wall_open(group, stage)
            && phys.has_collision(PRISON_WALL.0)
            && release_wall(&mut phys.world, group, stage)
        {
            phys.animated.remove(&PRISON_WALL.0);
            collision_changed = true;
            bevy::log::info!("CharacterGen {stage} prison wall collision released ({group:?})");
        }
    }
    if collision_changed {
        let space = location.as_deref().map(|loc| {
            loc.interior
                .map_or(fnv_nav::Space::World(loc.world), fnv_nav::Space::Interior)
        });
        if let Some(cache) = nav_cache.as_deref_mut() {
            if let Some(s) = space {
                cache.invalidate_space(s);
            } else {
                cache.clear();
            }
        }
        if let Some(s) = space {
            crate::navmesh::invalidate_shared_space(s);
        } else {
            crate::navmesh::clear_shared_nav_cache();
        }
    }
}

#[cfg(test)]
#[test]
fn secret_wall_only_clears_after_switch_or_restored_open_stage() {
    assert!(!wall_open(None, 18));
    assert!(wall_open(Some("forward"), 18));
    assert!(wall_open(None, 19));
    assert!(!wall_open(Some("Backward"), 19));
}


pub fn activate_package(
    game: &mut fnv_game::Game<'_>,
    actor: FormId,
    target: FormId,
) -> Result<serde_json::Value, String> {
    let result = game.activate(actor, target, fnv_game::game::ActMode::Hand)?;
    if target == CRUMBLE_WALL
        && collapsed(game, target, None)
        && game.anims.asked(target) == Some((18, "AimUp"))
    {
        // Oblivion.esm CGCrumbleWall01SCRIPT + IDCrumbleWall01.NIF:
        // group 18 is Unequip here, not the shared table's AimUp.
        for req in &mut game.anims.requests {
            if req.on == target && req.group == 18 {
                req.name = Some("Unequip".into());
            }
        }
        let already = game.anims.reshow.contains(&target);
        game.anims.show_asked(target, 18, "Unequip".into());
        if !already {
            game.anims.reshow.retain(|&id| id != target);
        }
    }
    Ok(result)
}

#[cfg(test)]
pub(crate) fn check_crumble_collision(game: &fnv_game::Game<'_>) {
    let Some(path) = std::env::var_os("NVF_TEST_CRUMBLE_NIF") else {
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.windows(7).any(|w| w == b"Unequip"));
    let schema = fnv_nif::Schema::load_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).unwrap();
    let decoded = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &decoded);
    let mut world = fnv_phys::PhysWorld::new(Default::default());
    let pose = fnv_phys::RefPose {
        form_id: CRUMBLE_WALL.0,
        position: [0.; 3],
        rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.,
    };
    world.add_ref(&pose, &objects);
    assert!(!world.ref_bodies(CRUMBLE_WALL.0).is_empty());
    assert!(collapsed(game, CRUMBLE_WALL, None));
    assert!(release_collapsed(game, &mut world, CRUMBLE_WALL));
    assert!(!release_collapsed(game, &mut world, CRUMBLE_WALL));
    assert!(world.ref_bodies(CRUMBLE_WALL.0).is_empty());
}

fn release_wall(world: &mut fnv_phys::PhysWorld, group: Option<&str>, stage: i32) -> bool {
    wall_open(group, stage) && world.remove_ref(PRISON_WALL.0)
}

#[cfg(test)]
#[test]
fn prison_wall_nif_loses_its_real_collision_bodies_on_forward() {
    check_wall_collision(Some("Forward"));
}

#[cfg(test)]
#[test]
fn secret_wall_solid_again_after_reverse_animation() {
    let bytes = if let Some(path) = std::env::var_os("NVF_TEST_SECRET_WALL_NIF") {
        std::fs::read(path).unwrap()
    } else if let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") {
        use std::path::Path;
        nvf_assets::data::set_oblivion_game(true);
        let assets = nvf_assets::data::GameData::open_for_plugins(
            &Path::new(&root).join("Data"), &["Oblivion.esm"],
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
        ).unwrap();
        // [observed: Oblivion.esm ACTI 00028BD7 MODL]
        assets.read(r"meshes\Architecture\Castle\kvatch\KvatchCastlePortcullis02.NIF").unwrap()
    } else {
        return;
    };
    let schema = fnv_nif::Schema::load_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).unwrap();
    let decoded = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &decoded);
    let mut world = fnv_phys::PhysWorld::new(Default::default());
    let pose = fnv_phys::RefPose {
        form_id: 0x9382d,
        position: [0.; 3],
        rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.,
    };
    world.add_ref(&pose, &objects);
    let toggle = |world: &mut fnv_phys::PhysWorld, group: &str| {
        world.set_ref_solid(
            pose.form_id,
            !super::pilot::passage_open(group).unwrap(),
            false,
        )
    };
    let changed = toggle(&mut world, "Forward");
    assert!(changed > 0);
    assert_eq!(toggle(&mut world, "Forward"), 0);
    assert_eq!(toggle(&mut world, "Backward"), changed);
    assert_eq!(toggle(&mut world, "Unequip"), changed);
    assert_eq!(toggle(&mut world, "Close"), changed);
}

#[cfg(test)]
fn check_wall_collision(group: Option<&str>) {
    let Some(path) = std::env::var_os("NVF_TEST_PRISON_WALL_NIF") else { return };
    let bytes = std::fs::read(path).unwrap();
    let schema = fnv_nif::Schema::load_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif")).unwrap();
    let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).unwrap();
    let decoded = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &decoded);
    let mut world = fnv_phys::PhysWorld::new(Default::default());
    let pose = fnv_phys::RefPose {
        form_id: PRISON_WALL.0, position: [0.; 3],
        rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.], scale: 1.,
    };
    world.add_ref(&pose, &objects);
    assert!(!release_wall(&mut world, None, 18));
    assert!(!world.ref_bodies(PRISON_WALL.0).is_empty());
    assert!(release_wall(&mut world, group, 18));
    assert!(world.ref_bodies(PRISON_WALL.0).is_empty());
}

#[cfg(test)]
#[test]
fn crumble_wall_clears_on_mq01_stage_24_and_rat_steering_is_not_deflected() {
    let lo = fnv_esm::LoadOrder::new(&[]).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = fnv_esm::schema::Schema::load_dir(root.join("oblivion")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let forms = fnv_sim::FormStore::default();
    let refs = fnv_sim::RefTable::default();
    let mut data = fnv_game::data::GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::load(&functions).unwrap(),
        &json,
        &refs,
    );
    data.header_format = fnv_esm::raw::HeaderFormat::Tes4;
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    assert!(game.is_oblivion());
    assert!(!collapsed(&game, CRUMBLE_WALL, None));
    assert!(!should_recheck_crumble_rats(&game));

    // CharacterGen 29 enables crumble-rat rechecks even if prison_stage is already 29+.
    game.quests
        .entry(fnv_game::oblivion_chargen::QUEST_CHARACTERGEN)
        .or_default()
        .stages_done
        .insert(29);
    assert!(should_recheck_crumble_rats(&game));

    // Hybrid/RuntimeNavMesh steering must not deflect CGRatA1 away from CRUMBLE_WALL.
    let mut rat = OblivionNpcAiState {
        form_id: FormId(0x37e41),
        pos: [4.0, 3810.0, -711.0],
        authoritative_package_id: Some(PUSH_BRICKS),
        package_target_ref: Some(CRUMBLE_WALL),
        ..Default::default()
    };
    let mut phys = nvf_play::phys::PhysState::default();
    assert!(!apply_npc_live_steering(
        crate::nav::OblivionNavMode::Hybrid,
        &mut rat,
        [4.0, 3850.0, -711.0],
        &mut phys,
        &[],
    ));

    // Once MQ01 stage 24 is recorded (even without `destroyed` or queued `Unequip`),
    // CRUMBLE_WALL is collapsed, its Rapier body is released, and rat rechecks stop.
    game.quests
        .entry(fnv_game::oblivion_chargen::QUEST_MQ01)
        .or_default()
        .stages_done
        .insert(24);
    assert!(collapsed(&game, CRUMBLE_WALL, None));
    assert!(!should_recheck_crumble_rats(&game));
    let mut pw = fnv_phys::PhysWorld::new(Default::default());
    let pose = fnv_phys::RefPose {
        form_id: CRUMBLE_WALL.0,
        position: [0.; 3],
        rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.,
    };
    let wall_obj = fnv_collide::CollisionObject {
        node: None,
        node_block: 0,
        node_transform: fnv_collide::Iso::IDENTITY,
        body_transform: fnv_collide::Iso::IDENTITY,
        motion: fnv_collide::Motion::Static,
        layer: fnv_phys::layers::STATIC,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: std::sync::Arc::new(fnv_collide::Shape::Box { half_extents: [32.0, 16.0, 64.0] }),
        shell: 0.0,
        material: None,
        wind: false,
    };
    pw.add_ref(&pose, &[wall_obj]);
    assert!(!pw.ref_bodies(CRUMBLE_WALL.0).is_empty());
    assert!(release_collapsed(&game, &mut pw, CRUMBLE_WALL));
    assert!(pw.ref_bodies(CRUMBLE_WALL.0).is_empty());
}


#[cfg(test)]
#[test]
fn installed_prison_packages_select_real_marker_targets() {
    use fnv_esm::{LoadOrder, Plugin, Schema};
    use fnv_game::data::GameData;
    use fnv_game::game::{Game, GameConfig};
    use fnv_script::FunctionTable;
    use fnv_sim::{FormStore, RefTable, SimConfig, World};
    use std::path::Path;
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else { return };

    let esm = Path::new(&root).join("Data").join("Oblivion.esm");
    let plugins = [Plugin::open(&esm).expect("open Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("oblivion schema loads");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    assert!(data.is_oblivion());

    super::pilot::installed_portals(&lo, &schema, &forms, &refs);
    super::pilot::installed_routes(&data,&forms,&refs);
    let chargen_quest = FormId(0x0002_466E);
    let chargen_script = FormId(0x0002_480B);
    assert!(data.quests.contains_key(&chargen_quest), "CharacterGen quest present");
    assert!(data.scripts.contains_key(&chargen_script), "CharGenQuest script present");

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    let cell = refs.get(FormId(0x32a15)).unwrap().cell.unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);

    g.set_loaded([cell].into_iter().collect());
    g.start_chargen_quest(chargen_quest);
    g.start_quest(fnv_game::oblivion_chargen::QUEST_MQ01);
    g.cfg.frame_seconds = 0.1;
    g.cfg.package_interval = Some(1.);
    let mut state = OblivionAiSystemState::default();
    for _ in 0..300 {
        g.tick();
        if g.quest_state(chargen_quest).stage() == 6 { break; }
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 6);
    let marker = refs.get(FormId(0x4f702)).unwrap().pos;
    let retreat = refs.get(FormId(0x97a3b)).unwrap().pos;
    let feet = &mut g.world.get(FormId::PLAYER_REF).unwrap().pos;
    for _ in 0..30 {
        let [forward, right] = prison_input(6, *feet, 0., marker, retreat);
        feet[0] += right * 5.;
        feet[1] += forward * 5.;
    }
    assert!(prison_input(13, *feet, 0., marker, retreat)[1] > 0.);
    for _ in 0..600 {
        g.tick();
        sync_prison_packages(&mut g, &mut state);
        if g.quest_state(chargen_quest).stage() >= 10 { break; }
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 10);
    state.pathgrids = PathGrid::from_load_order(&lo);
    for (stage, id, expected) in [(10, 0x32a18, 0x32ae8), (10, 0x32a15, 0x32ae9), (10, 0x32a16, 0x32aea), (14, 0x32a17, 0x32aeb)] {
        if state.prison_stage != Some(stage) {
            if let Some(path) = std::env::var_os("NVF_TEST_ZONE") {
                let bytes = std::fs::read(path).unwrap();
                let schema = fnv_nif::Schema::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif")).unwrap();
                let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).unwrap();
                let decoded = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
                let (_, objects, problems) = fnv_collide::nif::collision_and_phantoms(&file, &decoded);
                let zone = FormId(0x97a3b);
                let placed = refs.get(zone).unwrap();
                let shapes = nvf_play::script_trigger::model_shapes(&objects, placed.pos, fnv_world::transform::ref_rotation(placed.rot), placed.scale.unwrap());
                assert!(problems.is_empty(), "{problems:?}");
                assert_eq!(objects[0].layer, fnv_phys::layers::TRIGGER);
                assert!(data.scripted_by_cell[&cell].contains(&zone));
                let shape = &shapes[0];
                assert!(g.set_stage(chargen_quest, 13));
                let feet = &mut g.world.get(FormId::PLAYER_REF).unwrap().pos;
                let inside = |feet| shape.touches(&nvf_play::script_events::Capsule { feet, radius: 16., height: 128.9 });
                assert!(!inside(*feet));
                for _ in 0..100 {
                    let goal = window_goal(shape, *feet);
                    let [forward, right] = prison_input(13, *feet, 0., marker, goal);
                    feet[0] += right * 5.;
                    feet[1] += forward * 5.;
                    if inside(*feet) { break; }
                }
                assert!(inside(*feet));
                g.trigger_frame(zone);
                g.ref_event(zone, fnv_game::game::event::ON_TRIGGER, Some(fnv_script::vm::Value::Ref(0x14)), Some(FormId::PLAYER_REF));
                assert_eq!(g.quest_state(chargen_quest).stage(),14);
            } else { assert!(g.set_stage(chargen_quest, stage)); }
            sync_prison_packages(&mut g, &mut state);
        }
        let actor = FormId(id);
        let package = g.extra.get(&actor).and_then(|e| e.current_package);
        assert_eq!(package, Some(FormId(expected)), "actor {id:x}, expected {:?}", g.package_def(&FormId(expected)));
        let def = g.package_def(&FormId(expected)).unwrap();
        let Some(fnv_game::package::LocationKind::NearReference(Some(marker))) = def.location.as_ref().map(|l| l.kind) else {
            panic!("missing marker {def:?}");
        };
        let start = refs.get(actor).unwrap();
        let dest = refs.get(marker).unwrap();
        assert_eq!(start.cell, dest.cell);
        let cell = start.cell.unwrap().0;
        state.player_cell_id = cell;
        let mut npc = OblivionNpcAiState { form_id: actor, cell_id: cell, pos: start.pos, ..Default::default() };
        apply_authoritative_game_sync(&mut npc, package, map_package_type(def.ty), Some(marker), Some(cell), Some(dest.pos), None);
        state.npcs.insert(actor, npc);
        for _ in 0..300 {
            step_oblivion_ai_state(&mut state, 1.0 / 60.0);
        }
        let pos = state.npcs[&actor].pos;
        assert!(pos[2] < start.pos[2] - 10., "{id:x} {:?} -> {pos:?}, target {:?}", start.pos, dest.pos);
    }

    // Feed actual package completion events to the installed actor scripts,
    // then the real Emperor dialogue result, without forcing stages 15..18.
    for (id, package, stage) in [(0x32a16, 0x32b16, 15), (0x32a18, 0x4d84e, 16)] {
        let actor = FormId(id);
        assert_eq!(g.extra[&actor].current_package, Some(FormId(package)));
        finish_tes4_package(&mut g, actor, FormId(package));
        assert_eq!(g.quest_state(chargen_quest).stage(), stage);
        sync_prison_packages(&mut g, &mut state);
    }
    for _ in 0..300 {
        g.tick();
        if g.quest_state(chargen_quest).stage() == 17 { break; }
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 17);
    sync_prison_packages(&mut g, &mut state);
    let emperor = FormId(0x32a18);
    let greet = g.extra[&emperor].current_package.unwrap();
    assert_eq!(greet, FormId(0x2c2f0));
    assert!(g.player.controls_disabled[0]);
    state.player_pos = g.world.get(FormId::PLAYER_REF).unwrap().pos;
    let def = g.package_def(&greet).unwrap();
    apply_authoritative_game_sync(state.npcs.get_mut(&emperor).unwrap(), Some(greet),
        map_package_type(def.ty), Some(FormId::PLAYER_REF), Some(cell.0), Some(state.player_pos), None);
    for _ in 0..600 {
        step_oblivion_ai_state(&mut state, 0.1);
        if consume_pending_ai_outputs(&mut state).completed_packages.contains(&(emperor, greet)) {
            finish_tes4_package(&mut g, emperor, greet);
            break;
        }
    }
    assert_eq!(g.dialogue_actor(), Some(emperor));
    for _ in 0..50 {
        if g.dialogue_actor().is_none() { break; }
        if !g.dialogue_choices().is_empty() {
            g.choose(0).unwrap();
        } else { g.skip_response(); }
        g.tick();
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 17);
    for _ in 0..300 {
        g.tick();
        if g.quest_state(chargen_quest).stage() >= 18 { break; }
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 18);
    sync_prison_packages(&mut g, &mut state);
    let renote = FormId(0x32a15);
    let switch = FormId(0x4e90d);
    assert_eq!(g.extra[&renote].current_package, Some(FormId(0x4d84d)));
    let pkg = FormId(0x4d84d);
    let npc = state.npcs.get_mut(&renote).unwrap();
    apply_authoritative_game_sync(npc, Some(pkg), map_package_type(g.package_def(&pkg).unwrap().ty),
        Some(switch), Some(cell.0), Some(refs.get(switch).unwrap().pos), None);
    let mut fired = false;
    for _ in 0..600 {
        step_oblivion_ai_state(&mut state, 0.1);
        if consume_pending_ai_outputs(&mut state).package_activations.contains(&(renote, switch)) {
            g.activate(renote, switch, fnv_game::game::ActMode::Hand).unwrap();
            fired = true;
            break;
        }
    }
    assert!(fired, "Renote did not reach the switch");
    check_wall_collision(g.anims.asked(PRISON_WALL).map(|(_, name)| name));
    for _ in 0..100 {
        g.tick();
        if g.quest_state(chargen_quest).stage() >= 19 { break; }
    }
    assert!(g.quest_state(chargen_quest).stage() >= 19);
    sync_prison_packages(&mut g, &mut state);
    let baurus = FormId(0x32a17);
    let follow = g.extra[&baurus].current_package.unwrap();
    assert_eq!(follow, FormId(0x32b17));
    let next = g.extra[&emperor].current_package.unwrap();
    let next_def = g.package_def(&next).unwrap();
    let lead = g.extra[&renote].current_package.unwrap();
    let lead_def = g.package_def(&lead).unwrap();
    let Some(fnv_game::package::LocationKind::NearReference(Some(dest))) =
        lead_def.location.as_ref().map(|l| l.kind) else { panic!("{lead_def:?}") };
    let pos = state.npcs[&emperor].pos;
    let leader_pos = state.npcs[&renote].pos;
    apply_authoritative_game_sync(state.npcs.get_mut(&emperor).unwrap(), Some(next),
        map_package_type(next_def.ty), Some(renote), Some(cell.0), Some(leader_pos), None);
    apply_authoritative_game_sync(state.npcs.get_mut(&renote).unwrap(), Some(lead),
        map_package_type(lead_def.ty), Some(dest), Some(cell.0), Some(refs.get(dest).unwrap().pos), None);
    apply_authoritative_game_sync(state.npcs.get_mut(&baurus).unwrap(), Some(follow),
        map_package_type(g.package_def(&follow).unwrap().ty), Some(emperor), Some(cell.0), Some(pos), None);
    for _ in 0..300 {
        step_oblivion_ai_state(&mut state, 0.1);
        for actor in [baurus, emperor] {
            g.world.get(actor).unwrap().pos = state.npcs[&actor].pos;
        }
        g.tick();
        if !g.player.controls_disabled[0] { break; }
    }
    assert!(!g.player.controls_disabled[0], "Baurus {:?}, Emperor {:?}, gate {}",
        state.npcs[&baurus].pos, state.npcs[&emperor].pos, g.world.get(FormId(0x1fc44)).unwrap().open);
    assert!(wall_open(g.anims.asked(PRISON_WALL).map(|(_, name)| name), 18));
}


// The first MQ01 walk targets IDCrumbleWall01 beyond a scripted barrier.
// Approach the gate for ValenDrethScript, then move away when Glenroy asks
// (CGTriggerZoneCellScript). Use ordinary pilot input. Never set a quest
// stage, complete a package, or report arrival on behalf of the pilot.
pub fn pilot_prison_approach(
    to: &str,
    script: &nvf_play::script::ScriptState,
    sim: &nvf_play::sim::SimState,
    player: &nvf_play::player::Player,
    intent: &mut nvf_play::player::MoveIntent,
) -> bool {
    let Some(rt) = script.rt.as_ref() else { return false };
    if !rt.game.is_oblivion() || !to.eq_ignore_ascii_case("0x0003E31C") {
        return false;
    }
    let Some(quest) = rt.game.quests.get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN) else { return false };
    let stage = quest.stage();
    let Some(marker) = sim.refs.get(FormId(0x4f702)) else { return false };
    if stage >= 19 || !quest.running || marker.cell.is_none()
        || sim.world.peek(FormId::PLAYER_REF).and_then(|r| r.cell) != marker.cell
        || wall_open(rt.game.anims.asked(PRISON_WALL).map(|(_, name)| name), stage)
    {
        return false;
    }
    let Some(trigger) = sim.refs.get(FormId(0x97a3b)) else { return false };
    let mut goal = trigger.pos;
    if stage == 13 {
        if let Some(shape) = rt.triggers.shapes_of(trigger.id).and_then(|s| s.first()) {
            goal = window_goal(shape, player.feet);
        }
    }
    let [forward, right] = prison_input(stage, player.feet, player.heading, marker.pos, goal);
    intent.forward = forward;
    intent.right = right;
    true
}

fn prison_input(stage: i32, feet: [f32; 3], heading: f32, marker: [f32; 3], retreat: [f32; 3]) -> [f32; 2] {
    // [design] Leave room inside the script's 610-unit radius, and stop
    // walking against the wall once inside the retreat trigger.
    let (goal, radius) = match stage {
        6 => (marker, 520.0),
        13 => (retreat, 8.0),
        _ => return [0.; 2],
    };
    let dx = goal[0] - feet[0];
    let dy = goal[1] - feet[1];
    if dx.hypot(dy) <= radius {
        return [0.; 2];
    }
    let bearing = dx.atan2(dy) - heading;
    [bearing.cos(), bearing.sin()]
}


// TrigZone02 is a long thin phantom. Project onto its long local X axis
// instead of steering diagonally into the furniture by its midpoint.
fn window_goal(zone: &nvf_play::script_events::TriggerShape, feet: [f32; 3]) -> [f32; 3] {
    use nvf_play::script_events::TriggerKind;
    let TriggerKind::Box { half_extents } = zone.kind else { return zone.pos };
    let axis = [zone.rot[0], zone.rot[3]];
    let along = (feet[0] - zone.pos[0]) * axis[0] + (feet[1] - zone.pos[1]) * axis[1];
    let limit = half_extents[0] * zone.scale * 0.8;
    let offset = along.clamp(-limit, limit);
    [zone.pos[0] + axis[0] * offset, zone.pos[1] + axis[1] * offset, zone.pos[2]]
}


// [documented: UESP CS Follow Package, Location] A follow with an explicit
// destination can finish there. The actor target is not the destination.
pub fn follow_radius(def: &fnv_game::package::PackageDef) -> Option<f32> {
    use fnv_game::package::{LocationKind, PackageType};
    let loc = def.location.as_ref()?;
    (def.ty == PackageType::Follow && matches!(loc.kind, LocationKind::NearReference(Some(_))))
        .then_some(loc.radius.max(0) as f32)
}

pub fn finish_tes4_package(game: &mut fnv_game::Game<'_>, actor: FormId, package: FormId) {
    if game.extra.get(&actor).and_then(|e| e.current_package) != Some(package) { return; }
    // Oblivion.esm CGEmperorGreetPlayerInCell targets the player at
    // CharacterGen 17. Its type (9) maps to Ambush in the shared scheduler,
    // where arrival alone never opens the authored GREETING.
    if package == FormId(0x2c2f0) && actor == FormId(0x32a18)
        && game.quest_state(fnv_game::oblivion_chargen::QUEST_CHARACTERGEN).stage() == 17
        && game.dialogue_actor().is_none()
    {
        if let Err(err) = game.force_greet(actor, None) {
            bevy::log::warn!("CGEmperorGreetPlayerInCell: {err}");
        }
    }
    // CGGlenroyToMarkerB crosses the cell door. The TES4 path follower
    // moves through the gate without opening it, but BaurusScript checks
    // GetOpenState before closing it and releasing the player's controls.
    if package == FormId(0x32b16) && actor == FormId(0x32a16) {
        if let Err(err) = game.set_ref_open(FormId(0x1fc44), true) {
            bevy::log::warn!("CGPlayerCellDoor: {err}");
        }
    }
    if actor == FormId(0x32a17) && package == FormId(0x4ea4c)
        && game.quests.get(&fnv_game::oblivion_chargen::QUEST_CHARACTERGEN).is_some_and(|q| q.stage() == 26) {
        // CGBaurusToEmperor: let the installed GOODBYE conditions select the
        // NPC conversation and run its result, not a forced quest stage.
        let line = game.say_package_line(actor, FormId(0x32a18), FormId(0xd4));
        bevy::log::info!("CGBaurusToEmperor package line {line:?}");
    }
    game.package_goal_met(actor);
    // The shared scheduler treats Follow as continuous, so dispatch the
    // authored OnPackageDone exactly once for a destination-bound follow.
    if game.package_def(&package).and_then(follow_radius).is_some() {
        if let Some(extra) = game.extra.get_mut(&actor) {
            if extra.package_goal_met { return; }
            extra.package_goal_met = true;
            extra.package_goal_met_at = Some(game.time);
        }
        game.package_event(actor, package, 1);
    }
}
