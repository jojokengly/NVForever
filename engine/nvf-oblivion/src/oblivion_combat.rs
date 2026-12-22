//! Native Oblivion (TES4) combat runtime plugin and state.
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. When running Fallout:
//! New Vegas or TTW, every system in this plugin is idle and mutates nothing.
//!
//! Asset provenance:
//! - Every `.kf` animation clip path comes from [`fnv_combat::oblivion::combat_anim_path`]
//!   and [`fnv_combat::oblivion::spell_cast_anim_path`] (verified verbatim in
//!   `obl-w7-asset-manifest.md`).
//! - Every arrow projectile uses a real `AMMO.MODL` NIF verified by
//!   [`fnv_combat::oblivion::is_verified_arrow_nif`] (zero synthetic mesh primitives).
//! - Every combat SFX event emits a manifest-verified `sound\fx\...` `.wav` path
//!   (`swish`, NOT `swing`).
//!
//! Note: `OblivionCombatPlugin` is registered in `engine/nvf-play/src/lib.rs`.
//! Every combat SFX event emits a manifest-verified `sound\fx\...` `.wav` path
//! (`swish`, NOT `swing`) `[observed: Oblivion - Sounds.bsa]`.

use bevy::prelude::*;
use fnv_combat::melee::PowerDir;
use fnv_combat::oblivion::{
    apply_armor_rating, apply_reflect_damage, apply_resist_normal_weapons, armor_hit_sfx,
    arrow_launch_speed, block_clang_sfx, bodyfall_sfx, bow_draw_sfx, bow_draw_tension,
    bow_impact_sfx, bow_release_sfx, can_midair_attack, can_shield_bash, combat_anim_path,
    degrade_armor_on_hit, degrade_armor_slot_roll, degrade_weapon_on_hit,
    difficulty_damage_mult_with_gmst,
    is_over_encumbered, is_verified_arrow_nif, poison_apply_sfx, poison_hit_sfx,
    repair_hammer_sfx, repair_item_with_hammer, resolve_arrow_hit, resolve_block,
    resolve_melee_attack, shield_block_anim_path, shield_contributes_ar_and_block,
    step_arrow_ballistics, total_armor_rating, weapon_draw_sfx, weapon_hit_sfx,
    weapon_sheathe_sfx, weapon_swish_sfx, AnimPerspective, ArmorPiece, ArrowHitInput, BlockInput,
    BlockKind, CombatAnimSlot, DamageSourceKind, FatigueCollapseState, MeleeAttackInput,
    OblivionWeaponKind, OblivionWeaponMaterial, RepairError, RepairResult, WeaponPoisonCharge,
    ARROW_GRAVITY, BOW_FULL_DRAW_SECS, DEFAULT_ARROW_NIF, MAX_ARMOR_RATING,
};
use fnv_game::oblivion_magic::SoulLevel;
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionSkill};
use fnv_phys::{Filter, Owner};
use fnv_sim::FormId;

use nvf_play::combat::{apply_hit, ActorHit, CombatStats, HitFeedback};
use nvf_play::control::{PlayerControl, Pov};
use nvf_play::hitvol::HitVolumes;
use nvf_play::activate::HudMessage;
use crate::oblivion_magic::{
    build_target_effect_snapshot_with_effects, on_weapon_strike_magic, resolve_actor_soul,
    OblivionBoundExpireRequest, OblivionEfshVisualRequest, OblivionMagicActorEffects,
    OblivionMagicRuntime, OblivionMagicSfxRequest, OblivionStaffCastRequest,
};
use nvf_play::phys::PhysState;
use nvf_play::player::{MoveIntent, Player};
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use nvf_play::{PlaySet, PlayState, PlayWorld};

/// Base arrow launch speed in game units/sec at full bow draw tension.
/// [design: pairs with `ARROW_GRAVITY = 686.7` units/sec^2]
pub const BASE_ARROW_SPEED: f32 = 2200.0;

/// Maximum lifetime (seconds) for an unresolved in-flight arrow before expiry.
/// `[design]`
pub const MAX_ARROW_FLIGHT_SECS: f32 = 12.0;

/// Threshold (seconds) separating a light melee tap from a charged power attack.
/// [design]
pub const POWER_ATTACK_HOLD_SECS: f32 = 0.28;

/// Plugin installing Oblivion combat resources, messages, and systems.
/// Every system is gated on [`nvf_assets::data::oblivion_game`].
pub struct OblivionCombatPlugin;

#[path = "oblivion_save_state.rs"]
mod oblivion_save_state;

impl Plugin for OblivionCombatPlugin {
    fn build(&self, app: &mut App) {
        nvf_play::save::add_save_hook(app, oblivion_save_state::HOOK);
        app.init_resource::<OblivionCombatState>()
            .init_resource::<OblivionActiveArrows>()
            .add_message::<OblivionArrowSpawnRequest>()
            .add_message::<OblivionArrowImpact>()
            .add_message::<OblivionCombatSfxRequest>()
            .add_message::<OblivionShieldSparkRequest>()
            .add_message::<OblivionAnimRequest>()
            .add_systems(
                Update,
                (sync_oblivion_combat_from_world, sync_oblivion_encumbrance_and_fatigue)
                    .chain()
                    .in_set(PlaySet::Input)
                    .run_if(in_state(PlayState::Playing))
                    .run_if(nvf_assets::data::oblivion_game)
                    .run_if(crate::world_unheld),
            )
            .add_systems(
                Update,
                (step_oblivion_player_combat, step_oblivion_arrows)
                    .chain()
                    .in_set(PlaySet::Activation)
                    .run_if(in_state(PlayState::Playing))
                    .run_if(nvf_assets::data::oblivion_game)
                    .run_if(crate::world_unheld),
            );
    }
}

/// Player combat skill snapshot synced from `fnv_game::oblivion_rpg`.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionCombatSkills {
    pub blade: u8,
    pub blunt: u8,
    pub hand_to_hand: u8,
    pub block: u8,
    pub marksman: u8,
    pub heavy_armor: u8,
    pub light_armor: u8,
    pub armorer: u8,
    pub sneak: u8,
    pub acrobatics: u8,
}

impl Default for OblivionCombatSkills {
    fn default() -> Self {
        Self {
            blade: 25,
            blunt: 25,
            hand_to_hand: 25,
            block: 25,
            marksman: 25,
            heavy_armor: 25,
            light_armor: 25,
            armorer: 25,
            sneak: 25,
            acrobatics: 25,
        }
    }
}

impl OblivionCombatSkills {
    pub const fn for_weapon_kind(self, kind: OblivionWeaponKind) -> u8 {
        match kind {
            OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blade2H => self.blade,
            OblivionWeaponKind::Blunt1H | OblivionWeaponKind::Blunt2H => self.blunt,
            OblivionWeaponKind::HandToHand => self.hand_to_hand,
            OblivionWeaponKind::Bow => self.marksman,
            OblivionWeaponKind::Staff => 25,
        }
    }
}

/// Currently equipped Oblivion weapon tracked by [`OblivionCombatState`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct EquippedOblivionWeapon {
    pub form_id: FormId,
    pub kind: OblivionWeaponKind,
    pub material: OblivionWeaponMaterial,
    pub base_damage: f32,
    pub condition: f32,
    pub max_health: i32,
    pub enchanted: bool,
    pub unbreakable: bool,
    pub poison: Option<WeaponPoisonCharge>,
}

/// Currently equipped left-hand shield (`Bip01 L Forearm`).
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct EquippedOblivionShield {
    pub form_id: FormId,
    pub heavy: bool,
    pub base_ar: f32,
    pub condition: f32,
    pub max_health: i32,
    pub unbreakable: bool,
    pub enchanted: bool,
}

/// Currently equipped arrow stack backed by a real `AMMO.MODL` NIF path.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct EquippedOblivionAmmo {
    pub form_id: FormId,
    /// Lowercase manifest-verified `AMMO.MODL` path (never a synthetic primitive).
    pub nif_path: String,
    pub base_damage: f32,
    pub count: u32,
    /// True if the arrow ignores Resist Normal Weapons (Silver/Daedric/Enchanted).
    pub bypasses_normal_resist: bool,
    /// True if the arrow is enchanted (`GAP-06`: cannot be recovered).
    pub enchanted: bool,
}

impl EquippedOblivionAmmo {
    /// Creates an equipped arrow entry, rejecting non-manifest NIF paths by
    /// returning `None`.
    pub fn new(form_id: FormId, nif_path: &str, base_damage: f32, count: u32) -> Option<Self> {
        if !is_verified_arrow_nif(nif_path) {
            return None;
        }
        Some(Self {
            form_id,
            nif_path: nif_path.replace('/', "\\").to_ascii_lowercase(),
            base_damage: base_damage.max(0.0),
            count,
            bypasses_normal_resist: false,
            enchanted: false,
        })
    }

    /// Safe default iron arrow stack using [`DEFAULT_ARROW_NIF`].
    pub fn iron_default(form_id: FormId, count: u32) -> Self {
        Self {
            form_id,
            nif_path: DEFAULT_ARROW_NIF.to_string(),
            base_damage: 8.0,
            count,
            bypasses_normal_resist: false,
            enchanted: false,
        }
    }
}

/// Request to spawn a real `AMMO.MODL` arrow NIF projectile in the renderer.
/// Uses real BSA meshes only (zero synthetic mesh primitives).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionArrowSpawnRequest {
    pub origin: [f32; 3],
    pub velocity: [f32; 3],
    pub nif_path: String,
    pub ammo_id: FormId,
    pub bow_damage: f32,
    pub arrow_damage: f32,
    pub tension: f32,
    pub sneak: bool,
    pub material: OblivionWeaponMaterial,
    pub poison: Option<FormId>,
}

/// Impact event produced when an arrow hits a target or surface.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionArrowImpact {
    pub target: Option<u32>,
    pub position: [f32; 3],
    pub damage: f32,
    pub knocked_down: bool,
    pub paralyzed: bool,
    /// True under Oblivion's 50% arrow recovery chance.
    pub recoverable: bool,
    pub ammo_id: FormId,
    pub nif_path: String,
}

/// Request to play a manifest-verified Oblivion combat SFX (`sound\fx\...`).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionCombatSfxRequest {
    pub path: &'static str,
    pub at: Option<[f32; 3]>,
    pub tag: &'static str,
}

/// Request to spawn shield-block spark VFX and clang feedback (consumed by W7.2).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionShieldSparkRequest {
    pub at: [f32; 3],
    pub heavy: bool,
    pub bash: bool,
}

/// Request to play a manifest-verified Oblivion combat `.kf` animation clip.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionAnimRequest {
    pub perspective: AnimPerspective,
    pub clip_path: &'static str,
    pub looping: bool,
}

/// Active in-flight arrow tracked under gravity.
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionArrowFlight {
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub nif_path: String,
    pub ammo_id: FormId,
    pub bow_damage: f32,
    pub arrow_damage: f32,
    /// Bow condition captured at release time (never post-shot or swapped weapon condition).
    pub bow_condition: f32,
    /// Bow FormID captured at release time for impact metadata and sneak evaluation.
    pub bow_form_id: Option<FormId>,
    pub tension: f32,
    pub sneak: bool,
    pub material: OblivionWeaponMaterial,
    pub arrow_enchanted: bool,
    pub poison: Option<FormId>,
    pub age_secs: f32,
    /// Actor that released the arrow (`PLAYER_REF` for player shots, NPC FormID for NPC shots).
    pub shooter: FormId,
    /// `ActorFire::harmless` semantics: flies and impacts visibly but deals zero damage.
    pub harmless: bool,
    /// `ActorFire::sure` semantics: passes through intervening actors to hit only this target.
    pub sure: Option<FormId>,
    /// Shooter Marksman skill at release time (used for NPC arrows).
    pub attacker_skill: u8,
}

/// Queue of live ballistic arrows waiting for renderer NIF sync / collision.
#[derive(Resource, Debug, Default, Clone)]
pub struct OblivionActiveArrows {
    pub arrows: Vec<OblivionArrowFlight>,
}

/// Result of resolving an incoming hit against the player's Oblivion block,
/// Reflect Damage, Armor Rating, and Resist Normal Weapons rules.
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionIncomingHitResult {
    pub final_damage: f32,
    /// Damage reflected back onto a melee attacker via `Reflect Damage` (`GAP-05`).
    pub reflected_damage: f32,
    pub blocked: bool,
    pub resisted_normal: bool,
    pub attacker_recoils: bool,
    pub defender_staggers: bool,
    pub attacker_disarmed: bool,
    pub attacker_knocked_down: bool,
    pub sfx_paths: Vec<&'static str>,
    pub shield_spark: bool,
}

/// Result of initiating a player melee swing (before hit confirmation).
/// Durability loss and single-charge poison consumption occur only on confirmed
/// contact via [`OblivionCombatState::confirm_melee_hit`] / [`OblivionCombatState::resolve_player_melee`].
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionMeleeSwingInit {
    pub clip_path: &'static str,
    pub swish_sfx: &'static str,
    pub fatigue_cost: f32,
}

/// Result of a confirmed player melee hit against a target.
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionMeleeSwingResult {
    pub clip_path: &'static str,
    pub swish_sfx: &'static str,
    pub hit_sfx: &'static str,
    pub health_damage: f32,
    pub fatigue_damage: f32,
    pub resisted_ethereal: bool,
    pub weapon_broken: bool,
    pub consumed_poison: Option<FormId>,
    pub poison_sfx: Option<&'static str>,
}

