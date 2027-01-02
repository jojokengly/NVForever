//! Scripts' edits of the plugins' forms, game settings and lists go with a load into the
//! process that loads the save, or to the main menu's (`fnv_game::form_edits`,
//! docs/spec-notes/ext-save.md §5; #11202, #11228).
//! The old run writes them to a file beside the handoff's and names it on the new run's
//! command line ([`ARG`]); the new run reads the file at its start and deletes it, so nothing
//! stays once the game is closed and no save holds them.
//!
//! In co-op no edits cross between a guest's own game and the host's world [design]: a guest
//! hands none over when it leaves or loads a save, and a run that starts as a guest drops
//! those it was given (nvforever's `main`).

use crate::script_draw::{EditedModels, MODEL_FIELD};
use fnv_game::form_edits::FormEdits;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const ARG: &str = "--session-edits";

/// The edits of one run, with the load order their FormIDs count by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEdits {
    plugins: Vec<String>,
    edits: FormEdits,
}

impl SessionEdits {
    /// `game`'s edits, with `world` the played world; none when no script changed anything.
    pub fn of(game: &fnv_game::Game<'_>, world: &fnv_sim::World<'_>) -> Option<SessionEdits> {
        let edits = game.edits_for_new_process(world);
        (!edits.is_empty()).then(|| SessionEdits { plugins: game.data.load_order.clone(), edits })
    }

    /// Make the edits in `game`, if it has the same plugins.
    pub fn put(self, game: &mut fnv_game::Game<'_>) {
        if self.plugins != game.data.load_order {
            bevy::log::warn!("scripts: the plugins changed since the last run: its {} edits of forms are not taken over", self.edits.len());
            return;
        }
        bevy::log::info!("scripts: {} edits of forms taken over from the run before the load", self.edits.len());
        game.carry_form_edits(self.edits);
    }

    /// The model paths among them, for a run with the plugins `names`: what draws and collides
    /// needs them before the scripts' data is in and [`SessionEdits::put`] runs, as the place
    /// the save is in may be drawn before that.
    pub fn models<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> EditedModels {
        if !names.into_iter().eq(self.plugins.iter().map(String::as_str)) {
            return EditedModels::default();
        }
        EditedModels::carried(self.edits.field(MODEL_FIELD))
    }

    /// Write them to `file`; the argument that names it to the new run.
    pub fn write(&self, file: &Path) -> Result<String, String> {
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        std::fs::write(file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(format!("{ARG}={}", file.display()))
    }

    /// Read `file` and delete it.
    pub fn read(file: &Path) -> Result<SessionEdits, String> {
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()));
        let _ = std::fs::remove_file(file);
        serde_json::from_slice(&bytes?).map_err(|e| format!("{}: {e}", file.display()))
    }
}

/// The edits' file beside the handoff's `ready` file.
pub fn file(ready: &Path) -> PathBuf {
    let mut name = ready.as_os_str().to_owned();
    name.push(".edits");
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::ScriptState;

    #[test]
    fn a_guest_in_a_hosts_world_hands_no_edits_over() {
        let mut s = ScriptState::over_no_plugins();
        let (forms, refs) = (fnv_sim::FormStore::default(), fnv_sim::RefTable::default());
        let world = fnv_sim::World::new(&forms, &refs, Default::default());
        s.rt = None;
        s.session_edits = Some(SessionEdits { plugins: Vec::new(), edits: FormEdits::default() });
        assert!(s.edits_to_carry(&world, false).is_some());
        assert!(s.edits_to_carry(&world, true).is_none());
    }

    /// The models a run before the load set are known before the scripts run, and are what
    /// the game has once it took the edits over.
    #[test]
    fn carried_models_are_known_before_the_scripts_are_ready() {
        use crate::script_draw::tests::{play_over, record, sub, top};
        let play = play_over(&[top(b"STAT", &record(b"STAT", 0, 0x100, &[sub(b"EDID", b"TestLamp\0".to_vec()), sub(b"MODL", b"plain.nif\0".to_vec())]))]);
        let names = || play.lo.plugins.iter().map(|p| p.name.as_str());
        let mut old = ScriptState::over_plugins(play.lo.plugins);
        let game = &mut old.rt.as_mut().unwrap().game;
        game.run_query("Begin Function {}\nSetModelPath \"lit.nif\" TestLamp\nEnd", Default::default()).unwrap();
        let (forms, refs) = (fnv_sim::FormStore::default(), fnv_sim::RefTable::default());
        let world = fnv_sim::World::new(&forms, &refs, Default::default());
        let edits = SessionEdits::of(game, &world).expect("the model is an edit");

        let mut models = edits.models(names());
        assert_eq!(models.get(0x100), Some("lit.nif"));
        assert!(edits.models(names().chain(["Another.esp"])).is_empty(), "the FormIDs count by other plugins");

        let mut new = ScriptState::over_plugins(play.lo.plugins);
        let game = &mut new.rt.as_mut().unwrap().game;
        edits.put(game);
        assert!(models.stale(game) && models.sync(game).is_none(), "nothing is drawn again");
        assert!(!models.stale(game));
    }
}
