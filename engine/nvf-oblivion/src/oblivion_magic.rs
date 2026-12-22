//! Native Oblivion (TES4) magic, alchemy, enchanting, summon, and bound-gear runtime plugin.
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. When running Fallout:
//! New Vegas or TTW, every system in this plugin is idle and mutates nothing.
//!
//! Asset provenance (all verified in `obl-w7-asset-manifest.md`):
//! - Every `.kf` spellcasting clip path comes from
//!   [`fnv_combat::oblivion::spell_cast_anim_path`] (`castself.kf`, `casttouch.kf`,
//!   `casttarget.kf`, and `onehandcast*.kf` for `_1stperson` and `_male`).
//! - Every spell projectile and impact references real `MGEF.MODL` NIFs under
//!   `meshes\magiceffects\*.nif` (zero synthetic mesh primitives).
//! - Every `EFSH` visual request carries real DDS fill/edge textures and colors
//!   from `OblivionMagicData::effect_shaders`.
//! - Every Conjuration summon references a real `CREA`, `NPC_`, or `LVLC`-resolved
//!   record and scans the creature's VFS folder for `.kf` clips when `KFFZ` is empty.
//! - Every Bound weapon/armor equips a real Daedric `WEAP`/`ARMO` NIF and
//!   auto-unequips/vanishes cleanly on expiry.
//! - Every SFX request emits an exact `sound\fx\...` `.wav` path (`sound\fx\spl\*.wav`,
//!   `sound\fx\itm\itm_potion_down.wav`, `sound\fx\spl\spl_poison_cast.wav`).

use std::collections::{BTreeMap, HashMap};

use bevy::prelude::*;
use fnv_combat::oblivion::{
    difficulty_damage_mult_with_gmst, spell_cast_anim_path, AnimPerspective, DamageSourceKind,
    F_DIFFICULTY_DAMAGE_MULT, SpellCastRange,
};
use fnv_game::oblivion_magic::{
    apply_feather_capped, armor_spell_effectiveness, capture_soul, cast_spell, cast_staff,
    execute_effect, recharge_weapon_with_gem, resolve_delivery, spell_dominant_school_and_base_cost,
    use_varla_stone, use_welkynd_stone, ActiveBoundItem, ActiveEffectRevert,
    ActiveEffectSourceKind, BirthsignKind, BoundSlot, CastDelivery, CastError, CastOutcome,
    DrinkPotionOutcome, EffectActorSnapshot, EffectExecOutcome, EffectItemDef, EffectShaderDef,
    EnchantmentDef, EnchantmentType, IncomingEffectOutcome, InventorySoulGem, MagicAiEvent,
    MagicSchool, OblivionMagicData, OblivionMagicEffectDef, OblivionMagicState, PlayableRace,
    PoisonHitOutcome, PotionDef, PotionError, RechargeOutcome, ResistKind, SoulLevel,
    SoulTrapResult, SpellDef, SpellType, SummonTargetKind, POISON_APPLY_SOUND_VFS,
    POTION_DRINK_SOUND_VFS,
};
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_phys::{Filter, Owner};
use fnv_sim::FormId;

use nvf_play::combat::{apply_hit, ActorHit, CombatStats, HitFeedback};
use nvf_play::control::{PlayerControl, Pov};
use nvf_play::hitvol::HitVolumes;
use nvf_play::activate::HudMessage;
use nvf_play::phys::PhysState;
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use nvf_play::{PlaySet, PlayState, PlayWorld};

/// Maximum lifetime (seconds) for an unresolved in-flight spell projectile.
/// `[design]`
pub const MAX_PROJECTILE_LIFETIME_SECS: f32 = 10.0;

/// Verified flat `sound\fx\spl\` cast fallback paths when a record omits `SOUN`.
/// `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`
pub const fn school_cast_sfx(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"sound\fx\spl\spl_alteration_cast.wav",
        MagicSchool::Conjuration => r"sound\fx\spl\spl_conjuration_cast.wav",
        MagicSchool::Destruction => r"sound\fx\spl\spl_destruction_cast.wav",
        MagicSchool::Illusion => r"sound\fx\spl\spl_illusion_cast.wav",
        MagicSchool::Mysticism => r"sound\fx\spl\spl_mysticism_cast.wav",
        MagicSchool::Restoration => r"sound\fx\spl\spl_restoration_cast.wav",
    }
}

/// Verified flat `sound\fx\spl\` bolt/travel fallback paths when a record omits `SOUN`.
/// `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`
pub const fn school_bolt_sfx(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"sound\fx\spl\spl_alteration_travel_lp.wav",
        MagicSchool::Conjuration => r"sound\fx\spl\spl_conjuration_travel_lp.wav",
        MagicSchool::Destruction => r"sound\fx\spl\spl_destruction_travel_lp.wav",
        MagicSchool::Illusion => r"sound\fx\spl\spl_illusion_travel_lp.wav",
        MagicSchool::Mysticism => r"sound\fx\spl\spl_mysticism_travel_lp.wav",
        MagicSchool::Restoration => r"sound\fx\spl\spl_restoration_travel_lp.wav",
    }
}

/// Verified flat `sound\fx\spl\` hit fallback paths when a record omits `SOUN`.
/// `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`
pub const fn school_hit_sfx(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"sound\fx\spl\spl_alteration_hit.wav",
        MagicSchool::Conjuration => r"sound\fx\spl\spl_conjuration_hit.wav",
        MagicSchool::Destruction => r"sound\fx\spl\spl_destruction_hit.wav",
        MagicSchool::Illusion => r"sound\fx\spl\spl_illusion_hit.wav",
        MagicSchool::Mysticism => r"sound\fx\spl\spl_mysticism_hit.wav",
        MagicSchool::Restoration => r"sound\fx\spl\spl_restoration_hit.wav",
    }
}

/// Verified flat `sound\fx\spl\fail\` fail fallback paths.
/// `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`
pub const fn school_fail_sfx(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"sound\fx\spl\fail\spl_alteration_fail.wav",
        MagicSchool::Conjuration => r"sound\fx\spl\fail\spl_conjuration_fail.wav",
        MagicSchool::Destruction => r"sound\fx\spl\fail\spl_destruction_fail.wav",
        MagicSchool::Illusion => r"sound\fx\spl\fail\spl_illusion_fail.wav",
        MagicSchool::Mysticism => r"sound\fx\spl\fail\spl_mysticism_fail.wav",
        MagicSchool::Restoration => r"sound\fx\spl\fail\spl_restoration_fail.wav",
    }
}

/// Verified `meshes\magiceffects\*.nif` fallback paths when a record omits `MODL`.
/// `[observed: Oblivion - Meshes.bsa / obl-w7-asset-manifest.md]`
pub const fn school_effect_nif(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"meshes\magiceffects\alteration.nif",
        MagicSchool::Conjuration => r"meshes\magiceffects\conjuration.nif",
        MagicSchool::Destruction => r"meshes\magiceffects\destruction.nif",
        MagicSchool::Illusion => r"meshes\magiceffects\illusion.nif",
        MagicSchool::Mysticism => r"meshes\magiceffects\mysticism.nif",
        MagicSchool::Restoration => r"meshes\magiceffects\restoration.nif",
    }
}

/// Verified poison hit and fail SFX paths `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`.
pub const POISON_HIT_SOUND_VFS: &str = r"sound\fx\spl\spl_poison_hit.wav";
pub const POISON_FAIL_SOUND_VFS: &str = r"sound\fx\spl\fail\spl_poison_fail.wav";
pub const SPELL_EQUIP_SOUND_VFS: &str = r"sound\fx\spl\spl_equip.wav";

/// Maps `CastDelivery` to the matching `fnv_combat::oblivion::SpellCastRange`.
pub const fn cast_range_for_delivery(delivery: CastDelivery) -> SpellCastRange {
    match delivery {
        CastDelivery::OnSelf => SpellCastRange::SelfCast,
        CastDelivery::OnTouch => SpellCastRange::Touch,
        CastDelivery::OnTarget => SpellCastRange::Target,
    }
}

/// Extracts the parent lowercase VFS folder (with trailing `\`) for a model path.
pub fn vfs_parent_folder(model_path: &str) -> String {
    let norm = model_path.replace('/', "\\").to_ascii_lowercase();
    let trimmed = norm.trim_start_matches('\\');
    match trimmed.rfind('\\') {
        Some(idx) => trimmed[..=idx].to_owned(),
        None => String::new(),
    }
}

/// Scans a creature's VFS folder for `.kf` animation clips (used when `KFFZ` is empty,
/// as on 28 of 33 Oblivion summon `CREA` records).
pub fn scan_creature_kf_clips(vfs: &fnv_vfs::Vfs, anim_folder: &str) -> Vec<String> {
    let folder = anim_folder.replace('/', "\\").to_ascii_lowercase();
    let prefix = if folder.ends_with('\\') {
        folder
    } else if folder.is_empty() {
        return Vec::new();
    } else {
        format!("{folder}\\")
    };
    let mut clips = vfs.paths(|p| {
        let lower = p.replace('/', "\\").to_ascii_lowercase();
        lower.starts_with(&prefix) && lower.ends_with(".kf")
    });
    clips.sort();
    clips
}

/// Resolves the animation folder for a summon target (`_male` for `NPC_` summons,
/// parent directory of `model_path` for `CREA` / resolved `LVLC`).
pub fn resolve_summon_anim_folder(kind: SummonTargetKind, model_path: &str) -> String {
    match kind {
        SummonTargetKind::Npc => format!("{}\\", AnimPerspective::ThirdPerson.folder()),
        SummonTargetKind::Creature | SummonTargetKind::LeveledCreature => {
            vfs_parent_folder(model_path)
        }
    }
}

// ---- Engine Message Queues (Zero Synthetic Primitives) -----------------------

/// Triggers a real Oblivion casting `.kf` clip and casting SFX (`sound\fx\spl\`).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionSpellCastRequest {
    pub caster: FormId,
    pub spell_id: FormId,
    pub school: MagicSchool,
    pub delivery: CastDelivery,
    pub perspective: AnimPerspective,
    pub clip_path: &'static str,
    pub cast_sound_path: String,
    pub magicka_cost: f32,
}

/// Requests spawning a real `MGEF.MODL` projectile NIF from `meshes\magiceffects\`.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionMagicProjectileSpawn {
    pub projectile_id: u64,
    pub caster: FormId,
    pub spell_id: FormId,
    pub effect_sig: [u8; 4],
    pub school: MagicSchool,
    pub delivery: CastDelivery,
    /// Verified `MGEF.MODL` NIF path (never a synthetic mesh primitive).
    pub nif_path: String,
    pub origin: [f32; 3],
    pub velocity: [f32; 3],
    pub area_radius: f32,
    pub bolt_sound_path: String,
    pub light_id: FormId,
}

/// Emitted when an `OnSelf`, `OnTouch`, or `OnTarget` magic effect lands on a target.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionMagicImpactEvent {
    pub caster: FormId,
    pub target: FormId,
    pub spell_id: FormId,
    pub position: [f32; 3],
    pub effect_sig: [u8; 4],
    pub school: MagicSchool,
    /// Verified hit/area `MGEF.MODL` NIF path (`meshes\magiceffects\*.nif`).
    pub nif_path: String,
    pub efsh: Option<EffectShaderDef>,
    pub hit_sound_path: String,
    pub area_sound_path: String,
    pub outcome: EffectExecOutcome,
}

/// Usage slot for an `EFSH` shader visual effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EfshUsage {
    Cast,
    Hit,
    Shield,
    EnchantedWeapon,
}

/// Requests rendering a real `EFSH` shader using verified DDS fill/edge textures.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionEfshVisualRequest {
    pub target: FormId,
    pub shader_id: FormId,
    pub usage: EfshUsage,
    pub fill_texture: String,
    pub edge_texture: String,
    pub fill_color: [u8; 4],
    pub edge_color: [u8; 4],
    pub duration_secs: f32,
}

/// Requests spawning a real animated `CREA`/`NPC_`/`LVLC` summon allied to `caster`.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionSummonSpawnRequest {
    pub caster: FormId,
    pub source_spell: FormId,
    pub target_kind: SummonTargetKind,
    pub target_form_id: FormId,
    pub target_edid: String,
    pub nif_path: String,
    pub anim_folder: String,
    /// Populated by scanning `anim_folder` in the VFS when `KFFZ` is empty.
    pub kf_clips: Vec<String>,
    pub allied_to_caster: bool,
    pub duration_secs: f32,
}

/// Requests despawning an expired or replaced Conjuration summon.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionSummonDespawnRequest {
    pub caster: FormId,
    pub source_spell: FormId,
    pub target_kind: SummonTargetKind,
    pub target_form_id: FormId,
    pub replaced_by_recast: bool,
}

/// Requests equipping a real Daedric `WEAP`/`ARMO` NIF for a Bound spell.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionBoundEquipRequest {
    pub caster: FormId,
    pub source_spell: FormId,
    pub slot: BoundSlot,
    pub item_form_id: FormId,
    pub item_edid: String,
    pub nif_paths: Vec<String>,
    pub duration_secs: f32,
}

/// Requests auto-unequipping and vanishing an expired Bound weapon/armor piece.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionBoundExpireRequest {
    pub caster: FormId,
    pub source_spell: FormId,
    pub slot: BoundSlot,
    pub item_form_id: FormId,
}

/// Logical category of an Oblivion magic audio request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MagicSfxKind {
    Cast,
    Bolt,
    Hit,
    Area,
    PotionDrink,
    PoisonApply,
    PoisonHit,
    Equip,
    Fail,
}

/// Requests playing an exact `sound\fx\...` `.wav` path.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionMagicSfxRequest {
    pub kind: MagicSfxKind,
    pub path: String,
    pub at: Option<[f32; 3]>,
}

/// Request to drink a potion (`ALCH`) through the 4-potion cap runtime (`M5`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionPotionDrinkRequest {
    pub potion_id: FormId,
}

/// Request to coat the equipped weapon with a 1-charge poison (`ALCH`) (`M5`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionPoisonApplyRequest {
    pub poison_id: FormId,
}

/// Request to recharge the equipped enchanted weapon with a filled soul gem (`M5`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionWeaponRechargeRequest {
    pub gem_index: usize,
}

/// Request to fire an equipped enchanted Staff (`C6` + `M5`).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionStaffCastRequest {
    pub origin: [f32; 3],
    pub look_dir: [f32; 3],
    pub perspective: AnimPerspective,
}

/// Persistent custom player-created Spell FormID base (outside `0xFE00_0000` light-plugin sentinel space).
pub const CUSTOM_SPELL_ID_BASE: u32 = 0xFD00_0001;
/// Persistent custom player-created Enchantment FormID base (outside `0xFE00_0000` light-plugin sentinel space).
pub const CUSTOM_ENCHANT_ID_BASE: u32 = 0xFD80_0001;
/// Current schema version for serialized custom Spellmaking/Enchanting definition tables.
pub const CUSTOM_DEFS_VERSION: u32 = 1;

/// Returns `true` when `id` belongs to the persistent custom Spell/Enchantment ID range (`0xFD00_0000..=0xFDFF_FFFF`).
#[inline]
pub const fn is_custom_magic_id(id: u32) -> bool {
    (id & 0xFF00_0000) == 0xFD00_0000
}

/// Live per-actor magic effect state tracked for NPCs & creatures (`M3`: Soul Trap,
/// Paralyze, Illusion mind-control, Reanimate, Disintegrate, drained resources/stats).
#[derive(Resource, Debug, Default, Clone)]
pub struct OblivionMagicActorEffects {
    /// Active Soul Trap timers on actors (`FormId -> remaining secs`).
    pub soul_trapped: HashMap<FormId, f32>,
    /// Active Paralyze timers on actors (`FormId -> remaining secs`).
    pub paralyzed: HashMap<FormId, f32>,
    /// Active Illusion / Turn Undead AI effect events (`FormId -> (MagicAiEvent, remaining secs)`).
    pub ai_effects: HashMap<FormId, (MagicAiEvent, f32)>,
    /// Remaining duration for target resource/attribute/skill delta maps (`FormId -> remaining secs`).
    pub target_resource_timers: HashMap<FormId, f32>,
    /// Cumulative drained/damaged Magicka offsets per NPC/creature target.
    pub target_magicka_delta: HashMap<FormId, f32>,
    /// Cumulative drained/damaged Fatigue offsets per NPC/creature target.
    pub target_fatigue_delta: HashMap<FormId, f32>,
    /// Active attribute modifier deltas per NPC/creature target (`av_code -> delta`).
    pub target_attribute_deltas: HashMap<FormId, BTreeMap<u16, f32>>,
    /// Active skill modifier deltas per NPC/creature target (`av_code -> delta`).
    pub target_skill_deltas: HashMap<FormId, BTreeMap<u16, f32>>,
    /// Pending Reanimate corpse targets (`FormId -> max_level`).
    pub pending_reanimates: Vec<(FormId, u32)>,
    /// Pending OBScript `SEFF` script-effect notifications `(spell_id, target_id)`.
    /// Populated only when immediate `ScriptState` dispatch was unavailable so
    /// `OnMagicEffectHit` fires exactly once per hit.
    pub pending_script_effects: Vec<(FormId, FormId)>,
}

impl OblivionMagicActorEffects {
    /// Refreshes the expiry timer for a target's resource/attribute/skill deltas.
    pub fn touch_target_resource_timer(&mut self, target: FormId, duration_secs: f32) {
        let dur = duration_secs.max(1.0);
        let entry = self.target_resource_timers.entry(target).or_insert(0.0);
        *entry = entry.max(dur);
    }

    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 || !dt_secs.is_finite() {
            return;
        }
        self.soul_trapped.retain(|_, rem| {
            *rem -= dt_secs;
            *rem > 0.0
        });
        self.paralyzed.retain(|_, rem| {
            *rem -= dt_secs;
            *rem > 0.0
        });
        self.ai_effects.retain(|_, (_, rem)| {
            *rem -= dt_secs;
            *rem > 0.0
        });
        let mut expired_targets = Vec::new();
        self.target_resource_timers.retain(|&fid, rem| {
            *rem -= dt_secs;
            if *rem <= 0.0 {
                expired_targets.push(fid);
                false
            } else {
                true
            }
        });
        for fid in expired_targets {
            self.target_magicka_delta.remove(&fid);
            self.target_fatigue_delta.remove(&fid);
            self.target_attribute_deltas.remove(&fid);
            self.target_skill_deltas.remove(&fid);
        }
        // Clean up any orphaned delta entries that never had a timer registered.
        let active_timers = &self.target_resource_timers;
        self.target_magicka_delta.retain(|fid, _| active_timers.contains_key(fid));
        self.target_fatigue_delta.retain(|fid, _| active_timers.contains_key(fid));
        self.target_attribute_deltas.retain(|fid, _| active_timers.contains_key(fid));
        self.target_skill_deltas.retain(|fid, _| active_timers.contains_key(fid));
    }

    pub fn is_soul_trapped(&self, target: FormId) -> bool {
        self.soul_trapped.get(&target).copied().unwrap_or(0.0) > 0.0
    }

    pub fn is_paralyzed(&self, target: FormId) -> bool {
        self.paralyzed.get(&target).copied().unwrap_or(0.0) > 0.0
    }
}

// ---- Runtime Tracking Structs ------------------------------------------------

/// Live in-flight real `MGEF.MODL` spell projectile.
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionProjectile {
    pub id: u64,
    pub caster: FormId,
    pub spell_id: FormId,
    pub effect: EffectItemDef,
    pub school: MagicSchool,
    pub delivery: CastDelivery,
    pub nif_path: String,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub area_radius: f32,
    pub ignores_los: bool,
    pub effectiveness: f32,
    pub disable_reflect_absorb: bool,
    pub magicka_cost: f32,
    pub bolt_sound_path: String,
    pub hit_sound_path: String,
    pub area_sound_path: String,
    pub light_id: FormId,
    pub efsh: Option<EffectShaderDef>,
    pub age_secs: f32,
}

/// Active Conjuration summon instance tracked by [`OblivionMagicRuntime`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OblivionSummonInstance {
    pub caster: FormId,
    pub source_spell: FormId,
    pub target_kind: SummonTargetKind,
    pub target_form_id: FormId,
    pub target_edid: String,
    pub nif_path: String,
    pub anim_folder: String,
    pub kf_clips: Vec<String>,
    pub remaining_secs: f32,
    pub allied_to_caster: bool,
}

/// Active enchanted gear entry tracked for charge drain and apparel recomputation.
#[derive(Debug, Clone, PartialEq)]
pub struct EquippedEnchantedItem {
    pub form_id: FormId,
    pub enchantment: EnchantmentDef,
    pub current_charge: f32,
    pub max_charge: f32,
}

/// Bundle of engine events produced by casting a spell.
#[derive(Debug, Default, Clone)]
pub struct MagicCastEvents {
    pub cast_requests: Vec<OblivionSpellCastRequest>,
    pub projectile_spawns: Vec<OblivionMagicProjectileSpawn>,
    pub impacts: Vec<OblivionMagicImpactEvent>,
    pub efsh_requests: Vec<OblivionEfshVisualRequest>,
    pub summon_spawns: Vec<OblivionSummonSpawnRequest>,
    pub summon_despawns: Vec<OblivionSummonDespawnRequest>,
    pub bound_equips: Vec<OblivionBoundEquipRequest>,
    pub sfx_requests: Vec<OblivionMagicSfxRequest>,
}

/// Bundle of engine events produced by stepping active magic timers.
#[derive(Debug, Default, Clone)]
pub struct MagicTickEvents {
    pub summon_despawns: Vec<OblivionSummonDespawnRequest>,
    pub bound_expires: Vec<OblivionBoundExpireRequest>,
    pub expired_effect_count: usize,
    pub expired_potion_count: usize,
}

/// Bundle of engine events produced by advancing in-flight spell projectiles.
#[derive(Debug, Default, Clone)]
pub struct ProjectileStepEvents {
    pub impacts: Vec<OblivionMagicImpactEvent>,
    pub efsh_requests: Vec<OblivionEfshVisualRequest>,
    pub sfx_requests: Vec<OblivionMagicSfxRequest>,
}

/// Outcome of resolving a physical weapon strike for magic/poison/ghost/soul hooks.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaponStrikeMagicOutcome {
    pub physical_bypasses_ghost: bool,
    pub poison_outcome: Option<PoisonHitOutcome>,
    pub enchantment_outcomes: Vec<EffectExecOutcome>,
    pub charge_consumed: f32,
    pub remaining_charge: f32,
    pub soul_captured: Option<SoulTrapResult>,
    pub efsh_requests: Vec<OblivionEfshVisualRequest>,
    pub sfx_requests: Vec<OblivionMagicSfxRequest>,
}

/// Errors returned when casting through [`OblivionMagicRuntime`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeCastError {
    DataNotLoaded,
    Silenced,
    PowerOnCooldown,
    Cast(CastError),
    Reflected,
    Absorbed,
}

impl std::fmt::Display for RuntimeCastError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DataNotLoaded => f.write_str("magic data is not loaded"),
            Self::Silenced => f.write_str("caster is silenced and cannot cast spells"),
            Self::PowerOnCooldown => f.write_str("greater power is still on 24-hour cooldown"),
            Self::Cast(err) => write!(f, "{err}"),
            Self::Reflected => f.write_str("incoming spell was reflected back to caster"),
            Self::Absorbed => f.write_str("incoming spell was absorbed"),
        }
    }
}

impl std::error::Error for RuntimeCastError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cast(err) => Some(err),
            _ => None,
        }
    }
}

impl From<CastError> for RuntimeCastError {
    fn from(err: CastError) -> Self {
        Self::Cast(err)
    }
}

/// Custom player-created enchantment attached to an inventory weapon or apparel item.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomEnchantAttachment {
    pub enchant_id: FormId,
    pub is_apparel: bool,
    pub max_charge: f32,
}

