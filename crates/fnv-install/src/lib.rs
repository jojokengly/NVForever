//! Keeps NVForever and the original game apart.
//!
//! Policy (docs/design/install-layout.md):
//! - The original game install is **read-only input**. NVForever never writes into it
//!   and never runs from inside it. Original saves in the game's per-user folder
//!   (`Documents\My Games\FalloutNV`) are read on explicit import only, never written
//!   (owner decision 2026-12-01, #4984). The original INIs remain unused. NVForever
//!   never writes the original plugin list
//!   (`%LOCALAPPDATA%\FalloutNV\plugins.txt`).
//! - Everything NVForever writes (settings, saves, logs, its own mods) lives under its own
//!   **home** directory, chosen by `NVFOREVER_HOME`, the launcher's Home folder setting
//!   ([`home_location`]) or a platform default (Windows: `Documents\My Games\NVForever`);
//!   caches go to the local data folder.
//! - The game's location is kept in the home's `NVForever.ini`; before a run,
//!   [`GameInstall::missing_files`] names any base game file NVForever needs that is absent.
//! - Which plugins load, and in what order, is NVForever's own `plugins.txt` in the home
//!   ([`plugins`]), never the original game's list; a start from Mod Organizer 2 takes the
//!   list of MO2's profile instead ([`mo2`]).
//!
//! Path containment is checked on canonicalized paths, case-insensitively on Windows.

/// A line to stderr that never panics. `std::eprintln!` panics when the write fails, and a
/// game's stderr can be a pipe whose reader has gone (the launcher's, #8657); the line is
/// then lost, not the game. Shadows `std::eprintln!` in this crate.
macro_rules! eprintln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

pub mod home_location;
pub mod mo2;
pub mod mod_order;
pub mod mod_tags;
pub mod plugins;
pub mod reports;
pub mod steam;

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// The settings file in the home: the game's location (owner request 2026-10-16: an INI in
/// `My Games\NVForever`).
pub const CONFIG_FILE: &str = "NVForever.ini";
/// The settings file of earlier builds (home `%LOCALAPPDATA%\NVForever`), read when there
/// is no INI yet.
pub const LEGACY_CONFIG_FILE: &str = "nvforever.json";
pub const HOME_ENV: &str = "NVFOREVER_HOME";
/// Set by the launcher on the game it starts: that run's stderr is the launcher's pipe,
/// which the launcher reads only until that run's own process ends
/// (`crates/nvf-launcher/src/watch.rs`, `DRAIN_GRACE`). A load handoff's new run must not
/// inherit it, or its stderr is a pipe nobody reads (#8657); the run log has its lines.
pub const LAUNCHER_STDERR_ENV: &str = "NVF_LAUNCHER_STDERR";

/// Files in the game's `Data` folder NVForever cannot run without: the base master, the
/// archives of the game's `SArchiveList` (`fnv_vfs::DEFAULT_ARCHIVE_LIST`, [observed]
/// identical in `Fallout_default.ini` and the owner's `Fallout.ini`) and `Update.bsa`
/// [observed in the owner's patched install, 1.4.0.525; it overrides the base archives'
/// meshes and textures]. The add-on masters are optional ([`ADDON_MASTERS`]).
pub const REQUIRED_DATA_FILES: [&str; 8] = [
    "FalloutNV.esm",
    "Fallout - Textures.bsa",
    "Fallout - Textures2.bsa",
    "Fallout - Meshes.bsa",
    "Fallout - Voices1.bsa",
    "Fallout - Sound.bsa",
    "Fallout - Misc.bsa",
    "Update.bsa",
];

/// Which base game an install holds.
///
/// When both `FalloutNV.esm` and `Fallout3.esm` exist (Tale of Two Wastelands),
/// [`GameInstall::open`] selects [`GameKind::FalloutNV`] so every TTW install keeps
/// Fallout: New Vegas behavior unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameKind {
    #[default]
    FalloutNV,
    Fallout3,
}

impl GameKind {
    /// The other wasteland in a Native TTW dual-wasteland session.
    pub fn other(self) -> GameKind {
        match self {
            GameKind::FalloutNV => GameKind::Fallout3,
            GameKind::Fallout3 => GameKind::FalloutNV,
        }
    }

    /// Short CLI/file slug (`"fnv"` or `"fo3"`).
    pub fn wasteland_slug(self) -> &'static str {
        match self {
            GameKind::FalloutNV => "fnv",
            GameKind::Fallout3 => "fo3",
        }
    }

    /// Human-readable wasteland region name.
    pub fn wasteland_label(self) -> &'static str {
        match self {
            GameKind::FalloutNV => "Mojave Wasteland",
            GameKind::Fallout3 => "Capital Wasteland",
        }
    }

    /// Parse a wasteland selector from CLI/console arguments (`dc`, `fo3`, `capital`,
    /// `fallout3`, `mojave`, `fnv`, `nv`, `falloutnv`).
    pub fn from_wasteland_arg(s: &str) -> Option<GameKind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fo3" | "fallout3" | "dc" | "capital" | "capital_wasteland" | "capital-wasteland" => Some(GameKind::Fallout3),
            "fnv" | "falloutnv" | "nv" | "mojave" | "mojave_wasteland" | "mojave-wasteland" => Some(GameKind::FalloutNV),
            _ => None,
        }
    }

    /// The base master file name (`FalloutNV.esm` or `Fallout3.esm`).
    pub fn base_master(&self) -> &'static str {
        match self {
            GameKind::FalloutNV => "FalloutNV.esm",
            GameKind::Fallout3 => "Fallout3.esm",
        }
    }

    /// Files in `Data` that NVForever cannot run without.
    pub fn required_data_files(&self) -> &'static [&'static str] {
        match self {
            GameKind::FalloutNV => &REQUIRED_DATA_FILES,
            GameKind::Fallout3 => &FO3_REQUIRED_DATA_FILES,
        }
    }

    /// Official add-on master file names in canonical load order.
    pub fn addon_masters(&self) -> &'static [&'static str] {
        match self {
            GameKind::FalloutNV => &ADDON_MASTERS,
            GameKind::Fallout3 => &FO3_ADDON_MASTERS,
        }
    }

    /// Per-user folder name used by the original game under `My Games` and Local AppData.
    pub fn user_dir_name(&self) -> &'static str {
        match self {
            GameKind::FalloutNV => "FalloutNV",
            GameKind::Fallout3 => "Fallout3",
        }
    }

    /// Human-readable name of the game.
    pub fn display_name(&self) -> &'static str {
        match self {
            GameKind::FalloutNV => "Fallout: New Vegas",
            GameKind::Fallout3 => "Fallout 3",
        }
    }

    /// Steam app IDs used to locate `appmanifest_<id>.acf`.
    pub fn steam_app_ids(&self) -> &'static [u32] {
        match self {
            GameKind::FalloutNV => &[steam::APP_ID],
            GameKind::Fallout3 => &steam::FO3_APP_IDS,
        }
    }
}

/// Files in a Fallout 3 `Data` folder NVForever cannot run without: the base master and
/// the archives of Fallout 3 GOTY's `Fallout_default.ini` `[Archive] SArchiveList`.
/// There is no `Update.bsa` or `Textures2.bsa`. The add-on masters are optional
/// ([`FO3_ADDON_MASTERS`]).
pub const FO3_REQUIRED_DATA_FILES: [&str; 7] = [
    "Fallout3.esm",
    "Fallout - Textures.bsa",
    "Fallout - Meshes.bsa",
    "Fallout - Voices.bsa",
    "Fallout - Sound.bsa",
    "Fallout - MenuVoices.bsa",
    "Fallout - Misc.bsa",
];

/// Fallout 3 GOTY's official add-on masters in canonical `DLCList.txt` order.
pub const FO3_ADDON_MASTERS: [&str; 5] = [
    "Anchorage.esm",
    "ThePitt.esm",
    "BrokenSteel.esm",
    "PointLookout.esm",
    "Zeta.esm",
];

/// The add-on masters NVForever loads when they are present (`fnv_vfs::DEFAULT_PLUGINS`
/// after `FalloutNV.esm`).
pub const ADDON_MASTERS: [&str; 9] = [
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// The message embeds the io::Error, so it is not declared as #[source].
    #[error("{}: {}", .0.display(), .1)]
    Io(PathBuf, std::io::Error),
    #[error("{} is not a Fallout: New Vegas or Fallout 3 install (expected Data\\FalloutNV.esm or Data\\Fallout3.esm inside it)", .0.display())]
    NotAGameInstall(PathBuf),
    #[error("NVForever and the original game overlap:{}", .0.iter().map(|x| format!("\n  - {x}")).collect::<String>())]
    Overlap(Vec<Violation>),
    #[error("refusing to write {}: {reason}", path.display())]
    WriteDenied { path: PathBuf, reason: String },
    #[error("config error: {0}")]
    Config(String),
    #[error("{} is missing game files NVForever needs:{}", .0.display(), .1.iter().map(|x| format!("\n  - Data\\{x}")).collect::<String>())]
    MissingFiles(PathBuf, Vec<String>),
}

/// The user's original game install. Opened read-only; NVForever never writes here.
#[derive(Debug, Clone)]
pub struct GameInstall {
    pub root: PathBuf,
    pub data: PathBuf,
    pub kind: GameKind,
}

fn detect_game_kind(data: &Path) -> Option<GameKind> {
    if child_ci(data, "FalloutNV.esm").is_some_and(|f| f.is_file()) {
        Some(GameKind::FalloutNV)
    } else if child_ci(data, "Fallout3.esm").is_some_and(|f| f.is_file()) {
        Some(GameKind::Fallout3)
    } else {
        None
    }
}

impl GameInstall {
    /// Accepts either the install root or its `Data` folder.
    /// `Data` and the base master are found whatever their case, as a copy on a
    /// case-sensitive file system may name them (`data/falloutnv.esm`; #995).
    /// When both `FalloutNV.esm` and `Fallout3.esm` are present (TTW), selects
    /// [`GameKind::FalloutNV`].
    pub fn open(path: impl AsRef<Path>) -> Result<GameInstall, InstallError> {
        let p = canonical(path.as_ref())?;
        let (root, data, kind) = match child_ci(&p, "Data").filter(|d| d.is_dir()).and_then(|d| detect_game_kind(&d).map(|k| (d, k))) {
            Some((d, kind)) => (p.clone(), d, kind),
            None => match detect_game_kind(&p) {
                Some(kind) => (p.parent().map(Path::to_path_buf).unwrap_or_else(|| p.clone()), p.clone(), kind),
                None => return Err(InstallError::NotAGameInstall(p)),
            },
        };
        Ok(GameInstall { root, data, kind })
    }

    pub fn contains(&self, path: &Path) -> bool {
        is_within(path, &self.root)
    }

    /// The file in `Data` whose name matches `name` regardless of case (the game's own
    /// names are mixed case; a copy on a case-sensitive file system may differ).
    pub fn data_file(&self, name: &str) -> Option<PathBuf> {
        child_ci(&self.data, name).filter(|p| p.is_file())
    }

    /// The required data files for [`GameInstall::kind`] that are absent or empty, in
    /// that list's order.
    pub fn missing_files(&self) -> Vec<String> {
        self.kind
            .required_data_files()
            .iter()
            .filter(|n| self.data_file(n).and_then(|p| p.metadata().ok()).is_none_or(|m| m.len() == 0))
            .map(|n| n.to_string())
            .collect()
    }

    /// `Ok` when every required file is there, else [`InstallError::MissingFiles`].
    pub fn check_files(&self) -> Result<(), InstallError> {
        let missing = self.missing_files();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(InstallError::MissingFiles(self.root.clone(), missing))
        }
    }

    /// The official add-on masters for [`GameInstall::kind`] present in `Data`.
    pub fn addon_masters(&self) -> Vec<&'static str> {
        self.kind.addon_masters().iter().copied().filter(|n| self.data_file(n).is_some()).collect()
    }
}

