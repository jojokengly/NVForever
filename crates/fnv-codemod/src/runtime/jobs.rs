//! Host-owned resumable cooperative job scheduler for Code Mods `0.5` (`0.5.4`).
//!
//! Provides bounded per-tick callback execution, per-owner work quotas,
//! engine fuel-guard integration ([`JOB_FUEL_RESERVE`]), explicit cancellation,
//! and automatic generation-scoped cleanup on mod unload, reload, trap, or
//! shutdown. Completed/cancelled closures are dropped immediately so retained
//! memory stays bounded.

use crate::modifiers::OwnerScope;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::num::NonZeroU64;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// Maximum active cooperative jobs per owning mod.
pub const MAX_HOST_JOBS_PER_OWNER: usize = 32;
/// Maximum active cooperative jobs globally across all loaded mods.
pub const MAX_HOST_JOBS_GLOBAL: usize = 256;
/// Maximum UTF-8 byte length of a job name.
pub const MAX_HOST_JOB_NAME_BYTES: usize = 64;
/// Default per-owner step count cap per tick.
pub const DEFAULT_OWNER_STEPS_PER_TICK: u32 = 8;
/// Hard per-owner step count cap per tick.
pub const MAX_OWNER_STEPS_PER_TICK: u32 = 64;
/// Default per-owner work-unit quota per tick.
pub const DEFAULT_OWNER_WORK_QUOTA_PER_TICK: u32 = 1_000;
/// Hard per-owner work-unit quota per tick.
pub const MAX_OWNER_WORK_QUOTA_PER_TICK: u32 = 16_384;
/// Hard global callback step cap per tick across all mods.
pub const MAX_GLOBAL_STEPS_PER_TICK: u32 = 128;
/// Engine fuel guard: cooperative jobs defer to the next tick when a mod's
/// remaining frame fuel drops at or below this reserve so gameplay hooks/events
/// retain headroom inside `FRAME_FUEL`.
pub const JOB_FUEL_RESERVE: u64 = 1_000_000;
/// Bounded ring of recent terminal job snapshots kept per owner for diagnostics.
pub const MAX_RECENT_TERMINAL_JOBS: usize = 16;

/// Opaque monotonic identifier for a host-scheduled cooperative job.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostJobId(NonZeroU64);

impl HostJobId {
    pub fn from_raw(raw: u64) -> Option<Self> {
        NonZeroU64::new(raw).map(Self)
    }

    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for HostJobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Outcome returned by one step of a cooperative job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostJobOutcome {
    Yield { work_units: u32 },
    Complete,
    Fail(String),
}

impl HostJobOutcome {
    pub const fn yield_work(work_units: u32) -> Self {
        Self::Yield { work_units }
    }
}

/// Lifecycle state of a cooperative job.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HostJobStatus {
    #[default]
    Queued,
    Running,
    Yielded,
    Completed,
    Cancelled,
    Failed(String),
}

impl HostJobStatus {
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Yielded => "yielded",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed(_) => "failed",
        }
    }
}

/// Specification for registering a host cooperative job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostJobSpec {
    pub name: String,
    pub priority: i32,
    pub max_steps_per_tick: u32,
    pub work_quota_per_tick: u32,
}

impl Default for HostJobSpec {
    fn default() -> Self {
        Self {
            name: String::from("job"),
            priority: 0,
            max_steps_per_tick: DEFAULT_OWNER_STEPS_PER_TICK,
            work_quota_per_tick: DEFAULT_OWNER_WORK_QUOTA_PER_TICK,
        }
    }
}

impl HostJobSpec {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    pub const fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    pub const fn with_max_steps(mut self, max_steps_per_tick: u32) -> Self {
        self.max_steps_per_tick = max_steps_per_tick;
        self
    }

    pub const fn with_work_quota(mut self, work_quota_per_tick: u32) -> Self {
        self.work_quota_per_tick = work_quota_per_tick;
        self
    }
}

/// Context passed to a host cooperative job callback on each step.
#[derive(Clone, Debug, PartialEq)]
pub struct HostJobStepCtx {
    pub id: HostJobId,
    pub mod_id: String,
    pub frame: u64,
    pub dt: f32,
    pub step: u64,
    pub remaining_work_quota: u32,
    pub remaining_steps: u32,
}

/// Per-owner tick quota configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnerJobQuota {
    pub max_steps_per_tick: u32,
    pub work_quota_per_tick: u32,
}

