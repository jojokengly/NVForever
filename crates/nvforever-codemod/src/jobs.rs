// SPDX-License-Identifier: MIT OR Apache-2.0
//! Resumable cooperative job scheduler for Code Mods `0.5` (`api = "0.5"`).
//!
//! Jobs run bounded stateful callbacks per `Event::Tick(dt)` inside the mod's
//! existing Wasmtime fuel guard and are automatically cancelled and dropped on
//! `on_shutdown` (and host unload/reload/trap). Completed or cancelled jobs drop
//! their state closures immediately so guest linear memory stays bounded across
//! long sessions.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::num::NonZeroU64;

/// Maximum simultaneously active (queued or yielded) jobs per mod instance.
pub const MAX_JOBS_PER_MOD: usize = 32;
/// Maximum UTF-8 byte length of a job name.
pub const MAX_JOB_NAME_BYTES: usize = 64;
/// Default maximum callback steps executed per tick across all jobs of one mod.
pub const DEFAULT_STEPS_PER_TICK: u32 = 8;
/// Hard upper bound on callback steps per tick for one mod.
pub const MAX_STEPS_PER_TICK: u32 = 64;
/// Default work-unit quota per tick across all jobs of one mod.
pub const DEFAULT_WORK_QUOTA_PER_TICK: u32 = 256;
/// Hard upper bound on work-unit quota per tick for one mod.
pub const MAX_WORK_QUOTA_PER_TICK: u32 = 4_096;
/// Maximum recent terminal job summaries retained for `status()` queries.
pub const MAX_TERMINAL_HISTORY: usize = 16;

/// Opaque, monotonic identifier for a cooperative job owned by this mod.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(NonZeroU64);

impl JobId {
    /// Reconstruct a `JobId` from a raw non-zero integer.
    pub fn from_raw(raw: u64) -> Option<Self> {
        NonZeroU64::new(raw).map(Self)
    }

    /// Return the underlying non-zero `u64`.
    pub const fn raw(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Outcome returned by one resumable step of a cooperative job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobOutcome {
    /// Yield back to the scheduler after consuming `work_units` (clamped to `>= 1`).
    Yield { work_units: u32 },
    /// Job finished cleanly; drop its state immediately.
    Complete,
    /// Job failed with a diagnostic message; drop its state immediately.
    Fail(String),
}

impl JobOutcome {
    /// Convenience helper for yielding after `work_units` of work.
    pub const fn yield_work(work_units: u32) -> Self {
        Self::Yield { work_units }
    }
}

/// Lifecycle state of a cooperative job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobStatus {
    Queued,
    Running,
    Yielded,
    Completed,
    Cancelled,
    Failed(String),
}

/// Configuration for spawning a cooperative job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSpec {
    pub name: String,
    pub priority: i32,
    pub work_quota_per_tick: u32,
    pub max_steps_per_tick: u32,
    pub auto_subscribe_tick: bool,
}

impl Default for JobSpec {
    fn default() -> Self {
        Self {
            name: String::from("job"),
            priority: 0,
            work_quota_per_tick: DEFAULT_WORK_QUOTA_PER_TICK,
            max_steps_per_tick: DEFAULT_STEPS_PER_TICK,
            auto_subscribe_tick: true,
        }
    }
}

impl JobSpec {
    /// Create a job spec with default bounded per-tick quotas.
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

    pub const fn with_work_quota(mut self, work_quota_per_tick: u32) -> Self {
        self.work_quota_per_tick = work_quota_per_tick;
        self
    }

    pub const fn with_max_steps(mut self, max_steps_per_tick: u32) -> Self {
        self.max_steps_per_tick = max_steps_per_tick;
        self
    }

    pub const fn with_auto_subscribe_tick(mut self, auto_subscribe_tick: bool) -> Self {
        self.auto_subscribe_tick = auto_subscribe_tick;
        self
    }
}

