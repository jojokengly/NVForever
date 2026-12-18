# Author an NVForever code mod

Read the [0.6 modular equipment guide](api-0.6.md) for per-weapon loadouts, grip targets and custom optics.

> **Start here:** Read the [**Central Code Mods Knowledge Base**](KNOWLEDGE-BASE.md) for the complete architecture, API version matrix (`0.1`–`0.5`), 9-subsystem reference (including Surface Weather, Forge Studio, Thermal/NVG camera feeds, `0.5` live scene/optic bindings & cooperative jobs, Rhubarb Lip-Sync, Mod Velocity, and `0.4` motion/world extensions), Goal-to-API cookbook, and example mods.
>
> **Using an AI coding assistant?** Point it at [`docs/codemods/llms.txt`](llms.txt) or connect the zero-dependency [**Code Mods Authoring MCP Server**](../../tools/codemods/README.md) (`tools/codemods/mcp_server.py`).

Choose the [Script Host](script-host.md) to write Luau/Lua with
a text editor and the shipped tools. Use the [Rust SDK](rust-sdk.md) to build a
WebAssembly component with typed access to API `0.1`, `0.2`, `0.3`, `0.3.1`, `0.4`, `0.5`, or `0.6`,
including the visual and character motion tiers. API `0.1` is frozen; APIs `0.2`, `0.3`,
`0.3.1`, `0.4` (`0.4.1` manifest alias), `0.5` and `0.6` are unstable until a named release freezes them and may change between releases.
See [Surface weather](surface-weather.md) for the opt-in Luau extension for
rain, puddles, snow, dust, moving fronts and local samples.
See the [API 0.3 authoring guide](api-0.3.md) for
the eight `0.3` pillars (co-op sync, world builder, render FX, mod interop,
skinned rigs/IK, interactive UI menus, opt-in `F8` Code Mod DevTools & Forge Studio, and off-screen world
simulation), plus `0.3.1` acoustics, thermal/NVG camera feeds, and Rhubarb lip-sync.
See the [API 0.4 authoring guide](api-0.4.md) for radio/music, custom VATS, cutscenes, destructibles, procedural graphics, opt-in external bridge, streaming worlds, and the Wasm-only motion tier.
See the [API 0.5 authoring guide](api-0.5.md) (plus [surfaces-05](surfaces-05.md) and [optic-detection](optic-detection.md)) for live `scene` inspection/bindings, direct `ScopeLens`/`LensMount` 3D scopes (`1..=120°` FOV, `<= 2048` px RTT), and bounded cooperative `jobs`.

Each code mod has a `codemod.toml` with a unique ID, API version (`"0.1"`,
`"0.2"`, `"0.3"`, `"0.3.1"`, `"0.4"`, `"0.4.1"`, or `"0.5"`), permissions, and function prefix. A package contains either
a `.wasm` component or the Luau sources listed in the manifest (with
`script-permissions` declaring its needed capability tokens for load/check
admission against `permissions`, plus per-call enforcement at runtime). Install
it in the NVForever home's `codemods/<id>/` folder, or package it for Mod
Organizer 2 under `NVForever/CodeMods/<id>/` in the mod's Data tree. New mods
start disabled. Enable the mod in NVForever and review its permission prompt
(toggles while in-game apply live without a save reload). The launcher's **Code Mods** page is visible to all users and supports `nvforever://add-source?github=OWNER/REPO` links, **Developer mode** (`--codemod-dev`), and **Refresh code mods** in `F8` DevTools.

## API 0.1

- Guests can log, read deterministic game time, and use a per-mod random stream.
- Gameplay permissions cover game reads and writes, events, function
  registration, save storage, settings, and UI. Request only the permissions
  used by your mod.
- The six gameplay hooks are damage, hit chance, barter price, XP reward, loot
  roll, and fall damage.
- Rust guests can use the visual tier for bone overrides, NIF extra data, and
  static-world queries. The Lua host exposes gameplay callbacks.
- Guests receive bounded memory and execution budgets. They have no game
  filesystem or network access.

The [design specification](../design/code-mods.md) describes the package, API,
and execution model. The [WIT schema](../../schemas/codemod/wit/world.wit)
defines the component interface. The SDK and WIT are MIT OR Apache-2.0.
The `LICENSE` and `LEGAL.md` linking-exception text awaits owner approval
under [§17 item 1](../design/code-mods.md#17-owner-decisions-items-1-7-ruled-2026-11-02-item-8-ruled-2026-12-10).

The character motion tier (API 0.4: pose and movement claims, physical rigs on living
actors, motion kernels) is designed in [code-mods-0.4-animation](../design/code-mods-0.4-animation.md);
its smoke example is [motion-lean](../../examples/codemods/motion-lean/README.md).

### Dialogue voice animation

[design] Place a sibling `foo.lip.json` beside `foo.ogg` or `foo.wav`.
Use [Rhubarb Lip Sync JSON](https://github.com/DanielSWolf/rhubarb-lip-sync#json)
[documented: Rhubarb Lip Sync 1.13.0 README, JSON output, "mouthCues" array
with "start", "end" and "value"]. Only the README was consulted, no source code.
For example, `{"mouthCues":[{"start":0,"end":0.2,"value":"D"}]}` opens the mouth.

[design] Shapes A through H target BMP, K, Eh, BigAah, Oh, OohQ, FV and DST
respectively. X rests. Transitions crossfade over 45 ms. Keep files within
1 MiB. The engine takes up to 8,192 valid cues in the first hour. It skips
cues starting at or beyond the playback duration (minimum 0.25 seconds)
and clips crossing cues to that boundary. Without usable cues
the engine blends Aah, BigAah, Eh and OohQ from the interpolated RMS envelope.