impl Default for OwnerJobQuota {
    fn default() -> Self {
        Self {
            max_steps_per_tick: DEFAULT_OWNER_STEPS_PER_TICK,
            work_quota_per_tick: DEFAULT_OWNER_WORK_QUOTA_PER_TICK,
        }
    }
}

/// Per-mod cooperative job metrics exported to F8 DevTools diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnerJobMetrics {
    pub mod_id: String,
    pub active_jobs: usize,
    pub max_jobs: usize,
    pub steps_last_tick: u32,
    pub work_last_tick: u32,
    pub work_quota_per_tick: u32,
    pub max_steps_per_tick: u32,
    pub total_steps: u64,
    pub total_work_units: u64,
    pub completed_jobs: u64,
    pub cancelled_jobs: u64,
    pub failed_jobs: u64,
    pub throttled_ticks: u64,
    pub fuel_guarded_ticks: u64,
}

/// Snapshot of a single active or recently finished host job for F8 inspection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostJobSnapshot {
    pub id: u64,
    pub mod_id: String,
    pub name: String,
    pub priority: i32,
    pub status: HostJobStatus,
    pub steps_run: u64,
    pub work_units: u64,
}

/// Summary of one `step_tick` pass across all mods.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JobTickSummary {
    pub steps_run: u32,
    pub work_units: u32,
    pub completed: u32,
    pub failed: u32,
    pub fuel_guarded_mods: u32,
    pub quota_throttled_mods: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostJobError {
    InvalidName,
    InvalidQuota,
    OwnerQuota,
    GlobalQuota,
    NotFound,
}

impl fmt::Display for HostJobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => write!(
                f,
                "job name must be 1..={MAX_HOST_JOB_NAME_BYTES} non-control UTF-8 bytes"
            ),
            Self::InvalidQuota => write!(f, "job quota must be >= 1"),
            Self::OwnerQuota => write!(
                f,
                "per-mod cooperative job limit ({MAX_HOST_JOBS_PER_OWNER}) exceeded"
            ),
            Self::GlobalQuota => write!(
                f,
                "global cooperative job limit ({MAX_HOST_JOBS_GLOBAL}) exceeded"
            ),
            Self::NotFound => write!(f, "job not found for owner"),
        }
    }
}

impl std::error::Error for HostJobError {}

type HostStepFn = Box<dyn FnMut(&HostJobStepCtx) -> HostJobOutcome + Send>;

struct HostJobEntry {
    id: HostJobId,
    owner: OwnerScope,
    name: String,
    priority: i32,
    max_steps_per_tick: u32,
    work_quota_per_tick: u32,
    status: HostJobStatus,
    steps_run: u64,
    work_units_used: u64,
    steps_this_tick: u32,
    work_this_tick: u32,
    seq: u64,
    step: HostStepFn,
}

impl HostJobEntry {
    fn snapshot(&self) -> HostJobSnapshot {
        HostJobSnapshot {
            id: self.id.get(),
            mod_id: self.owner.mod_id.to_string(),
            name: self.name.clone(),
            priority: self.priority,
            status: self.status.clone(),
            steps_run: self.steps_run,
            work_units: self.work_units_used,
        }
    }
}

#[derive(Default)]
struct ModJobAccounting {
    quota: OwnerJobQuota,
    steps_last_tick: u32,
    work_last_tick: u32,
    total_steps: u64,
    total_work_units: u64,
    completed_jobs: u64,
    cancelled_jobs: u64,
    failed_jobs: u64,
    throttled_ticks: u64,
    fuel_guarded_ticks: u64,
    recent_terminal: VecDeque<HostJobSnapshot>,
}

impl ModJobAccounting {
    fn push_terminal(&mut self, snap: HostJobSnapshot) {
        if self.recent_terminal.len() >= MAX_RECENT_TERMINAL_JOBS {
            self.recent_terminal.pop_front();
        }
        self.recent_terminal.push_back(snap);
    }
}

/// Host-owned registry and bounded per-tick cooperative job scheduler.
#[derive(Default)]
pub struct HostJobRegistry {
    next_id: u64,
    next_seq: u64,
    jobs: Vec<HostJobEntry>,
    accounting: BTreeMap<String, ModJobAccounting>,
}

impl HostJobRegistry {
    fn alloc_id(&mut self) -> Result<HostJobId, HostJobError> {
        let next = self.next_id.checked_add(1).unwrap_or(1);
        self.next_id = next;
        HostJobId::from_raw(next).ok_or(HostJobError::GlobalQuota)
    }

