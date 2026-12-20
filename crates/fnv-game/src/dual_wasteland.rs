//! Native TTW dual-wasteland Character Passport export, application, cross-game perk
//! mapping, cross-wasteland companions, and portable item projection into
//! `fnv_sim::FormStore` + `GameData` (`docs/design/native-ttw.md`) [design].

use crate::actor_values as av;
use crate::aid::RAD_LEVEL;
use crate::chargen::Look;
use crate::data::{ActorDef, GameData};
use crate::functions::actor;
use crate::game::Game;
use fnv_install::{DualRuleset, GameKind};
use fnv_save::{
    default_arrival, is_cross_game_companion_ref, is_cross_game_form, CharacterPassport,
    CrossGameCompanionBinding, CrossGameItemBinding, PortableArmorData, PortableCompanion,
    PortableItem, PortableItemKind, PortablePerk, PortableWeaponData, ReturningCompanion,
    CROSS_GAME_COMPANION_BASE, CROSS_GAME_COMPANION_END, CROSS_GAME_COMPANION_REF_BASE,
    CROSS_GAME_COMPANION_REF_END, CROSS_GAME_FORM_BASE, CROSS_GAME_FORM_END,
};
use fnv_sim::forms::{ActorBase, ArmorClass, BaseData, BaseForm, Item, ItemKind, WeaponTraits};
use fnv_sim::inventory::Extra;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Bottle Caps FormID (`Caps001`) shared by both Fallout 3 and Fallout: New Vegas.
pub const CAPS_FORM: FormId = FormId(0x0000_000F);

/// Optional visual model & actor appearance info looked up from
/// `fnv_actor::records::ActorForms` when exporting items or companions into a
/// [`CharacterPassport`].
#[derive(Debug, Clone, Default)]
pub struct PortableModelInfo {
    pub weapon_model: Option<String>,
    pub weapon_first_person_model: Option<String>,
    pub weapon_anim_type: Option<String>,
    pub weapon_hand_grip: Option<u8>,
    pub weapon_clip_size: u8,
    pub armor_worn_male: Option<String>,
    pub armor_worn_female: Option<String>,
    /// Companion `NPC_`/`CREA` skeleton NIF path (`meshes\...`).
    pub actor_skeleton: Option<String>,
    /// Creature `NIFZ` body-part mesh names.
    pub creature_models: Vec<String>,
    /// Creature `KFFZ` extra animation names.
    pub creature_anims: Vec<String>,
    pub creature_kind: Option<String>,
    pub actor_base_scale: Option<f64>,
    pub npc_look: Option<PortableLook>,
}

/// EditorID-keyed portable representation of [`Look`] so FaceGen, hair, eyes, and head
/// parts survive transfer between `Fallout3.esm` and `FalloutNV.esm`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortableLook {
    pub race_edid: Option<String>,
    pub female: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_edid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hair_color: Option<[u8; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eyes_edid: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub head_part_edids: Vec<String>,
    #[serde(default)]
    pub fggs: Vec<f32>,
    #[serde(default)]
    pub fgga: Vec<f32>,
    #[serde(default)]
    pub fgts: Vec<f32>,
}

/// Outcome of applying a [`CharacterPassport`] onto the destination wasteland's [`Game`].
#[derive(Debug, Clone, Default)]
pub struct PassportApplyResult {
    pub applied_native_items: usize,
    pub cross_game_bindings: Vec<CrossGameItemBinding>,
    pub restored_native_companions: usize,
    pub cross_game_companions: Vec<CrossGameCompanionBinding>,
    pub mapped_perks: usize,
    pub deferred_perks: usize,
    pub caps: i32,
}

pub fn portable_kind_from_item(kind: ItemKind) -> PortableItemKind {
    match kind {
        ItemKind::Weapon => PortableItemKind::Weapon,
        ItemKind::Armor => PortableItemKind::Armor,
        ItemKind::Ammo => PortableItemKind::Ammo,
        ItemKind::Aid => PortableItemKind::Aid,
        ItemKind::Book => PortableItemKind::Book,
        ItemKind::Key => PortableItemKind::Key,
        ItemKind::Misc => PortableItemKind::Misc,
        ItemKind::Note => PortableItemKind::Note,
        ItemKind::Light => PortableItemKind::Light,
        ItemKind::ItemMod => PortableItemKind::ItemMod,
        ItemKind::CasinoChip => PortableItemKind::CasinoChip,
        ItemKind::CaravanCard => PortableItemKind::CaravanCard,
        ItemKind::CaravanMoney => PortableItemKind::CaravanMoney,
    }
}

pub fn item_kind_from_portable(kind: PortableItemKind) -> ItemKind {
    match kind {
        PortableItemKind::Weapon => ItemKind::Weapon,
        PortableItemKind::Armor => ItemKind::Armor,
        PortableItemKind::Ammo => ItemKind::Ammo,
        PortableItemKind::Aid => ItemKind::Aid,
        PortableItemKind::Book => ItemKind::Book,
        PortableItemKind::Key => ItemKind::Key,
        PortableItemKind::Misc => ItemKind::Misc,
        PortableItemKind::Note => ItemKind::Note,
        PortableItemKind::Light => ItemKind::Light,
        PortableItemKind::ItemMod => ItemKind::ItemMod,
        PortableItemKind::CasinoChip => ItemKind::CasinoChip,
        PortableItemKind::CaravanCard => ItemKind::CaravanCard,
        PortableItemKind::CaravanMoney => ItemKind::CaravanMoney,
    }
}

