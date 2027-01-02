//! Offline, deterministic mod runtime classification shared by the launcher and tools
//! (`docs/spec-notes/mod-compat-runtime.md`, #5598, #6923).
//!
//! Never loads mod binaries, never reads game assets, and never guesses whether a mod was
//! "verified live". Classifies a mod folder strictly from the files present on disk against:
//! - [`KNOWN_DLLS`]: small, repo-documented tables of emulated NVSE plugins, superseded 32-bit
//!   engine fixes, and unsupported graphics/overlay injectors;
//! - automatic Day-0 detection of any other native `.dll` under `NVSE/Plugins/` or game root;
//! - active feature overlaps from [`crate::mod_overlap`]; and
//! - optional on-demand `fnvtool ext connections` script scan results.

use crate::mod_overlap;

/// Classification of a known native binary filename shipped by original-game mods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DllKind {
    /// NVSE / extender / INI plugin whose documented script API, INI contract, or runtime hook
    /// NVForever implements natively in Rust.
    Emulated,
    /// 32-bit / D3D9 patch or crash/memory/tick fix superseded natively by 64-bit NVForever.
    SupersededNative,
    /// Graphics hook, shader loader, or overlay injector incompatible with NVForever's wgpu
    /// renderer.
    UnsupportedInjector,
}

/// One documented native binary entry in [`KNOWN_DLLS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownDll {
    /// Lowercase binary filename (e.g. `"jip_nvse.dll"`).
    pub file: &'static str,
    /// Human-readable mod or plugin name.
    pub mod_name: &'static str,
    /// Runtime category.
    pub kind: DllKind,
    /// Registered `IsPluginInstalled` / `GetPluginVersion` name in
    /// `crates/fnv-script/src/vm/jip.rs` `PLUGINS`, when statically registered.
    pub registered_plugin: Option<&'static str>,
    /// Concise player-facing note in our own words.
    pub note: &'static str,
    /// In-repo document or source path documenting this entry or, for `[hypothesis]`
    /// `SupersededNative` / `UnsupportedInjector` filename mappings, the architectural
    /// document explaining why that category of 32-bit/D3D9 binary is not loaded.
    pub source: &'static str,
}

