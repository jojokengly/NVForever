// SPDX-License-Identifier: MIT OR Apache-2.0
//! Resumable cooperative job scheduler for Luau code mods (`api = "0.5"`).
//!
//! Exposed to Luau scripts as `jobs` and `nvf.jobs`. Driven by existing
//! `Event::Tick(dt)` and cleared cleanly on `ScriptHost::drop` / `on_shutdown`.
//! Active jobs, per-tick callback counts, and per-owner work-unit quotas are
//! strictly bounded, and Lua `RegistryKey` handles are removed immediately on
//! completion, cancellation, or error so guest memory stays flat.

use crate::api_v02::{multi_err, opt_bool, opt_u32};
use mlua::{
    Error, Function, Lua, LuaString, MultiValue, RegistryKey, Result, Table, Thread, thread::ThreadStatus,
    Value,
};
use nvforever_codemod::{
    events, log,
    types::{Error as HostError, ErrorCode},
};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroU64;

pub const MAX_JOBS_PER_MOD: usize = 32;
pub const MAX_JOB_NAME_BYTES: usize = 64;
pub const DEFAULT_STEPS_PER_TICK: u32 = 8;
pub const MAX_STEPS_PER_TICK: u32 = 64;
pub const DEFAULT_WORK_QUOTA_PER_TICK: u32 = 256;
pub const MAX_WORK_QUOTA_PER_TICK: u32 = 4_096;
pub const MAX_TERMINAL_HISTORY: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
enum JobStatus {
    Queued,
    Running,
    Yielded,
    Completed,
    Cancelled,
    Failed(String),
}

impl JobStatus {
    const fn label(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Yielded => "yielded",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed(_) => "failed",
        }
    }

    fn error_msg(&self) -> Option<&str> {
        match self {
            Self::Failed(msg) => Some(msg.as_str()),
            _ => None,
        }
    }
}

enum JobTarget {
    Callback(RegistryKey),
    Coroutine(RegistryKey),
}

impl JobTarget {
    fn release(self, lua: &Lua) {
        match self {
            Self::Callback(k) | Self::Coroutine(k) => {
                let _ = lua.remove_registry_value(k);
            }
        }
    }
}

struct JobEntry {
    id: NonZeroU64,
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
    target: JobTarget,
    state_key: Option<RegistryKey>,
}

impl JobEntry {
    fn snapshot(&self) -> JobInfo {
        JobInfo {
            id: self.id.get(),
            name: self.name.clone(),
            priority: self.priority,
            status: self.status.clone(),
            steps_run: self.steps_run,
            work_units_used: self.work_units_used,
        }
    }

    fn release_keys(&mut self, lua: &Lua) {
        if let Some(key) = self.state_key.take() {
            let _ = lua.remove_registry_value(key);
        }
    }
}

#[derive(Clone, Debug)]
struct JobInfo {
    id: u64,
    name: String,
    priority: i32,
    status: JobStatus,
    steps_run: u64,
    work_units_used: u64,
}

impl JobInfo {
    fn to_lua_table(&self, lua: &Lua) -> Result<Table> {
        let t = lua.create_table()?;
        t.set("id", self.id as f64)?;
        t.set("name", self.name.as_str())?;
        t.set("priority", self.priority)?;
        t.set("status", self.status.label())?;
        t.set("steps_run", self.steps_run as f64)?;
        t.set("work_units", self.work_units_used as f64)?;
        if let Some(err) = self.status.error_msg() {
            t.set("error", err)?;
        }
        Ok(t)
    }
}

enum StepOutcome {
    Yield(u32),
    Complete,
    Fail(String),
}

struct JobManager {
    next_id: u64,
    next_seq: u64,
    owner_max_steps_per_tick: u32,
    owner_work_quota_per_tick: u32,
    active: Vec<JobEntry>,
    running_id: Option<NonZeroU64>,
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
    throttled_ticks: u64,
    fuel_guarded_ticks: u64,
    tick_subscribed: bool,
    telemetry_synced: bool,
}

impl Default for JobManager {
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
            throttled_ticks: 0,
            fuel_guarded_ticks: 0,
            tick_subscribed: false,
            telemetry_synced: false,
        }
    }
}

