// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bevy resource & `FoliageHost` bridge for Code Mods API 0.4 (`world.foliage`).
//!
//! Stores ESM foliage catalog records, globally prioritized replacement rules
//! (trees, distant tree LOD billboards, grass, and flora), owner-scoped per-setting
//! live tuning, batched dirty invalidation state, and live climate/weather state.
//! Atomic fast-path flags keep vanilla overhead at zero when no foliage mod is active.

use bevy::prelude::Resource;
use fnv_codemod::foliage::{
    FloraReplacementSpec, FoliageClimateState, FoliageCommand, FoliageHost, FoliageKind,
    FoliageRecordInfo, FoliageTarget, FoliageTuningPatch, FoliageTuningSpec, GrassReplacementSpec,
    ImpostorSettingsSpec, ShaderEffectSpec, TreeLodReplacementSpec, TreeReplacementSpec,
};
use fnv_codemod::modifiers::OwnerScope;
use fnv_codemod::owned_handles::HandleToken;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, RwLock};

#[derive(Clone, Debug)]
struct RuleEntry<T> {
    owner: OwnerScope,
    target: FoliageTarget,
    spec: T,
    write_order: u64,
}

#[derive(Clone, Debug)]
pub struct ResolvedTreeOverride {
    pub mod_id: String,
    pub spec: TreeReplacementSpec,
}

#[derive(Clone, Debug)]
pub struct ResolvedTreeLodOverride {
    pub mod_id: String,
    pub billboard_texture: String,
    pub billboard_size: Option<(f32, f32)>,
    pub impostor: Option<ImpostorSettingsSpec>,
    pub shader: Option<ShaderEffectSpec>,
    pub alpha_cutoff: f32,
}

#[derive(Clone, Debug)]
pub struct ResolvedGrassOverride {
    pub mod_id: String,
    pub spec: GrassReplacementSpec,
}

#[derive(Clone, Debug)]
pub struct ResolvedFloraOverride {
    pub mod_id: String,
    pub spec: FloraReplacementSpec,
}

/// Category bitmask describing which foliage caches/cells need invalidation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FoliageDirtyMask(pub u8);

impl FoliageDirtyMask {
    pub const NONE: Self = Self(0);
    pub const TREES: Self = Self(1 << 0);
    pub const TREE_LOD: Self = Self(1 << 1);
    pub const GRASS: Self = Self(1 << 2);
    pub const FLORA: Self = Self(1 << 3);

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Coalesced set of foliage rule mutations accumulated since the last engine tick.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoliageDirtyBatch {
    pub mask: FoliageDirtyMask,
    pub tree_targets: Vec<FoliageTarget>,
    pub grass_targets: Vec<FoliageTarget>,
    pub flora_targets: Vec<FoliageTarget>,
}

impl FoliageDirtyBatch {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.mask.is_empty()
    }

    fn mark(&mut self, bits: FoliageDirtyMask) {
        self.mask = self.mask.union(bits);
    }

    fn push_tree_target(&mut self, target: FoliageTarget) {
        if !self.tree_targets.contains(&target) {
            self.tree_targets.push(target);
        }
    }

    fn push_grass_target(&mut self, target: FoliageTarget) {
        if !self.grass_targets.contains(&target) {
            self.grass_targets.push(target);
        }
    }

    fn push_flora_target(&mut self, target: FoliageTarget) {
        if !self.flora_targets.contains(&target) {
            self.flora_targets.push(target);
        }
    }
}

/// Single unified rule precedence key used across all `world.foliage` rule tables:
/// 1. Explicit `priority` (higher wins),
/// 2. Target specificity (`FormId(4) > EditorId(3) > EditorIdPrefix(2) > ModelPathContains(1) > All(0)`),
/// 3. Monotonic `write_order` (more recently registered rule wins ties).
#[inline]
pub fn rule_precedence_key(
    target: &FoliageTarget,
    priority: i32,
    write_order: u64,
) -> (i32, u8, u64) {
    (priority, target.specificity(), write_order)
}

/// Owner-scoped per-setting global tuning claims.
///
/// Each setting tracks its own map of `OwnerScope -> (write_order, value)` so two
/// mods setting different parameters never overwrite each other, and when any mod
/// releases a setting (`None`), calls `clear-replacements`, or unloads/reloads,
/// each setting deterministically falls back to the most recent remaining owner or
/// the neutral engine default.
#[derive(Default)]
struct TuningOwners {
    wind_strength_mult: BTreeMap<OwnerScope, (u64, f32)>,
    wind_speed_mult: BTreeMap<OwnerScope, (u64, f32)>,
    gust_mult: BTreeMap<OwnerScope, (u64, f32)>,
    lod_distance_mult: BTreeMap<OwnerScope, (u64, f32)>,
    grass_height_mult: BTreeMap<OwnerScope, (u64, f32)>,
    wetness_override: BTreeMap<OwnerScope, (u64, f32)>,
    shader_override: BTreeMap<OwnerScope, (u64, ShaderEffectSpec)>,
}

