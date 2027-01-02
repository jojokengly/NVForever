//! A single bounded contribution per gameplay owner. The persistent slot
//! definitions belong to the guest. A contribution is valid only while the
//! exact inventory unit that supplied it remains equipped.
use super::{Attachment, OwnerScope, Scene, State};
use fnv_sim::{inventory::Inventory, FormId};

/// Record of a previously untagged equipped weapon copy that just received a fresh
/// `equipment_id` via `equipment.identity`, so player hotkeys bound to that untagged
/// copy can adopt the tag (#8867).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdentifiedEquipment {
    pub item: u32,
    pub mods: u8,
    pub condition: f32,
    pub equipment_id: [u8; 16],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loadout {
    pub weapon: u32,
    pub instance: [u8; 16],
    pub mods: u8,
    pub damage: f32,
    pub recoil: f32,
    pub spread: f32,
    pub optic: Option<Attachment>,
    pub open_sight: bool,
    pub grip: Option<Attachment>,
    pub sight_fov: f32,
}

impl Loadout {
    pub fn validate(&self) -> Result<(), String> {
        if self.open_sight && self.optic.is_none() {
            return Err("open sights require an optic alignment point".into());
        }
        if self.weapon == 0 || self.mods > 7 || self.instance == [0; 16] {
            return Err("invalid weapon identity or native modification mask".into());
        }
        if !(1.0..=120.0).contains(&self.sight_fov)
            || [self.damage, self.recoil, self.spread]
                .into_iter()
                .any(|x| !(0.0..=10.0).contains(&x))
        {
            return Err(
                "equipment requires finite 0..10 multipliers and 1..120 degree sight FOV".into(),
            );
        }
        for p in [self.optic, self.grip].into_iter().flatten() {
            p.validate()?;
            if p.radius > 100. || p.pos.iter().any(|v| v.abs() > 1000.) {
                return Err("equipment mount exceeds weapon bounds".into());
            }
        }
        Ok(())
    }
    pub fn matches(&self, inv: &Inventory) -> bool {
        let item = FormId(self.weapon);
        inv.equipment_id(item) == Some(self.instance) && inv.equipped_mods(item) == self.mods
    }
}