/// Primary Bevy resource holding all live Oblivion magic runtime state.
#[derive(Resource, Debug, Default)]
pub struct OblivionMagicRuntime {
    pub data: Option<OblivionMagicData>,
    pub load_attempted: bool,
    pub state: OblivionMagicState,
    pub actor: EffectActorSnapshot,
    pub next_projectile_id: u64,
    pub projectiles: Vec<OblivionProjectile>,
    pub active_summon: Option<OblivionSummonInstance>,
    pub equipped_bound_nifs: BTreeMap<BoundSlot, Vec<String>>,
    pub equipped_weapon_enchant: Option<EquippedEnchantedItem>,
    pub equipped_apparel_enchants: BTreeMap<FormId, EnchantmentDef>,
    /// Persistent per-item remaining weapon charge preserved across gear swaps.
    pub item_charges: BTreeMap<FormId, f32>,
    /// Persistent per-instance remaining weapon charge keyed by `(base_form_id, instance_key)`
    /// so duplicate enchanted copies of the same base item track independent charges (`P1-B6`).
    pub item_instance_charges: BTreeMap<(FormId, u32), f32>,
    /// Player-created enchantments attached to real inventory FormIDs.
    pub custom_item_enchants: BTreeMap<FormId, CustomEnchantAttachment>,
    /// Versioned persistent table of player-created custom Spellmaking spells (`0xFD00_0001..`).
    pub custom_spells: BTreeMap<FormId, SpellDef>,
    /// Versioned persistent table of player-created custom Alchemy potions/poisons (`0xFD40_0001..`).
    pub custom_potions: BTreeMap<FormId, PotionDef>,
    /// Versioned persistent table of player-created custom Enchanting definitions (`0xFD80_0001..`).
    pub custom_enchantments: BTreeMap<FormId, EnchantmentDef>,
    pub soul_gems: Vec<InventorySoulGem>,
    pub race: Option<PlayableRace>,
    pub birthsign: Option<BirthsignKind>,
    /// Revision guard so racial/birthsign profile is applied once per origin change.
    pub last_origin_applied: Option<(Option<PlayableRace>, Option<BirthsignKind>)>,
    pub one_hand_weapon_out: bool,
    /// Cached signature of last synced apparel + weapon equipment to avoid redundant recomputes.
    pub last_synced_equip_hash: u64,
    /// Current carried weight synced for capped `Feather` calculation (`GAP-18`).
    pub carried_weight: f32,
    /// Live potion cap synced from TES4 `iMagicMaxPotions*` (`OblivionGmsts`).
    pub max_active_potions: usize,
    /// Live recharge gold multiplier synced from TES4 `fRechargeGoldMult` (`OblivionGmsts`).
    pub recharge_gold_mult: f32,
    /// Live difficulty damage multiplier synced from TES4 `fDifficultyDamageMultiplier`.
    pub difficulty_damage_mult: f32,
    /// Live timescale synced from TES4 `fTimeScale` (default `30.0`).
    pub timescale: f32,
    /// Single-owner monotonic clock timestamp for `tick_oblivion_vitals_guarded`.
    pub last_vitals_tick_secs: Option<f64>,
}

impl OblivionMagicRuntime {
    /// Applies verified passive racial & birthsign stats (including Atronach
    /// stunted Magicka regen + 50% Spell Absorption + +150 Magicka bonus).
    /// Guarded so identical `(race, birthsign)` pairs are applied once per revision change.
    pub fn apply_race_and_birthsign(
        &mut self,
        character: &mut OblivionCharacterState,
        race: Option<PlayableRace>,
        birthsign: Option<BirthsignKind>,
    ) {
        let key = (race, birthsign);
        if self.last_origin_applied == Some(key) {
            return;
        }
        self.race = race;
        self.birthsign = birthsign;
        self.last_origin_applied = Some(key);
        self.state.apply_race_and_birthsign(character, race, birthsign);
        self.sync_actor_from_character(character);
    }

    /// Merges all persistent player-created Spellmaking/Alchemy/Enchanting definitions into `self.data`.
    pub fn merge_custom_defs_into_data(&mut self) {
        if let Some(d) = self.data.as_mut() {
            for (&id, def) in &self.custom_spells {
                d.spells.insert(id, def.clone());
            }
            for (&id, def) in &self.custom_potions {
                d.potions.insert(id, def.clone());
            }
            for (&id, def) in &self.custom_enchantments {
                d.enchantments.insert(id, def.clone());
            }
        }
    }

    /// Allocates and registers a persistent custom brewed Alchemy potion/poison (`P1-B4`)
    /// with its exact crafted effects, weight, value, and poison flag into `custom_potions`
    /// and `self.data`.
    pub fn register_custom_potion(
        &mut self,
        sim: &SimState,
        crafted: &fnv_game::oblivion_magic::CraftedAlchemyItem,
    ) -> Result<PotionDef, &'static str> {
        if crafted.effects.is_empty() {
            return Err("Crafted potion has no effects");
        }
        let mut next_id = 0xFD40_0001u32;
        while next_id < 0xFD7F_FFFF
            && (self.custom_potions.contains_key(&FormId(next_id))
                || sim.forms.get(FormId(next_id)).is_some())
        {
            next_id += 1;
        }
        if next_id >= 0xFD7F_FFFF {
            return Err("Custom potion FormID space exhausted");
        }
        let form_id = FormId(next_id);
        let is_poison = crafted.kind == fnv_game::oblivion_magic::CraftedKind::Poison;
        let primary_name = self
            .data
            .as_ref()
            .and_then(|d| d.effect_by_sig(crafted.effects[0].effect_sig))
            .map(|e| e.name.as_str())
            .filter(|n| !n.is_empty());
        let name = match (is_poison, primary_name) {
            (true, Some(n)) => format!("Poison of {n}"),
            (false, Some(n)) => format!("Potion of {n}"),
            (true, None) => "Custom Poison".to_string(),
            (false, None) => "Custom Potion".to_string(),
        };
        let icon_path = if is_poison {
            r"textures\menus\icons\potions\poison_01.dds".to_string()
        } else {
            r"textures\menus\icons\potions\potion_01.dds".to_string()
        };
        let effects: Vec<EffectItemDef> = crafted
            .effects
            .iter()
            .map(|e| EffectItemDef {
                effect_sig: e.effect_sig,
                magnitude: e.magnitude.round().max(1.0) as u32,
                area: 0,
                duration: e.duration.round().max(0.0) as u32,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            })
            .collect();
        let def = PotionDef {
            form_id,
            edid: format!("OblCustomAlch_{:08X}", form_id.0),
            name,
            model_path: String::new(),
            icon_path,
            weight: 0.5,
            value: crafted.value.max(1),
            flags: 0,
            effects,
        };
        self.custom_potions.insert(form_id, def.clone());
        if let Some(d) = self.data.as_mut() {
            d.potions.insert(form_id, def.clone());
        }
        Ok(def)
    }

    /// Removes a previously registered custom potion (used for atomic rollback if inventory commit fails).
    pub fn unregister_custom_potion(&mut self, form_id: FormId) {
        self.custom_potions.remove(&form_id);
        if let Some(d) = self.data.as_mut() {
            d.potions.remove(&form_id);
        }
    }

    /// Returns the stored charge for an enchanted item instance, falling back to base-item charge
    /// or `max_charge` if never depleted.
    pub fn instance_charge(&self, form_id: FormId, instance_key: u32, max_charge: f32) -> f32 {
        if let Some(&c) = self.item_instance_charges.get(&(form_id, instance_key)) {
            return c.clamp(0.0, max_charge);
        }
        if let Some(&c) = self.item_charges.get(&form_id) {
            return c.clamp(0.0, max_charge);
        }
        max_charge.max(0.0)
    }

    /// Updates the stored charge for one specific enchanted item instance (`P1-B6`).
    pub fn set_instance_charge(
        &mut self,
        form_id: FormId,
        instance_key: u32,
        charge: f32,
        is_equipped: bool,
    ) {
        let clamped = charge.max(0.0);
        self.item_instance_charges.insert((form_id, instance_key), clamped);
        if is_equipped {
            self.item_charges.insert(form_id, clamped);
            if let Some(w) = self.equipped_weapon_enchant.as_mut().filter(|w| w.form_id == form_id) {
                w.current_charge = clamped.min(w.max_charge);
            }
        }
    }

    /// Synchronizes the runtime `EffectActorSnapshot` with `OblivionCharacterState`
    /// and `OblivionMagicState` (resists, weaknesses, stunted Magicka, flags).
    pub fn sync_actor_from_character(&mut self, character: &OblivionCharacterState) {
        self.actor.health = character.health;
        self.actor.max_health = character.max_health;
        self.actor.magicka = character.magicka;
        self.actor.max_magicka = character.max_magicka();
        self.actor.fatigue = character.fatigue;
        self.actor.max_fatigue = character.max_fatigue();
        self.actor.resists = self.state.resists;
        self.actor.weaknesses = self.state.weaknesses;
        self.actor.resist_normal_weapons = self.state.resist_normal_weapons;
        self.actor.weakness_normal_weapons = self.state.weakness_normal_weapons;
        self.actor.reflect_damage = self.state.reflect_damage;
        self.actor.stunted_magicka = self.state.stunted_magicka;
        self.actor.magicka_multiplier_bonus = self.state.magicka_multiplier_bonus;
        self.actor.encumbrance_bonus = self.state.encumbrance_bonus;
        self.actor.armor_rating_bonus = self.state.armor_rating_bonus;
        self.actor.paralyzed = self.state.paralyzed;
        self.actor.silenced = self.state.silenced;
        self.actor.invisible = self.state.invisible;
        self.actor.chameleon = self.state.chameleon;
        self.actor.water_breathing = self.state.water_breathing;
        self.actor.water_walking = self.state.water_walking;
        self.actor.night_eye = self.state.night_eye;
        self.actor.light_radius = self
            .state
            .active_effects
            .iter()
            .map(|e| e.revert.light_radius)
            .fold(0.0f32, f32::max);
        self.actor.detect_life_radius = self
            .state
            .active_effects
            .iter()
            .map(|e| e.revert.detect_life_radius)
            .fold(0.0f32, f32::max);
        self.actor.telekinesis_range = self
            .state
            .active_effects
            .iter()
            .map(|e| e.revert.telekinesis_range)
            .fold(0.0f32, f32::max);
    }

    /// Ensures `OblivionMagicData` is loaded from `lo` once when in Oblivion.
    pub fn ensure_loaded(&mut self, lo: &fnv_esm::LoadOrder) {
        if self.data.is_some() || self.load_attempted {
            return;
        }
        self.load_attempted = true;
        match OblivionMagicData::load_from_load_order(lo) {
            Ok(data) => {
                info!(
                    "OblivionMagicRuntime loaded {} MGEF, {} EFSH, {} SOUN, {} SPEL, {} summon targets, {} bound items",
                    data.magic_effects.len(),
                    data.effect_shaders.len(),
                    data.sounds.len(),
                    data.spells.len(),
                    data.summon_targets.len(),
                    data.bound_items.len(),
                );
                self.data = Some(data);
                self.merge_custom_defs_into_data();
            }
            Err(err) => {
                warn!("OblivionMagicRuntime failed to load magic data: {err}");
            }
        }
    }

    /// Allocates a unique projectile ID.
    fn alloc_projectile_id(&mut self) -> u64 {
        self.next_projectile_id = self.next_projectile_id.saturating_add(1);
        self.next_projectile_id
    }

    /// Current active potion count (always capped at [`MAX_ACTIVE_POTIONS`] = 4).
    pub fn active_potion_count(&self) -> usize {
        self.state.active_potions.len()
    }

    /// Current active bound gear map (slot -> `ActiveBoundItem`).
    pub fn active_bound_items(&self) -> &BTreeMap<BoundSlot, ActiveBoundItem> {
        &self.state.bound_items
    }

    /// Computes armor spell effectiveness (`1.0` unarmored, `0.85..=0.95` armored).
    pub fn spell_effectiveness(
        wears_heavy: bool,
        wears_light: bool,
        heavy_armor_skill: u8,
        light_armor_skill: u8,
    ) -> f32 {
        armor_spell_effectiveness(wears_heavy, wears_light, heavy_armor_skill, light_armor_skill)
    }

    /// Uses a Welkynd Stone to restore full Magicka (works even with Atronach stunt).
    pub fn use_welkynd_stone(&mut self, character: &mut OblivionCharacterState) -> f32 {
        let restored = use_welkynd_stone(character);
        self.actor.magicka = character.magicka;
        restored
    }

    /// Uses a Varla Stone to fully recharge all carried enchanted items.
    pub fn use_varla_stone(&mut self, extra_items: &mut [(f32, f32)]) -> usize {
        let mut count = use_varla_stone(extra_items);
        if let Some(w) = self.equipped_weapon_enchant.as_mut() {
            if w.max_charge > 0.0 && w.current_charge < w.max_charge {
                w.current_charge = w.max_charge;
                count += 1;
            }
        }
        count
    }

    /// Resolves an incoming spell effect against the player's `SpellReflect`,
    /// `SpellAbsorb` (incl. Atronach 50%), and `ResistMagic`/elemental resists.
    #[allow(clippy::too_many_arguments)]
    pub fn receive_incoming_effect(
        &mut self,
        character: Option<&mut OblivionCharacterState>,
        source: FormId,
        effect: &EffectItemDef,
        caster_magicka_cost: f32,
        disable_reflect_absorb: bool,
        roll_reflect: f32,
        roll_absorb: f32,
    ) -> IncomingEffectOutcome {
        let mgef = self.data.as_ref().and_then(|d| d.effect_by_sig(effect.effect_sig));
        self.state.apply_incoming_effect(
            character,
            source,
            effect,
            mgef,
            caster_magicka_cost,
            disable_reflect_absorb,
            roll_reflect,
            roll_absorb,
        )
    }
}

/// Resolves a real loaded `EFSH` shader for casting `effect_sig` in `school`.
/// Prefers `MGEF.DATA[0x20]` (`effect_shader_id`), then `MGEF.DATA[0x24]`
/// (`enchant_shader_id`), then the matching vanilla `Oblivion.esm` school shader
/// (e.g. `effectEnchantConjuration` for `ZSKE`, which leaves `MGEF.DATA[0x20] = 0`).
pub(crate) fn resolve_effect_shader_for_cast<'a>(
    data: &'a OblivionMagicData,
    cues: &fnv_game::oblivion_magic::SpellCuePaths,
    school: MagicSchool,
) -> Option<&'a EffectShaderDef> {
    data.effect_shader(cues.effect_shader_id)
        .or_else(|| data.effect_shader(cues.enchant_shader_id))
        .or_else(|| {
            let candidates: &[&str] = match school {
                MagicSchool::Conjuration => &["effectEnchantConjuration", "effectSummonMythicDawn"],
                MagicSchool::Destruction => &["effectFireDamage", "effectEnchantFireDamage"],
                MagicSchool::Restoration => &["effectRestoreHealth", "effectFortifyHealth"],
                MagicSchool::Alteration => &["effectShield", "effectFireShield"],
                MagicSchool::Illusion => &["effectLight", "effectNightEye"],
                MagicSchool::Mysticism => &["effectEnchantMysticism", "effectSoulTrap"],
            };
            candidates.iter().find_map(|want| {
                data.effect_shaders
                    .values()
                    .find(|sh| sh.edid.eq_ignore_ascii_case(want))
            })
        })
        .or_else(|| data.effect_shaders.values().next())
}

/// Builds an `OblivionEfshVisualRequest` from a resolved `EffectShaderDef`.
fn build_efsh_request(
    target: FormId,
    efsh: &EffectShaderDef,
    usage: EfshUsage,
    duration_secs: f32,
) -> OblivionEfshVisualRequest {
    OblivionEfshVisualRequest {
        target,
        shader_id: efsh.form_id,
        usage,
        fill_texture: efsh.fill_texture.clone(),
        edge_texture: efsh.edge_texture.clone(),
        fill_color: efsh.fill_color,
        edge_color: efsh.edge_color,
        duration_secs: duration_secs.max(0.1),
    }
}

/// Resolves the best verified NIF path for a magic effect (`MGEF.MODL` or school fallback).
fn resolve_effect_nif(mgef: Option<&OblivionMagicEffectDef>, school: MagicSchool) -> String {
    match mgef {
        Some(m) if !m.model_path.is_empty() => m.model_path.clone(),
        _ => school_effect_nif(school).to_owned(),
    }
}

/// Resolves verified SFX paths `(cast, bolt, hit, area)` for an effect.
fn resolve_effect_sfx(
    data: &OblivionMagicData,
    effect_sig: [u8; 4],
    school: MagicSchool,
) -> (String, String, String, String) {
    let cues = data.effect_cues(effect_sig);
    let cast = if cues.cast_sound_path.is_empty() {
        school_cast_sfx(school).to_owned()
    } else {
        cues.cast_sound_path
    };
    let bolt = if cues.bolt_sound_path.is_empty() {
        school_bolt_sfx(school).to_owned()
    } else {
        cues.bolt_sound_path
    };
    let hit = if cues.hit_sound_path.is_empty() {
        school_hit_sfx(school).to_owned()
    } else {
        cues.hit_sound_path
    };
    let area = if cues.area_sound_path.is_empty() {
        hit.clone()
    } else {
        cues.area_sound_path
    };
    (cast, bolt, hit, area)
}

/// Applies non-summon/non-bound `EffectExecOutcome` state deltas onto an actor snapshot
/// and magic state (used for `OnSelf` spells and reflected hostile effects), registering
/// a timed `ActiveMagicEffect` with exact `ActiveEffectRevert` deltas whenever `duration_secs > 0`
/// so temporary buffs/debuffs (`Fortify*`, `Drain*`, `Shield`, `Invisibility`, `Chameleon`,
/// `Light`, `DetectLife`, `NightEye`, `WaterWalking`, `WaterBreathing`, `Paralyze`, `Silence`,
/// `Reflect*`, `Absorb*`, `Resist*`, `Weakness*`) cleanly expire and revert (`M6`).
///
/// Set `include_caster_deltas` to `true` for `OnSelf` casts (where caster == target)
/// and `false` for reflected hostile hits (where the original caster is only the target).
#[allow(clippy::too_many_arguments)]
fn apply_self_effect_outcome(
    runtime: &mut OblivionMagicRuntime,
    character: &mut OblivionCharacterState,
    source_spell: FormId,
    school: MagicSchool,
    actual_cast_cost: f32,
    source_kind: ActiveEffectSourceKind,
    outcome: &EffectExecOutcome,
    include_caster_deltas: bool,
) {
    let mut revert = ActiveEffectRevert::default();
    let timed = outcome.duration_secs > 0.0;

    // M6 fix: FortifyHealth/Magicka/Fatigue raise max pool caps temporarily instead of
    // clamping to existing max, and revert cleanly on expiry!
    if outcome.max_health_delta != 0.0 {
        character.max_health = (character.max_health + outcome.max_health_delta).max(1.0);
        character.health = (character.health + outcome.max_health_delta).clamp(0.0, character.max_health);
        revert.max_health_delta = outcome.max_health_delta;
    } else {
        let health_delta = outcome.target_health_delta
            + if include_caster_deltas { outcome.caster_health_delta } else { 0.0 };
        if health_delta != 0.0 {
            character.health = (character.health + health_delta).clamp(0.0, character.max_health);
            if outcome.is_temporary_modifier && timed {
                revert.temp_health_delta = health_delta;
            }
        }
    }

    if outcome.max_magicka_delta != 0.0 {
        character.magicka_bonus += outcome.max_magicka_delta;
        character.magicka = (character.magicka + outcome.max_magicka_delta).clamp(0.0, character.max_magicka());
        revert.max_magicka_delta = outcome.max_magicka_delta;
    } else {
        let magicka_delta = outcome.target_magicka_delta
            + if include_caster_deltas { outcome.caster_magicka_delta } else { 0.0 };
        if magicka_delta != 0.0 {
            character.magicka = (character.magicka + magicka_delta).clamp(0.0, character.max_magicka());
            if outcome.is_temporary_modifier && timed {
                revert.temp_magicka_delta = magicka_delta;
            }
        }
    }

    if outcome.max_fatigue_delta != 0.0 {
        // Fatigue max is derived from attributes; allow over-cap Fortify Fatigue (`GAP-08`)!
        character.fatigue = (character.fatigue + outcome.max_fatigue_delta).max(0.0);
        revert.max_fatigue_delta = outcome.max_fatigue_delta;
    } else {
        let fatigue_delta = outcome.target_fatigue_delta
            + if include_caster_deltas { outcome.caster_fatigue_delta } else { 0.0 };
        if fatigue_delta != 0.0 {
            character.fatigue = (character.fatigue + fatigue_delta).clamp(0.0, character.max_fatigue());
            if outcome.is_temporary_modifier && timed {
                revert.temp_fatigue_delta = fatigue_delta;
            }
        }
    }

    for &(attr, delta) in &outcome.attribute_deltas {
        let cur = f32::from(character.attribute(attr));
        let next = (cur + delta).round().clamp(0.0, 255.0) as u8;
        let applied = f32::from(next) - cur;
        character.set_attribute(attr, next);
        if outcome.is_temporary_modifier && timed && applied != 0.0 {
            revert.attribute_deltas.push((attr, applied));
        }
    }
    for &(skill, delta) in &outcome.skill_deltas {
        if let Some(slot) = character.skills.get_mut(skill.index()) {
            let cur = f32::from(*slot);
            let next = (cur + delta).round().clamp(0.0, 100.0) as u8;
            let applied = f32::from(next) - cur;
            *slot = next;
            if outcome.is_temporary_modifier && timed && applied != 0.0 {
                revert.skill_deltas.push((skill, applied));
            }
        }
    }
    for &(rk, delta) in &outcome.resist_updates {
        match rk {
            ResistKind::Magic => runtime.state.resists.magic += delta,
            ResistKind::Fire => runtime.state.resists.fire += delta,
            ResistKind::Frost => runtime.state.resists.frost += delta,
            ResistKind::Shock => runtime.state.resists.shock += delta,
            ResistKind::Poison => runtime.state.resists.poison += delta,
            ResistKind::Disease => runtime.state.resists.disease += delta,
            ResistKind::Paralysis => runtime.state.resists.paralysis += delta,
        }
        revert.resist_updates.push((rk, delta));
    }
    for &(wk, delta) in &outcome.weakness_updates {
        match wk {
            ResistKind::Magic => runtime.state.weaknesses.magic += delta,
            ResistKind::Fire => runtime.state.weaknesses.fire += delta,
            ResistKind::Frost => runtime.state.weaknesses.frost += delta,
            ResistKind::Shock => runtime.state.weaknesses.shock += delta,
            ResistKind::Poison => runtime.state.weaknesses.poison += delta,
            ResistKind::Disease => runtime.state.weaknesses.disease += delta,
            ResistKind::Paralysis => runtime.state.weaknesses.paralysis += delta,
        }
        revert.weakness_updates.push((wk, delta));
    }
    if outcome.resist_normal_weapons_delta != 0.0 {
        runtime.state.resist_normal_weapons += outcome.resist_normal_weapons_delta;
        revert.resist_normal_weapons_delta = outcome.resist_normal_weapons_delta;
    }
    if outcome.weakness_normal_weapons_delta != 0.0 {
        runtime.state.weakness_normal_weapons += outcome.weakness_normal_weapons_delta;
        revert.weakness_normal_weapons_delta = outcome.weakness_normal_weapons_delta;
    }
    if outcome.reflect_spell_delta != 0.0 {
        runtime.state.resists.spell_reflect += outcome.reflect_spell_delta;
        revert.reflect_spell_delta = outcome.reflect_spell_delta;
    }
    if outcome.absorb_spell_delta != 0.0 {
        runtime.state.resists.spell_absorb += outcome.absorb_spell_delta;
        revert.absorb_spell_delta = outcome.absorb_spell_delta;
    }
    if outcome.reflect_damage_delta != 0.0 {
        runtime.state.reflect_damage += outcome.reflect_damage_delta;
        revert.reflect_damage_delta = outcome.reflect_damage_delta;
    }
    if outcome.armor_rating_delta != 0.0 {
        runtime.state.armor_rating_bonus += outcome.armor_rating_delta;
        revert.armor_rating_delta = outcome.armor_rating_delta;
    }
    if outcome.encumbrance_bonus_delta != 0.0 {
        // GAP-18: Feather caps at current carried weight when positive.
        let eff_enc = if outcome.encumbrance_bonus_delta > 0.0 && runtime.carried_weight > 0.0 {
            apply_feather_capped(runtime.carried_weight, outcome.encumbrance_bonus_delta)
        } else {
            outcome.encumbrance_bonus_delta
        };
        runtime.state.encumbrance_bonus += eff_enc;
        revert.encumbrance_bonus_delta = eff_enc;
    }
    if outcome.magicka_multiplier_delta != 0.0 {
        runtime.state.magicka_multiplier_bonus += outcome.magicka_multiplier_delta;
        revert.magicka_multiplier_delta = outcome.magicka_multiplier_delta;
    }
    if let Some(v) = outcome.flags.paralyzed {
        runtime.state.paralyzed = v;
        if v {
            revert.sets_paralyzed = true;
        }
    }
    if let Some(v) = outcome.flags.silenced {
        runtime.state.silenced = v;
        if v {
            revert.sets_silenced = true;
        }
    }
    if let Some(v) = outcome.flags.invisible {
        runtime.state.invisible = v;
        if v {
            revert.sets_invisible = true;
        }
    }
    if let Some(c) = outcome.flags.chameleon {
        let before = runtime.state.chameleon;
        runtime.state.chameleon = (before + c).clamp(0.0, 100.0);
        revert.chameleon_delta = runtime.state.chameleon - before;
    }
    if let Some(v) = outcome.flags.water_breathing {
        runtime.state.water_breathing = v;
        if v {
            revert.sets_water_breathing = true;
        }
    }
    if let Some(v) = outcome.flags.water_walking {
        runtime.state.water_walking = v;
        if v {
            revert.sets_water_walking = true;
        }
    }
    if let Some(v) = outcome.flags.night_eye {
        runtime.state.night_eye = v;
        if v {
            revert.sets_night_eye = true;
        }
    }
    if let Some(r) = outcome.flags.light_radius {
        revert.light_radius = r.max(0.0);
    }
    if let Some(r) = outcome.flags.detect_life_radius {
        revert.detect_life_radius = r.max(0.0);
    }
    if let Some(r) = outcome.telekinesis_range {
        revert.telekinesis_range = r.max(0.0);
    }
    if let Some(v) = outcome.flags.stunted_magicka {
        runtime.state.stunted_magicka = v;
        if v {
            revert.sets_stunted_magicka = true;
        }
    }
    if outcome.cure_disease {
        let removed: Vec<_> = runtime
            .state
            .active_effects
            .iter()
            .filter(|e| e.source_kind == ActiveEffectSourceKind::Disease)
            .cloned()
            .collect();
        runtime
            .state
            .active_effects
            .retain(|e| e.source_kind != ActiveEffectSourceKind::Disease);
        for eff in &removed {
            runtime.state.revert_expired_effect(eff, Some(character));
        }
    }
    if outcome.cure_poison {
        let removed: Vec<_> = runtime
            .state
            .active_effects
            .iter()
            .filter(|e| e.source_kind == ActiveEffectSourceKind::Poison)
            .cloned()
            .collect();
        runtime
            .state
            .active_effects
            .retain(|e| e.source_kind != ActiveEffectSourceKind::Poison);
        for eff in &removed {
            runtime.state.revert_expired_effect(eff, Some(character));
        }
    }
    if outcome.cure_paralysis {
        runtime.state.paralyzed = false;
        runtime.state.active_effects.retain(|e| !e.revert.sets_paralyzed);
    }
    if let Some(power) = outcome.dispel_power {
        let removed = runtime.state.dispel_returning(power, None);
        for eff in &removed {
            runtime.state.revert_expired_effect(eff, Some(character));
        }
    }

    // M6 fix: Register timed ActiveMagicEffect so EVERY OnSelf/reflected duration effect expires!
    if timed {
        // Same-spell recast replaces prior effect from the same source first (reverts prior delta).
        let replaced: Vec<_> = runtime
            .state
            .active_effects
            .iter()
            .filter(|e| !e.permanent && e.source == source_spell && e.effect_sig == outcome.sig)
            .cloned()
            .collect();
        if !replaced.is_empty() {
            runtime
                .state
                .active_effects
                .retain(|e| e.permanent || e.source != source_spell || e.effect_sig != outcome.sig);
            for old in &replaced {
                runtime.state.revert_expired_effect(old, Some(character));
            }
        }
        runtime.state.add_or_refresh_effect_detailed(
            source_spell,
            outcome.sig,
            school,
            outcome.effective_magnitude,
            outcome.duration_secs,
            false,
            !include_caster_deltas,
            -1,
            actual_cast_cost,
            source_kind,
            revert,
        );
    }

    runtime.sync_actor_from_character(character);
}