fn armor_class_to_u8(class: ArmorClass) -> u8 {
    match class {
        ArmorClass::Light => 0,
        ArmorClass::Medium => 1,
        ArmorClass::Heavy => 2,
    }
}

fn armor_class_from_u8(raw: u8) -> ArmorClass {
    match raw {
        1 => ArmorClass::Medium,
        2 => ArmorClass::Heavy,
        _ => ArmorClass::Light,
    }
}

/// Cross-game EditorID alias table for perks whose EditorIDs differ between Fallout 3 and
/// Fallout: New Vegas [design]. Direct case-insensitive EditorID matches are always tried
/// first before consulting this table.
pub fn perk_alias_candidates(edid: &str) -> &'static [&'static str] {
    match edid.to_ascii_lowercase().as_str() {
        "daddyboy" | "daddysboy" | "daddygirl" | "daddysgirl" => &["Educated"],
        "gunnut" => &["Commando", "Gunslinger"],
        "littleleaguer" => &["SuperSlam", "PiercingStrike"],
        "thief" => &["SilentRunning", "LightStep"],
        "scoundrel" => &["TerrifyingPresence", "Comprehension"],
        "sizematters" => &["Heavyweight", "StrongBack"],
        "cyborg" => &["Toughness", "AdamantiumSkeleton"],
        "contractkiller" | "lawbringer" => &["FortuneFinder"],
        "impartialmediation" => &["Comprehension"],
        "puppies" => &["FerociousLoyalty"],
        "almostperfect" => &["IntenseTraining"],
        "heavyweight" => &["SizeMatters", "StrongBack"],
        "ferociousloyalty" => &["Puppies"],
        _ => &[],
    }
}

fn resolve_perk_in_data(data: &GameData, perk: &PortablePerk, dest_kind: GameKind) -> Option<FormId> {
    if perk.origin == dest_kind {
        let orig = FormId(perk.origin_form_id);
        if data.sig(orig) == Some(*b"PERK") {
            return Some(orig);
        }
    }
    if !perk.edid.is_empty() {
        if let Some(id) = data.by_edid(&perk.edid) {
            if data.sig(id) == Some(*b"PERK") {
                return Some(id);
            }
        }
        for alias in perk_alias_candidates(&perk.edid) {
            if let Some(id) = data.by_edid(alias) {
                if data.sig(id) == Some(*b"PERK") {
                    return Some(id);
                }
            }
        }
    }
    None
}

/// Convert a [`PortableItem`] into an `fnv_sim::forms::BaseForm` for registration in the
/// destination wasteland's [`fnv_sim::FormStore`].
pub fn build_sim_base_form(fid: FormId, item: &PortableItem, data: &GameData) -> BaseForm {
    let kind = item_kind_from_portable(item.kind);
    let mut sim_item = Item::minimal(kind, item.value, item.weight);
    sim_item.health = item.health;
    sim_item.icon = item.icon.clone();
    if let Some(ref w) = item.weapon {
        sim_item.weapon_damage = Some(w.damage as f32);
        sim_item.drawable = w.model.is_some();
        let ammo = w.ammo_edid.as_deref().and_then(|e| data.by_edid(e));
        let projectile = w.projectile_edid.as_deref().and_then(|e| data.by_edid(e));
        sim_item.projectile = projectile;
        sim_item.weapon_traits = Some(WeaponTraits {
            skill: w.skill,
            automatic: w.automatic,
            fire_rate: w.fire_rate,
            shots_per_sec: w.shots_per_sec,
            attack_mult: w.attack_mult,
            ammo,
            max_range: w.max_range,
            range_fixed: false,
            projectile_range: 0.0,
            blast: 0.0,
            flame: false,
            mods: [None; 3],
        });
    }
    if let Some(ref a) = item.armor {
        sim_item.slots = Some(a.slots);
        sim_item.armor_dr = Some(a.dr);
        sim_item.armor_dt = Some(a.dt);
        sim_item.armor_class = armor_class_from_u8(a.armor_class);
        sim_item.power_armor = a.power_armor;
        sim_item.modulates_voice = a.modulates_voice;
    }
    BaseForm {
        id: fid,
        sig: item.kind.record_sig(),
        edid: (!item.edid.is_empty()).then(|| item.edid.clone()),
        name: item.name.clone(),
        script: None,
        prompt: None,
        voice_filter: false,
        data: BaseData::Item(sim_item),
    }
}

/// Register a cross-game portable item into `FormStore` and `GameData` runtime overlays.
pub fn register_cross_game_sim_and_meta(g: &Game, binding: &CrossGameItemBinding) {
    let fid = FormId(binding.form_id);
    let base = build_sim_base_form(fid, &binding.item, g.data);
    let sig = base.sig;
    let edid = base.edid.clone();
    let name = base.name.clone();
    g.world.forms.upsert_runtime_base(base);
    g.data.upsert_runtime_form_meta(fid, sig, edid, name, None);
}