impl TuningOwners {
    fn apply_patch(&mut self, owner: &OwnerScope, order: u64, patch: FoliageTuningPatch) {
        fn set_or_clear<T>(
            map: &mut BTreeMap<OwnerScope, (u64, T)>,
            owner: &OwnerScope,
            order: u64,
            val: Option<T>,
        ) {
            match val {
                Some(v) => {
                    map.insert(owner.clone(), (order, v));
                }
                None => {
                    map.remove(owner);
                }
            }
        }
        set_or_clear(
            &mut self.wind_strength_mult,
            owner,
            order,
            patch.wind_strength_mult,
        );
        set_or_clear(&mut self.wind_speed_mult, owner, order, patch.wind_speed_mult);
        set_or_clear(&mut self.gust_mult, owner, order, patch.gust_mult);
        set_or_clear(
            &mut self.lod_distance_mult,
            owner,
            order,
            patch.lod_distance_mult,
        );
        set_or_clear(
            &mut self.grass_height_mult,
            owner,
            order,
            patch.grass_height_mult,
        );
        set_or_clear(
            &mut self.wetness_override,
            owner,
            order,
            patch.wetness_override,
        );
        set_or_clear(&mut self.shader_override, owner, order, patch.shader_override);
    }

    fn remove_owner(&mut self, owner: &OwnerScope) -> bool {
        let mut removed = false;
        removed |= self.wind_strength_mult.remove(owner).is_some();
        removed |= self.wind_speed_mult.remove(owner).is_some();
        removed |= self.gust_mult.remove(owner).is_some();
        removed |= self.lod_distance_mult.remove(owner).is_some();
        removed |= self.grass_height_mult.remove(owner).is_some();
        removed |= self.wetness_override.remove(owner).is_some();
        removed |= self.shader_override.remove(owner).is_some();
        removed
    }

    fn resolve(&self) -> FoliageTuningSpec {
        fn latest<T: Copy>(map: &BTreeMap<OwnerScope, (u64, T)>) -> Option<T> {
            map.values().max_by_key(|(order, _)| *order).map(|(_, v)| *v)
        }
        let defaults = FoliageTuningSpec::default();
        FoliageTuningSpec {
            wind_strength_mult: latest(&self.wind_strength_mult)
                .unwrap_or(defaults.wind_strength_mult),
            wind_speed_mult: latest(&self.wind_speed_mult).unwrap_or(defaults.wind_speed_mult),
            gust_mult: latest(&self.gust_mult).unwrap_or(defaults.gust_mult),
            lod_distance_mult: latest(&self.lod_distance_mult)
                .unwrap_or(defaults.lod_distance_mult),
            grass_height_mult: latest(&self.grass_height_mult)
                .unwrap_or(defaults.grass_height_mult),
            wetness_override: latest(&self.wetness_override).unwrap_or(defaults.wetness_override),
            shader_override: latest(&self.shader_override),
        }
    }
}

#[derive(Default)]
struct FoliageBridgeState {
    trees_catalog: Vec<FoliageRecordInfo>,
    grass_catalog: Vec<FoliageRecordInfo>,
    flora_catalog: Vec<FoliageRecordInfo>,
    tree_rules: BTreeMap<HandleToken, RuleEntry<TreeReplacementSpec>>,
    tree_lod_rules: BTreeMap<HandleToken, RuleEntry<TreeLodReplacementSpec>>,
    grass_rules: BTreeMap<HandleToken, RuleEntry<GrassReplacementSpec>>,
    flora_rules: BTreeMap<HandleToken, RuleEntry<FloraReplacementSpec>>,
    tuning_owners: TuningOwners,
    tuning: FoliageTuningSpec,
    climate: FoliageClimateState,
    dirty: FoliageDirtyBatch,
    next_write_order: u64,
}

/// Thread-safe bridge shared between the Wasm/Luau host runtime and the Bevy renderer.
#[derive(Resource, Clone)]
pub struct FoliageBridge {
    state: Arc<RwLock<FoliageBridgeState>>,
    has_trees: Arc<AtomicBool>,
    has_tree_lod: Arc<AtomicBool>,
    has_grass: Arc<AtomicBool>,
    has_flora: Arc<AtomicBool>,
    /// Atomic mirror of `state.dirty.mask.0` for lock-free per-frame fast-path polling.
    pending_dirty_mask: Arc<AtomicU8>,
    /// Increments on live shader/wind/LOD tuning changes (live uniform update, zero reload).
    tuning_epoch: Arc<AtomicU64>,
}

