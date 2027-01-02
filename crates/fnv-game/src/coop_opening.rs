//! What Doc Mitchell gives, for a co-op guest whose own opening he never finished (#10680)
//! [design].
//!
//! A new game's opening takes the Pip-Boy and its glove off the player (VCG01 stage 0) and
//! Doc Mitchell gives them back in his first line, the jumpsuit in the next ones and the
//! rest in his last ([`crate::split_premade::start_kit`], where the records are cited). A
//! guest that joined between the two plays a host's world where his scene is long over, so
//! nothing gave it back [observed: player report R-CV2Z3QCH, the host's log]. A guest whose
//! new game never began its opening (#9353) keeps the Pip-Boy its record carries and had
//! nothing else. So a guest gets here what Doc Mitchell has not given it, once.
//!
//! - **Who** ([`owed`], from its own game as it was kept on joining): one whose VCG01 is
//!   neither over nor at its last objective done, and whose opening has begun (a stage of
//!   it is done), or that stands in the cell a new game starts in. Its level and XP say
//!   nothing: its own save keeps what it earned in co-op, and its own place. A character
//!   of another start (Tale of Two Wastelands', a mod's) that is somewhere else gets
//!   nothing; one whose own game stands in Doc Mitchell's house looks the same as a new
//!   game there and gets the things.
//! - **When** ([`host_opening_on`]): once the host's story is known, and not while the
//!   host is itself in the opening in Doc Mitchell's house: his lines there hand the same
//!   things to every player (`crate::coop_rewards`), so waiting keeps them from coming twice.
//! - **What**: each of the Pip-Boy, the glove and the jumpsuit it does not carry, put on
//!   where nothing is worn in its place; and all that comes with his last line, for its own
//!   tagged skills, unless something of that line reached it as the host's hand-out or it
//!   claimed a stage of the quest with the host. A character with no tagged skill gets
//!   what his script gives one without: the 9mm pistol with 30 rounds.
//! - **The opening's hold on it ends**: the controls its own opening quests had disabled
//!   (the Pip-Boy among them) and the character-creation flag, whose end is in lines this
//!   guest never hears.
//! - **Its own save** has none of it: everything is recorded with the host's story
//!   ([`crate::coop_story`]) and taken back there, as Doc Mitchell gives it in its own
//!   game. A save loaded to join again is owed it again; a connection lost and found in the
//!   same run is not ([`crate::coop_story::CoopStory::opening_kit`]).

use crate::coop::HostStory;
use crate::coop_story::{player_groups, HandOut, HandOutKind};
use crate::game::GameSnapshot;
use crate::split_premade::{opening_done, roll_kit, start_kit, COURIER_NOTE, OPENING_QUEST};
use crate::{Game, GameData};
use fnv_sim::{FormId, RefTable};

/// The quest before [`OPENING_QUEST`], which starts it
/// [observed: FalloutNV.esm, VCG00 stage 100 sets VCG01 stage 0].
const INTRO_QUEST: &str = "VCG00";
/// The objective Doc Mitchell's last line sets done [observed: FalloutNV.esm, that line's
/// result script; `start_kit`].
const LAST_OBJECTIVE: i32 = 50;

/// The cell a new game starts in ([`crate::runner::NEW_GAME_START`]).
fn start_cell(placed: &RefTable) -> Option<FormId> {
    placed.get(placed.by_edid(crate::runner::NEW_GAME_START)?)?.cell
}

/// Whether Doc Mitchell still owes the character of `own`, a guest's own game as it was
/// when it joined, what he gives (module notes, "Who").
pub fn owed(data: &GameData, placed: &RefTable, own: &GameSnapshot) -> bool {
    let Some(end) = opening_done(data) else { return false };
    let q = own.quests.get(&end.quest);
    let past = q.is_some_and(|q| {
        q.completed || q.failed || end.stages.last().is_some_and(|s| q.stage() >= *s) || q.objectives.get(&LAST_OBJECTIVE).is_some_and(|o| o.completed)
    });
    // Not whether it runs: it is start-game-enabled, so it does from the first frame of every
    // game, one of another start too [observed: FalloutNV.esm QUST VCG01, its quest flags].
    let begun = q.is_some_and(|q| !q.stages_done.is_empty());
    let cell = own.sim.refs.get(&FormId::PLAYER_REF).and_then(|a| a.cell);
    let at_the_start = cell.is_some() && cell == start_cell(placed);
    !past && (begun || at_the_start)
}

