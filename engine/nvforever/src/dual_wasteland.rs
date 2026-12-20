//! Engine-side Native TTW dual-wasteland bridge: syncs cross-game portable weapons,
//! armor, and cross-wasteland companions (NPCs & creatures) into `ActorWorld::actors`
//! so their 3D meshes render natively via the lowest-precedence secondary VFS fallback,
//! and provides `ActorModelLookup` for passport export (`docs/design/native-ttw.md`) [design].

use crate::actors::ActorWorld;
use bevy::prelude::*;
use fnv_actor::records::{Armor, Creature, FaceGen, Npc, Weapon};
use fnv_game::dual_wasteland::{PortableLook, PortableModelInfo};
use fnv_save::{CrossGameCompanionBinding, CrossGameItemBinding, PortableItemKind};
use fnv_sim::FormId;
use nvf_assets::GameData;
use nvf_play::dual_wasteland::{ActorModelLookup, DualWastelandSession};
use nvf_play::script::ScriptState;
use nvf_play::PlaySet;
use std::collections::HashMap;
use std::sync::Arc;

pub struct DualWastelandEnginePlugin;

impl Plugin for DualWastelandEnginePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                install_model_lookup.in_set(PlaySet::Input),
                sync_cross_game_actors.after(PlaySet::Scripts),
            ),
        );
    }
}

