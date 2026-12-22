//! Native Oblivion world Bevy host adapter (`nvforever` scene/model/actor bridge).
//!
//! Pure world state, asset catalogs, formulas, and unit tests live in `nvf_oblivion::world`.

use crate::limbs::ActorRig;
use crate::locomotion::Locomotion;
use crate::oblivion_ai::OblivionAiSystemState;
use crate::sky::SkyState;
use crate::water::{is_oblivion_lava, DistantWater};
use crate::world::WorldData;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use fnv_game::oblivion_living_world::{
    acrobatics_jump_fatigue_cost, apply_skill_use_event, can_mount_while_encumbered,
    can_open_shadowmere_storage, compute_oblivion_movement_speed, compute_stealth_detection,
    decode_leveled_list_with_plugin_index, evaluate_mastery_perks, fall_damage,
    horse_effective_speed, pickpocket_effective_chance, record_oblivion_skill_xp_on_game,
    resolve_leveled_list, steal_horse_bounty, stealth_alert_tier,
    try_dismount_horse, try_mount_horse, use_varla_stone, use_welkynd_stone,
    dispatch_chapel_altar_activation, tick_oblivion_vitals_guarded,
    AyleidTrapState, AyleidWellOutcome, DoomstoneOutcome, FloraNode, HorseState, NirnrootTracker,
    OblivionMovementInputs, RunestoneOutcome, SkillUseEvent, SneakAttackKind,
    StealthEyeInputs, StealthStatus, DEFAULT_HOURS_TO_RESPAWN_CELL,
    FORM_HORSE_SHADOWMERE, FORM_NIRNROOT_INGREDIENT, FORM_NIRNROOT_PLANT,
    FORM_NIRNROOT_PLANT_SMALL, FORM_VARLA_STONE, FORM_WELKYND_STONE,
};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionCharacterState, OblivionSkill};
use fnv_game::oblivion_systems::HorseDef;
use fnv_sim::FormId;
use nvf_assets::model::ModelCtx;
use nvf_play::activate::{HudMessage, OblivionActivateEvent, OblivionActivateKind};
use nvf_play::drowning::PlayerBreath;
use nvf_oblivion::oblivion_magic::OblivionMagicRuntime;
use nvf_play::phys::PhysState;
use nvf_play::player::{MoveIntent, Player};
use nvf_play::script::ScriptState;
use nvf_play::sfx::{LoopSound, PlaySoundPath, ScriptSounds};
use nvf_play::sim::SimState;
use nvf_play::wait::OpenWait;
use nvf_play::{space, Location, OpenContainer, RefChanged};

pub use nvf_oblivion::world::*;

/// Bevy plugin registering Oblivion world-environment resources and live update systems.
pub struct OblivionWorldPlugin;

/// JSON wire format for `oblivion_world_v1` save hook (zero Bevy `Entity` IDs).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct SavedOblivionWorldCaches {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mounted_horse_ref: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    horse_state: Option<HorseState>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    shadowmere_storage: std::collections::BTreeMap<FormId, u32>,
    #[serde(default)]
    respawn_tracker: fnv_game::oblivion_living_world::CellRespawnTracker,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_cell_id: Option<u32>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    flora_nodes: std::collections::BTreeMap<FormId, FloraNode>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    harvested_refs: std::collections::BTreeSet<u32>,
    #[serde(default)]
    nirnroot: NirnrootTracker,
    #[serde(default)]
    ayleid_wells: fnv_game::oblivion_living_world::AyleidWellTracker,
    #[serde(default)]
    doomstones: fnv_game::oblivion_living_world::DoomstoneTracker,
    #[serde(default)]
    runestones: fnv_game::oblivion_living_world::RunestoneTracker,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    traps: std::collections::BTreeMap<FormId, AyleidTrapState>,
    #[serde(default)]
    well_rng_counter: u64,
    #[serde(default)]
    sneaking: bool,
    #[serde(default)]
    detection_level: f32,
    #[serde(default)]
    pickpocket_cooldowns: fnv_game::oblivion_living_world::PickpocketCooldownTracker,
    #[serde(default = "default_torch_burn_secs")]
    torch_remaining_burn_secs: f32,
    #[serde(default)]
    torch_submerged_extinguished: bool,
    #[serde(default)]
    torch_active_instance_id: u32,
    #[serde(default)]
    torch_remaining_by_instance: std::collections::BTreeMap<u32, f32>,
}

const fn default_torch_burn_secs() -> f32 {
    DEFAULT_TORCH_BURN_SECS
}

impl From<OblivionWorldCacheSnapshot> for SavedOblivionWorldCaches {
    fn from(s: OblivionWorldCacheSnapshot) -> Self {
        Self {
            mounted_horse_ref: s.mounted_horse_ref,
            horse_state: s.horse_state,
            shadowmere_storage: s.shadowmere_storage,
            respawn_tracker: s.respawn_tracker,
            active_cell_id: s.active_cell_id,
            flora_nodes: s.flora_nodes,
            harvested_refs: s.harvested_refs,
            nirnroot: s.nirnroot,
            ayleid_wells: s.ayleid_wells,
            doomstones: s.doomstones,
            runestones: s.runestones,
            traps: s.traps,
            well_rng_counter: s.well_rng_counter,
            sneaking: s.sneaking,
            detection_level: s.detection_level,
            pickpocket_cooldowns: s.pickpocket_cooldowns,
            torch_remaining_burn_secs: s.torch_remaining_burn_secs,
            torch_submerged_extinguished: s.torch_submerged_extinguished,
            torch_active_instance_id: s.torch_active_instance_id,
            torch_remaining_by_instance: s.torch_remaining_by_instance,
        }
    }
}

impl From<SavedOblivionWorldCaches> for OblivionWorldCacheSnapshot {
    fn from(s: SavedOblivionWorldCaches) -> Self {
        Self {
            mounted_horse_ref: s.mounted_horse_ref,
            horse_state: s.horse_state,
            shadowmere_storage: s.shadowmere_storage,
            respawn_tracker: s.respawn_tracker,
            active_cell_id: s.active_cell_id,
            flora_nodes: s.flora_nodes,
            harvested_refs: s.harvested_refs,
            nirnroot: s.nirnroot,
            ayleid_wells: s.ayleid_wells,
            doomstones: s.doomstones,
            runestones: s.runestones,
            traps: s.traps,
            well_rng_counter: s.well_rng_counter,
            sneaking: s.sneaking,
            detection_level: s.detection_level,
            pickpocket_cooldowns: s.pickpocket_cooldowns,
            torch_remaining_burn_secs: s.torch_remaining_burn_secs,
            torch_submerged_extinguished: s.torch_submerged_extinguished,
            torch_active_instance_id: s.torch_active_instance_id,
            torch_remaining_by_instance: s.torch_remaining_by_instance,
        }
    }
}

/// Save hook persisting live Oblivion world caches (horse, respawn timers,
/// flora/harvested refs, traps, Nirnroot/wells/doomstones/runestones, stealth, torch burn).
/// Strictly gated on `oblivion_game()` and never serializes Bevy `Entity` IDs.
pub const SAVE_HOOK: nvf_play::save::SaveHook = nvf_play::save::SaveHook {
    key: "oblivion_world_v1",
    save: save_oblivion_world_hook,
    load: load_oblivion_world_hook,
    remap: Some(remap_oblivion_world_hook),
};

fn remap_form_str(v: &mut serde_json::Value, r: &fnv_save::PluginRemap) -> bool {
    if let Some(s) = v.as_str() {
        if let Ok(fid) = s.parse::<FormId>() {
            if let Some(mapped) = r.map(fid.0) {
                *v = serde_json::Value::from(FormId(mapped).to_string());
                return true;
            }
            return false;
        }
    }
    true
}

fn remap_form_map_keys(obj: &mut serde_json::Map<String, serde_json::Value>, r: &fnv_save::PluginRemap) {
    let entries = std::mem::take(obj);
    for (k, val) in entries {
        if let Ok(fid) = k.parse::<FormId>() {
            if let Some(mapped) = r.map(fid.0) {
                obj.insert(FormId(mapped).to_string(), val);
            }
        } else {
            obj.insert(k, val);
        }
    }
}

fn remap_form_array(arr: &mut Vec<serde_json::Value>, r: &fnv_save::PluginRemap) {
    arr.retain_mut(|item| remap_form_str(item, r));
}

fn remap_oblivion_world_hook(v: &mut serde_json::Value, r: &fnv_save::PluginRemap) {
    let Some(root) = v.as_object_mut() else {
        return;
    };
    if let Some(u) = root.get("mounted_horse_ref").and_then(serde_json::Value::as_u64) {
        match r.map(u as u32) {
            Some(m) => {
                root.insert("mounted_horse_ref".to_string(), serde_json::Value::from(m));
            }
            None => {
                root.remove("mounted_horse_ref");
                root.remove("horse_state");
            }
        }
    }
    if let Some(hs) = root.get_mut("horse_state").and_then(serde_json::Value::as_object_mut) {
        if let Some(fid_v) = hs.get_mut("form_id") {
            let _ = remap_form_str(fid_v, r);
        }
    }
    if let Some(u) = root.get("active_cell_id").and_then(serde_json::Value::as_u64) {
        match r.map(u as u32) {
            Some(m) => {
                root.insert("active_cell_id".to_string(), serde_json::Value::from(m));
            }
            None => {
                root.remove("active_cell_id");
            }
        }
    }
    if let Some(m) = root.get_mut("shadowmere_storage").and_then(serde_json::Value::as_object_mut) {
        remap_form_map_keys(m, r);
    }
    if let Some(rt) = root.get_mut("respawn_tracker").and_then(serde_json::Value::as_object_mut) {
        for key in ["last_visited_hour", "last_departed_hour"] {
            if let Some(m) = rt.get_mut(key).and_then(serde_json::Value::as_object_mut) {
                remap_form_map_keys(m, r);
            }
        }
        if let Some(arr) = rt.get_mut("cleared_cells").and_then(serde_json::Value::as_array_mut) {
            remap_form_array(arr, r);
        }
    }
    if let Some(fnodes) = root.get_mut("flora_nodes").and_then(serde_json::Value::as_object_mut) {
        remap_form_map_keys(fnodes, r);
        for val in fnodes.values_mut() {
            if let Some(node) = val.as_object_mut() {
                if let Some(fid_v) = node.get_mut("form_id") {
                    let _ = remap_form_str(fid_v, r);
                }
                if let Some(ing_v) = node.get_mut("ingredient") {
                    let _ = remap_form_str(ing_v, r);
                }
            }
        }
    }
    if let Some(arr) = root.get_mut("harvested_refs").and_then(serde_json::Value::as_array_mut) {
        *arr = arr
            .iter()
            .filter_map(|x| x.as_u64().and_then(|n| r.map(n as u32)).map(serde_json::Value::from))
            .collect();
    }
    if let Some(nirn) = root.get_mut("nirnroot").and_then(serde_json::Value::as_object_mut) {
        if let Some(arr) = nirn.get_mut("collected").and_then(serde_json::Value::as_array_mut) {
            remap_form_array(arr, r);
        }
    }
    if let Some(wells) = root.get_mut("ayleid_wells").and_then(serde_json::Value::as_object_mut) {
        if let Some(m) = wells.get_mut("last_used_day").and_then(serde_json::Value::as_object_mut) {
            remap_form_map_keys(m, r);
        }
    }
    if let Some(m) = root.get_mut("traps").and_then(serde_json::Value::as_object_mut) {
        remap_form_map_keys(m, r);
    }
    if let Some(pp) = root.get_mut("pickpocket_cooldowns").and_then(serde_json::Value::as_object_mut) {
        if let Some(m) = pp.get_mut("caught_on_day").and_then(serde_json::Value::as_object_mut) {
            remap_form_map_keys(m, r);
        }
    }
}

fn save_oblivion_world_hook(world: &World) -> Option<serde_json::Value> {
    if !nvf_assets::data::oblivion_game() {
        return None;
    }
    let horse = world.get_resource::<OblivionHorseMountState>()?;
    let leveled = world.get_resource::<OblivionLeveledWorldState>()?;
    let interactables = world.get_resource::<OblivionInteractablesState>()?;
    let stealth = world.get_resource::<OblivionStealthState>()?;
    let mut snap = snapshot_oblivion_world_caches(horse, leveled, interactables, stealth);
    if let Some(torch) = world.get_resource::<OblivionTorchState>() {
        snapshot_torch_into(&mut snap, torch);
    }
    let wire = SavedOblivionWorldCaches::from(snap);
    serde_json::to_value(wire).ok()
}

