//! Code Mods `0.5` (`0.5.4`) per-mod runtime profiling, resource budget tracking,
//! and cross-mod conflict/usage diagnostics for the F8 DevTools overlay.

use super::jobs::{HostJobSnapshot, OwnerJobMetrics, MAX_HOST_JOBS_GLOBAL, MAX_HOST_JOBS_PER_OWNER};
use crate::modifiers::{LayerQuotas, OwnerScope, TierKind};
use crate::owned_handles::{HandleKind, HandleQuotas};
use crate::phase3d::{MAX_EXPORTS_PER_MOD, MAX_SUBSCRIPTIONS_PER_MOD};
use crate::phase3g::{InteropInspectorSnapshot, ModRuntimeStatus, TELEMETRY_WINDOW_SAMPLES};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Budget utilization threshold (`80%`) above which F8 surfaces a pressure warning.
pub const BUDGET_WARNING_PCT: f64 = 0.80;

/// Classification of a single gameplay guest call at the execution boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallKind {
    Tick,
    Event,
    Hook,
    Function,
    Interop,
    Config,
    Shutdown,
    Other,
}

/// Read-only per-tier execution metrics exported to F8 Profiler & Diagnostics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TierMetricSnapshot {
    pub active: bool,
    pub faulted: bool,
    pub calls: u64,
    pub last_us: f64,
    pub avg_us: f64,
    pub peak_us: f64,
    pub last_fuel: u64,
    pub frame_fuel: u64,
    pub total_fuel: u64,
    pub overruns: u64,
}

/// Rolling timing & guest fuel tracker for one execution tier of a mod.
#[derive(Clone, Debug)]
pub struct TierMetricTracker {
    samples_us: VecDeque<f64>,
    sum_us: f64,
    pub calls: u64,
    pub last_us: f64,
    pub peak_us: f64,
    pub last_fuel: u64,
    pub frame_fuel: u64,
    pub last_frame_fuel: u64,
    pub total_fuel: u64,
    pub overruns: u64,
}

impl Default for TierMetricTracker {
    fn default() -> Self {
        Self {
            samples_us: VecDeque::with_capacity(TELEMETRY_WINDOW_SAMPLES),
            sum_us: 0.0,
            calls: 0,
            last_us: 0.0,
            peak_us: 0.0,
            last_fuel: 0,
            frame_fuel: 0,
            last_frame_fuel: 0,
            total_fuel: 0,
            overruns: 0,
        }
    }
}

impl TierMetricTracker {
    pub fn record(&mut self, elapsed_us: f64, fuel_used: u64, overrun: bool) {
        let elapsed_us = if elapsed_us.is_finite() && elapsed_us >= 0.0 {
            elapsed_us
        } else {
            0.0
        };
        if self.samples_us.len() >= TELEMETRY_WINDOW_SAMPLES {
            if let Some(old) = self.samples_us.pop_front() {
                self.sum_us = (self.sum_us - old).max(0.0);
            }
        }
        self.samples_us.push_back(elapsed_us);
        self.sum_us += elapsed_us;
        self.calls = self.calls.saturating_add(1);
        self.last_us = elapsed_us;
        if elapsed_us > self.peak_us {
            self.peak_us = elapsed_us;
        }
        self.last_fuel = fuel_used;
        self.frame_fuel = self.frame_fuel.saturating_add(fuel_used);
        self.total_fuel = self.total_fuel.saturating_add(fuel_used);
        if overrun {
            self.overruns = self.overruns.saturating_add(1);
        }
    }

    pub fn begin_frame(&mut self) {
        self.last_frame_fuel = self.frame_fuel;
        self.frame_fuel = 0;
    }

    pub fn avg_us(&self) -> f64 {
        if self.samples_us.is_empty() {
            0.0
        } else {
            self.sum_us / (self.samples_us.len() as f64)
        }
    }

    pub fn display_frame_fuel(&self) -> u64 {
        if self.frame_fuel > 0 {
            self.frame_fuel
        } else {
            self.last_frame_fuel
        }
    }

