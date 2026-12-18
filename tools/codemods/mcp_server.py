#!/usr/bin/env python3
"""Zero-dependency Python 3.11+ stdio MCP server for NVForever Code Mods [design, #6724].

Uses Python's standard library only (no third-party packages) and grounds all
responses directly in the repository's live WIT schemas, Luau type declarations
(nvforever.d.luau), capability descriptors (capabilities.rs), examples, and
Knowledge Base documentation.
"""

from __future__ import annotations

import argparse
import io
import ipaddress
import json
import pathlib
import re
import sys
import tomllib
from typing import Any

PROTOCOL_VERSION = "2024-11-05"
SERVER_INFO = {
    "name": "nvforever-codemods-mcp",
    "version": "0.6.0",
}

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]

# Exact capability tokens per API version (grounded in crates/fnv-codemod/src/capabilities.rs).
CAPABILITIES_BY_API: dict[str, set[str]] = {
    "0.1": {
        "game.read",
        "game.write",
        "events",
        "script.functions",
        "hooks",
        "save",
        "config",
        "ui",
        "visual.bones",
        "visual.nif-data",
        "visual.world",
    },
    "0.2": {
        "weather.write",
        "vfx.draw",
        "audio.play",
        "physics.write",
        "input.bind",
        "anim.play",
        "ui.overlay",
        "combat.write",
        "content.define",
        "ai.control",
        "dialogue.write",
        "vehicles.control",
    },
    "0.3": {
        "net.sync",
        "world.build",
        "render.rtt",
        "render.material",
        "interop.export",
        "interop.call",
        "anim.rig",
        "ui.menus",
        "world.sim",
    },
    "0.3.1": {
        "render.shader",
        "assets.preload",
        "audio.control",
    },
    "0.4": {
        "anim.pose",
        "anim.movement",
        "physics.rig",
        "debug.draw",
        "anim.assets",
        "audio.radio",
        "combat.vats",
        "camera.cinematic",
        "world.destruct",
        "vfx.procedural",
        "net.localhost",
        "net.http",
        "dialogue.scene",
    },
    "0.4.1": set(),
    "0.5": set(),
    "0.6": set(),
}

API_VERSIONS = tuple(CAPABILITIES_BY_API)
WIT_V03_APIS = ("0.3", "0.3.1", "0.4", "0.4.1", "0.5", "0.6")
WIT_V04_APIS = ("0.4", "0.4.1", "0.5", "0.6")
WIT_V05_APIS = ("0.5", "0.6")
WIT_V06_APIS = ("0.6",)
MOTION_TIER_TOKENS = frozenset(
    {"anim.pose", "anim.movement", "physics.rig", "debug.draw", "anim.assets"}
)
RESERVED_CAPABILITIES: set[str] = set()
KNOWN_CAPABILITIES = set().union(*CAPABILITIES_BY_API.values(), RESERVED_CAPABILITIES)
POST_SHADER_MEMBERS = (
    "register-post-shader",
    "update-post-shader-uniforms",
    "remove-post-shader",
)

# Disallowed game-data & binary extensions (grounded in .github/workflows/game-data-guard.yml).
FORBIDDEN_EXTENSIONS: set[str] = {
    ".esm",
    ".esp",
    ".esl",
    ".bsa",
    ".nif",
    ".kf",
    ".dds",
    ".egm",
    ".egt",
    ".tri",
    ".lip",
    ".ogg",
    ".wav",
    ".mp3",
    ".fos",
    ".spt",
    ".bik",
    ".fnt",
    ".sdp",
    ".nam",
    ".exe",
    ".dll",
    ".bundle",
}

ALLOWED_DOC_PREFIXES = (
    "docs/codemods/",
    "docs/spec-notes/",
    "schemas/codemod/",
    "crates/nvforever-codemod/wit/",
    "crates/nvforever-codemod/wit-v02/",
    "crates/nvforever-codemod/wit-v03/",
    "crates/nvforever-codemod/wit-v031/",
    "crates/nvforever-codemod/wit-v04/",
    "crates/nvforever-codemod/wit-v05/",
    "crates/nvforever-codemod/wit-v06/",
    "examples/codemods/",
)
ALLOWED_DOC_EXACT = {
    "docs/design/code-mods.md",
    "docs/design/code-mods-0.2.md",
    "docs/design/code-mods-0.3.md",
    "docs/design/code-mods-0.4.md",
    "docs/design/code-mods-0.4-animation.md",
    "docs/design/code-mods-0.4.1.md",
    "docs/design/code-mods-render-extensions.md",
    "docs/design/launcher.md",
    "crates/fnv-codemod/assets/nvforever.d.luau",
    "crates/fnv-codemod/src/capabilities.rs",
}

MOD_ID_RE = re.compile(r"^[a-z0-9-]{3,40}$")
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$")
FN_PREFIX_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
HOST_LABEL_RE = re.compile(r"^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$")

