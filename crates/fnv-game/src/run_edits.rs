//! What scripts changed for the session besides the plugins' forms' fields
//! (`crate::form_edits`, whose notes say why it is handed over and what a script run under
//! GetGameRestarted does to it): game settings, leveled lists, form lists, base containers,
//! encounter zones, keywords and a few values of placed references (#11228,
//! docs/spec-notes/ext-save.md §5).
//!
//! A list is handed over whole. A mod that adds its entry under GetGameRestarted adds it
//! again in the new process, and the list is put back as it was before that script run: one
//! entry, however many loads [design].
//!
//! An edited form list, leveled item list or actor list also holds the additions that are
//! in the save (AddFormToFormList, AddItemToLeveledList, AddNPCToLeveledList). Those
//! belong to the save, so the list goes with the additions the old game's save had, and the
//! new game exchanges them for those of the save it loaded ([`follow_save`]). One a script
//! took out is back after a load of a save that holds it [observed: ext-save.md §5].

use crate::ext_state::nvse_anh::ZoneChange;
use crate::ext_state::nvse_leveled::LevList;
use crate::game::Game;
use fnv_sim::forms::LeveledEntry;
use fnv_sim::session_edits::{follow_save, Removed};
use fnv_sim::world::WorldSession;
use fnv_sim::{FormId, World};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// An edited list, and the save's additions in the game it was edited in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Edited<L, A> {
    list: L,
    saved: Vec<A>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunEdits {
    /// Game settings, leveled item lists, base containers, container respawn flags, zones.
    world: WorldSession,
    /// The save's additions to the leveled item lists in `world`.
    leveled_saved: BTreeMap<FormId, Vec<LeveledEntry>>,
    /// `OtherState::lev_flags` of those lists.
    leveled_flags: BTreeMap<FormId, u8>,
    actor_lists: BTreeMap<FormId, Edited<LevList, (u16, FormId)>>,
    form_lists: BTreeMap<FormId, Edited<Vec<FormId>, FormId>>,
    zone_changes: BTreeMap<FormId, ZoneChange>,
    keywords: BTreeMap<FormId, BTreeSet<String>>,
    owner_ranks: BTreeMap<FormId, i32>,
    ref_radius: BTreeMap<FormId, f32>,
    radiation: BTreeMap<FormId, f32>,
    password_notes: BTreeMap<FormId, Option<FormId>>,
    /// Perks, magic items' effects, packages.
    #[serde(default)]
    records: crate::record_edits::RecordEdits,
}

impl RunEdits {
    pub(crate) fn len(&self) -> usize {
        self.world.len()
            + self.actor_lists.len()
            + self.form_lists.len()
            + self.zone_changes.len()
            + self.keywords.len()
            + self.owner_ranks.len()
            + self.ref_radius.len()
            + self.radiation.len()
            + self.password_notes.len()
            + self.records.len()
    }

    /// Only what `of` has an edit of too, as it is here.
    pub(crate) fn only(mut self, of: &RunEdits) -> RunEdits {
        self.world = self.world.only(&of.world);
        self.leveled_saved.retain(|id, _| of.leveled_saved.contains_key(id));
        self.leveled_flags.retain(|id, _| of.leveled_saved.contains_key(id));
        self.actor_lists.retain(|id, _| of.actor_lists.contains_key(id));
        self.form_lists.retain(|id, _| of.form_lists.contains_key(id));
        self.zone_changes.retain(|id, _| of.zone_changes.contains_key(id));
        self.keywords.retain(|id, _| of.keywords.contains_key(id));
        self.owner_ranks.retain(|id, _| of.owner_ranks.contains_key(id));
        self.ref_radius.retain(|id, _| of.ref_radius.contains_key(id));
        self.radiation.retain(|id, _| of.radiation.contains_key(id));
        self.password_notes.retain(|id, _| of.password_notes.contains_key(id));
        self.records = self.records.only(&of.records);
        self
    }
}

