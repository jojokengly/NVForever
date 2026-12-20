# Native TTW — Zero-Patch Dual-Wasteland Architecture

**Status:** Active implementation on branch `feat/native-ttw` (based on `feat/native-fallout3`)  
**Epistemic note:** All architecture, FormID windowing, save-layout, and UX choices below are NVForever engineering choices `[design]` unless explicitly citing Fallout 3 / Fallout: New Vegas behavior.

---

## 1. Motivation: Why Native Dual-Wasteland Beats Classic MPI TTW

Classic Tale of Two Wastelands (TTW) had to patch, renumber, and repackage all of Fallout 3 into New Vegas ESMs and BSAs because the 2010 `FalloutNV.exe` engine could not run Fallout 3 natively, had no dynamic FaceGen generator, and could not generate distant LOD on the fly.

An inventory of TTW 3.4's standalone asset payload (`17,246` files, `2,073.9 MiB` unpacked) shows why almost all of that bulk existed solely to work around 2010 engine limitations:

| Asset Category | Files | Share | Unpacked Size | Why Native NVForever Skips It |
| --- | ---: | ---: | ---: | --- |
| NPC appearance (pre-baked face/body DDS) | 10,374 | 60.15% | 1,318.3 MiB | NVForever synthesizes FaceGen dynamically from `.egm`/`.egt`/`.tri`. |
| Distant scenery (pre-baked LOD meshes/maps) | 6,108 | 35.42% | 603.1 MiB | NVForever generates distant terrain/object LOD from each game's data. |
| Specialized assets (anims, Union Station, icons, weapons, audio, food, misc) | 764 | 4.43% | 152.5 MiB | Not required when each wasteland runs natively on its own unmodified ESMs/BSAs. |
| **Total** | **17,246** | **100.00%** | **2,073.9 MiB** | **95.57% eliminated outright; 0% ESM/BSA patching required.** |

Because NVForever runs **both** Fallout: New Vegas and Fallout 3 GOTY natively (see `docs/design/fallout3-support.md`), **Native TTW** keeps both original installs 100% untouched and read-only, runs each wasteland natively under its own `GameKind` + `LoadOrder` + `Vfs`, and links them into one continuous playthrough via a portable **Character Passport**, **cross-game portable item projection**, **lowest-precedence secondary VFS fallback**, and **paired dual-world save slots** swapped seamlessly through NVForever's existing `handoff.rs` transition.

### Properties Achieved
- **0 FormID collisions:** Capital Wasteland runs `Fallout3.esm` at index `0x00`; Mojave Wasteland runs `FalloutNV.esm` at index `0x00`.
- **0 ESM patching / 0 BSA overwrites:** Both original game directories remain strictly read-only.
- **0 copyrighted TTW assets:** No TTW `.mpi`, `.esm`, or `.bsa` files are needed or shipped.
- **100% backwards compatibility:** Single-game FNV, single-game FO3, and classic MPI TTW (`FalloutNV.esm` + `Fallout3.esm` in one `Data` folder) continue working identically.

---

## 2. Dual-Install Configuration & Detection (`fnv-install`, `nvf-launcher`)

### 2.1 `NVForever.ini` Schema `[design]`
NVForever keeps `[Game] Path=` intact for backward compatibility and adds optional linked wasteland configuration:

```ini
[Game]
Path=<primary game install folder>
; Optional single-section shorthand (supported alongside [DualWasteland]):
; LinkedFallout3Path=<read-only Fallout 3 GOTY install folder>
; LinkedFalloutNVPath=<read-only Fallout: New Vegas install folder>

[DualWasteland]
Enabled=1
Fallout3Path=<read-only Fallout 3 GOTY install folder>
FalloutNVPath=<read-only Fallout: New Vegas install folder>
Ruleset=native
```

