//! Test-only menu fixtures. Send clicks to existing laid-out buttons and
//! measure results separately, including rejected or unavailable actions.
use super::*;
use crate::oblivion_menu::live_submenus::{
    OblivionSubmenuOverlay, OpenOblivionSubmenu as Open, SubmenuAction as Act,
};
use bevy::picking::{
    backend::HitData,
    events::Pointer,
    pointer::{Location, PointerButton, PointerId},
};

pub(super) fn supported(id: &str) -> bool {
    matches!(
        id,
        "persuade"
            | "bribe"
            | "buy"
            | "sell"
            | "train"
            | "recharge"
            | "repair"
            | "repair_enchanted"
            | "repair_expert"
            | "ingredient_scroll"
            | "effect_scroll"
            | "alchemy"
            | "spellmake"
            | "enchant"
    )
}

pub(super) fn open(world: &mut World, id: &str) {
    if !supported(id) {
        return;
    }
    let request = match id {
        "alchemy" | "ingredient_scroll" => Open::Alchemy {
            mortar_tier: "Apprentice".into(),
        },
        "effect_scroll" | "spellmake" => Open::Spellmaking,
        "enchant" => Open::Enchanting { sigil_stone: None },
        "repair" | "repair_enchanted" | "repair_expert" => Open::Repair {
            actor: None,
            name: "Repair".into(),
        },
        _ => {
            let Some(rt) = world
                .get_resource::<nvf_play::script::ScriptState>()
                .and_then(|s| s.rt.as_ref())
            else {
                return;
            };
            // Same installed merchant fixture as the desktop UI aid.
            let actor = rt.game.dialogue_actor().unwrap_or(FormId(0x2a7e2));
            let Some(sim) = world.get_resource::<nvf_play::sim::SimState>() else {
                return;
            };
            let Some(name) = sim
                .ref_name(Some(&rt.game), actor.0)
                .map(|s| s.into_owned())
            else {
                return;
            };
            match id {
                "persuade" | "bribe" => Open::Persuasion { actor, name },
                "buy" | "sell" => Open::Barter { actor, name },
                "train" => Open::Training { actor, name },
                "recharge" => Open::Recharge {
                    actor: Some(actor),
                    soul_gem: None,
                    name,
                },
                _ => return,
            }
        }
    };
    world.write_message(request);
}

fn wanted(id: &str, tick: u16, a: &Act) -> bool {
    match (id, tick, a) {
        ("persuade", 1, Act::PersuadeStart)
        | ("bribe", 1, Act::PersuadeBribe)
        | ("buy", 1, Act::BarterTab(true))
        | ("sell", 1, Act::BarterTab(false))
        | ("buy" | "sell", 4, Act::BarterSelect(0))
        | ("buy" | "sell", 7, Act::BarterTransact)
        | ("train", 1, Act::TrainNow)
        | ("recharge", 3, Act::RechargeSelect(1))
        | ("recharge", 8, Act::RechargeApply)
        | ("repair" | "repair_enchanted" | "repair_expert", 4, Act::RepairAll)
        | ("alchemy", 12, Act::AlchemyCreate)
        | ("enchant", 3, Act::EnchantCycleItem)
        | ("enchant", 6, Act::EnchantCycleSoulGem)
        | ("spellmake" | "enchant", 9, Act::AltarAddEffect(..))
        | ("spellmake" | "enchant", 13, Act::AltarConfigOk)
        | ("spellmake" | "enchant", 18, Act::AltarCreate) => true,
        ("persuade", 4 | 7 | 10 | 13, Act::PersuadeWedge(w)) => *w as u16 == (tick - 4) / 3,
        ("ingredient_scroll" | "effect_scroll", 3..=23, Act::ScrollList { delta, column: 0 }) => {
            *delta > 0
        }
        ("ingredient_scroll", 28, Act::AlchemyToggleIngredient(..))
        | ("effect_scroll", 28, Act::AltarAddEffect(..))
        | ("effect_scroll", 32, Act::AltarConfigOk)
        | ("alchemy", 4 | 8, Act::AlchemyToggleIngredient(..)) => true,
        _ => false,
    }
}