impl Game<'_> {
    /// Whether `id` names the same form in another process with the same plugins: neither a
    /// form nor a reference made while the game runs.
    pub(crate) fn lasts(&self, id: FormId) -> bool {
        id.0 < 0xFE00_0000 && !crate::ext_state::nvse_data::is_clone_alias(id) && !self.clones.contains_key(&id)
    }

    /// The edits as they stand now, in this game and `world` (the engine holds the played
    /// world apart from the game between script turns). A list that holds a form made while
    /// the game runs is left out: that form is gone in the new process, where the mod makes
    /// both again.
    pub(crate) fn run_edits(&self, world: &World<'_>) -> RunEdits {
        let lasts = |id: FormId| self.lasts(id);
        let placed = |map: &std::collections::HashMap<FormId, f32>| -> BTreeMap<FormId, f32> {
            map.iter().filter(|(id, x)| lasts(**id) && x.is_finite()).map(|(&id, &x)| (id, x)).collect()
        };
        let session = world.session_copy().for_another_process(lasts);
        let leveled_saved: BTreeMap<_, _> = session.leveled_edits().map(|id| (id, world.leveled_added(id).to_vec())).collect();
        RunEdits {
            leveled_flags: self.other.lev_flags.iter().filter(|(id, _)| leveled_saved.contains_key(id)).map(|(&id, &f)| (id, f)).collect(),
            leveled_saved,
            world: session,
            actor_lists: self.other.lev_actors.iter()
                .filter(|(&id, l)| lasts(id) && l.global.is_none_or(lasts) && l.entries.iter().all(|e| lasts(e.1) && e.3.is_none_or(f32::is_finite)))
                .map(|(&id, l)| (id, Edited { list: l.clone(), saved: self.forms.actor_list_additions.get(&id).cloned().unwrap_or_default() }))
                .collect(),
            form_lists: self.list_edits.iter()
                .filter(|(&id, l)| lasts(id) && l.iter().all(|&f| lasts(f)))
                .map(|(&id, l)| (id, Edited { list: l.clone(), saved: self.form_lists.get(&id).cloned().unwrap_or_default() }))
                .collect(),
            zone_changes: self.other.zone_changes.iter().filter(|(&id, z)| lasts(id) && z.owner.is_none_or(lasts)).map(|(&id, &z)| (id, z)).collect(),
            keywords: self.jip2.keywords.iter().filter(|(&id, _)| lasts(id)).map(|(&id, k)| (id, k.iter().cloned().collect())).collect(),
            owner_ranks: self.other.owner_ranks.iter().filter(|(&id, _)| lasts(id)).map(|(&id, &r)| (id, r)).collect(),
            ref_radius: placed(&self.other.lutana.ref_radius),
            radiation: placed(&self.showoff.radiation),
            password_notes: self.terminals.password_notes.iter().filter(|(&id, n)| lasts(id) && n.is_none_or(lasts)).map(|(&id, &n)| (id, n)).collect(),
            records: self.record_edits(),
        }
    }

    /// Make `edits` again, over what this game and its world have; `removed`: whether a save
    /// was loaded since they were read.
    pub(crate) fn put_run_edits(&mut self, mut edits: RunEdits, removed: Removed) {
        for (&id, saved) in &edits.leveled_saved {
            edits.world.leveled_follow_save(id, saved, self.world.leveled_added(id), removed);
        }
        // Back to a list with no flags of its own, if it was one.
        self.other.lev_flags.retain(|id, _| !edits.leveled_saved.contains_key(id));
        self.other.lev_flags.extend(edits.leveled_flags);
        self.world.add_session(edits.world);
        if !edits.actor_lists.is_empty() {
            for (id, Edited { mut list, saved }) in edits.actor_lists {
                let entry = |list: &[(u16, FormId)]| -> Vec<_> { list.iter().map(|&(level, actor)| (level, actor, 1, None)).collect() };
                let now = self.forms.actor_list_additions.get(&id).map(Vec::as_slice).unwrap_or_default();
                follow_save(&mut list.entries, &entry(&saved), &entry(now), removed, |l, e| l.push(e));
                self.other.lev_actors.insert(id, list);
            }
            self.actor_sources_stale = true;
            if self.runs_open() == 0 {
                self.settle_actor_sources();
            }
        }
        if !edits.form_lists.is_empty() {
            for (id, Edited { mut list, saved }) in edits.form_lists {
                let now = self.form_lists.get(&id).map(Vec::as_slice).unwrap_or_default();
                // AddFormToFormList puts a form at the top, and only if the list has it not.
                follow_save(&mut list, &saved, now, removed, |l, f| if !l.contains(&f) { l.insert(0, f) });
                self.list_edits.insert(id, list);
            }
        }
        self.other.zone_changes.extend(edits.zone_changes);
        self.jip2.keywords.extend(edits.keywords.into_iter().map(|(id, k)| (id, k.into_iter().collect())));
        self.other.owner_ranks.extend(edits.owner_ranks);
        self.other.lutana.ref_radius.extend(edits.ref_radius);
        self.showoff.radiation.extend(edits.radiation);
        self.terminals.password_notes.extend(edits.password_notes);
        self.put_record_edits(edits.records);
    }
}
