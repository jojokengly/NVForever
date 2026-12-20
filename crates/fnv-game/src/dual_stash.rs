//! Physical Cross-Wasteland Express Shared Dropboxes & `stash.json` persistence for
//! Native TTW (`docs/design/native-ttw.md` §W2-D.5) [design].
//!
//! Deterministic `CONT` base forms strictly inside `fnv_save::RPG_FORM_START..RPG_FORM_END`
//! (`0xFE7D_C301..=0xFE7D_C304`), with dynamic placed `REFR` instances at
//! `0xFF7C_C301..=0xFF7C_C304` (because `fnv_sim::World::place_as` requires `is_dynamic()`
//! `0xFF...` reference IDs, strictly disjoint from `CROSS_GAME_COMPANION_REF_BASE`
//! `0xFF7D_0000..0xFF7E_0000` and `drink_table` `0xFF7F_A000+`):
//! - `0xFE7D_C301` (ref `0xFF7C_C301`): Megaton (`MegatonTown`, beside Craterside Supply)
//! - `0xFE7D_C302` (ref `0xFF7C_C302`): Rivet City (`RCHangar`, Rivet City Market entrance — verified against `Fallout3.esm`)
//! - `0xFE7D_C303` (ref `0xFF7C_C303`): Goodsprings (`Goodsprings`, near `vMojaveExpressBox 0x0014B05F`)
//! - `0xFE7D_C304` (ref `0xFF7C_C304`): Freeside North (`FreesideNorthGate`, beside the Transit Station)
//!
//! Mesh paths verified read-only against FNV/FO3 BSAs:
//! - Primary: `meshes\clutter\nv_mojave-express_dropbox\nv_mojave-express_dropbox.nif`
//! - Fallback: `meshes\architecture\urban\streetdressing\maildropbox01.nif`

use crate::dual_wasteland::{portable_kind_from_item, register_cross_game_sim_and_meta, CAPS_FORM};
use crate::game::Game;
use fnv_install::GameKind;
use fnv_save::{
    is_cross_game_form, read_stash, write_stash, CrossGameItemBinding, CrossWastelandStash,
    PortableArmorData, PortableItem, PortableWeaponData, CROSS_GAME_FORM_BASE,
    CROSS_GAME_FORM_END,
};
use fnv_sim::forms::{ArmorClass, BaseData, BaseForm, Container, ItemKind};
use fnv_sim::inventory::Extra;
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Type alias matching Wave 2 documentation for the persisted stash structure (holds both
/// `caps` and `Vec<PortableItem>`).
pub type SharedStash = CrossWastelandStash;

/// Base `CONT` FormIDs (`0xFE7D_C301..=0xFE7D_C304`) inside `RPG_FORM_START..RPG_FORM_END`.
pub const DROPBOX_MEGATON: FormId = FormId(0xFE7D_C301);
pub const DROPBOX_RIVET_CITY: FormId = FormId(0xFE7D_C302);
pub const DROPBOX_GOODSPRINGS: FormId = FormId(0xFE7D_C303);
pub const DROPBOX_FREESIDE: FormId = FormId(0xFE7D_C304);

/// Dynamic placed `REFR` FormIDs (`0xFF7C_C301..=0xFF7C_C304`) satisfying
/// `FormId::is_dynamic()` for `World::place_as`.
pub const DROPBOX_MEGATON_REF: FormId = FormId(0xFF7C_C301);
pub const DROPBOX_RIVET_CITY_REF: FormId = FormId(0xFF7C_C302);
pub const DROPBOX_GOODSPRINGS_REF: FormId = FormId(0xFF7C_C303);
pub const DROPBOX_FREESIDE_REF: FormId = FormId(0xFF7C_C304);

/// Vanilla Goodsprings Mojave Express Dropbox reference (`FalloutNV.esm`).
pub const VANILLA_MOJAVE_EXPRESS_BOX: FormId = FormId(0x0014_B05F);

/// Primary dropbox mesh (native in FNV, resolved via `crossgame\` VFS in DC).
pub const DROPBOX_MESH_PRIMARY: &str =
    r"meshes\clutter\nv_mojave-express_dropbox\nv_mojave-express_dropbox.nif";
/// Fallback dropbox mesh (native in both FO3 and FNV BSAs).
pub const DROPBOX_MESH_FALLBACK: &str =
    r"meshes\architecture\urban\streetdressing\maildropbox01.nif";

/// Placement descriptor for one physical Cross-Wasteland Express Dropbox.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SharedDropboxSpec {
    /// `CONT` base FormID in `0xFE7D_C301..=0xFE7D_C304`.
    pub base_id: FormId,
    /// Placed dynamic `REFR` FormID in `0xFF7C_C301..=0xFF7C_C304`.
    pub ref_id: FormId,
    pub wasteland: GameKind,
    pub id: &'static str,
    pub name: &'static str,
    pub cell_edid: &'static str,
    pub cell_alias: Option<&'static str>,
    pub anchor_ref: Option<FormId>,
    pub offset: [f32; 3],
    pub fallback_pos: [f32; 3],
    pub anchor_hint: &'static str,
    pub rot_z: f32,
}

