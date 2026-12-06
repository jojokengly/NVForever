//! Live engine bridge for Code Mods 0.2 Phase 2C (`content`, `ai-patrols`,
//! and `dialogue-audio`).
//!
//! Connects `fnv_codemod::Host` to `SimState` (`FormStore`), `Game` (`GameData`,
//! `Companions`), `CombatForms`, `fnv_ai::Ai`, `DialogueMenu`, `activate`,
//! `voice`, `AudioOut`, and `engine/nvforever` (`codemod_content`, `lips`).

use bevy::prelude::*;
use fnv_codemod::modifiers::{BlendMode, LayerName, OwnerScope};
use fnv_codemod::owned_handles::HandleToken;
use fnv_codemod::phase2c::{
    ActivatorTarget, AiOrderSpec, DialogueCheck, DialogueChoice, DialogueResponse, DialogueTarget,
    EncounterSpawnerSpec, FormLayerPatch, Phase2cAction, Phase2cCommand, Phase2cHost,
    RuntimeFormKind, RuntimeFormSpec, SpawnRefSpec, CODEMOD_RUNTIME_FORM_BASE,
    CODEMOD_RUNTIME_FORM_END,
};
use fnv_codemod::ScopeEvent;
use fnv_save::{RuntimeFormBinding, RuntimeFormsSection};
use fnv_sim::forms::{BaseData, BaseForm, Entry, Item, ItemKind, LeveledEntry};
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

/// One active `.glb`/`.gltf`/`procedural:*` model swap or runtime world object visual
/// consumed by `engine/nvforever/src/codemod_content.rs`.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelVisualEntry {
    pub mod_id: String,
    pub model_asset: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: f32,
}

/// Active layered model swap for a base form (`form_id -> (mod_id, model_asset)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormModelSwap {
    pub mod_id: String,
    pub model_asset: String,
}

/// Active custom `[E]` activator prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivatorPromptEntry {
    pub owner: OwnerScope,
    pub token: HandleToken,
    pub target: ActivatorTarget,
    pub prompt_text: String,
    pub verb: String,
}

/// Active programmatic dialogue root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogueRootEntry {
    pub owner: OwnerScope,
    pub token: HandleToken,
    pub target: DialogueTarget,
    pub node_id: String,
    pub greeting: String,
    pub choices: Vec<DialogueChoice>,
}

/// One choice in an open programmatic dialogue menu, with pre-evaluated check state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvaluatedDialogueChoice {
    pub id: String,
    pub label: String,
    pub check_passed: bool,
    pub has_check: bool,
    pub goodbye: bool,
}

/// Live programmatic dialogue conversation currently displayed in `DialogueMenu`.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveCodemodDialogue {
    pub owner_mod_id: String,
    pub npc: u32,
    pub speaker_name: String,
    pub node_id: String,
    pub line_text: Option<String>,
    pub line_remaining: f32,
    pub choices: Vec<EvaluatedDialogueChoice>,
    pub selected: usize,
    pub close_after_line: bool,
}

/// Pending voice line + subtitle + PCM jaw-motion envelope request.
#[derive(Clone, Debug, PartialEq)]
pub struct CodemodVoiceRequest {
    pub owner_mod_id: String,
    pub actor: u32,
    pub text: String,
    pub audio_asset: Option<String>,
    pub duration_secs: f32,
}

/// Active subtitle + PCM jaw-motion state for a spoken `say-line` or dialogue response.
#[derive(Clone, Debug)]
pub struct ActiveCodemodVoice {
    pub actor: u32,
    pub text: String,
    pub elapsed: f32,
    pub duration: f32,
    /// Normalized 0.0..=1.0 amplitude envelope sampled at ~30 Hz for jaw lip-sync fallback.
    pub envelope: Vec<f32>,
}

impl ActiveCodemodVoice {
    pub fn jaw_open(&self) -> f32 {
        if self.duration <= 0.0 || self.elapsed >= self.duration {
            return 0.0;
        }
        if self.envelope.is_empty() {
            // Smooth synthetic speech cadence fallback when no PCM audio asset was provided.
            let t = self.elapsed;
            return ((t * 14.0).sin().abs() * 0.55 + (t * 7.3).cos().abs() * 0.25).clamp(0.0, 0.85);
        }
        let frac = (self.elapsed / self.duration).clamp(0.0, 0.999);
        let idx = ((frac * self.envelope.len() as f32) as usize).min(self.envelope.len() - 1);
        self.envelope[idx].clamp(0.0, 1.0)
    }
}

