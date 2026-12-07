//! `StartMenu` overlays and script lifecycle for Pause and its Mods page.
//!
//! - **The switch**: `[UI] TileMenus=StartMenu` (`super::vanilla::TileMenus::start`), on
//!   by default (`-StartMenu` in the list turns it off; `super::vanilla`). With it on and a
//!   mod's tiles in `StartMenu` (MCM's include, menu-xml.md §10;
//!   `fnv_ui::Ui::has_mod_added_tiles`), the column has a Mods entry
//!   (`crate::pause::ModsEntry`, [`available`]). `StartMenu` itself is built from the files
//!   whenever the pause menu is open (T3b, `fnv_game::ui_loading::sync`).
//! - **Pause**: the normal page paints mod-added overlays behind the navigation and runs
//!   StartMenu's menu scripts while the world is held ([`tick_pause`]).
//! - **The page** (`crate::pause::Page::Mods`): the mod's tiles of `StartMenu` are drawn
//!   over the pause menu (`super::draw`, [`MODS_Z`]; only the tiles mods added, as T5 draws
//!   the HUD's: a loose replacement of the start menu's file draws its own tiles, not the
//!   archived file's), in interface units; T8's pointer and keys go to `StartMenu`
//!   (`super::input`); and the start menu's MenuMode blocks run each frame
//!   (`Begin MenuMode 1013`, [`tick`]), as they do under the original's start menu, so a
//!   mod's script fills in its page. Esc or Back leave it.
//! - **The original's pause column, for MCM** ([`prepare_column`]): MCM shows its trigger
//!   only while `StartMenu/NOGLOW_BRANCH/main_container` reports `childcount` 8 and places
//!   it from that column. The original's code fills the column with six rows of the file's
//!   `lb_item_template` and writes `childcount` 8, `_alpha` 255 and `_enabled` 1 [observed:
//!   menu-xml.md §10.1]; NVForever's column is hand-built, so the page writes those traits
//!   and makes one code row (the one MCM reads) when it opens. `_enabled` is MCM's after
//!   that (it turns the column off while its window is open).
//! - **MCM opens with the page** ([`tick`]): a click on MCM's trigger once the
//!   trigger has been placed and a mod has registered with MCM, as the
//!   player's click on the original's "Mod Configuration" row; MCM's window closing itself
//!   (its Back, its trigger: `_Menu` back to 0) closes the page ([`ModsPage::closed`])
//!   [design].
//! - **The click waits for MCM's list** (issue #2944): an MCM mod adds itself to MCM's list
//!   (`MCMMods`) from its own `MenuMode 1013` block, Just Assorted Mods after half a second
//!   of `GetSecondsPassed` and then `ListAddForm` [observed: its script source]. The start
//!   menu's frames before the game normally do it (`crate::script`, before a save is read),
//!   but a mod that registers only under the page would meet a click on its 3rd frame with
//!   an empty list, and MCM stops at its "No MCM Mods" check [observed: MCM's script source].
//!   The click waits for the list to have members, at most [`WAIT_FOR`] frames (a list no
//!   mod fills still gets its click) [design].
use bevy::prelude::info;
use fnv_game::game::menus;
use fnv_ui::Ui;
use std::collections::HashSet;

/// The start menu's name [documented: start_menu.xml].
pub const START_MENU: &str = "StartMenu";

/// The surface that initialized a particular StartMenu tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartSurface {
    Pause,
    Mods,
}

impl StartSurface {
    pub(crate) fn for_page(page: crate::pause::Page) -> Self {
        if page == crate::pause::Page::Mods { Self::Mods } else { Self::Pause }
    }
}

/// The Mods page's stacking level: over the pause menu's (110 to 113, `crate::pause`)
/// [design].
pub const MODS_Z: i32 = 115;
/// Normal Pause overlays paint between the backing and its navigation.
pub const PAUSE_OVERLAY_Z: i32 = 111;

/// The archived start menu file's tile names, kept per file path (`super::draw`).
pub type KeptNames = Option<(String, Option<HashSet<String>>)>;

