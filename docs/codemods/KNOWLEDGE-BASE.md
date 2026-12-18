# NVForever Code Mods — Central Knowledge Base

> The definitive authoring reference for **human mod authors** and **AI coding agents**.
> Every API version, capability token, Luau global, Rust SDK module, Forge Studio workflow, and example mod in NVForever is indexed here.

- **AI Agent Quick Index:** [`docs/codemods/llms.txt`](llms.txt)
- **Authoring MCP Server:** [`tools/codemods/mcp_server.py`](../../tools/codemods/mcp_server.py) ([setup & tools guide](../../tools/codemods/README.md))
- **Luau LSP Type Declarations:** [`crates/fnv-codemod/assets/nvforever.d.luau`](../../crates/fnv-codemod/assets/nvforever.d.luau)
- **Canonical WIT Contracts:** [`wit`](../../schemas/codemod/wit/world.wit) (`0.1`) · [`wit-v02`](../../schemas/codemod/wit-v02/world.wit) (`0.2`) · [`wit-v03`](../../schemas/codemod/wit-v03/world.wit) (`0.3`) · [`wit-v031`](../../schemas/codemod/wit-v031/world.wit) (`0.3.1`) · [`wit-v04`](../../schemas/codemod/wit-v04/world.wit) (`0.4`) · [`wit-v05`](../../schemas/codemod/wit-v05/world.wit) (`0.5`)

---

## 1. Architecture & Choosing Your Stack

NVForever Code Mods run inside a clean-room, deterministic **Wasmtime** WebAssembly Component Model sandbox (`0.1`–`0.5`) with zero native DLL injection and zero redistribution of vanilla game files. You can author mods using three complementary stacks:

| Stack | Runtime (`codemod.toml`) | Best For | Hot-Reload / Tooling | Limitations |
| --- | --- | --- | --- | --- |
| **Luau Script Host** | `runtime = "luau"` (or `"script-host"`) | Gameplay mechanics, quests, UI menus, vehicles, RTT/thermal scopes, surface weather, radio, destructibles, cutscenes, AI | Plain text editor + `--codemod-dev` `<100 ms` hot-reload, `F8` DevTools REPL, `Refresh code mods` | Cannot use `0.4` Wasm-only **motion tier** (`anim.pose`, `anim.movement`, `physics.rig`, `debug.draw`, `anim.assets`) or `pad-input` |
| **Rust Wasm SDK** | `runtime = "wasm"` (`component = "mod.wasm"`) | Full `0.4` character motion tier, `pad-input`, high-throughput bone/pose math, compile-time type safety | `cargo` (`wasm32-wasip2`), `fnvtool codemod new/build/watch/check/package`, `nvforever-codemod` crate | Requires Rust toolchain; component rebuilds needed between iterations |
| **Forge Studio** | Visual editor over an active `luau` owner | Scene layout, multi-object placement/grouping, zero-ESP rooms, portals, arrays, terrain patches, runtime navmesh, regional surface weather | `F8 -> Edit Mode -> Live world editor`, `Save/Open`, `Playtest`, `Validate`, `Build ZIP` (`Forge/Exports`) | Requires an active Luau owner package (e.g. `forge-studio` or `live-layout`); edits live world state |

> **Note:** JavaScript (`runtime = "js"`) is **not** supported; the script host is strictly Luau (`mlua`).

### API Version Matrix (`0.1` through `0.5`)

| Manifest `api` | Stability | WIT Package | Cumulative Capabilities | Key Additions |
| --- | --- | --- | --- | --- |
| `"0.1"` | **Frozen** | `nvforever:api@0.1.0` | 11 | Forms, refs, actors, inventory, quests, globals, script functions, hooks, save storage, config, basic UI, visual-tier bone/NIF/world queries |
| `"0.2"` | Unstable | `nvforever:api@0.2.0` | 23 (+12) | Scoped cleanup (`mod_scope`), weather/sky, 3D VFX & `.glb` meshes, 3D audio & music layers, movement/physics, input/camera, animations, spatial queries, HUD overlay, combat pipeline, zero-ESP content/quests/economy/status effects, AI patrols, dialogue, vehicles |
| `"0.3"` | Unstable | `nvforever:api@0.3.0` | 32 (+9) | Co-op sync (`coop-net`), zero-ESP world builder (`world-builder`), RTT cameras & PBR materials (`render-fx`), mod-to-mod RPC & pub-sub (`mod-interop`), skinned glTF rigs/IK/active ragdolls (`anim-ik`), retained interactive UI & 3D previews (`ui-menus`), off-screen A-Life & reverb zones (`world-sim`), `pad-input`, `player-facing`, `visual-share`, semver `[dependencies]`, `F8` DevTools |
| `"0.3.1"` | Unstable | `nvforever:api@0.3.1` *(over `0.3.0`)* | 35 (+3) | Consent-gated fullscreen post-process WGSL (`render.shader`), async asset preloading & budgets (`assets.preload`), live audio acoustics/hooks (`audio.control`), Pip-Boy RTT & input capture, thermal heat mask & pre-tonemap exposure (`set_camera_vision`), `player_view`, viewmodel offsets, `hud_overlay` image/line/circle, `raycast_batch`, rig motion/morphs/lip-sync voice, interactables, open-air cells, Luau `surface_weather` |
| `"0.4"` / `"0.4.1"` | Unstable | `nvforever:api@0.4.0` | 48 (+13) | **Wasm-only motion tier** (`anim.pose`, `anim.movement`, `physics.rig`, `debug.draw`, `anim.assets`, `box-queries`, `greybox`, `first-person`) + **Wasm & Luau gameplay/world** (`audio.radio`, `combat.vats`, `camera.cinematic`, `world.destruct`, `vfx.procedural`, `net.localhost`, `net.http`, `dialogue.scene`, streaming `world-builder-v04`, `vfx-render-v04`, `anim-ik-v04`). Manifest `"0.4.1"` is accepted as an alias for `"0.4"`; [Wave 1 presentation extensions](../design/code-mods-0.4.1.md) use `"0.3.1"`. |
| `"0.5"` | Unstable | `nvforever:api@0.5.0` *(adds `scene` over `0.4.0`)* | 48 (+0) | Live model/node/raycast inspection and model-bound `camera` / `surface` / `optic` / `prop` bindings (`scene` / `nvf.scene` / `v05::scene`), expanded `1..=120°` FOV and `<= 2048` px RTT cameras with adaptive frame pixel budgeting, model-space optic discovery, and bounded cooperative `jobs` (`jobs` / `nvf.jobs` / `nvforever_codemod::jobs`). Uses existing tokens (`game.read`, `render.rtt`, `vfx.draw`, `anim.play`, `events`). |

### Manifest (`codemod.toml`), Permissions & Clean-Room Rules

```toml
id = "my-cool-mod"                # ^[a-z0-9-]{3,40}$, unique folder & ID
name = "My Cool Mod"
version = "0.1.0"                 # SemVer
api = "0.3.1"                     # "0.1" | "0.2" | "0.3" | "0.3.1" | "0.4" | "0.4.1"
runtime = "luau"                  # "wasm" | "luau" | "script-host"
scripts = ["main.luau"]           # 1..=32 .luau/.lua files (or component = "mod.wasm" for wasm)
authors = ["Author Name"]
license = "MIT OR Apache-2.0"
description = "Concise mod description."
function-prefix = "MyCool_"       # ^[A-Za-z_][A-Za-z0-9_]*$
permissions = ["events", "ui.menus"]
script-permissions = ["events", "ui.menus"] # Luau: must be a subset of permissions

[dependencies]                    # Optional (API 0.3+)
core-lib = "^1.0"
optional-fx = { version = ">=0.2, <1.0", optional = true }

[load]                            # Optional ordering & plugin hints
after = ["other-mod"]
plugins = ["FalloutNV.esm"]

[limits]                          # Optional resource hints
memory-mb = 32                    # Clamped to 1..=256 MiB
motion-workers = 1                # API 0.4 motion instances (1..=4)

[network]                         # Required for API 0.4 external-bridge (off by default)
allow_hosts = ["127.0.0.1:8080"]  # Exact host:port entries, no wildcards/credentials/schemes
```