# Structured subsystem catalog aligned with docs/codemods/KNOWLEDGE-BASE.md §2.
SUBSYSTEM_CATALOG: list[dict[str, Any]] = [
    {
        "slug": "world-cells-spawning",
        "kb_section": "2.1",
        "title": "World, Runtime Cells, Spawning, Interactables & Zero-ESP References",
        "category": "world",
        "min_api": "0.1",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["game.read", "game.write", "content.define", "world.build", "world.destruct", "net.sync", "script.functions"],
        "luau_modules": ["forms", "globals", "quests", "script", "content", "quests_world", "rpg_economy", "status_effects", "world_builder", "nvf.world_builder_v04", "nvf.world_destruct", "coop_net"],
        "wit_interfaces": ["forms", "refs", "globals", "quests", "script", "content", "quests-world", "rpg-economy", "status-effects", "world-builder", "world-builder-ext", "world-builder-v04", "world-destruct", "coop-net"],
        "examples": ["bunker-rounds", "bounty-camp", "live-layout", "mojave-alife-caravan"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/api-0.3.md", "docs/codemods/api-0.4.md"],
        "keywords": ["world", "cell", "interior", "open-air", "portal", "door", "spawn", "zero-esp", "navmesh", "terrain", "sculpt", "quest", "vendor", "recipe", "terminal", "interactable", "destructible", "fracture", "debris", "coop", "worldspace", "heightfield", "placekey", "zombie", "bunker", "arena", "dungeon", "survival"],
        "gotchas": [
            "Export define_interior_cell shell_asset and register_door_portal visual_asset at 70 game units per metre (unit scale).",
            "Spread large multi-piece runtime spawns across ticks/coroutines to stay under the 20 M per-frame gameplay fuel budget.",
            "For zero-ESP interior interactables, pass world = 0, interior = 0, and key = '@cell/<cell_key>/<prompt>'.",
        ],
    },
    {
        "slug": "actors-ai-combat-dialogue",
        "kb_section": "2.2",
        "title": "Actors, AI, Combat, Aggression/Hostility, Modal Dialogue, Voice Lifecycle & Rhubarb Lip-Sync",
        "category": "gameplay",
        "min_api": "0.1",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["game.read", "game.write", "ai.control", "combat.write", "combat.vats", "hooks", "dialogue.write", "dialogue.scene", "anim.rig", "audio.play"],
        "luau_modules": ["actors", "inventory", "ai", "ai_patrols", "combat", "hooks", "nvf.combat_vats", "dialogue", "dialogue_audio", "nvf.dialogue_v04", "audio", "anim_ik"],
        "wit_interfaces": ["actors", "inventory", "ai-patrols", "combat-pipeline", "hooks", "combat-vats", "dialogue-audio", "dialogue-v04", "anim-ik-ext"],
        "examples": ["wasteland-companion", "bounty", "bunker-rounds"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/README.md", "docs/codemods/api-0.3.md", "docs/codemods/api-0.4.md"],
        "keywords": ["actor", "npc", "companion", "ai", "patrol", "follow", "aggression", "hostility", "combat", "damage", "projectile", "vats", "weakpoint", "hook", "dialogue", "choice", "wheel", "voice", "lip", "lipsync", "rhubarb", "mouthcues", "morph", "talk"],
        "gotchas": [
            "ai.set_aggression expects the ref_id from content.spawn_world_ref and does not cancel already-forced combat or erase grudges.",
            "In dialogue-audio, choice.goodbye = true closes dialogue immediately and skips on_dialogue_choice; use goodbye = false for action choices.",
            "Rhubarb .lip.json sits beside .ogg/.wav (max 1 MiB, 8,192 cues, 45 ms crossfade); missing cues fall back to RMS jaw/mouth envelope.",
        ],
    },
    {
        "slug": "movement-physics-vehicles-motion",
        "kb_section": "2.3",
        "title": "Player Movement, Velocity (#8642), Box Queries, Greybox Solids, Physics, Vehicles & Motion/IK",
        "category": "physics-motion",
        "min_api": "0.1",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["physics.write", "vehicles.control", "anim.play", "anim.rig", "visual.bones", "anim.pose", "anim.movement", "physics.rig", "anim.assets", "debug.draw"],
        "luau_modules": ["physics", "player_facing", "vehicles", "anim", "animations", "anim_ik", "nvf.anim_ik_v04", "visual_share"],
        "wit_interfaces": ["physics-movement", "player-facing", "vehicles", "animations", "anim-ik", "anim-ik-ext", "anim-ik-v04", "visual-bones", "visual-share", "pose-control", "movement-control", "physical-rig", "motion-kernels", "anim-assets", "anim-events", "motion-debug", "box-queries", "greybox", "first-person"],
        "examples": ["grapple-swing", "wasteland-buggy", "automaton-rig-showcase", "cape", "motion-lean", "motion-creatures", "motion-freerun"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/design/code-mods-0.4-animation.md", "docs/codemods/api-0.3.md", "docs/codemods/api-0.4.md"],
        "keywords": ["velocity", "get_velocity", "set_velocity", "physics", "impulse", "gravity", "tether", "grapple", "parkour", "ledge", "sweep", "vehicle", "car", "buggy", "wheel", "hover", "vtol", "trunk", "rig", "ik", "fabrik", "ragdoll", "bone", "pose", "motion", "freerun", "lean", "box", "greybox", "first-person", "locomotion", "creature", "robot", "automaton"],
        "gotchas": [
            "0.4 motion-tier tokens (anim.pose, anim.movement, physics.rig, debug.draw, anim.assets) and box-queries/greybox/first-person require runtime = 'wasm'.",
            "player_facing.hold_facing lasts one frame and expires automatically if your mod stops calling it.",
            "In 0.4 Wasm motion mods, init() runs on both gameplay and motion instances; check motion_types::in_motion_tier() before making claims.",
        ],
    },
    {
        "slug": "visuals-glb-procedural-shaders",
        "kb_section": "2.4",
        "title": "Visuals, GLB/glTF/NIF Meshes, Procedural Textures/Meshes (0.4), Materials, Lights & Shaders",
        "category": "rendering",
        "min_api": "0.1",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["vfx.draw", "render.material", "render.shader", "assets.preload", "vfx.procedural", "visual.nif-data", "visual.world"],
        "luau_modules": ["vfx", "render_fx", "assets", "nvf.procedural_gfx", "nvf.vfx_render_v04"],
        "wit_interfaces": ["vfx-render", "render-fx", "render-ext", "assets", "procedural-gfx", "vfx-render-v04", "nif-data", "world-query"],
        "examples": ["depth-visor", "dynamic-weather", "automaton-rig-showcase", "cape"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/blender-glb-workflow.md", "docs/codemods/api-0.3.md", "docs/codemods/api-0.4.md"],
        "keywords": ["mesh", "glb", "gltf", "blender", "nif", "vfx", "light", "shadow", "beam", "rope", "particle", "decal", "material", "pbr", "emissive", "hologram", "shader", "wgsl", "post-process", "procedural", "texture", "canvas", "batch", "reflection", "probe", "ktx2", "dds", "preload"],
        "gotchas": [
            "Export .glb with +Y Up, Triangulate, PNG textures (<= 2048 px), Draco OFF, and 70 game units per metre (or scale = 70.0 on spawn_mesh_instance).",
            "render.shader requires api >= '0.3.1', explicit player consent, literal loop bounds in WGSL, and caps at 4 active shaders globally.",
            "Maximum 2 shadow-casting dynamic lights per mod and 4 globally.",
        ],
    },
    {
        "slug": "presentation-cameras-thermal-nvg",
        "kb_section": "2.5",
        "title": "Presentation: Owned Camera Feeds / PiP RTT, First-Person Mounts, 0.5 Scene Bindings, Thermal & NVG",
        "category": "presentation",
        "min_api": "0.3",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["render.rtt", "render.shader", "input.bind", "game.read", "events", "camera.cinematic", "physics.write", "vfx.draw", "anim.play"],
        "luau_modules": ["render_fx", "scene", "nvf.scene", "camera", "input_camera", "pipboy", "input", "nvf.camera_cinematic"],
        "wit_interfaces": ["render-fx", "render-ext", "scene", "input-camera", "input-camera-ext", "pad-input", "actor-query", "camera-cinematic"],
        "examples": ["dual-render-scope", "depth-visor", "grapple-swing", "wasteland-buggy"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/api-0.5.md", "docs/codemods/surfaces-05.md", "docs/codemods/optic-detection.md", "docs/design/code-mods-render-extensions.md", "docs/design/code-mods-0.4.1.md", "docs/codemods/api-0.3.md"],
        "keywords": ["camera", "rtt", "pip", "picture-in-picture", "pipboy", "wrist", "scope", "dual-render", "scopelens", "lensmount", "optic", "scene", "surface", "bind", "unbind", "raycast", "model", "node", "viewmodel", "ads", "thermal", "heat", "mod_heat", "nvg", "night-vision", "night", "vision", "exposure", "fov", "2048", "visor", "input", "wheel", "controller", "gamepad", "pad", "cutscene", "cinematic", "player_view"],
        "gotchas": [
            "API 0.5 expands RTT cameras to FOV 1..=120 deg and resolution <= 2048 px with an adaptive frame pixel budget, model-bound cameras, arbitrary mesh surface bindings, and direct optic bindings without proxy .glb meshes; preserve opaque scene IDs as 16-hex strings in Luau.",
            "Thermal feeds require render.rtt + render.shader, a pass calling mod_heat(uv) bound via set_camera_post_shader, and set_camera_vision(cam, true, ev).",
            "Pre-tonemap low-light NVG only needs render.rtt + set_camera_vision(cam, false, exposure_ev) in [-8, 8] stops.",
            "pad-input (sub-frame 8 ms raw stick samples) is currently Rust Wasm only.",
        ],
    },
    {
        "slug": "surface-weather-environment",
        "kb_section": "2.6",
        "title": "Surface Weather & Environment",
        "category": "environment",
        "min_api": "0.2",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["weather.write", "interop.call", "render.material", "world.build"],
        "luau_modules": ["weather", "surface_weather", "render_fx", "nvf.world_builder_v04"],
        "wit_interfaces": ["weather-sky", "mod-interop", "render-fx", "world-builder-v04"],
        "examples": ["surface-weather-demo", "dynamic-weather", "forge-studio"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/surface-weather.md", "docs/codemods/api-0.3.md"],
        "keywords": ["weather", "surface", "rain", "puddle", "wet", "wetness", "flood", "flooding", "snow", "dust", "mud", "wind", "storm", "lightning", "front", "mask", "ripple", "impulse", "sky", "fog", "cloud", "lighting-volume"],
        "gotchas": [
            "Luau surface_weather requires both weather.write and interop.call on API 0.3 or 0.3.1 (uses :surface-weather interop).",
            "Supply center and radius together for regional layers; only regional layers accept velocity; 64-hex mask encodes an 8x8 west-to-east, south-to-north grid.",
            "Flooding is cosmetic on saturated cells and does not change swimming physics; active layers must be recreated after loading a save.",
        ],
    },
    {
        "slug": "audio-acoustics-radio",
        "kb_section": "2.7",
        "title": "Audio (0.3.1), Spatial Sound & Dynamic Acoustics",
        "category": "audio",
        "min_api": "0.2",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["audio.play", "audio.control", "world.sim", "game.read", "audio.radio"],
        "luau_modules": ["audio", "audio_live", "world_sim", "spatial", "nvf.radio_audio"],
        "wit_interfaces": ["audio-3d", "audio-3d-ext", "audio-live", "world-sim", "world-sim-ext", "spatial-query-ext", "radio-audio"],
        "examples": ["dynamic-acoustics-helmet", "mojave-alife-caravan", "dynamic-weather", "bounty-camp"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/api-0.3.md", "docs/codemods/api-0.4.md"],
        "keywords": ["audio", "sound", "acoustics", "reverb", "i3dl2", "muffle", "helmet", "lowpass", "occlusion", "raycast_batch", "music", "radio", "pip-boy", "station", "dj", "stems", "adaptive", "fade", "voice"],
        "gotchas": [
            "audio_live.set_send only adjusts sounds that started with a wet decoder; dry starts remain dry.",
            "audio.control hooks (on_sounds_start / on_audio_tick / on_sounds_stop) share a 2 ms per-mod epoch budget in AudioDecideSet.",
            "Binary .wav/.ogg files are not tracked in git; example mods ship make_audio.py helpers to synthesize test clips locally.",
        ],
    },
    {
        "slug": "ui-devtools-packaging-links",
        "kb_section": "2.8",
        "title": "UI, HUD, Custom Menus, DevTools, nvforever:// Add Source & Packaging",
        "category": "ui-tooling",
        "min_api": "0.1",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["ui", "ui.overlay", "ui.menus", "interop.export", "interop.call", "net.localhost", "net.http", "events", "save", "config"],
        "luau_modules": ["ui", "hud_overlay", "ui_menus", "mod_interop", "nvf.external_bridge", "jobs", "nvf.jobs", "storage", "config"],
        "wit_interfaces": ["ui", "hud-overlay", "ui-menus", "mod-interop", "external-bridge", "storage", "config", "render-ext"],
        "examples": ["cyberware-loadout-ui", "mojave-economy-core", "mojave-shop-addon", "hello-script", "hello"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/api-0.3.md", "docs/codemods/api-0.4.md", "docs/codemods/api-0.5.md", "docs/codemods/script-host.md", "docs/codemods/rust-sdk.md", "docs/design/launcher.md"],
        "keywords": ["ui", "hud", "menu", "panel", "widget", "button", "slider", "grid", "preview-3d", "turntable", "interop", "rpc", "pubsub", "topic", "dependencies", "http", "websocket", "telemetry", "network", "jobs", "coroutine", "cooperative", "scheduler", "quota", "devtools", "f8", "hot-reload", "repl", "refresh", "nvforever://", "add-source", "fnvtool", "package", "game-files"],
        "gotchas": [
            "net.localhost and net.http are strictly off by default even after enabling a mod, support http:///ws:// only (no HTTPS/WSS or redirects), and require exact [network].allow_hosts entries.",
            "In --codemod-dev, file edits hot-reload in <100 ms preserving storage, while external codemods.ini/package swaps apply via Refresh code mods (or Refresh_Key).",
            "Always run fnvtool codemod check --game-files (or package) before publishing to verify zero official game files slipped in.",
        ],
    },
    {
        "slug": "forge-studio",
        "kb_section": "2.9",
        "title": "Forge Studio Live World Editor",
        "category": "editor",
        "min_api": "0.3.1",
        "runtimes": ["luau"],
        "capabilities": ["events", "game.read", "game.write", "world.build", "content.define", "vehicles.control", "ai.control", "weather.write", "interop.call", "physics.write"],
        "luau_modules": ["world_builder", "content", "surface_weather", "mod_interop", "vehicles", "ai"],
        "wit_interfaces": ["world-builder", "world-builder-ext", "content", "mod-interop"],
        "examples": ["forge-studio", "live-layout"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/api-0.3.md", "examples/codemods/forge-studio/README.md", "examples/codemods/live-layout/codemod.toml"],
        "keywords": ["forge", "studio", "editor", "live", "layout", "place", "snap", "gizmo", "axis", "prefab", "array", "room", "portal", "playtest", "export", "zip", "project", "inspector", "edit-mode"],
        "gotchas": [
            "Always edit on a disposable single-player test save; modifying placed game references affects the live world.",
            "Build ZIP writes a standalone staged package under Forge/Exports; keep it separate from the author package (same mod ID).",
            "The editor communicates with the owning Luau mod via the engine's :live-layout interop endpoint (requires interop.call).",
        ],
    },
    {
        "slug": "equipment-weapon-mods",
        "kb_section": "2.10",
        "title": "Per-Instance Equipment, Weapon Attachments, Foregrip IK & Custom Optics (0.6)",
        "category": "gameplay",
        "min_api": "0.6",
        "runtimes": ["luau", "wasm"],
        "capabilities": ["game.read", "game.write", "anim.play", "vfx.draw", "render.rtt", "events", "save"],
        "luau_modules": ["equipment", "scene", "nvf.scene"],
        "wit_interfaces": ["equipment", "scene"],
        "examples": ["modular-equipment", "dual-render-scope"],
        "docs": ["docs/codemods/KNOWLEDGE-BASE.md", "docs/codemods/api-0.5.md", "docs/codemods/optic-detection.md"],
        "keywords": ["equipment", "weapon", "attachment", "attachments", "foregrip", "grip", "ik", "optic", "scope", "suppressor", "muzzle", "magazine", "loadout", "workbench", "modular", "instance", "identity", "sight-fov", "spread", "recoil", "damage", "0.6"],
        "gotchas": [
            "equipment.identity, equipment.set, and equipment.clear require api >= '0.6' and all three capabilities: game.read, game.write, and anim.play.",
            "Mount poses (optic and grip) use weapon NIF local coordinates (+X forward down the barrel, +Y up, +Z right); grip places the first-person left support hand via two-bone IK while leaving firing hand and gun undisturbed.",
            "Loadouts bind to the exact inventory item instance UUID and native mod mask, clearing automatically when the item changes or is unequipped.",
        ],
    },
]

# Goal-to-API synonym expansion for recommend_apis_for_goal.
GOAL_SYNONYMS: dict[str, list[str]] = {
    "thermal": ["render.rtt", "render.shader", "set_camera_vision", "mod_heat", "depth-visor"],
    "nvg": ["render.rtt", "set_camera_vision", "night_vision", "exposure"],
    "night": ["render.rtt", "set_camera_vision", "night_vision", "exposure"],
    "scope": ["render.rtt", "render.shader", "viewmodel:ScopeLens", "set_suppress_vanilla_scope", "player_view", "optic", "dual-render-scope"],
    "optic": ["render.rtt", "ScopeLens", "LensMount", "dual-render-scope", "optic", "fov_deg", "scene.bind"],
    "dual-render": ["dual-render-scope", "render.rtt", "optic", "scene.model", "scene.bind"],
    "scene": ["game.read", "render.rtt", "scene.model", "scene.node", "scene.bind", "scene.raycast"],
    "equipment": ["equipment", "equipment.identity", "equipment.set", "equipment.clear", "modular-equipment", "game.read", "game.write", "anim.play"],
    "foregrip": ["equipment", "equipment.set", "grip", "foregrip", "modular-equipment", "game.read", "game.write", "anim.play"],
    "grip": ["equipment", "equipment.set", "grip", "foregrip", "modular-equipment", "game.read", "game.write", "anim.play"],
    "attachment": ["equipment", "equipment.set", "optic", "grip", "modular-equipment", "scene.bind", "game.read", "game.write", "anim.play"],
    "attachments": ["equipment", "equipment.set", "optic", "grip", "modular-equipment", "scene.bind", "game.read", "game.write", "anim.play"],
    "loadout": ["equipment", "equipment.set", "equipment.identity", "modular-equipment", "game.read", "game.write", "anim.play"],
    "modular": ["equipment", "equipment.set", "modular-equipment", "workbench", "game.read", "game.write", "anim.play"],
    "workbench": ["equipment", "modular-equipment", "ui.menus", "game.read", "game.write", "anim.play"],
    "sight-fov": ["equipment", "equipment.set", "modular-equipment", "game.read", "game.write", "anim.play"],
    "jobs": ["jobs", "coroutine", "scheduler", "spawn", "work_quota"],
    "coroutine": ["jobs", "scheduler", "spawn", "yield"],
    "zombie": ["world.build", "ai.control", "content.define", "hud_overlay", "bunker-rounds"],
    "wave": ["world.build", "ai.control", "content.define", "hud_overlay", "bunker-rounds"],
    "arena": ["world.build", "bake_navmesh_region", "define_interior_cell", "bunker-rounds"],
    "dungeon": ["world.build", "define_interior_cell", "register_door_portal", "bake_navmesh_region"],
    "companion": ["ai.control", "content.define", "dialogue.write", "set_companion", "wasteland-companion"],
    "voice": ["play_voice_with_lip", "rhubarb", "audio.play", "anim.rig", "dialogue"],
    "lip": ["play_voice_with_lip", "rhubarb", "set_rig_morph", "anim.rig"],
    "rain": ["surface_weather", "weather.write", "interop.call", "surface-weather-demo"],
    "flood": ["surface_weather", "weather.write", "interop.call", "flood", "pooling"],
    "puddle": ["surface_weather", "weather.write", "pooling", "impulse", "global-wetness"],
    "snow": ["surface_weather", "weather.write", "snow", "snow_amount"],
    "car": ["vehicles.control", "define_vehicle", "wasteland-buggy"],
    "vehicle": ["vehicles.control", "define_vehicle", "wasteland-buggy"],
    "buggy": ["vehicles.control", "define_vehicle", "wasteland-buggy"],
    "radio": ["audio.radio", "register_radio_station", "queue_radio_dj_line"],
    "music": ["audio.radio", "set_music_stems", "audio.play", "set_music_layer"],
    "helmet": ["audio.control", "world.sim", "raycast_batch", "dynamic-acoustics-helmet"],
    "muffle": ["audio.control", "set_muffle", "raycast_batch", "dynamic-acoustics-helmet"],
    "reverb": ["world.sim", "set_reverb_zone", "set_listener_override", "audio.control"],
    "parkour": ["physics.write", "find_ledge", "attach_tether", "anim.movement", "motion-freerun"],
    "grapple": ["physics.write", "attach_tether", "vfx.set_rope", "grapple-swing"],
    "vats": ["combat.vats", "register_vats_part", "attach_rig_proxy"],
    "cutscene": ["camera.cinematic", "play_cutscene"],
    "destructible": ["world.destruct", "register_destructible", "fracture_prop"],
    "break": ["world.destruct", "register_destructible", "fracture_prop"],
    "http": ["net.http", "net.localhost", "external_bridge"],
    "websocket": ["net.http", "net.localhost", "external_bridge"],
    "forge": ["forge-studio", "live-layout", "world.build", "content.define"],
    "menu": ["ui.menus", "create_panel", "upsert_widget", "cyberware-loadout-ui"],
    "hud": ["ui.overlay", "hud_overlay", "draw_text", "draw_bar"],
    "coop": ["net.sync", "coop_net", "broadcast"],
}


def capabilities_for_api(api: str) -> set[str]:
    allowed: set[str] = set()
    for version in API_VERSIONS[: API_VERSIONS.index(api) + 1]:
        allowed.update(CAPABILITIES_BY_API[version])
    return allowed


def _is_valid_allow_host_entry(raw: str) -> bool:
    if not isinstance(raw, str) or not raw or len(raw) > 255:
        return False
    if "*" in raw or "://" in raw:
        return False
    if any(ch.isspace() or ord(ch) < 32 or ch in "/?#@\\" for ch in raw):
        return False
    if raw.startswith("["):
        end_bracket = raw.find("]")
        if end_bracket <= 1 or not raw[end_bracket + 1 :].startswith(":"):
            return False
        ipv6_part = raw[1:end_bracket]
        port_str = raw[end_bracket + 2 :]
        try:
            ipaddress.IPv6Address(ipv6_part)
        except ValueError:
            return False
    else:
        if ":" not in raw:
            return False
        host, port_str = raw.rsplit(":", 1)
        if not host or ":" in host or "[" in host or "]" in host:
            return False
        lower = host.lower()
        try:
            ipaddress.IPv4Address(lower)
        except ValueError:
            if lower.startswith(".") or lower.endswith(".") or ".." in lower:
                return False
            if not all(HOST_LABEL_RE.match(lbl) for lbl in lower.split(".")):
                return False
    if not port_str.isdigit():
        return False
    port = int(port_str)
    return 1 <= port <= 65535


def _wit_summary(path: pathlib.Path, repo_root: pathlib.Path) -> dict[str, Any]:
    text = path.read_text(encoding="utf-8")
    pkg_match = re.search(r"^\s*package\s+([^;\s]+)\s*;", text, re.MULTILINE)
    interfaces: list[dict[str, Any]] = []
    worlds: list[str] = []

    current_iface: dict[str, Any] | None = None
    brace_depth = 0
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("//"):
            continue
        if current_iface is None:
            m_iface = re.match(r"^interface\s+([a-z0-9-]+)\s*\{", stripped)
            if m_iface:
                current_iface = {"name": m_iface.group(1), "functions": []}
                brace_depth = stripped.count("{") - stripped.count("}")
                if brace_depth <= 0:
                    interfaces.append(current_iface)
                    current_iface = None
                continue
            m_world = re.match(r"^world\s+([a-z0-9-]+)\s*\{", stripped)
            if m_world:
                worlds.append(m_world.group(1))
        else:
            m_fn = re.match(r"^([a-z0-9-]+)\s*:\s*func\b", stripped)
            if m_fn:
                current_iface["functions"].append(m_fn.group(1))
            brace_depth += stripped.count("{") - stripped.count("}")
            if brace_depth <= 0:
                interfaces.append(current_iface)
                current_iface = None

    rel = path.relative_to(repo_root).as_posix()
    return {
        "path": rel,
        "package": pkg_match.group(1) if pkg_match else None,
        "interfaces": interfaces,
        "worlds": worlds,
    }


def tool_list_wit_interfaces(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    version_filter = args.get("version")
    version_map: dict[str, list[str]] = {
        "0.1": ["schemas/codemod/wit/world.wit"],
        "0.2": ["schemas/codemod/wit-v02/world.wit"],
        "0.3": ["schemas/codemod/wit-v03/world.wit"],
        "0.3.1": ["schemas/codemod/wit-v03/world.wit", "schemas/codemod/wit-v031/world.wit"],
        "0.4": ["schemas/codemod/wit-v04/world.wit"],
        "0.4.1": ["schemas/codemod/wit-v04/world.wit"],
        "0.5": ["schemas/codemod/wit-v04/world.wit", "schemas/codemod/wit-v05/world.wit"],
        "0.6": [
            "schemas/codemod/wit-v04/world.wit",
            "schemas/codemod/wit-v05/world.wit",
            "schemas/codemod/wit-v06/world.wit",
        ],
    }
    if version_filter is not None:
        if version_filter not in version_map:
            return {
                "error": f"Unsupported version {version_filter!r}; expected one of {', '.join(API_VERSIONS)}."
            }
        targets = [(version_filter, repo_root / rel) for rel in version_map[version_filter]]
    else:
        targets = [
            (ver, repo_root / rel)
            for ver, rels in version_map.items()
            for rel in rels
        ]

    results = []
    for ver, path in targets:
        if path.is_file():
            entry = _wit_summary(path, repo_root)
            entry["api_version"] = ver
            if ver in WIT_V03_APIS:
                for interface in entry["interfaces"]:
                    if interface["name"] == "render-fx":
                        interface["function_requirements"] = {
                            name: {"min_api": "0.3.1", "permission": "render.shader"}
                            for name in POST_SHADER_MEMBERS
                            if name in interface["functions"]
                        }
            results.append(entry)
    return {"wit_files": results}


def _resolve_allowlisted_path(
    rel_path: str, repo_root: pathlib.Path = REPO_ROOT
) -> pathlib.Path:
    if not isinstance(rel_path, str) or not rel_path.strip():
        raise ValueError("path must be a non-empty relative path string")
    if "\x00" in rel_path or rel_path.startswith("/") or rel_path.startswith("\\"):
        raise ValueError("absolute paths and null bytes are not allowed")
    norm = rel_path.replace("\\", "/")
    if ".." in pathlib.PurePosixPath(norm).parts:
        raise ValueError("path traversal ('..') is not allowed")
    if not (
        norm in ALLOWED_DOC_EXACT
        or any(norm.startswith(prefix) for prefix in ALLOWED_DOC_PREFIXES)
    ):
        raise ValueError(
            f"path {norm!r} is outside the allowlisted codemod documentation and WIT directories"
        )
    root_resolved = repo_root.resolve()
    candidate = (root_resolved / norm).resolve()
    try:
        candidate.relative_to(root_resolved)
    except ValueError as exc:
        raise ValueError("resolved path escapes repository root") from exc
    if not candidate.is_file():
        raise FileNotFoundError(f"file not found: {norm}")
    return candidate


def tool_read_codemod_doc(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    rel_path = args.get("path", "")
    path = _resolve_allowlisted_path(rel_path, repo_root)
    text = path.read_text(encoding="utf-8")
    max_chars = args.get("max_chars")
    truncated = False
    if isinstance(max_chars, int) and max_chars > 0 and len(text) > max_chars:
        text = text[:max_chars]
        truncated = True
    return {
        "path": path.relative_to(repo_root.resolve()).as_posix(),
        "content": text,
        "truncated": truncated,
    }


def tool_validate_mod_manifest(args: dict[str, Any]) -> dict[str, Any]:
    manifest_text = args.get("manifest_toml")
    if not isinstance(manifest_text, str):
        return {"valid": False, "errors": ["manifest_toml must be a string"], "warnings": []}

    errors: list[str] = []
    warnings: list[str] = []
    try:
        data = tomllib.loads(manifest_text)
    except tomllib.TOMLDecodeError as exc:
        return {"valid": False, "errors": [f"TOML parse error: {exc}"], "warnings": []}

    required_str = ("id", "name", "version", "api", "license", "description")
    for field in required_str:
        val = data.get(field)
        if not isinstance(val, str) or not val.strip():
            errors.append(f"missing or empty required string field '{field}'")

    mod_id = data.get("id")
    if isinstance(mod_id, str) and mod_id.strip() and not MOD_ID_RE.match(mod_id):
        errors.append(f"invalid id {mod_id!r}: must match ^[a-z0-9-]{{3,40}}$")

    version = data.get("version")
    if isinstance(version, str) and version.strip() and not SEMVER_RE.match(version):
        errors.append(f"invalid semver version {version!r}")

    api = data.get("api")
    if isinstance(api, str) and api not in API_VERSIONS:
        errors.append(f"unsupported api {api!r}; expected one of {', '.join(API_VERSIONS)}")

    authors = data.get("authors")
    if not isinstance(authors, list) or not authors or not all(
        isinstance(a, str) and a.strip() for a in authors
    ):
        errors.append("authors must be a non-empty list of strings")

    fn_prefix = data.get("function-prefix")
    if not isinstance(fn_prefix, str) or not FN_PREFIX_RE.match(fn_prefix):
        errors.append(
            "missing or invalid function-prefix: must be a non-empty ASCII script identifier matching ^[A-Za-z_][A-Za-z0-9_]*$"
        )

    runtime = data.get("runtime", "wasm")
    if runtime not in ("wasm", "luau", "script-host"):
        errors.append(
            f"unsupported runtime {runtime!r}; expected 'wasm', 'luau', or 'script-host'"
        )
    elif runtime == "wasm":
        comp = data.get("component")
        if not isinstance(comp, str) or not comp.endswith(".wasm"):
            errors.append("wasm runtime requires component = '<name>.wasm'")
    else:
        scripts = data.get("scripts")
        if not isinstance(scripts, list) or not scripts or not all(
            isinstance(s, str) and s.strip() for s in scripts
        ):
            errors.append(f"runtime {runtime!r} requires a non-empty 'scripts' list")
        else:
            bad_ext = [s for s in scripts if not s.endswith((".luau", ".lua"))]
            if bad_ext:
                errors.append(
                    f"Luau script host only supports .luau/.lua scripts (got: {', '.join(bad_ext)})"
                )

    perms = data.get("permissions", [])
    if not isinstance(perms, list) or not all(isinstance(p, str) for p in perms):
        errors.append("permissions must be a list of capability token strings")
    elif isinstance(api, str) and api in API_VERSIONS:
        allowed = capabilities_for_api(api)
        for token in perms:
            if token in RESERVED_CAPABILITIES and api in WIT_V03_APIS:
                errors.append(f"capability token {token!r} is reserved and not available")
            elif token not in KNOWN_CAPABILITIES:
                errors.append(f"unknown capability token {token!r}")
            elif token not in allowed:
                errors.append(f"capability token {token!r} is not available in api = {api!r}")
            elif runtime in ("luau", "script-host") and token in MOTION_TIER_TOKENS:
                errors.append(
                    f"motion-tier permission {token!r} requires runtime = 'wasm' (compiled component)"
                )

    script_perms = data.get("script-permissions")
    if script_perms is not None:
        if not isinstance(script_perms, list) or not all(isinstance(p, str) for p in script_perms):
            errors.append("script-permissions must be a list of capability token strings")
        elif runtime == "wasm":
            errors.append("script-permissions is only valid for Luau script-host mods")
        elif isinstance(api, str) and api in API_VERSIONS:
            allowed = capabilities_for_api(api)
            granted = set(perms) if isinstance(perms, list) else set()
            for token in script_perms:
                if token in RESERVED_CAPABILITIES and api in WIT_V03_APIS:
                    errors.append(
                        f"script-permissions token {token!r} is reserved and not available"
                    )
                elif token not in KNOWN_CAPABILITIES:
                    errors.append(f"unknown script-permissions token {token!r}")
                elif token not in allowed:
                    errors.append(
                        f"script-permissions token {token!r} is not available in api = {api!r}"
                    )
                elif token in MOTION_TIER_TOKENS:
                    errors.append(
                        f"motion-tier permission {token!r} requires runtime = 'wasm' (compiled component)"
                    )
                elif token not in granted:
                    errors.append(
                        f"script-permissions token {token!r} is not declared in permissions"
                    )

    deps = data.get("dependencies")
    if deps is not None:
        if not isinstance(deps, dict):
            errors.append("[dependencies] must be a TOML table")
        elif api not in WIT_V03_APIS:
            errors.append("[dependencies] requires API 0.3 or later")
        else:
            for dep_id in deps:
                if dep_id == mod_id:
                    errors.append(f"mod {mod_id!r} cannot depend on itself")

    network = data.get("network")
    if network is not None:
        if not isinstance(network, dict):
            errors.append("[network] must be a TOML table")
        else:
            allow_hosts = network.get("allow_hosts", network.get("allow-hosts"))
            if allow_hosts is not None:
                if not isinstance(allow_hosts, list) or not all(
                    isinstance(h, str) for h in allow_hosts
                ):
                    errors.append("[network].allow_hosts must be a list of 'host:port' strings")
                elif len(allow_hosts) > 32:
                    errors.append("[network].allow_hosts may list at most 32 entries")
                else:
                    for entry in allow_hosts:
                        if not _is_valid_allow_host_entry(entry):
                            errors.append(
                                f"invalid [network].allow_hosts entry {entry!r}: must be bare host:port without wildcards, schemes, or paths"
                            )

    if isinstance(perms, list) and any(t in ("net.localhost", "net.http") for t in perms):
        allow_hosts = (
            network.get("allow_hosts", network.get("allow-hosts"))
            if isinstance(network, dict)
            else None
        )
        if not allow_hosts:
            warnings.append(
                "external-bridge tokens (net.localhost/net.http) require [network].allow_hosts and remain off by default until approved by the player"
            )

    packaged_files = args.get("files", [])
    if isinstance(packaged_files, list):
        for rel in packaged_files:
            if not isinstance(rel, str):
                continue
            ext = pathlib.PurePosixPath(rel.replace("\\", "/")).suffix.lower()
            if ext in FORBIDDEN_EXTENSIONS:
                errors.append(
                    f"forbidden game-data/binary file extension {ext!r} in {rel!r} (game-data-guard.yml)"
                )

    return {
        "valid": len(errors) == 0,
        "errors": errors,
        "warnings": warnings,
        "parsed": {
            "id": data.get("id"),
            "version": data.get("version"),
            "api": data.get("api"),
            "runtime": runtime,
            "permissions": perms if isinstance(perms, list) else [],
        },
    }


def tool_scaffold_codemod(args: dict[str, Any]) -> dict[str, Any]:
    mod_id = args.get("id", "sample-mod")
    name = args.get("name", "Sample Code Mod")
    api = args.get("api", "0.3")
    lang = args.get("lang", "luau")

    if not isinstance(mod_id, str) or not MOD_ID_RE.match(mod_id):
        raise ValueError("id must match ^[a-z0-9-]{3,40}$")
    if api not in API_VERSIONS:
        raise ValueError(f"api must be one of {', '.join(API_VERSIONS)}")
    if lang not in ("luau", "rust"):
        raise ValueError("lang must be 'luau' or 'rust'")

    fn_prefix = "".join(part.capitalize() for part in mod_id.split("-")) + "_"
    permissions = ["events"]
    if api in WIT_V03_APIS:
        permissions.append("ui.menus")
    perms_toml = ", ".join(f'"{p}"' for p in permissions)

    files: dict[str, str] = {}
    if lang == "luau":
        files["codemod.toml"] = (
            f'id = "{mod_id}"\n'
            f'name = "{name}"\n'
            f'version = "0.1.0"\n'
            f'api = "{api}"\n'
            f'runtime = "luau"\n'
            f'scripts = ["main.luau"]\n'
            f'authors = ["Author Name"]\n'
            f'license = "MIT OR Apache-2.0"\n'
            f'description = "Clean-room starter code mod for NVForever API {api}."\n'
            f'function-prefix = "{fn_prefix}"\n'
            f'permissions = [{perms_toml}]\n'
            f'script-permissions = [{perms_toml}]\n'
        )
        extra_v03 = (
            "\nfunction on_event_v03(kind, data)\n"
            '    log.info("v03 event: " .. tostring(kind))\n'
            "end\n"
            if api in WIT_V03_APIS
            else ""
        )
        extra_v04 = (
            "\nfunction on_event_v04(event)\n"
            '    log.info("v04 event: " .. tostring(event and event.kind))\n'
            "end\n"
            if api in WIT_V04_APIS
            else ""
        )
        files["main.luau"] = (
            "function on_init()\n"
            '    events.subscribe("game-loaded", nil, nil)\n'
            f'    log.info("{mod_id} initialized (API {api})")\n'
            "end\n"
            "\n"
            "function on_event(kind, _data)\n"
            '    if kind == "game-loaded" then\n'
            f'        log.info("{mod_id}: game loaded")\n'
            "    end\n"
            "end\n"
            + extra_v03
            + extra_v04
        )
    else:
        crate_name = mod_id.replace("-", "_")
        files["codemod.toml"] = (
            f'id = "{mod_id}"\n'
            f'name = "{name}"\n'
            f'version = "0.1.0"\n'
            f'api = "{api}"\n'
            f'runtime = "wasm"\n'
            f'component = "mod.wasm"\n'
            f'authors = ["Author Name"]\n'
            f'license = "MIT OR Apache-2.0"\n'
            f'description = "Clean-room Rust starter code mod for NVForever API {api}."\n'
            f'function-prefix = "{fn_prefix}"\n'
            f'permissions = [{perms_toml}]\n'
        )
        sdk_features = (
            ', features = ["v06"]'
            if api in WIT_V06_APIS
            else (', features = ["v05"]' if api in WIT_V05_APIS else "")
        )
        files["Cargo.toml"] = (
            "[package]\n"
            f'name = "{crate_name}"\n'
            'version = "0.1.0"\n'
            'edition = "2021"\n'
            "\n"
            "[lib]\n"
            'crate-type = ["cdylib"]\n'
            "\n"
            "[dependencies]\n"
            f'nvforever-codemod = {{ path = "sdk/nvforever-codemod"{sdk_features} }}\n'
        )
        if api == "0.1":
            trait_import = "use nvforever_codemod::{events, export_codemod, log, CodeMod, Event};"
            impl_body = (
                "impl CodeMod for StarterMod {\n"
                "    fn init() -> Result<(), String> {\n"
                "        events::subscribe(events::Filter {\n"
                "            kind: events::Kind::GameLoaded,\n"
                "            subject: None,\n"
                "            form: None,\n"
                "        }).map_err(|e| e.message)\n"
                "    }\n"
                "    fn on_event(event: Event) {\n"
                "        if let Event::GameLoaded = event {\n"
                f'            log::write(log::Level::Info, "{mod_id} loaded");\n'
                "        }\n"
                "    }\n"
                "}\n\nexport_codemod!(StarterMod);\n"
            )
        elif api == "0.2":
            trait_import = "use nvforever_codemod::{export_codemod_v02, v02::CodeModV02};"
            impl_body = (
                "impl CodeModV02 for StarterMod {\n"
                "    fn init() -> Result<(), String> {\n"
                "        Ok(())\n"
                "    }\n"
                "}\n\nexport_codemod_v02!(StarterMod);\n"
            )
        elif api in WIT_V06_APIS:
            trait_import = "use nvforever_codemod::{export_codemod_v04, v06::CodeModV04};"
            impl_body = (
                "// API 0.6 uses the v04 lifecycle with nvforever_codemod::v06::{equipment, scene} and nvforever_codemod::jobs.\n"
                "impl CodeModV04 for StarterMod {\n"
                "    fn init() -> Result<(), String> {\n"
                "        Ok(())\n"
                "    }\n"
                "}\n\nexport_codemod_v04!(StarterMod);\n"
            )
        elif api in WIT_V05_APIS:
            trait_import = "use nvforever_codemod::{export_codemod_v04, v05::CodeModV04};"
            impl_body = (
                "// API 0.5 uses the v04 lifecycle with nvforever_codemod::v05::scene and nvforever_codemod::jobs.\n"
                "impl CodeModV04 for StarterMod {\n"
                "    fn init() -> Result<(), String> {\n"
                "        Ok(())\n"
                "    }\n"
                "}\n\nexport_codemod_v04!(StarterMod);\n"
            )
        elif api in WIT_V04_APIS:
            trait_import = "use nvforever_codemod::{export_codemod_v04, v04::CodeModV04};"
            impl_body = (
                "impl CodeModV04 for StarterMod {\n"
                "    fn init() -> Result<(), String> {\n"
                "        Ok(())\n"
                "    }\n"
                "}\n\nexport_codemod_v04!(StarterMod);\n"
            )
        else:
            trait_import = "use nvforever_codemod::{export_codemod_v03, v03::CodeModV03};"
            impl_body = (
                "impl CodeModV03 for StarterMod {\n"
                "    fn init() -> Result<(), String> {\n"
                "        Ok(())\n"
                "    }\n"
                "}\n\nexport_codemod_v03!(StarterMod);\n"
            )
        files["src/lib.rs"] = f"{trait_import}\n\nstruct StarterMod;\n\n{impl_body}"

    return {"id": mod_id, "api": api, "lang": lang, "files": files}


def _parse_capabilities_rs(repo_root: pathlib.Path) -> list[dict[str, Any]]:
    """Extract live capability descriptors from crates/fnv-codemod/src/capabilities.rs."""
    cap_file = repo_root / "crates/fnv-codemod/src/capabilities.rs"
    if cap_file.is_file():
        text = cap_file.read_text(encoding="utf-8")
        # Extract the CAPABILITIES slice body.
        m_slice = re.search(
            r"pub const CAPABILITIES:\s*&\[CapabilityDescriptor\]\s*=\s*&\[(.*?)\];",
            text,
            re.DOTALL,
        )
        if m_slice:
            body = m_slice.group(1)
            version_map = {
                "v01": "0.1",
                "v02": "0.2",
                "v03": "0.3",
                "v031": "0.3.1",
                "v04": "0.4",
                "V01": "0.1",
                "V02": "0.2",
                "V03": "0.3",
                "V031": "0.3.1",
                "V04": "0.4",
            }
            entries: list[tuple[int, dict[str, Any]]] = []
            fn_pattern = re.compile(
                r'(v0[1234]|v031)\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,\s*&\[(.*?)\]\s*,?\s*\)',
                re.DOTALL,
            )
            for m in fn_pattern.finditer(body):
                ifaces = re.findall(r'"([^"]+)"', m.group(4))
                token = m.group(2)
                entries.append(
                    (
                        m.start(),
                        {
                            "token": token,
                            "since": version_map[m.group(1)],
                            "label": m.group(3),
                            "interfaces": ifaces,
                            "motion_tier_wasm_only": token in MOTION_TIER_TOKENS,
                        },
                    )
                )
            struct_pattern = re.compile(
                r'CapabilityDescriptor\s*\{\s*token:\s*"([^"]+)"\s*,\s*since:\s*ApiVersion::(V0[1234]|V031)\s*,\s*label:\s*"([^"]+)"\s*,\s*interfaces:\s*&\[(.*?)\]\s*,?\s*\}',
                re.DOTALL,
            )
            for m in struct_pattern.finditer(body):
                ifaces = re.findall(r'"([^"]+)"', m.group(4))
                token = m.group(1)
                entries.append(
                    (
                        m.start(),
                        {
                            "token": token,
                            "since": version_map[m.group(2)],
                            "label": m.group(3),
                            "interfaces": ifaces,
                            "motion_tier_wasm_only": token in MOTION_TIER_TOKENS,
                        },
                    )
                )
            if entries:
                entries.sort(key=lambda item: item[0])
                return [item[1] for item in entries]

    # Fallback when running outside a full checkout.
    fallback = []
    for ver in API_VERSIONS:
        for tok in sorted(CAPABILITIES_BY_API[ver]):
            fallback.append(
                {
                    "token": tok,
                    "since": ver,
                    "label": tok,
                    "interfaces": [],
                    "motion_tier_wasm_only": tok in MOTION_TIER_TOKENS,
                }
            )
    return fallback


def tool_list_capabilities(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    api_filter = args.get("api")
    if api_filter is not None and api_filter not in API_VERSIONS:
        return {
            "error": f"Unsupported api {api_filter!r}; expected one of {', '.join(API_VERSIONS)}."
        }
    query = (args.get("query") or "").strip().lower()
    motion_only = bool(args.get("motion_tier_only", False))

    caps = _parse_capabilities_rs(repo_root)
    allowed_set = capabilities_for_api(api_filter) if api_filter else None

    filtered = []
    for c in caps:
        if allowed_set is not None and c["token"] not in allowed_set:
            continue
        if motion_only and not c["motion_tier_wasm_only"]:
            continue
        if query:
            haystack = " ".join(
                [c["token"], c["label"], c["since"], " ".join(c["interfaces"])]
            ).lower()
            if query not in haystack:
                continue
        filtered.append(c)

    return {
        "api_filter": api_filter,
        "count": len(filtered),
        "capabilities": filtered,
    }


def _parse_luau_declarations(repo_root: pathlib.Path) -> list[dict[str, Any]]:
    """Parse crates/fnv-codemod/assets/nvforever.d.luau into structured symbols."""
    decl_path = repo_root / "crates/fnv-codemod/assets/nvforever.d.luau"
    if not decl_path.is_file():
        return []
    lines = decl_path.read_text(encoding="utf-8").splitlines()
    items: list[dict[str, Any]] = []

    pending_comments: list[str] = []
    in_declare: str | None = None
    declare_depth = 0
    sub_module: str | None = None
    sub_depth = 0
    in_multiline_type: dict[str, Any] | None = None
    type_brace_depth = 0

    for idx, raw in enumerate(lines, start=1):
        stripped = raw.strip()

        if in_multiline_type is not None:
            in_multiline_type["lines"].append(stripped)
            type_brace_depth += stripped.count("{") - stripped.count("}")
            if type_brace_depth <= 0 and not stripped.endswith("|"):
                items.append(
                    {
                        "kind": "type",
                        "module": "types",
                        "symbol": in_multiline_type["name"],
                        "signature": " ".join(in_multiline_type["lines"]),
                        "line": in_multiline_type["line"],
                        "doc": in_multiline_type["doc"],
                    }
                )
                in_multiline_type = None
            continue

        if not stripped:
            pending_comments.clear()
            continue

        if stripped.startswith("--"):
            comment = stripped.lstrip("-").strip()
            if comment and not comment.startswith("!strict") and not comment.startswith("==="):
                pending_comments.append(comment)
            continue

        if in_declare is None:
            m_alias = re.match(r"^declare\s+([A-Za-z0-9_]+)\s*:\s*typeof\(([^)]+)\)", stripped)
            if m_alias:
                items.append(
                    {
                        "kind": "alias",
                        "module": m_alias.group(1),
                        "symbol": m_alias.group(1),
                        "signature": stripped,
                        "line": idx,
                        "doc": " ".join(pending_comments),
                    }
                )
                pending_comments.clear()
                continue

            m_decl = re.match(r"^declare\s+([A-Za-z0-9_]+)\s*:\s*\{", stripped)
            if m_decl:
                in_declare = m_decl.group(1)
                declare_depth = stripped.count("{") - stripped.count("}")
                sub_module = None
                sub_depth = 0
                pending_comments.clear()
                if declare_depth <= 0:
                    in_declare = None
                continue

            m_type = re.match(r"^(?:export\s+)?type\s+([A-Za-z0-9_]+)\s*=\s*(.*)$", stripped)
            if m_type:
                name = m_type.group(1)
                rhs = m_type.group(2)
                doc = " ".join(pending_comments)
                pending_comments.clear()
                if rhs.count("{") > rhs.count("}") or rhs == "" or rhs.endswith("|"):
                    in_multiline_type = {
                        "name": name,
                        "lines": [stripped],
                        "line": idx,
                        "doc": doc,
                    }
                    type_brace_depth = stripped.count("{") - stripped.count("}")
                else:
                    items.append(
                        {
                            "kind": "type",
                            "module": "types",
                            "symbol": name,
                            "signature": stripped,
                            "line": idx,
                            "doc": doc,
                        }
                    )
                continue
            pending_comments.clear()
            continue

        # Inside a `declare <module>: { ... }` block.
        delta = stripped.count("{") - stripped.count("}")

        if in_declare == "nvf" and sub_module is None:
            m_sub = re.match(r"^([A-Za-z0-9_]+)\s*:\s*\{", stripped)
            if m_sub:
                sub_module = f"nvf.{m_sub.group(1)}"
                sub_depth = delta
                declare_depth += delta
                pending_comments.clear()
                if sub_depth <= 0:
                    sub_module = None
                continue

        active_mod = sub_module or in_declare
        m_member = re.match(r"^([A-Za-z0-9_]+)\s*:\s*(.+)$", stripped)
        if m_member and (
            (sub_module is None and declare_depth == 1)
            or (sub_module is not None and sub_depth == 1)
        ):
            member_name = m_member.group(1)
            sig = m_member.group(2).rstrip(",")
            items.append(
                {
                    "kind": "function" if "->" in sig else "field",
                    "module": active_mod,
                    "symbol": f"{active_mod}.{member_name}",
                    "signature": f"{member_name}: {sig}",
                    "line": idx,
                    "doc": " ".join(pending_comments),
                }
            )
            pending_comments.clear()

        if sub_module is not None:
            sub_depth += delta
            if sub_depth <= 0:
                sub_module = None
                sub_depth = 0

        declare_depth += delta
        if declare_depth <= 0:
            in_declare = None
            declare_depth = 0
            pending_comments.clear()

    return items


def tool_lookup_luau_api(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    items = _parse_luau_declarations(repo_root)
    query = (args.get("query") or "").strip().lower()
    module_filter = (args.get("module") or "").strip().lower()
    include_types = args.get("include_types", True)
    limit = args.get("limit", 25)
    if not isinstance(limit, int) or limit < 1:
        limit = 25
    limit = min(limit, 100)

    modules_available = sorted({it["module"] for it in items if it["module"] != "types"})
    tokens = [t for t in re.split(r"[\s.]+", query) if t] if query else []

    scored: list[tuple[int, dict[str, Any]]] = []
    for it in items:
        if not include_types and it["kind"] == "type":
            continue
        if module_filter:
            mod_low = it["module"].lower()
            if mod_low != module_filter and not mod_low.startswith(module_filter + "."):
                continue
        if not tokens:
            scored.append((1, it))
            continue
        sym_low = it["symbol"].lower()
        mod_low = it["module"].lower()
        sig_low = it["signature"].lower()
        doc_low = it["doc"].lower()
        score = 0
        for tok in tokens:
            if tok == sym_low or sym_low.endswith("." + tok):
                score += 10
            elif tok in sym_low:
                score += 6
            elif tok in mod_low:
                score += 4
            elif tok in sig_low:
                score += 3
            elif tok in doc_low:
                score += 2
        if score > 0:
            scored.append((score, it))

    scored.sort(key=lambda pair: (-pair[0], pair[1]["line"]))
    matches = [pair[1] for pair in scored[:limit]]
    return {
        "query": args.get("query"),
        "module": args.get("module"),
        "total_matches": len(scored),
        "returned": len(matches),
        "modules_available": modules_available,
        "matches": matches,
    }


def _extract_kb_sections(repo_root: pathlib.Path) -> dict[str, str]:
    """Parse ### 2.X sections from docs/codemods/KNOWLEDGE-BASE.md."""
    kb_path = repo_root / "docs/codemods/KNOWLEDGE-BASE.md"
    if not kb_path.is_file():
        return {}
    sections: dict[str, str] = {}
    current_key: str | None = None
    buf: list[str] = []
    for line in kb_path.read_text(encoding="utf-8").splitlines():
        m = re.match(r"^###\s+(2\.\d+)\s+", line)
        if m:
            if current_key is not None:
                sections[current_key] = "\n".join(buf).strip()
            current_key = m.group(1)
            buf = [line]
            continue
        if current_key is not None and (line.startswith("## ") or line.startswith("### ")):
            sections[current_key] = "\n".join(buf).strip()
            current_key = None
            buf = []
            continue
        if current_key is not None:
            buf.append(line)
    if current_key is not None:
        sections[current_key] = "\n".join(buf).strip()
    return sections


def tool_list_codemod_features(args: dict[str, Any]) -> dict[str, Any]:
    category = (args.get("category") or "").strip().lower()
    api_filter = args.get("api")
    if api_filter is not None and api_filter not in API_VERSIONS:
        return {
            "error": f"Unsupported api {api_filter!r}; expected one of {', '.join(API_VERSIONS)}."
        }

    features = []
    for entry in SUBSYSTEM_CATALOG:
        if category and entry["category"] != category:
            continue
        if api_filter and API_VERSIONS.index(entry["min_api"]) > API_VERSIONS.index(api_filter):
            continue
        features.append(
            {
                "slug": entry["slug"],
                "title": entry["title"],
                "category": entry["category"],
                "min_api": entry["min_api"],
                "runtimes": entry["runtimes"],
                "capabilities": entry["capabilities"],
                "luau_modules": entry["luau_modules"],
                "wit_interfaces": entry["wit_interfaces"],
                "examples": entry["examples"],
                "docs": entry["docs"],
                "gotchas": entry["gotchas"],
            }
        )
    return {"count": len(features), "features": features}


def tool_get_feature_guide(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    topic = (args.get("topic") or "").strip().lower()
    if not topic:
        raise ValueError("topic must be a non-empty subsystem slug or keyword")

    best: dict[str, Any] | None = None
    best_score = 0
    topic_tokens = [t for t in re.split(r"[\s/_-]+", topic) if t]

    for entry in SUBSYSTEM_CATALOG:
        if entry["slug"] == topic:
            best = entry
            best_score = 100
            break
        score = 0
        title_low = entry["title"].lower()
        slug_low = entry["slug"].lower()
        kw_set = {k.lower() for k in entry["keywords"]}
        mod_set = {m.lower() for m in entry["luau_modules"]}
        for tok in topic_tokens:
            if tok in slug_low:
                score += 6
            if tok in kw_set:
                score += 5
            if tok in mod_set:
                score += 5
            if tok in title_low:
                score += 4
        if score > best_score:
            best_score = score
            best = entry

    if best is None or best_score == 0:
        available = [e["slug"] for e in SUBSYSTEM_CATALOG]
        return {
            "found": False,
            "error": f"No feature guide matched {topic!r}. Available slugs: {', '.join(available)}",
        }

    kb_sections = _extract_kb_sections(repo_root)
    return {
        "found": True,
        **{k: v for k, v in best.items() if k != "keywords"},
        "knowledge_base_markdown": kb_sections.get(best["kb_section"], ""),
    }


def _scan_examples(repo_root: pathlib.Path) -> list[dict[str, Any]]:
    ex_root = repo_root / "examples/codemods"
    if not ex_root.is_dir():
        return []
    out = []
    for folder in sorted(ex_root.iterdir(), key=lambda p: p.name):
        if not folder.is_dir():
            continue
        manifest_path = folder / "codemod.toml"
        if not manifest_path.is_file():
            continue
        try:
            data = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
        except tomllib.TOMLDecodeError:
            continue
        readme_path = folder / "README.md"
        files = sorted(
            p.relative_to(folder).as_posix()
            for p in folder.rglob("*")
            if p.is_file() and "__pycache__" not in p.parts
        )
        out.append(
            {
                "id": data.get("id", folder.name),
                "folder": folder.name,
                "path": folder.relative_to(repo_root).as_posix(),
                "name": data.get("name", folder.name),
                "version": data.get("version", ""),
                "api": data.get("api", ""),
                "runtime": data.get("runtime", "wasm"),
                "permissions": data.get("permissions", []),
                "dependencies": data.get("dependencies", {}),
                "description": data.get("description", ""),
                "has_readme": readme_path.is_file(),
                "has_assets": any(f.startswith("assets/") for f in files),
                "files": files,
            }
        )
    return out


def tool_list_examples(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    api_filter = args.get("api")
    runtime_filter = args.get("runtime")
    cap_filter = args.get("capability")
    query = (args.get("query") or "").strip().lower()

    examples = _scan_examples(repo_root)
    results = []
    for ex in examples:
        if api_filter and ex["api"] != api_filter:
            continue
        if runtime_filter and ex["runtime"] != runtime_filter:
            continue
        if cap_filter and cap_filter not in ex["permissions"]:
            continue
        if query:
            haystack = " ".join(
                [
                    ex["id"],
                    ex["name"],
                    ex["description"],
                    " ".join(ex["permissions"]),
                    " ".join(ex["files"]),
                ]
            ).lower()
            if query not in haystack:
                continue
        results.append(ex)

    return {"count": len(results), "examples": results}


def tool_get_example(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    ex_id = args.get("id", "")
    if (
        not isinstance(ex_id, str)
        or not ex_id
        or "/" in ex_id
        or "\\" in ex_id
        or ".." in ex_id
    ):
        raise ValueError("id must be a single valid example folder/mod name")

    examples = _scan_examples(repo_root)
    match = next(
        (ex for ex in examples if ex["id"] == ex_id or ex["folder"] == ex_id), None
    )
    if match is None:
        raise FileNotFoundError(f"example mod not found: {ex_id}")

    folder = repo_root / match["path"]
    manifest_text = (folder / "codemod.toml").read_text(encoding="utf-8")
    readme_text = (
        (folder / "README.md").read_text(encoding="utf-8")
        if (folder / "README.md").is_file()
        else ""
    )
    include_files = bool(args.get("include_files", False))
    max_chars = args.get("max_chars_per_file", 4000)
    if not isinstance(max_chars, int) or max_chars < 1:
        max_chars = 4000

    file_contents: dict[str, str] = {}
    if include_files:
        for rel in match["files"]:
            if rel.endswith((".luau", ".lua", ".rs", ".toml", ".py", ".md")):
                content = (folder / rel).read_text(encoding="utf-8", errors="replace")
                if len(content) > max_chars:
                    content = content[:max_chars] + "\n... [truncated]"
                file_contents[rel] = content

    payload: dict[str, Any] = {
        **match,
        "manifest_toml": manifest_text,
        "readme_markdown": readme_text,
    }
    if include_files:
        payload["file_contents"] = file_contents
    return payload


def tool_search_codemod_docs(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    query = (args.get("query") or "").strip()
    if not query:
        raise ValueError("query must be a non-empty string")
    scope = (args.get("scope") or "all").strip().lower()
    if scope not in ("all", "docs", "api", "examples"):
        raise ValueError("scope must be one of 'all', 'docs', 'api', 'examples'")
    limit = args.get("limit", 10)
    if not isinstance(limit, int) or limit < 1:
        limit = 10
    limit = min(limit, 50)

    candidates: list[pathlib.Path] = []
    if scope in ("all", "docs"):
        docs_dir = repo_root / "docs/codemods"
        if docs_dir.is_dir():
            candidates.extend(sorted(docs_dir.glob("*.md")))
            llms = docs_dir / "llms.txt"
            if llms.is_file():
                candidates.append(llms)
        design_dir = repo_root / "docs/design"
        if design_dir.is_dir():
            candidates.extend(sorted(design_dir.glob("code-mods*.md")))
    if scope in ("all", "api"):
        d_luau = repo_root / "crates/fnv-codemod/assets/nvforever.d.luau"
        if d_luau.is_file():
            candidates.append(d_luau)
        caps_rs = repo_root / "crates/fnv-codemod/src/capabilities.rs"
        if caps_rs.is_file():
            candidates.append(caps_rs)
    if scope in ("all", "examples"):
        ex_dir = repo_root / "examples/codemods"
        if ex_dir.is_dir():
            candidates.extend(sorted(ex_dir.glob("*/README.md")))

    tokens = [t.lower() for t in re.split(r"\s+", query) if t]
    phrase = query.lower()
    hits: list[dict[str, Any]] = []

    for path in candidates:
        rel = path.relative_to(repo_root).as_posix()
        text_lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
        current_section = ""
        file_hits = 0
        for lineno, line in enumerate(text_lines, start=1):
            stripped = line.strip()
            if stripped.startswith("#"):
                current_section = stripped.lstrip("#").strip()
            low = line.lower()
            matched = sum(1 for tok in tokens if tok in low)
            if matched == 0:
                continue
            score = matched * 3 + (5 if phrase in low else 0)
            if rel.endswith("KNOWLEDGE-BASE.md"):
                score += 2
            if current_section and any(tok in current_section.lower() for tok in tokens):
                score += 2
            excerpt = stripped[:220]
            hits.append(
                {
                    "path": rel,
                    "section": current_section or pathlib.PurePosixPath(rel).name,
                    "line": lineno,
                    "score": score,
                    "excerpt": excerpt,
                }
            )
            file_hits += 1
            if file_hits >= 5:
                break

    hits.sort(key=lambda h: (-h["score"], h["path"], h["line"]))
    return {
        "query": query,
        "scope": scope,
        "total_hits": len(hits),
        "results": hits[:limit],
    }


def tool_recommend_apis_for_goal(
    args: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any]:
    goal = (args.get("goal") or "").strip()
    if not goal:
        raise ValueError("goal must be a non-empty description of what you want to build")
    preferred_runtime = args.get("runtime")
    if preferred_runtime is not None and preferred_runtime not in ("luau", "wasm"):
        raise ValueError("runtime must be 'luau' or 'wasm' if provided")
    max_results = args.get("max_results", 5)
    if not isinstance(max_results, int) or max_results < 1:
        max_results = 5
    max_results = min(max_results, 15)

    raw_tokens = [t for t in re.split(r"[^a-z0-9_.-]+", goal.lower()) if t]
    expanded = list(raw_tokens)
    for tok in raw_tokens:
        if tok in GOAL_SYNONYMS:
            expanded.extend(GOAL_SYNONYMS[tok])
        for syn_key, syn_vals in GOAL_SYNONYMS.items():
            if len(syn_key) >= 4 and (tok.startswith(syn_key) or syn_key in tok):
                expanded.extend(syn_vals)
    expanded_set = set(expanded)

    # 1. Rank subsystems.
    sub_scores: list[tuple[int, dict[str, Any]]] = []
    for entry in SUBSYSTEM_CATALOG:
        score = 0
        kw_set = {k.lower() for k in entry["keywords"]}
        cap_set = {c.lower() for c in entry["capabilities"]}
        mod_set = {m.lower() for m in entry["luau_modules"]}
        ex_set = {e.lower() for e in entry["examples"]}
        title_low = entry["title"].lower()
        for tok in expanded_set:
            if tok in kw_set:
                score += 6
            if tok in cap_set or tok in mod_set or tok in ex_set:
                score += 7
            if tok in title_low:
                score += 3
        if score > 0:
            sub_scores.append((score, entry))
    sub_scores.sort(key=lambda pair: -pair[0])
    top_subs = [pair[1] for pair in sub_scores[:max_results]]

    # 2. Rank capabilities live from capabilities.rs.
    all_caps = _parse_capabilities_rs(repo_root)
    cap_scores: list[tuple[int, bool, dict[str, Any]]] = []
    sub_cap_boost = {c for s in top_subs[:2] for c in s["capabilities"]}
    for cap in all_caps:
        score = 0
        direct_match = False
        tok_low = cap["token"].lower()
        lbl_low = cap["label"].lower()
        for tok in expanded_set:
            if tok == tok_low:
                score += 10
                direct_match = True
            elif tok in tok_low:
                score += 5
                direct_match = True
            elif tok in lbl_low:
                score += 3
                direct_match = True
            elif any(tok in iface.lower() for iface in cap["interfaces"]):
                score += 4
                direct_match = True
        if cap["token"] in sub_cap_boost and direct_match:
            score += 3
        elif cap["token"] in sub_cap_boost and not direct_match:
            score += 1
        if score > 0:
            cap_scores.append((score, direct_match, cap))
    cap_scores.sort(key=lambda item: (-item[0], -int(item[1]), item[2]["token"]))
    top_caps = [item[2] for item in cap_scores[: max_results * 2]]
    direct_caps = [item[2] for item in cap_scores[: max_results * 2] if item[1]]

    # 3. Match Luau APIs via lookup_luau_api across expanded terms and top subsystem modules.
    luau_hits: dict[str, dict[str, Any]] = {}
    for tok in raw_tokens[:6] + [e for e in expanded if "_" in e or "." in e][:6]:
        res = tool_lookup_luau_api(
            {"query": tok, "include_types": False, "limit": 6}, repo_root
        )
        for m in res["matches"]:
            luau_hits.setdefault(m["symbol"], m)
    for sub in top_subs[:2]:
        for mod_name in sub["luau_modules"][:4]:
            res = tool_lookup_luau_api(
                {"module": mod_name, "include_types": False, "limit": 4}, repo_root
            )
            for m in res["matches"]:
                luau_hits.setdefault(m["symbol"], m)
    top_luau = list(luau_hits.values())[: max_results * 3]

    # 4. Match examples.
    examples = _scan_examples(repo_root)
    ex_scores: list[tuple[int, dict[str, Any]]] = []
    top_sub_examples = {ex_id for s in top_subs for ex_id in s["examples"]}
    top_cap_tokens = {c["token"] for c in top_caps}
    for ex in examples:
        score = 0
        if ex["id"] in top_sub_examples:
            score += 6
        overlap = len(set(ex["permissions"]) & top_cap_tokens)
        score += overlap * 2
        haystack = f"{ex['id']} {ex['name']} {ex['description']}".lower()
        for tok in expanded_set:
            if tok in haystack:
                score += 3
        if score > 0:
            ex_scores.append((score, ex))
    ex_scores.sort(key=lambda pair: (-pair[0], pair[1]["id"]))
    top_examples = [pair[1] for pair in ex_scores[:max_results]]

    # 5. Derive recommended API version, runtime, and warnings.
    caps_for_version = direct_caps or top_caps
    needs_motion_wasm = any(c["motion_tier_wasm_only"] for c in caps_for_version)
    min_api = "0.2"
    for c in caps_for_version:
        if API_VERSIONS.index(c["since"]) > API_VERSIONS.index(min_api):
            min_api = c["since"]
    for s in top_subs[:1]:
        if API_VERSIONS.index(s["min_api"]) > API_VERSIONS.index(min_api):
            min_api = s["min_api"]
    if any(t in goal.lower() for t in ("surface", "thermal", "nvg", "lip", "acoustics", "scope", "pipboy", "rain", "puddle", "flood")):
        if API_VERSIONS.index("0.3.1") > API_VERSIONS.index(min_api):
            min_api = "0.3.1"
    if any(t in goal.lower() for t in ("scene", "optic", "lensmount", "scopelens", "dual-render", "mesh surface", "model-bound", "2048", "cooperative", "coroutine", "job")):
        if API_VERSIONS.index("0.5") > API_VERSIONS.index(min_api):
            min_api = "0.5"
    if any(t in goal.lower() for t in ("equipment", "foregrip", "attachment", "loadout", "modular weapon", "modular-equipment", "sight-fov", "sight_fov")):
        if API_VERSIONS.index("0.6") > API_VERSIONS.index(min_api):
            min_api = "0.6"

    rec_runtime = "wasm" if needs_motion_wasm else (preferred_runtime or "luau")
    warnings: list[str] = []
    if needs_motion_wasm and preferred_runtime == "luau":
        warnings.append(
            "Matched 0.4 character motion-tier capabilities require runtime = 'wasm'; Luau scripts cannot claim anim.pose/anim.movement/physics.rig."
        )
    if any(c["token"] == "render.shader" for c in caps_for_version):
        warnings.append(
            "render.shader requires api >= '0.3.1', literal WGSL loop bounds, and separate player consent in Settings -> Code Mods."
        )
    if any(c["token"] in ("net.localhost", "net.http") for c in caps_for_version):
        warnings.append(
            "External networking requires [network].allow_hosts and separate opt-in Network access approval (off by default)."
        )

    return {
        "goal": goal,
        "recommended_api_version": min_api,
        "recommended_runtime": rec_runtime,
        "warnings": warnings,
        "subsystems": [
            {
                "slug": s["slug"],
                "title": s["title"],
                "min_api": s["min_api"],
                "luau_modules": s["luau_modules"],
                "wit_interfaces": s["wit_interfaces"],
                "gotchas": s["gotchas"],
                "docs": s["docs"],
            }
            for s in top_subs
        ],
        "recommended_capabilities": top_caps,
        "matching_luau_apis": top_luau,
        "matching_examples": [
            {
                "id": ex["id"],
                "api": ex["api"],
                "runtime": ex["runtime"],
                "permissions": ex["permissions"],
                "path": ex["path"],
                "description": ex["description"],
            }
            for ex in top_examples
        ],
    }


TOOLS_SPEC: list[dict[str, Any]] = [
    {
        "name": "list_wit_interfaces",
        "description": "List and summarize NVForever Code Mods WIT interfaces under schemas/codemod/ (0.1, 0.2, 0.3, 0.3.1, 0.4, 0.4.1, 0.5, 0.6).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "version": {
                    "type": "string",
                    "enum": list(API_VERSIONS),
                    "description": "Optional API version filter.",
                }
            },
        },
    },
    {
        "name": "read_codemod_doc",
        "description": "Read an allowlisted file under docs/codemods/, docs/design/code-mods*.md, docs/spec-notes/, schemas/codemod/, examples/codemods/, or nvforever.d.luau.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Repository-relative file path."},
                "max_chars": {"type": "integer", "description": "Optional max character count."},
            },
            "required": ["path"],
        },
    },
    {
        "name": "validate_mod_manifest",
        "description": "Validate a codemod.toml string via tomllib against NVForever API 0.1 through 0.6 schemas, capability gates, [network].allow_hosts, and game-data-guard rules.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "manifest_toml": {"type": "string", "description": "Contents of codemod.toml."},
                "files": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Optional list of packaged relative file paths to check for disallowed extensions.",
                },
            },
            "required": ["manifest_toml"],
        },
    },
    {
        "name": "scaffold_codemod",
        "description": "Return clean-room starter files for a Luau or Rust NVForever code mod (read-only JSON).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "name": {"type": "string"},
                "api": {"type": "string", "enum": list(API_VERSIONS)},
                "lang": {"type": "string", "enum": ["luau", "rust"]},
            },
        },
    },
    {
        "name": "list_codemod_features",
        "description": "List all NVForever Code Mod subsystems and feature pillars from KNOWLEDGE-BASE.md with API versions, capabilities, Luau modules, WIT interfaces, examples, and gotchas.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "category": {
                    "type": "string",
                    "description": "Optional category filter (world, gameplay, physics-motion, rendering, presentation, environment, audio, ui-tooling, editor).",
                },
                "api": {
                    "type": "string",
                    "enum": list(API_VERSIONS),
                    "description": "Optional max API version filter.",
                },
            },
        },
    },
    {
        "name": "get_feature_guide",
        "description": "Get the full structured subsystem guide and Knowledge Base section for a topic or subsystem slug (e.g., 'thermal', 'surface-weather', 'forge-studio', 'rhubarb', 'vehicles').",
        "inputSchema": {
            "type": "object",
            "properties": {
                "topic": {"type": "string", "description": "Subsystem slug or feature keyword."},
            },
            "required": ["topic"],
        },
    },
    {
        "name": "lookup_luau_api",
        "description": "Search and inspect live typed Luau declarations (modules, nvf.* 0.4 submodules, functions, types, and doc comments) from crates/fnv-codemod/assets/nvforever.d.luau.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Optional symbol name or keyword."},
                "module": {"type": "string", "description": "Optional module filter (e.g. 'surface_weather', 'render_fx', 'nvf.radio_audio')."},
                "include_types": {"type": "boolean", "description": "Include Luau type definitions (default true)."},
                "limit": {"type": "integer", "description": "Max results (1..=100, default 25)."},
            },
        },
    },
    {
        "name": "list_capabilities",
        "description": "Extract authoritative capability tokens, minimum API versions, approval labels, and unlocked WIT interfaces from crates/fnv-codemod/src/capabilities.rs.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "api": {"type": "string", "enum": list(API_VERSIONS), "description": "Optional API version filter (returns cumulative tokens available at this API)."},
                "query": {"type": "string", "description": "Optional keyword filter across token, label, or interfaces."},
                "motion_tier_only": {"type": "boolean", "description": "Only return 0.4 Wasm-only motion-tier capabilities."},
            },
        },
    },
    {
        "name": "list_examples",
        "description": "Browse all example mods under examples/codemods/ with manifest metadata, API version, runtime, permissions, files, and descriptions.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "api": {"type": "string", "enum": list(API_VERSIONS)},
                "runtime": {"type": "string", "enum": ["luau", "script-host", "wasm"]},
                "capability": {"type": "string", "description": "Filter examples requesting this capability token."},
                "query": {"type": "string", "description": "Optional keyword filter."},
            },
        },
    },
    {
        "name": "get_example",
        "description": "Inspect one example mod by ID/folder, returning its full codemod.toml, README.md, file list, and optional source file previews.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "Example mod ID or folder name (e.g. 'bunker-rounds', 'forge-studio')."},
                "include_files": {"type": "boolean", "description": "Include script/source file contents (default false)."},
                "max_chars_per_file": {"type": "integer", "description": "Max characters per file when include_files=true (default 4000)."},
            },
            "required": ["id"],
        },
    },
    {
        "name": "recommend_apis_for_goal",
        "description": "Given a natural-language mod idea (e.g., 'thermal scope', 'custom companion with voice', 'rainy flooded room'), return ranked subsystems, capabilities, Luau APIs, examples, and warnings.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "goal": {"type": "string", "description": "Natural-language description of the mod feature or goal."},
                "runtime": {"type": "string", "enum": ["luau", "wasm"], "description": "Optional preferred runtime."},
                "max_results": {"type": "integer", "description": "Max items per section (default 5)."},
            },
            "required": ["goal"],
        },
    },
    {
        "name": "search_codemod_docs",
        "description": "Full-text search across KNOWLEDGE-BASE.md, docs/codemods/*.md, docs/design/code-mods*.md, nvforever.d.luau, and example READMEs.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Search keywords or phrase."},
                "scope": {"type": "string", "enum": ["all", "docs", "api", "examples"], "description": "Search scope (default 'all')."},
                "limit": {"type": "integer", "description": "Max hits (1..=50, default 10)."},
            },
            "required": ["query"],
        },
    },
]