/// Whether the column has a Mods entry: the switch on and a tile in `StartMenu` that a mod
/// adds, as the HUD's mod tiles are told apart (`Ui::mod_tile_drawn`): injected, a
/// template's, a loose UIO include's, or a tile of a loose replacement that the archived
/// file does not have. A loose `start_menu.xml` that only reskins the menu adds none
/// [design]. `files` reads the archived file's names, once per path into `kept`.
pub fn available(switch: super::vanilla::TileMenus, ui: &Ui, files: Option<&dyn fnv_ui::Source>, kept: &mut KeptNames) -> bool {
    if !switch.start {
        return false;
    }
    let Some(menu) = ui.menu(START_MENU).filter(|&m| ui.has_mod_added_tiles(m)) else { return false };
    let vanilla = files.and_then(|f| super::draw::archived_names(ui, menu, f, kept));
    let mut stack = ui.mod_added_tiles(menu);
    while let Some(t) = stack.pop() {
        if !ui.tile(t).live {
            continue;
        }
        if ui.mod_tile_drawn(t, vanilla) {
            return true;
        }
        stack.extend(ui.tile(t).children.iter().copied());
    }
    false
}

/// The start menu's column of the original, the one MCM reads [observed: menu-xml.md §10.1].
pub const COLUMN: &str = "StartMenu/NOGLOW_BRANCH/main_container";
/// MCM's own rect and its trigger [observed: MCM's `MCM.xml`, menu-xml.md §10].
pub const MCM: &str = "StartMenu/MCM";
pub const MCM_TRIGGER: &str = "StartMenu/MCM/MCM_Trigger";
/// The frame of the page MCM's trigger is clicked on: after MCM's first frames have placed
/// it (its install checks run on the first) [design].
const CLICK_AT: u64 = 3;
/// The most frames the click is held for [design].
const CLICK_FOR: u64 = 60;
/// The most frames past [`CLICK_AT`] the click waits for a mod in MCM's list (`MCMMods`):
/// Just Assorted Mods registers after half a second of the start menu's frames; three
/// seconds at 60 frames a second leave room for slower mods [design].
pub const WAIT_FOR: u64 = 180;
/// MCM's list of the mods registered with it [observed: The Mod Configuration Menu.esp].
pub const MCM_MODS: &str = "MCMMods";

/// MCM Extender's search-focus trait: `1` while the player is typing into its Ctrl+F bar
/// [observed: MCMExtender\MenuSearchInput.gek].
pub const MCM_SEARCH_ACTIVE: &str = "StartMenu/_MCMExt+Search";

/// Whether a StartMenu mod currently holds keyboard focus for text entry (e.g. MCM Extender
/// Ctrl+F search).
pub fn text_input_active(ui: &Ui) -> bool {
    ui.get_float(MCM_SEARCH_ACTIVE) == Some(1.0)
        || ui.get_float("StartMenu/_HelpMenu+Search") == Some(1.0)
}

/// The Mods page's state over its frames (`crate::script` keeps it; `crate::pause` reads
/// [`ModsPage::closed`] and [`ModsPage::text_input`]).
#[derive(bevy::prelude::Resource, Default, Debug, Clone, PartialEq, Eq)]
pub struct ModsPage {
    /// Frames of the page so far (0 before its first).
    pub frames: u64,
    /// MCM's window was seen open on this page.
    pub mcm_open: bool,
    /// MCM's window closed itself after being open: the page goes back to the column.
    pub closed: bool,
    /// MCM's trigger is held clicked, until its window opens.
    pub clicking: bool,
    /// The page's frame the trigger was clicked on (one click a page).
    pub clicked_at: Option<u64>,
    /// True while a mod on the Mods page (e.g. MCM Extender Ctrl+F search) is capturing
    /// keyboard text input, so Backspace edits text instead of closing the Mods page.
    pub text_input: bool,
}

/// Whether the page clicks MCM's trigger on this frame: its first frames done, MCM's
/// trigger placed, its window shut, no click yet on this page, and a mod in MCM's list
/// (`listed`) or the wait over ([`WAIT_FOR`]) [design: issue #2944].
pub fn click_now(page: &ModsPage, trigger: bool, open: bool, listed: usize) -> bool {
    page.frames >= CLICK_AT && trigger && !open && page.clicked_at.is_none() && (listed > 0 || page.frames >= CLICK_AT + WAIT_FOR)
}