/// Execution context passed to each job step callback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JobCtx {
    pub id: JobId,
    pub dt: f32,
    pub step: u64,
    pub remaining_work_quota: u32,
    pub remaining_steps: u32,
}

/// Read-only status snapshot of an active or recently finished job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobInfo {
    pub id: JobId,
    pub name: String,
    pub priority: i32,
    pub status: JobStatus,
    pub steps_run: u64,
    pub work_units_used: u64,
}

/// Per-owner scheduler quota and execution metrics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SchedulerStats {
    pub active_jobs: usize,
    pub max_jobs: usize,
    pub steps_last_tick: u32,
    pub work_last_tick: u32,
    pub work_quota_per_tick: u32,
    pub max_steps_per_tick: u32,
    pub completed_total: u64,
    pub cancelled_total: u64,
    pub failed_total: u64,
    pub quota_throttled_ticks: u64,
    pub total_steps: u64,
    pub total_work_units: u64,
    pub fuel_guarded_ticks: u64,
}

/// Errors returned by cooperative job APIs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    InvalidName,
    InvalidQuota,
    TooManyJobs,
    NotFound,
    HostSubscribeFailed(String),
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName => write!(
                f,
                "job name must be 1..={MAX_JOB_NAME_BYTES} non-control UTF-8 bytes"
            ),
            Self::InvalidQuota => write!(f, "job quota must be >= 1"),
            Self::TooManyJobs => write!(f, "active job limit ({MAX_JOBS_PER_MOD}) exceeded"),
            Self::NotFound => write!(f, "job not found"),
            Self::HostSubscribeFailed(msg) => write!(f, "failed to subscribe tick: {msg}"),
        }
    }
}

impl std::error::Error for JobError {}

type StepFn = Box<dyn FnMut(&JobCtx) -> JobOutcome>;

struct JobEntry {
    id: JobId,
    name: String,
    priority: i32,
    max_steps_per_tick: u32,
    work_quota_per_tick: u32,
    status: JobStatus,
    steps_run: u64,
    work_units_used: u64,
    steps_this_tick: u32,
    work_this_tick: u32,
    seq: u64,
    step: StepFn,
}

impl JobEntry {
    fn info(&self) -> JobInfo {
        JobInfo {
            id: self.id,
            name: self.name.clone(),
            priority: self.priority,
            status: self.status.clone(),
            steps_run: self.steps_run,
            work_units_used: self.work_units_used,
        }
    }
}

struct Scheduler {
    next_id: u64,
    next_seq: u64,
    owner_max_steps_per_tick: u32,
    owner_work_quota_per_tick: u32,
    active: Vec<JobEntry>,
    running_id: Option<JobId>,
    running_cancelled: bool,
    stepping: bool,
    terminal_history: VecDeque<JobInfo>,
    steps_last_tick: u32,
    work_last_tick: u32,
    total_steps: u64,
    total_work_units: u64,
    completed_total: u64,
    cancelled_total: u64,
    failed_total: u64,
    quota_throttled_ticks: u64,
    fuel_guarded_ticks: u64,
    tick_subscribed: bool,
    telemetry_synced: bool,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self {
            next_id: 1,
            next_seq: 1,
            owner_max_steps_per_tick: DEFAULT_STEPS_PER_TICK,
            owner_work_quota_per_tick: DEFAULT_WORK_QUOTA_PER_TICK,
            active: Vec::new(),
            running_id: None,
            running_cancelled: false,
            stepping: false,
            terminal_history: VecDeque::with_capacity(MAX_TERMINAL_HISTORY),
            steps_last_tick: 0,
            work_last_tick: 0,
            total_steps: 0,
            total_work_units: 0,
            completed_total: 0,
            cancelled_total: 0,
            failed_total: 0,
            quota_throttled_ticks: 0,
            fuel_guarded_ticks: 0,
            tick_subscribed: false,
            telemetry_synced: false,
        }
    }
}