/// Core runtime state for Oblivion melee, bow, shield, durability, fatigue
/// collapse, and over-encumbrance mechanics.
#[derive(serde::Serialize, serde::Deserialize, Resource, Debug, Clone)]
#[serde(default)]
pub struct OblivionCombatState {
    pub weapon: Option<EquippedOblivionWeapon>,
    pub shield: Option<EquippedOblivionShield>,
    pub ammo: Option<EquippedOblivionAmmo>,
    pub armor: Vec<ArmorPiece>,
    pub skills: OblivionCombatSkills,
    pub strength: u8,
    pub agility: u8,
    pub luck: u8,
    pub fatigue: f32,
    pub max_fatigue: f32,
    pub carry_weight: f32,
    pub over_encumbered: bool,
    pub fatigue_collapse: FatigueCollapseState,
    /// Active Shield/Elemental Shield magic bonus synced from `OblivionMagicRuntime`.
    pub magic_armor_rating_bonus: f32,
    /// Active `Reflect Damage` (`REDG`) percentage synced from `OblivionMagicRuntime`.
    pub reflect_damage_pct: f32,
    /// Weapon reach multiplier synced from TES4 `WEAP.DATA.reach` (default `1.0`).
    pub weapon_reach_mult: f32,
    /// Weapon speed multiplier synced from TES4 `WEAP.DATA.speed` (default `1.0`).
    pub weapon_speed: f32,
    /// Remaining melee swing cooldown (seconds) gating the next swing per UESP
    /// Oblivion attack timing formulas (`2/(5*speed)` normal, `11/(9*speed)` power).
    #[serde(skip)]
    pub attack_cooldown_secs: f32,
    /// Live armor rating cap synced from TES4 `fMaxArmorRating` (`OblivionGmsts`).
    pub max_armor_rating: f32,
    /// Live difficulty multiplier synced from TES4 `fDifficultyDamageMultiplier` (`OblivionGmsts`).
    pub difficulty_damage_mult: f32,
    pub blocking: bool,
    pub bow_draw_secs: Option<f32>,
    pub attack_hold_secs: Option<f32>,
    #[serde(deserialize_with = "oblivion_save_state::direction")]
    pub attack_dir: PowerDir,
    pub swing_variant: u8,
    #[serde(skip)]
    pub active_anim_clip: Option<&'static str>,
    pub was_weapon_out: bool,
    /// Previous frame's attack trigger state for rising-edge gating (e.g. Shield Bash).
    pub was_trigger: bool,
    pub target_resist_normal: bool,
    /// Cached equipment signature to avoid redundant inventory rescans when unchanged.
    #[serde(skip)]
    pub last_synced_equip_hash: u64,
}

impl Default for OblivionCombatState {
    fn default() -> Self {
        Self {
            weapon: None,
            shield: None,
            ammo: None,
            armor: Vec::new(),
            skills: OblivionCombatSkills::default(),
            strength: 40,
            agility: 40,
            luck: 50,
            fatigue: 160.0,
            max_fatigue: 160.0,
            carry_weight: 0.0,
            over_encumbered: false,
            fatigue_collapse: FatigueCollapseState::default(),
            magic_armor_rating_bonus: 0.0,
            reflect_damage_pct: 0.0,
            weapon_reach_mult: 1.0,
            weapon_speed: 1.0,
            attack_cooldown_secs: 0.0,
            max_armor_rating: MAX_ARMOR_RATING,
            difficulty_damage_mult: 5.0,
            blocking: false,
            bow_draw_secs: None,
            attack_hold_secs: None,
            attack_dir: PowerDir::Stand,
            swing_variant: 0,
            active_anim_clip: None,
            was_weapon_out: false,
            was_trigger: false,
            target_resist_normal: false,
            last_synced_equip_hash: 0,
        }
    }
}

impl OblivionCombatState {
    /// Active weapon kind, falling back to bare fists (`HandToHand`).
    pub fn active_weapon_kind(&self) -> OblivionWeaponKind {
        self.weapon.as_ref().map_or(OblivionWeaponKind::HandToHand, |w| w.kind)
    }

    /// True when the equipped shield is actively usable (1H Blade/Blunt equipped).
    /// Per Original 2006 Oblivion (`GAP-01`): equipping a 2H weapon, Bow, Staff, or
    /// going Unarmed hides the shield visually and disables its AR, blocking, and
    /// Armor Spell Effectiveness penalty, while KEEPING the shield equipped in the
    /// slot so its constant-effect enchantment stays active!
    pub fn shield_is_active_for_combat(&self) -> bool {
        self.shield.is_some() && shield_contributes_ar_and_block(self.active_weapon_kind())
    }

    /// Returns `(wears_heavy, wears_light)` for Armor Spell Effectiveness (`GAP-01` + `GAP-11`):
    /// shields worn with 2H/Bow/Staff/Unarmed impose 0% Spell Effectiveness penalty!
    pub fn armor_classes_for_spell_effectiveness(&self) -> (bool, bool) {
        let mut heavy = self.armor.iter().any(|p| p.heavy);
        let mut light = self.armor.iter().any(|p| !p.heavy);
        if self.shield_is_active_for_combat() {
            if let Some(sh) = &self.shield {
                if sh.heavy {
                    heavy = true;
                } else {
                    light = true;
                }
            }
        }
        (heavy, light)
    }

    /// Equips `weapon`, clearing any poison on the old weapon. Per `GAP-01` (Original
    /// 2006 Oblivion), equipping a 2H weapon, Bow, or Staff does NOT unequip a worn
    /// shield (its constant-effect enchantment stays active with 0 AR and 0% spell
    /// penalty, while hiding visually); returns `None` to preserve the shield slot.
    pub fn equip_weapon(&mut self, weapon: EquippedOblivionWeapon) -> Option<EquippedOblivionShield> {
        if let Some(old) = self.weapon.as_mut() {
            if let Some(p) = old.poison.as_mut() {
                p.clear_on_unequip();
            }
        }
        self.weapon = Some(weapon);
        self.bow_draw_secs = None;
        self.attack_hold_secs = None;
        None
    }

    /// Returns `true` when movement and jumping are rooted (over-encumbered or
    /// collapsed from depleted fatigue).
    pub const fn movement_blocked(&self) -> bool {
        self.over_encumbered || self.fatigue_collapse.blocks_actions()
    }

    /// Computes total equipped Armor Rating (strictly capped at `85.0`), excluding
    /// shields suppressed by 2H/Bow/Staff/Unarmed (`GAP-01`) and adding Shield spells.
    pub fn current_armor_rating(&self) -> f32 {
        let mut pieces = self.armor.clone();
        if self.shield_is_active_for_combat() {
            if let Some(sh) = &self.shield {
                pieces.push(ArmorPiece {
                    base_ar: sh.base_ar,
                    heavy: sh.heavy,
                    condition: sh.condition,
                    max_health: sh.max_health,
                    unbreakable: sh.unbreakable,
                });
            }
        }
        let base = total_armor_rating(&pieces, self.skills.heavy_armor, self.skills.light_armor);
        (base + self.magic_armor_rating_bonus.max(0.0)).clamp(0.0, self.max_armor_rating)
    }

    /// Coats the currently equipped poisonable weapon with a single-charge poison.
    pub fn coat_weapon_poison(&mut self, poison_id: FormId) -> Result<&'static str, &'static str> {
        let Some(w) = self.weapon.as_mut() else {
            return Err("cannot poison bare fists");
        };
        if !w.kind.is_poisonable() {
            return Err("weapon cannot be poisoned");
        }
        w.poison = Some(WeaponPoisonCharge::coat(poison_id));
        Ok(poison_apply_sfx())
    }

    /// Attempts a Shield Bash (`Block >= 75`, manifest clip `blockattack.kf`).
    pub fn try_shield_bash(&mut self, perspective: AnimPerspective) -> Option<(&'static str, &'static str)> {
        if !self.shield_is_active_for_combat() {
            return None;
        }
        let sh = self.shield.as_ref()?;
        if !self.blocking || self.movement_blocked() || !can_shield_bash(self.skills.block) {
            return None;
        }
        let kind = self.active_weapon_kind();
        let clip = shield_block_anim_path(perspective, CombatAnimSlot::BlockAttack)
            .unwrap_or_else(|| combat_anim_path(perspective, kind, CombatAnimSlot::BlockAttack, false));
        let sfx = block_clang_sfx(BlockKind::Shield, sh.heavy, self.swing_variant);
        self.swing_variant = self.swing_variant.wrapping_add(1);
        self.active_anim_clip = Some(clip);
        Some((clip, sfx))
    }