    pub fn snapshot(&self, active: bool, faulted: bool) -> TierMetricSnapshot {
        TierMetricSnapshot {
            active,
            faulted,
            calls: self.calls,
            last_us: self.last_us,
            avg_us: self.avg_us(),
            peak_us: self.peak_us,
            last_fuel: self.last_fuel,
            frame_fuel: self.display_frame_fuel(),
            total_fuel: self.total_fuel,
            overruns: self.overruns,
        }
    }
}

/// Complete per-mod multi-tier profiler maintained inside `RunningMod`.
#[derive(Clone, Debug, Default)]
pub struct ModProfilingTracker {
    pub gameplay: TierMetricTracker,
    pub visual: TierMetricTracker,
    pub audio: TierMetricTracker,
    pub motion: TierMetricTracker,
    pub init_us: f64,
    pub init_fuel: u64,
    pub hook_calls: u64,
    pub function_calls: u64,
    pub interop_calls: u64,
    pub fuel_throttled_frames: u64,
}

impl ModProfilingTracker {
    pub fn reset_for_reload(&mut self, init_us: f64, init_fuel: u64) {
        *self = Self {
            init_us,
            init_fuel,
            ..Self::default()
        };
    }

    pub fn begin_frame(&mut self) {
        self.gameplay.begin_frame();
        self.visual.begin_frame();
        self.audio.begin_frame();
        self.motion.begin_frame();
    }

    pub fn record_gameplay(&mut self, elapsed_us: f64, fuel_used: u64, kind: CallKind) {
        self.gameplay.record(elapsed_us, fuel_used, false);
        match kind {
            CallKind::Hook => self.hook_calls = self.hook_calls.saturating_add(1),
            CallKind::Function => self.function_calls = self.function_calls.saturating_add(1),
            CallKind::Interop => self.interop_calls = self.interop_calls.saturating_add(1),
            _ => {}
        }
    }

    pub fn record_visual(&mut self, elapsed_us: f64, fuel_used: u64, faulted: bool) {
        self.visual.record(elapsed_us, fuel_used, faulted);
    }

    pub fn record_audio(&mut self, elapsed_us: f64, fuel_used: u64, faulted: bool) {
        self.audio.record(elapsed_us, fuel_used, faulted);
    }

    pub fn record_motion(&mut self, elapsed_us: f64, fuel_used: u64, overrun: bool) {
        self.motion.record(elapsed_us, fuel_used, overrun);
    }

    pub fn record_fuel_throttle(&mut self) {
        self.fuel_throttled_frames = self.fuel_throttled_frames.saturating_add(1);
    }
}

/// Severity of a cross-mod or budget diagnostic entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Conflict,
}

impl DiagnosticSeverity {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warning => "WARN",
            Self::Conflict => "CONFLICT",
        }
    }
}

/// Category of cross-mod conflict or resource pressure diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DiagnosticCategory {
    ModifierOverlap,
    HookChain,
    ActorClaim,
    AudioCategory,
    InteropMissingPublisher,
    BudgetPressure,
    Fault,
}

impl DiagnosticCategory {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ModifierOverlap => "Modifier",
            Self::HookChain => "Hook Chain",
            Self::ActorClaim => "Actor Claim",
            Self::AudioCategory => "Audio",
            Self::InteropMissingPublisher => "Interop",
            Self::BudgetPressure => "Budget",
            Self::Fault => "Fault",
        }
    }
}

/// One cross-mod contention or resource-budget diagnostic shown in F8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrossModDiagnostic {
    pub severity: DiagnosticSeverity,
    pub category: DiagnosticCategory,
    pub resource: String,
    pub involved_mods: Vec<String>,
    pub winner_mod_id: Option<String>,
    pub summary: String,
}

