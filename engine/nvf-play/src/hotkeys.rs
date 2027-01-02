//! The player's hotkeys (docs/design/weapon-wheel.md §3, §4): eight slots on the keys
//! 1 to 8, the second of them Ammo Swap.
//!
//! - **What a slot holds**: one carried item the ITEMS page can equip or use (a weapon,
//!   apparel, an aid item, a book that teaches), with the mod flags and condition of the
//!   unit it came from, so a modded gun comes back as the modded one and of two copies
//!   the one hotkeyed comes back, not the other (#6173) [documented: menus\prefabs\
//!   hotkeys.xml, eight boxes; hypothesis: which kinds can be hotkeyed]. Slot 2 is Ammo
//!   Swap and holds nothing [documented: the same file puts `IM_AmmoSwap` in its place].
//!   An item is in one slot at most: putting it in another moves it [hypothesis].
//! - **Assigning**: on the Pip-Boy's ITEMS page, hold a hotkey's key and left-click an
//!   item (or press Enter on the selected one); the hotkey panel shows while the key is
//!   held (`crate::pipboy::hotkey_panel`) [design, the owner 2026-10-26: the game opens
//!   its panel with a Hotkey button (`IM_HotkeyButton`) instead].
//! - **Using a slot** ([`use_slot`]): as Enter on the ITEMS page, except that the weapon in
//!   hand stays in hand [design: no unequip by accident]: equip a weapon, put on or take
//!   off apparel, use one aid item. Of the units with the slot's mods the one whose
//!   condition is closest to the slot's is equipped (the hotkeyed one, worn a little
//!   since); with another copy of the same weapon in hand it is swapped for that one
//!   [design, #6173].
//! - **Item gone** ([`clear_gone`], #9283): once the player carries none of a slot's item
//!   (sold, dropped, used up, taken by a script) the slot is emptied, so the wheel, the
//!   HUD and the Pip-Boy's panel show it empty [hypothesis: the original clears it then;
//!   observer check `docs/handoff/observer-checks/9283-hotkey-gone-item.md`]. The slot
//!   remembers the item ([`GoneHotkeys`], saved too): when the player carries it again (a
//!   script that took the player's things gives them back) it is back in its slot, unless
//!   the player has put something else there or that item in another slot since [the
//!   owner 2026-12-21, base game behaviour as they know it; the observer check asks].
//!   Checked once a frame, after the frame's other systems ([`ClearGone`] in `Last`): a
//!   count that reaches 0 and comes back within one frame (a script's RemoveItem then
//!   AddItem, a stack moved to new extra data) keeps the slot [design].
//!   A weapon equipped from a slot (a key or the wheel) comes in holstered: one in hand
//!   is put away first, and the player draws the new one with Ready Item [design, the
//!   owner 2026-10-31, #1106; it may not match the original]. With a weapon drawn the
//!   equip waits until its holster clip has run, so the old weapon is the one seen and
//!   heard going away (`crate::weapon_wheel`'s `SwapWait`).
//! - **Scripts** ([`sync_scripts`]): SetHotkeyItem, SetHotkeyItemRef, SetHotkey,
//!   ClearHotkey, ClearAllHotkeys and RestoreHotkeys change these slots, and GetHotkeyItem,
//!   GetHotkeyItemRef, GetHotkeySlot and SaveHotkeys read them. The two are compared before
//!   a frame's scripts and after them. Slot 2 stays Ammo Swap whatever a script puts there
//!   [design].
//! - **Saved** under `hotkeys` in the engine's part of a save ([`SAVE_HOOK`]); the
//!   remembered slots of gone items under `hotkeys_gone` ([`GONE_SAVE_HOOK`]).
//!
//! Log lines: `hotkeys: slot <n> holds <name> (<form>)`, `hotkeys: slot <n>: <outcome>`.

use fnv_extender::traits::*;
use crate::bindings::Control;
use crate::save::SaveHook;
use bevy::prelude::*;
use fnv_game::ext_state::nvse_other::HotkeyRow;
use fnv_game::game::Game;
use fnv_sim::forms::{FormStore, ItemKind};
use fnv_sim::world::SimError;
use fnv_sim::{FormId, Pick, World};
use serde::{Deserialize, Serialize};

/// The number of slots.
pub const SLOTS: usize = 8;
/// The slot that is Ammo Swap (key 2) [documented: hotkeys.xml].
pub const AMMO_SWAP: usize = 1;
/// Each slot's control, slot 0 first (key 1).
pub const CONTROLS: [Control; SLOTS] = [Control::Hotkey1, Control::AmmoSwap, Control::Hotkey3, Control::Hotkey4, Control::Hotkey5, Control::Hotkey6, Control::Hotkey7, Control::Hotkey8];

/// What a slot holds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    /// The item's base form.
    pub item: u32,
    /// The mod flags of the unit it was assigned from (`Extra::mods`).
    #[serde(default)]
    pub mods: u8,
    /// The condition (0 to 1) of the unit it was assigned from, when it has one (weapons
    /// and armour): of several units with the slot's mods, the one closest to it is used
    /// (#6173). `None` in older saves: any of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<f32>,
    /// Code-mod equipment identity (`Extra::equipment_id`) of the unit this slot was assigned
    /// from. `None` in older saves or untagged copies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equipment_id: Option<[u8; 16]>,
}

impl Slot {
    /// A slot for `item` with no condition (any unit with `mods`).
    pub fn new(item: u32, mods: u8) -> Slot {
        Slot { item, mods, condition: None, equipment_id: None }
    }

    /// Whether `other` refers to the same hotkey unit (item, vanilla mods, and equipment identity).
    pub fn same_unit(self, other: Slot) -> bool {
        self.item == other.item && self.mods == other.mods && self.equipment_id == other.equipment_id
    }

    /// The text the assignment log line adds for the slot's condition.
    pub fn condition_note(&self) -> String {
        self.condition.map_or_else(String::new, |c| format!(", condition {:.0}%", c * 100.0))
    }
}

/// A newly assigned Code Mods `equipment_id` on a previously untagged unit of `item`
/// with native `mods` and `condition`, used to update untagged hotkey slots in batch
/// without order dependence (#8867).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IdentifiedUnit {
    pub item: FormId,
    pub mods: u8,
    pub condition: f32,
    pub equipment_id: [u8; 16],
}

/// The eight slots, slot 0 being key 1, and whether slot 2 (key 2) is a hotkey like the
/// others instead of Ammo Swap: the player's Hotkey 2 tweak (#6527, not in the original;
/// `crate::tweaks::TweakSettings::hotkey_two`, kept in step each frame). Off, an item
/// left in slot 2 stays but is not used.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct Hotkeys(pub [Option<Slot>; SLOTS], pub bool);

/// Why an item cannot go in a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Slot 2 is Ammo Swap.
    AmmoSwap,
    /// Not a weapon, apparel or aid item.
    NotUsable,
}

impl Hotkeys {
    /// Whether slot `index` is Ammo Swap now: slot 2, unless the Hotkey 2 tweak is on.
    pub fn is_ammo_swap(&self, index: usize) -> bool {
        index == AMMO_SWAP && !self.1
    }

    /// Empty slot `index` when it holds `slot` already (the Deselect Hotkeys tweak);
    /// whether it did.
    pub fn clear_if_holding(&mut self, index: usize, slot: Slot) -> bool {
        let holds = self.0.get(index).is_some_and(|s| s.is_some_and(|s| s.same_unit(slot)));
        if holds {
            self.0[index] = None;
        }
        holds
    }

    /// Put `slot` in slot `index`; returns the slot it moved from, if it was in another.
    pub fn assign(&mut self, index: usize, slot: Slot, kind: Option<ItemKind>) -> Result<Option<usize>, Refused> {
        if self.is_ammo_swap(index) {
            return Err(Refused::AmmoSwap);
        }
        if !kind.is_some_and(can_hold) {
            return Err(Refused::NotUsable);
        }
        let from = self.0.iter().position(|s| s.is_some_and(|s| s.same_unit(slot))).filter(|&i| i != index);
        if let Some(i) = from {
            self.0[i] = None;
        }
        self.0[index] = Some(slot);
        Ok(from)
    }

    /// Transfer a single newly assigned `equipment_id` to an untagged hotkey slot that
    /// pointed at that copy before it was tagged (#8867).
    ///
    /// Thin wrapper around [`Self::adopt_equipment_ids`]; returns whether a slot changed.
    pub fn adopt_equipment_id(
        &mut self,
        world: &mut World<'_>,
        item: FormId,
        mods: u8,
        condition: f32,
        equipment_id: [u8; 16],
    ) -> bool {
        self.adopt_equipment_ids(
            world,
            &[IdentifiedUnit { item, mods, condition, equipment_id }],
        )
    }