/// Register a cross-wasteland companion base form (`NPC_` or `CREA`) into `FormStore` and
/// `GameData` runtime overlays so its world reference can be spawned, targeted, and
/// commanded natively in the destination wasteland.
pub fn register_cross_game_companion_sim_and_meta(g: &Game, binding: &CrossGameCompanionBinding) {
    let base_fid = FormId(binding.base_form_id);
    let c = &binding.companion;
    let sig = if c.is_creature { *b"CREA" } else { *b"NPC_" };
    let base = BaseForm {
        id: base_fid,
        sig,
        edid: (!c.edid.is_empty()).then(|| c.edid.clone()),
        name: Some(c.name.clone()),
        script: None,
        prompt: None,
        voice_filter: false,
        data: BaseData::Actor(ActorBase {
            entries: Vec::new(),
            attributes: (!c.is_creature).then_some(c.special),
        }),
    };
    let mut def = ActorDef {
        sig,
        female: c.female,
        essential: c.essential,
        base_health: c.base_health.round().max(50.0) as i64,
        level_raw: i64::from(c.level.max(1)),
        ..ActorDef::default()
    };
    if let Some(ref race_edid) = c.race_edid {
        def.race = g.data.by_edid(race_edid);
    }
    if !c.is_creature && def.race.is_none() {
        def.race = g.data.by_edid("Caucasian");
    }
    g.world.forms.upsert_runtime_base(base);
    g.data.upsert_runtime_form_meta(
        base_fid,
        sig,
        (!c.edid.is_empty()).then(|| c.edid.clone()),
        Some(c.name.clone()),
        Some(def),
    );
}

fn export_inventory_items(
    g: &Game,
    holder: FormId,
    origin: GameKind,
    skip_caps: bool,
    cross_by_id: &BTreeMap<u32, &PortableItem>,
    model_lookup: &impl Fn(FormId) -> PortableModelInfo,
) -> (i32, Vec<PortableItem>) {
    let mut caps = 0;
    let mut items = Vec::new();
    let Some(inv) = g.world.peek(holder).and_then(|r| r.inventory.as_ref()) else {
        return (caps, items);
    };
    if skip_caps {
        caps = inv.count(CAPS_FORM);
    }
    for (item_id, extra, count) in inv.groups() {
        if count <= 0 || extra.live || (skip_caps && item_id == CAPS_FORM) {
            continue;
        }
        if is_cross_game_form(item_id.0) {
            if let Some(orig) = cross_by_id.get(&item_id.0) {
                let mut carried = (*orig).clone();
                carried.count = count;
                carried.condition = extra.condition;
                carried.mods = extra.mods;
                carried.equipped = extra.equipped;
                items.push(carried);
                continue;
            }
        }
        let Some(base) = g.world.forms.get(item_id) else {
            continue;
        };
        let BaseData::Item(ref sim_item) = base.data else {
            continue;
        };
        if sim_item.non_playable_biped() {
            continue;
        }
        let edid = base
            .edid
            .clone()
            .or_else(|| g.data.edid_of.get(&item_id).cloned())
            .unwrap_or_else(|| format!("Form{:08X}", item_id.0));
        let name = base
            .name
            .clone()
            .or_else(|| g.data.full_names.get(&item_id).cloned());
        let models = model_lookup(item_id);
        let weapon = (sim_item.kind == ItemKind::Weapon).then(|| {
            let wt = sim_item.weapon_traits.unwrap_or_default();
            PortableWeaponData {
                damage: sim_item.weapon_damage.unwrap_or(0.0).round() as i32,
                skill: wt.skill,
                automatic: wt.automatic,
                fire_rate: wt.fire_rate,
                shots_per_sec: wt.shots_per_sec,
                attack_mult: if wt.attack_mult > 0.0 { wt.attack_mult } else { 1.0 },
                max_range: wt.max_range,
                clip_size: models.weapon_clip_size,
                anim_type: models.weapon_anim_type.clone(),
                ammo_edid: wt.ammo.and_then(|id| g.data.edid_of.get(&id).cloned()),
                projectile_edid: sim_item
                    .projectile
                    .and_then(|id| g.data.edid_of.get(&id).cloned()),
                model: models.weapon_model.clone(),
                first_person_model: models.weapon_first_person_model.clone(),
                hand_grip: models.weapon_hand_grip,
            }
        });
        let armor = (sim_item.kind == ItemKind::Armor).then(|| PortableArmorData {
            dr: sim_item.armor_dr.unwrap_or(0.0),
            dt: sim_item.armor_dt.unwrap_or(0.0),
            slots: sim_item.slots.unwrap_or(0),
            armor_class: armor_class_to_u8(sim_item.armor_class),
            power_armor: sim_item.power_armor,
            modulates_voice: sim_item.modulates_voice,
            worn_male: models.armor_worn_male.clone(),
            worn_female: models.armor_worn_female.clone(),
        });
        items.push(PortableItem {
            origin,
            origin_form_id: item_id.0,
            edid,
            name,
            kind: portable_kind_from_item(sim_item.kind),
            count,
            condition: extra.condition,
            mods: extra.mods,
            equipped: extra.equipped,
            value: sim_item.value,
            weight: sim_item.weight,
            health: sim_item.health,
            icon: sim_item.icon.clone(),
            weapon,
            armor,
        });
    }
    (caps, items)
}