pub(super) fn click(world: &mut World, id: &str, tick: u16, items: &mut Items) {
    if !supported(id) {
        return;
    }
    let mut q = world.query::<(
        Entity,
        &Act,
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiTargetCamera,
        &InheritedVisibility,
    )>();
    let mut nodes = q
        .iter(world)
        .filter(|(_, a, n, _, _, v)| v.get() && n.size().min_element() > 0. && wanted(id, tick, a))
        .collect::<Vec<_>>();
    nodes.sort_by(|a, b| a.3.translation.y.total_cmp(&b.3.translation.y));
    let Some(&(entity, action, _, t, c, _)) = nodes.iter().find(|(_, a, ..)| match a {
        Act::AlchemyToggleIngredient(k, _) if id == "alchemy" => items
            .pair
            .is_some_and(|pair| pair[usize::from(tick == 8)] == *k),
        _ => true,
    }) else {
        return;
    };
    match action {
        Act::AltarAddEffect(name, _) => items.effect = Some(name.clone()),
        Act::AlchemyToggleIngredient(k, _) => items.ingredient = Some(*k),
        _ => {}
    }
    let Some(camera) = c.get() else { return };
    trigger_click(world, entity, camera, t.translation);
}

fn button<T: Component>(world: &mut World, matches: impl Fn(&T) -> bool) -> bool {
    let mut q = world.query::<(
        Entity,
        &T,
        &ComputedNode,
        &UiGlobalTransform,
        &ComputedUiTargetCamera,
        &InheritedVisibility,
    )>();
    let Some((entity, _, _, t, c, _)) = q
        .iter(world)
        .find(|(_, b, n, _, _, v)| matches(b) && v.get() && n.size().min_element() > 0.)
    else {
        return false;
    };
    let Some(camera) = c.get() else { return false };
    trigger_click(world, entity, camera, t.translation)
}
fn trigger_click(world: &mut World, entity: Entity, camera: Entity, position: Vec2) -> bool {
    let primary = world
        .query_filtered::<Entity, With<bevy::window::PrimaryWindow>>()
        .iter(world)
        .next();
    let Some(target) = world
        .get::<bevy::camera::RenderTarget>(camera)
        .and_then(|t| t.normalize(primary))
    else {
        return false;
    };
    world.trigger(PointerClick {
        entity,
        pointer: Pointer::new(PointerId::Mouse, Location { target, position }),
        button: PointerButton::Primary,
        hit: HitData::new(camera, 0., None, None),
        duration: std::time::Duration::ZERO,
        count: 1,
    });
    true
}
pub(super) fn close(world: &mut World) {
    world.write_message(nvf_play::menu::MenuInput(nvf_play::menu::model::Command::Close));
    if let Some(mut overlay) = world.get_resource_mut::<OblivionSubmenuOverlay>() {
        overlay.parent = None;
        overlay.close();
    }
}

use crate::oblivion_menu::{
    live_submenus::{collect_apparatus_loadout, ActiveOblivionSubmenu as Modal},
    OblivionMenuCache, OblivionMenuState, OblivionTab,
};
use nvf_play::menu::{
    model::{Mode, Side},
    ActiveMenu,
};
use nvf_play::sim::SimState;

pub(super) fn tab(world: &mut World, id: &str) {
    use crate::oblivion_menu::journal_map::{set_journal_sub_tab, JournalSubTab};
    let Some(mut menu) = world.get_resource_mut::<OblivionMenuState>() else {
        return;
    };
    let tab = match id {
        key if key.starts_with("hotkey") => OblivionTab::Magic,
        "journal" | "local" | "world" => {
            menu.map_mode = if id == "local" { crate::oblivion_menu::journal_map::MapMode::Local } else { crate::oblivion_menu::journal_map::MapMode::World };
            menu.bump();
            set_journal_sub_tab(match id {
                "local" => JournalSubTab::LocalMap,
                "world" => JournalSubTab::WorldMap,
                _ => JournalSubTab::ActiveQuest,
            });
            OblivionTab::JournalMap
        }
        _ => OblivionTab::Inventory,
    };
    menu.pending_tab = Some(tab);
    menu.set_tab(tab);
    use crate::oblivion_menu::inventory::InvCategory;
    menu.inv_category = match id {
        "weapon" => InvCategory::Weapons,
        "armor" => InvCategory::ArmorClothing,
        "drop" => InvCategory::MiscKeys,
        _ => InvCategory::All,
    };
}