/// Result of routing a hostile magic hit through the single authoritative
/// Oblivion defense pipeline (`Reflect Spell -> Spell Absorption -> Resist Magic`).
#[derive(Debug, Clone)]
pub enum HostileHitResolution {
    /// Target reflected the effect back onto the original caster (unless the
    /// caster's 50% reflected Spell Absorption caught it).
    Reflected {
        caster_absorbed: bool,
        caster_magicka_restored: f32,
        outcome: EffectExecOutcome,
    },
    /// Target absorbed the spell effect, restoring `magicka_restored`.
    Absorbed {
        magicka_restored: f32,
        outcome: EffectExecOutcome,
    },
    /// Effect resolved normally against the target (with Resist Magic / Elemental Resist).
    Applied { outcome: EffectExecOutcome },
}

/// Authoritative hostile magic defense pipeline shared by both `OnTouch` and
/// `OnTarget` projectile impacts (`GAP-12`, `P1-06`):
/// 1. `Reflect Spell` (checks caster's 50% reflected Spell Absorption first).
/// 2. `Spell Absorption` (restores Base Magicka Cost up to target `max_magicka`).
/// 3. `execute_effect` (`Resist Magic` / elemental resistances / weaknesses).
#[allow(clippy::too_many_arguments)]
pub fn resolve_hostile_magic_hit(
    eff: &EffectItemDef,
    data: &OblivionMagicData,
    caster_snap: &EffectActorSnapshot,
    target_snap: &EffectActorSnapshot,
    effectiveness: f32,
    base_cost: f32,
    disable_reflect_absorb: bool,
    roll_reflect: f32,
    roll_absorb: f32,
) -> HostileHitResolution {
    let mgef = data.effect_by_sig(eff.effect_sig);
    let is_hostile = mgef.is_some_and(OblivionMagicEffectDef::is_hostile);
    if !disable_reflect_absorb && is_hostile {
        let target_refl = target_snap.resists.reflect_pct();
        if target_refl > 0.0 && roll_reflect * 100.0 < target_refl {
            // Reflected back onto original caster: check caster's 50% reflected Spell Absorption (`GAP-12`).
            let caster_refl_absorb = (caster_snap.resists.spell_absorb.max(0.0) * 0.5).clamp(0.0, 100.0);
            if caster_refl_absorb > 0.0 && roll_absorb * 100.0 < caster_refl_absorb {
                let raw_cost = base_cost.max(0.0);
                let restored = if caster_snap.max_magicka > 0.0 {
                    (caster_snap.magicka + raw_cost).min(caster_snap.max_magicka) - caster_snap.magicka
                } else {
                    raw_cost
                };
                let absorb_outcome = EffectExecOutcome {
                    kind: fnv_game::oblivion_magic::MgefKind::from_sig(eff.effect_sig),
                    sig: eff.effect_sig,
                    target_magicka_delta: restored,
                    vfx: data.effect_cues(eff.effect_sig),
                    ..Default::default()
                };
                return HostileHitResolution::Reflected {
                    caster_absorbed: true,
                    caster_magicka_restored: restored,
                    outcome: absorb_outcome,
                };
            }
            let reflected_exec = execute_effect(eff, data, target_snap, caster_snap, effectiveness);
            return HostileHitResolution::Reflected {
                caster_absorbed: false,
                caster_magicka_restored: 0.0,
                outcome: reflected_exec,
            };
        }
        let target_absorb = target_snap.resists.absorb_pct();
        if target_absorb > 0.0 && roll_absorb * 100.0 < target_absorb {
            let raw_cost = base_cost.max(0.0);
            let restored = if target_snap.max_magicka > 0.0 {
                (target_snap.magicka + raw_cost).min(target_snap.max_magicka) - target_snap.magicka
            } else {
                raw_cost
            };
            let absorb_outcome = EffectExecOutcome {
                kind: fnv_game::oblivion_magic::MgefKind::from_sig(eff.effect_sig),
                sig: eff.effect_sig,
                target_magicka_delta: restored,
                vfx: data.effect_cues(eff.effect_sig),
                ..Default::default()
            };
            return HostileHitResolution::Absorbed {
                magicka_restored: restored,
                outcome: absorb_outcome,
            };
        }
    }
    HostileHitResolution::Applied {
        outcome: execute_effect(eff, data, caster_snap, target_snap, effectiveness),
    }
}

/// Casts an Oblivion spell through [`OblivionMagicRuntime`], executing ALL 145
/// `MGEF`s via [`execute_effect`], enforcing mastery/Magicka/silence/24h Power
/// cooldowns, handling Reflect/Absorb/Resists on direct targets, and emitting
/// real `.kf`, `MGEF.MODL` NIF, `EFSH`, summon, bound-gear, and `sound\fx\spl\` events.
#[allow(clippy::too_many_arguments)]
pub fn cast_oblivion_spell(
    runtime: &mut OblivionMagicRuntime,
    character: &mut OblivionCharacterState,
    spell: &SpellDef,
    perspective: AnimPerspective,
    origin: [f32; 3],
    look_dir: [f32; 3],
    effectiveness: f32,
    direct_target: Option<&EffectActorSnapshot>,
    vfs: Option<&fnv_vfs::Vfs>,
    roll_reflect: f32,
    roll_absorb: f32,
) -> Result<(CastOutcome, MagicCastEvents), RuntimeCastError> {
    if runtime.state.silenced {
        return Err(RuntimeCastError::Silenced);
    }
    if spell.spell_type == SpellType::Power && !runtime.state.can_use_greater_power(spell.form_id) {
        return Err(RuntimeCastError::PowerOnCooldown);
    }
    let data = runtime.data.clone().ok_or(RuntimeCastError::DataNotLoaded)?;

    // Casting any spell breaks active Invisibility (`M6` + `GAP-18`).
    runtime.state.break_invisibility_on_action(false);

    let (_, spell_base_cost) = spell_dominant_school_and_base_cost(spell, &data);
    let hit_valid = direct_target.is_some();
    let outcome = cast_spell(character, spell, &data, effectiveness, hit_valid)?;
    if spell.spell_type == SpellType::Power {
        runtime.state.trigger_greater_power(spell.form_id);
    }
    // GAP-12: Telekinesis checks caster's own Spell Absorption (restoring Base Magicka Cost!).
    if spell.effects.iter().any(|e| e.effect_sig == *b"TELE") && !spell.disables_absorb_reflect() {
        let absorb = runtime.state.resists.absorb_pct();
        if absorb > 0.0 && roll_absorb * 100.0 < absorb {
            character.magicka = (character.magicka + spell_base_cost).min(character.max_magicka());
        }
    }
    runtime.sync_actor_from_character(character);
    let source_kind = match spell.spell_type {
        SpellType::Power | SpellType::LesserPower => ActiveEffectSourceKind::Power,
        SpellType::Ability => ActiveEffectSourceKind::Ability,
        SpellType::Disease => ActiveEffectSourceKind::Disease,
        SpellType::Poison => ActiveEffectSourceKind::Poison,
        SpellType::Spell => ActiveEffectSourceKind::Spell,
    };

    let mut events = MagicCastEvents::default();
    let primary_delivery = spell
        .effects
        .first()
        .map_or(CastDelivery::OnSelf, |e| e.delivery);
    let primary_sig = spell.effects.first().map_or([0; 4], |e| e.effect_sig);
    let (primary_cast_sfx, _, _, _) = resolve_effect_sfx(&data, primary_sig, outcome.school);
    let clip_path = spell_cast_anim_path(
        perspective,
        cast_range_for_delivery(primary_delivery),
        runtime.one_hand_weapon_out,
    );

    events.cast_requests.push(OblivionSpellCastRequest {
        caster: runtime.actor.form_id,
        spell_id: spell.form_id,
        school: outcome.school,
        delivery: primary_delivery,
        perspective,
        clip_path,
        cast_sound_path: primary_cast_sfx.clone(),
        magicka_cost: outcome.magicka_cost,
    });
    events.sfx_requests.push(OblivionMagicSfxRequest {
        kind: MagicSfxKind::Cast,
        path: primary_cast_sfx,
        at: Some(origin),
    });

    let caster_snapshot = runtime.actor.clone();
    let disable_ra = spell.disables_absorb_reflect();

    for eff in &spell.effects {
        let mgef = data.effect_by_sig(eff.effect_sig);
        let eff_school = mgef.map_or(outcome.school, |m| m.school);
        let nif_path = resolve_effect_nif(mgef, eff_school);
        let cues = data.effect_cues(eff.effect_sig);
        let (_, bolt_sfx, hit_sfx, area_sfx) = resolve_effect_sfx(&data, eff.effect_sig, eff_school);
        let efsh = resolve_effect_shader_for_cast(&data, &cues, eff_school).cloned();
        let enchant_efsh = data.effect_shader(cues.enchant_shader_id).cloned();
        let delivery_spec = resolve_delivery(eff, mgef, spell.ignores_los());

        if let Some(sh) = efsh.as_ref() {
            events.efsh_requests.push(build_efsh_request(
                runtime.actor.form_id,
                sh,
                EfshUsage::Cast,
                (eff.duration as f32).max(1.0),
            ));
        }

        match eff.delivery {
            CastDelivery::OnTarget => {
                let speed = delivery_spec.projectile_speed;
                let velocity = [look_dir[0] * speed, look_dir[1] * speed, look_dir[2] * speed];
                let proj_id = runtime.alloc_projectile_id();
                let proj = OblivionProjectile {
                    id: proj_id,
                    caster: runtime.actor.form_id,
                    spell_id: spell.form_id,
                    effect: *eff,
                    school: eff_school,
                    delivery: CastDelivery::OnTarget,
                    nif_path: nif_path.clone(),
                    pos: origin,
                    vel: velocity,
                    area_radius: delivery_spec.area_radius,
                    ignores_los: spell.ignores_los(),
                    effectiveness: outcome.effectiveness,
                    disable_reflect_absorb: disable_ra,
                    magicka_cost: outcome.magicka_cost,
                    bolt_sound_path: bolt_sfx.clone(),
                    hit_sound_path: hit_sfx,
                    area_sound_path: area_sfx,
                    light_id: cues.light_id,
                    efsh,
                    age_secs: 0.0,
                };
                runtime.projectiles.push(proj);
                events.projectile_spawns.push(OblivionMagicProjectileSpawn {
                    projectile_id: proj_id,
                    caster: runtime.actor.form_id,
                    spell_id: spell.form_id,
                    effect_sig: eff.effect_sig,
                    school: eff_school,
                    delivery: CastDelivery::OnTarget,
                    nif_path,
                    origin,
                    velocity,
                    area_radius: delivery_spec.area_radius,
                    bolt_sound_path: bolt_sfx.clone(),
                    light_id: cues.light_id,
                });
                events.sfx_requests.push(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Bolt,
                    path: bolt_sfx,
                    at: Some(origin),
                });
            }
            CastDelivery::OnSelf | CastDelivery::OnTouch => {
                let target_snap = if eff.delivery == CastDelivery::OnSelf {
                    &caster_snapshot
                } else if let Some(t) = direct_target {
                    t
                } else {
                    // Whiffed OnTouch cast: fizzle cleanly without hitting caster.
                    events.sfx_requests.push(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Fail,
                        path: school_fail_sfx(eff_school).to_owned(),
                        at: Some(origin),
                    });
                    continue;
                };

                // Check Reflect / Absorb on hostile OnTouch hits via the single authoritative
                // defense pipeline shared with OnTarget projectiles (`GAP-12`, `P1-06`).
                let exec = if eff.delivery == CastDelivery::OnTouch {
                    match resolve_hostile_magic_hit(
                        eff,
                        &data,
                        &caster_snapshot,
                        target_snap,
                        outcome.effectiveness,
                        spell_base_cost.max(outcome.magicka_cost),
                        disable_ra,
                        roll_reflect,
                        roll_absorb,
                    ) {
                        HostileHitResolution::Reflected {
                            caster_absorbed,
                            caster_magicka_restored,
                            outcome: reflected_exec,
                        } => {
                            if caster_absorbed {
                                character.magicka = (character.magicka + caster_magicka_restored)
                                    .min(character.max_magicka());
                                runtime.sync_actor_from_character(character);
                                continue;
                            }
                            apply_self_effect_outcome(
                                runtime,
                                character,
                                spell.form_id,
                                eff_school,
                                outcome.magicka_cost,
                                source_kind,
                                &reflected_exec,
                                false,
                            );
                            if let Some(sh) = efsh.as_ref() {
                                events.efsh_requests.push(build_efsh_request(
                                    caster_snapshot.form_id,
                                    sh,
                                    EfshUsage::Hit,
                                    (eff.duration as f32).max(1.0),
                                ));
                            }
                            events.sfx_requests.push(OblivionMagicSfxRequest {
                                kind: MagicSfxKind::Hit,
                                path: hit_sfx.clone(),
                                at: Some(origin),
                            });
                            events.impacts.push(OblivionMagicImpactEvent {
                                caster: target_snap.form_id,
                                target: caster_snapshot.form_id,
                                spell_id: spell.form_id,
                                position: origin,
                                effect_sig: eff.effect_sig,
                                school: eff_school,
                                nif_path,
                                efsh,
                                hit_sound_path: hit_sfx,
                                area_sound_path: area_sfx,
                                outcome: reflected_exec,
                            });
                            continue;
                        }
                        HostileHitResolution::Absorbed {
                            magicka_restored,
                            outcome: absorb_outcome,
                        } => {
                            if target_snap.form_id == caster_snapshot.form_id {
                                character.magicka = (character.magicka + magicka_restored)
                                    .min(character.max_magicka());
                                runtime.sync_actor_from_character(character);
                            }
                            if let Some(sh) = efsh.as_ref() {
                                events.efsh_requests.push(build_efsh_request(
                                    target_snap.form_id,
                                    sh,
                                    EfshUsage::Hit,
                                    (eff.duration as f32).max(1.0),
                                ));
                            }
                            events.sfx_requests.push(OblivionMagicSfxRequest {
                                kind: MagicSfxKind::Hit,
                                path: hit_sfx.clone(),
                                at: Some(origin),
                            });
                            events.impacts.push(OblivionMagicImpactEvent {
                                caster: runtime.actor.form_id,
                                target: target_snap.form_id,
                                spell_id: spell.form_id,
                                position: origin,
                                effect_sig: eff.effect_sig,
                                school: eff_school,
                                nif_path,
                                efsh,
                                hit_sound_path: hit_sfx,
                                area_sound_path: area_sfx,
                                outcome: absorb_outcome,
                            });
                            continue;
                        }
                        HostileHitResolution::Applied { outcome: applied } => applied,
                    }
                } else {
                    execute_effect(eff, &data, &caster_snapshot, target_snap, outcome.effectiveness)
                };

                // M6 fix: For OnTouch AbsorbHealth/Magicka/Fatigue/Attribute/Skill, apply caster gains!
                if eff.delivery == CastDelivery::OnTouch {
                    if exec.caster_health_delta != 0.0 {
                        character.health = (character.health + exec.caster_health_delta).clamp(0.0, character.max_health);
                    }
                    if exec.caster_magicka_delta != 0.0 {
                        character.magicka = (character.magicka + exec.caster_magicka_delta).clamp(0.0, character.max_magicka());
                    }
                    if exec.caster_fatigue_delta != 0.0 {
                        character.fatigue = (character.fatigue + exec.caster_fatigue_delta).clamp(0.0, character.max_fatigue());
                    }
                    if !exec.caster_attribute_deltas.is_empty() || !exec.caster_skill_deltas.is_empty() {
                        let mut caster_buff = EffectExecOutcome {
                            kind: exec.kind,
                            sig: exec.sig,
                            effective_magnitude: exec.effective_magnitude,
                            duration_secs: exec.duration_secs,
                            is_temporary_modifier: true,
                            attribute_deltas: exec.caster_attribute_deltas.clone(),
                            skill_deltas: exec.caster_skill_deltas.clone(),
                            ..Default::default()
                        };
                        let _ = &mut caster_buff;
                        apply_self_effect_outcome(
                            runtime,
                            character,
                            spell.form_id,
                            eff_school,
                            outcome.magicka_cost,
                            source_kind,
                            &caster_buff,
                            false,
                        );
                    }
                }

                // Handle Conjuration summon spawn / replace.
                if let Some(sreq) = exec.summon_request.as_ref() {
                    if let Some(prev) = runtime.active_summon.take() {
                        events.summon_despawns.push(OblivionSummonDespawnRequest {
                            caster: prev.caster,
                            source_spell: prev.source_spell,
                            target_kind: prev.target_kind,
                            target_form_id: prev.target_form_id,
                            replaced_by_recast: true,
                        });
                    }
                    let anim_folder = resolve_summon_anim_folder(sreq.target_kind, &sreq.target_model_path);
                    let kf_clips = vfs
                        .map(|v| scan_creature_kf_clips(v, &anim_folder))
                        .unwrap_or_default();
                    let dur = sreq.duration_secs.max(1.0);
                    let _ = runtime.state.summon_target(
                        sreq.target_kind,
                        sreq.target_form_id,
                        spell.form_id,
                        dur,
                    );
                    runtime.active_summon = Some(OblivionSummonInstance {
                        caster: runtime.actor.form_id,
                        source_spell: spell.form_id,
                        target_kind: sreq.target_kind,
                        target_form_id: sreq.target_form_id,
                        target_edid: sreq.target_edid.clone(),
                        nif_path: sreq.target_model_path.clone(),
                        anim_folder: anim_folder.clone(),
                        kf_clips: kf_clips.clone(),
                        remaining_secs: dur,
                        allied_to_caster: true,
                    });
                    events.summon_spawns.push(OblivionSummonSpawnRequest {
                        caster: runtime.actor.form_id,
                        source_spell: spell.form_id,
                        target_kind: sreq.target_kind,
                        target_form_id: sreq.target_form_id,
                        target_edid: sreq.target_edid.clone(),
                        nif_path: sreq.target_model_path.clone(),
                        anim_folder,
                        kf_clips,
                        allied_to_caster: true,
                        duration_secs: dur,
                    });
                }

                // Handle Bound weapon / armor conjure & equip (real Daedric NIFs).
                if let Some(breq) = exec.bound_request.as_ref() {
                    let dur = breq.duration_secs.max(1.0);
                    let _ = runtime.state.conjure_bound_item(
                        breq.slot,
                        breq.item_form_id,
                        spell.form_id,
                        dur,
                    );
                    runtime.equipped_bound_nifs.insert(breq.slot, breq.model_paths.clone());
                    events.bound_equips.push(OblivionBoundEquipRequest {
                        caster: runtime.actor.form_id,
                        source_spell: spell.form_id,
                        slot: breq.slot,
                        item_form_id: breq.item_form_id,
                        item_edid: breq.item_edid.clone(),
                        nif_paths: breq.model_paths.clone(),
                        duration_secs: dur,
                    });
                    if let Some(sh) = enchant_efsh.as_ref().or(efsh.as_ref()) {
                        events.efsh_requests.push(build_efsh_request(
                            breq.item_form_id,
                            sh,
                            EfshUsage::EnchantedWeapon,
                            dur,
                        ));
                    }
                }

                if eff.delivery == CastDelivery::OnSelf {
                    apply_self_effect_outcome(
                        runtime,
                        character,
                        spell.form_id,
                        eff_school,
                        outcome.magicka_cost,
                        source_kind,
                        &exec,
                        true,
                    );
                    if exec.armor_rating_delta > 0.0 {
                        if let Some(sh) = efsh.as_ref() {
                            events.efsh_requests.push(build_efsh_request(
                                runtime.actor.form_id,
                                sh,
                                EfshUsage::Shield,
                                (eff.duration as f32).max(1.0),
                            ));
                        }
                    }
                }

                if let Some(sh) = efsh.as_ref() {
                    events.efsh_requests.push(build_efsh_request(
                        target_snap.form_id,
                        sh,
                        EfshUsage::Hit,
                        (eff.duration as f32).max(1.0),
                    ));
                }

                events.sfx_requests.push(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Hit,
                    path: hit_sfx.clone(),
                    at: Some(origin),
                });
                events.impacts.push(OblivionMagicImpactEvent {
                    caster: runtime.actor.form_id,
                    target: target_snap.form_id,
                    spell_id: spell.form_id,
                    position: origin,
                    effect_sig: eff.effect_sig,
                    school: eff_school,
                    nif_path,
                    efsh,
                    hit_sound_path: hit_sfx,
                    area_sound_path: area_sfx,
                    outcome: exec,
                });
            }
        }
    }

    Ok((outcome, events))
}