impl JobManager {
    fn alloc_seq(&mut self) -> u64 {
        let s = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        s
    }

    fn push_terminal(&mut self, info: JobInfo) {
        if self.terminal_history.len() >= MAX_TERMINAL_HISTORY {
            self.terminal_history.pop_front();
        }
        self.terminal_history.push_back(info);
    }

    fn next_ready_index(&self, remaining_owner_work: u32) -> Option<usize> {
        if remaining_owner_work == 0 {
            return None;
        }
        let mut best: Option<(usize, i32, u64)> = None;
        for (idx, job) in self.active.iter().enumerate() {
            if job.steps_this_tick >= job.max_steps_per_tick
                || job.work_this_tick >= job.work_quota_per_tick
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

    fn clear(&mut self, lua: Option<&Lua>) -> bool {
        let had_activity = self.telemetry_synced || !self.active.is_empty();
        if let Some(lua) = lua {
            for mut entry in std::mem::take(&mut self.active) {
                entry.release_keys(lua);
                entry.target.release(lua);
            }
        } else {
            self.active.clear();
        }
        self.terminal_history.clear();
        self.running_cancelled = self.running_id.is_some();
        self.steps_last_tick = 0;
        self.work_last_tick = 0;
        self.tick_subscribed = false;
        self.telemetry_synced = false;
        had_activity
    }
}

thread_local! {
    static MANAGER: RefCell<JobManager> = RefCell::new(JobManager::default());
}

fn host_err(code: ErrorCode, message: impl Into<String>) -> HostError {
    HostError {
        code,
        message: message.into(),
    }
}

fn parse_job_id(v: f64) -> Result<NonZeroU64> {
    if !v.is_finite() || v < 1.0 || v > 9_007_199_254_740_991.0 || v.fract() != 0.0 {
        return Err(Error::runtime("job id must be a positive integer"));
    }
    NonZeroU64::new(v as u64).ok_or_else(|| Error::runtime("job id must be positive"))
}

fn opt_i32_field(t: &Table, key: &str) -> Result<Option<i32>> {
    match t.get::<Value>(key)? {
        Value::Nil => Ok(None),
        #[cfg(target_arch = "wasm32")] Value::Integer(n) => Ok(Some(n)), #[cfg(not(target_arch = "wasm32"))] Value::Integer(n) => crate::lua_integer_to_i32(n).map(Some).map_err(|_| Error::runtime(format!("expected integer for {key}"))),
        Value::Number(n) if n.is_finite() && n.fract() == 0.0 && n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX) => {
            Ok(Some(n as i32))
        }
        _ => Err(Error::runtime(format!("expected integer for {key}"))),
    }
}

fn opt_string_field(t: &Table, key: &str) -> Result<Option<String>> {
    match t.get::<Value>(key)? {
        Value::Nil => Ok(None),
        Value::String(s) => Ok(Some(s.to_str()?.to_owned())),
        _ => Err(Error::runtime(format!("expected string for {key}"))),
    }
}

fn validate_name(name: &str) -> std::result::Result<(), HostError> {
    if name.is_empty() || name.len() > MAX_JOB_NAME_BYTES || name.chars().any(char::is_control) {
        return Err(host_err(
            ErrorCode::InvalidArg,
            format!("job name must be 1..={MAX_JOB_NAME_BYTES} non-control UTF-8 bytes"),
        ));
    }
    Ok(())
}

fn parse_work_units(val: &Value) -> std::result::Result<u32, String> {
    match val {
        Value::Nil => Ok(1),
        Value::Integer(n) => {
            if *n < 1 {
                Ok(1)
            } else {
                Ok((*n).min(MAX_WORK_QUOTA_PER_TICK as mlua::Integer) as u32)
            }
        }
        Value::Number(n) => {
            if !n.is_finite() {
                return Err("job work_units must be finite".into());
            }
            Ok(n.clamp(1.0, f64::from(MAX_WORK_QUOTA_PER_TICK)) as u32)
        }
        _ => Err("job work_units must be a number".into()),
    }
}

fn interpret_callback_values(values: MultiValue) -> StepOutcome {
    let mut iter = values.into_iter();
    let Some(first) = iter.next() else {
        return StepOutcome::Complete;
    };
    let second = iter.next();
    match first {
        Value::Nil | Value::Boolean(false) => StepOutcome::Complete,
        Value::Boolean(true) => match second {
            Some(v) => match parse_work_units(&v) {
                Ok(w) => StepOutcome::Yield(w),
                Err(e) => StepOutcome::Fail(e),
            },
            None => StepOutcome::Yield(1),
        },
        Value::Integer(_) | Value::Number(_) => match parse_work_units(&first) {
            Ok(w) => StepOutcome::Yield(w),
            Err(e) => StepOutcome::Fail(e),
        },
        Value::String(s) => {
            let Ok(text) = s.to_str() else {
                return StepOutcome::Fail("job status string must be UTF-8".into());
            };
            match text.as_ref() {
                "done" | "complete" | "completed" => StepOutcome::Complete,
                "yield" => match second {
                    Some(v) => match parse_work_units(&v) {
                        Ok(w) => StepOutcome::Yield(w),
                        Err(e) => StepOutcome::Fail(e),
                    },
                    None => StepOutcome::Yield(1),
                },
                "fail" | "error" => {
                    let msg = match second {
                        Some(Value::String(err_s)) => err_s.to_string_lossy().to_string(),
                        _ => "job failed".into(),
                    };
                    StepOutcome::Fail(msg)
                }
                other => StepOutcome::Fail(format!("unknown job step status {other:?}")),
            }
        }
        Value::Table(tbl) => {
            let status = tbl.get::<Value>("status").unwrap_or(Value::Nil);
            match status {
                Value::String(s) => {
                    let Ok(text) = s.to_str() else {
                        return StepOutcome::Fail("job status string must be UTF-8".into());
                    };
                    match text.as_ref() {
                        "done" | "complete" | "completed" => StepOutcome::Complete,
                        "yield" => {
                            let work = tbl.get::<Value>("work").unwrap_or(Value::Nil);
                            match parse_work_units(&work) {
                                Ok(w) => StepOutcome::Yield(w),
                                Err(e) => StepOutcome::Fail(e),
                            }
                        }
                        "fail" | "error" => {
                            let msg = tbl
                                .get::<Option<LuaString>>("error")
                                .ok()
                                .flatten()
                                .map_or_else(
                                    || "job failed".into(),
                                    |m| m.to_string_lossy().to_string(),
                                );
                            StepOutcome::Fail(msg)
                        }
                        other => StepOutcome::Fail(format!("unknown job step status {other:?}")),
                    }
                }
                Value::Nil => {
                    let work = tbl.get::<Value>("work").unwrap_or(Value::Nil);
                    match parse_work_units(&work) {
                        Ok(w) => StepOutcome::Yield(w),
                        Err(e) => StepOutcome::Fail(e),
                    }
                }
                _ => StepOutcome::Fail("job result table status must be a string".into()),
            }
        }
        _ => StepOutcome::Fail("unexpected job callback return type".into()),
    }
}

fn ensure_tick_subscribed() -> std::result::Result<(), HostError> {
    let already = MANAGER.with_borrow(|m| m.tick_subscribed);
    if already {
        return Ok(());
    }
    events::subscribe(events::Filter {
        kind: events::Kind::Tick,
        subject: None,
        form: None,
    })?;
    MANAGER.with_borrow_mut(|m| {
        m.tick_subscribed = true;
    });
    Ok(())
}

fn ensure_nvf_table(lua: &Lua) -> Result<Table> {
    let globals = lua.globals();
    if let Ok(Value::Table(t)) = globals.get::<Value>("nvf") {
        return Ok(t);
    }
    let t = lua.create_table()?;
    globals.set("nvf", t.clone())?;
    Ok(t)
}

fn to_wit_status(status: &JobStatus) -> nvforever_codemod::v05::jobs::JobStatus {
    use nvforever_codemod::v05::jobs::JobStatus as W;
    match status {
        JobStatus::Queued => W::Queued,
        JobStatus::Running => W::Running,
        JobStatus::Yielded => W::Yielded,
        JobStatus::Completed => W::Completed,
        JobStatus::Cancelled => W::Cancelled,
        JobStatus::Failed(_) => W::Failed,
    }
}

fn sync_host_telemetry() {
    use nvforever_codemod::v05::jobs::{self as wit_jobs, JobMetrics, JobSnapshot};
    let (metrics, active) = MANAGER.with_borrow_mut(|m| {
        m.telemetry_synced = true;
        let mut snaps: Vec<JobSnapshot> = m
            .active
            .iter()
            .map(|j| JobSnapshot {
                id: j.id.get(),
                name: j.name.clone(),
                priority: j.priority,
                status: to_wit_status(&j.status),
                steps_run: j.steps_run,
                work_units: j.work_units_used,
            })
            .collect();
        snaps.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
        let metrics = JobMetrics {
            active_jobs: (m.active.len() + usize::from(m.running_id.is_some())) as u32,
            max_jobs: MAX_JOBS_PER_MOD as u32,
            steps_last_tick: m.steps_last_tick,
            work_last_tick: m.work_last_tick,
            work_quota_per_tick: m.owner_work_quota_per_tick,
            max_steps_per_tick: m.owner_max_steps_per_tick,
            total_steps: m.total_steps,
            total_work_units: m.total_work_units,
            completed_jobs: m.completed_total,
            cancelled_jobs: m.cancelled_total,
            failed_jobs: m.failed_total,
            throttled_ticks: m.throttled_ticks,
            fuel_guarded_ticks: m.fuel_guarded_ticks,
        };
        (metrics, snaps)
    });
    wit_jobs::sync_telemetry(metrics, &active);
}

/// Clear all active Luau job references before dropping the `Lua` VM.
pub fn clear(lua: Option<&Lua>) {
    let (had_activity, is_stepping) = MANAGER.with_borrow_mut(|m| (m.clear(lua), m.stepping));
    if had_activity && !is_stepping {
        sync_host_telemetry();
    }
}

/// Install `jobs` and `nvf.jobs` into the Luau global environment.
pub fn install(lua: &Lua) -> Result<()> {
    clear(Some(lua));
    let m = lua.create_table()?;

    m.set(
        "spawn",
        lua.create_function(|lua, (first, second): (Value, Option<Value>)| {
            let (spec_tbl, callable) = match (first, second) {
                (Value::Function(f), None) => (None, Value::Function(f)),
                (Value::Thread(t), None) => (None, Value::Thread(t)),
                (Value::Table(spec), Some(c)) => (Some(spec), c),
                _ => {
                    return Err(Error::runtime(
                        "jobs.spawn expects (fn_or_thread) or (spec_table, fn_or_thread)",
                    ));
                }
            };

            let mut name = String::from("job");
            let mut priority = 0i32;
            let mut work_quota = DEFAULT_WORK_QUOTA_PER_TICK;
            let mut max_steps = DEFAULT_STEPS_PER_TICK;
            let mut auto_tick = true;
            let mut state_val: Option<Value> = None;

            if let Some(spec) = spec_tbl {
                if let Some(n) = opt_string_field(&spec, "name")? {
                    name = n;
                }
                if let Some(p) = opt_i32_field(&spec, "priority")? {
                    priority = p;
                }
                if let Some(wq) = opt_u32(&spec, "work_quota")? {
                    work_quota = wq;
                }
                if let Some(ms) = opt_u32(&spec, "max_steps")? {
                    max_steps = ms;
                }
                if let Some(at) = opt_bool(&spec, "auto_subscribe_tick")? {
                    auto_tick = at;
                }
                let st: Value = spec.get("state")?;
                if !matches!(st, Value::Nil) {
                    state_val = Some(st);
                }
            }

            if let Err(err) = validate_name(&name) {
                return multi_err(lua, err);
            }
            if work_quota == 0 || max_steps == 0 {
                return multi_err(
                    lua,
                    host_err(ErrorCode::InvalidArg, "work_quota and max_steps must be >= 1"),
                );
            }

            let over_cap = MANAGER.with_borrow(|mgr| {
                mgr.active.len() + usize::from(mgr.running_id.is_some()) >= MAX_JOBS_PER_MOD
            });
            if over_cap {
                return multi_err(
                    lua,
                    host_err(
                        ErrorCode::Failed,
                        format!("active job limit ({MAX_JOBS_PER_MOD}) exceeded"),
                    ),
                );
            }

            if auto_tick {
                if let Err(err) = ensure_tick_subscribed() {
                    return multi_err(lua, err);
                }
            }

            let target = match callable {
                Value::Function(func) => JobTarget::Callback(lua.create_registry_value(func)?),
                Value::Thread(thread) => {
                    if thread.status() != ThreadStatus::Resumable {
                        return multi_err(
                            lua,
                            host_err(ErrorCode::InvalidArg, "coroutine job is not resumable"),
                        );
                    }
                    JobTarget::Coroutine(lua.create_registry_value(thread)?)
                }
                _ => {
                    return Err(Error::runtime(
                        "jobs.spawn callable must be a function or coroutine thread",
                    ));
                }
            };

            let state_key = match state_val {
                Some(v) => Some(lua.create_registry_value(v)?),
                None => None,
            };

            let (id, is_stepping) = MANAGER.with_borrow_mut(|mgr| {
                let raw = mgr.next_id;
                let Some(id) = NonZeroU64::new(raw) else {
                    return (Err(host_err(ErrorCode::Failed, "job IDs exhausted")), mgr.stepping);
                };
                mgr.next_id = mgr.next_id.saturating_add(1);
                let seq = mgr.alloc_seq();
                mgr.active.push(JobEntry {
                    id,
                    name,
                    priority,
                    max_steps_per_tick: max_steps.clamp(1, MAX_STEPS_PER_TICK),
                    work_quota_per_tick: work_quota.clamp(1, MAX_WORK_QUOTA_PER_TICK),
                    status: JobStatus::Queued,
                    steps_run: 0,
                    work_units_used: 0,
                    steps_this_tick: 0,
                    work_this_tick: 0,
                    seq,
                    target,
                    state_key,
                });
                (Ok(id), mgr.stepping)
            });

            match id {
                Ok(id) => {
                    if !is_stepping {
                        sync_host_telemetry();
                    }
                    Ok(MultiValue::from_iter([Value::Number(id.get() as f64)]))
                }
                Err(e) => multi_err(lua, e),
            }
        })?,
    )?;

    m.set(
        "cancel",
        lua.create_function(|lua, raw_id: f64| {
            let id = parse_job_id(raw_id)?;
            let (removed, is_stepping) = MANAGER.with_borrow_mut(|mgr| {
                if mgr.running_id == Some(id) {
                    mgr.running_cancelled = true;
                    return (Ok(None), mgr.stepping);
                }
                let Some(pos) = mgr.active.iter().position(|j| j.id == id) else {
                    return (Err(()), mgr.stepping);
                };
                let mut entry = mgr.active.swap_remove(pos);
                entry.status = JobStatus::Cancelled;
                mgr.cancelled_total = mgr.cancelled_total.saturating_add(1);
                mgr.push_terminal(entry.snapshot());
                (Ok(Some(entry)), mgr.stepping)
            });
            match removed {
                Ok(Some(mut entry)) => {
                    entry.release_keys(lua);
                    entry.target.release(lua);
                    if !is_stepping {
                        sync_host_telemetry();
                    }
                    Ok(true)
                }
                Ok(None) => Ok(true),
                Err(()) => Ok(false),
            }
        })?,
    )?;

    m.set(
        "cancel_all",
        lua.create_function(|lua, ()| {
            let (drained, is_stepping, cancelled_running) = MANAGER.with_borrow_mut(|mgr| {
                let mut out = Vec::with_capacity(mgr.active.len());
                for mut entry in std::mem::take(&mut mgr.active) {
                    entry.status = JobStatus::Cancelled;
                    mgr.cancelled_total = mgr.cancelled_total.saturating_add(1);
                    mgr.push_terminal(entry.snapshot());
                    out.push(entry);
                }
                let cancelled_running = mgr.running_id.is_some() && !mgr.running_cancelled;
                mgr.running_cancelled |= cancelled_running;
                (out, mgr.stepping, cancelled_running)
            });
            let count = drained.len() + usize::from(cancelled_running);
            for mut entry in drained {
                entry.release_keys(lua);
                entry.target.release(lua);
            }
            if count > 0 && !is_stepping {
                sync_host_telemetry();
            }
            Ok(count)
        })?,
    )?;

    m.set(
        "status",
        lua.create_function(|lua, raw_id: f64| {
            let id = parse_job_id(raw_id)?;
            let info = MANAGER.with_borrow(|mgr| {
                if let Some(entry) = mgr.active.iter().find(|j| j.id == id) {
                    return Some(entry.snapshot());
                }
                mgr.terminal_history
                    .iter()
                    .rev()
                    .find(|j| j.id == id.get())
                    .cloned()
            });
            match info {
                Some(i) => Ok(Value::Table(i.to_lua_table(lua)?)),
                None => Ok(Value::Nil),
            }
        })?,
    )?;

    m.set(
        "list",
        lua.create_function(|lua, ()| {
            let mut infos: Vec<JobInfo> =
                MANAGER.with_borrow(|mgr| mgr.active.iter().map(JobEntry::snapshot).collect());
            infos.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| a.id.cmp(&b.id)));
            let out = lua.create_table()?;
            for (idx, info) in infos.into_iter().enumerate() {
                out.set(idx + 1, info.to_lua_table(lua)?)?;
            }
            Ok(out)
        })?,
    )?;

    m.set(
        "stats",
        lua.create_function(|lua, ()| {
            let t = lua.create_table()?;
            MANAGER.with_borrow(|mgr| -> Result<()> {
                t.set(
                    "active",
                    mgr.active.len() + usize::from(mgr.running_id.is_some()),
                )?;
                t.set("max_jobs", MAX_JOBS_PER_MOD)?;
                t.set("steps_last_tick", mgr.steps_last_tick)?;
                t.set("work_last_tick", mgr.work_last_tick)?;
                t.set("work_quota_per_tick", mgr.owner_work_quota_per_tick)?;
                t.set("max_steps_per_tick", mgr.owner_max_steps_per_tick)?;
                t.set("total_steps", mgr.total_steps as f64)?;
                t.set("total_work_units", mgr.total_work_units as f64)?;
                t.set("completed_total", mgr.completed_total as f64)?;
                t.set("cancelled_total", mgr.cancelled_total as f64)?;
                t.set("failed_total", mgr.failed_total as f64)?;
                t.set("throttled_ticks", mgr.throttled_ticks as f64)?;
                t.set("fuel_guarded_ticks", mgr.fuel_guarded_ticks as f64)?;
                t.set(
                    "fuel_headroom",
                    nvforever_codemod::v05::jobs::fuel_headroom() as f64,
                )?;
                Ok(())
            })?;
            Ok(t)
        })?,
    )?;

    m.set(
        "set_quota",
        lua.create_function(|lua, spec: Table| {
            let max_steps = opt_u32(&spec, "max_steps_per_tick")?;
            let work_quota = opt_u32(&spec, "work_quota_per_tick")?;
            if max_steps == Some(0) || work_quota == Some(0) {
                return multi_err(
                    lua,
                    host_err(
                        ErrorCode::InvalidArg,
                        "max_steps_per_tick and work_quota_per_tick must be >= 1",
                    ),
                );
            }
            let (changed, is_stepping) = MANAGER.with_borrow_mut(|mgr| {
                let mut changed = false;
                if let Some(ms) = max_steps {
                    mgr.owner_max_steps_per_tick = ms.clamp(1, MAX_STEPS_PER_TICK);
                    changed = true;
                }
                if let Some(wq) = work_quota {
                    mgr.owner_work_quota_per_tick = wq.clamp(1, MAX_WORK_QUOTA_PER_TICK);
                    changed = true;
                }
                (changed && mgr.telemetry_synced, mgr.stepping)
            });
            if changed && !is_stepping {
                sync_host_telemetry();
            }
            Ok(MultiValue::from_iter([Value::Boolean(true)]))
        })?,
    )?;

    m.set(
        "step",
        lua.create_function(|lua, dt: Option<f64>| {
            let dt = dt.map_or(0.0, |v| if v.is_finite() && v >= 0.0 { v as f32 } else { 0.0 });
            let ran = step_jobs(lua, dt).map_err(Error::runtime)?;
            Ok(ran)
        })?,
    )?;

    let globals = lua.globals();
    globals.set("jobs", m.clone())?;
    let nvf = ensure_nvf_table(lua)?;
    nvf.set("jobs", m)?;
    Ok(())
}