#[derive(Clone, Debug)]
struct FormLayerEntry {
    owner: OwnerScope,
    load_ordinal: usize,
    name: LayerName,
    priority: i32,
    weight: f32,
    mode: BlendMode,
    patch: FormLayerPatch,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct RuntimeFormRecord {
    owner: OwnerScope,
    token: HandleToken,
    form_id: u32,
    spec: RuntimeFormSpec,
}

#[derive(Clone, Debug)]
struct SpawnedRefRecord {
    owner: OwnerScope,
    token: HandleToken,
    ref_id: u32,
    world_ref_id: Option<u32>,
    spec: SpawnRefSpec,
    applied_in_world: bool,
}

#[derive(Clone, Debug)]
struct LeveledInjectionRecord {
    owner: OwnerScope,
    token: HandleToken,
    is_actor: bool,
    list_id: u32,
    target_id: u32,
    level: u16,
    count: u16,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct AiOrderRecord {
    owner: OwnerScope,
    token: HandleToken,
    actor: u32,
    order: AiOrderSpec,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct EncounterSpawnerRecord {
    owner: OwnerScope,
    token: HandleToken,
    spec: EncounterSpawnerSpec,
    spawned_refs: Vec<u32>,
    cooldown: f32,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct StatLayerEntry {
    owner: OwnerScope,
    load_ordinal: usize,
    name: LayerName,
    priority: i32,
    weight: f32,
    mode: BlendMode,
    value: u8,
}

#[derive(Default)]
struct Phase2cState {
    next_form_id: u32,
    next_ref_id: u32,
    /// Durable `(mod_id, content_key) -> form_id` bindings (persisted in `runtime_forms_v1`).
    bindings: BTreeMap<(String, String), u32>,
    binding_meta: BTreeMap<u32, (String, String, RuntimeFormKind, String, Option<u32>)>,
    /// Active runtime form definitions.
    runtime_forms: BTreeMap<u32, RuntimeFormRecord>,
    /// Active spawned world refs.
    spawned_refs: BTreeMap<u32, SpawnedRefRecord>,
    /// Mapping from bridge-allocated ref IDs (`0xFF80_0000..`) to actual `World::place` ref IDs (`0xFF00_0001..`).
    bridge_to_world: BTreeMap<u32, u32>,
    /// Retired world refs pending removal from `SimState::world`.
    pending_despawn_refs: Vec<u32>,
    /// Active leveled-list injections.
    leveled_injections: BTreeMap<u64, LeveledInjectionRecord>,
    /// Active layered form patches per target FormID.
    form_layers: BTreeMap<u32, Vec<FormLayerEntry>>,
    /// Active model swaps derived from folded `form_layers` (`base_form_id -> FormModelSwap`).
    model_swaps: BTreeMap<u32, FormModelSwap>,
    /// Active runtime world-object visuals (`ref_id -> ModelVisualEntry`).
    runtime_visuals: BTreeMap<u32, ModelVisualEntry>,
    /// Dirty forms whose `FormStore` / `GameData` / `CombatForms` overlays need syncing.
    dirty_forms: BTreeSet<u32>,
    removed_forms: BTreeSet<u32>,
    dirty_leveled_add: Vec<LeveledInjectionRecord>,
    dirty_leveled_remove: Vec<(u64, bool)>,
    /// Active AI orders & pending updates to push into `fnv_ai::Ai`.
    ai_orders: BTreeMap<u32, AiOrderRecord>,
    pending_ai_set: Vec<(u32, u64, AiOrderSpec)>,
    pending_ai_clear: Vec<u32>,
    /// Companion registrations owned by mods.
    companions: BTreeMap<u32, OwnerScope>,
    pending_companions: Vec<(u32, bool)>,
    /// Layered aggression / confidence overrides.
    aggression_layers: BTreeMap<u32, Vec<StatLayerEntry>>,
    confidence_layers: BTreeMap<u32, Vec<StatLayerEntry>>,
    /// Encounter spawners.
    spawners: BTreeMap<u64, EncounterSpawnerRecord>,
    /// Dialogue roots & active programmatic conversation.
    dialogue_roots: BTreeMap<u64, DialogueRootEntry>,
    pending_open_dialogue: Option<(String, u32, String)>,
    active_dialogue: Option<ActiveCodemodDialogue>,
    /// Custom `[E]` activator prompts & custom-activate event queue.
    activator_prompts: BTreeMap<u64, ActivatorPromptEntry>,
    custom_activate_events: Vec<(String, u32, u32)>,
    /// Pending & active `say-line` voice playback + jaw lip-sync state.
    pending_voice: Vec<CodemodVoiceRequest>,
    active_voices: BTreeMap<u32, ActiveCodemodVoice>,
    /// Visual generation counter so `codemod_content.rs` knows when visuals/swaps changed.
    visual_epoch: u64,
}

impl Phase2cState {
    fn ensure_allocators(&mut self) {
        if self.next_form_id < CODEMOD_RUNTIME_FORM_BASE {
            self.next_form_id = CODEMOD_RUNTIME_FORM_BASE;
        }
        if self.next_ref_id < 0xFF80_0000 {
            self.next_ref_id = 0xFF80_0000;
        }
    }

    fn recompute_model_swap(&mut self, form_id: u32) {
        let Some(layers) = self.form_layers.get(&form_id) else {
            if self.model_swaps.remove(&form_id).is_some() {
                self.visual_epoch = self.visual_epoch.wrapping_add(1);
            }
            return;
        };
        let mut sorted: Vec<&FormLayerEntry> = layers.iter().collect();
        sorted.sort_by(|a, b| {
            (a.priority, a.load_ordinal, &*a.owner.mod_id, a.name.as_str()).cmp(&(
                b.priority,
                b.load_ordinal,
                &*b.owner.mod_id,
                b.name.as_str(),
            ))
        });
        let mut winning: Option<FormModelSwap> = None;
        for entry in sorted {
            if let Some(ref model) = entry.patch.model {
                winning = Some(FormModelSwap {
                    mod_id: entry.owner.mod_id.to_string(),
                    model_asset: model.clone(),
                });
            }
        }
        if self.model_swaps.get(&form_id) != winning.as_ref() {
            match winning {
                Some(swap) => {
                    self.model_swaps.insert(form_id, swap);
                }
                None => {
                    self.model_swaps.remove(&form_id);
                }
            }
            self.visual_epoch = self.visual_epoch.wrapping_add(1);
        }
    }

    fn retire_owner(&mut self, owner: &OwnerScope) {
        // Retire runtime forms.
        let retired_forms: Vec<u32> = self
            .runtime_forms
            .iter()
            .filter(|(_, r)| &r.owner == owner)
            .map(|(&id, _)| id)
            .collect();
        for id in retired_forms {
            self.runtime_forms.remove(&id);
            self.removed_forms.insert(id);
            self.dirty_forms.remove(&id);
        }
        // Retire spawned world refs.
        let retired_refs: Vec<u32> = self
            .spawned_refs
            .iter()
            .filter(|(_, r)| &r.owner == owner)
            .map(|(&id, _)| id)
            .collect();
        for ref_id in retired_refs {
            if let Some(rec) = self.spawned_refs.remove(&ref_id) {
                self.runtime_visuals.remove(&ref_id);
                if let Some(actual) = rec.world_ref_id {
                    self.runtime_visuals.remove(&actual);
                    self.pending_despawn_refs.push(actual);
                } else {
                    self.pending_despawn_refs.push(ref_id);
                }
                self.bridge_to_world.remove(&ref_id);
                self.visual_epoch = self.visual_epoch.wrapping_add(1);
            }
        }
        // Retire leveled injections.
        let retired_lv: Vec<(u64, bool)> = self
            .leveled_injections
            .iter()
            .filter(|(_, r)| &r.owner == owner)
            .map(|(&t, r)| (t, r.is_actor))
            .collect();
        for (tok, is_actor) in retired_lv {
            self.leveled_injections.remove(&tok);
            self.dirty_leveled_remove.push((tok, is_actor));
        }
        // Retire layered form patches.
        let affected_forms: Vec<u32> = self.form_layers.keys().copied().collect();
        for form_id in affected_forms {
            let mut changed = false;
            if let Some(entries) = self.form_layers.get_mut(&form_id) {
                let before = entries.len();
                entries.retain(|e| &e.owner != owner);
                changed = entries.len() != before;
                if entries.is_empty() {
                    self.form_layers.remove(&form_id);
                }
            }
            if changed {
                self.recompute_model_swap(form_id);
                if self.form_layers.contains_key(&form_id) || self.runtime_forms.contains_key(&form_id) {
                    self.dirty_forms.insert(form_id);
                } else {
                    self.removed_forms.insert(form_id);
                }
            }
        }
        // Retire AI orders.
        let retired_ai: Vec<u32> = self
            .ai_orders
            .iter()
            .filter(|(_, r)| &r.owner == owner)
            .map(|(&actor, _)| actor)
            .collect();
        for actor in retired_ai {
            self.ai_orders.remove(&actor);
            self.pending_ai_clear.push(actor);
        }
        // Retire companions.
        let retired_comp: Vec<u32> = self
            .companions
            .iter()
            .filter(|(_, o)| *o == owner)
            .map(|(&actor, _)| actor)
            .collect();
        for actor in retired_comp {
            self.companions.remove(&actor);
            self.pending_companions.push((actor, false));
        }
        // Retire aggression/confidence layers.
        for layers in self.aggression_layers.values_mut() {
            layers.retain(|e| &e.owner != owner);
        }
        self.aggression_layers.retain(|_, v| !v.is_empty());
        for layers in self.confidence_layers.values_mut() {
            layers.retain(|e| &e.owner != owner);
        }
        self.confidence_layers.retain(|_, v| !v.is_empty());
        // Retire encounter spawners & their spawned refs.
        let retired_spawners: Vec<u64> = self
            .spawners
            .iter()
            .filter(|(_, s)| &s.owner == owner)
            .map(|(&t, _)| t)
            .collect();
        for tok in retired_spawners {
            if let Some(sp) = self.spawners.remove(&tok) {
                self.pending_despawn_refs.extend(sp.spawned_refs);
            }
        }
        // Retire dialogue roots & close active dialogue if owned by this mod.
        self.dialogue_roots.retain(|_, r| &r.owner != owner);
        if self
            .active_dialogue
            .as_ref()
            .is_some_and(|d| d.owner_mod_id == *owner.mod_id)
        {
            self.active_dialogue = None;
        }
        // Retire activator prompts.
        self.activator_prompts.retain(|_, p| &p.owner != owner);
    }

    fn release_handle(&mut self, owner: &OwnerScope, token: HandleToken) {
        let raw = token.get();
        // Runtime form handle.
        if let Some(&form_id) = self
            .runtime_forms
            .iter()
            .find(|(_, r)| &r.owner == owner && r.token == token)
            .map(|(id, _)| id)
        {
            self.runtime_forms.remove(&form_id);
            self.removed_forms.insert(form_id);
            self.dirty_forms.remove(&form_id);
        }
        // World ref handle.
        if let Some(&ref_id) = self
            .spawned_refs
            .iter()
            .find(|(_, r)| &r.owner == owner && r.token == token)
            .map(|(id, _)| id)
        {
            if let Some(rec) = self.spawned_refs.remove(&ref_id) {
                self.runtime_visuals.remove(&ref_id);
                if let Some(actual) = rec.world_ref_id {
                    self.runtime_visuals.remove(&actual);
                    self.pending_despawn_refs.push(actual);
                } else {
                    self.pending_despawn_refs.push(ref_id);
                }
                self.bridge_to_world.remove(&ref_id);
                self.visual_epoch = self.visual_epoch.wrapping_add(1);
            }
        }
        // Leveled injection handle.
        if let Some(rec) = self.leveled_injections.remove(&raw) {
            self.dirty_leveled_remove.push((raw, rec.is_actor));
        }
        // AI order handle.
        if let Some(&actor) = self
            .ai_orders
            .iter()
            .find(|(_, r)| &r.owner == owner && r.token == token)
            .map(|(a, _)| a)
        {
            self.ai_orders.remove(&actor);
            self.pending_ai_clear.push(actor);
        }
        // Encounter spawner handle.
        if let Some(sp) = self.spawners.remove(&raw) {
            self.pending_despawn_refs.extend(sp.spawned_refs);
        }
        // Dialogue root & activator prompt handles.
        self.dialogue_roots.remove(&raw);
        self.activator_prompts.remove(&raw);
    }
}

/// Shared engine bridge for Code Mods 0.2 Phase 2C.
#[derive(Resource, Clone, Default)]
pub struct Phase2cBridge {
    state: Arc<Mutex<Phase2cState>>,
}

impl Phase2cBridge {
    /// Export all active `(mod_id, content_key) <-> form_id` bindings for `.nvfsave`'s
    /// `runtime_forms_v1` section. Returns `None` when no runtime forms exist.
    pub fn export_runtime_forms_section(&self) -> Option<RuntimeFormsSection> {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if st.binding_meta.is_empty() {
            return None;
        }
        let bindings = st
            .binding_meta
            .iter()
            .map(|(&form_id, (mod_id, key, kind, name, clone_from))| RuntimeFormBinding {
                mod_id: mod_id.clone(),
                content_key: key.clone(),
                kind: kind.as_str().to_string(),
                form_id,
                fallback_name: Some(name.clone()),
                fallback_base: *clone_from,
            })
            .collect();
        Some(RuntimeFormsSection::new(bindings))
    }

    /// Pre-seed durable runtime FormID bindings from a loaded save's `runtime_forms_v1`
    /// section BEFORE `World::restore`, returning `(rebind_map, tombstones)` for any
    /// mods that are currently loaded vs uninstalled.
    pub fn plan_runtime_forms_restore(
        &self,
        section: &RuntimeFormsSection,
        loaded_mod_ids: &BTreeSet<String>,
    ) -> (BTreeMap<u32, u32>, BTreeSet<u32>) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.ensure_allocators();
        let mut rebind = BTreeMap::new();
        let mut tombstones = BTreeSet::new();
        for b in &section.bindings {
            if !loaded_mod_ids.contains(&b.mod_id) {
                tombstones.insert(b.form_id);
                continue;
            }
            let key = (b.mod_id.clone(), b.content_key.clone());
            if let Some(&live_id) = st.bindings.get(&key) {
                if live_id != b.form_id {
                    rebind.insert(b.form_id, live_id);
                }
            } else if b.form_id >= CODEMOD_RUNTIME_FORM_BASE && b.form_id < CODEMOD_RUNTIME_FORM_END {
                // Reserve the saved FormID for this `(mod_id, content_key)` so when the mod
                // defines it on load, it gets the exact same FormID!
                st.bindings.insert(key, b.form_id);
                st.next_form_id = st.next_form_id.max(b.form_id.saturating_add(1));
            }
        }
        (rebind, tombstones)
    }

    /// Current visual epoch (increments whenever runtime visuals or `.glb` model swaps change).
    pub fn visual_epoch(&self) -> u64 {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).visual_epoch
    }

    /// Snapshot of active layered `.glb`/`.gltf`/`.nif` model swaps (`base_form_id -> FormModelSwap`).
    pub fn model_swaps_snapshot(&self) -> BTreeMap<u32, FormModelSwap> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .model_swaps
            .clone()
    }