/// Drinks a potion (`ALCH`), enforcing Oblivion's mastery-scaled active potion
/// cap (`runtime.max_active_potions`, synced from `iMagicMaxPotions*`, defaulting
/// to `4`; supports overrides above `4` per `T103 M1`) and emitting
/// [`POTION_DRINK_SOUND_VFS`].
pub fn drink_oblivion_potion(
    runtime: &mut OblivionMagicRuntime,
    potion: &PotionDef,
) -> Result<(DrinkPotionOutcome, OblivionMagicSfxRequest), PotionError> {
    let data = runtime.data.as_ref().ok_or(PotionError::EmptyPotion)?;
    let cap = if runtime.max_active_potions > 0 {
        runtime.max_active_potions
    } else {
        fnv_game::oblivion_magic::MAX_ACTIVE_POTIONS
    };
    let out = runtime.state.drink_potion_with_cap(potion, data, cap)?;
    let sfx = OblivionMagicSfxRequest {
        kind: MagicSfxKind::PotionDrink,
        path: POTION_DRINK_SOUND_VFS.to_owned(),
        at: None,
    };
    Ok((out, sfx))
}

/// Coats the active weapon with a 1-charge alchemy poison and emits [`POISON_APPLY_SOUND_VFS`].
pub fn apply_oblivion_poison(
    runtime: &mut OblivionMagicRuntime,
    potion: &PotionDef,
) -> Option<OblivionMagicSfxRequest> {
    let data = runtime.data.as_ref()?;
    if runtime.state.apply_weapon_poison(potion, data) {
        Some(OblivionMagicSfxRequest {
            kind: MagicSfxKind::PoisonApply,
            path: POISON_APPLY_SOUND_VFS.to_owned(),
            at: None,
        })
    } else {
        None
    }
}

/// Resolves poison (1-charge), on-strike weapon enchantment charge drain,
/// Soul Trap capture hook, and Ghost immunity bypass (Magic / Enchanted / Bound).
pub fn on_weapon_strike_magic(
    runtime: &mut OblivionMagicRuntime,
    target: &EffectActorSnapshot,
    target_soul: SoulLevel,
    is_npc: bool,
    target_died: bool,
    is_bound_weapon: bool,
    is_silver_or_daedric: bool,
) -> WeaponStrikeMagicOutcome {
    let is_enchanted = runtime.equipped_weapon_enchant.is_some();
    let physical_bypasses_ghost = is_enchanted || is_bound_weapon || is_silver_or_daedric;

    let mut poison_outcome = None;
    let mut enchantment_outcomes = Vec::new();
    let mut charge_consumed = 0.0;
    let mut remaining_charge = 0.0;
    let mut efsh_requests = Vec::new();
    let mut sfx_requests = Vec::new();

    if let Some(data) = runtime.data.clone() {
        let caster_snap = runtime.actor.clone();

        if let Some(p_out) = runtime.state.consume_poison_hit(&data, &caster_snap, target) {
            sfx_requests.push(OblivionMagicSfxRequest {
                kind: MagicSfxKind::PoisonHit,
                path: if p_out.resisted_all {
                    POISON_FAIL_SOUND_VFS.to_owned()
                } else {
                    POISON_HIT_SOUND_VFS.to_owned()
                },
                at: None,
            });
            poison_outcome = Some(p_out);
        }

        if let Some(mut weapon_ench) = runtime.equipped_weapon_enchant.take() {
            if let Ok(strike) = runtime.state.strike_with_enchanted_weapon(
                &weapon_ench.enchantment,
                &mut weapon_ench.current_charge,
                &data,
                &caster_snap,
                target,
            ) {
                charge_consumed = strike.charge_consumed;
                remaining_charge = strike.remaining_charge;
                for exec in &strike.outcomes {
                    if let Some(sh) = data
                        .effect_shader(exec.vfx.enchant_shader_id)
                        .or_else(|| data.effect_shader(exec.vfx.effect_shader_id))
                    {
                        efsh_requests.push(build_efsh_request(
                            target.form_id,
                            sh,
                            EfshUsage::EnchantedWeapon,
                            exec.duration_secs.max(0.5),
                        ));
                    }
                    let school = exec.kind.map_or(MagicSchool::Destruction, |k| k.school());
                    let (_, _, hit_sfx, _) = resolve_effect_sfx(&data, exec.sig, school);
                    sfx_requests.push(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Hit,
                        path: hit_sfx,
                        at: None,
                    });
                }
                enchantment_outcomes = strike.outcomes;
            } else {
                remaining_charge = weapon_ench.current_charge;
            }
            runtime.item_charges.insert(weapon_ench.form_id, weapon_ench.current_charge);
            runtime.equipped_weapon_enchant = Some(weapon_ench);
        }
    }

    let soul_captured = if target_died && target.soul_trapped {
        Some(capture_soul(&mut runtime.soul_gems, target_soul, is_npc, true))
    } else {
        None
    };

    WeaponStrikeMagicOutcome {
        physical_bypasses_ghost,
        poison_outcome,
        enchantment_outcomes,
        charge_consumed,
        remaining_charge,
        soul_captured,
        efsh_requests,
        sfx_requests,
    }
}

/// Recomputes constant-effect apparel enchantments cleanly without double-counting.
pub fn recompute_oblivion_apparel_enchants(runtime: &mut OblivionMagicRuntime) {
    let Some(data) = runtime.data.clone() else {
        return;
    };
    let pairs: Vec<(FormId, &EnchantmentDef)> = runtime
        .equipped_apparel_enchants
        .iter()
        .map(|(&fid, ench)| (fid, ench))
        .collect();
    let _ = runtime.state.recompute_apparel_enchantments(&pairs, &data);
    runtime.actor.resists = runtime.state.resists;
    runtime.actor.weaknesses = runtime.state.weaknesses;
    runtime.actor.resist_normal_weapons = runtime.state.resist_normal_weapons;
    runtime.actor.reflect_damage = runtime.state.reflect_damage;
    runtime.actor.armor_rating_bonus = runtime.state.armor_rating_bonus;
    runtime.actor.encumbrance_bonus = runtime.state.encumbrance_bonus;
    runtime.actor.magicka_multiplier_bonus = runtime.state.magicka_multiplier_bonus;
    runtime.actor.chameleon = runtime.state.chameleon;
    runtime.actor.water_breathing = runtime.state.water_breathing;
    runtime.actor.water_walking = runtime.state.water_walking;
    runtime.actor.night_eye = runtime.state.night_eye;
}

/// Recharges the equipped enchanted weapon with the soul gem at `gem_index`
/// (reusable Azura's Star is emptied in place rather than removed).
pub fn recharge_oblivion_weapon(
    runtime: &mut OblivionMagicRuntime,
    gem_index: usize,
) -> Option<RechargeOutcome> {
    let weapon = runtime.equipped_weapon_enchant.as_mut()?;
    let gem = runtime.soul_gems.get_mut(gem_index)?;
    let out = recharge_weapon_with_gem(weapon.current_charge, weapon.max_charge, gem)?;
    weapon.current_charge = out.new_charge;
    let wid = weapon.form_id;
    let new_charge = out.new_charge;
    if out.gem_consumed {
        runtime.soul_gems.remove(gem_index);
    }
    runtime.item_charges.insert(wid, new_charge);
    Some(out)
}

/// Advances active magic effects, max-4 potion timers, summon expiry, bound-gear
/// expiry, Atronach-aware Magicka regen, and 24-hour Greater Power cooldowns.
pub fn advance_magic_timers(
    runtime: &mut OblivionMagicRuntime,
    mut character: Option<&mut OblivionCharacterState>,
    dt_secs: f32,
    game_dt_secs: f32,
    running: bool,
) -> MagicTickEvents {
    let mut events = MagicTickEvents::default();
    if dt_secs <= 0.0 || !dt_secs.is_finite() {
        return events;
    }

    let report = runtime.state.tick_timers(dt_secs);
    events.expired_effect_count = report.expired_effects.len();
    events.expired_potion_count = report.expired_potions.len();

    // M6 fix: Revert all expired temporary buffs/debuffs/flags cleanly!
    for expired_eff in &report.expired_effects {
        runtime.state.revert_expired_effect(expired_eff, character.as_deref_mut());
    }

    if let Some(expired_sum) = report.expired_summon {
        if runtime.active_summon.as_ref().is_some_and(|s| s.source_spell == expired_sum.source_spell) {
            runtime.active_summon = None;
        }
        events.summon_despawns.push(OblivionSummonDespawnRequest {
            caster: runtime.actor.form_id,
            source_spell: expired_sum.source_spell,
            target_kind: expired_sum.target_kind,
            target_form_id: expired_sum.creature_id,
            replaced_by_recast: false,
        });
    } else if let Some(s) = runtime.active_summon.as_mut() {
        s.remaining_secs = (s.remaining_secs - dt_secs).max(0.0);
    }

    for expired_bound in report.expired_bound_items {
        runtime.equipped_bound_nifs.remove(&expired_bound.slot);
        events.bound_expires.push(OblivionBoundExpireRequest {
            caster: runtime.actor.form_id,
            source_spell: expired_bound.source_spell,
            slot: expired_bound.slot,
            item_form_id: expired_bound.item_id,
        });
    }

    if let Some(ch) = character {
        runtime.state.tick_regen_respecting_stunted(ch, dt_secs, running);
        runtime.sync_actor_from_character(ch);
    }
    runtime.state.tick_power_cooldowns(game_dt_secs);

    events
}

/// Advances active magic effects, potion timers, summon expiry, bound-gear expiry,
/// and 24-hour Greater Power cooldowns WITHOUT calling a duplicate regen writer.
/// Callers own vitals regen via `fnv_game::oblivion_living_world::tick_oblivion_vitals_guarded`.
pub fn advance_magic_timers_no_regen(
    runtime: &mut OblivionMagicRuntime,
    mut character: Option<&mut OblivionCharacterState>,
    dt_secs: f32,
    game_dt_secs: f32,
) -> MagicTickEvents {
    let mut events = MagicTickEvents::default();
    if dt_secs <= 0.0 || !dt_secs.is_finite() {
        return events;
    }

    let report = runtime.state.tick_timers(dt_secs);
    events.expired_effect_count = report.expired_effects.len();
    events.expired_potion_count = report.expired_potions.len();

    for expired_eff in &report.expired_effects {
        runtime.state.revert_expired_effect(expired_eff, character.as_deref_mut());
    }

    if let Some(expired_sum) = report.expired_summon {
        if runtime.active_summon.as_ref().is_some_and(|s| s.source_spell == expired_sum.source_spell) {
            runtime.active_summon = None;
        }
        events.summon_despawns.push(OblivionSummonDespawnRequest {
            caster: runtime.actor.form_id,
            source_spell: expired_sum.source_spell,
            target_kind: expired_sum.target_kind,
            target_form_id: expired_sum.creature_id,
            replaced_by_recast: false,
        });
    } else if let Some(s) = runtime.active_summon.as_mut() {
        s.remaining_secs = (s.remaining_secs - dt_secs).max(0.0);
    }

    for expired_bound in report.expired_bound_items {
        runtime.equipped_bound_nifs.remove(&expired_bound.slot);
        events.bound_expires.push(OblivionBoundExpireRequest {
            caster: runtime.actor.form_id,
            source_spell: expired_bound.source_spell,
            slot: expired_bound.slot,
            item_form_id: expired_bound.item_id,
        });
    }

    if let Some(ch) = character {
        // Tick over-time Restore Health / Magicka / Fatigue for active timed potions
        // (`duration > 1`, since 1s worth of restoration applies immediately on drink).
        for pot in &runtime.state.active_potions {
            for eff in &pot.effects {
                if eff.duration <= 1 {
                    continue;
                }
                let mag = eff.magnitude as f32 * dt_secs;
                match fnv_game::oblivion_magic::MgefKind::from_sig(eff.effect_sig) {
                    Some(fnv_game::oblivion_magic::MgefKind::RestoreHealth) => {
                        ch.health = (ch.health + mag).clamp(0.0, ch.max_health);
                    }
                    Some(fnv_game::oblivion_magic::MgefKind::RestoreMagicka) => {
                        ch.magicka = (ch.magicka + mag).clamp(0.0, ch.max_magicka());
                    }
                    Some(fnv_game::oblivion_magic::MgefKind::RestoreFatigue) => {
                        ch.fatigue = (ch.fatigue + mag).clamp(0.0, ch.max_fatigue());
                    }
                    _ => {}
                }
            }
        }
        runtime.sync_actor_from_character(ch);
    }
    runtime.state.tick_power_cooldowns(game_dt_secs);

    events
}

/// Advances real `MGEF.MODL` projectiles and resolves impacts against `impact_target`.
pub fn advance_oblivion_projectiles(
    runtime: &mut OblivionMagicRuntime,
    dt_secs: f32,
    impact_target: Option<&EffectActorSnapshot>,
) -> ProjectileStepEvents {
    let mut events = ProjectileStepEvents::default();
    if dt_secs <= 0.0 || !dt_secs.is_finite() {
        return events;
    }
    let Some(data) = runtime.data.clone() else {
        return events;
    };
    let caster_snap = runtime.actor.clone();
    let pending = std::mem::take(&mut runtime.projectiles);
    let mut keep = Vec::with_capacity(pending.len());

    for mut proj in pending {
        proj.pos[0] += proj.vel[0] * dt_secs;
        proj.pos[1] += proj.vel[1] * dt_secs;
        proj.pos[2] += proj.vel[2] * dt_secs;
        proj.age_secs += dt_secs;

        if let Some(target_snap) = impact_target {
            let outcome = execute_effect(
                &proj.effect,
                &data,
                &caster_snap,
                target_snap,
                proj.effectiveness,
            );
            if let Some(sh) = proj.efsh.as_ref() {
                events.efsh_requests.push(build_efsh_request(
                    target_snap.form_id,
                    sh,
                    EfshUsage::Hit,
                    (proj.effect.duration as f32).max(1.0),
                ));
            }
            events.sfx_requests.push(OblivionMagicSfxRequest {
                kind: if proj.area_radius > 0.0 {
                    MagicSfxKind::Area
                } else {
                    MagicSfxKind::Hit
                },
                path: if proj.area_radius > 0.0 {
                    proj.area_sound_path.clone()
                } else {
                    proj.hit_sound_path.clone()
                },
                at: Some(proj.pos),
            });
            events.impacts.push(OblivionMagicImpactEvent {
                caster: proj.caster,
                target: target_snap.form_id,
                spell_id: proj.spell_id,
                position: proj.pos,
                effect_sig: proj.effect.effect_sig,
                school: proj.school,
                nif_path: proj.nif_path,
                efsh: proj.efsh,
                hit_sound_path: proj.hit_sound_path,
                area_sound_path: proj.area_sound_path,
                outcome,
            });
        } else if proj.age_secs >= MAX_PROJECTILE_LIFETIME_SECS {
            // Expired projectile with no hit: fizzle cleanly without hitting caster.
            events.sfx_requests.push(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Fail,
                path: school_fail_sfx(proj.school).to_owned(),
                at: Some(proj.pos),
            });
        } else {
            keep.push(proj);
        }
    }
    runtime.projectiles = keep;
    events
}

/// Serializable snapshot of live Oblivion magic runtime state (zero Bevy `Entity` IDs)
/// persisted via [`SAVE_HOOK`] and synchronized with `Game::player.oblivion_magic`
/// so `M/magic.rs`, `M/stats.rs`, and native saves share one authoritative source.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OblivionMagicRuntimeSnapshot {
    pub active_spell: Option<FormId>,
    pub summon: Option<OblivionSummonInstance>,
    pub pending_reanimates: Vec<(FormId, u32)>,
    pub bound_nifs: BTreeMap<BoundSlot, Vec<String>>,
    pub state: OblivionMagicState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equipped_weapon_form: Option<u32>,
    #[serde(default)]
    pub equipped_weapon_charge: f32,
    #[serde(default)]
    pub equipped_weapon_max_charge: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_charges: Vec<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_instance_charges: Vec<(u32, u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_item_enchants: Vec<(u32, CustomEnchantAttachment)>,
    #[serde(default)]
    pub custom_defs_version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_spells: Vec<SpellDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_potions: Vec<PotionDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_enchantments: Vec<EnchantmentDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub soul_gems: Vec<InventorySoulGem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub soul_trapped_actors: Vec<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paralyzed_actors: Vec<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ai_effect_actors: Vec<(u32, MagicAiEvent, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_resource_timers: Vec<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub race: Option<PlayableRace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birthsign: Option<BirthsignKind>,
    #[serde(default)]
    pub max_active_potions: usize,
    #[serde(default)]
    pub recharge_gold_mult: f32,
}

/// Captures a pure, entity-free snapshot of `runtime`.
pub fn snapshot_oblivion_magic_state(runtime: &OblivionMagicRuntime) -> OblivionMagicRuntimeSnapshot {
    snapshot_oblivion_magic_state_with_actors(runtime, None)
}

/// Captures both `OblivionMagicRuntime` and active per-actor magic effect timers.
pub fn snapshot_oblivion_magic_state_with_actors(
    runtime: &OblivionMagicRuntime,
    actor_effects: Option<&OblivionMagicActorEffects>,
) -> OblivionMagicRuntimeSnapshot {
    let mut item_charges: Vec<(u32, f32)> = runtime
        .item_charges
        .iter()
        .map(|(&fid, &c)| (fid.0, c))
        .collect();
    if let Some(w) = runtime.equipped_weapon_enchant.as_ref() {
        if let Some(slot) = item_charges.iter_mut().find(|(id, _)| *id == w.form_id.0) {
            slot.1 = w.current_charge;
        } else {
            item_charges.push((w.form_id.0, w.current_charge));
        }
    }
    let item_instance_charges: Vec<(u32, u32, f32)> = runtime
        .item_instance_charges
        .iter()
        .map(|(&(fid, inst), &c)| (fid.0, inst, c))
        .collect();
    let custom_item_enchants: Vec<(u32, CustomEnchantAttachment)> = runtime
        .custom_item_enchants
        .iter()
        .map(|(&fid, att)| (fid.0, att.clone()))
        .collect();
    let custom_spells: Vec<SpellDef> = runtime.custom_spells.values().cloned().collect();
    let custom_potions: Vec<PotionDef> = runtime.custom_potions.values().cloned().collect();
    let custom_enchantments: Vec<EnchantmentDef> =
        runtime.custom_enchantments.values().cloned().collect();
    let (soul_trapped_actors, paralyzed_actors, ai_effect_actors, target_resource_timers) =
        match actor_effects {
            Some(ae) => (
                ae.soul_trapped.iter().map(|(&id, &t)| (id.0, t)).collect(),
                ae.paralyzed.iter().map(|(&id, &t)| (id.0, t)).collect(),
                ae.ai_effects.iter().map(|(&id, &(ev, t))| (id.0, ev, t)).collect(),
                ae.target_resource_timers.iter().map(|(&id, &t)| (id.0, t)).collect(),
            ),
            None => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        };
    OblivionMagicRuntimeSnapshot {
        active_spell: None,
        summon: runtime.active_summon.clone(),
        pending_reanimates: actor_effects.map(|a| a.pending_reanimates.clone()).unwrap_or_default(),
        bound_nifs: runtime.equipped_bound_nifs.clone(),
        state: runtime.state.clone(),
        equipped_weapon_form: runtime.equipped_weapon_enchant.as_ref().map(|w| w.form_id.0),
        equipped_weapon_charge: runtime
            .equipped_weapon_enchant
            .as_ref()
            .map_or(0.0, |w| w.current_charge),
        equipped_weapon_max_charge: runtime
            .equipped_weapon_enchant
            .as_ref()
            .map_or(0.0, |w| w.max_charge),
        item_charges,
        item_instance_charges,
        custom_item_enchants,
        custom_defs_version: CUSTOM_DEFS_VERSION,
        custom_spells,
        custom_potions,
        custom_enchantments,
        soul_gems: runtime.soul_gems.clone(),
        soul_trapped_actors,
        paralyzed_actors,
        ai_effect_actors,
        target_resource_timers,
        race: runtime.race,
        birthsign: runtime.birthsign,
        max_active_potions: runtime.max_active_potions,
        recharge_gold_mult: runtime.recharge_gold_mult,
    }
}

/// Hydrates `runtime` from a persisted snapshot, dropping stale disposable
/// render/projectile handles and forcing equipment hash resync.
pub fn hydrate_oblivion_magic_state(
    runtime: &mut OblivionMagicRuntime,
    snap: &OblivionMagicRuntimeSnapshot,
) {
    // Restore persistent custom definitions FIRST, before resolving equipped items or active spell!
    runtime.custom_spells = snap
        .custom_spells
        .iter()
        .map(|sp| (sp.form_id, sp.clone()))
        .collect();
    runtime.custom_potions = snap
        .custom_potions
        .iter()
        .map(|pot| (pot.form_id, pot.clone()))
        .collect();
    runtime.custom_enchantments = snap
        .custom_enchantments
        .iter()
        .map(|en| (en.form_id, en.clone()))
        .collect();
    runtime.merge_custom_defs_into_data();
    runtime.state = snap.state.clone();
    runtime.item_charges = snap
        .item_charges
        .iter()
        .map(|&(id, c)| (FormId(id), c.max(0.0)))
        .collect();
    runtime.item_instance_charges = snap
        .item_instance_charges
        .iter()
        .map(|&(id, inst, c)| ((FormId(id), inst), c.max(0.0)))
        .collect();
    runtime.custom_item_enchants = snap
        .custom_item_enchants
        .iter()
        .map(|(id, att)| (FormId(*id), att.clone()))
        .collect();
    runtime.soul_gems = snap.soul_gems.clone();
    runtime.race = snap.race;
    runtime.birthsign = snap.birthsign;
    runtime.last_origin_applied = Some((snap.race, snap.birthsign));
    if snap.max_active_potions > 0 {
        runtime.max_active_potions = snap.max_active_potions;
    }
    if snap.recharge_gold_mult.is_finite() && snap.recharge_gold_mult >= 0.0 {
        runtime.recharge_gold_mult = snap.recharge_gold_mult;
    }
    runtime.projectiles.clear();
    runtime.active_summon.clone_from(&snap.summon);
    runtime.equipped_bound_nifs.clone_from(&snap.bound_nifs);
    runtime.last_synced_equip_hash = 0;
    runtime.last_vitals_tick_secs = None;
    if let Some(wf) = snap.equipped_weapon_form {
        runtime
            .item_charges
            .entry(FormId(wf))
            .or_insert(snap.equipped_weapon_charge.max(0.0));
        if let Some(ench) = runtime
            .equipped_weapon_enchant
            .as_mut()
            .filter(|w| w.form_id.0 == wf)
        {
            let max_c = snap.equipped_weapon_max_charge.max(1.0);
            ench.max_charge = max_c;
            ench.current_charge = snap.equipped_weapon_charge.clamp(0.0, max_c);
        }
    }
}

/// Clears all stale runtime magic state on New Game, Load, or profile switch.
pub fn reset_oblivion_magic_runtime(runtime: &mut OblivionMagicRuntime) {
    runtime.state = OblivionMagicState::default();
    runtime.actor = EffectActorSnapshot::default();
    runtime.projectiles.clear();
    runtime.active_summon = None;
    runtime.equipped_bound_nifs.clear();
    runtime.equipped_weapon_enchant = None;
    runtime.equipped_apparel_enchants.clear();
    runtime.item_charges.clear();
    runtime.item_instance_charges.clear();
    runtime.custom_item_enchants.clear();
    runtime.custom_spells.clear();
    runtime.custom_potions.clear();
    runtime.custom_enchantments.clear();
    runtime.soul_gems.clear();
    runtime.race = None;
    runtime.birthsign = None;
    runtime.last_origin_applied = None;
    runtime.last_synced_equip_hash = 0;
    runtime.carried_weight = 0.0;
    runtime.last_vitals_tick_secs = None;
}

/// Save hook persisting live Oblivion magic runtime state into `EngineSnapshot::extra`.
pub const SAVE_HOOK: nvf_play::save::SaveHook = nvf_play::save::SaveHook {
    key: "oblivion_magic_v1",
    save: save_oblivion_magic_hook,
    load: load_oblivion_magic_hook,
    remap: Some(remap_oblivion_magic_hook),
};

fn save_oblivion_magic_hook(world: &World) -> Option<serde_json::Value> {
    if !nvf_assets::data::oblivion_game() {
        return None;
    }
    let runtime = world.get_resource::<OblivionMagicRuntime>()?;
    let actor_effects = world.get_resource::<OblivionMagicActorEffects>();
    let mut snap = snapshot_oblivion_magic_state_with_actors(runtime, actor_effects);
    snap.active_spell = world.get_resource::<crate::oblivion_menu::OblivionMenuState>()
        .and_then(|menu| menu.active_spell);
    serde_json::to_value(snap).ok()
}

fn load_oblivion_magic_hook(world: &mut World, value: &serde_json::Value) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let Ok(snap) = serde_json::from_value::<OblivionMagicRuntimeSnapshot>(value.clone()) else {
        return;
    };
    if let Some(mut runtime) = world.get_resource_mut::<OblivionMagicRuntime>() {
        hydrate_oblivion_magic_state(&mut runtime, &snap);
    }
    if !snap.custom_potions.is_empty() {
        if let Some(mut cache) =
            world.get_resource_mut::<crate::oblivion_menu::OblivionMenuCache>()
        {
            for pot in &snap.custom_potions {
                cache.magic.potions.insert(pot.form_id, pot.clone());
            }
        }
    }
    if let Some(mut menu) = world.get_resource_mut::<crate::oblivion_menu::OblivionMenuState>() {
        menu.active_spell = snap.active_spell;
    }
    if let Some(mut ae) = world.get_resource_mut::<OblivionMagicActorEffects>() {
        ae.pending_reanimates.clone_from(&snap.pending_reanimates);
        ae.soul_trapped = snap
            .soul_trapped_actors
            .iter()
            .filter(|&&(_, t)| t > 0.0)
            .map(|&(id, t)| (FormId(id), t))
            .collect();
        ae.paralyzed = snap
            .paralyzed_actors
            .iter()
            .filter(|&&(_, t)| t > 0.0)
            .map(|&(id, t)| (FormId(id), t))
            .collect();
        ae.ai_effects = snap
            .ai_effect_actors
            .iter()
            .filter(|&&(_, _, t)| t > 0.0)
            .map(|&(id, ev, t)| (FormId(id), (ev, t)))
            .collect();
        ae.target_resource_timers = snap
            .target_resource_timers
            .iter()
            .filter(|&&(_, t)| t > 0.0)
            .map(|&(id, t)| (FormId(id), t))
            .collect();
    }
    if let Some(mut script) = world.get_resource_mut::<ScriptState>() {
        if let Some(rt) = script.rt.as_mut() {
            rt.game.player.oblivion_magic = Some(snap.state.clone());
        }
    }
}