Resolution rules:
1. `[DualWasteland] Fallout3Path` / `FalloutNVPath` take precedence over `[Game] LinkedFallout3Path` / `LinkedFalloutNVPath`.
2. If `[Game] Path` points to a valid `Fallout3` or `FalloutNV` install, it fills its matching side automatically when the corresponding `[DualWasteland]` key is omitted.
3. `Enabled` defaults to `true` whenever BOTH distinct read-only installs are configured and valid (`Fallout3` + `FalloutNV`), unless explicitly set to `0` (`Enabled=0`).
4. `Ruleset` accepts `native` (default: per-wasteland native rules) or `unified_fnv` (optional: New Vegas gameplay rules active in both wastelands).
5. **Write-guard invariant:** `fnv_install::remember_secondary_game` registers the linked install alongside `remember_game`, so `guard_write` and `protected_folders()` refuse writes into **both** original installs as well as both `Documents\My Games\FalloutNV` / `Fallout3` and `%LOCALAPPDATA%\FalloutNV` / `Fallout3`.

### 2.2 Per-Wasteland Plugin Lists `[design]`
- Single-game and classic MPI TTW installs continue reading/writing `<home>/plugins.txt` unchanged.
- When Dual-Wasteland mode is active, `EngineHome::plugins_file_for(kind)` and `plugins::sync_for(home, game, dual_mode)` scope plugin lists per wasteland:
  - Capital Wasteland (`GameKind::Fallout3`): `<home>/plugins-fo3.txt`
  - Mojave Wasteland (`GameKind::FalloutNV`): `<home>/plugins-fnv.txt`
- This guarantees Fallout 3 DLCs (`Anchorage.esm` .. `Zeta.esm`) and Fallout: New Vegas DLCs (`DeadMoney.esm` .. `CaravanPack.esm`) never collide or pollute each other's load order.

### 2.3 Launcher Support (`nvf-launcher`) `[design]`
- `launch::games_from_ini` resolves both primary and linked `GameInstall`s so `in_game_folder` guards against launching original `.exe` files from either install directory.
- `Start::NewGameIn(GameKind)` allows launching straight into a chosen wasteland (`--wasteland fo3` / `--wasteland fnv`).

---

## 3. Character Passport, Cross-Game Items & Secondary VFS (`fnv-save`, `fnv-game`, `fnv-vfs`)

### 3.1 Character Passport (`fnv_save::CharacterPassport`, `nvf.passport/1`) `[design]`
Serialized as JSON in `<home>/saves/dual/<playthrough_id>/passport.json` (and embedded as an optional summary in `SaveHeader::dual_wasteland`):

- **Session identity:** `format` (`"nvf.passport/1"`), `playthrough_id`, `origin: WastelandKind`, `destination: WastelandKind`, `ruleset: DualRuleset`, `play_seconds`, `arrival: Option<ArrivalSpot>`.
- **Character identity & look:** `name`, `female`, `race_edid` (resolved by EditorID in the target wasteland, falling back to `Caucasian` if absent), `look` (`FaceGen` geometry/texture/asymmetry/hair/eyes weights).
- **Progression & stats:** `level`, `xp`, `karma`, `caps`, `power_armor_training`, `special: [u8; 7]`, `health_damage` / `rads`.
- **All 14 Skills (Zero-Loss Preservation):**
  - Stores `skill_points: BTreeMap<u16, f64>`, `skill_permanent: BTreeMap<u16, f64>`, and `tag_skills: BTreeSet<u16>` across **all 14 skill actor-value codes** — explicitly preserving **both** `Big Guns` (`AV 33`) and `Survival` (`AV 44`)!
  - In `Fallout3`, `Survival` points are carried silently in `PlayerState::skill_points` / `RefExtra::av_permanent` without displaying in FO3's 13-skill UI; in `FalloutNV`, `Big Guns` points are carried silently the same way. Traveling DC → Mojave → DC preserves every spent point and tag skill with zero loss.
- **Perks:** Exported as `Vec<PortablePerk>` (`edid`, `origin_form_id`, `rank`, `origin_wasteland`). On arrival, resolved by:
  1. Direct case-insensitive EditorID match in destination `GameData::edids`,
  2. Built-in cross-game EditorID alias table (e.g., FO3 ↔ FNV renamed equivalents where applicable),
  3. Unmatched origin-only perks are preserved in `PlayerState::foreign_perks` so returning to the origin wasteland restores them intact.