/// NVForever's own writable directory tree.
#[derive(Debug, Clone)]
pub struct EngineHome {
    pub root: PathBuf,
    /// Generated data that can be made again (generated LOD): `<root>\cache`, except for
    /// the per-user default on Windows, where it stays in the local data folder so that
    /// gigabytes of cache never land in (possibly synced) Documents.
    pub cache_root: PathBuf,
    /// The nightly channel's view of the home (docs/design/nightly-channel.md §6): its saves
    /// in `saves/Nightly` and its cache in `<cache_root>/nightly`, so a nightly can never
    /// damage a stable save, and never mixes its cache formats with a stable build's (every
    /// nightly is the same version to Cargo). The INI, `plugins.txt`, mods and logs stay
    /// shared. Set from the build ([`nvf_build::channel`]); [`EngineHome::for_channel`]
    /// gives the other channel's view.
    nightly: bool,
}

/// The nightly channel's folder in `saves` (docs/design/nightly-channel.md §6).
pub const NIGHTLY_SAVES: &str = "Nightly";
/// The nightly channel's folder in the cache.
pub const NIGHTLY_CACHE: &str = "nightly";

fn this_build_is_nightly() -> bool {
    nvf_build::channel() == nvf_build::Channel::Nightly
}

/// The per-user local data directory (`directories` crate): Windows
/// `%LOCALAPPDATA%\NVForever` (the Local AppData known folder), macOS
/// `~/Library/Application Support/NVForever`, other Unix `$XDG_DATA_HOME/nvforever` or
/// `~/.local/share/nvforever`. The home of earlier builds on Windows.
pub(crate) fn local_data_dir() -> Option<PathBuf> {
    let name = if cfg!(any(windows, target_os = "macos")) { "NVForever" } else { "nvforever" };
    directories::BaseDirs::new().map(|d| d.data_local_dir().join(name))
}

impl EngineHome {
    /// The home's folder, in order ([`home_location::resolve`]): `NVFOREVER_HOME` if set;
    /// else the folder the launcher's Home folder setting chose, when it exists
    /// ([`home_location::LOCATION_FILE`], #6080); else on Windows
    /// `Documents\My Games\NVForever` (the Documents known folder, so a redirected Documents
    /// is followed; beside the original game's `My Games\FalloutNV`, never inside it),
    /// elsewhere the local data directory.
    pub fn default_root() -> Option<PathBuf> {
        home_location::current().map(|c| c.root)
    }

    /// The home this user runs with: [`EngineHome::default_root`], with the cache in the
    /// local data folder on Windows when the home is the default one (a chosen home or
    /// `NVFOREVER_HOME` keeps it in `<home>\cache`).
    pub fn user() -> Option<EngineHome> {
        let choice = home_location::current()?;
        let cache_root = match local_data_dir() {
            Some(l) if cfg!(windows) && choice.source == home_location::HomeSource::Default => l.join("cache"),
            _ => choice.root.join("cache"),
        };
        Some(EngineHome { root: choice.root, cache_root, nightly: this_build_is_nightly() })
    }

    /// The home of earlier builds (`%LOCALAPPDATA%\NVForever`) on Windows when the home is
    /// the default one: its settings and saves are brought over once
    /// ([`EngineHome::adopt_legacy`]).
    pub fn legacy() -> Option<EngineHome> {
        let default = home_location::current().is_some_and(|c| c.source == home_location::HomeSource::Default);
        if !default || !cfg!(windows) {
            return None;
        }
        // Earlier builds were all stable: their saves are stable saves.
        local_data_dir().map(|d| EngineHome::new(d).for_channel(false))
    }

    /// A home with everything under `root` (tests, `--home`, `NVFOREVER_HOME`).
    pub fn new(root: impl Into<PathBuf>) -> EngineHome {
        let root = root.into();
        EngineHome { cache_root: root.join("cache"), root, nightly: this_build_is_nightly() }
    }

    /// This home as the given channel sees it: the stable launcher copies saves into the
    /// nightly's folder and removes the nightly's cache through it.
    pub fn for_channel(&self, nightly: bool) -> EngineHome {
        EngineHome { nightly, ..self.clone() }
    }

    /// Whether this is the nightly channel's view of the home.
    pub fn is_nightly(&self) -> bool {
        self.nightly
    }

    /// `NVForever.ini` in the home. When there is no file of exactly that name but one
    /// whose name differs only in case (`nvforever.ini`, made by hand on a case-sensitive
    /// file system), that file is the one read and written, as the game's own files are
    /// found ([`child_ci`], #995). Every reader and writer of the INI goes through here.
    pub fn config_file(&self) -> PathBuf {
        child_ci(&self.root, CONFIG_FILE).unwrap_or_else(|| self.root.join(CONFIG_FILE))
    }
    /// The saves: `<home>/saves`, or `<home>/saves/Nightly` on the nightly channel. A stable
    /// build never lists the nightly's (save lists read the folder's files, not its folders).
    pub fn saves(&self) -> PathBuf {
        let saves = self.root.join("saves");
        if self.nightly {
            saves.join(NIGHTLY_SAVES)
        } else {
            saves
        }
    }

    /// Paired dual-wasteland save directory (`<saves>/dual`).
    pub fn dual_saves(&self) -> PathBuf {
        self.saves().join("dual")
    }

    /// Paired dual-wasteland directory for a specific playthrough ID (`<saves>/dual/<id>`).
    pub fn dual_playthrough_dir(&self, playthrough_id: &str) -> PathBuf {
        self.dual_saves().join(playthrough_id)
    }

    /// Per-wasteland plugin list file: `<home>/plugins.txt` in single-game or classic MPI
    /// TTW mode; `<home>/plugins-fo3.txt` or `<home>/plugins-fnv.txt` in Native TTW
    /// dual-wasteland mode so Fallout 3 and Fallout: New Vegas DLC lists never collide.
    pub fn plugins_file_for(&self, kind: GameKind, dual_wasteland: bool) -> PathBuf {
        if !dual_wasteland {
            return self.plugins_file();
        }
        match kind {
            GameKind::Fallout3 => self.root.join("plugins-fo3.txt"),
            GameKind::FalloutNV => self.root.join("plugins-fnv.txt"),
        }
    }
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    /// Where F12 saves its shots (`nvforever-NNN.png`, [`first_unused`]) [#1987].
    pub fn screenshots(&self) -> PathBuf {
        self.root.join("screenshots")
    }
    /// The cache: [`EngineHome::cache_root`], or its `nightly` folder on the nightly channel.
    pub fn cache(&self) -> PathBuf {
        if self.nightly {
            self.cache_root.join(NIGHTLY_CACHE)
        } else {
            self.cache_root.clone()
        }
    }
    /// NVForever's own mod folder (plugins/archives/loose files layered over the
    /// read-only game Data). Mods are never installed into the game's Data folder.
    pub fn mods(&self) -> PathBuf {
        self.root.join("mods")
    }

    pub fn subdirs(&self) -> [PathBuf; 4] {
        [self.saves(), self.logs(), self.cache(), self.mods()]
    }

    pub fn create(&self) -> Result<(), InstallError> {
        for d in std::iter::once(self.root.clone()).chain(self.subdirs()) {
            guard_write(&d, None)?;
            std::fs::create_dir_all(&d).map_err(|e| InstallError::Io(d.clone(), e))?;
        }
        Ok(())
    }

    /// First run of a new home: when it has no settings file yet, take the game's
    /// location from `old`'s settings and copy `old`'s saves that are not here already
    /// (copies; the old folder is left as it was). Returns the names of the saves copied.
    pub fn adopt_legacy(&self, old: &EngineHome) -> Result<Vec<String>, InstallError> {
        if is_within(&self.root, &old.root) || is_within(&old.root, &self.root) || self.config_file().exists() {
            return Ok(Vec::new());
        }
        // Written even without a game folder (`Path=` empty, asked for at the start): the
        // INI marks the home as set up, so saves are copied once and a save deleted here
        // later does not come back.
        Config::load(old)?.save(self, None)?;
        // The old home's player has started the game before.
        let p = self.config_file();
        let text = std::fs::read_to_string(&p).map_err(|e| InstallError::Io(p.clone(), e))?;
        write_whole(&p, after_first_start(&text).as_bytes())?;
        let mut copied = Vec::new();
        let Ok(entries) = std::fs::read_dir(old.saves()) else { return Ok(copied) };
        for e in entries.flatten() {
            let from = e.path();
            let to = self.saves().join(e.file_name());
            if !from.is_file() || to.exists() {
                continue;
            }
            guard_write(&to, None)?;
            std::fs::create_dir_all(self.saves()).map_err(|err| InstallError::Io(self.saves(), err))?;
            std::fs::copy(&from, &to).map_err(|err| InstallError::Io(to.clone(), err))?;
            copied.push(e.file_name().to_string_lossy().into_owned());
        }
        copied.sort();
        Ok(copied)
    }
}

/// The original game's per-user folder (INIs, saves; its plugins.txt is in
/// `%LOCALAPPDATA%\<game>` [observed]). Original saves here are read on explicit import only, never
/// written (owner decision 2026-12-01, #4984). Windows: `Documents\My Games\<game>` [documented: community/xEdit
/// docs; verify on the user's PC], where Documents is the Documents known folder, so a
/// Documents folder redirected (e.g. to OneDrive or another drive) is followed.
pub fn original_user_dir_for(kind: GameKind) -> Option<PathBuf> {
    if cfg!(windows) {
        directories::UserDirs::new()
            .and_then(|u| u.document_dir().map(|d| d.join("My Games").join(kind.user_dir_name())))
    } else {
        None
    }
}

/// The original Fallout: New Vegas per-user folder (`Documents\My Games\FalloutNV`).
pub fn original_user_dir() -> Option<PathBuf> {
    original_user_dir_for(GameKind::FalloutNV)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation(pub String);

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The original game's load-order folder, `%LOCALAPPDATA%\<game>` (its `plugins.txt`
/// [observed]). NVForever's own list has the same file name, so a home pointed here
/// would write over the original's [#1987]. NVForever reads MO2's copy there
/// (`mo2::plugins_file_for`) and never writes it.
pub fn original_load_order_dir_for(kind: GameKind) -> Option<PathBuf> {
    if cfg!(windows) {
        directories::BaseDirs::new().map(|d| d.data_local_dir().join(kind.user_dir_name()))
    } else {
        None
    }
}

/// The original Fallout: New Vegas load-order folder (`%LOCALAPPDATA%\FalloutNV`).
pub fn original_load_order_dir() -> Option<PathBuf> {
    original_load_order_dir_for(GameKind::FalloutNV)
}

/// The original games' folders outside their installs: both Fallout: New Vegas and
/// Fallout 3 user and load-order folders, so NVForever never writes into either.
pub(crate) fn original_dirs() -> impl Iterator<Item = PathBuf> {
    [
        original_user_dir_for(GameKind::FalloutNV),
        original_load_order_dir_for(GameKind::FalloutNV),
        original_user_dir_for(GameKind::Fallout3),
        original_load_order_dir_for(GameKind::Fallout3),
    ]
    .into_iter()
    .flatten()
}

/// The first `<dir>\<stem>NNN.<ext>` (from 001) that does not exist yet: a screenshot that
/// keeps the earlier runs' [#1987].
pub fn first_unused(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    (1u32..)
        .map(|n| dir.join(format!("{stem}{n:03}.{ext}")))
        .find(|p| !p.exists())
        .expect("a free number")
}

/// All the ways the two installs could interact. Empty = cleanly separated.
pub fn check_separation(home: &EngineHome, game: &GameInstall, exe: Option<&Path>) -> Vec<Violation> {
    let mut v = Vec::new();
    if is_within(&home.root, &game.root) {
        v.push(Violation(format!(
            "NVForever home {} is inside the game install {}",
            home.root.display(),
            game.root.display()
        )));
    }
    if is_within(&game.root, &home.root) {
        v.push(Violation(format!(
            "the game install {} is inside the NVForever home {}",
            game.root.display(),
            home.root.display()
        )));
    }
    if let Some(e) = exe {
        if is_within(e, &game.root) {
            v.push(Violation(format!(
                "the NVForever executable {} is inside the game install; install it in its own folder",
                e.display()
            )));
        }
    }
    v.extend(original_overlaps(&home.root));
    v
}

/// The original game's folders outside its install that `home` is inside or holds.
pub(crate) fn original_overlaps(home: &Path) -> Vec<Violation> {
    original_dirs()
        .filter(|u| is_within(home, u) || is_within(u, home))
        .map(|u| Violation(format!("NVForever home {} overlaps the original game's user folder {}", home.display(), u.display())))
        .collect()
}

/// The folders NVForever never writes into, as far as this process knows them: the game
/// install it remembered ([`remember_game`]) and the original game's user and load-order
/// folders ([`original_user_dir`], [`original_load_order_dir`]). A folder the player picks
/// for NVForever's own output (Photo Mode's photos, #6639) is refused inside any of them;
/// [`guard_write`] holds the same line for every single file.
pub fn protected_folders() -> Vec<PathBuf> {
    GAME_IN_USE
        .get()
        .into_iter()
        .chain(SECONDARY_GAME_IN_USE.get())
        .map(|g| g.root.clone())
        .chain(original_dirs())
        .collect()
}

/// The game install this process reads, set once at start-up ([`remember_game`]).
pub(crate) static GAME_IN_USE: std::sync::OnceLock<GameInstall> = std::sync::OnceLock::new();
/// The linked secondary wasteland install in Native TTW mode, also strictly read-only.
pub(crate) static SECONDARY_GAME_IN_USE: std::sync::OnceLock<GameInstall> = std::sync::OnceLock::new();

/// Remember the game install this process reads, so that [`guard_write`] refuses writes
/// into it even where the caller has no [`GameInstall`] at hand (a save, a test aid's
/// output). The first call wins; later ones are ignored.
pub fn remember_game(game: &GameInstall) {
    let _ = GAME_IN_USE.set(game.clone());
}

/// Remember a linked secondary wasteland install in Native TTW mode so [`guard_write`]
/// refuses writes into BOTH original game directories.
pub fn remember_secondary_game(game: &GameInstall) {
    let _ = SECONDARY_GAME_IN_USE.set(game.clone());
}

/// [`remember_game`] for the install whose `Data` folder (or root) is `data`, when it
/// opens; a folder that is not a game install is ignored.
pub fn remember_game_at(data: &Path) {
    if let Ok(g) = GameInstall::open(data) {
        remember_game(&g);
    }
}

/// The entry `name` of the folder `dir`, matched regardless of case: the exact name when
/// it exists, else the first entry whose name equals it ignoring ASCII case. `None` when
/// neither exists. The game's own names are mixed case; a copy on a case-sensitive file
/// system may differ (#995).
pub fn child_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    std::fs::read_dir(dir).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)).map(|e| e.path())
}