    fn alloc_seq(&mut self) -> u64 {
        let s = self.next_seq.saturating_add(1);
        self.next_seq = s;
        s
    }

    pub fn set_owner_quota(
        &mut self,
        mod_id: &str,
        max_steps_per_tick: u32,
        work_quota_per_tick: u32,
    ) -> Result<(), HostJobError> {
        if max_steps_per_tick == 0 || work_quota_per_tick == 0 {
            return Err(HostJobError::InvalidQuota);
        }
        let acc = self.accounting.entry(mod_id.to_owned()).or_default();
        acc.quota = OwnerJobQuota {
            max_steps_per_tick: max_steps_per_tick.clamp(1, MAX_OWNER_STEPS_PER_TICK),
            work_quota_per_tick: work_quota_per_tick.clamp(1, MAX_OWNER_WORK_QUOTA_PER_TICK),
        };
        Ok(())
    }

    pub fn spawn(
        &mut self,
        owner: &OwnerScope,
        spec: HostJobSpec,
        step: impl FnMut(&HostJobStepCtx) -> HostJobOutcome + Send + 'static,
    ) -> Result<HostJobId, HostJobError> {
        if spec.name.is_empty()
            || spec.name.len() > MAX_HOST_JOB_NAME_BYTES
            || spec.name.chars().any(char::is_control)
        {
            return Err(HostJobError::InvalidName);
        }
        if spec.max_steps_per_tick == 0 || spec.work_quota_per_tick == 0 {
            return Err(HostJobError::InvalidQuota);
        }
        if self.jobs.len() >= MAX_HOST_JOBS_GLOBAL {
            return Err(HostJobError::GlobalQuota);
        }
        let owner_count = self
            .jobs
            .iter()
            .filter(|j| j.owner.mod_id == owner.mod_id)
            .count();
        if owner_count >= MAX_HOST_JOBS_PER_OWNER {
            return Err(HostJobError::OwnerQuota);
        }

        let id = self.alloc_id()?;
        let seq = self.alloc_seq();
        self.accounting.entry(owner.mod_id.to_string()).or_default();
        self.jobs.push(HostJobEntry {
            id,
            owner: owner.clone(),
            name: spec.name,
            priority: spec.priority,
            max_steps_per_tick: spec.max_steps_per_tick.clamp(1, MAX_OWNER_STEPS_PER_TICK),
            work_quota_per_tick: spec
                .work_quota_per_tick
                .clamp(1, MAX_OWNER_WORK_QUOTA_PER_TICK),
            status: HostJobStatus::Queued,
            steps_run: 0,
            work_units_used: 0,
            steps_this_tick: 0,
            work_this_tick: 0,
            seq,
            step: Box::new(step),
        });
        Ok(id)
    }

    pub fn cancel(&mut self, owner: &OwnerScope, id: HostJobId) -> Result<bool, HostJobError> {
        let Some(pos) = self.jobs.iter().position(|j| j.id == id && j.owner == *owner) else {
            return Err(HostJobError::NotFound);
        };
        let mut entry = self.jobs.swap_remove(pos);
        entry.status = HostJobStatus::Cancelled;
        let acc = self
            .accounting
            .entry(owner.mod_id.to_string())
            .or_default();
        acc.cancelled_jobs = acc.cancelled_jobs.saturating_add(1);
        acc.push_terminal(entry.snapshot());
        Ok(true)
    }

    /// Cancel and drop every job belonging to `owner` (exact generation/tier).
    pub fn retire_owner(&mut self, owner: &OwnerScope) -> usize {
        self.retire_matching(|j| &j.owner == owner)
    }

    /// Cancel and drop every job belonging to `mod_id` across generations.
    pub fn retire_mod(&mut self, mod_id: &str) -> usize {
        self.retire_matching(|j| j.owner.mod_id.as_ref() == mod_id)
    }

    fn retire_matching(&mut self, mut pred: impl FnMut(&HostJobEntry) -> bool) -> usize {
        let mut removed = 0usize;
        let mut idx = 0usize;
        while idx < self.jobs.len() {
            if pred(&self.jobs[idx]) {
                let mut entry = self.jobs.swap_remove(idx);
                entry.status = HostJobStatus::Cancelled;
                let acc = self
                    .accounting
                    .entry(entry.owner.mod_id.to_string())
                    .or_default();
                acc.cancelled_jobs = acc.cancelled_jobs.saturating_add(1);
                acc.push_terminal(entry.snapshot());
                removed += 1;
            } else {
                idx += 1;
            }
        }
        removed
    }