    /// Snapshot of active runtime world-object `.glb`/`procedural:*` visuals (`ref_id -> ModelVisualEntry`).
    pub fn runtime_visuals_snapshot(&self) -> BTreeMap<u32, ModelVisualEntry> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .runtime_visuals
            .clone()
    }

    /// Look up a custom `[E]` activator prompt for `(world_ref, base_form)`.
    /// Prefers an exact `WorldRef` match over a `BaseForm` match.
    pub fn activator_prompt(&self, world_ref: u32, base_form: Option<u32>) -> Option<ActivatorPromptEntry> {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(p) = st
            .activator_prompts
            .values()
            .find(|p| p.target == ActivatorTarget::WorldRef(world_ref))
        {
            return Some(p.clone());
        }
        if let Some(base) = base_form {
            if let Some(p) = st
                .activator_prompts
                .values()
                .find(|p| p.target == ActivatorTarget::BaseForm(base))
            {
                return Some(p.clone());
            }
        }
        None
    }

    /// Enqueue a `custom-activate` event for `events-v02` delivery.
    pub fn push_custom_activate(&self, owner_mod_id: String, target: u32, actor: u32) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .custom_activate_events
            .push((owner_mod_id, target, actor));
    }

    /// Drain queued `custom-activate` events.
    pub fn drain_custom_activate_events(&self) -> Vec<(String, u32, u32)> {
        std::mem::take(
            &mut self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .custom_activate_events,
        )
    }

    /// Look up a programmatic dialogue root for `(actor_ref, actor_base, optional node_id)`.
    pub fn find_dialogue_root(
        &self,
        actor_ref: u32,
        actor_base: Option<u32>,
        node_id: Option<&str>,
    ) -> Option<DialogueRootEntry> {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let matches_node = |r: &DialogueRootEntry| node_id.is_none_or(|n| r.node_id == n);
        if let Some(r) = st
            .dialogue_roots
            .values()
            .find(|r| r.target == DialogueTarget::ActorRef(actor_ref) && matches_node(r))
        {
            return Some(r.clone());
        }
        if let Some(base) = actor_base {
            if let Some(r) = st
                .dialogue_roots
                .values()
                .find(|r| r.target == DialogueTarget::ActorBase(base) && matches_node(r))
            {
                return Some(r.clone());
            }
        }
        None
    }

    /// Return a clone of the active programmatic dialogue conversation, if any.
    pub fn active_dialogue(&self) -> Option<ActiveCodemodDialogue> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active_dialogue
            .clone()
    }

    /// Set or clear the active programmatic dialogue conversation.
    pub fn set_active_dialogue(&self, dlg: Option<ActiveCodemodDialogue>) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active_dialogue = dlg;
    }

    /// Take any pending `open-dialogue(npc, node_id)` request.
    pub fn take_pending_open_dialogue(&self) -> Option<(String, u32, String)> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending_open_dialogue
            .take()
    }

    /// Return active PCM amplitude jaw-open amount (`0.0..=1.0`) for `actor`, if speaking a
    /// Code Mod `say-line` / dialogue response.
    pub fn jaw_open(&self, actor: u32) -> Option<f32> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active_voices
            .get(&actor)
            .map(ActiveCodemodVoice::jaw_open)
    }

    /// Return the most recent active subtitle from `say-line`, if any.
    pub fn active_subtitle(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active_voices
            .values()
            .next_back()
            .map(|v| v.text.clone())
    }

    /// Record an active voice line (called when `say-line` or a voiced dialogue response begins).
    pub fn push_active_voice(&self, actor: u32, text: String, duration: f32, envelope: Vec<f32>) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active_voices
            .insert(
                actor,
                ActiveCodemodVoice {
                    actor,
                    text,
                    elapsed: 0.0,
                    duration: duration.max(0.25),
                    envelope,
                },
            );
    }

    /// Advance active voice timers and retire finished lines.
    pub fn tick_voices(&self, dt: f32) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for v in st.active_voices.values_mut() {
            v.elapsed += dt;
        }
        st.active_voices.retain(|_, v| v.elapsed < v.duration);
    }

    /// Drain pending `say-line` voice requests.
    pub fn drain_pending_voice(&self) -> Vec<CodemodVoiceRequest> {
        std::mem::take(
            &mut self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pending_voice,
        )
    }

    /// Drain pending AI directive sets and clears for `fnv_ai::Ai`, translating bridge ref IDs
    /// to live `World::place` ref IDs where spawned.
    pub fn drain_ai_updates(&self) -> (Vec<(u32, u64, AiOrderSpec)>, Vec<u32>) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let sets = std::mem::take(&mut st.pending_ai_set)
            .into_iter()
            .map(|(actor, tok, ord)| {
                let live = st.bridge_to_world.get(&actor).copied().unwrap_or(actor);
                (live, tok, ord)
            })
            .collect();
        let clears = std::mem::take(&mut st.pending_ai_clear)
            .into_iter()
            .map(|actor| st.bridge_to_world.get(&actor).copied().unwrap_or(actor))
            .collect();
        (sets, clears)
    }

    /// Translate a bridge-allocated ref ID (`0xFF80_0000..`) to its live `World::place` ref ID.
    pub fn resolve_world_ref(&self, ref_id: u32) -> u32 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bridge_to_world
            .get(&ref_id)
            .copied()
            .unwrap_or(ref_id)
    }
}