    /// Transfer a batch of newly assigned `equipment_id`s to untagged hotkey slots that
    /// pointed at those copies before they were tagged, so switching weapons and pressing
    /// the hotkey returns to the tagged copy instead of falling back to another copy (#8867).
    ///
    /// Evaluates every untagged slot against ALL competitors (`remaining untagged copies in
    /// inventory ∪ all pending transitions in the batch for the same item and mods`), so
    /// result assignment is independent of transition order in `identified`.
    ///
    /// Returns whether any slot was updated.
    pub fn adopt_equipment_ids(
        &mut self,
        world: &mut World<'_>,
        identified: &[IdentifiedUnit],
    ) -> bool {
        if identified.is_empty() {
            return false;
        }
        let mut pending: Vec<IdentifiedUnit> = Vec::with_capacity(identified.len());
        for &unit in identified {
            if !unit.condition.is_finite() {
                continue;
            }
            if self.0.iter().flatten().any(|s| s.item == unit.item.0 && s.equipment_id == Some(unit.equipment_id)) {
                continue;
            }
            if pending.iter().any(|p| p.item == unit.item && p.equipment_id == unit.equipment_id) {
                continue;
            }
            pending.push(unit);
        }
        if pending.is_empty() {
            return false;
        }
        let Ok(inv) = world.inventory_mut(PLAYER) else {
            return false;
        };
        let untagged_remaining: Vec<(FormId, u8, f32)> = inv
            .groups()
            .filter(|g| {
                !g.1.live
                    && g.1.equipment_id.is_none()
                    && pending.iter().any(|p| p.item == g.0 && p.mods == g.1.mods)
            })
            .map(|g| (g.0, g.1.mods, g.1.condition_or_whole()))
            .collect();

        // Candidate tuple: (priority, condition_distance, equipment_id, slot_index, item_id).
        // Canonical ordering by `equipment_id` keeps even exact-condition ties order-independent.
        let mut candidates: Vec<(u8, f32, [u8; 16], usize, u32)> = Vec::new();
        for (index, slot) in self.0.iter().enumerate() {
            let Some(s) = *slot else { continue };
            if s.equipment_id.is_some() {
                continue;
            }
            let matching_pending: Vec<&IdentifiedUnit> = pending
                .iter()
                .filter(|p| p.item.0 == s.item && p.mods == s.mods)
                .collect();
            if matching_pending.is_empty() {
                continue;
            }
            if let Some(want) = s.condition {
                let best_untagged = untagged_remaining
                    .iter()
                    .filter(|(item, mods, _)| item.0 == s.item && *mods == s.mods)
                    .map(|(_, _, c)| (*c - want).abs())
                    .min_by(f32::total_cmp);
                let best_pending = matching_pending
                    .iter()
                    .map(|p| (p.condition - want).abs())
                    .min_by(f32::total_cmp)
                    .unwrap();
                if best_untagged.is_some_and(|u| u.total_cmp(&best_pending) == std::cmp::Ordering::Less) {
                    continue;
                }
                for p in matching_pending {
                    let dist = (p.condition - want).abs();
                    if dist.total_cmp(&best_pending) == std::cmp::Ordering::Equal {
                        candidates.push((0u8, dist, p.equipment_id, index, s.item));
                    }
                }
            } else {
                for p in matching_pending {
                    candidates.push((1u8, 0.0f32, p.equipment_id, index, s.item));
                }
            }
        }
        candidates.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.cmp(&b.3))
        });

        let mut claimed_slots = [false; SLOTS];
        let mut claimed_ids: Vec<(u32, [u8; 16])> = Vec::new();
        let mut changed = false;
        for (_, _, equipment_id, index, item_id) in candidates {
            if claimed_slots[index] || claimed_ids.contains(&(item_id, equipment_id)) {
                continue;
            }
            if let Some(slot) = &mut self.0[index] {
                slot.equipment_id = Some(equipment_id);
                claimed_slots[index] = true;
                claimed_ids.push((item_id, equipment_id));
                changed = true;
            }
        }
        changed
    }
}

/// The kinds of item a slot can hold.
pub fn can_hold(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Weapon | ItemKind::Armor | ItemKind::Aid | ItemKind::Book)
}

/// The slot a control is, if it is a hotkey.
pub fn index_of(c: Control) -> Option<usize> {
    CONTROLS.iter().position(|&k| k == c)
}

/// Normalise a `SetItemHotkeyIconPath` override to a path relative to `textures\` (lower
/// case, backslashes, collapsed separators, no leading separator or redundant
/// `data\textures\` / `textures\` prefix), returning `None` when empty [design:
/// `crate::interface::Pictures` prepends `textures\` when opening a picture's own file].
pub fn normalize_icon_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm = fnv_vfs::normalize(trimmed);
    let rel = norm.strip_prefix("data\\textures\\").or_else(|| norm.strip_prefix("textures\\")).unwrap_or(&norm);
    let rel = rel.trim_start_matches('\\');
    (!rel.is_empty()).then(|| rel.to_string())
}

/// The normalised hotkey icon override for `item`: first any explicit
/// `SetItemHotkeyIconPath` override, else the item's resolved ySI icon when `yUI.ini`
/// enables `[General] bSortingIcons = 1` and `[Sorting and Icons] bReplaceHotkeyIcons = 1`
/// [documented: SetItemHotkeyIconPath, yUI v1.4d `Data\NVSE\Plugins\yUI.ini`; design:
/// `normalize_icon_path`, `docs/spec-notes/yui-ini.md`].
pub fn icon_override(item: FormId, script: Option<&crate::script::ScriptState>) -> Option<String> {
    let game = &script?.rt.as_ref()?.game;
    game.item_hotkey_icon_path(item)
        .and_then(normalize_icon_path)
        .or_else(|| game.ysi_hotkey_icon_path(item).and_then(|p| normalize_icon_path(&p)))
}

/// What using a slot did.
#[derive(Debug, Clone, PartialEq)]
pub enum Used {
    /// Nothing in the slot.
    Empty,
    /// The slot's item is not carried.
    NotCarried,
    /// The weapon is already in hand.
    InHand,
    Equipped,
    TookOff,
    /// An aid item (or a book) was used up: its effects are the script runtime's
    /// (`crate::ItemUsed`).
    UsedUp(FormId),
    /// The simulation refused (broken, locked by a script, no Power Armor Training …).
    Refused(String),
}

impl Used {
    pub fn describe(&self, name: &str) -> String {
        match self {
            Used::Empty => "empty".into(),
            Used::NotCarried => format!("{name} is not carried"),
            Used::InHand => format!("{name} is already in hand"),
            Used::Equipped => format!("equipped {name}"),
            Used::TookOff => format!("took off {name}"),
            Used::UsedUp(_) => format!("used {name}"),
            Used::Refused(why) => format!("{name}: {why}"),
        }
    }
}

const PLAYER: FormId = FormId::PLAYER_REF;

/// The slots emptied because their item was gone, by slot (module notes): each is put
/// back when the player carries its item again.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct GoneHotkeys(pub [Option<Slot>; SLOTS]);

/// What [`clear_gone`] did to one slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GoneChange {
    /// Its item is no longer carried: emptied, and remembered.
    Emptied(usize, Slot),
    /// Its remembered item is carried again: back in the slot.
    Restored(usize, Slot),
}

/// Empty every slot whose item the player carries none of, remembering it in `gone`, and
/// put a remembered item back in its slot once the player carries it again (module notes);
/// what changed. A remembered item is forgotten when its slot holds something else now or
/// the item is in another slot. Nothing when the player has no inventory (no game yet).
pub fn clear_gone(hotkeys: &mut Hotkeys, gone: &mut GoneHotkeys, world: &mut World<'_>) -> Vec<GoneChange> {
    let Ok(inv) = world.inventory_mut(PLAYER) else { return Vec::new() };
    let inv = &*inv;
    // A slot of a Code Mods equipment copy (`Slot::equipment_id`) is held only while that
    // copy is carried, as [`carried`] never uses another copy for it; any other slot while
    // any unit of its item is [design, #8867].
    let held = |s: Slot| -> i32 {
        match s.equipment_id {
            Some(key) => inv
                .groups()
                .filter(|g| g.0 == FormId(s.item) && !g.1.live && g.1.equipment_id == Some(key))
                .map(|g| g.2)
                .sum(),
            None => inv.count(FormId(s.item)),
        }
    };
    let mut changes = Vec::new();
    for i in 0..SLOTS {
        match (hotkeys.0[i], gone.0[i]) {
            (Some(s), _) if held(s) <= 0 => {
                hotkeys.0[i] = None;
                gone.0[i] = Some(s);
                changes.push(GoneChange::Emptied(i, s));
            }
            (Some(_), Some(_)) => gone.0[i] = None,
            (None, Some(s)) => {
                let elsewhere = hotkeys.0.iter().flatten().any(|h| h.same_unit(s));
                if elsewhere || hotkeys.is_ammo_swap(i) {
                    gone.0[i] = None;
                } else if held(s) > 0 {
                    hotkeys.0[i] = Some(s);
                    gone.0[i] = None;
                    changes.push(GoneChange::Restored(i, s));
                }
            }
            _ => {}
        }
    }
    changes
}

/// The once-a-frame check that empties the slots of items no longer carried
/// ([`clear_gone`]).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClearGone;

/// [`clear_gone`] as a system: not while a save is being put back (the old game's slots
/// would be checked against the new game's inventory).
pub(crate) fn clear_gone_items(mut hotkeys: ResMut<Hotkeys>, mut gone: ResMut<GoneHotkeys>, sim: Option<ResMut<crate::sim::SimState>>, pending: Option<Res<crate::save::PendingEngine>>) {
    let Some(mut sim) = sim else { return };
    if pending.is_some() || (hotkeys.0.iter().all(Option::is_none) && gone.0.iter().all(Option::is_none)) {
        return;
    }
    let sim = &mut *sim;
    // Only a slot emptied or put back marks the resources changed.
    let before = gone.0;
    let changes = clear_gone(hotkeys.bypass_change_detection(), gone.bypass_change_detection(), &mut sim.world);
    if gone.0 != before {
        gone.set_changed();
    }
    if changes.is_empty() {
        return;
    }
    hotkeys.set_changed();
    for c in changes {
        let (i, s, what) = match c {
            GoneChange::Emptied(i, s) => (i, s, "no longer carried, emptied"),
            GoneChange::Restored(i, s) => (i, s, "carried again, back in its slot"),
        };
        let name = sim.name(FormId(s.item)).as_deref().unwrap_or("?").to_string();
        info!("hotkeys: slot {}: {name} ({}) {what}", i + 1, FormId(s.item));
    }
}