fn load_oblivion_world_hook(world: &mut World, value: &serde_json::Value) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let Ok(wire) = serde_json::from_value::<SavedOblivionWorldCaches>(value.clone()) else {
        return;
    };
    let snap = OblivionWorldCacheSnapshot::from(wire);
    let mut horse = world.get_resource::<OblivionHorseMountState>().cloned().unwrap_or_default();
    let mut leveled = world.get_resource::<OblivionLeveledWorldState>().cloned().unwrap_or_default();
    let mut interactables = world.get_resource::<OblivionInteractablesState>().cloned().unwrap_or_default();
    let mut stealth = world.get_resource::<OblivionStealthState>().cloned().unwrap_or_default();
    hydrate_oblivion_world_caches(&snap, &mut horse, &mut leveled, &mut interactables, &mut stealth);
    if let Some(mut r) = world.get_resource_mut::<OblivionTorchState>() {
        hydrate_torch_from(&snap, &mut r);
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionHorseMountState>() {
        *r = horse;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionLeveledWorldState>() {
        *r = leveled;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionInteractablesState>() {
        *r = interactables;
    }
    if let Some(mut r) = world.get_resource_mut::<OblivionStealthState>() {
        *r = stealth;
    }
}

impl Plugin for OblivionWorldPlugin {
    fn finish(&self, app: &mut App) {
        // The standalone host installs the combat and magic render plugins too.
        // Their readers/writers need empty queues even with no gameplay producers.
        // Check after all plugins build, since PlayPlugin is registered later.
        if !nvf_assets::data::oblivion_game() || app.world().contains_resource::<State<nvf_play::PlayState>>() {
            return;
        }
        use nvf_oblivion::oblivion_combat::{
            OblivionAnimRequest, OblivionArrowImpact, OblivionArrowSpawnRequest,
            OblivionCombatSfxRequest, OblivionShieldSparkRequest,
        };
        use nvf_oblivion::oblivion_magic::{
            OblivionBoundEquipRequest, OblivionBoundExpireRequest, OblivionEfshVisualRequest,
            OblivionMagicImpactEvent, OblivionMagicProjectileSpawn, OblivionMagicSfxRequest,
            OblivionSpellCastRequest, OblivionSummonDespawnRequest, OblivionSummonSpawnRequest,
        };
        app.add_message::<PlaySoundPath>()
            .add_message::<nvf_play::combat::ActorStrike>()
            .add_message::<OblivionAnimRequest>()
            .add_message::<OblivionArrowImpact>()
            .add_message::<OblivionArrowSpawnRequest>()
            .add_message::<OblivionCombatSfxRequest>()
            .add_message::<OblivionShieldSparkRequest>()
            .add_message::<OblivionBoundEquipRequest>()
            .add_message::<OblivionBoundExpireRequest>()
            .add_message::<OblivionEfshVisualRequest>()
            .add_message::<OblivionMagicImpactEvent>()
            .add_message::<OblivionMagicProjectileSpawn>()
            .add_message::<OblivionMagicSfxRequest>()
            .add_message::<OblivionSpellCastRequest>()
            .add_message::<OblivionSummonDespawnRequest>()
            .add_message::<OblivionSummonSpawnRequest>();
    }

    fn build(&self, app: &mut App) {
        nvf_play::save::add_save_hook(app, SAVE_HOOK);
        app.init_resource::<OblivionTorchState>()
            .init_resource::<OblivionWaterEnvState>()
            .init_resource::<OblivionWeatherState>()
            .init_resource::<OblivionHorseMountState>()
            .init_resource::<OblivionLeveledWorldState>()
            .init_resource::<OblivionStealthState>()
            .init_resource::<OblivionProgressionRuntime>()
            .init_resource::<OblivionInteractablesState>()
            .add_systems(
                Update,
                (
                    tick_oblivion_world,
                    sync_oblivion_torch_visuals.run_if(crate::pilot_frame::first_substep),
                    sync_oblivion_sky_and_weather_vfx.run_if(crate::pilot_frame::first_substep),
                    sync_oblivion_cell_leveled_spawns,
                    tick_oblivion_rpg_and_stealth,
                    tick_live_contacts,
                    consume_dlc_events,
                    handle_oblivion_world_activations,
                    sync_flora_visibility.run_if(crate::pilot_frame::first_substep),
                    consume_thieves_den_skeleton_deaths,
                    sync_oblivion_horse_mount,
                )
                    .chain()
                    // Standalone screenshots have no play message queues or state.
                    .run_if(resource_exists::<State<nvf_play::PlayState>>),
            );
    }
}

fn sync_flora_visibility(
    state: Res<OblivionInteractablesState>,
    mut plants: Query<(&crate::world::FloraVisual, &mut Visibility)>,
) {
    for (plant, mut visibility) in &mut plants {
        visibility.set_if_neq(if state.harvested_refs.contains(&plant.0) || state.nirnroot.is_collected(FormId(plant.0)) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
    }
}

/// Disjoint synthetic `SOUN` FormID range for Oblivion looping ambient/torch/Nirnroot beds.
/// Disjoint from plugin indices (`0x00..=0xFD`), JG9 (`0xFFF0_0000..`), and `PlaySoundPath` (`0xFFF1_0000..`).
const OBLIVION_LOOP_SOUND_BASE: u32 = 0xFFF2_0000;
const OBLIVION_TORCH_LOOP_ID: FormId = FormId(OBLIVION_LOOP_SOUND_BASE);
const OBLIVION_NIRNROOT_LOOP_ID: FormId = FormId(OBLIVION_LOOP_SOUND_BASE + 1);
const OBLIVION_WEATHER_LOOP_BASE: u32 = OBLIVION_LOOP_SOUND_BASE + 16;

fn play_sfx_write(writer: &mut MessageWriter<PlaySoundPath>, raw: &str) {
    writer.write(PlaySoundPath {
        path: strip_sound_prefix(raw),
        at: None,
    });
}

fn strip_sound_prefix(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    lower
        .strip_prefix("data\\sound\\")
        .or_else(|| lower.strip_prefix("sound\\"))
        .unwrap_or(&lower)
        .to_string()
}

#[derive(Default)]
struct OblivionWorldAudioLocals {
    last_weather_beds: Vec<&'static str>,
    weather_loop_ids: std::collections::BTreeMap<String, FormId>,
    registered_loops: std::collections::BTreeSet<FormId>,
    torch_loop_on: bool,
    nirnroot_loop_on: bool,
}

#[derive(bevy::ecs::system::SystemParam)]
struct OblivionPlayGate<'w> {
    play_state: Option<Res<'w, State<nvf_play::PlayState>>>,
    paused: Option<Res<'w, nvf_play::pause::Paused>>,
}

impl OblivionPlayGate<'_> {
    fn is_playing(&self) -> bool {
        self.play_state
            .as_deref()
            .is_none_or(|s| *s.get() == nvf_play::PlayState::Playing)
            && !self.paused.as_deref().is_some_and(|p| p.0)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct OblivionWorldAudio<'w, 's> {
    script_sounds: Option<ResMut<'w, ScriptSounds>>,
    play_sfx: MessageWriter<'w, PlaySoundPath>,
    loop_sfx: MessageWriter<'w, LoopSound>,
    locals: Local<'s, OblivionWorldAudioLocals>,
}

#[derive(bevy::ecs::system::SystemParam)]
struct OblivionWaterSources<'w> {
    breath: Option<Res<'w, PlayerBreath>>,
    phys: Option<Res<'w, PhysState>>,
    world_data: Option<Res<'w, WorldData>>,
    distant_water: Option<ResMut<'w, DistantWater>>,
    location: Option<Res<'w, Location>>,
}

/// Evaluates `(body_submerged, eye_submerged, in_lava)` from the player's actual feet/eye
/// coordinates against the live cell's water/lava surface (`CELL` water height + `WATR`).
fn sample_live_water_contact(
    player: Option<&Player>,
    sources: &mut OblivionWaterSources<'_>,
) -> (bool, bool, bool) {
    let Some(p) = player else {
        return (false, false, false);
    };
    let feet_z = p.feet[2];
    let eye_z = p.eye()[2];
    let phys_swimming = sources
        .phys
        .as_deref()
        .and_then(|ph| ph.player.as_ref())
        .is_some_and(|c| c.swimming);
    let breath_under = sources.breath.as_deref().is_some_and(|b| b.under());

    let mut surface_info: Option<(f32, u32)> = None;
    if let (Some(wd), Some(loc)) = (sources.world_data.as_deref(), sources.location.as_deref()) {
        if let Some(interior_id) = loc.interior {
            if let Some(cell) = wd.index.cells.get(&interior_id) {
                if let (Some(h), Some(wid)) = (cell.water_surface(None), cell.water_type) {
                    surface_info = Some((h, wid));
                }
            }
        } else {
            let g = fnv_world::cell_of(p.feet[0], p.feet[1]);
            if let Some(dw) = sources.distant_water.as_deref_mut() {
                surface_info = dw.near_surface(wd, g);
            }
        }
    }

    if let Some((surface_z, wid)) = surface_info {
        let is_lava = sources
            .world_data
            .as_deref()
            .and_then(|wd| fnv_world::sky::water(wd.lo, wd.schema, wid))
            .is_some_and(|w| is_oblivion_lava(&w));
        let body_sub = phys_swimming || feet_z < surface_z - 12.0;
        let eye_sub = breath_under || eye_z < surface_z;
        let lava_contact = is_lava && (feet_z <= surface_z + 8.0 || eye_sub);
        (body_sub, eye_sub, lava_contact)
    } else {
        (phys_swimming, breath_under, false)
    }
}

#[allow(clippy::too_many_arguments)]
fn tick_oblivion_world(
    time: Res<Time>,
    play_state: Option<Res<State<nvf_play::PlayState>>>,
    paused: Option<Res<nvf_play::pause::Paused>>,
    mut torch: ResMut<OblivionTorchState>,
    mut water: ResMut<OblivionWaterEnvState>,
    mut weather: ResMut<OblivionWeatherState>,
    mut horse: ResMut<OblivionHorseMountState>,
    mut interactables: ResMut<OblivionInteractablesState>,
    sky: Option<Res<SkyState>>,
    magic: Option<Res<OblivionMagicRuntime>>,
    player: Option<Res<Player>>,
    sim: Option<Res<SimState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut water_sources: OblivionWaterSources,
    mut audio: OblivionWorldAudio,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    if play_state.as_deref().is_some_and(|s| *s.get() != nvf_play::PlayState::Playing)
        || paused.as_deref().is_some_and(|p| p.0)
    {
        return;
    }
    let elapsed = time.elapsed_secs();
    let dt = time.delta_secs();

    // Single water-breathing writer in `oblivion_world.rs` via `tick_water_environment`
    // (includes Argonian innate water breathing; note `oblivion_magic_render.rs:1566` should
    // stop writing `has_water_breathing` in the Desktop slice).
    let has_water_breathing = magic
        .as_deref()
        .map_or(water.has_water_breathing, |m| {
            m.state.water_breathing || m.state.innate_water_breathing
        });
    if let Some(obl) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
    {
        water.endurance = f32::from(obl.attribute(OblivionAttribute::Endurance));
    }

    // Compute real water submersion & lava volume contact from live geometry/WATR records.
    let (body_submerged, eye_submerged, in_lava) =
        sample_live_water_contact(player.as_deref(), &mut water_sources);

    // Sync Torch02 equipped state (both equip and unequip) from SimState (`18-torch-dusk`, P2-23).
    // Preserves burn time per torch instance so re-equipping an exhausted torch never refills it.
    if let Some(s) = sim.as_deref() {
        if let Some(p) = s.world.peek(FormId::PLAYER_REF) {
            if let Some(inv) = p.inventory.as_ref() {
                let torch_count = inv.count(FormId(TORCH02_FORM_ID));
                let equipped_torch =
                    torch_count > 0 && inv.is_equipped(FormId(TORCH02_FORM_ID));
                if equipped_torch != torch.equipped_left_hand {
                    torch.equipped_left_hand = equipped_torch;
                    if equipped_torch {
                        let active_inst = torch.active_instance_id;
                        equip_torch_instance(&mut torch, active_inst, eye_submerged);
                        play_sfx_write(&mut audio.play_sfx, TORCH02_SFX_EQUIP);
                    }
                    info!("oblivion world: Torch02 equipped_left_hand={equipped_torch} (inst={}, burn={:.1}s)", torch.active_instance_id, torch.remaining_burn_secs);
                }
            }
        }
    }
    // Sync weather kind and day index from live SkyState.
    if let Some(s) = sky.as_deref() {
        weather.kind = weather_kind_from_sky(&s.weather);
        if s.days_passed.is_finite() && s.days_passed >= 0.0 {
            weather.day_index = s.days_passed.floor() as u32;
        }
    }

    let endurance = water.endurance;
    let water_step = tick_water_environment(
        &mut water,
        dt,
        eye_submerged,
        body_submerged,
        in_lava,
        has_water_breathing,
        endurance,
    );
    // Apply drowning & lava hazard damage directly onto authoritative player health.
    let hazard_dmg = water_step.drowning_damage + water_step.lava_damage;
    if hazard_dmg > 0.0 {
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            let obl = rt
                .game
                .player
                .oblivion
                .get_or_insert_with(OblivionCharacterState::default);
            obl.health = (obl.health - hazard_dmg).max(0.0);
        }
    }

    step_torch_state(&mut torch, elapsed, dt, water.eye_submerged);
    if let Some(ext_path) = torch.pending_sfx.take() {
        audio.play_sfx.write(PlaySoundPath {
            path: strip_sound_prefix(ext_path),
            at: None,
        });
    }
    let want_torch_loop = torch.active_spec.intensity > 0.0;
    if want_torch_loop != audio.locals.torch_loop_on {
        if want_torch_loop && audio.locals.registered_loops.insert(OBLIVION_TORCH_LOOP_ID) {
            if let Some(ss) = audio.script_sounds.as_deref_mut() {
                ss.paths.push((
                    OBLIVION_TORCH_LOOP_ID,
                    TORCH02_SFX_LOOP.to_string(),
                    true,
                ));
            }
        }
        audio.loop_sfx.write(LoopSound {
            sound: OBLIVION_TORCH_LOOP_ID,
            on: want_torch_loop,
        });
        audio.locals.torch_loop_on = want_torch_loop;
    }

    step_weather_state(&mut weather, dt);

    // P2-22 / T103 M3: Play real mixer one-shot SFX for thunder and ambient weather loop beds
    // using verified BSA paths (zero log-only stubs).
    if let Some(thunder_path) = weather.pending_thunder_sfx.take() {
        audio.play_sfx.write(PlaySoundPath {
            path: strip_sound_prefix(thunder_path),
            at: None,
        });
    }
    if audio.locals.last_weather_beds.as_slice() != weather.active_ambient_sfx {
        let next_beds: Vec<&'static str> = weather.active_ambient_sfx.to_vec();
        for old_path in audio.locals.last_weather_beds.iter() {
            if !next_beds.contains(old_path) {
                if let Some(&id) = audio.locals.weather_loop_ids.get(*old_path) {
                    audio.loop_sfx.write(LoopSound { sound: id, on: false });
                }
            }
        }
        for new_path in &next_beds {
            if !audio.locals.last_weather_beds.contains(new_path) {
                let next_idx = audio.locals.weather_loop_ids.len() as u32;
                let id = *audio
                    .locals
                    .weather_loop_ids
                    .entry((*new_path).to_string())
                    .or_insert_with(|| FormId(OBLIVION_WEATHER_LOOP_BASE + next_idx));
                if audio.locals.registered_loops.insert(id) {
                    if let Some(ss) = audio.script_sounds.as_deref_mut() {
                        ss.paths.push((id, (*new_path).to_string(), true));
                    }
                }
                audio.loop_sfx.write(LoopSound { sound: id, on: true });
            }
        }
        audio.locals.last_weather_beds = next_beds;
    }

    // Advance timed Dungeon Traps reset timers & Nirnroot proximity hum.
    for trap in interactables.traps.values_mut() {
        let _ = trap.tick_reset(dt);
    }
    interactables.active_nirnroot_hum_sfx = None;
    if let Some(p) = player.as_deref() {
        for node in interactables.flora_nodes.values() {
            let dx = node.position[0] - p.feet[0];
            let dy = node.position[1] - p.feet[1];
            let dz = node.position[2] - p.feet[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if let Some(sfx) = NirnrootTracker::hum_sfx_for_distance(node, dist) {
                interactables.active_nirnroot_hum_sfx = Some(sfx);
                break;
            }
        }
    }
    let want_nirnroot_loop = interactables.active_nirnroot_hum_sfx.is_some();
    if want_nirnroot_loop != audio.locals.nirnroot_loop_on {
        if let Some(sfx_path) = interactables.active_nirnroot_hum_sfx {
            if audio.locals.registered_loops.insert(OBLIVION_NIRNROOT_LOOP_ID) {
                if let Some(ss) = audio.script_sounds.as_deref_mut() {
                    ss.paths.push((
                        OBLIVION_NIRNROOT_LOOP_ID,
                        sfx_path.to_string(),
                        true,
                    ));
                }
            }
        }
        audio.loop_sfx.write(LoopSound {
            sound: OBLIVION_NIRNROOT_LOOP_ID,
            on: want_nirnroot_loop,
        });
        audio.locals.nirnroot_loop_on = want_nirnroot_loop;
    }

    if horse.mounted {
        horse.active_kf = horse_locomotion_kf(horse.speed_ratio, horse.airborne, horse.swimming);
    } else {
        horse.active_kf = HORSE_IDLE_KF;
    }
}

/// Spawns/updates real `Torch02` (`meshes\lights\torch02.nif`), an additive flickering
/// billboard flame quad using verified `textures\fire\fireflameparticle.dds` at the tip,
/// and its warm flickering Bevy `PointLight` in canonical `lights.rs` display units.
type TorchVisualQuery<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static OblivionTorchVisual, &'static mut Transform),
    (Without<OblivionTorchLight>, Without<OblivionTorchFlameVisual>),
>;
type TorchFlameQuery<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static mut Transform, &'static MeshMaterial3d<StandardMaterial>),
    (With<OblivionTorchFlameVisual>, Without<OblivionTorchVisual>, Without<OblivionTorchLight>),
>;
type TorchLightQuery<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static mut PointLight, &'static mut Transform),
    (With<OblivionTorchLight>, Without<OblivionTorchVisual>, Without<OblivionTorchFlameVisual>),
>;
type HorseClipCache = std::collections::HashMap<
    (u32, &'static str),
    Option<std::sync::Arc<nvf_assets::anim_play::BoundClip>>,
>;

#[allow(clippy::too_many_arguments)]
fn sync_oblivion_torch_visuals(
    mut commands: Commands,
    torch: Res<OblivionTorchState>,
    player: Option<Res<Player>>,
    mut models: ModelCtx,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    mut visuals: TorchVisualQuery,
    mut flames: TorchFlameQuery,
    mut lights: TorchLightQuery,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let Some(p) = player.as_deref() else {
        return;
    };
    let lit = torch.active_spec.intensity > 0.0;
    if !torch.equipped_left_hand {
        for (e, _, _) in visuals.iter() {
            commands.entity(e).despawn();
        }
        for (e, _, _) in flames.iter() {
            commands.entity(e).despawn();
        }
        for (e, _, _) in lights.iter() {
            commands.entity(e).despawn();
        }
        return;
    }

    // Left-hand world position slightly forward and left of the player's eye.
    let fwd = space::look_dir(p.heading, p.pitch);
    let left_x = -p.heading.cos();
    let left_y = p.heading.sin();
    let eye = p.eye();
    let hand_game = [
        eye[0] + fwd[0] * 34.0 + left_x * 18.0,
        eye[1] + fwd[1] * 34.0 + left_y * 18.0,
        eye[2] + fwd[2] * 34.0 - 16.0,
    ];
    let hand_bevy = space::to_bevy(hand_game);
    let eye_bevy = space::to_bevy(eye);
    let hand_transform = Transform {
        translation: hand_bevy,
        rotation: Quat::from_rotation_y(-p.heading) * Quat::from_rotation_x(p.pitch.clamp(-0.6, 0.6) * 0.25),
        scale: Vec3::ONE,
    };

    let mut need_spawn_mesh = true;
    for (e, vis, mut tr) in visuals.iter_mut() {
        if vis.lit == lit {
            *tr = hand_transform;
            need_spawn_mesh = false;
        } else {
            commands.entity(e).despawn();
        }
    }
    if need_spawn_mesh {
        if let Some(pm) = models.model(torch.active_spec.mesh_path) {
            let root = commands
                .spawn((
                    Name::new("OblivionTorch02"),
                    OblivionTorchVisual { lit },
                    hand_transform,
                    Visibility::Inherited,
                ))
                .id();
            let _ = crate::shot_fx::spawn_model(&mut commands, root, &pm, Transform::IDENTITY);
        }
    }

    // Visible additive flame emitter quad aligned with the transformed Torch02 mesh tip.
    let tip_bevy = hand_transform.transform_point(Vec3::Y * 22.0);
    if lit {
        let flame_scale = (0.85 + torch.current_intensity * 0.28).clamp(0.7, 1.45);
        let flame_tr = Transform::from_translation(tip_bevy)
            .looking_at(eye_bevy, Vec3::Y)
            .with_scale(Vec3::splat(flame_scale));
        let tint = Color::srgb(1.0, (0.68 + torch.current_intensity * 0.14).clamp(0.55, 0.95), 0.34);
        if let Some((_, mut tr, mat_handle)) = flames.iter_mut().next() {
            *tr = flame_tr;
            if let Some(mut mat) = std_materials.get_mut(&mat_handle.0) {
                mat.base_color = tint;
                mat.emissive = LinearRgba::rgb(2.2 * torch.current_intensity, 1.1 * torch.current_intensity, 0.35);
            }
        } else {
            let flame_rel = TORCH02_FLAME_TEXTURE
                .strip_prefix("textures\\")
                .unwrap_or(TORCH02_FLAME_TEXTURE);
            let tex = models.textures.get(
                flame_rel,
                true,
                &models.data,
                &mut models.images,
                None,
            );
            let mesh = models.meshes.add(build_billboard_quad_mesh(20.0));
            let mat = std_materials.add(StandardMaterial {
                base_color: tint,
                base_color_texture: tex,
                emissive: LinearRgba::rgb(2.2, 1.1, 0.35),
                alpha_mode: AlphaMode::Add,
                unlit: true,
                cull_mode: None,
                ..default()
            });
            commands.spawn((
                Name::new("OblivionTorch02Flame"),
                OblivionTorchFlameVisual,
                Mesh3d(mesh),
                MeshMaterial3d(mat),
                flame_tr,
                NotShadowCaster,
                NotShadowReceiver,
            ));
        }
    } else {
        for (e, _, _) in flames.iter() {
            commands.entity(e).despawn();
        }
    }

    // Warm PointLight matching `lights.rs` display color and lumen scaling so masonry catches warm spill.
    let color = crate::lights::display_color([
        f32::from(torch.active_spec.color_rgb[0]) / 255.0,
        f32::from(torch.active_spec.color_rgb[1]) / 255.0,
        f32::from(torch.active_spec.color_rgb[2]) / 255.0,
    ]);
    let lumens = if lit {
        crate::lights::lumens(torch.active_spec.intensity * 1.15, crate::sky::light_unit())
    } else {
        0.0
    };
    if let Some((_, mut pl, mut tr)) = lights.iter_mut().next() {
        pl.color = color;
        pl.intensity = lumens;
        pl.range = torch.active_spec.radius;
        tr.translation = tip_bevy;
    } else {
        commands.spawn((
            Name::new("OblivionTorch02Light"),
            OblivionTorchLight,
            PointLight {
                color,
                intensity: lumens,
                range: torch.active_spec.radius,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_translation(tip_bevy),
        ));
    }
}

/// Spawns/updates Secunda (second moon with verified `textures\sky\secunda_*.dds`) and
/// verified BSA Rain/Snow weather VFX NIFs (`rainlight.nif`/`rainheavy.nif`/`snow.nif`).
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_oblivion_sky_and_weather_vfx(
    mut commands: Commands,
    weather: Res<OblivionWeatherState>,
    sky: Option<Res<SkyState>>,
    player: Option<Res<Player>>,
    mut models: ModelCtx,
    mut std_materials: ResMut<Assets<StandardMaterial>>,
    mut secunda_q: Query<
        (
            Entity,
            &mut OblivionSecundaMoonDisc,
            &MeshMaterial3d<StandardMaterial>,
            &mut Transform,
            &mut Visibility,
        ),
        Without<OblivionPrecipVisual>,
    >,
    mut precip_q: Query<(Entity, &OblivionPrecipVisual, &mut Transform), Without<OblivionSecundaMoonDisc>>,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let outdoors = sky.as_deref().is_none_or(|s| s.interior.is_none());
    let hour = sky.as_deref().map_or(22.0, |s| s.hour.rem_euclid(24.0));
    let night_visible = outdoors && !(6.5..18.5).contains(&hour);
    let cam_bevy = player
        .as_deref()
        .map_or(Vec3::ZERO, |p| space::to_bevy(p.eye()));

    // 1. Secunda moon disc (real BSA texture on explicit 4-vertex quad, zero 3D primitives).
    let secunda_tex_rel = weather
        .secunda_phase
        .texture_path()
        .strip_prefix("textures\\")
        .unwrap_or(weather.secunda_phase.texture_path());
    let arc_angle = ((hour - 18.0).rem_euclid(24.0) / 12.0) * std::f32::consts::PI;
    let secunda_dir = Vec3::new(
        -arc_angle.cos() * 0.72 + 0.22,
        arc_angle.sin().max(0.18) * 0.65,
        -0.55,
    )
    .normalize_or_zero();
    let secunda_pos = cam_bevy + secunda_dir * 95_000.0;
    let secunda_transform =
        Transform::from_translation(secunda_pos).looking_at(cam_bevy, Vec3::Y);

    if let Some((_, mut disc, mat_handle, mut tr, mut vis)) = secunda_q.iter_mut().next() {
        *tr = secunda_transform;
        *vis = if night_visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if disc.shown_phase != Some(weather.secunda_phase) {
            if let Some(tex) = models.textures.get(
                secunda_tex_rel,
                true,
                &models.data,
                &mut models.images,
                None,
            ) {
                if let Some(mut mat) = std_materials.get_mut(&mat_handle.0) {
                    mat.base_color_texture = Some(tex);
                }
                disc.shown_phase = Some(weather.secunda_phase);
            }
        }
    } else if outdoors {
        let tex = models.textures.get(
            secunda_tex_rel,
            true,
            &models.data,
            &mut models.images,
            None,
        );
        let mesh = models.meshes.add(build_billboard_quad_mesh(7_500.0));
        let mat = std_materials.add(StandardMaterial {
            base_color: Color::WHITE,
            base_color_texture: tex,
            alpha_mode: AlphaMode::Add,
            unlit: true,
            cull_mode: None,
            ..default()
        });
        commands.spawn((
            Name::new("OblivionSecundaMoon"),
            OblivionSecundaMoonDisc {
                shown_phase: Some(weather.secunda_phase),
            },
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            secunda_transform,
            if night_visible {
                Visibility::Visible
            } else {
                Visibility::Hidden
            },
            NotShadowCaster,
            NotShadowReceiver,
        ));
    }

    // 2. Rain / Snow precipitation NIF attached around camera when outdoors.
    let wanted_precip = if outdoors { weather.precip_mesh } else { None };
    let mut has_wanted = false;
    for (e, vis, mut tr) in precip_q.iter_mut() {
        if Some(vis.mesh_path) == wanted_precip {
            tr.translation = cam_bevy;
            has_wanted = true;
        } else {
            commands.entity(e).despawn();
        }
    }
    if let (false, Some(nif_path)) = (has_wanted, wanted_precip) {
        if let Some(pm) = models.model(nif_path) {
            let root = commands
                .spawn((
                    Name::new("OblivionWeatherPrecip"),
                    OblivionPrecipVisual {
                        mesh_path: nif_path,
                    },
                    Transform::from_translation(cam_bevy),
                    Visibility::Inherited,
                ))
                .id();
            let _ = crate::shot_fx::spawn_model(&mut commands, root, &pm, Transform::IDENTITY);
        }
    }
}

/// Lazily decodes `LVLC`/`LVLI`/`LVSP` lists from `WorldData` and resolves live cell
/// spawns on cell entry + 73-hour next-whole-hour cell respawn.
#[allow(clippy::too_many_arguments)]
fn sync_oblivion_cell_leveled_spawns(
    mut leveled: ResMut<OblivionLeveledWorldState>,
    mut interactables: ResMut<OblivionInteractablesState>,
    world_data: Option<Res<WorldData>>,
    location: Option<Res<Location>>,
    player: Option<Res<Player>>,
    script: Option<Res<ScriptState>>,
    sim: Option<Res<SimState>>,
    sky: Option<Res<SkyState>>,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    if !leveled.lists_loaded {
        if let Some(wd) = world_data.as_deref() {
            for (pi, recs) in wd.lo.records.iter().enumerate() {
                for &rec in recs {
                    if matches!(&rec.header.sig, b"LVLC" | b"LVLI" | b"LVSP") {
                        if let Some(def) =
                            decode_leveled_list_with_plugin_index(rec, Some(wd.lo), Some(pi))
                        {
                            leveled.lists.insert(def.form_id, def);
                        }
                    }
                }
            }
            leveled.lists_loaded = true;
            info!(
                "oblivion_world: decoded {} LVLC/LVLI/LVSP leveled lists",
                leveled.lists.len()
            );
        }
    }

    let Some(loc) = location.as_deref() else {
        return;
    };
    let cell_id = if let Some(int_id) = loc.interior {
        int_id
    } else if let (Some(p), Some(wd)) = (player.as_deref(), world_data.as_deref()) {
        let grid = fnv_world::cell_of(p.feet[0], p.feet[1]);
        wd.index
            .worldspaces
            .get(&loc.world)
            .and_then(|ws| ws.grid.get(&grid).copied())
            .unwrap_or(loc.world)
    } else {
        loc.world
    };
    if leveled.active_cell_id == Some(cell_id) {
        return;
    }
    let game_hours = sky.as_deref().map_or(0.0, |s| {
        f64::from(s.days_passed.max(0.0)) * 24.0 + f64::from(s.hour.rem_euclid(24.0))
    });
    // P1-16: Stamp departure time on the cell we are exiting so respawn counts from departure.
    if let Some(prev_cell) = leveled.active_cell_id {
        leveled.respawn_tracker.mark_departed(FormId(prev_cell), game_hours);
    }
    leveled.active_cell_id = Some(cell_id);

    let cell_fid = FormId(cell_id);
    if leveled
        .respawn_tracker
        .should_respawn_after_departure(cell_fid, game_hours, f64::from(DEFAULT_HOURS_TO_RESPAWN_CELL))
    {
        leveled.cell_spawns.remove(&cell_id);
        leveled.respawn_tracker.mark_respawned(cell_fid, game_hours);
        // Scope non-Nirnroot flora respawn reset strictly to references owned by this cell.
        let cell_refs: Option<std::collections::BTreeSet<u32>> = world_data
            .as_deref()
            .and_then(|wd| wd.index.cells.get(&cell_id))
            .map(|cell| cell.refs.iter().copied().collect());
        if let Some(refs) = cell_refs {
            let mut reset_refs = Vec::new();
            for (&flora_ref, node) in interactables.flora_nodes.iter_mut() {
                if refs.contains(&flora_ref.0)
                    && !node.is_nirnroot
                    && node.respawn_hour.is_some_and(|at| game_hours >= at)
                {
                    node.harvested = false;
                    node.respawn_hour = None;
                    reset_refs.push(flora_ref.0);
                }
            }
            for r in reset_refs {
                interactables.harvested_refs.remove(&r);
            }
        }
        info!("oblivion_world: 73h respawn triggered for cell 0x{cell_id:08X}");
    } else {
        leveled.respawn_tracker.mark_visited(cell_fid, game_hours);
    }

    if leveled.cell_spawns.contains_key(&cell_id) {
        discover_cell_nirnroots(
            &mut interactables,
            world_data.as_deref(),
            sim.as_deref(),
            loc,
            player.as_deref(),
            cell_id,
        );
        return;
    }
    discover_cell_nirnroots(
        &mut interactables,
        world_data.as_deref(),
        sim.as_deref(),
        loc,
        player.as_deref(),
        cell_id,
    );
    let player_level = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
        .map_or(1u16, |c| c.level.clamp(1, u32::from(u16::MAX)) as u16);

    let mut resolved_spawns = Vec::new();
    if let (Some(wd), Some(s)) = (world_data.as_deref(), sim.as_deref()) {
        if let Some(cell) = wd.index.cells.get(&cell_id) {
            for &ref_id in &cell.refs {
                let Some(placed) = s.refs.get(FormId(ref_id)) else {
                    continue;
                };
                let base_fid = placed.base;
                if let Some(def) = leveled.lists.get(&base_fid) {
                    let seed = u64::from(ref_id) ^ (u64::from(cell_id) << 32);
                    let picks = resolve_leveled_list(def, player_level, seed);
                    if !picks.is_empty() {
                        resolved_spawns.push(ResolvedLeveledSpawn {
                            list_form_id: base_fid,
                            kind: def.kind,
                            resolved: picks,
                        });
                    }
                }
            }
        }
    }
    if !resolved_spawns.is_empty() {
        info!(
            "oblivion_world: resolved {} LVLC/LVLI/LVSP spawns in cell 0x{cell_id:08X} at L{player_level}",
            resolved_spawns.len()
        );
    }
    leveled.cell_spawns.insert(cell_id, resolved_spawns);
}

fn discover_cell_nirnroots(
    interactables: &mut OblivionInteractablesState,
    world_data: Option<&WorldData>,
    sim: Option<&SimState>,
    loc: &Location,
    player: Option<&Player>,
    active_cell_id: u32,
) {
    let (Some(wd), Some(s)) = (world_data, sim) else {
        return;
    };
    let mut cell_ids = vec![active_cell_id];
    if loc.interior.is_none() {
        if let (Some(p), Some(ws)) = (player, wd.index.worldspaces.get(&loc.world)) {
            let (gx, gy) = fnv_world::cell_of(p.feet[0], p.feet[1]);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(&cid) = ws.grid.get(&(gx + dx, gy + dy)) {
                        if cid != active_cell_id {
                            cell_ids.push(cid);
                        }
                    }
                }
            }
        }
    }
    for cid in cell_ids {
        let Some(cell) = wd.index.cells.get(&cid) else {
            continue;
        };
        for &ref_id in &cell.refs {
            let fid = FormId(ref_id);
            let Some(placed) = s.refs.get(fid) else {
                continue;
            };
            let base_fid = placed.base;
            if base_fid != FORM_NIRNROOT_PLANT && base_fid != FORM_NIRNROOT_PLANT_SMALL {
                continue;
            }
            if interactables.nirnroot.is_collected(fid) {
                continue;
            }
            let pos = s.world.peek(fid).map_or(placed.pos, |st| st.pos);
            let entry = interactables.flora_nodes.entry(fid).or_insert_with(|| FloraNode {
                form_id: base_fid,
                ingredient: FORM_NIRNROOT_INGREDIENT,
                is_nirnroot: true,
                harvested: false,
                respawn_hour: None,
                position: pos,
            });
            entry.position = pos;
        }
    }
}

/// Live 21-skill XP mutations onto `game.player.oblivion`, GAP-19 vitals (zero passive HP
/// regen, constant 10/s Fatigue regen), GAP-09 movement speed (`WornWeight` + `RaceHeight`),
/// 84 Mastery Perk runtime consumers, and GAP-23 17-GMST Stealth Detection.
#[allow(clippy::too_many_arguments)]
fn tick_oblivion_rpg_and_stealth(
    time: Res<Time>,
    gate: OblivionPlayGate,
    mut script: Option<ResMut<ScriptState>>,
    intent: Option<Res<MoveIntent>>,
    player: Option<Res<Player>>,
    player_control: Option<Res<nvf_play::control::PlayerControl>>,
    water: Res<OblivionWaterEnvState>,
    torch: Res<OblivionTorchState>,
    horse: Res<OblivionHorseMountState>,
    sky: Option<Res<SkyState>>,
    magic: Option<Res<OblivionMagicRuntime>>,
    ai: Option<Res<OblivionAiSystemState>>,
    sim: Option<Res<SimState>>,
    mut progression: ResMut<OblivionProgressionRuntime>,
    mut stealth: ResMut<OblivionStealthState>,
    mut vitals_clock: Local<(f64, Option<f64>)>,
) {
    if !nvf_assets::data::oblivion_game() || !gate.is_playing() {
        return;
    }
    let dt = time.delta_secs();
    if !dt.is_finite() || dt <= 0.0 {
        return;
    }
    // Pause-aware monotonic simulation clock: only advances during active play so
    // resuming from menus/pause never triggers a giant vitals regen spike.
    vitals_clock.0 += f64::from(dt);
    let now_secs = vitals_clock.0;
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };

    let moving = intent
        .as_deref()
        .is_some_and(|i| i.forward.abs() > 0.05 || i.right.abs() > 0.05);
    let sneaking = intent.as_deref().is_some_and(|i| i.sneak);
    let running = moving && !intent.as_deref().is_some_and(|i| i.walk) && !sneaking;
    let jump_pressed = intent.as_deref().is_some_and(|i| i.jump);
    let stunted_magicka = magic.as_deref().is_some_and(|m| m.state.stunted_magicka);

    // 1. P1-13: Single monotonic simulation clock owner for vitals regen
    //    (`tick_oblivion_vitals_guarded`), preventing duplicate HP/Magicka/Fatigue regen.
    {
        let obl = rt
            .game
            .player
            .oblivion
            .get_or_insert_with(OblivionCharacterState::default);
        let _ = tick_oblivion_vitals_guarded(
            obl,
            &mut vitals_clock.1,
            now_secs,
            running && !horse.mounted,
            stunted_magicka,
        );

        // Acrobatics jump XP + Expert (75+) 50% jump Fatigue reduction (15 vs 30).
        if jump_pressed && !progression.was_jumping && !horse.mounted {
            let cost = acrobatics_jump_fatigue_cost(obl.skill(OblivionSkill::Acrobatics));
            progression.last_jump_fatigue_cost = cost;
            obl.fatigue = (obl.fatigue - cost).max(0.0);
            let _ = apply_skill_use_event(obl, SkillUseEvent::AcrobaticsJump);
            progression.air_time_secs = 0.01;
        } else if progression.air_time_secs > 0.0 {
            if !jump_pressed {
                let fall_secs = progression.air_time_secs;
                let max_f = obl.max_fatigue().max(1.0);
                let dmg = fall_damage(
                    fall_secs,
                    obl.skill(OblivionSkill::Acrobatics),
                    (obl.fatigue / max_f).clamp(0.0, 1.0),
                );
                progression.last_fall_damage = dmg;
                if dmg > 0.0 {
                    obl.health = (obl.health - dmg).max(0.0);
                    let _ = apply_skill_use_event(obl, SkillUseEvent::AcrobaticsFall);
                }
                progression.air_time_secs = 0.0;
            } else {
                progression.air_time_secs += dt;
            }
        }
        progression.was_jumping = jump_pressed;
    }

    // Athletics running/swimming continuous XP (0 while sneaking or mounted).
    if moving && !sneaking && !horse.mounted {
        if water.swimming {
            let _ = record_oblivion_skill_xp_on_game(
                &mut rt.game,
                SkillUseEvent::AthleticsSwimTick,
                dt,
            );
        } else if running {
            let _ = record_oblivion_skill_xp_on_game(
                &mut rt.game,
                SkillUseEvent::AthleticsRunTick,
                dt,
            );
        }
    }

    // 2. Live 84 Mastery Perk runtime snapshot + GAP-09 WornWeight/RaceHeight speed.
    let (carry_weight, worn_light, worn_heavy, worn_other, boot_weight, wearing_boots) = sim
        .as_deref()
        .and_then(|s| s.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref().map(|inv| (s, inv))))
        .map(|(s, inv)| {
            let mut total_w = 0.0_f32;
            let mut light_w = 0.0_f32;
            let mut heavy_w = 0.0_f32;
            let mut other_w = 0.0_f32;
            let mut boots_w = 0.0_f32;
            let mut has_boots = false;
            let equipped = inv.equipped();
            for (fid, count) in inv.iter() {
                let Some(it) = s.forms.item(fid) else { continue };
                let w = it.weight.unwrap_or(0.0).max(0.0);
                total_w += w * (count.max(0) as f32);
                if equipped.contains(&fid) {
                    if it.kind == fnv_sim::forms::ItemKind::Armor {
                        match it.armor_class {
                            fnv_sim::forms::ArmorClass::Heavy => heavy_w += w,
                            fnv_sim::forms::ArmorClass::Light | fnv_sim::forms::ArmorClass::Medium => {
                                light_w += w
                            }
                        }
                        // Foot slot bit (TES4 biped foot slot bit 5 = 0x20).
                        if it.slots.is_some_and(|sl| (sl & 0x20) != 0) {
                            boots_w += w;
                            has_boots = true;
                        }
                    } else if it.kind != fnv_sim::forms::ItemKind::Ammo {
                        other_w += w;
                    }
                }
            }
            (total_w, light_w, heavy_w, other_w, boots_w, has_boots)
        })
        .unwrap_or((0.0, 0.0, 0.0, 0.0, 0.0, false));

    let (obl_perks, speed_inputs, sneak_skill) = {
        let obl = rt
            .game
            .player
            .oblivion
            .get_or_insert_with(OblivionCharacterState::default);
        let perks = evaluate_mastery_perks(obl);
        let inputs = OblivionMovementInputs {
            speed: f32::from(obl.attribute(OblivionAttribute::Speed)),
            athletics: f32::from(obl.skill(OblivionSkill::Athletics)),
            strength: f32::from(obl.attribute(OblivionAttribute::Strength)),
            carry_weight,
            worn_light_weight: worn_light,
            worn_heavy_weight: worn_heavy,
            worn_other_weight: worn_other,
            light_armor_skill: obl.skill(OblivionSkill::LightArmor),
            heavy_armor_skill: obl.skill(OblivionSkill::HeavyArmor),
            weapon_drawn: player_control.as_deref().is_some_and(|c| c.weapon_out),
            sneaking,
            running,
            swimming: water.swimming,
            race_height: progression.race_height,
        };
        (perks, inputs, obl.skill(OblivionSkill::Sneak))
    };
    progression.perks = obl_perks;
    progression.effective_speed = compute_oblivion_movement_speed(&speed_inputs);
    progression.over_encumbered = progression.effective_speed == 0.0;
    progression.worn_weight = fnv_game::oblivion_living_world::effective_worn_weight(
        worn_light,
        worn_heavy,
        worn_other,
        speed_inputs.light_armor_skill,
        speed_inputs.heavy_armor_skill,
    );

    // 3. Live GAP-23 17-GMST Stealth Detection against nearby Oblivion AI NPCs.
    let exterior = sky.as_deref().is_some_and(|s| s.interior.is_none());
    let base_light: f32 = if exterior {
        let h = sky.as_deref().map_or(12.0, |s| s.hour.rem_euclid(24.0));
        if (6.0..=19.0).contains(&h) { 70.0 } else { 20.0 }
    } else {
        35.0
    };
    let torch_light: f32 = if torch.active_spec.intensity > 0.0 { 45.0 } else { 0.0 };
    let light_level = (base_light + torch_light).clamp(0.0, 100.0);
    let chameleon_pct = magic.as_deref().map_or(0.0, |m| m.state.chameleon);
    let target_invisible = magic.as_deref().is_some_and(|m| m.state.invisible);

    stealth.sneaking = sneaking;
    stealth.current_light_level = light_level;
    let mut worst_score = -25.0_f32;
    let mut worst_status = StealthStatus::Hidden;
    let mut worst_detector = None;
    let mut any_near_actor = false;
    let p_pos = player.as_deref().map_or([0.0; 3], |p| p.feet);

    if let Some(ai_state) = ai.as_deref() {
        for (&npc_id, npc) in &ai_state.npcs {
            if npc.cell_id != ai_state.player_cell_id {
                continue;
            }
            let dx = npc.pos[0] - p_pos[0];
            let dy = npc.pos[1] - p_pos[1];
            let dz = npc.pos[2] - p_pos[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            let max_range = if exterior { 3000.0 } else { 1500.0 };
            if dist <= max_range {
                any_near_actor = true;
                let inputs = StealthEyeInputs {
                    light_level,
                    boot_weight,
                    wearing_boots,
                    moving,
                    running,
                    sneaking,
                    target_sleeping: matches!(
                        npc.current_package,
                        Some(fnv_game::oblivion_systems::OblivionPackageType::Sleep)
                    ),
                    target_in_combat: npc.provoked,
                    distance: dist,
                    has_los: dist < max_range * 0.75,
                    sneak_skill,
                    chameleon_pct,
                    exterior,
                    target_swimming: water.swimming,
                    target_invisible,
                    detector_sneak: 15,
                    ..Default::default()
                };
                let (score, status) = compute_stealth_detection(&inputs);
                // Align detector identity with the NPC producing the highest threat score.
                if score > worst_score || worst_detector.is_none() {
                    worst_score = score;
                    worst_status = status;
                    worst_detector = Some(npc_id);
                }
            }
        }
    }
    stealth.detection_level = worst_score;
    stealth.status = worst_status;
    stealth.alert_tier = stealth_alert_tier(worst_score);
    stealth.nearest_detector = worst_detector;
    stealth.last_sneak_mult = evaluate_oblivion_attack_multiplier(
        SneakAttackKind::OneHandedMelee,
        sneak_skill,
        sneaking && worst_status == StealthStatus::Hidden,
        1.0,
    );

    // Sneak movement XP near an actor while undetected (0.75 XP/sec).
    if sneaking && moving && any_near_actor && worst_status == StealthStatus::Hidden {
        let _ = record_oblivion_skill_xp_on_game(&mut rt.game, SkillUseEvent::SneakAvoidTick, dt);
    }
}

/// Consumes `OblivionActivateEvent` from `nvf_play::activate` for Flora, Beds -> Sleep-to-Level-Up,
/// Horses, Welkynd/Varla stones, 35 Ayleid Wells, 20 Doomstones, 3 Runestones, Dungeon Traps,
/// and Oblivion Pickpocketing.
/// Extracts winning TES4 `FLOR.PFIG` yield ingredient FormID resolved to the load order.
fn resolve_flora_ingredient(world_data: Option<&WorldData>, base_fid: FormId) -> Option<FormId> {
    let wd = world_data?;
    let (plugin, rec) = wd.lo.winner(base_fid.0)?;
    if &rec.header.sig != b"FLOR" {
        return None;
    }
    let pi = wd.lo.plugins.iter().position(|p| std::ptr::eq(p, plugin))?;
    let mut raw_pfig: Option<u32> = None;
    let _ = rec.visit_subrecords(|sig, data| {
        if sig == b"PFIG" && data.len() >= 4 {
            raw_pfig = Some(u32::from_le_bytes([data[0], data[1], data[2], data[3]]));
        }
    });
    let raw = raw_pfig?;
    wd.lo.to_global(pi, raw).map(FormId)
}

/// Extracts `(EDID, MODL)` strings from the winning load-order record for typed classification.
fn record_edid_and_model(
    world_data: Option<&WorldData>,
    base_fid: FormId,
) -> (Option<String>, Option<String>) {
    let Some(wd) = world_data else {
        return (None, None);
    };
    let Some((_, rec)) = wd.lo.winner(base_fid.0) else {
        return (None, None);
    };
    let mut edid = None;
    let mut modl = None;
    let _ = rec.visit_subrecords(|sig, data| {
        let s = String::from_utf8_lossy(data).trim_end_matches('\0').to_string();
        if !s.is_empty() {
            if sig == b"EDID" {
                edid = Some(s);
            } else if sig == b"MODL" {
                modl = Some(s);
            }
        }
    });
    (edid, modl)
}

/// Typed world/DLC interaction events routed without matching English display names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OblivionM2WorldEvent {
    ChapelAltar,
    OrreryConsole,
    SpellTome {
        tome_form: FormId,
        spell_form: FormId,
    },
    /// Dispatched by combat death handlers when a `DLCThievesDen.esp` skeleton dies.
    ThievesDenSkeletonDeath,
    ThievesDenPlunderChest,
    DaedricShrine {
        prince: fnv_game::oblivion_quests_dlc::DaedricPrince,
    },
    HorseArmor {
        slot: fnv_game::oblivion_dlc::ArmoredHorseSlot,
        kind: fnv_game::oblivion_dlc::HorseArmorKind,
    },
    FrostcragAtronachAltar,
    FrostcragAlchemyStation,
    BattlehornDwemerForge,
    VileLairFontOfRenewal,
    VileLairShrineOfSithis,
    MehrunesRazorBeatingHeart,
    ShiveringIslesObelisk {
        obelisk_ref: FormId,
    },
}