/// The original's column as MCM reads it, written into `StartMenu` when it was (re)built
/// (with the menu's `alpha` 255, its fade-in done): `childcount` 8, `_alpha` 255 and `_enabled` 1 on [`COLUMN`], and one code row of the
/// file's `lb_item_template` (`lb_item_hotrect`, `target` 1) under it [observed: menu-xml.md
/// §10.1, the pause menu's column; design: one row stands for the six, MCM reads only the
/// first's `target`]. Whether it wrote anything (a fresh tree).
pub fn prepare_column(ui: &mut Ui, files: Option<&dyn fnv_ui::Source>) -> bool {
    use fnv_ui::value::Value;
    let Some(column) = ui.find_tile(COLUMN) else { return false };
    if ui.tile(column).get("childcount").is_some() {
        return false;
    }
    // The menu faded in, as the code does for a menu it shows (its file starts it at 0;
    // `super::vats_menu::write` likewise) [design].
    if let Some(menu) = ui.menu(START_MENU) {
        ui.set_trait(menu, "alpha", Value::Num(255.0));
    }
    ui.set_trait(column, "childcount", Value::Num(8.0));
    ui.set_trait(column, "_alpha", Value::Num(255.0));
    ui.set_trait(column, "_enabled", Value::Num(1.0));
    if ui.find_tile(&format!("{COLUMN}/lb_item_hotrect")).is_none() {
        let empty = fnv_ui::MemSource::default();
        if let Some(row) = ui.add_code_tile_from_template(files.unwrap_or(&empty), COLUMN, "lb_item_template", None) {
            ui.set_trait(row, "target", Value::Num(1.0));
        }
    }
    true
}

/// Close a StartMenu surface before returning to the world or building the next surface.
pub(crate) fn close_start_menu(game: &mut fnv_game::Game<'_>) {
    if let Some(root) = game.ui_tree.menu(START_MENU) {
        game.ui_tree.unload_tile(root);
    }
    game.page_menu_event(menus::START, false);
}

/// Retire the Mods page and its MCM state.
pub fn close(game: &mut fnv_game::Game<'_>, page: &mut ModsPage) {
    close_start_menu(game);
    *page = ModsPage::default();
}

/// Whether a `StartMenu` mod overlay has taken over Pause on `Page::Main`
/// (e.g. Modern Help Menu setting `StartMenu/_HelpMenu+Visible > 0`, or a pause mod
/// disabling `StartMenu/NOGLOW_BRANCH/main_container/_enabled == 0`).
pub fn pause_overlay_active(ui: &Ui) -> bool {
    ui.menu(START_MENU).is_some()
        && (ui.get_float("StartMenu/_HelpMenu+Visible").is_some_and(|v| v > 0.0)
            || ui.get_float(&format!("{COLUMN}/_enabled")).is_some_and(|v| v == 0.0))
}

/// Stacking level for `StartMenu` mod tiles: raised above Pause chrome (`MODS_Z`) on
/// `Page::Mods` or while an interactive `StartMenu` mod overlay is active on `Page::Main`.
pub fn pause_overlay_z(ui: Option<&Ui>, mods: bool) -> i32 {
    if mods || ui.is_some_and(pause_overlay_active) {
        MODS_Z
    } else {
        PAUSE_OVERLAY_Z
    }
}

/// Close an active `StartMenu` Pause overlay (e.g. Modern Help Menu on Escape):
/// dispatches `OnMenuClick` on `StartMenu/NOGLOW_BRANCH/ModernHelpMenuBack` if present
/// and restores `StartMenu/_HelpMenu+Visible = 0`, `_HelpMenu+Search = 0`, and
/// `StartMenu/NOGLOW_BRANCH/main_container/_enabled = 1`.
pub fn close_pause_overlay(game: &mut fnv_game::Game<'_>) {
    use fnv_ui::value::Value;
    if let Some(back) = game.ui_tree.find_tile("StartMenu/NOGLOW_BRANCH/ModernHelpMenuBack") {
        let path = game.ui_tree.indexed_path_of(back);
        let id = fnv_game::ui_input::tile_id(&game.ui_tree, back);
        let name = game.ui_tree.indexed_name_of(back);
        game.jip_menu_click(START_MENU, &path, f64::from(menus::START), id, &name);
    }
    if let Some(root) = game.ui_tree.menu(START_MENU) {
        if game.ui_tree.get_float("StartMenu/_HelpMenu+Visible").is_some() {
            game.ui_tree.set_trait(root, "_HelpMenu+Visible", Value::Num(0.0));
        }
        if game.ui_tree.get_float("StartMenu/_HelpMenu+Search").is_some() {
            game.ui_tree.set_trait(root, "_HelpMenu+Search", Value::Num(0.0));
        }
    }
    if let Some(column) = game.ui_tree.find_tile(COLUMN) {
        game.ui_tree.set_trait(column, "_enabled", Value::Num(1.0));
    }
    game.ui_tree.update_values();
}