def list_resources(repo_root: pathlib.Path = REPO_ROOT) -> list[dict[str, Any]]:
    candidates = [
        ("docs/codemods/KNOWLEDGE-BASE.md", "NVForever Code Mods Central Knowledge Base", "text/markdown"),
        ("docs/codemods/llms.txt", "NVForever Code Mods AI index (llms.txt)", "text/plain"),
        ("docs/codemods/README.md", "Code Mods authoring overview", "text/markdown"),
        ("docs/codemods/api-0.3.md", "Code Mods API 0.3 & 0.3.1 authoring guide", "text/markdown"),
        ("docs/codemods/api-0.4.md", "Code Mods API 0.4 authoring guide", "text/markdown"),
        ("docs/codemods/api-0.5.md", "Code Mods API 0.5 authoring guide (scene, optics, surfaces, cooperative jobs)", "text/markdown"),
        ("docs/codemods/surfaces-05.md", "Code Mods 0.5 surfaces, model-bound cameras, and direct optics", "text/markdown"),
        ("docs/codemods/optic-detection.md", "Code Mods 0.5 model-space optic discovery and custom mounts", "text/markdown"),
        ("docs/codemods/surface-weather.md", "Surface Weather Luau guide", "text/markdown"),
        ("docs/codemods/script-host.md", "Luau Script Host guide", "text/markdown"),
        ("docs/codemods/rust-sdk.md", "Rust SDK authoring guide", "text/markdown"),
        ("docs/codemods/blender-glb-workflow.md", "Clean-room Blender .glb workflow", "text/markdown"),
        ("docs/design/code-mods.md", "Code Mods 0.1/0.2 architecture specification", "text/markdown"),
        ("docs/design/code-mods-0.3.md", "Code Mods 0.3 architecture specification", "text/markdown"),
        ("docs/design/code-mods-0.4.md", "Code Mods 0.4 architecture specification", "text/markdown"),
        ("docs/design/code-mods-0.4-animation.md", "Code Mods 0.4 character motion tier specification", "text/markdown"),
        ("docs/design/code-mods-render-extensions.md", "Wave 1 presentation & thermal/NVG specification", "text/markdown"),
        ("crates/fnv-codemod/assets/nvforever.d.luau", "Luau API type declarations (0.1-0.6)", "text/plain"),
        ("crates/fnv-codemod/src/capabilities.rs", "Authoritative capability descriptors", "text/plain"),
        ("schemas/codemod/wit-v03/world.wit", "Code Mods 0.3 WIT contract", "text/plain"),
        ("schemas/codemod/wit-v031/world.wit", "Code Mods 0.3.1 WIT contract", "text/plain"),
        ("schemas/codemod/wit-v04/world.wit", "Code Mods 0.4 WIT contract", "text/plain"),
        ("schemas/codemod/wit-v05/world.wit", "Code Mods 0.5 WIT contract (scene)", "text/plain"),
        ("schemas/codemod/wit-v06/world.wit", "Code Mods 0.6 WIT contract (equipment)", "text/plain"),
    ]
    out = []
    for rel, desc, mime in candidates:
        if (repo_root / rel).is_file():
            out.append(
                {
                    "uri": f"nvf:///{rel}",
                    "name": pathlib.PurePosixPath(rel).name,
                    "description": desc,
                    "mimeType": mime,
                }
            )
    return out