- **Carried Inventory (`Vec<PortableItem>`):** Every carried item is classified as:
  - **Currency (`Caps001`):** Transferred via `passport.caps` so native `0x0000000F` (`Caps001`) always matches cleanly.
  - **Native-matched item:** If the destination wasteland has a form of the same `ItemKind` with the same EditorID (e.g. `Stimpak`, `RadAway`, `BobbyPin`, `Weap10mmPistol`, `Ammo10mm`), it maps directly to the destination's native `FormId` (preserving count, condition, weapon mods, and equipped state).
  - **Cross-game portable item (`PortableItemDef`):** If no matching EditorID exists in the destination wasteland (e.g. `ArmorVault101Suit`, `WeapChineseAssaultRifle`, `WeapLincolnsRepeater`, `WeapAlienBlaster` carried into Mojave, or `WeapNVServiceRifle` carried into DC), the passport carries its full self-contained definition:
    - `origin_wasteland`, `origin_form_id`, `edid`, `name`, `kind` (`Weapon`, `Armor`, `Ammo`, `Aid`, `Book`, `Misc`, `Key`, `Note`)
    - `value`, `weight`, `health`, `armor_dr`, `armor_dt`, `armor_slots`, `armor_class`, `power_armor`
    - `weapon_damage`, `weapon_skill`, `weapon_automatic`, `weapon_fire_rate`, `weapon_shots_per_sec`, `weapon_clip_size`, `weapon_anim_type`, `weapon_ammo_edid`, `weapon_projectile_edid`
    - Visual/UI asset paths: `model` (`MODL`), `first_person_model` (`WNAM`→`MODL`), `worn_male` (`MODL`), `worn_female` (`MOD3`), `icon` (`ICON`)
    - Runtime stack state: `count`, `condition`, `equipped`, `mods`

### 3.2 Dedicated Cross-Game FormID Window `[design]`
To eliminate all possibility of FormID collision with plugins (`0x00..=0xFD`), co-op perks/puppets (`0xFE00_xxxx`), compiled scripts (`0xFE20_0000`), temp refs (`0xFE40_0000`), BulletSnap sounds (`0xFE7E_0000`), Code Mods runtime forms (`0xFE7F_8000..0xFE80_0000`), lambdas (`0xFE80_0000`), or dynamic refs (`0xFF00_0000`), Native TTW reserves:

- **`CROSS_GAME_FORM_BASE = 0xFE7D_0000`**
- **`CROSS_GAME_FORM_END  = 0xFE7E_0000`** (65,536 collision-free FormIDs)

Each foreign `PortableItemDef` is assigned a deterministic FormID in `[0xFE7D_0000, 0xFE7D_E000)` and projected into:
1. `fnv_sim::FormStore::upsert_runtime_base` (inventory, weight, value, equip slots, weapon traits, icons)
2. `fnv_game::GameData::upsert_runtime_form_meta` (signature, EditorID, full display name for Pip-Boy & scripts)
3. `fnv_combat::CombatForms::upsert_runtime_weapon / upsert_runtime_armor / upsert_runtime_ammo` (damage, firing, DR/DT, ammo lookup)
4. `fnv_actor::records::ActorForms` (`weapons` and `armors` maps so 1st-person/3rd-person weapon meshes and worn outfits render natively)

When the player later travels **back** to `origin_wasteland`, items whose `origin_wasteland == destination` re-bind directly back to their original native `origin_form_id` (falling back to EditorID lookup), preventing duplicate IDs across repeated round-trips.

### 3.3 Secondary Read-Only VFS Mount (`fnv-vfs`) `[design]`
When Dual-Wasteland mode runs with a linked secondary install:
- `Vfs::mount_fallback_archives(&mut self, secondary_data: &Path, secondary_plugins: &[S])`:
  1. Opens the secondary game's read-only BSAs in canonical order (`FO3_DEFAULT_ARCHIVE_LIST` + FO3 DLC BSAs when secondary is Fallout 3; `DEFAULT_ARCHIVE_LIST` + `Update.bsa` + FNV DLC BSAs when secondary is Fallout: New Vegas).
  2. Inserts every entry into `Vfs::index` **only via `entry().or_insert(...)`** — strictly **lowest precedence**, so zero host-wasteland archive or loose file is ever shadowed.
  3. Also registers every secondary entry under a dedicated virtual prefix **`crossgame\<normalized_path>`** so any cross-game item whose top-level model or icon path collides with a different file in the host wasteland can address the secondary BSA explicitly without conflict.