/// Repo-documented native binary classifications. Every entry cites a file that exists in this
/// repository (`tests::known_dlls_are_unique_lowercase_and_cite_real_repo_sources`), and
/// `tests::emulated_table_covers_script_vm_plugins` keeps [`KNOWN_DLLS`] aligned with
/// `fnv_script::vm::jip::PLUGINS`.
///
/// Provenance boundary (`docs/spec-notes/mod-compat-runtime.md` §3):
/// - Statically registered VM plugins, documented INI/UI/audio consumers, and documented crash
///   overlays (`rtsshooks64.dll`, `gtiii-osd64-vk.dll`) are `[documented]` in-repo.
/// - Specific community archive DLL filenames, alternate spelling aliases, and 32-bit
///   `FalloutNV.exe`/D3D9 patch filenames under `SupersededNative` / `UnsupportedInjector` are
///   advisory `[hypothesis]` filename mappings (non-destructive UI labels only; no DLL binaries
///   or source consulted).
pub const KNOWN_DLLS: &[KnownDll] = &[
    // --- Emulated script extenders, INI plugins & UI/anim hooks ---
    KnownDll {
        file: "nvse_1_4.dll",
        mod_name: "xNVSE",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever implements xNVSE syntax, values and functions natively without loading the 32-bit DLL",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvse_1_4ng.dll",
        mod_name: "xNVSE (No-Gore)",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever implements xNVSE syntax, values and functions natively without loading the 32-bit DLL",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvse_editor_1_4.dll",
        mod_name: "xNVSE (GECK Editor)",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "GECK editor DLL bundled with xNVSE; NVForever implements xNVSE natively",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvse_steam_loader.dll",
        mod_name: "xNVSE",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever implements xNVSE natively; the original Steam loader DLL is not needed",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvse_loader.exe",
        mod_name: "xNVSE",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever implements xNVSE natively; launch NVForever directly instead of nvse_loader.exe",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "jip_nvse.dll",
        mod_name: "JIP LN NVSE Plugin",
        kind: DllKind::Emulated,
        registered_plugin: Some("JIP NVSE Plugin"),
        note: "JIP LN script functions, events and Script Runner are built into NVForever",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "lutana_nvse.dll",
        mod_name: "Lutana NVSE Plugin",
        kind: DllKind::Emulated,
        registered_plugin: Some("lutana_nvse"),
        note: "Legacy Lutana NVSE functions are built into NVForever's JIP LN layer",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "johnnyguitar.dll",
        mod_name: "JohnnyGuitar NVSE",
        kind: DllKind::Emulated,
        registered_plugin: Some("JohnnyGuitarNVSE"),
        note: "JohnnyGuitar NVSE script functions and events are built into NVForever",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "showoffnvse.dll",
        mod_name: "ShowOff xNVSE",
        kind: DllKind::Emulated,
        registered_plugin: Some("ShowOffNVSE Plugin"),
        note: "ShowOff xNVSE functions and pre-activation hooks are built into NVForever",
        source: "docs/spec-notes/ext-showoff.md",
    },
    KnownDll {
        file: "showoff_nvse.dll",
        mod_name: "ShowOff xNVSE",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "ShowOff xNVSE functions and pre-activation hooks are built into NVForever",
        source: "docs/spec-notes/ext-showoff.md",
    },
    KnownDll {
        file: "knvse.dll",
        mod_name: "kNVSE Animation Plugin",
        kind: DllKind::Emulated,
        registered_plugin: Some("kNVSE"),
        note: "kNVSE AnimGroupOverride JSON folders and kNVSE.ini rules are handled natively",
        source: "docs/spec-notes/ext-knvse.md",
    },
    KnownDll {
        file: "supnvse.dll",
        mod_name: "SUP NVSE Plugin",
        kind: DllKind::Emulated,
        registered_plugin: Some("SUP NVSE Plugin"),
        note: "SUP NVSE offline script functions and HUD/JSON helpers are built into NVForever",
        source: "docs/spec-notes/ext-sup1.md",
    },
    KnownDll {
        file: "sup_nvse.dll",
        mod_name: "SUP NVSE Plugin",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "SUP NVSE offline script functions and HUD/JSON helpers are built into NVForever",
        source: "docs/spec-notes/ext-sup1.md",
    },
    KnownDll {
        file: "anhnvse.dll",
        mod_name: "AnhNVSE",
        kind: DllKind::Emulated,
        registered_plugin: Some("AnhNVSE"),
        note: "AnhNVSE math, string and utility functions are built into NVForever",
        source: "docs/spec-notes/ext-anh.md",
    },
    KnownDll {
        file: "hnvse.dll",
        mod_name: "hNVSE",
        kind: DllKind::Emulated,
        registered_plugin: Some("hNVSE"),
        note: "hNVSE script functions are built into NVForever",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "nvse_stewie_tweaks.dll",
        mod_name: "lStewieAl's Tweaks",
        kind: DllKind::Emulated,
        registered_plugin: Some("lStewieAl's Tweaks"),
        note: "Supported tweaks live on Settings > Tweaks and modular Tweaks\\INIs are read natively",
        source: "docs/spec-notes/stewie-modular-inis.md",
    },
    KnownDll {
        file: "ui_organizer.dll",
        mod_name: "UIO - User Interface Organizer",
        kind: DllKind::Emulated,
        registered_plugin: Some("UI Organizer Plugin"),
        note: "NVForever reads Data\\uio\\public lists and patches menu XML natively",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "yui.dll",
        mod_name: "yUI - User Ynterface",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads yUI/ySI configuration and XML tiles natively when Data files are present",
        source: "docs/spec-notes/ysi-ui-injection.md",
    },
    KnownDll {
        file: "mcm.dll",
        mod_name: "The Mod Configuration Menu (MCM)",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads MCM XML menus, MCM list functions and native MCM settings without loading MCM.dll",
        source: "docs/spec-notes/menu-xml.md",
    },
    KnownDll {
        file: "mcmextender.dll",
        mod_name: "MCM Extender",
        kind: DllKind::Emulated,
        registered_plugin: Some("MCM Extensions"),
        note: "Data\\MCM\\*.json menus and MCM Extender bindings are handled natively",
        source: "docs/spec-notes/mcm.md",
    },
    KnownDll {
        file: "mcm_extender.dll",
        mod_name: "MCM Extender",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "Data\\MCM\\*.json menus and MCM Extender bindings are handled natively",
        source: "docs/spec-notes/mcm.md",
    },
    KnownDll {
        file: "modernminimap.dll",
        mod_name: "Modern Minimap",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever supplies the Modern Minimap local-map picture and UIO integration natively",
        source: "docs/spec-notes/local-map-ui-service.md",
    },
    KnownDll {
        file: "bulletsnap.dll",
        mod_name: "Bullet Snap - ReRedux",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads BulletSnap.ini and plays projectile pass-by snap audio natively",
        source: "crates/fnv-combat/src/bullet_snap.rs",
    },
    KnownDll {
        file: "climatecontrol.dll",
        mod_name: "Climate Control NVSE",
        kind: DllKind::Emulated,
        registered_plugin: Some("ClimateControl"),
        note: "Weather transition tracking and GetOutgoingWeather are built into NVForever",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "improved_console.dll",
        mod_name: "Improved Console (NVSE)",
        kind: DllKind::Emulated,
        registered_plugin: Some("Improved Console"),
        note: "Persistent console locals and expression printing are built into NVForever's console",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "ttw_nvse.dll",
        mod_name: "TTW NVSE Plugin",
        kind: DllKind::Emulated,
        registered_plugin: Some("ttw_nvse"),
        note: "TTW NVSE script functions and TTW.ini hooks are handled natively",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "itr-nvse.dll",
        mod_name: "ITR NVSE",
        kind: DllKind::Emulated,
        registered_plugin: Some("itr-nvse"),
        note: "ITR NVSE functions and events are built into NVForever",
        source: "docs/spec-notes/ext-itr.md",
    },
    KnownDll {
        file: "cacheui.dll",
        mod_name: "CacheUI",
        kind: DllKind::Emulated,
        registered_plugin: Some("CacheUI"),
        note: "CacheUI script queries are built into NVForever",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "nvse_extender.dll",
        mod_name: "Extensions for NVSE (NX)",
        kind: DllKind::Emulated,
        registered_plugin: Some("Extensions for NVSE"),
        note: "NX variable storage functions are built into NVForever",
        source: "docs/spec-notes/ext-nx.md",
    },
    KnownDll {
        file: "jip_pp_ln.dll",
        mod_name: "JIP PP LN",
        kind: DllKind::Emulated,
        registered_plugin: Some("JIP PP LN"),
        note: "JIP PP LN model and attachment functions are built into NVForever",
        source: "docs/spec-notes/ext-jippp.md",
    },
    KnownDll {
        file: "ppnvse.dll",
        mod_name: "Plugins+ (ppNVSE)",
        kind: DllKind::Emulated,
        registered_plugin: Some("Plugins+"),
        note: "Plugins+ Devkit and script functions are handled natively",
        source: "docs/spec-notes/ext-pp.md",
    },
    KnownDll {
        file: "highreslocalmaps.dll",
        mod_name: "High Resolution Local Maps",
        kind: DllKind::Emulated,
        registered_plugin: Some("HighResLocalMaps"),
        note: "NVForever renders high-resolution local maps natively and reads HighResLocalMaps.ini",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "moonlightnvse.dll",
        mod_name: "MoonlightNVSE",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads NVSE\\Plugins\\MoonlightNVSE.ini natively",
        source: "engine/nvforever/src/sky_ini.rs",
    },
    KnownDll {
        file: "cloudupgrade.dll",
        mod_name: "Cloud Upgrade NVSE",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads NVSE\\Plugins\\CloudUpgrade.ini natively",
        source: "engine/nvforever/src/sky_ini.rs",
    },
    KnownDll {
        file: "betterflashlightnvse.dll",
        mod_name: "Better Flashlight NVSE",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads Data\\Config\\BetterFlashlightNVSE.ini natively",
        source: "docs/spec-notes/better-flashlight-ini.md",
    },
    KnownDll {
        file: "bettercaravan.dll",
        mod_name: "Better Caravan",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads NVSE\\Plugins\\BetterCaravan.ini natively",
        source: "docs/spec-notes/caravan.md",
    },
    KnownDll {
        file: "manonfirenvse.dll",
        mod_name: "Man On Fire NVSE",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads NVSE\\Plugins\\ManOnFireNVSE.ini natively",
        source: "crates/fnv-game/src/man_on_fire.rs",
    },
    KnownDll {
        file: "sound_extender.dll",
        mod_name: "Sound Extender",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever indexes Sound Extender rules natively without the 32-bit DLL",
        source: "docs/spec-notes/sound-extender.md",
    },
    KnownDll {
        file: "soundextender.dll",
        mod_name: "Sound Extender",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever indexes Sound Extender rules natively without the 32-bit DLL",
        source: "docs/spec-notes/sound-extender.md",
    },
    KnownDll {
        file: "baseobjectswapper.dll",
        mod_name: "Base Object Swapper (BOS)",
        kind: DllKind::Emulated,
        registered_plugin: None,
        note: "NVForever reads BOS swap INI rules natively",
        source: "docs/spec-notes/ext-small.md",
    },
    KnownDll {
        file: "bookmenurestored.dll",
        mod_name: "BookMenuRestored",
        kind: DllKind::Emulated,
        registered_plugin: Some("Book Menu Restored"),
        note: "Standalone BookMenu support is built into NVForever",
        source: "docs/spec-notes/ext-version.md",
    },
    // --- Superseded 32-bit / D3D9 engine fixes ---
    KnownDll {
        file: "nvtf.dll",
        mod_name: "New Vegas Tick Fix (NVTF)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit FalloutNV.exe tick/timer patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "d3dx9_38.dll",
        mod_name: "New Vegas Heap Replacer (NVHR)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit FalloutNV.exe allocator DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvhr_avx.dll",
        mod_name: "New Vegas Heap Replacer (NVHR)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit NVHR allocator variant DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvhr_avx2.dll",
        mod_name: "New Vegas Heap Replacer (NVHR)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit NVHR allocator variant DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvhr_avx512.dll",
        mod_name: "New Vegas Heap Replacer (NVHR)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit NVHR allocator variant DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvhr_ia32.dll",
        mod_name: "New Vegas Heap Replacer (NVHR)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit NVHR allocator variant DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvhr_sse.dll",
        mod_name: "New Vegas Heap Replacer (NVHR)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit NVHR allocator variant DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvhr_sse2.dll",
        mod_name: "New Vegas Heap Replacer (NVHR)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit NVHR allocator variant DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvse_ultrawide_fix.dll",
        mod_name: "Ultrawide Black Box Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit UI patch DLL; not loaded by 64-bit NVForever (widescreen/ultrawide layout is built in)",
        source: "docs/design/sharp-interface.md",
    },
    KnownDll {
        file: "mlf.dll",
        mod_name: "FNV Mod Limit Fix (MLF)",
        kind: DllKind::SupersededNative,
        registered_plugin: Some("MLF"),
        note: "Not needed: NVForever has no 32-bit stdio file-handle cap (reported installed for mod checks)",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "onetweak.dll",
        mod_name: "OneTweak",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit window/alt-tab patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "crashlogger.dll",
        mod_name: "Crash Logger",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        note: "Not needed: NVForever writes its own crash logs and minidumps under the home folder",
        source: "docs/design/player-reports.md",
    },
    KnownDll {
        file: "nvac.dll",
        mod_name: "NVAC - New Vegas Anti Crash",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit FalloutNV.exe exception-patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "sr_new_vegas_stutter_remover.dll",
        mod_name: "New Vegas Stutter Remover (NVSR)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit original-engine hook DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "nvse_console_clipboard.dll",
        mod_name: "Console Paste Support",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        note: "Not needed: clipboard copy and paste are built into NVForever's console",
        source: "docs/design/console.md",
    },
    KnownDll {
        file: "engineoptimizations.dll",
        mod_name: "Engine Optimizations",
        kind: DllKind::SupersededNative,
        registered_plugin: Some("Engine Optimizations"),
        note: "Not needed: 32-bit original-engine patch not loaded by NVForever (reported installed for mod checks)",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "actorcausesavebloatfix.dll",
        mod_name: "ActorCause Save Bloat Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit original-engine save-bloat patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "weapon_lag_fix.dll",
        mod_name: "Fast Weapon Lag Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit original-engine patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "combatlagfix.dll",
        mod_name: "Combat Lag Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit original-engine patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "vatslagfix.dll",
        mod_name: "VATS Lag Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit original-engine patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "zlibupdate.dll",
        mod_name: "zlib Update",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit decompression library DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "slowmotionphysicsfix.dll",
        mod_name: "Slow Motion Physics Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit physics patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "hdpipboy.dll",
        mod_name: "High Resolution Screens (HDPipboy)",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit UI patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/sharp-interface.md",
    },
    KnownDll {
        file: "improvedlightingshaders.dll",
        mod_name: "Improved Lighting Shaders",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 shader patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "depthresolve.dll",
        mod_name: "Depth Resolve",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 depth-buffer patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "fogculling.dll",
        mod_name: "Fog-Based Object Culling",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 culling patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "viewmodelshakefix.dll",
        mod_name: "Viewmodel Shake Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit original-engine precision patch DLL; not loaded by 64-bit NVForever",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "viewmodel shading fix.dll",
        mod_name: "Viewmodel Shading Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 viewmodel lighting patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "pipboyshadingfix.dll",
        mod_name: "Pip-Boy Shading Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 Pip-Boy shading patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "muzzleflashfix.dll",
        mod_name: "Muzzle Flash Light Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 light-slot patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "alphafixes.dll",
        mod_name: "Alpha Rendering Tweaks",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 alpha-blend patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "externalemittancefix.dll",
        mod_name: "External Emittance Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 emittance patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "dof-fix.dll",
        mod_name: "Depth of Field Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 DoF patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "lod fixes.dll",
        mod_name: "LOD Fixes",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit LOD patch DLL; not loaded by 64-bit NVForever's renderer",
        source: "docs/design/generated-lod.md",
    },
    KnownDll {
        file: "lodflickerfix.dll",
        mod_name: "LOD Flicker Fix",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit depth/LOD patch DLL; not loaded by 64-bit NVForever's renderer",
        source: "docs/design/generated-lod.md",
    },
    KnownDll {
        file: "highresbloom.dll",
        mod_name: "High Resolution Bloom",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 bloom patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "highreswaterdepth.dll",
        mod_name: "High Resolution Water Depth",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 water patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "dynamicreflections.dll",
        mod_name: "Dynamic Reflections",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        // [hypothesis] filename mapping
        note: "32-bit D3D9 reflection patch DLL; not loaded by 64-bit NVForever's wgpu renderer",
        source: "docs/design/graphics-enhanced.md",
    },
    KnownDll {
        file: "nvse_enhancedcamera.dll",
        mod_name: "New Vegas - Enhanced Camera",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        note: "Not needed: first-person body visibility is built into Gameplay > Camera > First-person body",
        source: "docs/design/player-body.md",
    },
    KnownDll {
        file: "falloutnvpatch.exe",
        mod_name: "FNV 4GB Patcher",
        kind: DllKind::SupersededNative,
        registered_plugin: None,
        note: "Not needed: NVForever is a native 64-bit program with no 2 GiB address cap",
        source: "docs/spec-notes/ext-version.md",
    },
    // --- Unsupported injectors & shader loaders ---
    KnownDll {
        file: "d3d9.dll",
        mod_name: "D3D9 Proxy / ENB / DXVK",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Unsupported: 32-bit Direct3D 9 proxy DLLs do not load in NVForever's native wgpu renderer",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "dinput8.dll",
        mod_name: "DirectInput8 Proxy Hook",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Unsupported: 32-bit DirectInput8 proxy DLLs do not load in 64-bit NVForever",
        source: "docs/design/player-reports.md",
    },
    KnownDll {
        file: "dxgi.dll",
        mod_name: "DXGI Proxy / ReShade / Upscaler Hook",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Unsupported: external DXGI proxy injectors interfere with NVForever's renderer",
        source: "docs/design/player-reports.md",
    },
    KnownDll {
        file: "enbseries.dll",
        mod_name: "ENBSeries",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Unsupported: ENB targets Direct3D 9 on the original engine",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "reshade64.dll",
        mod_name: "ReShade",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Unsupported: ReShade overlays conflict with NVForever's renderer and crash reporting",
        source: "docs/design/player-reports.md",
    },
    KnownDll {
        file: "reshade32.dll",
        mod_name: "ReShade (32-bit)",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Unsupported: 32-bit ReShade does not load in 64-bit NVForever",
        source: "docs/design/player-reports.md",
    },
    KnownDll {
        file: "newvegasreloaded.dll",
        mod_name: "New Vegas Reloaded (NVR)",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Unsupported: NVR hooks Direct3D 9 on the original executable",
        source: "docs/spec-notes/ext-version.md",
    },
    KnownDll {
        file: "fallout shader loader.dll",
        mod_name: "Fallout Shader Loader",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Unsupported: Direct3D 9 shader loaders do not run on NVForever's wgpu renderer",
        source: "docs/design/extender-compat.md",
    },
    KnownDll {
        file: "rtsshooks64.dll",
        mod_name: "RivaTuner Statistics Server (RTSS)",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Known crash-causing overlay hook; exclude nvforever.exe in RTSS",
        source: "docs/design/player-reports.md",
    },
    KnownDll {
        file: "gtiii-osd64-vk.dll",
        mod_name: "ASUS GPU Tweak III OSD",
        kind: DllKind::UnsupportedInjector,
        registered_plugin: None,
        note: "Known crash-causing Vulkan overlay hook; disable the OSD for nvforever.exe",
        source: "docs/design/player-reports.md",
    },
];

