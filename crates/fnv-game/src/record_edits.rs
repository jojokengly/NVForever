//! The part of `crate::run_edits` for records the game keeps a changed copy of: perks,
//! magic items' effects and packages (#11228, docs/spec-notes/ext-save.md §5). Only what
//! functions in use by mods change: a perk's level, flags and entry values, an effect's
//! values and base effect, a package's flags and target. Entries added to or taken from a
//! perk or an effect list are not handed over, nor what else a package or perk entry can
//! have changed.
//!
//! Each record goes over whole, as a list does there: what the new process has of it, by a
//! mod's block under GetGameRestarted say, gives way.

use crate::data::{PerkDef, PerkEffect};
use crate::game::Game;
use crate::package::Target;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A perk's DATA and, by entry, its value (EPFD, as `EntryPointDef` has it read and raw).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Perk {
    is_trait: bool,
    min_level: u8,
    ranks: u8,
    playable: bool,
    hidden: bool,
    values: BTreeMap<usize, (Option<f32>, Vec<u8>)>,
}

impl Perk {
    /// `None` when a value is no number, which the file cannot hold.
    fn of(def: &PerkDef) -> Option<Perk> {
        let mut values = BTreeMap::new();
        for (i, e) in def.entries.iter().enumerate() {
            if let PerkEffect::EntryPoint(p) = &e.effect {
                if p.value.is_some_and(|v| !v.is_finite()) {
                    return None;
                }
                values.insert(i, (p.value, p.raw.clone()));
            }
        }
        Some(Perk { is_trait: def.is_trait, min_level: def.min_level, ranks: def.ranks, playable: def.playable, hidden: def.hidden, values })
    }

    /// `record` with these values.
    fn on(self, record: &PerkDef) -> PerkDef {
        let mut def = PerkDef { is_trait: self.is_trait, min_level: self.min_level, ranks: self.ranks, playable: self.playable, hidden: self.hidden, ..record.clone() };
        for (i, (value, raw)) in self.values {
            if let Some(PerkEffect::EntryPoint(p)) = def.entries.get_mut(i).map(|e| &mut e.effect) {
                (p.value, p.raw) = (value, raw);
            }
        }
        def
    }
}

/// A magic item's changed values by entry and trait (SetNthEffectTraitNumeric), and its
/// changed base effects by entry (SetNthEffectBase); an entry is the record's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Effects {
    values: BTreeMap<usize, BTreeMap<usize, f64>>,
    bases: BTreeMap<usize, FormId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Package {
    flags: u32,
    target: Option<Target>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct RecordEdits {
    perks: BTreeMap<FormId, Perk>,
    effects: BTreeMap<FormId, Effects>,
    packages: BTreeMap<FormId, Package>,
}

impl RecordEdits {
    pub(crate) fn len(&self) -> usize {
        self.perks.len() + self.effects.len() + self.packages.len()
    }

    /// Only the records `of` has an edit of too, as they are here.
    pub(crate) fn only(mut self, of: &RecordEdits) -> RecordEdits {
        self.perks.retain(|id, _| of.perks.contains_key(id));
        self.effects.retain(|id, _| of.effects.contains_key(id));
        self.packages.retain(|id, _| of.packages.contains_key(id));
        self
    }
}

impl Game<'_> {
    pub(crate) fn record_edits(&self) -> RecordEdits {
        let mut out = RecordEdits::default();
        for (&id, def) in self.lu3.perk_edits.iter().filter(|(&id, _)| self.lasts(id)) {
            let Some(record) = self.data.perk(id) else { continue };
            // Entries added, removed or given another effect: what stands at a place is
            // not what the record has there, so the whole perk is left out.
            if let Some(p) = Perk::of(def).filter(|p| p.clone().on(record) == *def) {
                out.perks.insert(id, p);
            }
        }
        for (&(id, entry, which), &v) in self.effect_overrides.iter().filter(|(k, v)| self.lasts(k.0) && v.is_finite()) {
            out.effects.entry(id).or_default().values.entry(entry).or_default().insert(which, v);
        }
        for (&(id, entry), &base) in self.gaps.effect_bases.iter().filter(|(k, &base)| self.lasts(k.0) && self.lasts(base)) {
            out.effects.entry(id).or_default().bases.insert(entry, base);
        }
        for (&id, def) in &self.package_overrides {
            let target_lasts = match def.target.map(|t| t.kind) {
                Some(crate::package::TargetKind::Reference(Some(r)) | crate::package::TargetKind::ObjectId(Some(r))) => self.lasts(r),
                _ => true,
            };
            if self.lasts(id) && self.data.package_defs.contains_key(&id) && target_lasts {
                out.packages.insert(id, Package { flags: def.flags, target: def.target });
            }
        }
        out
    }

    pub(crate) fn put_record_edits(&mut self, edits: RecordEdits) {
        for (id, p) in edits.perks {
            if let Some(record) = self.data.perk(id) {
                self.lu3.perk_edits.insert(id, p.on(record));
            }
        }
        if !edits.effects.is_empty() {
            self.effect_overrides.retain(|(id, ..), _| !edits.effects.contains_key(id));
            self.gaps.effect_bases.retain(|(id, _), _| !edits.effects.contains_key(id));
            for (id, e) in edits.effects {
                for (entry, values) in e.values {
                    self.effect_overrides.extend(values.into_iter().map(|(which, v)| ((id, entry, which), v)));
                }
                self.gaps.effect_bases.extend(e.bases.into_iter().map(|(entry, base)| ((id, entry), base)));
            }
        }
        for (id, p) in edits.packages {
            self.change_package(id, |d| (d.flags, d.target) = (p.flags, p.target));
        }
    }
}
