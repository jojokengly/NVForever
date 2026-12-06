//! Files and startup loading for the tile tree [design: ui-tile-tree.md §3, §9].

use crate::{game::menus, Game};
use fnv_sim::{settings::Setting, World};
use fnv_ui::{
    uio::Decision,
    value::{menu_class_name, menu_class_number},
    xml,
    GameStrings, MenuIndex, Source, Ui, Value,
};
use fnv_vfs::{IndependentReader, Vfs};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

/// Where a headless run (`runner::run`, as `fnvtool ext queries`) reads the menus: the
/// files and the menu paths, made from the run's world. Without it the tree stays empty
/// and GetUIFloat reads -999 as for a menu not loaded [design].
pub type HeadlessMenus = Arc<dyn Fn(&World<'_>) -> Option<(Box<dyn Source + Send + Sync>, Vec<String>)> + Send + Sync>;

static HEADLESS: Mutex<Option<HeadlessMenus>> = Mutex::new(None);

/// Set where headless runs read the menus from (the tool's archives).
pub fn set_headless_menus(f: HeadlessMenus) {
    *HEADLESS.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
}

/// Load the always-loaded menus into a headless run's tree, as the engine does at its
/// start ([`load`]), when [`set_headless_menus`] gave the files.
pub(crate) fn load_headless(game: &mut Game<'_>) -> Option<LoadReport> {
    let f = HEADLESS.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    let (files, paths) = f(&game.world)?;
    let report = load(game, files, paths);
    headless_hud(game);
    Some(report)
}

/// The HUD as the engine writes it in GameMode with nothing to show beyond the HUD itself
/// (no sneaking, radiation, prompt or target), once: a headless run has no frames of the
/// engine's HUD [design]. The need words from their settings; every other text as the
/// menu file left it.
fn headless_hud(game: &mut Game<'_>) {
    use crate::ui_hud::{Shown, Texts, NEED_WORDS};
    let needs = NEED_WORDS.map(|(setting, word)| match game.world.setting_value(setting) {
        Some(Setting::Str(v)) if !v.is_empty() => v.clone(),
        _ => word.to_string(),
    });
    let ui = &mut game.ui_tree;
    let text = |p: &str| ui.get_string(&format!("HUDMainMenu/{p}/string")).unwrap_or_default();
    let texts = Texts {
        radiation_word: text("RadiationMeter/radiation_text"),
        radiation_value: text("RadiationMeter/radiation_text_value"),
        xp_label: text("XPMeter/XPLabel"),
        xp_level_up: text("XPMeter/XPLevelUp"),
        needs,
        sneak: None,
        prompt_key: None,
        prompt_verb: None,
        frame: Default::default(),
    };
    let shown = Shown { root: true, corners: true, reticle: true, ..Default::default() };
    crate::ui_hud::write(ui, shown, &texts);
}

/// Menus kept for the run [documented: InjectUIXML notes, ui-tile-tree.md §3.3].
pub const ALWAYS_LOADED: &[&str] = &["HUDMainMenu", "InventoryMenu", "MapMenu", "RepairMenu", "StatsMenu", "ItemModMenu"];

/// Logging remembered until the tree is rebuilt after a load [design].
#[derive(Default)]
pub struct MenuLifetime {
    // StartMenu is also opened by the engine's pause and main screens, outside Game::menu.
    start_open: bool,
    /// `(menu_code, jip_text_input)` pairs that failed to load so a missing vanilla
    /// `TextEditMenu` does not suppress a present `NVSE\Plugins\textinput\texteditmenu.xml`
    /// (or vice versa) [design].
    unavailable: BTreeSet<(u16, bool)>,
    warnings: BTreeSet<String>,
}

#[derive(Default, Debug)]
pub struct LifetimeReport {
    pub changes: Vec<String>,
    pub warnings: Vec<String>,
}

fn class_code(ui: &Ui, root: fnv_ui::TileId) -> Option<u16> {
    match ui.tile(root).get("class")? {
        Value::Sym(name) => menu_class_number(name),
        _ => None,
    }
}

fn always_loaded(name: &str) -> bool {
    ALWAYS_LOADED.iter().any(|menu| name.eq_ignore_ascii_case(menu))
}

/// A nonpersistent menu can still have tiles during its synchronous close callback.
/// In that interval existing traits remain writable, but single-trait setters create none.
pub(crate) fn accepts_new_user_traits(game: &Game<'_>, root: fnv_ui::TileId) -> bool {
    accepts_missing_trait(game, root, always_loaded)
}

/// A resident menu such as a Pip-Boy tab still has to be open for default visibility.
pub(crate) fn accepts_default_visibility(game: &Game<'_>, root: fnv_ui::TileId) -> bool {
    accepts_missing_trait(game, root, |name| name.eq_ignore_ascii_case("HUDMainMenu"))
}

fn accepts_missing_trait(game: &Game<'_>, root: fnv_ui::TileId, always_available: impl FnOnce(&str) -> bool) -> bool {
    let tile = game.ui_tree.tile(root);
    if !tile.kind.eq_ignore_ascii_case("menu") {
        return false;
    }
    let name = &tile.name;
    always_available(name) || class_code(&game.ui_tree, root).or_else(|| menu_class_number(name)).is_none_or(|code| {
        game.menu_open(code)
            || game.ui_prompt == Some(code)
            || (code == menus::START && game.ui_lifetime.start_open)
            || (code == menus::VATS && game.ui_vats)
    })
}

fn warning_key(warning: &str) -> String {
    let (file, message) = warning.split_once(": ").unwrap_or(("tree", warning));
    format!("{}: {message}", file.replace('/', "\\").to_ascii_lowercase())
}

/// The engine calls before scripts, including while its own pause/main menu holds them
/// [design: ui-tile-tree.md §4.1; owner-review.md item 34]. No side menus or groups.
pub fn sync(game: &mut Game<'_>, paused: bool, main_menu: bool) -> LifetimeReport {
    // The engine's prompt over the open menu (`Game::ui_prompt`, T15a) builds as well.
    let mut open: BTreeSet<_> = game.menu.into_iter().chain(game.menu_under).chain(game.ui_prompt).collect();
    if game.dialogue.is_some() {
        open.insert(menus::DIALOGUE);
    }
    game.ui_lifetime.start_open = paused || main_menu;
    if game.ui_lifetime.start_open {
        open.insert(menus::START);
    }
    open.retain(|code| !matches!(*code, menus::PIPBOY | menus::LOADING | menus::VATS));
    // The engine's classic VATS target screen, drawn from the game's file (`Game::ui_vats`).
    if game.ui_vats {
        open.insert(menus::VATS);
    }
    sync_open(game, open, true)
}

/// [design] Load an item menu before its synchronous open callbacks inspect the tree.
/// Menu retirement still follows the ordinary frame's lifetime synchronization.
pub(crate) fn prepare_opening(game: &mut Game<'_>, code: u16) -> LifetimeReport {
    sync_open(game, BTreeSet::from([code]), false)
}

fn sync_open(game: &mut Game<'_>, open: BTreeSet<u16>, retire_closed: bool) -> LifetimeReport {
    let mut report = LifetimeReport::default();
    game.refresh_ui_player_text();
    let Some(files) = game.ui_files.as_deref() else { return report };
    if retire_closed {
        let roots: Vec<_> = game.ui_tree.menus().collect();
        for root in roots {
            let tile = game.ui_tree.tile(root);
            if always_loaded(&tile.name) {
                continue;
            }
            if let Some(code) = class_code(&game.ui_tree, root) {
                if !open.contains(&code) {
                    let _span = tracing::info_span!("tiles::write::menu_drop").entered();
                    game.ui_tree.unload_tile(root);
                    report.changes.push(format!("dropped {}", menu_class_name(code).unwrap()));
                }
            }
        }
    }
    let warning_start = game.ui_tree.warnings.len();
    let uio_before: Vec<_> = game.ui_tree.uio.decisions.iter().map(|d| d.applied).collect();
    for code in open {
        let text_input_mode = code == menus::NAME && game.text_input().is_some();
        let desired_path = if code == menus::NAME {
            crate::ui_text_input::menu_path(game, files).map(str::to_owned)
        } else {
            game.ui_menus.code_path(code).map(str::to_owned)
        };
        let existing_root = game.ui_tree.menus().find(|&root| class_code(&game.ui_tree, root) == Some(code));
        if let Some(existing_root) = existing_root {
            // If `TextEditMenu` switched between vanilla `menus\dialog\texteditmenu.xml`
            // and JIP `nvse\plugins\textinput\texteditmenu.xml` without an intervening
            // closed frame, drop the stale root and rebuild from the active layout [design].
            let stale_text_edit = code == menus::NAME
                && desired_path.as_deref().is_some_and(|want| match &game.ui_tree.tile(existing_root).origin {
                    fnv_ui::Origin::File { path, .. } => {
                        !path.replace('/', "\\").eq_ignore_ascii_case(&want.replace('/', "\\"))
                    }
                    _ => false,
                });
            if !stale_text_edit {
                continue;
            }
            let _span = tracing::info_span!("tiles::write::menu_drop").entered();
            game.ui_tree.unload_tile(existing_root);
            report.changes.push(format!("dropped {}", menu_class_name(code).unwrap()));
        }
        if game.ui_lifetime.unavailable.contains(&(code, text_input_mode)) {
            continue;
        }
        let name = menu_class_name(code).map_or_else(|| format!("menu {code}"), str::to_owned);
        // An attempt: entered too for a menu with no file and a load that fails.
        let span = tracing::info_span!("tiles::write::menu_build").entered();
        let result = match desired_path {
            Some(path) => game.ui_tree.load_menu(files, &path).map(|root| (path, root)),
            None => Err(format!("{name}: no file with matching menu class")),
        };
        drop(span);
        match result {
            Ok((path, root)) => {
                if let Some(input) = game.text_input().filter(|_| code == menus::NAME).cloned() {
                    crate::ui_text_input::sync_to_tree(&mut game.ui_tree, root, &input);
                }
                if game.ysi_xml_enabled() && crate::ui_ysi::is_present(files) {
                    crate::ui_ysi::publish_for_menu(&mut game.ui_tree, files, root, Some(code));
                }
                if crate::ui_search_bar::menu_search_enabled(game) {
                    crate::ui_search_bar::publish_for_menu(&mut game.ui_tree, files, root, Some(code));
                }
                let mut count = 0;
                let mut stack = vec![root];
                while let Some(id) = stack.pop() {
                    count += 1;
                    stack.extend(game.ui_tree.tile(id).children.iter().copied());
                }
                report.changes.push(format!("built {name} ({path}, {count} tiles)"));
            }
            Err(message) => {
                game.ui_lifetime.unavailable.insert((code, text_input_mode));
                report.warnings.push(message);
            }
        }
    }
    // New menus' expressions must be readable by this frame's scripts [design: §4.1].
    if !report.changes.is_empty() {
        let _span = tracing::info_span!("tiles::write::menu_update").entered();
        game.ui_tree.update();
    }
    for warning in &game.ui_tree.warnings[warning_start..] {
        if game.ui_lifetime.warnings.insert(warning_key(warning)) {
            report.warnings.push(warning.clone());
        }
    }
    for (i, d) in game.ui_tree.uio.decisions.iter().enumerate() {
        if d.applied > uio_before[i] {
            report.changes.push(format!("UIO {}:{}: {} applied ({} applications)", d.entry.list, d.entry.line, d.entry.include, d.applied));
        }
    }
    report
}

pub struct UiFiles {
    vfs: Arc<Vfs>,
    strings: GameStrings,
    parsed: Arc<OnceLock<BTreeMap<String, PreparedDoc>>>,
    warmup: Option<Warmup>,
    #[cfg(test)]
    after_warm_read: Option<WarmReadHook>,
    #[cfg(test)]
    publishing: Option<Box<dyn Fn() + Send + Sync>>,
}

#[cfg(test)]
type WarmReadHook = Arc<dyn Fn(&str, &AtomicBool) + Send + Sync>;

struct Warmup {
    cancel: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

impl UiFiles {
    // [design] Only startup replacement and shutdown wait for a canceled read or
    // parse to finish. Foreground menu loads never touch the worker handle.
    fn stop_warmup(&mut self) {
        if let Some(Warmup { cancel, worker }) = self.warmup.take() {
            cancel.store(true, Ordering::Release);
            let _ = worker.join();
        }
    }
}

impl Drop for UiFiles {
    fn drop(&mut self) {
        self.stop_warmup();
    }
}

struct PreparedDoc {
    doc: Arc<xml::Doc>,
    /// Indexed loose files can still change or disappear between loads [design].
    loose_bytes: Option<Arc<[u8]>>,
}

impl UiFiles {
    /// The game strings are the load order's string settings as they are now (one value
    /// per name: the last plugin's record, or a run-time change), over the built-in table
    /// (`fnv_ui::strings`; menu-xml.md §2.4, task T10).
    pub fn new(vfs: Arc<Vfs>, world: &World<'_>) -> Self {
        // Own the strings: scripts keep this source after the world's borrow ends [design].
        let strings = GameStrings::from_settings(world.forms.settings.keys().filter_map(|name| match world.setting_value(name) {
            Some(Setting::Str(value)) => Some((name.as_str(), value.clone())),
            _ => None,
        }));
        Self {
            vfs,
            strings,
            parsed: Default::default(),
            warmup: None,
            #[cfg(test)]
            after_warm_read: None,
            #[cfg(test)]
            publishing: None,
        }
    }

    /// The table `&-sName;` reads from.
    pub fn game_strings(&self) -> &GameStrings {
        &self.strings
    }

    pub fn menu_paths(&self) -> Vec<String> {
        self.vfs.paths(|p| p.starts_with("menus\\") && p.ends_with(".xml") && !p.starts_with("menus\\prefabs\\"))
    }
}

impl Source for UiFiles {
    fn list(&self, dir: &str) -> Vec<String> {
        let prefix = format!("{}\\", fnv_vfs::normalize(dir).trim_end_matches('\\'));
        self.vfs.paths(|p| p.starts_with(&prefix))
    }
    fn is_loose(&self, path: &str) -> bool {
        self.vfs.source_of(path) == Some("loose")
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.vfs.read(path)?.ok()
    }

    fn parsed_doc(&self, path: &str) -> Option<Arc<xml::Doc>> {
        let prepared = self.parsed.get()?.get(&fnv_vfs::normalize(path))?;
        if let Some(bytes) = &prepared.loose_bytes {
            let current = self.read(path)?;
            if current.as_slice() != bytes.as_ref() {
                return None;
            }
        }
        Some(Arc::clone(&prepared.doc))
    }

    fn warm_menu_documents(&mut self, roots: Vec<String>, decisions: &[Decision]) {
        if self.warmup.is_some() {
            self.stop_warmup();
            self.parsed = Arc::default();
        }
        if roots.is_empty() {
            return;
        }
        let vfs = Arc::clone(&self.vfs);
        let parsed = Arc::clone(&self.parsed);
        let cancel = Arc::new(AtomicBool::new(false));
        let canceled = Arc::clone(&cancel);
        let decisions = decisions.iter().filter(|d| d.enabled).cloned().collect();
        #[cfg(test)]
        let after_read = self.after_warm_read.clone();
        #[cfg(test)]
        let publishing = self.publishing.take();
        #[cfg(test)]
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        // [design] The normal loader handles misses while the worker runs or if it cannot start.
        let worker = thread::Builder::new().name("pipboy-xml".into()).spawn(move || {
            #[cfg(test)]
            let _dispatch = tracing::dispatcher::set_default(&dispatch);
            let source = WarmSource {
                vfs: &vfs,
                reader: RefCell::new(vfs.independent_reader()),
                docs: RefCell::default(),
                canceled: &canceled,
                #[cfg(test)]
                after_read,
            };
            // [design] Use the real loader to discover documents. Menu UIO selectors
            // can depend on tiles created by includes or earlier injections.
            let mut scratch = Ui::new();
            scratch.uio.decisions = decisions;
            for path in roots {
                if canceled.load(Ordering::Acquire) {
                    return;
                }
                let _ = scratch.load_menu(&source, &path);
            }
            if !canceled.load(Ordering::Acquire) {
                let _ = parsed.get_or_init(|| {
                    #[cfg(test)]
                    if let Some(publishing) = publishing {
                        publishing();
                    }
                    source.docs.into_inner().into_iter().filter_map(|(path, doc)| doc.map(|doc| (path, doc))).collect()
                });
            }
        });
        if let Ok(worker) = worker {
            self.warmup = Some(Warmup { cancel, worker });
        }
    }

    fn read_archived(&self, path: &str) -> Option<Vec<u8>> {
        self.vfs.read_archived(path)?.ok()
    }

    fn game_string(&self, name: &str) -> Option<String> {
        self.strings.get(name)
    }

    fn game_string_is_built_in(&self, name: &str) -> bool {
        matches!(self.strings.lookup(name), Some((_, fnv_ui::strings::Origin::BuiltIn)))
    }
}

/// [design] Collect unpatched documents as the normal loader reads them. This
/// private source and the scratch tree exist only for the duration of warmup.
struct WarmSource<'a> {
    vfs: &'a Vfs,
    reader: RefCell<IndependentReader<'a>>,
    docs: RefCell<BTreeMap<String, Option<PreparedDoc>>>,
    canceled: &'a AtomicBool,
    #[cfg(test)]
    after_read: Option<WarmReadHook>,
}

impl Source for WarmSource<'_> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        if self.canceled.load(Ordering::Acquire) {
            return None;
        }
        let bytes = self.reader.borrow_mut().read(path);
        #[cfg(test)]
        if let Some(after_read) = &self.after_read {
            after_read(&fnv_vfs::normalize(path), self.canceled);
        }
        if self.canceled.load(Ordering::Acquire) {
            return None;
        }
        bytes?.ok()
    }

    fn is_loose(&self, path: &str) -> bool {
        self.vfs.source_of(path) == Some("loose")
    }

    fn read_doc(&self, path: &str) -> Option<xml::Doc> {
        if self.canceled.load(Ordering::Acquire) {
            return None;
        }
        let mut docs = self.docs.borrow_mut();
        let prepared = docs.entry(fnv_vfs::normalize(path)).or_insert_with(|| {
            let bytes = self.read(path)?;
            let doc = Arc::new(xml::parse(&xml::decode(&bytes)));
            if self.canceled.load(Ordering::Acquire) {
                return None;
            }
            let loose_bytes = self.is_loose(path).then(|| bytes.into());
            Some(PreparedDoc { doc, loose_bytes })
        });
        Some((*prepared.as_ref()?.doc).clone())
    }
}