impl Scheduler {
    fn validate_name(name: &str) -> Result<(), JobError> {
        if name.is_empty()
            || name.len() > MAX_JOB_NAME_BYTES
            || name.chars().any(char::is_control)
        {
            return Err(JobError::InvalidName);
        }
        Ok(())
    }

    fn push_terminal(&mut self, info: JobInfo) {
        if self.terminal_history.len() >= MAX_TERMINAL_HISTORY {
            self.terminal_history.pop_front();
        }
        self.terminal_history.push_back(info);
    }

    fn alloc_seq(&mut self) -> u64 {
        let s = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        s
    }

    fn spawn(&mut self, spec: JobSpec, step: StepFn) -> Result<JobId, JobError> {
        Self::validate_name(&spec.name)?;
        if spec.work_quota_per_tick == 0 || spec.max_steps_per_tick == 0 {
            return Err(JobError::InvalidQuota);
        }
        let active_count = self.active.len() + usize::from(self.running_id.is_some());
        if active_count >= MAX_JOBS_PER_MOD {
            return Err(JobError::TooManyJobs);
        }
        let raw = self.next_id;
        let id = NonZeroU64::new(raw).map(JobId).ok_or(JobError::TooManyJobs)?;
        self.next_id = self.next_id.saturating_add(1);
        let seq = self.alloc_seq();
        self.active.push(JobEntry {
            id,
            name: spec.name,
            priority: spec.priority,
            max_steps_per_tick: spec.max_steps_per_tick.clamp(1, MAX_STEPS_PER_TICK),
            work_quota_per_tick: spec.work_quota_per_tick.clamp(1, MAX_WORK_QUOTA_PER_TICK),
            status: JobStatus::Queued,
            steps_run: 0,
            work_units_used: 0,
            steps_this_tick: 0,
            work_this_tick: 0,
            seq,
            step,
        });
        Ok(id)
    }

    fn cancel(&mut self, id: JobId) -> bool {
        if self.running_id == Some(id) {
            self.running_cancelled = true;
            return true;
        }
        let Some(pos) = self.active.iter().position(|j| j.id == id) else {
            return false;
        };
        let mut entry = self.active.swap_remove(pos);
        entry.status = JobStatus::Cancelled;
        self.cancelled_total = self.cancelled_total.saturating_add(1);
        self.push_terminal(entry.info());
        // `entry` (and its boxed closure/state) drops immediately here.
        true
    }

    fn cancel_all(&mut self) -> usize {
        let mut count = self.active.len();
        for mut entry in std::mem::take(&mut self.active) {
            entry.status = JobStatus::Cancelled;
            self.cancelled_total = self.cancelled_total.saturating_add(1);
            self.push_terminal(entry.info());
        }
        if self.running_id.is_some() && !self.running_cancelled {
            self.running_cancelled = true;
            count += 1;
        }
        count
    }

    fn clear(&mut self) -> bool {
        let had_activity = self.telemetry_synced || !self.active.is_empty();
        self.active.clear();
        self.terminal_history.clear();
        self.running_cancelled = self.running_id.is_some();
        self.steps_last_tick = 0;
        self.work_last_tick = 0;
        self.tick_subscribed = false;
        self.telemetry_synced = false;
        had_activity
    }

    fn status(&self, id: JobId) -> Option<JobInfo> {
        if let Some(entry) = self.active.iter().find(|j| j.id == id) {
            return Some(entry.info());
        }
        self.terminal_history.iter().rev().find(|j| j.id == id).cloned()
    }

    fn list(&self) -> Vec<JobInfo> {
        let mut out: Vec<_> = self.active.iter().map(JobEntry::info).collect();
        out.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        out
    }