type Effects = Vec<([u8; 4], u32, u32)>;
#[derive(Default)]
pub(super) struct Items {
    chosen: Option<FormId>,
    pair: Option<[FormId; 2]>,
    effect: Option<String>,
    ingredient: Option<FormId>,
    armorer: Option<u8>,
    repair: Option<(FormId, f32)>,
    preview: Option<Effects>,
    potions: Vec<FormId>,
    container: Option<FormId>,
    command: Option<&'static str>,
}
impl Items {
    pub(super) fn restore(&mut self, world: &mut World) {
        if let Some(level) = self.armorer.take() {
            interactions::live(world, |g| {
                if let Some(o) = g.player.oblivion.as_mut() {
                    o.skills[fnv_game::oblivion_rpg::OblivionSkill::Armorer.index()] = level;
                }
            });
        }
    }

    pub(super) fn prepare(&mut self, world: &mut World, id: &str) {
        use crate::oblivion_menu::repair_recharge::is_item_enchanted;
        use fnv_game::oblivion_magic::{ApparatusType, SoulLevel};
        use fnv_game::oblivion_rpg::OblivionSkill;
        if id == "exit" {
            world.write_message(nvf_play::menu::OpenNearestContainer);
            return;
        }
        if !matches!(
            id,
            "armor"
                | "lock"
                | "repair"
                | "repair_expert"
                | "repair_enchanted"
                | "alchemy"
                | "ingredient_scroll"
                | "enchant"
                | "spellmake"
                | "effect_scroll"
                | "recharge"
        ) {
            return;
        }
        // A standalone craft probe can precede the first inventory draw.
        if world.contains_resource::<OblivionMenuCache>() {
            world.resource_scope(|world, mut cache: Mut<OblivionMenuCache>| {
                cache.ensure_loaded(world.get_resource::<nvf_play::PlayWorld>());
            });
        }
        let Some(sim) = world.get_resource::<SimState>() else {
            return;
        };
        let Some(cache) = world.get_resource::<OblivionMenuCache>() else {
            return;
        };
        let magic = &cache.magic;
        let mut items = Vec::new();
        let mut spells = Vec::new();
        let lo = world.get_resource::<nvf_play::PlayWorld>().map(|p| p.lo);
        let gear = |sig, enchanted| {
            sim.forms
                .edids
                .values()
                .copied()
                .filter(|&k| {
                    sim.forms.sig(k) == Some(sig)
                        && !sim.forms.is_quest_item(k)
                        && sim
                            .world
                            .peek(FormId::PLAYER_REF)
                            .and_then(|p| p.inventory.as_ref())
                            .is_none_or(|i| i.count(k) == 0)
                        && sim.name(k).is_some_and(|n| !n.is_empty())
                        && is_item_enchanted(k, None, lo) == enchanted
                })
                .min()
        };
        match id {
            "armor" => items.extend(gear(*b"ARMO", false)),
            "lock" => items.extend(
                sim.forms
                    .edids
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("Lockpick"))
                    .map(|(_, k)| *k),
            ),
            "repair" | "repair_expert" | "repair_enchanted" => {
                items.extend([fnv_game::oblivion_chargen::MISC_REPAIR_HAMMER; 10]);
                if let Some(k) = gear(*b"WEAP", id == "repair_enchanted") {
                    items.push(k);
                    self.repair = Some((k, if id == "repair_expert" { 1. } else { 0.5 }));
                }
            }
            "ingredient_scroll" | "alchemy" => {
                items.extend(
                    magic
                        .apparatus
                        .iter()
                        .find(|(_, a)| matches!(a.apparatus_type, ApparatusType::MortarAndPestle))
                        .map(|(&k, _)| k),
                );
                let mut ingredients = magic
                    .ingredients
                    .values()
                    .filter(|i| !i.name.is_empty() && !i.effects.is_empty())
                    .collect::<Vec<_>>();
                ingredients.sort_by_key(|i| &i.name);
                let mut pairs = std::collections::BTreeMap::new();
                for i in &ingredients {
                    if let Some(first) = pairs.insert(i.effects[0].effect_sig, i.form_id) {
                        items.extend([first, i.form_id]);
                        self.pair = Some([first, i.form_id]);
                        break;
                    }
                }
                if id == "ingredient_scroll" {
                    items.extend(ingredients.iter().take(28).map(|i| i.form_id));
                }
            }
            _ => {
                if matches!(id, "enchant" | "recharge") {
                    items.extend(
                        magic
                            .soul_gems
                            .iter()
                            .filter(|(_, g)| g.soul != SoulLevel::None && !g.is_reusable)
                            .max_by_key(|(_, g)| g.soul as u8)
                            .map(|(&k, _)| k),
                    );
                    if id == "recharge" {
                        let mut weapons = sim
                            .forms
                            .edids
                            .values()
                            .copied()
                            .filter(|&k| {
                                sim.forms.sig(k) == Some(*b"WEAP") && is_item_enchanted(k, None, lo)
                            })
                            .collect::<Vec<_>>();
                        weapons.sort_unstable();
                        weapons.dedup();
                        items.extend(weapons.into_iter().take(4));
                    } else {
                        items.extend(gear(*b"WEAP", false));
                    }
                }
                if id != "recharge" {
                    let mut seen = std::collections::BTreeSet::new();
                    for (&k, sp) in &magic.spells {
                        if sp.effects.iter().any(|e| {
                            magic.effect_by_sig(e.effect_sig).is_some_and(|m| {
                                m.has_flag(fnv_game::oblivion_magic::MGEF_FLAG_SPELLMAKING)
                                    && m.has_flag(fnv_game::oblivion_magic::MGEF_FLAG_ENCHANTING)
                            }) && seen.insert(e.effect_sig)
                        }) {
                            spells.push(k);
                            if spells.len() >= 24 {
                                break;
                            }
                        }
                    }
                }
            }
        }
        interactions::live(world, |g| {
            let player = FormId::PLAYER_REF;
            for item in items {
                let _ = g
                    .world
                    .add_item(player, item, if id == "lock" { 20 } else { 1 });
            }
            if matches!(id, "enchant" | "spellmake" | "recharge") {
                let _ = g
                    .world
                    .add_item(player, fnv_game::oblivion_scripts::GOLD_001, 50000);
            }
            if let Some(o) = g.player.oblivion.as_mut() {
                for k in spells {
                    if !o.known_spells.contains(&k) {
                        o.known_spells.push(k);
                    }
                }
                if let Some((k, fraction)) = self.repair {
                    let skill = &mut o.skills[OblivionSkill::Armorer.index()];
                    self.armorer = Some(*skill);
                    *skill = if id == "repair_expert" { 75 } else { 25 };
                    if let Some(inv) = g.world.inventory_mut(player).ok().filter(|_| fraction < 1.)
                    {
                        let _ = inv.set_condition_one(k, default(), fraction);
                    }
                }
            }
        });
        if id == "recharge" {
            use crate::oblivion_magic::OblivionMagicRuntime;
            let rows = crate::oblivion_menu::repair_recharge::collect_rechargeable_items(
                world.resource::<SimState>(),
                world.get_resource::<OblivionMagicRuntime>(),
                &world.resource::<OblivionMenuCache>().magic,
                lo,
            );
            if let Some(mut rt) = world.get_resource_mut::<OblivionMagicRuntime>() {
                for row in rows.into_iter().take(2) {
                    rt.item_instance_charges.insert(
                        (row.key.form_id, row.key.instance_key),
                        row.max_charge * 0.25,
                    );
                }
            }
        }
    }
    pub(super) fn tick(&mut self, world: &mut World, id: &str, tick: u16) {
        if id == "alchemy" && tick == 12 {
            self.preview = preview(world);
            if let Some(m) = world.get_resource::<crate::oblivion_magic::OblivionMagicRuntime>() {
                self.potions = m.custom_potions.keys().copied().collect();
            }
        }
        if tick == 1 && id == "drop" {
            self.chosen = None;
        }
        use crate::oblivion_menu::{inventory::InvRowButton, submenus::SackAction};
        if tick != 4 {
            return;
        }
        let Some(menu) = world
            .get_resource::<ActiveMenu>()
            .and_then(|m| m.0.as_ref())
        else {
            return;
        };
        match (id, menu.mode) {
            ("take_all", Mode::Container(key)) => {
                self.container = Some(key);
                if button::<SackAction>(world, |a| matches!(a, SackAction::TakeAll)) {
                    self.command = Some("take_all");
                }
            }
            ("exit", Mode::Container(_)) => {
                if button::<SackAction>(world, |a| matches!(a, SackAction::Exit)) {
                    self.command = Some("exit");
                }
            }
            ("weapon" | "armor" | "drop", Mode::Inventory) => {
                use fnv_sim::forms::ItemKind;
                let kind = match id {
                    "weapon" => ItemKind::Weapon,
                    "armor" => ItemKind::Armor,
                    _ => ItemKind::Misc,
                };
                let candidates = menu
                    .list(Side::Player)
                    .rows
                    .iter()
                    .filter(|r| r.kind == Some(kind) && !r.equipped)
                    .map(|r| r.item)
                    .collect::<Vec<_>>();
                if id == "drop" {
                    world
                        .resource_mut::<ButtonInput<KeyCode>>()
                        .press(KeyCode::ShiftLeft);
                }
                self.chosen = candidates
                    .into_iter()
                    .find(|item| button::<InvRowButton>(world, |r| r.1 == *item));
                if id == "drop" {
                    world
                        .resource_mut::<ButtonInput<KeyCode>>()
                        .release(KeyCode::ShiftLeft);
                }
                if self.chosen.is_some() {
                    self.command = match kind {
                        ItemKind::Weapon => Some("weapon"),
                        ItemKind::Armor => Some("armor"),
                        _ => None,
                    };
                }
            }
            _ => {}
        }
    }

    pub(super) fn sample_condition(&self, world: &World, out: &mut Map<String, Value>) {
        let Some((k, _)) = self.repair else { return };
        if let Some((_, ex, _)) = world
            .get_resource::<SimState>()
            .and_then(|s| s.world.peek(FormId::PLAYER_REF))
            .and_then(|p| p.inventory.as_ref())
            .and_then(|inv| inv.groups().find(|(key, _, n)| *key == k && *n > 0))
        {
            out.insert(
                "fixture_condition".into(),
                json!(ex.condition.unwrap_or(1.) * 100.),
            );
        }
    }
    pub(super) fn report(&self, world: &World, id: &str, out: &mut Map<String, Value>) {
        let Some(sim) = world.get_resource::<SimState>() else {
            return;
        };
        match world
            .get_resource::<OblivionSubmenuOverlay>()
            .and_then(|o| o.active.as_ref())
        {
            Some(Modal::Alchemy(a)) if id == "ingredient_scroll" => {
                out.insert(
                    "selected".into(),
                    json!(a
                        .slots
                        .iter()
                        .flatten()
                        .any(|(k, _)| Some(*k) == self.ingredient)),
                );
            }
            Some(Modal::Spellmaking(s)) if id == "effect_scroll" => {
                out.insert(
                    "matched".into(),
                    json!(s
                        .added
                        .iter()
                        .any(|row| Some(&row.0) == self.effect.as_ref())),
                );
            }
            _ => {}
        }
        if let Some(cmd) = self.command {
            out.insert("click".into(), json!(cmd));
        }
        if let Some(container) = self.container {
            if let Some(inv) = sim.world.peek(container).and_then(|r| r.inventory.as_ref()) {
                out.insert(
                    "remaining".into(),
                    json!(inv.groups().filter(|(_, _, c)| *c > 0).count()),
                );
            }
        }
        let Some(inv) = sim
            .world
            .peek(FormId::PLAYER_REF)
            .and_then(|r| r.inventory.as_ref())
        else {
            return;
        };
        if let Some((_, extra, _)) = self
            .repair
            .and_then(|(key, _)| inv.groups().find(|(k, _, n)| *k == key && *n > 0))
        {
            let after = extra.condition.unwrap_or(1.) * 100.;
            if let Some(before) = out.remove("fixture_condition").and_then(|v| v.as_f64()) {
                out.insert("condition_before".into(), json!(before));
                out.insert("condition_after".into(), json!(after));
                out.insert("condition_delta".into(), json!(f64::from(after) - before));
            }
        }
        if let Some(item) = self.chosen.filter(|_| matches!(id, "weapon" | "armor")) {
            out.insert(
                "equipped".into(),
                json!(inv
                    .groups()
                    .any(|(key, ex, c)| key == item && c > 0 && ex.equipped)),
            );
        }
        if id == "drop" {
            if let Some(dropped) = self.chosen {
                out.insert("shift".into(), json!(true));
                let drawn = sim.world.non_actor_created().any(|(id, state)| {
                    state.base == dropped
                        && nvf_play::activate::drawn(
                            sim,
                            world.get_resource::<nvf_play::script::ScriptState>(),
                            id.0,
                        )
                });
                out.insert("drawn".into(), json!(drawn));
            }
        }
        if let (Some(preview), Some(rt)) = (
            &self.preview,
            world.get_resource::<crate::oblivion_magic::OblivionMagicRuntime>(),
        ) {
            if let Some((_, p)) = rt
                .custom_potions
                .iter()
                .find(|(k, _)| !self.potions.contains(k) && inv.count(**k) > 0)
            {
                let actual: Effects = p
                    .effects
                    .iter()
                    .map(|e| (e.effect_sig, e.magnitude, e.duration))
                    .collect();
                out.insert(
                    "effects_equal".into(),
                    json!(!preview.is_empty() && *preview == actual),
                );
            }
        }
    }
}
fn preview(world: &World) -> Option<Effects> {
    let Modal::Alchemy(m) = world
        .get_resource::<OblivionSubmenuOverlay>()?
        .active
        .as_ref()?
    else {
        return None;
    };
    let sim = world.get_resource::<SimState>()?;
    let magic = &world.get_resource::<OblivionMenuCache>()?.magic;
    let actor = world
        .get_resource::<nvf_play::script::ScriptState>()?
        .rt
        .as_ref()?
        .game
        .player
        .oblivion
        .as_ref()?;
    let inputs = m
        .slots
        .iter()
        .flatten()
        .map(|(id, _)| magic.ingredients.get(id))
        .collect::<Option<Vec<_>>>()?;
    let loadout = collect_apparatus_loadout(sim, magic);
    let crafted =
        fnv_game::oblivion_magic::preview_craft_alchemy(actor, &inputs, &loadout, magic).ok()?;
    Some(
        crafted
            .effects
            .iter()
            .map(|e| {
                (
                    e.effect_sig,
                    e.magnitude.round().max(1.) as u32,
                    e.duration.round().max(0.) as u32,
                )
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_row_cannot_generate_a_click() {
        let mut world = World::new();
        assert!(!button::<crate::oblivion_menu::inventory::InvRowButton>(
            &mut world,
            |_| true
        ));
    }

    #[test]
    fn scroll_drives_known_column_before_confirming_effect() {
        let forward = Act::ScrollList {
            column: 0,
            delta: 1,
        };
        let added = Act::ScrollList {
            column: 1,
            delta: 1,
        };
        let ticks: Vec<_> = (1..=36)
            .filter(|&t| wanted("effect_scroll", t, &forward))
            .collect();
        assert!(ticks.len() > 6);
        assert!(ticks.iter().all(|&t| !wanted("effect_scroll", t, &added)));
        assert!(wanted("effect_scroll", 32, &Act::AltarConfigOk));
        assert!(!wanted("effect_scroll", 32, &Act::AltarCreate));
    }
}