/// Ensure the vanilla `lb_item_hotrect` row exists under `StartMenu/NOGLOW_BRANCH/main_container`
/// with its `string` set to the `sHelp` game setting (default `"Help"`) so pause-menu mods
/// hooking `StartMenu\NOGLOW_BRANCH\main_container\lb_item_hotrect` (such as Modern Help Menu)
/// find the Help hotrect on the Pause column without polluting mod-tile detection (`Origin::Code`).
pub fn ensure_help_hotrect(game: &mut fnv_game::Game<'_>) -> Option<fnv_ui::TileId> {
    use fnv_ui::value::Value;
    let help_label = match game.world.setting_value("sHelp") {
        Some(fnv_sim::settings::Setting::Str(s)) => s.clone(),
        _ => "Help".to_string(),
    };
    let files = game.ui_files.as_deref().map(|f| f as &dyn fnv_ui::Source);
    let empty = fnv_ui::MemSource::default();
    let src = files.unwrap_or(&empty);
    let ui = &mut game.ui_tree;
    ui.find_tile(COLUMN)?;
    let tile = ui
        .find_tile(&format!("{COLUMN}/lb_item_hotrect"))
        .or_else(|| ui.add_code_tile_from_template(src, COLUMN, "lb_item_template", None))?;
    ui.set_trait(tile, "target", Value::Num(1.0));
    ui.set_trait(tile, "visible", Value::Num(1.0));
    ui.set_trait(tile, "string", Value::Str(help_label));
    Some(tile)
}

/// Dispatch a JIP `OnMenuClick` on the Pause column's vanilla `Help` hotrect with
/// `GetActiveUIComponentFullName` focused on it. Returns the number of handlers invoked
/// (0 when unmodded).
pub fn click_pause_help(game: &mut fnv_game::Game<'_>) -> usize {
    let Some(tile) = ensure_help_hotrect(game) else {
        return 0;
    };
    game.ui_tree.update_values();
    game.ui_pointer.over = Some(tile);
    let path = game.ui_tree.indexed_path_of(tile);
    let id = fnv_game::ui_input::tile_id(&game.ui_tree, tile);
    let name = game.ui_tree.indexed_name_of(tile);
    game.jip_menu_click(START_MENU, &path, f64::from(menus::START), id, &name)
}

/// Initialize the ordinary Pause surface and send its menu-open event.
pub(crate) fn prepare_pause(game: &mut fnv_game::Game<'_>, first_frame: bool) {
    use fnv_ui::value::Value;
    let Some(root) = game.ui_tree.menu(START_MENU) else {
        return;
    };
    if first_frame {
        let ui = &mut game.ui_tree;
        ui.set_trait(root, "visible", Value::Num(1.0));
        ui.set_trait(root, "alpha", Value::Num(255.0));
        // The title image stays in the shared XML. Pause mods read its explicit
        // visibility to distinguish this surface from the main title screen.
        if let Some(title) = ui.find_tile("StartMenu/NOGLOW_BRANCH/main_title") {
            ui.set_trait(title, "visible", Value::Num(0.0));
        }
        if let Some(column) = ui.find_tile(COLUMN) {
            ui.set_trait(column, "_enabled", Value::Num(1.0));
        }
        let _ = ensure_help_hotrect(game);
        game.ui_tree.update_values();
        let ran = game.page_menu_event(menus::START, true);
        info!("scripts: StartMenu opened on Pause ({ran} JIP handlers), running MenuMode {}", menus::START);
    }
}

/// Drive the input to MCM's XML expression, which applies its own one-frame mask.
fn set_trigger_click(ui: &mut Ui, pressed: bool) {
    if let Some(trigger) = ui.find_tile(MCM_TRIGGER) {
        ui.set_trait(trigger, fnv_ui::input::CLICKED, fnv_ui::value::Value::Num(f64::from(u8::from(pressed))));
        ui.update_values();
    }
}