def handle_request(
    msg: dict[str, Any], repo_root: pathlib.Path = REPO_ROOT
) -> dict[str, Any] | None:
    method = msg.get("method")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "notifications/initialized":
        return None
    if method == "ping":
        return {"jsonrpc": "2.0", "id": req_id, "result": {}}
    if method == "initialize":
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {"tools": {}, "resources": {}},
                "serverInfo": SERVER_INFO,
            },
        }
    if method == "tools/list":
        return {"jsonrpc": "2.0", "id": req_id, "result": {"tools": TOOLS_SPEC}}
    if method == "tools/call":
        name = params.get("name")
        arguments = params.get("arguments") or {}
        try:
            if name == "list_wit_interfaces":
                payload = tool_list_wit_interfaces(arguments, repo_root)
            elif name == "read_codemod_doc":
                payload = tool_read_codemod_doc(arguments, repo_root)
            elif name == "validate_mod_manifest":
                payload = tool_validate_mod_manifest(arguments)
            elif name == "scaffold_codemod":
                payload = tool_scaffold_codemod(arguments)
            elif name == "list_codemod_features":
                payload = tool_list_codemod_features(arguments)
            elif name == "get_feature_guide":
                payload = tool_get_feature_guide(arguments, repo_root)
            elif name == "lookup_luau_api":
                payload = tool_lookup_luau_api(arguments, repo_root)
            elif name == "list_capabilities":
                payload = tool_list_capabilities(arguments, repo_root)
            elif name == "list_examples":
                payload = tool_list_examples(arguments, repo_root)
            elif name == "get_example":
                payload = tool_get_example(arguments, repo_root)
            elif name == "recommend_apis_for_goal":
                payload = tool_recommend_apis_for_goal(arguments, repo_root)
            elif name == "search_codemod_docs":
                payload = tool_search_codemod_docs(arguments, repo_root)
            else:
                return {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32601, "message": f"Unknown tool: {name}"},
                }
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [{"type": "text", "text": json.dumps(payload, indent=2)}],
                    "structuredContent": payload,
                    "isError": False,
                },
            }
        except Exception as exc:
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [{"type": "text", "text": json.dumps({"error": str(exc)})}],
                    "isError": True,
                },
            }
    if method == "resources/list":
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {"resources": list_resources(repo_root)},
        }
    if method == "resources/read":
        uri = params.get("uri", "")
        if not isinstance(uri, str) or not uri.startswith("nvf:///"):
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32602, "message": "uri must start with 'nvf:///'"},
            }
        rel = uri[len("nvf:///") :]
        try:
            path = _resolve_allowlisted_path(rel, repo_root)
            text = path.read_text(encoding="utf-8")
        except Exception as exc:
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32602, "message": str(exc)},
            }
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "contents": [
                    {
                        "uri": uri,
                        "mimeType": "text/markdown" if rel.endswith(".md") else "text/plain",
                        "text": text,
                    }
                ]
            },
        }
    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {"code": -32601, "message": f"Method not found: {method}"},
    }