/// Export the live player state AND active companions into a [`CharacterPassport`] ready
/// to transfer to `destination`.
///
/// Preserves ALL 14 skills (both `Big Guns` [AV 33] and `Survival` [AV 44]), perks
/// (native + deferred foreign perks), caps, Hardcore state, appearance/FaceGen, carried
/// items, and active companions (Dogmeat, Fawkes, Charon, Boone, ED-E, etc.).
#[allow(clippy::too_many_arguments)]
pub fn export_passport(
    g: &mut Game,
    playthrough_id: &str,
    destination: GameKind,
    ruleset: DualRuleset,
    play_seconds: f64,
    train_travel_days: f32,
    active_cross_game: &[CrossGameItemBinding],
    active_cross_companions: &[CrossGameCompanionBinding],
    model_lookup: impl Fn(FormId) -> PortableModelInfo,
) -> CharacterPassport {
    let origin = g.data.game_kind();
    let mut passport = CharacterPassport::new(playthrough_id, origin, destination, ruleset);
    passport.play_seconds = play_seconds;
    passport.train_travel_days = train_travel_days;
    passport.arrival = Some(default_arrival(destination));
    passport.name = g.player.name.clone();
    passport.female = g.player.female;
    passport.hardcore = g.player.hardcore;
    passport.level = g.player.level.unwrap_or_else(|| g.world.config().player_level as i32);
    passport.xp = g.player.xp;
    passport.karma = actor::actor_value(g, FormId::PLAYER_REF, av::KARMA).unwrap_or(0.0);
    passport.power_armor_training = g.player.power_armor;

    // Race EditorID + portable FaceGen Look.
    let race_id = g.player.look.as_ref().map(|l| l.race).or(g.player.race);
    passport.race_edid = race_id.and_then(|id| g.data.edid_of.get(&id).cloned());
    if let Some(ref look) = g.player.look {
        let portable_look = PortableLook {
            race_edid: g.data.edid_of.get(&look.race).cloned(),
            female: look.female,
            hair_edid: look.hair.and_then(|id| g.data.edid_of.get(&id).cloned()),
            hair_color: look.hair_color,
            eyes_edid: look.eyes.and_then(|id| g.data.edid_of.get(&id).cloned()),
            head_part_edids: look
                .head_parts
                .iter()
                .filter_map(|id| g.data.edid_of.get(id).cloned())
                .collect(),
            fggs: look.fggs.clone(),
            fgga: look.fgga.clone(),
            fgts: look.fgts.clone(),
        };
        passport.look = serde_json::to_value(portable_look).ok();
    }

    // S.P.E.C.I.A.L. (Strength..=Luck).
    for (i, code) in av::SPECIALS.enumerate() {
        let val = actor::actor_value_base(g, FormId::PLAYER_REF, code).round().clamp(1.0, 10.0) as u8;
        passport.special[i] = val;
    }

    // Health damage & radiation level.
    passport.health_damage = g
        .extra
        .get(&FormId::PLAYER_REF)
        .and_then(|e| e.av_damage.get(&av::HEALTH).copied())
        .unwrap_or(0.0);
    passport.rads = actor::actor_value(g, FormId::PLAYER_REF, RAD_LEVEL).unwrap_or(0.0);

    // ALL 14 skills (explicitly retaining BOTH Big Guns [33] and Survival [44]).
    for code in av::SKILLS {
        if let Some(&pts) = g.player.skill_points.get(&code) {
            if pts.abs() > 1e-9 {
                passport.skill_points.insert(code, pts);
            }
        }
        if let Some(&perm) = g
            .extra
            .get(&FormId::PLAYER_REF)
            .and_then(|e| e.av_permanent.get(&code))
        {
            if perm.abs() > 1e-9 {
                passport.skill_permanent.insert(code, perm);
            }
        }
        if g.player.tag_skills.contains(&code) {
            passport.tag_skills.insert(code);
        }
    }

    // Perks: native perks + any foreign perks held from the other wasteland.
    let mut seen_perks: BTreeSet<(GameKind, u32)> = BTreeSet::new();
    for (&perk_id, &rank) in &g.player.perks {
        let edid = g.data.edid_of.get(&perk_id).cloned().unwrap_or_default();
        seen_perks.insert((origin, perk_id.0));
        passport.perks.push(PortablePerk {
            origin,
            origin_form_id: perk_id.0,
            edid,
            rank,
        });
    }
    for fp in &g.player.foreign_perks {
        if seen_perks.insert((fp.origin, fp.origin_form_id)) {
            passport.perks.push(fp.clone());
        }
    }

    // Caps + player carried inventory.
    let cross_by_id: BTreeMap<u32, &PortableItem> = active_cross_game
        .iter()
        .map(|b| (b.form_id, &b.item))
        .collect();
    let (caps, player_items) = export_inventory_items(g, FormId::PLAYER_REF, origin, true, &cross_by_id, &model_lookup);
    passport.caps = caps;
    passport.items = player_items;

    // Active companions (teammates) traversing WITH the player!
    let cross_comp_by_ref: BTreeMap<u32, &PortableCompanion> = active_cross_companions
        .iter()
        .map(|b| (b.ref_form_id, &b.companion))
        .collect();
    for mate_ref in g.teammates() {
        // Skip co-op puppets (0xFE00_C000..0xFE00_C100).
        if (0xFE00_C000..0xFE00_C100).contains(&mate_ref.0) {
            continue;
        }
        let (_, comp_items) = export_inventory_items(g, mate_ref, origin, false, &cross_by_id, &model_lookup);
        let health_damage = g
            .extra
            .get(&mate_ref)
            .and_then(|e| e.av_damage.get(&av::HEALTH).copied())
            .unwrap_or(0.0);
        // If this teammate is already a cross-wasteland companion, preserve its original
        // origin/ref/base/appearance while refreshing live health & inventory.
        if is_cross_game_companion_ref(mate_ref.0) {
            if let Some(orig) = cross_comp_by_ref.get(&mate_ref.0) {
                let mut updated = (*orig).clone();
                updated.health_damage = health_damage;
                updated.items = comp_items;
                passport.companions.push(updated);
                continue;
            }
        }
        let Some(base_id) = crate::functions::base_of(g, mate_ref) else {
            continue;
        };
        let def = g.data.runtime_actor(base_id);
        let is_creature = def
            .as_ref()
            .map(|d| &d.sig == b"CREA")
            .unwrap_or_else(|| g.data.sig(base_id) == Some(*b"CREA"));
        let edid = g
            .data
            .edid_of
            .get(&base_id)
            .cloned()
            .unwrap_or_else(|| format!("Companion{:08X}", base_id.0));
        let name = g
            .data
            .full_names
            .get(&base_id)
            .cloned()
            .or_else(|| g.world.forms.get(base_id).and_then(|b| b.name.clone()))
            .unwrap_or_else(|| edid.clone());
        let models = model_lookup(base_id);
        let mut special = [5u8; 7];
        if !is_creature {
            for (i, code) in av::SPECIALS.enumerate() {
                special[i] = actor::actor_value_base(g, mate_ref, code).round().clamp(1.0, 10.0) as u8;
            }
        }
        let home_pos = g.world.peek(mate_ref).map(|r| r.pos).unwrap_or([0.0; 3]);
        let home_cell_edid = g
            .world
            .peek(mate_ref)
            .and_then(|r| r.cell)
            .and_then(|cid| g.data.edid_of.get(&cid).cloned());
        passport.companions.push(PortableCompanion {
            origin,
            origin_ref_id: mate_ref.0,
            origin_base_id: base_id.0,
            edid,
            name,
            is_creature,
            female: def.as_ref().is_some_and(|d| d.female),
            race_edid: def.as_ref().and_then(|d| d.race).and_then(|r| g.data.edid_of.get(&r).cloned()),
            skeleton: models.actor_skeleton,
            creature_models: models.creature_models,
            creature_anims: models.creature_anims,
            creature_kind: models.creature_kind,
            base_scale: models.actor_base_scale.unwrap_or(1.0),
            look: models.npc_look.and_then(|l| serde_json::to_value(l).ok()),
            level: def.as_ref().map_or(1, |d| d.level_raw.max(1) as i32),
            base_health: def.as_ref().map_or(150.0, |d| d.base_health.max(50) as f32),
            health_damage,
            essential: def.as_ref().is_some_and(|d| d.essential),
            waiting: false,
            special,
            items: comp_items,
            home_cell_edid,
            home_pos,
        });
    }

    // Learned FO3 Schematics, cross-wasteland challenges & Mojave faction reputations.
    if g.dual_rules().is_some_and(|r| r.unified_crafting) {
        passport.fo3_schematics = crate::dual_crafting::capture_fo3_schematics(g);
    }
    let _ = crate::challenges::export_challenges_to_passport(g, &mut passport);
    let _ = crate::challenges::export_reputations_to_passport(g, &mut passport);

    passport
}