    /// Starts a player melee swing (animation clip, swish SFX, and swing fatigue
    /// cost only). Never degrades weapon durability or consumes coated poison on
    /// an unconfirmed empty-air swing.
    pub fn start_player_melee(
        &mut self,
        perspective: AnimPerspective,
        sneaking: bool,
        power: Option<PowerDir>,
    ) -> OblivionMeleeSwingInit {
        let kind = self.active_weapon_kind();
        let slot = match power {
            Some(dir) => CombatAnimSlot::AttackPower(dir),
            None => {
                if self.swing_variant.is_multiple_of(2) {
                    CombatAnimSlot::AttackRight
                } else {
                    CombatAnimSlot::AttackLeft
                }
            }
        };
        let clip_path = combat_anim_path(perspective, kind, slot, sneaking);
        let variant = self.swing_variant;
        self.swing_variant = self.swing_variant.wrapping_add(1);
        self.active_anim_clip = Some(clip_path);

        let (base_damage, condition, _enchanted, bypasses_ethereal, poisoned) = match self.weapon.as_ref() {
            Some(w) => (
                w.base_damage,
                w.condition,
                w.enchanted,
                w.enchanted || !matches!(w.material, OblivionWeaponMaterial::Normal),
                w.poison.as_ref().is_some_and(WeaponPoisonCharge::is_active),
            ),
            None => (4.0, 1.0, false, false, false),
        };
        let out = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: kind,
            base_damage,
            skill: self.skills.for_weapon_kind(kind),
            sneak_skill: self.skills.sneak,
            luck: self.luck,
            strength: self.strength,
            condition,
            current_fatigue: self.fatigue,
            max_fatigue: self.max_fatigue,
            power,
            sneak: sneaking,
            target_ethereal: false,
            weapon_bypasses_ethereal: bypasses_ethereal,
            poisoned,
            target_recoiling: false,
            perk_roll: 1.0,
        });
        self.fatigue = (self.fatigue - out.attacker_fatigue_cost).max(0.0);

        OblivionMeleeSwingInit {
            clip_path,
            swish_sfx: weapon_swish_sfx(kind, variant),
            fatigue_cost: out.attacker_fatigue_cost,
        }
    }

    /// Confirms a player melee hit on actual contact with a target (delegates to
    /// [`Self::resolve_player_melee`]).
    pub fn confirm_melee_hit(
        &mut self,
        perspective: AnimPerspective,
        sneaking: bool,
        power: Option<PowerDir>,
        target_flesh: bool,
        target_ethereal: bool,
        perk_roll: f32,
    ) -> OblivionMeleeSwingResult {
        self.resolve_player_melee(perspective, sneaking, power, target_flesh, target_ethereal, perk_roll)
    }

    /// Resolves a confirmed player melee hit (light or directional power attack),
    /// returning manifest clip/SFX paths, Ghost resistance, durability loss,
    /// and any consumed single-charge poison.
    ///
    /// `[documented: UESP Oblivion Combat/Ghosts]` Enchanted, Silver, and Daedric
    /// weapons all bypass ethereal/ghost immunity.
    pub fn resolve_player_melee(
        &mut self,
        perspective: AnimPerspective,
        sneaking: bool,
        power: Option<PowerDir>,
        target_flesh: bool,
        target_ethereal: bool,
        perk_roll: f32,
    ) -> OblivionMeleeSwingResult {
        let kind = self.active_weapon_kind();
        let slot = match power {
            Some(dir) => CombatAnimSlot::AttackPower(dir),
            None => {
                if self.swing_variant.is_multiple_of(2) {
                    CombatAnimSlot::AttackRight
                } else {
                    CombatAnimSlot::AttackLeft
                }
            }
        };
        let clip_path = combat_anim_path(perspective, kind, slot, sneaking);
        let variant = self.swing_variant;
        self.swing_variant = self.swing_variant.wrapping_add(1);
        self.active_anim_clip = Some(clip_path);

        let (base_damage, condition, enchanted, bypasses_ethereal, poisoned) = match self.weapon.as_ref() {
            Some(w) => (
                w.base_damage,
                w.condition,
                w.enchanted,
                w.enchanted || !matches!(w.material, OblivionWeaponMaterial::Normal),
                w.poison.as_ref().is_some_and(WeaponPoisonCharge::is_active),
            ),
            None => (4.0, 1.0, false, false, false),
        };
        let out = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: kind,
            base_damage,
            skill: self.skills.for_weapon_kind(kind),
            sneak_skill: self.skills.sneak,
            luck: self.luck,
            strength: self.strength,
            condition,
            current_fatigue: self.fatigue,
            max_fatigue: self.max_fatigue,
            power,
            sneak: sneaking,
            target_ethereal,
            weapon_bypasses_ethereal: bypasses_ethereal,
            poisoned,
            target_recoiling: false,
            perk_roll,
        });
        self.fatigue = (self.fatigue - out.attacker_fatigue_cost).max(0.0);

        let mut weapon_broken = out.weapon_broken;
        let mut consumed_poison = None;
        let mut poison_sfx = None;
        if !out.resisted_ethereal && !out.weapon_broken {
            if let Some(w) = self.weapon.as_mut() {
                // GAP-07: Exact 0.06 * BaseWeaponDamage degradation per strike.
                let (next_cond, broke) =
                    degrade_weapon_on_hit(w.condition, w.max_health, w.base_damage, w.unbreakable);
                w.condition = next_cond;
                weapon_broken = broke;
                if let Some(p) = w.poison.as_mut() {
                    if let Some(pid) = p.consume_on_hit() {
                        consumed_poison = Some(pid);
                        poison_sfx = Some(poison_hit_sfx());
                    }
                }
            }
            // GAP-07: Broken weapon auto-unequips back to Hand-to-Hand!
            if weapon_broken {
                self.weapon = None;
            }
        }

        OblivionMeleeSwingResult {
            clip_path,
            swish_sfx: weapon_swish_sfx(kind, variant),
            hit_sfx: weapon_hit_sfx(kind, target_flesh, enchanted, variant),
            health_damage: out.health_damage,
            fatigue_damage: out.fatigue_damage,
            resisted_ethereal: out.resisted_ethereal,
            weapon_broken,
            consumed_poison,
            poison_sfx,
        }
    }

    /// Resolves an incoming physical attack against Resist Normal Weapons,
    /// active Shield/Weapon block, 0..=85% Armor Rating cap, and durability.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_incoming_hit(
        &mut self,
        raw_damage: f32,
        attacker_skill: u8,
        incoming_power: bool,
        material: OblivionWeaponMaterial,
        attacker_kind: OblivionWeaponKind,
        recoil_roll: f32,
        perk_roll: f32,
    ) -> OblivionIncomingHitResult {
        let (after_resist, resisted_normal) = apply_resist_normal_weapons(
            raw_damage,
            self.target_resist_normal,
            material,
            attacker_kind,
            attacker_skill,
        );
        if resisted_normal {
            return OblivionIncomingHitResult {
                final_damage: 0.0,
                reflected_damage: 0.0,
                blocked: false,
                resisted_normal: true,
                attacker_recoils: false,
                defender_staggers: false,
                attacker_disarmed: false,
                attacker_knocked_down: false,
                sfx_paths: Vec::new(),
                shield_spark: false,
            };
        }

        // GAP-05: Reflect Damage (`REDG`) applies to melee ONLY, BEFORE Armor Rating!
        let is_melee_incoming = attacker_kind.is_melee();
        let reflect = apply_reflect_damage(after_resist, self.reflect_damage_pct, is_melee_incoming);
        let mut damage = reflect.remaining_damage;
        let mut sfx_paths = Vec::new();
        let mut shield_spark = false;
        let mut blocked = false;
        let mut attacker_recoils = false;
        let mut defender_staggers = false;
        let mut attacker_disarmed = false;
        let mut attacker_knocked_down = false;
        let mut blocked_no_degrade = false;

        if damage > 0.0 && self.blocking && !self.fatigue_collapse.blocks_actions() {
            let block_kind = if self.shield_is_active_for_combat() {
                BlockKind::Shield
            } else if self.active_weapon_kind() == OblivionWeaponKind::HandToHand {
                BlockKind::HandToHand
            } else {
                BlockKind::Weapon
            };
            let blk = resolve_block(&BlockInput {
                incoming_damage: damage,
                block_kind,
                block_skill: self.skills.block,
                attacker_skill,
                incoming_power,
                perk_roll,
                recoil_roll,
            });
            damage = blk.remaining_damage;
            self.fatigue = (self.fatigue - blk.defender_fatigue_cost).max(0.0);
            blocked = true;
            attacker_recoils = blk.attacker_recoils;
            defender_staggers = blk.defender_staggers;
            attacker_disarmed = blk.attacker_disarmed;
            attacker_knocked_down = blk.attacker_knocked_down;
            blocked_no_degrade = !blk.degrades_equipment;
            let heavy_shield = self.shield.as_ref().is_some_and(|s| s.heavy);
            sfx_paths.push(block_clang_sfx(block_kind, heavy_shield, self.swing_variant));
            shield_spark = block_kind == BlockKind::Shield;
            if blk.degrades_equipment && !reflect.negates_armor_wear_and_xp {
                if let Some(sh) = self.shield.as_mut() {
                    let absorbed_by_shield = (after_resist - damage).max(0.0);
                    let (nc, _) = degrade_armor_on_hit(
                        sh.condition,
                        sh.max_health,
                        absorbed_by_shield,
                        sh.unbreakable,
                        false,
                    );
                    sh.condition = nc;
                }
            }
        }

        let ar = self.current_armor_rating();
        let final_damage = apply_armor_rating(damage, ar);
        let absorbed_by_armor = (damage - final_damage).max(0.0);
        let any_heavy = self.armor.iter().any(|p| p.heavy && p.condition > 0.0);
        if !self.armor.is_empty() && !reflect.negates_armor_wear_and_xp {
            sfx_paths.push(armor_hit_sfx(any_heavy, self.swing_variant));
            // GAP-07: 6-slot hit lottery degrades ONLY the rolled slot by 4.5 × AbsorbedDamage.
            let _ = degrade_armor_slot_roll(
                &mut self.armor,
                usize::from(self.swing_variant),
                absorbed_by_armor,
                blocked_no_degrade,
                reflect.negates_armor_wear_and_xp,
            );
        }
        self.swing_variant = self.swing_variant.wrapping_add(1);

        if blocked || attacker_recoils || defender_staggers {
            let reduction = if reflect.remaining_damage > 1e-4 {
                ((reflect.remaining_damage - damage) / reflect.remaining_damage).clamp(0.0, 1.0)
            } else {
                0.0
            };
            crate::oblivion_telemetry::emit_block_event(
                blocked,
                reduction,
                attacker_recoils,
                defender_staggers,
            );
        }

        OblivionIncomingHitResult {
            final_damage,
            reflected_damage: reflect.reflected_damage,
            blocked,
            resisted_normal: false,
            attacker_recoils,
            defender_staggers,
            attacker_disarmed,
            attacker_knocked_down,
            sfx_paths,
            shield_spark,
        }
    }

    /// Repairs the equipped weapon using an Armorer Repair Hammer.
    pub fn repair_equipped_weapon(&mut self, break_roll: f32) -> Result<(RepairResult, &'static str), RepairError> {
        let Some(w) = self.weapon.as_mut() else {
            return Err(RepairError::Unbreakable);
        };
        let res = repair_item_with_hammer(self.skills.armorer, w.condition, w.enchanted, w.unbreakable, break_roll)?;
        w.condition = res.condition_after;
        Ok((res, repair_hammer_sfx(res.hammer_broke)))
    }

    /// Repairs an equipped armor piece by index using an Armorer Repair Hammer.
    pub fn repair_armor_piece(
        &mut self,
        index: usize,
        enchanted: bool,
        break_roll: f32,
    ) -> Result<(RepairResult, &'static str), RepairError> {
        let Some(piece) = self.armor.get_mut(index) else {
            return Err(RepairError::Unbreakable);
        };
        let res = repair_item_with_hammer(
            self.skills.armorer,
            piece.condition,
            enchanted,
            piece.unbreakable,
            break_roll,
        )?;
        piece.condition = res.condition_after;
        Ok((res, repair_hammer_sfx(res.hammer_broke)))
    }
}

/// Computes Oblivion's directional power-attack direction from `MoveIntent`.
pub fn power_dir_from_intent(intent: &MoveIntent) -> PowerDir {
    if intent.forward > 0.25 {
        PowerDir::Forward
    } else if intent.forward < -0.25 {
        PowerDir::Back
    } else if intent.right > 0.25 {
        PowerDir::Right
    } else if intent.right < -0.25 {
        PowerDir::Left
    } else {
        PowerDir::Stand
    }
}

/// Computes the Oblivion melee attack swing duration (seconds) after swing release
/// `[documented: UESP CS fPowerAttackDelay]`:
/// - Hand-to-Hand: `0.50 s` normal, `1.00 s` post-hold power attack.
/// - Armed melee: `2 / (5 * WeaponSpeed)` normal (clamped `>= 0.35 s`), `11 / (9 * WeaponSpeed)`
///   post-hold power attack (clamped `0.65..=1.85 s`).
pub fn oblivion_melee_swing_duration(
    kind: OblivionWeaponKind,
    weapon_speed: f32,
    power: bool,
) -> f32 {
    if kind == OblivionWeaponKind::HandToHand {
        return if power { 1.0 } else { 0.50 };
    }
    let spd = if weapon_speed.is_finite() && weapon_speed > 0.0 {
        weapon_speed.clamp(0.4, 2.0)
    } else {
        1.0
    };
    if power {
        (11.0 / (9.0 * spd)).clamp(0.65, 1.85)
    } else {
        (2.0 / (5.0 * spd)).clamp(0.35, 1.25)
    }
}

/// Decodes TES4 `WEAP` metadata (`kind`, `speed`, `reach`, `base_damage`, `max_health`, `material`, `enchanted`).
pub(crate) fn decode_tes4_weapon(lo: &fnv_esm::LoadOrder, form_id: FormId) -> Option<(OblivionWeaponKind, f32, f32, f32, i32, OblivionWeaponMaterial, bool)> {
    let defs = lo.index.get(&form_id.0)?;
    let last = defs.last()?;
    let rec = lo.records[last.plugin as usize][last.ordinal as usize];
    if &rec.header.sig != b"WEAP" {
        return None;
    }
    let subs = rec.subrecords().ok()?;
    let mut edid = String::new();
    let mut kind = OblivionWeaponKind::Blade1H;
    let mut speed = 1.0f32;
    let mut reach = 1.0f32;
    let mut base_damage = 8.0f32;
    let mut max_health = 100i32;
    let mut ignores_normal = false;
    let mut enchanted = false;
    for s in &subs {
        match &s.sig {
            b"EDID" => {
                let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
                edid = String::from_utf8_lossy(&s.data[..end]).to_ascii_lowercase();
            }
            b"ENAM" if s.data.len() >= 4 => {
                let fid = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                if fid != 0 {
                    enchanted = true;
                }
            }
            b"DATA" if s.data.len() >= 30 => {
                let raw_type = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                kind = OblivionWeaponKind::from_tes4_type(raw_type).unwrap_or(OblivionWeaponKind::Blade1H);
                let sp = f32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]);
                if sp.is_finite() && sp > 0.1 {
                    speed = sp;
                }
                let r = f32::from_le_bytes([s.data[8], s.data[9], s.data[10], s.data[11]]);
                if r.is_finite() && r > 0.1 {
                    reach = r;
                }
                let flags = u32::from_le_bytes([s.data[12], s.data[13], s.data[14], s.data[15]]);
                ignores_normal = (flags & 1) != 0;
                max_health = i32::from_le_bytes([s.data[20], s.data[21], s.data[22], s.data[23]]).max(1);
                base_damage = f32::from(u16::from_le_bytes([s.data[28], s.data[29]]));
            }
            _ => {}
        }
    }
    let material = if edid.contains("bound") {
        OblivionWeaponMaterial::Bound
    } else if edid.contains("daedric") || edid.contains("dremora") {
        OblivionWeaponMaterial::Daedric
    } else if edid.contains("silver") {
        OblivionWeaponMaterial::Silver
    } else if enchanted {
        OblivionWeaponMaterial::Enchanted
    } else if ignores_normal {
        OblivionWeaponMaterial::Magic
    } else {
        OblivionWeaponMaterial::Normal
    };
    Some((kind, speed, reach, base_damage, max_health, material, enchanted))
}

/// Decodes TES4 `ARMO` metadata (`is_shield`, `heavy`, `base_ar`, `max_health`, `enchanted`).
pub(crate) fn decode_tes4_armor(lo: &fnv_esm::LoadOrder, form_id: FormId) -> Option<(bool, bool, f32, i32, bool)> {
    let defs = lo.index.get(&form_id.0)?;
    let last = defs.last()?;
    let rec = lo.records[last.plugin as usize][last.ordinal as usize];
    if &rec.header.sig != b"ARMO" {
        return None;
    }
    let subs = rec.subrecords().ok()?;
    let mut is_shield = false;
    let mut heavy = false;
    let mut base_ar = 0.0f32;
    let mut max_health = 100i32;
    let mut enchanted = false;
    for s in &subs {
        match &s.sig {
            b"BMDT" if s.data.len() >= 4 => {
                let flags = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                is_shield = (flags & (1 << 13)) != 0;
                heavy = (flags & (1 << 23)) != 0;
            }
            b"ENAM" if s.data.len() >= 4 => {
                let fid = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                if fid != 0 {
                    enchanted = true;
                }
            }
            b"DATA" if s.data.len() >= 14 => {
                let ar_raw = u16::from_le_bytes([s.data[0], s.data[1]]);
                base_ar = f32::from(ar_raw) / 100.0;
                max_health = i32::from_le_bytes([s.data[6], s.data[7], s.data[8], s.data[9]]).max(1);
            }
            _ => {}
        }
    }
    Some((is_shield, heavy, base_ar, max_health, enchanted))
}

/// Decodes TES4 `AMMO` metadata (`nif_path`, `base_damage`, `bypasses_normal`, `enchanted`).
pub(crate) fn decode_tes4_ammo(lo: &fnv_esm::LoadOrder, form_id: FormId) -> Option<(String, f32, bool, bool)> {
    let defs = lo.index.get(&form_id.0)?;
    let last = defs.last()?;
    let rec = lo.records[last.plugin as usize][last.ordinal as usize];
    if &rec.header.sig != b"AMMO" {
        return None;
    }
    let subs = rec.subrecords().ok()?;
    let mut modl = String::new();
    let mut base_damage = 8.0f32;
    let mut bypasses_normal = false;
    let mut enchanted = false;
    for s in &subs {
        match &s.sig {
            b"MODL" => {
                let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
                modl = String::from_utf8_lossy(&s.data[..end]).replace('/', "\\").to_ascii_lowercase();
            }
            b"ENAM" if s.data.len() >= 4 => {
                let fid = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                if fid != 0 {
                    enchanted = true;
                }
            }
            b"DATA" if s.data.len() >= 18 => {
                bypasses_normal = (s.data[4] & 1) != 0;
                base_damage = f32::from(u16::from_le_bytes([s.data[16], s.data[17]]));
            }
            _ => {}
        }
    }
    let full = if modl.is_empty() {
        DEFAULT_ARROW_NIF.to_string()
    } else if modl.starts_with("meshes\\") {
        modl
    } else {
        format!("meshes\\{modl}")
    };
    let nif_path = if is_verified_arrow_nif(&full) {
        full
    } else {
        DEFAULT_ARROW_NIF.to_string()
    };
    Some((nif_path, base_damage, bypasses_normal || enchanted, enchanted))
}

