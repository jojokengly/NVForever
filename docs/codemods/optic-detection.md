# Code Mods 0.5 — Model-Space Optic Discovery & Custom `"optic"` Mounts

The engine resolves the eyepiece in weapon model space. Known stock and DLC models use calibrated local coordinates. For unfamiliar meshes it tries geometry detection. If the shape is ambiguous or unsupported, the mod leaves the normal sights in place. A mod author can supply an explicit `"optic"` socket using the F8 inspector [design].

When no `0.5` scene request is active (`Phase3cBridge::scene().active() == false`), the engine uses only `scope_lens::eyepiece(path)` so unmodded vanilla gameplay and API `0.4.1` mods behave identically to before [design].

## 1. Coordinate Frame

All eyepiece coordinates (`Eyepiece`, `CALIBRATED_OPTICS`, dynamic discovery, and `fnv_codemod::phase5::Attachment`) live in the **first-person weapon model frame** (the NIF root's own transform excluded, matching `PreparedShape::transform`):

- **Standard rifles & pistols:** `+X` points forward down the barrel, `+Y` points up, `+Z` points to the side.
- **`LensMount` orientation:** A Bevy `Circle` mesh lies in its local `XY` plane with `+Z` facing the viewer. `Eyepiece::mount_rotation` constructs an orthonormal basis where local `+Z` aligns with `-forward` (facing the eye), local `+Y` aligns with `up`, and local `+X` aligns with `forward × up` [design].
- **Eye relief:** `scope_lens::eye_point` places the aligned camera `EYE_RELIEF` (`14.0` model units) behind `centre` along `-forward`, and `player_body::Rig::sight_point` aligns `e.forward` along the view. During Code Mods 0.5 optic ADS, the first-person rig temporarily takes priority over a full-body mod. The arms and weapon move forward in the aiming animation and settle with a radius-dependent eye relief of 6.25 to 14 model units. Lowering the weapon restores the body mod [design].

## 2. Resolution Precedence & Gating (`0.5` Active)

When `scene.active()` is `true`, `scope_lens::resolve_eyepiece` resolves an `Eyepiece` in this order:

1. **Custom model-local `"optic"` definition** (`scene.definition(path, "optic")`):
   Reads `Attachment { pos, radius, forward, up }` in model units, rejects non-finite vectors or non-positive radii, normalizes/orthogonalizes `forward` and `up`, and mounts the disc directly at `pos` with `radius` [design].
2. **Vanilla / `0.4.1` table** (`scope_lens::eyepiece(path)`):
   Preserves the 16 built-in `--scope-3d` models (`custom_only: false`) plus `antimaterialrifle.nif`, `gaussrifle.nif`, and `1stpersongaussrifleunique.nif` (`custom_only: true`).
3. **`0.5` calibrated stock & DLC poses** (`CALIBRATED_OPTICS`, `custom_only: true`):
   Covers merged-shape and DLC variant scoped weapons measured directly from game archives (`fnvtool nif decode`, `2026-12-17`):
   - **Stock:** Marksman Carbine & All-American (`marksman.nif`, `marksmanaa.nif`, `marksmanext.nif`), Hunting Revolver (`huntingrevolver.nif`), .44 Magnum Scoped & Heavy Frame (`44magnumrevolver.nif`, `44magnumrevolverheavyframe.nif`), La Longue Carabine (`cowboyrepeaterunique.nif`, left side-mounted scope), Sniper Rifle Carbon Fiber (`sniperriflecarbonfiber*.nif`), Laser Rifle Shifter Optics (`laserriflescopeshifteroptics*.nif`).
   - **Dead Money:** Holorifle (`nvdlc01weapholorifle.nif`, `HuntingShotgun:3` dome inside `HuntingShotgun:0` hood).
   - **Lonesome Road:** Red Glare (`nvdlc04redglare.nif`, `RG_eyeglass` under `##RGScope`, oriented with `forward = [0, -1, 0]`, `up = [1, 0, 0]` to match the `2hl` NIF axes).
   - **Gun Runners' Arsenal:** Bozar (`nvdlc05bozarmachinegun.nif`), Hunting Revolver Custom (`nvdlc05weapnvhuntingrevolvercustommod*.nif`), Anti-Materiel Rifle Custom (`nvdlc051stpersonweapantimaterialriflemod_*.nif`), Plasma Defender Scope (`plasmadefender3/13/23/123.nif`).
4. **Cached dynamic geometry discovery** (`geometry::discover_optic_from_data`):
   For unknown/modded NIFs not covered above, decodes the NIF once from the VFS and caches the result (bounded at `128` entries) so frames never re-parse NIF geometry [design].

## 3. Dynamic Geometry Discovery & False-Positive Rejection

`scope_lens::geometry::discover_optic_in_shapes` runs a two-tier geometric detector:

- **Tier 1 — Named lens shapes:** Matches explicit lens/eyepiece shape names (`##ScopeLens`, `Lens`, `Lens2`, `RG_eyeglass`, `Eyepiece`, `Ocular`, `OpticLens`), isolates the rearmost vertex cluster along `+X`, fits a 2D circle in `(y, z)` (`fit_circle_yz`), and backs off behind a convex dome tip if present. Muzzle-mounted sensor shapes (`##K9000Lens` at `x > 20`) and non-weapon props are excluded [design].
- **Tier 2 — Named scopes & merged-mesh circular fitting:**
  - Skips helper/animated parts (`##*` unless named for a scope/lens, triggers, hammers, cylinders, shells, clips, barrels, suppressors, flashlights, doors, rails).
  - Slices vertices above the barrel line (`y >= barrel_y - 0.5`) into `0.04`-unit `X` slabs, separates spatial `(y, z)` clusters (`yz_clusters`, preventing adjacent receiver rails from polluting the circle fit), and fits algebraic Kåsa circles (`fit_circle_yz`).
  - Requires `radius` in `0.55..=2.1`, relative radial RMSE `<= 0.08`, at least `7/8` angular octants populated, max angular gap `<= 75°`, and `center_y >= barrel_y + 1.4`.
  - Groups rings into coaxial tubes (`Δyz <= 0.30`), requiring axial span `>= 1.8` units, at least `2` rings, average confidence `>= 0.55`, and rear eyepiece `x <= 12.0` [design].
- **False-positive controls:** Rejects unscoped rifles (tiny peep sights, barrels, bolts), unscoped revolvers (cylinders/shells below barrel height), non-`+X` non-barrel items (`camera.nif`), `binoculars.nif` (no `ProjectileNode`), and `nvdlc03cyberdoggun.nif` (`##K9000Lens` at the muzzle).

## 4. Hot-Enable, Revision Reload & Retirement

`scope_lens::ScopeSyncState` on `PlayerBody` records `(holder, mount_entity, path, (active, revision))` for the held first-person weapon (`player_body::ensure_body`):

- **Zero per-frame work:** When `(active, revision)` and `holder` are unchanged (or `active == false` remains `false`), `needs_sync` returns `false` and `ensure_body` takes its normal fast early return.
- **Hot enable / revision bump:** Even when the player already holds a weapon, flipping `active` to `true` or incrementing `scene.revision()` despawns any prior `LensMount`, resolves the new `Eyepiece`, updates `rig.scope_eye`, and spawns the new `LensMount` under `holder`.
- **Retire:** When `active` returns to `false`, any `0.5`-only `LensMount` is despawned and `rig.scope_eye` reverts to `scope_lens::eyepiece(path)` (`None` for non-table guns, or the vanilla/`0.4.1` mount if present).

## 5. Model queries

The engine caches the CPU-readable triangles of watched meshes and updates their
transforms as the model moves. The inspector and `scene.raycast` share the same
nearest-hit query. A snapshot includes at most 32,768 triangles per model and
65,536 across models. Meshes above the remaining limit, non-triangle primitives
and GPU-only buffers have no ray data. The query follows rigid node animations.
It does not reconstruct per-vertex skinning or shader deformation.