    fn stats(&self) -> SchedulerStats {
        SchedulerStats {
            active_jobs: self.active.len() + usize::from(self.running_id.is_some()),
            max_jobs: MAX_JOBS_PER_MOD,
            steps_last_tick: self.steps_last_tick,
            work_last_tick: self.work_last_tick,
            work_quota_per_tick: self.owner_work_quota_per_tick,
            max_steps_per_tick: self.owner_max_steps_per_tick,
            completed_total: self.completed_total,
            cancelled_total: self.cancelled_total,
            failed_total: self.failed_total,
            quota_throttled_ticks: self.quota_throttled_ticks,
            total_steps: self.total_steps,
            total_work_units: self.total_work_units,
            fuel_guarded_ticks: self.fuel_guarded_ticks,
        }
    }

    fn set_owner_quota(
        &mut self,
        max_steps_per_tick: u32,
        work_quota_per_tick: u32,
    ) -> Result<(), JobError> {
        if max_steps_per_tick == 0 || work_quota_per_tick == 0 {
            return Err(JobError::InvalidQuota);
        }
        self.owner_max_steps_per_tick = max_steps_per_tick.clamp(1, MAX_STEPS_PER_TICK);
        self.owner_work_quota_per_tick = work_quota_per_tick.clamp(1, MAX_WORK_QUOTA_PER_TICK);
        Ok(())
    }

