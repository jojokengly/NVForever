# Mojave A-Life Warfare (`mojave-alife-warfare` v0.5.2)

A zero-ESP S.T.A.L.K.E.R.-style A-Life dynamic faction warfare, supply caravan, flying Vertibird, and Tactical PDA Code Mod for NVForever (`api = "0.4.1"`).

## Highlights

- **Full Mojave Wasteland Simulation:** 7 warring factions (NCR, Caesar's Legion, Enclave, Brotherhood of Steel, Fiends, Powder Gangers, Great Khans) + 5 roaming mutant/wildlife archetypes fighting over 36 real Mojave sectors connected by highway corridors and BFS supply lines.
- **Conserved A-Life & Cooperative Scheduler:** Persistent named soldier UIDs (NPC streaming caps never delete unmaterialized reserves and KIA soldiers never resurrect), eye-height `spatial.raycast` LOS combat checks, multi-tick interceptable road skirmishes, clean retreat disengagement, and a 6-phase round-robin tick scheduler that stays well under the 10M gameplay fuel cap (including fast `string.split` save/refresh restoration).
- **Supply Caravans & Wildlife:** Pack Brahmin caravans move between friendly sectors delivering manpower and reinforcements; escorting allied caravans pays Caps + Stimpaks + Rep, and ambushing enemy caravans awards loot stashes.
- **Real Flying Tilt-Rotor Vertibirds:** 60-FPS Bezier approach, flare, touchdown, shock-squad deployment, takeoff, and departure with quaternion-locked spinning wingtip rotors, looping 3D spatial rotor audio, door-gunner tracer fire, and 350 HP shoot-down crash dives.
- **Ruggedized Tactical PDA (`F7`):** Mouse-clickable modal OS (`ui_menus`) paired with a live `160x160` GPU-blitted Mojave topographic map (`nvf.procedural_gfx`) featuring directional squad routes, flashing skirmish rings, airborne Vertibird radar, landmark tags, an interactive Arrow-Key Map Inspector reticle, and direct friendly squad commands (`Redirect`, `Hold Position`, `Converge on Me`).
- **Full Campaign Persistence:** Saves and restores zones, faction economies, player allegiance/rank/reputation, contracts, and active squads with persistent rosters in `storage` (`mojave_warfare_v2`).

## Controls & Console Commands

| Key / Command | Action |
|---|---|
| `F7` / `Warfare_PDA` | Open / stow the Mojave-7 Tactical PDA |
| `Arrow Keys` (PDA open) | Glide the Map Inspector reticle to inspect zones, squads, skirmishes, caravans & Vertibirds |
| `F5` / `Warfare_Vertibird` | Call a faction Vertibird gunship air-drop (50 MP) |
| `F6` / `Warfare_Reinforce` | Deploy 3 allied escort troopers (35 MP) |
| `F9` / `Warfare_Strike` | Pop an artillery flare ahead for a 5-shell barrage (45 MP) |
| `F10` / `Warfare_Flashpoint` | Trigger an immediate live battle at the nearest sector |
| `Warfare_Join <faction>` | Join `ncr`, `legion`, `enclave`, `bos`, `fiends`, `powder`, `khans`, or `none` |
| `Warfare_Kit` | Issue faction-appropriate combat gear + supplies |
| `Warfare_Status` | Print territory, squad, caravan, and allegiance summary |
| `Warfare_Reset` | Reset the Mojave campaign |

## Running

```powershell
nvforever.exe --data "<Path to Fallout New Vegas>\Data" --play --codemod examples/codemods/mojave-alife-warfare --codemod-dev --console
```

## Assets

All bundled assets (`assets/pda_frame.png`, `assets/stalker_pda.glb`, `assets/vertibird_hull.glb`, `assets/vertibird_rotor.glb`, `assets/vertibird_rotor.wav`) are original/procedurally generated for this example codemod.