const PIPBOY_MENUS: [&str; 3] = ["StatsMenu", "InventoryMenu", "MapMenu"];

fn warm_pipboy_documents(ui: &Ui, files: &mut dyn Source, index: &MenuIndex) {
    let roots = PIPBOY_MENUS.iter().filter_map(|name| index.path(name).map(str::to_owned)).collect();
    files.warm_menu_documents(roots, &ui.uio.decisions);
}

/// The text of the game setting `name` for the engine's own menus that stand in for menu
/// files (the tutorial menu, the lockpick menu): what `&-name;` reads in the tree, the load
/// order's string setting over NVForever's labels (`fnv_ui::strings::BUILT_IN`), or the
/// label alone before the menu files are read; empty for a name in neither
/// (menu-xml.md §2.4, task T10).
pub fn game_string(game: &Game<'_>, name: &str) -> String {
    game.ui_files.as_deref().and_then(|f| f.game_string(name)).or_else(|| fnv_ui::strings::built_in(name).map(str::to_owned)).unwrap_or_default()
}

#[derive(Default)]
pub struct LoadReport {
    pub menus: usize,
    pub tiles: usize,
    /// One entry per file; repeated reads of an include report its mends once [design].
    pub warnings: BTreeMap<String, Vec<String>>,
    /// The game strings (`&-sName;`) the loaded menus read, and how many of them had no
    /// text (menu-xml.md §2.4: no plugin record and no built-in text yet).
    pub game_strings: usize,
    pub game_strings_unresolved: usize,
}