/// Per-mod resource budget, tier telemetry, job usage, and conflict summary.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModResourceBudgetSnapshot {
    pub mod_id: String,
    pub name: String,
    pub status: ModRuntimeStatusSnapshot,
    pub memory_used_bytes: usize,
    pub memory_cap_bytes: usize,
    pub storage_bytes: usize,
    pub storage_cap_bytes: usize,
    pub owned_handles: usize,
    pub owned_handles_cap: usize,
    pub modifier_layers: usize,
    pub modifier_layers_cap: usize,
    pub event_filters: usize,
    pub event_filters_cap: usize,
    pub interop_exports: usize,
    pub interop_exports_cap: usize,
    pub interop_subscriptions: usize,
    pub interop_subscriptions_cap: usize,
    pub active_jobs: usize,
    pub active_jobs_cap: usize,
    pub frame_fuel_used: u64,
    pub frame_fuel_cap: u64,
    pub frame_fuel_remaining: u64,
    pub gameplay: TierMetricSnapshot,
    pub visual: TierMetricSnapshot,
    pub audio: TierMetricSnapshot,
    pub motion: TierMetricSnapshot,
    pub jobs: OwnerJobMetrics,
    pub registered_hooks: Vec<String>,
    pub init_us: f64,
    pub init_fuel: u64,
    pub hook_calls: u64,
    pub function_calls: u64,
    pub interop_calls: u64,
    pub fuel_throttled_frames: u64,
    pub conflict_count: usize,
    pub warning_count: usize,
}

/// Simplified status enum mirroring `ModRuntimeStatus` without circular deps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ModRuntimeStatusSnapshot {
    #[default]
    Active,
    Faulted(String),
    Disabled(String),
}

impl From<&ModRuntimeStatus> for ModRuntimeStatusSnapshot {
    fn from(s: &ModRuntimeStatus) -> Self {
        match s {
            ModRuntimeStatus::Active => Self::Active,
            ModRuntimeStatus::Faulted(r) => Self::Faulted(r.clone()),
            ModRuntimeStatus::Disabled(r) => Self::Disabled(r.clone()),
        }
    }
}

/// Aggregate session-wide resource totals across all loaded code mods.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlobalBudgetTotals {
    pub total_mods: usize,
    pub active_mods: usize,
    pub faulted_mods: usize,
    pub memory_used_bytes: usize,
    pub memory_cap_bytes: usize,
    pub storage_bytes: usize,
    pub owned_handles: usize,
    pub owned_handles_cap: usize,
    pub modifier_layers: usize,
    pub modifier_layers_cap: usize,
    pub active_jobs: usize,
    pub active_jobs_cap: usize,
    pub total_frame_fuel_used: u64,
    pub total_frame_us: f64,
    pub total_conflicts: usize,
    pub total_warnings: usize,
}

/// Complete 0.5.4 profiling, resource budget, job, and cross-mod diagnostics
/// snapshot carried on `DevToolsSnapshot` to F8.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeDiagnosticsSnapshot {
    pub totals: GlobalBudgetTotals,
    pub mods: Vec<ModResourceBudgetSnapshot>,
    pub diagnostics: Vec<CrossModDiagnostic>,
    pub active_jobs: Vec<HostJobSnapshot>,
}

/// Raw per-mod input gathered from `RunningMod` and `ScopeState` to build diagnostics.
pub(super) struct ModDiagInput {
    pub mod_id: String,
    pub name: String,
    pub load_ordinal: usize,
    pub status: ModRuntimeStatusSnapshot,
    pub memory_used_bytes: usize,
    pub memory_cap_bytes: usize,
    pub storage_bytes: usize,
    pub storage_cap_bytes: usize,
    pub event_filters: usize,
    pub event_filters_cap: usize,
    pub frame_fuel_used: u64,
    pub frame_fuel_cap: u64,
    pub frame_fuel_remaining: u64,
    pub gameplay: TierMetricSnapshot,
    pub visual: TierMetricSnapshot,
    pub audio: TierMetricSnapshot,
    pub motion: TierMetricSnapshot,
    pub jobs: OwnerJobMetrics,
    pub hooks_mask: u8,
    pub audio_hook_registered: bool,
    pub audio_categories: BTreeSet<String>,
    pub init_us: f64,
    pub init_fuel: u64,
    pub hook_calls: u64,
    pub function_calls: u64,
    pub interop_calls: u64,
    pub fuel_throttled_frames: u64,
    pub owner: Option<OwnerScope>,
}

const HOOK_NAMES: [&str; 6] = [
    "damage",
    "hit-chance",
    "barter-price",
    "xp-reward",
    "loot-roll",
    "fall-damage",
];