/// All 4 physical Cross-Wasteland Express Dropboxes (2 DC, 2 Mojave), anchored to
/// verified ESM landmark references with clear open-ground offsets.
pub const SHARED_DROPBOXES: [SharedDropboxSpec; 4] = [
    SharedDropboxSpec {
        base_id: DROPBOX_MEGATON,
        ref_id: DROPBOX_MEGATON_REF,
        wasteland: GameKind::Fallout3,
        id: "megaton_craterside",
        name: "Cross-Wasteland Express Dropbox (Megaton)",
        cell_edid: "MegatonTown",
        cell_alias: None,
        anchor_ref: Some(FormId(0x0001_FB3A)), // MegatonGateProtectronREF (open plaza)
        offset: [-140.0, 210.0, 0.0],
        fallback_pos: [-3195.1, -20651.6, 12919.1],
        anchor_hint: "Megaton gate plaza near Craterside path",
        rot_z: 0.0,
    },
    SharedDropboxSpec {
        base_id: DROPBOX_RIVET_CITY,
        ref_id: DROPBOX_RIVET_CITY_REF,
        wasteland: GameKind::Fallout3,
        id: "rivet_city_market",
        name: "Cross-Wasteland Express Dropbox (Rivet City Market)",
        cell_edid: "RCHangar",
        cell_alias: None,
        anchor_ref: Some(FormId(0x000C_0CB5)), // RCGuardPostHangar
        offset: [-110.0, 90.0, 0.0],
        fallback_pos: [1928.9, 1942.4, 321.0],
        anchor_hint: "Market entrance",
        rot_z: 0.0,
    },
    SharedDropboxSpec {
        base_id: DROPBOX_GOODSPRINGS,
        ref_id: DROPBOX_GOODSPRINGS_REF,
        wasteland: GameKind::FalloutNV,
        id: "goodsprings_express",
        name: "Cross-Wasteland Express Dropbox (Goodsprings)",
        cell_edid: "Goodsprings",
        cell_alias: None,
        anchor_ref: Some(FormId(0x0010_5A65)), // SignStop01 along main road
        offset: [120.0, 40.0, 0.0],
        fallback_pos: [-71645.1, 2680.1, 8344.6],
        anchor_hint: "near Goodsprings road sign",
        rot_z: 0.0,
    },
    SharedDropboxSpec {
        base_id: DROPBOX_FREESIDE,
        ref_id: DROPBOX_FREESIDE_REF,
        wasteland: GameKind::FalloutNV,
        id: "freeside_transit",
        name: "Cross-Wasteland Express Dropbox (Freeside North)",
        cell_edid: "FreesideNorthBodyguards",
        cell_alias: Some("FreesideNorthWorld"),
        anchor_ref: Some(FormId(0x0012_DE03)), // RRSign beside MetroExtRailsStrait01
        offset: [-80.0, 120.0, 0.0],
        fallback_pos: [6812.5, 4874.5, 1039.2],
        anchor_hint: "beside the Transit Station",
        rot_z: 0.0,
    },
];