fn resolve_m2_world_event(
    game: &fnv_game::Game<'_>,
    world_data: Option<&WorldData>,
    base_form: FormId,
    target_form: FormId,
) -> Option<OblivionM2WorldEvent> {
    use fnv_game::oblivion_dlc::{
        dlc_mod_index, ACTI_BATTLEHORN_DWEMER_FORGE,
        ACTI_FONT_OF_RENEWAL, ACTI_FROSTCRAG_ALCHEMY_STATION, ACTI_FROSTCRAG_ATRONACH_ALTAR,
        ACTI_SE_OBELISK_NEW, ACTI_SHRINE_OF_SITHIS, INGR_DL9_BEATING_HEART, PLUGIN_SPELL_TOMES,
    };
    use fnv_game::oblivion_quests_dlc::DaedricPrince;

    // 1. Verified exact FormID / DlcFormId checks across all 10 official DLCs.
    if base_form == ACTI_SE_OBELISK_NEW {
        return Some(OblivionM2WorldEvent::ShiveringIslesObelisk {
            obelisk_ref: target_form,
        });
    }
    if ACTI_FROSTCRAG_ATRONACH_ALTAR.matches(game.data, base_form) {
        return Some(OblivionM2WorldEvent::FrostcragAtronachAltar);
    }
    if ACTI_FROSTCRAG_ALCHEMY_STATION.matches(game.data, base_form) {
        return Some(OblivionM2WorldEvent::FrostcragAlchemyStation);
    }
    if ACTI_BATTLEHORN_DWEMER_FORGE.matches(game.data, base_form) {
        return Some(OblivionM2WorldEvent::BattlehornDwemerForge);
    }
    if ACTI_FONT_OF_RENEWAL.matches(game.data, base_form) {
        return Some(OblivionM2WorldEvent::VileLairFontOfRenewal);
    }
    if ACTI_SHRINE_OF_SITHIS.matches(game.data, base_form) {
        return Some(OblivionM2WorldEvent::VileLairShrineOfSithis);
    }
    if INGR_DL9_BEATING_HEART.matches(game.data, base_form) {
        return Some(OblivionM2WorldEvent::MehrunesRazorBeatingHeart);
    }

    if dlc_mod_index(game.data, PLUGIN_SPELL_TOMES) == Some((base_form.0 >> 24) as u8) {
        if let Some(spell_form) = tome_spell(world_data?, base_form) {
            return Some(OblivionM2WorldEvent::SpellTome { tome_form: base_form, spell_form });
        }
    }

    // 4. Typed EditorID checks for base-game shrines, Chapel altars, Orrery console,
    //    and Thieves Den plunder chest (zero display-name matching).
    let (edid_opt, _) = record_edid_and_model(world_data, base_form);
    let edid_low = edid_opt.as_deref()?.to_ascii_lowercase();
    if edid_low.contains("altarofthenine") || edid_low.starts_with("chapelaltar") {
        return Some(OblivionM2WorldEvent::ChapelAltar);
    }
    if edid_low.starts_with("dlcorreryconsole") {
        return Some(OblivionM2WorldEvent::OrreryConsole);
    }
    if edid_low.starts_with("dlcthievesdenplunder") {
        return Some(OblivionM2WorldEvent::ThievesDenPlunderChest);
    }
    if edid_low.starts_with("da") && edid_low.contains("shrine") {
        let prince = match () {
            _ if edid_low.contains("azura") => Some(DaedricPrince::Azura),
            _ if edid_low.contains("boethia") => Some(DaedricPrince::Boethia),
            _ if edid_low.contains("clavicus") => Some(DaedricPrince::ClavicusVile),
            _ if edid_low.contains("hermaeus") => Some(DaedricPrince::HermaeusMora),
            _ if edid_low.contains("hircine") => Some(DaedricPrince::Hircine),
            _ if edid_low.contains("malacath") => Some(DaedricPrince::Malacath),
            _ if edid_low.contains("mephala") => Some(DaedricPrince::Mephala),
            _ if edid_low.contains("meridia") => Some(DaedricPrince::Meridia),
            _ if edid_low.contains("molag") => Some(DaedricPrince::MolagBal),
            _ if edid_low.contains("namira") => Some(DaedricPrince::Namira),
            _ if edid_low.contains("nocturnal") => Some(DaedricPrince::Nocturnal),
            _ if edid_low.contains("peryite") => Some(DaedricPrince::Peryite),
            _ if edid_low.contains("sanguine") => Some(DaedricPrince::Sanguine),
            _ if edid_low.contains("sheogorath") => Some(DaedricPrince::Sheogorath),
            _ if edid_low.contains("vaermina") => Some(DaedricPrince::Vaermina),
            _ => None,
        }?;
        return Some(OblivionM2WorldEvent::DaedricShrine { prince });
    }
    None
}