fn hook_names_from_mask(mask: u8) -> Vec<String> {
    HOOK_NAMES
        .iter()
        .enumerate()
        .filter(|&(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, name)| (*name).to_owned())
        .collect()
}

/// Build [`RuntimeDiagnosticsSnapshot`] deterministically from host state and scope registries.
pub(super) fn build_runtime_diagnostics(
    mod_inputs: Vec<ModDiagInput>,
    scope: &super::ownership::ScopeState,
    interop: &InteropInspectorSnapshot,
    active_jobs: Vec<HostJobSnapshot>,
) -> RuntimeDiagnosticsSnapshot {
    let layer_quotas = LayerQuotas::default();
    let handle_quotas = HandleQuotas::default();

    let mut export_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (mod_id, _, _) in &interop.exports {
        *export_counts.entry(mod_id.as_str()).or_default() += 1;
    }
    let mut sub_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for (sub_mod, _, _) in &interop.subscriptions {
        *sub_counts.entry(sub_mod.as_str()).or_default() += 1;
    }

    let mut diagnostics: Vec<CrossModDiagnostic> = Vec::new();
    let mut active_mod_ids: BTreeSet<String> = BTreeSet::new();
    let mut load_ordinals: BTreeMap<String, usize> = BTreeMap::new();

    for m in &mod_inputs {
        load_ordinals.insert(m.mod_id.clone(), m.load_ordinal);
        if matches!(m.status, ModRuntimeStatusSnapshot::Active) {
            active_mod_ids.insert(m.mod_id.clone());
        }
    }

    // 1. Modifier layer overlap & Override shadowing.
    type Layer<'a> = (&'a str, &'a str, i32, f32, bool);
    let mut layers_by_target: BTreeMap<&str, Vec<Layer<'_>>> = BTreeMap::new();
    for (target, id, entry) in scope.layers().iter_all() {
        let is_override = matches!(entry.layer.mode, crate::modifiers::BlendMode::Override);
        layers_by_target.entry(target.as_str()).or_default().push((
            id.owner.mod_id.as_ref(),
            id.name.as_str(),
            entry.layer.priority,
            entry.layer.weight,
            is_override,
        ));
    }
    for (target, mut entries) in layers_by_target {
        let distinct_mods: BTreeSet<&str> = entries.iter().map(|(m, _, _, _, _)| *m).collect();
        if distinct_mods.len() < 2 {
            continue;
        }
        entries.sort_by(|a, b| {
            let ord_a = load_ordinals.get(a.0).copied().unwrap_or(usize::MAX);
            let ord_b = load_ordinals.get(b.0).copied().unwrap_or(usize::MAX);
            (a.2, ord_a, a.0, a.1).cmp(&(b.2, ord_b, b.0, b.1))
        });
        let winner = entries.last().expect("non-empty entries");
        let full_override = winner.4 && winner.3 >= 0.999;
        let involved: Vec<String> = distinct_mods.into_iter().map(str::to_owned).collect();
        let severity = if full_override {
            DiagnosticSeverity::Conflict
        } else {
            DiagnosticSeverity::Info
        };
        let summary = if full_override {
            format!(
                "{} shadows earlier layer(s) on {target} via Override (priority {}, weight {:.2})",
                winner.0, winner.2, winner.3
            )
        } else {
            format!(
                "{} mods blend layers on {target}; highest fold priority/order is {} (prio {})",
                involved.len(),
                winner.0,
                winner.2
            )
        };
        diagnostics.push(CrossModDiagnostic {
            severity,
            category: DiagnosticCategory::ModifierOverlap,
            resource: target.to_owned(),
            involved_mods: involved,
            winner_mod_id: Some(winner.0.to_owned()),
            summary,
        });
    }

    // 2. Hook chain contention (multiple active mods registered on the same hook).
    for (bit, hook_name) in HOOK_NAMES.iter().enumerate() {
        let chain: Vec<String> = mod_inputs
            .iter()
            .filter(|m| {
                matches!(m.status, ModRuntimeStatusSnapshot::Active)
                    && (m.hooks_mask & (1 << bit)) != 0
            })
            .map(|m| m.mod_id.clone())
            .collect();
        if chain.len() >= 2 {
            let winner = chain.last().cloned();
            diagnostics.push(CrossModDiagnostic {
                severity: DiagnosticSeverity::Info,
                category: DiagnosticCategory::HookChain,
                resource: (*hook_name).to_owned(),
                involved_mods: chain.clone(),
                winner_mod_id: winner,
                summary: format!(
                    "Hook '{hook_name}' chained across {} mods in load order: {}",
                    chain.len(),
                    chain.join(" -> ")
                ),
            });
        }
    }

    // 3. Shared actor/target handle collisions (PoseClaim, MovementClaim, VatsPart, PhysicalRig, Destructible).
    let contended_kinds = [
        HandleKind::PoseClaim,
        HandleKind::MovementClaim,
        HandleKind::VatsPart,
        HandleKind::PhysicalRig,
        HandleKind::Destructible,
    ];
    for kind in contended_kinds {
        let mut by_backend: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
        for m in &mod_inputs {
            let Some(owner) = m.owner.as_ref() else {
                continue;
            };
            let gameplay_owner = owner.with_tier(TierKind::Gameplay);
            for (_, backend) in scope.handles().owner_kind_backends(&gameplay_owner, kind) {
                if backend != 0 {
                    by_backend
                        .entry(backend)
                        .or_default()
                        .insert(m.mod_id.clone());
                }
            }
        }
        for (backend, mods) in by_backend {
            if mods.len() >= 2 {
                let involved: Vec<String> = mods.into_iter().collect();
                diagnostics.push(CrossModDiagnostic {
                    severity: DiagnosticSeverity::Conflict,
                    category: DiagnosticCategory::ActorClaim,
                    resource: format!("{}:0x{backend:08X}", kind.name()),
                    involved_mods: involved.clone(),
                    winner_mod_id: None,
                    summary: format!(
                        "{} mods hold {} on target 0x{backend:08X}: {}",
                        involved.len(),
                        kind.name(),
                        involved.join(", ")
                    ),
                });
            }
        }
    }

    // 4. Audio-live category hook overlap.
    let mut audio_catchall: Vec<String> = Vec::new();
    let mut audio_by_cat: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for m in &mod_inputs {
        if !m.audio_hook_registered || !matches!(m.status, ModRuntimeStatusSnapshot::Active) {
            continue;
        }
        if m.audio_categories.is_empty() {
            audio_catchall.push(m.mod_id.clone());
        } else {
            for cat in &m.audio_categories {
                audio_by_cat
                    .entry(cat.as_str())
                    .or_default()
                    .push(m.mod_id.clone());
            }
        }
    }
    if audio_catchall.len() >= 2 {
        diagnostics.push(CrossModDiagnostic {
            severity: DiagnosticSeverity::Warning,
            category: DiagnosticCategory::AudioCategory,
            resource: "audio:*".into(),
            involved_mods: audio_catchall.clone(),
            winner_mod_id: audio_catchall.last().cloned(),
            summary: format!(
                "Multiple mods hook all audio categories in load order: {}",
                audio_catchall.join(" -> ")
            ),
        });
    }
    for (cat, mods) in audio_by_cat {
        let mut combined = mods;
        for c in &audio_catchall {
            if !combined.contains(c) {
                combined.push(c.clone());
            }
        }
        if combined.len() >= 2 {
            diagnostics.push(CrossModDiagnostic {
                severity: DiagnosticSeverity::Warning,
                category: DiagnosticCategory::AudioCategory,
                resource: format!("audio:{cat}"),
                involved_mods: combined.clone(),
                winner_mod_id: combined.last().cloned(),
                summary: format!(
                    "Multiple mods intercept audio category '{cat}': {}",
                    combined.join(" -> ")
                ),
            });
        }
    }

    // 5. Missing interop topic publishers.
    for (sub_mod, pub_mod, topic) in &interop.subscriptions {
        if !active_mod_ids.contains(pub_mod) {
            diagnostics.push(CrossModDiagnostic {
                severity: DiagnosticSeverity::Warning,
                category: DiagnosticCategory::InteropMissingPublisher,
                resource: format!("{pub_mod}::{topic}"),
                involved_mods: vec![sub_mod.clone(), pub_mod.clone()],
                winner_mod_id: None,
                summary: format!(
                    "{sub_mod} subscribes to {pub_mod}::{topic}, but {pub_mod} is not active"
                ),
            });
        }
    }

    // 6. Per-mod resource budgets, pressure warnings, and faults.
    let mut totals = GlobalBudgetTotals {
        total_mods: mod_inputs.len(),
        owned_handles_cap: handle_quotas.global,
        modifier_layers_cap: layer_quotas.global,
        active_jobs_cap: MAX_HOST_JOBS_GLOBAL,
        ..Default::default()
    };

    let mut mod_rows = Vec::with_capacity(mod_inputs.len());
    for m in mod_inputs {
        let owned_handles = m
            .owner
            .as_ref()
            .map_or(0, |o| scope.handles().owner_len(&o.with_tier(TierKind::Gameplay)));
        let modifier_layers = m
            .owner
            .as_ref()
            .map_or(0, |o| scope.layers().owner_len(&o.with_tier(TierKind::Gameplay)));
        let interop_exports = export_counts.get(m.mod_id.as_str()).copied().unwrap_or(0);
        let interop_subscriptions = sub_counts.get(m.mod_id.as_str()).copied().unwrap_or(0);

        match &m.status {
            ModRuntimeStatusSnapshot::Active => totals.active_mods += 1,
            ModRuntimeStatusSnapshot::Faulted(reason) => {
                totals.faulted_mods += 1;
                diagnostics.push(CrossModDiagnostic {
                    severity: DiagnosticSeverity::Conflict,
                    category: DiagnosticCategory::Fault,
                    resource: m.mod_id.clone(),
                    involved_mods: vec![m.mod_id.clone()],
                    winner_mod_id: None,
                    summary: format!("{} is FAULTED: {reason}", m.mod_id),
                });
            }
            ModRuntimeStatusSnapshot::Disabled(_) => {}
        }

        let check_pressure = |used: usize, cap: usize, label: &str, out: &mut Vec<CrossModDiagnostic>| {
            if cap > 0 && (used as f64 / cap as f64) >= BUDGET_WARNING_PCT {
                out.push(CrossModDiagnostic {
                    severity: DiagnosticSeverity::Warning,
                    category: DiagnosticCategory::BudgetPressure,
                    resource: format!("{}:{label}", m.mod_id),
                    involved_mods: vec![m.mod_id.clone()],
                    winner_mod_id: None,
                    summary: format!(
                        "{} {label} usage high: {used}/{cap} ({:.0}%)",
                        m.mod_id,
                        (used as f64 / cap as f64) * 100.0
                    ),
                });
            }
        };

        check_pressure(m.memory_used_bytes, m.memory_cap_bytes, "memory", &mut diagnostics);
        check_pressure(m.storage_bytes, m.storage_cap_bytes, "storage", &mut diagnostics);
        check_pressure(owned_handles, handle_quotas.per_owner, "handles", &mut diagnostics);
        check_pressure(modifier_layers, layer_quotas.per_owner, "layers", &mut diagnostics);
        check_pressure(m.jobs.active_jobs, m.jobs.max_jobs, "jobs", &mut diagnostics);
        if m.frame_fuel_cap > 0
            && (m.frame_fuel_used as f64 / m.frame_fuel_cap as f64) >= BUDGET_WARNING_PCT
        {
            diagnostics.push(CrossModDiagnostic {
                severity: DiagnosticSeverity::Warning,
                category: DiagnosticCategory::BudgetPressure,
                resource: format!("{}:fuel", m.mod_id),
                involved_mods: vec![m.mod_id.clone()],
                winner_mod_id: None,
                summary: format!(
                    "{} frame fuel usage high: {}/{} ({:.0}%)",
                    m.mod_id,
                    m.frame_fuel_used,
                    m.frame_fuel_cap,
                    (m.frame_fuel_used as f64 / m.frame_fuel_cap as f64) * 100.0
                ),
            });
        }
        if m.fuel_throttled_frames > 0 || m.jobs.fuel_guarded_ticks > 0 {
            diagnostics.push(CrossModDiagnostic {
                severity: DiagnosticSeverity::Warning,
                category: DiagnosticCategory::BudgetPressure,
                resource: format!("{}:fuel-guard", m.mod_id),
                involved_mods: vec![m.mod_id.clone()],
                winner_mod_id: None,
                summary: format!(
                    "{} hit fuel guard ({} throttled frames, {} deferred job ticks)",
                    m.mod_id, m.fuel_throttled_frames, m.jobs.fuel_guarded_ticks
                ),
            });
        }

        totals.memory_used_bytes = totals.memory_used_bytes.saturating_add(m.memory_used_bytes);
        totals.memory_cap_bytes = totals.memory_cap_bytes.saturating_add(m.memory_cap_bytes);
        totals.storage_bytes = totals.storage_bytes.saturating_add(m.storage_bytes);
        totals.owned_handles = totals.owned_handles.saturating_add(owned_handles);
        totals.modifier_layers = totals.modifier_layers.saturating_add(modifier_layers);
        totals.active_jobs = totals.active_jobs.saturating_add(m.jobs.active_jobs);
        totals.total_frame_fuel_used = totals
            .total_frame_fuel_used
            .saturating_add(m.frame_fuel_used);
        totals.total_frame_us += m.gameplay.avg_us + m.visual.avg_us + m.audio.avg_us + m.motion.avg_us;

        mod_rows.push(ModResourceBudgetSnapshot {
            mod_id: m.mod_id,
            name: m.name,
            status: m.status,
            memory_used_bytes: m.memory_used_bytes,
            memory_cap_bytes: m.memory_cap_bytes,
            storage_bytes: m.storage_bytes,
            storage_cap_bytes: m.storage_cap_bytes,
            owned_handles,
            owned_handles_cap: handle_quotas.per_owner,
            modifier_layers,
            modifier_layers_cap: layer_quotas.per_owner,
            event_filters: m.event_filters,
            event_filters_cap: m.event_filters_cap,
            interop_exports,
            interop_exports_cap: MAX_EXPORTS_PER_MOD,
            interop_subscriptions,
            interop_subscriptions_cap: MAX_SUBSCRIPTIONS_PER_MOD,
            active_jobs: m.jobs.active_jobs,
            active_jobs_cap: MAX_HOST_JOBS_PER_OWNER,
            frame_fuel_used: m.frame_fuel_used,
            frame_fuel_cap: m.frame_fuel_cap,
            frame_fuel_remaining: m.frame_fuel_remaining,
            gameplay: m.gameplay,
            visual: m.visual,
            audio: m.audio,
            motion: m.motion,
            jobs: m.jobs,
            registered_hooks: hook_names_from_mask(m.hooks_mask),
            init_us: m.init_us,
            init_fuel: m.init_fuel,
            hook_calls: m.hook_calls,
            function_calls: m.function_calls,
            interop_calls: m.interop_calls,
            fuel_throttled_frames: m.fuel_throttled_frames,
            conflict_count: 0,
            warning_count: 0,
        });
    }

    // Tally per-mod conflict and warning counts from diagnostics.
    for diag in &diagnostics {
        match diag.severity {
            DiagnosticSeverity::Conflict => totals.total_conflicts += 1,
            DiagnosticSeverity::Warning => totals.total_warnings += 1,
            DiagnosticSeverity::Info => {}
        }
        for row in &mut mod_rows {
            if diag.involved_mods.iter().any(|id| id == &row.mod_id) {
                match diag.severity {
                    DiagnosticSeverity::Conflict => row.conflict_count += 1,
                    DiagnosticSeverity::Warning => row.warning_count += 1,
                    DiagnosticSeverity::Info => {}
                }
            }
        }
    }

    // Sort diagnostics: Conflicts first, then Warnings, then Info.
    diagnostics.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.category.cmp(&b.category))
            .then_with(|| a.resource.cmp(&b.resource))
    });

    RuntimeDiagnosticsSnapshot {
        totals,
        mods: mod_rows,
        diagnostics,
        active_jobs,
    }
}