impl LoadReport {
    pub fn warning_count(&self) -> usize {
        self.warnings.values().map(Vec::len).sum()
    }
}

/// [design] Without a model-projection consumer, keep the minimap on the HUD.
///
/// The exact override places the map at the source viewport used by the wrist
/// projection (menu-xml.md §11).
fn keep_modern_minimap_on_hud(ui: &mut Ui) {
    if fnv_script::vm::plugin_version("Depth Resolve").is_some() {
        return;
    }

    for decision in &mut ui.uio.decisions {
        if decision.enabled && is_realtime_minimap_override(&decision.entry) {
            decision.enabled = false;
            decision.reason = REALTIME_WITHHELD.into();
        }
    }
}

/// Why [`keep_modern_minimap_on_hud`] withheld Realtime Pip-Boy Map's override.
const REALTIME_WITHHELD: &str = "Depth Resolve unavailable for Realtime Pip-Boy Map";

/// Realtime Pip-Boy Map's UIO entry over Modern Minimap's HUD window.
fn is_realtime_minimap_override(entry: &fnv_ui::uio::Entry) -> bool {
    entry.include == r"stentorious\realtimepipboymap\modernminimap.xml"
        && matches!(&entry.target, fnv_ui::uio::Target::Prefab(path) if path == r"menus\prefabs\stentorious\modernminimap\main.xml")
        && entry.tile.as_deref() == Some("modernminimap")
}