---

## 4. Dual-World Save Persistence & Seamless Transfer (`nvf-play`, `nvforever`)

### 4.1 Paired Save Layout `[design]`
Under `<home>/saves/dual/<playthrough_id>/`:
- `capital.nvfsave` — Capital Wasteland (`Fallout3`) world state
- `mojave.nvfsave` — Mojave Wasteland (`FalloutNV`) world state
- `passport.json` — Latest `CharacterPassport` for in-flight transfer and persistence

Regular manual/quick/auto saves created in `<home>/saves/` also record `SaveHeader::dual_wasteland` (`playthrough_id`, `wasteland`) so loading any save from a dual-wasteland playthrough automatically knows which wasteland install to boot and which paired `dual/<playthrough_id>/` directory owns the opposite wasteland!

### 4.2 Transfer Sequence (DC ↔ Mojave) `[design]`
When the player activates a Transit Kiosk or runs `TravelWasteland` / `ttw`:
1. **Flush & export current wasteland:**
   - Capture a `GameSnapshot` + `EngineSnapshot` of the current wasteland and write it atomically to `saves/dual/<playthrough_id>/<current>.nvfsave`.
   - Build `CharacterPassport` from the live `Game`, `FormStore`, `CombatForms`, and `ActorForms`, preserving all 14 skills, perks, caps, appearance, and carried items (including any already-imported cross-game items).
   - Write `saves/dual/<playthrough_id>/passport.json` atomically.
2. **Seamless `handoff.rs` process swap:**
   - Bring up the loading screen (`CoverRequest`), preserve window geometry/mode, and spawn the successor `nvforever` process with:
     - `--data <destination_install_dir>`
     - `--dual-passport <path/to/passport.json>`
     - `--load <saves/dual/<id>/<destination>.nvfsave>` **if** the destination wasteland was already visited (restoring its exact quests, NPCs, cells, and time!), **or** `--world <dest_world> --cell <dest_arrival_cell>` (first visit: Goodsprings / Freeside in Mojave; Megaton in Capital Wasteland).
3. **Arrival & Passport Application:**
   - Successor opens the destination wasteland natively, mounts the origin wasteland's BSAs as the lowest-precedence fallback VFS layer, and applies `CharacterPassport` onto the player (before the first script frame if loading an existing save, or right after fresh world initialization on first visit):
     - Registers all foreign `PortableItemDef`s into `FormStore`, `GameData`, `CombatForms`, and `ActorForms`.
     - Transfers player name, sex, race, FaceGen look, level, XP, karma, SPECIAL, all 14 skills, mapped perks, caps, and carried items (native-mapped + cross-game).
     - Displays a welcome corner toast (`"Arrived in the Mojave Wasteland"` / `"Arrived in the Capital Wasteland"`).

---

## 5. In-Game UX, New Game Choice & Ruleset Toggle (`nvf-play`, `nvforever`)

### 5.1 New Game Wasteland Choice `[design]`
- Only active when Dual-Wasteland mode is configured (both read-only installs valid and `Enabled != 0`). Single-game and classic MPI TTW installs bypass it completely.
- Selecting **New Game** on the Main Menu opens a clean two-option modal:
  - **Capital Wasteland (Fallout 3 — Vault 101)**
  - **Mojave Wasteland (Fallout: New Vegas — Goodsprings)**
- Picking the currently loaded wasteland starts its opening directly (`CG00` or `VCG00`). Picking the linked wasteland spawns the successor via `handoff.rs` with `--data <other_install> --new-game --playthrough <new_id>` so the player launches seamlessly into that wasteland's opening.