fn remap_u32_in_place(id: &mut u32, remap: &fnv_save::PluginRemap) {
    if is_custom_magic_id(*id) {
        return;
    }
    if let Some(mapped) = remap.map(*id) {
        *id = mapped;
    }
}

fn remap_oblivion_magic_hook(value: &mut serde_json::Value, remap: &fnv_save::PluginRemap) {
    let Ok(mut snap) = serde_json::from_value::<OblivionMagicRuntimeSnapshot>(value.clone()) else {
        return;
    };
    for id in [&mut snap.active_spell, &mut snap.state.race_id, &mut snap.state.birthsign_id]
        .into_iter().flatten()
    {
        remap_u32_in_place(&mut id.0, remap);
    }
    if let Some(sum) = &mut snap.summon {
        for id in [&mut sum.caster, &mut sum.source_spell, &mut sum.target_form_id] {
            remap_u32_in_place(&mut id.0, remap);
        }
    }
    for (id, _) in &mut snap.pending_reanimates {
        remap_u32_in_place(&mut id.0, remap);
    }
    for (id, _) in &mut snap.target_resource_timers {
        remap_u32_in_place(id, remap);
    }
    for effect in &mut snap.state.apparel_enchant_effects {
        remap_u32_in_place(&mut effect.source.0, remap);
    }
    if let Some(wf) = snap.equipped_weapon_form.as_mut() {
        remap_u32_in_place(wf, remap);
    }
    for (id, _) in &mut snap.item_charges {
        remap_u32_in_place(id, remap);
    }
    for (id, att) in &mut snap.custom_item_enchants {
        remap_u32_in_place(id, remap);
        remap_u32_in_place(&mut att.enchant_id.0, remap);
    }
    for gem in &mut snap.soul_gems {
        remap_u32_in_place(&mut gem.form_id.0, remap);
    }
    for (id, _) in &mut snap.soul_trapped_actors {
        remap_u32_in_place(id, remap);
    }
    for (id, _) in &mut snap.paralyzed_actors {
        remap_u32_in_place(id, remap);
    }
    for (id, _, _) in &mut snap.ai_effect_actors {
        remap_u32_in_place(id, remap);
    }
    for eff in &mut snap.state.active_effects {
        remap_u32_in_place(&mut eff.source.0, remap);
    }
    let remapped_cooldowns = snap
        .state
        .power_cooldowns
        .iter()
        .map(|(&fid, &rem)| (FormId(remap.map(fid.0).unwrap_or(fid.0)), rem))
        .collect();
    snap.state.power_cooldowns = remapped_cooldowns;
    for bound in snap.state.bound_items.values_mut() {
        remap_u32_in_place(&mut bound.item_id.0, remap);
        remap_u32_in_place(&mut bound.source_spell.0, remap);
    }
    if let Some(sum) = snap.state.active_summon.as_mut() {
        remap_u32_in_place(&mut sum.creature_id.0, remap);
        remap_u32_in_place(&mut sum.source_spell.0, remap);
    }
    for pot in &mut snap.state.active_potions {
        remap_u32_in_place(&mut pot.potion_id.0, remap);
    }
    if let Some(p) = snap.state.active_poison.as_mut() {
        remap_u32_in_place(&mut p.potion_id.0, remap);
    }
    if let Ok(encoded) = serde_json::to_value(&snap) {
        *value = encoded;
    }
}

/// Returns the GMST key matching `alchemy_skill` mastery tier for `iMagicMaxPotions*`.
pub fn max_potions_gmst_for_skill(alchemy_skill: u8) -> &'static str {
    match alchemy_skill {
        0..=24 => "iMagicMaxPotionsNovice",
        25..=49 => "iMagicMaxPotionsApprentice",
        50..=74 => "iMagicMaxPotionsJourneyman",
        75..=99 => "iMagicMaxPotionsExpert",
        _ => "iMagicMaxPotionsMaster",
    }
}

// ---- Bevy Plugin & Systems (all strictly gated on `oblivion_game()`) ---------

/// Plugin installing Oblivion magic runtime resources, messages, and systems.
/// Every system is strictly gated on [`nvf_assets::data::oblivion_game`].
pub struct OblivionMagicPlugin;

fn in_playing_or_menu(state: Option<Res<State<PlayState>>>) -> bool {
    state.is_some_and(|s| matches!(s.get(), PlayState::Playing | PlayState::Menu))
}

impl Plugin for OblivionMagicPlugin {
    fn build(&self, app: &mut App) {
        nvf_play::save::add_save_hook(app, SAVE_HOOK);
        app.init_resource::<OblivionMagicRuntime>()
            .init_resource::<OblivionMagicActorEffects>()
            .add_message::<OblivionSpellCastRequest>()
            .add_message::<OblivionMagicProjectileSpawn>()
            .add_message::<OblivionMagicImpactEvent>()
            .add_message::<OblivionEfshVisualRequest>()
            .add_message::<OblivionSummonSpawnRequest>()
            .add_message::<OblivionSummonDespawnRequest>()
            .add_message::<OblivionBoundEquipRequest>()
            .add_message::<OblivionBoundExpireRequest>()
            .add_message::<OblivionMagicSfxRequest>()
            .add_message::<OblivionPotionDrinkRequest>()
            .add_message::<OblivionPoisonApplyRequest>()
            .add_message::<OblivionWeaponRechargeRequest>()
            .add_message::<OblivionStaffCastRequest>()
            .add_systems(
                Update,
                (
                    init_oblivion_magic_data
                        .in_set(PlaySet::Input)
                        .run_if(in_playing_or_menu)
                        .run_if(nvf_assets::data::oblivion_game),
                    sync_oblivion_magic_equipment
                        .in_set(PlaySet::Input)
                        .after(init_oblivion_magic_data)
                        .run_if(in_state(PlayState::Playing))
                        .run_if(nvf_assets::data::oblivion_game)
                        .run_if(crate::world_unheld),
                ),
            )
            .add_systems(
                Update,
                (
                    process_oblivion_magic_item_requests
                        .in_set(PlaySet::Activation)
                        .run_if(in_playing_or_menu)
                        .run_if(nvf_assets::data::oblivion_game),
                    (
                        tick_magic_timers,
                        step_oblivion_projectiles,
                        capture_souls_on_actor_deaths,
                    )
                        .chain()
                        .in_set(PlaySet::Activation)
                        .after(process_oblivion_magic_item_requests)
                        .run_if(in_state(PlayState::Playing))
                        .run_if(nvf_assets::data::oblivion_game)
                        .run_if(crate::world_unheld),
                ),
            );
    }
}

fn init_oblivion_magic_data(
    mut runtime: ResMut<OblivionMagicRuntime>,
    play_world: Option<Res<PlayWorld>>,
    control: Option<Res<PlayerControl>>,
    script: Option<Res<ScriptState>>,
    gmsts: Option<Res<crate::oblivion_gmsts::OblivionGmsts>>,
) {
    if let Some(ctrl) = control {
        runtime.one_hand_weapon_out = ctrl.weapon_out && ctrl.pov == Pov::First;
    }
    if let Some(g) = gmsts.as_deref() {
        let alchemy_skill = script
            .as_deref()
            .and_then(|s| s.rt.as_ref())
            .and_then(|rt| rt.game.player.oblivion.as_ref())
            .map_or(0, |ch| ch.skill(fnv_game::oblivion_rpg::OblivionSkill::Alchemy));
        let key = max_potions_gmst_for_skill(alchemy_skill);
        let fallback = g.int_or("iMagicMaxPotionsNovice", 4).max(1);
        runtime.max_active_potions = g.int_or(key, fallback).max(1) as usize;
        runtime.recharge_gold_mult = g.float_or("fRechargeGoldMult", 1.0).max(0.0);
        runtime.difficulty_damage_mult = g
            .float_or("fDifficultyDamageMultiplier", F_DIFFICULTY_DAMAGE_MULT)
            .max(1.0);
        runtime.timescale = g.float_or("fTimeScale", 30.0).max(0.0);
    }
    if runtime.data.is_none() && !runtime.load_attempted {
        if let Some(pw) = play_world {
            runtime.ensure_loaded(pw.lo);
        }
    }
}

/// Reads the `ENAM` (4-byte enchantment FormID) and optional `ANAM` (`u16` max charge)
/// subrecords of a TES4 `WEAP`/`ARMO`/`CLOT` record directly from `LoadOrder`.
fn read_tes4_item_enchant_id(lo: &fnv_esm::LoadOrder, item_id: FormId) -> (Option<FormId>, Option<u16>) {
    let Some(defs) = lo.index.get(&item_id.0) else {
        return (None, None);
    };
    let Some(last) = defs.last() else {
        return (None, None);
    };
    let rec = lo.records[last.plugin as usize][last.ordinal as usize];
    let Ok(subs) = rec.subrecords() else {
        return (None, None);
    };
    let mut enam = None;
    let mut anam = None;
    for sub in &subs {
        if &sub.sig == b"ENAM" && sub.data.len() >= 4 {
            let fid = u32::from_le_bytes([sub.data[0], sub.data[1], sub.data[2], sub.data[3]]);
            if fid != 0 {
                enam = Some(FormId(fid));
            }
        } else if &sub.sig == b"ANAM" && sub.data.len() >= 2 {
            anam = Some(u16::from_le_bytes([sub.data[0], sub.data[1]]));
        }
    }
    (enam, anam)
}

/// Live equipment sync (`M5` + `GAP-01`): keeps `equipped_apparel_enchants` (including
/// shield constant-effect enchants even when wielding 2H/Bow/Unarmed!), `equipped_weapon_enchant`,
/// `soul_gems`, and `carried_weight` synchronized with `PLAYER_REF`'s live inventory.
fn sync_oblivion_magic_equipment(
    mut runtime: ResMut<OblivionMagicRuntime>,
    play_world: Option<Res<PlayWorld>>,
    mut sim: Option<ResMut<SimState>>,
    mut script: Option<ResMut<ScriptState>>,
) {
    let (Some(pw), Some(sim)) = (play_world, sim.as_deref_mut()) else {
        return;
    };
    if let Ok(enc) = sim.world.encumbrance(FormId::PLAYER_REF) {
        runtime.carried_weight = enc.weight as f32;
    }
    // Keep `Game::player.oblivion_magic` and `OblivionMagicRuntime::state` synced
    // to ONE authoritative source so `M/magic.rs`, `M/stats.rs`, and native saves
    // always reflect live effects, cooldowns, bound items, summons, and potions.
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        if let Some(ch) = rt.game.player.oblivion.as_ref() {
            runtime.actor.form_id = FormId::PLAYER_REF;
            runtime.actor.level = ch.level as u16;
            runtime.sync_actor_from_character(ch);
        }
        if rt.game.player.oblivion_magic.as_ref() != Some(&runtime.state) {
            rt.game.player.oblivion_magic = Some(runtime.state.clone());
        }
    }
    let Some(inv) = sim.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) else {
        return;
    };
    let equipped = inv.equipped();
    let rt_ref = &mut *runtime;
    let Some(data) = rt_ref.data.as_ref() else {
        return;
    };
    let mut hash = 0x9E37_79B9_7F4A_7C15u64;
    for &id in &equipped {
        hash = hash.rotate_left(7) ^ u64::from(id.0);
    }
    hash ^= (rt_ref.custom_item_enchants.len() as u64).rotate_left(19);
    let slgm_count: u64 = inv
        .iter()
        .filter(|&(id, c)| c > 0 && data.soul_gems.contains_key(&id))
        .map(|(id, c)| u64::from(id.0) ^ (c as u64))
        .sum();
    hash ^= slgm_count.rotate_left(13);
    if hash == rt_ref.last_synced_equip_hash {
        return;
    }
    rt_ref.last_synced_equip_hash = hash;

    // Persist outgoing equipped weapon's remaining charge across gear swaps!
    if let Some((prev_id, prev_charge)) = rt_ref
        .equipped_weapon_enchant
        .as_ref()
        .map(|w| (w.form_id, w.current_charge))
    {
        rt_ref.item_charges.insert(prev_id, prev_charge);
    }

    // 1. Recompute constant-effect apparel enchantments (including worn shield even with 2H/Bow!).
    let mut next_apparel = BTreeMap::new();
    let mut next_weapon_ench: Option<EquippedEnchantedItem> = None;
    for &item_id in &equipped {
        let custom_att = rt_ref.custom_item_enchants.get(&item_id).cloned();
        let (enam, anam) = if let Some(ref att) = custom_att {
            (Some(att.enchant_id), Some(att.max_charge.round().max(1.0) as u16))
        } else {
            read_tes4_item_enchant_id(pw.lo, item_id)
        };
        let Some(ench_id) = enam else { continue };
        let Some(ench_def) = data.enchantments.get(&ench_id) else { continue };
        match ench_def.enchantment_type {
            EnchantmentType::Apparel => {
                next_apparel.insert(item_id, ench_def.clone());
            }
            EnchantmentType::Weapon | EnchantmentType::Staff => {
                let max_charge = custom_att
                    .as_ref()
                    .map(|a| a.max_charge)
                    .filter(|&c| c > 0.0)
                    .or_else(|| anam.map(f32::from).filter(|&c| c > 0.0))
                    .unwrap_or_else(|| (ench_def.charge_amount as f32).max(100.0));
                let cur_charge = rt_ref
                    .item_charges
                    .get(&item_id)
                    .copied()
                    .or_else(|| {
                        rt_ref
                            .equipped_weapon_enchant
                            .as_ref()
                            .filter(|w| w.form_id == item_id)
                            .map(|w| w.current_charge)
                    })
                    .unwrap_or(max_charge)
                    .clamp(0.0, max_charge);
                rt_ref.item_charges.insert(item_id, cur_charge);
                next_weapon_ench = Some(EquippedEnchantedItem {
                    form_id: item_id,
                    enchantment: ench_def.clone(),
                    current_charge: cur_charge,
                    max_charge,
                });
            }
            EnchantmentType::Scroll => {}
        }
    }
    rt_ref.equipped_apparel_enchants = next_apparel;
    rt_ref.equipped_weapon_enchant = next_weapon_ench;

    // 2. Reconcile carried Soul Gems without truncating stacks > 32, preserving
    //    any already-captured souls in existing runtime slots.
    let mut existing_by_id: HashMap<FormId, Vec<InventorySoulGem>> = HashMap::new();
    for gem in rt_ref.soul_gems.drain(..) {
        existing_by_id.entry(gem.form_id).or_default().push(gem);
    }
    let mut reconciled = Vec::new();
    for (id, count) in inv.iter() {
        if count <= 0 {
            continue;
        }
        let Some(def) = data.soul_gems.get(&id) else {
            continue;
        };
        let mut prior = existing_by_id.remove(&id).unwrap_or_default();
        // Keep filled souls first when reconciling trimmed stacks.
        prior.sort_by_key(|g| if g.soul != SoulLevel::None { 0u8 } else { 1u8 });
        let target_n = count as usize;
        for idx in 0..target_n {
            if let Some(g) = prior.get(idx) {
                reconciled.push(*g);
            } else {
                reconciled.push(InventorySoulGem::from_def(def));
            }
        }
    }
    rt_ref.soul_gems = reconciled;
    recompute_oblivion_apparel_enchants(&mut runtime);
}

/// Processes live Potion drinking (max-4 cap), Poison coating, Soul Gem weapon recharging,
/// and Staff cast-on-use requests (`C6` + `M5`).
#[allow(clippy::too_many_arguments)]
fn process_oblivion_magic_item_requests(
    mut runtime: ResMut<OblivionMagicRuntime>,
    play_world: Option<Res<PlayWorld>>,
    mut sim: Option<ResMut<SimState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut drink_reqs: MessageReader<OblivionPotionDrinkRequest>,
    mut poison_reqs: MessageReader<OblivionPoisonApplyRequest>,
    mut recharge_reqs: MessageReader<OblivionWeaponRechargeRequest>,
    mut staff_reqs: MessageReader<OblivionStaffCastRequest>,
    mut cast_reqs: MessageWriter<OblivionSpellCastRequest>,
    mut proj_spawns: MessageWriter<OblivionMagicProjectileSpawn>,
    mut sfx_out: MessageWriter<OblivionMagicSfxRequest>,
) {
    if runtime.data.is_none() && !runtime.load_attempted {
        if let Some(pw) = play_world.as_deref() {
            runtime.ensure_loaded(pw.lo);
        }
    }
    let Some(data) = runtime.data.clone() else {
        drink_reqs.clear();
        poison_reqs.clear();
        recharge_reqs.clear();
        staff_reqs.clear();
        return;
    };

    // 1. Potions (enforcing GMST-scaled active potion cap + checked removal).
    for req in drink_reqs.read() {
        let Some(pot) = data.potions.get(&req.potion_id) else {
            continue;
        };
        if let Some(sim_st) = sim.as_deref_mut() {
            if sim_st.world.item_count(FormId::PLAYER_REF, req.potion_id).unwrap_or(0) < 1 {
                continue;
            }
        }
        let cap = if runtime.max_active_potions > 0 {
            runtime.max_active_potions
        } else {
            fnv_game::oblivion_magic::MAX_ACTIVE_POTIONS
        };
        if runtime.state.active_potions.len() >= cap {
            if let Some(h) = hud.as_deref_mut() {
                h.show(format!(
                    "Cannot drink more than {cap} potions at once ({}/{cap}).",
                    runtime.state.active_potions.len()
                ));
            }
            sfx_out.write(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Fail,
                path: school_fail_sfx(MagicSchool::Restoration).to_owned(),
                at: None,
            });
            crate::oblivion_telemetry::emit(
                "potion_consume",
                serde_json::json!({
                    "potion_id": format!("{:08X}", req.potion_id.0),
                    "count_delta": 0,
                    "hp_delta": 0.0,
                    "mp_delta": 0.0,
                    "sp_delta": 0.0,
                    "drink_sfx_played": false,
                    "fifth_potion_blocked": true,
                    "active_potion_count": runtime.state.active_potions.len(),
                }),
            );
            continue;
        }
        if let Some(sim_st) = sim.as_deref_mut() {
            if sim_st.world.remove_item(FormId::PLAYER_REF, req.potion_id, 1).ok() != Some(1) {
                continue;
            }
        }
        match drink_oblivion_potion(&mut runtime, pot) {
            Ok((out, sfx)) => {
                let mut hp_delta = 0.0f32;
                let mut mp_delta = 0.0f32;
                let mut sp_delta = 0.0f32;
                // Apply immediate potion effects to live OblivionCharacterState & sync back.
                if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                    if let Some(ch) = rt.game.player.oblivion.as_mut() {
                        let (hp0, mp0, sp0) = (ch.health, ch.magicka, ch.fatigue);
                        let snap = runtime.actor.clone();
                        for eff in &pot.effects {
                            let exec = execute_effect(eff, &data, &snap, &snap, 1.0);
                            let school = data
                                .effect_by_sig(eff.effect_sig)
                                .map_or(MagicSchool::Restoration, |m| m.school);
                            apply_self_effect_outcome(
                                &mut runtime,
                                ch,
                                pot.form_id,
                                school,
                                0.0,
                                ActiveEffectSourceKind::Potion,
                                &exec,
                                true,
                            );
                        }
                        hp_delta = ch.health - hp0;
                        mp_delta = ch.magicka - mp0;
                        sp_delta = ch.fatigue - sp0;
                        runtime.sync_actor_from_character(ch);
                        if hp_delta > 0.0 {
                            if let Some(extra) = rt.game.extra.get_mut(&FormId::PLAYER_REF) {
                                if let Some(dmg) = extra.damage.as_mut() {
                                    *dmg = (*dmg - f64::from(hp_delta)).max(0.0);
                                }
                            }
                        }
                    }
                    rt.game.player.oblivion_magic = Some(runtime.state.clone());
                }
                sfx_out.write(sfx);
                crate::oblivion_telemetry::emit(
                    "potion_consume",
                    serde_json::json!({
                        "potion_id": format!("{:08X}", pot.form_id.0),
                        "potion_name": pot.name,
                        "count_delta": -1,
                        "hp_delta": hp_delta,
                        "mp_delta": mp_delta,
                        "sp_delta": sp_delta,
                        "drink_sfx_played": true,
                        "fifth_potion_blocked": false,
                        "active_potion_count": out.active_potion_count,
                    }),
                );
                info!(
                    "oblivion magic: drank potion {} ({}/{cap} active)",
                    pot.name,
                    out.active_potion_count,
                );
            }
            Err(PotionError::PotionCapReached { active, max }) => {
                if let Some(sim_st) = sim.as_deref_mut() {
                    let _ = sim_st.world.add_item(FormId::PLAYER_REF, req.potion_id, 1);
                }
                if let Some(h) = hud.as_deref_mut() {
                    h.show(format!("Cannot drink more than {max} potions at once ({active}/{max})."));
                }
                sfx_out.write(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Fail,
                    path: school_fail_sfx(MagicSchool::Restoration).to_owned(),
                    at: None,
                });
                crate::oblivion_telemetry::emit(
                    "potion_consume",
                    serde_json::json!({
                        "potion_id": format!("{:08X}", req.potion_id.0),
                        "count_delta": 0,
                        "hp_delta": 0.0,
                        "mp_delta": 0.0,
                        "sp_delta": 0.0,
                        "drink_sfx_played": false,
                        "fifth_potion_blocked": true,
                        "active_potion_count": active,
                    }),
                );
            }
            Err(PotionError::EmptyPotion) => {
                if let Some(sim_st) = sim.as_deref_mut() {
                    let _ = sim_st.world.add_item(FormId::PLAYER_REF, req.potion_id, 1);
                }
            }
        }
    }

    // 2. Poisons (1-charge coating on poisonable weapon + checked removal).
    for req in poison_reqs.read() {
        let Some(pot) = data.potions.get(&req.poison_id) else {
            continue;
        };
        if !pot.is_poison(&data) {
            continue;
        }
        if let Some(sim_st) = sim.as_deref_mut() {
            if sim_st.world.item_count(FormId::PLAYER_REF, req.poison_id).unwrap_or(0) < 1 {
                continue;
            }
        }
        if let Some(sim_st) = sim.as_deref_mut() {
            if sim_st.world.remove_item(FormId::PLAYER_REF, req.poison_id, 1).ok() != Some(1) {
                continue;
            }
        }
        if let Some(sfx) = apply_oblivion_poison(&mut runtime, pot) {
            sfx_out.write(sfx);
            if let Some(h) = hud.as_deref_mut() {
                h.show(format!("Poisoned weapon with {}.", pot.name));
            }
        } else if let Some(sim_st) = sim.as_deref_mut() {
            let _ = sim_st.world.add_item(FormId::PLAYER_REF, req.poison_id, 1);
        }
    }

    // 3. Soul Gem Recharge (Azura's Star empties cleanly without consumption).
    for req in recharge_reqs.read() {
        if let Some(out) = recharge_oblivion_weapon(&mut runtime, req.gem_index) {
            if let Some(h) = hud.as_deref_mut() {
                h.show(format!("Recharged weapon (+{:.0} charge).", out.charge_restored));
            }
            sfx_out.write(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Equip,
                path: SPELL_EQUIP_SOUND_VFS.to_owned(),
                at: None,
            });
        }
    }

    // 4. Enchanted Staff Cast-on-Use (`C6`).
    for req in staff_reqs.read() {
        let Some(mut staff_item) = runtime.equipped_weapon_enchant.take() else {
            continue;
        };
        match cast_staff(&staff_item.enchantment, &mut staff_item.current_charge, &data, false) {
            Ok(specs) => {
                runtime.state.break_invisibility_on_action(false);
                let first_sig = staff_item.enchantment.effects.first().map_or([0; 4], |e| e.effect_sig);
                let primary_school = data
                    .effect_by_sig(first_sig)
                    .map_or(MagicSchool::Destruction, |m| m.school);
                let (cast_sfx, _, _, _) = resolve_effect_sfx(&data, first_sig, primary_school);
                let clip_path = spell_cast_anim_path(req.perspective, SpellCastRange::Target, false);
                cast_reqs.write(OblivionSpellCastRequest {
                    caster: FormId::PLAYER_REF,
                    spell_id: staff_item.form_id,
                    school: primary_school,
                    delivery: CastDelivery::OnTarget,
                    perspective: req.perspective,
                    clip_path,
                    cast_sound_path: cast_sfx.clone(),
                    magicka_cost: 0.0,
                });
                sfx_out.write(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Cast,
                    path: cast_sfx,
                    at: Some(req.origin),
                });
                for (eff, spec) in staff_item.enchantment.effects.iter().zip(specs.iter()) {
                    let mgef = data.effect_by_sig(eff.effect_sig);
                    let school = mgef.map_or(primary_school, |m| m.school);
                    let nif_path = resolve_effect_nif(mgef, school);
                    let (_, bolt_sfx, hit_sfx, area_sfx) = resolve_effect_sfx(&data, eff.effect_sig, school);
                    let cues = data.effect_cues(eff.effect_sig);
                    let efsh = data.effect_shader(cues.effect_shader_id).cloned();
                    let speed = if spec.projectile_speed > 0.0 { spec.projectile_speed } else { 1000.0 };
                    let vel = [req.look_dir[0] * speed, req.look_dir[1] * speed, req.look_dir[2] * speed];
                    let proj_id = runtime.alloc_projectile_id();
                    runtime.projectiles.push(OblivionProjectile {
                        id: proj_id,
                        caster: FormId::PLAYER_REF,
                        spell_id: staff_item.form_id,
                        effect: *eff,
                        school,
                        delivery: CastDelivery::OnTarget,
                        nif_path: nif_path.clone(),
                        pos: req.origin,
                        vel,
                        area_radius: spec.area_radius,
                        ignores_los: false,
                        effectiveness: 1.0,
                        disable_reflect_absorb: false,
                        magicka_cost: staff_item.enchantment.enchant_cost as f32,
                        bolt_sound_path: bolt_sfx.clone(),
                        hit_sound_path: hit_sfx,
                        area_sound_path: area_sfx,
                        light_id: cues.light_id,
                        efsh,
                        age_secs: 0.0,
                    });
                    proj_spawns.write(OblivionMagicProjectileSpawn {
                        projectile_id: proj_id,
                        caster: FormId::PLAYER_REF,
                        spell_id: staff_item.form_id,
                        effect_sig: eff.effect_sig,
                        school,
                        delivery: CastDelivery::OnTarget,
                        nif_path,
                        origin: req.origin,
                        velocity: vel,
                        area_radius: spec.area_radius,
                        bolt_sound_path: bolt_sfx.clone(),
                        light_id: cues.light_id,
                    });
                    sfx_out.write(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Bolt,
                        path: bolt_sfx,
                        at: Some(req.origin),
                    });
                }
            }
            Err(CastError::InsufficientCharge { .. }) => {
                if let Some(h) = hud.as_deref_mut() {
                    h.show("Staff does not have enough charge.".to_string());
                }
                sfx_out.write(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Fail,
                    path: school_fail_sfx(MagicSchool::Destruction).to_owned(),
                    at: Some(req.origin),
                });
            }
            Err(_) => {}
        }
        runtime.equipped_weapon_enchant = Some(staff_item);
    }
}