fn allocate_cross_game_id(
    item: &PortableItem,
    existing: &[CrossGameItemBinding],
    allocated: &[CrossGameItemBinding],
) -> Option<u32> {
    let matches_same = |b: &&CrossGameItemBinding| {
        b.item.origin == item.origin
            && b.item.origin_form_id == item.origin_form_id
            && b.item.edid.eq_ignore_ascii_case(&item.edid)
    };
    if let Some(found) = allocated.iter().find(matches_same).or_else(|| existing.iter().find(matches_same)) {
        return Some(found.form_id);
    }
    let used: BTreeSet<u32> = existing
        .iter()
        .chain(allocated.iter())
        .map(|b| b.form_id)
        .collect();
    (CROSS_GAME_FORM_BASE..CROSS_GAME_FORM_END).find(|id| !used.contains(id))
}

fn allocate_cross_game_companion_ids(
    comp: &PortableCompanion,
    existing: &[CrossGameCompanionBinding],
    allocated: &[CrossGameCompanionBinding],
) -> Option<(u32, u32)> {
    let matches_same = |b: &&CrossGameCompanionBinding| {
        b.companion.origin == comp.origin && b.companion.origin_ref_id == comp.origin_ref_id
    };
    if let Some(found) = allocated.iter().find(matches_same).or_else(|| existing.iter().find(matches_same)) {
        return Some((found.base_form_id, found.ref_form_id));
    }
    let used_bases: BTreeSet<u32> = existing
        .iter()
        .chain(allocated.iter())
        .map(|b| b.base_form_id)
        .collect();
    let used_refs: BTreeSet<u32> = existing
        .iter()
        .chain(allocated.iter())
        .map(|b| b.ref_form_id)
        .collect();
    let base = (CROSS_GAME_COMPANION_BASE..CROSS_GAME_COMPANION_END).find(|id| !used_bases.contains(id))?;
    let rf = (CROSS_GAME_COMPANION_REF_BASE..CROSS_GAME_COMPANION_REF_END).find(|id| !used_refs.contains(id))?;
    Some((base, rf))
}

fn resolve_native_item(g: &Game, item: &PortableItem, dest_kind: GameKind) -> Option<FormId> {
    let expected_kind = item_kind_from_portable(item.kind);
    let matches_kind = |fid: FormId| {
        g.world
            .forms
            .get(fid)
            .is_some_and(|b| matches!(&b.data, BaseData::Item(it) if it.kind == expected_kind))
    };
    if item.origin == dest_kind {
        let orig = FormId(item.origin_form_id);
        if matches_kind(orig) {
            return Some(orig);
        }
    }
    if !item.edid.is_empty() {
        if let Some(id) = g.data.by_edid(&item.edid) {
            if matches_kind(id) {
                return Some(id);
            }
        }
    }
    None
}