/// Live C1 sync: populates `OblivionCombatState` every frame from `SimState`
/// (`PLAYER_REF` equipped weapon/shield/armor/arrows/carry weight), `ScriptState`
/// (`OblivionCharacterState` skills, attributes, fatigue), and `OblivionMagicRuntime`
/// (magic Shield AR bonus, Reflect Damage, Feather/Burden encumbrance, bound gear).
#[allow(clippy::too_many_arguments)]
fn sync_oblivion_combat_from_world(
    mut state: ResMut<OblivionCombatState>,
    play_world: Option<Res<PlayWorld>>,
    mut sim: Option<ResMut<SimState>>,
    script: Option<Res<ScriptState>>,
    magic: Option<Res<OblivionMagicRuntime>>,
    gmsts: Option<Res<crate::oblivion_gmsts::OblivionGmsts>>,
) {
    // 0. Sync live TES4 GMST caps/multipliers from `OblivionGmsts`.
    if let Some(g) = gmsts.as_deref() {
        state.max_armor_rating = g.float_or("fMaxArmorRating", MAX_ARMOR_RATING).max(0.0);
        state.difficulty_damage_mult = g.float_or("fDifficultyDamageMultiplier", 5.0).max(1.0);
    }

    // 1. Sync live RPG skills, attributes, and fatigue pools.
    if let Some(ch) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
    {
        state.strength = ch.attribute(OblivionAttribute::Strength);
        state.agility = ch.attribute(OblivionAttribute::Agility);
        state.luck = ch.attribute(OblivionAttribute::Luck);
        state.skills.blade = ch.skill(OblivionSkill::Blade);
        state.skills.blunt = ch.skill(OblivionSkill::Blunt);
        state.skills.hand_to_hand = ch.skill(OblivionSkill::HandToHand);
        state.skills.block = ch.skill(OblivionSkill::Block);
        state.skills.marksman = ch.skill(OblivionSkill::Marksman);
        state.skills.heavy_armor = ch.skill(OblivionSkill::HeavyArmor);
        state.skills.light_armor = ch.skill(OblivionSkill::LightArmor);
        state.skills.armorer = ch.skill(OblivionSkill::Armorer);
        state.skills.sneak = ch.skill(OblivionSkill::Sneak);
        state.skills.acrobatics = ch.skill(OblivionSkill::Acrobatics);
        state.fatigue = ch.fatigue;
        state.max_fatigue = ch.max_fatigue();
    }

    // 2. Sync live magic bonuses (Shield AR, Reflect Damage, Feather/Burden encumbrance).
    let enc_bonus = magic.as_deref().map_or(0.0, |m| {
        state.magic_armor_rating_bonus = m.state.armor_rating_bonus;
        state.reflect_damage_pct = m.state.reflect_damage;
        m.state.encumbrance_bonus
    });

    let (Some(pw), Some(sim_st)) = (play_world, sim.as_deref_mut()) else {
        return;
    };
    if let Ok(enc) = sim_st.world.encumbrance(FormId::PLAYER_REF) {
        state.carry_weight = (enc.weight as f32 - enc_bonus).max(0.0);
    }

    let Some(inv) = sim_st
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
    else {
        return;
    };
    let equipped = inv.equipped();
    let mut hash = 0x517C_C1B7_2722_0A95u64;
    for &id in &equipped {
        hash = hash.rotate_left(9) ^ u64::from(id.0);
        if let Some(c) = inv.condition_in_use(id) {
            hash ^= u64::from(c.to_bits());
        }
    }
    let arrow_count_hash: u64 = inv
        .iter()
        .filter(|&(id, n)| n > 0 && decode_tes4_ammo(pw.lo, id).is_some())
        .fold(0u64, |acc, (id, n)| acc.rotate_left(7) ^ u64::from(id.0) ^ (n as u64));
    hash ^= arrow_count_hash;
    // P1-08: Include magic-only bound equipment slots and active poison in the
    // invalidation hash so conjured weapons/armor and poison expiry always refresh!
    if let Some(m) = magic.as_deref() {
        for (&slot, item) in &m.state.bound_items {
            hash = hash.rotate_left(5) ^ (slot as u64) ^ u64::from(item.item_id.0);
        }
        if let Some(poison) = &m.state.active_poison {
            hash = hash.rotate_left(11) ^ u64::from(poison.potion_id.0) ^ 0xA5A5_0001;
        }
    }
    if hash == state.last_synced_equip_hash {
        return;
    }
    state.last_synced_equip_hash = hash;

    let bound_weapon = magic
        .as_deref()
        .and_then(|m| m.state.bound_items.get(&fnv_game::oblivion_magic::BoundSlot::Weapon))
        .copied();
    let prev_poison = state.weapon.as_ref().and_then(|w| w.poison);
    let prev_weapon_id = state.weapon.as_ref().map(|w| w.form_id);

    let mut next_weapon: Option<EquippedOblivionWeapon> = None;
    let mut next_speed = 1.0f32;
    let mut next_reach = 1.0f32;
    let mut next_shield: Option<EquippedOblivionShield> = None;
    let mut next_armor: Vec<ArmorPiece> = Vec::new();
    let mut next_ammo: Option<EquippedOblivionAmmo> = None;

    for &id in &equipped {
        let cond = inv.condition_in_use(id).unwrap_or(1.0);
        if let Some((kind, speed, reach, base_damage, max_health, material, enchanted)) =
            decode_tes4_weapon(pw.lo, id)
        {
            let keep_poison = if prev_weapon_id == Some(id) { prev_poison } else { None };
            next_speed = speed;
            next_reach = reach;
            next_weapon = Some(EquippedOblivionWeapon {
                form_id: id,
                kind,
                material,
                base_damage,
                condition: cond,
                max_health,
                enchanted,
                unbreakable: false,
                poison: keep_poison,
            });
        } else if let Some((is_shield, heavy, base_ar, max_health, enchanted)) =
            decode_tes4_armor(pw.lo, id)
        {
            if is_shield {
                next_shield = Some(EquippedOblivionShield {
                    form_id: id,
                    heavy,
                    base_ar,
                    condition: cond,
                    max_health,
                    unbreakable: false,
                    enchanted,
                });
            } else {
                next_armor.push(ArmorPiece {
                    base_ar,
                    heavy,
                    condition: cond,
                    max_health,
                    unbreakable: false,
                });
            }
        } else if let Some((nif_path, base_damage, bypasses_normal, enchanted)) =
            decode_tes4_ammo(pw.lo, id)
        {
            let count = inv.count(id).max(0) as u32;
            next_ammo = Some(EquippedOblivionAmmo {
                form_id: id,
                nif_path,
                base_damage,
                count,
                bypasses_normal_resist: bypasses_normal,
                enchanted,
            });
        }
    }

    // Fallback: in `fnv-sim`, `AMMO` forms may remain in inventory rather than `equipped()`;
    // resolve the first carried TES4 `AMMO` stack so Oblivion bows always have arrows ready.
    if next_ammo.is_none() {
        for (id, n) in inv.iter() {
            if n <= 0 {
                continue;
            }
            if let Some((nif_path, base_damage, bypasses_normal, enchanted)) =
                decode_tes4_ammo(pw.lo, id)
            {
                next_ammo = Some(EquippedOblivionAmmo {
                    form_id: id,
                    nif_path,
                    base_damage,
                    count: n as u32,
                    bypasses_normal_resist: bypasses_normal,
                    enchanted,
                });
                break;
            }
        }
    }

    // If a Conjuration Bound Weapon is active, it takes the active weapon slot as unbreakable Bound!
    if let Some(bw) = bound_weapon {
        if let Some((kind, speed, reach, base_damage, max_health, _, _)) =
            decode_tes4_weapon(pw.lo, bw.item_id)
        {
            next_speed = speed;
            next_reach = reach;
            next_weapon = Some(EquippedOblivionWeapon {
                form_id: bw.item_id,
                kind,
                material: OblivionWeaponMaterial::Bound,
                base_damage,
                condition: 1.0,
                max_health,
                enchanted: false,
                unbreakable: true,
                poison: if prev_weapon_id == Some(bw.item_id) { prev_poison } else { None },
            });
        }
    }

    // Add any active Bound Armor pieces (`GAP-15`: Cuirass/Greaves Heavy, others Light).
    if let Some(m) = magic.as_deref() {
        for (&slot, item) in &m.state.bound_items {
            use fnv_game::oblivion_magic::BoundSlot;
            let (is_shield, heavy, default_ar) = match slot {
                BoundSlot::Weapon => continue,
                BoundSlot::Boots => (false, false, 7.5),
                BoundSlot::Gauntlets => (false, false, 7.5),
                BoundSlot::Helmet => (false, false, 7.5),
                BoundSlot::Shield => (true, false, 22.5),
                BoundSlot::Cuirass => (false, true, 18.75),
                BoundSlot::Greaves => (false, true, 11.25),
            };
            if is_shield {
                next_shield = Some(EquippedOblivionShield {
                    form_id: item.item_id,
                    heavy,
                    base_ar: default_ar,
                    condition: 1.0,
                    max_health: 2000,
                    unbreakable: true,
                    enchanted: false,
                });
            } else {
                next_armor.push(ArmorPiece {
                    base_ar: default_ar,
                    heavy,
                    condition: 1.0,
                    max_health: 2000,
                    unbreakable: true,
                });
            }
        }
    }

    // Preserve active poison from `OblivionMagicRuntime` if coated via potion/magic menu.
    if let (Some(old), Some(new)) = (&state.weapon, &mut next_weapon) {
        if old.form_id == new.form_id {
            new.poison = old.poison;
        }
    }
    if let (Some(w), Some(m)) = (next_weapon.as_mut(), magic.as_deref()) {
        if w.poison.is_none() {
            if let Some(p) = m.state.active_poison.as_ref() {
                if p.charges > 0 && w.kind.is_poisonable() {
                    w.poison = Some(WeaponPoisonCharge::coat(p.potion_id));
                }
            }
        }
    }

    state.weapon = next_weapon;
    state.weapon_reach_mult = next_reach;
    state.weapon_speed = next_speed;
    state.shield = next_shield;
    state.armor = next_armor;
    state.ammo = next_ammo;
}

/// Checks if a target actor is an ethereal Ghost/Wraith/Will-o-the-Wisp immune to
/// normal weapons (`C2` + `GAP-04`).
pub(crate) fn is_target_ethereal(sim: Option<&SimState>, script: Option<&ScriptState>, target: FormId) -> bool {
    if let Some(rt) = script.and_then(|s| s.rt.as_ref()) {
        if rt.game.is_ghost(target) {
            return true;
        }
    }
    if let Some(sim_st) = sim {
        if let Some(name) = sim_st.ref_name(script.and_then(|s| s.rt.as_ref()).map(|r| &r.game), target.0) {
            let lower = name.to_ascii_lowercase();
            if lower.contains("ghost") || lower.contains("wraith") || lower.contains("will-o-the-wisp") {
                return true;
            }
        }
    }
    false
}

/// Sweeps a 3-ray horizontal melee arc (center, -14°, +14°) via `PhysState::ray`
/// plus line-of-sight occluded close-range living actor fallback to find the
/// nearest struck actor without hitting through walls (`C2`, `P1-11`).
pub(crate) fn detect_melee_target(
    origin: [f32; 3],
    look_dir: [f32; 3],
    reach: f32,
    mut phys: Option<&mut PhysState>,
    hitvols: Option<&HitVolumes>,
    sim: Option<&fnv_sim::World<'_>>,
    game: Option<&fnv_game::Game<'_>>,
) -> Option<(FormId, [f32; 3])> {
    if let Some(phys_st) = phys.as_deref_mut() {
        let yaw_offsets = [0.0f32, -0.24, 0.24];
        let mut best: Option<(f32, FormId, [f32; 3])> = None;
        for yaw in yaw_offsets {
            let (s, c) = yaw.sin_cos();
            let dir = [
                look_dir[0] * c - look_dir[1] * s,
                look_dir[0] * s + look_dir[1] * c,
                look_dir[2],
            ];
            let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-5);
            let unit = [dir[0] / len, dir[1] / len, dir[2] / len];
            if let Some(hit) = phys_st.ray(origin, unit, reach, Filter::default()) {
                if let Owner::Actor { form_id, .. } = hit.owner {
                    if form_id != FormId::PLAYER_REF.0
                        && best.is_none_or(|(d, _, _)| hit.distance < d)
                    {
                        best = Some((hit.distance, FormId(form_id), hit.point));
                    }
                }
            }
        }
        if let Some((_, fid, pt)) = best {
            return Some((fid, pt));
        }
    }

    // Fallback cone check against `HitVolumes::living` for adjacent actors whose capsule
    // starts inside the ray origin, occluded by a direct physics LOS ray so melee never
    // strikes through solid walls or closed doors (`P1-11`).
    let drawn = hitvols.into_iter().flat_map(|hv| hv.living.iter().copied());
    let created = sim.into_iter().flat_map(|w| {
        let cell = w.peek(FormId::PLAYER_REF).and_then(|r| r.cell);
        w.created().filter_map(move |(id,r)| {
            (cell.is_some() && r.cell == cell && r.enabled() && !r.deleted()
                && matches!(w.forms.sig(r.base).as_ref(), Some(b"NPC_" | b"CREA")))
                .then_some((id.0, r.pos))
        })
    });
    let mut best = None;
    // A placed attacker can start combat before either its render mesh or
    // its physics body arrives. Only consider active same-cell combatants.
    let attackers = sim.into_iter().flat_map(|w| {
        let cell = w.peek(FormId::PLAYER_REF).and_then(|s| s.cell);
        cell.and_then(|c| w.placed.by_cell.get(&c)).into_iter().flatten().filter_map(move |&id| {
            let r = w.placed.get(id)?;
            if !matches!(&r.sig, b"ACHR" | b"ACRE")
                || !game.is_some_and(|g| g.awareness.state(id) == fnv_game::awareness::State::Combat)
                || !w.is_enabled(id).unwrap_or(false) {
                return None;
            }
            let at = match w.peek(id) {
                Some(st) if st.deleted() || st.cell != cell => return None,
                Some(st) => st.pos,
                None => r.pos,
            };
            Some((id.0,at))
        })
    });
    for (fid, feet) in drawn.chain(created).chain(attackers) {
        let id = FormId(fid);
        if id == FormId::PLAYER_REF || game.is_some_and(|g| g.is_dead(id)) { continue; }
        let center = [feet[0], feet[1], feet[2] + 64.0];
        let to = Vec3::from(center) - Vec3::from(origin);
        let dist = to.length();
        if dist > reach || dist <= 1e-4 || !dist.is_finite() { continue; }
        let unit = to / dist;
        if unit.dot(look_dir.into()) < 0.65 || best.is_some_and(|(d,_,_)| d <= dist) { continue; }
        let blocked = phys.as_deref_mut().is_some_and(|p| {
            p.ray(origin, unit.into(), dist, Filter::default())
                .is_some_and(|hit| !matches!(hit.owner, Owner::Actor { form_id, .. } if form_id == fid))
        });
        if !blocked { best = Some((dist,id,center)); }
    }
    best.map(|(_,id,point)| (id,point))
}