    /// Drop all active jobs and reset accounting (on full host shutdown).
    pub fn clear(&mut self) {
        self.jobs.clear();
        self.accounting.clear();
    }

    pub fn active_count(&self) -> usize {
        self.jobs.len()
    }

    pub fn active_count_for_mod(&self, mod_id: &str) -> usize {
        self.jobs
            .iter()
            .filter(|j| j.owner.mod_id.as_ref() == mod_id)
            .count()
    }

    pub fn status(&self, owner: &OwnerScope, id: HostJobId) -> Option<HostJobSnapshot> {
        if let Some(entry) = self.jobs.iter().find(|j| j.id == id && j.owner == *owner) {
            return Some(entry.snapshot());
        }
        self.accounting
            .get(owner.mod_id.as_ref())
            .and_then(|acc| acc.recent_terminal.iter().rev().find(|s| s.id == id.get()))
            .cloned()
    }

    /// Step ready cooperative jobs for this tick, honoring per-owner quotas,
    /// global step bounds, and the engine fuel guard.
    pub fn step_tick(
        &mut self,
        frame: u64,
        dt: f32,
        fuel_available: impl Fn(&str) -> u64,
    ) -> JobTickSummary {
        let mut summary = JobTickSummary::default();
        for acc in self.accounting.values_mut() {
            acc.steps_last_tick = 0;
            acc.work_last_tick = 0;
        }
        if self.jobs.is_empty() {
            return summary;
        }

        let dt = if dt.is_finite() && dt >= 0.0 { dt } else { 0.0 };
        for job in &mut self.jobs {
            job.steps_this_tick = 0;
            job.work_this_tick = 0;
        }

        let mut fuel_guarded_mods = BTreeMap::<String, ()>::new();
        let mut throttled_mods = BTreeMap::<String, ()>::new();

        while summary.steps_run < MAX_GLOBAL_STEPS_PER_TICK {
            let mut best: Option<(usize, i32, u64)> = None;
            for (idx, job) in self.jobs.iter().enumerate() {
                let mod_id = job.owner.mod_id.as_ref();
                let acc = self.accounting.get(mod_id);
                let owner_quota = acc.map_or_else(OwnerJobQuota::default, |a| a.quota);
                let owner_steps = acc.map_or(0, |a| a.steps_last_tick);
                let owner_work = acc.map_or(0, |a| a.work_last_tick);

                if owner_steps >= owner_quota.max_steps_per_tick
                    || owner_work >= owner_quota.work_quota_per_tick
                {
                    throttled_mods.insert(mod_id.to_owned(), ());
                    continue;
                }
                if job.steps_this_tick >= job.max_steps_per_tick
                    || job.work_this_tick >= job.work_quota_per_tick
                {
                    throttled_mods.insert(mod_id.to_owned(), ());
                    continue;
                }
                if fuel_available(mod_id) <= JOB_FUEL_RESERVE {
                    fuel_guarded_mods.insert(mod_id.to_owned(), ());
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((_, best_prio, best_seq)) => {
                        job.priority > best_prio || (job.priority == best_prio && job.seq < best_seq)
                    }
                };
                if better {
                    best = Some((idx, job.priority, job.seq));
                }
            }

            let Some((idx, _, _)) = best else {
                break;
            };

            let mut entry = self.jobs.swap_remove(idx);
            let mod_id = entry.owner.mod_id.to_string();
            let (owner_quota, owner_steps, owner_work) = self
                .accounting
                .get(&mod_id)
                .map_or((OwnerJobQuota::default(), 0, 0), |a| {
                    (a.quota, a.steps_last_tick, a.work_last_tick)
                });
            let remaining_steps = owner_quota
                .max_steps_per_tick
                .saturating_sub(owner_steps)
                .min(entry.max_steps_per_tick.saturating_sub(entry.steps_this_tick));
            let remaining_work = owner_quota
                .work_quota_per_tick
                .saturating_sub(owner_work)
                .min(entry.work_quota_per_tick.saturating_sub(entry.work_this_tick));

            let ctx = HostJobStepCtx {
                id: entry.id,
                mod_id: mod_id.clone(),
                frame,
                dt,
                step: entry.steps_run + 1,
                remaining_work_quota: remaining_work,
                remaining_steps,
            };

            entry.status = HostJobStatus::Running;
            let outcome = match catch_unwind(AssertUnwindSafe(|| (entry.step)(&ctx))) {
                Ok(out) => out,
                Err(_) => HostJobOutcome::Fail("cooperative job callback panicked".into()),
            };

            entry.steps_run = entry.steps_run.saturating_add(1);
            entry.steps_this_tick = entry.steps_this_tick.saturating_add(1);
            let charge = match &outcome {
                HostJobOutcome::Yield { work_units } => (*work_units).max(1),
                HostJobOutcome::Complete | HostJobOutcome::Fail(_) => 1,
            };
            entry.work_units_used = entry.work_units_used.saturating_add(u64::from(charge));
            entry.work_this_tick = entry.work_this_tick.saturating_add(charge);

            summary.steps_run = summary.steps_run.saturating_add(1);
            summary.work_units = summary.work_units.saturating_add(charge);

            let acc = self.accounting.entry(mod_id).or_default();
            acc.steps_last_tick = acc.steps_last_tick.saturating_add(1);
            acc.work_last_tick = acc.work_last_tick.saturating_add(charge);
            acc.total_steps = acc.total_steps.saturating_add(1);
            acc.total_work_units = acc.total_work_units.saturating_add(u64::from(charge));

            match outcome {
                HostJobOutcome::Yield { .. } => {
                    entry.status = HostJobStatus::Yielded;
                    entry.seq = self.alloc_seq();
                    self.jobs.push(entry);
                }
                HostJobOutcome::Complete => {
                    entry.status = HostJobStatus::Completed;
                    acc.completed_jobs = acc.completed_jobs.saturating_add(1);
                    acc.push_terminal(entry.snapshot());
                    summary.completed = summary.completed.saturating_add(1);
                }
                HostJobOutcome::Fail(msg) => {
                    entry.status = HostJobStatus::Failed(msg);
                    acc.failed_jobs = acc.failed_jobs.saturating_add(1);
                    acc.push_terminal(entry.snapshot());
                    summary.failed = summary.failed.saturating_add(1);
                }
            }
        }

        for mod_id in fuel_guarded_mods.keys() {
            let acc = self.accounting.entry(mod_id.clone()).or_default();
            acc.fuel_guarded_ticks = acc.fuel_guarded_ticks.saturating_add(1);
            summary.fuel_guarded_mods = summary.fuel_guarded_mods.saturating_add(1);
        }
        for mod_id in throttled_mods.keys() {
            if !fuel_guarded_mods.contains_key(mod_id)
                && self.jobs.iter().any(|j| j.owner.mod_id.as_ref() == mod_id)
            {
                let acc = self.accounting.entry(mod_id.clone()).or_default();
                acc.throttled_ticks = acc.throttled_ticks.saturating_add(1);
                summary.quota_throttled_mods = summary.quota_throttled_mods.saturating_add(1);
            }
        }

        summary
    }