impl Phase2cHost for Phase2cBridge {
    fn allocate_runtime_form(
        &self,
        mod_id: &str,
        key: &str,
        kind: RuntimeFormKind,
    ) -> Result<u32, String> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.ensure_allocators();
        let map_key = (mod_id.to_string(), key.to_string());
        if let Some(&existing) = st.bindings.get(&map_key) {
            return Ok(existing);
        }
        if st.next_form_id >= CODEMOD_RUNTIME_FORM_END {
            return Err("Code Mods 0.2 runtime FormID range exhausted".to_string());
        }
        let id = st.next_form_id;
        st.next_form_id += 1;
        st.bindings.insert(map_key, id);
        st.binding_meta.insert(
            id,
            (mod_id.to_string(), key.to_string(), kind, key.to_string(), None),
        );
        Ok(id)
    }

    fn resolve_runtime_form(&self, mod_id: &str, key: &str) -> Option<u32> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bindings
            .get(&(mod_id.to_string(), key.to_string()))
            .copied()
    }

    fn allocate_world_ref(&self, _base: u32) -> Result<u32, String> {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.ensure_allocators();
        let id = st.next_ref_id;
        st.next_ref_id = st
            .next_ref_id
            .checked_add(1)
            .ok_or("Code Mods 0.2 world reference range exhausted")?;
        Ok(id)
    }

    fn apply_actions(&self, actions: &[Phase2cAction]) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for action in actions {
            match action {
                Phase2cAction::Scope(ScopeEvent::OwnerRetired { owner, .. }) => {
                    st.retire_owner(owner);
                }
                Phase2cAction::Scope(ScopeEvent::HandlesReleased { owner, released }) => {
                    for &(token, _) in released {
                        st.release_handle(owner, token);
                    }
                }
                Phase2cAction::Scope(ScopeEvent::LayersCleared { owner, name, .. }) => {
                    let affected: Vec<u32> = st.form_layers.keys().copied().collect();
                    for form_id in affected {
                        let mut changed = false;
                        if let Some(entries) = st.form_layers.get_mut(&form_id) {
                            let before = entries.len();
                            entries.retain(|e| !(&e.owner == owner && &e.name == name));
                            changed = entries.len() != before;
                            if entries.is_empty() {
                                st.form_layers.remove(&form_id);
                            }
                        }
                        if changed {
                            st.recompute_model_swap(form_id);
                            if st.form_layers.contains_key(&form_id) || st.runtime_forms.contains_key(&form_id) {
                                st.dirty_forms.insert(form_id);
                            } else {
                                st.removed_forms.insert(form_id);
                            }
                        }
                    }
                    for layers in st.aggression_layers.values_mut() {
                        layers.retain(|e| !(&e.owner == owner && &e.name == name));
                    }
                    for layers in st.confidence_layers.values_mut() {
                        layers.retain(|e| !(&e.owner == owner && &e.name == name));
                    }
                }
                Phase2cAction::Command(cmd) => match cmd {
                    Phase2cCommand::DefineRuntimeForm {
                        owner,
                        token,
                        form_id,
                        spec,
                    } => {
                        st.binding_meta.insert(
                            *form_id,
                            (
                                owner.mod_id.to_string(),
                                spec.key().to_string(),
                                spec.kind(),
                                spec.name().to_string(),
                                spec.clone_from(),
                            ),
                        );
                        st.runtime_forms.insert(
                            *form_id,
                            RuntimeFormRecord {
                                owner: owner.clone(),
                                token: *token,
                                form_id: *form_id,
                                spec: spec.clone(),
                            },
                        );
                        st.removed_forms.remove(form_id);
                        st.dirty_forms.insert(*form_id);
                    }
                    Phase2cCommand::SpawnWorldRef {
                        owner,
                        token,
                        ref_id,
                        spec,
                    } => {
                        // If the base is a runtime world object with a `.glb`/`procedural:*` model,
                        // register its visual immediately for `codemod_content.rs`.
                        let visual_model = st.runtime_forms.get(&spec.base).and_then(|rf| {
                            if let RuntimeFormSpec::WorldObject(wo) = &rf.spec {
                                wo.model.clone()
                            } else {
                                None
                            }
                        });
                        if let Some(model_asset) = visual_model {
                            st.runtime_visuals.insert(
                                *ref_id,
                                ModelVisualEntry {
                                    mod_id: owner.mod_id.to_string(),
                                    model_asset,
                                    position: spec.position,
                                    rotation: spec.rotation,
                                    scale: spec.scale,
                                },
                            );
                            st.visual_epoch = st.visual_epoch.wrapping_add(1);
                        }
                        st.spawned_refs.insert(
                            *ref_id,
                            SpawnedRefRecord {
                                owner: owner.clone(),
                                token: *token,
                                ref_id: *ref_id,
                                world_ref_id: None,
                                spec: *spec,
                                applied_in_world: false,
                            },
                        );
                    }
                    Phase2cCommand::InjectLeveledItem {
                        owner,
                        token,
                        list_id,
                        item,
                        level,
                        count,
                    } => {
                        let rec = LeveledInjectionRecord {
                            owner: owner.clone(),
                            token: *token,
                            is_actor: false,
                            list_id: *list_id,
                            target_id: *item,
                            level: *level,
                            count: *count,
                        };
                        st.leveled_injections.insert(token.get(), rec.clone());
                        st.dirty_leveled_add.push(rec);
                    }
                    Phase2cCommand::InjectLeveledActor {
                        owner,
                        token,
                        list_id,
                        actor_base,
                        level,
                        count,
                    } => {
                        let rec = LeveledInjectionRecord {
                            owner: owner.clone(),
                            token: *token,
                            is_actor: true,
                            list_id: *list_id,
                            target_id: *actor_base,
                            level: *level,
                            count: *count,
                        };
                        st.leveled_injections.insert(token.get(), rec.clone());
                        st.dirty_leveled_add.push(rec);
                    }
                    Phase2cCommand::PatchFormLayer {
                        owner,
                        load_ordinal,
                        form_id,
                        name,
                        priority,
                        weight,
                        mode,
                        patch,
                    } => {
                        let entries = st.form_layers.entry(*form_id).or_default();
                        entries.retain(|e| !(&e.owner == owner && &e.name == name));
                        entries.push(FormLayerEntry {
                            owner: owner.clone(),
                            load_ordinal: *load_ordinal,
                            name: name.clone(),
                            priority: *priority,
                            weight: *weight,
                            mode: *mode,
                            patch: patch.clone(),
                        });
                        st.recompute_model_swap(*form_id);
                        st.removed_forms.remove(form_id);
                        st.dirty_forms.insert(*form_id);
                    }
                    Phase2cCommand::ClearFormLayer { owner, name } => {
                        let affected: Vec<u32> = st.form_layers.keys().copied().collect();
                        for form_id in affected {
                            let mut changed = false;
                            if let Some(entries) = st.form_layers.get_mut(&form_id) {
                                let before = entries.len();
                                entries.retain(|e| !(&e.owner == owner && &e.name == name));
                                changed = entries.len() != before;
                                if entries.is_empty() {
                                    st.form_layers.remove(&form_id);
                                }
                            }
                            if changed {
                                st.recompute_model_swap(form_id);
                                if st.form_layers.contains_key(&form_id)
                                    || st.runtime_forms.contains_key(&form_id)
                                {
                                    st.dirty_forms.insert(form_id);
                                } else {
                                    st.removed_forms.insert(form_id);
                                }
                            }
                        }
                    }
                    Phase2cCommand::SetAiOrder {
                        owner,
                        token,
                        actor,
                        order,
                    } => {
                        st.ai_orders.insert(
                            *actor,
                            AiOrderRecord {
                                owner: owner.clone(),
                                token: *token,
                                actor: *actor,
                                order: order.clone(),
                            },
                        );
                        st.pending_ai_set.push((*actor, token.get(), order.clone()));
                    }
                    Phase2cCommand::ClearAiOrders { actor, .. } => {
                        st.ai_orders.remove(actor);
                        st.pending_ai_clear.push(*actor);
                    }
                    Phase2cCommand::SetCompanion {
                        owner,
                        actor,
                        enabled,
                    } => {
                        if *enabled {
                            st.companions.insert(*actor, owner.clone());
                        } else {
                            st.companions.remove(actor);
                        }
                        st.pending_companions.push((*actor, *enabled));
                    }
                    Phase2cCommand::SetAggressionLayer {
                        owner,
                        load_ordinal,
                        actor,
                        name,
                        priority,
                        weight,
                        mode,
                        value,
                    } => {
                        let entries = st.aggression_layers.entry(*actor).or_default();
                        entries.retain(|e| !(&e.owner == owner && &e.name == name));
                        entries.push(StatLayerEntry {
                            owner: owner.clone(),
                            load_ordinal: *load_ordinal,
                            name: name.clone(),
                            priority: *priority,
                            weight: *weight,
                            mode: *mode,
                            value: *value,
                        });
                    }
                    Phase2cCommand::SetConfidenceLayer {
                        owner,
                        load_ordinal,
                        actor,
                        name,
                        priority,
                        weight,
                        mode,
                        value,
                    } => {
                        let entries = st.confidence_layers.entry(*actor).or_default();
                        entries.retain(|e| !(&e.owner == owner && &e.name == name));
                        entries.push(StatLayerEntry {
                            owner: owner.clone(),
                            load_ordinal: *load_ordinal,
                            name: name.clone(),
                            priority: *priority,
                            weight: *weight,
                            mode: *mode,
                            value: *value,
                        });
                    }
                    Phase2cCommand::RegisterEncounterSpawner { owner, token, spec } => {
                        st.spawners.insert(
                            token.get(),
                            EncounterSpawnerRecord {
                                owner: owner.clone(),
                                token: *token,
                                spec: spec.clone(),
                                spawned_refs: Vec::new(),
                                cooldown: 0.0,
                            },
                        );
                    }
                    Phase2cCommand::RegisterDialogueRoot {
                        owner,
                        token,
                        target,
                        node_id,
                        greeting,
                        choices,
                    } => {
                        st.dialogue_roots.insert(
                            token.get(),
                            DialogueRootEntry {
                                owner: owner.clone(),
                                token: *token,
                                target: *target,
                                node_id: node_id.clone(),
                                greeting: greeting.clone(),
                                choices: choices.clone(),
                            },
                        );
                    }
                    Phase2cCommand::OpenDialogue {
                        owner,
                        npc,
                        node_id,
                    } => {
                        st.pending_open_dialogue =
                            Some((owner.mod_id.to_string(), *npc, node_id.clone()));
                    }
                    Phase2cCommand::RegisterActivatorPrompt {
                        owner,
                        token,
                        target,
                        prompt_text,
                        verb,
                    } => {
                        st.activator_prompts.insert(
                            token.get(),
                            ActivatorPromptEntry {
                                owner: owner.clone(),
                                token: *token,
                                target: *target,
                                prompt_text: prompt_text.clone(),
                                verb: verb.clone(),
                            },
                        );
                    }
                    Phase2cCommand::SayLine {
                        owner,
                        actor,
                        text,
                        audio_asset,
                        duration_secs,
                    } => {
                        st.pending_voice.push(CodemodVoiceRequest {
                            owner_mod_id: owner.mod_id.to_string(),
                            actor: *actor,
                            text: text.clone(),
                            audio_asset: audio_asset.clone(),
                            duration_secs: *duration_secs,
                        });
                    }
                },
            }
        }
    }
}