/// Live timer tick (`M2` + `M6`): converts real `dt` to in-game seconds for
/// 24h Greater Power cooldowns, reverts expired temporary buffs/debuffs, and ticks NPC timers.
/// Note: Vitals regen is owned exclusively by the single pause-aware vitals tick (Blade14).
fn tick_magic_timers(
    time: Res<Time>,
    mut runtime: ResMut<OblivionMagicRuntime>,
    mut actor_effects: ResMut<OblivionMagicActorEffects>,
    mut script: Option<ResMut<ScriptState>>,
    mut summon_despawns: MessageWriter<OblivionSummonDespawnRequest>,
    mut bound_expires: MessageWriter<OblivionBoundExpireRequest>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    let scale = if runtime.timescale.is_finite() && runtime.timescale >= 0.0 {
        runtime.timescale
    } else {
        30.0
    };
    let game_dt = dt * scale;
    let character = script
        .as_deref_mut()
        .and_then(|s| s.rt.as_mut())
        .and_then(|rt| rt.game.player.oblivion.as_mut());
    let events = advance_magic_timers_no_regen(&mut runtime, character, dt, game_dt);
    actor_effects.tick(dt);
    for ev in events.summon_despawns {
        summon_despawns.write(ev);
    }
    for ev in events.bound_expires {
        bound_expires.write(ev);
    }
}

/// Converts the live Oblivion UI difficulty slider (`0..=100`, default `50`) to
/// the normalized formula slider (`-1.0..=1.0`, default `0.0`).
#[inline]
pub fn live_difficulty_slider() -> f32 {
    (f32::from(crate::oblivion_menu::assets::current_difficulty()) - 50.0) / 50.0
}

/// Resolves an actor's canonical Oblivion soul size and NPC flag from live
/// `SimState` / `ScriptState` records (`NPC_` -> `Grand`, `is_npc = true`;
/// `CREA` -> level-scaled `SoulLevel`, `is_npc = false`).
pub fn resolve_actor_soul(
    target_id: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
) -> (SoulLevel, bool) {
    let base = sim.and_then(|s| s.base_of(target_id.0)).unwrap_or(target_id);
    if let Some(rt) = script.and_then(|s| s.rt.as_ref()) {
        if let Some(def) = rt.game.data.actors.get(&base) {
            if &def.sig == b"NPC_" {
                return (SoulLevel::Grand, true);
            }
            let lvl = if def.pc_level_mult {
                let plvl = rt.game.player.oblivion.as_ref().map_or(1u32, |o| o.level).max(1);
                let scaled = (f64::from(plvl) * (def.level_raw as f64 / 1000.0)).round() as i64;
                let lo = def.calc_min.max(1);
                let hi = if def.calc_max > 0 { def.calc_max.max(lo) } else { scaled.max(lo) };
                scaled.clamp(lo, hi) as u16
            } else {
                def.level_raw.max(1) as u16
            };
            let soul = match lvl {
                0..=3 => SoulLevel::Petty,
                4..=7 => SoulLevel::Lesser,
                8..=13 => SoulLevel::Common,
                14..=19 => SoulLevel::Greater,
                _ => SoulLevel::Grand,
            };
            return (soul, false);
        }
    }
    (SoulLevel::Common, false)
}

/// Atomically consumes a target's Soul Trap timer (at-most-once) and captures
/// its actual soul level into `runtime.soul_gems`.
pub fn try_capture_soul_once(
    runtime: &mut OblivionMagicRuntime,
    actor_effects: &mut OblivionMagicActorEffects,
    target: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
) -> Option<SoulTrapResult> {
    actor_effects.soul_trapped.remove(&target)?;
    let (soul, is_npc) = resolve_actor_soul(target, sim, script);
    Some(capture_soul(&mut runtime.soul_gems, soul, is_npc, true))
}

/// Builds a target [`EffectActorSnapshot`] populated from live `SimState`,
/// `ScriptState`, and `OblivionMagicActorEffects` records (level, creature/undead
/// classification, live resource pools, defenses, and active statuses; `P1-06`/`P1-07`).
pub fn build_target_effect_snapshot(
    target_id: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
) -> EffectActorSnapshot {
    build_target_effect_snapshot_with_effects(target_id, sim, script, None)
}

/// Variant of [`build_target_effect_snapshot`] that also folds in live per-actor
/// Soul Trap, Paralyze, Magicka, and Fatigue deltas from `OblivionMagicActorEffects`.
pub fn build_target_effect_snapshot_with_effects(
    target_id: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
    actor_effects: Option<&OblivionMagicActorEffects>,
) -> EffectActorSnapshot {
    let mut snap = EffectActorSnapshot {
        form_id: target_id,
        ..Default::default()
    };
    if let Some(sim_st) = sim {
        if let Some(base) = sim_st.base_of(target_id.0) {
            if let Some(rt) = script.and_then(|s| s.rt.as_ref()) {
                if let Some(def) = rt.game.data.actors.get(&base) {
                    let raw = if def.pc_level_mult {
                        let plvl = rt.game.player.oblivion.as_ref().map_or(1u32, |o| o.level).max(1);
                        let scaled = (f64::from(plvl) * (def.level_raw as f64 / 1000.0)).round() as i64;
                        let lo = def.calc_min.max(1);
                        let hi = if def.calc_max > 0 { def.calc_max.max(lo) } else { scaled.max(lo) };
                        scaled.clamp(lo, hi) as u16
                    } else {
                        def.level_raw.max(1) as u16
                    };
                    snap.level = raw;
                    let is_creature = &def.sig == b"CREA";
                    snap.is_creature = is_creature;
                    let edid_lc = sim_st
                        .forms
                        .get(base)
                        .and_then(|b| b.edid.clone())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    snap.is_ghost = is_creature
                        && (edid_lc.contains("ghost")
                            || edid_lc.contains("wraith")
                            || edid_lc.contains("specter")
                            || edid_lc.contains("spectral")
                            || edid_lc.contains("ethereal"));
                    snap.is_undead = is_creature
                        && (snap.is_ghost
                            || edid_lc.contains("zombie")
                            || edid_lc.contains("skeleton")
                            || edid_lc.contains("lich")
                            || edid_lc.contains("vamp")
                            || edid_lc.contains("undead"));
                    // Baseline max pools from actor record level & base health.
                    let max_hp = (def.base_health.max(1) as f32).max(20.0 + f32::from(raw) * 10.0);
                    let max_mp = (40.0 + f32::from(raw) * 8.0).max(40.0);
                    let max_fp = (100.0 + f32::from(raw) * 6.0).max(100.0);
                    snap.max_health = max_hp;
                    snap.health = max_hp;
                    snap.max_magicka = max_mp;
                    snap.magicka = max_mp;
                    snap.max_fatigue = max_fp;
                    snap.fatigue = max_fp;
                    if snap.is_undead {
                        snap.resists.frost = snap.resists.frost.max(50.0);
                        snap.resists.poison = 100.0;
                        snap.resists.disease = 100.0;
                    }
                    if let Some(extra) = rt.game.extra.get(&target_id) {
                        snap.paralyzed = extra.unconscious;
                        if let Some(dmg) = extra.damage {
                            snap.health = (snap.max_health - dmg as f32).clamp(0.0, snap.max_health);
                        }
                    }
                } else if let Some(extra) = rt.game.extra.get(&target_id) {
                    snap.paralyzed = extra.unconscious;
                }
            }
        }
    }
    if let Some(ae) = actor_effects {
        snap.soul_trapped |= ae.is_soul_trapped(target_id);
        snap.paralyzed |= ae.is_paralyzed(target_id);
        if let Some(&dm) = ae.target_magicka_delta.get(&target_id) {
            snap.magicka = (snap.magicka + dm).clamp(0.0, snap.max_magicka.max(snap.magicka));
        }
        if let Some(&df) = ae.target_fatigue_delta.get(&target_id) {
            snap.fatigue = (snap.fatigue + df).clamp(0.0, snap.max_fatigue.max(snap.fatigue));
        }
        if let Some(attr_map) = ae.target_attribute_deltas.get(&target_id) {
            for (&idx, &delta) in attr_map {
                if let Some(slot) = snap.attributes.get_mut(idx as usize) {
                    *slot = (*slot + delta).max(0.0);
                }
            }
        }
        if let Some(skill_map) = ae.target_skill_deltas.get(&target_id) {
            for (&idx, &delta) in skill_map {
                if let Some(slot) = snap.skills.get_mut(idx as usize) {
                    *slot = (*slot + delta).max(0.0);
                }
            }
        }
    }
    snap
}

/// Applies a resolved MGEF outcome onto an NPC/creature target in the live world
/// (`M2` + `M3` + `P1-06` + `P1-07`: health damage/healing via `apply_hit`,
/// Soul Trap registration, Paralyze, Mind Control `MagicAiEvent`, Disintegrate,
/// Reanimate, and `SEFF` script effect dispatch).
#[allow(clippy::too_many_arguments)]
pub fn apply_magic_outcome_to_target(
    target_id: FormId,
    caster_id: FormId,
    spell_id: FormId,
    pos: [f32; 3],
    outcome: &EffectExecOutcome,
    actor_effects: &mut OblivionMagicActorEffects,
    script: Option<&mut ScriptState>,
    sim: Option<&mut SimState>,
    stats: Option<&mut CombatStats>,
    feedback: Option<&mut HitFeedback>,
    hud: Option<&mut HudMessage>,
    actor_hits: &mut MessageWriter<ActorHit>,
) {
    apply_magic_outcome_to_target_with_gmst(
        target_id,
        caster_id,
        spell_id,
        pos,
        outcome,
        F_DIFFICULTY_DAMAGE_MULT,
        actor_effects,
        script,
        sim,
        stats,
        feedback,
        hud,
        actor_hits,
    );
}

/// Variant of [`apply_magic_outcome_to_target`] accepting the live GMST
/// `fDifficultyDamageMultiplier` instead of a hardcoded constant.
#[allow(clippy::too_many_arguments)]
pub fn apply_magic_outcome_to_target_with_gmst(
    target_id: FormId,
    caster_id: FormId,
    spell_id: FormId,
    pos: [f32; 3],
    outcome: &EffectExecOutcome,
    difficulty_damage_mult: f32,
    actor_effects: &mut OblivionMagicActorEffects,
    mut script: Option<&mut ScriptState>,
    sim: Option<&mut SimState>,
    stats: Option<&mut CombatStats>,
    feedback: Option<&mut HitFeedback>,
    hud: Option<&mut HudMessage>,
    actor_hits: &mut MessageWriter<ActorHit>,
) {
    let slider = live_difficulty_slider();
    // Direct Health damage goes through authoritative `apply_hit` (`rt.game.hit` ->
    // `is_essential` unconsciousness, `ON_HIT`, `ON_DEATH`, `ActorHit`).
    if outcome.target_health_delta < 0.0 && target_id != FormId::PLAYER_REF {
        let raw_dmg = -outcome.target_health_delta;
        let source = if caster_id == FormId::PLAYER_REF {
            DamageSourceKind::PlayerDirect
        } else {
            DamageSourceKind::NpcVsNpc
        };
        let scaled = raw_dmg
            * difficulty_damage_mult_with_gmst(
                slider,
                source,
                false,
                difficulty_damage_mult.max(1.0),
            );
        if let (Some(sim_st), Some(st), Some(fb)) = (sim, stats, feedback) {
            let info = fnv_game::combat::HitInfo {
                attacker: Some(caster_id),
                weapon: Some(spell_id),
                hit_pos: Some(pos),
                ..fnv_game::combat::HitInfo::default()
            };
            let _ = apply_hit(
                script.as_deref_mut(),
                sim_st,
                target_id,
                scaled,
                info,
                st,
                fb,
                hud,
                actor_hits,
                &[],
                false,
                None,
            );
        }
    } else if outcome.target_health_delta > 0.0 && target_id != FormId::PLAYER_REF {
        // Restore Health on living NPC target by reducing tracked Health damage.
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            let extra = rt.game.extra.entry(target_id).or_default();
            if let Some(dmg) = extra.damage.as_mut() {
                *dmg = (*dmg - f64::from(outcome.target_health_delta)).max(0.0);
            }
        }
    }
    // Debit/restore target Magicka, Fatigue, attributes, and skills on ABFA/ABSP/Drain/Damage/Absorb.
    let res_dur = outcome.duration_secs.max(1.0);
    if outcome.target_magicka_delta.abs() > 1e-6 && target_id != FormId::PLAYER_REF {
        *actor_effects.target_magicka_delta.entry(target_id).or_insert(0.0) +=
            outcome.target_magicka_delta;
        actor_effects.touch_target_resource_timer(target_id, res_dur);
    }
    if outcome.target_fatigue_delta.abs() > 1e-6 && target_id != FormId::PLAYER_REF {
        *actor_effects.target_fatigue_delta.entry(target_id).or_insert(0.0) +=
            outcome.target_fatigue_delta;
        actor_effects.touch_target_resource_timer(target_id, res_dur);
    }
    if !outcome.attribute_deltas.is_empty() && target_id != FormId::PLAYER_REF {
        let map = actor_effects.target_attribute_deltas.entry(target_id).or_default();
        for &(attr, delta) in &outcome.attribute_deltas {
            *map.entry(attr.index() as u16).or_insert(0.0) += delta;
        }
        actor_effects.touch_target_resource_timer(target_id, res_dur);
    }
    if !outcome.skill_deltas.is_empty() && target_id != FormId::PLAYER_REF {
        let map = actor_effects.target_skill_deltas.entry(target_id).or_default();
        for &(skill, delta) in &outcome.skill_deltas {
            *map.entry(skill.index() as u16).or_insert(0.0) += delta;
        }
        actor_effects.touch_target_resource_timer(target_id, res_dur);
    }
    if let Some(dur) = outcome.soul_trap_duration {
        let entry = actor_effects.soul_trapped.entry(target_id).or_insert(0.0);
        *entry = entry.max(dur.max(1.0));
    }
    if outcome.flags.paralyzed == Some(true) {
        let entry = actor_effects.paralyzed.entry(target_id).or_insert(0.0);
        *entry = entry.max(outcome.duration_secs.max(1.0));
    } else if outcome.flags.paralyzed == Some(false) {
        actor_effects.paralyzed.remove(&target_id);
    }
    if let Some(ai_ev) = outcome.ai_event {
        actor_effects
            .ai_effects
            .insert(target_id, (ai_ev, outcome.duration_secs.max(1.0)));
    }
    if let Some(lvl) = outcome.reanimate_level {
        actor_effects.pending_reanimates.push((target_id, lvl));
    }
    // Prevent duplicate SEFF/OnMagicEffectHit dispatch: fire immediately when
    // ScriptState is available, and only queue onto pending_script_effects otherwise.
    if outcome.script_effect_pending {
        if let Some(rt) = script.and_then(|s| s.rt.as_mut()) {
            rt.game.dispatch_event(
                "OnMagicEffectHit",
                vec![fnv_script::vm::XVal::Ref(spell_id.0)],
                Some(target_id),
            );
        } else {
            actor_effects.pending_script_effects.push((spell_id, target_id));
        }
    }
}