    pub fn inspect_owner(&self, mod_id: &str) -> OwnerJobMetrics {
        let active_jobs = self.active_count_for_mod(mod_id);
        match self.accounting.get(mod_id) {
            Some(acc) => OwnerJobMetrics {
                mod_id: mod_id.to_owned(),
                active_jobs,
                max_jobs: MAX_HOST_JOBS_PER_OWNER,
                steps_last_tick: acc.steps_last_tick,
                work_last_tick: acc.work_last_tick,
                work_quota_per_tick: acc.quota.work_quota_per_tick,
                max_steps_per_tick: acc.quota.max_steps_per_tick,
                total_steps: acc.total_steps,
                total_work_units: acc.total_work_units,
                completed_jobs: acc.completed_jobs,
                cancelled_jobs: acc.cancelled_jobs,
                failed_jobs: acc.failed_jobs,
                throttled_ticks: acc.throttled_ticks,
                fuel_guarded_ticks: acc.fuel_guarded_ticks,
            },
            None => OwnerJobMetrics {
                mod_id: mod_id.to_owned(),
                active_jobs,
                max_jobs: MAX_HOST_JOBS_PER_OWNER,
                work_quota_per_tick: DEFAULT_OWNER_WORK_QUOTA_PER_TICK,
                max_steps_per_tick: DEFAULT_OWNER_STEPS_PER_TICK,
                ..Default::default()
            },
        }
    }

    pub fn snapshot_active(&self) -> Vec<HostJobSnapshot> {
        let mut out: Vec<_> = self.jobs.iter().map(HostJobEntry::snapshot).collect();
        out.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        out
    }
}