/// Actionable diagnostic for when MCM's window fails to open after clicking its trigger:
/// includes the tile visibility/column state plus MCM's quest running flag, `MCMInstalled`
/// global, quest script `iInstallCheck`/`iMenu` variables, and script-disabled state so a
/// single log line distinguishes a stopped quest from a failed install check or disabled script.
fn mcm_not_open_diagnostic(game: &fnv_game::Game<'_>) -> String {
    let read_ui = |p: &str| game.ui_tree.get_float(p).map_or_else(|| "none".to_string(), |v| v.to_string());
    let opt_f64 = |v: Option<f64>| v.map_or_else(|| "none".to_string(), |n| n.to_string());
    let opt_bool = |v: Option<bool>| v.map_or_else(|| "none".to_string(), |b| b.to_string());

    let mcm_quest = game.data.by_edid("MCM");
    let quest_running = mcm_quest.map(|q| game.quest_state(q).running);
    let mcm_installed = game.data.by_edid("MCMInstalled").and_then(|id| game.world.global(id).ok()).map(f64::from);
    let mcm_script = mcm_quest.and_then(|q| game.data.quests.get(&q)?.script);
    let script_disabled = mcm_script.map(|s| game.other.jip10.disabled_scripts.contains(&s));
    let quest_var = |name: &str| {
        let q = mcm_quest?;
        let s = mcm_script?;
        let idx = game.data.script(s)?.var_index(name)?;
        Some(game.var(fnv_game::game::InstKey::Quest { quest: q }, idx).num())
    };

    format!(
        "tiles: MCM's window did not open: MCM visible {}, its trigger visible {}, {COLUMN} childcount {}, MCM quest running {}, MCMInstalled {}, iInstallCheck {}, iMenu {}, script disabled {}",
        read_ui(&format!("{MCM}/visible")),
        read_ui(&format!("{MCM_TRIGGER}/visible")),
        read_ui(&format!("{COLUMN}/childcount")),
        opt_bool(quest_running),
        opt_f64(mcm_installed),
        opt_f64(quest_var("iInstallCheck")),
        opt_f64(quest_var("iMenu")),
        opt_bool(script_disabled),
    )
}

/// One frame of the start menu's scripts under the Mods page: the column made ready
/// ([`prepare_column`]), MCM's trigger clicked at [`CLICK_AT`] if its window is not open,
/// then only the `MenuMode 1013` blocks run (`Game::page_tick`; no GameMode block, no game
/// time) and the open menu is left alone, so a box a block shows stays open [design: the
/// original runs them under its start menu, as MCM's mods expect, menu-xml.md §10]. The caller puts
/// the played world in the game first (`crate::script::with_world`).
pub fn tick(game: &mut fnv_game::Game<'_>, page: &mut ModsPage) {
    if page.frames == 0 {
        *page = ModsPage::default();
        // JIP's menu-open handlers for the start menu, as the original's pause menu opens
        // (`Game::page_menu_event`); MCM Extender adds its menus to MCM's list there.
        let ran = game.page_menu_event(menus::START, true);
        let listed = game.data.by_edid(MCM_MODS).map(|l| fnv_game::functions::list_members(game, l).len());
        info!("tiles: the start menu's opening sent to {ran} JIP handlers; MCM's list of mods (MCMMods) holds {listed:?}");
    }
    let files = game.ui_files.as_deref().map(|f| f as &dyn fnv_ui::Source);
    if prepare_column(&mut game.ui_tree, files) {
        info!("tiles: {COLUMN}: the original's column traits written for MCM");
    }
    let listed = game.data.by_edid(MCM_MODS).map_or(0, |l| fnv_game::functions::list_members(game, l).len());
    let open = |ui: &Ui| ui.get_float(&format!("{MCM}/_Menu")) == Some(1.0);
    let has_trigger = game.ui_tree.find_tile(MCM_TRIGGER).is_some();
    let is_open = open(&game.ui_tree);
    // The click is held until MCM's window is open, at most [`CLICK_FOR`] frames: MCM skips
    // a click in the frame after it reset itself (its `_UnClick`) [observed: MCM's script
    // source; the original opened with `_clicked` left at 1, menu-xml.md §10.1]. Keep
    // asserting the native input while holding so UI reads can reevaluate the expression
    // with the current mask before MCM consumes it [design: mcm.md, First visit to Mods].
    if click_now(page, has_trigger, is_open, listed) {
        set_trigger_click(&mut game.ui_tree, true);
        page.clicking = true;
        page.clicked_at = Some(page.frames);
        if listed > 0 {
            info!("tiles: MCM's trigger clicked: its window opens with the Mods page ({listed} mods in MCM's list, page frame {})", page.frames);
        } else {
            info!("tiles: MCM's trigger clicked with no mod in MCM's list after {WAIT_FOR} frames: its window opens with the Mods page");
        }
    } else if page.clicking && (is_open || page.clicked_at.is_some_and(|at| page.frames >= at + CLICK_FOR)) {
        if !is_open {
            bevy::prelude::warn!("{}", mcm_not_open_diagnostic(game));
        }
        set_trigger_click(&mut game.ui_tree, false);
        page.clicking = false;
    } else if page.clicking {
        set_trigger_click(&mut game.ui_tree, true);
    }
    game.page_tick(menus::START);
    // Let go as soon as the window is open: a click held into the next frame is a second
    // click on the trigger, which closes MCM again (its script: `iMenu` 1 and the trigger
    // closes; the close resets its mod list's quest) [observed: MCM's script source].
    if page.clicking && open(&game.ui_tree) {
        set_trigger_click(&mut game.ui_tree, false);
        page.clicking = false;
    }
    if open(&game.ui_tree) {
        if !page.mcm_open {
            info!("tiles: MCM's window is open on the Mods page (visible {:?})", game.ui_tree.get_float(&format!("{MCM}/visible")));
        }
        page.mcm_open = true;
    } else if page.mcm_open && !page.closed {
        page.closed = true;
        info!("tiles: MCM's window closed: the Mods page closes");
    }
    page.text_input = text_input_active(&game.ui_tree);
    page.frames += 1;
}