/// Looks up a binary filename (path or bare filename, any case) in [`KNOWN_DLLS`].
pub fn lookup_dll(path_or_name: &str) -> Option<&'static KnownDll> {
    let base = path_or_name.rsplit(['/', '\\']).next().unwrap_or(path_or_name).trim();
    KNOWN_DLLS.iter().find(|k| k.file.eq_ignore_ascii_case(base))
}

/// Aggregated script connection scan counts for one mod (from `fnvtool ext connections`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScriptScanRow {
    pub units: usize,
    pub compile_errors: usize,
    pub unknown_functions: usize,
    pub unhandled_calls: usize,
    pub stub_calls: usize,
    /// Up to a bounded list of offending function names for tooltip display.
    pub missing_names: Vec<String>,
}

impl ScriptScanRow {
    /// Total blocking script issues (compile fallbacks + unknown + unhandled functions).
    pub fn blocker_count(&self) -> usize {
        self.compile_errors + self.unknown_functions + self.unhandled_calls
    }

    pub fn has_issues(&self) -> bool {
        self.blocker_count() > 0 || self.stub_calls > 0
    }
}

/// Optional catalog metadata matched from a local `compat-index.json`
/// (`nvforever.modcompat.catalog/1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogHint {
    pub status: String,
    pub check_depth: String,
    pub tested_commit: Option<String>,
    pub notes: String,
}