/// Sanitize a guest-supplied job name to `<= MAX_HOST_JOB_NAME_BYTES` UTF-8 bytes
/// with control characters stripped.
fn sanitize_job_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_HOST_JOB_NAME_BYTES));
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > MAX_HOST_JOB_NAME_BYTES {
            break;
        }
        out.push(ch);
    }
    if out.is_empty() {
        out.push_str("job");
    }
    out
}

/// Bounded guest-reported cooperative job metrics and active snapshots stored on
/// `Data` for F8 Diagnostics.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuestJobTelemetry {
    pub synced: bool,
    pub metrics: OwnerJobMetrics,
    pub active: Vec<HostJobSnapshot>,
}

impl GuestJobTelemetry {
    /// Update guest job telemetry from a `0.5` guest, clamping all counts, quotas,
    /// and string lengths to host caps.
    pub fn update(
        &mut self,
        mod_id: &str,
        mut metrics: OwnerJobMetrics,
        mut active: Vec<HostJobSnapshot>,
    ) {
        active.truncate(MAX_HOST_JOBS_PER_OWNER);
        for job in &mut active {
            job.mod_id = mod_id.to_owned();
            job.name = sanitize_job_name(&job.name);
        }
        active.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));

        metrics.mod_id = mod_id.to_owned();
        metrics.active_jobs = active.len().min(MAX_HOST_JOBS_PER_OWNER);
        metrics.max_jobs = MAX_HOST_JOBS_PER_OWNER;
        metrics.max_steps_per_tick = metrics
            .max_steps_per_tick
            .clamp(1, MAX_OWNER_STEPS_PER_TICK);
        metrics.work_quota_per_tick = metrics
            .work_quota_per_tick
            .clamp(1, MAX_OWNER_WORK_QUOTA_PER_TICK);
        metrics.steps_last_tick = metrics.steps_last_tick.min(MAX_OWNER_STEPS_PER_TICK);
        metrics.work_last_tick = metrics.work_last_tick.min(MAX_OWNER_WORK_QUOTA_PER_TICK);

        self.synced = true;
        self.metrics = metrics;
        self.active = active;
    }
}

/// Merge host-registry job metrics with guest-reported cooperative job telemetry
/// so F8 Diagnostics reflects live Luau and Rust `0.5` guest jobs alongside host jobs.
pub fn merge_owner_metrics(
    host: OwnerJobMetrics,
    guest: Option<&GuestJobTelemetry>,
) -> OwnerJobMetrics {
    let Some(guest) = guest.filter(|g| g.synced) else {
        return host;
    };
    let host_idle = host.active_jobs == 0
        && host.steps_last_tick == 0
        && host.work_last_tick == 0
        && host.total_steps == 0
        && host.total_work_units == 0
        && host.completed_jobs == 0
        && host.cancelled_jobs == 0
        && host.failed_jobs == 0
        && host.throttled_ticks == 0
        && host.fuel_guarded_ticks == 0;
    if host_idle {
        return OwnerJobMetrics {
            mod_id: host.mod_id,
            ..guest.metrics.clone()
        };
    }
    OwnerJobMetrics {
        mod_id: host.mod_id,
        active_jobs: host
            .active_jobs
            .saturating_add(guest.metrics.active_jobs)
            .min(MAX_HOST_JOBS_PER_OWNER),
        max_jobs: MAX_HOST_JOBS_PER_OWNER,
        steps_last_tick: host
            .steps_last_tick
            .saturating_add(guest.metrics.steps_last_tick),
        work_last_tick: host
            .work_last_tick
            .saturating_add(guest.metrics.work_last_tick),
        work_quota_per_tick: guest.metrics.work_quota_per_tick,
        max_steps_per_tick: guest.metrics.max_steps_per_tick,
        total_steps: host.total_steps.saturating_add(guest.metrics.total_steps),
        total_work_units: host
            .total_work_units
            .saturating_add(guest.metrics.total_work_units),
        completed_jobs: host
            .completed_jobs
            .saturating_add(guest.metrics.completed_jobs),
        cancelled_jobs: host
            .cancelled_jobs
            .saturating_add(guest.metrics.cancelled_jobs),
        failed_jobs: host.failed_jobs.saturating_add(guest.metrics.failed_jobs),
        throttled_ticks: host
            .throttled_ticks
            .saturating_add(guest.metrics.throttled_ticks),
        fuel_guarded_ticks: host
            .fuel_guarded_ticks
            .saturating_add(guest.metrics.fuel_guarded_ticks),
    }
}