/// Real spell projectile collision & MGEF delivery (`M2` + `M3` + `GAP-12` + `GAP-18`):
/// raycasts every in-flight projectile segment via `PhysState::ray`, resolves actor/world/lock
/// hits immediately, applies AoE splash via `HitVolumes::living`, executes `apply_hit`,
/// `Open Lock` (0 bounty), `Soul Trap`, `Paralyze`, `MagicAiEvent`, and awards school XP.
#[allow(clippy::too_many_arguments)]
fn step_oblivion_projectiles(
    time: Res<Time>,
    mut runtime: ResMut<OblivionMagicRuntime>,
    mut actor_effects: ResMut<OblivionMagicActorEffects>,
    mut phys: Option<ResMut<PhysState>>,
    hitvols: Option<Res<HitVolumes>>,
    mut sim: Option<ResMut<SimState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut stats: Option<ResMut<CombatStats>>,
    mut feedback: Option<ResMut<HitFeedback>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut actor_hits: MessageWriter<ActorHit>,
    mut impacts: MessageWriter<OblivionMagicImpactEvent>,
    mut efsh: MessageWriter<OblivionEfshVisualRequest>,
    mut sfx: MessageWriter<OblivionMagicSfxRequest>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    let Some(data) = runtime.data.clone() else {
        return;
    };
    let caster_snap = runtime.actor.clone();
    let pending = std::mem::take(&mut runtime.projectiles);
    let mut keep = Vec::with_capacity(pending.len());

    for mut proj in pending {
        let prev = proj.pos;
        let step = [proj.vel[0] * dt, proj.vel[1] * dt, proj.vel[2] * dt];
        let seg_len = (step[0] * step[0] + step[1] * step[1] + step[2] * step[2]).sqrt();
        let next = [prev[0] + step[0], prev[1] + step[1], prev[2] + step[2]];

        let ray_hit = if seg_len > 1e-4 {
            let dir = [step[0] / seg_len, step[1] / seg_len, step[2] / seg_len];
            phys.as_deref_mut()
                .and_then(|p| p.ray(prev, dir, seg_len, Filter::default()))
        } else {
            None
        };

        if let Some(hit) = ray_hit {
            proj.pos = hit.point;
            let mut hit_actors: Vec<FormId> = Vec::new();
            let mut hit_ref: Option<FormId> = None;

            match hit.owner {
                Owner::Actor { form_id, .. } if form_id != FormId::PLAYER_REF.0 => {
                    hit_actors.push(FormId(form_id));
                }
                Owner::Ref { form_id, .. } => {
                    hit_ref = Some(FormId(form_id));
                }
                _ => {}
            }

            // AoE splash hits living actors within `area_radius` (`HitVolumes::living`).
            if proj.area_radius > 0.0 {
                let r_sq = proj.area_radius * proj.area_radius;
                if let Some(hv) = hitvols.as_deref() {
                    for &(fid, feet) in &hv.living {
                        let dx = feet[0] - hit.point[0];
                        let dy = feet[1] - hit.point[1];
                        let dz = (feet[2] + 64.0) - hit.point[2];
                        if dx * dx + dy * dy + dz * dz <= r_sq {
                            let id = FormId(fid);
                            if !hit_actors.contains(&id) {
                                hit_actors.push(id);
                            }
                        }
                    }
                }
            }

            // Handle `Open Lock` (`OPEN`) on targeted locked door/container (0 crime bounty, `GAP-18`).
            if proj.effect.effect_sig == *b"OPEN" {
                if let (Some(ref_id), Some(sim_st)) = (hit_ref, sim.as_deref_mut()) {
                    let power = (proj.effect.magnitude as f32 * proj.effectiveness).floor() as u8;
                    let locked_lvl = sim_st
                        .world
                        .peek(ref_id)
                        .and_then(|r| r.lock.as_ref())
                        .filter(|l| l.locked)
                        .map(|l| l.level);
                    if let Some(lvl) = locked_lvl {
                        if lvl < 100 && power >= lvl {
                            let _ = sim_st.world.unlock(ref_id);
                            if let Some(h) = hud.as_deref_mut() {
                                h.show("Lock opened by magic.".to_string());
                            }
                            info!("oblivion magic: Open Lock (power={power}) unlocked {ref_id} (0 bounty)");
                        } else if let Some(h) = hud.as_deref_mut() {
                            h.show("Lock is too hard for this Open spell.".to_string());
                        }
                    }
                }
            }

            if hit_actors.is_empty() {
                let dummy = EffectActorSnapshot { form_id: hit_ref.unwrap_or(FormId(0)), ..Default::default() };
                let outcome = execute_effect(&proj.effect, &data, &caster_snap, &dummy, proj.effectiveness);
                sfx.write(OblivionMagicSfxRequest {
                    kind: if proj.area_radius > 0.0 { MagicSfxKind::Area } else { MagicSfxKind::Hit },
                    path: if proj.area_radius > 0.0 { proj.area_sound_path.clone() } else { proj.hit_sound_path.clone() },
                    at: Some(hit.point),
                });
                impacts.write(OblivionMagicImpactEvent {
                    caster: proj.caster,
                    target: dummy.form_id,
                    spell_id: proj.spell_id,
                    position: hit.point,
                    effect_sig: proj.effect.effect_sig,
                    school: proj.school,
                    nif_path: proj.nif_path,
                    efsh: proj.efsh,
                    hit_sound_path: proj.hit_sound_path,
                    area_sound_path: proj.area_sound_path,
                    outcome,
                });
            } else {
                // Award school XP on hitting a valid actor target.
                if let Some(ch) = script
                    .as_deref_mut()
                    .and_then(|s| s.rt.as_mut())
                    .and_then(|rt| rt.game.player.oblivion.as_mut())
                {
                    let _ = ch.add_skill_xp(proj.school.as_skill(), proj.school.cast_xp());
                }
                for target_id in hit_actors {
                    let target_snap = build_target_effect_snapshot_with_effects(
                        target_id,
                        sim.as_deref(),
                        script.as_deref(),
                        Some(&actor_effects),
                    );
                    let roll_reflect = ((proj.age_secs * 13.7 + hit.point[0] * 0.017 + target_id.0 as f32 * 0.003).abs()).fract();
                    let roll_absorb = ((proj.age_secs * 29.3 + hit.point[1] * 0.019 + target_id.0 as f32 * 0.007).abs()).fract();
                    let resolution = resolve_hostile_magic_hit(
                        &proj.effect,
                        &data,
                        &caster_snap,
                        &target_snap,
                        proj.effectiveness,
                        proj.magicka_cost,
                        proj.disable_reflect_absorb,
                        roll_reflect,
                        roll_absorb,
                    );
                    let (impact_caster, impact_target, outcome) = match resolution {
                        HostileHitResolution::Reflected {
                            caster_absorbed,
                            caster_magicka_restored,
                            outcome: refl_out,
                        } => {
                            if caster_absorbed {
                                if proj.caster == FormId::PLAYER_REF {
                                    if let Some(ch) = script
                                        .as_deref_mut()
                                        .and_then(|s| s.rt.as_mut())
                                        .and_then(|rt| rt.game.player.oblivion.as_mut())
                                    {
                                        ch.magicka = (ch.magicka + caster_magicka_restored)
                                            .min(ch.max_magicka());
                                        runtime.sync_actor_from_character(ch);
                                    }
                                }
                                (target_id, proj.caster, refl_out)
                            } else {
                                if proj.caster == FormId::PLAYER_REF {
                                    if let Some(ch) = script
                                        .as_deref_mut()
                                        .and_then(|s| s.rt.as_mut())
                                        .and_then(|rt| rt.game.player.oblivion.as_mut())
                                    {
                                        apply_self_effect_outcome(
                                            &mut runtime,
                                            ch,
                                            proj.spell_id,
                                            proj.school,
                                            proj.magicka_cost,
                                            ActiveEffectSourceKind::Spell,
                                            &refl_out,
                                            false,
                                        );
                                    }
                                } else {
                                    apply_magic_outcome_to_target_with_gmst(
                                        proj.caster,
                                        target_id,
                                        proj.spell_id,
                                        hit.point,
                                        &refl_out,
                                        runtime.difficulty_damage_mult,
                                        &mut actor_effects,
                                        script.as_deref_mut(),
                                        sim.as_deref_mut(),
                                        stats.as_deref_mut(),
                                        feedback.as_deref_mut(),
                                        hud.as_deref_mut(),
                                        &mut actor_hits,
                                    );
                                }
                                (target_id, proj.caster, refl_out)
                            }
                        }
                        HostileHitResolution::Absorbed {
                            magicka_restored,
                            outcome: abs_out,
                        } => {
                            *actor_effects.target_magicka_delta.entry(target_id).or_insert(0.0) +=
                                magicka_restored;
                            actor_effects.touch_target_resource_timer(target_id, abs_out.duration_secs.max(1.0));
                            (proj.caster, target_id, abs_out)
                        }
                        HostileHitResolution::Applied { outcome: app_out } => {
                            // Apply Absorb* caster gains onto player when casting projectiles.
                            if proj.caster == FormId::PLAYER_REF
                                && (app_out.caster_health_delta != 0.0
                                    || app_out.caster_magicka_delta != 0.0
                                    || app_out.caster_fatigue_delta != 0.0)
                            {
                                if let Some(ch) = script
                                    .as_deref_mut()
                                    .and_then(|s| s.rt.as_mut())
                                    .and_then(|rt| rt.game.player.oblivion.as_mut())
                                {
                                    if app_out.caster_health_delta != 0.0 {
                                        ch.health = (ch.health + app_out.caster_health_delta)
                                            .clamp(0.0, ch.max_health);
                                    }
                                    if app_out.caster_magicka_delta != 0.0 {
                                        ch.magicka = (ch.magicka + app_out.caster_magicka_delta)
                                            .clamp(0.0, ch.max_magicka());
                                    }
                                    if app_out.caster_fatigue_delta != 0.0 {
                                        ch.fatigue = (ch.fatigue + app_out.caster_fatigue_delta)
                                            .clamp(0.0, ch.max_fatigue());
                                    }
                                    runtime.sync_actor_from_character(ch);
                                }
                            }
                            apply_magic_outcome_to_target_with_gmst(
                                target_id,
                                proj.caster,
                                proj.spell_id,
                                hit.point,
                                &app_out,
                                runtime.difficulty_damage_mult,
                                &mut actor_effects,
                                script.as_deref_mut(),
                                sim.as_deref_mut(),
                                stats.as_deref_mut(),
                                feedback.as_deref_mut(),
                                hud.as_deref_mut(),
                                &mut actor_hits,
                            );
                            (proj.caster, target_id, app_out)
                        }
                    };
                    if let Some(sh) = proj.efsh.as_ref() {
                        efsh.write(build_efsh_request(
                            impact_target,
                            sh,
                            EfshUsage::Hit,
                            outcome.duration_secs.max(1.0),
                        ));
                    }
                    impacts.write(OblivionMagicImpactEvent {
                        caster: impact_caster,
                        target: impact_target,
                        spell_id: proj.spell_id,
                        position: hit.point,
                        effect_sig: proj.effect.effect_sig,
                        school: proj.school,
                        nif_path: proj.nif_path.clone(),
                        efsh: proj.efsh.clone(),
                        hit_sound_path: proj.hit_sound_path.clone(),
                        area_sound_path: proj.area_sound_path.clone(),
                        outcome,
                    });
                }
                sfx.write(OblivionMagicSfxRequest {
                    kind: if proj.area_radius > 0.0 { MagicSfxKind::Area } else { MagicSfxKind::Hit },
                    path: if proj.area_radius > 0.0 { proj.area_sound_path } else { proj.hit_sound_path },
                    at: Some(hit.point),
                });
            }
            continue;
        }

        proj.pos = next;
        proj.age_secs += dt;
        if proj.age_secs >= MAX_PROJECTILE_LIFETIME_SECS {
            sfx.write(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Fail,
                path: school_fail_sfx(proj.school).to_owned(),
                at: Some(proj.pos),
            });
        } else {
            keep.push(proj);
        }
    }
    runtime.projectiles = keep;
}

