//! Repairs a load makes to a save that an earlier NVForever left in a state the original
//! game cannot reach, where the game's own scripts would then leave the player stuck.
//! Each is [design]: a fix for our own earlier fault, made once, said in the log, and
//! doing nothing to a save the original's rules could have made.
//!
//! - **The Lucky 38's outer door** (#6059). Victor's entrance lines and his scripts open
//!   the outer door `Lucky38EntranceDoorActor` with `SetOpenState 1` and set
//!   `VDialogueLucky38Entrance.L38EntranceOpen` to 1 in the same lines, so a player who
//!   has been inside has both [observed: every script of FalloutNV.esm that names the
//!   door or the variable, `fnvtool script decompile`; nothing closes the door or clears
//!   the variable]. Before v0.7.0 the door did not block (#1541), so a player could walk
//!   in past Victor and leave neither set. Once House is neutralized, Victor's own
//!   script and the casino's exit door disable him without opening the door (SCPT
//!   0x001629AA, `VLucky38ExitDoorScript` 0x0016450B), and nothing else opens it: such a
//!   save could never go back in. A save that says the player has been inside
//!   (`VStoryEventVisitsLucky38` ≥ 1) without the door's variable set gets the door
//!   opened and the variable set, as Victor's lines do.
//! - **The Mod Configuration Menu's quest** (#3916). Earlier builds' external `ResetQuest`
//!   left a stopped Start-Game-Enabled quest stopped, and older builds stopped
//!   Start-Game-Enabled quests on external `ResetQuest` (e.g. `MCMExtender\OnPauseMenuClose.gek`'s
//!   `ResetQuest MCM`), leaving `MCM` stopped in the save so its `MenuMode 1013` block
//!   never ran and the Mods page opened blank. On load, when `MCM` is a Start-Game-Enabled
//!   quest alongside `MCMMods` and is recorded as not running, restart it with
//!   `Game::start_quest`.

use crate::game::{Game, InstKey};
use fnv_script::vm::Value;
use fnv_sim::FormId;

/// Run every repair on a game just restored from a save, logging a line for each made;
/// the references they changed, to be drawn again.
pub fn after_restore(g: &mut Game) -> Vec<FormId> {
    let mut changed = Vec::new();
    if let Some((door, line)) = lucky38_entrance(g) {
        tracing::info!("save repair: {line}");
        changed.push(door);
    }
    if let Some(line) = stopped_mcm_quest(g) {
        tracing::info!("save repair: {line}");
    }
    changed
}

/// The Mod Configuration Menu's quest, see the module notes. `None` when MCM is not in
/// the load order (`MCM` start-game-enabled quest and `MCMMods` list both present) or is
/// already running.
fn stopped_mcm_quest(g: &mut Game) -> Option<String> {
    let data = g.data;
    let quest = data.by_edid("MCM")?;
    data.by_edid("MCMMods")?;
    if !data.quests.get(&quest).is_some_and(crate::quest::QuestDef::start_enabled) {
        return None;
    }
    if !g.quests.get(&quest).is_some_and(|s| !s.running) {
        return None;
    }
    if !g.start_quest(quest) {
        return None;
    }
    Some(format!(
        "restarted stopped Start-Game-Enabled MCM quest {quest}: an earlier build could leave MCM stopped in a save, leaving the Mods page blank (#3916)"
    ))
}

/// The Lucky 38's outer door, see the module notes. `None` when the load order has no
/// such door, variable or global, or the save needs nothing.
fn lucky38_entrance(g: &mut Game) -> Option<(FormId, String)> {
    let data = g.data;
    let visited = data.by_edid("VStoryEventVisitsLucky38")?;
    let quest = data.by_edid("VDialogueLucky38Entrance")?;
    let door = data.by_edid("Lucky38EntranceDoorActor")?;
    if g.world.global(visited).ok()? < 1.0 {
        return None;
    }
    let script = data.quests.get(&quest)?.script;
    let index = data.script(script?)?.var_index("L38EntranceOpen")?;
    let key = InstKey::Quest { quest };
    if g.var(key, index).num() == 1.0 {
        return None;
    }
    g.set_ref_open(door, true).ok()?;
    g.store(key, script, index, Value::Num(1.0), "save repair", false);
    Some((door, format!(
        "the Lucky 38's outer door {door} opened and VDialogueLucky38Entrance.L38EntranceOpen set: the player has been inside, but an earlier build let them in past Victor without opening it, and with House neutralized nothing else would (#6059)"
    )))
}
