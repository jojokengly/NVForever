//! Whose line it is, when the actor the player talks to says it for somebody else
//! (docs/spec-notes/dialogue.md §4.1). Old World Blues holds the whole talk with the
//! Think Tank through Dr. Klein: a line's condition lets him say it while its fixed
//! speaker (INFO ANAM) is the member whose voice is heard. The original keeps his name
//! and the view on him. The tweak Show Who Is Speaking (`Tweaks::show_line_speaker`, off
//! by default) shows the member instead.
//!
//! Only what is shown and heard follows [`Game::shown_speaker`]: the name, the view, where
//! the voice and its mouth are, the response's own idle. The conversation stays with its
//! actor for everything that decides: conditions, scripts, Say Once, who may end it.

use crate::data::InfoDef;
use crate::game::Game;
use fnv_sim::FormId;

/// The speaker a line names in place of `base`, who may say it: its fixed speaker is
/// another, and a `GetIsID <base> == 1` of its own lets `base` say it in the other's
/// stead. A line any member of a group may say (GetIsVoiceType, GetInFaction …) or one
/// let through by its quest's conditions alone is not one [design: only the shape the
/// Think Tank's lines have].
pub fn said_for(line: &InfoDef, base: FormId) -> Option<FormId> {
    let fixed = line.speaker.filter(|s| *s != base)?;
    let ids = || line.conditions.iter().filter_map(crate::holotapes::is_id);
    (ids().any(|i| i == base) && !ids().any(|i| i == fixed)).then_some(fixed)
}

impl Game<'_> {
    /// The reference whose line `info` is when `actor` says it for somebody else
    /// ([`said_for`]): the one reference of the fixed speaker that is in the actor's cell,
    /// enabled and alive. `None`: it is the actor's own line, or there is no such reference
    /// (the end slides' narrator speaks for people who are elsewhere), or more than one, or
    /// it goes by the same name as the actor (soldiers who share their lines) [design].
    pub fn line_speaker(&self, actor: FormId, info: FormId) -> Option<FormId> {
        let fixed = said_for(self.dialogue_view().info(&info)?, crate::functions::base_of(self, actor)?)?;
        let cell = self.cell_of(actor)?;
        let mut here = self.world.placed.by_cell.get(&cell).cloned().unwrap_or_default();
        self.world.changed_in_cell(cell, &mut here);
        here.sort_unstable();
        here.dedup();
        let mut found = here.into_iter().filter(|&r| {
            (r == fixed || crate::functions::base_of(self, r) == Some(fixed)) && r != actor && self.cell_of(r) == Some(cell) && self.present(r) && !self.is_dead(r)
        });
        let one = found.next().filter(|_| found.next().is_none())?;
        (self.goes_by(one) != self.goes_by(actor)).then_some(one)
    }

    /// The name an actor goes by, for telling two apart: a script's, else the record's that
    /// supplies its base data.
    fn goes_by(&self, r: FormId) -> Option<&str> {
        let base = self.base_data_source(r).map(|(id, _)| id).or_else(|| crate::functions::base_of(self, r))?;
        self.ref_name(r).or_else(|| self.script_name(base)).or_else(|| self.data.full_names.get(&base).map(String::as_str))
    }

    /// A line of the player's conversation starts: whose it is.
    pub(crate) fn note_line_speaker(&mut self, actor: FormId, info: FormId) {
        self.line_speaker = self.line_speaker(actor, info);
    }

    /// Who the player's conversation shows speaking: with the tweak on, the one whose line
    /// is being said, and until the next line whose line was said last, so that the choices
    /// answer whoever asked [design]; otherwise the conversation's actor. One who has died
    /// or gone since gives way to the actor. Through a talking activator nobody is there to
    /// show: the actor, as always. `None` without a conversation.
    pub fn shown_speaker(&self) -> Option<FormId> {
        let c = self.dialogue.as_ref()?;
        let other = self.line_speaker.filter(|&r| self.tweaks.show_line_speaker && c.through.is_none() && c.lines > 0 && self.present(r) && !self.is_dead(r));
        Some(other.unwrap_or(c.actor))
    }
}