fn apply_items_to_holder(
    g: &mut Game,
    holder: FormId,
    items: &[PortableItem],
    dest_kind: GameKind,
    existing_cross_game: &[CrossGameItemBinding],
    allocated: &mut Vec<CrossGameItemBinding>,
) -> usize {
    let mut native_count = 0usize;
    let mut to_equip: Vec<FormId> = Vec::new();
    for item in items {
        if item.count <= 0 {
            continue;
        }
        let target_id = if let Some(native_id) = resolve_native_item(g, item, dest_kind) {
            native_count += 1;
            native_id
        } else {
            let Some(alloc_id) = allocate_cross_game_id(item, existing_cross_game, allocated) else {
                continue;
            };
            let binding = CrossGameItemBinding {
                form_id: alloc_id,
                item: item.clone(),
            };
            register_cross_game_sim_and_meta(g, &binding);
            if !allocated.iter().any(|b| b.form_id == alloc_id) {
                allocated.push(binding);
            }
            FormId(alloc_id)
        };
        let extra = Extra {
            condition: item.condition,
            mods: item.mods,
            ..Extra::default()
        };
        let _ = g.world.add_item_extra(holder, target_id, item.count, extra);
        if item.equipped {
            to_equip.push(target_id);
        }
    }
    for eq in to_equip {
        let _ = g.world.equip(holder, eq);
    }
    native_count
}

/// Dismiss a cross-wasteland companion while abroad: clears `teammate`, disables the
/// foreign proxy reference, and produces a [`ReturningCompanion`] record so they await
/// the player back in their home wasteland [design].
pub fn dismiss_cross_game_companion(
    g: &mut Game,
    binding: &CrossGameCompanionBinding,
    active_cross_game: &[CrossGameItemBinding],
    model_lookup: impl Fn(FormId) -> PortableModelInfo,
) -> ReturningCompanion {
    let ref_id = FormId(binding.ref_form_id);
    let cross_by_id: BTreeMap<u32, &PortableItem> = active_cross_game
        .iter()
        .map(|b| (b.form_id, &b.item))
        .collect();
    let (_, items) = export_inventory_items(g, ref_id, g.data.game_kind(), false, &cross_by_id, &model_lookup);
    if let Some(extra) = g.extra.get_mut(&ref_id) {
        extra.teammate = false;
    }
    let _ = g.world.set_enabled(ref_id, false);
    ReturningCompanion {
        origin: binding.companion.origin,
        origin_ref_id: binding.companion.origin_ref_id,
        name: binding.companion.name.clone(),
        home_cell_edid: binding.companion.home_cell_edid.clone(),
        home_pos: Some(binding.companion.home_pos),
        items,
    }
}