/// Snapshot model & appearance info from `ActorWorld::actors` into `ActorModelLookup`
/// once at startup so passport export captures exact NIF/animation/FaceGen paths for
/// carried weapons, armor, and active companions.
fn install_model_lookup(
    mut installed: Local<bool>,
    actor_world: Option<Res<ActorWorld>>,
    combat: Option<Res<nvf_play::combat::Combat>>,
    mut lookup: Option<ResMut<ActorModelLookup>>,
) {
    if *installed {
        return;
    }
    let (Some(aw), Some(combat), Some(lookup)) = (actor_world, combat, lookup.as_deref_mut()) else {
        return;
    };
    *installed = true;
    let mut table: HashMap<u32, PortableModelInfo> = HashMap::new();
    for (&fid, w) in &aw.actors.weapons {
        let clip_size = combat
            .forms
            .weapons
            .get(&fid)
            .map_or(0, |ws| ws.clip_size.min(u32::from(u8::MAX)) as u8);
        table.insert(
            fid.0,
            PortableModelInfo {
                weapon_model: w.model.clone(),
                weapon_first_person_model: w.first_person_model.clone(),
                weapon_anim_type: w.anim_type.clone(),
                weapon_hand_grip: w.grip,
                weapon_clip_size: clip_size,
                ..Default::default()
            },
        );
    }
    for (&fid, a) in &aw.actors.armors {
        table.insert(
            fid.0,
            PortableModelInfo {
                armor_worn_male: a.worn[0].clone(),
                armor_worn_female: a.worn[1].clone(),
                ..Default::default()
            },
        );
    }
    for (&fid, c) in &aw.actors.creatures {
        table.insert(
            fid.0,
            PortableModelInfo {
                actor_skeleton: c.skeleton.clone(),
                creature_models: c.models.clone(),
                creature_anims: c.anims.clone(),
                creature_kind: c.kind.clone(),
                actor_base_scale: c.base_scale,
                ..Default::default()
            },
        );
    }
    for (&fid, npc) in &aw.actors.npcs {
        let race_edid = npc.race.and_then(|r| aw.actors.races.get(&r).and_then(|rc| rc.edid.clone()));
        let hair_edid = npc.hair.and_then(|h| aw.actors.hairs.get(&h).and_then(|hr| hr.edid.clone()));
        let eyes_edid = npc.eyes.and_then(|e| aw.actors.eyes.get(&e).and_then(|ey| ey.edid.clone()));
        let head_part_edids = npc
            .head_parts
            .iter()
            .filter_map(|hp| aw.actors.head_parts.get(hp).and_then(|p| p.edid.clone()))
            .collect();
        let (fggs, fgga, fgts) = match &npc.facegen {
            Some(fg) => (
                fg.fggs.iter().map(|&v| v as f32).collect(),
                fg.fgga.iter().map(|&v| v as f32).collect(),
                fg.fgts.iter().map(|&v| v as f32).collect(),
            ),
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        table.insert(
            fid.0,
            PortableModelInfo {
                actor_skeleton: npc.skeleton.clone(),
                actor_base_scale: npc.height,
                npc_look: Some(PortableLook {
                    race_edid,
                    female: npc.female,
                    hair_edid,
                    hair_color: npc.hair_color,
                    eyes_edid,
                    head_part_edids,
                    fggs,
                    fgga,
                    fgts,
                }),
                ..Default::default()
            },
        );
    }
    let table = Arc::new(table);
    lookup.0 = Some(Arc::new(move |fid: FormId| {
        table.get(&fid.0).cloned().unwrap_or_default()
    }));
}

/// Prefer `crossgame\<path>` when a foreign item's top-level model path exists in the
/// secondary wasteland's archives (so colliding paths like Vault jumpsuits render their
/// authentic origin mesh instead of the host wasteland's mesh) [design].
fn resolve_cross_game_asset_path(raw: Option<&str>, vfs: Option<&fnv_vfs::Vfs>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let Some(vfs) = vfs else {
        return Some(raw.to_string());
    };
    let norm = fnv_vfs::normalize(raw);
    let rel = norm.strip_prefix("meshes\\").unwrap_or(&norm);
    let mesh_norm = format!("meshes\\{rel}");
    let prefixed_full = format!("{}{mesh_norm}", fnv_vfs::CROSS_GAME_PREFIX);
    if vfs.exists(&prefixed_full) {
        if !vfs.exists_in_primary(&mesh_norm) {
            // Non-colliding: resolves directly via secondary fallback without prefixing.
            Some(raw.to_string())
        } else {
            // Colliding path: strip any leading `meshes\` and prefix with `crossgame\` so
            // downstream `mesh_path()` builds `meshes\crossgame\<rel>`, which `Vfs::locate`
            // rewrites to `crossgame\meshes\<rel>` cleanly without duplicating `meshes\`.
            Some(format!("{}{rel}", fnv_vfs::CROSS_GAME_PREFIX))
        }
    } else {
        Some(raw.to_string())
    }
}

fn project_item_to_actors(
    binding: &CrossGameItemBinding,
    aw: &mut ActorWorld,
    vfs: Option<&fnv_vfs::Vfs>,
) {
    let fid = FormId(binding.form_id);
    let item = &binding.item;
    match item.kind {
        PortableItemKind::Weapon => {
            if let Some(ref w) = item.weapon {
                let model = resolve_cross_game_asset_path(w.model.as_deref(), vfs);
                let first_person_model = resolve_cross_game_asset_path(w.first_person_model.as_deref(), vfs);
                aw.actors.weapons.insert(
                    fid,
                    Weapon {
                        edid: (!item.edid.is_empty()).then(|| item.edid.clone()),
                        model,
                        anim_type: w.anim_type.clone(),
                        damage: w.damage,
                        projectile: None,
                        explosion_damage: 0.0,
                        skill: None,
                        embedded: false,
                        non_playable: false,
                        not_for_npcs: false,
                        first_person: None,
                        first_person_model,
                        mod_models: Default::default(),
                        mod_first_person: Default::default(),
                        mod_first_person_models: Default::default(),
                        held_world_model: None,
                        grip: w.hand_grip,
                        hide_backpack: false,
                        addons: Vec::new(),
                    },
                );
            }
        }
        PortableItemKind::Armor => {
            if let Some(ref a) = item.armor {
                let male = resolve_cross_game_asset_path(a.worn_male.as_deref(), vfs);
                let female = resolve_cross_game_asset_path(a.worn_female.as_deref(), vfs);
                aw.actors.armors.insert(
                    fid,
                    Armor {
                        edid: (!item.edid.is_empty()).then(|| item.edid.clone()),
                        slots: a.slots,
                        worn: [male, female],
                        dt: a.dt,
                        dr_raw: (a.dr * 100.0).round() as i32,
                        power_armor: a.power_armor,
                        ragdoll_template: None,
                        addons: Vec::new(),
                    },
                );
            }
        }
        _ => {}
    }
}

fn project_companion_to_actors(
    binding: &CrossGameCompanionBinding,
    aw: &mut ActorWorld,
    script: Option<&ScriptState>,
) {
    let base_fid = FormId(binding.base_form_id);
    let c = &binding.companion;
    if c.is_creature {
        aw.actors.creatures.insert(
            base_fid,
            Creature {
                id: base_fid,
                edid: (!c.edid.is_empty()).then(|| c.edid.clone()),
                template: None,
                template_flags: 0,
                skeleton: c.skeleton.clone(),
                models: c.creature_models.clone(),
                anims: c.creature_anims.clone(),
                base_scale: Some(c.base_scale),
                kind: c.creature_kind.clone(),
            },
        );
    } else {
        let lookup_edid = |edid: &str| {
            script
                .and_then(|s| s.rt.as_ref())
                .and_then(|rt| rt.game.data.by_edid(edid))
        };
        let look = c
            .look
            .as_ref()
            .and_then(|v| serde_json::from_value::<PortableLook>(v.clone()).ok());
        let race = c
            .race_edid
            .as_deref()
            .and_then(lookup_edid)
            .or_else(|| look.as_ref().and_then(|l| l.race_edid.as_deref()).and_then(lookup_edid))
            .or_else(|| lookup_edid("Caucasian"));
        let hair = look.as_ref().and_then(|l| l.hair_edid.as_deref()).and_then(lookup_edid);
        let eyes = look.as_ref().and_then(|l| l.eyes_edid.as_deref()).and_then(lookup_edid);
        let head_parts = look
            .as_ref()
            .map(|l| l.head_part_edids.iter().filter_map(|e| lookup_edid(e)).collect())
            .unwrap_or_default();
        let facegen = look.as_ref().and_then(|l| {
            (!l.fggs.is_empty() || !l.fgga.is_empty() || !l.fgts.is_empty()).then(|| FaceGen {
                fggs: l.fggs.iter().map(|&v| f64::from(v)).collect(),
                fgga: l.fgga.iter().map(|&v| f64::from(v)).collect(),
                fgts: l.fgts.iter().map(|&v| f64::from(v)).collect(),
            })
        });
        aw.actors.npcs.insert(
            base_fid,
            Npc {
                id: base_fid,
                edid: (!c.edid.is_empty()).then(|| c.edid.clone()),
                name: Some(c.name.clone()),
                female: c.female,
                chargen_preset: false,
                template: None,
                template_flags: 0,
                skeleton: c.skeleton.clone(),
                race,
                hair,
                hair_length: None,
                hair_color: look.as_ref().and_then(|l| l.hair_color),
                eyes,
                head_parts,
                facegen,
                height: Some(c.base_scale),
            },
        );
    }
}

/// Drain newly projected cross-game items and cross-wasteland companions into
/// `ActorWorld::actors` so 3D weapon/armor meshes and companion rigs draw natively.
fn sync_cross_game_actors(
    mut session: Option<ResMut<DualWastelandSession>>,
    mut actor_world: Option<ResMut<ActorWorld>>,
    game_data: Option<Res<GameData>>,
    script: Option<Res<ScriptState>>,
) {
    let (Some(session), Some(aw)) = (session.as_deref_mut(), actor_world.as_deref_mut()) else {
        return;
    };
    let vfs = game_data.as_deref().map(|g| g.vfs.as_ref());
    if !session.pending_actor_sync.is_empty() {
        let items = std::mem::take(&mut session.pending_actor_sync);
        for binding in &items {
            project_item_to_actors(binding, aw, vfs);
        }
        info!("dual wasteland: projected {} cross-game item model(s) into ActorWorld", items.len());
    }
    if !session.pending_companion_sync.is_empty() {
        let comps = std::mem::take(&mut session.pending_companion_sync);
        for binding in &comps {
            project_companion_to_actors(binding, aw, script.as_deref());
        }
        info!("dual wasteland: projected {} cross-wasteland companion(s) into ActorWorld", comps.len());
    }
}