fn sync_oblivion_encumbrance_and_fatigue(
    time: Res<Time>,
    mut state: ResMut<OblivionCombatState>,
    magic: Option<Res<OblivionMagicRuntime>>,
    mut intent: Option<ResMut<MoveIntent>>,
    mut sfx: MessageWriter<OblivionCombatSfxRequest>,
) {
    state.over_encumbered = is_over_encumbered(state.carry_weight, f32::from(state.strength));
    let fatigue = state.fatigue;
    let just_collapsed = state.fatigue_collapse.step(fatigue, time.delta_secs());
    if just_collapsed {
        let heavy = state.armor.iter().any(|p| p.heavy && p.condition > 0.0);
        sfx.write(OblivionCombatSfxRequest {
            path: bodyfall_sfx(heavy, state.swing_variant),
            at: None,
            tag: "fatigue_collapse",
        });
    }
    let paralyzed = magic.as_deref().is_some_and(|m| m.state.paralyzed);
    if state.movement_blocked() || paralyzed {
        if let Some(intent) = intent.as_mut() {
            intent.forward = 0.0;
            intent.right = 0.0;
            intent.jump = false;
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn step_oblivion_player_combat(
    time: Res<Time>,
    mut state: ResMut<OblivionCombatState>,
    (control, player, intent): (Option<Res<PlayerControl>>, Option<Res<Player>>, Option<Res<MoveIntent>>),
    (mut phys, hitvols, mut sim, mut script): (Option<ResMut<PhysState>>, Option<Res<HitVolumes>>, Option<ResMut<SimState>>, Option<ResMut<ScriptState>>),
    (mut magic, mut actor_effects): (Option<ResMut<OblivionMagicRuntime>>, Option<ResMut<OblivionMagicActorEffects>>),
    (mut stats, mut feedback, mut hud): (Option<ResMut<CombatStats>>, Option<ResMut<HitFeedback>>, Option<ResMut<HudMessage>>),
    (mut arrows, mut arrow_spawns): (ResMut<OblivionActiveArrows>, MessageWriter<OblivionArrowSpawnRequest>),
    (mut sfx, mut sparks, mut anims, mut actor_hits): (
        MessageWriter<OblivionCombatSfxRequest>,
        MessageWriter<OblivionShieldSparkRequest>,
        MessageWriter<OblivionAnimRequest>,
        MessageWriter<ActorHit>,
    ),
    (mut staff_casts, mut bound_expires, mut magic_efsh, mut magic_sfx): (
        MessageWriter<OblivionStaffCastRequest>,
        MessageWriter<OblivionBoundExpireRequest>,
        MessageWriter<OblivionEfshVisualRequest>,
        MessageWriter<OblivionMagicSfxRequest>,
    ),
) {
    let (Some(control), Some(player)) = (control, player) else { return };
    let dt = time.delta_secs();
    if dt.is_finite() && dt > 0.0 && state.attack_cooldown_secs > 0.0 {
        state.attack_cooldown_secs = (state.attack_cooldown_secs - dt).max(0.0);
    }
    // Never allow weapon swings or bow draws while a portrait/CharGen menu is open.
    if control.portrait.is_some() {
        state.blocking = false;
        state.bow_draw_secs = None;
        state.attack_hold_secs = None;
        state.was_trigger = control.trigger;
        return;
    }
    let perspective = if control.pov == Pov::Third {
        AnimPerspective::ThirdPerson
    } else {
        AnimPerspective::FirstPerson
    };
    let kind = state.active_weapon_kind();
    let enchanted = state.weapon.as_ref().is_some_and(|w| w.enchanted);

    // Draw / sheathe transitions.
    if control.weapon_out != state.was_weapon_out {
        state.was_weapon_out = control.weapon_out;
        let slot = if control.weapon_out { CombatAnimSlot::Equip } else { CombatAnimSlot::Unequip };
        let clip_path = combat_anim_path(perspective, kind, slot, control.sneak);
        state.active_anim_clip = Some(clip_path);
        anims.write(OblivionAnimRequest { perspective, clip_path, looping: false });
        sfx.write(OblivionCombatSfxRequest {
            path: if control.weapon_out {
                weapon_draw_sfx(kind, enchanted)
            } else {
                weapon_sheathe_sfx(kind)
            },
            at: None,
            tag: if control.weapon_out { "weapon_draw" } else { "weapon_sheathe" },
        });
        // GAP-15: Sheathing a Bound Weapon immediately terminates the spell!
        if !control.weapon_out {
            if let Some(m) = magic.as_deref_mut() {
                if let Some(expired) = m.state.vanish_bound_weapon_on_sheathe() {
                    m.equipped_bound_nifs.remove(&expired.slot);
                    bound_expires.write(OblivionBoundExpireRequest {
                        caster: FormId::PLAYER_REF,
                        source_spell: expired.source_spell,
                        slot: expired.slot,
                        item_form_id: expired.item_id,
                    });
                }
            }
        }
    }

    let trigger_just_pressed = control.trigger && !state.was_trigger;
    state.was_trigger = control.trigger;

    let paralyzed = magic.as_deref().is_some_and(|m| m.state.paralyzed);
    let is_riding = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .is_some_and(|rt| {
            rt.game.oblivion_scripts.riding_horse || rt.game.other.drivables.horses.mounted.is_some()
        });
    let swimming_bow = kind == OblivionWeaponKind::Bow && phys.as_deref().and_then(|p| p.player.as_ref()).is_some_and(|ch| ch.swimming);
    if swimming_bow || !control.weapon_out || state.fatigue_collapse.blocks_actions() || paralyzed || is_riding {
        state.blocking = false;
        state.bow_draw_secs = None;
        state.attack_hold_secs = None;
        return;
    }

    // Active block & Shield Bash (Block >= 75 [documented: UESP], rising-edge gated).
    // Bows can only block when no arrow is nocked (`01-combat-formulas.md §5.1`).
    let was_blocking = state.blocking;
    state.blocking = control.aiming && state.bow_draw_secs.is_none();
    if state.blocking && !was_blocking {
        let mut clip_path = combat_anim_path(perspective, kind, CombatAnimSlot::BlockIdle, control.sneak);
        // Match W14.3 player_body.rs: remap weapon-only 1H block idle to real shield blockidle.kf
        // whenever a shield is actively equipped for combat.
        if state.shield_is_active_for_combat()
            && (clip_path.ends_with("\\onehandblockidle.kf")
                || clip_path.ends_with("\\sneakonehandblockidle.kf"))
        {
            clip_path = match perspective {
                AnimPerspective::FirstPerson => r"meshes\characters\_1stperson\blockidle.kf",
                AnimPerspective::ThirdPerson => r"meshes\characters\_male\blockidle.kf",
            };
        }
        state.active_anim_clip = Some(clip_path);
        anims.write(OblivionAnimRequest { perspective, clip_path, looping: true });
    }
    if state.blocking && trigger_just_pressed && state.shield_is_active_for_combat() {
        if let Some((clip_path, bash_sfx)) = state.try_shield_bash(perspective) {
            anims.write(OblivionAnimRequest { perspective, clip_path, looping: false });
            sfx.write(OblivionCombatSfxRequest { path: bash_sfx, at: None, tag: "shield_bash" });
            sparks.write(OblivionShieldSparkRequest {
                at: player.eye(),
                heavy: state.shield.as_ref().is_some_and(|s| s.heavy),
                bash: true,
            });
            return;
        }
    }

    // C6: Enchanted Staff cast-on-use (never falls through to melee swing!).
    if kind == OblivionWeaponKind::Staff {
        if trigger_just_pressed {
            let clip_path = combat_anim_path(perspective, OblivionWeaponKind::Staff, CombatAnimSlot::AttackRight, control.sneak);
            state.active_anim_clip = Some(clip_path);
            anims.write(OblivionAnimRequest { perspective, clip_path, looping: false });
            staff_casts.write(OblivionStaffCastRequest {
                origin: player.eye(),
                look_dir: player.look_dir(),
                perspective,
            });
        }
        return;
    }

    // Bow draw tension & real `AMMO.MODL` arrow release.
    if kind == OblivionWeaponKind::Bow {
        if control.trigger {
            if state.bow_draw_secs.is_none() {
                state.bow_draw_secs = Some(0.0);
                // T113 P0: Drive held 1P/3P bow draw pose immediately when draw begins (before release!).
                let draw_clip = combat_anim_path(
                    perspective,
                    OblivionWeaponKind::Bow,
                    CombatAnimSlot::AttackRight,
                    control.sneak,
                );
                state.active_anim_clip = Some(draw_clip);
                anims.write(OblivionAnimRequest {
                    perspective,
                    clip_path: draw_clip,
                    looping: false,
                });
                sfx.write(OblivionCombatSfxRequest { path: bow_draw_sfx(), at: None, tag: "bow_draw" });
            }
            if let Some(secs) = state.bow_draw_secs.as_mut() {
                *secs += dt;
            }
        } else if let Some(draw_secs) = state.bow_draw_secs.take() {
            if let Some(m) = magic.as_deref_mut() {
                m.state.break_invisibility_on_action(false);
            }
            let shot_ammo = state.ammo.as_mut().filter(|a| a.count > 0).map(|ammo| {
                ammo.count -= 1;
                (
                    ammo.nif_path.clone(),
                    ammo.form_id,
                    ammo.base_damage,
                    ammo.bypasses_normal_resist,
                    ammo.enchanted,
                )
            });
            if let Some((nif_path, ammo_id, arrow_damage, arrow_bypasses, arrow_enchanted)) = shot_ammo {
                if let Some(sim_st) = sim.as_deref_mut() {
                    let _ = sim_st.world.remove_item(FormId::PLAYER_REF, ammo_id, 1);
                }
                let tension = bow_draw_tension(draw_secs, BOW_FULL_DRAW_SECS);
                let speed = arrow_launch_speed(BASE_ARROW_SPEED, tension);
                let dir = player.look_dir();
                let origin = player.eye();
                let vel = [dir[0] * speed, dir[1] * speed, dir[2] * speed];
                // Capture release-time bow damage, condition, and FormID BEFORE post-shot wear!
                let bow_damage = state.weapon.as_ref().map_or(0.0, |w| w.base_damage);
                let release_bow_condition = state.weapon.as_ref().map_or(1.0, |w| w.condition);
                let release_bow_id = state.weapon.as_ref().map(|w| w.form_id);
                // GAP-07: Bows degrade on every shot fired (0.06 * base_damage) + writeback via set_condition_one.
                if let Some(w) = state.weapon.as_mut() {
                    let (nc, broke) = degrade_weapon_on_hit(w.condition, w.max_health, w.base_damage, w.unbreakable);
                    w.condition = nc;
                    if w.max_health > 0 {
                        let ratio = w.condition.clamp(0.0, 1.25);
                        let wf = w.form_id;
                        if let Some(sim_st) = sim.as_deref_mut() {
                            if let Ok(inv) = sim_st.world.inventory_mut(FormId::PLAYER_REF) {
                                let ex = inv
                                    .groups()
                                    .find(|&(id, e, n)| id == wf && e.equipped && n > 0)
                                    .map(|(_, e, _)| e);
                                if let Some(ex) = ex {
                                    let _ = inv.set_condition_one(wf, ex, ratio);
                                }
                            }
                        }
                    }
                    if broke {
                        if let Some(h) = hud.as_deref_mut() {
                            h.show("Your bow broke!".to_string());
                        }
                    }
                }
                let base_mat = state.weapon.as_ref().map_or(OblivionWeaponMaterial::Normal, |w| w.material);
                // GAP-04 / P1-12: Consume weapon poison ONCE across bow & melee!
                // Clear BOTH `state.weapon.poison` AND `magic.state.active_poison` so switching
                // weapons after firing can never reuse the same poison dose.
                let mut poison = state
                    .weapon
                    .as_mut()
                    .and_then(|w| w.poison.as_mut())
                    .and_then(WeaponPoisonCharge::consume_on_hit);
                if let Some(m) = magic.as_deref_mut() {
                    if let Some(active_p) = m.state.active_poison.take() {
                        if poison.is_none() && active_p.charges > 0 {
                            poison = Some(active_p.potion_id);
                        }
                    }
                }
                let material = if arrow_bypasses || poison.is_some() {
                    OblivionWeaponMaterial::Magic
                } else {
                    base_mat
                };
                let req = OblivionArrowSpawnRequest {
                    origin,
                    velocity: vel,
                    nif_path,
                    ammo_id,
                    bow_damage,
                    arrow_damage,
                    tension,
                    sneak: control.sneak,
                    material,
                    poison,
                };
                info!(
                    "oblivion combat: bow fired {} (ammo={}, speed={:.0}, tension={:.2})",
                    req.nif_path, req.ammo_id, speed, tension
                );
                arrows.arrows.push(OblivionArrowFlight {
                    pos: req.origin,
                    vel: req.velocity,
                    nif_path: req.nif_path.clone(),
                    ammo_id: req.ammo_id,
                    bow_damage: req.bow_damage,
                    arrow_damage: req.arrow_damage,
                    bow_condition: release_bow_condition,
                    bow_form_id: release_bow_id,
                    tension: req.tension,
                    sneak: req.sneak,
                    material: req.material,
                    arrow_enchanted,
                    poison: req.poison,
                    age_secs: 0.0,
                    shooter: FormId::PLAYER_REF,
                    harmless: false,
                    sure: None,
                    attacker_skill: state.skills.marksman,
                });
                arrow_spawns.write(req);
                let clip_path = combat_anim_path(perspective, OblivionWeaponKind::Bow, CombatAnimSlot::Idle, control.sneak);
                state.active_anim_clip = Some(clip_path);
                anims.write(OblivionAnimRequest { perspective, clip_path, looping: true });
                sfx.write(OblivionCombatSfxRequest { path: bow_release_sfx(), at: Some(origin), tag: "bow_release" });
                if poison.is_some() {
                    sfx.write(OblivionCombatSfxRequest { path: poison_hit_sfx(), at: Some(origin), tag: "poison_bow" });
                }
            }
        }
        return;
    }

    // Melee light tap vs 4-directional charged power attack (`C2` + `GAP-10`),
    // gated by UESP weapon-speed swing cooldown so clicks cannot spam infinite instant swings.
    if state.attack_cooldown_secs > 0.0 {
        state.attack_hold_secs = None;
        return;
    }
    if control.trigger {
        if state.attack_hold_secs.is_none() {
            state.attack_hold_secs = Some(0.0);
            state.attack_dir = intent.as_deref().map_or(PowerDir::Stand, power_dir_from_intent);
        }
        if let Some(secs) = state.attack_hold_secs.as_mut() {
            *secs += dt;
        }
    } else if let Some(held_secs) = state.attack_hold_secs.take() {
        let power = (held_secs >= POWER_ATTACK_HOLD_SECS).then_some(state.attack_dir);
        // GAP-10: Mid-air Acrobatics attack gate (<25 blocked, 25..49 normal only, 50+ power).
        let airborne = phys
            .as_deref()
            .and_then(|p| p.player.as_ref())
            .is_some_and(|ch| !ch.grounded);
        if airborne && !can_midair_attack(state.skills.acrobatics, power.is_some()) {
            return;
        }
        if let Some(m) = magic.as_deref_mut() {
            m.state.break_invisibility_on_action(false);
        }
        state.attack_cooldown_secs =
            oblivion_melee_swing_duration(kind, state.weapon_speed, power.is_some());
        let swing = state.start_player_melee(perspective, control.sneak, power);
        // Sync fatigue burn back to OblivionCharacterState.
        if let Some(ch) = script
            .as_deref_mut()
            .and_then(|s| s.rt.as_mut())
            .and_then(|rt| rt.game.player.oblivion.as_mut())
        {
            ch.fatigue = state.fatigue;
        }
        anims.write(OblivionAnimRequest { perspective, clip_path: swing.clip_path, looping: false });
        sfx.write(OblivionCombatSfxRequest { path: swing.swish_sfx, at: None, tag: "melee_swish" });

        // C2: Real melee arc/ray hit detection against live world actors!
        let reach = (110.0 * state.weapon_reach_mult).clamp(64.0, 190.0);
        if let Some((target_fid, hit_pos)) = detect_melee_target(
            player.eye(),
            player.look_dir(),
            reach,
            phys.as_deref_mut(),
            hitvols.as_deref(),
            sim.as_deref().map(|s| &s.world),
            script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game),
        ) {
            let target_ethereal = is_target_ethereal(sim.as_deref(), script.as_deref(), target_fid);
            let perk_roll = (f32::from(state.swing_variant) * 0.137).fract();
            let weapon_id = state.weapon.as_ref().map(|w| w.form_id);
            let is_bound = state
                .weapon
                .as_ref()
                .is_some_and(|w| matches!(w.material, OblivionWeaponMaterial::Bound));
            let is_silver_daedric = state.weapon.as_ref().is_some_and(|w| {
                matches!(
                    w.material,
                    OblivionWeaponMaterial::Silver
                        | OblivionWeaponMaterial::Daedric
                        | OblivionWeaponMaterial::Magic
                )
            });

            let hit_res = state.confirm_melee_hit(
                perspective,
                control.sneak,
                power,
                true,
                target_ethereal,
                perk_roll,
            );
            if hit_res.resisted_ethereal {
                if let Some(h) = hud.as_deref_mut() {
                    h.show("Your weapon has no effect!".to_string());
                }
                return;
            }
            sfx.write(OblivionCombatSfxRequest {
                path: hit_res.hit_sfx,
                at: Some(hit_pos),
                tag: "melee_hit",
            });
            if let Some(psfx) = hit_res.poison_sfx {
                sfx.write(OblivionCombatSfxRequest {
                    path: psfx,
                    at: Some(hit_pos),
                    tag: "poison_hit",
                });
            }
            if hit_res.weapon_broken {
                if let Some(h) = hud.as_deref_mut() {
                    h.show("Your weapon broke!".to_string());
                }
            }
            // Write melee weapon wear delta back to the authoritative inventory instance.
            if let (Some(w), Some(sim_st)) = (state.weapon.as_ref(), sim.as_deref_mut()) {
                if w.max_health > 0 {
                    let ratio = w.condition.clamp(0.0, 1.25);
                    if let Ok(inv) = sim_st.world.inventory_mut(FormId::PLAYER_REF) {
                        let ex = inv
                            .groups()
                            .find(|&(id, e, n)| id == w.form_id && e.equipped && n > 0)
                            .map(|(_, e, _)| e);
                        if let Some(ex) = ex {
                            let _ = inv.set_condition_one(w.form_id, ex, ratio);
                        }
                    }
                }
            }
            // P1-19 / P1-12: Mehrunes' Razor Luck-scaled banish roll on Razor strike
            // (checks all DLCMehrunesRazor.esp leveled tiers, both extra & base essential flags,
            // immune/ethereal/Oblivion-creature targets, and uses an advancing RNG roll).
            let mut razor_banished = false;
            if let (Some(wid), Some(sc)) = (weapon_id, script.as_deref_mut()) {
                let base_opt = sim.as_deref().and_then(|s| s.base_of(target_fid.0));
                let target_name_immune = base_opt
                    .and_then(|b| sim.as_deref()?.forms.get(b))
                    .is_some_and(|f| {
                        let el = f.edid.as_deref().unwrap_or("").to_ascii_lowercase();
                        let nl = f.name.as_deref().unwrap_or("").to_ascii_lowercase();
                        el.contains("mehrunes")
                            || el.contains("dagon")
                            || el.contains("oblivion")
                            || nl.contains("mehrunes dagon")
                    });
                let weapon_is_razor_edid = sim
                    .as_deref()
                    .and_then(|s| s.forms.get(wid))
                    .is_some_and(|f| {
                        let el = f.edid.as_deref().unwrap_or("").to_ascii_lowercase();
                        let nl = f.name.as_deref().unwrap_or("").to_ascii_lowercase();
                        el.contains("mehrunesrazor")
                            || el.contains("mehrunes_razor")
                            || nl.contains("mehrunes' razor")
                    });
                if let Some(rt) = sc.rt.as_mut() {
                    let is_razor = fnv_game::oblivion_dlc::dlc_mod_index(
                        rt.game.data,
                        fnv_game::oblivion_dlc::PLUGIN_MEHRUNES_RAZOR,
                    )
                    .is_some_and(|mi| {
                        let same_mod = (wid.0 >> 24) as u8 == mi;
                        let exact_base =
                            wid == fnv_game::oblivion_dlc::WEAP_MEHRUNES_RAZOR_01.with_mod_index(mi);
                        exact_base || (same_mod && weapon_is_razor_edid)
                    });
                    if is_razor && !target_ethereal {
                        let actor_def = base_opt.and_then(|b| rt.game.data.actors.get(&b));
                        let base_essential = actor_def.is_some_and(|d| d.essential);
                        let is_essential = rt
                            .game
                            .extra
                            .get(&target_fid)
                            .and_then(|e| e.essential)
                            .unwrap_or(base_essential);
                        let is_daedra_type =
                            actor_def.is_some_and(|d| d.creature_type == Some(1));
                        let is_creature_immune = is_daedra_type || target_name_immune;
                        let luck = state.luck;
                        let roll = if let Ok(dur) =
                            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                        {
                            let seed = dur.subsec_nanos()
                                ^ (u32::from(state.swing_variant).wrapping_mul(0x9E37_79B9))
                                ^ target_fid.0.rotate_left(11);
                            ((seed ^ (seed >> 16)) % 10_000) as f32 / 100.0
                        } else {
                            ((u32::from(state.swing_variant).wrapping_mul(2654435761)) % 10_000)
                                as f32
                                / 100.0
                        };
                        razor_banished = fnv_game::oblivion_quests_dlc::dispatch_mehrunes_razor_strike(
                            &mut rt.game,
                            is_essential,
                            is_creature_immune,
                            luck,
                            roll,
                        );
                    }
                }
            }

            // Deliver authoritative damage scaled by live GMST difficulty multiplier (`P1-11`).
            let slider = crate::oblivion_magic::live_difficulty_slider();
            let diff_mult = difficulty_damage_mult_with_gmst(
                slider,
                DamageSourceKind::PlayerDirect,
                false,
                state.difficulty_damage_mult,
            );
            let mut target_died = false;
            let hit_damage = if razor_banished {
                100_000.0
            } else {
                hit_res.health_damage * diff_mult
            };
            if hit_damage > 0.0 {
                if let (Some(sim_st), Some(st), Some(fb)) =
                    (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
                {
                    let info = fnv_game::combat::HitInfo {
                        attacker: Some(FormId::PLAYER_REF),
                        weapon: weapon_id,
                        sneak_attack: control.sneak,
                        fatigue_damage: f64::from(hit_res.fatigue_damage),
                        hit_pos: Some(hit_pos),
                        hit_dir: Some(player.look_dir()),
                        ..fnv_game::combat::HitInfo::default()
                    };
                    if let Some(r) = apply_hit(
                        script.as_deref_mut(),
                        sim_st,
                        target_fid,
                        hit_damage,
                        info,
                        st,
                        fb,
                        hud.as_deref_mut(),
                        &mut actor_hits,
                        &[],
                        false,
                        None,
                    ) {
                        target_died = r.died;
                    }
                }
            }

            // M5: Fire live `on_weapon_strike_magic` (1-charge poison, on-strike weapon
            // enchantment charge drain, single-consume Soul Trap capture using actual soul level!).
            if let Some(m) = magic.as_deref_mut() {
                // Consume Soul Trap timer atomically here so `capture_souls_on_actor_deaths`
                // never double-captures the same kill (`P1-07`/`P1-08`).
                let consumed_trap = target_died
                    && actor_effects
                        .as_deref_mut()
                        .and_then(|ae| ae.soul_trapped.remove(&target_fid))
                        .is_some();
                let (actual_soul, is_npc) = if consumed_trap {
                    resolve_actor_soul(target_fid, sim.as_deref(), script.as_deref())
                } else {
                    (SoulLevel::None, false)
                };
                let mut target_snap = build_target_effect_snapshot_with_effects(
                    target_fid,
                    sim.as_deref(),
                    script.as_deref(),
                    actor_effects.as_deref(),
                );
                target_snap.is_ghost |= target_ethereal;
                target_snap.soul_trapped = consumed_trap;
                let strike_m = on_weapon_strike_magic(
                    m,
                    &target_snap,
                    actual_soul,
                    is_npc,
                    target_died,
                    is_bound,
                    is_silver_daedric,
                );
                // Keep single poison dose strictly synchronized: if melee consumed poison, clear runtime slot too.
                if hit_res.consumed_poison.is_some() && m.state.active_poison.is_some() {
                    m.state.active_poison = None;
                }
                // Apply poison & enchantment bonus HP damage (poison is 1.0x difficulty-exempt
                // and has no murder bounty per GAP-03 & GAP-04!).
                let bonus_poison_dmg: f32 = strike_m
                    .poison_outcome
                    .as_ref()
                    .map_or(0.0, |p| p.outcomes.iter().map(|o| (-o.target_health_delta).max(0.0)).sum());
                let bonus_ench_dmg: f32 = strike_m
                    .enchantment_outcomes
                    .iter()
                    .map(|o| (-o.target_health_delta).max(0.0))
                    .sum();
                let extra_dmg = bonus_poison_dmg
                    * difficulty_damage_mult_with_gmst(
                        slider,
                        DamageSourceKind::Poison,
                        false,
                        state.difficulty_damage_mult,
                    )
                    + bonus_ench_dmg * diff_mult;
                if extra_dmg > 0.0 && !target_died {
                    if let (Some(sim_st), Some(st), Some(fb)) =
                        (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
                    {
                        let info = fnv_game::combat::HitInfo {
                            // GAP-04: Pure poison damage carries `attacker: None` so poison kills
                            // never incur murder bounty!
                            attacker: if bonus_ench_dmg > 0.0 { Some(FormId::PLAYER_REF) } else { None },
                            weapon: weapon_id,
                            hit_pos: Some(hit_pos),
                            ..fnv_game::combat::HitInfo::default()
                        };
                        let _ = apply_hit(
                            script.as_deref_mut(),
                            sim_st,
                            target_fid,
                            extra_dmg,
                            info,
                            st,
                            fb,
                            hud.as_deref_mut(),
                            &mut actor_hits,
                            &[],
                            false,
                            None,
                        );
                    }
                }
                for req in strike_m.efsh_requests {
                    magic_efsh.write(req);
                }
                for req in strike_m.sfx_requests {
                    magic_sfx.write(req);
                }
            }

            // Award governing weapon skill XP on confirmed melee contact!
            if let Some(ch) = script
                .as_deref_mut()
                .and_then(|s| s.rt.as_mut())
                .and_then(|rt| rt.game.player.oblivion.as_mut())
            {
                let skill = match kind {
                    OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blade2H => OblivionSkill::Blade,
                    OblivionWeaponKind::Blunt1H | OblivionWeaponKind::Blunt2H => OblivionSkill::Blunt,
                    _ => OblivionSkill::HandToHand,
                };
                let _ = ch.add_skill_xp(skill, 0.5);
            }
        }
    }
}

/// C3: Real swept arrow ballistics + physics raycast collision against world geometry
/// and live actors, impact-time sneak evaluation (`GAP-02`, `P1-12`), arrow poison
/// application (`1.0x` difficulty-exempt), live difficulty slider scaling (`P1-11`),
/// `apply_hit` damage/essential knockout, 50% non-enchanted arrow recovery (`GAP-06`),
/// and Marksman XP gain!
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn step_oblivion_arrows(
    time: Res<Time>,
    mut active: ResMut<OblivionActiveArrows>,
    mut state: ResMut<OblivionCombatState>,
    control: Option<Res<PlayerControl>>,
    (magic, mut actor_effects): (
        Option<Res<OblivionMagicRuntime>>,
        Option<ResMut<OblivionMagicActorEffects>>,
    ),
    (mut phys, mut sim, mut script): (
        Option<ResMut<PhysState>>,
        Option<ResMut<SimState>>,
        Option<ResMut<ScriptState>>,
    ),
    (mut stats, mut feedback, mut hud, mut fire_stats): (
        Option<ResMut<CombatStats>>,
        Option<ResMut<HitFeedback>>,
        Option<ResMut<HudMessage>>,
        Option<ResMut<crate::oblivion_actor_fire::OblivionActorFireStats>>,
    ),
    (mut actor_hits, mut forced, mut impacts, mut sfx, mut sparks): (
        MessageWriter<ActorHit>,
        MessageWriter<nvf_play::combat::ForcedHitReaction>,
        MessageWriter<OblivionArrowImpact>,
        MessageWriter<OblivionCombatSfxRequest>,
        MessageWriter<OblivionShieldSparkRequest>,
    ),
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    let sneaking_now = control.as_deref().is_some_and(|c| c.sneak);
    let slider = crate::oblivion_magic::live_difficulty_slider();
    let diff_mult = difficulty_damage_mult_with_gmst(
        slider,
        DamageSourceKind::PlayerDirect,
        false,
        state.difficulty_damage_mult,
    );
    let mut keep = Vec::with_capacity(active.arrows.len());
    for mut arrow in active.arrows.drain(..) {
        let prev_pos = arrow.pos;
        let (next_pos, next_vel) = step_arrow_ballistics(prev_pos, arrow.vel, ARROW_GRAVITY, dt);
        let seg = [next_pos[0] - prev_pos[0], next_pos[1] - prev_pos[1], next_pos[2] - prev_pos[2]];
        let seg_len = (seg[0] * seg[0] + seg[1] * seg[1] + seg[2] * seg[2]).sqrt();

        let ray_hit = if seg_len > 1e-4 {
            let dir = [seg[0] / seg_len, seg[1] / seg_len, seg[2] / seg_len];
            phys.as_deref_mut().and_then(|p| {
                crate::oblivion_actor_fire::raycast_arrow_segment(
                    p,
                    prev_pos,
                    dir,
                    seg_len,
                    arrow.shooter,
                    arrow.sure,
                )
            })
        } else {
            None
        };

        arrow.pos = next_pos;
        arrow.vel = next_vel;
        arrow.age_secs += dt;

        if let Some(hit) = ray_hit {
            arrow.pos = hit.point;
            let hit_actor = match hit.owner {
                Owner::Actor { form_id, .. } if form_id != arrow.shooter.0 => Some(form_id),
                _ => None,
            };
            if arrow.shooter != FormId::PLAYER_REF {
                crate::oblivion_actor_fire::resolve_npc_arrow_impact(
                    &arrow,
                    hit.point,
                    hit_actor,
                    &mut state,
                    sim.as_deref_mut(),
                    script.as_deref_mut(),
                    stats.as_deref_mut(),
                    feedback.as_deref_mut(),
                    hud.as_deref_mut(),
                    fire_stats.as_deref_mut(),
                    &mut actor_hits,
                    &mut forced,
                    &mut impacts,
                    &mut sfx,
                    &mut sparks,
                );
                continue;
            }
            // GAP-02 / P1-12: Arrow sneak multiplier is evaluated strictly at IMPACT time!
            let impact_sneak = sneaking_now;
            let recovery_roll = ((arrow.age_secs * 17.31 + hit.point[0] * 0.013).abs()).fract();
            let perk_roll = ((arrow.age_secs * 31.7 + hit.point[1] * 0.019).abs()).fract();
            let outcome = resolve_arrow_hit(&ArrowHitInput {
                bow_base_damage: arrow.bow_damage,
                arrow_base_damage: arrow.arrow_damage,
                marksman_skill: state.skills.marksman,
                sneak_skill: state.skills.sneak,
                luck: state.luck,
                agility: state.agility,
                // Carry release-time bow condition rather than current weapon condition!
                bow_condition: arrow.bow_condition,
                tension: arrow.tension,
                sneak: impact_sneak,
                is_enchanted: arrow.arrow_enchanted,
                perk_roll,
                recovery_roll,
            });

            let mut final_damage = outcome.damage * diff_mult;
            if let Some(target_u32) = hit_actor {
                let target_fid = FormId(target_u32);
                let target_ethereal = is_target_ethereal(sim.as_deref(), script.as_deref(), target_fid);
                let (after_ghost, resisted) = apply_resist_normal_weapons(
                    final_damage,
                    target_ethereal,
                    arrow.material,
                    OblivionWeaponKind::Bow,
                    state.skills.hand_to_hand,
                );
                final_damage = after_ghost;
                if resisted {
                    if let Some(h) = hud.as_deref_mut() {
                        h.show("Your weapon has no effect!".to_string());
                    }
                } else {
                    if final_damage > 0.0 {
                        if let (Some(sim_st), Some(st), Some(fb)) =
                            (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
                        {
                            let info = fnv_game::combat::HitInfo {
                                attacker: Some(FormId::PLAYER_REF),
                                weapon: arrow.bow_form_id,
                                sneak_attack: impact_sneak,
                                hit_pos: Some(hit.point),
                                ..fnv_game::combat::HitInfo::default()
                            };
                            let _ = apply_hit(
                                script.as_deref_mut(),
                                sim_st,
                                target_fid,
                                final_damage,
                                info,
                                st,
                                fb,
                                hud.as_deref_mut(),
                                &mut actor_hits,
                                &[],
                                false,
                                None,
                            );
                            // GAP-06: 50% recoverable non-enchanted arrows added to target inventory for looting!
                            if outcome.recoverable {
                                let _ = sim_st.world.add_item(target_fid, arrow.ammo_id, 1);
                            }
                        }
                        if let Some(ch) = script
                            .as_deref_mut()
                            .and_then(|s| s.rt.as_mut())
                            .and_then(|rt| rt.game.player.oblivion.as_mut())
                        {
                            let _ = ch.add_skill_xp(OblivionSkill::Marksman, 0.8);
                        }
                    }
                    // P1-12: Preserve & deliver arrow poison on impact (1.0x difficulty-exempt,
                    // `attacker: None` so poison kills incur no murder bounty per GAP-04).
                    if let Some(poison_id) = arrow.poison {
                        if let Some(data) = magic.as_deref().and_then(|m| m.data.as_ref()) {
                            if let Some(pot) = data.potions.get(&poison_id) {
                                let caster_snap = magic
                                    .as_deref()
                                    .map(|m| m.actor.clone())
                                    .unwrap_or_default();
                                let target_snap = build_target_effect_snapshot_with_effects(
                                    target_fid,
                                    sim.as_deref(),
                                    script.as_deref(),
                                    actor_effects.as_deref(),
                                );
                                let mut poison_hp = 0.0f32;
                                for eff in &pot.effects {
                                    let exempt = matches!(
                                        &eff.effect_sig,
                                        b"FIDG" | b"FRDG" | b"SHDG" | b"PARA"
                                    );
                                    let mut adj = target_snap.clone();
                                    if exempt {
                                        adj.resists.magic = 0.0;
                                        adj.weaknesses.magic = 0.0;
                                    }
                                    let res = fnv_game::oblivion_magic::execute_effect(
                                        eff,
                                        data,
                                        &caster_snap,
                                        &adj,
                                        1.0,
                                    );
                                    poison_hp += (-res.target_health_delta).max(0.0);
                                    if let Some(ae) = actor_effects.as_deref_mut() {
                                        if res.flags.paralyzed == Some(true) {
                                            let e = ae.paralyzed.entry(target_fid).or_insert(0.0);
                                            *e = e.max(res.duration_secs.max(1.0));
                                        }
                                        if res.target_magicka_delta.abs() > 1e-6 {
                                            *ae.target_magicka_delta.entry(target_fid).or_insert(0.0) +=
                                                res.target_magicka_delta;
                                            ae.touch_target_resource_timer(target_fid, res.duration_secs.max(1.0));
                                        }
                                        if res.target_fatigue_delta.abs() > 1e-6 {
                                            *ae.target_fatigue_delta.entry(target_fid).or_insert(0.0) +=
                                                res.target_fatigue_delta;
                                            ae.touch_target_resource_timer(target_fid, res.duration_secs.max(1.0));
                                        }
                                    }
                                }
                                let scaled_poison = poison_hp
                                    * difficulty_damage_mult_with_gmst(
                                        slider,
                                        DamageSourceKind::Poison,
                                        false,
                                        state.difficulty_damage_mult,
                                    );
                                if scaled_poison > 0.0 {
                                    if let (Some(sim_st), Some(st), Some(fb)) =
                                        (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
                                    {
                                        let pinfo = fnv_game::combat::HitInfo {
                                            attacker: None,
                                            weapon: Some(poison_id),
                                            hit_pos: Some(hit.point),
                                            ..fnv_game::combat::HitInfo::default()
                                        };
                                        let _ = apply_hit(
                                            script.as_deref_mut(),
                                            sim_st,
                                            target_fid,
                                            scaled_poison,
                                            pinfo,
                                            st,
                                            fb,
                                            hud.as_deref_mut(),
                                            &mut actor_hits,
                                            &[],
                                            false,
                                            None,
                                        );
                                    }
                                }
                                sfx.write(OblivionCombatSfxRequest {
                                    path: poison_hit_sfx(),
                                    at: Some(hit.point),
                                    tag: "arrow_poison_hit",
                                });
                            }
                        }
                    }
                }
            }

            impacts.write(OblivionArrowImpact {
                target: hit_actor,
                position: hit.point,
                damage: final_damage,
                knocked_down: outcome.knocked_down,
                paralyzed: outcome.paralyzed,
                recoverable: outcome.recoverable,
                ammo_id: arrow.ammo_id,
                nif_path: arrow.nif_path,
            });
            sfx.write(OblivionCombatSfxRequest {
                path: bow_impact_sfx(if hit_actor.is_some() { 1 } else { 0 }),
                at: Some(hit.point),
                tag: "arrow_impact",
            });
        } else if arrow.age_secs >= MAX_ARROW_FLIGHT_SECS {
            let outcome = resolve_arrow_hit(&ArrowHitInput {
                bow_base_damage: arrow.bow_damage,
                arrow_base_damage: arrow.arrow_damage,
                marksman_skill: state.skills.marksman,
                sneak_skill: state.skills.sneak,
                luck: state.luck,
                agility: state.agility,
                bow_condition: state.weapon.as_ref().map_or(1.0, |w| w.condition),
                tension: arrow.tension,
                sneak: sneaking_now,
                is_enchanted: arrow.arrow_enchanted,
                perk_roll: 1.0,
                recovery_roll: 0.25,
            });
            impacts.write(OblivionArrowImpact {
                target: None,
                position: arrow.pos,
                damage: outcome.damage,
                knocked_down: outcome.knocked_down,
                paralyzed: outcome.paralyzed,
                recoverable: outcome.recoverable,
                ammo_id: arrow.ammo_id,
                nif_path: arrow.nif_path,
            });
            sfx.write(OblivionCombatSfxRequest {
                path: bow_impact_sfx(0),
                at: Some(arrow.pos),
                tag: "arrow_impact",
            });
        } else {
            keep.push(arrow);
        }
    }
    active.arrows = keep;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ammo_validates_only_manifest_nifs() {
        assert!(EquippedOblivionAmmo::new(FormId(0x10), r"meshes\weapons\steel\arrow.nif", 10.0, 20).is_some());
        assert!(EquippedOblivionAmmo::new(FormId(0x11), "Meshes/Weapons/Daedric/Arrow.NIF", 16.0, 5).is_some());
        assert!(EquippedOblivionAmmo::new(FormId(0x12), "meshes/fake/cylinder_arrow.nif", 99.0, 1).is_none());
    }

    #[test]
    fn equipping_two_handed_bow_or_staff_keeps_shield_enchant_with_zero_ar_and_zero_spell_penalty() {
        let mut st = OblivionCombatState {
            shield: Some(EquippedOblivionShield {
                form_id: FormId(0x200),
                heavy: true,
                base_ar: 10.0,
                condition: 1.0,
                max_health: 200,
                unbreakable: false,
                enchanted: true,
            }),
            ..Default::default()
        };

        let make_w = |kind| EquippedOblivionWeapon {
            form_id: FormId(0x100),
            kind,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 12.0,
            condition: 1.0,
            max_health: 150,
            enchanted: false,
            unbreakable: false,
            poison: None,
        };

        // 1H keeps shield active (AR > 0, spell penalty active, can block).
        assert!(st.equip_weapon(make_w(OblivionWeaponKind::Blade1H)).is_none());
        assert!(st.shield_is_active_for_combat());
        assert!(st.current_armor_rating() > 0.0);
        assert_eq!(st.armor_classes_for_spell_effectiveness(), (true, false));

        // GAP-01: 2H / Bow / Staff keep shield equipped in slot for constant-effect enchant,
        // while suppressing AR to 0, blocking to false, and Spell Effectiveness penalty to 0%!
        assert!(st.equip_weapon(make_w(OblivionWeaponKind::Blade2H)).is_none());
        assert!(st.shield.is_some());
        assert!(!st.shield_is_active_for_combat());
        assert_eq!(st.current_armor_rating(), 0.0);
        assert_eq!(st.armor_classes_for_spell_effectiveness(), (false, false));

        assert!(st.equip_weapon(make_w(OblivionWeaponKind::Bow)).is_none());
        assert!(st.shield.is_some());
        assert!(!st.shield_is_active_for_combat());
        assert_eq!(st.current_armor_rating(), 0.0);
    }

    #[test]
    fn shield_bash_requires_block_75_and_emits_manifest_clip_and_clang() {
        let mut st = OblivionCombatState {
            weapon: Some(EquippedOblivionWeapon {
                form_id: FormId(0x199),
                kind: OblivionWeaponKind::Blade1H,
                material: OblivionWeaponMaterial::Normal,
                base_damage: 10.0,
                condition: 1.0,
                max_health: 100,
                enchanted: false,
                unbreakable: false,
                poison: None,
            }),
            shield: Some(EquippedOblivionShield {
                form_id: FormId(0x202),
                heavy: true,
                base_ar: 12.0,
                condition: 1.0,
                max_health: 200,
                unbreakable: false,
                enchanted: false,
            }),
            blocking: true,
            ..Default::default()
        };
        st.skills.block = 74;
        assert!(st.try_shield_bash(AnimPerspective::FirstPerson).is_none());

        st.skills.block = 75;
        let Some((clip, sfx)) = st.try_shield_bash(AnimPerspective::FirstPerson) else {
            panic!("Block 75 shield bash should succeed");
        };
        assert_eq!(clip, r"meshes\characters\_1stperson\blockattack.kf");
        assert!(sfx.contains("shieldheavy"));
    }

    #[test]
    fn melee_ghost_resist_poison_and_swish_sfx() {
        let mut st = OblivionCombatState::default();
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x300),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 14.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });

        // Unpoisoned normal weapon is resisted by Ghost.
        let resisted = st.resolve_player_melee(AnimPerspective::FirstPerson, false, Some(PowerDir::Forward), true, true, 1.0);
        assert!(resisted.resisted_ethereal);
        assert_eq!(resisted.health_damage, 0.0);
        assert!(resisted.swish_sfx.contains(r"\swish\"));
        assert_eq!(resisted.consumed_poison, None);

        // GAP-04: Coating normal weapon with poison lets it bypass Resist Normal Weapons on Ghosts!
        assert!(st.coat_weapon_poison(FormId(0x400)).is_ok());
        let hit = st.resolve_player_melee(AnimPerspective::FirstPerson, false, Some(PowerDir::Forward), true, true, 1.0);
        assert!(!hit.resisted_ethereal);
        assert!(hit.health_damage > 0.0);
        assert_eq!(hit.consumed_poison, Some(FormId(0x400)));
        assert!(hit.poison_sfx.is_some());
    }

    #[test]
    fn repair_hammer_enforces_journeyman_expert_and_master_perks() {
        let mut st = OblivionCombatState::default();
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x500),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Enchanted,
            base_damage: 15.0,
            condition: 0.9,
            max_health: 200,
            enchanted: true,
            unbreakable: false,
            poison: None,
        });
        st.skills.armorer = 40;
        assert_eq!(st.repair_equipped_weapon(0.9), Err(RepairError::RequiresJourneymanForEnchanted));

        st.skills.armorer = 75;
        let Ok((res, sfx)) = st.repair_equipped_weapon(0.99) else {
            panic!("Expert Armorer should repair enchanted weapon");
        };
        assert!(res.condition_after > 1.0 && res.condition_after <= 1.25);
        assert_eq!(sfx, r"sound\fx\ui\ui_armorweapon_repair.wav");

        st.skills.armorer = 100;
        if let Some(w) = st.weapon.as_mut() {
            w.condition = 0.5;
        }
        let Ok((mres, _)) = st.repair_equipped_weapon(0.0) else {
            panic!("Master Armorer should succeed with unbreakable hammer");
        };
        assert!(!mres.hammer_broke);
    }

    #[test]
    fn incoming_hit_respects_block_armor_cap_and_ghost_resist() {
        let mut st = OblivionCombatState {
            weapon: Some(EquippedOblivionWeapon {
                form_id: FormId(0x599),
                kind: OblivionWeaponKind::Blade1H,
                material: OblivionWeaponMaterial::Normal,
                base_damage: 10.0,
                condition: 1.0,
                max_health: 100,
                enchanted: false,
                unbreakable: false,
                poison: None,
            }),
            shield: Some(EquippedOblivionShield {
                form_id: FormId(0x600),
                heavy: true,
                base_ar: 50.0,
                condition: 1.0,
                max_health: 200,
                unbreakable: false,
                enchanted: false,
            }),
            armor: vec![ArmorPiece {
                base_ar: 60.0,
                heavy: true,
                condition: 1.0,
                max_health: 300,
                unbreakable: false,
            }],
            blocking: true,
            target_resist_normal: true,
            ..Default::default()
        };
        st.skills.block = 100;
        st.skills.heavy_armor = 100;

        let blocked_normal = st.resolve_incoming_hit(100.0, 20, false, OblivionWeaponMaterial::Normal, OblivionWeaponKind::Blade1H, 0.1, 0.9);
        assert!(blocked_normal.resisted_normal);
        assert_eq!(blocked_normal.final_damage, 0.0);

        let blocked_silver = st.resolve_incoming_hit(100.0, 20, false, OblivionWeaponMaterial::Silver, OblivionWeaponKind::Blade1H, 0.1, 0.9);
        assert!(blocked_silver.blocked);
        assert!(blocked_silver.shield_spark);
        // 100 -> blocked 75% => 25 -> 85% armor cap => 3.75.
        assert!((blocked_silver.final_damage - 3.75).abs() < 1e-4);
    }

    #[test]
    fn over_encumbrance_and_fatigue_collapse_block_movement() {
        let mut st = OblivionCombatState {
            strength: 40,
            carry_weight: 201.0,
            fatigue: 50.0,
            ..Default::default()
        };
        st.over_encumbered = is_over_encumbered(st.carry_weight, f32::from(st.strength));
        assert!(st.movement_blocked());

        st.carry_weight = 100.0;
        st.over_encumbered = is_over_encumbered(st.carry_weight, f32::from(st.strength));
        assert!(!st.movement_blocked());

        assert!(st.fatigue_collapse.step(0.0, 0.016));
        assert!(st.movement_blocked());
    }

    #[test]
    fn shield_bash_fires_once_per_trigger_press() {
        let mut app = App::new();
        app.init_resource::<Time>();
        app.add_message::<OblivionArrowSpawnRequest>();
        app.add_message::<OblivionCombatSfxRequest>();
        app.add_message::<OblivionShieldSparkRequest>();
        app.add_message::<OblivionAnimRequest>();
        app.add_message::<ActorHit>();
        app.add_message::<OblivionStaffCastRequest>();
        app.add_message::<OblivionBoundExpireRequest>();
        app.add_message::<OblivionEfshVisualRequest>();
        app.add_message::<OblivionMagicSfxRequest>();
        app.init_resource::<OblivionActiveArrows>();

        let mut st = OblivionCombatState {
            weapon: Some(EquippedOblivionWeapon {
                form_id: FormId(0x699),
                kind: OblivionWeaponKind::Blade1H,
                material: OblivionWeaponMaterial::Normal,
                base_damage: 10.0,
                condition: 1.0,
                max_health: 100,
                enchanted: false,
                unbreakable: false,
                poison: None,
            }),
            shield: Some(EquippedOblivionShield {
                form_id: FormId(0x700),
                heavy: true,
                base_ar: 12.0,
                condition: 1.0,
                max_health: 200,
                unbreakable: false,
                enchanted: false,
            }),
            was_weapon_out: true,
            ..Default::default()
        };
        st.skills.block = 75;
        app.insert_resource(st);
        app.insert_resource(Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 120.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        app.insert_resource(PlayerControl {
            weapon_out: true,
            aiming: true,
            trigger: true,
            ..Default::default()
        });
        app.add_systems(Update, step_oblivion_player_combat);

        // Hold Block + Attack across 3 consecutive frames: only 1 bash must emit.
        let mut cursor = app.world().resource::<Messages<OblivionShieldSparkRequest>>().get_cursor();
        let mut held_sparks = 0usize;
        for _ in 0..3 {
            app.update();
            let sparks = app.world().resource::<Messages<OblivionShieldSparkRequest>>();
            held_sparks += cursor.read(sparks).count();
        }
        assert_eq!(held_sparks, 1, "holding Block+Attack must emit exactly 1 shield bash");

        // Releasing and pressing again fires a second bash.
        if let Some(mut ctrl) = app.world_mut().get_resource_mut::<PlayerControl>() {
            ctrl.trigger = false;
        }
        app.update();
        if let Some(mut ctrl) = app.world_mut().get_resource_mut::<PlayerControl>() {
            ctrl.trigger = true;
        }
        app.update();
        let sparks = app.world().resource::<Messages<OblivionShieldSparkRequest>>();
        let spark_count_after = cursor.read(sparks).count();
        assert_eq!(spark_count_after, 1, "new press must emit a second shield bash");
    }

    #[test]
    fn whiffed_melee_swing_preserves_durability_and_poison() {
        let mut st = OblivionCombatState::default();
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x710),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 14.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });
        assert!(st.coat_weapon_poison(FormId(0x711)).is_ok());
        let fatigue_before = st.fatigue;

        let swing = st.start_player_melee(AnimPerspective::FirstPerson, false, Some(PowerDir::Forward));
        assert!(swing.swish_sfx.contains(r"\swish\"));
        assert!(st.fatigue < fatigue_before);
        let Some(w) = st.weapon.as_ref() else {
            panic!("weapon should remain equipped");
        };
        assert_eq!(w.condition, 1.0, "empty-air swing must not degrade weapon durability");
        assert!(w.poison.is_some(), "empty-air swing must not consume 1-charge poison");
    }

    #[test]
    fn enchanted_normal_weapon_bypasses_ghost_immunity() {
        let mut st = OblivionCombatState::default();
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x720),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 14.0,
            condition: 1.0,
            max_health: 100,
            enchanted: true,
            unbreakable: false,
            poison: None,
        });
        let hit = st.confirm_melee_hit(AnimPerspective::FirstPerson, false, None, true, true, 1.0);
        assert!(!hit.resisted_ethereal, "enchanted Normal-material weapon must bypass ghost immunity");
        assert!(hit.health_damage > 0.0);
    }
}