/// Whether this tree withheld Realtime Pip-Boy Map's override of Modern Minimap's window
/// ([`keep_modern_minimap_on_hud`]). The mod's Script Runner file then stays unrun
/// (`crate::script_runner`): it is written for that override, which moves the window off
/// screen as the Pip-Boy's render source, and without it its HUD writes break the minimap
/// itself (T211): `_ToggleUpdate` 0 hides both map pictures, and `_BackgroundPad` 192 grows
/// the window's background into a large dark box [documented: Realtime Pip-Boy Map,
/// `NVSE\plugins\scripts\ln_RealtimePipBoyMap.txt` lines 8 and 116-118; Modern Minimap -
/// ESPless `main.xml` `MapRender`/`WorldMap` `visible` and `Background`; no DLL or plugin
/// source consulted] [design].
pub fn realtime_pip_boy_map_withheld(ui: &Ui) -> bool {
    ui.uio.decisions.iter().any(|d| !d.enabled && d.reason == REALTIME_WITHHELD && is_realtime_minimap_override(&d.entry))
}

pub fn load(game: &mut Game<'_>, files: Box<dyn Source + Send + Sync>, paths: impl IntoIterator<Item = String>) -> LoadReport {
    load_with_model_projection(game, files, paths, false)
}

/// Load menu XML with the renderer's ability to display a projected HUD subtree.
pub fn load_with_model_projection(
    game: &mut Game<'_>,
    mut files: Box<dyn Source + Send + Sync>,
    paths: impl IntoIterator<Item = String>,
    model_projection: bool,
) -> LoadReport {
    // [design] Retire the previous source before starting work for the rebuilt tree.
    drop(game.ui_files.take());
    let mut ui = Ui::new();
    let texts = game.ui_player_text();
    ui.set_player_text(texts.each_ref().map(String::as_str));
    ui.configure_uio(files.as_ref(), |name| game.data.load_order.iter().any(|p| p.eq_ignore_ascii_case(name)));
    if !model_projection {
        keep_modern_minimap_on_hud(&mut ui);
    }
    if !ui.load_globals(files.as_ref()) {
        ui.warnings.push("menus\\globals.xml: not found".into());
    }
    let index = MenuIndex::build(files.as_ref(), paths);
    warm_pipboy_documents(&ui, files.as_mut(), &index);
    ui.warnings.extend(index.warnings.iter().cloned());
    let mut report = LoadReport::default();
    let menu_search = crate::ui_search_bar::menu_search_enabled(game);
    let ysi_present = game.ysi_xml_enabled() && crate::ui_ysi::is_present(files.as_ref());
    for name in ALWAYS_LOADED {
        let Some(path) = index.path(name) else {
            ui.warnings.push(format!("{name}: menu not found"));
            continue;
        };
        match ui.load_menu(files.as_ref(), path) {
            Ok(root) => {
                if *name == "HUDMainMenu" {
                    // The HUD's words from the load order's settings, else ours (#5956).
                    crate::ui_hud::build_named(&mut ui, &|setting, ours| match game.world.setting_value(setting) {
                        Some(Setting::Str(v)) if !v.trim().is_empty() => v.trim().to_string(),
                        _ => fnv_util::words::tr(ours).to_string(),
                    });
                }
                if ysi_present {
                    let code = class_code(&ui, root);
                    crate::ui_ysi::publish_for_menu(&mut ui, files.as_ref(), root, code);
                }
                if menu_search {
                    let code = class_code(&ui, root);
                    crate::ui_search_bar::publish_for_menu(&mut ui, files.as_ref(), root, code);
                }
                report.menus += 1;
                let mut stack = vec![root];
                while let Some(id) = stack.pop() {
                    report.tiles += 1;
                    stack.extend(ui.tile(id).children.iter().copied());
                }
            }
            Err(e) => ui.warnings.push(e),
        }
    }
    ui.update();
    report.game_strings = ui.game_strings_read.len();
    report.game_strings_unresolved = ui.game_strings_read.values().filter(|&&found| !found).count();
    ui.warnings.extend(ui.uio.lines());
    for warning in &ui.warnings {
        let (file, message) = warning.split_once(": ").unwrap_or(("tree", warning));
        let file = if file.to_ascii_lowercase().ends_with(".xml") { file.replace('/', "\\").to_ascii_lowercase() } else { file.into() };
        let messages = report.warnings.entry(file).or_default();
        if !messages.iter().any(|m| m == message) {
            messages.push(message.into());
        }
    }
    game.ui_tree = ui;
    crate::ui_more::tree_rebuilt(game);
    // The old tree's tiles are gone with it [design].
    game.ui_pointer = fnv_ui::input::Pointer::default();
    game.ui_menus = index;
    game.ui_files = Some(files);
    game.ui_lifetime = MenuLifetime { warnings: game.ui_tree.warnings.iter().map(|w| warning_key(w)).collect(), ..MenuLifetime::default() };
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_ui::uio::Target;
    use std::{
        fs,
        path::PathBuf,
        sync::mpsc,
        time::{Duration, Instant},
    };

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn game_data(refs: &fnv_sim::RefTable) -> crate::GameData {
        let plugins = fnv_esm::LoadOrder::new(&[]).unwrap();
        crate::GameData::build(&plugins, &Default::default(), Default::default(), &serde_json::Value::Null, refs)
    }

    fn loose_files(tag: &str, world: &World<'_>, paths: &[(&str, &str)]) -> (PathBuf, UiFiles) {
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!("nvf-ui-warm-{tag}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for (path, text) in paths {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let vfs = Arc::new(Vfs::open(&dir, &[]).unwrap());
        (dir, UiFiles::new(vfs, world))
    }

    fn wait_for_publication(cache: &OnceLock<BTreeMap<String, PreparedDoc>>) -> &BTreeMap<String, PreparedDoc> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(docs) = cache.get() {
                return docs;
            }
            assert!(Instant::now() < deadline, "background XML warm did not complete");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn assert_fallback_before_resume(files: &UiFiles, path: &str, resume: mpsc::Sender<()>) {
        let result = thread::scope(|scope| {
            let (send, result) = mpsc::channel();
            scope.spawn(move || {
                let mut ui = Ui::new();
                let loaded = ui
                    .load_menu(files, path)
                    .map(|root| ui.find_child_path(root, "Fallback").is_some());
                send.send(loaded).unwrap();
            });
            let loaded = result.recv_timeout(TIMEOUT);
            let pending = files.parsed.get().is_none();
            let resumed = resume.send(());
            (loaded, pending, resumed)
        });
        assert_eq!(result, (Ok(Ok(true)), true, Ok(())));
        assert!(wait_for_publication(&files.parsed).contains_key(&fnv_vfs::normalize(path)));
    }

    #[test]
    fn menu_load_falls_back_while_once_lock_is_initializing() {
        let forms = Default::default();
        let refs = Default::default();
        let world = World::new(&forms, &refs, Default::default());
        let path = "menus/stats.xml";
        let (dir, mut files) = loose_files(
            "publishing",
            &world,
            &[(
                path,
                r#"<menu name="StatsMenu"><rect name="Fallback"/></menu>"#,
            )],
        );
        let (publishing, publication_started) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        let paused = Mutex::new(paused);
        files.publishing = Some(Box::new(move || {
            publishing.send(()).unwrap();
            paused.lock().unwrap().recv_timeout(TIMEOUT * 2).unwrap();
        }));
        files.warm_menu_documents(vec![path.into()], &[]);
        publication_started.recv_timeout(TIMEOUT).unwrap();
        assert_fallback_before_resume(&files, path, resume);
        drop(files);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn menu_load_falls_back_while_warmer_reads_stored_bsa_bytes() {
        use fnv_bsa::{flags, write_archive, WriteFile, WriteFolder};
        use tracing::span::Id;
        use tracing_subscriber::{layer::Context, prelude::*, Layer};

        struct PauseStoredRead {
            entered: mpsc::Sender<()>,
            resume: Mutex<mpsc::Receiver<()>>,
        }

        impl<S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>> Layer<S>
            for PauseStoredRead
        {
            fn on_enter(&self, id: &Id, ctx: Context<'_, S>) {
                if ctx
                    .span(id)
                    .is_some_and(|span| span.metadata().name() == "bsa_read_stored_bytes")
                {
                    self.entered.send(()).unwrap();
                    self.resume
                        .lock()
                        .unwrap()
                        .recv_timeout(TIMEOUT * 2)
                        .unwrap();
                }
            }
        }

        let forms = Default::default();
        let refs = Default::default();
        let world = World::new(&forms, &refs, Default::default());
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("nvf-ui-warm-bsa-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let folder = WriteFolder {
            name: b"menus".to_vec(),
            files: vec![WriteFile {
                name: b"stats.xml".to_vec(),
                size_flag_bits: 0,
                data: br#"<menu name="StatsMenu"><rect name="Fallback"/></menu>"#.to_vec(),
            }],
        };
        let mut bytes = Vec::new();
        write_archive(
            &mut bytes,
            flags::DIR_NAMES | flags::FILE_NAMES,
            0,
            0,
            &[folder],
        )
        .unwrap();
        fs::write(dir.join("Test.bsa"), bytes).unwrap();
        let vfs = Arc::new(Vfs::open(&dir, &["Test.bsa".into()]).unwrap());
        let mut files = UiFiles::new(vfs, &world);
        let path = "menus/stats.xml";
        let (entered, reading) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        // Only the worker inherits this subscriber. It pauses between the
        // archive seek and read_exact, inside the stored-byte read.
        let subscriber = tracing_subscriber::registry().with(PauseStoredRead {
            entered,
            resume: Mutex::new(paused),
        });
        tracing::subscriber::with_default(subscriber, || {
            files.warm_menu_documents(vec![path.into()], &[])
        });
        reading.recv_timeout(TIMEOUT).unwrap();
        assert_fallback_before_resume(&files, path, resume);
        drop(files);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restore_retires_the_first_warmup_before_the_second_load() {
        let forms = Default::default();
        let refs = Default::default();
        let data = game_data(&refs);
        let make_world = || World::new(&forms, &refs, Default::default());
        let mut game = Game::new(&data, make_world(), Default::default());
        let old = "menus/old.xml";
        let (old_dir, mut first) = loose_files("before-restore", &game.world, &[
            (old, r#"<menu name="StatsMenu"><include src="old-leaf.xml"/></menu>"#),
            ("menus/prefabs/old-leaf.xml", r#"<rect name="Old"/>"#),
        ]);
        let old_vfs = Arc::downgrade(&first.vfs);
        let old_cache = Arc::clone(&first.parsed);
        let (signal, reads) = mpsc::channel();
        let (canceled, cancellation) = mpsc::channel();
        first.after_warm_read = Some(Arc::new(move |path, cancel| {
            signal.send(path.to_owned()).unwrap();
            let deadline = Instant::now() + TIMEOUT;
            while !cancel.load(Ordering::Acquire) {
                assert!(Instant::now() < deadline, "old warmer was never canceled");
                thread::sleep(Duration::from_millis(1));
            }
            canceled.send(()).unwrap();
        }));
        load(&mut game, Box::new(first), [old.into()]);
        assert_eq!(reads.recv_timeout(TIMEOUT).unwrap(), r"menus\old.xml");

        let mut restored = Game::restore(&data, make_world(), game.cfg, &game.snapshot()).unwrap();
        restored.put_session(game.take_session());
        game = restored;
        // The first worker has joined, given up its VFS, and skipped parsing and
        // publication after the paused read.
        cancellation.try_recv().unwrap();
        assert!(old_vfs.upgrade().is_none());
        assert!(old_cache.get().is_none());
        assert_eq!(reads.try_recv(), Err(mpsc::TryRecvError::Disconnected));

        let new = "menus/new.xml";
        let (new_dir, second) = loose_files("after-restore", &game.world, &[(new, r#"<menu name="StatsMenu"><rect name="New"/></menu>"#)]);
        let new_cache = Arc::clone(&second.parsed);
        let new_vfs = Arc::downgrade(&second.vfs);
        load(&mut game, Box::new(second), [new.into()]);
        assert_eq!(wait_for_publication(&new_cache).len(), 1);
        let files = game.ui_files.as_deref().unwrap();
        assert!(files.parsed_doc(old).is_none());
        assert!(files.parsed_doc(new).is_some());
        assert!(game.ui_tree.find_tile("StatsMenu/New").is_some());
        drop(game);
        assert!(new_vfs.upgrade().is_none());
        fs::remove_dir_all(old_dir).unwrap();
        fs::remove_dir_all(new_dir).unwrap();
    }

    #[test]
    fn startup_warms_menu_index_winners_and_reachable_uio_includes() {
        // Synthetic loose files exercise VFS normalization, mutation and removal.
        let forms = Default::default();
        let refs = Default::default();
        let data = game_data(&refs);
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, Default::default()),
            Default::default(),
        );
        let path = "/MENUS//MODS/Stats_Replacement.XML";
        let winner = "menus/mods/stats_replacement.xml";
        let stock = "menus/main/stats_menu.xml";
        let hud = "menus/main/hud.xml";
        let inventory = "menus/mods/inventory_replacement.xml";
        let map = "menus/mods/map_replacement.xml";
        let paths = [
            (winner, r#"<menu name="StatsMenu"><include src="MiX/first.xml"/><include src="missing.xml"/><include src="depth/0.xml"/></menu><!--"#),
            (stock, r#"<menu name="StatsMenu"><include src="loser.xml"/></menu>"#),
            (hud, r#"<menu name="HUDMainMenu"><include src="hud.xml"/></menu>"#),
            (inventory, r#"<menu name="InventoryMenu"/>"#),
            (map, r#"<menu name="MapMenu"/>"#),
            ("menus/prefabs/mix/first.xml", r#"<rect name="First"><include src="./mix/SECOND.XML"/></rect>"#),
            ("menus/prefabs/mix/second.xml", r#"<rect name="Second"><include src="mix/first.xml"/></rect>"#),
            ("menus/prefabs/menu-patch.xml", r#"<rect name="MenuPatch"><include src="patch-leaf.xml"/></rect>"#),
            ("menus/prefabs/prefab-patch.xml", r#"<rect name="PrefabPatch"/>"#),
            ("menus/prefabs/skipped-menu.xml", r#"<rect name="SkippedMenu"/>"#),
            ("menus/prefabs/skipped-prefab.xml", r#"<rect name="SkippedPrefab"/>"#),
            ("menus/prefabs/patch-leaf.xml", r#"<rect name="PatchLeaf"><x>5</x></rect>"#),
            ("menus/prefabs/hud.xml", r#"<rect name="HudPrefab"/>"#),
            ("menus/prefabs/hud-patch.xml", r#"<rect name="HudPatch"/>"#),
            ("menus/prefabs/loser.xml", r#"<rect name="Loser"/>"#),
            (
                "uio/public/test.txt",
                "menu-patch.xml::sTaTsMeNu::fIrSt\ntrue\nprefab-patch.xml::@prefabs/patch-leaf.xml::pAtChLeAf\ntrue\nskipped-menu.xml::StatsMenu::MissingTile\ntrue\nskipped-prefab.xml::@prefabs/patch-leaf.xml::MissingTile\ntrue\nhud-patch.xml::@prefabs/hud.xml\ntrue\n",
            ),
        ];
        // Keep a unique file at each level, so the first forbidden document
        // can be distinguished from the last file the loader is allowed to read.
        let depth_files: Vec<_> = (0..=16)
            .map(|i| {
                (
                    format!("menus/prefabs/depth/{i}.xml"),
                    format!(r#"<include src="depth/{}.xml"/>"#, i + 1),
                )
            })
            .collect();
        let paths: Vec<_> = paths
            .into_iter()
            .chain(
                depth_files
                    .iter()
                    .map(|(path, xml)| (path.as_str(), xml.as_str())),
            )
            .collect();
        let (dir, files) = loose_files("startup", &game.world, &paths);
        let cache = Arc::clone(&files.parsed);
        let load_tree = |files: &dyn Source| {
            let mut ui = Ui::new();
            ui.configure_uio(files, |_| false);
            ui
        };
        let mut cold = load_tree(&files);
        let cold_root = cold.load_menu(&files, path).unwrap();
        let menu_paths = files.menu_paths();
        load(&mut game, Box::new(files), menu_paths);
        assert_eq!(game.ui_menus.path("StatsMenu"), Some(r"menus\mods\stats_replacement.xml"));
        assert!(game.ui_tree.find_tile("HUDMainMenu/HudPatch").is_some());
        let files = game.ui_files.as_deref().unwrap();
        assert_eq!(wait_for_publication(&cache).len(), 24);
        assert!(files.parsed_doc(path).is_some());
        assert!(files.parsed_doc(inventory).is_some());
        assert!(files.parsed_doc(map).is_some());
        assert!(files.parsed_doc("menus/prefabs/menu-patch.xml").is_some());
        assert!(files.parsed_doc("menus/prefabs/prefab-patch.xml").is_some());
        for include in ["skipped-menu.xml", "skipped-prefab.xml"] {
            let decision = cold.uio.decisions.iter().find(|d| d.entry.include == include).unwrap();
            assert!(decision.enabled);
            assert_eq!(decision.applied, 0);
            assert!(files.parsed_doc(&format!("menus/prefabs/{include}")).is_none());
        }
        assert!(files.parsed_doc("menus/prefabs/depth/15.xml").is_some());
        assert!(files.parsed_doc("menus/prefabs/depth/16.xml").is_none());
        assert!(files.parsed_doc(stock).is_none());
        assert!(files.parsed_doc("menus/prefabs/loser.xml").is_none());
        let first = files.parsed_doc("MENUS/PREFABS/MIX/FIRST.XML").unwrap();
        let alias = files.parsed_doc(r"menus\prefabs\mix\first.xml").unwrap();
        assert!(Arc::ptr_eq(&first, &alias));
        assert!(files.parsed_doc("menus/prefabs/missing.xml").is_none());
        assert!(files.parsed_doc("menus/prefabs/hud.xml").is_none());
        assert!(files.parsed_doc("menus/prefabs/hud-patch.xml").is_none());

        let mut warm = load_tree(files);
        let warm_root = warm.load_menu(files, path).unwrap();
        assert_eq!(cold.warnings, warm.warnings);
        assert!(cold.warnings.iter().any(|w| w.contains("nested too deep")));
        assert!(cold.warnings.iter().any(|w| w.contains("missing.xml: not found")));
        assert_eq!(cold.live_tiles(), warm.live_tiles());
        assert_eq!(cold.get("StatsMenu/First/MenuPatch/PatchLeaf/x"), Some(&Value::Num(5.0)));
        assert_eq!(cold.get("StatsMenu/First/MenuPatch/PatchLeaf/x"), warm.get("StatsMenu/First/MenuPatch/PatchLeaf/x"));
        let mut pending = vec![(cold_root, warm_root)];
        while let Some((a, b)) = pending.pop() {
            let (a, b) = (cold.tile(a), warm.tile(b));
            assert_eq!(a.name, b.name);
            assert_eq!(a.kind, b.kind);
            assert_eq!(a.origin, b.origin);
            assert_eq!(a.children.len(), b.children.len());
            pending.extend(a.children.iter().copied().zip(b.children.iter().copied()));
        }
        assert!(warm.uio.decisions.iter().any(|d| matches!(&d.entry.target, Target::Prefab(_)) && d.applied > 0));

        let loose_menu = dir.join(winner);
        fs::write(&loose_menu, r#"<menu name="Edited"/>"#).unwrap();
        assert!(files.parsed_doc(path).is_none());
        let root = warm.load_menu(files, path).unwrap();
        assert_eq!(warm.tile(root).name, "Edited");
        fs::remove_file(loose_menu).unwrap();
        assert!(files.parsed_doc(path).is_none());
        assert_eq!(warm.load_menu(files, path), Err(format!("{path}: not found")));
        drop(game);
        fs::remove_dir_all(dir).unwrap();
    }
}