### 5.2 Bidirectional Transit Kiosks & Console Commands `[design]`
- **Console command:** `TravelWasteland [dc|mojave|fo3|fnv]` (alias `ttw [dc|mojave|fo3|fnv]`) works from any exterior or interior cell when Dual-Wasteland mode is configured, defaulting to the opposite wasteland when no target is supplied.
- **In-World Transit Kiosks (Zero-ESP):** When Dual-Wasteland is enabled, NVForever registers lightweight engine-owned transit prompts/markers near canonical transit hubs:
  - **Capital Wasteland:** Megaton Gate (`MegatonTown`) and Rivet City Bridge (`Wasteland` near Rivet City)
  - **Mojave Wasteland:** Goodsprings (`Goodsprings`) and Freeside North Gate (`FreesideNorthWorld`)
  - Activating a transit kiosk displays a confirmation prompt and triggers `WastelandTravelRequest`.

### 5.3 Optional Ruleset Setting `[design]`
- `[DualWasteland] Ruleset=native` (default) vs `Ruleset=unified_fnv` (also `--ruleset native|unified-fnv`).
- **Native rules (default):** Each wasteland runs its authentic ruleset (`Big Guns` + DR-only + perk every level in DC; `Survival` + DT/DR + perk every 2 levels in Mojave).
- **Unified FNV rules (opt-in):** Applies Fallout: New Vegas gameplay rules (`Survival`, DT+DR combat, Companion Wheel & Nerve, FNV repair formula, FNV leveling defaults) in both wastelands while preserving Fallout 3 rendering/imagespace/UI-XML compatibility guards (`GameData::is_fallout3()`).
- **Unified Level Cap & Train Time Passage:** `[DualWasteland] MaxLevel=50` (default `50` in Dual-Wasteland mode) and `[DualWasteland] TrainTravelDays=14` (default `14.0` days elapsed per cross-country rail transit, `0` for instant).

---

## 6. Cross-Wasteland Companions & Shared Stash `[design]`

### 6.1 Cross-Wasteland Companions (`0xFE7D_E000..0xFE7D_F000` bases, `0xFF7D_0000..0xFF7E_0000` dynamic refs)
Active companions (both humanoid `NPC_` companions such as Charon, Jericho, Clover, Star Paladin Cross, Butch, Boone, Veronica, Cass, Arcade, Raul, Lily AND creature/robot/super-mutant `CREA` companions such as Dogmeat, Fawkes, RL-3, ED-E, Rex) traverse **with** the player across wastelands:
- `export_passport` captures every active teammate (`Game::teammates()`) into `CharacterPassport::companions: Vec<PortableCompanion>` with origin wasteland, native ref/base IDs, `NPC_`/`CREA` appearance/skeleton/NIFZ/KFFZ/FaceGen, stats, health damage, essential flag, and full carried/equipped inventory.
- On arrival in the opposite wasteland, each foreign companion is assigned collision-free IDs in `[0xFE7D_E000, 0xFE7D_F000)` (base) and `[0xFF7D_0000, 0xFF7E_0000)` (dynamic world ref, satisfying `FormId::is_dynamic()`), registered into `FormStore`, `GameData`, and `ActorWorld::actors` (`npcs`/`creatures`), spawned live beside the player via `World::place_as`, marked `teammate = true`, and equipped with their carried gear (resolved via native mapping + secondary read-only VFS fallback).
- On return to their origin wasteland, active companions re-bind directly to their real native `origin_ref_id` beside the player with synced health and inventory (zero duplicates).
- Dismissing a cross-wasteland companion while abroad (`ttwdismiss [name]`) clears `teammate`, disables the proxy ref, and queues a `ReturningCompanion` record in `<saves>/dual/<id>/returning_companions.json` so they return safely to their home wasteland.
- `SaveBody::cross_game_companions_v1` persists active foreign companions across regular manual/quick/auto saves.

### 6.2 Shared Cross-Wasteland Stash (`stash.json`)
- Stored atomically at `<saves>/dual/<playthrough_id>/stash.json` and accessible via `ttwstash [list | deposit <caps> | withdraw <caps>]`.

---

## 7. Complete TTW 3.3 / 3.4 Feature Parity Checklist