- **Install locations:**
  - `<NVForever-home>/codemods/<id>/` (e.g., `Documents\My Games\NVForever\codemods\<id>\` on Windows, `~/.local/share/nvforever/mods` / `~/.local/share/nvforever/codemods` on Linux, or `$NVFOREVER_HOME`). Home copy takes precedence over MO2.
  - `Data/NVForever/CodeMods/<id>/` for Mod Organizer 2 virtual filesystem packages.
- **New mods start disabled:** Players enable mods and approve capability prompts in **Settings -> Code Mods** (stored in `codemods.ini` under `[CodeMods]`, `[CodeModPermissions]`, and `[CodeModNetworkApproved]`). In-game toggles apply live without a save reload.
- **Launcher availability:** The launcher's **Code Mods** page is visible to all users without environment flags, includes **Developer mode** / **Developer options…** (`Refresh_Key`, `File_Reload`), and registers the **`nvforever://`** URI protocol handler (`nvforever://add-source?github=OWNER/REPO`).
- **Mandatory Clean-Room Guard:** Never ship `.esm`, `.esp`, `.esl`, `.bsa`, `.nif`, `.kf`, `.dds`, `.egm`, `.egt`, `.tri`, `.lip`, `.ogg`, `.wav`, `.mp3`, `.fos`, `.spt`, `.bik`, `.fnt`, `.sdp`, `.nam`, `.exe`, `.dll`, or `.bundle` files from the original game. `fnvtool codemod package` and `fnvtool codemod check --game-files` compare every file by size and SHA-256 against the official game and DLC archives. Use original code and original `.glb`/`.gltf`, `.png`, `.wav`/`.ogg`, and `.lip.json` assets under `assets/`.

### Execution Tiers & Budgets

| Tier | Metering / Budget | Limits & Guarantees |
| --- | --- | --- |
| **Gameplay tier** | **Wasmtime fuel** (deterministic, machine-independent) | `200 M` fuel for `init`; `10 M` fuel/call; `20 M` fuel/frame/mod; `32–256 MiB` linear memory across stores; `1 MB` save storage (`4,096` keys, `4,096` B/key); call depth `8`. Traps retire the mod for the session cleanly without crashing the game. |
| **Visual tier** | **Cooperative epoch interruption** | `1 ms` target/mod (`8 ms` hard stop), `2 ms` total frame budget (`[CodeMods] VisualBudgetMs`); `16,384` canonical lift fuel; max `16` log writes / `8 KiB` per tick. Read-only access to simulation; no gameplay writes. |
| **Audio hook tier (`0.3.1`)** | **Cooperative epoch interruption** | `2 ms` per-mod epoch budget in `AudioDecideSet` for `on_sounds_start` / `on_audio_tick` / `on_sounds_stop`. |
| **Motion tier (`0.4` Wasm)** | **Frame time budget** | `4 ms` frame budget across motion mods (`2–8 ms` configurable); `1 s` first-call budget for loading clip banks; `25 ms` hard limit; up to `512 MiB` host clip cache (`64 MiB`/file); `1–4` parallel worker instances; `4 MiB` canonical lift. |
| **Assets & WGSL (`0.3.1+`)** | **Count & IR bounds** | `.glb`/`.gltf` `<= 16 MiB`, `<= 256` nodes (depth `32`), `<= 200k` verts, `<= 32` PNG/RGBA8 KTX2/DDS textures (`<= 2048x2048` px). `render.shader` WGSL: `<= 4` active shaders globally, Naga IR limits `64` loop trips / `64` tex ops / `1024` statements / `2048` expressions. |

---

## 2. Complete Subsystem & Feature Reference

### 2.1 World, Runtime Cells, Spawning, Interactables & Zero-ESP References

- **What it is for:** Creating entire quests, items, NPCs, cells, portals, destructible props, and co-op replicated worlds at runtime with zero `.esp`/`.esm` files, while also reading/modifying vanilla forms and references.
- **When to use it:** Whenever you want new gameplay objects, custom interiors/open-air spaces, streaming worldspaces, runtime navmeshes, `[E]` interactables, or co-op synced state without authoring a plugin.
- **Core APIs (Luau / Rust SDK):**
  - `forms` (`game.read`): `forms.resolve(plugin, local_id)`, `forms.by_editor_id(name)`, `forms.value(id)`
  - `globals`, `quests`, `script` (`game.read` / `game.write` / `script.functions`): `globals.get/set`, `quests.stage/is_stage_done/is_running/variable/set_stage/set_variable/start/stop`, `script.register_function`, `script.call`
  - `refs` (Rust Wasm only; Luau uses `content.spawn_world_ref`): `move_to`, `set_position`, `enable`, `disable`, `place_at`
  - `content` (`content.define`, `0.2+`): `define_weapon`, `define_ammo`, `define_armor`, `define_consumable`, `define_misc`, `define_perk`, `define_faction`, `define_npc`, `define_world_object`, `resolve_runtime_form`, `spawn_world_ref`, `inject_leveled_item`, `inject_leveled_actor`, `patch_form_layer`, `clear_form_layer`
  - `quests_world` (`content.define`, `0.2+`): `register_quest`, `set_quest_stage`, `set_quest_objective`, `register_map_marker`
  - `rpg_economy` (`content.define`, `0.2+`): `define_recipe`, `register_vendor`, `open_barter`, `define_note`, `open_terminal`, `close_terminal`
  - `status_effects` (`content.define`, `0.2+`): `define_effect`, `apply_effect`, `clear_effect`
  - `world_builder` (`world.build`, `0.3+`): `define_interior_cell` (`<= 16`/mod), `register_door_portal` (`<= 64`/mod), `teleport_to_interior`, `exit_interior`, `bake_navmesh_region` (`<= 16`/mod, `<= 4096` tris), `clear_navmesh_region`, `set_terrain_sculpt_layer` / `clear_terrain_sculpt_layer` (`<= 32` layers)
  - `world_builder` `0.3.1` extensions (`world.build`): `register_interactable` (`<= 128`/mod; use `world = 0, interior = 0, key = "@cell/<cell_key>/<prompt>"` for zero-ESP interiors), `unregister_interactable`, `set_cell_environment` (`"interior" | "exterior" | "sheltered-exterior"`), `request_travel`, `travel_status`, `cancel_travel`, `release_travel`
  - `nvf.world_builder_v04` (`world.build`, `0.4`): `define_worldspace` (`<= 16`), `define_cell` (`<= 256`), `register_static_chunk` (`<= 512`), `register_heightfield` (`<= 128`, dim `<= 129`), `register_lighting_volume` (`<= 128`), `current_place()` (`PlaceKey` save persistence)
  - `nvf.world_destruct` (`world.destruct`, `0.4`): `register_destructible` (`<= 256`, `<= 8` fracture stages, Rapier debris `<= 24`/prop, `128` global, optional collision/navmesh breach), `fracture_prop`, `get_destructible_hp`, `unregister_destructible`
  - `coop_net` (`net.sync`, `0.3+`): `get_lobby_status`, `send_to_peer`, `send_to_host`, `broadcast`, `set_replicated_state` / `get_replicated_state` (`<= 256` entries), `register_replicated_entity` / `update_replicated_entity` (`<= 128`/mod)
- **Key Limits & Gotchas:**
  - **70 units/m scale:** `define_interior_cell` (`shell_asset`) and `register_door_portal` (`visual_asset`) use unit scale (`Transform::IDENTITY`) — export their `.glb`s already scaled to **70 game units per metre**!
  - **Fuel spreading:** Large multi-piece runtime builds (e.g., spawning dozens of kit pieces + baking navmesh) should yield across frames via a coroutine/tick callback to stay within the `20 M` per-frame fuel limit.
  - **Safe retire:** Unloading/reloading a mod while the player is inside one of its zero-ESP interior cells automatically returns the player safely outdoors.
- **Examples to Study:** [`bunker-rounds`](../../examples/codemods/bunker-rounds/README.md) · [`bounty-camp`](../../examples/codemods/bounty-camp/README.md) · [`live-layout`](../../examples/codemods/live-layout/codemod.toml)

### 2.2 Actors, AI, Combat, Aggression/Hostility, Modal Dialogue, Voice Lifecycle & Rhubarb Lip-Sync

- **What it is for:** Querying/modifying actors and inventories, directing NPCs and companions, intercepting combat damage/projectiles/VATS, running branching skill-check or modal wheel/list dialogue, and driving facial morphs & Rhubarb lip-sync on voices.
- **When to use it:** Custom companions, enemy wave AI, boss weak points in VATS, combat overhauls, custom interactive NPCs, or voiced scenes.
- **Core APIs:**
  - `actors` (`game.read` / `game.write`): `get_position`, `get_heading`, `get_equipped_weapon`, `get_av`, `get_base_av`, `is_dead`, `level`, `race`, `is_female`, `faction_rank`, `equipped`, `in_combat`, `combat_target`, `set_av`, `mod_av`, `damage_av`, `restore_av`, `equip`, `unequip`, `kill`, `start_combat`
  - `inventory` (`game.read` / `game.write`): `count`, `items`, `add`, `remove`
  - `ai_patrols` / `ai` (`ai.control`, `0.2+`): `order_follow`, `order_patrol`, `order_guard`, `order_move_to`, `order_sandbox`, `order_attack`, `clear_orders`, `set_companion`, `set_aggression`, `set_confidence`, `register_encounter_spawner`
  - `combat` (`combat.write`, `0.2+`): `subscribe_pre_damage`, `unsubscribe_pre_damage`, `on_pre_damage` (scale/delta/cancel/reflect), `spawn_projectile` (with gravity, homing, bounces)
  - `hooks` (`hooks`, `0.1+`): `"damage"`, `"hit-chance"`, `"barter-price"`, `"xp-reward"`, `"loot-roll"`, `"fall-damage"` (read-only; no mutations or RNG draws inside hooks)
  - `nvf.combat_vats` (`combat.vats`, `0.4`): `register_vats_part` (`<= 64`/mod on `actor_ref`, `vehicle`, or `rig`), `unregister_vats_part`, `get_vats_part_hp`; events `vats-part-hit`, `vats-part-destroyed`
  - `dialogue_audio` / `dialogue` (`dialogue.write`, `0.2+`): `register_dialogue_root` (skill/SPECIAL/caps checks), `open_dialogue`, `register_activator_prompt`, `say_line`
  - `nvf.dialogue_v04` (`dialogue.scene`, `0.4`): `open_dialogue_scene` (`<= 4`/mod), `set_dialogue_stage` (`<= 16` lines, `list` or `wheel` layout, `<= 12` choices, optional `0.3.1` voice & lip-sync), `close_dialogue_scene`
  - **Voice & Rhubarb Lip-Sync (`0.3.1+`):**
    - `audio.play_voice_with_lip(rig, spec)` (`anim.rig` + `audio.play`): plays a package `.wav`/`.ogg` on a skinned glTF rig with either a sibling `.lip.json` (`channels` map of Rhubarb shapes to morph target names) or an amplitude-only `jaw` morph target fallback (`fade_ms` `0..=5000`).
    - **Rhubarb Lip Sync JSON (`foo.lip.json` beside `foo.ogg`/`foo.wav`):** Supports [Rhubarb Lip Sync 1.13.0 JSON](https://github.com/DanielSWolf/rhubarb-lip-sync#json) (`mouthCues` array with `start`, `end`, `value`). Shapes `A`–`H` target `BMP`, `K`, `Eh`, `BigAah`, `Oh`, `OohQ`, `FV`, and `DST` respectively; `X` rests. `45 ms` crossfade, max `1 MiB` file, up to `8,192` valid cues in the first hour (min `0.25 s` duration); missing cues fall back to interpolated RMS envelope across `Aah`/`BigAah`/`Eh`/`OohQ`.
- **Key Limits & Gotchas:**
  - **Aggression layers (`ai.set_aggression`):** Pass the `ref_id` returned by `content.spawn_world_ref`. Aggression layers follow the alias to the live actor and clean up on retire, **but do not cancel already-forced combat or erase existing grudges**.
  - **Dialogue `goodbye = true`:** In `dialogue-audio`, `choice.goodbye = true` closes dialogue immediately and **skips `on_dialogue_choice`**. For any choice with side effects (accepting a quest, granting items), set `goodbye = false`, perform work in `on_dialogue_choice`, and return `{ close = true }`.
  - **Check host returns, not just `pcall`:** `pcall` catches Lua runtime throws, not `(nil, HostError)` returns! Always inspect `(ok, err)` tuples.
- **Examples to Study:** [`wasteland-companion`](../../examples/codemods/wasteland-companion/README.md) · [`bounty`](../../examples/codemods/bounty/README.md) · [`bunker-rounds`](../../examples/codemods/bunker-rounds/README.md)

### 2.3 Player Movement, Velocity (`#8642`), Box Queries, Greybox Solids, Physics, Vehicles & Motion/Animation/Bones/IK

- **What it is for:** Reading/setting actor velocities, applying physics layers/tethers/grabbing/radial impulses, sweeping capsules/boxes, building greybox obstacles, driving multi-wheel/hover/VTOL vehicles, posing glTF/NIF skeletons with IK/ragdolls, and full `0.4` motion-tier locomotion & animation replacement.
- **When to use it:** Grapple hooks, parkour/wall-running, custom dashes, drivable vehicles, animated robots/creatures, or full third-person/first-person animation overhauls.
- **Core APIs:**
  - `physics` (`physics.write`, `0.2+`):
    - **Velocity (`#8642`):** `get_velocity(r)`, `set_velocity(r, vel)`, `add_impulse(r, impulse)`
    - **Layered physics tuning:** `set_gravity_scale`, `set_air_control`, `set_speed_multiplier`, `set_friction_scale`, `set_air_drag`, `set_time_scale`
    - **Queries & tethers:** `sweep_capsule`, `find_ledge`, `ground_info`, `attach_tether` / `update_tether` / `detach_tether` (`"spring" | "pendulum"`), `apply_radial_impulse`, `set_ragdoll`, `grab_ref` / `update_grab` / `release_grab`
  - `player_facing` (`physics.write`, `0.3+`): `hold_facing(yaw_rad)` (holds player heading for one frame after look input so custom dashes/boards stay aligned without locking the player permanently), `release_facing()`, `put_weapon_away()`
  - `vehicles` (`vehicles.control`, `0.2+`): `define_vehicle` (`"wheeled" | "bike" | "hover-boat" | "vtol-aircraft"`), `spawn_vehicle`, `set_controls`, `apply_force`, `apply_torque`, `set_part_transform`, `mount_actor`, `dismount_actor`, `open_vehicle_trunk`, `get_vehicle_state`, `ai_drive_to`, `clear_ai_drive`, `attach_vehicle_joint` (`"hitch" | "tow-chain" | "winch"`), `detach_vehicle_joint`, `set_winch_length`
  - `anim` / `animations` (`anim.play`, `0.2+`): `play(r, asset_or_kf, ...)`, `stop`, `attach_prop_to_bone(r, bone, asset, transform, first_person?)` (`first_person = true` valid for player `0x14` only)
  - `anim_ik` (`anim.rig`, `0.3+`): `spawn_skinned_rig` (`<= 16`/mod, `<= 64` global), `set_rig_transform`, `play_rig_clip` (up to 4 blend layers), `stop_rig_clip`, `set_rig_joint_override`, `clear_rig_joint_override`, `destroy_skinned_rig`, `set_ik_target` (`"two-bone" | "fabrik"` on `actor` or `rig`), `clear_ik_target`, `clear_all_ik_targets`, `set_active_ragdoll` / `impulse_active_ragdoll` / `clear_active_ragdoll`
  - `anim_ik` `0.3.1` extensions (`anim.rig`): `move_rig_to(rig, dest, speed, ground)` / `motion_status` / `cancel_motion` (`128`-ticket cap), `set_rig_morph` / `clear_rig_morph` (`<= 64` targets/primitive)
  - `nvf.anim_ik_v04` (`anim.rig` / `combat.vats`, `0.4`): `move_rig_to_navmesh` (`max_replans <= 16`), `stop_rig_locomotion`, `attach_rig_proxy` (`<= 128`/mod, `<= 16`/rig; optional `vats_part = true`)
  - `visual-bones` (`visual.bones`, `0.1+`) & `visual_share` (`visual.bones`, `0.3+`): visual-tier bone overrides (`publish(bytes)` from gameplay up to `4096` B, `latest()` in visual tick)
  - **`0.4` Character Motion Tier (Wasm-only):**
    - `pose-control` (`anim.pose`), `movement-control` (`anim.movement`: `mod-displacement`, `claim-full-movement` with `pass-through` and `view` offset), `physical-rig` (`physics.rig`: powered motor targets on living actors/creatures), `motion-kernels` (`anim.pose`: host-side clip banks & motion-matching search), `anim-assets` (`anim.assets`), `anim-events` (`anim.pose`), `motion-debug` (`debug.draw`)
    - `box-queries` (`physics.write`, `0.4` Wasm): `sweep_box`, `overlap_box` (boxes up to `500` half-side, sweeps up to `100,000` units)
    - `greybox` (`world.build`, `0.4` Wasm): `add_solid(min, max, color)`, `remove_solid` (`<= 1024`/mod, side `<= 20,000`, session-only solid blocks)
    - `first-person` (`anim.pose`, `0.4` Wasm): `set_first_person_body(claim, on)`, `place_eye(actor, eye)`
- **Key Limits & Gotchas:**
  - `player_facing.hold_facing` expires every frame automatically — call it every frame you want to hold heading; if a mod stops or traps, the player never gets stuck.
  - On `0.4` motion tier, remember `init` runs in **both** the gameplay instance and the motion instance: check `motion_types::in_motion_tier()` in `init()` and make claims only from the gameplay instance!
- **Examples to Study:** [`grapple-swing`](../../examples/codemods/grapple-swing/README.md) · [`wasteland-buggy`](../../examples/codemods/wasteland-buggy/README.md) · [`automaton-rig-showcase`](../../examples/codemods/automaton-rig-showcase/codemod.toml) · [`cape`](../../examples/codemods/cape/README.md) · [`motion-lean`](../../examples/codemods/motion-lean/README.md) · [`motion-creatures`](../../examples/codemods/motion-creatures/README.md) · [`motion-freerun`](../../examples/codemods/motion-freerun/README.md)

### 2.4 Visuals, GLB/glTF/NIF Meshes, Procedural Textures/Meshes (`0.4`), Materials, Lights & Shaders

- **What it is for:** Spawning clean-room `.glb`/`.gltf` meshes (or mounted game `.nif` meshes via `content`), drawing beams/ropes/particles/decals/shadow-casting lights, overriding PBR materials, generating runtime RGBA8 textures and triangle meshes, preloading assets with budget tracking, and running custom fullscreen/camera WGSL post-shaders.
- **When to use it:** Custom 3D props, holographic/emissive/wetness/snow material effects, dynamic canvas UI/screens, instanced foliage/props, reflection probes, or custom post-processing passes.
- **Core APIs:**
  - `vfx` (`vfx.draw`, `0.2+` & `0.3.1` decal/light updates): `draw_beam`, `set_rope`, `spawn_dynamic_light` / `update_dynamic_light` / `update_light` (up to `2` shadow-casting lights per mod, `4` globally with `cast_shadows = true`), `spawn_particle_emitter`, `update_particle_emitter`, `burst_particles`, `spawn_decal`, `update_decal` (`0.3.1` relative scale without resetting lifetime), `set_post_process_layer` / `clear_post_process_layer`, `spawn_mesh_instance` / `update_mesh_instance`
  - `render_fx` (`render.material`, `0.3+`): `set_material_override_layer`, `clear_material_override_layer` (`<= 32`/mod; targets `"world-ref"`, `"mesh-handle"`, `"form"`, `"global-wetness"`; roughness, metallic, wetness, snow_amount, emissive, hologram_dissolve)
  - `render_fx` (`render.shader`, `0.3.1+`): `register_post_shader`, `update_post_shader_uniforms`, `remove_post_shader` (defines `mod_post(uv: vec2f, scene: vec4f, u: ModPostUniforms) -> vec4f`, `<= 32` params, `<= 4` shaders globally, requires separate player shader consent)
  - `assets` (`assets.preload`, `0.3.1+`): `preload`, `get_status`, `cancel`, `release`, `budget_snapshot` (supports `"static-gltf" | "skinned-gltf" | "pcm-voice" | "lip"`)
  - `nvf.procedural_gfx` (`vfx.procedural`, `0.4`): `create_dynamic_texture` (`<= 32`/mod, `1..=2048` px), `draw_canvas_ops` (`<= 512`/call, `<= 2048`/frame, `<= 16 MiB`/frame upload, `<= 4 MiB` raw blit), `bind_dynamic_texture` (to `prop`, `procedural_mesh`, or `hud`), `create_procedural_mesh` / `update_procedural_mesh` (`<= 64`/mod, `<= 65,536` verts, `<= 196,608` indices), `destroy_dynamic_texture`, `destroy_procedural_mesh`
  - `nvf.vfx_render_v04` (`0.4`): `spawn_static_batch` (`vfx.draw`, `<= 128` batches, `<= 2048` instances/batch), `register_reflection_probe` (`render.material`, `<= 64`/mod), `texture_capabilities()` (`assets.preload` / `vfx.draw` / `render.material`; uncompressed RGBA8 KTX2 and DDS supported; supercompressed BasisU rejected)
  - `nif-data` (`visual.nif-data`, `0.1+`) & `world-query` (`visual.world`, `0.1+`): visual-tier NIF extra data & static-world raycasts
- **Key Limits & Gotchas:**
  - **Blender `.glb` workflow:** Use `+Y Up`, `Apply Modifiers`, `Triangulate`, PNG textures (`<= 2048x2048`), **Draco compression OFF**, and **70 game units per metre** (or pass `scale = 70.0` in `spawn_mesh_instance` for metre-authored props). See [blender-glb-workflow.md](blender-glb-workflow.md).
  - **WGSL shader admission (`0.3.1`):** Loops must use literal bounds (e.g. `for (var i = 0u; i < 16u; i++)`). Both single-sample and MSAA variants are audited by Naga IR before registration.
- **Examples to Study:** [`depth-visor`](../../examples/codemods/depth-visor/codemod.toml) · [`dynamic-weather`](../../examples/codemods/dynamic-weather/README.md) · [`automaton-rig-showcase`](../../examples/codemods/automaton-rig-showcase/codemod.toml)

### 2.5 Presentation: Owned Camera Feeds / PiP RTT, First-Person Mounts, Routed Input, Thermal Heat Mask & Pre-Tonemap NVG

- **What it is for:** Secondary render-to-texture cameras bound to HUD windows, `.glb` props, the Pip-Boy wrist screen, or first-person weapon scopes (`viewmodel:ScopeLens`); per-camera thermal heat masks (`mod_heat(uv)`) and pre-tonemap exposure compensation (low-light NVG); viewmodel offset layers; routed controller/wheel/Pip-Boy input; and multi-track cutscenes.
- **When to use it:** Thermal/night-vision scopes, drone/security camera PiP feeds, Pip-Boy mini-apps/radar, ADS scope reticles & viewmodel stance offsets, controller trick detection, or scripted cinematics.
- **Core APIs:**
  - `render_fx` (`render.rtt`, `0.3+`): `create_render_camera` (`64..=512` px, `1..=60` Hz, FOV `15..=120`, `<= 4`/mod, `<= 6` global), `update_render_camera`, `bind_render_camera_to_hud`, `bind_render_camera_to_mesh` (prefix `"viewmodel:"` e.g. `"viewmodel:ScopeLens"` for first-person depth), `destroy_render_camera`
  - `render_fx` `0.3.1` presentation (`render.rtt` / `render.shader`):
    - `bind_render_camera_to_pipboy(camera)` / `unbind_pipboy_camera()` (also `"pipboy-screen"` alias on `bind_render_camera_to_mesh`)
    - `set_suppress_vanilla_scope(suppress)` (with `"viewmodel:ScopeLens"` on a measured scoped weapon, projects owned camera feed onto the actual eyepiece disc and hides fallback mesh while keeping arms visible)
    - `set_camera_post_shader(camera, shader)` (`render.rtt` + `render.shader`: scopes a registered `render.shader` pass to one owned RTT camera instead of the main camera)
    - `set_camera_vision(camera, heat, exposure_ev?)`: `exposure_ev` in `[-8, 8]` brightens the linear scene **before tone mapping** (`3` stops = 8x exposure for low-light NVG without a thermal pass). Setting `heat = true` (requires `render.shader` + `set_camera_post_shader`) generates a depth-tested scalar heat mask readable in WGSL via **`mod_heat(uv)`** (`1.0` living posed actors, `0.6` robots/synths/power armor/warm emitters, `0.0` dead/background; 3 tex ops per call; max `256` actors, `64` fires, `256` lights).
  - `camera` / `input_camera`:
    - `0.2+` (`input.bind`): `set_layer`, `clear_layer`, `add_camera_trauma`, `set_time_scale_layer` (`physics.write`)
    - `0.3.1` (`game.read` / `input.bind`): `player_view()` (first-person eye, axes, FOV, `is_aiming`, `aim_blend`, `weapon_form`, `has_scope`, `scope_fov_deg`, `sighting_node`), `set_layer_with_body(spec, patch, "inherit" | "hide-third-person" | "hide-all")`, `set_viewmodel_offset_layer(key, { offset, rotation_deg?, blend? })`, `clear_viewmodel_offset_layer(key)`
  - `pipboy` (`events` + `render.rtt`, `0.3.1`): `capture_input(captured)` delivers `on_event("pipboy-input", { action })` (`up`, `down`, `left`, `right`, `accept`, `back`, `scroll-up`, `scroll-down`, `prev-tab`, `next-tab`; `Tab` and `Escape` always stay with the engine)
  - `input` (`input.bind`, `0.2+` & `0.3.1`): `register_action`, `is_pressed`, `just_pressed`, `just_released`, `axis` (`"move-x" | "move-y" | "look-x" | "look-y"` reading raw `ControlInput` even in vehicles/override cameras), `consume_control`, `set_input_consumed` / `set_bind_consumed` (`0.3.1`, supports `MouseWheelUp/Down`, arrows, `PageUp/Down`, plus `PadA/B/X/Y/LB/RB/LT/RT/Dpad*/L3/R3/Start/Back`)
  - `pad_input` (`input.bind`, `0.3` **Rust Wasm only**): `pad_active()`, `pad_axis(axis)`, `stick_samples(stick)` (up to `32` raw 8 ms sub-frame samples with no dead zone)
  - `nvf.camera_cinematic` (`camera.cinematic`, `0.4`): `play_cutscene` (`<= 8`/mod, `<= 256` keyframes/actor cues/subtitles, `Esc` skip, guaranteed state restore), `stop_cutscene`, `cutscene_status`
  - `scene` / `nvf.scene` (`0.5`, `game.read` + `render.rtt`/`vfx.draw`/`anim.play`): `model(ref?)`, `unwatch`, `node`, `find`, `nodes`, `raycast`, `define`, `undefine`, `bind(kind, handle, model, node, offset?, priority?)` (`"camera" | "surface" | "optic" | "prop"`), `unbind`, `bound`; expands `0.5` RTT cameras to `1.0..=120.0°` FOV and `<= 2048` px with adaptive per-frame pixel budget and direct `ScopeLens`/`LensMount` projection without proxy `.glb` meshes ([api-0.5.md](api-0.5.md), [surfaces-05.md](surfaces-05.md), [optic-detection.md](optic-detection.md)).
- **Examples to Study:** [`dual-render-scope`](../../examples/codemods/dual-render-scope/README.md) · [`depth-visor`](../../examples/codemods/depth-visor/codemod.toml) · [`grapple-swing`](../../examples/codemods/grapple-swing/README.md) · [`wasteland-buggy`](../../examples/codemods/wasteland-buggy/README.md)

### 2.6 Surface Weather & Environment

- **What it is for:** Combining atmospheric sky/fog/cloud/lightning overrides with a 16x16 outdoor ground simulation (`96` units/cell, `~10 Hz`) for moving rain fronts, wetness, puddles, accumulation/evaporation/drainage, snow, dust, authored spatial masks, cosmetic flooding, and splash impulses.
- **When to use it:** Weather overhauls, localized storms, snowy/muddy microclimates, interactive puddle ripples, or area lighting/fog volumes.
- **Core APIs:**
  - `weather` (`weather.write`, `0.2+`): `set_layer` (sky colors, sun, ambient/directional light, RTGI tint, fog, clouds, wind, precipitation `"none" | "rain" | "snow" | "ash" | "sandstorm" | "rad-storm"`), `clear_layer`, `get_state`, `trigger_lightning`
  - `surface_weather` (Luau helper on API `0.3` & `0.3.1` over `:surface-weather` interop; requires `weather.write` + `interop.call`):
    - `surface_weather.available() -> boolean`
    - `surface_weather.set_layer(name, patch)` (`<= 16` layers/owner; fields `wetness`, `rain`, `height_influence`, `diffuse_influence`, `pooling`, `accumulation`, `evaporation`, `absorption`, `drainage`, `snow`, `dust`, `mask_influence` in `0..=1`, `flood: bool`, `material` selector `"sand" | "grass" | "dirt" | "wood" | "snow" | "water" | "metal" | "concrete"` or specific family like `"MetalSheet"`, regional `center` + `radius` + `velocity`, `wind`, and optional 64-hex-digit `mask` encoding an 8x8 west-to-east, south-to-north grid from `0` block to `f` admit)
    - `surface_weather.clear_layer(name)`
    - `surface_weather.sample({ x, y })` -> cached `{ wetness, pool, rain, exposure, mud, snow, dust, runoff, flood, track, wind }` (returns `nil` without error when outside grid; never stalls on GPU readback)
    - `surface_weather.impulse({ x, y, z }, radius, strength)` (`<= 64` queued impulses/owner)
  - `render_fx` (`render.material`, `0.3+`): `{ target = { kind = "global-wetness" }, wetness = w }` for view-wide outdoor puddle/ripple shading without the `surface_weather` field
  - `nvf.world_builder_v04` (`world.build`, `0.4`): `register_lighting_volume` (box/sphere ambient, fog, and probe tint zones)
- **Key Limits & Gotchas:**
  - `surface_weather` uses `:surface-weather` over `mod_interop.call_mod` (shares the `128` calls/s, `262,144` B/s interop budget; `2,048` B payload cap). The bundled `luau_host.wasm` currently installs `surface_weather` on `0.3` and `0.3.1` manifests (check `surface_weather.available()`).
  - Writes commit transactionally on callback exit (rolled back on trap) and auto-clean on unload/reload/worldspace change; scripts must re-apply active layers after loading a save.
  - Flooding is cosmetic on saturated cells and does not alter swimming physics or move actors.
- **Examples to Study:** [`surface-weather-demo`](../../examples/codemods/surface-weather-demo/README.md) · [`dynamic-weather`](../../examples/codemods/dynamic-weather/README.md) · [`forge-studio`](../../examples/codemods/forge-studio/README.md)

### 2.7 Audio (`0.3.1`), Spatial Sound & Dynamic Acoustics

- **What it is for:** Playing 2D/3D/attached sounds and music layers, shaping live acoustics with I3DL2 reverb zones and listener overrides, firing batched acoustic occlusion raycasts, intercepting/modulating active game sounds in real time, and creating Zero-ESP Pip-Boy radio stations and adaptive multi-stem music.
- **When to use it:** Helmet muffling, indoor/outdoor dynamic acoustics, custom SFX/music, Pip-Boy radio stations with DJ queues, or combat-adaptive layered soundtracks.
- **Core APIs:**
  - `audio` (`audio.play`, `0.2+` & `0.3.1`): `play_sound_2d`, `play_sound_3d`, `attach_sound_to_ref`, `update_sound`, `set_music_layer`, `clear_music_layer`, `stop_sound`, plus `0.3.1` `is_playing`, `stop_sound_fade(handle, fade_ms)` (`0..=5000`), `vfs_path` read-only sources, `PlaySoundOptions` (`category`, `initial_decision`), and `play_voice_with_lip`
  - `world_sim` (`world.sim`, `0.3+` & `0.3.1`): `set_reverb_zone` (`<= 32`/mod, `<= 64` global; 13 named presets or `0.3.1` custom 12-field `ReverbPresetParams`), `clear_reverb_zone`, `clear_all_reverb_zones`, `get_active_reverb_zone`, plus `0.3.1` `set_listener_override(preset?, fade_ms)` and `preset_at(pos)`
  - `spatial.raycast_batch(rays, filter)` (`game.read`, `0.3.1`): up to `64` rays/call with `"sound" | "sight" | "static-only"` (`"sound"` reuses `occlusion::sound_filter()`)
  - `audio_live` (`audio.control`, `0.3.1`):
    - Declarative native rules (`set_category_rule`, `clear_category_rule`) executed in Rust with zero Wasm calls per sound
    - Batched start hook (`register_sound_hook(categories)` -> `on_sounds_start(items)` before sample 0)
    - Live lock-free modulation (`active_sounds`, `listener`, `set_muffle`, `set_send`, `set_gain`, `set_lowpass`, `clear`) inside `on_audio_tick(dt)` / `on_sounds_stop(ids)` (`2 ms` epoch budget)
  - `nvf.radio_audio` (`audio.radio`, `0.4`): `register_radio_station` (`<= 8`/mod, `<= 128` tracks, optional world transmitter & static falloff, isolated UI IDs `0xFE7F_FE00..0xFE80_0000` never saved in vanilla saves), `unregister_radio_station`, `queue_radio_dj_line` (`<= 32`/station), `set_music_stems` (`<= 8` sets, `<= 8` stems/set), `update_music_stem_weights` (`crossfade_ms <= 30,000`), `clear_music_stems`
- **Key Limits & Gotchas:**
  - `audio_live.set_send` only adjusts sounds that started with a wet reverb decoder; sounds started dry remain dry.
  - Binary `.wav`/`.ogg` assets are not tracked in the NVForever git repo — example mods provide `make_audio.py` scripts to synthesize test WAVs locally.
- **Examples to Study:** [`dynamic-acoustics-helmet`](../../examples/codemods/dynamic-acoustics-helmet/README.md) · [`mojave-alife-caravan`](../../examples/codemods/mojave-alife-caravan/codemod.toml) · [`dynamic-weather`](../../examples/codemods/dynamic-weather/README.md)

### 2.8 UI, HUD, Custom Menus, DevTools, `nvforever://` Add Source & Packaging

- **What it is for:** Drawing 2D HUD overlays, building full interactive retained Bevy UI panels with 3D turntables, inter-mod RPC/pub-sub, opt-in external HTTP/WebSocket/telemetry bridges, live hot-reload/REPL/refresh in DevTools, distributing catalogs via `nvforever://`, and validating/packaging with `fnvtool codemod`.
- **Core APIs & Workflows:**
  - `ui` (`ui`, `0.1+`): `ui.show_message(text)` + `ui/` menu XML files
  - `hud_overlay` (`ui.overlay`, `0.2+` & `0.3.1`): `world_to_screen`, `draw_rect`/`update_rect`, `draw_bar`/`update_bar`, `draw_text`/`update_text`, `draw_icon`, `draw_radial_menu`, plus `0.3.1` `set_vanilla_hud_hidden`, `draw_image`, `draw_line`, `draw_circle` (`128` elements/mod)
  - `ui_menus` (`ui.menus`, `0.3+`): `create_panel` (`<= 8`/mod, `<= 16` global, `modal` cursor/input isolation), `set_panel_visible`, `upsert_widget` (`<= 128`/panel: `label`, `tabs`, `button`, `slider`, `toggle`, `text-input`, `scroll-list`, `inventory-grid`, `preview-3d` `<= 2`/panel, `<= 4` global), `remove_widget`, `set_widget_value`, `destroy_panel`; events via `events-v03::ui-menu`
  - `mod_interop` (`interop.export` / `interop.call`, `0.3+`): `export_function` (`<= 32`/mod), `unexport_function`, `call_mod` (`<= 8192` B, max depth `8`, fuel carved from caller), `list_mod_exports`, `list_loaded_mods`, `publish_topic` / `subscribe_topic` / `unsubscribe_topic`
  - `nvf.external_bridge` (`net.localhost` / `net.http`, `0.4`): `http_request`, `ws_connect`, `ws_send`, `ws_close`, `telemetry_broadcast` (`net.localhost` loopback UDP). **Strictly off by default**: requires exact `[network].allow_hosts = ["host:port"]` and separate **Network access** approval in Settings -> Code Mods (`codemods.ini` `[CodeModNetworkApproved]` signature lapses if `allow_hosts` changes). Cleartext `http://` and `ws://` only (no HTTPS/WSS, no 3xx redirects, DNS-rebinding & private-IP SSRF guards).
  - `jobs` / `nvf.jobs` (`0.5`; Rust `nvforever_codemod::jobs` with `feature = "v05"`): bounded cooperative job scheduler across `Event::Tick(dt)` (`<= 32` active jobs/mod, default `8` steps / `256` work units per tick; accepts Luau callbacks or `coroutine` threads and drops completed/cancelled state immediately).
  - **DevTools & Live Refresh (`--codemod-dev`):**
    - Pass `--codemod-dev` (`NVF_CODEMOD_DEV=1`) or tick **Developer mode** on the launcher's Code Mods page. Press **`F8`** in-game to open `Code Mod DevTools` (`Profiler`, `Registries`, `REPL`, `Gizmos`, `Edit Mode`, `Logs`).
    - File watcher (`40 ms` poll, `50 ms` debounce) hot-reloads changed `.luau`/`.lua`/`.wasm`/`codemod.toml` files in `<100 ms` while preserving saved `storage` and RNG state.
    - **Refresh code mods:** For changes made outside the game (toggling mods in `codemods.ini`, installing/replacing packages in `codemods/`), click **Refresh code mods** in the `F8` panel or press your configured `Refresh_Key` (`Developer options...` in launcher) to rebuild the plan and restart running mods without restarting the game.
  - **Launcher `nvforever://` Add Source links:**
    - Installed desktop launcher registers `nvforever://` (`HKCU\Software\Classes\nvforever` on Windows, XDG desktop entry on Linux) and accepts `nvforever://add-source?github=OWNER/REPO` (or `--add-source`). Links queue into the launcher's inbox and always prompt the user for confirmation before adding a source or installing any mod.
  - **`fnvtool codemod` CLI:** `doctor [--install]`, `new <id> [--runtime wasm|luau] [--api <VER>]`, `build`, `watch [--once]`, `check <dir> [--game-files] [--data <dir>]`, `check-graph <dirs...>`, `list`, `package <dir> [--out <zip>]`.
- **Examples to Study:** [`cyberware-loadout-ui`](../../examples/codemods/cyberware-loadout-ui/codemod.toml) · [`mojave-economy-core`](../../examples/codemods/mojave-economy-core/codemod.toml) · [`mojave-shop-addon`](../../examples/codemods/mojave-shop-addon/codemod.toml) · [`hello-script`](../../examples/codemods/hello-script/README.md) · [`hello`](../../examples/codemods/hello/README.md)

### 2.9 Forge Studio Live World Editor

- **What it is for:** In-game visual scene builder (`F8 -> Edit Mode -> Live world editor`) backed by a Luau owner package (`forge-studio` or `live-layout`) and the engine's `:live-layout` interop endpoint (`interop.call` + `game.read` / `game.write` / `world.build`).
- **When to use it:** Rapidly building, arranging, tuning, and exporting zero-ESP interiors, open-air spaces, object arrays, runtime terrain/navmesh patches, and regional surface weather scenes without touching `.esp`/`.esm` files.
- **Core Workflow & Controls:**
  1. **Launch & Select Owner:** `nvforever --play --codemod-dev --codemod examples/codemods/forge-studio` on a disposable single-player test save. Open **`F8 -> Edit Mode -> Live world editor`** and choose an active Luau owner (e.g. `forge-studio`).
  2. **Camera & Selection:** Fly with `WASD` + `Q`/`E` (right-drag to look, `Shift` fast travel; or controller sticks + `LB`/`RB`). Click to select; drag left-mouse to carry (wheel adjusts reach). `Shift-click` for multi-select; **`Ctrl+G`** to group; **`Ctrl+C` / `Ctrl+V` / `Ctrl+D`** to copy/paste/duplicate; **`Ctrl+Z` / `Ctrl+Y`** to undo/redo in the current area.
  3. **Precision & Snapping:** Drag colored axis handles for single-axis moves; toggle axis locks, grid spacing, angle increments, ground guide, and drop-to-ground.
  4. **Place & Model Files:** Search **Game assets** (mounted `.nif`s), **Code Mods** (registered content/vehicles), or **Package assets** (`assets/` `.glb`/`.gltf`/`.nif`). Requires `content.define`; preview meshes render as static silhouettes.
  5. **Inspector:** Type-specific controls for the selected object (transforms, session-only vehicle tuning, lights, material tints, plus replayable inventory/equipment/aggression/patrol settings for placed references).
  6. **Build Tools:** Repeat a selected module into wall/floor/ceiling **arrays**, duplicate **room shells**, create **Interior** or **Open air** (`0.3.1+`) zero-ESP cells, link directional **door portals** (and reverse return portals), sculpt runtime **terrain patches**, and bake/preview **navmesh regions**.
  7. **Weather Tab:** Edit named regional `surface_weather` layers, 8x8 hex masks, wind, snow, dust, pooling, lighting, fog, and solar hour with motion guides.
  8. **Save, Playtest, Validate & Export ZIP:**
     - **Project -> Save** (`Ctrl+S`) saves under `<NVForever-home>/Forge/Projects` (with separate recovery autosave). **Open** -> **Restore rooms** -> travel to target area -> **Apply current area**.
     - **Playtest** returns controls to the player; `F8` resumes editing.
     - **Validate** checks package files, required assets, dependencies, and permissions statically.
     - **Build ZIP** writes a standalone staged package + ZIP under `<NVForever-home>/Forge/Exports` (leaving author files untouched; plays layout jobs cleanly on startup).
- **Examples to Study:** [`forge-studio`](../../examples/codemods/forge-studio/README.md) · [`live-layout`](../../examples/codemods/live-layout/codemod.toml)

---

## 3. "How Do I Build X?" Goal-to-API Cookbook

| Mod Goal | Recommended Stack & API | Required Capabilities | Key APIs / Calls | Starter Example |
| --- | --- | --- | --- | --- |
| **1. Thermal or Night-Vision Scope / Wrist Monitor** | Luau (`0.3.1`) | `render.rtt`, `render.shader`, `input.bind`, `game.read`, `events` | `render_fx.create_render_camera`, `set_camera_vision(cam, true, ev)`, `register_post_shader` (`mod_heat(uv)`), `set_camera_post_shader`, `bind_render_camera_to_mesh(cam, m, "viewmodel:ScopeLens")`, `set_suppress_vanilla_scope(true)`, `input_camera.player_view()` | [`depth-visor`](../../examples/codemods/depth-visor/codemod.toml) |
| **2. Voiced Companion with Rhubarb Lip-Sync & Skill Checks** | Luau (`0.2` or `0.3.1`) | `content.define`, `ai.control`, `dialogue.write`, `anim.rig`, `audio.play`, `events`, `game.read` | `content.define_npc` + `spawn_world_ref`, `ai.set_companion` + `order_follow`, `dialogue.register_dialogue_root` (`goodbye = false` on action choices), `audio.play_voice_with_lip` + `.lip.json` | [`wasteland-companion`](../../examples/codemods/wasteland-companion/README.md) |
| **3. Zero-ESP Interior Dungeon / Arena with Navmesh & Portals** | Luau (`0.3` / `0.3.1`) | `world.build`, `content.define`, `events`, `game.read` | `world_builder.define_interior_cell` (`shell_asset` at 70 units/m), `register_door_portal`, `bake_navmesh_region`, `register_interactable("@cell/k/btn")`, `set_cell_environment`, `request_travel` | [`bunker-rounds`](../../examples/codemods/bunker-rounds/README.md) |
| **4. Round-Based Survival Wave Mode with Custom HUD** | Luau (`0.3.1`) | `world.build`, `content.define`, `ai.control`, `ui.overlay`, `input.bind`, `events`, `game.read`, `game.write` | Coroutine-paced `content.spawn_world_ref`, `ai.order_move_to` / `order_attack`, `input.register_action`, `hud_overlay.draw_text` / `draw_bar` | [`bunker-rounds`](../../examples/codemods/bunker-rounds/README.md) |
| **5. Drivable Multi-Wheel Vehicle or Hovercraft** | Luau (`0.2`) | `vehicles.control`, `input.bind`, `audio.play`, `vfx.draw`, `ui.overlay`, `events` | `vehicles.define_vehicle`, `spawn_vehicle`, `mount_actor`, `set_controls`, `get_vehicle_state`, `open_vehicle_trunk`, `input.axis("move-x"/"move-y")` | [`wasteland-buggy`](../../examples/codemods/wasteland-buggy/README.md) |
| **6. Moving Rainstorm with Puddles, Masks & Wetness** | Luau (`0.3.1`) | `weather.write`, `interop.call`, `events`, `game.read` | `surface_weather.set_layer` (`rain`, `wetness`, `pooling`, `center`, `radius`, `velocity`, `mask`, `material`), `surface_weather.sample`, `surface_weather.impulse`, `weather.set_layer` | [`surface-weather-demo`](../../examples/codemods/surface-weather-demo/README.md) |
| **7. Acoustic Helmet / Enclosed Room Reverb & Muffling** | Luau (`0.3.1`) | `audio.control`, `world.sim`, `game.read` | `spatial.raycast_batch(rays, "sound")`, `world_sim.set_listener_override`, `audio_live.set_category_rule`, `register_sound_hook`, `on_sounds_start` / `on_audio_tick` (`set_send`, `set_muffle`) | [`dynamic-acoustics-helmet`](../../examples/codemods/dynamic-acoustics-helmet/README.md) |
| **8. Skinned glTF Creature/Robot with IK & Active Ragdoll** | Luau (`0.3` / `0.4`) | `anim.rig`, `vfx.draw`, `ui.overlay`, `events`, `game.read` | `anim_ik.spawn_skinned_rig`, `play_rig_clip`, `set_ik_target` (`two-bone`/`fabrik`), `set_active_ragdoll`, `nvf.anim_ik_v04.move_rig_to_navmesh` + `attach_rig_proxy` | [`automaton-rig-showcase`](../../examples/codemods/automaton-rig-showcase/codemod.toml) |
| **9. Zero-ESP Pip-Boy Radio Station & Adaptive Combat Music** | Luau or Rust (`0.4`) | `audio.radio`, `events` | `nvf.radio_audio.register_radio_station`, `queue_radio_dj_line`, `set_music_stems`, `update_music_stem_weights`, `events_v04.subscribe("radio-track-finished")` | [API 0.4 Guide](api-0.4.md#1-zero-esp-radio--adaptive-music-radio-audio-audioradio) |
| **10. Modular Framework + Add-on Ecosystem** | Luau or Rust (`0.3+`) | `interop.export`, `interop.call`, `events` | `[dependencies]` in `codemod.toml`, `mod_interop.export_function`, `call_mod`, `publish_topic` / `subscribe_topic`, `fnvtool codemod check-graph` | [`mojave-economy-core`](../../examples/codemods/mojave-economy-core/codemod.toml) · [`mojave-shop-addon`](../../examples/codemods/mojave-shop-addon/codemod.toml) |
| **11. Custom Locomotion, Vaulting & Pose Overhaul** | Rust Wasm (`0.4`) | `anim.pose`, `anim.movement`, `physics.rig`, `physics.write`, `world.build`, `game.read` | `pose_control::claim_pose`, `movement_control::claim_movement` (`ModDisplacement` / `ClaimFullMovement`), `box_queries::sweep_box`, `greybox::add_solid`, `first_person::set_first_person_body`, `on_motion_prepare` / `on_pose_finalize` | [`motion-lean`](../../examples/codemods/motion-lean/README.md) · [`motion-freerun`](../../examples/codemods/motion-freerun/README.md) |
| **12. Live-Built Interior / Exterior Scene Exported to ZIP** | Forge Studio + Luau (`0.3.1`) | `events`, `game.read`, `game.write`, `world.build`, `content.define`, `weather.write`, `interop.call`, `physics.write` | `F8 -> Edit Mode -> Live world editor` -> `Place` / `Build` / `Weather` -> `Project -> Save` -> `Validate` -> `Build ZIP` | [`forge-studio`](../../examples/codemods/forge-studio/README.md) |
| **13. True 3D Dual-Render Variable-Zoom Weapon Scope (No Proxy GLB)** | Luau or Rust (`0.5`) | `events`, `game.read`, `render.rtt`, `input.bind` | `scene.model(0x14)`, `render_fx.create_render_camera` (`fov_deg` `1..=120`, `<= 2048` px), `scene.bind("optic", cam, model.id, model.optic)`, `scene.unbind("optic", cam)` | [`dual-render-scope`](../../examples/codemods/dual-render-scope/README.md) |

---

## 4. Complete Example Mods Directory (`examples/codemods/`)

| Example | API | Runtime | Capabilities | What It Demonstrates |
| --- | --- | --- | --- | --- |
| [`hello`](../../examples/codemods/hello/README.md) | `0.1` | `wasm` | `script.functions`, `save` | Minimal Rust Wasm mod: logging, save storage counter, custom console function `Hello_Add` |
| [`hello-script`](../../examples/codemods/hello-script/README.md) | `0.1` | `script-host` | `events`, `script.functions`, `save` | Minimal Luau script mod: event log + saved counter + `HelloScript_Add` |
| [`bounty`](../../examples/codemods/bounty/README.md) | `0.1` | `wasm` | `config`, `events`, `hooks`, `game.read`, `game.write` | Rust damage hook (`damage_multiplier`) and hit-event cap reward with `config.toml` |
| [`cape`](../../examples/codemods/cape/README.md) | `0.1` | `wasm` | `visual.bones`, `visual.nif-data`, `visual.world` | Visual-tier Verlet bone-chain cape physics with NIF extra-data tuning and raycasts |
| [`bounty-camp`](../../examples/codemods/bounty-camp/README.md) | `0.2` | `luau` | `game.read`, `events`, `script.functions`, `content.define`, `dialogue.write` | Zero-ESP mini-DLC: map marker, `.glb` terminal, workbench recipe, vendor, quest, holotape, status effect |
| [`dynamic-weather`](../../examples/codemods/dynamic-weather/README.md) | `0.2` | `luau` | `events`, `config`, `game.write`, `weather.write`, `vfx.draw`, `audio.play` | Dust storm & rad-lightning cycle with sky/fog/wind, beams, particles, lights, 3D thunder, music |
| [`grapple-swing`](../../examples/codemods/grapple-swing/README.md) | `0.2` | `luau` | `events`, `hooks`, `config`, `game.read`, `game.write`, `script.functions`, `physics.write`, `input.bind`, `vfx.draw`, `audio.play` | Pendulum grapple tether, raycast latch, ledge-mantle parkour, layered time dilation, camera FOV/roll |
| [`wasteland-buggy`](../../examples/codemods/wasteland-buggy/README.md) | `0.2` | `luau` | `vehicles.control`, `events`, `input.bind`, `vfx.draw`, `audio.play`, `ui.overlay`, `ui`, `game.read`, `script.functions` | Drivable 4-wheel buggy with articulated `.glb` wheels, suspension, RPM audio, headlights, trunk, HUD |
| [`wasteland-companion`](../../examples/codemods/wasteland-companion/README.md) | `0.2` | `luau` | `game.read`, `events`, `script.functions`, `content.define`, `ai.control`, `dialogue.write` | Custom companion NPC, energy rifle, `.glb` beacon, 3-NPC patrol squad, voiced skill-check dialogue |
| [`automaton-rig-showcase`](../../examples/codemods/automaton-rig-showcase/codemod.toml) | `0.3` | `luau` | `anim.rig`, `vfx.draw`, `ui.overlay`, `events`, `game.read` | Skinned `.glb` automaton blending clips, 2-bone arm IK, active ragdoll flinch, 2D HUD telemetry |
| [`cyberware-loadout-ui`](../../examples/codemods/cyberware-loadout-ui/codemod.toml) | `0.3` | `luau` | `ui.menus`, `events`, `game.read` | Retained Bevy UI panel with tabs, live `.glb` 3D turntable preview, slider/toggle/input, 4x2 grid |
| [`mojave-alife-caravan`](../../examples/codemods/mojave-alife-caravan/codemod.toml) | `0.3` | `luau` | `world.sim`, `ui.overlay`, `events`, `game.read` | Off-screen A-Life convoy/patrol streaming hysteresis, I3DL2 canyon reverb zone, HUD telemetry |
| [`mojave-economy-core`](../../examples/codemods/mojave-economy-core/codemod.toml) | `0.3` | `luau` | `interop.export`, `events` | Framework mod exporting pricing/tax RPCs and publishing live market pub-sub topics |
| [`mojave-shop-addon`](../../examples/codemods/mojave-shop-addon/codemod.toml) | `0.3` | `luau` | `interop.call`, `events`, `ui.overlay` | Add-on depending on `mojave-economy-core` (`^1.0`), calling cross-mod RPCs and displaying HUD |
| [`bunker-rounds`](../../examples/codemods/bunker-rounds/README.md) | `0.3.1` | `luau` | `events`, `game.read`, `game.write`, `content.define`, `world.build`, `ai.control`, `ui.overlay`, `input.bind`, `vfx.draw`, `script.functions` | Round-based zombie survival in a zero-ESP interior built from Utility kit pieces with runtime navmesh |
| [`depth-visor`](../../examples/codemods/depth-visor/codemod.toml) | `0.3.1` | `luau` | `render.shader` | Bounded 16-tap horizontal WGSL post-process visor shader with depth and sky tinting |
| [`dynamic-acoustics-helmet`](../../examples/codemods/dynamic-acoustics-helmet/README.md) | `0.3.1` | `luau` | `audio.control`, `world.sim`, `game.read` | 16-ray `raycast_batch("sound")` room probing, custom I3DL2 listener reverb, category rules, live muffling |
| [`forge-studio`](../../examples/codemods/forge-studio/README.md) | `0.3.1` | `luau` | `events`, `game.read`, `game.write`, `world.build`, `content.define`, `vehicles.control`, `ai.control`, `weather.write`, `interop.call`, `physics.write` | Opt-in workspace for `F8` Live World Editor / Forge Studio scene authoring and staged ZIP export |
| [`live-layout`](../../examples/codemods/live-layout/codemod.toml) | `0.3.1` | `luau` | `world.build`, `content.define` | Minimal blank owner package for DevTools Live World Editor cell/prop prototyping |
| [`surface-weather-demo`](../../examples/codemods/surface-weather-demo/README.md) | `0.3.1` | `luau` | `events`, `config`, `game.read`, `weather.write`, `interop.call` | Opt-in outdoor moving rain front, material comparison, 8x8 drain mask, snow/dust, ripple impulse |
| [`motion-creatures`](../../examples/codemods/motion-creatures/README.md) | `0.4` | `wasm` | `anim.assets`, `anim.pose`, `events`, `game.read`, `physics.rig` | `0.4` motion tier on creatures + NPCs: skeleton inspection, head-bone nod, powered physical rigs |
| [`motion-freerun`](../../examples/codemods/motion-freerun/README.md) | `0.4` | `wasm` | `anim.pose`, `anim.movement`, `physics.write`, `world.build`, `game.read` | `0.4` `claim-full-movement`, `box-queries`, `greybox` pillar, and first-person body + eye camera |
| [`motion-lean`](../../examples/codemods/motion-lean/README.md) | `0.4` | `wasm` | `anim.pose`, `anim.movement`, `game.read` | Minimal `0.4` motion tier: `mod-displacement` root motion + velocity-driven spine lean |
| [`dual-render-scope`](../../examples/codemods/dual-render-scope/README.md) | `0.5` | `luau` | `events`, `game.read`, `input.bind`, `render.rtt`, `ui.overlay`, `audio.play` | Direct `0.5` `scene` + `LensMount` dual-render variable-zoom 3D scope with vanilla suppression & audio |

---

## 5. Further Reading

- [Authoring Overview](README.md) · [Luau Script Host](script-host.md) · [Rust SDK](rust-sdk.md) · [Blender `.glb` Workflow](blender-glb-workflow.md)
- [API 0.3 Authoring Guide](api-0.3.md) · [API 0.4 Authoring Guide](api-0.4.md) · [API 0.5 Authoring Guide](api-0.5.md) · [0.5 Surfaces & Cameras](surfaces-05.md) · [0.5 Optic Discovery](optic-detection.md) · [Surface Weather Guide](surface-weather.md)
- [Design 0.1/0.2](../design/code-mods.md) · [Design 0.3](../design/code-mods-0.3.md) · [Design 0.4](../design/code-mods-0.4.md) · [Design 0.4 Motion Tier](../design/code-mods-0.4-animation.md) · [Wave 1 Presentation Extensions](../design/code-mods-render-extensions.md) · [0.4.1 Presentation Proposal](../design/code-mods-0.4.1.md)
- [Authoring MCP Server](../../tools/codemods/README.md) · [Code Mods Source Repo Template](../../templates/codemods-repo/README.md)