/// Whether the host, in the interior `host_in`, is still in Doc Mitchell's opening (module
/// notes, "When"), up to its leaving the house: his last line's things may be on their way to
/// the guests after the host's story says it was said. Outside his house it is past them, however its quests stand: a
/// mod that skips the opening may leave them running.
pub fn host_opening_on(data: &GameData, placed: &RefTable, story: &HostStory, host_in: Option<FormId>) -> bool {
    let quest = |edid: &str| data.by_edid(edid).and_then(|q| story.quests.get(&q));
    let done = quest(OPENING_QUEST).is_some_and(|q| q.ended);
    let running = [INTRO_QUEST, OPENING_QUEST].iter().any(|e| quest(e).is_some_and(|q| q.running));
    running && !done && host_in.is_some() && host_in == start_cell(placed)
}

impl Game<'_> {
    /// Give this guest what Doc Mitchell owes it, once (module notes): `own` its own game
    /// as kept on joining, `host_in` the interior the host is in. Called when the host's
    /// story is known. `None`: not yet, the host is in the opening itself. Otherwise the
    /// items given now, none when nothing is owed or it was given before.
    pub fn give_opening_kit(&mut self, own: &GameSnapshot, host_in: Option<FormId>) -> Option<Vec<(FormId, i32)>> {
        if self.coop_story.opening_kit || !self.coop_guest {
            return Some(Vec::new());
        }
        if !owed(self.data, self.world.placed, own) {
            self.coop_story.opening_kit = true;
            return Some(Vec::new());
        }
        if host_opening_on(self.data, self.world.placed, &self.coop_host_story, host_in) {
            return None;
        }
        self.coop_story.opening_kit = true;
        for q in [INTRO_QUEST, OPENING_QUEST].iter().filter_map(|e| self.data.by_edid(e)) {
            self.player.release_quest_holds(&mut self.story_locked, q);
        }
        self.player.in_chargen = false;

        let me = FormId::PLAYER_REF;
        let quest = self.data.by_edid(OPENING_QUEST);
        let tags: Vec<u16> = self.player.tag_skills.iter().copied().collect();
        let (worn, last): (Vec<_>, Vec<_>) = start_kit(&tags).into_iter().partition(|l| l.equip);
        // What came with his first lines is given piece by piece; something else of the
        // quest's is his last line's.
        let first: Vec<FormId> = worn.iter().filter_map(|l| self.data.by_edid(l.edid)).collect();
        let had_last = quest.is_some_and(|q| {
            crate::coop_uniques::claimed_any(&self.player.claims, q) || self.coop_story.hand_outs.iter().any(|h| h.quest == Some(q) && !first.contains(&h.item))
        });
        let mut lines: Vec<_> = worn.into_iter().filter(|l| self.data.by_edid(l.edid).is_some_and(|i| self.world.item_count(me, i).unwrap_or(0) <= 0)).collect();
        if !had_last {
            lines.extend(last);
        }
        let before = player_groups(self);
        let data = self.data;
        // Two characters roll their own; one rolls the same for the same save.
        let seed = self.player.character_id ^ own.time.to_bits();
        let mut given = Vec::new();
        for (item, n, extra) in roll_kit(&lines, |e| data.by_edid(e), self.world.forms, seed) {
            let put_on = extra.equipped;
            if let Err(e) = self.world.add_item_extra(me, item, n, fnv_sim::inventory::Extra { equipped: false, ..extra }) {
                tracing::warn!("co-op: {} of Doc Mitchell's could not be given: {e}", data.name(item));
                continue;
            }
            if put_on && self.place_is_free(item) {
                let _ = self.world.equip(me, item);
            }
            match given.iter_mut().find(|(i, _)| *i == item) {
                Some((_, c)) => *c += n,
                None => given.push((item, n)),
            }
        }
        let after = player_groups(self);
        self.coop_story.record_items(&before, &after);
        if let Some(note) = data.by_edid(COURIER_NOTE).filter(|_| !had_last) {
            if self.file_note(note) {
                self.coop_story.record_hand_out(HandOut { item: note, count: 1, kind: HandOutKind::Note, quest, stage: None });
                given.push((note, 1));
            }
        }
        // Its own Doc Mitchell gives these: no message that its save leaves them out.
        self.coop_story.told.extend(given.iter().map(|g| g.0));
        Some(given)
    }

    /// Whether what this guest heard of the host's story tells whether the host is in the
    /// opening: all of it once (`whole`), or its opening quest.
    pub fn opening_kit_may_be_settled(&self, whole: bool) -> bool {
        whole || self.data.by_edid(OPENING_QUEST).is_some_and(|q| self.coop_host_story.quests.contains_key(&q))
    }

    /// Whether the player wears nothing in the body slots of `item`.
    fn place_is_free(&self, item: FormId) -> bool {
        let slots = |i: FormId| self.world.effective_slots(i).unwrap_or(0);
        let worn = self.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()).map(|i| i.equipped()).unwrap_or_default();
        worn.into_iter().all(|w| slots(w) & slots(item) == 0)
    }
}

#[cfg(test)]
#[path = "coop_opening_tests.rs"]
mod tests;
