//! Scripts' edits of the plugins' forms (weapons, ammo, armor and so on): they last until
//! the game is closed and are in no save [documented: Category: Savebaked Functions;
//! docs/spec-notes/ext-save.md §1]. [`Game::take_session`] hands them over within a process.
//! A load during play starts a new process, which is given them here (#11202).
//!
//! The original loads a save in the game that is running: changed fields stay, and
//! GetGameRestarted does not come true again [documented: ext-save.md §1]. Here it does,
//! only because the load starts a process, so a mod's block under it runs again and one
//! that multiplies a weapon's damage would multiply the carried value at every load. The
//! original's result is the carried value itself. So a run in which it came true, the Script Runner's
//! restart files and the start menu's frames leave the carried fields as they were before
//! that run ([`Game::close_run`], [`Game::keep_carried_edits`]) [design, #11202]. Only a
//! script it was true for in a process before this one: one that has its first turn after
//! the load runs its block for the first time, as in the original. A limit: such a script
//! called from a run that holds the fields already loses what it sets.
//!
//! GetGameLoaded is true after a load in the original too, and in the new process in the
//! same run: what a mod sets under it for the loaded save stays ([`Game::note_game_loaded`]).

use crate::game::Game;
use fnv_script::vm::XVal;
use fnv_sim::session_edits::Removed;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The edits of the loaded plugins' forms: no form made while the game runs, no array (both
/// belong to the old game), and no combat style, whose edits end at a load
/// (docs/spec-notes/combat-style-session.md).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FormEdits {
    /// `Game::field_overrides`, by form and field.
    fields: BTreeMap<FormId, BTreeMap<String, XVal>>,
    /// Ammo effect lists (AddAmmoEffect, RemoveAmmoEffect).
    ammo_effects: BTreeMap<FormId, Vec<FormId>>,
    /// `OtherState::acbs_flags`, `OtherState::power_armor` and `Game::playable_overrides`,
    /// which go with fields of the same forms.
    acbs_flags: BTreeMap<FormId, u32>,
    power_armor: BTreeMap<FormId, bool>,
    playable: BTreeMap<FormId, bool>,
    /// What else scripts changed for the session (`crate::run_edits`); only between two
    /// processes ([`Game::edits_for_new_process`]), as `Session` holds it within one.
    #[serde(default)]
    run: crate::run_edits::RunEdits,
    /// The scripts GetGameRestarted was true for since the game was launched, beside the
    /// edits and not one of them; only between two processes, too.
    #[serde(default)]
    restarted: BTreeSet<String>,
}

impl FormEdits {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many edits there are.
    pub fn len(&self) -> usize {
        self.fields.values().map(BTreeMap::len).sum::<usize>()
            + self.ammo_effects.len()
            + self.acbs_flags.len()
            + self.power_armor.len()
            + self.playable.len()
            + self.run.len()
    }

    /// What field `key` was set to, by form.
    pub fn field<'a>(&'a self, key: &'a str) -> impl Iterator<Item = (FormId, &'a XVal)> {
        self.fields.iter().filter_map(move |(&form, fields)| Some((form, fields.get(key)?)))
    }

    /// Only the edits `of` has too, with the values here.
    fn only(mut self, of: &FormEdits) -> FormEdits {
        self.fields.retain(|form, fields| {
            let Some(kept) = of.fields.get(form) else { return false };
            fields.retain(|key, _| kept.contains_key(key));
            true
        });
        self.ammo_effects.retain(|id, _| of.ammo_effects.contains_key(id));
        self.acbs_flags.retain(|id, _| of.acbs_flags.contains_key(id));
        self.power_armor.retain(|id, _| of.power_armor.contains_key(id));
        self.playable.retain(|id, _| of.playable.contains_key(id));
        self.run = self.run.only(&of.run);
        self
    }
}