/// Gatekeeper for every file NVForever writes: never into `game`, the remembered game
/// installs ([`remember_game`], [`remember_secondary_game`]), or the original games' user
/// folders.
pub fn guard_write(path: &Path, game: Option<&GameInstall>) -> Result<(), InstallError> {
    for g in [game, GAME_IN_USE.get(), SECONDARY_GAME_IN_USE.get()].into_iter().flatten() {
        if g.contains(path) {
            return Err(InstallError::WriteDenied {
                path: path.to_path_buf(),
                reason: format!("it is inside the original game install {}", g.root.display()),
            });
        }
    }
    for u in original_dirs() {
        if is_within(path, &u) {
            return Err(InstallError::WriteDenied {
                path: path.to_path_buf(),
                reason: format!("it is inside the original game's user folder {}", u.display()),
            });
        }
    }
    Ok(())
}

/// The home's settings, `NVForever.ini`:
///
/// ```ini
/// [Game]
/// Path=F:\SteamLibrary\steamapps\common\Fallout New Vegas
///
/// [Text]
/// CodePage=1251
/// ```
///
/// `Path` is the original game's install folder (the one holding `Data`), read-only input.
/// `CodePage` is the encoding of the game's text (`fnv_util::text`, #1439): 1252
/// (the default, English installs), 1251 (Russian), 1250 (Central European), or
/// 936 (GB18030/GBK for simplified Chinese). [`Config::save`] preserves this setting.
/// Saving changes only the keys it owns and keeps every other line, so the file can carry
/// comments and settings of later builds.
/// Ruleset policy for Native TTW dual-wasteland sessions [design].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DualRuleset {
    /// Each wasteland runs its authentic native rules (Fallout 3 DR-only / Big Guns /
    /// perk-per-level in the Capital Wasteland; Fallout: New Vegas DT+DR / Survival /
    /// perk-every-2-levels in the Mojave Wasteland).
    #[default]
    Native,
    /// Optional toggle: apply Fallout: New Vegas gameplay rules across both wastelands
    /// while keeping Fallout 3 rendering/imagespace/UI-XML guards active in DC.
    UnifiedFnv,
}

impl DualRuleset {
    pub fn parse(s: &str) -> Option<DualRuleset> {
        match s.trim().to_ascii_lowercase().as_str() {
            "native" | "per_wasteland" | "per-wasteland" | "default" => Some(DualRuleset::Native),
            "unified_fnv" | "unified-fnv" | "unified" | "fnv" | "classic_ttw" | "classic-ttw"
            | "ttw" => Some(DualRuleset::UnifiedFnv),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DualRuleset::Native => "native",
            DualRuleset::UnifiedFnv => "unified_fnv",
        }
    }
}

/// How Fallout 3 bobbleheads grant bonuses in Native TTW [design].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BobbleheadMode {
    /// Vanilla Fallout 3 bonuses (`+1 SPECIAL` / `+10 Skill`).
    #[default]
    Fallout3,
    /// Classic-TTW-inspired unique passive mini-perks carried across both wastelands.
    TtwPerks,
}

impl BobbleheadMode {
    pub fn parse(s: &str) -> Option<BobbleheadMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fallout3" | "fo3" | "native" | "default" => Some(BobbleheadMode::Fallout3),
            "ttw_perks" | "ttw-perks" | "ttw" | "perks" => Some(BobbleheadMode::TtwPerks),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BobbleheadMode::Fallout3 => "fallout3",
            BobbleheadMode::TtwPerks => "ttw_perks",
        }
    }
}

/// Armor mitigation model applied to Fallout 3 armors in Native TTW [design].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArmorFormulaMode {
    /// Native per-wasteland formula (DR-only in Capital Wasteland, DT+DR in Mojave).
    #[default]
    Native,
    /// Derive balanced DT + residual DR for Fallout 3 armors under Unified TTW rules.
    HybridDtDr,
}

impl ArmorFormulaMode {
    pub fn parse(s: &str) -> Option<ArmorFormulaMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "native" | "default" | "fo3" => Some(ArmorFormulaMode::Native),
            "hybrid_dt_dr" | "hybrid-dt-dr" | "hybrid" | "dt_dr" => Some(ArmorFormulaMode::HybridDtDr),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ArmorFormulaMode::Native => "native",
            ArmorFormulaMode::HybridDtDr => "hybrid_dt_dr",
        }
    }
}

/// Speech check resolution mode in Capital Wasteland dialogue [design].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechCheckMode {
    /// Native Fallout 3 percentage roll.
    #[default]
    Native,
    /// Deterministic Fallout: New Vegas `[Speech X/Y]` threshold check.
    FnvThreshold,
}

impl SpeechCheckMode {
    pub fn parse(s: &str) -> Option<SpeechCheckMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "native" | "default" | "fo3" | "percent" => Some(SpeechCheckMode::Native),
            "fnv_threshold" | "fnv-threshold" | "threshold" | "fnv" => {
                Some(SpeechCheckMode::FnvThreshold)
            }
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SpeechCheckMode::Native => "native",
            SpeechCheckMode::FnvThreshold => "fnv_threshold",
        }
    }
}

/// How the player first arrives in the Mojave Wasteland from the Capital Wasteland [design].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MojaveFirstArrival {
    /// Prompt the player on their first DC -> Mojave boarding.
    #[default]
    AskOnArrival,
    /// Start with Doc Mitchell's opening in Goodsprings and carry passport state through.
    DocMitchellOpening,
    /// Bypass the Goodsprings intro and disembark directly at Freeside North station.
    DirectTrain,
}

impl MojaveFirstArrival {
    pub fn parse(s: &str) -> Option<MojaveFirstArrival> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ask_on_arrival" | "ask-on-arrival" | "ask" | "prompt" | "default" => {
                Some(MojaveFirstArrival::AskOnArrival)
            }
            "doc_mitchell_opening" | "doc-mitchell-opening" | "doc_mitchell" | "doc-mitchell"
            | "opening" => Some(MojaveFirstArrival::DocMitchellOpening),
            "direct_train" | "direct-train" | "direct" | "train" | "freeside" => {
                Some(MojaveFirstArrival::DirectTrain)
            }
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MojaveFirstArrival::AskOnArrival => "ask_on_arrival",
            MojaveFirstArrival::DocMitchellOpening => "doc_mitchell_opening",
            MojaveFirstArrival::DirectTrain => "direct_train",
        }
    }
}

/// Perk award cadence across Native TTW playthroughs [design].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerkRateMode {
    /// Native per-wasteland rate (every level in DC, every 2 levels in Mojave).
    #[default]
    Native,
    /// One perk every level in both wastelands.
    EveryLevel,
    /// One perk every two levels in both wastelands.
    EveryTwoLevels,
    /// Classic TTW 3.3 split: every level when Hardcore is off, every 2 levels when on.
    TtwHardcoreSplit,
}

impl PerkRateMode {
    pub fn parse(s: &str) -> Option<PerkRateMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "native" | "default" => Some(PerkRateMode::Native),
            "every_level" | "every-level" | "1" => Some(PerkRateMode::EveryLevel),
            "every_two_levels" | "every-two-levels" | "2" => Some(PerkRateMode::EveryTwoLevels),
            "ttw_hardcore_split" | "ttw-hardcore-split" | "ttw_hardcore" | "ttw" => {
                Some(PerkRateMode::TtwHardcoreSplit)
            }
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PerkRateMode::Native => "native",
            PerkRateMode::EveryLevel => "every_level",
            PerkRateMode::EveryTwoLevels => "every_two_levels",
            PerkRateMode::TtwHardcoreSplit => "ttw_hardcore_split",
        }
    }
}

/// Handling of Fallout 3's Big Guns skill in Native TTW [design].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BigGunsMode {
    /// Preserve all 14 skills (keep both Big Guns and Survival).
    #[default]
    Keep,
    /// Classic-TTW-style merge of Big Guns into Guns / Explosives / Energy Weapons.
    MergeTtw,
}

impl BigGunsMode {
    pub fn parse(s: &str) -> Option<BigGunsMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "keep" | "default" | "native" => Some(BigGunsMode::Keep),
            "merge_ttw" | "merge-ttw" | "merge" | "ttw" => Some(BigGunsMode::MergeTtw),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BigGunsMode::Keep => "keep",
            BigGunsMode::MergeTtw => "merge_ttw",
        }
    }
}

/// Maximum configurable cross-country rail fare in caps (`0` = free travel) [design].
pub const MAX_TRAIN_FARE_CAPS: i32 = 5_000;

/// Allowed bounds for the dual-wasteland XP curve multiplier [design].
pub const MIN_XP_SCALE: f32 = 0.25;
pub const MAX_XP_SCALE: f32 = 2.0;

/// Clamp a cross-country rail fare to `0..=MAX_TRAIN_FARE_CAPS` [design].
pub const fn clamp_train_fare_caps(caps: i32) -> i32 {
    if caps < 0 {
        0
    } else if caps > MAX_TRAIN_FARE_CAPS {
        MAX_TRAIN_FARE_CAPS
    } else {
        caps
    }
}

/// Clamp a dual-wasteland XP multiplier to `[MIN_XP_SCALE, MAX_XP_SCALE]` (non-finite -> `1.0`) [design].
pub fn clamp_xp_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(MIN_XP_SCALE, MAX_XP_SCALE)
    } else {
        1.0
    }
}