/// Highest-priority offline compatibility classification for a mod folder row, aligned to `#6923`'s
/// status ladder. Variant order matches [`CompatStatus::severity_rank`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CompatStatus {
    /// Known unsupported injector (`d3d9.dll`, `dxgi.dll`, NVR, ReShade, ENB), a pure DLL-only
    /// mod shipping an unemulated 32-bit DLL with no game plugins/assets, or a catalog
    /// `out_of_scope` entry.
    OutOfScope,
    /// On-demand `fnvtool ext connections` found compile fallbacks or missing/unhandled calls.
    ScriptIssues,
    /// Mixed mod whose plugins/assets still load alongside an unemulated 32-bit DLL
    /// (`Partial (DLL)`), stub-only script calls (`Partial (N)`), or a catalog
    /// `partial_issues` / `regressed` entry.
    Partial,
    /// Active overlap with an enabled NVForever setting (`mod_overlap`).
    Overlaps,
    /// Mod folder only ships superseded 32-bit/D3D9 engine fixes (not needed on NVForever), or a
    /// catalog `native_obsolete` entry.
    BuiltIn,
    /// Ships a known emulated extender/INI/UI DLL handled natively.
    Emulated,
    /// Catalog `loads_only` entry: loads cleanly, player-facing actions not yet verified live.
    LoadsOnly,
    /// Statically checked clean by `fnvtool ext connections` (`Scripts OK`) or marked
    /// `static_scanned` / `verified_static` in an optional local `compat-index.json` catalog.
    /// Kept separate from [`CompatStatus::Verified`] so static checks never rank as live-verified.
    StaticScanned,
    /// Verified live (`verified_live`) in an optional local `compat-index.json` catalog.
    Verified,
    /// Ordinary data/plugin/asset mod with no detected runtime blockers offline, not yet
    /// live-verified or script-checked (`Untested`, or catalog `blocked_orig_probe`).
    Untested,
}

impl CompatStatus {
    /// Severity rank used for Compat-column sorting (`0` = most actionable issue, `9` = untested).
    pub fn severity_rank(self) -> u8 {
        match self {
            Self::OutOfScope => 0,
            Self::ScriptIssues => 1,
            Self::Partial => 2,
            Self::Overlaps => 3,
            Self::BuiltIn => 4,
            Self::Emulated => 5,
            Self::LoadsOnly => 6,
            Self::StaticScanned => 7,
            Self::Verified => 8,
            Self::Untested => 9,
        }
    }

    /// Whether this status represents a compatibility problem or active overlap.
    pub fn is_issue(self) -> bool {
        matches!(self, Self::OutOfScope | Self::ScriptIssues | Self::Partial | Self::Overlaps)
    }

    /// Whether this status indicates NVForever provides the functionality natively or via emulation.
    pub fn is_built_in_or_emulated(self) -> bool {
        matches!(self, Self::BuiltIn | Self::Emulated)
    }
}

/// Complete offline assessment for one mod folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModAssessment {
    pub status: CompatStatus,
    /// Short cell label for the Mods page Compatibility column (`""` for plain `Ready` rows
    /// unless a script scan confirmed clean units).
    pub badge: String,
    /// One-line summary for tooltip header.
    pub summary: String,
    /// Detailed bullet lines for tooltip body.
    pub details: Vec<String>,
    /// All native `.dll`/`.exe` binaries inspected inside this mod folder.
    pub binaries: Vec<String>,
}

fn is_binary_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".dll") || lower.ends_with(".exe")
}