fn player_inventory_carry_weight(sim: Option<&SimState>) -> f32 {
    let Some(s) = sim else {
        return 0.0;
    };
    let Some(inv) = s.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()) else {
        return 0.0;
    };
    let mut total = 0.0_f32;
    for (item_id, count) in inv.iter() {
        if let Some(it) = s.forms.item(item_id) {
            total += it.weight.unwrap_or(0.0).max(0.0) * (count.max(0) as f32);
        }
    }
    total
}

#[allow(clippy::too_many_arguments)]
fn handle_oblivion_world_activations(
    mut events: MessageReader<OblivionActivateEvent>,
    mut interactables: ResMut<OblivionInteractablesState>,
    mut horse: ResMut<OblivionHorseMountState>,
    mut stealth: ResMut<OblivionStealthState>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<SimState>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut open_wait: MessageWriter<OpenWait>,
    mut open_container: MessageWriter<OpenContainer>,
    mut ref_changed: MessageWriter<RefChanged>,
    world_data: Option<Res<WorldData>>,
    sky: Option<Res<SkyState>>,
    mut magic: Option<ResMut<OblivionMagicRuntime>>,
    player: Option<Res<Player>>,
    progression: Res<OblivionProgressionRuntime>,
) {
    if !nvf_assets::data::oblivion_game() {
        events.clear();
        return;
    }
    let game_hour = sky.as_deref().map_or(12.0, |s| s.hour.rem_euclid(24.0));
    let current_day = sky
        .as_deref()
        .map_or(0u32, |s| s.days_passed.max(0.0).floor() as u32);
    let total_hours = f64::from(current_day) * 24.0 + f64::from(game_hour);
    let p_pos = player.as_deref().map_or([0.0; 3], |p| p.feet);

    for ev in events.read() {
        let fid = FormId(ev.reference);
        let base_fid = FormId(ev.base);
        match ev.kind {
            OblivionActivateKind::Flora => {
                let is_nirn = base_fid == FORM_NIRNROOT_PLANT || base_fid == FORM_NIRNROOT_PLANT_SMALL;
                let ref_pos = sim
                    .as_deref()
                    .and_then(|s| {
                        s.world
                            .peek(fid)
                            .map(|st| st.pos)
                            .or_else(|| s.refs.get(fid).map(|r| r.pos))
                    })
                    .unwrap_or(p_pos);
                // Require a valid TES4 `PFIG` ingredient; never fall back to inserting a `FLOR` base record.
                let Some(resolved_ingr) = (if is_nirn {
                    Some(FORM_NIRNROOT_INGREDIENT)
                } else {
                    resolve_flora_ingredient(world_data.as_deref(), base_fid)
                }) else {
                    debug!(
                        "oblivion flora: skipping harvest for 0x{:08X} (base 0x{:08X} has no valid PFIG ingredient)",
                        ev.reference, base_fid.0
                    );
                    continue;
                };
                let nirn_already_collected = is_nirn && interactables.nirnroot.is_collected(fid);
                let node = interactables.flora_nodes.entry(fid).or_insert_with(|| FloraNode {
                    form_id: base_fid,
                    ingredient: resolved_ingr,
                    is_nirnroot: is_nirn,
                    harvested: false,
                    respawn_hour: None,
                    position: ref_pos,
                });
                node.position = ref_pos;
                if node.ingredient == base_fid && resolved_ingr != base_fid {
                    node.ingredient = resolved_ingr;
                }
                let can_harvest = !node.harvested && !nirn_already_collected;
                if can_harvest {
                    let ingr = node.ingredient;
                    let prev_harvested = node.harvested;
                    let prev_respawn = node.respawn_hour;
                    if node
                        .harvest(total_hours, f64::from(DEFAULT_HOURS_TO_RESPAWN_CELL))
                        .is_some()
                    {
                        let added = if let Some(s) = sim.as_deref_mut() {
                            s.world.add_item(FormId::PLAYER_REF, ingr, 1).is_ok()
                        } else {
                            false
                        };
                        if added {
                            if is_nirn {
                                interactables.nirnroot.record_collected(fid);
                            }
                            interactables.harvested_refs.insert(ev.reference);
                            ref_changed.write(RefChanged::new(ev.reference));
                            let msg = format!("Harvested {}", ev.name);
                            interactables.last_activated_summary = Some(msg.clone());
                            if let Some(h) = hud.as_deref_mut() {
                                h.show(msg);
                            }
                        } else {
                            node.harvested = prev_harvested;
                            node.respawn_hour = prev_respawn;
                        }
                    }
                }
            }
            OblivionActivateKind::Bed => {
                // Delegate sleep & post-sleep Level-Up strictly to `wait.rs` + `levelup.rs`
                // (never stage a separate 1-hour sleep session outside the Sleep/Wait flow).
                open_wait.write(OpenWait {
                    sleep: Some(true),
                    unchecked: false,
                    hours: None,
                });
            }
            OblivionActivateKind::Horse => {
                if horse.mounted && horse.mount_form_id == Some(ev.reference) {
                    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                        if let Some(ref mut hs) = horse.horse_state {
                            let _ = try_dismount_horse(&mut rt.game, hs);
                        }
                    }
                    horse.mounted = false;
                    horse.mounted_entity = None;
                    horse.attach_bone_entity = None;
                    horse.active_kf = HORSE_DISMOUNT_KF;
                    let msg = format!("Dismounted {}", ev.name);
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                } else {
                    let is_shadowmere = base_fid == FORM_HORSE_SHADOWMERE;
                    // P1-15: Resolve real horse ownership from `oblivion_scripts.owned_horses`
                    // (plus Shadowmere) instead of hardcoding `owned = true`.
                    let is_owned = is_shadowmere
                        || script
                            .as_deref()
                            .and_then(|s| s.rt.as_ref())
                            .is_some_and(|rt| rt.game.oblivion_scripts.owned_horses.contains(&fid));
                    let unconscious = script
                        .as_deref()
                        .and_then(|s| s.rt.as_ref())
                        .is_some_and(|rt| rt.game.knockout(fid).is_some());
                    let mut hs = HorseState::from_def(
                        &HorseDef {
                            form_id: fid,
                            name: ev.name.clone(),
                            speed_mult: if is_shadowmere { 1.8 } else { 1.5 },
                        },
                        if is_shadowmere { 500.0 } else { 300.0 },
                        is_owned,
                        is_shadowmere,
                    );
                    if is_owned {
                        use fnv_game::oblivion_dlc::{ArmoredHorseSlot, HorseArmorKind};
                        use fnv_game::oblivion_living_world::{equip_horse_armor, HorseArmorKind as Equipped};
                        if let Some(kind) = script.as_deref().and_then(|s| s.rt.as_ref()).and_then(|rt| {
                            let slot = ArmoredHorseSlot::from_form_id(rt.game.data, base_fid)?;
                            rt.game.oblivion_world.dlc.horse_armor.equipped_armor.get(&slot)
                        }) {
                            equip_horse_armor(&mut hs, match kind {
                                HorseArmorKind::Steel => Equipped::Steel,
                                HorseArmorKind::Elven => Equipped::Elven,
                            });
                        }
                    }
                    if can_open_shadowmere_storage(&hs, unconscious) {
                        horse.shadowmere_storage_open = true;
                        // Materialize persisted saddlebag items onto Shadowmere's container inventory
                        // and open the real engine container menu.
                        if let Some(s) = sim.as_deref_mut() {
                            for (&item_id, &count) in &horse.shadowmere_storage {
                                if count > 0
                                    && s.world.item_count(fid, item_id).unwrap_or(0) == 0
                                {
                                    let _ = s.world.add_item(fid, item_id, count as i32);
                                }
                            }
                        }
                        open_container.write(OpenContainer { container: fid.0 });
                        let msg = "Opened Shadowmere unconscious storage".to_string();
                        interactables.last_activated_summary = Some(msg.clone());
                        if let Some(h) = hud.as_deref_mut() {
                            h.show(msg);
                        }
                        continue;
                    }
                    let strength = script
                        .as_deref()
                        .and_then(|s| s.rt.as_ref())
                        .and_then(|rt| rt.game.player.oblivion.as_ref())
                        .map_or(40.0, |o| f32::from(o.attribute(OblivionAttribute::Strength)));
                    let carry_weight = player_inventory_carry_weight(sim.as_deref());
                    if progression.over_encumbered || !can_mount_while_encumbered(carry_weight, strength) {
                        let msg = "You are over-encumbered and cannot mount.".to_string();
                        interactables.last_activated_summary = Some(msg.clone());
                        if let Some(h) = hud.as_deref_mut() {
                            h.show(msg);
                        }
                        continue;
                    }
                    let mounted_ok = if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                        let ok = try_mount_horse(&mut rt.game, &mut hs);
                        if ok && !hs.owned {
                            rt.game.oblivion_scripts.crime_gold = rt
                                .game
                                .oblivion_scripts
                                .crime_gold
                                .saturating_add(steal_horse_bounty());
                        }
                        ok
                    } else {
                        false
                    };
                    if !mounted_ok {
                        let msg = "You cannot mount this horse right now.".to_string();
                        interactables.last_activated_summary = Some(msg.clone());
                        if let Some(h) = hud.as_deref_mut() {
                            h.show(msg);
                        }
                        continue;
                    }
                    if is_owned {
                        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                            rt.game.oblivion_scripts.last_ridden_horse = Some(fid);
                        }
                    }
                    horse.mounted = true;
                    horse.mount_form_id = Some(ev.reference);
                    horse.horse_state = Some(hs);
                    horse.active_kf = HORSE_MOUNT_KF;
                    let msg = format!("Mounted {}", ev.name);
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                }
            }
            OblivionActivateKind::WelkyndStone => {
                // Remove one Welkynd Stone BEFORE granting full Magicka restoration.
                let removed = sim
                    .as_deref_mut()
                    .is_some_and(|s| s.world.remove_item(FormId::PLAYER_REF, FORM_WELKYND_STONE, 1).is_ok());
                if !removed {
                    let msg = "No Welkynd Stone in inventory.".to_string();
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                } else if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    let obl = rt
                        .game
                        .player
                        .oblivion
                        .get_or_insert_with(OblivionCharacterState::default);
                    let restored = use_welkynd_stone(obl);
                    ref_changed.write(RefChanged::new(ev.reference));
                    let msg = format!("Welkynd Stone restored {:.0} Magicka", restored);
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                }
            }
            OblivionActivateKind::VarlaStone => {
                // Remove one Varla Stone BEFORE recharging, then apply to real equipped items.
                let removed = sim
                    .as_deref_mut()
                    .is_some_and(|s| s.world.remove_item(FormId::PLAYER_REF, FORM_VARLA_STONE, 1).is_ok());
                if !removed {
                    let msg = "No Varla Stone in inventory.".to_string();
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                } else {
                    let mut count = 0usize;
                    if let Some(m) = magic.as_deref_mut() {
                        if let Some(ref mut weapon_ench) = m.equipped_weapon_enchant {
                            let mut charges = [(weapon_ench.current_charge, weapon_ench.max_charge)];
                            count = use_varla_stone(&mut charges);
                            weapon_ench.current_charge = charges[0].0;
                            m.item_charges
                                .insert(weapon_ench.form_id, weapon_ench.current_charge);
                        }
                    }
                    ref_changed.write(RefChanged::new(ev.reference));
                    let msg = format!("Varla Stone recharged {count} enchanted item(s)");
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                }
            }
            OblivionActivateKind::AyleidWell => {
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    let obl = rt
                        .game
                        .player
                        .oblivion
                        .get_or_insert_with(OblivionCharacterState::default);
                    let absorb = magic
                        .as_deref()
                        .map_or(0.0, |m| m.state.resists.spell_absorb);
                    interactables.well_rng_counter = interactables.well_rng_counter.wrapping_add(1);
                    let roll = ((interactables.well_rng_counter * 37) % 100) as f32;
                    let outcome = interactables.ayleid_wells.activate_well(
                        fid,
                        current_day,
                        obl,
                        1.0,
                        absorb,
                        roll,
                    );
                    let msg = match outcome {
                        AyleidWellOutcome::Blessed { magicka_restored, fortify_magicka, .. } => {
                            format!("Ayleid Well restored {magicka_restored:.0} Magicka (+{fortify_magicka:.0} Fortify)")
                        }
                        AyleidWellOutcome::AlreadyUsedToday => {
                            "The Ayleid Well is depleted until midnight.".to_string()
                        }
                    };
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                }
            }
            OblivionActivateKind::Doomstone(stone) => {
                let (fame, infamy) = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .map_or((0, 0), |rt| {
                        (rt.game.oblivion_scripts.fame, rt.game.oblivion_scripts.infamy)
                    });
                let outcome = interactables.doomstones.activate(stone, game_hour, fame, infamy);
                let msg = match outcome {
                    DoomstoneOutcome::GrantedPower { stone, .. } => {
                        format!("Doomstone granted: {}", stone.power_name())
                    }
                    DoomstoneOutcome::DaytimeRejected => {
                        "No stars shine upon the doomstone.".to_string()
                    }
                    DoomstoneOutcome::InsufficientRenown { have, required } => {
                        format!("Requires Renown {required} (current {have}).")
                    }
                };
                interactables.last_activated_summary = Some(msg.clone());
                if let Some(h) = hud.as_deref_mut() {
                    h.show(msg);
                }
            }
            OblivionActivateKind::Runestone(stone) => {
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    let obl = rt
                        .game
                        .player
                        .oblivion
                        .get_or_insert_with(OblivionCharacterState::default);
                    let outcome = interactables.runestones.activate(stone, current_day, obl);
                    let msg = match outcome {
                        RunestoneOutcome::Conjured { weapon, .. } => {
                            format!("Runestone conjured Bound Armor & {weapon:?} (300s)")
                        }
                        RunestoneOutcome::AlreadyUsedToday => {
                            "The Runestone has already been invoked today.".to_string()
                        }
                    };
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                }
            }
            OblivionActivateKind::DungeonTrap => {
                let (edid, modl) = record_edid_and_model(world_data.as_deref(), base_fid);
                let trap_kind = classify_ayleid_trap_kind(edid.as_deref(), modl.as_deref());
                let trap = interactables
                    .traps
                    .entry(fid)
                    .or_insert_with(|| AyleidTrapState::new(trap_kind, 35.0, 5.0));
                if let Some(dmg) = trap.trigger() {
                    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                        let obl = rt
                            .game
                            .player
                            .oblivion
                            .get_or_insert_with(OblivionCharacterState::default);
                        // Traps bypass Difficulty Slider (GAP-03) and deal direct damage.
                        obl.health = (obl.health - dmg).max(0.0);
                    }
                    let msg = format!("Triggered {} ({dmg:.0} damage)", ev.name);
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                }
            }
            OblivionActivateKind::SigilStone => {
                // Handled atomically by `nvf_play::activate` via the unified
                // idempotent gate-collapse transaction (`oblivion_gates`).
            }
            OblivionActivateKind::Pickpocket => {
                stealth.pickpocket_cooldowns.clear_expired(current_day);
                if stealth
                    .pickpocket_cooldowns
                    .is_blocked_until_midnight(fid, current_day)
                {
                    let msg = format!("{} will not let you pickpocket until midnight.", ev.name);
                    interactables.last_activated_summary = Some(msg.clone());
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(msg);
                    }
                } else if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    let is_essential = rt
                        .game
                        .forms
                        .essential
                        .get(&base_fid)
                        .copied()
                        .or_else(|| rt.game.data.actors.get(&base_fid).map(|a| a.essential))
                        .unwrap_or(false)
                        || rt.game.extra.get(&fid).and_then(|e| e.essential).unwrap_or(false);
                    let is_ragdolled = rt.game.knockout(fid).is_some();
                    let chance = {
                        let obl = rt
                            .game
                            .player
                            .oblivion
                            .get_or_insert_with(OblivionCharacterState::default);
                        let sneak_lvl = obl.skill(OblivionSkill::Sneak);
                        let c = pickpocket_effective_chance(
                            sneak_lvl,
                            15,
                            25,
                            1.0,
                            false,
                            is_ragdolled,
                            is_essential,
                        );
                        let _ = apply_skill_use_event(obl, SkillUseEvent::SneakPickpocket);
                        c
                    };
                    // P1-14: Separate pickpocket open from caught!
                    // Opening the pocket menu is NOT a theft crime and must not fine the player
                    // (actual caught theft rolls report crime once in `nvf_play::pickpocket::results`).
                    let reverse_eligible = sim
                        .as_deref()
                        .and_then(|s| {
                            s.world.peek(FormId::PLAYER_REF).and_then(|p| {
                                p.inventory.as_ref().map(|inv| {
                                    inv.iter()
                                        .filter(|&(item_id, count)| {
                                            count > 0
                                                && s.forms.item(item_id).is_some_and(|it| {
                                                    validate_oblivion_reverse_pickpocket(
                                                        it.weight.unwrap_or(0.0),
                                                    )
                                                })
                                        })
                                        .count()
                                })
                            })
                        })
                        .unwrap_or(0);
                    let msg = format!(
                        "Pickpocket {} ({chance:.0}% chance; {reverse_eligible} zero-weight reverse-plant item(s))",
                        ev.name
                    );
                    interactables.last_activated_summary = Some(msg);
                }
            }
        }
    }
}