/// Returns `true` if `id` is one of the 4 engine-placed Shared Dropboxes (base `CONT`
/// `0xFE7D_C301..=0xFE7D_C304` or placed `REFR` `0xFF7C_C301..=0xFF7C_C304`) or the
/// linked Goodsprings `vMojaveExpressBox`.
pub const fn is_shared_dropbox(id: FormId) -> bool {
    (id.0 >= DROPBOX_MEGATON.0 && id.0 <= DROPBOX_FREESIDE.0)
        || (id.0 >= DROPBOX_MEGATON_REF.0 && id.0 <= DROPBOX_FREESIDE_REF.0)
        || id.0 == VANILLA_MOJAVE_EXPRESS_BOX.0
}

/// Returns the [`SharedDropboxSpec`] for `id` (matches either `base_id` or `ref_id`).
pub fn dropbox_spec(id: FormId) -> Option<&'static SharedDropboxSpec> {
    SHARED_DROPBOXES
        .iter()
        .find(|d| d.ref_id == id || d.base_id == id)
}

/// Ensure the Shared Dropbox base containers and matching placed refs exist in `g`.
///
/// Strictly gated on `g.dual_rules().is_some_and(|r| r.shared_dropboxes)`.
/// Returns the placed `REFR` FormIDs present/placed during this call.
pub fn ensure_shared_dropboxes(g: &mut Game, active_cell: Option<FormId>) -> Vec<FormId> {
    if !g.dual_rules().is_some_and(|r| r.shared_dropboxes) {
        return Vec::new();
    }
    let wasteland = g.game_kind();

    let mut placed = Vec::new();
    for spec in &SHARED_DROPBOXES {
        if spec.wasteland != wasteland {
            continue;
        }
        let target_cell = g
            .data
            .by_edid(spec.cell_edid)
            .or_else(|| spec.cell_alias.and_then(|a| g.data.by_edid(a)));
        let Some(target_cell) = target_cell else {
            continue;
        };
        let is_loaded = active_cell == Some(target_cell) || g.loaded_cells.contains(&target_cell);
        if !is_loaded {
            continue;
        }
        // Register dedicated CONT base form (non-respawning) if not already registered.
        if g.world.forms.get(spec.base_id).is_none() {
            let base_edid = format!("CrossWastelandExpressDropbox_{}", spec.id);
            g.world.forms.upsert_runtime_base(BaseForm {
                id: spec.base_id,
                sig: *b"CONT",
                edid: Some(base_edid.clone()),
                name: Some(spec.name.to_string()),
                script: None,
                prompt: Some("Open".into()),
                voice_filter: false,
                data: BaseData::Container(Container {
                    respawns: false,
                    entries: Vec::new(),
                }),
            });
            g.data.upsert_runtime_form_meta(
                spec.base_id,
                *b"CONT",
                Some(base_edid),
                Some(spec.name.to_string()),
                None,
            );
        }
        if g.world.peek(spec.ref_id).is_some() {
            placed.push(spec.ref_id);
            continue;
        }
        let pos = spec
            .anchor_ref
            .and_then(|aid| g.world.peek(aid).map(|s| s.pos))
            .map(|a| [a[0] + spec.offset[0], a[1] + spec.offset[1], a[2] + spec.offset[2]])
            .unwrap_or(spec.fallback_pos);
        if g.world
            .place_as(spec.ref_id, spec.base_id, Some(target_cell), pos, [0.0, 0.0, spec.rot_z])
            .is_ok()
        {
            g.data.upsert_runtime_form_meta(
                spec.ref_id,
                *b"REFR",
                Some(format!("CrossWastelandDropboxRef_{}", spec.id)),
                Some(spec.name.to_string()),
                None,
            );
            placed.push(spec.ref_id);
        }
    }
    placed
}