fn is_game_content_file(path: &str) -> bool {
    let norm = mod_overlap::normalize_data_path(path);
    if norm.is_empty() {
        return false;
    }
    if norm.ends_with(".esp") || norm.ends_with(".esm") || norm.ends_with(".esl") || norm.ends_with(".bsa") {
        return true;
    }
    // Loose content folders (meshes, textures, menus, sound, music, scripts, config, uio, etc.)
    // excluding pure NVSE\Plugins\<dll/ini/txt> folders belonging solely to a superseded DLL.
    if let Some((first, rest)) = norm.split_once('/') {
        if first == "nvse" {
            return rest.starts_with("plugins/scripts/") || rest.starts_with("user_defined_functions/");
        }
        return matches!(
            first,
            "meshes" | "textures" | "menus" | "sound" | "music" | "video" | "shaders" | "lodsettings" | "distantlod" | "uio" | "mcm" | "config"
        );
    }
    false
}

/// Safely shortens an optional catalog commit label for tooltip display without byte-slicing
/// multibyte UTF-8 strings (returns at most 10 Unicode scalar values).
fn short_commit_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(10).collect())
}

/// Assesses one mod folder offline from its already-scanned Data-relative `files`,
/// `top_level` entries, active `overlaps` matching this mod, and optional `script_scan`.
pub fn assess_mod(
    files: &[String],
    top_level: &[String],
    overlaps: &[mod_overlap::Found],
    script_scan: Option<&ScriptScanRow>,
) -> ModAssessment {
    assess_mod_with_catalog(files, top_level, overlaps, script_scan, None)
}