| TTW 3.x Feature | Native TTW Status | Notes |
| --- | :---: | --- |
| Dual-Wasteland Zero-MPI Native Mount (unmodified FO3 + FNV, dynamic FaceGen & generated LOD) | `[x]` | 95.6% of TTW 3.4 standalone assets eliminated; 0% ESM/BSA patching; write-guards on both installs |
| Per-Wasteland Isolated Plugin Lists (`plugins-fo3.txt` / `plugins-fnv.txt`) | `[x]` | Single-game and classic MPI TTW keep `plugins.txt` 100% unchanged |
| New Game Wasteland Selector (Vault 101 `CG00` vs Goodsprings `VCG00`) | `[x]` | Native Main Menu chooser modal when Dual-Wasteland is enabled; bypassed in single-game mode |
| Seamless Bidirectional Train / Transit Travel (`handoff.rs` + time passage) | `[x]` | Canonical hubs (`MegatonTown`, `RivetCityExterior`, `Goodsprings`, `FreesideNorthWorld`) + `F8` kiosk prompt + `TravelWasteland`/`ttw` console command + `TrainTravelDays` |
| Full Character Passport (identity, FaceGen, level/XP, unified cap 50, SPECIAL, all 14 skills, perks, caps, karma, Hardcore, play time) | `[x]` | Preserves BOTH `Big Guns` (`AV 33`) and `Survival` (`AV 44`) with zero loss; cross-game perk alias table + `foreign_perks` preservation |
| Cross-Wasteland Companions (humanoid `NPC_` + creature/robot `CREA`, full gear/appearance/AI state, return-home dismissal) | `[x]` | Traverses DC <-> Mojave with player, persists in `cross_game_companions_v1`, `ttwdismiss` queues home return |
| Cross-Wasteland Carried Gear & Lowest-Precedence Secondary Read-Only VFS (`crossgame\` prefix + fallback) | `[x]` | Weapons, armor, ammo, aid, misc, books project into `0xFE7D_0000..0xFE7D_E000`, render/equip/fire natively, persist in `cross_game_items_v1` |
| Dual-World State Persistence (paired `capital.nvfsave` + `mojave.nvfsave` per playthrough) | `[x]` | Atomic sync save on departure; returning reloads exact saved wasteland quests, NPCs, cells, and player houses |
| Optional FNV-in-DC Ruleset Toggle (`Ruleset=native \| unified_fnv`): DT+DR, FNV 100% Repair, Companion Wheel & Nerve, Survival, Unified Level Cap 50 | `[x]` | Controlled cleanly via `[DualWasteland] Ruleset=unified_fnv` and `MaxLevel=50` while keeping FO3 asset/render guards intact |
| True Iron Sights on FO3 Weapons | `[x]` | Supported natively by NVForever's `true_iron_sights` pipeline across both games |
| Hardcore Mode Across Both Wastelands | `[x]` | Preserved in `CharacterPassport::hardcore` across every DC <-> Mojave transfer |
| Cross-Wasteland Shared Stash / Dropbox (`stash.json`) | `[x]` | Zero-ESP shared stash accessible via `ttwstash` |
| Speech Check Mode Toggle (FO3 `%` roll vs FNV threshold in DC) | `[ ]` | Planned follow-up: opt-in threshold conversion for FO3 dialogue topics |
| Unified Workbench / Reloading Bench / Campfire + FO3 Schematics Cross-Wasteland Crafting | `[ ]` | Planned follow-up: expose FO3 schematics & FNV ammo recipes across both benches |
| Physical 3D Train Station Interior (Zero-ESP Union Station Transit Hall) | `[ ]` | Planned follow-up: optional procedural transit hall built from native base-game tiles |
| Live End-to-End DC -> Mojave -> DC Round-Trip Verification (Real Read-Only FO3 + FNV Installs) | `[x]` | Verified live with Dogmeat (`CREA`), `WeapChineseAssaultRifle` (3D mesh + 24-rd clip), `VaultLabCoat`, caps, shared stash, paired saves, Main Menu chooser, and 0 writes to either install |