// [documented: UESP Oblivion Weapons, Silver Longsword 0002521F]
// [design] Use the same immunity predicate as the swing resolver, so the
// pilot need not wait through a zero-damage attack cycle. Only supply gear
// in god mode; otherwise the sword must already be carried.
const SILVER_LONGSWORD: FormId = FormId(0x2521f);

pub(crate) fn equip_silver(world: &mut fnv_sim::World<'_>, supply: bool) -> bool {
    let player = FormId::PLAYER_REF;
    let sword = SILVER_LONGSWORD;
    if world.forms.sig(sword) != Some(*b"WEAP") {
        return false;
    }
    if world
        .equipment(player)
        .is_some_and(|items| items.contains(&sword))
    {
        return true;
    }
    if world.item_count(player, sword).unwrap_or_default() == 0
        && (!supply || world.add_item(player, sword, 1).is_err())
    {
        return false;
    }
    let equipped = world.equip(player, sword).is_ok();
    if equipped {
        bevy::log::info!("pilot: equipped silver longsword against normal weapon resistance");
    }
    equipped
}

pub fn pilot_attack_reach(
    sim: &mut SimState,
    script: &ScriptState,
    target: FormId,
    supply: bool,
    no_damage: bool,
) -> f32 {
    // The ordinary pilot damage window also catches localized creature names.
    if no_damage || is_target_ethereal(Some(sim), Some(script), target) {
        equip_silver(&mut sim.world, supply);
    }
    pilot_melee_reach(&mut sim.world, supply)
}