/// Load `stash.json` from `path` (returning an empty stash if the file does not exist).
pub fn load_stash(path: &Path) -> Result<SharedStash, String> {
    read_stash(path).map_err(|e| format!("failed to read shared stash {}: {e}", path.display()))
}

/// Atomically persist `stash` to `stash.json` at `path` (write-guarded against original
/// game directories).
pub fn save_stash(path: &Path, stash: &SharedStash) -> Result<(), String> {
    write_stash(path, stash).map_err(|e| format!("failed to write shared stash {}: {e}", path.display()))
}

fn armor_class_to_u8(class: ArmorClass) -> u8 {
    match class {
        ArmorClass::Light => 0,
        ArmorClass::Medium => 1,
        ArmorClass::Heavy => 2,
    }
}

fn clear_container(g: &mut Game, container_ref: FormId) -> Result<(), String> {
    let inv = g
        .world
        .inventory_mut(container_ref)
        .map_err(|e| format!("dropbox {container_ref} has no mutable inventory: {e}"))?;
    let existing: Vec<(FormId, i32)> = inv
        .groups()
        .filter(|(_, _, count)| *count > 0)
        .map(|(id, _, count)| (id, count))
        .collect();
    for (id, count) in existing {
        let _ = inv.take(id, count);
    }
    Ok(())
}

fn next_free_cross_game_id(g: &Game, used: &mut BTreeSet<u32>) -> Result<u32, String> {
    for candidate in CROSS_GAME_FORM_BASE..CROSS_GAME_FORM_END {
        if g.world.forms.get(FormId(candidate)).is_none() && used.insert(candidate) {
            return Ok(candidate);
        }
    }
    Err("cross-game FormID window exhausted while hydrating shared dropbox".into())
}

/// Hydrate a live Container (`container_ref`) from `stash` (`caps` + `items`) before
/// opening the Container Menu.
///
/// Native items map directly to their local FormID; foreign items are projected into
/// `[CROSS_GAME_FORM_BASE, CROSS_GAME_FORM_END)` and registered into `FormStore` /
/// `GameData` overlays so icons, names, weights, and weapon/armor stats display cleanly.
pub fn hydrate_dropbox_container(
    g: &mut Game,
    stash: &SharedStash,
    container_ref: FormId,
) -> Result<Vec<CrossGameItemBinding>, String> {
    clear_container(g, container_ref)?;

    let dest_kind = g.game_kind();
    let mut bindings = Vec::new();
    let mut used_ids: BTreeSet<u32> = g
        .world
        .forms
        .sigs
        .keys()
        .filter(|id| is_cross_game_form(id.0))
        .map(|id| id.0)
        .collect();

    if stash.caps > 0 {
        let _ = g.world.add_item(container_ref, CAPS_FORM, stash.caps);
    }

    for item in &stash.items {
        if item.count <= 0 {
            continue;
        }
        let target_id = if item.origin == dest_kind
            && g.world.forms.get(FormId(item.origin_form_id)).is_some()
        {
            FormId(item.origin_form_id)
        } else if let Some(by_edid) = (!item.edid.is_empty())
            .then(|| g.data.by_edid(&item.edid))
            .flatten()
            .filter(|id| g.world.forms.sig(*id) == Some(item.kind.record_sig()))
        {
            by_edid
        } else {
            let assigned = next_free_cross_game_id(g, &mut used_ids)?;
            let binding = CrossGameItemBinding {
                form_id: assigned,
                item: item.clone(),
            };
            register_cross_game_sim_and_meta(g, &binding);
            bindings.push(binding);
            FormId(assigned)
        };

        let extra = Extra {
            condition: item.condition,
            mods: item.mods,
            equipped: false,
            ..Extra::default()
        };
        g.world
            .add_item_extra(container_ref, target_id, item.count, extra)
            .map_err(|e| format!("failed to insert {target_id} into dropbox {container_ref}: {e}"))?;
    }

    Ok(bindings)
}