/// Format a native New Vegas skill / SPECIAL / Caps check badge (`[Speech 50/50]`,
/// `[Science 65]`, `[Caps 200]`) and evaluate whether the player currently passes it.
pub fn evaluate_dialogue_choice(
    choice: &DialogueChoice,
    game: &mut fnv_game::game::Game<'_>,
) -> EvaluatedDialogueChoice {
    let Some(check) = choice.check else {
        return EvaluatedDialogueChoice {
            id: choice.id.clone(),
            label: choice.text.clone(),
            check_passed: true,
            has_check: false,
            goodbye: choice.goodbye,
        };
    };
    let (badge, passed) = match check {
        DialogueCheck::Skill { av, threshold } => {
            let have = fnv_game::functions::actor_value(game, FormId::PLAYER_REF, av)
                .unwrap_or(0.0)
                .floor()
                .max(0.0) as u32;
            let name = av_display_name(av);
            let ok = have >= threshold;
            let tag = if ok {
                format!("[{name} {threshold}]")
            } else {
                format!("[{name} {have}/{threshold}]")
            };
            (tag, ok)
        }
        DialogueCheck::Special { av, threshold } => {
            let have = fnv_game::functions::actor_value(game, FormId::PLAYER_REF, av)
                .unwrap_or(0.0)
                .floor()
                .max(0.0) as u32;
            let name = av_display_name(av);
            let ok = have >= threshold;
            let tag = if ok {
                format!("[{name} {threshold}]")
            } else {
                format!("[{name} {have}/{threshold}]")
            };
            (tag, ok)
        }
        DialogueCheck::Caps(amount) => {
            let caps_form = FormId(0x0000_000F);
            let have = game
                .world
                .peek(FormId::PLAYER_REF)
                .and_then(|s| s.inventory.as_ref())
                .map_or(0u32, |inv| {
                    inv.iter()
                        .filter(|(id, _)| *id == caps_form)
                        .map(|(_, n)| n.max(0) as u32)
                        .sum()
                });
            let ok = have >= amount;
            let tag = if ok {
                format!("[Caps {amount}]")
            } else {
                format!("[Caps {have}/{amount}]")
            };
            (tag, ok)
        }
    };
    EvaluatedDialogueChoice {
        id: choice.id.clone(),
        label: format!("{badge}  {}", choice.text),
        check_passed: passed,
        has_check: true,
        goodbye: choice.goodbye,
    }
}

fn av_display_name(av: u16) -> &'static str {
    match av {
        5 => "Strength",
        6 => "Perception",
        7 => "Endurance",
        8 => "Charisma",
        9 => "Intelligence",
        10 => "Agility",
        11 => "Luck",
        32 => "Barter",
        34 => "Energy Weapons",
        35 => "Explosives",
        36 => "Lockpick",
        37 => "Medicine",
        38 => "Melee Weapons",
        39 => "Repair",
        40 => "Science",
        41 => "Guns",
        42 => "Sneak",
        43 => "Speech",
        44 => "Survival",
        45 => "Unarmed",
        _ => "Skill",
    }
}

fn fold_f32(base: f32, value: f32, weight: f32, mode: BlendMode) -> f32 {
    match mode {
        BlendMode::Add => base + weight * value,
        BlendMode::Multiply => base * (1.0 + weight * (value - 1.0)),
        BlendMode::Override => base + weight * (value - base),
    }
}