/// The unit a script's hotkey without one (SetHotkeyItem) stands for: of the player's units
/// of `item` the one in use, else the first [hypothesis: the functions name an item only].
fn unit_of(world: &mut World<'_>, item: FormId) -> Slot {
    let unit = world.inventory_mut(PLAYER).ok().and_then(|inv| {
        let mut units = inv.groups().filter(|g| g.0 == item).map(|g| g.1);
        let first = units.next()?;
        Some(if first.equipped { first } else { units.find(|e| e.equipped).unwrap_or(first) })
    });
    unit.map_or(Slot::new(item.0, 0), |e| Slot { item: item.0, mods: e.mods, condition: e.condition, equipment_id: e.equipment_id })
}

/// The slot `index` as scripts see it: its item, and its unit's health (-1: any) and mods
/// as SetHotkey takes them and SaveHotkeys gives them.
fn script_row(game: &Game<'_>, slot: Option<Slot>) -> Option<HotkeyRow> {
    slot.map(|s| {
        let item = FormId(s.item);
        let full = game.world.forms.item(item).and_then(|i| i.health).unwrap_or(0).max(0) as f32;
        let health = s.condition.filter(|_| full > 0.0).map_or(-1.0, |c| c * full);
        (item, Some((health, s.mods)))
    })
}

/// Make the scripts' hotkeys (`OtherState::hotkeys`) and the player's one (module notes):
/// what a script changed since the last time goes into the slots, then the slots as they
/// are go to the scripts. The slots that changed.
pub fn sync_scripts(hotkeys: &mut Hotkeys, gone: &mut GoneHotkeys, game: &mut Game<'_>) -> Vec<usize> {
    let cleared = std::mem::take(&mut game.other.hotkeys_cleared);
    let before = hotkeys.0;
    let rows: [_; SLOTS] = std::array::from_fn(|i| game.other.hotkeys[i].map(|item| (item, game.other.lutana.lu2.hotkey_data[i])));
    let set = |i: usize| rows[i] != game.other.hotkeys_seen[i];
    let changed: Vec<usize> = (0..SLOTS).filter(|&i| !hotkeys.is_ammo_swap(i) && set(i)).collect();
    // Emptied slots first: an item a script moved is then not taken out of its new slot.
    for i in 0..SLOTS {
        if hotkeys.is_ammo_swap(i) {
            continue;
        }
        if cleared & (1 << i) != 0 {
            gone.0[i] = None;
        }
        if rows[i].is_none() && changed.contains(&i) {
            hotkeys.0[i] = None;
            gone.0[i] = None;
        }
    }
    for i in changed {
        let Some((item, unit)) = rows[i] else { continue };
        let (kind, full) = game.world.forms.item(item).map_or((None, 0.0), |f| (Some(f.kind), f.health.unwrap_or(0) as f32));
        let slot = match unit {
            None => unit_of(&mut game.world, item),
            // Its health out of the item's full health [hypothesis: as GetCurrentHealth]; a
            // negative one is any.
            Some((health, mods)) => Slot { item: item.0, mods, condition: (health >= 0.0 && full > 0.0).then(|| (health / full).clamp(0.0, 1.0)), equipment_id: None },
        };
        if let Err(why) = hotkeys.assign(i, slot, kind) {
            debug!("hotkeys: slot {}: a script's {item} not assigned: {why:?}", i + 1);
        }
    }
    for i in (0..SLOTS).filter(|&i| !hotkeys.is_ammo_swap(i)) {
        let row = script_row(game, hotkeys.0[i]);
        game.other.hotkeys[i] = row.map(|r| r.0);
        game.other.lutana.lu2.hotkey_data[i] = row.and_then(|r| r.1);
        game.other.hotkeys_seen[i] = row;
    }
    (0..SLOTS).filter(|&i| hotkeys.0[i] != before[i]).collect()
}

/// [`sync_scripts`] as a system, before a frame's scripts and after them: only when a side
/// changed, and not while a save is being put back (as [`clear_gone_items`]).
pub(crate) fn sync_script_hotkeys(
    mut hotkeys: ResMut<Hotkeys>,
    mut gone: ResMut<GoneHotkeys>,
    sim: Option<ResMut<crate::sim::SimState>>,
    script: Option<ResMut<crate::script::ScriptState>>,
    pending: Option<Res<crate::save::PendingEngine>>,
) {
    let (Some(mut sim), Some(mut script)) = (sim, script) else { return };
    if pending.is_some() {
        return;
    }
    let same = |game: &Game<'_>| {
        let (o, d) = (&game.other, &game.other.lutana.lu2.hotkey_data);
        o.hotkeys_cleared == 0
            && (0..SLOTS).all(|i| {
                hotkeys.is_ammo_swap(i) || (o.hotkeys[i].map(|item| (item, d[i])) == o.hotkeys_seen[i] && script_row(game, hotkeys.0[i]) == o.hotkeys_seen[i])
            })
    };
    if script.bypass_change_detection().rt.as_ref().is_none_or(|rt| same(&rt.game)) {
        return;
    }
    let sim = &mut *sim;
    let Some(rt) = script.rt.as_mut() else { return };
    let before = gone.0;
    let changed = crate::script::with_world(rt, sim, |rt| sync_scripts(hotkeys.bypass_change_detection(), gone.bypass_change_detection(), &mut rt.game));
    if gone.0 != before {
        gone.set_changed();
    }
    if changed.is_empty() {
        return;
    }
    hotkeys.set_changed();
    for i in changed {
        match hotkeys.0[i] {
            Some(s) => {
                let name = sim.name(FormId(s.item)).as_deref().unwrap_or("?").to_string();
                info!("hotkeys: slot {} holds {name} ({}{}) (script)", i + 1, FormId(s.item), s.condition_note());
            }
            None => info!("hotkeys: slot {} emptied (script)", i + 1),
        }
    }
}

/// How many of a slot's item the player carries: of its units with the slot's mods, else
/// of any; and the units using the slot takes: with the slot's mods and, when the slot
/// has a condition, at the condition closest to it among them (#6173).
pub fn carried(world: &mut World<'_>, slot: Slot) -> (i32, Pick) {
    let item = FormId(slot.item);
    let Ok(inv) = world.inventory_mut(PLAYER) else { return (0, Pick::ANY) };
    if let Some(key) = slot.equipment_id {
        let count_for = |mods: Option<u8>| -> i32 {
            inv.groups()
                .filter(|g| g.0 == item && !g.1.live && g.1.equipment_id == Some(key) && mods.is_none_or(|m| g.1.mods == m))
                .map(|g| g.2)
                .sum()
        };
        let closest = |mods: Option<u8>| {
            slot.condition.and_then(|want| {
                inv.groups()
                    .filter(|g| g.0 == item && !g.1.live && g.1.equipment_id == Some(key) && mods.is_none_or(|m| g.1.mods == m))
                    .map(|g| g.1.condition_or_whole())
                    .min_by(|a, b| (a - want).abs().total_cmp(&(b - want).abs()))
            })
        };
        let exact = count_for(Some(slot.mods));
        if exact > 0 {
            return (exact, Pick::row_unit(closest(Some(slot.mods)), slot.mods, Some(key)));
        }
        // Keep an identified hotkey locked to its unit even if vanilla mods change, and
        // never fall back to another copy when that unit is absent.
        let same_id = count_for(None);
        if same_id > 0 {
            return (same_id, Pick { condition: closest(None), mods: None, equipment_id: Some(Some(key)) });
        }
        return (0, Pick::row_unit(slot.condition, slot.mods, Some(key)));
    }
    let exact: i32 = inv.groups().filter(|g| g.0 == item && g.1.mods == slot.mods && g.1.equipment_id.is_none()).map(|g| g.2).sum();
    if exact <= 0 {
        return (inv.count(item), Pick::ANY);
    }
    let untagged = Pick::row_unit(None, slot.mods, None);
    let near = slot.condition.and_then(|want| {
        inv.groups()
            .filter(|g| g.0 == item && g.1.picked(untagged))
            .map(|g| g.1.condition_or_whole())
            .min_by(|a, b| (a - want).abs().total_cmp(&(b - want).abs()))
    });
    (exact, Pick::row_unit(near, slot.mods, None))
}

/// Whether the unit of `item` in the player's hand (or on the body) is one `pick` names.
fn worn_is(world: &mut World<'_>, item: FormId, pick: Pick) -> bool {
    world.inventory_mut(PLAYER).is_ok_and(|inv| inv.groups().any(|g| g.0 == item && g.1.equipped && g.1.picked(pick)))
}

/// Whether using the slot would put a new weapon in the player's hand: a carried weapon
/// that is not the one equipped (`use_slot` gives `Used::Equipped` for it).
pub fn takes_hand(world: &mut World<'_>, slot: Option<Slot>) -> bool {
    let Some(slot) = slot else { return false };
    let item = FormId(slot.item);
    if world.forms.item(item).map(|i| i.kind) != Some(ItemKind::Weapon) {
        return false;
    }
    let (count, pick) = carried(world, slot);
    // Another copy of the same weapon in hand is swapped for the slot's (#6173).
    count > 0 && !worn_is(world, item, pick)
}

/// Use a slot from a live engine path, notifying scripts before a weapon switch.
pub(crate) fn use_live_slot(
    sim: &mut crate::sim::SimState, script: Option<&mut crate::script::ScriptState>, slot: Option<Slot>,
) -> Used {
    if let Some(slot) = slot {
        crate::script::with_itr_weapon_events(script, sim, |game| {
            let (count, pick) = carried(&mut game.world, slot);
            if count > 0 {
                game.itr_before_weapon_equip(PLAYER, FormId(slot.item), pick, false);
            }
        });
    }
    use_slot(&mut sim.world, slot)
}