/// Consumes `ActorHit` deaths for `DLCThievesDen.esp` pirate skeletons and dispatches
/// `OblivionM2WorldEvent::ThievesDenSkeletonDeath` into the unified M2 DLC hook.
#[allow(clippy::too_many_arguments)]
fn consume_thieves_den_skeleton_deaths(
    mut hits: MessageReader<nvf_play::combat::ActorHit>,
    mut counted: Local<std::collections::BTreeSet<u32>>,
    mut script: Option<ResMut<ScriptState>>,
    sim: Option<Res<SimState>>,
    world_data: Option<Res<WorldData>>,
    sky: Option<Res<SkyState>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut interactables: ResMut<OblivionInteractablesState>,
) {
    if !nvf_assets::data::oblivion_game() {
        hits.clear();
        return;
    }
    let game_hour = sky.as_deref().map_or(12.0, |s| s.hour.rem_euclid(24.0));
    let current_day = sky
        .as_deref()
        .map_or(0u32, |s| s.days_passed.max(0.0).floor() as u32);
    for hit in hits.read() {
        if !hit.died || !counted.insert(hit.form_id) {
            continue;
        }
        let base_fid = sim.as_deref().and_then(|s| {
            s.refs
                .get(FormId(hit.form_id))
                .map(|r| r.base)
                .or_else(|| s.world.peek(FormId(hit.form_id)).map(|st| st.base))
        });
        let Some(base_fid) = base_fid else {
            continue;
        };
        let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
            continue;
        };
        let Some(td_idx) = fnv_game::oblivion_dlc::dlc_mod_index(
            rt.game.data,
            fnv_game::oblivion_dlc::PLUGIN_THIEVES_DEN,
        ) else {
            continue;
        };
        if (base_fid.0 >> 24) != u32::from(td_idx) {
            continue;
        }
        let (edid_opt, _) = record_edid_and_model(world_data.as_deref(), base_fid);
        let is_skeleton = edid_opt
            .as_deref()
            .is_some_and(|e| e.to_ascii_lowercase().contains("skeleton"));
        if !is_skeleton {
            continue;
        }
        if let Some(m2_msg) = dispatch_oblivion_m2_world_hook(
            &mut rt.game,
            OblivionM2WorldEvent::ThievesDenSkeletonDeath,
            current_day as f32,
            game_hour,
        ) {
            interactables.last_activated_summary = Some(m2_msg.clone());
            if let Some(h) = hud.as_deref_mut() {
                h.show(m2_msg);
            }
        }
    }
}

