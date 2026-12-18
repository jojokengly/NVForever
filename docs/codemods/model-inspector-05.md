# F8 Model Inspector & Point Editor (Code Mods 0.5)

The **Model Inspector** tab in the `F8` Code Mod DevTools (`engine/nvforever/src/codemod_devtools/model_inspector.rs`) provides live runtime inspection of NIF scene graphs, raycast point picking, NIF-local attachment editing, clipboard export/import, and Forge Studio integration.

## Lifecycle & Bridge Contract

- **Bridge:** `nvf_play::codemod_p3c::Phase3cBridge::scene(&self) -> &fnv_codemod::phase5::Scene`.
- **Activation guard:** `scene.set_inspecting(true)` is called **only** while the `F8` overlay is open and `Model Inspector` is the active tab. Switching tabs or closing `F8`/`Esc` immediately calls `scene.set_inspecting(false)`, which clears live developer preview overrides.
- **Reference selection:** Defaults to `0x14` (held item / player weapon) and supports any hexadecimal/decimal reference via `scene.inspect_reference(r)` and `scene.model(r)`, plus quick selection from watched refs (`scene.requests()`).

## Coordinate Frames

- **Scene snapshots (`Model::nodes`, `Node::world`, `Model::triangles`, `Model::raycast`):** World game coordinates (`+Z` up).
- **Attachment definitions (`Attachment { pos, forward, up, radius }`, `scene.define`):** Native NIF model-local coordinates.
- **World → Model-Local conversion:** Surface hits from `Model::raycast` and world node poses are converted into the native NIF local frame using `Scene::model_point(ref_id, world_pos)` and `Scene::model_direction(ref_id, world_dir)`.

## Point Editor & Gizmos

- **Tap / Cursor Ray Pick:** Clicking or tapping in the viewport (outside egui windows) casts a ray from `PlayerCamera` (`viewport_to_world` converted to game space via `nvf_play::space::to_game`), runs `Model::raycast(origin, dir, max)`, selects the hit node, converts hit position/normal to NIF local coordinates, and optionally snaps `pos` and aligns `up` to the hit surface normal.
- **Live Overrides (`Scene::preview`):** Numeric drags, axis nudges (`0.01`–`5.0`), orthonormalization, and local yaw/pitch/roll rotations update `scene.preview(&model.asset, &socket_name, Some(attachment))` immediately while **Live Preview** is checked. **Clear Preview** sends `None` to remove the override.
- **3D Wireframe Gizmos:** Renders the selected node's world origin/axes/bounds, the latest raycast hit point and normal, and the attachment preview sphere + local `(forward, up, right)` axes mapped back to world space.

## Clipboard Export & Import

- **Luau export:**
  ```lua
  scene.define("relative/path.nif",{name="optic",pos={x=0.0000,y=0.0000,z=0.0000},forward={x=0.0000,y=1.0000,z=0.0000},up={x=0.0000,y=0.0000,z=1.0000},radius=1.0000})
  ```
- **JSON export (`snake_case`, matching `schemas/codemod/wit-v05/world.wit`):**
  ```json
  {
    "asset": "relative/path.nif",
    "name": "optic",
    "pos": { "x": 0.0, "y": 0.0, "z": 0.0 },
    "forward": { "x": 0.0, "y": 1.0, "z": 0.0 },
    "up": { "x": 0.0, "y": 0.0, "z": 1.0 },
    "radius": 1.0
  }
  ```
- **Import:** Both Model Inspector (**Import Clipboard**) and Forge Studio (**F8 → Edit Mode → Project → Model Sockets (0.5)**) accept Luau `scene.define(...)` snippets (single or multiple, with comments), flat JSON, WIT-shaped `{ "asset": ..., "socket": ... }` JSON, or arrays.

## Forge Studio Integration & API 0.5 Grants

- **Luau `scene` module (`api = "0.5"`):** `scene.model(ref)`, `scene.nodes(model.id, 0, 64)`, `scene.node(id, nodeid)`, `scene.find(id, name)`, `scene.define(asset, socket)`, `scene.undefine(asset, name)`, `scene.raycast(model.id, origin, dir, max)`, `scene.unwatch(ref)`. All IDs are strings and fields are `snake_case` matching `schemas/codemod/wit-v05/world.wit`.
- **Permissions:** Requires `api = "0.5"` and `"game.read"`; `scene.define` / `scene.undefine` also require `"anim.play"`.
- **Example workspace:** `examples/codemods/forge-studio` keeps its existing `studio-block` workflow intact and now enables `api = "0.5"` + `"anim.play"` so imported model sockets can be applied live and bundled into `forge-layout.luau` via **Validate** / **Build ZIP**.