// Pilot firearms are Fallout forms. TES4 god-mode runs use a real stock
// longsword, closing to a distance inside the 3D swing test even at eye height.
pub fn pilot_melee_reach(world: &mut fnv_sim::World<'_>, supply: bool) -> f32 {
    if supply
        && !world
            .equipment(FormId::PLAYER_REF)
            .is_some_and(|items| items.contains(&SILVER_LONGSWORD))
    {
        if let Some(sword) = world.forms.by_edid("WeapIronLongsword") {
            let player = FormId::PLAYER_REF;
            if !world.equipment(player).is_some_and(|e| e.contains(&sword)) {
                if world.item_count(player,sword).unwrap_or_default() == 0 {
                    let _ = world.add_item(player,sword,1);
                }
                let _ = world.equip(player,sword);
            }
        }
    }
    // 3D eye-to-center distance at dz=48u is hypot(96, 48) = 107.3 <= 110.0 live reach.
    96.0
}

pub fn pilot_actor_center(world: &fnv_sim::World<'_>, target: FormId) -> Option<[f32;3]> {
    if !nvf_assets::data::oblivion_game() { return None; }
    let feet = world.peek(target).map(|r| r.pos).or_else(||world.placed.get(target).map(|r|r.pos))?;
    Some([feet[0],feet[1],feet[2]+64.0])
}
