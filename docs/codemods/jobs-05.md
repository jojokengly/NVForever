# Code Mods 0.5.4 — Resumable Cooperative Jobs, Profiling & F8 Diagnostics

Status: **`api = "0.5"` (`[design]`)**

Code Mods `0.5.4` adds runtime scalability primitives for multi-mod sessions:

1. **Resumable cooperative jobs** in both Luau (`jobs` / `nvf.jobs`) and the Rust
   SDK (`nvforever_codemod::jobs`), driven through the existing tick and
   lifecycle hooks (`Event::Tick(dt)` and `on_shutdown`).
2. **Per-mod multi-tier profiling & resource budgets** capturing actual guest
   Wasmtime fuel and wall-clock microseconds across `Init`, `Gameplay`,
   `Visual`, `Audio`, and `Motion` tiers.
3. **Cross-mod diagnostics & conflict inspection** surfaced in the `F8` Code
   Mod DevTools overlay (`Profiler` + `Diagnostics` tabs).

---

## 1. Cooperative Jobs in Luau (`api = "0.5"`)

Luau mods on `api = "0.5"` receive the frozen `jobs` global (also aliased at
`nvf.jobs`). Type declarations are provided in `jobs.d.luau`.

### Stateful callback style

```luau
local id, err = jobs.spawn({
    name = "scan_cells",
    priority = 10,
    work_quota = 64,
    max_steps = 4,
    state = { cursor = 1, total = 200 },
}, function(state, ctx)
    local stop = math.min(state.cursor + 15, state.total)
    for i = state.cursor, stop do
        -- bounded batch step
    end
    state.cursor = stop + 1
    if state.cursor > state.total then
        return "done"
    end
    return "yield", 16
end)
```

### Coroutine style

`jobs.spawn` also accepts a `coroutine.create` thread:

```luau
local worker = coroutine.create(function(ctx)
    for batch = 1, 10 do
        -- process one slice
        ctx = coroutine.yield(10) -- yields 10 work units, resumes next step
    end
end)

local id, err = jobs.spawn({ name = "coroutine_worker", work_quota = 30 }, worker)
```

### Quotas, Fuel Guard & Memory Safety

- **Per-mod active job cap:** `32` concurrent active jobs (`MAX_JOBS_PER_MOD`).
- **Per-tick step & work bounds:** default `8` steps/tick (max `64`) and `256`
  work units/tick (max `4096`), tunable per mod via `jobs.set_quota(...)`.
- **Automatic tick wiring:** `jobs.spawn` auto-subscribes to `"tick"` via
  `events` once (unless `auto_subscribe_tick = false` is passed) and steps
  **after** normal `on_event("tick", ...)` handlers on each `Event::Tick(dt)`.
- **Engine fuel guard & F8 telemetry (`nvforever:api/jobs@0.5.0`):** Execution
  runs inside Wasmtime's `CALL_FUEL` / `FRAME_FUEL` guard. Before stepping
  cooperative jobs on a tick, both the Luau host and Rust SDK query the host's
  `jobs.fuel-headroom()` (computed from remaining `frame_fuel` recorded at call
  start minus `JOB_FUEL_RESERVE` = `1_000_000`). When headroom is `0`, queued
  jobs defer cleanly to the next tick, `fuel_guarded_ticks` increments, and
  normal `on_event("tick")` handlers still run first. Running steps still rely
  on Wasmtime's `CALL_FUEL` / `FRAME_FUEL` cutoff rather than mid-step hard
  preemption.
- **Re-entrancy guard:** Calling `jobs.step()` from inside a running Luau job
  callback/coroutine raises an error cleanly (and `nvforever_codemod::jobs::tick`
  returns `0`) without clobbering `running_id` or per-tick counters.
- **Live F8 Diagnostics sync:** Guest schedulers publish active job snapshots
  and per-owner metrics (`active_jobs`, `steps_last_tick`, `work_last_tick`,
  `total_steps`, `total_work_units`, `fuel_guarded_ticks`) over `jobs.sync-telemetry`
  so F8's `Jobs`, `Work/Tick`, `Fuel guard`, and `Active Cooperative Jobs` tables
  reflect live Luau and Rust `0.5` jobs alongside any host-scheduled jobs.
- **Zero guest memory growth:** Finished, failed, or cancelled Luau jobs
  immediately release their `RegistryKey` callback/thread and state handles so
  Luau's garbage collector reclaims memory promptly. All active jobs are cleared
  on `on_shutdown` / hot-reload / unload.

---

## 2. Cooperative Jobs in Rust SDK (`nvforever_codemod::jobs`)

Rust `wasm32-wasip2` mods targeting `0.5` use `nvforever_codemod::jobs`:

```rust
use nvforever_codemod::jobs::{self, JobOutcome, JobSpec};

// In init():
jobs::spawn_stateful(
    JobSpec::new("mesh_bake").with_priority(5).with_max_steps(2).with_work_quota(64),
    0u32,
    |step_count, ctx| {
        *step_count += 1;
        if *step_count >= 10 {
            JobOutcome::Complete
        } else {
            JobOutcome::yield_work(8)
        }
    },
)?;

// In on_event(Event::Tick(dt)):
jobs::tick(dt);

// In on_shutdown():
jobs::clear();
```

- `jobs::cancel(id)` / `jobs::cancel_all()` cancel jobs immediately and drop
  their boxed state closures without waiting for the next tick.
- Re-entrant `jobs::spawn` and `jobs::cancel` inside a running job callback are
  safe because the scheduler releases its thread-local borrow across each step;
  re-entrant `jobs::tick` is ignored (returns `0`) without clobbering state.
- When `feature = "v05"` is enabled, `export_codemod_v04!` runs
  `CodeModV04::on_event` first and then ticks `nvforever_codemod::jobs` if
  `jobs::fuel_headroom` is above `JOB_FUEL_RESERVE`, syncing telemetry to F8.

---

## 3. Profiling, Resource Budgets & F8 Diagnostics

The host runtime (`crates/fnv-codemod/src/runtime/`) records execution metrics at
every guest boundary:

- **Init:** `init_us` and `init_fuel` at component instantiation + `init()`.
- **Gameplay:** `last_us`, rolling `avg_us`, `peak_us`, `frame_fuel`,
  `total_fuel`, plus call counts by kind (`hook`, `function`, `interop`,
  `tick`, `event`) and `fuel_throttled_frames`.
- **Visual / Audio / Motion:** actual Wasmtime fuel consumed (`u64::MAX -
  store.get_fuel()`) and wall-clock microseconds per tier call, plus overruns.
- **Resource budgets:** live guest linear memory (`limits.total.used / cap`),
  persistent save storage (`storage_bytes / MAX_STORAGE_BYTES`), owned handles,
  modifier layers, event filters, interop exports/subscriptions, and host jobs.
- **Cross-mod diagnostics (F8 → Diagnostics tab):**
  - **Modifier overlaps:** detects multiple mods targeting the same property
    path and highlights `Override` shadowing and fold priority winners.
  - **Hook chains:** lists multi-mod `on_hook` chains in execution load order.
  - **Actor/target claim conflicts:** detects colliding `PoseClaim`,
    `MovementClaim`, `VatsPart`, `PhysicalRig`, and `Destructible` targets.
  - **Audio category overlaps & missing interop publishers.**
  - **Budget pressure (`>= 80%`) & fault summaries**, tallied per mod (`C/W`).