/// Use the item in a slot (module notes).
pub fn use_slot(world: &mut World<'_>, slot: Option<Slot>) -> Used {
    let Some(slot) = slot else { return Used::Empty };
    let item = FormId(slot.item);
    let forms: &FormStore = world.forms;
    let Some(kind) = forms.item(item).map(|i| i.kind) else { return Used::NotCarried };
    let (count, pick) = carried(world, slot);
    if count <= 0 {
        return Used::NotCarried;
    }
    let worn = world.inventory_mut(PLAYER).is_ok_and(|i| i.is_equipped(item));
    if worn {
        match kind {
            ItemKind::Armor => {
                return match world.unequip(PLAYER, item) {
                    Ok(_) => Used::TookOff,
                    Err(e) => Used::Refused(refusal(&e)),
                };
            }
            // Another copy of the same weapon in hand is swapped for the slot's (#6173).
            _ if worn_is(world, item, pick) => return Used::InHand,
            _ => {}
        }
    }
    match world.equip_at(PLAYER, item, pick) {
        Ok(e) if e.consumed => Used::UsedUp(item),
        Ok(_) => Used::Equipped,
        Err(e) => Used::Refused(refusal(&e)),
    }
}

fn refusal(e: &SimError) -> String {
    match e {
        SimError::Broken(_) => "broken".into(),
        SimError::EquipLocked { .. } => "locked by a script".into(),
        SimError::NoPowerArmorTraining(_) => "needs Power Armor Training".into(),
        other => other.to_string(),
    }
}

/// The slots in a save: eight entries, `null` for an empty one.
pub const SAVE_HOOK: SaveHook = SaveHook {
    key: "hotkeys",
    save: |w| {
        let h = w.get_resource::<Hotkeys>()?;
        h.0.iter().any(Option::is_some).then(|| serde_json::to_value(h.0).ok()).flatten()
    },
    load: |w, v| {
        let slots: [Option<Slot>; SLOTS] = serde_json::from_value(v.clone()).unwrap_or_default();
        // The Hotkey 2 tweak is the player's setting, not the save's.
        let two = w.get_resource::<Hotkeys>().is_some_and(|h| h.1);
        w.insert_resource(Hotkeys(slots, two));
        // The game before's remembered slots go; the save's own come with its
        // `hotkeys_gone` part (loaded after this one).
        w.insert_resource(GoneHotkeys::default());
    },
    remap: Some(remap_slots),
};

/// The remembered slots of gone items in a save ([`GoneHotkeys`]): eight entries, `null`
/// for none. Registered after [`SAVE_HOOK`].
pub const GONE_SAVE_HOOK: SaveHook = SaveHook {
    key: "hotkeys_gone",
    save: |w| {
        let g = w.get_resource::<GoneHotkeys>()?;
        g.0.iter().any(Option::is_some).then(|| serde_json::to_value(g.0).ok()).flatten()
    },
    load: |w, v| {
        let slots: [Option<Slot>; SLOTS] = serde_json::from_value(v.clone()).unwrap_or_default();
        w.insert_resource(GoneHotkeys(slots));
    },
    remap: Some(remap_slots),
};