/// Compute a 30 Hz normalized amplitude envelope from decoded mono/stereo f32 PCM samples.
pub fn compute_pcm_envelope(samples: &[f32], sample_rate: u32, channels: u16) -> Vec<f32> {
    if samples.is_empty() || sample_rate == 0 || channels == 0 {
        return Vec::new();
    }
    let ch = usize::from(channels);
    let frames_per_bin = ((sample_rate as usize) / 30).max(1);
    let total_frames = samples.len() / ch;
    let mut out = Vec::with_capacity((total_frames / frames_per_bin).max(1));
    let mut i = 0;
    while i < total_frames {
        let end = (i + frames_per_bin).min(total_frames);
        let mut sum_sq = 0.0f32;
        let mut count = 0usize;
        for f in i..end {
            let s = samples[f * ch];
            sum_sq += s * s;
            count += 1;
        }
        let rms = if count > 0 {
            (sum_sq / count as f32).sqrt()
        } else {
            0.0
        };
        out.push((rms * 3.5).clamp(0.0, 1.0));
        i = end;
    }
    out
}

/// Apply pending Phase 2C form overlays, world ref spawns/despawns, leveled-list
/// injections, companion registrations, and `say-line` voice playback into live engine state.
#[allow(clippy::too_many_arguments)]
fn sync_phase2c_world(
    mut commands: Commands,
    time: Res<Time>,
    bridge: Res<Phase2cBridge>,
    mut sim: ResMut<crate::sim::SimState>,
    mut script: ResMut<crate::script::ScriptState>,
    combat: Option<Res<crate::combat::Combat>>,
    mut pcm_assets: Option<ResMut<Assets<crate::sfx::PcmSound>>>,
    bridge2a: Option<Res<crate::codemod_p2a::Phase2aBridge>>,
) {
    let dt = time.delta_secs().clamp(0.0, 0.25);
    bridge.tick_voices(dt);

    // 1. Apply dirty / removed forms and leveled injections into FormStore, GameData, CombatForms.
    let (dirty_forms, removed_forms, leveled_add, leveled_remove, spawns, despawns, companions, voices) = {
        let mut st = bridge.state.lock().unwrap_or_else(PoisonError::into_inner);
        let dirty: Vec<(u32, Option<RuntimeFormSpec>, Vec<FormLayerEntry>)> = std::mem::take(&mut st.dirty_forms)
            .into_iter()
            .map(|id| {
                let spec = st.runtime_forms.get(&id).map(|r| r.spec.clone());
                let mut layers = st.form_layers.get(&id).cloned().unwrap_or_default();
                layers.sort_by(|a, b| {
                    (a.priority, a.load_ordinal, &*a.owner.mod_id, a.name.as_str()).cmp(&(
                        b.priority,
                        b.load_ordinal,
                        &*b.owner.mod_id,
                        b.name.as_str(),
                    ))
                });
                (id, spec, layers)
            })
            .collect();
        let removed: Vec<u32> = std::mem::take(&mut st.removed_forms).into_iter().collect();
        let lv_add = std::mem::take(&mut st.dirty_leveled_add);
        let lv_rem = std::mem::take(&mut st.dirty_leveled_remove);
        let mut spawns = Vec::new();
        for rec in st.spawned_refs.values_mut() {
            if !rec.applied_in_world {
                rec.applied_in_world = true;
                spawns.push((rec.ref_id, rec.spec));
            }
        }
        let despawns = std::mem::take(&mut st.pending_despawn_refs);
        let companions = std::mem::take(&mut st.pending_companions);
        let voices = std::mem::take(&mut st.pending_voice);
        (dirty, removed, lv_add, lv_rem, spawns, despawns, companions, voices)
    };

    for id in removed_forms {
        let fid = FormId(id);
        sim.forms.remove_runtime_base(fid);
        if let Some(ref rt) = script.rt {
            rt.game.data.remove_runtime_form_meta(fid);
        }
        if let Some(ref c) = combat {
            c.forms.remove_runtime_form(fid);
        }
    }

    for (id, spec_opt, layers) in dirty_forms {
        let fid = FormId(id);
        // Build or clone BaseForm for `FormStore`.
        let mut base = if let Some(ref spec) = spec_opt {
            build_base_form(sim.forms, fid, spec)
        } else if let Some(existing) = sim.forms.bases.get(&fid) {
            existing.clone()
        } else {
            continue;
        };
        // Fold layered patches onto BaseForm (name, value, weight).
        for layer in &layers {
            if let Some(ref name) = layer.patch.name {
                base.name = Some(name.clone());
            }
            if let BaseData::Item(ref mut item) = base.data {
                if let Some(v) = layer.patch.value {
                    let cur = item.value.unwrap_or(0) as f32;
                    item.value = Some(fold_f32(cur, v as f32, layer.weight, layer.mode).max(0.0) as i32);
                }
                if let Some(w) = layer.patch.weight {
                    let cur = item.weight.unwrap_or(0.0);
                    item.weight = Some(fold_f32(cur, w, layer.weight, layer.mode).max(0.0));
                }
            }
        }
        let sig = base.sig;
        let edid = base.edid.clone();
        let full_name = base.name.clone();
        sim.forms.upsert_runtime_base(base);

        // Mirror metadata (and ActorDef for NPCs) into `GameData`.
        if let Some(ref rt) = script.rt {
            let actor_def = spec_opt.as_ref().and_then(|s| match s {
                RuntimeFormSpec::Npc(npc) => {
                    let mut def = npc
                        .clone_from
                        .and_then(|src| rt.game.data.actors.get(&FormId(src)).cloned())
                        .unwrap_or_default();
                    def.sig = *b"NPC_";
                    def.female = npc.female;
                    if let Some(race) = npc.race {
                        def.race = Some(FormId(race));
                    }
                    def.factions = npc
                        .factions
                        .iter()
                        .map(|f| (FormId(f.faction), f.rank))
                        .collect();
                    Some(def)
                }
                _ => None,
            });
            rt.game
                .data
                .upsert_runtime_form_meta(fid, sig, edid, full_name, actor_def);
            if let Some(RuntimeFormSpec::Npc(npc)) = &spec_opt {
                if let Some(src) = npc.clone_from {
                    rt.game.data.set_runtime_template_base(fid, src);
                }
            }
        }

        // Mirror WEAP / AMMO / ARMO stats + layered patches into `CombatForms`.
        if let Some(ref c) = combat {
            if sig == *b"WEAP" {
                let mut ws = spec_opt
                    .as_ref()
                    .and_then(|s| match s {
                        RuntimeFormSpec::Weapon(w) => w.clone_from.and_then(|src| c.forms.weapons.get(&FormId(src)).cloned()),
                        _ => None,
                    })
                    .or_else(|| c.forms.weapons.get(&fid).cloned())
                    .unwrap_or_default();
                if let Some(RuntimeFormSpec::Weapon(w)) = &spec_opt {
                    if let Some(d) = w.damage {
                        ws.base_damage = d.round().max(0.0) as i32;
                    }
                    if let Some(fr) = w.fire_rate {
                        ws.fire_rate = fr;
                    }
                    if let Some(sp) = w.spread {
                        ws.min_spread = sp;
                    }
                    if let Some(clip) = w.clip_size {
                        ws.clip_size = u32::from(clip);
                    }
                    if let Some(ammo) = w.ammo {
                        ws.ammo = Some(FormId(ammo));
                    }
                }
                for layer in &layers {
                    if let Some(d) = layer.patch.damage {
                        ws.base_damage = fold_f32(ws.base_damage as f32, d, layer.weight, layer.mode)
                            .round()
                            .max(0.0) as i32;
                    }
                    if let Some(fr) = layer.patch.fire_rate {
                        ws.fire_rate = fold_f32(ws.fire_rate, fr, layer.weight, layer.mode).max(0.05);
                    }
                    if let Some(sp) = layer.patch.spread {
                        ws.min_spread = fold_f32(ws.min_spread, sp, layer.weight, layer.mode).max(0.0);
                    }
                }
                c.forms.upsert_runtime_weapon(fid, ws);
            } else if sig == *b"ARMO" {
                let mut ar = spec_opt
                    .as_ref()
                    .and_then(|s| match s {
                        RuntimeFormSpec::Armor(a) => a.clone_from.and_then(|src| c.forms.armor.get(&FormId(src)).cloned()),
                        _ => None,
                    })
                    .or_else(|| c.forms.armor.get(&fid).cloned())
                    .unwrap_or_default();
                if let Some(RuntimeFormSpec::Armor(a)) = &spec_opt {
                    if let Some(dt) = a.dt {
                        ar.dt = dt;
                    }
                    if let Some(dr) = a.dr {
                        ar.dr_raw = (dr * 100.0).round() as i32;
                    }
                }
                for layer in &layers {
                    if let Some(dt) = layer.patch.dt {
                        ar.dt = fold_f32(ar.dt, dt, layer.weight, layer.mode).max(0.0);
                    }
                    if let Some(dr) = layer.patch.dr {
                        let cur_dr = ar.dr_raw as f32 / 100.0;
                        ar.dr_raw = (fold_f32(cur_dr, dr, layer.weight, layer.mode).clamp(0.0, 100.0) * 100.0).round() as i32;
                    }
                }
                c.forms.upsert_runtime_armor(fid, ar);
            }
        }
    }

    // 2. Apply leveled-list injections & removals.
    for (tok, is_actor) in leveled_remove {
        if is_actor {
            if let Some(ref rt) = script.rt {
                rt.game.data.remove_runtime_leveled_actor(tok);
            }
        } else {
            sim.forms.remove_runtime_leveled_item(tok);
        }
    }
    for rec in leveled_add {
        if rec.is_actor {
            if let Some(ref rt) = script.rt {
                rt.game.data.add_runtime_leveled_actor(
                    FormId(rec.list_id),
                    rec.token.get(),
                    FormId(rec.target_id),
                    rec.level,
                    rec.count,
                );
            }
        } else {
            sim.forms.add_runtime_leveled_item(
                FormId(rec.list_id),
                rec.token.get(),
                LeveledEntry {
                    item: FormId(rec.target_id),
                    level: rec.level,
                    count: rec.count,
                    condition: None,
                },
            );
        }
    }

    // 3. Apply world spawns, despawns, and companion registrations.
    if let Some(rt) = script.rt.as_mut() {
        crate::script::with_world(rt, &mut sim, |rt| {
            let player_cell = rt.game.world.peek(FormId::PLAYER_REF).and_then(|s| s.cell);
            for (ref_id, spec) in spawns {
                let cell = spec.cell.map(FormId).or(player_cell);
                if let Ok(actual) = rt.game.create_at(FormId(spec.base), cell, spec.position, spec.rotation) {
                    let mut st = bridge.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(rec) = st.spawned_refs.get_mut(&ref_id) {
                        rec.world_ref_id = Some(actual.0);
                    }
                    st.bridge_to_world.insert(ref_id, actual.0);
                    if let Some(vis) = st.runtime_visuals.remove(&ref_id) {
                        st.runtime_visuals.insert(actual.0, vis);
                        st.visual_epoch = st.visual_epoch.wrapping_add(1);
                    }
                }
            }
            for ref_id in despawns {
                let _ = rt.game.world.set_enabled(FormId(ref_id), false);
            }
            for (actor, enabled) in companions {
                let live = bridge.resolve_world_ref(actor);
                rt.game.set_mod_companion(FormId(live), enabled);
            }
        });
    }

    // 4. Play any queued `say-line` voice clips + compute PCM amplitude envelope for `lips.rs`.
    for req in voices {
        let mut envelope = Vec::new();
        if let (Some(ref asset_path), Some(ref b2a)) = (&req.audio_asset, &bridge2a) {
            if let Ok(bytes) = b2a.read_mod_asset(
                &req.owner_mod_id,
                asset_path,
                &[".wav", ".ogg"],
                crate::codemod_p2a::MAX_MOD_ASSET_BYTES,
            ) {
                let decoded = if asset_path.to_ascii_lowercase().ends_with(".wav") {
                    crate::sfx::PcmSound::from_wav(&bytes)
                } else {
                    crate::sfx::PcmSound::from_encoded(bytes)
                };
                if let Ok(pcm) = decoded {
                    envelope = pcm.pcm_envelope_30hz();
                    if let Some(ref mut assets) = pcm_assets {
                        let handle = assets.add(pcm);
                        commands.spawn((
                            bevy::audio::AudioPlayer(handle),
                            bevy::audio::PlaybackSettings {
                                mode: bevy::audio::PlaybackMode::Despawn,
                                ..default()
                            },
                            crate::audio_out::SoundCategory::Voice,
                        ));
                    }
                }
            }
        }
        bridge.push_active_voice(req.actor, req.text, req.duration_secs, envelope);
    }
}