impl Game<'_> {
    /// The edits as they stand now.
    pub fn form_edits(&self) -> FormEdits {
        let known = |id: &FormId| self.data.sigs.contains_key(id);
        let mut out = FormEdits::default();
        for ((form, key), val) in self.field_overrides.iter() {
            let kept = self.data.sigs.get(form).is_some_and(|sig| sig != b"CSTY")
                && !matches!(val, XVal::Array(_))
                && !matches!(val, XVal::Ref(id) if (*id >> 24) == 0xFF);
            if kept {
                out.fields.entry(*form).or_default().insert(key.clone(), val.clone());
            }
        }
        out.ammo_effects = self.other.jip7.ammo_effects.iter()
            .filter(|(id, _)| self.data.sig(**id) == Some(*b"AMMO"))
            .map(|(&id, list)| (id, list.iter().copied().filter(|&e| self.data.sig(e) == Some(*b"AMEF")).collect()))
            .collect();
        out.acbs_flags = self.other.acbs_flags.iter().filter(|(id, _)| known(id)).map(|(&id, &v)| (id, v)).collect();
        out.power_armor = self.other.power_armor.iter().filter(|(id, _)| known(id)).map(|(&id, &v)| (id, v)).collect();
        out.playable = self.playable_overrides.iter().filter(|(id, _)| known(id)).map(|(&id, &v)| (id, v)).collect();
        out
    }

    /// All a new process is given: [`Game::form_edits`] and the session's other edits, with
    /// `world` the played world (`crate::run_edits`), and the scripts that had their turn
    /// under GetGameRestarted, in this process or one before it.
    pub fn edits_for_new_process(&self, world: &fnv_sim::World<'_>) -> FormEdits {
        FormEdits { restarted: self.restarted_seen.union(&self.restarted_before).cloned().collect(), ..self.all_edits(world) }
    }

    fn all_edits(&self, world: &fnv_sim::World<'_>) -> FormEdits {
        FormEdits { run: self.run_edits(world), ..self.form_edits() }
    }

    /// Those of them the process before this one left, as they stand now.
    fn carried_now(&self) -> FormEdits {
        self.all_edits(&self.world).only(&self.carried_edits)
    }

    /// Make `edits` again, over what this game has, in the game they were read in.
    pub fn put_form_edits(&mut self, edits: FormEdits) {
        self.put_edits(edits, Removed::StaysOut);
    }

    fn put_edits(&mut self, edits: FormEdits, removed: Removed) {
        self.other.acbs_flags.extend(edits.acbs_flags);
        self.actor_flags_gen += 1;
        self.other.power_armor.extend(edits.power_armor);
        for (form, fields) in edits.fields {
            for (key, val) in fields {
                self.put_field_edit(form, key, val);
            }
        }
        for (id, list) in edits.ammo_effects {
            self.set_ammo_effects(id, list);
        }
        for (form, playable) in edits.playable {
            self.note_ammo_change(form);
            self.playable_overrides.insert(form, playable);
            self.world.mutate_item_override(form, |ov| ov.non_playable = Some(!playable));
        }
        if edits.run.len() > 0 {
            self.put_run_edits(edits.run, removed);
        }
    }

    fn put_field_edit(&mut self, form: FormId, key: String, val: XVal) {
        match (key.as_str(), &val) {
            ("ACBS/flags", XVal::Num(x)) if x.is_finite() => {
                self.other.acbs_flags.insert(form, *x as u32);
                self.field_overrides.insert((form, key), val);
            }
            ("BMDT/general_flags", XVal::Num(x)) if x.is_finite() && self.is_armo(form) => {
                self.set_armo_general_flags(form, (x.max(0.0) as u32 & 0xFF) as u8);
            }
            ("BMDT/biped_flags", XVal::Num(x)) if x.is_finite() && self.is_armo(form) => {
                self.set_armo_slots(form, x.max(0.0) as u32);
            }
            _ => {
                if key == "DNAM/flags1" && self.data.sig(form) == Some(*b"WEAP") {
                    if let XVal::Num(x) = val {
                        if x.is_finite() {
                            let non_playable = (x as u64 & (1 << 7)) != 0;
                            self.world.mutate_item_override(form, |ov| ov.non_playable = Some(non_playable));
                        }
                    }
                }
                if let Some((sub, path)) = key.split_once('/') {
                    self.sync_item_field_override(form, sub, path, &val);
                }
                self.field_overrides.insert((form, key), val);
            }
        }
    }

    /// Take over the edits of the process before this one (module notes).
    pub fn carry_form_edits(&mut self, mut edits: FormEdits) {
        edits.fields.retain(|form, _| self.data.sigs.contains_key(form));
        self.restarted_before = std::mem::take(&mut edits.restarted);
        self.put_edits(edits.clone(), Removed::ComesBack);
        self.carried_edits = edits;
    }

    /// GetGameRestarted (`restarted`) or GetGameLoaded came true in the run that is open.
    ///
    /// - GetGameRestarted: what the carried fields hold now stays, whatever the run sets
    ///   from here on ([`Game::put_back_carried`]). Not for a script it was never true for
    ///   since the launch (`again` is false): what that one sets is not in them yet.
    /// - GetGameLoaded: that ends here, so a block under it, or under `GetGameRestarted ||
    ///   GetGameLoaded`, sets its fields for good.
    /// - Both in one statement, in either order: a classic `if` asks both, and the original
    ///   runs the block after a load for GetGameLoaded alone. So nothing is held.
    pub(crate) fn note_game_loaded(&mut self, restarted: bool, again: bool) {
        if !restarted {
            self.put_back_carried();
            self.loaded_at = Some(self.run_steps);
        } else if again && self.loaded_at != Some(self.run_steps) && !self.carried_edits.is_empty() && self.carried_before.is_none() {
            self.carried_before = Some(self.carried_now());
        }
    }

    /// That run is over, or GetGameLoaded came true in it.
    pub(crate) fn put_back_carried(&mut self) {
        self.loaded_at = None;
        if let Some(before) = self.carried_before.take() {
            if self.all_edits(&self.world).only(&before) != before {
                self.put_form_edits(before);
            }
        }
    }

    /// Run `f`, the setup a start of the game does, with the carried fields left as they
    /// are (module notes).
    pub(crate) fn keep_carried_edits<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let before = (!self.carried_edits.is_empty()).then(|| self.carried_now());
        let out = f(self);
        if let Some(before) = before {
            self.carried_before = Some(before);
            self.put_back_carried();
        }
        out
    }
}