/// Same as [`assess_mod`], also folding in an optional local `compat-index.json` [`CatalogHint`].
pub fn assess_mod_with_catalog(
    files: &[String],
    top_level: &[String],
    overlaps: &[mod_overlap::Found],
    script_scan: Option<&ScriptScanRow>,
    catalog: Option<&CatalogHint>,
) -> ModAssessment {
    let mut binaries: Vec<String> = Vec::new();
    let mut push_bin = |raw: &str| {
        let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
        if !base.is_empty() && !binaries.iter().any(|b| b.eq_ignore_ascii_case(base)) {
            binaries.push(base.to_string());
        }
    };

    for f in files {
        if is_binary_file(f) {
            push_bin(f);
        }
    }
    for t in top_level {
        if is_binary_file(t) {
            push_bin(t);
        }
    }

    let mut unsupported_injectors: Vec<(&str, &KnownDll)> = Vec::new();
    let mut unknown_dlls: Vec<&str> = Vec::new();
    let mut emulated: Vec<(&str, &KnownDll)> = Vec::new();
    let mut superseded: Vec<(&str, &KnownDll)> = Vec::new();

    for bin in &binaries {
        match lookup_dll(bin) {
            Some(k) if k.kind == DllKind::UnsupportedInjector => unsupported_injectors.push((bin.as_str(), k)),
            Some(k) if k.kind == DllKind::Emulated => emulated.push((bin.as_str(), k)),
            Some(k) if k.kind == DllKind::SupersededNative => superseded.push((bin.as_str(), k)),
            Some(_) => {}
            None => {
                // Only flag `.dll` as an unsupported native binary; helper `.exe` tools (e.g.
                // patchers/installers left in a mod folder) are ignored unless explicitly listed.
                if bin.to_ascii_lowercase().ends_with(".dll") {
                    unknown_dlls.push(bin.as_str());
                }
            }
        }
    }

    let has_content = files.iter().any(|f| is_game_content_file(f));
    let mut details: Vec<String> = Vec::new();

    for (bin, k) in &unsupported_injectors {
        details.push(format!("Injector `{bin}` ({}): {}.", k.mod_name, k.note));
    }
    for bin in &unknown_dlls {
        if has_content {
            details.push(format!(
                "Native DLL `{bin}` is not emulated and will be skipped, while this mod's plugins, XML, meshes and assets still load normally."
            ));
        } else {
            details.push(format!(
                "Native DLL `{bin}` is not emulated by NVForever (64-bit NVForever does not load 32-bit x86 NVSE DLLs)."
            ));
        }
    }
    if let Some(scan) = script_scan {
        if scan.has_issues() {
            let mut parts = Vec::new();
            if scan.compile_errors > 0 {
                parts.push(format!("{} script compile fallback(s)", scan.compile_errors));
            }
            if scan.unknown_functions > 0 {
                parts.push(format!("{} unknown function(s)", scan.unknown_functions));
            }
            if scan.unhandled_calls > 0 {
                parts.push(format!("{} unhandled function(s)", scan.unhandled_calls));
            }
            if scan.stub_calls > 0 {
                parts.push(format!("{} stub function(s)", scan.stub_calls));
            }
            let sample = if scan.missing_names.is_empty() {
                String::new()
            } else {
                format!(": {}", scan.missing_names.join(", "))
            };
            details.push(format!("Script scan (`fnvtool ext connections`): {}{sample}.", parts.join(", ")));
        } else if scan.units > 0 {
            details.push(format!("Script scan: {} compiled script unit(s) checked with 0 missing or stub calls.", scan.units));
        }
    }
    for ov in overlaps {
        details.push(ov.line());
    }
    for (bin, k) in &superseded {
        details.push(format!("Superseded `{bin}` ({}): {}.", k.mod_name, k.note));
    }
    for (bin, k) in &emulated {
        details.push(format!("Emulated `{bin}` ({}): {}.", k.mod_name, k.note));
    }
    if let Some(cat) = catalog {
        let short_sha = cat.tested_commit.as_deref().and_then(short_commit_label);
        let depth = if cat.check_depth.is_empty() || cat.check_depth == "none" { "" } else { cat.check_depth.as_str() };
        let mut line = format!("Catalog status: {}", cat.status);
        if !depth.is_empty() {
            line.push_str(&format!(" ({depth})"));
        }
        if let Some(sha) = short_sha {
            line.push_str(&format!(" on commit {sha}"));
        }
        if !cat.notes.is_empty() {
            line.push_str(&format!(" — {}", cat.notes));
        }
        details.push(line);
    }

    // Rank 0: OutOfScope (pure injector, pure unemulated DLL, or catalog `out_of_scope`).
    if !unsupported_injectors.is_empty() && !has_content && emulated.is_empty() {
        let first = unsupported_injectors[0].0;
        let summary = format!("Out of scope: unsupported injector `{first}` detected.");
        return ModAssessment { status: CompatStatus::OutOfScope, badge: "Out of scope".to_string(), summary, details, binaries };
    }

    if !unknown_dlls.is_empty() && !has_content && emulated.is_empty() {
        let first = unknown_dlls[0];
        let summary = format!("Out of scope: pure native DLL `{first}` is not emulated by NVForever.");
        return ModAssessment { status: CompatStatus::OutOfScope, badge: "Out of scope".to_string(), summary, details, binaries };
    }

    if let Some(cat) = catalog.filter(|c| c.status == "out_of_scope") {
        let summary = if cat.notes.is_empty() {
            "ModCompat catalog marks this mod out of scope on NVForever.".to_string()
        } else {
            cat.notes.clone()
        };
        return ModAssessment { status: CompatStatus::OutOfScope, badge: "Out of scope".to_string(), summary, details, binaries };
    }

    // Rank 1: ScriptIssues (compile fallbacks or unknown/unhandled calls).
    if let Some(scan) = script_scan.filter(|s| s.blocker_count() > 0) {
        let count = scan.blocker_count();
        let badge = if scan.compile_errors > 0 && scan.unknown_functions + scan.unhandled_calls == 0 {
            format!("Compile ({})", scan.compile_errors)
        } else {
            format!("Missing ({count})")
        };
        let summary = format!("Script scan found {count} uncompiled or missing function call(s).");
        return ModAssessment { status: CompatStatus::ScriptIssues, badge, summary, details, binaries };
    }

    // Rank 2: Partial (mixed injector or unknown DLL, stub-only script calls, or catalog `partial_issues` / `regressed`).
    if !unsupported_injectors.is_empty() {
        let first = unsupported_injectors[0].0;
        let summary = format!("Plugins/assets load normally, but unsupported injector `{first}` is skipped.");
        return ModAssessment { status: CompatStatus::Partial, badge: "Partial (DLL)".to_string(), summary, details, binaries };
    }

    if !unknown_dlls.is_empty() {
        let first = unknown_dlls[0];
        let summary = format!("Plugins/assets load normally, but native DLL `{first}` is skipped (not emulated).");
        return ModAssessment { status: CompatStatus::Partial, badge: "Partial (DLL)".to_string(), summary, details, binaries };
    }

    if let Some(scan) = script_scan.filter(|s| s.stub_calls > 0) {
        return ModAssessment {
            status: CompatStatus::Partial,
            badge: format!("Partial ({})", scan.stub_calls),
            summary: format!("Script scan found {} stub-only function call(s).", scan.stub_calls),
            details,
            binaries,
        };
    }

    if let Some(cat) = catalog.filter(|c| c.status == "partial_issues" || c.status == "regressed") {
        let summary = if cat.notes.is_empty() {
            "ModCompat catalog reports known partial issues on the tested NVForever build.".to_string()
        } else {
            cat.notes.clone()
        };
        return ModAssessment { status: CompatStatus::Partial, badge: "Partial".to_string(), summary, details, binaries };
    }

    // Rank 3: Overlaps (active overlap with an enabled NVForever setting).
    if let Some(first) = overlaps.first() {
        let badge = if overlaps.len() == 1 {
            format!("Overlaps {}", first.overlap.feature)
        } else {
            format!("Overlaps ({})", overlaps.len())
        };
        let summary = first.line();
        return ModAssessment { status: CompatStatus::Overlaps, badge, summary, details, binaries };
    }

    // Rank 4: BuiltIn (pure superseded 32-bit/D3D9 patch DLL or catalog `native_obsolete`).
    if !superseded.is_empty() && !has_content && emulated.is_empty() {
        let first = superseded[0].1;
        return ModAssessment {
            status: CompatStatus::BuiltIn,
            badge: "Built-in".to_string(),
            summary: format!("{} is a 32-bit/D3D9 binary not loaded by 64-bit NVForever.", first.mod_name),
            details,
            binaries,
        };
    }

    if let Some(cat) = catalog.filter(|c| c.status == "native_obsolete") {
        let summary = if cat.notes.is_empty() {
            "ModCompat catalog marks this mod obsolete/built-in on NVForever.".to_string()
        } else {
            cat.notes.clone()
        };
        return ModAssessment { status: CompatStatus::BuiltIn, badge: "Built-in".to_string(), summary, details, binaries };
    }

    // Catalog confirmation can upgrade an emulated-DLL mod (keeping the `Emulated` detail line).
    if let Some(cat) = catalog {
        if cat.status == "verified_live" {
            return ModAssessment {
                status: CompatStatus::Verified,
                badge: "Verified".to_string(),
                summary: "Verified live in the ModCompat catalog on NVForever.".to_string(),
                details,
                binaries,
            };
        }
        if cat.status == "loads_only" {
            return ModAssessment {
                status: CompatStatus::LoadsOnly,
                badge: "Loads only".to_string(),
                summary: "Loads cleanly in the ModCompat catalog; player-facing actions not yet verified live.".to_string(),
                details,
                binaries,
            };
        }
    }

    // Rank 5: Emulated extender/INI/UI plugin.
    if !emulated.is_empty() {
        let first = emulated[0].1;
        return ModAssessment {
            status: CompatStatus::Emulated,
            badge: "Emulated".to_string(),
            summary: format!("{} is emulated by NVForever without loading the 32-bit DLL.", first.mod_name),
            details,
            binaries,
        };
    }

    // Rank 7: StaticScanned (catalog `static_scanned` / `verified_static` or clean script scan).
    if catalog.is_some_and(|c| c.status == "static_scanned" || c.status == "verified_static") {
        return ModAssessment {
            status: CompatStatus::StaticScanned,
            badge: "Static scanned".to_string(),
            summary: "Statically scanned in the ModCompat catalog (not yet verified live).".to_string(),
            details,
            binaries,
        };
    }

    if let Some(scan) = script_scan.filter(|s| s.units > 0) {
        return ModAssessment {
            status: CompatStatus::StaticScanned,
            badge: "Scripts OK".to_string(),
            summary: format!("Script check clean: {} script unit(s) checked with 0 missing or stub calls (not verified live).", scan.units),
            details,
            binaries,
        };
    }

    if catalog.is_some_and(|c| c.status == "blocked_orig_probe") {
        return ModAssessment {
            status: CompatStatus::Untested,
            badge: "Needs probe".to_string(),
            summary: "Blocked pending an original-game reference check.".to_string(),
            details,
            binaries,
        };
    }

    ModAssessment {
        status: CompatStatus::Untested,
        badge: "Untested".to_string(),
        summary: "No unsupported DLLs or active feature overlaps detected offline (not yet live-verified or script-checked).".to_string(),
        details,
        binaries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn known_dlls_are_unique_lowercase_and_cite_real_repo_sources() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut seen = HashSet::new();
        for entry in KNOWN_DLLS {
            assert!(seen.insert(entry.file), "duplicate DLL entry: {}", entry.file);
            assert_eq!(entry.file, entry.file.to_ascii_lowercase(), "{} must be lowercase", entry.file);
            assert!(!entry.mod_name.is_empty() && !entry.note.is_empty(), "{}", entry.file);
            assert!(!entry.note.ends_with('.'), "{}: note should not end with period", entry.file);
            for tag in ["[hypothesis", "[design", "[documented", "[observed"] {
                assert!(!entry.note.contains(tag), "{}: player-facing note must not contain provenance tag {tag}", entry.file);
            }
            assert!(
                entry.source.starts_with("docs/") || entry.source.starts_with("crates/") || entry.source.starts_with("engine/"),
                "{}: source must point inside repo",
                entry.file
            );
            let path = entry.source.split_whitespace().next().unwrap();
            assert!(root.join(path).is_file(), "{}: source {path} not found", entry.file);
        }
    }

    /// Ratchet test: every statically registered plugin in `crates/fnv-script/src/vm/jip.rs`
    /// `PLUGINS` (except pure aliases like `"JIP LN NVSE"`) must have a matching entry in
    /// [`KNOWN_DLLS`] so the launcher never falls out of sync with the engine.
    #[test]
    fn emulated_table_covers_script_vm_plugins() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let jip_rs = std::fs::read_to_string(root.join("crates/fnv-script/src/vm/jip.rs"))
            .expect("read crates/fnv-script/src/vm/jip.rs");
        let start = jip_rs.find("pub const PLUGINS:").expect("find PLUGINS");
        let rest = &jip_rs[start..];
        let body_start = rest.find("= &[").expect("start = &[") + 4;
        let after_start = &rest[body_start..];
        let body_end = after_start.find("\n];").or_else(|| after_start.find("\r\n];")).expect("end ];");
        let body = &after_start[..body_end];

        let mut vm_plugins = Vec::new();
        for line in body.lines() {
            let trimmed = line.trim();
            if let Some(name) = trimmed.strip_prefix("(\"").and_then(|after| after.split('"').next()) {
                vm_plugins.push(name.to_string());
            }
        }
        assert!(vm_plugins.len() >= 20, "expected >= 20 PLUGINS entries, got {}", vm_plugins.len());

        let aliases: HashSet<&str> = ["JIP LN NVSE", "CUI"].into_iter().collect();
        let covered: HashSet<&str> = KNOWN_DLLS.iter().filter_map(|k| k.registered_plugin).collect();
        for name in vm_plugins {
            if aliases.contains(name.as_str()) {
                continue;
            }
            assert!(
                covered.contains(name.as_str()),
                "fnv_script::vm::jip::PLUGINS entry {name:?} has no matching registered_plugin in mod_runtime::KNOWN_DLLS"
            );
        }
    }

    #[test]
    fn detects_pure_unknown_dll_vs_mixed_content_partial_dll() {
        let pure_dll = vec!["nvse/plugins/UnknownOnly.dll".to_string()];
        let out_pure = assess_mod(&pure_dll, &[], &[], None);
        assert_eq!(out_pure.status, CompatStatus::OutOfScope);
        assert_eq!(out_pure.badge, "Out of scope");
        assert!(out_pure.summary.contains("UnknownOnly.dll"));

        let injector = vec!["d3d9.dll".to_string()];
        let out_inj = assess_mod(&injector, &[], &[], None);
        assert_eq!(out_inj.status, CompatStatus::OutOfScope);
        assert_eq!(out_inj.badge, "Out of scope");
        assert!(out_inj.summary.contains("injector"));

        let mixed = vec!["SomeMod.esm".to_string(), "nvse/plugins/OptionalHelper.dll".to_string()];
        let out_mixed = assess_mod(&mixed, &[], &[], None);
        assert_eq!(out_mixed.status, CompatStatus::Partial);
        assert_eq!(out_mixed.badge, "Partial (DLL)");
        assert!(out_mixed.summary.contains("OptionalHelper.dll"));

        let mixed_injector = vec!["SomeMod.esp".to_string(), "d3d9.dll".to_string()];
        let out_mixed_inj = assess_mod(&mixed_injector, &[], &[], None);
        assert_eq!(out_mixed_inj.status, CompatStatus::Partial);
        assert_eq!(out_mixed_inj.badge, "Partial (DLL)");
        assert!(out_mixed_inj.summary.contains("d3d9.dll"));
    }

    #[test]
    fn severity_rank_and_filter_helpers_match_6923_ladder() {
        let ladder = [
            CompatStatus::OutOfScope,
            CompatStatus::ScriptIssues,
            CompatStatus::Partial,
            CompatStatus::Overlaps,
            CompatStatus::BuiltIn,
            CompatStatus::Emulated,
            CompatStatus::LoadsOnly,
            CompatStatus::StaticScanned,
            CompatStatus::Verified,
            CompatStatus::Untested,
        ];
        for (i, &status) in ladder.iter().enumerate() {
            assert_eq!(status.severity_rank(), i as u8);
            if i > 0 {
                assert!(ladder[i - 1].severity_rank() < status.severity_rank());
                assert!(ladder[i - 1] < status);
            }
        }
        assert!(CompatStatus::OutOfScope.is_issue());
        assert!(CompatStatus::ScriptIssues.is_issue());
        assert!(CompatStatus::Partial.is_issue());
        assert!(CompatStatus::Overlaps.is_issue());
        assert!(!CompatStatus::BuiltIn.is_issue());
        assert!(!CompatStatus::Emulated.is_issue());
        assert!(!CompatStatus::LoadsOnly.is_issue());
        assert!(!CompatStatus::StaticScanned.is_issue());
        assert!(!CompatStatus::Verified.is_issue());
        assert!(!CompatStatus::Untested.is_issue());
        assert!(CompatStatus::BuiltIn.is_built_in_or_emulated());
        assert!(CompatStatus::Emulated.is_built_in_or_emulated());
        assert!(!CompatStatus::StaticScanned.is_built_in_or_emulated());
        assert!(!CompatStatus::Verified.is_built_in_or_emulated());
    }

    #[test]
    fn catalog_supports_all_6923_status_keys() {
        let make = |status: &str| CatalogHint {
            status: status.to_string(),
            check_depth: "live".to_string(),
            tested_commit: Some("abc123456789".to_string()),
            notes: String::new(),
        };
        let esp = ["Sample.esp".to_string()];

        let out_scope = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("out_of_scope")));
        assert_eq!(out_scope.status, CompatStatus::OutOfScope);
        assert_eq!(out_scope.badge, "Out of scope");

        let partial = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("partial_issues")));
        assert_eq!(partial.status, CompatStatus::Partial);
        assert_eq!(partial.badge, "Partial");

        let regressed = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("regressed")));
        assert_eq!(regressed.status, CompatStatus::Partial);
        assert_eq!(regressed.badge, "Partial");

        let obsolete = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("native_obsolete")));
        assert_eq!(obsolete.status, CompatStatus::BuiltIn);
        assert_eq!(obsolete.badge, "Built-in");

        let loads = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("loads_only")));
        assert_eq!(loads.status, CompatStatus::LoadsOnly);
        assert_eq!(loads.badge, "Loads only");

        let v_live = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("verified_live")));
        assert_eq!(v_live.status, CompatStatus::Verified);
        assert_eq!(v_live.badge, "Verified");

        let v_static = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("verified_static")));
        assert_eq!(v_static.status, CompatStatus::StaticScanned);
        assert_eq!(v_static.badge, "Static scanned");

        let s_scan = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("static_scanned")));
        assert_eq!(s_scan.status, CompatStatus::StaticScanned);
        assert_eq!(s_scan.badge, "Static scanned");

        let blocked = assess_mod_with_catalog(&esp, &[], &[], None, Some(&make("blocked_orig_probe")));
        assert_eq!(blocked.status, CompatStatus::Untested);
        assert_eq!(blocked.badge, "Needs probe");

        let stub_scan = ScriptScanRow {
            units: 2,
            compile_errors: 0,
            unknown_functions: 0,
            unhandled_calls: 0,
            stub_calls: 3,
            missing_names: Vec::new(),
        };
        let stubs = assess_mod(&esp, &[], &[], Some(&stub_scan));
        assert_eq!(stubs.status, CompatStatus::Partial);
        assert_eq!(stubs.badge, "Partial (3)");

        let clean_scan = ScriptScanRow {
            units: 4,
            ..Default::default()
        };
        let scripts_ok = assess_mod(&esp, &[], &[], Some(&clean_scan));
        assert_eq!(scripts_ok.status, CompatStatus::StaticScanned);
        assert_eq!(scripts_ok.badge, "Scripts OK");

        // Rank order: Partial beats Overlaps, and catalog out_of_scope beats ScriptIssues/Partial.
        let ov = mod_overlap::find(["JustAssortedMods.esp"], |k| k == "quick-loot");
        let mixed_and_ov = ["JustAssortedMods.esp".to_string(), "nvse/plugins/Extra.dll".to_string()];
        assert_eq!(assess_mod(&mixed_and_ov, &[], &ov, None).status, CompatStatus::Partial);
        let bad_scan = ScriptScanRow { units: 1, unknown_functions: 1, ..Default::default() };
        assert_eq!(
            assess_mod_with_catalog(&mixed_and_ov, &[], &ov, Some(&bad_scan), Some(&make("out_of_scope"))).status,
            CompatStatus::OutOfScope
        );

        // Catalog verified_live / loads_only confirm an emulated-DLL mod (keeping detail line).
        let emu = ["nvse/plugins/MCM.dll".to_string()];
        let emu_live = assess_mod_with_catalog(&emu, &[], &[], None, Some(&make("verified_live")));
        assert_eq!(emu_live.status, CompatStatus::Verified);
        assert!(emu_live.details.iter().any(|d| d.contains("Emulated `MCM.dll`")));
        let emu_loads = assess_mod_with_catalog(&emu, &[], &[], None, Some(&make("loads_only")));
        assert_eq!(emu_loads.status, CompatStatus::LoadsOnly);
        assert!(emu_loads.details.iter().any(|d| d.contains("Emulated `MCM.dll`")));
    }

    #[test]
    fn classifies_pure_superseded_fix_as_built_in_but_mixed_modpack_keeps_untested() {
        let pure_nvtf = vec!["nvse/plugins/NVTF.dll".to_string(), "nvse/plugins/NVTF.ini".to_string()];
        let out_pure = assess_mod(&pure_nvtf, &[], &[], None);
        assert_eq!(out_pure.status, CompatStatus::BuiltIn);
        assert_eq!(out_pure.badge, "Built-in");

        let mixed = vec!["nvse/plugins/NVTF.dll".to_string(), "MyOverhaul.esp".to_string()];
        let out_mixed = assess_mod(&mixed, &[], &[], None);
        assert_eq!(out_mixed.status, CompatStatus::Untested);
        assert_eq!(out_mixed.badge, "Untested");
        assert!(out_mixed.details.iter().any(|d| d.contains("Superseded `NVTF.dll`")));
    }

    #[test]
    fn classifies_real_emulated_extenders_and_catalog_verified_badges() {
        let xnvse = vec![
            "nvse_1_4.dll".to_string(),
            "nvse_editor_1_4.dll".to_string(),
            "nvse_steam_loader.dll".to_string(),
        ];
        assert_eq!(assess_mod(&xnvse, &[], &[], None).status, CompatStatus::Emulated);
        assert_eq!(assess_mod(&["nvse/plugins/MCM.dll".to_string(), "The Mod Configuration Menu.esp".to_string()], &[], &[], None).status, CompatStatus::Emulated);
        assert_eq!(assess_mod(&["nvse/plugins/ShowOffNVSE.dll".to_string()], &[], &[], None).status, CompatStatus::Emulated);
        assert_eq!(assess_mod(&["nvse/plugins/supNVSE.dll".to_string()], &[], &[], None).status, CompatStatus::Emulated);
        assert_eq!(assess_mod(&["nvse/plugins/ModernMinimap.dll".to_string()], &[], &[], None).status, CompatStatus::Emulated);
        assert_eq!(assess_mod(&["nvse/plugins/BulletSnap.dll".to_string()], &[], &[], None).status, CompatStatus::Emulated);

        let ov = mod_overlap::find(["JustAssortedMods.esp"], |k| k == "quick-loot");
        let jam = assess_mod(&["JustAssortedMods.esp".to_string()], &[], &ov, None);
        assert_eq!(jam.status, CompatStatus::Overlaps);
        assert_eq!(jam.badge, "Overlaps Quick Loot");

        let hint = CatalogHint {
            status: "verified_live".to_string(),
            check_depth: "save_reload".to_string(),
            tested_commit: Some("f736f3cecd27".to_string()),
            notes: "Clean live pass".to_string(),
        };
        let verified = assess_mod_with_catalog(&["CleanMod.esp".to_string()], &[], &[], None, Some(&hint));
        assert_eq!(verified.status, CompatStatus::Verified);
        assert_eq!(verified.badge, "Verified");

        let bad_scan = ScriptScanRow {
            units: 4,
            compile_errors: 1,
            unknown_functions: 2,
            unhandled_calls: 0,
            stub_calls: 0,
            missing_names: vec!["FooFunc".to_string(), "BarFunc".to_string()],
        };
        let flagged = assess_mod(&["SomeMod.esp".to_string()], &[], &[], Some(&bad_scan));
        assert_eq!(flagged.status, CompatStatus::ScriptIssues);
        assert_eq!(flagged.badge, "Missing (3)");
        assert!(flagged.details.iter().any(|d| d.contains("FooFunc")));
    }

    #[test]
    fn malformed_multibyte_catalog_commit_never_panics() {
        let multibyte = CatalogHint {
            status: "verified_live".to_string(),
            check_depth: "live_boot".to_string(),
            tested_commit: Some("🔥🚀✨🎯🧪éééééé12345".to_string()),
            notes: "UTF-8 boundary test".to_string(),
        };
        let out = assess_mod_with_catalog(&["Clean.esp".to_string()], &[], &[], None, Some(&multibyte));
        assert_eq!(out.status, CompatStatus::Verified);
        assert!(out.details.iter().any(|d| d.contains("on commit 🔥🚀✨🎯🧪ééééé")));
    }
}