fn build_base_form(forms: &fnv_sim::FormStore, id: FormId, spec: &RuntimeFormSpec) -> BaseForm {
    if let Some(clone_from) = spec.clone_from() {
        if let Some(src) = forms.bases.get(&FormId(clone_from)) {
            let mut b = src.clone();
            b.id = id;
            b.edid = Some(spec.key().to_string());
            b.name = Some(spec.name().to_string());
            apply_spec_to_base_form(&mut b, spec);
            return b;
        }
    }
    let data = match spec {
        RuntimeFormSpec::Weapon(w) => {
            BaseData::Item(Item::minimal(ItemKind::Weapon, w.value.map(|v| v as i32), Some(w.weight.unwrap_or(2.0))))
        }
        RuntimeFormSpec::Ammo(a) => {
            BaseData::Item(Item::minimal(ItemKind::Ammo, a.value.map(|v| v as i32), Some(a.weight.unwrap_or(0.0))))
        }
        RuntimeFormSpec::Armor(a) => {
            BaseData::Item(Item::minimal(ItemKind::Armor, a.value.map(|v| v as i32), Some(a.weight.unwrap_or(5.0))))
        }
        RuntimeFormSpec::Consumable(c) => {
            BaseData::Item(Item::minimal(ItemKind::Aid, c.value.map(|v| v as i32), Some(c.weight.unwrap_or(0.5))))
        }
        RuntimeFormSpec::Misc(m) => {
            BaseData::Item(Item::minimal(ItemKind::Misc, m.value.map(|v| v as i32), Some(m.weight.unwrap_or(1.0))))
        }
        RuntimeFormSpec::Npc(n) => BaseData::Actor(fnv_sim::forms::ActorBase {
            entries: n
                .inventory
                .iter()
                .map(|i| Entry::new(FormId(i.item), i.count as i32))
                .collect(),
            attributes: None,
        }),
        RuntimeFormSpec::WorldObject(wo) => match wo.kind {
            fnv_codemod::phase2c::WorldObjectKind::Activator
            | fnv_codemod::phase2c::WorldObjectKind::Static
            | fnv_codemod::phase2c::WorldObjectKind::Light => BaseData::Activator,
            fnv_codemod::phase2c::WorldObjectKind::Container => {
                BaseData::Container(fnv_sim::forms::Container {
                    respawns: false,
                    entries: Vec::new(),
                })
            }
        },
        RuntimeFormSpec::Perk(_) | RuntimeFormSpec::Faction(_) => BaseData::Activator,
    };
    BaseForm {
        id,
        sig: spec.kind().sig(),
        edid: Some(spec.key().to_string()),
        name: Some(spec.name().to_string()),
        script: None,
        prompt: None,
        voice_filter: false,
        data,
    }
}

fn apply_spec_to_base_form(base: &mut BaseForm, spec: &RuntimeFormSpec) {
    match spec {
        RuntimeFormSpec::Weapon(w) => {
            if let BaseData::Item(ref mut item) = base.data {
                if let Some(v) = w.value {
                    item.value = Some(v as i32);
                }
                if let Some(wt) = w.weight {
                    item.weight = Some(wt);
                }
            }
        }
        RuntimeFormSpec::Ammo(a) => {
            if let BaseData::Item(ref mut item) = base.data {
                if let Some(v) = a.value {
                    item.value = Some(v as i32);
                }
                if let Some(wt) = a.weight {
                    item.weight = Some(wt);
                }
            }
        }
        RuntimeFormSpec::Armor(a) => {
            if let BaseData::Item(ref mut item) = base.data {
                if let Some(v) = a.value {
                    item.value = Some(v as i32);
                }
                if let Some(wt) = a.weight {
                    item.weight = Some(wt);
                }
            }
        }
        RuntimeFormSpec::Consumable(c) => {
            if let BaseData::Item(ref mut item) = base.data {
                if let Some(v) = c.value {
                    item.value = Some(v as i32);
                }
                if let Some(wt) = c.weight {
                    item.weight = Some(wt);
                }
            }
        }
        RuntimeFormSpec::Misc(m) => {
            if let BaseData::Item(ref mut item) = base.data {
                if let Some(v) = m.value {
                    item.value = Some(v as i32);
                }
                if let Some(wt) = m.weight {
                    item.weight = Some(wt);
                }
            }
        }
        _ => {}
    }
}