def read_framed_message(stream: io.BufferedIOBase) -> tuple[dict[str, Any] | None, bool]:
    """Read one JSON-RPC message; returns (message, used_content_length_framing)."""
    while True:
        line = stream.readline()
        if not line:
            return None, False
        stripped = line.strip()
        if not stripped:
            continue
        if stripped.startswith(b"{"):
            return json.loads(stripped.decode("utf-8")), False
        headers: dict[str, str] = {}
        while stripped:
            if b":" in stripped:
                key, val = stripped.split(b":", 1)
                headers[key.decode("ascii").strip().lower()] = val.decode("ascii").strip()
            line = stream.readline()
            if not line:
                return None, True
            stripped = line.strip()
        length = int(headers.get("content-length", "0"))
        if length <= 0:
            return None, True
        body = stream.read(length)
        if not body:
            return None, True
        return json.loads(body.decode("utf-8")), True


def write_framed_message(
    stream: io.BufferedIOBase, msg: dict[str, Any], use_content_length: bool
) -> None:
    raw = json.dumps(msg, separators=(",", ":")).encode("utf-8")
    if use_content_length:
        header = f"Content-Length: {len(raw)}\r\n\r\n".encode("ascii")
        stream.write(header + raw)
    else:
        stream.write(raw + b"\n")
    stream.flush()