    fn next_ready_index(&self, remaining_owner_work: u32) -> Option<usize> {
        let mut best: Option<(usize, i32, u64)> = None;
        for (idx, job) in self.active.iter().enumerate() {
            if job.steps_this_tick >= job.max_steps_per_tick
                || job.work_this_tick >= job.work_quota_per_tick
                || remaining_owner_work == 0
            {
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
        best.map(|(idx, _, _)| idx)
    }
}

thread_local! {
    static SCHEDULER: RefCell<Scheduler> = RefCell::new(Scheduler::default());
}

#[cfg(target_arch = "wasm32")]
fn ensure_tick_subscription() -> Result<(), JobError> {
    let already = SCHEDULER.with_borrow(|s| s.tick_subscribed);
    if already {
        return Ok(());
    }
    crate::events::subscribe(crate::events::Filter {
        kind: crate::events::Kind::Tick,
        subject: None,
        form: None,
    })
    .map_err(|err| JobError::HostSubscribeFailed(err.message))?;
    SCHEDULER.with_borrow_mut(|s| {
        s.tick_subscribed = true;
    });
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn ensure_tick_subscription() -> Result<(), JobError> {
    SCHEDULER.with_borrow_mut(|s| {
        s.tick_subscribed = true;
    });
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn fuel_headroom() -> u64 {
    crate::v05::jobs::fuel_headroom()
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static TEST_FUEL_HEADROOM: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
}

#[cfg(not(target_arch = "wasm32"))]
fn fuel_headroom() -> u64 {
    TEST_FUEL_HEADROOM.with(|c| c.get())
}

#[cfg(target_arch = "wasm32")]
fn to_wit_status(status: &JobStatus) -> crate::v05::jobs::JobStatus {
    use crate::v05::jobs::JobStatus as W;
    match status {
        JobStatus::Queued => W::Queued,
        JobStatus::Running => W::Running,
        JobStatus::Yielded => W::Yielded,
        JobStatus::Completed => W::Completed,
        JobStatus::Cancelled => W::Cancelled,
        JobStatus::Failed(_) => W::Failed,
    }
}

#[cfg(target_arch = "wasm32")]
fn sync_host_telemetry() {
    use crate::v05::jobs::{self as wit_jobs, JobMetrics, JobSnapshot};
    let (metrics, active) = SCHEDULER.with_borrow_mut(|s| {
        s.telemetry_synced = true;
        let mut snaps: Vec<JobSnapshot> = s
            .active
            .iter()
            .map(|j| JobSnapshot {
                id: j.id.raw(),
                name: j.name.clone(),
                priority: j.priority,
                status: to_wit_status(&j.status),
                steps_run: j.steps_run,
                work_units: j.work_units_used,
            })
            .collect();
        snaps.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        let metrics = JobMetrics {
            active_jobs: (s.active.len() + usize::from(s.running_id.is_some())) as u32,
            max_jobs: MAX_JOBS_PER_MOD as u32,
            steps_last_tick: s.steps_last_tick,
            work_last_tick: s.work_last_tick,
            work_quota_per_tick: s.owner_work_quota_per_tick,
            max_steps_per_tick: s.owner_max_steps_per_tick,
            total_steps: s.total_steps,
            total_work_units: s.total_work_units,
            completed_jobs: s.completed_total,
            cancelled_jobs: s.cancelled_total,
            failed_jobs: s.failed_total,
            throttled_ticks: s.quota_throttled_ticks,
            fuel_guarded_ticks: s.fuel_guarded_ticks,
        };
        (metrics, snaps)
    });
    wit_jobs::sync_telemetry(metrics, &active);
}

#[cfg(not(target_arch = "wasm32"))]
fn sync_host_telemetry() {
    SCHEDULER.with_borrow_mut(|s| {
        s.telemetry_synced = true;
    });
}

/// Spawn a resumable cooperative job whose callback does not carry external state.
pub fn spawn(
    spec: JobSpec,
    step: impl FnMut(&JobCtx) -> JobOutcome + 'static,
) -> Result<JobId, JobError> {
    if spec.auto_subscribe_tick {
        ensure_tick_subscription()?;
    }
    let (res, is_stepping) = SCHEDULER.with_borrow_mut(|s| (s.spawn(spec, Box::new(step)), s.stepping));
    if res.is_ok() && !is_stepping {
        sync_host_telemetry();
    }
    res
}

/// Spawn a resumable cooperative job with owned state `S` dropped immediately on
/// completion, failure, or cancellation.
pub fn spawn_stateful<S: 'static>(
    spec: JobSpec,
    mut state: S,
    mut step: impl FnMut(&mut S, &JobCtx) -> JobOutcome + 'static,
) -> Result<JobId, JobError> {
    spawn(spec, move |ctx| step(&mut state, ctx))
}

/// Cancel an active job by ID. Returns `true` if a live job was cancelled.
pub fn cancel(id: JobId) -> bool {
    let (cancelled, is_stepping) = SCHEDULER.with_borrow_mut(|s| (s.cancel(id), s.stepping));
    if cancelled && !is_stepping {
        sync_host_telemetry();
    }
    cancelled
}

/// Cancel all active jobs owned by this mod, returning the count cancelled.
pub fn cancel_all() -> usize {
    let (count, is_stepping) = SCHEDULER.with_borrow_mut(|s| (s.cancel_all(), s.stepping));
    if count > 0 && !is_stepping {
        sync_host_telemetry();
    }
    count
}

/// Drop all active jobs and recent terminal records (called on `on_shutdown`).
pub fn clear() {
    let (had_activity, is_stepping) = SCHEDULER.with_borrow_mut(|s| (s.clear(), s.stepping));
    if had_activity && !is_stepping {
        sync_host_telemetry();
    }
}

/// Query status of an active or recently completed/cancelled/failed job.
pub fn status(id: JobId) -> Option<JobInfo> {
    SCHEDULER.with_borrow(|s| s.status(id))
}

/// List all active jobs sorted by `(priority DESC, id ASC)`.
pub fn list() -> Vec<JobInfo> {
    SCHEDULER.with_borrow(Scheduler::list)
}

/// Snapshot per-owner job quota and step statistics.
pub fn stats() -> SchedulerStats {
    SCHEDULER.with_borrow(Scheduler::stats)
}

/// Configure this mod's per-tick step and work-unit quotas (clamped to hard caps).
pub fn set_owner_quota(max_steps_per_tick: u32, work_quota_per_tick: u32) -> Result<(), JobError> {
    let (res, should_sync) = SCHEDULER.with_borrow_mut(|s| {
        let res = s.set_owner_quota(max_steps_per_tick, work_quota_per_tick);
        let should_sync = res.is_ok() && s.telemetry_synced && !s.stepping;
        (res, should_sync)
    });
    if should_sync {
        sync_host_telemetry();
    }
    res
}

/// Step active cooperative jobs within this tick's bounded step and work-unit quotas.
///
/// Wire this from `on_event` when `Event::Tick(dt)` arrives (and call [`clear`]
/// from `on_shutdown`). Returns the number of callback steps executed this tick.
/// Re-entrant calls from inside a running job callback are ignored and return `0`.
pub fn tick(dt: f32) -> u32 {
    let dt = if dt.is_finite() && dt >= 0.0 { dt } else { 0.0 };
    let entered = SCHEDULER.with_borrow_mut(|s| {
        if s.stepping || s.running_id.is_some() {
            false
        } else {
            s.stepping = true;
            true
        }
    });
    if !entered {
        return 0;
    }
    struct StepGuard;
    impl Drop for StepGuard {
        fn drop(&mut self) {
            SCHEDULER.with_borrow_mut(|s| {
                s.stepping = false;
            });
        }
    }
    let _guard = StepGuard;

    let (has_jobs, had_last_work) = SCHEDULER.with_borrow(|s| {
        (!s.active.is_empty(), s.steps_last_tick > 0 || s.work_last_tick > 0)
    });
    if !has_jobs {
        SCHEDULER.with_borrow_mut(|s| {
            s.steps_last_tick = 0;
            s.work_last_tick = 0;
        });
        if had_last_work {
            sync_host_telemetry();
        }
        return 0;
    }

    if fuel_headroom() == 0 {
        SCHEDULER.with_borrow_mut(|s| {
            s.steps_last_tick = 0;
            s.work_last_tick = 0;
            s.fuel_guarded_ticks = s.fuel_guarded_ticks.saturating_add(1);
            for job in &mut s.active {
                job.steps_this_tick = 0;
                job.work_this_tick = 0;
            }
        });
        sync_host_telemetry();
        return 0;
    }

    let (owner_max_steps, owner_work_quota) = SCHEDULER.with_borrow_mut(|s| {
        s.steps_last_tick = 0;
        s.work_last_tick = 0;
        for job in &mut s.active {
            job.steps_this_tick = 0;
            job.work_this_tick = 0;
        }
        (s.owner_max_steps_per_tick, s.owner_work_quota_per_tick)
    });

    let mut steps_used = 0u32;
    let mut work_used = 0u32;

    while steps_used < owner_max_steps && work_used < owner_work_quota {
        let remaining_owner_work = owner_work_quota.saturating_sub(work_used);
        let remaining_owner_steps = owner_max_steps.saturating_sub(steps_used);

        let next = SCHEDULER.with_borrow_mut(|s| {
            let idx = s.next_ready_index(remaining_owner_work)?;
            let mut entry = s.active.swap_remove(idx);
            entry.status = JobStatus::Running;
            s.running_id = Some(entry.id);
            s.running_cancelled = false;
            Some(entry)
        });

        let Some(mut entry) = next else {
            break;
        };

        let remaining_job_work = entry
            .work_quota_per_tick
            .saturating_sub(entry.work_this_tick)
            .min(remaining_owner_work);
        let remaining_job_steps = entry
            .max_steps_per_tick
            .saturating_sub(entry.steps_this_tick)
            .min(remaining_owner_steps);

        let ctx = JobCtx {
            id: entry.id,
            dt,
            step: entry.steps_run + 1,
            remaining_work_quota: remaining_job_work,
            remaining_steps: remaining_job_steps,
        };

        // Run callback with thread-local borrow released so re-entrant spawn/cancel works.
        let outcome = (entry.step)(&ctx);

        SCHEDULER.with_borrow_mut(|s| {
            let was_cancelled = s.running_cancelled;
            s.running_id = None;
            s.running_cancelled = false;

            entry.steps_run = entry.steps_run.saturating_add(1);
            entry.steps_this_tick = entry.steps_this_tick.saturating_add(1);
            steps_used = steps_used.saturating_add(1);

            let charge = match &outcome {
                JobOutcome::Yield { work_units } => (*work_units).max(1),
                JobOutcome::Complete | JobOutcome::Fail(_) => 1,
            };
            entry.work_units_used = entry.work_units_used.saturating_add(u64::from(charge));
            entry.work_this_tick = entry.work_this_tick.saturating_add(charge);
            work_used = work_used.saturating_add(charge);
            s.total_steps = s.total_steps.saturating_add(1);
            s.total_work_units = s.total_work_units.saturating_add(u64::from(charge));

            if was_cancelled {
                entry.status = JobStatus::Cancelled;
                s.cancelled_total = s.cancelled_total.saturating_add(1);
                s.push_terminal(entry.info());
                return;
            }

            match outcome {
                JobOutcome::Yield { .. } => {
                    entry.status = JobStatus::Yielded;
                    entry.seq = s.alloc_seq();
                    s.active.push(entry);
                }
                JobOutcome::Complete => {
                    entry.status = JobStatus::Completed;
                    s.completed_total = s.completed_total.saturating_add(1);
                    s.push_terminal(entry.info());
                }
                JobOutcome::Fail(msg) => {
                    entry.status = JobStatus::Failed(msg);
                    s.failed_total = s.failed_total.saturating_add(1);
                    s.push_terminal(entry.info());
                }
            }
        });
    }

    SCHEDULER.with_borrow_mut(|s| {
        s.steps_last_tick = steps_used;
        s.work_last_tick = work_used;
        if !s.active.is_empty() && (steps_used >= owner_max_steps || work_used >= owner_work_quota) {
            s.quota_throttled_ticks = s.quota_throttled_ticks.saturating_add(1);
        }
    });

    sync_host_telemetry();
    steps_used
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    fn reset_for_test() {
        TEST_FUEL_HEADROOM.with(|c| c.set(u64::MAX));
        clear();
        let _ = set_owner_quota(DEFAULT_STEPS_PER_TICK, DEFAULT_WORK_QUOTA_PER_TICK);
        SCHEDULER.with_borrow_mut(|s| {
            *s = Scheduler::default();
        });
    }

    #[test]
    fn stateful_job_resumes_across_ticks_and_drops_state_on_completion() {
        reset_for_test();
        struct DropFlag(Rc<Cell<bool>>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let dropped = Rc::new(Cell::new(false));
        let flag = DropFlag(Rc::clone(&dropped));

        let id = spawn_stateful(
            JobSpec::new("batch_scan").with_max_steps(2).with_work_quota(100),
            (0u32, flag),
            |state, ctx| {
                state.0 += 1;
                assert!(ctx.step >= 1);
                if state.0 >= 5 {
                    JobOutcome::Complete
                } else {
                    JobOutcome::yield_work(10)
                }
            },
        )
        .unwrap();

        assert_eq!(tick(0.016), 2);
        assert_eq!(status(id).unwrap().status, JobStatus::Yielded);
        assert!(!dropped.get());

        assert_eq!(tick(0.016), 2);
        assert_eq!(status(id).unwrap().steps_run, 4);
        assert!(!dropped.get());

        assert_eq!(tick(0.016), 1);
        let done = status(id).unwrap();
        assert_eq!(done.status, JobStatus::Completed);
        assert_eq!(done.steps_run, 5);
        assert!(dropped.get(), "state must drop immediately on completion");
        assert!(list().is_empty());
    }

    #[test]
    fn cancel_and_self_cancel_drop_state_cleanly() {
        reset_for_test();
        let dropped_a = Rc::new(Cell::new(false));
        let dropped_b = Rc::new(Cell::new(false));

        struct Guard(Rc<Cell<bool>>);
        impl Drop for Guard {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }

        let ga = Guard(Rc::clone(&dropped_a));
        let id_a = spawn(JobSpec::new("external_cancel"), move |_| {
            let _ = &ga;
            JobOutcome::yield_work(1)
        })
        .unwrap();

        let gb = Guard(Rc::clone(&dropped_b));
        let id_b = spawn(JobSpec::new("self_cancel"), move |ctx| {
            let _ = &gb;
            assert!(cancel(ctx.id));
            JobOutcome::yield_work(1)
        })
        .unwrap();

        assert!(cancel(id_a));
        assert!(dropped_a.get());
        assert_eq!(status(id_a).unwrap().status, JobStatus::Cancelled);

        assert_eq!(tick(0.016), 1);
        assert!(dropped_b.get());
        assert_eq!(status(id_b).unwrap().status, JobStatus::Cancelled);
        assert!(list().is_empty());
    }

    #[test]
    fn owner_work_quota_and_job_cap_prevent_runaway_work() {
        reset_for_test();
        set_owner_quota(4, 30).unwrap();

        for i in 0..MAX_JOBS_PER_MOD {
            spawn(JobSpec::new(format!("job_{i}")), |_| JobOutcome::yield_work(15)).unwrap();
        }
        assert_eq!(
            spawn(JobSpec::new("overflow"), |_| JobOutcome::Complete).unwrap_err(),
            JobError::TooManyJobs
        );

        let steps = tick(0.016);
        assert_eq!(steps, 2);
        let st = stats();
        assert_eq!(st.steps_last_tick, 2);
        assert_eq!(st.work_last_tick, 30);
        assert_eq!(st.quota_throttled_ticks, 1);

        clear();
        assert_eq!(stats().active_jobs, 0);
    }

    #[test]
    fn reentrant_tick_inside_job_is_ignored_without_clobbering_state() {
        reset_for_test();
        let inner_ran = Rc::new(Cell::new(0u32));
        let inner_ran_cb = Rc::clone(&inner_ran);
        spawn(JobSpec::new("other").with_priority(1), move |_| {
            inner_ran_cb.set(inner_ran_cb.get() + 1);
            JobOutcome::Complete
        })
        .unwrap();

        let reentrant_res = Rc::new(Cell::new(u32::MAX));
        let reentrant_res_cb = Rc::clone(&reentrant_res);
        let id = spawn(JobSpec::new("outer").with_priority(10), move |ctx| {
            if ctx.step == 1 {
                reentrant_res_cb.set(tick(0.016));
                assert!(cancel(ctx.id));
            }
            JobOutcome::yield_work(5)
        })
        .unwrap();

        assert_eq!(tick(0.016), 2);
        assert_eq!(reentrant_res.get(), 0, "re-entrant tick must be ignored");
        assert_eq!(inner_ran.get(), 1, "outer tick must continue cleanly");
        assert_eq!(status(id).unwrap().status, JobStatus::Cancelled);
    }

    #[test]
    fn tick_defers_when_fuel_headroom_is_zero_and_records_fuel_guarded_tick() {
        reset_for_test();
        let ran = Rc::new(Cell::new(0u32));
        let ran_cb = Rc::clone(&ran);
        spawn(JobSpec::new("deferred"), move |_| {
            ran_cb.set(ran_cb.get() + 1);
            JobOutcome::Complete
        })
        .unwrap();

        TEST_FUEL_HEADROOM.with(|c| c.set(0));
        assert_eq!(tick(0.016), 0);
        assert_eq!(ran.get(), 0);
        assert_eq!(stats().fuel_guarded_ticks, 1);
        assert_eq!(stats().active_jobs, 1);

        TEST_FUEL_HEADROOM.with(|c| c.set(500_000));
        assert_eq!(tick(0.016), 1);
        assert_eq!(ran.get(), 1);
        assert_eq!(stats().active_jobs, 0);
        assert_eq!(stats().completed_total, 1);
    }
}