/// Phase B (`T103` M2) single-call typed world/DLC activation router: dispatches Chapel
/// altars, Daedric Shrines, Imperial Orrery console, Spell Tomes, Horse Armor,
/// Thieves Den, Frostcrag, Battlehorn, Vile Lair, Mehrunes' Razor, and Shivering Isles
/// through `fnv-game` wrappers strictly gated on `game.is_oblivion()` and typed FormIDs.
pub fn dispatch_oblivion_m2_world_hook(
    game: &mut fnv_game::Game<'_>,
    event: OblivionM2WorldEvent,
    current_day: f32,
    game_hour: f32,
) -> Option<String> {
    if !game.is_oblivion() {
        return None;
    }
    use fnv_game::oblivion_dlc::*;
    match event {
        OblivionM2WorldEvent::ChapelAltar => {
            let out = dispatch_chapel_altar_activation(game)?;
            Some(format!("Chapel altar activated: {out:?}"))
        }
        OblivionM2WorldEvent::OrreryConsole => {
            let (_, power_name) =
                fnv_game::oblivion_quests_dlc::dispatch_orrery_console_activate(game, current_day)?;
            Some(format!("Orrery granted power: {power_name}"))
        }
        OblivionM2WorldEvent::SpellTome {
            tome_form,
            spell_form,
        } => {
            let learned = fnv_game::oblivion_quests_dlc::dispatch_spell_tome_read(
                game, tome_form, spell_form,
            )?;
            Some(format!("Spell tome read (learned={learned})"))
        }
        OblivionM2WorldEvent::ThievesDenSkeletonDeath => {
            let cleared = fnv_game::oblivion_quests_dlc::dispatch_thieves_den_skeleton_kill(game);
            Some(format!("Thieves Den skeleton recorded (cleared={cleared})"))
        }
        OblivionM2WorldEvent::ThievesDenPlunderChest => {
            let gold = fnv_game::oblivion_quests_dlc::dispatch_thieves_den_plunder_collect(
                game,
                current_day,
            );
            Some(format!("Collected {gold} gold from pirate plunder"))
        }
        OblivionM2WorldEvent::DaedricShrine { prince } => {
            let (lvl, per) = game.player.oblivion.as_ref().map_or((1u16, 40i32), |o| {
                (
                    o.level.clamp(1, u32::from(u16::MAX)) as u16,
                    i32::from(o.attribute(OblivionAttribute::Personality)),
                )
            });
            let mq08 = game.quest_state(fnv_game::oblivion_gates::QUST_MQ08);
            let mq08_started = mq08.running || mq08.stages_done.iter().any(|&s| s >= 10);
            let check = fnv_game::oblivion_quests_dlc::dispatch_shrine_activation(
                game,
                prince,
                lvl,
                per,
                game_hour,
                mq08_started,
                &std::collections::BTreeSet::new(),
            )?;
            Some(format!("Shrine {prince:?}: {check:?}"))
        }
        OblivionM2WorldEvent::HorseArmor { slot, kind } => {
            let mounted = game.oblivion_scripts.last_ridden_horse;
            let applied = fnv_game::oblivion_quests_dlc::dispatch_horse_armor_apply(
                game, slot, kind, 2,
            )?;
            // Keep the placed horse reference as the mount identity.
            if let Some(reference) = mounted {
                game.oblivion_scripts.last_ridden_horse = Some(reference);
                if let Some(mut horse) = game.oblivion_world.horses.remove(&applied.0) {
                    horse.form_id = reference;
                    game.oblivion_world.horses.insert(reference, horse);
                }
            }
            Some(format!(
                "Horse armor applied (crea=0x{:08X}, mult={:.2})",
                applied.0 .0, applied.1
            ))
        }
        OblivionM2WorldEvent::FrostcragAtronachAltar => {
            let (cell,mut pos) = game.world.get(FormId::PLAYER_REF).ok().map(|p|(p.cell,p.pos))?;
            pos[0] += 96.;
            let mut tower = std::mem::take(&mut game.oblivion_world.dlc.frostcrag);
            let prior = tower.active_atronach;
            let summoned = [(AtronachKind::Flame,0x33675),(AtronachKind::Frost,0x22e5b),(AtronachKind::Storm,0x3369f)]
                .into_iter().find(|&(kind,salt)|summon_frostcrag_atronach(game,&mut tower,kind,FormId(salt)));
            if let Some((kind,salt)) = summoned {
                let spawned = kind.creature_form_id().resolve_in(game.data)
                    .and_then(|base| game.world.place(base,cell,pos,[0.;3],1).ok());
                if spawned.is_none() {
                    let _ = game.world.add_item(FormId::PLAYER_REF,FormId(salt),FROSTCRAG_ATRONACH_SALT_COST);
                    tower.active_atronach = prior;
                    game.oblivion_world.dlc.frostcrag = tower;
                    return None;
                }
            }
            game.oblivion_world.dlc.frostcrag = tower;
            summoned.map(|(kind,_)|format!("Summoned {kind:?} atronach"))
        }
        OblivionM2WorldEvent::FrostcragAlchemyStation => {
            let eff = fnv_game::oblivion_quests_dlc::brewing_alchemy_skill_on_game(
                game,
                game.player
                    .oblivion
                    .as_ref()
                    .map_or(15, |o| o.skill(OblivionSkill::Alchemy)),
                0,
                game.oblivion_world.dlc.frostcrag.alchemy_buff_active,
            )?;
            Some(format!("Frostcrag Alchemy Station active (skill={eff})"))
        }
        OblivionM2WorldEvent::BattlehornDwemerForge => {
            game.oblivion_world.dlc.battlehorn.forge_buff_active.then(||format!("Armorer +{BATTLEHORN_ARMORER_BUFF_AMOUNT}"))
        }
        OblivionM2WorldEvent::VileLairFontOfRenewal => {
            let salts = INGR_PURGEBLOOD_SALTS.resolve_in(game.data)?;
            let mut lair = std::mem::take(&mut game.oblivion_world.dlc.vile_lair);
            let cured = use_font_of_renewal(game,&mut lair,salts);
            game.oblivion_world.dlc.vile_lair = lair;
            cured.then(||"Vampirism cured".into())
        }
        OblivionM2WorldEvent::VileLairShrineOfSithis => {
            let ichor = MISC_ICHOR_OF_SITHIS.resolve_in(game.data)?;
            let mut lair = std::mem::take(&mut game.oblivion_world.dlc.vile_lair);
            let blessing = pray_shrine_of_sithis(game,&mut lair,ichor,current_day);
            game.oblivion_world.dlc.vile_lair = lair;
            blessing.map(|_|"Blessing of Sithis".into())
        }
        OblivionM2WorldEvent::MehrunesRazorBeatingHeart => {
            let eff = fnv_game::oblivion_quests_dlc::consume_beating_heart_on_game(game)?;
            Some(format!("Beating Heart consumed (+{} infamy)", eff.infamy_gain))
        }
        OblivionM2WorldEvent::ShiveringIslesObelisk { obelisk_ref } => {
            let hearts = game
                .oblivion_world
                .dlc
                .shivering_isles
                .obelisk_hearts
                .get(&obelisk_ref)
                .copied()
                .unwrap_or(0);
            Some(format!("Obelisk of Order ({hearts} hearts inserted)"))
        }
    }
}