/// Items by FormID: moved to the current load order; those of plugins no longer loaded
/// leave their slot empty.
fn remap_slots(v: &mut serde_json::Value, r: &fnv_save::PluginRemap) {
    if let Some(a) = v.as_array_mut() {
        for s in a.iter_mut() {
            let id = s.get("item").and_then(serde_json::Value::as_u64).map(|n| n as u32);
            match id.and_then(|id| r.map(id)) {
                Some(new) => s["item"] = serde_json::Value::from(new),
                None => *s = serde_json::Value::Null,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(item: u32) -> Slot {
        Slot::new(item, 0)
    }

    #[test]
    fn the_deselect_tweak_empties_the_slot_an_item_has() {
        let mut h = Hotkeys::default();
        assert_eq!(h.assign(4, slot(10), Some(ItemKind::Weapon)), Ok(None));
        assert!(!h.clear_if_holding(5, slot(10)), "another slot is left alone");
        assert!(!h.clear_if_holding(4, slot(11)), "another item is left alone");
        assert!(h.clear_if_holding(4, slot(10)));
        assert!(!h.clear_if_holding(4, slot(10)), "empty now");
    }

    #[test]
    fn an_item_takes_one_slot_and_moves() {
        let mut h = Hotkeys::default();
        assert_eq!(h.assign(0, slot(10), Some(ItemKind::Weapon)), Ok(None));
        assert_eq!(h.assign(4, slot(10), Some(ItemKind::Weapon)), Ok(Some(0)));
        assert_eq!(h.0[0], None);
        assert_eq!(h.0[4], Some(slot(10)));
        // Again in the same slot: nothing moves.
        assert_eq!(h.assign(4, slot(10), Some(ItemKind::Weapon)), Ok(None));
        // The same gun with mods is another unit: both may be hotkeyed.
        assert_eq!(h.assign(5, Slot::new(10, 1), Some(ItemKind::Weapon)), Ok(None));
        assert!(h.0[4].is_some() && h.0[5].is_some());
    }

    /// Of two copies of one weapon at different conditions, the key equips the one it was
    /// assigned from, and swaps to it from the other in hand (#6173).
    #[test]
    fn a_hotkey_equips_the_copy_it_was_assigned_from() {
        use crate::sim::test_world;
        use fnv_sim::forms::BaseData;
        use fnv_sim::inventory::Extra;
        let gun = FormId(0x100);
        let mut base = test_world::item_base(gun.0);
        let BaseData::Item(item) = &mut base.data else { unreachable!() };
        item.kind = ItemKind::Weapon;
        item.health = Some(100);
        let mut sim = test_world::sim(vec![base], Vec::new());
        let w = &mut sim.world;
        w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.3), ..Extra::default() }).unwrap();
        w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.9), ..Extra::default() }).unwrap();
        let in_hand = |w: &mut World<'_>| w.inventory_mut(PLAYER).unwrap().groups().find(|g| g.1.equipped).and_then(|g| g.1.condition);
        let hotkeyed = Slot { item: gun.0, mods: 0, condition: Some(0.9), equipment_id: None };
        assert!(takes_hand(w, Some(hotkeyed)));
        assert_eq!(use_slot(w, Some(hotkeyed)), Used::Equipped);
        assert_eq!(in_hand(w), Some(0.9), "the hotkeyed copy, not the older one");
        assert!(!takes_hand(w, Some(hotkeyed)));
        assert_eq!(use_slot(w, Some(hotkeyed)), Used::InHand);
        // The other copy in hand: the key swaps to the hotkeyed one.
        w.equip_at(PLAYER, gun, Pick::at(Some(0.3))).unwrap();
        assert_eq!(in_hand(w), Some(0.3));
        assert!(takes_hand(w, Some(hotkeyed)));
        assert_eq!(use_slot(w, Some(hotkeyed)), Used::Equipped);
        assert_eq!(in_hand(w), Some(0.9));
        // Hotkeyed at 95 % and worn to 90 % since: still the closest.
        w.equip_at(PLAYER, gun, Pick::at(Some(0.3))).unwrap();
        assert_eq!(use_slot(w, Some(Slot { condition: Some(0.95), ..hotkeyed })), Used::Equipped);
        assert_eq!(in_hand(w), Some(0.9));
        // A slot from an older save (no condition): any copy will do, the one in hand stays.
        assert_eq!(use_slot(w, Some(Slot::new(gun.0, 0))), Used::InHand);
        assert_eq!(w.item_count(PLAYER, gun).unwrap(), 2);
    }

    /// A sim with a weapon (0x100), an aid item (0x101), a book (0x102) and apparel
    /// (0x103), two of each carried, all four hotkeyed (slots 1, 3, 4, 5).
    fn carried_four() -> (crate::sim::SimState, Hotkeys) {
        use crate::sim::test_world;
        use fnv_sim::forms::BaseData;
        let bases = [(0x100, ItemKind::Weapon), (0x101, ItemKind::Aid), (0x102, ItemKind::Book), (0x103, ItemKind::Armor)].map(|(id, kind)| {
            let mut b = test_world::item_base(id);
            let BaseData::Item(item) = &mut b.data else { unreachable!() };
            item.kind = kind;
            b
        });
        let mut sim = test_world::sim(bases.to_vec(), Vec::new());
        let mut h = Hotkeys::default();
        for (n, (i, b)) in [0, 2, 3, 4].into_iter().zip(bases.iter().enumerate()) {
            sim.world.add_item(PLAYER, b.id, 2).unwrap();
            let kind = [ItemKind::Weapon, ItemKind::Aid, ItemKind::Book, ItemKind::Armor][i];
            assert_eq!(h.assign(n, slot(b.id.0), Some(kind)), Ok(None));
        }
        (sim, h)
    }

    /// #9283: the last unit sold, dropped or used up empties its slot, and only its slot;
    /// one of two going keeps it.
    #[test]
    fn the_last_unit_gone_empties_its_slot_and_no_other() {
        let (mut sim, mut h) = carried_four();
        let mut g = GoneHotkeys::default();
        let w = &mut sim.world;
        let before = h.clone();
        // One of two: the slots stay.
        w.remove_item(PLAYER, FormId(0x100), 1).unwrap();
        assert!(matches!(use_slot(w, h.0[2]), Used::UsedUp(_)));
        assert!(clear_gone(&mut h, &mut g, w).is_empty());
        assert_eq!(h, before);
        // Sold (the vendor takes it): slot 1 empties, the others stay.
        w.remove_item(PLAYER, FormId(0x100), 1).unwrap();
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![GoneChange::Emptied(0, slot(0x100))]);
        assert_eq!(h.0[0], None);
        assert_eq!(&h.0[1..], &before.0[1..]);
        // Used up: the second aid item through its own hotkey.
        assert!(matches!(use_slot(w, h.0[2]), Used::UsedUp(_)));
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![GoneChange::Emptied(2, slot(0x101))]);
        // Dropped: both books at once.
        w.drop_item(PLAYER, FormId(0x102), 2).unwrap();
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![GoneChange::Emptied(3, slot(0x102))]);
        assert_eq!(h.0.iter().flatten().copied().collect::<Vec<_>>(), vec![slot(0x103)], "the apparel's slot is untouched");
        // The weapon given back (a script returning the player's things): back in slot 1.
        w.add_item(PLAYER, FormId(0x100), 1).unwrap();
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![GoneChange::Restored(0, slot(0x100))]);
        assert_eq!(h.0[0], Some(slot(0x100)));
        assert_eq!(g.0[0], None);
        // The book's slot given something else meanwhile: the book is forgotten there.
        assert_eq!(h.assign(3, slot(0x100), Some(ItemKind::Weapon)), Ok(Some(0)));
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![]);
        assert_eq!(g.0[3], None, "slot 4 holds the weapon now");
        w.add_item(PLAYER, FormId(0x102), 1).unwrap();
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![]);
        assert_eq!(h.0[3], Some(slot(0x100)));
        // The aid item hotkeyed again in another slot before it came back: forgotten in slot 3.
        w.add_item(PLAYER, FormId(0x101), 1).unwrap();
        assert_eq!(h.assign(6, slot(0x101), Some(ItemKind::Aid)), Ok(None));
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![]);
        assert_eq!((h.0[2], g.0[2]), (None, None));
    }

    /// #8867 with #9283: a slot of one Code Mods equipment copy empties when that copy goes,
    /// even while another copy of the gun is carried, and comes back with that copy; a
    /// second copy's slot does not count as "elsewhere" for it.
    #[test]
    fn an_equipment_copys_slot_goes_and_comes_back_with_that_copy() {
        use crate::sim::test_world;
        use fnv_sim::forms::BaseData;
        use fnv_sim::inventory::Extra;

        let gun = FormId(0x101);
        let mut base = test_world::item_base(gun.0);
        let BaseData::Item(item) = &mut base.data else { unreachable!() };
        item.kind = ItemKind::Weapon;
        let mut sim = test_world::sim(vec![base], Vec::new());
        let w = &mut sim.world;
        let (key_a, key_b) = ([0x11; 16], [0x22; 16]);
        let copy = |key| Extra { equipment_id: Some(key), ..Extra::default() };
        w.add_item_extra(PLAYER, gun, 1, copy(key_a)).unwrap();
        w.add_item_extra(PLAYER, gun, 1, copy(key_b)).unwrap();
        w.add_item(PLAYER, gun, 1).unwrap();
        let slot_a = Slot { equipment_id: Some(key_a), ..Slot::new(gun.0, 0) };
        let slot_b = Slot { equipment_id: Some(key_b), ..Slot::new(gun.0, 0) };
        let mut h = Hotkeys::default();
        h.0[0] = Some(slot_a);
        h.0[1] = Some(slot_b);
        let mut g = GoneHotkeys::default();
        assert!(clear_gone(&mut h, &mut g, w).is_empty());

        // Copy A sold: its slot empties though copy B and a plain gun are still carried.
        let sold = w.inventory_mut(PLAYER).unwrap().take_at(gun, 1, Pick::row_unit(None, 0, Some(key_a)));
        assert_eq!(sold.len(), 1, "copy A taken");
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![GoneChange::Emptied(0, slot_a)]);
        assert_eq!((h.0[0], h.0[1]), (None, Some(slot_b)));
        // Slot 2 holds copy B, which is not copy A: slot 1 still remembers A.
        assert!(clear_gone(&mut h, &mut g, w).is_empty());
        assert_eq!(g.0[0], Some(slot_a));
        // Copy A bought back: back in slot 1.
        w.add_item_extra(PLAYER, gun, 1, copy(key_a)).unwrap();
        assert_eq!(clear_gone(&mut h, &mut g, w), vec![GoneChange::Restored(0, slot_a)]);
        assert_eq!((h.0[0], h.0[1], g.0[0]), (Some(slot_a), Some(slot_b), None));
    }

    /// #9283, the owner 2026-12-21: a script that takes all the player's things and gives
    /// them back later leaves every hotkey as it was.
    #[test]
    fn items_taken_and_given_back_return_to_their_slots() {
        let (mut sim, mut h) = carried_four();
        let mut g = GoneHotkeys::default();
        let before = h.clone();
        let w = &mut sim.world;
        for id in 0x100..=0x103 {
            w.remove_item(PLAYER, FormId(id), 2).unwrap();
        }
        assert_eq!(clear_gone(&mut h, &mut g, w).len(), 4);
        assert!(h.0.iter().all(Option::is_none));
        // Frames pass with nothing carried: still remembered.
        assert!(clear_gone(&mut h, &mut g, w).is_empty());
        for id in 0x100..=0x103 {
            w.add_item(PLAYER, FormId(id), 2).unwrap();
        }
        assert_eq!(clear_gone(&mut h, &mut g, w).len(), 4);
        assert_eq!(h, before);
        assert_eq!(g, GoneHotkeys::default());
    }

    /// A modded unit hotkeyed and gone while a plain one of the same item is carried: the
    /// slot stays (using it takes the plain one, as `carried` says).
    #[test]
    fn another_unit_of_the_item_keeps_the_slot() {
        let (mut sim, mut h) = carried_four();
        h.0[0] = Some(Slot::new(0x100, 1));
        assert!(clear_gone(&mut h, &mut GoneHotkeys::default(), &mut sim.world).is_empty());
        assert_eq!(carried(&mut sim.world, h.0[0].unwrap()).0, 2);
    }

    /// The check as it runs: at the frame's end, not while a save is being put back, and a
    /// save made after it keeps the slot empty.
    #[test]
    fn the_frame_check_empties_gone_slots_and_the_save_keeps_them_empty() {
        let (sim, h) = carried_four();
        let mut app = App::new();
        app.insert_resource(sim).insert_resource(h.clone()).init_resource::<GoneHotkeys>().add_systems(Last, clear_gone_items.in_set(ClearGone));
        // Gone and back within one frame (outside the frame's systems): the slot stays [design].
        {
            let w = &mut app.world_mut().resource_mut::<crate::sim::SimState>().into_inner().world;
            w.remove_item(PLAYER, FormId(0x100), 2).unwrap();
            w.add_item(PLAYER, FormId(0x100), 1).unwrap();
        }
        app.update();
        assert_eq!(*app.world().resource::<Hotkeys>(), h);
        // Gone while a save is being put back: left for after it.
        app.world_mut().resource_mut::<crate::sim::SimState>().world.remove_item(PLAYER, FormId(0x101), 2).unwrap();
        app.world_mut().insert_resource(crate::save::PendingEngine(crate::save::EngineSnapshot::default(), "pending.nvfsave".into(), None));
        app.update();
        assert_eq!(*app.world().resource::<Hotkeys>(), h);
        app.world_mut().remove_resource::<crate::save::PendingEngine>();
        app.update();
        let now = app.world().resource::<Hotkeys>().clone();
        assert_eq!(now.0[2], None);
        assert_eq!(now.0.iter().flatten().count(), 3, "the other slots are untouched");
        // Saved and loaded: still empty, and the aid item still remembered for slot 3.
        let v = (SAVE_HOOK.save)(app.world()).expect("slots saved");
        assert!(v[2].is_null());
        let gv = (GONE_SAVE_HOOK.save)(app.world()).expect("remembered slots saved");
        (SAVE_HOOK.load)(app.world_mut(), &v);
        assert_eq!(*app.world().resource::<GoneHotkeys>(), GoneHotkeys::default(), "the hotkeys part clears the game before's");
        (GONE_SAVE_HOOK.load)(app.world_mut(), &gv);
        assert_eq!(*app.world().resource::<Hotkeys>(), now);
        assert_eq!(app.world().resource::<GoneHotkeys>().0[2], Some(slot(0x101)));
        // An older save that still holds a gone item: emptied on the first frame.
        let mut old = now.clone();
        old.0[2] = Some(slot(0x101));
        (SAVE_HOOK.load)(app.world_mut(), &serde_json::to_value(old.0).unwrap());
        app.update();
        assert_eq!(*app.world().resource::<Hotkeys>(), now);
        // The aid item given back after the load: in slot 3 again.
        app.world_mut().resource_mut::<crate::sim::SimState>().world.add_item(PLAYER, FormId(0x101), 1).unwrap();
        app.update();
        assert_eq!(*app.world().resource::<Hotkeys>(), h);
    }

    #[test]
    fn a_slots_condition_is_saved_and_old_slots_read_without_one() {
        let s = Slot { item: 7, mods: 1, condition: Some(0.5), equipment_id: None };
        let back: Slot = serde_json::from_value(serde_json::to_value(s).unwrap()).unwrap();
        assert_eq!(back, s);
        let old: Slot = serde_json::from_str(r#"{"item":7,"mods":1}"#).unwrap();
        assert_eq!(old, Slot::new(7, 1));
        assert!(!serde_json::to_string(&Slot::new(7, 1)).unwrap().contains("condition"));
        assert!(!serde_json::to_string(&Slot::new(7, 1)).unwrap().contains("equipment_id"));

        let tagged = Slot { equipment_id: Some([0xAB; 16]), ..s };
        let tagged_back: Slot = serde_json::from_value(serde_json::to_value(tagged).unwrap()).unwrap();
        assert_eq!(tagged_back, tagged);
    }

    #[test]
    fn hotkeys_isolate_duplicate_same_condition_copies_by_equipment_id_without_old_save_regression() {
        use crate::sim::test_world;
        use fnv_sim::forms::BaseData;
        use fnv_sim::inventory::Extra;

        let gun = FormId(0x101);
        let mut base = test_world::item_base(gun.0);
        let BaseData::Item(item) = &mut base.data else { unreachable!() };
        item.kind = ItemKind::Weapon;
        item.health = Some(100);
        let mut sim = test_world::sim(vec![base], Vec::new());
        let w = &mut sim.world;

        let key_a = [0x11; 16];
        let key_c = [0x33; 16];
        w.add_item_extra(PLAYER, gun, 1, Extra { equipment_id: Some(key_a), ..Extra::default() }).unwrap();
        w.add_item(PLAYER, gun, 1).unwrap();
        w.add_item_extra(PLAYER, gun, 1, Extra { equipment_id: Some(key_c), ..Extra::default() }).unwrap();

        let slot_a = Slot { item: gun.0, mods: 0, condition: Some(1.0), equipment_id: Some(key_a) };
        let slot_b = Slot { item: gun.0, mods: 0, condition: Some(1.0), equipment_id: None };
        let slot_c = Slot { item: gun.0, mods: 0, condition: Some(1.0), equipment_id: Some(key_c) };

        // All three copies may hold distinct hotkey slots and move/deselect independently.
        let mut keys = Hotkeys::default();
        assert_eq!(keys.assign(0, slot_a, Some(ItemKind::Weapon)), Ok(None));
        assert_eq!(keys.assign(3, slot_b, Some(ItemKind::Weapon)), Ok(None));
        assert_eq!(keys.assign(4, slot_c, Some(ItemKind::Weapon)), Ok(None));
        assert_eq!(keys.assign(5, slot_a, Some(ItemKind::Weapon)), Ok(Some(0)));
        assert!(!keys.clear_if_holding(3, slot_a));
        assert!(keys.clear_if_holding(3, slot_b));

        let in_hand_id = |w: &mut World<'_>| w.inventory_mut(PLAYER).unwrap().groups().find(|g| g.1.equipped).map(|g| g.1.equipment_id);

        // Using slot A equips Copy A; using slot B swaps to plain Copy B; using slot C swaps to Copy C.
        assert_eq!(use_slot(w, Some(slot_a)), Used::Equipped);
        assert_eq!(in_hand_id(w), Some(Some(key_a)));
        assert_eq!(use_slot(w, Some(slot_a)), Used::InHand);

        assert!(takes_hand(w, Some(slot_b)));
        assert_eq!(use_slot(w, Some(slot_b)), Used::Equipped);
        assert_eq!(in_hand_id(w), Some(None));
        assert_eq!(use_slot(w, Some(slot_b)), Used::InHand);

        assert!(takes_hand(w, Some(slot_c)));
        assert_eq!(use_slot(w, Some(slot_c)), Used::Equipped);
        assert_eq!(in_hand_id(w), Some(Some(key_c)));

        // Removing Copy C must not let Copy C's hotkey fall back to Copy A or Copy B.
        let taken = w.inventory_mut(PLAYER).unwrap().take_at(gun, 1, Pick::row_unit(Some(1.0), 0, Some(key_c)));
        assert_eq!(taken.len(), 1);
        assert!(!takes_hand(w, Some(slot_c)));
        assert_eq!(use_slot(w, Some(slot_c)), Used::NotCarried);

        // Single-copy / legacy slot (equipment_id: None) still equips a single copy tagged later.
        assert_eq!(w.inventory_mut(PLAYER).unwrap().take_at(gun, 1, Pick::row_unit(Some(1.0), 0, None)).len(), 1);
        assert_eq!(w.item_count(PLAYER, gun).unwrap(), 1);
        assert_eq!(use_slot(w, Some(Slot::new(gun.0, 0))), Used::Equipped);
        assert_eq!(in_hand_id(w), Some(Some(key_a)));
    }

    #[test]
    fn slot_two_is_ammo_swap_and_misc_items_are_refused() {
        let mut h = Hotkeys::default();
        assert_eq!(h.assign(AMMO_SWAP, slot(10), Some(ItemKind::Weapon)), Err(Refused::AmmoSwap));
        assert_eq!(h.assign(2, slot(11), Some(ItemKind::Misc)), Err(Refused::NotUsable));
        assert_eq!(h.assign(2, slot(11), Some(ItemKind::Ammo)), Err(Refused::NotUsable));
        assert_eq!(h.assign(2, slot(12), None), Err(Refused::NotUsable));
        assert_eq!(h.assign(2, slot(13), Some(ItemKind::Aid)), Ok(None));
        assert_eq!(index_of(Control::AmmoSwap), Some(AMMO_SWAP));
        assert_eq!(index_of(Control::Hotkey8), Some(7));
    }

    /// #6527: with the Hotkey 2 tweak slot 2 takes an item like the others; the switch
    /// is the player's setting and outlives a load, which keeps the slot's item.
    #[test]
    fn with_hotkey_two_slot_two_is_a_hotkey() {
        let mut h = Hotkeys::default();
        assert!(h.is_ammo_swap(AMMO_SWAP) && !h.is_ammo_swap(0), "off by default");
        h.1 = true;
        assert!(!h.is_ammo_swap(AMMO_SWAP));
        assert_eq!(h.assign(AMMO_SWAP, slot(10), Some(ItemKind::Weapon)), Ok(None));
        assert_eq!(h.0[AMMO_SWAP], Some(slot(10)));
        let mut w = bevy::ecs::world::World::new();
        w.insert_resource(h.clone());
        let v = (SAVE_HOOK.save)(&w).expect("slots saved");
        (SAVE_HOOK.load)(&mut w, &v);
        assert_eq!(w.resource::<Hotkeys>(), &h);
        // Switched off again: the item stays, but slot 2 is Ammo Swap and takes nothing.
        h.1 = false;
        assert!(h.is_ammo_swap(AMMO_SWAP));
        assert_eq!(h.assign(AMMO_SWAP, slot(11), Some(ItemKind::Weapon)), Err(Refused::AmmoSwap));
        assert_eq!(h.0[AMMO_SWAP], Some(slot(10)));
    }

    #[test]
    fn the_save_keeps_the_slots_and_drops_gone_plugins() {
        let mut w = bevy::ecs::world::World::new();
        let mut h = Hotkeys::default();
        h.0[0] = Some(slot(0x0000_1234));
        h.0[6] = Some(Slot::new(0x0500_0001, 3));
        w.insert_resource(h.clone());
        let v = (SAVE_HOOK.save)(&w).expect("slots saved");
        let mut back = bevy::ecs::world::World::new();
        (SAVE_HOOK.load)(&mut back, &v);
        assert_eq!(back.resource::<Hotkeys>(), &h);
        // Nothing hotkeyed: nothing saved.
        let mut empty = bevy::ecs::world::World::new();
        empty.insert_resource(Hotkeys::default());
        assert!((SAVE_HOOK.save)(&empty).is_none());
    }

    #[test]
    fn hotkey_icon_path_normalization_strips_textures_prefix_and_normalizes_slashes() {
        assert_eq!(normalize_icon_path(""), None);
        assert_eq!(normalize_icon_path("   "), None);
        assert_eq!(normalize_icon_path("/"), None);
        assert_eq!(normalize_icon_path("textures\\"), None);
        assert_eq!(normalize_icon_path("data\\textures\\"), None);

        let expected = "interface\\icons\\custom_hotkey.dds";
        for raw in [
            "interface\\icons\\custom_hotkey.dds",
            "Interface/Icons/Custom_Hotkey.dds",
            "\\Interface\\Icons\\Custom_Hotkey.dds",
            "/Interface/Icons/Custom_Hotkey.dds",
            "textures\\interface\\icons\\custom_hotkey.dds",
            "Textures/Interface/Icons/Custom_Hotkey.dds",
            "/textures/interface/icons/custom_hotkey.dds",
            "textures\\\\interface\\\\icons//custom_hotkey.dds",
            "data\\textures\\interface\\icons\\custom_hotkey.dds",
            "  Textures\\Interface\\Icons\\Custom_Hotkey.dds  ",
        ] {
            let norm = normalize_icon_path(raw).unwrap_or_else(|| panic!("expected path for {raw:?}"));
            assert_eq!(norm, expected, "raw={raw:?}");
            let located = crate::interface::Pictures::default().locate(&norm, None, &|_| None);
            assert_eq!(located.texture, "textures\\interface\\icons\\custom_hotkey.dds", "no double textures\\ prefix for {raw:?}");
        }
    }

    #[test]
    fn icon_override_reads_updates_and_clears_from_script_runtime() {
        let mut script = crate::script::ScriptState::over_no_plugins();
        let item = FormId(0x0000_434F);
        assert_eq!(icon_override(item, None), None);
        assert_eq!(icon_override(item, Some(&script)), None);

        let rt = script.rt.as_mut().unwrap();
        rt.game.showoff.hotkey_icons.insert(item, "Textures/Interface/Icons/First.dds".into());
        assert_eq!(icon_override(item, Some(&script)).as_deref(), Some("interface\\icons\\first.dds"));

        script.rt.as_mut().unwrap().game.showoff.hotkey_icons.insert(item, "interface\\icons\\second.dds".into());
        assert_eq!(icon_override(item, Some(&script)).as_deref(), Some("interface\\icons\\second.dds"));

        script.rt.as_mut().unwrap().game.showoff.hotkey_icons.remove(&item);
        assert_eq!(icon_override(item, Some(&script)), None);
    }

    #[test]
    fn icon_override_honors_yui_replace_hotkey_icons_and_set_item_hotkey_precedence() {
        let mut script = crate::script::ScriptState::over_no_plugins();
        let item = FormId(0x0000_434F);
        {
            let rt = script.rt.as_mut().unwrap();
            rt.game.small.ysi_icon.insert(item, "Textures/Interface/Icons/ySI_Pistol.dds".into());
            // Without yUI.ini (vanilla): ySI icon does not replace hotkey icons.
            rt.game.set_yui_config(None);
        }
        assert_eq!(icon_override(item, Some(&script)), None);

        // bSortingIcons = 0 disables bReplaceHotkeyIcons.
        script.rt.as_mut().unwrap().game.set_yui_config(Some(fnv_game::yui_ini::YuiConfig {
            sorting_icons: false,
            replace_hotkey_icons: true,
            ..Default::default()
        }));
        assert_eq!(icon_override(item, Some(&script)), None);

        // bSortingIcons = 1 with bReplaceHotkeyIcons = 0 keeps vanilla hotkey icons.
        script.rt.as_mut().unwrap().game.set_yui_config(Some(fnv_game::yui_ini::YuiConfig {
            sorting_icons: true,
            replace_hotkey_icons: false,
            ..Default::default()
        }));
        assert_eq!(icon_override(item, Some(&script)), None);

        // bSortingIcons = 1 and bReplaceHotkeyIcons = 1 surfaces normalized ySI icon.
        script.rt.as_mut().unwrap().game.set_yui_config(Some(fnv_game::yui_ini::YuiConfig {
            sorting_icons: true,
            replace_hotkey_icons: true,
            ..Default::default()
        }));
        assert_eq!(icon_override(item, Some(&script)).as_deref(), Some("interface\\icons\\ysi_pistol.dds"));

        // Explicit SetItemHotkeyIconPath takes precedence over ySI icon; clearing falls back to ySI.
        script.rt.as_mut().unwrap().game.showoff.hotkey_icons.insert(item, "interface\\icons\\explicit.dds".into());
        assert_eq!(icon_override(item, Some(&script)).as_deref(), Some("interface\\icons\\explicit.dds"));
        script.rt.as_mut().unwrap().game.showoff.hotkey_icons.remove(&item);
        assert_eq!(icon_override(item, Some(&script)).as_deref(), Some("interface\\icons\\ysi_pistol.dds"));
    }

    /// A game with two weapons (0x900, 0x901, full health 100), an aid item (0x902) and a
    /// miscellaneous one (0x903), one of each carried.
    fn scripted() -> crate::script::ScriptState {
        use crate::script_draw::tests::{record, sub, top};
        let z = |s: &str| [s.as_bytes(), &[0]].concat();
        let gun = |id, name| {
            let data = [0i32.to_le_bytes().to_vec(), 100i32.to_le_bytes().to_vec(), 1f32.to_le_bytes().to_vec(), 10i16.to_le_bytes().to_vec(), vec![1]].concat();
            record(b"WEAP", 0, id, &[sub(b"EDID", z(name)), sub(b"DNAM", vec![0; 204]), sub(b"DATA", data)])
        };
        let header = [1.34f32.to_le_bytes(), 0u32.to_le_bytes(), 0x1000u32.to_le_bytes()].concat();
        let bytes = [
            record(b"TES4", 1, 0, &[sub(b"HEDR", header)]),
            top(b"NPC_", &record(b"NPC_", 0, 7, &[sub(b"EDID", z("Player"))])),
            top(b"WEAP", &[gun(0x900, "GunA"), gun(0x901, "GunB")].concat()),
            top(b"ALCH", &record(b"ALCH", 0, 0x902, &[sub(b"EDID", z("Aid")), sub(b"DATA", 1f32.to_le_bytes().to_vec())])),
            top(b"MISC", &record(b"MISC", 0, 0x903, &[sub(b"EDID", z("Junk")), sub(b"DATA", vec![0; 8])])),
        ]
        .concat();
        let mut s = crate::script::ScriptState::over_plugins(&[fnv_esm::Plugin::parse(&bytes, "Hotkeys.esm".into()).unwrap()]);
        let w = &mut s.rt.as_mut().unwrap().game.world;
        for id in [0x900, 0x901, 0x902, 0x903] {
            w.add_item(PLAYER, FormId(id), 1).unwrap();
        }
        s
    }

    fn run(g: &mut Game<'_>, body: &str) -> f64 {
        match g.run_query(&format!("Begin Function {{}}\n{body}\nEnd\n"), Default::default()) {
            Ok(fnv_script::vm::XVal::Num(n)) => n,
            Ok(fnv_script::vm::XVal::Ref(r)) => f64::from(r),
            other => panic!("{body}: {other:?}"),
        }
    }

    /// What scripts set is what the keys use, and what the player assigned is what scripts
    /// read.
    #[test]
    fn scripts_and_the_player_share_the_hotkeys() {
        let mut s = scripted();
        let g = &mut s.rt.as_mut().unwrap().game;
        let (mut h, mut gone) = (Hotkeys::default(), GoneHotkeys::default());
        let read = |g: &mut Game<'_>, k: u32| run(g, &format!("SetFunctionValue (GetHotkeyItem {k})")) as u32;
        // The player's: scripts read it.
        h.assign(0, slot(0x900), Some(ItemKind::Weapon)).unwrap();
        assert!(sync_scripts(&mut h, &mut gone, g).is_empty(), "the slots are as the player set them");
        assert_eq!((read(g, 1), read(g, 3)), (0x900, 0));
        assert_eq!(h.0[0], Some(slot(0x900)));
        // A script's: the slot holds it.
        run(g, "SetHotkeyItem 3 GunB");
        assert_eq!(sync_scripts(&mut h, &mut gone, g), [2]);
        assert_eq!(h.0[2].map(|s| s.item), Some(0x901));
        assert_eq!(use_slot(&mut g.world, h.0[2]), Used::Equipped);
        // Moved by the player: both keys follow for scripts.
        h.assign(4, h.0[2].unwrap(), Some(ItemKind::Weapon)).unwrap();
        sync_scripts(&mut h, &mut gone, g);
        assert_eq!((read(g, 3), read(g, 5)), (0, 0x901));
        // Cleared by a script.
        run(g, "ClearHotkey 1");
        assert_eq!(sync_scripts(&mut h, &mut gone, g), [0]);
        assert_eq!(h.0[0], None);
        // Nothing more to do, and nothing a hotkey cannot hold.
        assert!(sync_scripts(&mut h, &mut gone, g).is_empty());
        run(g, "SetHotkeyItem 4 Junk");
        assert!(sync_scripts(&mut h, &mut gone, g).is_empty());
        assert_eq!(read(g, 4), 0);
        // Key 2 is Ammo Swap: the script's item stays the script's.
        run(g, "SetHotkeyItem 2 Aid");
        assert!(sync_scripts(&mut h, &mut gone, g).is_empty());
        assert_eq!((h.0[1], read(g, 2)), (None, 0x902));
    }

    /// Saving the keys, clearing them and restoring them (mods that swap sets) gives back
    /// each key with its unit, also when the script moves items between keys.
    #[test]
    fn a_script_saves_clears_and_restores_the_hotkeys() {
        let mut s = scripted();
        let g = &mut s.rt.as_mut().unwrap().game;
        let (mut h, mut gone) = (Hotkeys::default(), GoneHotkeys::default());
        let modded = Slot { item: 0x900, mods: 2, condition: Some(0.5), equipment_id: None };
        h.0[0] = Some(modded);
        h.0[3] = Some(slot(0x902));
        sync_scripts(&mut h, &mut gone, g);
        let before = h.clone();
        run(g, "array_var a\nlet a := SaveHotkeys\nClearAllHotkeys\nRestoreHotkeys a");
        assert!(sync_scripts(&mut h, &mut gone, g).is_empty(), "cleared and restored in one run");
        assert_eq!(h, before);
        // A swap of two keys' items in one run.
        run(g, "SetHotkeyItem 1 Aid\nSetHotkey 4 GunA 50 2");
        assert_eq!(sync_scripts(&mut h, &mut gone, g), [0, 3]);
        assert_eq!((h.0[0].map(|s| s.item), h.0[3]), (Some(0x902), Some(modded)));
        // From one key to another, the first emptied after.
        run(g, "SetHotkey 6 GunA 50 2\nClearHotkey 4");
        assert_eq!(sync_scripts(&mut h, &mut gone, g), [3, 5]);
        assert_eq!((h.0[3], h.0[5]), (None, Some(modded)));
    }

    /// An item that is gone leaves its key for scripts too; a key a script then clears does
    /// not get it back.
    #[test]
    fn a_script_clears_the_hotkey_of_an_item_that_is_gone() {
        let mut s = scripted();
        let g = &mut s.rt.as_mut().unwrap().game;
        let (mut h, mut gone) = (Hotkeys::default(), GoneHotkeys::default());
        h.0[0] = Some(slot(0x900));
        sync_scripts(&mut h, &mut gone, g);
        g.world.remove_item(PLAYER, FormId(0x900), 1).unwrap();
        clear_gone(&mut h, &mut gone, &mut g.world);
        sync_scripts(&mut h, &mut gone, g);
        assert_eq!(run(g, "SetFunctionValue (GetHotkeyItem 1)"), 0.0);
        assert_eq!(gone.0[0], Some(slot(0x900)));
        run(g, "ClearHotkey 1");
        sync_scripts(&mut h, &mut gone, g);
        assert_eq!(gone.0[0], None);
        g.world.add_item(PLAYER, FormId(0x900), 1).unwrap();
        assert!(clear_gone(&mut h, &mut gone, &mut g.world).is_empty());
    }

    /// The system: another game's table (a save loaded) never empties the player's keys.
    #[test]
    fn a_new_games_scripts_read_the_loaded_hotkeys() {
        let mut app = App::new();
        let h = Hotkeys([Some(slot(0x900)), None, None, None, None, None, None, None], false);
        app.insert_resource(h.clone()).init_resource::<GoneHotkeys>().insert_resource(crate::sim::test_world::sim(Vec::new(), Vec::new()));
        app.add_systems(Update, sync_script_hotkeys);
        for _ in 0..2 {
            let s = scripted();
            app.insert_resource(s);
            app.update();
            assert_eq!(*app.world().resource::<Hotkeys>(), h);
            let s = app.world().resource::<crate::script::ScriptState>();
            assert_eq!(s.rt.as_ref().unwrap().game.other.hotkeys[0], Some(FormId(0x900)));
        }
    }

    /// Tagging an untagged weapon copy transfers its equipment_id to the hotkey slot that
    /// pointed at it, without stealing a slot pointing at a different untagged copy (#8867).
    #[test]
    fn tagging_an_untagged_copy_transfers_id_to_its_hotkey_slot() {
        use crate::sim::test_world;
        use fnv_sim::forms::BaseData;
        use fnv_sim::inventory::Extra;

        let gun = FormId(0x100);
        let mut base = test_world::item_base(gun.0);
        let BaseData::Item(item) = &mut base.data else { unreachable!() };
        item.kind = ItemKind::Weapon;
        item.health = Some(100);
        let mut sim = test_world::sim(vec![base], Vec::new());
        let w = &mut sim.world;

        // Two untagged rifles: 0.9 (on hotkey slot 0) and 0.3 (not hotkeyed).
        w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.3), ..Extra::default() }).unwrap();
        w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.9), ..Extra::default() }).unwrap();

        let mut keys = Hotkeys::default();
        let initial = Slot { item: gun.0, mods: 0, condition: Some(0.9), equipment_id: None };
        assert_eq!(keys.assign(0, initial, Some(ItemKind::Weapon)), Ok(None));

        // Player equips the 0.9 copy and a mod tags it.
        assert_eq!(use_slot(w, keys.0[0]), Used::Equipped);
        let key = [0x42u8; 16];
        assert_eq!(w.inventory_mut(PLAYER).unwrap().identify_equipped(gun, key), Some(key));
        assert!(keys.adopt_equipment_id(w, gun, 0, 0.9, key));
        assert_eq!(keys.0[0].and_then(|s| s.equipment_id), Some(key));
        // Re-running with the same key is a no-op.
        assert!(!keys.adopt_equipment_id(w, gun, 0, 0.9, key));

        // Switching to the 0.3 copy and pressing slot 0 must return to the tagged 0.9 copy.
        w.equip_at(PLAYER, gun, Pick::row_unit(Some(0.3), 0, None)).unwrap();
        let in_hand = |w: &mut World<'_>| w.inventory_mut(PLAYER).unwrap().groups().find(|g| g.1.equipped).map(|g| (g.1.condition, g.1.equipment_id));
        assert_eq!(in_hand(w), Some((Some(0.3), None)));
        assert!(takes_hand(w, keys.0[0]));
        assert_eq!(use_slot(w, keys.0[0]), Used::Equipped);
        assert_eq!(in_hand(w), Some((Some(0.9), Some(key))));
    }

    /// Tagging one untagged copy must not steal an untagged hotkey slot whose condition
    /// points at another untagged copy, nor disturb an already-tagged slot (#8867).
    #[test]
    fn tagging_another_copy_leaves_unrelated_hotkey_slot_untagged() {
        use crate::sim::test_world;
        use fnv_sim::forms::BaseData;
        use fnv_sim::inventory::Extra;

        let gun = FormId(0x100);
        let mut base = test_world::item_base(gun.0);
        let BaseData::Item(item) = &mut base.data else { unreachable!() };
        item.kind = ItemKind::Weapon;
        item.health = Some(100);
        let mut sim = test_world::sim(vec![base], Vec::new());
        let w = &mut sim.world;

        let existing_key = [0x11u8; 16];
        w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.3), ..Extra::default() }).unwrap();
        w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.9), ..Extra::default() }).unwrap();
        w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.9), equipment_id: Some(existing_key), ..Extra::default() }).unwrap();

        let mut keys = Hotkeys::default();
        let low = Slot { item: gun.0, mods: 0, condition: Some(0.3), equipment_id: None };
        let tagged = Slot { item: gun.0, mods: 0, condition: Some(0.9), equipment_id: Some(existing_key) };
        assert_eq!(keys.assign(0, low, Some(ItemKind::Weapon)), Ok(None));
        assert_eq!(keys.assign(2, tagged, Some(ItemKind::Weapon)), Ok(None));

        // Equip and tag the untagged 0.9 copy: neither slot 0 (pointing at 0.3) nor slot 2
        // (already bound to existing_key) may adopt the new key.
        w.equip_at(PLAYER, gun, Pick::row_unit(Some(0.9), 0, None)).unwrap();
        let new_key = [0x77u8; 16];
        assert_eq!(w.inventory_mut(PLAYER).unwrap().identify_equipped(gun, new_key), Some(new_key));
        assert!(!keys.adopt_equipment_id(w, gun, 0, 0.9, new_key));
        assert_eq!(keys.0[0], Some(low));
        assert_eq!(keys.0[2], Some(tagged));

        // Pressing slot 0 still equips the untagged 0.3 copy.
        assert_eq!(use_slot(w, keys.0[0]), Used::Equipped);
        let in_hand = w.inventory_mut(PLAYER).unwrap().groups().find(|g| g.1.equipped).map(|g| (g.1.condition, g.1.equipment_id));
        assert_eq!(in_hand, Some((Some(0.3), None)));
    }

    /// When multiple untagged copies are tagged before hotkey sync runs, batched adoption
    /// matches each untagged slot to its closest copy independent of event order (#8867).
    #[test]
    fn batched_tagging_picks_closest_copy_regardless_of_event_order() {
        use crate::sim::test_world;
        use fnv_sim::forms::BaseData;
        use fnv_sim::inventory::Extra;

        let gun = FormId(0x100);
        let key_a = [0xAAu8; 16];
        let key_b = [0xBBu8; 16];
        let ev_a = IdentifiedUnit { item: gun, mods: 0, condition: 0.9, equipment_id: key_a };
        let ev_b = IdentifiedUnit { item: gun, mods: 0, condition: 0.3, equipment_id: key_b };

        for batch in [[ev_a, ev_b], [ev_b, ev_a]] {
            let mut base = test_world::item_base(gun.0);
            let BaseData::Item(item) = &mut base.data else { unreachable!() };
            item.kind = ItemKind::Weapon;
            item.health = Some(100);
            let mut sim = test_world::sim(vec![base], Vec::new());
            let w = &mut sim.world;

            // Two untagged rifles: 0.9 and 0.3; untagged hotkey points at 0.3.
            w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.9), ..Extra::default() }).unwrap();
            w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(0.3), ..Extra::default() }).unwrap();

            let mut keys = Hotkeys::default();
            let low = Slot { item: gun.0, mods: 0, condition: Some(0.3), equipment_id: None };
            assert_eq!(keys.assign(0, low, Some(ItemKind::Weapon)), Ok(None));

            // Both copies get tagged before hotkey adoption runs (leaving zero untagged copies).
            w.equip_at(PLAYER, gun, Pick::row_unit(Some(0.9), 0, None)).unwrap();
            assert_eq!(w.inventory_mut(PLAYER).unwrap().identify_equipped(gun, key_a), Some(key_a));
            w.equip_at(PLAYER, gun, Pick::row_unit(Some(0.3), 0, None)).unwrap();
            assert_eq!(w.inventory_mut(PLAYER).unwrap().identify_equipped(gun, key_b), Some(key_b));

            // Regardless of [A, B] vs [B, A] order, slot 0 must adopt B (0.3), never A (0.9).
            assert!(keys.adopt_equipment_ids(w, &batch));
            assert_eq!(keys.0[0].and_then(|s| s.equipment_id), Some(key_b));

            // Switching to A (0.9) and pressing slot 0 must return to B (0.3).
            w.equip_at(PLAYER, gun, Pick::row_unit(Some(0.9), 0, Some(key_a))).unwrap();
            assert_eq!(use_slot(w, keys.0[0]), Used::Equipped);
            let in_hand = w.inventory_mut(PLAYER).unwrap().groups().find(|g| g.1.equipped).map(|g| (g.1.condition, g.1.equipment_id));
            assert_eq!(in_hand, Some((Some(0.3), Some(key_b))));
        }

        // Exact-condition ties are also deterministic and order-independent.
        let tie_a = IdentifiedUnit { item: gun, mods: 0, condition: 1.0, equipment_id: key_a };
        let tie_b = IdentifiedUnit { item: gun, mods: 0, condition: 1.0, equipment_id: key_b };
        let mut results = Vec::new();
        for batch in [[tie_a, tie_b], [tie_b, tie_a]] {
            let mut base = test_world::item_base(gun.0);
            let BaseData::Item(item) = &mut base.data else { unreachable!() };
            item.kind = ItemKind::Weapon;
            item.health = Some(100);
            let mut sim = test_world::sim(vec![base], Vec::new());
            let w = &mut sim.world;
            w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(1.0), equipment_id: Some(key_a), ..Extra::default() }).unwrap();
            w.add_item_extra(PLAYER, gun, 1, Extra { condition: Some(1.0), equipment_id: Some(key_b), ..Extra::default() }).unwrap();
            let mut keys = Hotkeys::default();
            assert_eq!(keys.assign(0, Slot { item: gun.0, mods: 0, condition: Some(1.0), equipment_id: None }, Some(ItemKind::Weapon)), Ok(None));
            assert!(keys.adopt_equipment_ids(w, &batch));
            results.push(keys.0[0].and_then(|s| s.equipment_id));
        }
        assert_eq!(results[0], Some(key_a));
        assert_eq!(results[0], results[1]);
    }
}