def serve_stdio(
    in_stream: io.BufferedIOBase,
    out_stream: io.BufferedIOBase,
    repo_root: pathlib.Path = REPO_ROOT,
) -> None:
    while True:
        msg, framed = read_framed_message(in_stream)
        if msg is None:
            break
        resp = handle_request(msg, repo_root)
        if resp is not None:
            write_framed_message(out_stream, resp, framed)


def run_self_test(repo_root: pathlib.Path = REPO_ROOT) -> int:
    init = handle_request({"jsonrpc": "2.0", "id": 1, "method": "initialize"}, repo_root)
    assert init and init["result"]["serverInfo"]["name"] == SERVER_INFO["name"]
    wit = tool_list_wit_interfaces({}, repo_root)
    assert {entry["api_version"] for entry in wit["wit_files"]} == set(API_VERSIONS)
    doc = tool_read_codemod_doc(
        {"path": "docs/codemods/KNOWLEDGE-BASE.md", "max_chars": 200}, repo_root
    )
    assert "Central Knowledge Base" in doc["content"]
    scaf = tool_scaffold_codemod({"id": "demo-mod", "api": "0.4", "lang": "luau"})
    val = tool_validate_mod_manifest({"manifest_toml": scaf["files"]["codemod.toml"]})
    assert val["valid"], f"scaffold manifest invalid: {val}"
    caps = tool_list_capabilities({}, repo_root)
    assert caps["count"] >= 48
    luau = tool_lookup_luau_api({"query": "surface_weather"}, repo_root)
    assert luau["returned"] > 0
    rec = tool_recommend_apis_for_goal({"goal": "thermal scope"}, repo_root)
    assert rec["matching_examples"]
    res = list_resources(repo_root)
    assert any(r["uri"].endswith("KNOWLEDGE-BASE.md") for r in res)
    print(
        f"PASS nvforever-codemods-mcp self-test: "
        f"{len(wit['wit_files'])} WIT entries, {len(TOOLS_SPEC)} tools, {len(res)} resources, {caps['count']} capabilities"
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Zero-dependency stdio MCP server for NVForever Code Mods."
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run an in-process self-test against the repository and exit.",
    )
    args = parser.parse_args()
    if args.self_test:
        return run_self_test()
    serve_stdio(sys.stdin.buffer, sys.stdout.buffer)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