/// Granular per-feature ruleset configuration for Native TTW dual-wasteland sessions [design].
///
/// Built from [`DualRuleset`] presets via [`DualWastelandRules::for_ruleset`] and
/// individually overridable under `[DualWasteland]` in `NVForever.ini`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DualWastelandRules {
    pub ruleset: DualRuleset,
    /// Unified level cap across both wastelands (`Some(50)` default in dual mode; supports `60`).
    pub max_level: Option<i32>,
    /// Cap fare for the cross-country rail ticket (`0..=5000`, `0` = free).
    pub train_fare_caps: i32,
    /// Science skill required to hack a free rail pass.
    pub train_science_bypass: u8,
    /// Years skipped on the first DC -> Mojave rail trip (`0.0` = off).
    pub first_trip_time_skip_years: f32,
    /// Game days elapsed on subsequent DC <-> Mojave rail trips.
    pub repeat_trip_travel_days: f32,
    pub mojave_first_arrival: MojaveFirstArrival,
    pub companion_wheel_in_dc: bool,
    pub companion_perks_both_wastes: bool,
    pub companion_slot_limit: bool,
    pub unified_crafting: bool,
    pub true_iron_sights_fo3: bool,
    pub armor_formula: ArmorFormulaMode,
    pub hardcore_in_dc: bool,
    pub bobblehead_mode: BobbleheadMode,
    pub speech_check_mode: SpeechCheckMode,
    pub perk_rate: PerkRateMode,
    pub unified_challenges: bool,
    pub dc_goat_traits: bool,
    pub shared_dropboxes: bool,
    pub big_guns_mode: BigGunsMode,
    /// Opt-in Broken Steel bullet-sponge HP & Point Lookout unblockable `+35` damage rebalance [design].
    pub broken_steel_balance: bool,
    /// Dual-wasteland XP award multiplier clamped to `[0.25, 2.0]` (`1.0` default in Native) [design].
    pub xp_scale: f32,
    /// Opt-in FO3 weapon DT-penetration / per-pellet floor balance pass under `HybridDtDr` [design].
    pub fo3_weapon_dt_balance: bool,
}

impl Default for DualWastelandRules {
    fn default() -> Self {
        Self::for_ruleset(DualRuleset::Native)
    }
}

impl DualWastelandRules {
    /// Construct the preset ruleset baseline for `ruleset`.
    ///
    /// Both presets preserve `BigGunsMode::Keep` so all 14 skills stay intact unless the
    /// user explicitly opts into `merge_ttw`.
    pub fn for_ruleset(ruleset: DualRuleset) -> Self {
        let unified = ruleset == DualRuleset::UnifiedFnv;
        Self {
            ruleset,
            max_level: Some(50),
            train_fare_caps: 500,
            train_science_bypass: 50,
            first_trip_time_skip_years: 9.0,
            repeat_trip_travel_days: 14.0,
            mojave_first_arrival: MojaveFirstArrival::AskOnArrival,
            companion_wheel_in_dc: unified,
            companion_perks_both_wastes: true,
            companion_slot_limit: true,
            unified_crafting: true,
            true_iron_sights_fo3: true,
            armor_formula: if unified {
                ArmorFormulaMode::HybridDtDr
            } else {
                ArmorFormulaMode::Native
            },
            hardcore_in_dc: true,
            bobblehead_mode: if unified {
                BobbleheadMode::TtwPerks
            } else {
                BobbleheadMode::Fallout3
            },
            speech_check_mode: if unified {
                SpeechCheckMode::FnvThreshold
            } else {
                SpeechCheckMode::Native
            },
            perk_rate: if unified {
                PerkRateMode::TtwHardcoreSplit
            } else {
                PerkRateMode::Native
            },
            unified_challenges: true,
            dc_goat_traits: unified,
            shared_dropboxes: true,
            big_guns_mode: BigGunsMode::Keep,
            broken_steel_balance: unified,
            xp_scale: if unified { 0.75 } else { 1.0 },
            fo3_weapon_dt_balance: unified,
        }
    }
}

/// Optional Native TTW dual-wasteland settings read from `[DualWasteland]` (and the
/// backward-compatible `[Game] LinkedFallout3Path` / `LinkedFalloutNVPath` keys) in
/// `NVForever.ini` [design].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DualWastelandConfig {
    /// Explicit `[DualWasteland] Enabled=1|0` toggle. `None` enables dual-wasteland
    /// automatically when both distinct read-only installs are configured.
    pub enabled: Option<bool>,
    /// Read-only Fallout 3 install folder.
    pub fallout3_dir: Option<PathBuf>,
    /// Read-only Fallout: New Vegas install folder.
    pub fallout_nv_dir: Option<PathBuf>,
    /// Native per-wasteland rules (default) or unified FNV rules.
    pub ruleset: DualRuleset,
    /// Optional unified level cap across both wastelands (`[DualWasteland] MaxLevel=50`).
    /// Defaults to `Some(50)` in active dual-wasteland sessions when unset.
    pub max_level: Option<i32>,
    /// Game days elapsed during cross-country train travel (`[DualWasteland] TrainTravelDays`,
    /// default `14.0`; `0` for instant travel).
    pub train_travel_days: Option<f32>,
    /// Granular Wave 2 ruleset toggles (synced with `ruleset`, `max_level`, and
    /// `train_travel_days` via [`DualWastelandConfig::effective_rules`]).
    pub rules: DualWastelandRules,
}

impl DualWastelandConfig {
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.fallout3_dir.is_none()
            && self.fallout_nv_dir.is_none()
            && self.ruleset == DualRuleset::Native
            && self.max_level.is_none()
            && self.train_travel_days.is_none()
            && self.rules == DualWastelandRules::for_ruleset(DualRuleset::Native)
    }

    /// Resolve effective [`DualWastelandRules`] keeping Wave 1 shorthand fields
    /// (`ruleset`, `max_level`, `train_travel_days`) and `rules` synchronized.
    pub fn effective_rules(&self) -> DualWastelandRules {
        let mut r = if self.rules.ruleset == self.ruleset {
            self.rules
        } else {
            DualWastelandRules::for_ruleset(self.ruleset)
        };
        if let Some(cap) = self.max_level {
            r.max_level = Some(cap);
        }
        if let Some(days) = self.train_travel_days {
            r.repeat_trip_travel_days = days;
        }
        r
    }
}

/// Validated pair of read-only original installs for Native TTW [design].
#[derive(Debug, Clone)]
pub struct DualWastelandInstalls {
    pub fallout3: GameInstall,
    pub fallout_nv: GameInstall,
    pub ruleset: DualRuleset,
    pub max_level: i32,
    pub train_travel_days: f32,
    pub rules: DualWastelandRules,
}

impl DualWastelandInstalls {
    pub fn for_kind(&self, kind: GameKind) -> &GameInstall {
        match kind {
            GameKind::Fallout3 => &self.fallout3,
            GameKind::FalloutNV => &self.fallout_nv,
        }
    }

    pub fn other(&self, kind: GameKind) -> &GameInstall {
        self.for_kind(kind.other())
    }

    pub fn check_all_files(&self) -> Result<(), InstallError> {
        self.fallout3.check_files()?;
        self.fallout_nv.check_files()?;
        Ok(())
    }

    pub fn check_separation(&self, home: &EngineHome, exe: Option<&Path>) -> Vec<Violation> {
        let mut v = check_separation(home, &self.fallout3, exe);
        for item in check_separation(home, &self.fallout_nv, exe) {
            if !v.contains(&item) {
                v.push(item);
            }
        }
        v
    }
}

fn parse_ini_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    /// The original game's install folder (read-only input).
    pub game_dir: Option<PathBuf>,
    /// `[Text] CodePage`, as written (checked where it is used); None: not set.
    pub code_page: Option<String>,
    /// `[Interface] CjkFontPath`, absolute or relative to the INI.
    pub cjk_font_path: Option<PathBuf>,
    /// Optional Native TTW dual-wasteland configuration (`[DualWasteland]` or linked keys
    /// in `[Game]`). Empty for single-game and classic MPI TTW installs.
    pub dual_wasteland: DualWastelandConfig,
}

/// `nvforever.json` of earlier builds; unknown keys are ignored.
#[derive(Deserialize)]
struct LegacyConfig {
    #[serde(default)]
    game_dir: Option<PathBuf>,
}

const INI_HEADER: &str = "; NVForever settings. Path is your Fallout: New Vegas folder (the one holding Data);\n; change it here, or delete this file to be asked again at the next start.\n; [design, #2215] Pip-Boy pages use their menu files by default.\n; To use hand-built Pip-Boy pages, add a [UI] section with an empty TileMenus= line.\n";

