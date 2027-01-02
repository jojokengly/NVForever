// SPDX-License-Identifier: MIT OR Apache-2.0
//! Generic host contract and thread-safe owner-scoped bridge for
//! `nvforever:api/soft-body@0.4.0` (gated by `visual.soft-body`).

use crate::modifiers::OwnerScope;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SoftBodyDebugMode {
    #[default]
    Off,
    ShapesAndWeights,
    ShapesOnly,
}

impl SoftBodyDebugMode {
    pub fn from_flags(show_shapes: bool, show_weights: bool) -> Self {
        match (show_shapes, show_weights) {
            (false, _) => Self::Off,
            (true, true) => Self::ShapesAndWeights,
            (true, false) => Self::ShapesOnly,
        }
    }

    pub fn flags(self) -> (bool, bool) {
        match self {
            Self::Off => (false, false),
            Self::ShapesAndWeights => (true, true),
            Self::ShapesOnly => (true, false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrimaryChannelSpec {
    pub enabled: bool,
    pub frequency: f32,
    pub damping: f32,
    pub side_damping: f32,
    pub motion: f32,
    pub gravity: f32,
    pub max_angle: f32,
    pub swirl: f32,
    pub swirl_damping: f32,
    pub turn: f32,
    pub bounce: f32,
    pub bounce_frequency: f32,
    pub bounce_damping: f32,
    pub bounce_limit: f32,
    pub bounce_floor: f32,
    pub sag: f32,
    pub front: f32,
    pub front_lag: f32,
    pub squish: f32,
    pub spread: f32,
    pub volume: f32,
    pub accel_clamp: f32,
    pub lock_scale: bool,
}

impl Default for PrimaryChannelSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            frequency: 0.0,
            damping: 0.0,
            side_damping: 0.0,
            motion: 0.0,
            gravity: 0.0,
            max_angle: 0.0,
            swirl: 0.0,
            swirl_damping: 0.85,
            turn: 1.0,
            bounce: 0.0,
            bounce_frequency: 0.0,
            bounce_damping: 0.0,
            bounce_limit: 0.0,
            bounce_floor: 0.0,
            sag: 0.0,
            front: 0.0,
            front_lag: 0.0,
            squish: 0.0,
            spread: 0.0,
            volume: 0.0,
            accel_clamp: 0.0,
            lock_scale: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SecondaryChannelSpec {
    pub enabled: bool,
    pub frequency: f32,
    pub damping: f32,
    pub motion: f32,
    pub swirl: f32,
    pub max_shift: f32,
    pub gravity: f32,
    pub twist: f32,
    pub weight: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContactSpec {
    pub body_contact: bool,
    pub world_contact: bool,
    pub inter_part_contact: bool,
    pub arm_size: f32,
    pub weapon_size: f32,
    pub arm_give: f32,
    pub arm_lift: f32,
    pub arm_force: f32,
    pub max_push: f32,
    pub max_squash: f32,
    pub max_dent_alive: f32,
    pub max_dent_fallen: f32,
    pub corpse_collision: bool,
    pub recoil: f32,
}

impl Default for ContactSpec {
    fn default() -> Self {
        Self {
            body_contact: true,
            world_contact: true,
            inter_part_contact: true,
            arm_size: 0.0,
            weapon_size: 0.0,
            arm_give: 0.0,
            arm_lift: 1.0,
            arm_force: 0.0,
            max_push: 0.0,
            max_squash: 0.0,
            max_dent_alive: 0.0,
            max_dent_fallen: 0.0,
            corpse_collision: false,
            recoil: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BodyFitSpec {
    pub fit_to_body: f32,
    pub size: f32,
    pub forward: f32,
    pub down: f32,
    pub inward: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BudgetSpec {
    pub max_distance: f32,
    pub max_female_primary: u32,
    pub max_female_secondary: u32,
    pub max_male_primary: u32,
    pub max_male_secondary: u32,
    pub max_fallen_female_primary: u32,
    pub max_fallen_female_secondary: u32,
    pub max_fallen_male_primary: u32,
    pub max_fallen_male_secondary: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelBoneSpec {
    pub left_bones: Vec<String>,
    pub right_bones: Vec<String>,
    pub parent_bone: String,
    pub fallback_substrings: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoftBodyProfile {
    pub primary_bones: Option<ChannelBoneSpec>,
    pub secondary_bones: Option<ChannelBoneSpec>,
    pub enabled: bool,
    pub player: bool,
    pub npcs: bool,
    pub corpse_motion: bool,
    pub allow_partial_skin: bool,
    pub skip_rigid_armor_auto_chest: bool,
    pub female_primary: PrimaryChannelSpec,
    pub female_secondary: SecondaryChannelSpec,
    pub male_primary: SecondaryChannelSpec,
    pub male_secondary: SecondaryChannelSpec,
    pub male_uses_primary_solver: bool,
    pub contacts: ContactSpec,
    pub fit: BodyFitSpec,
    pub budget: BudgetSpec,
    pub show_shapes: bool,
    pub show_weights: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoftBodyStats {
    pub active_rigs: u32,
    pub simulated_actors: u32,
    pub missing_skeleton_actors: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoftBodySnapshot {
    pub revision: u64,
    pub active_profile: Option<SoftBodyProfile>,
    pub enabled: bool,
    pub debug_mode: SoftBodyDebugMode,
    pub owner: Option<OwnerScope>,
    pub stats: SoftBodyStats,
}

fn check_finite(value: f32, label: &str) -> Result<(), String> {
    if !value.is_finite() {
        return Err(format!("{label} must be finite"));
    }
    Ok(())
}

fn validate_primary(spec: &PrimaryChannelSpec, prefix: &str) -> Result<(), String> {
    for (v, name) in [
        (spec.frequency, "frequency"),
        (spec.damping, "damping"),
        (spec.side_damping, "side_damping"),
        (spec.motion, "motion"),
        (spec.gravity, "gravity"),
        (spec.max_angle, "max_angle"),
        (spec.swirl, "swirl"),
        (spec.swirl_damping, "swirl_damping"),
        (spec.turn, "turn"),
        (spec.bounce, "bounce"),
        (spec.bounce_frequency, "bounce_frequency"),
        (spec.bounce_damping, "bounce_damping"),
        (spec.bounce_limit, "bounce_limit"),
        (spec.bounce_floor, "bounce_floor"),
        (spec.sag, "sag"),
        (spec.front, "front"),
        (spec.front_lag, "front_lag"),
        (spec.squish, "squish"),
        (spec.spread, "spread"),
        (spec.volume, "volume"),
        (spec.accel_clamp, "accel_clamp"),
    ] {
        check_finite(v, &format!("{prefix}.{name}"))?;
    }
    Ok(())
}

fn validate_secondary(spec: &SecondaryChannelSpec, prefix: &str) -> Result<(), String> {
    for (v, name) in [
        (spec.frequency, "frequency"),
        (spec.damping, "damping"),
        (spec.motion, "motion"),
        (spec.swirl, "swirl"),
        (spec.max_shift, "max_shift"),
        (spec.gravity, "gravity"),
        (spec.twist, "twist"),
        (spec.weight, "weight"),
    ] {
        check_finite(v, &format!("{prefix}.{name}"))?;
    }
    Ok(())
}

/// Reject non-finite floating-point parameters in a [`SoftBodyProfile`].
pub fn validate_soft_body_profile(profile: &SoftBodyProfile) -> Result<(), String> {
    for spec in [&profile.primary_bones, &profile.secondary_bones].into_iter().flatten() {
        let lists = [&spec.left_bones, &spec.right_bones, &spec.fallback_substrings];
        if spec.left_bones.is_empty() || spec.right_bones.is_empty()
            || lists.iter().any(|list| list.len() > 16)
        {
            return Err("expected 1..=16 names per side and at most 16 fallback strings".into());
        }
        for name in lists.into_iter().flatten().chain([&spec.parent_bone]) {
            if name.is_empty() || name.trim() != name || name.len() > 64 || name.contains(char::is_control) {
                return Err("expected a trimmed bone string of 1..=64 bytes without controls".into());
            }
        }
    }
    validate_primary(&profile.female_primary, "female_primary")?;
    validate_secondary(&profile.female_secondary, "female_secondary")?;
    validate_secondary(&profile.male_primary, "male_primary")?;
    validate_secondary(&profile.male_secondary, "male_secondary")?;
    for (v, name) in [
        (profile.contacts.arm_size, "contacts.arm_size"),
        (profile.contacts.weapon_size, "contacts.weapon_size"),
        (profile.contacts.arm_give, "contacts.arm_give"),
        (profile.contacts.arm_lift, "contacts.arm_lift"),
        (profile.contacts.arm_force, "contacts.arm_force"),
        (profile.contacts.max_push, "contacts.max_push"),
        (profile.contacts.max_squash, "contacts.max_squash"),
        (profile.contacts.max_dent_alive, "contacts.max_dent_alive"),
        (profile.contacts.max_dent_fallen, "contacts.max_dent_fallen"),
        (profile.contacts.recoil, "contacts.recoil"),
        (profile.fit.fit_to_body, "fit.fit_to_body"),
        (profile.fit.size, "fit.size"),
        (profile.fit.forward, "fit.forward"),
        (profile.fit.down, "fit.down"),
        (profile.fit.inward, "fit.inward"),
        (profile.budget.max_distance, "budget.max_distance"),
    ] {
        check_finite(v, name)?;
    }
    Ok(())
}

/// Host capability backing `nvforever:api/soft-body@0.4.0`.
pub trait SoftBodyHost: Send + Sync {
    fn configure(&self, owner: &OwnerScope, profile: SoftBodyProfile) -> Result<(), String>;
    fn clear(&self, owner: &OwnerScope) -> Result<(), String>;
    fn set_enabled(&self, owner: &OwnerScope, enabled: bool) -> Result<(), String>;
    fn set_debug_mode(&self, owner: &OwnerScope, mode: SoftBodyDebugMode) -> Result<(), String>;
    fn stats(&self) -> SoftBodyStats;
    fn retire_owner(&self, owner: &OwnerScope);
}

#[derive(Clone, Debug, Default)]
struct OwnerSoftBodyState {
    profile: Option<SoftBodyProfile>,
    enabled: Option<bool>,
    debug_mode: Option<SoftBodyDebugMode>,
}

#[derive(Default)]
struct BridgeState {
    owners: BTreeMap<OwnerScope, OwnerSoftBodyState>,
    revision: u64,
    stats: SoftBodyStats,
}

impl BridgeState {
    fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    fn snapshot(&self) -> SoftBodySnapshot {
        let winner = self
            .owners
            .iter()
            .rev()
            .find_map(|(owner, st)| st.profile.clone().map(|profile| (owner.clone(), profile)));
        let enabled_override = self.owners.values().rev().find_map(|st| st.enabled);
        let debug_override = self.owners.values().rev().find_map(|st| st.debug_mode);

        let (owner, active_profile, enabled, debug_mode) = match winner {
            Some((owner, mut profile)) => {
                let enabled = enabled_override.unwrap_or(profile.enabled);
                let debug_mode = debug_override.unwrap_or_else(|| {
                    SoftBodyDebugMode::from_flags(profile.show_shapes, profile.show_weights)
                });
                let (show_shapes, show_weights) = debug_mode.flags();
                profile.enabled = enabled;
                profile.show_shapes = show_shapes;
                profile.show_weights = show_weights;
                (Some(owner), Some(profile), enabled, debug_mode)
            }
            None => (
                None,
                None,
                enabled_override.unwrap_or(false),
                debug_override.unwrap_or(SoftBodyDebugMode::Off),
            ),
        };

        SoftBodySnapshot {
            revision: self.revision,
            active_profile,
            enabled,
            debug_mode,
            owner,
            stats: self.stats,
        }
    }
}

#[derive(Default)]
struct BridgeInner {
    state: RwLock<BridgeState>,
    revision: AtomicU64,
}

/// Deterministic, thread-safe in-memory bridge shared between the CodeMod host
/// and the engine's soft-body solver.
#[derive(Clone, Default)]
pub struct SharedSoftBodyBridge(Arc<BridgeInner>);

impl SharedSoftBodyBridge {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lock-free monotonic revision counter incremented on every profile, enabled,
    /// debug-mode, clear, or retirement mutation.
    pub fn revision(&self) -> u64 {
        self.0.revision.load(Ordering::Acquire)
    }

    fn bump_revision(&self, state: &mut BridgeState) {
        state.bump();
        self.0.revision.store(state.revision, Ordering::Release);
    }

    pub fn snapshot(&self) -> SoftBodySnapshot {
        self.0
            .state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot()
    }

    pub fn publish_stats(&self, stats: SoftBodyStats) {
        let mut state = self.0.state.write().unwrap_or_else(PoisonError::into_inner);
        state.stats = stats;
    }

    pub fn clear_all(&self) {
        let mut state = self.0.state.write().unwrap_or_else(PoisonError::into_inner);
        if !state.owners.is_empty() || state.stats != SoftBodyStats::default() {
            state.owners.clear();
            state.stats = SoftBodyStats::default();
            self.bump_revision(&mut state);
        }
    }
}

impl SoftBodyHost for SharedSoftBodyBridge {
    fn configure(&self, owner: &OwnerScope, profile: SoftBodyProfile) -> Result<(), String> {
        validate_soft_body_profile(&profile)?;
        let mut state = self.0.state.write().unwrap_or_else(PoisonError::into_inner);
        let debug_mode = SoftBodyDebugMode::from_flags(profile.show_shapes, profile.show_weights);
        let entry = state.owners.entry(owner.clone()).or_default();
        entry.enabled = Some(profile.enabled);
        entry.profile = Some(profile);
        entry.debug_mode = Some(debug_mode);
        self.bump_revision(&mut state);
        Ok(())
    }

    fn clear(&self, owner: &OwnerScope) -> Result<(), String> {
        let mut state = self.0.state.write().unwrap_or_else(PoisonError::into_inner);
        if state.owners.remove(owner).is_some() {
            self.bump_revision(&mut state);
        }
        Ok(())
    }

    fn set_enabled(&self, owner: &OwnerScope, enabled: bool) -> Result<(), String> {
        let mut state = self.0.state.write().unwrap_or_else(PoisonError::into_inner);
        let entry = state.owners.entry(owner.clone()).or_default();
        entry.enabled = Some(enabled);
        if let Some(profile) = entry.profile.as_mut() {
            profile.enabled = enabled;
        }
        self.bump_revision(&mut state);
        Ok(())
    }

    fn set_debug_mode(&self, owner: &OwnerScope, mode: SoftBodyDebugMode) -> Result<(), String> {
        let mut state = self.0.state.write().unwrap_or_else(PoisonError::into_inner);
        let entry = state.owners.entry(owner.clone()).or_default();
        entry.debug_mode = Some(mode);
        let (show_shapes, show_weights) = mode.flags();
        if let Some(profile) = entry.profile.as_mut() {
            profile.show_shapes = show_shapes;
            profile.show_weights = show_weights;
        }
        self.bump_revision(&mut state);
        Ok(())
    }

    fn stats(&self) -> SoftBodyStats {
        self.0
            .state
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .stats
    }

    fn retire_owner(&self, owner: &OwnerScope) {
        let mut state = self.0.state.write().unwrap_or_else(PoisonError::into_inner);
        if state.owners.remove(owner).is_some() {
            self.bump_revision(&mut state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modifiers::{InstanceGeneration, SessionEpoch, TierKind};

    fn owner(id: &str) -> OwnerScope {
        OwnerScope::new(SessionEpoch::FIRST, id, InstanceGeneration(1), TierKind::Gameplay)
    }

    fn sample_profile(enabled: bool, freq: f32) -> SoftBodyProfile {
        SoftBodyProfile {
            enabled,
            player: true,
            npcs: true,
            female_primary: PrimaryChannelSpec {
                enabled: true,
                frequency: freq,
                ..PrimaryChannelSpec::default()
            },
            ..SoftBodyProfile::default()
        }
    }

    #[test]
    fn bone_specs_are_bounded_and_rejected_before_publication() {
        let mut profile = sample_profile(true, 1.0);
        let mut spec = ChannelBoneSpec {
            left_bones: vec!["Panel.L".into()],
            right_bones: vec!["Panel.R".into()],
            parent_bone: "Frame".into(),
            fallback_substrings: vec!["x".repeat(64); 16],
        };
        profile.primary_bones = Some(spec.clone());
        assert!(validate_soft_body_profile(&profile).is_ok());
        spec.fallback_substrings.push("extra".into());
        profile.secondary_bones = Some(spec.clone());
        assert!(validate_soft_body_profile(&profile).is_err());
        spec.fallback_substrings.clear();
        for name in [String::new(), " edge".into(), "é".repeat(33)] {
            spec.parent_bone = name;
            profile.secondary_bones = Some(spec.clone());
            assert!(validate_soft_body_profile(&profile).is_err());
        }
    }

    #[test]
    fn configure_rejects_non_finite_values() {
        let bridge = SharedSoftBodyBridge::new();
        let a = owner("alpha");
        let mut bad = sample_profile(true, f32::NAN);
        assert!(bridge.configure(&a, bad).is_err());
        bad = sample_profile(true, 1.0);
        bad.budget.max_distance = f32::INFINITY;
        assert!(bridge.configure(&a, bad).is_err());
        bad = sample_profile(true, 1.0);
        bad.female_primary.turn = f32::NAN;
        assert!(bridge.configure(&a, bad).is_err());
        bad = sample_profile(true, 1.0);
        bad.female_primary.swirl_damping = f32::INFINITY;
        assert!(bridge.configure(&a, bad).is_err());
        bad = sample_profile(true, 1.0);
        bad.female_primary.bounce_frequency = f32::NEG_INFINITY;
        assert!(bridge.configure(&a, bad).is_err());
        bad = sample_profile(true, 1.0);
        bad.contacts.arm_lift = f32::NAN;
        assert!(bridge.configure(&a, bad).is_err());
        assert_eq!(bridge.snapshot().revision, 0);
        assert!(bridge.snapshot().active_profile.is_none());
    }

    #[test]
    fn independent_contacts_expert_fields_and_channel_budgets_round_trip() {
        let bridge = SharedSoftBodyBridge::new();
        let a = owner("alpha");
        let mut profile = sample_profile(true, 3.0);
        profile.female_primary.turn = 0.65;
        profile.female_primary.swirl_damping = 0.72;
        profile.female_primary.bounce_frequency = 4.2;
        profile.contacts.body_contact = true;
        profile.contacts.world_contact = false;
        profile.contacts.inter_part_contact = true;
        profile.contacts.arm_lift = 1.35;
        profile.budget = BudgetSpec {
            max_distance: 2500.0,
            max_female_primary: 12,
            max_female_secondary: 9,
            max_male_primary: 6,
            max_male_secondary: 4,
            max_fallen_female_primary: 5,
            max_fallen_female_secondary: 3,
            max_fallen_male_primary: 2,
            max_fallen_male_secondary: 1,
        };
        bridge.configure(&a, profile).unwrap();
        let round_trip = bridge.snapshot().active_profile.unwrap();
        assert_eq!(round_trip.female_primary.turn, 0.65);
        assert_eq!(round_trip.female_primary.swirl_damping, 0.72);
        assert_eq!(round_trip.female_primary.bounce_frequency, 4.2);
        assert!(round_trip.contacts.body_contact);
        assert!(!round_trip.contacts.world_contact);
        assert!(round_trip.contacts.inter_part_contact);
        assert_eq!(round_trip.contacts.arm_lift, 1.35);
        assert_eq!(round_trip.budget.max_female_primary, 12);
        assert_eq!(round_trip.budget.max_female_secondary, 9);
        assert_eq!(round_trip.budget.max_male_primary, 6);
        assert_eq!(round_trip.budget.max_male_secondary, 4);
        assert_eq!(round_trip.budget.max_fallen_female_primary, 5);
        assert_eq!(round_trip.budget.max_fallen_female_secondary, 3);
        assert_eq!(round_trip.budget.max_fallen_male_primary, 2);
        assert_eq!(round_trip.budget.max_fallen_male_secondary, 1);
    }

    #[test]
    fn owner_precedence_clear_retire_and_overrides() {
        let bridge = SharedSoftBodyBridge::new();
        let a = owner("alpha");
        let b = owner("beta");
        assert_eq!(bridge.revision(), 0);

        bridge.configure(&a, sample_profile(true, 2.5)).unwrap();
        let s1 = bridge.snapshot();
        assert_eq!(s1.revision, 1);
        assert_eq!(bridge.revision(), s1.revision);
        assert_eq!(s1.owner.as_ref(), Some(&a));
        assert!(s1.enabled);
        assert_eq!(s1.active_profile.unwrap().female_primary.frequency, 2.5);

        // Lexicographically higher owner wins deterministically.
        bridge.configure(&b, sample_profile(false, 4.0)).unwrap();
        let s2 = bridge.snapshot();
        assert_eq!(s2.revision, 2);
        assert_eq!(s2.owner.as_ref(), Some(&b));
        assert!(!s2.enabled);
        assert_eq!(s2.active_profile.unwrap().female_primary.frequency, 4.0);

        bridge.set_enabled(&b, true).unwrap();
        bridge
            .set_debug_mode(&b, SoftBodyDebugMode::ShapesAndWeights)
            .unwrap();
        let s3 = bridge.snapshot();
        assert!(s3.enabled);
        assert_eq!(s3.debug_mode, SoftBodyDebugMode::ShapesAndWeights);
        let p3 = s3.active_profile.unwrap();
        assert!(p3.enabled && p3.show_shapes && p3.show_weights);

        // Retiring beta falls back cleanly to alpha.
        bridge.retire_owner(&b);
        let s4 = bridge.snapshot();
        assert_eq!(s4.owner.as_ref(), Some(&a));
        assert_eq!(s4.active_profile.unwrap().female_primary.frequency, 2.5);
        assert_eq!(s4.debug_mode, SoftBodyDebugMode::Off);

        bridge
            .publish_stats(SoftBodyStats {
                active_rigs: 3,
                simulated_actors: 2,
                missing_skeleton_actors: 1,
            });
        assert_eq!(bridge.stats().active_rigs, 3);

        bridge.clear(&a).unwrap();
        assert_eq!(bridge.revision(), bridge.snapshot().revision);
        assert!(bridge.snapshot().active_profile.is_none());
        bridge.clear_all();
        assert_eq!(bridge.revision(), bridge.snapshot().revision);
        assert_eq!(bridge.stats(), SoftBodyStats::default());
    }
}
