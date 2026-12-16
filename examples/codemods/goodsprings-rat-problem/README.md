# Goodsprings: A Rat Problem (WIP — Zero-ESP Code Mod, API 0.4)

A clean-room, zero-ESP Oblivion-homage mini-DLC beneath Goodsprings' Prospector Saloon built with NVForever Code Mods `api = "0.4"` (Luau).

## What's Included
- **Zero-ESP Interior & Exterior Bulkhead:** Two-zone Prospector Saloon Cellar + hidden Pre-War Bootlegger Tunnel (`assets/meshes/cellar_shell.glb`, `cellar_hatch.glb`, `brick_wall_{intact,cracked,breached}.glb`, `brick_chunk.glb`, `ledger_screen.glb`).
- **11 Clean-Room Mojave PBR Textures (`assets/textures/`):** Weathered brick, cracked stone floor, aged saloon timber, rusted steel hatch, oak whiskey barrels, tunnel sandstone, crumbling grimy plaster, corrugated scrap metal, oxidized pre-War military lockers, and 2 distressed 1950s saloon posters (all baked with derived Sobel normal maps inside `.glb`).
- **Clean-Room Audio & Voices (`assets/audio/`):**
  - `cellar_ambience.ogg`, `wall_crumble.ogg`, and phase-locked 96 BPM adaptive music stems (`stem_explore.ogg`, `stem_combat.ogg`).
  - 7 clean-room neural voice lines for Trudy (`assets/audio/voice/trudy_*.ogg`) + paired **Rhubarb Lip Sync JSON** phoneme files (`assets/audio/voice/trudy_*.lip.json`).
  - Voiced pre-War Bootlegger Holotape (`assets/audio/voice/bootlegger_holotape.ogg`) with Pip-Boy magnetic bandpass + tape hiss.
- **Modular Luau Scripts (`src/` + `main.luau`):** Real tracked quest (`quests-world`), Trudy branching dialogue (`dialogue-audio`) with `[Perception 6]` / `[Speech 25/35]` checks, modal Bootlegger Ledger (`dialogue-v04`), docile pet Mole Rats (Oblivion twist), destructible wall -> Tunnel Nightstalker + custom VATS weakpoints, and `GSRat_*` console helpers.

## WIP Checklist (Waiting on Engine PRs)
Saved as a WIP branch on `jojokengly/NVForever` to finish once these engine PRs land:
- [ ] **Dialogue UX & Voice Lifecycle:** cursor unlock, mouse hover/click, WASD/weapon-fire lock, camera zoom & face-turn, mid-line `Escape`/skip, and non-overlapping voice audio (`PR 1`).
- [ ] **Rhubarb `.lip.json` + Multi-Phoneme RMS Lip-Sync Fallback:** wire all 16 FNV phoneme channels in `codemod_p2c.rs` + `lips.rs` (`PR 2`).
- [ ] **DevTools Text Scaling (`S/M/L/XL`) & Live 3D Edit Mode:** fine-tune exterior cellar hatch placement flush against the Prospector Saloon wall (`PR 3`).
- [ ] **Zero-ESP Interior Fixes:** render + collide non-actor `content.spawn_world_ref` items/containers inside zero-ESP interiors (`0 render entities updated`), allow `register_interactable` to target a zero-ESP interior by `cell_key`, expose `world_destruct` / `events_v04` / `world_builder_v04` in `luau_host.wasm`, and honor `Aggression = 0` on creatures so Trudy's pet Mole Rats stay docile.

## Quick Launch (API 0.4 Build)
```bash
nvforever --play --cell Goodsprings --pos=-68375,4800,8700 --codemod "<path-to>/goodsprings-rat-problem" --codemod-dev
```
Console helpers: `GSRat_Status`, `GSRat_EnterCellar`, `GSRat_BreachWall`, `GSRat_PlayHolotape`, `GSRat_Reset`.
