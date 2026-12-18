# Code Mods API 0.5 authoring guide

Code Mods `0.5` (`api = "0.5"`) preserves the complete API `0.4` gameplay and
callback surface (`CodeModV04` / `on_event_v04`) and adds live **gameplay scene
inspection & model/surface/optic bindings** (`scene` / `nvf.scene` in Luau,
`nvforever_codemod::v05::scene` in Rust), expanded secondary **RTT camera
bounds and adaptive frame/pixel budgeting** (`fov_deg` `1.0..=120.0`,
`width`/`height` `64..=2048` px), model-space **optic discovery**, and a
bounded **cooperative job scheduler** (`jobs` / `nvf.jobs` in Luau,
`nvforever_codemod::jobs` in Rust) [design].

API `0.1` is frozen; APIs `0.2` through `0.5` are unstable until a named
release freezes them and may change between releases. The additive `0.5` WIT
contract lives in
[`schemas/codemod/wit-v05/world.wit`](../../schemas/codemod/wit-v05/world.wit)
(`nvforever:api@0.5.0`, mirrored byte-for-byte in
[`crates/nvforever-codemod/wit-v05/world.wit`](../../crates/nvforever-codemod/wit-v05/world.wit)).

## Manifest (`codemod.toml`) & capabilities

Set `api = "0.5"` in `codemod.toml`. Code Mods `0.5` introduces no new
capability token strings — it gates operations through existing capabilities:

| Feature / call | Required capability | Notes |
| --- | --- | --- |
| `scene.model`, `unwatch`, `node`, `find`, `nodes`, `raycast` | `game.read` | Gameplay stage only (never motion tier) |
| `scene.bind`, `unbind`, `bound` with `"camera"`, `"surface"`, `"optic"` | `game.read`, `render.rtt` | Handle must be an owned `RenderCamera` |
| `scene.bind`, `unbind`, `bound` with `"prop"` | `game.read`, `vfx.draw` | Handle must be an owned `MeshInstance` |
| `scene.define`, `undefine` | `game.read`, `anim.play` | Defines or removes a named model-local socket (e.g. `"optic"`) |
| `jobs` / `nvf.jobs` (`auto_subscribe_tick = true`, default) | `events` *(unless `auto_subscribe_tick = false`)* | Uses `Event::Tick(dt)`; manual `jobs.step(dt)` works without subscribing |

### Minimal Luau `0.5` manifest

```toml
id = "example-v05-luau"
name = "Example 0.5 Luau Scene Mod"
version = "0.1.0"
api = "0.5"
runtime = "luau"
scripts = ["main.luau"]
authors = ["Example Author"]
license = "MIT OR Apache-2.0"
description = "Uses API 0.5 live scene inspection and cooperative jobs."
function-prefix = "ExampleV05_"
permissions = ["events", "game.read", "render.rtt"]
script-permissions = ["events", "game.read", "render.rtt"]
```

### Minimal Rust `0.5` setup

In `Cargo.toml`, enable feature `v05` (which pulls in `v04` and
`nvforever:api@0.5.0`):

```toml
nvforever-codemod = { path = "sdk", version = "0.1.0", default-features = false, features = ["v05"] }
```

In `src/lib.rs`, implement `nvforever_codemod::v05::CodeModV04` and export with
`export_codemod_v04!`:

```rust
use nvforever_codemod::{export_codemod_v04, v05::CodeModV04};

struct MyMod;

impl CodeModV04 for MyMod {
    fn init() -> Result<(), String> {
        Ok(())
    }
}

export_codemod_v04!(MyMod);
```

`export_codemod_v04!` runs `CodeModV04::on_event` first and then ticks
`nvforever_codemod::jobs` on `Event::Tick(dt)` (respecting `JOB_FUEL_RESERVE`
and syncing live job telemetry to F8 Diagnostics) and clears active jobs on
`on_shutdown` whenever `v05` is enabled. Use `fnvtool codemod new my-mod` (or
`--api 0.5`) to scaffold either a Rust or Luau `0.5` starter package.