/// Apply a [`CharacterPassport`] onto `g`, updating the player's identity, stats, all 14
/// skills, perks, caps, carried items, and spawning/restoring active companions beside
/// the player.
pub fn apply_passport(
    g: &mut Game,
    passport: &CharacterPassport,
    existing_cross_game: &[CrossGameItemBinding],
    existing_cross_companions: &[CrossGameCompanionBinding],
) -> PassportApplyResult {
    let dest_kind = g.data.game_kind();
    let mut result = PassportApplyResult::default();

    g.player.dual_playthrough_id = Some(passport.playthrough_id.clone());
    if passport.name.is_some() {
        g.player.name = passport.name.clone();
    }
    if passport.female.is_some() {
        g.player.female = passport.female;
    }
    if passport.hardcore.is_some() {
        g.player.hardcore = passport.hardcore;
    }
    if let Some(ref race_edid) = passport.race_edid {
        if let Some(race_id) = g.data.by_edid(race_edid) {
            g.player.race = Some(race_id);
        }
    }
    if let Some(ref look_val) = passport.look {
        if let Ok(pl) = serde_json::from_value::<PortableLook>(look_val.clone()) {
            let race = pl
                .race_edid
                .as_deref()
                .and_then(|e| g.data.by_edid(e))
                .or(g.player.race)
                .or_else(|| g.data.by_edid("Caucasian"));
            if let Some(race) = race {
                g.player.look = Some(Look {
                    race,
                    female: pl.female,
                    hair: pl.hair_edid.as_deref().and_then(|e| g.data.by_edid(e)),
                    hair_color: pl.hair_color,
                    eyes: pl.eyes_edid.as_deref().and_then(|e| g.data.by_edid(e)),
                    head_parts: pl
                        .head_part_edids
                        .iter()
                        .filter_map(|e| g.data.by_edid(e))
                        .collect(),
                    fggs: pl.fggs,
                    fgga: pl.fgga,
                    fgts: pl.fgts,
                });
                g.player.female = Some(pl.female);
            }
        }
    }

    g.player.level = Some(passport.level.max(1));
    g.player.xp = passport.xp;
    g.player.power_armor = passport.power_armor_training;
    g.time = g.time.max(passport.play_seconds);

    // Advance GameDaysPassed for cross-country train travel when configured.
    if passport.train_travel_days > 0.0 {
        if let Some(days_id) = g.data.by_edid("GameDaysPassed") {
            let cur = g.world.global(days_id).unwrap_or(0.0);
            let _ = g.world.set_global(days_id, cur + passport.train_travel_days);
        }
    }

    // S.P.E.C.I.A.L.
    for (i, code) in av::SPECIALS.enumerate() {
        let target = f64::from(passport.special[i].clamp(1, 10));
        let now = actor::actor_value_base(g, FormId::PLAYER_REF, code);
        let delta = target - now;
        if delta.abs() > 1e-9 {
            let _ = actor::shift_base(g, FormId::PLAYER_REF, code, delta);
        }
    }

    // Karma, health damage, rads.
    {
        let cur_karma = actor::actor_value(g, FormId::PLAYER_REF, av::KARMA).unwrap_or(0.0);
        let d_karma = passport.karma - cur_karma;
        if d_karma.abs() > 1e-9 {
            let e = g.extra.entry(FormId::PLAYER_REF).or_default();
            *e.av_permanent.entry(av::KARMA).or_insert(0.0) += d_karma;
        }
        let e = g.extra.entry(FormId::PLAYER_REF).or_default();
        if passport.health_damage > 0.0 {
            e.av_damage.insert(av::HEALTH, passport.health_damage);
        } else {
            e.av_damage.remove(&av::HEALTH);
        }
        if passport.rads > 0.0 {
            e.av_permanent.insert(RAD_LEVEL, passport.rads);
        } else {
            e.av_permanent.remove(&RAD_LEVEL);
        }
    }

    // ALL 14 skills (explicitly preserving BOTH Big Guns [33] and Survival [44]).
    g.player.skill_points.clear();
    for (&code, &pts) in &passport.skill_points {
        if av::SKILLS.contains(&code) && pts.abs() > 1e-9 {
            g.player.skill_points.insert(code, pts);
        }
    }
    g.player.tag_skills.clear();
    for &code in &passport.tag_skills {
        if av::SKILLS.contains(&code) {
            g.player.tag_skills.insert(code);
        }
    }
    {
        let e = g.extra.entry(FormId::PLAYER_REF).or_default();
        for code in av::SKILLS {
            e.av_permanent.remove(&code);
        }
        for (&code, &perm) in &passport.skill_permanent {
            if av::SKILLS.contains(&code) && perm.abs() > 1e-9 {
                e.av_permanent.insert(code, perm);
            }
        }
    }

    // Perks (native-mapped + deferred foreign perks).
    g.player.perks.clear();
    g.player.perk_order.clear();
    g.player.foreign_perks.clear();
    for perk in &passport.perks {
        if let Some(dest_id) = resolve_perk_in_data(g.data, perk, dest_kind) {
            let entry = g.player.perks.entry(dest_id).or_insert(0);
            *entry = (*entry).max(perk.rank.max(1));
            if !g.player.perk_order.contains(&dest_id) {
                g.player.perk_order.push(dest_id);
            }
            result.mapped_perks += 1;
        } else {
            g.player.foreign_perks.push(perk.clone());
            result.deferred_perks += 1;
        }
    }

    // Replace player portable inventory & caps cleanly.
    let mut to_remove: Vec<(FormId, i32)> = Vec::new();
    if let Some(inv) = g.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) {
        for (item_id, _extra, count) in inv.groups() {
            if count <= 0 {
                continue;
            }
            if item_id == CAPS_FORM {
                to_remove.push((item_id, count));
                continue;
            }
            let keep = g.world.forms.get(item_id).is_some_and(|b| {
                matches!(&b.data, BaseData::Item(it) if it.non_playable_biped() || it.quest_item)
            });
            if !keep {
                to_remove.push((item_id, count));
            }
        }
    }
    for (item_id, count) in to_remove {
        let _ = g.world.remove_item(FormId::PLAYER_REF, item_id, count);
    }

    if passport.caps > 0 {
        let _ = g.world.add_item(FormId::PLAYER_REF, CAPS_FORM, passport.caps);
    }
    result.caps = passport.caps;

    result.applied_native_items = apply_items_to_holder(
        g,
        FormId::PLAYER_REF,
        &passport.items,
        dest_kind,
        existing_cross_game,
        &mut result.cross_game_bindings,
    );

    // Spawn or re-bind active companions beside the player!
    let (player_cell, player_pos, player_rot) = g
        .world
        .peek(FormId::PLAYER_REF)
        .map(|p| (p.cell, p.pos, p.rot))
        .unwrap_or((None, [0.0; 3], [0.0; 3]));
    for (idx, comp) in passport.companions.iter().enumerate() {
        let angle = (idx as f32 + 1.0) * 1.1;
        let offset_pos = [
            player_pos[0] + angle.cos() * crate::followers::BESIDE,
            player_pos[1] + angle.sin() * crate::followers::BESIDE,
            player_pos[2],
        ];
        // Case A: Returning to companion's home wasteland -> restore real native ref!
        if comp.origin == dest_kind {
            let native_ref = FormId(comp.origin_ref_id);
            if g.world.peek(native_ref).is_some() {
                let _ = g.world.set_enabled(native_ref, true);
                if let Ok(s) = g.world.get(native_ref) {
                    (s.cell, s.pos, s.rot) = (player_cell, offset_pos, player_rot);
                }
                g.note_relocated(native_ref, player_cell, offset_pos);
                let e = g.extra.entry(native_ref).or_default();
                e.teammate = true;
                e.dead = false;
                if comp.health_damage > 0.0 {
                    e.av_damage.insert(av::HEALTH, comp.health_damage);
                } else {
                    e.av_damage.remove(&av::HEALTH);
                }
                // Sync companion inventory cleanly.
                let mut old_items = Vec::new();
                if let Some(inv) = g.world.peek(native_ref).and_then(|r| r.inventory.as_ref()) {
                    for (id, _, n) in inv.groups() {
                        if n > 0 {
                            old_items.push((id, n));
                        }
                    }
                }
                for (id, n) in old_items {
                    let _ = g.world.remove_item(native_ref, id, n);
                }
                let _ = apply_items_to_holder(
                    g,
                    native_ref,
                    &comp.items,
                    dest_kind,
                    existing_cross_game,
                    &mut result.cross_game_bindings,
                );
                result.restored_native_companions += 1;
                continue;
            }
        }
        // Case B: Foreign companion arriving in the opposite wasteland -> project & spawn!
        let Some((base_id, ref_id)) =
            allocate_cross_game_companion_ids(comp, existing_cross_companions, &result.cross_game_companions)
        else {
            continue;
        };
        let binding = CrossGameCompanionBinding {
            base_form_id: base_id,
            ref_form_id: ref_id,
            companion: comp.clone(),
        };
        register_cross_game_companion_sim_and_meta(g, &binding);
        let fid_ref = FormId(ref_id);
        let fid_base = FormId(base_id);
        if g.world.peek(fid_ref).is_none() {
            let _ = g.world.place_as(fid_ref, fid_base, player_cell, offset_pos, player_rot);
        } else {
            let _ = g.world.set_enabled(fid_ref, true);
            if let Ok(s) = g.world.get(fid_ref) {
                (s.cell, s.pos, s.rot) = (player_cell, offset_pos, player_rot);
            }
            g.note_relocated(fid_ref, player_cell, offset_pos);
            // Clear prior carried items before re-applying so repeat visits never duplicate gear.
            let mut old_items = Vec::new();
            if let Some(inv) = g.world.peek(fid_ref).and_then(|r| r.inventory.as_ref()) {
                for (id, _, n) in inv.groups() {
                    if n > 0 {
                        old_items.push((id, n));
                    }
                }
            }
            for (id, n) in old_items {
                let _ = g.world.remove_item(fid_ref, id, n);
            }
        }
        {
            let e = g.extra.entry(fid_ref).or_default();
            e.teammate = true;
            e.dead = false;
            if comp.health_damage > 0.0 {
                e.av_damage.insert(av::HEALTH, comp.health_damage);
            } else {
                e.av_damage.remove(&av::HEALTH);
            }
        }
        let _ = apply_items_to_holder(
            g,
            fid_ref,
            &comp.items,
            dest_kind,
            existing_cross_game,
            &mut result.cross_game_bindings,
        );
        if !result.cross_game_companions.iter().any(|b| b.ref_form_id == ref_id) {
            result.cross_game_companions.push(binding);
        }
    }

    // Disable any stale foreign companion proxies from an older destination save that are
    // no longer travelling with the player in this passport.
    for old in existing_cross_companions {
        let still_active = result
            .cross_game_companions
            .iter()
            .any(|b| b.ref_form_id == old.ref_form_id);
        if !still_active {
            let fid = FormId(old.ref_form_id);
            if let Some(extra) = g.extra.get_mut(&fid) {
                extra.teammate = false;
            }
            let _ = g.world.set_enabled(fid, false);
        }
    }

    // Restore learned FO3 Schematics, cross-wasteland challenges, Mojave reputations &
    // active companion perks (each strictly gated on its own DualWastelandRules toggle).
    if g.dual_rules().is_some_and(|r| r.unified_crafting) {
        crate::dual_crafting::apply_fo3_schematics(g, &passport.fo3_schematics);
    }
    let _ = crate::challenges::import_challenges_from_passport(g, passport);
    let _ = crate::challenges::import_reputations_from_passport(g, passport);
    crate::dual_companions::sync_dual_companion_perks(g);

    result
}