/// Process pending `open-dialogue` calls, keyboard/click choice selection, and
/// `on-dialogue-choice` responses for Code Mods 0.2 programmatic dialogue.
#[allow(clippy::too_many_arguments)]
fn codemod_dialogue_input(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    bridge: Res<Phase2cBridge>,
    mut sim: ResMut<crate::sim::SimState>,
    mut script: ResMut<crate::script::ScriptState>,
    mut menu: ResMut<crate::dialogue_menu::DialogueMenu>,
    clicks: Query<(&crate::ui_pointer::PointerState, &crate::dialogue::ChoiceButton), Changed<crate::ui_pointer::PointerState>>,
) {
    let dt = time.delta_secs().clamp(0.0, 0.25);
    // 1. Open any pending `open-dialogue(npc, node_id)` request.
    if let Some((owner_mod_id, npc, node_id)) = bridge.take_pending_open_dialogue() {
        let world_npc = bridge.resolve_world_ref(npc);
        let base_id = sim.base_of(world_npc).or_else(|| sim.base_of(npc)).map(|f| f.0);
        if let Some(root) = bridge.find_dialogue_root(npc, base_id, Some(&node_id))
            .or_else(|| bridge.find_dialogue_root(world_npc, base_id, Some(&node_id)))
            .or_else(|| bridge.find_dialogue_root(npc, base_id, None))
            .or_else(|| bridge.find_dialogue_root(world_npc, base_id, None))
        {
            if let Some(rt) = script.rt.as_mut() {
                let speaker_name = base_id
                    .and_then(|b| sim.name(FormId(b)).map(|s| s.to_string()))
                    .unwrap_or_else(|| format!("0x{npc:08X}"));
                let evaluated = crate::script::with_world(rt, &mut sim, |rt| {
                    root.choices
                        .iter()
                        .map(|c| evaluate_dialogue_choice(c, &mut rt.game))
                        .collect::<Vec<_>>()
                });
                bridge.set_active_dialogue(Some(ActiveCodemodDialogue {
                    owner_mod_id,
                    npc,
                    speaker_name,
                    node_id: root.node_id,
                    line_text: Some(root.greeting),
                    line_remaining: 0.0,
                    choices: evaluated,
                    selected: 0,
                    close_after_line: false,
                }));
            }
        }
    }

    let Some(mut active) = bridge.active_dialogue() else {
        return;
    };

    // 2. Advance spoken line timer if a voiced response line is playing.
    if active.line_remaining > 0.0 {
        active.line_remaining = (active.line_remaining - dt).max(0.0);
        if active.line_remaining <= 0.0 {
            if active.close_after_line {
                bridge.set_active_dialogue(None);
                menu.view = None;
                return;
            }
            active.line_text = None;
        }
        bridge.set_active_dialogue(Some(active));
        return;
    }

    // 3. Handle Escape / Tab to close, Up/Down to navigate, Enter/Space or click to pick.
    if keys.just_pressed(KeyCode::Escape) || keys.just_pressed(KeyCode::Tab) {
        bridge.set_active_dialogue(None);
        menu.view = None;
        return;
    }
    let count = active.choices.len();
    if count > 0 {
        if keys.just_pressed(KeyCode::ArrowUp) || keys.just_pressed(KeyCode::KeyW) {
            active.selected = active.selected.saturating_sub(1);
        }
        if keys.just_pressed(KeyCode::ArrowDown) || keys.just_pressed(KeyCode::KeyS) {
            active.selected = (active.selected + 1).min(count - 1);
        }
    }
    let mut picked: Option<usize> = None;
    for (ptr, btn) in &clicks {
        if *ptr == crate::ui_pointer::PointerState::Pressed && btn.0 < count {
            picked = Some(btn.0);
        }
    }
    if picked.is_none()
        && count > 0
        && (keys.just_pressed(KeyCode::Enter)
            || keys.just_pressed(KeyCode::NumpadEnter)
            || keys.just_pressed(KeyCode::Space))
    {
        picked = Some(active.selected);
    }

    if let Some(idx) = picked {
        let choice = active.choices[idx].clone();
        if choice.goodbye {
            bridge.set_active_dialogue(None);
            menu.view = None;
            return;
        }
        let event = fnv_codemod::phase2c::DialogueChoiceEvent {
            npc: active.npc,
            node_id: active.node_id.clone(),
            choice_id: choice.id.clone(),
            check_passed: choice.check_passed,
        };
        let resp: Option<DialogueResponse> = script.rt.as_mut().and_then(|rt| {
            crate::codemods::run_dialogue_choice(rt, &mut sim, &active.owner_mod_id, &event)
        });
        if let Some(resp) = resp {
            if !resp.text.is_empty() && resp.duration_secs > 0.0 {
                let mut st = bridge.state.lock().unwrap_or_else(PoisonError::into_inner);
                st.pending_voice.push(CodemodVoiceRequest {
                    owner_mod_id: active.owner_mod_id.clone(),
                    actor: active.npc,
                    text: resp.text.clone(),
                    audio_asset: resp.audio_asset.clone(),
                    duration_secs: resp.duration_secs,
                });
            }
            if resp.close && resp.duration_secs <= 0.0 {
                bridge.set_active_dialogue(None);
                menu.view = None;
                return;
            }
            let evaluated = script.rt.as_mut().map(|rt| {
                crate::script::with_world(rt, &mut sim, |rt| {
                    resp.choices
                        .iter()
                        .map(|c| evaluate_dialogue_choice(c, &mut rt.game))
                        .collect::<Vec<_>>()
                })
            }).unwrap_or_default();
            active.node_id = if resp.next_node_id.is_empty() {
                active.node_id
            } else {
                resp.next_node_id
            };
            active.line_text = (!resp.text.is_empty()).then_some(resp.text);
            active.line_remaining = resp.duration_secs.max(0.0);
            active.choices = evaluated;
            active.selected = 0;
            active.close_after_line = resp.close;
            bridge.set_active_dialogue(Some(active));
        } else {
            bridge.set_active_dialogue(None);
            menu.view = None;
        }
    } else {
        bridge.set_active_dialogue(Some(active));
    }
}

/// Publish the active programmatic dialogue into `DialogueMenu` right before `DrawMenu`
/// so it draws with native NVForever fonts, red check-failure frames, and `[Tab] Goodbye`.
fn codemod_dialogue_draw(
    bridge: Res<Phase2cBridge>,
    mut menu: ResMut<crate::dialogue_menu::DialogueMenu>,
) {
    let Some(active) = bridge.active_dialogue() else {
        return;
    };
    let speaking = active.line_remaining > 0.0;
    let choices = if speaking {
        Vec::new()
    } else {
        active
            .choices
            .iter()
            .map(|c| crate::dialogue_menu::ChoiceRow {
                label: c.label.clone(),
                darkened: false,
                short: c.has_check && !c.check_passed,
            })
            .collect()
    };
    let goodbye = active.choices.iter().any(|c| c.goodbye);
    menu.selected = active.selected.min(choices.len().saturating_sub(1));
    menu.view = Some(crate::dialogue_menu::MenuView {
        speaker: active.speaker_name,
        line: if speaking { active.line_text } else { None },
        choices,
        goodbye,
    });
}

pub struct Phase2cPlugin;

impl Plugin for Phase2cPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Phase2cBridge>()
            .add_systems(
                Update,
                (sync_phase2c_world, codemod_dialogue_input)
                    .chain()
                    .in_set(crate::PlaySet::Scripts)
                    .run_if(in_state(crate::PlayState::Playing)),
            )
            .add_systems(
                Update,
                codemod_dialogue_draw
                    .in_set(crate::PlaySet::Ui)
                    .before(crate::dialogue_menu::DrawMenu),
            );
    }
}