## 1. Live Scene Inspection & Bindings (`scene`)

Both `scene` and `nvf.scene` in Luau (and `nvforever_codemod::v05::scene` in
Rust) expose the `nvforever:api@0.5.0` `scene` interface [design].

### Opaque IDs in Luau vs. Rust

Scene model IDs (`model.id`, `model.optic`, `model.sight`) and node IDs
(`node.id`, `node.parent`, `hit.node`) are `u64` identifiers in Rust. Because
Luau `number` values are IEEE-754 64-bit floats (53-bit integer precision), the
Luau host encodes every scene `u64` ID as a **16-character lowercase hex
string** (`model.id`, `node.id`, etc.). Always treat these IDs as opaque strings
and pass them unchanged to `scene.node`, `scene.find`, `scene.nodes`,
`scene.raycast`, and `scene.bind`.

### Watching and Inspecting Models (`0x14` = First-Person Weapon)

- **`scene.model(reference?)`** (`reference` defaults to `0x14` in Luau; `None`
  if not yet streamed/mounted): First query subscribes the mod to post-pose
  snapshots for that reference (`MAX_WATCH = 8` per mod). Returns `ModelInfo`:
  - `id` (`string` / `u64`), `frame`, `reference`, `form`, `asset`, `editor_id`
  - Weapon state: `scoped`, `drawn`, `aiming`, `mods` (bitmask of installed mods)
  - Discovered anchors: `optic` (Eyepiece / `LensMount` / `ScopeLens` node ID),
    `sight` (sight anchor node ID), and `radius`
- **`scene.unwatch(reference)`**: Stops watching a reference.
- **`scene.node(model_id, node_id)` / `scene.find(model_id, name)` /
  `scene.nodes(model_id, start?, count?)`**:
  - `nodes` returns up to `64` nodes per page (`MAX_NODES = 512` cached per model).
  - Each `NodeInfo` carries `id`, `parent`, `name`, `mesh`, `local` pose (Luau `node["local"]`), `world`
    pose, `camera` pose (ready-to-use viewer basis), and optional `extent`
    (`min`/`max` `Bounds`).
- **`scene.raycast(model_id, origin, direction, distance)`**:
  Runs a bounded raycast against the live snapshot geometry (`MAX_TRIANGLES =
  32_768`) without stalling on GPU readbacks, returning `{ node, distance,
  point, normal }` or `nil`.

### Binding Cameras, Surfaces, Optics & Props (`scene.bind`)

`scene.bind(kind, handle, model_id, node_id, offset?, priority?)`:

- **`kind`**:
  - `"camera"` (`render.rtt`, `RenderCamera`): Attaches the camera's live view
    transform to `node_id` (plus game-local `offset = { x, y, z }`: `+x` right,
    `+y` forward, `+z` up), tracking the node's post-propagation world pose with
    zero 1-frame lag.
  - `"surface"` (`render.rtt`, `RenderCamera`): Projects the RTT feed onto any
    existing game mesh subtree (`NifMaterial`, `StandardMaterial`,
    `CodemodPbrMaterial`) without cloning proxy `.glb` files or mutating shared
    material assets. Highest `(priority, owner, ...)` wins deterministically.
  - `"optic"` (`render.rtt`, `RenderCamera`): Binds the RTT feed directly onto
    the equipped weapon's `ScopeLens` / `LensMount` (`model.scoped` must be
    `true` and `node_id == model.optic`). Gated on `has_scope && aiming &&
    visible`, coordinates vanilla 2D scope suppression, and restores cleanly on
    loss/unequip/retire.
  - `"prop"` (`vfx.draw`, `MeshInstance`): Binds an owned glTF/mesh instance to
    the target node.