/// Step active Luau jobs on `Event::Tick(dt)`.
pub fn on_tick(lua: &Lua, dt: f32) -> std::result::Result<(), String> {
    let dt = if dt.is_finite() && dt >= 0.0 { dt } else { 0.0 };
    let _ = step_jobs(lua, dt)?;
    Ok(())
}

fn step_jobs(lua: &Lua, dt: f32) -> std::result::Result<u32, String> {
    MANAGER.with_borrow_mut(|m| {
        if m.stepping || m.running_id.is_some() {
            return Err("jobs.step() cannot be called re-entrantly from inside a running job".to_owned());
        }
        m.stepping = true;
        Ok(())
    })?;
    struct StepGuard;
    impl Drop for StepGuard {
        fn drop(&mut self) {
            MANAGER.with_borrow_mut(|m| {
                m.stepping = false;
            });
        }
    }
    let _guard = StepGuard;

    let (has_jobs, had_last_work) = MANAGER.with_borrow(|m| {
        (!m.active.is_empty(), m.steps_last_tick > 0 || m.work_last_tick > 0)
    });
    if !has_jobs {
        MANAGER.with_borrow_mut(|m| {
            m.steps_last_tick = 0;
            m.work_last_tick = 0;
        });
        if had_last_work {
            sync_host_telemetry();
        }
        return Ok(0);
    }

    if nvforever_codemod::v05::jobs::fuel_headroom() == 0 {
        MANAGER.with_borrow_mut(|m| {
            m.steps_last_tick = 0;
            m.work_last_tick = 0;
            m.fuel_guarded_ticks = m.fuel_guarded_ticks.saturating_add(1);
            for job in &mut m.active {
                job.steps_this_tick = 0;
                job.work_this_tick = 0;
            }
        });
        sync_host_telemetry();
        return Ok(0);
    }

    let (owner_max_steps, owner_work_quota) = MANAGER.with_borrow_mut(|m| {
        m.steps_last_tick = 0;
        m.work_last_tick = 0;
        for job in &mut m.active {
            job.steps_this_tick = 0;
            job.work_this_tick = 0;
        }
        (m.owner_max_steps_per_tick, m.owner_work_quota_per_tick)
    });

    let mut steps_used = 0u32;
    let mut work_used = 0u32;

    while steps_used < owner_max_steps && work_used < owner_work_quota {
        let remaining_owner_work = owner_work_quota.saturating_sub(work_used);
        let remaining_owner_steps = owner_max_steps.saturating_sub(steps_used);

        let next = MANAGER.with_borrow_mut(|m| {
            let idx = m.next_ready_index(remaining_owner_work)?;
            let mut entry = m.active.swap_remove(idx);
            entry.status = JobStatus::Running;
            m.running_id = Some(entry.id);
            m.running_cancelled = false;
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

        let outcome = run_one_luau_step(
            lua,
            &entry,
            dt,
            remaining_job_work,
            remaining_job_steps,
        );

        let mut drop_entry: Option<JobEntry> = None;
        MANAGER.with_borrow_mut(|m| {
            let was_cancelled = m.running_cancelled;
            m.running_id = None;
            m.running_cancelled = false;

            entry.steps_run = entry.steps_run.saturating_add(1);
            entry.steps_this_tick = entry.steps_this_tick.saturating_add(1);
            steps_used = steps_used.saturating_add(1);

            let charge = match &outcome {
                StepOutcome::Yield(w) => (*w).max(1),
                StepOutcome::Complete | StepOutcome::Fail(_) => 1,
            };
            entry.work_units_used = entry.work_units_used.saturating_add(u64::from(charge));
            entry.work_this_tick = entry.work_this_tick.saturating_add(charge);
            work_used = work_used.saturating_add(charge);
            m.total_steps = m.total_steps.saturating_add(1);
            m.total_work_units = m.total_work_units.saturating_add(u64::from(charge));

            if was_cancelled {
                entry.status = JobStatus::Cancelled;
                m.cancelled_total = m.cancelled_total.saturating_add(1);
                m.push_terminal(entry.snapshot());
                drop_entry = Some(entry);
                return;
            }

            match outcome {
                StepOutcome::Yield(_) => {
                    entry.status = JobStatus::Yielded;
                    entry.seq = m.alloc_seq();
                    m.active.push(entry);
                }
                StepOutcome::Complete => {
                    entry.status = JobStatus::Completed;
                    m.completed_total = m.completed_total.saturating_add(1);
                    m.push_terminal(entry.snapshot());
                    drop_entry = Some(entry);
                }
                StepOutcome::Fail(msg) => {
                    log::write(
                        log::Level::Warn,
                        &format!("jobs[{}]: {msg}", entry.name),
                    );
                    entry.status = JobStatus::Failed(msg);
                    m.failed_total = m.failed_total.saturating_add(1);
                    m.push_terminal(entry.snapshot());
                    drop_entry = Some(entry);
                }
            }
        });

        if let Some(mut finished) = drop_entry {
            finished.release_keys(lua);
            finished.target.release(lua);
        }
    }

    MANAGER.with_borrow_mut(|m| {
        m.steps_last_tick = steps_used;
        m.work_last_tick = work_used;
        if !m.active.is_empty() && (steps_used >= owner_max_steps || work_used >= owner_work_quota) {
            m.throttled_ticks = m.throttled_ticks.saturating_add(1);
        }
    });

    sync_host_telemetry();
    Ok(steps_used)
}

fn build_step_args(
    lua: &Lua,
    entry: &JobEntry,
    dt: f32,
    remaining_work_quota: u32,
    remaining_steps: u32,
) -> Result<MultiValue> {
    let ctx = lua.create_table()?;
    ctx.set("id", entry.id.get() as f64)?;
    ctx.set("dt", f64::from(dt))?;
    ctx.set("step", (entry.steps_run + 1) as f64)?;
    ctx.set("remaining_work_quota", remaining_work_quota)?;
    ctx.set("remaining_steps", remaining_steps)?;

    if let Some(state_key) = &entry.state_key {
        let state_val: Value = lua.registry_value(state_key)?;
        Ok(MultiValue::from_iter([state_val, Value::Table(ctx)]))
    } else {
        Ok(MultiValue::from_iter([Value::Table(ctx)]))
    }
}

fn run_one_luau_step(
    lua: &Lua,
    entry: &JobEntry,
    dt: f32,
    remaining_work_quota: u32,
    remaining_steps: u32,
) -> StepOutcome {
    let args = match build_step_args(lua, entry, dt, remaining_work_quota, remaining_steps) {
        Ok(args) => args,
        Err(e) => return StepOutcome::Fail(e.to_string()),
    };

    match &entry.target {
        JobTarget::Callback(key) => {
            let func: Function = match lua.registry_value(key) {
                Ok(f) => f,
                Err(e) => return StepOutcome::Fail(e.to_string()),
            };
            match func.call::<MultiValue>(args) {
                Ok(values) => interpret_callback_values(values),
                Err(e) => StepOutcome::Fail(e.to_string()),
            }
        }
        JobTarget::Coroutine(key) => {
            let thread: Thread = match lua.registry_value(key) {
                Ok(t) => t,
                Err(e) => return StepOutcome::Fail(e.to_string()),
            };
            if thread.status() != ThreadStatus::Resumable {
                return StepOutcome::Complete;
            }
            match thread.resume::<MultiValue>(args) {
                Ok(values) => match thread.status() {
                    ThreadStatus::Resumable => {
                        let work = values
                            .into_iter()
                            .next()
                            .map_or(Ok(1), |v| parse_work_units(&v));
                        match work {
                            Ok(w) => StepOutcome::Yield(w),
                            Err(e) => StepOutcome::Fail(e),
                        }
                    }
                    ThreadStatus::Finished => StepOutcome::Complete,
                    ThreadStatus::Error => StepOutcome::Fail("coroutine errored".into()),
                    ThreadStatus::Running | ThreadStatus::Normal => {
                        StepOutcome::Fail("coroutine returned in invalid state".into())
                    }
                },
                Err(e) => StepOutcome::Fail(e.to_string()),
            }
        }
    }
}