/// Captures souls into player's smallest suitable Soul Gem (Black Soul Gems before
/// Azura's Star per `GAP-17`) whenever a Soul-Trapped actor dies (`M3` + `M5`).
/// Consumes each trap at most once using the actor's actual soul level.
fn capture_souls_on_actor_deaths(
    mut runtime: ResMut<OblivionMagicRuntime>,
    mut actor_effects: ResMut<OblivionMagicActorEffects>,
    sim: Option<Res<SimState>>,
    script: Option<Res<ScriptState>>,
    mut hits: MessageReader<ActorHit>,
    mut hud: Option<ResMut<HudMessage>>,
    mut sfx: MessageWriter<OblivionMagicSfxRequest>,
) {
    for hit in hits.read() {
        if !hit.died {
            continue;
        }
        let target = FormId(hit.form_id);
        if let Some(res) = try_capture_soul_once(
            &mut runtime,
            &mut actor_effects,
            target,
            sim.as_deref(),
            script.as_deref(),
        ) {
            match res {
                SoulTrapResult::Captured { soul, .. } => {
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(format!("Captured a {:?} soul!", soul));
                    }
                    sfx.write(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Hit,
                        path: school_hit_sfx(MagicSchool::Mysticism).to_owned(),
                        at: None,
                    });
                }
                SoulTrapResult::NpcRequiresBlackSoulGem => {
                    if let Some(h) = hud.as_deref_mut() {
                        h.show("No Black Soul Gem available to trap this soul.".to_string());
                    }
                }
                SoulTrapResult::NoSuitableGem => {
                    if let Some(h) = hud.as_deref_mut() {
                        h.show("No soul gem large enough to hold this soul.".to_string());
                    }
                }
                SoulTrapResult::TargetNotSoulTrapped => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_game::oblivion_magic::{
        ALL_OBLIVION_MGEF_SIGS, BoundItemDef, EnchantmentType, LeveledSummonEntry, MgefKind,
        SoundRefDef, SummonTargetRef, MAX_ACTIVE_POTIONS, MGEF_FLAG_DETRIMENTAL, MGEF_FLAG_HOSTILE,
    };

    fn make_mgef(fid: u32, sig: [u8; 4], school: MagicSchool, flags: u32, nif: &str, assoc: u32, efsh: u32) -> OblivionMagicEffectDef {
        OblivionMagicEffectDef {
            form_id: FormId(fid),
            edid: String::from_utf8_lossy(&sig).into_owned(),
            sig,
            name: String::from_utf8_lossy(&sig).into_owned(),
            description: String::new(),
            model_path: nif.to_owned(),
            icon_path: String::new(),
            flags,
            base_cost: 2.0,
            associated_item: FormId(assoc),
            school,
            resist_value: -1,
            counter_effect_count: 0,
            counter_effects: Vec::new(),
            light_id: FormId(0x900),
            projectile_speed: 0.8,
            enchant_effect_id: FormId(efsh),
            enchant_shader_id: FormId(efsh),
            casting_sound_id: FormId(0x701),
            bolt_sound_id: FormId(0x702),
            hit_sound_id: FormId(0x703),
            area_sound_id: FormId(0x704),
            ce_enchant_factor: 1.0,
            ce_barter_factor: 1.0,
        }
    }

    fn make_test_magic_data() -> OblivionMagicData {
        let mut data = OblivionMagicData::default();
        for (idx, &sig) in ALL_OBLIVION_MGEF_SIGS.iter().enumerate() {
            let kind = MgefKind::from_sig(sig);
            let school = kind.map_or(MagicSchool::Alteration, MgefKind::school);
            let fid = 0x1000 + idx as u32;
            let flags = match &sig {
                b"FIDG" | b"FRDG" | b"SHDG" | b"DGHE" | b"POSN" | b"PARA" => {
                    MGEF_FLAG_HOSTILE | MGEF_FLAG_DETRIMENTAL
                }
                _ => 0,
            };
            let (nif, assoc) = match &sig {
                b"FIDG" => (r"meshes\magiceffects\fireball.nif", 0),
                b"REHE" => (r"meshes\magiceffects\restoration.nif", 0),
                b"SHLD" => (r"meshes\magiceffects\alteration.nif", 0),
                b"ZSCA" => (r"meshes\magiceffects\summondaedra.nif", 0x2001),
                b"ZDRE" => (r"meshes\magiceffects\summondaedra.nif", 0x2002),
                b"Z004" => (r"meshes\magiceffects\summonundead.nif", 0x2003),
                b"BWSW" => (r"meshes\magiceffects\binditem.nif", 0x3001),
                b"BACU" => (r"meshes\magiceffects\binditem.nif", 0x3002),
                _ => (school_effect_nif(school), 0),
            };
            let def = make_mgef(fid, sig, school, flags, nif, assoc, 0x801);
            data.magic_effects_by_sig.insert(sig, FormId(fid));
            data.magic_effects.insert(FormId(fid), def);
        }

        let efsh = EffectShaderDef {
            form_id: FormId(0x801),
            edid: "TestFireEFSH".to_owned(),
            flags: 0,
            fill_texture: r"textures\effects\firefill.dds".to_owned(),
            edge_texture: r"textures\effects\fireedge.dds".to_owned(),
            fill_color: [255, 128, 32, 200],
            edge_color: [255, 220, 120, 255],
            fill_alpha_fade_in: 0.1,
            fill_full_alpha_time: 1.0,
            fill_alpha_fade_out: 0.3,
            fill_persist_alpha_ratio: 0.5,
            fill_alpha_pulse_amp: 0.0,
            fill_alpha_pulse_freq: 0.0,
            tex_anim_uv: [0.0, 0.0],
            edge_falloff: 1.0,
            edge_alpha_fade_in: 0.1,
            edge_full_alpha_time: 1.0,
            edge_alpha_fade_out: 0.3,
            edge_persist_alpha_ratio: 0.5,
            edge_alpha_pulse_amp: 0.0,
            edge_alpha_pulse_freq: 0.0,
            fill_full_alpha_ratio: 1.0,
            edge_full_alpha_ratio: 1.0,
            mem_src_blend: 0,
            mem_blend_op: 0,
            mem_ztest: 0,
            mem_dest_blend: 0,
            data_size: 224,
        };
        data.effect_shaders.insert(FormId(0x801), efsh);

        for (id, path) in [
            (0x701u32, r"sound\fx\spl\spl_fireball_cast.wav"),
            (0x702, r"sound\fx\spl\spl_fireball_travel_lp.wav"),
            (0x703, r"sound\fx\spl\spl_fireball_hit.wav"),
            (0x704, r"sound\fx\spl\spl_fireball_hit.wav"),
        ] {
            data.sound_paths.insert(FormId(id), path.to_owned());
            data.sounds.insert(
                FormId(id),
                SoundRefDef {
                    form_id: FormId(id),
                    edid: format!("SPL_{id}"),
                    raw_path: path.to_owned(),
                    vfs_path: path.to_owned(),
                    min_dist: 0,
                    max_dist: 100,
                    freq_adj: 0,
                    flags: 0,
                    static_atten: 0,
                },
            );
        }

        // CREA summon (Scamp)
        data.summon_targets.insert(
            FormId(0x2001),
            SummonTargetRef {
                kind: SummonTargetKind::Creature,
                form_id: FormId(0x2001),
                edid: "CreatureScamp".to_owned(),
                name: "Scamp".to_owned(),
                model_path: r"meshes\creatures\scamp\skeleton.nif".to_owned(),
                lvlc_entries: Vec::new(),
            },
        );
        // NPC_ summon (Dremora)
        data.summon_targets.insert(
            FormId(0x2002),
            SummonTargetRef {
                kind: SummonTargetKind::Npc,
                form_id: FormId(0x2002),
                edid: "DremoraSummon".to_owned(),
                name: "Dremora".to_owned(),
                model_path: r"meshes\characters\_male\skeleton.nif".to_owned(),
                lvlc_entries: Vec::new(),
            },
        );
        // LVLC summon (Leveled Flesh Atronach)
        data.summon_targets.insert(
            FormId(0x2003),
            SummonTargetRef {
                kind: SummonTargetKind::LeveledCreature,
                form_id: FormId(0x2003),
                edid: "LLFleshAtronach".to_owned(),
                name: "Flesh Atronach".to_owned(),
                model_path: r"meshes\creatures\fleshatronach\skeleton.nif".to_owned(),
                lvlc_entries: vec![
                    LeveledSummonEntry { level: 1, ref_form_id: FormId(0x2010), count: 1 },
                    LeveledSummonEntry { level: 10, ref_form_id: FormId(0x2020), count: 1 },
                ],
            },
        );

        // Bound Daedric Sword + Cuirass
        data.bound_items.insert(
            FormId(0x3001),
            BoundItemDef {
                form_id: FormId(0x3001),
                edid: "BoundSword".to_owned(),
                name: "Bound Sword".to_owned(),
                is_weapon: true,
                model_paths: vec![r"meshes\weapons\daedric\longsword.nif".to_owned()],
            },
        );
        data.bound_items.insert(
            FormId(0x3002),
            BoundItemDef {
                form_id: FormId(0x3002),
                edid: "BoundCuirass".to_owned(),
                name: "Bound Cuirass".to_owned(),
                is_weapon: false,
                model_paths: vec![r"meshes\armor\daedric\m\cuirass.nif".to_owned()],
            },
        );

        data
    }

    fn make_runtime() -> (OblivionMagicRuntime, OblivionCharacterState) {
        let mut ch = OblivionCharacterState::default();
        ch.magicka_bonus = 500.0;
        ch.magicka = 500.0;
        let mut rt = OblivionMagicRuntime {
            data: Some(make_test_magic_data()),
            ..Default::default()
        };
        rt.actor.form_id = FormId(0x14);
        rt.actor.level = 12;
        rt.sync_actor_from_character(&ch);
        (rt, ch)
    }

    fn make_spell(id: u32, sig: [u8; 4], delivery: CastDelivery, mag: u32, dur: u32, area: u32) -> SpellDef {
        SpellDef {
            form_id: FormId(id),
            edid: format!("Test_{id}"),
            name: format!("Test {id}"),
            spell_type: SpellType::Spell,
            cost: 10,
            mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: sig,
                magnitude: mag,
                area,
                duration: dur,
                delivery,
                actor_value: 0,
            }],
        }
    }

    #[test]
    fn cast_self_touch_target_emit_real_nif_efsh_and_sfx() {
        let (mut rt, mut ch) = make_runtime();

        let self_spell = make_spell(0x101, *b"REHE", CastDelivery::OnSelf, 20, 1, 0);
        let Ok((_, self_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &self_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnSelf cast should succeed");
        };
        assert_eq!(self_ev.cast_requests[0].clip_path, r"meshes\characters\_1stperson\castself.kf");
        assert_eq!(self_ev.impacts[0].nif_path, r"meshes\magiceffects\restoration.nif");
        assert!(!self_ev.efsh_requests.is_empty());
        assert_eq!(self_ev.efsh_requests[0].fill_texture, r"textures\effects\firefill.dds");

        let touch_spell = make_spell(0x102, *b"FIDG", CastDelivery::OnTouch, 15, 1, 0);
        let target = EffectActorSnapshot { form_id: FormId(0x99), health: 100.0, max_health: 100.0, ..Default::default() };
        let Ok((_, touch_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &touch_spell,
            AnimPerspective::ThirdPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            Some(&target),
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnTouch cast should succeed");
        };
        assert_eq!(touch_ev.cast_requests[0].clip_path, r"meshes\characters\_male\casttouch.kf");
        assert_eq!(touch_ev.impacts[0].nif_path, r"meshes\magiceffects\fireball.nif");
        assert_eq!(touch_ev.sfx_requests[0].path, r"sound\fx\spl\spl_fireball_cast.wav");

        let target_spell = make_spell(0x103, *b"FIDG", CastDelivery::OnTarget, 25, 1, 10);
        let Ok((_, tgt_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &target_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnTarget cast should succeed");
        };
        assert_eq!(tgt_ev.projectile_spawns.len(), 1);
        assert_eq!(tgt_ev.projectile_spawns[0].nif_path, r"meshes\magiceffects\fireball.nif");
        assert_eq!(tgt_ev.projectile_spawns[0].bolt_sound_path, r"sound\fx\spl\spl_fireball_travel_lp.wav");

        let step_ev = advance_oblivion_projectiles(&mut rt, 0.2, Some(&target));
        assert_eq!(step_ev.impacts.len(), 1);
        assert_eq!(step_ev.impacts[0].outcome.target_health_delta, -25.0);
        assert!(!step_ev.efsh_requests.is_empty());
        assert_eq!(step_ev.sfx_requests[0].kind, MagicSfxKind::Area);
    }

    #[test]
    fn summon_spawn_replace_expire_handles_crea_npc_and_lvlc() {
        let (mut rt, mut ch) = make_runtime();

        // 1. CREA summon
        let scamp = make_spell(0x201, *b"ZSCA", CastDelivery::OnSelf, 0, 20, 0);
        let Ok((_, ev1)) = cast_oblivion_spell(&mut rt, &mut ch, &scamp, AnimPerspective::FirstPerson, [0.0; 3], [0.0, 1.0, 0.0], 1.0, None, None, 1.0, 1.0) else {
            panic!("Scamp summon should succeed");
        };
        assert_eq!(ev1.summon_spawns[0].target_kind, SummonTargetKind::Creature);
        assert_eq!(ev1.summon_spawns[0].anim_folder, r"meshes\creatures\scamp\");
        assert!(ev1.summon_spawns[0].allied_to_caster);

        // 2. NPC_ summon replaces prior CREA summon
        let dremora = make_spell(0x202, *b"ZDRE", CastDelivery::OnSelf, 0, 30, 0);
        let Ok((_, ev2)) = cast_oblivion_spell(&mut rt, &mut ch, &dremora, AnimPerspective::FirstPerson, [0.0; 3], [0.0, 1.0, 0.0], 1.0, None, None, 1.0, 1.0) else {
            panic!("Dremora summon should succeed");
        };
        assert_eq!(ev2.summon_despawns.len(), 1);
        assert!(ev2.summon_despawns[0].replaced_by_recast);
        assert_eq!(ev2.summon_spawns[0].target_kind, SummonTargetKind::Npc);
        assert_eq!(ev2.summon_spawns[0].anim_folder, r"meshes\characters\_male\");

        // 3. LVLC summon resolves level-10 entry (caster level 12)
        let flesh = make_spell(0x203, *b"Z004", CastDelivery::OnSelf, 0, 10, 0);
        let Ok((_, ev3)) = cast_oblivion_spell(&mut rt, &mut ch, &flesh, AnimPerspective::FirstPerson, [0.0; 3], [0.0, 1.0, 0.0], 1.0, None, None, 1.0, 1.0) else {
            panic!("LVLC summon should succeed");
        };
        assert_eq!(ev3.summon_spawns[0].target_kind, SummonTargetKind::LeveledCreature);
        assert_eq!(ev3.summon_spawns[0].target_form_id, FormId(0x2020));

        // 4. Expiry emits despawn
        let tick = advance_magic_timers(&mut rt, Some(&mut ch), 11.0, 11.0, false);
        assert_eq!(tick.summon_despawns.len(), 1);
        assert!(!tick.summon_despawns[0].replaced_by_recast);
        assert!(rt.active_summon.is_none());
    }

    #[test]
    fn bound_gear_equips_real_daedric_nif_and_auto_vanishes_on_expiry() {
        let (mut rt, mut ch) = make_runtime();
        let bw = make_spell(0x301, *b"BWSW", CastDelivery::OnSelf, 0, 15, 0);
        let Ok((_, ev)) = cast_oblivion_spell(&mut rt, &mut ch, &bw, AnimPerspective::FirstPerson, [0.0; 3], [0.0, 1.0, 0.0], 1.0, None, None, 1.0, 1.0) else {
            panic!("Bound Sword should succeed");
        };
        assert_eq!(ev.bound_equips[0].slot, BoundSlot::Weapon);
        assert_eq!(ev.bound_equips[0].nif_paths, vec![r"meshes\weapons\daedric\longsword.nif".to_owned()]);
        assert!(rt.state.is_bound_item_unbreakable(FormId(0x3001)));

        let tick = advance_magic_timers(&mut rt, Some(&mut ch), 16.0, 16.0, false);
        assert_eq!(tick.bound_expires.len(), 1);
        assert_eq!(tick.bound_expires[0].slot, BoundSlot::Weapon);
        assert!(!rt.state.is_bound_item_unbreakable(FormId(0x3001)));
        assert!(rt.equipped_bound_nifs.is_empty());
    }

    #[test]
    fn potion_cap_enforces_max_4_and_emits_verified_sfx() {
        let (mut rt, _) = make_runtime();
        let make_pot = |id| PotionDef {
            form_id: FormId(id),
            edid: format!("Pot_{id}"),
            name: "Restore Health".to_owned(),
            model_path: String::new(),
            icon_path: String::new(),
            weight: 0.5,
            value: 20,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"REHE",
                magnitude: 10,
                area: 0,
                duration: 30,
                delivery: CastDelivery::OnSelf,
                actor_value: 0,
            }],
        };
        for i in 1..=4 {
            let Ok((_, sfx)) = drink_oblivion_potion(&mut rt, &make_pot(0x400 + i)) else {
                panic!("Potion {i} should succeed");
            };
            assert_eq!(sfx.path, POTION_DRINK_SOUND_VFS);
        }
        assert_eq!(rt.active_potion_count(), MAX_ACTIVE_POTIONS);
        assert!(matches!(
            drink_oblivion_potion(&mut rt, &make_pot(0x405)),
            Err(PotionError::PotionCapReached { active: 4, max: 4 })
        ));
    }

    #[test]
    fn poison_one_charge_weapon_enchant_drain_and_ghost_bypass() {
        let (mut rt, _) = make_runtime();
        let poison = PotionDef {
            form_id: FormId(0x501),
            edid: "PoisonDamageHealth".to_owned(),
            name: "Poison".to_owned(),
            model_path: String::new(),
            icon_path: String::new(),
            weight: 0.1,
            value: 15,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"DGHE",
                magnitude: 12,
                area: 0,
                duration: 1,
                delivery: CastDelivery::OnTouch,
                actor_value: 0,
            }],
        };
        let Some(apply_sfx) = apply_oblivion_poison(&mut rt, &poison) else {
            panic!("Poison apply should succeed");
        };
        assert_eq!(apply_sfx.path, POISON_APPLY_SOUND_VFS);

        rt.equipped_weapon_enchant = Some(EquippedEnchantedItem {
            form_id: FormId(0x550),
            enchantment: EnchantmentDef {
                form_id: FormId(0x551),
                edid: "EnchFire".to_owned(),
                enchantment_type: EnchantmentType::Weapon,
                charge_amount: 100,
                enchant_cost: 25,
                flags: 0,
                effects: vec![EffectItemDef {
                    effect_sig: *b"FIDG",
                    magnitude: 15,
                    area: 0,
                    duration: 1,
                    delivery: CastDelivery::OnTouch,
                    actor_value: 0,
                }],
            },
            current_charge: 100.0,
            max_charge: 100.0,
        });

        let ghost = EffectActorSnapshot {
            form_id: FormId(0x600),
            is_ghost: true,
            health: 80.0,
            max_health: 80.0,
            soul_trapped: true,
            ..Default::default()
        };
        let hit1 = on_weapon_strike_magic(&mut rt, &ghost, SoulLevel::Common, false, false, false, false);
        assert!(hit1.physical_bypasses_ghost);
        assert!(hit1.poison_outcome.is_some());
        assert_eq!(hit1.charge_consumed, 25.0);
        assert_eq!(hit1.remaining_charge, 75.0);

        // Second strike has no poison charge left, still drains weapon enchant.
        let hit2 = on_weapon_strike_magic(&mut rt, &ghost, SoulLevel::Common, false, false, true, false);
        assert!(hit2.poison_outcome.is_none());
        assert_eq!(hit2.remaining_charge, 50.0);
    }

    #[test]
    fn atronach_stunts_magicka_regen_and_absorbs_50_percent() {
        let (mut rt, mut ch) = make_runtime();
        rt.apply_race_and_birthsign(&mut ch, Some(PlayableRace::Breton), Some(BirthsignKind::Atronach));
        assert!(rt.state.stunted_magicka);
        assert!((rt.state.resists.spell_absorb - 50.0).abs() < 1e-4);

        ch.magicka = 50.0;
        let _ = advance_magic_timers(&mut rt, Some(&mut ch), 5.0, 5.0, false);
        assert!((ch.magicka - 50.0).abs() < 1e-4, "Atronach must not passively regen Magicka");

        let incoming = EffectItemDef {
            effect_sig: *b"FIDG",
            magnitude: 20,
            area: 0,
            duration: 1,
            delivery: CastDelivery::OnTarget,
            actor_value: 0,
        };
        let absorbed = rt.receive_incoming_effect(Some(&mut ch), FormId(0x777), &incoming, 40.0, false, 0.99, 0.25);
        assert_eq!(absorbed, IncomingEffectOutcome::Absorbed { magicka_restored: 40.0 });
        assert!((ch.magicka - 90.0).abs() < 1e-4);
    }

    #[test]
    fn all_145_mgef_signatures_execute_through_runtime() {
        let base_data = make_test_magic_data();
        for (idx, &sig) in ALL_OBLIVION_MGEF_SIGS.iter().enumerate() {
            let mut ch = OblivionCharacterState::default();
            ch.magicka_bonus = 500.0;
            ch.magicka = 500.0;
            let mut rt = OblivionMagicRuntime {
                data: Some(base_data.clone()),
                ..Default::default()
            };
            rt.actor.form_id = FormId(0x14);
            rt.actor.level = 12;
            rt.sync_actor_from_character(&ch);
            let spell = make_spell(0x9000 + idx as u32, sig, CastDelivery::OnSelf, 10, 5, 0);
            let res = cast_oblivion_spell(
                &mut rt,
                &mut ch,
                &spell,
                AnimPerspective::FirstPerson,
                [0.0; 3],
                [0.0, 1.0, 0.0],
                1.0,
                None,
                None,
                1.0,
                1.0,
            );
            assert!(res.is_ok(), "MGEF {:?} failed to execute through runtime", String::from_utf8_lossy(&sig));
            let Ok((_, ev)) = res else { return };
            assert!(!ev.impacts.is_empty(), "MGEF {:?} emitted no impact", String::from_utf8_lossy(&sig));
            assert!(!ev.impacts[0].nif_path.is_empty(), "MGEF {:?} had empty NIF path", String::from_utf8_lossy(&sig));
        }
    }

    #[test]
    fn expired_ontarget_projectile_fizzles_without_hitting_caster() {
        let (mut rt, mut ch) = make_runtime();
        let initial_hp = ch.health;
        let target_spell = make_spell(0x9501, *b"FIDG", CastDelivery::OnTarget, 30, 1, 0);
        let Ok((_, cast_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &target_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnTarget cast should succeed");
        };
        assert_eq!(cast_ev.projectile_spawns.len(), 1);

        let step = advance_oblivion_projectiles(&mut rt, MAX_PROJECTILE_LIFETIME_SECS + 1.0, None);
        assert!(rt.projectiles.is_empty(), "expired projectile must be removed");
        assert!(step.impacts.is_empty(), "expired projectile must NOT hit caster");
        assert_eq!(ch.health, initial_hp, "caster health must remain untouched");
        assert_eq!(step.sfx_requests.len(), 1);
        assert_eq!(step.sfx_requests[0].kind, MagicSfxKind::Fail);
    }

    #[test]
    fn whiffed_ontouch_cast_fizzles_without_hitting_caster() {
        let (mut rt, mut ch) = make_runtime();
        let initial_hp = ch.health;
        let touch_spell = make_spell(0x9502, *b"FIDG", CastDelivery::OnTouch, 30, 1, 0);
        let Ok((_, ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &touch_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnTouch whiff cast should emit cast anim and fizzle");
        };
        assert_eq!(ev.cast_requests.len(), 1);
        assert!(ev.impacts.is_empty(), "whiffed OnTouch must NOT hit caster");
        assert_eq!(ch.health, initial_hp, "caster health must remain untouched");
        assert!(ev.sfx_requests.iter().any(|s| s.kind == MagicSfxKind::Fail));
    }

    #[test]
    fn ontouch_reflect_hits_caster_and_absorb_restores_target_magicka() {
        let (mut rt, mut ch) = make_runtime();
        ch.health = 100.0;
        ch.max_health = 100.0;
        rt.sync_actor_from_character(&ch);

        let touch_fire = make_spell(0x9503, *b"FIDG", CastDelivery::OnTouch, 20, 1, 0);
        let reflector = EffectActorSnapshot {
            form_id: FormId(0xA1),
            resists: fnv_game::oblivion_magic::ResistProfile {
                spell_reflect: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let Ok((_, refl_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &touch_fire,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            Some(&reflector),
            None,
            0.0,
            1.0,
        ) else {
            panic!("reflected OnTouch should succeed");
        };
        assert_eq!(refl_ev.impacts.len(), 1);
        assert_eq!(refl_ev.impacts[0].caster, FormId(0xA1));
        assert_eq!(refl_ev.impacts[0].target, rt.actor.form_id);
        assert!((ch.health - 80.0).abs() < 1e-4, "caster must take reflected damage");

        let absorber = EffectActorSnapshot {
            form_id: FormId(0xA2),
            magicka: 10.0,
            max_magicka: 100.0,
            resists: fnv_game::oblivion_magic::ResistProfile {
                spell_absorb: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let Ok((cast_out, abs_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &touch_fire,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            Some(&absorber),
            None,
            1.0,
            0.0,
        ) else {
            panic!("absorbed OnTouch should succeed");
        };
        assert_eq!(abs_ev.impacts.len(), 1);
        assert_eq!(abs_ev.impacts[0].target, FormId(0xA2));
        assert_eq!(abs_ev.impacts[0].outcome.target_health_delta, 0.0);
        assert!(
            (abs_ev.impacts[0].outcome.target_magicka_delta - cast_out.magicka_cost).abs() < 1e-4,
            "absorbed OnTouch must restore magicka_cost to target"
        );
    }

    #[test]
    fn self_effect_outcome_applies_weaknesses_normal_resist_attributes_and_skills() {
        let (mut rt, mut ch) = make_runtime();
        let initial_str = ch.attribute(fnv_game::oblivion_rpg::OblivionAttribute::Strength);
        let initial_blade = ch.skill(fnv_game::oblivion_rpg::OblivionSkill::Blade);
        let outcome = EffectExecOutcome {
            caster_health_delta: 5.0,
            weakness_updates: vec![(fnv_game::oblivion_magic::ResistKind::Fire, 25.0)],
            resist_normal_weapons_delta: 15.0,
            weakness_normal_weapons_delta: 10.0,
            attribute_deltas: vec![(fnv_game::oblivion_rpg::OblivionAttribute::Strength, 7.0)],
            skill_deltas: vec![(fnv_game::oblivion_rpg::OblivionSkill::Blade, 5.0)],
            ..Default::default()
        };
        ch.health = 50.0;
        ch.max_health = 100.0;
        apply_self_effect_outcome(
            &mut rt,
            &mut ch,
            FormId(1),
            MagicSchool::Restoration,
            0.0,
            ActiveEffectSourceKind::Spell,
            &outcome,
            true,
        );
        assert!((ch.health - 55.0).abs() < 1e-4);
        assert!((rt.state.weaknesses.fire - 25.0).abs() < 1e-4);
        assert!((rt.state.resist_normal_weapons - 15.0).abs() < 1e-4);
        assert!((rt.state.weakness_normal_weapons - 10.0).abs() < 1e-4);
        assert_eq!(ch.attribute(fnv_game::oblivion_rpg::OblivionAttribute::Strength), initial_str + 7);
        assert_eq!(ch.skill(fnv_game::oblivion_rpg::OblivionSkill::Blade), initial_blade + 5);
    }

    #[test]
    fn wave_h_magic_cold_load() {
        let empty: OblivionMagicRuntimeSnapshot = serde_json::from_str("{}").unwrap();
        assert!(empty.active_spell.is_none());
        let mut runtime = OblivionMagicRuntime::default();
        let spell = make_spell(0xfd000001, *b"REHE", CastDelivery::OnSelf, 20, 1, 0);
        let enchant = EnchantmentDef {
            form_id: FormId(0xfd800001),
            edid: "ench".into(),
            enchantment_type: EnchantmentType::Weapon,
            charge_amount: 80,
            enchant_cost: 4,
            flags: 0,
            effects: spell.effects.clone(),
        };
        runtime.custom_spells.insert(spell.form_id, spell.clone());
        runtime.custom_enchantments.insert(enchant.form_id, enchant.clone());
        runtime.item_charges.insert(FormId(0x01000005), 12.0);
        let mut snap = snapshot_oblivion_magic_state(&runtime);
        snap.active_spell = Some(spell.form_id);
        snap.pending_reanimates.push((FormId(0x01000006), 5));
        let mut wire = serde_json::to_value(snap).unwrap();
        let saved = ["base", "mod"].map(|name| fnv_save::PluginEntry { name: name.into(), size: 1 });
        let order = fnv_save::PluginRemap::from_names(&saved, &["base".into(), "new".into(), "mod".into()]);
        remap_oblivion_magic_hook(&mut wire, &order);
        let back: OblivionMagicRuntimeSnapshot = serde_json::from_value(wire).unwrap();
        let mut cold = OblivionMagicRuntime::default();
        hydrate_oblivion_magic_state(&mut cold, &back);
        assert_eq!(back.active_spell, Some(spell.form_id));
        assert_eq!(back.pending_reanimates, [(FormId(0x02000006), 5)]);
        assert_eq!(cold.item_charges[&FormId(0x02000005)], 12.0);
        assert_eq!(cold.custom_spells[&spell.form_id], spell);
        assert_eq!(cold.custom_enchantments[&enchant.form_id], enchant);
    }

    #[test]
    fn p0_5_magic_snapshot_hydrate_reset_and_alchemy_tier_gmst() {
        let mut rt = OblivionMagicRuntime::default();
        rt.race = Some(PlayableRace::HighElf);
        rt.birthsign = Some(BirthsignKind::Atronach);
        rt.max_active_potions = 6;
        rt.recharge_gold_mult = 1.5;
        rt.state.power_cooldowns.insert(FormId(0x0001_2345), 120.0);
        rt.state.stunted_magicka = true;
        rt.state.water_breathing = true;
        rt.soul_gems.push(InventorySoulGem {
            form_id: FormId(0x0003_82DF),
            capacity: SoulLevel::Grand,
            soul: SoulLevel::Grand,
            is_reusable: false,
            is_black: false,
        });

        let snap = snapshot_oblivion_magic_state(&rt);
        let json = serde_json::to_string(&snap).expect("serialize magic snapshot");
        let back: OblivionMagicRuntimeSnapshot = serde_json::from_str(&json).expect("deserialize");

        let mut rt2 = OblivionMagicRuntime::default();
        hydrate_oblivion_magic_state(&mut rt2, &back);
        assert_eq!(rt2.race, Some(PlayableRace::HighElf));
        assert_eq!(rt2.birthsign, Some(BirthsignKind::Atronach));
        assert_eq!(rt2.max_active_potions, 6);
        assert!((rt2.recharge_gold_mult - 1.5).abs() < 1e-4);
        assert_eq!(rt2.state.power_cooldowns.get(&FormId(0x0001_2345)), Some(&120.0));
        assert!(rt2.state.stunted_magicka);
        assert!(rt2.state.water_breathing);
        assert_eq!(rt2.soul_gems.len(), 1);
        assert!(rt2.projectiles.is_empty());
        assert!(rt2.active_summon.is_none());

        reset_oblivion_magic_runtime(&mut rt2);
        assert!(rt2.state.power_cooldowns.is_empty());
        assert!(!rt2.state.stunted_magicka);
        assert!(rt2.soul_gems.is_empty());
        assert_eq!(rt2.race, None);

        assert_eq!(max_potions_gmst_for_skill(10), "iMagicMaxPotionsNovice");
        assert_eq!(max_potions_gmst_for_skill(30), "iMagicMaxPotionsApprentice");
        assert_eq!(max_potions_gmst_for_skill(60), "iMagicMaxPotionsJourneyman");
        assert_eq!(max_potions_gmst_for_skill(80), "iMagicMaxPotionsExpert");
        assert_eq!(max_potions_gmst_for_skill(100), "iMagicMaxPotionsMaster");
    }

    #[test]
    fn w15_b17_2_reflect_absorb_pipeline_single_soul_trap_and_remap() {
        let (mut rt, _) = make_runtime();
        let eff = EffectItemDef {
            effect_sig: *b"FIDG",
            magnitude: 25,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnTarget,
            actor_value: 0,
        };
        let data = rt.data.as_ref().expect("magic data");
        let caster = EffectActorSnapshot {
            form_id: FormId::PLAYER_REF,
            magicka: 50.0,
            max_magicka: 200.0,
            resists: fnv_game::oblivion_magic::ResistProfile {
                spell_absorb: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut target = EffectActorSnapshot {
            form_id: FormId(0x55),
            magicka: 10.0,
            max_magicka: 100.0,
            resists: fnv_game::oblivion_magic::ResistProfile {
                spell_reflect: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // Reflect -> caster 50% reflected Spell Absorption (roll 0.1 < 50% -> absorbed!).
        let r = resolve_hostile_magic_hit(&eff, data, &caster, &target, 1.0, 20.0, false, 0.0, 0.1);
        assert!(matches!(
            r,
            HostileHitResolution::Reflected {
                caster_absorbed: true,
                caster_magicka_restored,
                ..
            } if (caster_magicka_restored - 20.0).abs() < 1e-4
        ));
        // Target absorbs when no reflect.
        target.resists.spell_reflect = 0.0;
        target.resists.spell_absorb = 100.0;
        let a = resolve_hostile_magic_hit(&eff, data, &caster, &target, 1.0, 30.0, false, 0.5, 0.1);
        assert!(matches!(
            a,
            HostileHitResolution::Absorbed { magicka_restored, .. }
                if (magicka_restored - 30.0).abs() < 1e-4
        ));

        // Single-consume Soul Trap.
        let mut ae = OblivionMagicActorEffects::default();
        ae.soul_trapped.insert(FormId(0x77), 30.0);
        rt.soul_gems.push(InventorySoulGem {
            form_id: FormId(0x0003_82DF),
            capacity: SoulLevel::Grand,
            soul: SoulLevel::None,
            is_reusable: false,
            is_black: false,
        });
        rt.soul_gems.push(InventorySoulGem {
            form_id: FormId(0x0003_82DF),
            capacity: SoulLevel::Grand,
            soul: SoulLevel::None,
            is_reusable: false,
            is_black: false,
        });
        assert!(matches!(
            try_capture_soul_once(&mut rt, &mut ae, FormId(0x77), None, None),
            Some(SoulTrapResult::Captured { .. })
        ));
        assert!(
            try_capture_soul_once(&mut rt, &mut ae, FormId(0x77), None, None).is_none(),
            "second capture attempt must not fire"
        );
        assert_eq!(
            rt.soul_gems.iter().filter(|g| g.soul != SoulLevel::None).count(),
            1
        );

        // Save snapshot preserves item_charges, custom_item_enchants, and actor_effects,
        // and remaps plugin-owned FormIDs across load-order shifts.
        rt.item_charges.insert(FormId(0x0100_1234), 420.0);
        rt.custom_item_enchants.insert(
            FormId(0x0100_1234),
            CustomEnchantAttachment {
                enchant_id: FormId(0xFE80_0001),
                is_apparel: false,
                max_charge: 1600.0,
            },
        );
        ae.paralyzed.insert(FormId(0x0100_0088), 4.5);
        let snap = snapshot_oblivion_magic_state_with_actors(&rt, Some(&ae));
        let mut val = serde_json::to_value(&snap).expect("serialize snap");
        let saved = [
            fnv_save::PluginEntry { name: "Oblivion.esm".into(), size: 0 },
            fnv_save::PluginEntry { name: "ModA.esp".into(), size: 0 },
        ];
        let current = ["Oblivion.esm".to_string(), "ModX.esp".to_string(), "ModA.esp".to_string()];
        let remap = fnv_save::PluginRemap::from_names(&saved, &current);
        remap_oblivion_magic_hook(&mut val, &remap);
        let roundtrip: OblivionMagicRuntimeSnapshot =
            serde_json::from_value(val).expect("deserialize remapped snap");
        let mut rt2 = OblivionMagicRuntime::default();
        hydrate_oblivion_magic_state(&mut rt2, &roundtrip);
        assert_eq!(rt2.item_charges.get(&FormId(0x0200_1234)), Some(&420.0));
        assert!(rt2.custom_item_enchants.contains_key(&FormId(0x0200_1234)));
        assert_eq!(roundtrip.paralyzed_actors, vec![(0x0200_0088, 4.5)]);
    }

    #[test]
    fn cast_all_four_schools_deducts_magicka_and_emits_efsh() {
        use fnv_game::oblivion_magic::{EffectShaderDef, OblivionMagicEffectDef};
        let mut data = OblivionMagicData::default();
        for (fid, edid) in [
            (0x0008_52FE, "effectFireDamage"),
            (0x0005_62C3, "effectRestoreHealth"),
            (0x0017_7E4F, "effectShield"),
            (0x0018_B576, "effectEnchantConjuration"),
        ] {
            data.effect_shaders.insert(
                FormId(fid),
                EffectShaderDef {
                    form_id: FormId(fid),
                    edid: edid.into(),
                    flags: 0,
                    fill_texture: String::new(),
                    edge_texture: String::new(),
                    fill_color: [128, 128, 255, 255],
                    edge_color: [255, 255, 255, 255],
                    fill_alpha_fade_in: 0.0,
                    fill_full_alpha_time: 0.0,
                    fill_alpha_fade_out: 0.0,
                    fill_persist_alpha_ratio: 1.0,
                    fill_alpha_pulse_amp: 0.0,
                    fill_alpha_pulse_freq: 0.0,
                    tex_anim_uv: [0.0, 0.0],
                    edge_falloff: 1.0,
                    edge_alpha_fade_in: 0.0,
                    edge_full_alpha_time: 0.0,
                    edge_alpha_fade_out: 0.0,
                    edge_persist_alpha_ratio: 1.0,
                    edge_alpha_pulse_amp: 0.0,
                    edge_alpha_pulse_freq: 0.0,
                    fill_full_alpha_ratio: 1.0,
                    edge_full_alpha_ratio: 1.0,
                    mem_src_blend: 0,
                    mem_blend_op: 0,
                    mem_ztest: 0,
                    mem_dest_blend: 0,
                    data_size: 96,
                },
            );
        }
        for (fid, sig, school, efsh_id) in [
            (0x1872, *b"FIDG", MagicSchool::Destruction, 0x0008_52FE),
            (0x188C, *b"REHE", MagicSchool::Restoration, 0x0005_62C3),
            (0x189C, *b"SHLD", MagicSchool::Alteration, 0x0017_7E4F),
            // Intentionally 0x0 to mirror vanilla Oblivion.esm `ZSKE`!
            (0x18BC, *b"ZSKE", MagicSchool::Conjuration, 0),
        ] {
            let name = String::from_utf8_lossy(&sig).into_owned();
            data.magic_effects_by_sig.insert(sig, FormId(fid));
            data.magic_effects.insert(
                FormId(fid),
                OblivionMagicEffectDef {
                    form_id: FormId(fid),
                    edid: name.clone(),
                    sig,
                    name,
                    description: String::new(),
                    model_path: String::new(),
                    icon_path: String::new(),
                    flags: 0,
                    base_cost: 1.0,
                    associated_item: FormId(0),
                    school,
                    resist_value: -1,
                    counter_effect_count: 0,
                    counter_effects: Vec::new(),
                    light_id: FormId(0),
                    projectile_speed: 0.0,
                    enchant_effect_id: FormId(efsh_id),
                    enchant_shader_id: FormId(0),
                    casting_sound_id: FormId(0),
                    bolt_sound_id: FormId(0),
                    hit_sound_id: FormId(0),
                    area_sound_id: FormId(0),
                    ce_enchant_factor: 1.0,
                    ce_barter_factor: 1.0,
                },
            );
        }
        let mut rt = OblivionMagicRuntime {
            data: Some(data),
            ..Default::default()
        };
        let mut ch = OblivionCharacterState {
            magicka: 200.0,
            max_health: 100.0,
            health: 50.0,
            ..Default::default()
        };
        ch.skills[fnv_game::oblivion_rpg::OblivionSkill::Destruction.index()] = 25;
        ch.skills[fnv_game::oblivion_rpg::OblivionSkill::Restoration.index()] = 25;
        ch.skills[fnv_game::oblivion_rpg::OblivionSkill::Alteration.index()] = 25;
        ch.skills[fnv_game::oblivion_rpg::OblivionSkill::Conjuration.index()] = 25;
        let cases = [
            (0xA97DF, *b"FIDG", CastDelivery::OnTarget, 10),
            (0x27442, *b"REHE", CastDelivery::OnSelf, 10),
            (0xA97A7, *b"SHLD", CastDelivery::OnSelf, 10),
            (0xAA05F, *b"ZSKE", CastDelivery::OnSelf, 20),
        ];
        for (fid, sig, delivery, cost) in cases {
            let spell = SpellDef {
                form_id: FormId(fid),
                edid: format!("Probe_{fid:X}"),
                name: format!("Probe_{fid:X}"),
                spell_type: SpellType::Spell,
                cost,
                mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
                flags: 0,
                effects: vec![EffectItemDef {
                    effect_sig: sig,
                    magnitude: 8,
                    area: 0,
                    duration: 10,
                    delivery,
                    actor_value: -1,
                }],
            };
            let mp_before = ch.magicka;
            let (_outcome, events) = cast_oblivion_spell(
                &mut rt,
                &mut ch,
                &spell,
                AnimPerspective::FirstPerson,
                [0.0; 3],
                [0.0, 1.0, 0.0],
                1.0,
                None,
                None,
                1.0,
                1.0,
            )
            .expect("probe school cast succeeds");
            assert!(ch.magicka < mp_before, "spell {fid:X} must deduct magicka");
            assert!(!events.cast_requests.is_empty(), "spell {fid:X} must emit cast_request");
            assert!(!events.efsh_requests.is_empty(), "spell {fid:X} must emit efsh_request");
        }
    }
}