type MountedHorseRig = (
    Entity,
    &'static ActorRig,
    &'static GlobalTransform,
    &'static ChildOf,
    &'static mut Transform,
    &'static mut Locomotion,
    Option<&'static mut nvf_assets::anim_play::BlendPlayer>,
);

/// Binds `OblivionHorseMountState` to the live spawned horse `ActorRig` entity (`Bip02 Spine1` /
/// `Bip02 Pelvis`), drives horse `Transform`, `Locomotion`, and `active_kf` playback from
/// `MoveIntent`, attaches verified `DLCHorseArmor.bsa` NIFs when armored, and seats
/// `Player::feet` on the saddle bone.
#[allow(clippy::too_many_arguments)]
fn sync_oblivion_horse_mount(
    mut commands: Commands,
    time: Res<Time>,
    mut horse: ResMut<OblivionHorseMountState>,
    mut player: Option<ResMut<Player>>,
    intent: Option<Res<MoveIntent>>,
    script: Option<Res<ScriptState>>,
    mut phys: Option<ResMut<PhysState>>,
    mut sim: Option<ResMut<SimState>>,
    mut parts: Option<ResMut<nvf_assets::actor::ActorParts>>,
    mut models: ModelCtx,
    mut horses: Query<MountedHorseRig>,
    bones_gt: Query<&GlobalTransform>,
    armor_vis: Query<Entity, With<OblivionHorseArmorVisual>>,
    mut clip_cache: Local<HorseClipCache>,
    mut kf_phase: Local<f32>,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    if !horse.mounted {
        for e in armor_vis.iter() {
            commands.entity(e).despawn();
        }
        horse.armor_attached_entity = None;
        return;
    }
    let Some(target_ref) = horse.mount_form_id else {
        return;
    };
    use fnv_game::oblivion_dlc::{ArmoredHorseSlot, HorseArmorKind};
    let kind = script.as_deref().and_then(|s| s.rt.as_ref()).and_then(|rt| {
        let base = sim.as_deref()?.refs.get(FormId(target_ref))?.base;
        let slot = ArmoredHorseSlot::from_form_id(rt.game.data,base)?;
        rt.game.oblivion_world.dlc.horse_armor.equipped_armor.get(&slot)
    });
    horse.armor_kind = match kind {
        Some(HorseArmorKind::Elven) => OblivionHorseArmorKind::Elven,
        Some(HorseArmorKind::Steel) => OblivionHorseArmorKind::Steel,
        None => OblivionHorseArmorKind::None,
    };
    let dt = time.delta_secs().max(0.0);

    // Bind live ActorRig entity & real Bip02 Spine1 / Bip02 Pelvis bone entity.
    let mut saddle_game_pos: Option<[f32; 3]> = None;
    let player_speed = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
        .map_or(40u8, |o| o.attribute(OblivionAttribute::Speed));
    let speed_mult = horse
        .horse_state
        .as_ref()
        .map_or(1.5, |hs| horse_effective_speed(hs, player_speed));

    for (entity, rig, global, parent, mut tr, mut loco, mut blend_player) in horses.iter_mut() {
        if rig.reference != target_ref {
            continue;
        }
        horse.mounted_entity = Some(entity);
        let bone_names: Vec<&str> = rig
            .skel
            .names
            .iter()
            .filter_map(|n| n.as_deref())
            .collect();
        let chosen_bone = resolve_horse_attach_bone(&bone_names);
        horse.attach_bone = chosen_bone;
        let bone_idx = rig
            .skel
            .names
            .iter()
            .position(|n| n.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(chosen_bone)));
        horse.attach_bone_entity = bone_idx.and_then(|idx| rig.nodes.get(idx).copied());

        // Attach DLCHorseArmor NIFs onto the live horse entity if armored.
        if let Some(armor_nifs) = horse_armor_nifs(horse.armor_kind) {
            if horse.armor_attached_entity.is_none() {
                if let Some(pm) = models.model(armor_nifs.body) {
                    let holder = commands
                        .spawn((
                            Name::new("OblivionHorseArmor"),
                            OblivionHorseArmorVisual,
                            Transform::IDENTITY,
                            Visibility::Inherited,
                            ChildOf(entity),
                        ))
                        .id();
                    let _ = crate::shot_fx::spawn_model(&mut commands, holder, &pm, Transform::IDENTITY);
                    if let Some(bridle_pm) = models.model(armor_nifs.bridle) {
                        let _ = crate::shot_fx::spawn_model(
                            &mut commands,
                            holder,
                            &bridle_pm,
                            Transform::IDENTITY,
                        );
                    }
                    horse.armor_attached_entity = Some(holder);
                }
            }
        }

        let Ok(cell) = bones_gt.get(parent.parent()) else { continue };
        let mut game_pos = space::to_game(global.translation());
        // Drive horse forward/backward/turn from player MoveIntent & heading.
        if let Some(mi) = intent.as_deref() {
            let heading = player.as_deref().map_or(0.0, |p| p.heading);
            let fwd_input = mi.forward.clamp(-1.0, 1.0);
            let run_scale = if mi.walk { 0.45 } else { 1.0 };
            let effective_ratio = fwd_input * run_scale;
            horse.speed_ratio = effective_ratio;
            horse.airborne = mi.jump;
            horse.active_kf = horse_locomotion_kf(horse.speed_ratio, horse.airborne, horse.swimming);

            let horse_speed_units = 260.0 * speed_mult * effective_ratio;
            if horse_speed_units.abs() > 0.1 && dt > 0.0 {
                let desired = [
                    game_pos[0] + heading.sin() * horse_speed_units * dt,
                    game_pos[1] + heading.cos() * horse_speed_units * dt,
                    game_pos[2],
                ];
                // Collision-safe swept mounted motion via `fnv_phys::Queries::sweep_capsule`.
                let safe_pos = if let Some(ph) = phys.as_deref_mut() {
                    let filter = fnv_phys::Filter {
                        no_actors: true,
                        ..Default::default()
                    };
                    if let Some(hit) = ph.world.queries().sweep_capsule(game_pos, desired, 28.0, 96.0, &filter) {
                        let frac = (hit.fraction - 0.05).clamp(0.0, 1.0);
                        [
                            game_pos[0] + (desired[0] - game_pos[0]) * frac,
                            game_pos[1] + (desired[1] - game_pos[1]) * frac,
                            game_pos[2] + (desired[2] - game_pos[2]) * frac,
                        ]
                    } else {
                        desired
                    }
                } else {
                    desired
                };
                game_pos = safe_pos;
                if let Some(s) = sim.as_deref_mut() {
                    if let Ok(hw) = s.world.get(FormId(target_ref)) {
                        hw.pos = game_pos;
                        hw.rot[2] = heading;
                    }
                }
            }
            set_cell_actor_pose(&mut tr, cell, game_pos, heading);
            loco.velocity = [0.0, horse_speed_units];
            loco.turn = -mi.right * 1.6;
            loco.in_air = horse.airborne;
            let _ = loco.set_swimming(horse.swimming);

            // Wire resolved `horse.active_kf` clip onto the live horse BlendPlayer.
            if let Some(ref mut bp) = blend_player {
                let kf_path = horse.active_kf;
                let key = (rig.base, kf_path);
                let bound_opt = if let Some(cached) = clip_cache.get(&key) {
                    cached.clone()
                } else {
                    let loaded = parts.as_deref_mut().and_then(|cache| {
                        let mut ctx = nvf_assets::actor::ActorCtx {
                            cache,
                            models: &mut models,
                        };
                        nvf_assets::actor::ClipSource::clip(&mut ctx, kf_path).map(|clip| {
                            std::sync::Arc::new(nvf_assets::actor::bind_clip(&rig.skel, clip))
                        })
                    });
                    clip_cache.insert(key, loaded.clone());
                    loaded
                };
                if let Some(bound) = bound_opt {
                    let len = bound.clip.length().max(0.01);
                    *kf_phase = (*kf_phase + dt * (0.6 + effective_ratio.abs() * 0.8)) % len;
                    let slot = bp.layers.len().saturating_sub(1);
                    if slot >= 2 {
                        bp.layers[slot] = Some(nvf_assets::anim_play::Layer {
                            clip: bound,
                            phase: *kf_phase,
                            weight: 1.0,
                        });
                    }
                }
            }
        }

        // Compute rider saddle coordinates from live Bip02 Spine1 bone GlobalTransform.
        if let Some(bone_e) = horse.attach_bone_entity {
            if let Ok(gt) = bones_gt.get(bone_e) {
                saddle_game_pos = Some(space::to_game(gt.translation()));
            }
        }
        if saddle_game_pos.is_none() {
            let mut fallback = game_pos;
            fallback[2] += 92.0;
            saddle_game_pos = Some(fallback);
        }
        break;
    }

    if let (Some(saddle), Some(p)) = (saddle_game_pos, player.as_deref_mut()) {
        p.feet = saddle;
        if let Some(s) = sim.as_deref_mut() {
            if let Ok(pw) = s.world.get(FormId::PLAYER_REF) {
                pw.pos = saddle;
            }
        }
    }
}


fn tome_spell(wd: &WorldData, book: FormId) -> Option<FormId> {
    let mut id = book.0;
    for (source, field, target) in [(b"BOOK", b"SCRI", b"SCPT"), (b"SCPT", b"SCRO", b"SPEL")] {
        let (plugin, record) = wd.lo.winner(id)?;
        if &record.header.sig != source {
            return None;
        }
        let index = wd.lo.plugins.iter().position(|p| std::ptr::eq(p, plugin))?;
        let mut found = None;
        let _ = record.visit_subrecords(|sig, bytes| {
            if sig == field && bytes.len() == 4 {
                let local = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                found = found.or_else(|| {
                    wd.lo.to_global(index, local).filter(|g| {
                        wd.lo
                            .winner(*g)
                            .is_some_and(|(_, r)| &r.header.sig == target)
                    })
                });
            }
        });
        id = found?;
    }
    Some(FormId(id))
}

#[derive(Default)]
struct ContactCache {
    cell: Option<u32>,
    positions: std::collections::BTreeMap<FormId, [f32; 3]>,
    doors: std::collections::BTreeMap<FormId, bool>,
    fixtures: Vec<(FormId, FormId, [f32; 3], f32)>,
}

#[derive(bevy::ecs::system::SystemParam)]
struct LiveWorld<'w, 's> {
    player: Option<Res<'w, Player>>,
    wd: Option<Res<'w, WorldData>>,
    sim: Option<ResMut<'w, SimState>>,
    script: Option<ResMut<'w, ScriptState>>,
    actors: Query<'w, 's, (&'static ActorRig, &'static GlobalTransform)>,
    objects: ResMut<'w, OblivionInteractablesState>,
}