/// Apply queued [`ReturningCompanion`] records (companions dismissed while travelling in
/// the opposite wasteland) upon returning to their home wasteland: clears `teammate`,
/// relocates them to their recorded home marker (if available), and restores their
/// carried inventory cleanly without duplicating items [design].
pub fn apply_returning_companions(
    g: &mut Game<'_>,
    dest_kind: GameKind,
    returning: &[ReturningCompanion],
    existing_cross_game: &[CrossGameItemBinding],
    out_cross_game_bindings: &mut Vec<CrossGameItemBinding>,
) -> usize {
    let mut restored = 0usize;
    for ret in returning {
        if ret.origin != dest_kind {
            continue;
        }
        let native_ref = FormId(ret.origin_ref_id);
        if g.world.peek(native_ref).is_none() {
            continue;
        }
        let _ = g.world.set_enabled(native_ref, true);
        if let Some(home_pos) = ret.home_pos {
            let home_cell = ret
                .home_cell_edid
                .as_deref()
                .and_then(|edid| g.data.by_edid(edid))
                .or_else(|| g.world.peek(native_ref).and_then(|r| r.cell));
            if let Ok(s) = g.world.get(native_ref) {
                (s.cell, s.pos) = (home_cell, home_pos);
            }
            g.note_relocated(native_ref, home_cell, home_pos);
        }
        let e = g.extra.entry(native_ref).or_default();
        e.teammate = false;
        // Replace pre-departure inventory with the items the companion carried when dismissed.
        let mut old_items = Vec::new();
        if let Some(inv) = g.world.peek(native_ref).and_then(|r| r.inventory.as_ref()) {
            for (id, _, n) in inv.groups() {
                if n > 0 {
                    old_items.push((id, n));
                }
            }
        }
        for (id, n) in old_items {
            let _ = g.world.remove_item(native_ref, id, n);
        }
        let _ = apply_items_to_holder(
            g,
            native_ref,
            &ret.items,
            dest_kind,
            existing_cross_game,
            out_cross_game_bindings,
        );
        restored += 1;
    }
    restored
}