/// Flush the live inventory of `container_ref` back into `stash` (both `caps` and
/// `Vec<PortableItem>`) when the Container Menu closes.
pub fn flush_dropbox_container(
    g: &Game,
    stash: &mut SharedStash,
    container_ref: FormId,
    active_cross_game: &[CrossGameItemBinding],
) -> Result<(), String> {
    let inv = g
        .world
        .peek(container_ref)
        .and_then(|r| r.inventory.as_ref())
        .ok_or_else(|| format!("dropbox {container_ref} has no inventory"))?;

    let cross_by_id: BTreeMap<u32, &PortableItem> = active_cross_game
        .iter()
        .map(|b| (b.form_id, &b.item))
        .collect();
    let origin = g.game_kind();

    let mut caps = 0i32;
    let mut items = Vec::new();
    for (item_id, extra, count) in inv.groups() {
        if count <= 0 || extra.live {
            continue;
        }
        if item_id == CAPS_FORM {
            caps = caps.saturating_add(count);
            continue;
        }
        if is_cross_game_form(item_id.0) {
            if let Some(orig) = cross_by_id.get(&item_id.0) {
                let mut saved = (*orig).clone();
                saved.count = count;
                saved.condition = extra.condition;
                saved.mods = extra.mods;
                saved.equipped = false;
                items.push(saved);
                continue;
            }
            tracing::warn!(
                "dual stash: cross-game item {item_id} in dropbox {container_ref} missed active binding table; falling back to form snapshot"
            );
        }
        let Some(base) = g.world.forms.get(item_id) else {
            continue;
        };
        let BaseData::Item(ref sim_item) = base.data else {
            continue;
        };
        let edid = base
            .edid
            .clone()
            .or_else(|| g.data.edid_of.get(&item_id).cloned())
            .unwrap_or_else(|| format!("Form{:08X}", item_id.0));
        let name = base
            .name
            .clone()
            .or_else(|| g.data.full_names.get(&item_id).cloned());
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
                clip_size: 0,
                anim_type: None,
                ammo_edid: wt.ammo.and_then(|id| g.data.edid_of.get(&id).cloned()),
                projectile_edid: sim_item
                    .projectile
                    .and_then(|id| g.data.edid_of.get(&id).cloned()),
                model: None,
                first_person_model: None,
                hand_grip: None,
            }
        });
        let armor = (sim_item.kind == ItemKind::Armor).then(|| PortableArmorData {
            dr: sim_item.armor_dr.unwrap_or(0.0),
            dt: sim_item.armor_dt.unwrap_or(0.0),
            slots: sim_item.slots.unwrap_or(0),
            armor_class: armor_class_to_u8(sim_item.armor_class),
            power_armor: sim_item.power_armor,
            modulates_voice: sim_item.modulates_voice,
            worn_male: None,
            worn_female: None,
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
            equipped: false,
            value: sim_item.value,
            weight: sim_item.weight,
            health: sim_item.health,
            icon: sim_item.icon.clone(),
            weapon,
            armor,
        });
    }

    stash.format = CrossWastelandStash::FORMAT.into();
    stash.caps = caps;
    stash.items = items;
    Ok(())
}

/// Convenience helper: flush `container_ref` into `stash` and atomically write `stash.json`.
pub fn flush_dropbox_to_disk(
    g: &Game,
    stash: &mut SharedStash,
    container_ref: FormId,
    active_cross_game: &[CrossGameItemBinding],
    path: &Path,
) -> Result<(), String> {
    flush_dropbox_container(g, stash, container_ref, active_cross_game)?;
    save_stash(path, stash)
}
