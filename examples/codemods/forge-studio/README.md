# Forge Studio

This is an opt-in Luau workspace for the live Code Mod editor. Use a disposable single-player save. Editing an existing game reference can change that save. The example registers a procedural block and requests the grants needed for the editing tools. Remove unused permissions from the final package after testing it.

Run from the checkout root with a build containing Forge Studio.

```sh
nvforever --play --codemod-dev --codemod examples/codemods/forge-studio
```

Open **F8 → Edit Mode → Live world editor**. Under **Place**, choose `forge-studio` as the author. Search Code Mods for **Studio block** or put your own meshes under `assets/` and rescan **Model files**. Game meshes are referenced by their mounted paths. Do not copy game assets into a package.

## Arrange a scene

- Fly with WASD and Q/E. Right-drag to look. Left-drag an object to carry it and use the wheel for reach. Grab a colored handle to move along one axis. **Precision and snapping** offers locks, grid spacing, angle increments, a ground guide and a drop action.
- Shift-click additional references. Group them with Ctrl+G. Edits use the current selection as the pivot. Ctrl+C copies the selection, Ctrl+V places it ahead and Ctrl+D offsets a duplicate. Named prefabs are stored in the project.
- Ctrl+Z and Ctrl+Y undo and redo placement and transform edits in the current area. Delete removes editor-created objects. Existing game references keep their identity and can be returned to the pose they had when selected. Changing area resets the live history.
- **Inspector** shows controls for the selected type. Session-only effects such as vehicle tuning, lights and material tint are for testing. Inventory, equipment, aggression and patrol changes support replay for stable placed references.
- **Build** repeats a selected module as a wall, floor or ceiling. Duplicate a room shell and its settings, mark and link a one-way entrance, sculpt a runtime terrain patch or bake a walkable region and preview a path. Create a reverse portal for the return trip. These operations do not rewrite plugin terrain or navmesh files.
- **Weather** edits named Surface Weather zones and masks, wind, snow, dust, pooling, lighting and fog. Solar hour adjusts the direction of sunlight. Flooding is visual. Motion guides show initial positions.
- **Model Sockets (0.5)**: Use **F8 → Model Inspector** to inspect a weapon (`0x14`) or reference, tap/click the mesh to ray-pick a surface point, tune NIF-local `pos`, `forward`, `up`, and `radius` with live overrides, and either click **Send to Forge Studio** or paste the copied Luau `scene.define(...)` / JSON snippet under **Edit Mode → Project → Model Sockets (0.5)**. Imported sockets can be applied live to `forge-studio` and exported into `forge-layout.luau` during **Build ZIP**.

## Save, play and export

**Project → Save** or Ctrl+S writes a named project in the engine home's `Forge/Projects` folder. Recovery uses a separate autosave. Open an existing project by name, restore its room definitions, enter the intended area and apply that area. Live objects from unrelated sessions are not automatically removed. Keep the same load order for game FormIDs.

**Playtest** returns control to the player. Use F8 to resume editing. The simulation keeps running during edits. AI, scripts and gravity can change poses.

**Validate** checks package files, required assets, recognized dependencies and permissions without running the author's code. **Build ZIP** writes a separate staged package and a ZIP under `Forge/Exports`. Keep the staged package separate from the original because both have the same mod ID. The generated script runs after the author's scripts. It preserves initialization and event handlers and processes layout jobs over successive ticks. Use the same engine revision and mod definitions to play the export.

Use a single author per export. Test the staged package in a fresh session before distribution. Static checks cannot prove arbitrary Luau or dynamic imports correct.