#[cfg(test)]
mod first_open_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_ui::MemSource;

    #[test]
    fn the_click_waits_for_a_mod_in_mcms_list() {
        let at = |frames| ModsPage { frames, ..Default::default() };
        assert!(!click_now(&at(CLICK_AT - 1), true, false, 1), "before the first frames are done");
        assert!(click_now(&at(CLICK_AT), true, false, 1), "a mod registered: clicked at once");
        assert!(!click_now(&at(CLICK_AT + 30), true, false, 0), "an empty list (after a load): waits");
        assert!(click_now(&at(CLICK_AT + 31), true, false, 1), "clicked once the mod registers");
        assert!(click_now(&at(CLICK_AT + WAIT_FOR), true, false, 0), "a list no mod fills: clicked after the wait");
        assert!(!click_now(&at(CLICK_AT), false, false, 1), "no trigger");
        assert!(!click_now(&at(CLICK_AT), true, true, 1), "the window already open");
        let clicked = ModsPage { frames: CLICK_AT + 5, clicked_at: Some(CLICK_AT), ..Default::default() };
        assert!(!click_now(&clicked, true, false, 1), "one click a page");
    }

    #[test]
    fn the_entry_needs_the_switch_and_a_mods_tiles() {
        let on = super::super::vanilla::TileMenus { start: true, ..Default::default() };
        let off = super::super::vanilla::TileMenus::default();
        let path = r"menus\options\start_menu.xml";
        let vanilla = r#"<menu name="StartMenu"> <rect name="Panel"/> </menu>"#;
        let mut kept = None;
        let mut ui = Ui::new();
        assert!(!available(on, &ui, None, &mut kept), "no start menu");
        // The vanilla file from the archive: no mod's tiles.
        let src = MemSource::default().with(path, vanilla);
        ui.load_menu(&src, path).unwrap();
        assert!(!available(on, &ui, Some(&src), &mut kept));
        // A mod's tile injected into it.
        assert!(ui.inject_text(&src, "StartMenu", r#"<rect name="MCM"/>"#));
        assert!(available(on, &ui, Some(&src), &mut kept));
        assert!(!available(off, &ui, Some(&src), &mut kept), "the switch off");
    }

    #[test]
    fn a_loose_reskin_of_the_start_menu_is_no_mods_page() {
        let on = super::super::vanilla::TileMenus { start: true, ..Default::default() };
        let path = r"menus\options\start_menu.xml";
        let vanilla = r#"<menu name="StartMenu"> <rect name="Panel"/> </menu>"#;
        // A UI overhaul's loose copy: the same tiles, other looks.
        let reskin = MemSource::default().with_loose_over(path, r#"<menu name="StartMenu"> <rect name="Panel"> <width>300</width> </rect> </menu>"#, vanilla);
        let mut ui = Ui::new();
        ui.load_menu(&reskin, path).unwrap();
        assert!(ui.has_mod_added_tiles(ui.menu(START_MENU).unwrap()), "the loose file's tiles count as loose");
        assert!(!available(on, &ui, Some(&reskin), &mut None));
        // A loose copy that adds a tile of its own.
        let added = MemSource::default().with_loose_over(path, r#"<menu name="StartMenu"> <rect name="Panel"/> <rect name="ModPage"/> </menu>"#, vanilla);
        let mut ui = Ui::new();
        ui.load_menu(&added, path).unwrap();
        assert!(available(on, &ui, Some(&added), &mut None));
    }

    #[test]
    fn close_unloads_start_menu_before_close_event_and_resets_page() {
        let mut state = crate::script::ScriptState::over_no_plugins();
        let game = &mut state.rt.as_mut().unwrap().game;
        let src = MemSource::default()
            .with(r"menus\main\hud_main_menu.xml", r#"<menu name="HUDMainMenu"><class>&HUDMainMenu;</class><_CloseVis>0</_CloseVis></menu>"#)
            .with(r"menus\options\start_menu.xml", r#"<menu name="StartMenu"><class>&StartMenu;</class><visible>1</visible><_MCMExt+Init>1</_MCMExt+Init></menu>"#);
        game.ui_tree.load_menu(&src, r"menus\main\hud_main_menu.xml").unwrap();
        game.ui_tree.load_menu(&src, r"menus\options\start_menu.xml").unwrap();
        game.ui_tree.update();
        assert!(game.ui_tree.menu(START_MENU).is_some());

        game.run_query(
            "Begin Function { }\nSetOnMenuCloseEventHandler (begin function {int i}\nSetUIFloat \"HUDMainMenu/_CloseVis\" (GetUIFloatAlt \"StartMenu\\visible\")\nend) 1 1013\nEnd\n",
            Default::default(),
        )
        .unwrap();

        let mut page = ModsPage { frames: 5, mcm_open: true, closed: false, clicking: true, clicked_at: Some(3), text_input: true };
        close(game, &mut page);

        assert!(game.ui_tree.menu(START_MENU).is_none(), "StartMenu must be unloaded on close");
        assert_eq!(page, ModsPage::default(), "ModsPage must reset to default");
        assert_eq!(
            game.ui_tree.get_float("HUDMainMenu/_CloseVis"),
            Some(-999.0),
            "OnMenuClose 1013 handler must observe StartMenu already unloaded"
        );
    }

    #[test]
    fn text_input_tracks_mcm_extender_search_focus() {
        let mut state = crate::script::ScriptState::over_no_plugins();
        let game = &mut state.rt.as_mut().unwrap().game;
        let src = MemSource::default().with(
            r"menus\options\start_menu.xml",
            r#"<menu name="StartMenu"><class>&StartMenu;</class><_MCMExt+Search>0</_MCMExt+Search><_HelpMenu+Search>0</_HelpMenu+Search></menu>"#,
        );
        game.ui_tree.load_menu(&src, r"menus\options\start_menu.xml").unwrap();
        game.ui_tree.update();

        let mut page = ModsPage::default();
        tick(game, &mut page);
        assert!(!page.text_input, "search inactive when trait is 0");

        let root = game.ui_tree.menu(START_MENU).unwrap();
        game.ui_tree.set_trait(root, "_MCMExt+Search", fnv_ui::value::Value::Num(1.0));
        game.ui_tree.update();
        tick(game, &mut page);
        assert!(page.text_input, "search active when StartMenu/_MCMExt+Search == 1");

        game.ui_tree.set_trait(root, "_MCMExt+Search", fnv_ui::value::Value::Num(2.0));
        game.ui_tree.update();
        tick(game, &mut page);
        assert!(!page.text_input, "search inactive again after Enter sets trait to 2");

        game.ui_tree.set_trait(root, "_HelpMenu+Search", fnv_ui::value::Value::Num(1.0));
        game.ui_tree.update();
        assert!(text_input_active(&game.ui_tree), "search active when StartMenu/_HelpMenu+Search == 1");

        // Home/End/Delete scancodes used by MCMExtender\MenuSearchInput.gek must resolve.
        assert_eq!(crate::bindings::dik_key(199), Some(bevy::prelude::KeyCode::Home));
        assert_eq!(crate::bindings::dik_key(207), Some(bevy::prelude::KeyCode::End));
        assert_eq!(crate::bindings::dik_key(211), Some(bevy::prelude::KeyCode::Delete));
    }

    #[test]
    fn pause_help_hotrect_exists_and_dispatches_on_menu_click() {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        let sub = |sig: &[u8; 4], data: Vec<u8>| Subrecord { sig: *sig, data, extended: false };
        let z = |s: &str| [s.as_bytes(), &[0]].concat();
        let rec = |sig: &[u8; 4], fid: u32, subs: &[Subrecord]| {
            let p = write_subrecords(subs);
            [&sig[..], &(p.len() as u32).to_le_bytes(), &0u32.to_le_bytes(), &fid.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &p].concat()
        };
        let hedr = [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
        let tp = write_subrecords(&[sub(b"HEDR", hedr)]);
        let tes4 = [&b"TES4"[..], &(tp.len() as u32).to_le_bytes(), &1u32.to_le_bytes(), &0u32.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &tp].concat();
        let gmst = rec(b"GMST", 0x900, &[sub(b"EDID", z("sHelp")), sub(b"DATA", z("Help"))]);
        let grup = [&b"GRUP"[..], &((24 + gmst.len()) as u32).to_le_bytes(), &b"GMST"[..], &0i32.to_le_bytes(), &[0; 8], &gmst].concat();
        let plugin = fnv_esm::Plugin::parse(&[tes4, grup].concat(), "HelpGmst.esm".into()).unwrap();

        let mut state = crate::script::ScriptState::over_plugins(&[plugin]);
        let game = &mut state.rt.as_mut().unwrap().game;
        let src = MemSource::default().with(
            r"menus\options\start_menu.xml",
            r#"<menu name="StartMenu">
                <class>&StartMenu;</class>
                <_HelpClicks>0</_HelpClicks>
                <_HelpMenuId>0</_HelpMenuId>
                <_HelpTileId>0</_HelpTileId>
                <_HelpMenu+Visible>0</_HelpMenu+Visible>
                <rect name="NOGLOW_BRANCH">
                    <rect name="main_container">
                        <template name="lb_item_template">
                            <hotrect name="lb_item_hotrect">
                                <id>42</id>
                                <target>1</target>
                                <string></string>
                            </hotrect>
                        </template>
                    </rect>
                </rect>
            </menu>"#,
        );
        game.ui_tree.load_menu(&src, r"menus\options\start_menu.xml").unwrap();
        game.ui_tree.update();

        prepare_pause(game, true);
        assert!(!pause_overlay_active(&game.ui_tree), "overlay inactive on initial Pause");
        assert_eq!(pause_overlay_z(Some(&game.ui_tree), false), PAUSE_OVERLAY_Z);
        let tile = game
            .ui_tree
            .find_tile("StartMenu/NOGLOW_BRANCH/main_container/lb_item_hotrect")
            .expect("Help hotrect created under main_container");
        assert_eq!(
            game.ui_tree.get_string("StartMenu/NOGLOW_BRANCH/main_container/lb_item_hotrect/string").as_deref(),
            Some("Help"),
        );
        assert!(
            !available(
                super::super::vanilla::TileMenus { start: true, ..Default::default() },
                &game.ui_tree,
                Some(&src),
                &mut None,
            ),
            "code-owned Help hotrect must not trigger ModsEntry on vanilla StartMenu"
        );
        assert_eq!(fnv_game::ui_input::tile_id(&game.ui_tree, tile), 42.0);

        game.run_query(
            r#"Begin Function { }
SetOnMenuClickEventHandler (begin function {int iMenuID, int iTileID, string_var sTileName}
    if eval sTileName == "lb_item_hotrect" && GetUIString (GetActiveUIComponentFullName + "/string") == GetStringSetting "sHelp"
        SetUIFloat "StartMenu/_HelpClicks" ((GetUIFloat "StartMenu/_HelpClicks") + 1)
        SetUIFloat "StartMenu/_HelpMenuId" iMenuID
        SetUIFloat "StartMenu/_HelpTileId" iTileID
        SetUIFloatAlt "StartMenu/_HelpMenu+Visible" 1
    endif
end) 1 "StartMenu\NOGLOW_BRANCH\main_container\lb_item_hotrect"
End
"#,
            Default::default(),
        )
        .unwrap();

        let ran = click_pause_help(game);
        assert_eq!(ran, 1);
        assert_eq!(game.ui_tree.get_float("StartMenu/_HelpClicks"), Some(1.0));
        assert_eq!(game.ui_tree.get_float("StartMenu/_HelpMenuId"), Some(1013.0));
        assert_eq!(game.ui_tree.get_float("StartMenu/_HelpTileId"), Some(42.0));
        assert!(pause_overlay_active(&game.ui_tree), "Help overlay activates after click");
        assert_eq!(pause_overlay_z(Some(&game.ui_tree), false), MODS_Z, "active Help overlay elevates above Pause chrome");

        close_pause_overlay(game);
        assert!(!pause_overlay_active(&game.ui_tree), "close_pause_overlay cleanly dismisses Help overlay");
        assert_eq!(pause_overlay_z(Some(&game.ui_tree), false), PAUSE_OVERLAY_Z);
    }
}
