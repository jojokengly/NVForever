# Code Mods 0.5 Surfaces, Model-Bound Cameras & Direct Optics

[design] Code Mods `0.5` (`api = "0.5"`) extends `render-fx` RTT cameras and
scene bindings so mods can drive high-magnification optics, attach cameras to
live model nodes, and project RTT feeds directly onto existing game mesh
surfaces (`NifMaterial`, `StandardMaterial`, `CodemodPbrMaterial`) or weapon
`LensMount` / `ScopeLens` mounts without spawning proxy `.glb` meshes.

## 1. Camera Limits & Adaptive Frame/Pixel Budget

| Parameter | API `0.3`–`0.4` | API `0.5` | Notes |
| --- | --- | --- | --- |
| `fov-deg` | `15.0..=120.0` | `1.0..=120.0` | Supports high-magnification optics (`> 1x` to `~12x+`) |
| `width` / `height` | `64..=512` px | `64..=2048` px | Same `64` px floor; `2048` px max axis on `0.5` |
| `update-hz` | `1.0..=60.0` Hz | `1.0..=60.0` Hz | Unchanged |
| Camera quotas | `4`/mod, `6` global | `4`/mod, `6` global | Original quotas preserved |

- **Legacy fast path (`<= 1_572_864` px total enabled demand):** Up to `6`
  `512x512` cameras run at their exact requested `update-hz` with zero deferral
  or cadence scaling, even under frame-time pressure.
- **Adaptive per-frame pixel budget (`1_572_864..=4_194_304` px/frame):**
  - At healthy frame times (`<= 20 ms` smoothed `Time<Real>` delta), the
    renderer admits up to `4_194_304` px/frame (`2048 * 2048`).
  - Under frame-time pressure (`20 ms..=33.3 ms`), the per-frame budget scales
    linearly down to the `1_572_864` px (`6 * 512 * 512`) floor.
  - When a single camera exceeds the active frame budget, its effective update
    period scales by `cam_pixels / budget`.
  - When multiple due cameras exceed the frame budget, at least one due camera
    still renders per frame (never starving a `2048x2048` target) and remaining
    due cameras are scheduled in deterministic starvation-free order:
    unrendered first -> active `Optic` cameras -> highest overdue ratio ->
    `(OwnerScope, HandleToken)`.
- **Thermal / NVG (`vision.rs`):** Thermal heat-mask generation accepts `0.5`
  RTT targets up to `2048` px max axis.

## 2. Scene Bindings (`fnv_codemod::phase5::Scene`)

`Phase3cBridge::scene()` exposes live, ownership-validated bindings sorted
deterministically by `(priority, owner, ...)` with **highest last**.
The renderer reconstructs `Entity` handles safely via `Entity::try_from_bits`
and checks liveness before touching transforms or materials.

### 2.1 `BindingKind::Camera` (Model-Bound Camera)

- Tracks the live `GlobalTransform` of `binding.node` (post-`TransformSystems::Propagate`
  in `PostUpdate`, before `CameraUpdateSystems`, for zero 1-frame lag).
- Uses the node's orthonormalized Bevy camera basis (`-Z` forward, `+Y` up,
  `+X` right) so `LensMount` and glTF camera anchors align directly, rejecting
  non-finite or zero-scale/degenerate matrices safely.
- Applies `binding.offset` (`[x, y, z]` in game-local coordinates: `+x` right,
  `+y` forward, `+z` up) rotated into the node's world orientation, without
  inheriting parent scale distortion.
- Restores the camera's last explicit `create-render-camera` /
  `update-render-camera` transform if the bound node is despawned or unbound.

### 2.2 `BindingKind::Surface` (Arbitrary Game Mesh Surfaces)

- Targets `binding.node` and its mesh descendants across `NifMaterial`
  (preserving `BlendShape`, `MaterialOverride`, `HoledCopy`, and
  `ProjectedCopy` layering), `StandardMaterial`, and `CodemodPbrMaterial`.
- **Never mutates shared assets:** Snapshots the resolved original material
  handle and swaps in a private cloned asset (`unlit = true`, `fog_enabled = false`,
  parallax/emissive maps cleared for clean screen projection).
- **Deterministic last wins:** Iterates sorted bindings in order; when multiple
  cameras target the same mesh entity, the highest-priority (last) valid
  binding drives the cloned display texture without losing the original
  material snapshot.
- **Clean restoration:** Restores the original material handle (and clears
  private clones from `Assets<...>`) on unbind, camera destruction, owner
  retire, or entity despawn.

### 2.3 `BindingKind::Optic` (Direct `ScopeLens` / `LensMount` Binding)

- **No proxy `.glb` required:** Binds an RTT camera directly to either:
  1. A weapon's `LensMount` eyepiece entity (spawning a `Circle` disc with
     `first_person = true`, `ARMS_LAYER`, `NotShadowCaster`),
  2. A real `ScopeLens` mesh surface (`MeshMaterial3d<NifMaterial>` /
     `StandardMaterial` / `CodemodPbrMaterial`, bound with `first_person = true`
     and `ARMS_LAYER`), or
  3. A weapon root (`node == model`) carrying a child `LensMount`.
- **Gating (`has_scope && aiming && visible`):**
  - Mounts/activates the optic feed only when the player has a scoped weapon,
    is aiming (or lowering from sights), and the first-person target is visible
    (never in third person or hidden rigs).
  - While gated off (e.g. hipfire), the optic disc/surface is unmounted and any
    RTT camera not shared with an active HUD or world `Surface` binding is
    gated `is_active = false`, spending zero GPU pixels. Un-gating triggers an
    immediate same-frame render.
  - Yields cleanly if NVForever's built-in 3D scope setting (`Scope::lens_3d`)
    is active.
- **Coordinated suppression & vanilla fallback:** Coordinates with
  `player_body`, `scope_view`, and `publish_player_view`. While a valid `Optic`
  mount and enabled camera exist, vanilla 2D scope overlay suppression keeps
  the first-person weapon visible and aligns the eyepiece. If the mount, node,
  or camera is lost, suppression releases immediately and the engine falls back
  to the vanilla 2D scope overlay.
- **Live status feedback:** Calls `Scene::set_status(&owner, camera, kind, active)`
  on status transitions for `Camera`, `Surface`, and `Optic` bindings.
