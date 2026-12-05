//! What radical! (2.2, Nexus mod 99854: skateboarding with tricks, grabs and grinds;
//! #5922) needs from outside its plugin to start.
//!
//! radical!'s skating is script code: `Radical.esp` holds 82 compiled scripts (no source
//! text, no quest) whose root, `RadicalInit`, finds the others with `GetFormFromMod
//! "Radical.esp"`, registers `RadicalLoop` as a JIP main-loop callback and a render
//! handler. Two things the scripts need come from outside the plugin; NVForever supplies
//! them itself, from the plugin alone (the mod's DLL is never read, nor looked for:
//! docs/design/extender-compat.md):
//!
//! - `GetPluginVersion "Radical"`: `RadicalInit` returns at once while it is under 20
//!   [observed: the condition compiled in `RadicalInit`, 2026-12-04]. It is reported at
//!   [`VERSION`], the number the original gives with radical! 2.2 installed [observed:
//!   `GetPluginVersion "Radical"` and `nvse.log`'s plugin line, 2026-12-05, observer
//!   check 5922-radical-opcodes-and-start].
//! - The call of `RadicalInit` itself: no script of the plugin calls it [observed: none of
//!   the 82 names its FormID]. It is called after a new game starts and after each load
//!   [hypothesis: `RadicalInit` registers its loop with SetGameMainLoopCallback flag 8,
//!   "removed on load", so whatever starts it must do so again after every load; observer
//!   check 5922-radical-opcodes-and-start].
//!
//! Both only while `Radical.esp` is in the load order.

use crate::game::{Game, RunCtx};
use fnv_script::vm::XVal;

/// The registered name `RadicalInit` asks GetPluginVersion for [observed].
pub const PLUGIN: &str = "Radical";
/// The mod's plugin file [observed: the mod's files].
pub const ESP: &str = "Radical.esp";
/// The script that starts the mod [observed: the plugin's editor IDs].
pub const INIT: &str = "RadicalInit";
/// `GetPluginVersion "Radical"` in the original with radical! 2.2 [observed, 2026-12-05].
pub const VERSION: f64 = 33.0;

impl Game<'_> {
    /// Whether radical!'s plugin is in the load order.
    pub fn radical_loaded(&self) -> bool {
        self.data.load_order.iter().any(|p| p.eq_ignore_ascii_case(ESP))
    }

    /// Calls `RadicalInit`; `None` when the plugin or the script is not there, else
    /// whether it ran (the script error when not).
    pub fn start_radical(&mut self) -> Option<Result<(), String>> {
        if !self.radical_loaded() {
            return None;
        }
        let init = self.data.by_edid(INIT)?;
        Some(self.run_function(&XVal::Ref(init.0), None, Vec::new(), None, RunCtx::default()).map(|_| ()))
    }
}

/// `GetPluginVersion` / `IsPluginInstalled` for [`PLUGIN`]: [`VERSION`] while
/// radical!'s plugin is loaded.
pub(crate) fn plugin_version(g: &mut Game, name: &str) -> Option<f64> {
    (name.eq_ignore_ascii_case(PLUGIN) && g.radical_loaded()).then_some(VERSION)
}