impl State {
    pub(super) fn set_equipment(&mut self, owner: &OwnerScope, value: Option<Loadout>) {
        if self.equipment.get(owner) == value.as_ref() {
            return;
        }
        match value {
            Some(v) if v.validate().is_ok() => {
                // Each accepted write already checked the current unit. A switch
                // invalidates contributions from a previous copy, even before tick.
                self.equipment.retain(|_, old| {
                    (old.weapon, old.instance, old.mods) == (v.weapon, v.instance, v.mods)
                });
                self.equipment.insert(owner.clone(), v);
            }
            Some(_) => return,
            None => {
                self.equipment.remove(owner);
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Scene {
    /// The most recent owner in stable scope order supplies each occupied
    /// mount. Independent scalar layers compose multiplicatively [design].
    pub fn loadout(&self, weapon: u32, mods: u8) -> Option<Loadout> {
        let s = self.lock();
        let mut it = s
            .equipment
            .values()
            .filter(|v| v.weapon == weapon && v.mods == mods);
        let mut active = *it.next()?;
        for v in it {
            if v.instance != active.instance {
                continue;
            }
            active.damage = (v.damage * active.damage).min(10.);
            active.recoil = (v.recoil * active.recoil).min(10.);
            active.spread = (v.spread * active.spread).min(10.);
            if v.optic.is_some() {
                active.optic = v.optic;
                active.open_sight = v.open_sight;
                active.sight_fov = v.sight_fov;
            }
            active.grip = v.grip.or(active.grip);
        }
        Some(active)
    }

    pub fn clear_equipment(&self) {
        let mut s = self.lock();
        s.identified.clear();
        if !s.equipment.is_empty() {
            s.equipment.clear();
            s.revision = s.revision.wrapping_add(1);
        }
    }

    pub fn record_identified_equipment(&self, identified: IdentifiedEquipment) {
        self.lock().identified.push(identified);
    }

    pub fn drain_identified_equipment(&self) -> Vec<IdentifiedEquipment> {
        let mut s = self.lock();
        if s.identified.is_empty() {
            return Vec::new();
        }
        std::mem::take(&mut s.identified)
    }

    pub fn refresh_equipment<'a>(&self, inventory: impl FnOnce() -> Option<&'a Inventory>) {
        let mut s = self.lock();
        let n = s.equipment.len();
        if n == 0 {
            return;
        }
        let inv = inventory();
        s.equipment.retain(|_, v| inv.is_some_and(|i| v.matches(i)));
        if s.equipment.len() != n {
            s.revision = s.revision.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        modifiers::{InstanceGeneration, SessionEpoch, TierKind},
        phase5::Command,
    };
    fn owner(id: &str) -> OwnerScope {
        OwnerScope::new(
            SessionEpoch::FIRST,
            id,
            InstanceGeneration(1),
            TierKind::Gameplay,
        )
    }
    fn base() -> Loadout {
        Loadout {
            weapon: 12,
            mods: 0,
            instance: [1; 16],
            damage: 2.,
            recoil: 0.5,
            spread: 1.,
            optic: None,
            open_sight: false,
            grip: None,
            sight_fov: 24.,
        }
    }
    #[test]
    fn weapon_owner_retirement_and_copy_change_clear_exactly_their_contributions() {
        let scene = Scene::default();
        let a = owner("a");
        let b = owner("b");
        scene.apply(&a, &Command::Equip(Some(base())));
        let rev = scene.revision();
        scene.apply(&a, &Command::Equip(Some(base())));
        assert_eq!(rev, scene.revision());
        scene.apply(&b, &Command::Equip(Some(base())));
        assert_eq!(scene.loadout(12, 0).unwrap().damage, 4.);
        assert!(scene.loadout(12, 1).is_none());
        assert!(scene.loadout(13, 0).is_none());
        scene.retire(&a);
        assert_eq!(scene.loadout(12, 0), Some(base()));
        let mut inv = Inventory::new();
        inv.add(FormId(12), 2);
        inv.set_equipped(FormId(12));
        inv.identify_equipped(FormId(12), [1; 16]);
        scene.refresh_equipment(|| Some(&inv));
        assert_eq!(scene.loadout(12, 0), Some(base()));
        inv.take_equipped(FormId(12));
        inv.set_equipped(FormId(12));
        inv.identify_equipped(FormId(12), [2; 16]);
        scene.refresh_equipment(|| Some(&inv));
        assert!(scene.loadout(12, 0).is_none());
    }
    #[test]
    fn new_copy_replaces_earlier_owner_before_next_tick() {
        let s = Scene::default();
        s.apply(&owner("a"), &Command::Equip(Some(base())));
        let next = Loadout {
            instance: [4; 16],
            damage: 0.75,
            ..base()
        };
        s.apply(&owner("b"), &Command::Equip(Some(next)));
        assert_eq!(s.loadout(12, 0), Some(next));
        s.clear_equipment();
        assert!(s.loadout(12, 0).is_none());
    }
    #[test]
    fn rejects_bad_scalars_and_invalid_axes_before_commit() {
        let s = Scene::default();
        let o = owner("a");
        for damage in [f32::INFINITY, f32::NAN, -1., 11.] {
            assert!(s
                .preflight(
                    &o,
                    std::iter::empty(),
                    &Command::Equip(Some(Loadout { damage, ..base() }))
                )
                .is_err());
        }
        assert!(Loadout {
            grip: Some(Attachment {
                pos: [0.; 3],
                forward: [1., 0., 0.],
                up: [1., 0., 0.],
                radius: 1.
            }),
            ..base()
        }
        .validate()
        .is_err());
    }
}