impl Config {
    /// The INI, else the `nvforever.json` of an earlier build in the same folder, else
    /// nothing set.
    pub fn load(home: &EngineHome) -> Result<Config, InstallError> {
        let p = home.config_file();
        match std::fs::read_to_string(&p) {
            Ok(t) => return Ok(Config::from_ini(&t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(InstallError::Io(p, e)),
        }
        let legacy = home.root.join(LEGACY_CONFIG_FILE);
        let text = match std::fs::read_to_string(&legacy) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(InstallError::Io(legacy, e)),
        };
        let c: LegacyConfig =
            serde_json::from_str(&text).map_err(|e| InstallError::Config(format!("{}: {e}", legacy.display())))?;
        Ok(Config {
            game_dir: c.game_dir,
            ..Config::default()
        })
    }

    pub fn from_ini(text: &str) -> Config {
        let trim_path = |raw: String| {
            let trimmed = raw.trim_matches('"').trim().to_owned();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        };
        let fallout3_dir = ini_get(text, "DualWasteland", "Fallout3Path")
            .and_then(trim_path)
            .or_else(|| ini_get(text, "Game", "LinkedFallout3Path").and_then(trim_path));
        let fallout_nv_dir = ini_get(text, "DualWasteland", "FalloutNVPath")
            .and_then(trim_path)
            .or_else(|| ini_get(text, "Game", "LinkedFalloutNVPath").and_then(trim_path));
        let enabled = ini_get(text, "DualWasteland", "Enabled").and_then(|v| parse_ini_bool(&v));
        let ruleset = ini_get(text, "DualWasteland", "Ruleset")
            .and_then(|v| DualRuleset::parse(&v))
            .unwrap_or(DualRuleset::Native);
        let max_level = ini_get(text, "DualWasteland", "MaxLevel")
            .and_then(|v| v.trim().parse::<i32>().ok())
            .filter(|&n| n > 0);
        let train_travel_days = ini_get(text, "DualWasteland", "TrainTravelDays")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|&d| d >= 0.0 && d.is_finite());
        let mut rules = DualWastelandRules::for_ruleset(ruleset);
        if let Some(cap) = max_level {
            rules.max_level = Some(cap);
        }
        if let Some(days) = train_travel_days {
            rules.repeat_trip_travel_days = days;
        }
        if let Some(v) = ini_get(text, "DualWasteland", "TrainFareCaps")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            rules.train_fare_caps = clamp_train_fare_caps(v);
        }
        if let Some(v) = ini_get(text, "DualWasteland", "TrainScienceBypass")
            .and_then(|s| s.trim().parse::<u8>().ok())
        {
            rules.train_science_bypass = v.min(100);
        }
        if let Some(v) = ini_get(text, "DualWasteland", "FirstTripTimeSkipYears")
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|&y| y >= 0.0 && y.is_finite())
        {
            rules.first_trip_time_skip_years = v;
        }
        if let Some(v) = ini_get(text, "DualWasteland", "MojaveFirstArrival")
            .and_then(|s| MojaveFirstArrival::parse(&s))
        {
            rules.mojave_first_arrival = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "CompanionWheelInDC").and_then(|s| parse_ini_bool(&s))
        {
            rules.companion_wheel_in_dc = v;
        }
        if let Some(v) = ini_get(text, "DualWasteland", "CompanionPerksBothWastes")
            .and_then(|s| parse_ini_bool(&s))
        {
            rules.companion_perks_both_wastes = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "CompanionSlotLimit").and_then(|s| parse_ini_bool(&s))
        {
            rules.companion_slot_limit = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "UnifiedCrafting").and_then(|s| parse_ini_bool(&s))
        {
            rules.unified_crafting = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "TrueIronSightsFO3").and_then(|s| parse_ini_bool(&s))
        {
            rules.true_iron_sights_fo3 = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "ArmorFormula").and_then(|s| ArmorFormulaMode::parse(&s))
        {
            rules.armor_formula = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "HardcoreInDC").and_then(|s| parse_ini_bool(&s))
        {
            rules.hardcore_in_dc = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "BobbleheadMode").and_then(|s| BobbleheadMode::parse(&s))
        {
            rules.bobblehead_mode = v;
        }
        if let Some(v) = ini_get(text, "DualWasteland", "SpeechCheckMode")
            .and_then(|s| SpeechCheckMode::parse(&s))
        {
            rules.speech_check_mode = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "PerkRate").and_then(|s| PerkRateMode::parse(&s))
        {
            rules.perk_rate = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "UnifiedChallenges").and_then(|s| parse_ini_bool(&s))
        {
            rules.unified_challenges = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "DCGoatTraits").and_then(|s| parse_ini_bool(&s))
        {
            rules.dc_goat_traits = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "SharedDropboxes").and_then(|s| parse_ini_bool(&s))
        {
            rules.shared_dropboxes = v;
        }
        if let Some(v) =
            ini_get(text, "DualWasteland", "BigGunsMode").and_then(|s| BigGunsMode::parse(&s))
        {
            rules.big_guns_mode = v;
        }
        if let Some(v) = ini_get(text, "DualWasteland", "BrokenSteelBalance")
            .and_then(|s| parse_ini_bool(&s))
        {
            rules.broken_steel_balance = v;
        }
        if let Some(v) = ini_get(text, "DualWasteland", "XpScale")
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|x| x.is_finite())
        {
            rules.xp_scale = clamp_xp_scale(v);
        }
        if let Some(v) = ini_get(text, "DualWasteland", "Fo3WeaponDtBalance")
            .and_then(|s| parse_ini_bool(&s))
        {
            rules.fo3_weapon_dt_balance = v;
        }
        Config {
            game_dir: ini_get(text, "Game", "Path").filter(|s| !s.is_empty()).map(PathBuf::from),
            code_page: ini_get(text, "Text", "CodePage").filter(|s| !s.is_empty()),
            cjk_font_path: ini_get(text, "Interface", "CjkFontPath").and_then(trim_path),
            dual_wasteland: DualWastelandConfig {
                enabled,
                fallout3_dir,
                fallout_nv_dir,
                ruleset,
                max_level,
                train_travel_days,
                rules,
            },
        }
    }

    /// Resolve a validated Fallout 3 + Fallout: New Vegas install pair for Native TTW.
    ///
    /// Returns `Ok(None)` when dual-wasteland mode is disabled or only one wasteland is
    /// configured (preserving 100% single-game and classic MPI TTW compatibility).
    pub fn resolve_dual_wasteland(&self, active: Option<&GameInstall>) -> Result<Option<DualWastelandInstalls>, InstallError> {
        if self.dual_wasteland.enabled == Some(false) {
            return Ok(None);
        }
        let primary = match active {
            Some(g) => Some(g.clone()),
            None => match &self.game_dir {
                Some(p) => GameInstall::open(p).ok(),
                None => None,
            },
        };
        let fo3_candidate = match &self.dual_wasteland.fallout3_dir {
            Some(p) => Some(GameInstall::open(p)?),
            None => primary.as_ref().filter(|g| g.kind == GameKind::Fallout3).cloned(),
        };
        let fnv_candidate = match &self.dual_wasteland.fallout_nv_dir {
            Some(p) => Some(GameInstall::open(p)?),
            None => primary.as_ref().filter(|g| g.kind == GameKind::FalloutNV).cloned(),
        };
        let (Some(fo3), Some(fnv)) = (fo3_candidate, fnv_candidate) else {
            return Ok(None);
        };
        if fo3.kind != GameKind::Fallout3 {
            return Err(InstallError::Config(format!(
                "DualWasteland Fallout3Path ({}) is {}, not a standalone Fallout 3 install",
                fo3.root.display(),
                fo3.kind.display_name()
            )));
        }
        if fnv.kind != GameKind::FalloutNV {
            return Err(InstallError::Config(format!(
                "DualWasteland FalloutNVPath ({}) is {}, not a Fallout: New Vegas install",
                fnv.root.display(),
                fnv.kind.display_name()
            )));
        }
        if key(&fo3.root) == key(&fnv.root) {
            return Ok(None);
        }
        let rules = self.dual_wasteland.effective_rules();
        Ok(Some(DualWastelandInstalls {
            fallout3: fo3,
            fallout_nv: fnv,
            ruleset: self.dual_wasteland.ruleset,
            max_level: rules.max_level.unwrap_or(50),
            train_travel_days: rules.repeat_trip_travel_days,
            rules,
        }))
    }

    /// `text` (an existing INI, or empty) with this config's keys set. A new INI is marked
    /// as not started with yet ([`FIRST_START_KEY`]).
    pub fn to_ini(&self, text: &str) -> String {
        let new = text.trim().is_empty();
        let base = if new { INI_HEADER.to_string() } else { text.to_string() };
        let path = self.game_dir.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let mut t = ini_set(&base, "Game", "Path", &path);
        if !self.dual_wasteland.is_empty() {
            let rules = self.dual_wasteland.effective_rules();
            let preset = DualWastelandRules::for_ruleset(self.dual_wasteland.ruleset);
            let write_bool = |t: &mut String, key: &str, val: bool, def: bool| {
                if val != def || ini_get(t, "DualWasteland", key).is_some() {
                    *t = ini_set(t, "DualWasteland", key, if val { "1" } else { "0" });
                }
            };
            let write_str = |t: &mut String, key: &str, val: &str, def: &str| {
                if val != def || ini_get(t, "DualWasteland", key).is_some() {
                    *t = ini_set(t, "DualWasteland", key, val);
                }
            };
            if let Some(enabled) = self.dual_wasteland.enabled {
                t = ini_set(&t, "DualWasteland", "Enabled", if enabled { "1" } else { "0" });
            }
            if let Some(fo3) = &self.dual_wasteland.fallout3_dir {
                t = ini_set(&t, "DualWasteland", "Fallout3Path", &fo3.to_string_lossy());
            }
            if let Some(fnv) = &self.dual_wasteland.fallout_nv_dir {
                t = ini_set(&t, "DualWasteland", "FalloutNVPath", &fnv.to_string_lossy());
            }
            if self.dual_wasteland.ruleset != DualRuleset::Native || ini_get(&t, "DualWasteland", "Ruleset").is_some() {
                t = ini_set(&t, "DualWasteland", "Ruleset", self.dual_wasteland.ruleset.as_str());
            }
            if let Some(cap) = self.dual_wasteland.max_level.or_else(|| {
                (rules.max_level != preset.max_level
                    || ini_get(&t, "DualWasteland", "MaxLevel").is_some())
                .then_some(rules.max_level)
                .flatten()
            }) {
                t = ini_set(&t, "DualWasteland", "MaxLevel", &cap.to_string());
            }
            if rules.train_fare_caps != preset.train_fare_caps
                || ini_get(&t, "DualWasteland", "TrainFareCaps").is_some()
            {
                t = ini_set(
                    &t,
                    "DualWasteland",
                    "TrainFareCaps",
                    &clamp_train_fare_caps(rules.train_fare_caps).to_string(),
                );
            }
            if rules.train_science_bypass != preset.train_science_bypass
                || ini_get(&t, "DualWasteland", "TrainScienceBypass").is_some()
            {
                t = ini_set(
                    &t,
                    "DualWasteland",
                    "TrainScienceBypass",
                    &rules.train_science_bypass.to_string(),
                );
            }
            if (rules.first_trip_time_skip_years - preset.first_trip_time_skip_years).abs()
                > f32::EPSILON
                || ini_get(&t, "DualWasteland", "FirstTripTimeSkipYears").is_some()
            {
                t = ini_set(
                    &t,
                    "DualWasteland",
                    "FirstTripTimeSkipYears",
                    &format!("{}", rules.first_trip_time_skip_years),
                );
            }
            if self.dual_wasteland.train_travel_days.is_some()
                || (rules.repeat_trip_travel_days - preset.repeat_trip_travel_days).abs()
                    > f32::EPSILON
                || ini_get(&t, "DualWasteland", "TrainTravelDays").is_some()
            {
                t = ini_set(
                    &t,
                    "DualWasteland",
                    "TrainTravelDays",
                    &format!("{}", rules.repeat_trip_travel_days),
                );
            }
            write_str(
                &mut t,
                "MojaveFirstArrival",
                rules.mojave_first_arrival.as_str(),
                preset.mojave_first_arrival.as_str(),
            );
            write_bool(
                &mut t,
                "CompanionWheelInDC",
                rules.companion_wheel_in_dc,
                preset.companion_wheel_in_dc,
            );
            write_bool(
                &mut t,
                "CompanionPerksBothWastes",
                rules.companion_perks_both_wastes,
                preset.companion_perks_both_wastes,
            );
            write_bool(
                &mut t,
                "CompanionSlotLimit",
                rules.companion_slot_limit,
                preset.companion_slot_limit,
            );
            write_bool(&mut t, "UnifiedCrafting", rules.unified_crafting, preset.unified_crafting);
            write_bool(
                &mut t,
                "TrueIronSightsFO3",
                rules.true_iron_sights_fo3,
                preset.true_iron_sights_fo3,
            );
            write_str(
                &mut t,
                "ArmorFormula",
                rules.armor_formula.as_str(),
                preset.armor_formula.as_str(),
            );
            write_bool(&mut t, "HardcoreInDC", rules.hardcore_in_dc, preset.hardcore_in_dc);
            write_str(
                &mut t,
                "BobbleheadMode",
                rules.bobblehead_mode.as_str(),
                preset.bobblehead_mode.as_str(),
            );
            write_str(
                &mut t,
                "SpeechCheckMode",
                rules.speech_check_mode.as_str(),
                preset.speech_check_mode.as_str(),
            );
            write_str(&mut t, "PerkRate", rules.perk_rate.as_str(), preset.perk_rate.as_str());
            write_bool(
                &mut t,
                "UnifiedChallenges",
                rules.unified_challenges,
                preset.unified_challenges,
            );
            write_bool(&mut t, "DCGoatTraits", rules.dc_goat_traits, preset.dc_goat_traits);
            write_bool(&mut t, "SharedDropboxes", rules.shared_dropboxes, preset.shared_dropboxes);
            write_str(
                &mut t,
                "BigGunsMode",
                rules.big_guns_mode.as_str(),
                preset.big_guns_mode.as_str(),
            );
            write_bool(
                &mut t,
                "BrokenSteelBalance",
                rules.broken_steel_balance,
                preset.broken_steel_balance,
            );
            let xp_scale = clamp_xp_scale(rules.xp_scale);
            if (xp_scale - preset.xp_scale).abs() > f32::EPSILON
                || ini_get(&t, "DualWasteland", "XpScale").is_some()
            {
                t = ini_set(&t, "DualWasteland", "XpScale", &format!("{xp_scale}"));
            }
            write_bool(
                &mut t,
                "Fo3WeaponDtBalance",
                rules.fo3_weapon_dt_balance,
                preset.fo3_weapon_dt_balance,
            );
        }
        if new {
            with_first_start(&t)
        } else {
            t
        }
    }

    pub fn save(&self, home: &EngineHome, game: Option<&GameInstall>) -> Result<(), InstallError> {
        let p = home.config_file();
        guard_write(&p, game)?;
        let old = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(InstallError::Io(p, e)),
        };
        std::fs::create_dir_all(&home.root).map_err(|e| InstallError::Io(home.root.clone(), e))?;
        write_whole(&p, self.to_ini(&old).as_bytes())
    }
}

/// Write a small text file whole or not at all: beside its place as `<name>.tmp`,
/// flushed, then renamed over the old one. A crash or a full disk mid-write leaves the
/// old file, not a cut one (a cut plugins.txt would come back with the lost plugins
/// switched off, #1982). The caller has passed `path` through [`guard_write`].
pub fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), InstallError> {
    use std::io::Write;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let io = |e| InstallError::Io(path.to_path_buf(), e);
    {
        let mut f = std::fs::File::create(&tmp).map_err(io)?;
        f.write_all(bytes).map_err(io)?;
        f.sync_all().map_err(io)?;
    }
    std::fs::rename(&tmp, path).map_err(io)
}

/// The name of an INI line's `[section]`, if it is one.
fn ini_section(line: &str) -> Option<&str> {
    let t = line.trim();
    t.strip_prefix('[').and_then(|r| r.strip_suffix(']')).map(str::trim)
}

/// `key=value` of an INI line that is not a comment, both trimmed.
fn ini_pair(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.starts_with(';') || t.starts_with('#') {
        return None;
    }
    t.split_once('=').map(|(k, v)| (k.trim(), v.trim()))
}

/// Every `key=value` line of `[section]` (the section's name compared without case), in
/// file order, comments left out; a key given twice is listed twice. The launcher lists
/// the `[Settings]` rows with it.
pub fn ini_pairs(text: &str, section: &str) -> Vec<(String, String)> {
    let mut in_section = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(s) = ini_section(line) {
            in_section = s.eq_ignore_ascii_case(section);
        } else if in_section {
            if let Some((k, v)) = ini_pair(line) {
                out.push((k.to_string(), v.to_string()));
            }
        }
    }
    out
}