impl Default for FoliageBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl FoliageBridge {
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(FoliageBridgeState::default())),
            has_trees: Arc::new(AtomicBool::new(false)),
            has_tree_lod: Arc::new(AtomicBool::new(false)),
            has_grass: Arc::new(AtomicBool::new(false)),
            has_flora: Arc::new(AtomicBool::new(false)),
            pending_dirty_mask: Arc::new(AtomicU8::new(0)),
            tuning_epoch: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn set_catalog(
        &self,
        trees: Vec<FoliageRecordInfo>,
        grass: Vec<FoliageRecordInfo>,
        flora: Vec<FoliageRecordInfo>,
    ) {
        let mut g = self.state.write().unwrap_or_else(|e| e.into_inner());
        g.trees_catalog = trees;
        g.grass_catalog = grass;
        g.flora_catalog = flora;
    }

    #[inline]
    pub fn has_tree_rules(&self) -> bool {
        self.has_trees.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn has_tree_lod_rules(&self) -> bool {
        self.has_tree_lod.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn has_grass_rules(&self) -> bool {
        self.has_grass.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn has_flora_rules(&self) -> bool {
        self.has_flora.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn has_pending_dirty(&self) -> bool {
        self.pending_dirty_mask.load(Ordering::Relaxed) != 0
    }

    /// Drain all coalesced rule mutations accumulated since the previous tick.
    pub fn take_dirty_batch(&self) -> FoliageDirtyBatch {
        if !self.has_pending_dirty() {
            return FoliageDirtyBatch::default();
        }
        let mut g = self.state.write().unwrap_or_else(|e| e.into_inner());
        self.pending_dirty_mask.store(0, Ordering::Relaxed);
        std::mem::take(&mut g.dirty)
    }

    #[inline]
    pub fn tuning_epoch(&self) -> u64 {
        self.tuning_epoch.load(Ordering::Relaxed)
    }

    fn refresh_flags(&self, g: &FoliageBridgeState) {
        self.has_trees.store(!g.tree_rules.is_empty(), Ordering::Relaxed);
        let any_lod = !g.tree_lod_rules.is_empty()
            || g.tree_rules
                .values()
                .any(|r| r.spec.billboard_texture.is_some());
        self.has_tree_lod.store(any_lod, Ordering::Relaxed);
        self.has_grass.store(!g.grass_rules.is_empty(), Ordering::Relaxed);
        self.has_flora.store(!g.flora_rules.is_empty(), Ordering::Relaxed);
    }

    /// Return the set of cataloged `TREE` FormIDs matched by any target in `targets`.
    /// Returns `None` if `targets` contains `FoliageTarget::All` (or if the catalog is
    /// empty), signaling that any `TREE` record may be affected.
    pub fn matching_tree_form_ids(&self, targets: &[FoliageTarget]) -> Option<HashSet<u32>> {
        if targets.iter().any(|t| matches!(t, FoliageTarget::All)) {
            return None;
        }
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        if g.trees_catalog.is_empty() {
            return None;
        }
        let mut ids = HashSet::new();
        for rec in &g.trees_catalog {
            if targets
                .iter()
                .any(|t| t.matches(rec.form_id, &rec.editor_id, &rec.model_path))
            {
                ids.insert(rec.form_id);
            }
        }
        // Also include explicit FormId targets directly in case a rule targeted a form
        // not present in the catalog snapshot.
        for t in targets {
            if let FoliageTarget::FormId(fid) = t {
                ids.insert(*fid);
            }
        }
        Some(ids)
    }

    /// Return the set of cataloged `GRAS` FormIDs matched by any target in `targets`.
    /// Returns `None` if `targets` is empty, contains `FoliageTarget::All`, or the
    /// catalog is empty, signaling that callers should match dynamically or reload all
    /// land cells when `All` is present.
    pub fn matching_grass_form_ids(&self, targets: &[FoliageTarget]) -> Option<HashSet<u32>> {
        if targets.is_empty() || targets.iter().any(|t| matches!(t, FoliageTarget::All)) {
            return None;
        }
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        if g.grass_catalog.is_empty() {
            return None;
        }
        let mut ids = HashSet::new();
        for rec in &g.grass_catalog {
            if targets
                .iter()
                .any(|t| t.matches(rec.form_id, &rec.editor_id, &rec.model_path))
            {
                ids.insert(rec.form_id);
            }
        }
        for t in targets {
            if let FoliageTarget::FormId(fid) = t {
                ids.insert(*fid);
            }
        }
        Some(ids)
    }

    pub fn resolve_tree(
        &self,
        form_id: u32,
        editor_id: &str,
        model_path: &str,
    ) -> Option<ResolvedTreeOverride> {
        if !self.has_tree_rules() {
            return None;
        }
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        pick_best(
            &g.tree_rules,
            form_id,
            editor_id,
            model_path,
            true,
            |s| s.priority,
        )
        .map(|entry| ResolvedTreeOverride {
            mod_id: entry.owner.mod_id.to_string(),
            spec: entry.spec.clone(),
        })
    }

    pub fn resolve_tree_lod(
        &self,
        form_id: u32,
        editor_id: &str,
        model_path: &str,
    ) -> Option<ResolvedTreeLodOverride> {
        if !self.has_tree_lod_rules() {
            return None;
        }
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        let lod_best = pick_best(
            &g.tree_lod_rules,
            form_id,
            editor_id,
            model_path,
            true,
            |s| s.priority,
        );
        let tree_best = g
            .tree_rules
            .values()
            .filter(|e| {
                e.spec.billboard_texture.is_some()
                    && e.target.matches(form_id, editor_id, model_path)
            })
            .max_by_key(|e| rule_precedence_key(&e.target, e.spec.priority, e.write_order));

        match (lod_best, tree_best) {
            (Some(l), Some(t)) => {
                let l_key = rule_precedence_key(&l.target, l.spec.priority, l.write_order);
                let t_key = rule_precedence_key(&t.target, t.spec.priority, t.write_order);
                if l_key >= t_key {
                    Some(ResolvedTreeLodOverride {
                        mod_id: l.owner.mod_id.to_string(),
                        billboard_texture: l.spec.billboard_texture.clone(),
                        billboard_size: l.spec.billboard_size,
                        impostor: l.spec.impostor,
                        shader: l.spec.shader,
                        alpha_cutoff: l.spec.alpha_cutoff,
                    })
                } else {
                    Some(ResolvedTreeLodOverride {
                        mod_id: t.owner.mod_id.to_string(),
                        billboard_texture: t.spec.billboard_texture.clone().unwrap_or_default(),
                        billboard_size: t.spec.billboard_size,
                        impostor: t.spec.impostor,
                        shader: t.spec.shader,
                        alpha_cutoff: t.spec.alpha_cutoff,
                    })
                }
            }
            (Some(l), None) => Some(ResolvedTreeLodOverride {
                mod_id: l.owner.mod_id.to_string(),
                billboard_texture: l.spec.billboard_texture.clone(),
                billboard_size: l.spec.billboard_size,
                impostor: l.spec.impostor,
                shader: l.spec.shader,
                alpha_cutoff: l.spec.alpha_cutoff,
            }),
            (None, Some(t)) => Some(ResolvedTreeLodOverride {
                mod_id: t.owner.mod_id.to_string(),
                billboard_texture: t.spec.billboard_texture.clone().unwrap_or_default(),
                billboard_size: t.spec.billboard_size,
                impostor: t.spec.impostor,
                shader: t.spec.shader,
                alpha_cutoff: t.spec.alpha_cutoff,
            }),
            (None, None) => None,
        }
    }

    pub fn resolve_grass(
        &self,
        form_id: u32,
        editor_id: &str,
        model_path: &str,
    ) -> Option<ResolvedGrassOverride> {
        if !self.has_grass_rules() {
            return None;
        }
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        pick_best(
            &g.grass_rules,
            form_id,
            editor_id,
            model_path,
            true,
            |s| s.priority,
        )
        .map(|entry| ResolvedGrassOverride {
            mod_id: entry.owner.mod_id.to_string(),
            spec: entry.spec.clone(),
        })
    }

    pub fn resolve_flora_with_wildcard(
        &self,
        form_id: u32,
        editor_id: &str,
        model_path: &str,
        allow_wildcard_all: bool,
    ) -> Option<ResolvedFloraOverride> {
        if !self.has_flora_rules() {
            return None;
        }
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        pick_best(
            &g.flora_rules,
            form_id,
            editor_id,
            model_path,
            allow_wildcard_all,
            |s| s.priority,
        )
        .map(|entry| ResolvedFloraOverride {
            mod_id: entry.owner.mod_id.to_string(),
            spec: entry.spec.clone(),
        })
    }

    pub fn resolve_flora(
        &self,
        form_id: u32,
        editor_id: &str,
        model_path: &str,
    ) -> Option<ResolvedFloraOverride> {
        self.resolve_flora_with_wildcard(form_id, editor_id, model_path, true)
    }

    pub fn record_info(&self, kind: FoliageKind, form_id: u32) -> Option<FoliageRecordInfo> {
        let g = self.state.read().unwrap_or_else(|e| e.into_inner());
        let list = match kind {
            FoliageKind::Tree => &g.trees_catalog,
            FoliageKind::Grass => &g.grass_catalog,
            FoliageKind::Flora | FoliageKind::StaticFoliage => &g.flora_catalog,
        };
        list.iter().find(|r| r.form_id == form_id).cloned()
    }

    pub fn tuning(&self) -> FoliageTuningSpec {
        self.state.read().unwrap_or_else(|e| e.into_inner()).tuning.clone()
    }

    pub fn set_climate_state(&self, climate: FoliageClimateState) {
        let mut g = self.state.write().unwrap_or_else(|e| e.into_inner());
        g.climate = climate;
    }

    pub fn climate_state(&self) -> FoliageClimateState {
        self.state.read().unwrap_or_else(|e| e.into_inner()).climate.clone()
    }
}

fn pick_best<'a, T>(
    rules: &'a BTreeMap<HandleToken, RuleEntry<T>>,
    form_id: u32,
    editor_id: &str,
    model_path: &str,
    allow_wildcard_all: bool,
    priority: impl Fn(&T) -> i32,
) -> Option<&'a RuleEntry<T>> {
    let mut best_key: Option<(i32, u8, u64)> = None;
    let mut best: Option<&'a RuleEntry<T>> = None;
    for entry in rules.values() {
        if !allow_wildcard_all && matches!(entry.target, FoliageTarget::All) {
            continue;
        }
        if !entry.target.matches(form_id, editor_id, model_path) {
            continue;
        }
        let key = rule_precedence_key(&entry.target, priority(&entry.spec), entry.write_order);
        if best_key.is_none_or(|cur| key > cur) {
            best_key = Some(key);
            best = Some(entry);
        }
    }
    best
}

fn mark_tree_rule_dirty(dirty: &mut FoliageDirtyBatch, target: FoliageTarget, spec: &TreeReplacementSpec) {
    dirty.mark(FoliageDirtyMask::TREES);
    if spec.billboard_texture.is_some() || spec.variants.is_empty() {
        dirty.mark(FoliageDirtyMask::TREE_LOD);
    }
    dirty.push_tree_target(target);
}

impl FoliageHost for FoliageBridge {
    fn list_trees(&self) -> Vec<FoliageRecordInfo> {
        self.state.read().unwrap_or_else(|e| e.into_inner()).trees_catalog.clone()
    }

    fn list_grass(&self) -> Vec<FoliageRecordInfo> {
        self.state.read().unwrap_or_else(|e| e.into_inner()).grass_catalog.clone()
    }

    fn list_flora(&self) -> Vec<FoliageRecordInfo> {
        self.state.read().unwrap_or_else(|e| e.into_inner()).flora_catalog.clone()
    }

    fn get_climate_state(&self) -> FoliageClimateState {
        self.climate_state()
    }

    fn execute(&self, command: FoliageCommand) -> Result<(), String> {
        let mut g = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut rules_changed = false;
        let mut tuning_changed = false;

        match command {
            FoliageCommand::ReplaceTree { owner, token, target, spec } => {
                g.next_write_order += 1;
                let order = g.next_write_order;
                mark_tree_rule_dirty(&mut g.dirty, target.clone(), &spec);
                g.tree_rules
                    .insert(token, RuleEntry { owner, target, spec, write_order: order });
                rules_changed = true;
            }
            FoliageCommand::ReplaceTreeLod { owner, token, target, spec } => {
                g.next_write_order += 1;
                let order = g.next_write_order;
                g.dirty.mark(FoliageDirtyMask::TREE_LOD);
                g.tree_lod_rules
                    .insert(token, RuleEntry { owner, target, spec, write_order: order });
                rules_changed = true;
            }
            FoliageCommand::ReplaceGrass { owner, token, target, spec } => {
                g.next_write_order += 1;
                let order = g.next_write_order;
                g.dirty.mark(FoliageDirtyMask::GRASS);
                g.dirty.push_grass_target(target.clone());
                g.grass_rules
                    .insert(token, RuleEntry { owner, target, spec, write_order: order });
                rules_changed = true;
            }
            FoliageCommand::ReplaceFlora { owner, token, target, spec } => {
                g.next_write_order += 1;
                let order = g.next_write_order;
                g.dirty.mark(FoliageDirtyMask::FLORA);
                g.dirty.push_flora_target(target.clone());
                g.flora_rules
                    .insert(token, RuleEntry { owner, target, spec, write_order: order });
                rules_changed = true;
            }
            FoliageCommand::SetGlobalTuning { owner, tuning } => {
                g.next_write_order += 1;
                let order = g.next_write_order;
                let prev = g.tuning.clone();
                g.tuning_owners.apply_patch(&owner, order, tuning);
                g.tuning = g.tuning_owners.resolve();
                if g.tuning != prev {
                    tuning_changed = true;
                    if (g.tuning.grass_height_mult - prev.grass_height_mult).abs() > 1e-5
                        && !g.grass_rules.is_empty()
                    {
                        let targets: Vec<FoliageTarget> =
                            g.grass_rules.values().map(|v| v.target.clone()).collect();
                        g.dirty.mark(FoliageDirtyMask::GRASS);
                        for target in targets {
                            g.dirty.push_grass_target(target);
                        }
                    }
                }
            }
            FoliageCommand::Release { token, .. } => {
                if let Some(entry) = g.tree_rules.remove(&token) {
                    mark_tree_rule_dirty(&mut g.dirty, entry.target, &entry.spec);
                    rules_changed = true;
                }
                if g.tree_lod_rules.remove(&token).is_some() {
                    g.dirty.mark(FoliageDirtyMask::TREE_LOD);
                    rules_changed = true;
                }
                if let Some(entry) = g.grass_rules.remove(&token) {
                    g.dirty.mark(FoliageDirtyMask::GRASS);
                    g.dirty.push_grass_target(entry.target);
                    rules_changed = true;
                }
                if let Some(entry) = g.flora_rules.remove(&token) {
                    g.dirty.mark(FoliageDirtyMask::FLORA);
                    g.dirty.push_flora_target(entry.target);
                    rules_changed = true;
                }
            }
            FoliageCommand::ReleaseHandles { released, .. } => {
                for (token, _) in released {
                    if let Some(entry) = g.tree_rules.remove(&token) {
                        mark_tree_rule_dirty(&mut g.dirty, entry.target, &entry.spec);
                        rules_changed = true;
                    }
                    if g.tree_lod_rules.remove(&token).is_some() {
                        g.dirty.mark(FoliageDirtyMask::TREE_LOD);
                        rules_changed = true;
                    }
                    if let Some(entry) = g.grass_rules.remove(&token) {
                        g.dirty.mark(FoliageDirtyMask::GRASS);
                        g.dirty.push_grass_target(entry.target);
                        rules_changed = true;
                    }
                    if let Some(entry) = g.flora_rules.remove(&token) {
                        g.dirty.mark(FoliageDirtyMask::FLORA);
                        g.dirty.push_flora_target(entry.target);
                        rules_changed = true;
                    }
                }
            }
            FoliageCommand::ClearOwner { owner } | FoliageCommand::RetireOwner { owner } => {
                let removed_trees: Vec<(FoliageTarget, TreeReplacementSpec)> = g
                    .tree_rules
                    .values()
                    .filter(|v| v.owner == owner)
                    .map(|v| (v.target.clone(), v.spec.clone()))
                    .collect();
                for (target, spec) in removed_trees {
                    mark_tree_rule_dirty(&mut g.dirty, target, &spec);
                    rules_changed = true;
                }
                g.tree_rules.retain(|_, v| v.owner != owner);

                let lod_before = g.tree_lod_rules.len();
                g.tree_lod_rules.retain(|_, v| v.owner != owner);
                if g.tree_lod_rules.len() != lod_before {
                    g.dirty.mark(FoliageDirtyMask::TREE_LOD);
                    rules_changed = true;
                }

                let removed_grass: Vec<FoliageTarget> = g
                    .grass_rules
                    .values()
                    .filter(|v| v.owner == owner)
                    .map(|v| v.target.clone())
                    .collect();
                for target in removed_grass {
                    g.dirty.mark(FoliageDirtyMask::GRASS);
                    g.dirty.push_grass_target(target);
                    rules_changed = true;
                }
                g.grass_rules.retain(|_, v| v.owner != owner);

                let removed_flora: Vec<FoliageTarget> = g
                    .flora_rules
                    .values()
                    .filter(|v| v.owner == owner)
                    .map(|v| v.target.clone())
                    .collect();
                for target in removed_flora {
                    g.dirty.mark(FoliageDirtyMask::FLORA);
                    g.dirty.push_flora_target(target);
                    rules_changed = true;
                }
                g.flora_rules.retain(|_, v| v.owner != owner);

                // Automatically undo and recompute owner-scoped global tuning claims.
                if g.tuning_owners.remove_owner(&owner) {
                    let prev = g.tuning.clone();
                    g.tuning = g.tuning_owners.resolve();
                    if g.tuning != prev {
                        tuning_changed = true;
                        if (g.tuning.grass_height_mult - prev.grass_height_mult).abs() > 1e-5
                            && !g.grass_rules.is_empty()
                        {
                            let targets: Vec<FoliageTarget> =
                                g.grass_rules.values().map(|v| v.target.clone()).collect();
                            g.dirty.mark(FoliageDirtyMask::GRASS);
                            for target in targets {
                                g.dirty.push_grass_target(target);
                            }
                        }
                    }
                }
            }
        }

        if rules_changed {
            self.refresh_flags(&g);
        }
        if !g.dirty.is_empty() {
            self.pending_dirty_mask
                .store(g.dirty.mask.0, Ordering::Relaxed);
        }
        if tuning_changed {
            self.tuning_epoch.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_codemod::foliage::ShaderPreset;
    use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};

    fn test_owner(mod_id: &str, generation: u64) -> OwnerScope {
        OwnerScope::new(
            SessionEpoch::FIRST,
            mod_id,
            InstanceGeneration(generation),
            TierKind::Gameplay,
        )
    }

    fn mk_tree(asset: &str, priority: i32) -> TreeReplacementSpec {
        TreeReplacementSpec {
            variants: vec![asset.into()],
            lod1_variants: vec![],
            lod1_distance: 3000.0,
            lod2_variants: vec![],
            lod2_distance: 6000.0,
            scale: 1.0,
            z_offset: 0.0,
            fit_to_vanilla_height: true,
            wind_sway: 1.0,
            wind: None,
            variation: None,
            shader: None,
            alpha_cutoff: 0.42,
            billboard_texture: None,
            billboard_size: None,
            impostor: None,
            priority,
        }
    }

    #[test]
    fn unified_precedence_orders_priority_then_specificity_then_write_order() {
        let bridge = FoliageBridge::new();
        let owner = test_owner("test-foliage-mod", 0);

        // Equal priority: more specific target (EditorId) beats All.
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(1).unwrap(),
                target: FoliageTarget::All,
                spec: mk_tree("assets/trees/all_p0.glb", 0),
            })
            .unwrap();
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(2).unwrap(),
                target: FoliageTarget::EditorId("SamplePine01".into()),
                spec: mk_tree("assets/trees/pine_p0.glb", 0),
            })
            .unwrap();

        assert_eq!(
            bridge.resolve_tree(0x100, "SamplePine01", "").unwrap().spec.variants[0],
            "assets/trees/pine_p0.glb"
        );
        assert_eq!(
            bridge.resolve_tree(0x101, "OtherOak01", "").unwrap().spec.variants[0],
            "assets/trees/all_p0.glb"
        );

        // Higher explicit priority beats higher specificity consistently.
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(3).unwrap(),
                target: FoliageTarget::All,
                spec: mk_tree("assets/trees/override_p10.glb", 10),
            })
            .unwrap();
        assert_eq!(
            bridge.resolve_tree(0x100, "SamplePine01", "").unwrap().spec.variants[0],
            "assets/trees/override_p10.glb"
        );

        // Equal priority & specificity: newer write_order wins.
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(4).unwrap(),
                target: FoliageTarget::All,
                spec: mk_tree("assets/trees/newer_p10.glb", 10),
            })
            .unwrap();
        assert_eq!(
            bridge.resolve_tree(0x100, "SamplePine01", "").unwrap().spec.variants[0],
            "assets/trees/newer_p10.glb"
        );

        // Tree LOD resolution uses the exact same precedence order across tree_lod and tree rules.
        let mut tree_with_bb = mk_tree("assets/trees/pine_bb.glb", 5);
        tree_with_bb.billboard_texture = Some("assets/trees/pine_bb.png".into());
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(5).unwrap(),
                target: FoliageTarget::EditorId("SamplePine01".into()),
                spec: tree_with_bb,
            })
            .unwrap();
        bridge
            .execute(FoliageCommand::ReplaceTreeLod {
                owner: owner.clone(),
                token: HandleToken::new(6).unwrap(),
                target: FoliageTarget::All,
                spec: TreeLodReplacementSpec {
                    billboard_texture: "assets/trees/lod_p20.png".into(),
                    billboard_size: None,
                    impostor: None,
                    shader: None,
                    alpha_cutoff: 0.42,
                    priority: 20,
                },
            })
            .unwrap();
        assert_eq!(
            bridge.resolve_tree_lod(0x100, "SamplePine01", "").unwrap().billboard_texture,
            "assets/trees/lod_p20.png"
        );

        bridge
            .execute(FoliageCommand::ClearOwner { owner })
            .unwrap();
        assert!(!bridge.has_tree_rules());
        assert!(!bridge.has_tree_lod_rules());
        assert!(bridge.resolve_tree(0x100, "SamplePine01", "").is_none());
    }

    #[test]
    fn global_tuning_is_owner_scoped_per_setting_and_undone_on_clear_and_retire() {
        let bridge = FoliageBridge::new();
        let mod_a = test_owner("mod-a", 0);
        let mod_b = test_owner("mod-b", 0);

        assert_eq!(bridge.tuning(), FoliageTuningSpec::default());
        assert_eq!(bridge.tuning_epoch(), 0);

        // Mod A sets wind_strength_mult and wetness_override.
        bridge
            .execute(FoliageCommand::SetGlobalTuning {
                owner: mod_a.clone(),
                tuning: FoliageTuningPatch {
                    wind_strength_mult: Some(1.8),
                    wetness_override: Some(0.4),
                    ..Default::default()
                },
            })
            .unwrap();
        assert_eq!(bridge.tuning_epoch(), 1);
        let t = bridge.tuning();
        assert!((t.wind_strength_mult - 1.8).abs() < 1e-5);
        assert!((t.wetness_override - 0.4).abs() < 1e-5);
        assert!((t.gust_mult - 1.0).abs() < 1e-5);

        // Mod B overrides wind_strength_mult and claims gust_mult + shader_override without
        // clobbering Mod A's wetness_override.
        let anime = ShaderPreset::Anime.defaults();
        bridge
            .execute(FoliageCommand::SetGlobalTuning {
                owner: mod_b.clone(),
                tuning: FoliageTuningPatch {
                    wind_strength_mult: Some(2.6),
                    gust_mult: Some(1.9),
                    shader_override: Some(anime),
                    ..Default::default()
                },
            })
            .unwrap();
        assert_eq!(bridge.tuning_epoch(), 2);
        let t = bridge.tuning();
        assert!((t.wind_strength_mult - 2.6).abs() < 1e-5);
        assert!((t.wetness_override - 0.4).abs() < 1e-5, "Mod A's wetness preserved");
        assert!((t.gust_mult - 1.9).abs() < 1e-5);
        assert_eq!(t.shader_override, Some(anime));

        // Mod B calls clear-replacements -> Mod B's claims undo cleanly, restoring Mod A's wind!
        bridge
            .execute(FoliageCommand::ClearOwner {
                owner: mod_b.clone(),
            })
            .unwrap();
        assert_eq!(bridge.tuning_epoch(), 3);
        let t = bridge.tuning();
        assert!((t.wind_strength_mult - 1.8).abs() < 1e-5, "reverted to Mod A");
        assert!((t.wetness_override - 0.4).abs() < 1e-5);
        assert!((t.gust_mult - 1.0).abs() < 1e-5, "reverted to default");
        assert_eq!(t.shader_override, None);

        // Mod A reloads (gen 0 retires, gen 1 starts fresh) -> defaults restored.
        bridge
            .execute(FoliageCommand::RetireOwner { owner: mod_a })
            .unwrap();
        assert_eq!(bridge.tuning_epoch(), 4);
        assert_eq!(bridge.tuning(), FoliageTuningSpec::default());
    }

    #[test]
    fn dirty_batches_coalesce_and_scope_invalidation_to_affected_categories() {
        let bridge = FoliageBridge::new();
        let owner = test_owner("mod-batch", 0);

        // Tree-LOD-only rule sets ONLY TREE_LOD (no trees/grass/flora cell reloads).
        bridge
            .execute(FoliageCommand::ReplaceTreeLod {
                owner: owner.clone(),
                token: HandleToken::new(10).unwrap(),
                target: FoliageTarget::EditorId("TreeA".into()),
                spec: TreeLodReplacementSpec {
                    billboard_texture: "assets/trees/a.png".into(),
                    billboard_size: None,
                    impostor: None,
                    shader: None,
                    alpha_cutoff: 0.42,
                    priority: 0,
                },
            })
            .unwrap();
        let b1 = bridge.take_dirty_batch();
        assert_eq!(b1.mask, FoliageDirtyMask::TREE_LOD);
        assert!(b1.tree_targets.is_empty());
        assert!(b1.flora_targets.is_empty());
        assert!(!bridge.has_pending_dirty());
        assert!(bridge.take_dirty_batch().is_empty());

        // Multiple tree rules added back-to-back coalesce into a single batch with scoped targets.
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(11).unwrap(),
                target: FoliageTarget::FormId(0x0001_0001),
                spec: mk_tree("assets/trees/a.glb", 0),
            })
            .unwrap();
        bridge
            .execute(FoliageCommand::ReplaceTree {
                owner: owner.clone(),
                token: HandleToken::new(12).unwrap(),
                target: FoliageTarget::FormId(0x0001_0002),
                spec: mk_tree("assets/trees/b.glb", 0),
            })
            .unwrap();
        let b2 = bridge.take_dirty_batch();
        assert_eq!(b2.mask, FoliageDirtyMask::TREES);
        assert!(!b2.mask.contains(FoliageDirtyMask::TREE_LOD));
        assert!(!b2.mask.contains(FoliageDirtyMask::GRASS));
        assert!(!b2.mask.contains(FoliageDirtyMask::FLORA));
        assert_eq!(
            b2.tree_targets,
            vec![
                FoliageTarget::FormId(0x0001_0001),
                FoliageTarget::FormId(0x0001_0002),
            ]
        );

        // Grass-only rule touches ONLY GRASS and preserves targeted grass selectors.
        bridge
            .execute(FoliageCommand::ReplaceGrass {
                owner: owner.clone(),
                token: HandleToken::new(13).unwrap(),
                target: FoliageTarget::FormId(0x0002_0001),
                spec: GrassReplacementSpec {
                    mesh_asset: "assets/grass/tuft.glb".into(),
                    scale: 1.0,
                    z_offset: 0.0,
                    fit_to_vanilla_height: true,
                    sway_scale: 1.0,
                    alpha_cutoff: 0.45,
                    priority: 0,
                },
            })
            .unwrap();
        let b3 = bridge.take_dirty_batch();
        assert_eq!(b3.mask, FoliageDirtyMask::GRASS);
        assert_eq!(b3.grass_targets, vec![FoliageTarget::FormId(0x0002_0001)]);

        // Flora-only rule touches ONLY FLORA.
        bridge
            .execute(FoliageCommand::ReplaceFlora {
                owner,
                token: HandleToken::new(14).unwrap(),
                target: FoliageTarget::EditorId("FloraCactus01".into()),
                spec: FloraReplacementSpec {
                    variants: vec!["assets/flora/cactus.glb".into()],
                    scale: 1.0,
                    z_offset: 0.0,
                    fit_to_vanilla_height: true,
                    wind_sway: 0.5,
                    wind: None,
                    shader: None,
                    alpha_cutoff: 0.42,
                    priority: 0,
                },
            })
            .unwrap();
        let b4 = bridge.take_dirty_batch();
        assert_eq!(b4.mask, FoliageDirtyMask::FLORA);
        assert_eq!(
            b4.flora_targets,
            vec![FoliageTarget::EditorId("FloraCactus01".into())]
        );
    }
}