fn tick_live_contacts(
    gate: OblivionPlayGate,
    time: Res<Time>,
    mut cache: Local<ContactCache>,
    loc: Option<Res<Location>>,
    live: LiveWorld,
    mut doors: Option<ResMut<nvf_play::doors::Doors>>,
    mut sound: MessageWriter<nvf_play::sfx::PlaySound>,
) {
    let LiveWorld { player, wd, sim, script, actors, mut objects } = live;
    use fnv_game::oblivion_dlc::*;
    if !nvf_assets::data::oblivion_game() || !gate.is_playing() {
        return;
    }
    let (Some(loc), Some(player), Some(wd), Some(mut sim), Some(mut script)) =
        (loc, player, wd, sim, script)
    else {
        return;
    };
    let Some(rt) = script.rt.as_mut() else { return };
    let ops = &rt.game.oblivion_scripts;
    apply_script_objects(ops, &mut cache.doors, &mut sim.world, |id, open| {
        if let Some(d) = doors.as_deref_mut() {
            d.set_open(id.0, open);
        }
    });
    let cell = loc.interior.or_else(|| {
        wd.index
            .worldspaces
            .get(&loc.world)?
            .grid
            .get(&fnv_world::cell_of(player.feet[0], player.feet[1]))
            .copied()
    });
    if cache.cell != cell {
        cache.cell = cell;
        cache.positions.clear();
        cache.fixtures.clear();
        let alchemy = ACTI_FROSTCRAG_ALCHEMY_STATION.resolve_in(rt.game.data);
        let forge = ACTI_BATTLEHORN_DWEMER_FORGE.resolve_in(rt.game.data);
        if let Some(c) = cell.and_then(|id| wd.index.cells.get(&id)) {
            for &raw in &c.refs {
                let id = FormId(raw);
                let Some(r) = sim.refs.get(id) else { continue };
                let is_trip_or_trap = trap_sound(r.base).is_some()
                    || classify_oblivion_tripwire_or_trap(
                        r.base,
                        record_edid_and_model(Some(&wd), r.base).0.as_deref(),
                    )
                    .is_some();
                if Some(r.base) == alchemy || Some(r.base) == forge || is_trip_or_trap {
                    cache
                        .fixtures
                        .push((id, r.base, r.pos, r.scale.unwrap_or(1.)));
                }
            }
        }
    }
    let mut positions = std::collections::BTreeMap::from([(FormId::PLAYER_REF, player.feet)]);
    if cache.fixtures.is_empty() {
        cache.positions.clear();
        nvf_play::script::with_world(rt, &mut sim, |rt| {
            tick_live_dlc(&mut rt.game, time.delta_secs(), f32::INFINITY, f32::INFINITY);
        });
        return;
    }
    for (rig, t) in &actors {
        let id = FormId(rig.reference);
        if id != FormId::PLAYER_REF
            && sim.world.is_enabled(id).unwrap_or(false)
            && sim
                .world
                .peek(id)
                .and_then(|r| r.cell)
                .or_else(|| sim.refs.get(id)?.cell)
                .is_none_or(|c| Some(c.0) == cell)
        {
            positions.insert(id, space::to_game(t.translation()));
        }
    }
    let (mut alchemy, mut forge) = (f32::INFINITY, f32::INFINITY);
    let mut hits = Vec::new();
    let mut anim_triggers: Vec<(FormId, &'static str)> = Vec::new();
    let mut script_triggers: Vec<(FormId, FormId)> = Vec::new();
    let mut activate_links: Vec<(FormId, FormId)> = Vec::new();
    for &(id, base, pos, scale) in &cache.fixtures {
        if !sim.world.is_enabled(id).unwrap_or(false) {
            continue;
        }
        let center = sim.world.peek(id).map_or(pos, |r| r.pos);
        let distance = Vec3::from(center).distance(player.feet.into());
        let cave_trap = classify_oblivion_tripwire_or_trap(
            base,
            record_edid_and_model(Some(&wd), base).0.as_deref(),
        );
        let Some((name, sfx, radius)) =
            trap_sound(base).or_else(|| cave_trap.map(|(_, n, s, r)| (n, s, r)))
        else {
            if ACTI_FROSTCRAG_ALCHEMY_STATION.matches(rt.game.data, base) {
                alchemy = alchemy.min(distance);
            } else {
                forge = forge.min(distance);
            }
            continue;
        };
        let is_trigger = name == "PressurePlate"
            || cave_trap.is_some_and(|(k, _, _, _)| {
                matches!(
                    k,
                    OblivionCaveTrapKind::Tripwire | OblivionCaveTrapKind::PressurePlate
                )
            });
        let is_tripwire = cave_trap
            .is_some_and(|(k, _, _, _)| k == OblivionCaveTrapKind::Tripwire);
        let trap = objects.traps.entry(id).or_insert_with(|| {
            AyleidTrapState::new(
                classify_ayleid_trap_kind(Some(name), None),
                if is_trigger { 0.0 } else { 35.0 },
                if is_tripwire { 9999.0 } else { 5.0 },
            )
        });
        if !trap.armed {
            continue;
        }
        let mut fired_by: Option<FormId> = None;
        let mut damage = None;
        for (&actor, &feet) in &positions {
            if enters_trap(
                cache.positions.get(&actor).copied(),
                feet,
                center,
                radius * scale,
            ) {
                if fired_by.is_none() {
                    fired_by = Some(actor);
                    damage = trap.trigger();
                }
                if let Some(dmg) = damage.filter(|&d| d > 0.0) {
                    hits.push((actor, dmg));
                }
            }
        }
        if let Some(actor) = fired_by {
            sound.write(nvf_play::sfx::PlaySound {
                sound: FormId(sfx),
                at: Some(center),
            });
            if is_trigger {
                // Dungeon tripwires & pressure plates (`CGTrigTripwire01`, `*TrigPressurePlate*`):
                // animate the trigger (`PlayGroup Forward`), fire `OnTrigger` for its script, and
                // daisy-chain its `XESP` linked boulder/log/mace traps (`PlayGroup Unequip` +
                // `OnActivate`) so hanging maces, falling boulders, and rolling logs release
                // into real Rapier physics!
                script_triggers.push((id, actor));
                anim_triggers.push((id, "Forward"));
                let mut cur = id;
                let mut visited = std::collections::BTreeSet::from([id]);
                for _ in 0..6 {
                    let Some(parent_ref) = sim
                        .world
                        .enable_parent(cur)
                        .map(|p| p.reference)
                        .filter(|p| p.0 != 0 && visited.insert(*p))
                    else {
                        break;
                    };
                    let linked_center = sim
                        .world
                        .peek(parent_ref)
                        .map(|r| r.pos)
                        .or_else(|| sim.refs.get(parent_ref).map(|r| r.pos))
                        .unwrap_or(center);
                    activate_links.push((parent_ref, id));
                    anim_triggers.push((parent_ref, "Unequip"));
                    sound.write(nvf_play::sfx::PlaySound {
                        sound: FormId(0x0008_4A96),
                        at: Some(linked_center),
                    });
                    cur = parent_ref;
                }
            } else if cave_trap.is_some() {
                anim_triggers.push((id, "Unequip"));
            }
        }
    }
    cache.positions = positions;
    nvf_play::script::with_world(rt, &mut sim, |rt| {
        for (trip_ref, actor) in script_triggers {
            rt.game.ref_event(
                trip_ref,
                fnv_game::game::event::ON_TRIGGER,
                Some(fnv_script::vm::Value::Ref(actor.0)),
                Some(actor),
            );
        }
        for (trap_ref, trigger_ref) in activate_links {
            rt.game.ref_event(
                trap_ref,
                fnv_game::game::event::ON_ACTIVATE,
                Some(fnv_script::vm::Value::Ref(trigger_ref.0)),
                Some(trigger_ref),
            );
        }
        for (target_ref, group_name) in anim_triggers {
            let group = rt
                .game
                .anim_group_code(group_name)
                .unwrap_or(if group_name.eq_ignore_ascii_case("Unequip") {
                    26
                } else {
                    2
                });
            rt.game.ask_anim(fnv_game::anims::AnimRequest {
                on: target_ref,
                group,
                name: Some(group_name.to_string()),
                start: fnv_game::anims::Start::Immediate,
            });
        }
        for (actor, damage) in hits {
            if actor == FormId::PLAYER_REF {
                let o = rt.game.player.oblivion.get_or_insert_with(Default::default);
                o.health = (o.health - damage).max(0.);
            } else {
                rt.game.hit(actor, f64::from(damage), Default::default());
            }
        }
        tick_live_dlc(&mut rt.game, time.delta_secs(), alchemy, forge);
    });
}

// Oblivion.esm ACTI and SOUN pairs. Radii are in game units.
fn trap_sound(base: FormId) -> Option<(&'static str, u32, f32)> {
    match base.0 {
        0x4bc6e | 0x715f6 | 0x6b6e8 => Some(("PressurePlate", 0xf25, 48.)),
        0x4bc6c | 0x4bc70 | 0x4cae0 | 0x4cae2 | 0x5202a | 0x67ea2 => {
            Some(("SwingBlade", 0x84a96, 100.))
        }
        0x4bc6a | 0x4bc72 | 0x4cae7 => Some(("SpikePit", 0x18ae2f, 96.)),
        0x345f1 | 0x4cadd | 0x4cadf => Some(("GasEmitter", 0x97c11, 110.)),
        _ => None,
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct DlcEvents<'w, 's> {
    activated: MessageReader<'w, 's, nvf_play::world_sounds::Activated>,
    special: MessageReader<'w, 's, OblivionActivateEvent>,
    used: MessageReader<'w, 's, nvf_play::ItemUsed>,
    hits: MessageReader<'w, 's, nvf_play::combat::ActorHit>,
}

fn consume_dlc_events(
    mut book_serial: Local<Option<u64>>,
    events: DlcEvents,
    live: LiveWorld,
    sky: Option<Res<SkyState>>,
    mut hud: Option<ResMut<HudMessage>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
) {
    let LiveWorld { player, wd, sim, script, actors, mut objects } = live;
    let DlcEvents { mut activated, mut special, mut used, mut hits } = events;
    use fnv_game::{oblivion_dlc::*, oblivion_quests_dlc as quests};
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let (Some(mut script), Some(mut sim), Some(wd)) = (script, sim, wd) else {
        return;
    };
    let Some(rt) = script.rt.as_mut() else { return };
    let (day, hour) = sky
        .as_deref()
        .map_or((0., 12.), |s| (s.days_passed, s.hour));
    let mut refs = std::collections::BTreeMap::new();
    for event in activated.read() {
        let id = FormId(event.reference);
        if let Some(base) = sim
            .refs
            .get(id)
            .map(|r| r.base)
            .or_else(|| sim.world.peek(id).map(|s| s.base))
        {
            refs.insert(id, base);
        }
    }
    for event in special.read() {
        refs.insert(FormId(event.reference), FormId(event.base));
    }
    let mut items = std::collections::BTreeSet::new();
    let open = rt.game.open_book.as_ref();
    if *book_serial != open.map(|b| b.serial) {
        *book_serial = open.map(|b| b.serial);
        if let Some(book) = open.filter(|b| b.reference.is_none()) {
            items.insert(book.book);
        }
    }
    for event in used.read() {
        let item = FormId(event.item);
        dispatch_isles_event(&mut rt.game, IslesEvent::Used(item));
        items.insert(item);
    }
    for hit in hits.read() {
        if hit.died {
            if let Some(base) = sim.base_of(hit.form_id) {
                nvf_play::script::with_world(rt, &mut sim, |rt| {
                    dispatch_isles_event(&mut rt.game, IslesEvent::Killed(base));
                });
            }
        }
        if hit.by != Some(FormId::PLAYER_REF) || hit.weapon != Some(quests::SI_STAFF_OF_SHEOGORATH)
        {
            continue;
        }
        let Some(p) = player.as_deref() else { continue };
        let targets: Vec<_> = actors
            .iter()
            .filter(|(r, _)| r.reference != FormId::PLAYER_REF.0)
            .map(|(r, t)| {
                let actor = FormId(r.reference);
                quests::StaffTargetCandidate {
                    actor,
                    distance_ft: Vec3::from(space::to_game(t.translation())).distance(p.feet.into())
                        / 21.33,
                    is_actively_fighting: actor.0 == hit.form_id
                        || rt
                            .game
                            .awareness
                            .get(actor)
                            .is_some_and(|a| a.combat_target().is_some()),
                    is_immune_boss: matches!(r.base, 0x435a2..=0x435af),
                }
            })
            .collect();
        let mut staff = std::mem::take(&mut rt.game.oblivion_world.dlc.staff);
        quests::cast_staff_of_sheogorath_on_game(&rt.game, &mut staff, &targets);
        rt.game.oblivion_world.dlc.staff = staff;
    }
    // The book UI and activation can report the same read in one frame.
    refs.retain(|_,base| !items.contains(base));
    if refs.is_empty() && items.is_empty() {
        return;
    }
    let purchase = keys.as_deref().and_then(|k| {
        if k.pressed(KeyCode::ShiftLeft) {
            Some(HorseArmorKind::Steel)
        } else if k.pressed(KeyCode::ControlLeft) {
            Some(HorseArmorKind::Elven)
        } else {
            None
        }
    });
    nvf_play::script::with_world(rt, &mut sim, |rt| {
        let game = &mut rt.game;
        for (id, base) in refs.into_iter().chain(items.into_iter().map(|i| (i, i))) {
            let event = if base == NPC_SNAK_GRA_BURA {
                purchase_horse_armor(game, purchase)
            } else {
                resolve_m2_world_event(game, Some(&wd), base, id)
            };
            let msg = if let Some(event) = event {
                dispatch_oblivion_m2_world_hook(game, event, day, hour)
            } else if base == NPC_SNAK_GRA_BURA
                && purchase.is_none()
                && dlc_mod_index(game.data, PLUGIN_HORSE_ARMOR).is_some()
            {
                Some("Horse armor costs 500 gold. Hold left Shift for steel or left Ctrl for elven when speaking.".into())
            } else {
                let (edid, _) = record_edid_and_model(Some(&wd), base);
                fnv_game::oblivion_quests_dlc::dispatch_dlc_fixture(
                    game,
                    base,
                    edid.as_deref().unwrap_or_default(),
                    day,
                )
            };
            if let Some(msg) = msg {
                objects.last_activated_summary = Some(msg.clone());
                if let Some(h) = hud.as_deref_mut() {
                    h.show(msg);
                }
            }
        }
    });
}

fn purchase_horse_armor(
    game: &mut fnv_game::Game<'_>,
    kind: Option<fnv_game::oblivion_dlc::HorseArmorKind>,
) -> Option<OblivionM2WorldEvent> {
    use fnv_game::oblivion_dlc::*;
    let kind = kind?;
    dlc_mod_index(game.data, PLUGIN_HORSE_ARMOR)?;
    let horse = game.oblivion_scripts.last_ridden_horse?;
    if !game.oblivion_scripts.owned_horses.contains(&horse) {
        return None;
    }
    let base = game.world.get(horse).map_or(horse, |s| s.base);
    let slot = ArmoredHorseSlot::from_form_id(game.data, base)?;
    let gold = fnv_game::oblivion_scripts::GOLD_001;
    if game
        .oblivion_world
        .dlc
        .horse_armor
        .equipped_armor
        .get(&slot)
        == Some(&kind)
        || game.world.item_count(FormId::PLAYER_REF, gold).ok()? < 500
    {
        return None;
    }
    game.world.remove_item(FormId::PLAYER_REF, gold, 500).ok()?;
    Some(OblivionM2WorldEvent::HorseArmor { slot, kind })
}