/// The value of `key` in `[section]` (names compared without case); the first one wins.
pub fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        if let Some(s) = ini_section(line) {
            in_section = s.eq_ignore_ascii_case(section);
        } else if in_section {
            if let Some((_, v)) = ini_pair(line).filter(|(k, _)| k.eq_ignore_ascii_case(key)) {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// `[Game] FirstStart`: `1` in an INI NVForever has not started with yet. Whatever makes a
/// new INI (the first start, `fnvtool setup`, the launcher) writes it, and the engine's
/// start sets it to `0` [design, #3909: an INI without the key was made before it, by a
/// player who has started the game, so nothing is taken for a first start].
pub const FIRST_START_KEY: &str = "FirstStart";

/// `text` marked as an INI the engine has not started with yet ([`FIRST_START_KEY`]).
pub fn with_first_start(text: &str) -> String {
    ini_set(text, "Game", FIRST_START_KEY, "1")
}

/// Whether the INI `text` is marked as not started with yet ([`FIRST_START_KEY`]).
pub fn first_start_pending(text: &str) -> bool {
    ini_get(text, "Game", FIRST_START_KEY).is_some_and(|v| v.trim() == "1")
}

/// `text` marked as started with ([`FIRST_START_KEY`] `0`).
pub fn after_first_start(text: &str) -> String {
    ini_set(text, "Game", FIRST_START_KEY, "0")
}

/// `text` with `key=value` in `[section]`: the first such line replaced, else the key added
/// after the section's last line, else the section added at the end. Other lines are kept.
pub fn ini_set(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let entry = format!("{key}={value}");
    let mut in_section = false;
    let mut last_in_section: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(s) = ini_section(line) {
            in_section = s.eq_ignore_ascii_case(section);
            if in_section {
                last_in_section = Some(i);
            }
        } else if in_section {
            if ini_pair(line).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key)) {
                lines[i] = entry;
                return lines.join("\n") + "\n";
            }
            if !line.trim().is_empty() {
                last_in_section = Some(i);
            }
        }
    }
    match last_in_section {
        Some(i) => lines.insert(i + 1, entry),
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            lines.push(entry);
        }
    }
    lines.join("\n") + "\n"
}

/// The canonical path, without Windows' verbatim prefix where the plain form means the
/// same (`\\?\C:\x` → `C:\x`, `\\?\UNC\srv\x` → `\\srv\x`): it is shown to the player and
/// stored in the INI.
fn canonical(p: &Path) -> Result<PathBuf, InstallError> {
    std::fs::canonicalize(p).map(|c| plain(&c)).map_err(|e| InstallError::Io(p.to_path_buf(), e))
}

fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') && rest.len() < 260 => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// Best-effort absolute, normalized form even for paths that do not exist yet:
/// canonicalize the longest existing ancestor and append the rest lexically.
pub fn normalize(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map(|c| c.join(p)).unwrap_or_else(|_| p.to_path_buf())
    };
    let mut existing = abs.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(c) = std::fs::canonicalize(&existing) {
            let mut out = c;
            for t in tail.iter().rev() {
                out.push(t);
            }
            return lexical(&out);
        }
        // Walk up by component, not file_name(): file_name() is None for a path that
        // ends in `..`, which used to drop to the uncanonicalized path, so a symlinked
        // base (macOS /var -> /private/var) no longer matched its canonical form.
        let last = match existing.components().next_back() {
            Some(c @ (Component::Normal(_) | Component::ParentDir | Component::CurDir)) => c.as_os_str().to_os_string(),
            _ => return lexical(&abs),
        };
        match existing.parent() {
            Some(parent) => {
                tail.push(last);
                existing = parent.to_path_buf();
            }
            None => return lexical(&abs),
        }
    }
}

fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn key(p: &Path) -> String {
    let s = normalize(p).to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// True if `inner` is `outer` or below it.
pub fn is_within(inner: &Path, outer: &Path) -> bool {
    let i = key(inner);
    let o = key(outer);
    i == o || i.starts_with(&(o + "/"))
}

#[cfg(test)]
mod tests {
    /// The smoke runner starts every game launch without a home of its own from the INI a
    /// fresh install gets (tools/smoke/smoke/player.py, #7903): its fixture is this, with an
    /// empty `Path=` the runner fills in.
    #[test]
    fn the_smoke_runs_fresh_ini_is_the_launchers() {
        let fixture = include_str!("../../../tools/smoke/fixtures/fresh-install.ini").replace("\r\n", "\n");
        assert_eq!(Config::default().to_ini(""), fixture, "update tools/smoke/fixtures/fresh-install.ini to match");
        assert!(first_start_pending(&fixture));
    }

    use super::*;

    /// This crate's `eprintln!` loses the line, not the program, when stderr is a pipe
    /// whose reader has gone (#8657): a child of this test with its stderr piped writes only
    /// after the pipe is closed. `std::eprintln!` would panic there.
    #[test]
    fn a_line_to_a_closed_stderr_pipe_does_not_panic() {
        let dir = tmp("closed-stderr");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::writes_after_the_pipe_closes", "--nocapture", "--test-threads=1"])
            .env("NVF_CLOSED_STDERR_TEST", &dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stderr.take());
        std::fs::write(dir.join("closed"), b"").unwrap();
        let ended = child.wait().unwrap();
        assert!(ended.success(), "the writer: {ended}");
        assert!(dir.join("done").exists(), "the writer did not get past its lines");
    }

    #[test]
    #[ignore = "entered only by a_line_to_a_closed_stderr_pipe_does_not_panic"]
    fn writes_after_the_pipe_closes() {
        let dir = PathBuf::from(std::env::var_os("NVF_CLOSED_STDERR_TEST").expect("the parent test only"));
        let start = std::time::Instant::now();
        while !dir.join("closed").exists() {
            assert!(start.elapsed() < std::time::Duration::from_secs(60), "the parent never closed the pipe");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for n in 0..100 {
            eprintln!("a warning into a closed pipe ({n})");
        }
        std::fs::write(dir.join("done"), b"").unwrap();
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvf-install-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A write with no game at hand is still refused inside the remembered install
    /// (#994); outside it, it is allowed.
    #[test]
    fn remembered_game_refuses_writes_without_a_game_at_hand() {
        let root = tmp("remembered");
        let g = fake_game(&root.join("game"));
        remember_game_at(&g.data);
        let inside = root.join("game").join("Data").join("out").join("trace.jsonl");
        assert!(matches!(guard_write(&inside, None), Err(InstallError::WriteDenied { .. })));
        assert!(matches!(guard_write(&root.join("game").join("shot.png"), None), Err(InstallError::WriteDenied { .. })));
        assert!(guard_write(&root.join("elsewhere").join("trace.jsonl"), None).is_ok());
        // The same install is among the folders a chosen output folder may not be in.
        assert!(protected_folders().iter().any(|p| is_within(&root.join("game"), p)));
    }

    /// The original's load-order folder is guarded as its user folder is, and a home
    /// there is reported (Windows, where the folder is known) [#1987]. Nothing is written.
    #[test]
    fn the_originals_load_order_folder_is_guarded() {
        let Some(lo) = original_load_order_dir() else { return };
        assert!(matches!(guard_write(&lo.join("plugins.txt"), None), Err(InstallError::WriteDenied { .. })));
        let root = tmp("loadorder");
        let g = fake_game(&root.join("game"));
        assert_eq!(check_separation(&EngineHome::new(lo.clone()), &g, None).len(), 1);
        assert_eq!(check_separation(&EngineHome::new(lo.join("NVForever")), &g, None).len(), 1);
        // NVForever's own folder beside it is fine.
        let own = lo.parent().unwrap().join("NVForever-guard-test");
        assert!(guard_write(&own.join("plugins.txt"), None).is_ok());
    }

    /// Screenshots take the first number not used yet, so a run keeps the last run's.
    #[test]
    fn a_screenshot_takes_the_first_free_number() {
        let d = tmp("shots");
        assert_eq!(first_unused(&d, "nvforever-", "png"), d.join("nvforever-001.png"));
        std::fs::write(d.join("nvforever-001.png"), b"").unwrap();
        std::fs::write(d.join("nvforever-002.png"), b"").unwrap();
        assert_eq!(first_unused(&d, "nvforever-", "png"), d.join("nvforever-003.png"));
        assert_eq!(EngineHome::new(&d).screenshots(), d.join("screenshots"));
    }

    /// A copy whose names differ in case from the game's (`data/falloutnv.esm`,
    /// `deadmoney.esm`), as on a case-sensitive file system, still opens, and its files
    /// are found by the game's names (#995).
    #[test]
    fn a_lower_case_copy_opens_and_finds_the_masters() {
        let root = tmp("lowercase");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("falloutnv.esm"), b"TES4").unwrap();
        std::fs::write(data.join("deadmoney.esm"), b"TES4").unwrap();
        for at in [root.clone(), data.clone()] {
            let g = GameInstall::open(&at).unwrap();
            assert!(g.data.file_name().unwrap().eq_ignore_ascii_case("data"), "{}", g.data.display());
            assert!(g.data_file("FalloutNV.esm").is_some());
            let dm = child_ci(&g.data, "DeadMoney.esm").expect("the add-on master by the game's name");
            assert!(dm.is_file());
        }
        assert!(child_ci(&data, "HonestHearts.esm").is_none());
    }

    fn fake_game(root: &Path) -> GameInstall {
        std::fs::create_dir_all(root.join("Data")).unwrap();
        std::fs::write(root.join("Data").join("FalloutNV.esm"), b"TES4").unwrap();
        GameInstall::open(root).unwrap()
    }

    #[test]
    fn containment() {
        let t = tmp("contain");
        assert!(is_within(&t.join("a/b"), &t));
        assert!(is_within(&t, &t));
        assert!(!is_within(&t.join("ab"), &t.join("a")));
        assert!(is_within(&t.join("a/../a/b"), &t.join("a")));
        std::fs::remove_dir_all(&t).ok();
    }

    /// A base reached through a symlink (macOS: /var -> /private/var) and a path with
    /// `..` below a directory that does not exist yet.
    #[cfg(unix)]
    #[test]
    fn containment_through_symlink_with_dotdot() {
        let t = tmp("symlink");
        std::fs::create_dir_all(t.join("real")).unwrap();
        std::os::unix::fs::symlink(t.join("real"), t.join("link")).unwrap();
        let base = t.join("link");
        assert!(is_within(&base.join("a/../a/b"), &base.join("a")));
        assert!(is_within(&base.join("a/../a/b"), &t.join("real/a")));
        assert!(!is_within(&base.join("a/../c"), &base.join("a")));
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn game_open_accepts_root_or_data() {
        let t = tmp("open");
        let g = fake_game(&t.join("FNV"));
        assert!(g.data.ends_with("Data"));
        let g2 = GameInstall::open(t.join("FNV").join("Data")).unwrap();
        assert_eq!(g.root, g2.root);
        assert!(matches!(GameInstall::open(&t), Err(InstallError::NotAGameInstall(_))));
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn separation_rules() {
        let t = tmp("sep");
        let g = fake_game(&t.join("FNV"));
        let ok = EngineHome::new(t.join("NVForever"));
        assert!(check_separation(&ok, &g, Some(&t.join("NVForever-bin/nvforever.exe"))).is_empty());
        let inside = EngineHome::new(t.join("FNV").join("NVForever"));
        assert_eq!(check_separation(&inside, &g, None).len(), 1);
        let around = EngineHome::new(t.clone());
        assert_eq!(check_separation(&around, &g, None).len(), 1);
        assert_eq!(check_separation(&ok, &g, Some(&t.join("FNV/nvforever.exe"))).len(), 1);
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn writes_into_game_are_denied() {
        let t = tmp("guard");
        let g = fake_game(&t.join("FNV"));
        assert!(guard_write(&t.join("FNV/Data/new.esp"), Some(&g)).is_err());
        assert!(guard_write(&t.join("FNV/../FNV/x.txt"), Some(&g)).is_err());
        assert!(guard_write(&t.join("elsewhere/x.txt"), Some(&g)).is_ok());
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn config_roundtrip() {
        let t = tmp("cfg");
        let home = EngineHome::new(t.join("home"));
        home.create().unwrap();
        assert_eq!(Config::load(&home).unwrap(), Config::default());
        let c = Config { game_dir: Some(t.join("FNV")), ..Config::default() };
        c.save(&home, None).unwrap();
        assert_eq!(Config::load(&home).unwrap(), c);
        let text = std::fs::read_to_string(home.config_file()).unwrap();
        assert!(text.starts_with("; NVForever settings") && text.contains("\n[Game]\nPath="), "{text}");
        // #3909: a new INI is marked as not started with yet; a save keeps the mark's value.
        assert!(first_start_pending(&text), "{text}");
        let again = Config { game_dir: Some(t.join("Other")), ..Config::default() }.to_ini(&after_first_start(&text));
        assert!(!first_start_pending(&again), "{again}");
        assert!(!first_start_pending("[Game]\nPath=F:\\FNV\n"), "an INI from before the key has been started with");
        std::fs::remove_dir_all(&t).ok();
    }

    /// A hand-made `nvforever.ini` on a case-sensitive file system is the INI read and
    /// written: a save does not put a second `NVForever.ini` beside it. With both names
    /// present the exact one wins, as `child_ci` finds it (#995).
    #[test]
    fn an_existing_ini_is_used_whatever_its_case() {
        let t = tmp("cfg-case");
        let home = EngineHome::new(t.join("home"));
        home.create().unwrap();
        let lower = home.root.join("nvforever.ini");
        std::fs::write(&lower, "[Game]\nPath=F:\\FNV\n").unwrap();
        let exact = home.root.join(CONFIG_FILE);
        if exact.exists() {
            // A case-insensitive file system (Windows, macOS): both names are one file, so
            // there is no other case to find.
            std::fs::remove_dir_all(&t).ok();
            return;
        }
        assert_eq!(home.config_file(), lower);
        assert_eq!(Config::load(&home).unwrap().game_dir, Some(PathBuf::from("F:\\FNV")));
        Config { game_dir: Some(PathBuf::from("D:\\FNV")), ..Config::default() }.save(&home, None).unwrap();
        assert!(!exact.exists(), "the save made a second INI");
        assert_eq!(Config::load(&home).unwrap().game_dir, Some(PathBuf::from("D:\\FNV")));
        std::fs::write(&exact, "[Game]\nPath=G:\\FNV\n").unwrap();
        assert_eq!(home.config_file(), exact);
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn code_page_is_read_and_kept() {
        assert_eq!(Config::from_ini("[Text]\nCodePage=\n").code_page, None);
        for page in ["1251", "936", "65001", "UTF-8"] {
            let ini = format!("[Game]\nPath=C:\\FNV\n\n[Text]\nCodePage = {page}\n");
            assert_eq!(Config::from_ini(&ini).code_page.as_deref(), Some(page));
            let again = Config { game_dir: Some(PathBuf::from("D:\\FNV")), ..Config::default() }.to_ini(&ini);
            assert_eq!(Config::from_ini(&again).code_page.as_deref(), Some(page));
        }
    }

    #[test]
    fn cjk_font_path_is_optional_and_kept_when_saving() {
        let text = "[Interface]\nCjkFontPath = \"fonts/My CJK font.otf\"\n";
        let path = Path::new("fonts/My CJK font.otf");
        assert_eq!(Config::from_ini(text).cjk_font_path.as_deref(), Some(path));
        assert_eq!(
            Config::from_ini("[Interface]\nCjkFontPath=\n").cjk_font_path,
            None
        );
        assert_eq!(
            Config::from_ini(&Config::default().to_ini(text))
                .cjk_font_path
                .as_deref(),
            Some(path)
        );
    }

    #[test]
    fn verbatim_prefix_dropped() {
        assert_eq!(plain(Path::new(r"\\?\F:\Steam\FNV")), PathBuf::from(r"F:\Steam\FNV"));
        assert_eq!(plain(Path::new(r"\\?\UNC\srv\share\FNV")), PathBuf::from(r"\\srv\share\FNV"));
        assert_eq!(plain(Path::new(r"\\?\Volume{x}\FNV")), PathBuf::from(r"\\?\Volume{x}\FNV"));
        assert_eq!(plain(Path::new("/home/x")), PathBuf::from("/home/x"));
    }

    #[test]
    fn ini_keeps_missing_and_empty_tile_menu_lists_distinct() {
        for (text, expected) in [
            ("", None),
            ("[UI]\n;TileMenus=MapMenu\n", None),
            ("[UI]\nTileMenus=\n", Some("")),
            ("[ui]\ntilemenus =   \n", Some("")),
            ("[UI]\nTileMenus=MapMenu,StatsMenu\n", Some("MapMenu,StatsMenu")),
        ] {
            assert_eq!(ini_get(text, "UI", "TileMenus").as_deref(), expected);
            let saved = Config::default().to_ini(text);
            assert_eq!(ini_get(&saved, "UI", "TileMenus").as_deref(), expected);
        }
        let new = Config::default().to_ini("");
        assert!(new.contains("add a [UI] section with an empty TileMenus= line"));
    }

    #[test]
    fn ini_pairs_lists_one_section() {
        let t = "[Game]
Path=X

[settings]
; c
a=1
 b = 0.50 
[Other]
c=2
";
        assert_eq!(ini_pairs(t, "Settings"), vec![("a".to_string(), "1".to_string()), ("b".to_string(), "0.50".to_string())]);
        assert!(ini_pairs(t, "None").is_empty());
    }

    #[test]
    fn ini_keeps_other_lines() {
        let text = "; mine\n[Display]\nW=1\n\n[game]\n; the folder\npath = C:\\Old\nOther=2\n";
        assert_eq!(ini_get(text, "Game", "Path").as_deref(), Some("C:\\Old"));
        assert_eq!(
            ini_set(text, "Game", "Path", "F:\\FNV"),
            "; mine\n[Display]\nW=1\n\n[game]\n; the folder\nPath=F:\\FNV\nOther=2\n"
        );
        assert_eq!(ini_set("[Display]\nW=1\n", "Game", "Path", "X"), "[Display]\nW=1\n\n[Game]\nPath=X\n");
        assert_eq!(ini_set("[Game]\nOther=2\n\n[Display]\n", "Game", "Path", "X"), "[Game]\nOther=2\nPath=X\n\n[Display]\n");
        assert_eq!(ini_get("[Game]\n;Path=no\n", "Game", "Path"), None);
        assert_eq!(ini_get("Path=top\n[Other]\nPath=no\n", "Game", "Path"), None);
    }

    #[test]
    fn the_nightly_keeps_its_saves_and_cache_apart() {
        let home = EngineHome::new("/h");
        assert!(!home.is_nightly(), "tests build as stable");
        let nightly = home.for_channel(true);
        assert_eq!(nightly.saves(), Path::new("/h/saves/Nightly"));
        assert_eq!(nightly.cache(), Path::new("/h/cache/nightly"));
        // Shared: the settings, mods and logs.
        assert_eq!(nightly.config_file(), home.config_file());
        assert_eq!(nightly.mods(), home.mods());
        assert_eq!(nightly.logs(), home.logs());
        let stable = nightly.for_channel(false);
        assert_eq!(stable.saves(), Path::new("/h/saves"));
        assert_eq!(stable.cache(), Path::new("/h/cache"));
    }

    #[test]
    fn legacy_json_is_read_and_adopted() {
        let t = tmp("legacy");
        let old = EngineHome::new(t.join("old"));
        old.create().unwrap();
        std::fs::write(old.root.join(LEGACY_CONFIG_FILE), r#"{"format":"nvforever.config/1","game_dir":"F:\\FNV"}"#).unwrap();
        std::fs::write(old.saves().join("a.nvfsave"), b"1").unwrap();
        let new = EngineHome::new(t.join("new"));
        new.create().unwrap();
        std::fs::write(new.saves().join("b.nvfsave"), b"2").unwrap();
        std::fs::write(old.saves().join("b.nvfsave"), b"old").unwrap();
        assert_eq!(new.adopt_legacy(&old).unwrap(), ["a.nvfsave"]);
        assert_eq!(Config::load(&new).unwrap().game_dir, Some(PathBuf::from("F:\\FNV")));
        assert!(new.config_file().is_file());
        assert!(!first_start_pending(&std::fs::read_to_string(new.config_file()).unwrap()), "an old home's player has started before (#3909)");
        assert_eq!(std::fs::read(new.saves().join("b.nvfsave")).unwrap(), b"2");
        assert!(old.saves().join("a.nvfsave").is_file());
        // Once the INI is there, nothing is taken again.
        std::fs::write(old.saves().join("c.nvfsave"), b"3").unwrap();
        assert!(new.adopt_legacy(&old).unwrap().is_empty());
        // Without an old game folder the INI is still written, with the path empty.
        let bare = EngineHome::new(t.join("bare"));
        std::fs::remove_file(old.root.join(LEGACY_CONFIG_FILE)).unwrap();
        assert_eq!(bare.adopt_legacy(&old).unwrap().len(), 3);
        assert_eq!(Config::load(&bare).unwrap(), Config::default());
        assert!(bare.adopt_legacy(&old).unwrap().is_empty());
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn required_files() {
        let t = tmp("required");
        let g = fake_game(&t.join("FNV"));
        assert_eq!(g.missing_files(), REQUIRED_DATA_FILES[1..].to_vec());
        assert!(matches!(g.check_files(), Err(InstallError::MissingFiles(_, ref m)) if m.len() == 7));
        for n in &REQUIRED_DATA_FILES[1..7] {
            // Any case of the name will do.
            std::fs::write(g.data.join(n.to_uppercase()), b"BSA").unwrap();
        }
        // An empty file counts as missing.
        std::fs::write(g.data.join("Update.bsa"), b"").unwrap();
        assert_eq!(g.missing_files(), ["Update.bsa"]);
        std::fs::write(g.data.join("Update.bsa"), b"BSA").unwrap();
        assert!(g.missing_files().is_empty());
        assert!(g.check_files().is_ok());
        assert!(g.addon_masters().is_empty());
        std::fs::write(g.data.join("honesthearts.esm"), b"TES4").unwrap();
        assert_eq!(g.addon_masters(), ["HonestHearts.esm"]);
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn fallout3_and_ttw_detection_and_required_files() {
        let t = tmp("fo3-detect");
        let fo3 = t.join("FO3");
        let fo3_data = fo3.join("Data");
        std::fs::create_dir_all(&fo3_data).unwrap();
        std::fs::write(fo3_data.join("Fallout3.esm"), b"TES4").unwrap();
        let g = GameInstall::open(&fo3).unwrap();
        assert_eq!(g.kind, GameKind::Fallout3);
        assert_eq!(g.kind.base_master(), "Fallout3.esm");
        assert_eq!(g.kind.user_dir_name(), "Fallout3");
        assert_eq!(g.kind.display_name(), "Fallout 3");
        assert_eq!(g.kind.steam_app_ids(), &[22300, 22370]);
        assert_eq!(g.missing_files(), FO3_REQUIRED_DATA_FILES[1..].to_vec());
        for n in &FO3_REQUIRED_DATA_FILES[1..] {
            std::fs::write(fo3_data.join(n.to_lowercase()), b"BSA").unwrap();
        }
        assert!(g.missing_files().is_empty());
        assert!(g.check_files().is_ok());
        assert!(g.addon_masters().is_empty());
        for n in ["zeta.esm", "anchorage.esm"] {
            std::fs::write(fo3_data.join(n), b"TES4").unwrap();
        }
        assert_eq!(g.addon_masters(), ["Anchorage.esm", "Zeta.esm"]);

        // Accepting the Data directory directly also detects Fallout 3.
        let g_data = GameInstall::open(&fo3_data).unwrap();
        assert_eq!(g_data.kind, GameKind::Fallout3);
        assert_eq!(g_data.root, g.root);

        // TTW: both FalloutNV.esm and Fallout3.esm present -> MUST remain FalloutNV.
        let ttw = t.join("TTW");
        let ttw_data = ttw.join("Data");
        std::fs::create_dir_all(&ttw_data).unwrap();
        std::fs::write(ttw_data.join("FalloutNV.esm"), b"TES4").unwrap();
        std::fs::write(ttw_data.join("Fallout3.esm"), b"TES4").unwrap();
        let g_ttw = GameInstall::open(&ttw).unwrap();
        assert_eq!(g_ttw.kind, GameKind::FalloutNV);
        assert_eq!(g_ttw.missing_files(), REQUIRED_DATA_FILES[1..].to_vec());

        // Original Fallout 3 user and load-order directories are also guarded when known.
        if let Some(lo3) = original_load_order_dir_for(GameKind::Fallout3) {
            assert!(lo3.ends_with("Fallout3"));
            assert!(matches!(guard_write(&lo3.join("plugins.txt"), None), Err(InstallError::WriteDenied { .. })));
            assert!(protected_folders().iter().any(|p| is_within(&lo3, p)));
        }
        if let Some(u3) = original_user_dir_for(GameKind::Fallout3) {
            assert!(u3.ends_with("Fallout3"));
            assert!(matches!(guard_write(&u3.join("Fallout.ini"), None), Err(InstallError::WriteDenied { .. })));
        }

        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn dual_wasteland_config_detection_and_isolation() {
        let t = tmp("dual-wasteland");
        let fo3 = t.join("FO3");
        let fnv = t.join("FNV");
        std::fs::create_dir_all(fo3.join("Data")).unwrap();
        std::fs::create_dir_all(fnv.join("Data")).unwrap();
        std::fs::write(fo3.join("Data").join("Fallout3.esm"), b"TES4").unwrap();
        std::fs::write(fnv.join("Data").join("FalloutNV.esm"), b"TES4").unwrap();

        // Single-game config resolves no dual-wasteland pair.
        let single = Config::from_ini(&format!("[Game]\nPath={}\n", fnv.display()));
        assert!(single.resolve_dual_wasteland(None).unwrap().is_none());

        // [Game] LinkedFallout3Path shorthand + [Game] Path=FNV resolves both.
        let linked = Config::from_ini(&format!(
            "[Game]\nPath={}\nLinkedFallout3Path={}\n",
            fnv.display(),
            fo3.display()
        ));
        let dual = linked.resolve_dual_wasteland(None).unwrap().expect("dual installs");
        assert_eq!(dual.fallout3.kind, GameKind::Fallout3);
        assert_eq!(dual.fallout_nv.kind, GameKind::FalloutNV);
        assert_eq!(dual.ruleset, DualRuleset::Native);
        assert_eq!(dual.other(GameKind::Fallout3).kind, GameKind::FalloutNV);
        assert_eq!(dual.other(GameKind::FalloutNV).kind, GameKind::Fallout3);

        // Explicit [DualWasteland] section with Ruleset=unified_fnv round-trips cleanly.
        let cfg = Config {
            game_dir: Some(fnv.clone()),
            dual_wasteland: DualWastelandConfig {
                enabled: Some(true),
                fallout3_dir: Some(fo3.clone()),
                fallout_nv_dir: Some(fnv.clone()),
                ruleset: DualRuleset::UnifiedFnv,
                max_level: Some(50),
                train_travel_days: Some(14.0),
                ..DualWastelandConfig::default()
            },
            ..Config::default()
        };
        let ini = cfg.to_ini("");
        let parsed = Config::from_ini(&ini);
        assert_eq!(parsed.dual_wasteland.enabled, Some(true));
        assert_eq!(parsed.dual_wasteland.ruleset, DualRuleset::UnifiedFnv);
        let dual2 = parsed.resolve_dual_wasteland(None).unwrap().unwrap();
        assert_eq!(dual2.ruleset, DualRuleset::UnifiedFnv);

        // Enabled=0 disables dual-wasteland even when both paths exist.
        let disabled = Config::from_ini(&format!(
            "[Game]\nPath={}\n[DualWasteland]\nEnabled=0\nFallout3Path={}\nFalloutNVPath={}\n",
            fnv.display(),
            fo3.display(),
            fnv.display()
        ));
        assert!(disabled.resolve_dual_wasteland(None).unwrap().is_none());

        // Classic MPI TTW folder passed as Fallout3Path is rejected cleanly.
        let ttw = t.join("ClassicTTW");
        std::fs::create_dir_all(ttw.join("Data")).unwrap();
        std::fs::write(ttw.join("Data").join("FalloutNV.esm"), b"TES4").unwrap();
        std::fs::write(ttw.join("Data").join("Fallout3.esm"), b"TES4").unwrap();
        let bad = Config::from_ini(&format!(
            "[DualWasteland]\nFallout3Path={}\nFalloutNVPath={}\n",
            ttw.display(),
            fnv.display()
        ));
        assert!(bad.resolve_dual_wasteland(None).is_err());

        // Scoped plugins file paths stay separate in dual mode and unchanged in single mode.
        let home = EngineHome::new(t.join("home"));
        assert_eq!(home.plugins_file_for(GameKind::Fallout3, false), home.root.join("plugins.txt"));
        assert_eq!(home.plugins_file_for(GameKind::FalloutNV, false), home.root.join("plugins.txt"));
        assert_eq!(home.plugins_file_for(GameKind::Fallout3, true), home.root.join("plugins-fo3.txt"));
        assert_eq!(home.plugins_file_for(GameKind::FalloutNV, true), home.root.join("plugins-fnv.txt"));

        // Wasteland argument parsing.
        assert_eq!(GameKind::from_wasteland_arg("dc"), Some(GameKind::Fallout3));
        assert_eq!(GameKind::from_wasteland_arg("FO3"), Some(GameKind::Fallout3));
        assert_eq!(GameKind::from_wasteland_arg("mojave"), Some(GameKind::FalloutNV));
        assert_eq!(GameKind::from_wasteland_arg("fnv"), Some(GameKind::FalloutNV));
        assert_eq!(GameKind::from_wasteland_arg("skyrim"), None);

        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn dual_wasteland_rules_presets_ini_overrides_and_default_omission() {
        let native = DualWastelandRules::for_ruleset(DualRuleset::Native);
        assert_eq!(native.ruleset, DualRuleset::Native);
        assert_eq!(native.max_level, Some(50));
        assert_eq!(native.train_fare_caps, 500);
        assert_eq!(native.train_science_bypass, 50);
        assert_eq!(native.first_trip_time_skip_years, 9.0);
        assert_eq!(native.repeat_trip_travel_days, 14.0);
        assert_eq!(native.mojave_first_arrival, MojaveFirstArrival::AskOnArrival);
        assert!(!native.companion_wheel_in_dc);
        assert!(native.companion_perks_both_wastes);
        assert!(native.companion_slot_limit);
        assert!(native.unified_crafting);
        assert!(native.true_iron_sights_fo3);
        assert_eq!(native.armor_formula, ArmorFormulaMode::Native);
        assert!(native.hardcore_in_dc);
        assert_eq!(native.bobblehead_mode, BobbleheadMode::Fallout3);
        assert_eq!(native.speech_check_mode, SpeechCheckMode::Native);
        assert_eq!(native.perk_rate, PerkRateMode::Native);
        assert!(native.unified_challenges);
        assert!(!native.dc_goat_traits);
        assert!(native.shared_dropboxes);
        assert_eq!(native.big_guns_mode, BigGunsMode::Keep);
        assert!(!native.broken_steel_balance);
        assert_eq!(native.xp_scale, 1.0);
        assert!(!native.fo3_weapon_dt_balance);

        let unified = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
        assert_eq!(unified.ruleset, DualRuleset::UnifiedFnv);
        assert!(unified.companion_wheel_in_dc);
        assert_eq!(unified.armor_formula, ArmorFormulaMode::HybridDtDr);
        assert_eq!(unified.bobblehead_mode, BobbleheadMode::TtwPerks);
        assert_eq!(unified.speech_check_mode, SpeechCheckMode::FnvThreshold);
        assert_eq!(unified.perk_rate, PerkRateMode::TtwHardcoreSplit);
        assert!(unified.dc_goat_traits);
        assert_eq!(unified.big_guns_mode, BigGunsMode::Keep);
        assert!(unified.broken_steel_balance);
        assert_eq!(unified.xp_scale, 0.75);
        assert!(unified.fo3_weapon_dt_balance);

        // classic_ttw alias resolves to UnifiedFnv preset and default-omission keeps INI minimal.
        let alias = Config::from_ini("[DualWasteland]\nEnabled=1\nRuleset=classic_ttw\n");
        assert_eq!(alias.dual_wasteland.ruleset, DualRuleset::UnifiedFnv);
        assert_eq!(alias.dual_wasteland.effective_rules(), unified);
        let minimal_ini = alias.to_ini("");
        assert!(minimal_ini.contains("Ruleset=unified_fnv"));
        assert!(!minimal_ini.contains("BobbleheadMode="));
        assert!(!minimal_ini.contains("ArmorFormula="));
        assert!(!minimal_ini.contains("BigGunsMode="));
        assert!(!minimal_ini.contains("TrainFareCaps="));
        assert!(!minimal_ini.contains("BrokenSteelBalance="));
        assert!(!minimal_ini.contains("XpScale="));
        assert!(!minimal_ini.contains("Fo3WeaponDtBalance="));

        // Out-of-range numeric values clamp cleanly.
        let clamped = Config::from_ini(
            "[DualWasteland]\nEnabled=1\nTrainFareCaps=99999\nXpScale=0.05\n",
        );
        assert_eq!(clamped.dual_wasteland.rules.train_fare_caps, 5000);
        assert_eq!(clamped.dual_wasteland.rules.xp_scale, 0.25);
        let clamped_neg = Config::from_ini(
            "[DualWasteland]\nEnabled=1\nTrainFareCaps=-50\nXpScale=9.0\n",
        );
        assert_eq!(clamped_neg.dual_wasteland.rules.train_fare_caps, 0);
        assert_eq!(clamped_neg.dual_wasteland.rules.xp_scale, 2.0);
        assert_eq!(clamp_xp_scale(f32::NAN), 1.0);

        // Individual overrides parse, write, and round-trip cleanly.
        let mut custom = DualWastelandRules::for_ruleset(DualRuleset::UnifiedFnv);
        custom.max_level = Some(60);
        custom.train_fare_caps = 0;
        custom.train_science_bypass = 75;
        custom.first_trip_time_skip_years = 0.0;
        custom.repeat_trip_travel_days = 7.0;
        custom.mojave_first_arrival = MojaveFirstArrival::DirectTrain;
        custom.companion_wheel_in_dc = false;
        custom.companion_perks_both_wastes = false;
        custom.companion_slot_limit = false;
        custom.unified_crafting = false;
        custom.true_iron_sights_fo3 = false;
        custom.armor_formula = ArmorFormulaMode::Native;
        custom.hardcore_in_dc = false;
        custom.bobblehead_mode = BobbleheadMode::Fallout3;
        custom.speech_check_mode = SpeechCheckMode::Native;
        custom.perk_rate = PerkRateMode::EveryLevel;
        custom.unified_challenges = false;
        custom.dc_goat_traits = false;
        custom.shared_dropboxes = false;
        custom.big_guns_mode = BigGunsMode::MergeTtw;
        custom.broken_steel_balance = false;
        custom.xp_scale = 0.5;
        custom.fo3_weapon_dt_balance = false;

        let cfg = Config {
            dual_wasteland: DualWastelandConfig {
                enabled: Some(true),
                ruleset: DualRuleset::UnifiedFnv,
                max_level: Some(60),
                train_travel_days: Some(7.0),
                rules: custom,
                ..DualWastelandConfig::default()
            },
            ..Config::default()
        };
        let ini = cfg.to_ini("");
        let parsed = Config::from_ini(&ini);
        assert_eq!(parsed.dual_wasteland.effective_rules(), custom);
        assert_eq!(parsed.dual_wasteland.max_level, Some(60));
        assert_eq!(parsed.dual_wasteland.train_travel_days, Some(7.0));
        assert_eq!(parsed.dual_wasteland.rules.big_guns_mode, BigGunsMode::MergeTtw);

        // Single-game INI stays completely clean (no [DualWasteland] section emitted).
        let single = Config::from_ini("[Game]\nPath=FalloutNV\n");
        assert!(single.dual_wasteland.is_empty());
        assert!(!single.to_ini("").contains("[DualWasteland]"));

        // Existing Wave 1 struct-literal style (ruleset overridden without updating rules).
        let w1_style = DualWastelandConfig {
            enabled: Some(true),
            ruleset: DualRuleset::UnifiedFnv,
            ..DualWastelandConfig::default()
        };
        assert_eq!(w1_style.effective_rules(), unified);
    }
}