- **`offset`**: Default `{ x = 0, y = 0, z = 0 }`, clamped `|axis| <= 10_000`.
- **`priority`**: Integer in `-100..=100` (default `0`).
- **`scene.unbind(kind, handle)`** / **`scene.bound(kind, handle)`**: Remove or
  query active bindings (`MAX_BINDINGS = 32` per mod).
- **`scene.define(asset, socket)` / `scene.undefine(asset, name)`**
  (`anim.play`): Register or remove model-local sockets (such as `"optic"` on
  modded weapons) with `{ name, pos, forward, up, radius }`.

See [surfaces-05.md](surfaces-05.md) for the full renderer & restoration design
and [optic-detection.md](optic-detection.md) for calibrated stock/DLC/dynamic
NIF optic discovery rules.

## 2. Expanded RTT Cameras & Adaptive Pixel Budget

For `api = "0.5"` manifests, `render_fx.create_render_camera` /
`update_render_camera` raise the secondary camera caps while preserving legacy
behavior for small targets ([surfaces-05.md](surfaces-05.md)):

- **`fov_deg`:** `1.0..=120.0` (down from `15.0` minimum, enabling native optical
  magnification up to high-power scopes without digital cropping).
- **`width` / `height`:** `64..=2048` px (including thermal heat-mask targets).
- **Adaptive per-frame pixel budget:** Up to `4_194_304` px/frame (`2048x2048`)
  when smoothed frame time is `<= 20 ms`, scaling smoothly to the `1_572_864` px
  (`6 * 512x512`) floor under pressure with starvation-free priority for active
  `Optic` cameras.

Check `examples/codemods/dual-render-scope/` for a complete B42-style variable-zoom
dual-render scope built purely on API `0.5` without hardcoded per-weapon
coordinates or proxy `.glb` lenses.

## 3. Cooperative Job Scheduler (`jobs`)

Available in Luau as `jobs` and `nvf.jobs`, and in Rust (with `features =
["v05"]`) as `nvforever_codemod::jobs` [design]:

- **Purpose:** Spread heavy initialization scans, multi-step world builds, or
  background batching across multiple `Event::Tick(dt)` frames while keeping
  per-frame Wasmtime fuel bounded and dropping finished/cancelled job state
  immediately so linear memory / Lua registry usage stays flat.
- **Bounds:**
  - `MAX_JOBS_PER_MOD = 32` simultaneous queued/yielded jobs
  - `MAX_JOB_NAME_BYTES = 64` UTF-8 bytes
  - `DEFAULT_STEPS_PER_TICK = 8` (hard cap `64`)
  - `DEFAULT_WORK_QUOTA_PER_TICK = 256` units (hard cap `4_096`)
  - `MAX_TERMINAL_HISTORY = 16` recent completed/cancelled/failed summaries
- **Luau API (`jobs` / `nvf.jobs`):**
  - `jobs.spawn(spec_or_fn, fn_or_thread?) -> (job_id?, err?)` (accepts either a
    step callback `(ctx) -> outcome` / `(state, ctx) -> outcome` or a Lua
    `coroutine.create` thread; `auto_subscribe_tick` defaults to `true`)
  - `jobs.cancel(id) -> bool`, `jobs.cancel_all() -> count`
  - `jobs.status(id) -> JobInfo?`, `jobs.list() -> { JobInfo }`,
    `jobs.stats() -> JobStats`
  - `jobs.set_quota({ max_steps_per_tick?, work_quota_per_tick? }) -> (bool?, err?)`
  - `jobs.step(dt?) -> steps_run` (optional manual pump when
    `auto_subscribe_tick = false`)
- **Rust SDK (`nvforever_codemod::jobs`):**
  - `spawn(JobSpec, FnMut(&JobCtx) -> JobOutcome)` and `spawn_stateful(JobSpec, state, |&mut state, ctx| ...)`
  - `cancel(id)`, `cancel_all()`, `status(id)`, `list()`, `stats()`, `set_owner_quota(steps, work)`
  - Automatically driven by `export_codemod_v04!` when `feature = "v05"` is active.
