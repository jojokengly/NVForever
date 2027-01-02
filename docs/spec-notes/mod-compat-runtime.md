# Spec note: local mod runtime compatibility and overlap classification

[design, #5598, #6923, #7235, #8682] Describes the deterministic, offline static inspection
layer shared by `crates/nvf-settings-layout` (`mod_overlap`, `mod_runtime`) and
`crates/nvf-launcher`. No game data, mod binaries, or third-party DLL source code are
consulted. Every static entry in `mod_overlap::OVERLAPS` and `mod_runtime::KNOWN_DLLS`
cites an existing file in this repository and is enforced by unit tests.

## 1. Goals and non-goals

- **Deterministic, offline, per-folder inspection** [design]: classify any mod folder on
  disk from its already-scanned Data-relative files and top-level files
  without requiring internet access or a bundled static list of hundreds of Nexus mods.
- **Honest signals aligned to `#6923`'s status ladder** [design]: offline static
  inspection never claims a mod is "verified live", and clean script scans never sort as
  `Verified`. `CompatStatus::severity_rank()` orders rows strictly from most actionable
  issue (`0`) to untested (`9`), and `assess_mod_with_catalog` evaluates in that order:
  1. **Out of scope** (`OutOfScope`, rank `0`, red — `"Out of scope"`): a pure
     DLL-only folder containing a known graphics/overlay proxy hook (`d3d9.dll`,
     `dxgi.dll`, `dinput8.dll`, `reshade64.dll`, etc.) or an unemulated 32-bit x86 DLL
     with no plugins/assets/emulated DLLs, or a catalog `out_of_scope` entry
     [documented: `docs/design/extender-compat.md` §2; NVForever is a 64-bit Rust/Bevy
     engine and never loads 32-bit x86 DLLs].
  2. **Script connection issues** (`ScriptIssues`, rank `1`, red — `"Missing (N)"` /
     `"Compile (N)"`): from the optional on-demand sibling `fnvtool ext connections` scan
     over active mod plugins, any plugin with source-compile fallbacks
     (`units_kept_bytes > 0`) or `unknown` / `unhandled` calls is surfaced with exact
     counts and function names.
  3. **Partial compatibility** (`Partial`, rank `2`, amber — `"Partial (DLL)"` /
     `"Partial (N)"` / `"Partial"`): mixed mod folders whose plugins, XML, meshes,
     textures, or scripts still load normally while an unsupported injector or unemulated
     32-bit helper DLL is skipped, mods with stub-only script calls, or mods marked
     `partial_issues` / `regressed` in an optional local `compat-index.json` catalog.
  4. **Active feature overlap** (`Overlaps`, rank `3`, amber — `"Overlaps <Feature>"` /
     `"Overlaps (N)"`): an enabled mod whose plugin (`.esp`/`.esm`/`.esl`) or
     Data-relative INI/script file matches `mod_overlap::OVERLAPS` while at least one
     overlapping NVForever settings row is active (switches on, or slider/list rows moved
     off default).
  5. **Built-in / Not needed** (`BuiltIn`, rank `4`, gold — `"Built-in"`): a mod folder
     whose payload consists solely of 32-bit/D3D9 engine patches not loaded by 64-bit
     NVForever (with no plugins, loose game assets, or emulated extender scripts), or a
     catalog `native_obsolete` entry. A mixed folder containing real game content keeps
     the informational note in its tooltip without marking the whole mod unnecessary.
  6. **Emulated extender / INI / UI plugin** (`Emulated`, rank `5`, green — `"Emulated"`):
     a mod folder shipping a DLL whose script API, INI contract, or UI/audio/animation
     hook NVForever implements natively. A catalog `verified_live` or `loads_only` entry
     takes precedence over `Emulated` (keeping the `"Emulated"` detail line).
  7. **Loads only** (`LoadsOnly`, rank `6`, muted accent — `"Loads only"`): a catalog
     `loads_only` entry where the mod loads cleanly but player-facing actions have not
     yet been verified live.
  8. **Static scanned** (`StaticScanned`, rank `7`, muted accent — `"Static scanned"` /
     `"Scripts OK"`): a clean `fnvtool ext connections` script scan (`units > 0`) or a
     catalog `static_scanned` / `verified_static` entry. Never grouped with live-verified.
  9. **Verified** (`Verified`, rank `8`, green — `"Verified"`): explicitly verified live
     (`verified_live`) in an optional local `compat-index.json` catalog.
  10. **Untested offline** (`Untested`, rank `9`, muted grey — `"Untested"` / `"Needs probe"`):
      standard plugins, scripts, meshes, textures, audio, UI XML, or animations with no
      detected DLL or overlap blockers offline, not yet live-verified or script-checked
      (including catalog `blocked_orig_probe`).

## 2. Data-file overlap matching (`mod_overlap`)

[design] `mod_overlap::OVERLAPS` keeps plugin matching (`files: &[&str]`) for
`.esp`/`.esm`/`.esl` entries and adds optional Data-relative file matching
(`data_files: &[&str]`, normalized ASCII lowercase with `/` separators) so INI-driven
and ScriptRunner-driven mods participate in the same warning table.

- `mod_overlap::find(plugins, row_on)` stays backward-compatible for plugin-only callers.
- `mod_overlap::find_with_files(plugins, data_files, row_on)` checks both enabled plugin
  names and Data-relative file paths (case-insensitive, normalizing `\` to `/` and
  ignoring optional leading `./`, `/`, or `data/` prefixes).
- **Better Flashlight NVSE overlap** [documented: `docs/spec-notes/better-flashlight-ini.md`]:
  `Data\Config\BetterFlashlightNVSE.ini` configures the player's Pip-Boy spotlight while
  the five overlapping NVForever Tweaks > Quality of Life > Flashlight rows
  (`flashlight-colour`, `flashlight-range`, `flashlight-brightness`,
  `flashlight-beam-width`, `flashlight-beam-softness`) also configure it. `Type` and
  `Shadows` are Tweaks-only and are excluded. Where a player has moved an overlapping row
  off its default, the Tweaks row wins; rows left at default take the INI values and do
  not trigger an overlap warning.

## 3. Known DLL classification (`mod_runtime`) and provenance boundaries

`mod_runtime::KNOWN_DLLS` classifies three small, non-destructive advisory categories of
Windows binary filenames. Every entry cites an existing repository document or source
file (`tests::known_dlls_are_unique_lowercase_and_cite_real_repo_sources`), and a ratchet
test (`tests::emulated_table_covers_script_vm_plugins`) enforces that every statically
registered plugin in `crates/fnv-script/src/vm/jip.rs::PLUGINS` is represented.

Provenance is separated explicitly into documented capabilities vs filename-mapping
hypotheses:

- **Documented native/emulated capabilities (`[documented]`):**
  - Statically registered script VM plugins in `crates/fnv-script/src/vm/jip.rs::PLUGINS`
    (`JIP NVSE Plugin`, `lutana_nvse`, `JohnnyGuitarNVSE`, `ShowOffNVSE Plugin`, `kNVSE`,
    `SUP NVSE Plugin`, `AnhNVSE`, `hNVSE`, `lStewieAl's Tweaks`, `UI Organizer Plugin`,
    `MCM Extensions`, `ClimateControl`, `Improved Console`, `ttw_nvse`, `itr-nvse`, `CUI`,
    `Extensions for NVSE`, `JIP PP LN`, `Plugins+`, `HighResLocalMaps`,
    `Engine Optimizations`) [documented: `docs/spec-notes/ext-version.md` and per-extender
    spec notes `ext-knvse.md`, `ext-showoff.md`, `ext-sup1.md`, `ext-anh.md`, `ext-itr.md`,
    `ext-jippp.md`, `ext-nx.md`, `ext-pp.md`, `ext-small.md`, `stewie-modular-inis.md`].
  - Native INI, XML, and UI/audio consumers implemented in-repo: `MCM.dll`
    (`docs/spec-notes/menu-xml.md` §10.2, `docs/spec-notes/mcm.md`), `ModernMinimap.dll`
    (`docs/spec-notes/local-map-ui-service.md`, `docs/spec-notes/menu-xml.md` §11), `yUI`
    (`docs/spec-notes/ysi-ui-injection.md`), `BetterFlashlightNVSE.ini`
    (`docs/spec-notes/better-flashlight-ini.md`), `BetterCaravan.ini`
    (`docs/spec-notes/caravan.md`), `MoonlightNVSE.ini` / `CloudUpgrade.ini`
    (`engine/nvforever/src/sky_ini.rs`), `ManOnFireNVSE.ini`
    (`crates/fnv-game/src/man_on_fire.rs`), `BulletSnap.ini`
    (`crates/fnv-combat/src/bullet_snap.rs`), `Sound Extender`
    (`docs/spec-notes/sound-extender.md`), `Base Object Swapper`
    (`docs/spec-notes/ext-small.md`), and `BookMenuRestored`
    (`docs/spec-notes/ext-version.md`).
  - Documented crash-causing external overlays: `rtsshooks64.dll` and
    `gtiii-osd64-vk.dll` [documented: `docs/design/player-reports.md` §3.2].
- **Advisory filename mappings (`[hypothesis]`):**
  - Mapping specific community archive filenames (including alternate spelling aliases
    such as `showoff_nvse.dll`/`showoffnvse.dll`, `sup_nvse.dll`/`supnvse.dll`,
    `soundextender.dll`/`sound_extender.dll`, xNVSE companion DLLs such as
    `nvse_1_4ng.dll`/`nvse_editor_1_4.dll`, NVHR CPU-variant DLLs `nvhr_*.dll`, standard
    D3D9/DXGI/DirectInput proxy DLL names `d3d9.dll`/`dxgi.dll`/`dinput8.dll`, and
    32-bit original-engine/D3D9 patch filenames under `SupersededNative`) to their
    advisory launcher category is `[hypothesis]` based on public mod archive layouts and
    the documented architectural rule that 64-bit NVForever supersedes 32-bit
    `FalloutNV.exe` memory/tick/D3D9 patches (`docs/design/extender-compat.md` §2,
    `docs/design/graphics-enhanced.md`, `docs/design/sharp-interface.md`,
    `docs/design/generated-lod.md`, `docs/design/player-body.md`, `docs/design/console.md`).
  - No third-party DLL binary, PDB, or implementation source was inspected. Because
    `KNOWN_DLLS` only drives non-destructive UI badges and tooltips (never disabling,
    reordering, or altering game execution), any unmapped filename fails safe to
    `Out of scope` (pure DLL-only) or `Partial (DLL)` (mixed content) for player review.

## 4. Non-destructive launcher rules and responsiveness

[design]:
- The launcher never disables, reorders, or removes mods based on compatibility status.
- `--mo2` remains strictly read-only (`docs/design/launcher-mods.md`).
- Attribution: originally authored by `@jojokengly` in `#10194` and aligned to `#6923`'s
  status ladder here.
