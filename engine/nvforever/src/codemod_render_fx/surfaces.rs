//! [design] Code Mods 0.5 (`phase5::Scene`) model-bound cameras, arbitrary
//! game mesh surface RTT bindings, and direct `ScopeLens` / `LensMount` optic
//! bindings without proxy GLBs.

use bevy::camera::visibility::RenderLayers;
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use nvf_codemods::codemod_p2a::fnv_codemod;
use fnv_codemod::modifiers::OwnerScope;
use fnv_codemod::owned_handles::HandleToken;
use fnv_codemod::phase5::{Binding, BindingKind};
use nvf_assets::nif_material::{
    plain_material, unholed, unprojected, HoledCopy, MaterialOverride, ProjectedCopy,
};
use nvf_assets::nif_surface_blend::{source_material, BlendShape};
use nvf_assets::NifMaterial;
use nvf_codemods::codemod_p3c::Phase3cBridge;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::CodemodRenderFxState;
use crate::codemod_gltf_pbr::CodemodPbrMaterial;

/// Canonicalized binding input so production systems (`Phase3cBridge::scene()`)
/// and unit tests exercise the exact same reconciliation logic.
#[derive(Clone, Debug)]
pub(super) struct BindingInput {
    pub owner: OwnerScope,
    pub camera: HandleToken,
    pub model: u64,
    pub node: u64,
    pub kind: BindingKind,
    pub offset: [f32; 3],
    pub priority: i32,
}

impl BindingInput {
    fn from_binding(b: &Binding) -> Self {
        Self {
            owner: b.owner.clone(),
            camera: b.camera,
            model: b.model,
            node: b.node,
            kind: b.kind,
            offset: b.offset,
            priority: b.priority,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum KindKey {
    Surface,
    Camera,
    Optic,
}

impl KindKey {
    fn to_kind(self) -> BindingKind {
        match self {
            Self::Surface => BindingKind::Surface,
            Self::Camera => BindingKind::Camera,
            Self::Optic => BindingKind::Optic,
        }
    }
}

type BindingSig = (u64, u64, [u32; 3], i32);

fn binding_sig(b: &BindingInput) -> BindingSig {
    (
        b.model,
        b.node,
        [b.offset[0].to_bits(), b.offset[1].to_bits(), b.offset[2].to_bits()],
        b.priority,
    )
}

enum SceneOrigMat {
    Nif {
        orig: Handle<NifMaterial>,
        cloned: Handle<NifMaterial>,
        projected_inserted: bool,
    },
    Standard {
        orig: Handle<StandardMaterial>,
        cloned: Handle<StandardMaterial>,
    },
    Pbr {
        orig: Handle<CodemodPbrMaterial>,
        cloned: Handle<CodemodPbrMaterial>,
    },
}

pub(super) struct SceneSurfaceOriginal {
    material: SceneOrigMat,
    image_id: AssetId<Image>,
    first_person: bool,
    saved_viewmodel: Option<(Option<RenderLayers>, bool)>,
}

pub(super) struct SceneOpticDisc {
    pub disc: Entity,
    pub mount: Entity,
    pub owner: OwnerScope,
    pub cam_token: HandleToken,
    pub image_id: AssetId<Image>,
    pub offset: [f32; 3],
    pub material: Handle<NifMaterial>,
    pub mesh: Handle<Mesh>,
}

#[derive(Default)]
pub(super) struct SceneRenderState {
    pub surface_originals: HashMap<Entity, SceneSurfaceOriginal>,
    pub optic_disc: Option<SceneOpticDisc>,
    pub has_optic_bindings: bool,
    pub optic_ready: bool,
    pub optic_lost: bool,
    pub optic_active: bool,
    pub gated_cameras: HashSet<(OwnerScope, HandleToken)>,
    pub active_optic_cameras: HashSet<(OwnerScope, HandleToken)>,
    pub camera_bound: HashSet<(OwnerScope, HandleToken)>,
    surface_statuses: HashMap<(OwnerScope, HandleToken, KindKey), (BindingSig, bool)>,
    camera_statuses: HashMap<(OwnerScope, HandleToken, KindKey), (BindingSig, bool)>,
}

/// Coordinate vanilla 2D scope suppression across `player_body`, `scope_view`,
/// and `publish_player_view`:
/// - When no `0.5` `Optic` bindings exist, preserves legacy
///   [`Phase3cBridge::suppress_vanilla_scope`].
/// - When `0.5` `Optic` bindings exist, suppresses vanilla only while a valid
///   mount/surface and live camera are ready, falling back to vanilla if lost.
pub(crate) fn vanilla_scope_suppressed(
    bridge: Option<&Phase3cBridge>,
    state: Option<&CodemodRenderFxState>,
) -> bool {
    if let Some(st) = state.filter(|s| s.scene.has_optic_bindings) {
        return !st.scene.optic_lost && st.scene.optic_ready;
    }
    bridge.is_some_and(Phase3cBridge::suppress_vanilla_scope)
}

/// Derive a unit-scale Bevy camera `Transform` from `global` (node local `-Z`
/// forward, `+Y` up) plus `offset` in game-local coordinates (`+x` right,
/// `+y` forward, `+z` up). Returns `None` for non-finite or degenerate matrices.
pub(super) fn safe_node_camera_transform(
    global: &GlobalTransform,
    offset: [f32; 3],
) -> Option<Transform> {
    if !offset.iter().all(|v| v.is_finite()) {
        return None;
    }
    const MIN_SCALE: f32 = 1e-5;
    const MIN_DET: f32 = 1e-12;
    let affine = global.affine();
    let base_pos = Vec3::from(affine.translation);
    if !base_pos.is_finite() {
        return None;
    }
    let m = Mat3::from(affine.matrix3);
    if !m.is_finite() {
        return None;
    }
    let det = m.determinant();
    let sx = m.x_axis.length();
    let sy = m.y_axis.length();
    let sz = m.z_axis.length();
    if !det.is_finite()
        || det.abs() < MIN_DET
        || sx < MIN_SCALE
        || sy < MIN_SCALE
        || sz < MIN_SCALE
    {
        return None;
    }
    let x = m.x_axis / sx;
    let y_ortho = (m.y_axis - x * m.y_axis.dot(x)).try_normalize()?;
    let z = x.cross(y_ortho).try_normalize()?;
    let rot_mat = Mat3::from_cols(x, y_ortho, z);
    let rot = Quat::from_mat3(&rot_mat);
    if !rot.is_finite() || rot.length_squared() < 1e-6 {
        return None;
    }
    let rotation = rot.normalize();
    let local_offset = nvf_play::space::to_bevy(offset);
    let translation = base_pos + rotation * local_offset;
    if !translation.is_finite() {
        return None;
    }
    Some(Transform {
        translation,
        rotation,
        scale: Vec3::ONE,
    })
}

pub(super) fn resolve_live_entity(bits: u64, all_entities: &Query<()>) -> Option<Entity> {
    let entity = Entity::try_from_bits(bits)?;
    all_entities.contains(entity).then_some(entity)
}

type VisNodeQuery<'w, 's> = Query<
    'w,
    's,
    (
        Option<&'static Visibility>,
        Option<&'static ChildOf>,
        Option<&'static InheritedVisibility>,
    ),
>;

pub(super) fn is_entity_hidden(target: Entity, nodes: &VisNodeQuery) -> bool {
    let mut cur = target;
    for _ in 0..32 {
        let Ok((vis, parent, inherited)) = nodes.get(cur) else {
            return false;
        };
        match vis {
            Some(Visibility::Hidden) => return true,
            Some(Visibility::Visible) => return false,
            Some(Visibility::Inherited) => {
                if let Some(p) = parent {
                    cur = p.parent();
                    continue;
                }
                return false;
            }
            None => return inherited.is_some_and(|iv| !iv.get()),
        }
    }
    false
}

type DrawnNifQuery<'w, 's> = Query<
    'w,
    's,
    (
        Option<&'static MeshMaterial3d<NifMaterial>>,
        Option<&'static BlendShape>,
        Option<&'static MaterialOverride>,
        Option<&'static HoledCopy>,
        Option<&'static ProjectedCopy>,
    ),
>;

fn collect_all_surface_meshes(
    root: Entity,
    children_q: &Query<&Children>,
    nif_q: &DrawnNifQuery,
    std_q: &Query<&MeshMaterial3d<StandardMaterial>>,
    pbr_q: &Query<&MeshMaterial3d<CodemodPbrMaterial>>,
) -> Vec<Entity> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        let has_nif = nif_q
            .get(e)
            .is_ok_and(|(m, b, ..)| source_material(m, b).is_some());
        if has_nif || std_q.get(e).is_ok() || pbr_q.get(e).is_ok() {
            out.push(e);
        }
        if let Ok(ch) = children_q.get(e) {
            stack.extend(ch.iter());
        }
    }
    out
}

fn nif_projected_copy(source: &NifMaterial, image: Handle<Image>, first_person: bool) -> NifMaterial {
    let mut copy = source.clone();
    copy.base.base_color = Color::WHITE;
    copy.base.base_color_texture = Some(image);
    copy.base.normal_map_texture = None;
    copy.base.emissive = LinearRgba::BLACK;
    copy.base.emissive_texture = None;
    copy.base.alpha_mode = AlphaMode::Opaque;
    copy.base.unlit = true;
    copy.base.fog_enabled = false;
    nvf_assets::authored::clear_for_unlit_copy(&mut copy);
    if first_person {
        copy.extension.first_person = true;
    }
    copy
}

fn wear_nif(
    commands: &mut Commands,
    entity: Entity,
    material: Handle<NifMaterial>,
    worn: &Handle<NifMaterial>,
    holed: Option<&HoledCopy>,
) {
    match holed.filter(|h| h.copy == *worn) {
        Some(h) => {
            commands.entity(entity).try_insert(HoledCopy {
                source: material,
                copy: h.copy.clone(),
            });
        }
        None => {
            commands.entity(entity).try_insert(MeshMaterial3d(material));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn restore_surface_entity(
    entity: Entity,
    orig: SceneSurfaceOriginal,
    commands: &mut Commands,
    nif_q: &DrawnNifQuery,
    nif_assets: &mut Assets<NifMaterial>,
    std_assets: &mut Assets<StandardMaterial>,
    pbr_assets: Option<&mut Assets<CodemodPbrMaterial>>,
) {
    if let Some((saved_layers, saved_no_shadow)) = orig.saved_viewmodel {
        if let Ok(mut ec) = commands.get_entity(entity) {
            match saved_layers {
                Some(layers) => {
                    ec.insert(layers);
                }
                None => {
                    ec.remove::<RenderLayers>();
                }
            }
            if !saved_no_shadow {
                ec.remove::<NotShadowCaster>();
            }
        }
    }

    match orig.material {
        SceneOrigMat::Nif {
            orig: orig_handle,
            cloned,
            projected_inserted,
        } => {
            if let Ok((m, b, drawing, holed, projected)) = nif_q.get(entity) {
                if let Some(current) = source_material(m, b) {
                    let worn = plain_material(current, drawing);
                    let mark = projected.filter(|p| p.copy == cloned);
                    if unholed(worn, holed).id() == cloned.id() {
                        let restore_to = mark.map_or(orig_handle, |p| p.source.clone());
                        wear_nif(commands, entity, restore_to, worn, holed);
                    }
                    if projected_inserted && mark.is_some() {
                        commands.entity(entity).try_remove::<ProjectedCopy>();
                    }
                }
            }
            nif_assets.remove(cloned.id());
        }
        SceneOrigMat::Standard { orig: orig_handle, cloned } => {
            if let Ok(mut ec) = commands.get_entity(entity) {
                ec.insert(MeshMaterial3d(orig_handle));
            }
            std_assets.remove(cloned.id());
        }
        SceneOrigMat::Pbr { orig: orig_handle, cloned } => {
            if let Ok(mut ec) = commands.get_entity(entity) {
                ec.insert(MeshMaterial3d(orig_handle));
            }
            if let Some(pbr) = pbr_assets {
                pbr.remove(cloned.id());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_or_update_surface(
    entity: Entity,
    image: Handle<Image>,
    first_person: bool,
    commands: &mut Commands,
    surface_originals: &mut HashMap<Entity, SceneSurfaceOriginal>,
    nif_q: &DrawnNifQuery,
    std_q: &Query<&MeshMaterial3d<StandardMaterial>>,
    pbr_q: &Query<&MeshMaterial3d<CodemodPbrMaterial>>,
    viewmodel_q: &Query<(Option<&RenderLayers>, Has<NotShadowCaster>)>,
    nif_assets: &mut Assets<NifMaterial>,
    std_assets: &mut Assets<StandardMaterial>,
    mut pbr_assets: Option<&mut Assets<CodemodPbrMaterial>>,
) {
    let target_image_id = image.id();

    if let Some(existing) = surface_originals.get_mut(&entity) {
        if existing.image_id == target_image_id && existing.first_person == first_person {
            return;
        }
        let updated = match &existing.material {
            SceneOrigMat::Nif { cloned, .. } => {
                let mut ok = false;
                {
                    if let Some(mut mat) = nif_assets.get_mut(cloned) {
                        mat.base.base_color_texture = Some(image.clone());
                        mat.extension.first_person = first_person;
                        ok = true;
                    }
                }
                ok
            }
            SceneOrigMat::Standard { cloned, .. } => {
                let mut ok = false;
                {
                    if let Some(mut mat) = std_assets.get_mut(cloned) {
                        mat.base_color_texture = Some(image.clone());
                        mat.emissive_texture = Some(image.clone());
                        ok = true;
                    }
                }
                ok
            }
            SceneOrigMat::Pbr { cloned, .. } => {
                let mut ok = false;
                if let Some(ref mut pbr) = pbr_assets {
                    if let Some(mut mat) = pbr.get_mut(cloned) {
                        mat.base.base_color_texture = Some(image.clone());
                        mat.base.emissive_texture = Some(image.clone());
                        ok = true;
                    }
                }
                ok
            }
        };
        if updated {
            if first_person && existing.saved_viewmodel.is_none() {
                if let Ok((layers, no_shadow)) = viewmodel_q.get(entity) {
                    existing.saved_viewmodel = Some((layers.cloned(), no_shadow));
                    commands.entity(entity).try_insert((
                        RenderLayers::layer(crate::sky::ARMS_LAYER),
                        NotShadowCaster,
                    ));
                }
            } else if !first_person {
                if let Some((saved_layers, saved_no_shadow)) = existing.saved_viewmodel.take() {
                    if let Ok(mut ec) = commands.get_entity(entity) {
                        match saved_layers {
                            Some(layers) => {
                                ec.insert(layers);
                            }
                            None => {
                                ec.remove::<RenderLayers>();
                            }
                        }
                        if !saved_no_shadow {
                            ec.remove::<NotShadowCaster>();
                        }
                    }
                }
            }
            existing.image_id = target_image_id;
            existing.first_person = first_person;
            return;
        }
        // Fallback: cloned asset disappeared externally; restore and re-snapshot below.
        if let Some(old) = surface_originals.remove(&entity) {
            restore_surface_entity(
                entity,
                old,
                commands,
                nif_q,
                nif_assets,
                std_assets,
                pbr_assets.as_deref_mut(),
            );
        }
    }

    let saved_viewmodel = if first_person {
        viewmodel_q
            .get(entity)
            .ok()
            .map(|(layers, no_shadow)| (layers.cloned(), no_shadow))
    } else {
        None
    };

    if let Ok((m, b, drawing, holed, projected)) = nif_q.get(entity) {
        if let Some(handle) = source_material(m, b) {
            let worn = plain_material(handle, drawing);
            let current_plain = unholed(worn, holed);
            let orig = unprojected(current_plain, projected).clone();
            if let Some(copy) = nif_assets
                .get(&orig)
                .map(|src| nif_projected_copy(src, image.clone(), first_person))
            {
                let cloned = nif_assets.add(copy);
                wear_nif(commands, entity, cloned.clone(), worn, holed);
                commands.entity(entity).try_insert(ProjectedCopy {
                    source: orig.clone(),
                    copy: cloned.clone(),
                });
                if first_person {
                    commands.entity(entity).try_insert((
                        RenderLayers::layer(crate::sky::ARMS_LAYER),
                        NotShadowCaster,
                    ));
                }
                surface_originals.insert(
                    entity,
                    SceneSurfaceOriginal {
                        material: SceneOrigMat::Nif {
                            orig,
                            cloned,
                            projected_inserted: true,
                        },
                        image_id: target_image_id,
                        first_person,
                        saved_viewmodel,
                    },
                );
                return;
            }
        }
    }

    if let Ok(mat_comp) = std_q.get(entity) {
        let orig = mat_comp.0.clone();
        if let Some(mut cloned_mat) = std_assets.get(&orig).cloned() {
            cloned_mat.base_color = Color::WHITE;
            cloned_mat.base_color_texture = Some(image.clone());
            cloned_mat.emissive = if first_person {
                LinearRgba::BLACK
            } else {
                LinearRgba::rgb(0.85, 0.85, 0.85)
            };
            cloned_mat.emissive_texture = (!first_person).then_some(image);
            cloned_mat.unlit = first_person;
            cloned_mat.fog_enabled = !first_person;
            cloned_mat.alpha_mode = AlphaMode::Opaque;
            let cloned = std_assets.add(cloned_mat);
            commands
                .entity(entity)
                .try_insert(MeshMaterial3d(cloned.clone()));
            if first_person {
                commands.entity(entity).try_insert((
                    RenderLayers::layer(crate::sky::ARMS_LAYER),
                    NotShadowCaster,
                ));
            }
            surface_originals.insert(
                entity,
                SceneSurfaceOriginal {
                    material: SceneOrigMat::Standard { orig, cloned },
                    image_id: target_image_id,
                    first_person,
                    saved_viewmodel,
                },
            );
            return;
        }
    }

    if let (Ok(pbr_comp), Some(pbr)) = (pbr_q.get(entity), pbr_assets) {
        let orig = pbr_comp.0.clone();
        if let Some(mut cloned_mat) = pbr.get(&orig).cloned() {
            cloned_mat.base.base_color = Color::WHITE;
            cloned_mat.base.base_color_texture = Some(image.clone());
            cloned_mat.base.emissive = if first_person {
                LinearRgba::BLACK
            } else {
                LinearRgba::rgb(0.85, 0.85, 0.85)
            };
            cloned_mat.base.emissive_texture = (!first_person).then_some(image);
            cloned_mat.base.unlit = first_person;
            cloned_mat.base.fog_enabled = !first_person;
            cloned_mat.base.alpha_mode = AlphaMode::Opaque;
            let cloned = pbr.add(cloned_mat);
            commands
                .entity(entity)
                .try_insert(MeshMaterial3d(cloned.clone()));
            if first_person {
                commands.entity(entity).try_insert((
                    RenderLayers::layer(crate::sky::ARMS_LAYER),
                    NotShadowCaster,
                ));
            }
            surface_originals.insert(
                entity,
                SceneSurfaceOriginal {
                    material: SceneOrigMat::Pbr { orig, cloned },
                    image_id: target_image_id,
                    first_person,
                    saved_viewmodel,
                },
            );
        }
    }
}

fn despawn_optic_disc(
    disc: SceneOpticDisc,
    commands: &mut Commands,
    nif_assets: &mut Assets<NifMaterial>,
    meshes: &mut Assets<Mesh>,
) {
    commands.entity(disc.disc).try_despawn();
    nif_assets.remove(disc.material.id());
    meshes.remove(disc.mesh.id());
}

fn sync_status_map(
    last: &mut HashMap<(OwnerScope, HandleToken, KindKey), (BindingSig, bool)>,
    next: &BTreeMap<(OwnerScope, HandleToken, KindKey), (BindingSig, bool)>,
    mut report: impl FnMut(&OwnerScope, HandleToken, BindingKind, bool),
) {
    last.retain(|k, _| next.contains_key(k));
    for (k, &state) in next {
        if last.get(k).copied() != Some(state) {
            report(&k.0, k.1, k.2.to_kind(), state.1);
            last.insert(k.clone(), state);
        }
    }
}

enum OpticMountTarget {
    LensMount { entity: Entity, radius: f32 },
    Meshes(Vec<Entity>),
}

struct OpticDecision {
    owner: OwnerScope,
    camera: HandleToken,
    image: Handle<Image>,
    offset: [f32; 3],
    target: OpticMountTarget,
    visible: bool,
}

#[derive(Clone, Copy)]
struct OpticGate {
    has_scope: bool,
    is_aiming: bool,
    third_person: bool,
    native_lens_3d: bool,
}

#[allow(clippy::too_many_arguments)]
fn reconcile_scene_surfaces_and_optics(
    bindings: &[BindingInput],
    gate: OpticGate,
    state: &mut CodemodRenderFxState,
    commands: &mut Commands,
    all_entities: &Query<()>,
    children_q: &Query<&Children>,
    vis_q: &VisNodeQuery,
    mounts: &Query<(Entity, &ChildOf, &crate::scope_lens::LensMount)>,
    rtt_originals: &Query<(), With<super::RttOriginal>>,
    nif_q: &DrawnNifQuery,
    std_q: &Query<&MeshMaterial3d<StandardMaterial>>,
    pbr_q: &Query<&MeshMaterial3d<CodemodPbrMaterial>>,
    viewmodel_q: &Query<(Option<&RenderLayers>, Has<NotShadowCaster>)>,
    rtt_cams: &mut Query<&mut Camera, With<super::CodemodRttCamera>>,
    nif_assets: &mut Assets<NifMaterial>,
    std_assets: &mut Assets<StandardMaterial>,
    mut pbr_assets: Option<&mut Assets<CodemodPbrMaterial>>,
    meshes: &mut Assets<Mesh>,
    report_status: impl FnMut(&OwnerScope, HandleToken, BindingKind, bool),
) {
    // 1. Prune despawned surface entities so private material clones never leak.
    let dead_surfaces: Vec<Entity> = state
        .scene
        .surface_originals
        .keys()
        .copied()
        .filter(|&e| !all_entities.contains(e))
        .collect();
    for dead in dead_surfaces {
        if let Some(orig) = state.scene.surface_originals.remove(&dead) {
            match orig.material {
                SceneOrigMat::Nif { cloned, .. } => {
                    nif_assets.remove(cloned.id());
                }
                SceneOrigMat::Standard { cloned, .. } => {
                    std_assets.remove(cloned.id());
                }
                SceneOrigMat::Pbr { cloned, .. } => {
                    if let Some(ref mut pbr) = pbr_assets {
                        pbr.remove(cloned.id());
                    }
                }
            }
        }
    }

    let mut next_statuses: BTreeMap<(OwnerScope, HandleToken, KindKey), (BindingSig, bool)> =
        BTreeMap::new();
    let mut active_surface_cams: HashSet<(OwnerScope, HandleToken)> = HashSet::new();
    let mut optic_cams_seen: HashSet<(OwnerScope, HandleToken)> = HashSet::new();

    // 2. Evaluate BindingKind::Optic (deterministic last valid wins; NO proxy GLB).
    let mut has_optic_bindings = false;
    let mut winning_optic: Option<(OpticDecision, BindingSig)> = None;

    for b in bindings {
        if b.kind != BindingKind::Optic {
            continue;
        }
        let sig = binding_sig(b);
        has_optic_bindings = true;
        optic_cams_seen.insert((b.owner.clone(), b.camera));
        next_statuses.insert((b.owner.clone(), b.camera, KindKey::Optic), (sig, false));

        if gate.native_lens_3d {
            continue;
        }
        let Some(cam_live) = state
            .rtt_cameras
            .get(&(b.owner.clone(), b.camera))
            .filter(|c| c.enabled)
        else {
            continue;
        };
        let Some(model_ent) = resolve_live_entity(b.model, all_entities) else {
            continue;
        };
        let Some(node_ent) = resolve_live_entity(b.node, all_entities) else {
            continue;
        };

        let target = if let Ok((mount_e, _, lens)) = mounts.get(node_ent) {
            Some(OpticMountTarget::LensMount {
                entity: mount_e,
                radius: lens.radius,
            })
        } else {
            let direct_meshes =
                collect_all_surface_meshes(node_ent, children_q, nif_q, std_q, pbr_q);
            if !direct_meshes.is_empty() {
                Some(OpticMountTarget::Meshes(direct_meshes))
            } else if node_ent == model_ent {
                mounts
                    .iter()
                    .find(|(_, parent, _)| parent.parent() == model_ent)
                    .map(|(mount_e, _, lens)| OpticMountTarget::LensMount {
                        entity: mount_e,
                        radius: lens.radius,
                    })
            } else {
                None
            }
        };

        let Some(target) = target else {
            continue;
        };
        let visible = !gate.third_person
            && !is_entity_hidden(model_ent, vis_q)
            && !is_entity_hidden(node_ent, vis_q);
        winning_optic = Some((
            OpticDecision {
                owner: b.owner.clone(),
                camera: b.camera,
                image: cam_live.image.clone(),
                offset: b.offset,
                target,
                visible,
            },
            sig,
        ));
    }

    state.scene.has_optic_bindings = has_optic_bindings;
    state.scene.optic_ready = winning_optic.is_some();
    state.scene.optic_lost =
        has_optic_bindings && gate.has_scope && !gate.native_lens_3d && winning_optic.is_none();

    struct SurfaceWinner {
        owner: OwnerScope,
        camera: HandleToken,
        image: Handle<Image>,
        first_person: bool,
    }
    let mut winning_surfaces: HashMap<Entity, SurfaceWinner> = HashMap::new();
    state.scene.active_optic_cameras.clear();

    // Activate optic disc or direct ScopeLens surface ONLY when has_scope && is_aiming && visible.
    let mut keep_disc = false;
    state.scene.optic_active = false;
    if let Some((opt, opt_sig)) = winning_optic {
        if gate.has_scope && gate.is_aiming && opt.visible {
            state.scene.optic_active = true;
            state
                .scene
                .active_optic_cameras
                .insert((opt.owner.clone(), opt.camera));
            next_statuses.insert(
                (opt.owner.clone(), opt.camera, KindKey::Optic),
                (opt_sig, true),
            );

            match opt.target {
                OpticMountTarget::LensMount { entity: mount, radius } => {
                    let offset = if opt.offset.iter().all(|v| v.is_finite()) {
                        opt.offset
                    } else {
                        [0.0; 3]
                    };
                    if let Some(ref mut old) = state.scene.optic_disc {
                        if old.mount == mount && all_entities.contains(old.disc) {
                            keep_disc = true;
                            if old.image_id != opt.image.id() {
                                {
                                    if let Some(mut mat) = nif_assets.get_mut(&old.material) {
                                        mat.base.base_color_texture = Some(opt.image.clone());
                                    }
                                }
                                old.image_id = opt.image.id();
                            }
                            if old.offset != offset {
                                commands
                                    .entity(old.disc)
                                    .try_insert(Transform::from_translation(
                                        nvf_play::space::to_bevy(offset),
                                    ));
                                old.offset = offset;
                            }
                            old.owner = opt.owner.clone();
                            old.cam_token = opt.camera;
                        }
                    }
                    if !keep_disc {
                        if let Some(old) = state.scene.optic_disc.take() {
                            despawn_optic_disc(old, commands, nif_assets, meshes);
                        }
                        let mesh = meshes.add(Circle::new(radius));
                        let material = nif_assets.add(super::viewmodel_display(opt.image.clone()));
                        let disc = commands
                            .spawn((
                                Name::new("Code Mod 0.5 optic display"),
                                Mesh3d(mesh.clone()),
                                MeshMaterial3d(material.clone()),
                                Transform::from_translation(nvf_play::space::to_bevy(offset)),
                                Visibility::Inherited,
                                ChildOf(mount),
                                RenderLayers::layer(crate::sky::ARMS_LAYER),
                                NotShadowCaster,
                            ))
                            .id();
                        state.scene.optic_disc = Some(SceneOpticDisc {
                            disc,
                            mount,
                            owner: opt.owner,
                            cam_token: opt.camera,
                            image_id: opt.image.id(),
                            offset,
                            material,
                            mesh,
                        });
                        keep_disc = true;
                    }
                }
                OpticMountTarget::Meshes(entities) => {
                    for e in entities {
                        if !rtt_originals.contains(e) {
                            winning_surfaces.insert(
                                e,
                                SurfaceWinner {
                                    owner: opt.owner.clone(),
                                    camera: opt.camera,
                                    image: opt.image.clone(),
                                    first_person: true,
                                },
                            );
                        }
                    }
                }
            }
        }
    }
    if !keep_disc {
        if let Some(old) = state.scene.optic_disc.take() {
            despawn_optic_disc(old, commands, nif_assets, meshes);
        }
    }

    // 3. Evaluate BindingKind::Surface (deterministic last valid wins).
    let mut surface_bindings: Vec<(OwnerScope, HandleToken, BindingSig, Vec<Entity>, bool)> =
        Vec::new();
    for b in bindings {
        if b.kind != BindingKind::Surface {
            continue;
        }
        let sig = binding_sig(b);
        next_statuses.insert((b.owner.clone(), b.camera, KindKey::Surface), (sig, false));

        let Some(cam_live) = state.rtt_cameras.get(&(b.owner.clone(), b.camera)) else {
            continue;
        };
        let Some(_model_ent) = resolve_live_entity(b.model, all_entities) else {
            continue;
        };
        let Some(node_ent) = resolve_live_entity(b.node, all_entities) else {
            continue;
        };
        let targets = collect_all_surface_meshes(node_ent, children_q, nif_q, std_q, pbr_q);
        if targets.is_empty() {
            continue;
        }
        let mut applied_any = false;
        for e in &targets {
            if rtt_originals.contains(*e) {
                continue;
            }
            if winning_surfaces.get(e).is_some_and(|w| w.first_person) {
                continue;
            }
            winning_surfaces.insert(
                *e,
                SurfaceWinner {
                    owner: b.owner.clone(),
                    camera: b.camera,
                    image: cam_live.image.clone(),
                    first_person: false,
                },
            );
            applied_any = true;
        }
        if applied_any {
            surface_bindings.push((b.owner.clone(), b.camera, sig, targets, cam_live.enabled));
        }
    }

    // Determine which Surface bindings retained >=1 winning entity after last-wins folding.
    for (owner, cam, sig, _targets, enabled) in surface_bindings {
        let won_any = winning_surfaces
            .values()
            .any(|w| !w.first_person && w.owner == owner && w.camera == cam);
        if won_any {
            next_statuses.insert((owner.clone(), cam, KindKey::Surface), (sig, enabled));
            if enabled {
                active_surface_cams.insert((owner, cam));
            }
        }
    }

    // 4. Restore any surface entities no longer claimed by a Surface/Optic winner.
    let to_restore: Vec<Entity> = state
        .scene
        .surface_originals
        .keys()
        .copied()
        .filter(|e| !winning_surfaces.contains_key(e))
        .collect();
    if !to_restore.is_empty() {
        state.materials_dirty = true;
    }
    for entity in to_restore {
        if let Some(orig) = state.scene.surface_originals.remove(&entity) {
            restore_surface_entity(
                entity,
                orig,
                commands,
                nif_q,
                nif_assets,
                std_assets,
                pbr_assets.as_deref_mut(),
            );
        }
    }

    // 5. Apply/update winning surface bindings (never mutating shared original assets).
    for (entity, winner) in winning_surfaces {
        apply_or_update_surface(
            entity,
            winner.image,
            winner.first_person,
            commands,
            &mut state.scene.surface_originals,
            nif_q,
            std_q,
            pbr_q,
            viewmodel_q,
            nif_assets,
            std_assets,
            pbr_assets.as_deref_mut(),
        );
    }

    // 6. Compute gated_cameras: cameras bound ONLY to inactive Optics (not HUD/0.3/Surface).
    let mut non_optic_uses: HashSet<(OwnerScope, HandleToken)> = active_surface_cams;
    for h in state.hud_rtts.values() {
        non_optic_uses.insert((h.cam_owner.clone(), h.cam_token));
    }
    for m in &state.mesh_rtt_bindings {
        non_optic_uses.insert((m.owner.clone(), m.cam_token));
    }
    state.scene.gated_cameras.clear();
    for cam_key in optic_cams_seen {
        if !state.scene.active_optic_cameras.contains(&cam_key)
            && !non_optic_uses.contains(&cam_key)
        {
            state.scene.gated_cameras.insert(cam_key);
        }
    }

    for (key, live) in &mut state.rtt_cameras {
        if state.scene.gated_cameras.contains(key) {
            live.rendered_once = false;
            live.accum_secs = 0.0;
            if let Ok(mut cam) = rtt_cams.get_mut(live.camera_entity) {
                cam.is_active = false;
            }

        }
    }

    sync_status_map(&mut state.scene.surface_statuses, &next_statuses, report_status);
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn sync_scene_surfaces_and_optics(
    mut commands: Commands,
    bridge: Option<Res<Phase3cBridge>>,
    mut state: ResMut<CodemodRenderFxState>,
    (combat, script, zoom, scope, body, control): (
        Option<Res<nvf_play::combat::Combat>>,
        Option<Res<nvf_play::script::ScriptState>>,
        Option<Res<nvf_play::aim_zoom::AimZoom>>,
        Option<Res<nvf_play::aim_zoom::Scope>>,
        Option<Res<crate::player_body::PlayerBody>>,
        Option<Res<nvf_play::control::PlayerControl>>,
    ),
    (all_entities, children_q, vis_q, mounts, rtt_originals): (
        Query<()>,
        Query<&Children>,
        VisNodeQuery,
        Query<(Entity, &ChildOf, &crate::scope_lens::LensMount)>,
        Query<(), With<super::RttOriginal>>,
    ),
    (nif_q, std_q, pbr_q, viewmodel_q): (
        DrawnNifQuery,
        Query<&MeshMaterial3d<StandardMaterial>>,
        Query<&MeshMaterial3d<CodemodPbrMaterial>>,
        Query<(Option<&RenderLayers>, Has<NotShadowCaster>)>,
    ),
    mut rtt_cams: Query<&mut Camera, With<super::CodemodRttCamera>>,
    (mut nif_assets, mut std_assets, mut pbr_assets, mut meshes): (
        ResMut<Assets<NifMaterial>>,
        ResMut<Assets<StandardMaterial>>,
        Option<ResMut<Assets<CodemodPbrMaterial>>>,
        ResMut<Assets<Mesh>>,
    ),
) {
    let Some(bridge) = bridge else {
        return;
    };
    let scene = bridge.scene();
    let raw_bindings = scene.bindings();
    if raw_bindings.is_empty()
        && state.scene.surface_originals.is_empty()
        && state.scene.optic_disc.is_none()
        && !state.scene.has_optic_bindings
        && state.scene.gated_cameras.is_empty()
        && state.scene.surface_statuses.is_empty()
    {
        return;
    }

    let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    let has_scope = combat.as_deref().map_or_else(
        || scope.as_deref().is_some_and(|s| s.on),
        |c| c.player_weapon_scoped(game),
    );
    let is_aiming = zoom.as_deref().is_some_and(|z| z.aimed)
        || body.as_deref().is_some_and(|b| b.aimed_lens_model().is_some());
    let gate = OpticGate {
        has_scope,
        is_aiming,
        third_person: control.as_deref().is_some_and(|c| c.third_person_view()),
        native_lens_3d: false,
    };
    let inputs: Vec<BindingInput> = raw_bindings.iter().map(BindingInput::from_binding).collect();
    reconcile_scene_surfaces_and_optics(
        &inputs,
        gate,
        &mut state,
        &mut commands,
        &all_entities,
        &children_q,
        &vis_q,
        &mounts,
        &rtt_originals,
        &nif_q,
        &std_q,
        &pbr_q,
        &viewmodel_q,
        &mut rtt_cams,
        &mut nif_assets,
        &mut std_assets,
        pbr_assets.as_deref_mut(),
        &mut meshes,
        |owner, cam, kind, active| scene.set_status(owner, cam, kind, active),
    );
}

type CameraNodes<'w,'s> = Query<'w,'s,(&'static GlobalTransform,Has<crate::scope_lens::LensMount>,Has<crate::codemod_scene::AuthoredPoint>),Without<super::CodemodRttCamera>>;
fn apply_camera_tracking(
    bindings: &[BindingInput],
    state: &mut CodemodRenderFxState,
    all_entities: &Query<()>,
    globals: &CameraNodes,
    rtt_cams: &mut Query<
        (&mut Camera, &mut Transform, &mut GlobalTransform),
        With<super::CodemodRttCamera>,
    >,
    report_status: impl FnMut(&OwnerScope, HandleToken, BindingKind, bool),
) {
    let mut next_statuses: BTreeMap<(OwnerScope, HandleToken, KindKey), (BindingSig, bool)> =
        BTreeMap::new();
    let mut winners: HashMap<(OwnerScope, HandleToken), (Transform, BindingSig)> = HashMap::new();

    for b in bindings {
        if b.kind != BindingKind::Camera {
            continue;
        }
        let sig = binding_sig(b);
        next_statuses.insert((b.owner.clone(), b.camera, KindKey::Camera), (sig, false));

        let key = (b.owner.clone(), b.camera);
        if !state.rtt_cameras.contains_key(&key) {
            continue;
        }
        let Some(_model_ent) = resolve_live_entity(b.model, all_entities) else {
            continue;
        };
        let Some(node_ent) = resolve_live_entity(b.node, all_entities) else {
            continue;
        };
        let Ok((node_global, lens, point)) = globals.get(node_ent) else {
            continue;
        };
        let frame = if lens || point { *node_global } else {
            // Ordinary NIF nodes use +X forward and +Z up. Remap the basis to
            // Bevy camera columns (right, up, back) before applying the offset.
            node_global.mul_transform(Transform::from_rotation(Quat::from_mat3(
                &Mat3::from_cols(Vec3::NEG_Y,Vec3::Z,Vec3::NEG_X))))
        };
        let Some(cam_tf) = safe_node_camera_transform(&frame, b.offset) else {
            continue;
        };
        winners.insert(key, (cam_tf, sig));
    }

    let prev_bound = std::mem::take(&mut state.scene.camera_bound);
    for (key, (cam_tf, sig)) in &winners {
        if let Some(live) = state.rtt_cameras.get(key) {
            if let Ok((mut cam, mut tf, mut gtf)) = rtt_cams.get_mut(live.camera_entity) {
                *tf = *cam_tf;
                *gtf = GlobalTransform::from(*cam_tf);
                if state.scene.gated_cameras.contains(key) {
                    cam.is_active = false;
                }
            }
            next_statuses.insert(
                (key.0.clone(), key.1, KindKey::Camera),
                (*sig, live.enabled),
            );
            state.scene.camera_bound.insert(key.clone());
        }
    }

    // Restore manual_transform when a camera's node binding is removed/lost.
    for old_key in prev_bound {
        if !state.scene.camera_bound.contains(&old_key) {
            if let Some(live) = state.rtt_cameras.get(&old_key) {
                if let Ok((_, mut tf, mut gtf)) = rtt_cams.get_mut(live.camera_entity) {
                    *tf = live.manual_transform;
                    *gtf = GlobalTransform::from(live.manual_transform);
                }
            }
        }
    }

    // Enforce optic gating on any remaining cameras.
    for key in &state.scene.gated_cameras {
        if let Some(live) = state.rtt_cameras.get(key) {
            if let Ok((mut cam, _, _)) = rtt_cams.get_mut(live.camera_entity) {
                cam.is_active = false;
            }
        }
    }

    sync_status_map(&mut state.scene.camera_statuses, &next_statuses, report_status);
}

/// Post-propagate system tracking model-bound RTT cameras (`BindingKind::Camera`)
/// with zero 1-frame transform lag and enforcing optic gating before rendering.
#[allow(clippy::type_complexity)]
pub(super) fn track_scene_cameras(
    bridge: Option<Res<Phase3cBridge>>,
    mut state: ResMut<CodemodRenderFxState>,
    all_entities: Query<()>,
    globals: CameraNodes,
    mut rtt_cams: Query<
        (&mut Camera, &mut Transform, &mut GlobalTransform),
        With<super::CodemodRttCamera>,
    >,
) {
    let Some(bridge) = bridge else {
        return;
    };
    let scene = bridge.scene();
    let raw_bindings = scene.bindings();
    if raw_bindings.is_empty()
        && state.scene.camera_bound.is_empty()
        && state.scene.gated_cameras.is_empty()
        && state.scene.camera_statuses.is_empty()
    {
        return;
    }
    let inputs: Vec<BindingInput> = raw_bindings.iter().map(BindingInput::from_binding).collect();
    apply_camera_tracking(
        &inputs,
        &mut state,
        &all_entities,
        &globals,
        &mut rtt_cams,
        |owner, cam, kind, active| scene.set_status(owner, cam, kind, active),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;
    use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
    use fnv_codemod::phase3c::{
        Phase3cAction, Phase3cCommand, Phase3cHost, RenderCameraSpec,
    };

    fn test_owner(id: &str, gen: u64) -> OwnerScope {
        OwnerScope::new(
            SessionEpoch::FIRST,
            id,
            InstanceGeneration(gen),
            TierKind::Gameplay,
        )
    }

    fn spawn_cam(bridge: &Phase3cBridge, owner: &OwnerScope, tok: u64) -> HandleToken {
        let token = HandleToken::new(tok).unwrap();
        bridge.apply_actions(&[Phase3cAction::Command {
            owner: owner.clone(),
            command: Phase3cCommand::CreateRenderCamera {
                token,
                spec: RenderCameraSpec {
                    camera_key: format!("cam_{tok}"),
                    pos: [1.0, 2.0, 3.0],
                    rot: [0.0, 0.0, 0.0, 1.0],
                    fov_deg: 45.0,
                    width: 256,
                    height: 256,
                    update_hz: 30.0,
                },
            },
        }]);
        token
    }

    fn setup_app() -> (App, Phase3cBridge) {
        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<Assets<Shader>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<NifMaterial>>()
            .init_resource::<Assets<CodemodPbrMaterial>>()
            .init_resource::<CodemodRenderFxState>();
        let bridge = Phase3cBridge::new();
        app.insert_resource(bridge.clone());
        app.add_systems(Update, super::super::sync_render_fx);
        (app, bridge)
    }

    fn run_surfaces(
        app: &mut App,
        inputs: &[BindingInput],
        gate: OpticGate,
        statuses: &mut Vec<(String, u64, BindingKind, bool)>,
    ) {
        let world = app.world_mut();
        #[allow(clippy::type_complexity)]
        let mut sys: SystemState<(
            Commands,
            ResMut<CodemodRenderFxState>,
            (
                Query<()>,
                Query<&Children>,
                VisNodeQuery,
                Query<(Entity, &ChildOf, &crate::scope_lens::LensMount)>,
                Query<(), With<super::super::RttOriginal>>,
            ),
            (
                DrawnNifQuery,
                Query<&MeshMaterial3d<StandardMaterial>>,
                Query<&MeshMaterial3d<CodemodPbrMaterial>>,
                Query<(Option<&RenderLayers>, Has<NotShadowCaster>)>,
            ),
            Query<&mut Camera, With<super::super::CodemodRttCamera>>,
            (
                ResMut<Assets<NifMaterial>>,
                ResMut<Assets<StandardMaterial>>,
                ResMut<Assets<CodemodPbrMaterial>>,
                ResMut<Assets<Mesh>>,
            ),
        )> = SystemState::new(world);

        {
            let (
                mut commands,
                mut state,
                (all_entities, children_q, vis_q, mounts, rtt_originals),
                (nif_q, std_q, pbr_q, viewmodel_q),
                mut rtt_cams,
                (mut nif_assets, mut std_assets, mut pbr_assets, mut meshes),
            ) = sys.get_mut(world).expect("surface test resources");

            reconcile_scene_surfaces_and_optics(
                inputs,
                gate,
                &mut state,
                &mut commands,
                &all_entities,
                &children_q,
                &vis_q,
                &mounts,
                &rtt_originals,
                &nif_q,
                &std_q,
                &pbr_q,
                &viewmodel_q,
                &mut rtt_cams,
                &mut nif_assets,
                &mut std_assets,
                Some(&mut *pbr_assets),
                &mut meshes,
                |owner, cam, kind, active| {
                    statuses.push((owner.mod_id.to_string(), cam.get(), kind, active));
                },
            );
        }
        sys.apply(world);
    }

    fn run_cameras(
        app: &mut App,
        inputs: &[BindingInput],
        statuses: &mut Vec<(String, u64, BindingKind, bool)>,
    ) {
        let world = app.world_mut();
        #[allow(clippy::type_complexity)]
        let mut sys: SystemState<(
            ResMut<CodemodRenderFxState>,
            Query<()>,
            CameraNodes,
            Query<
                (&mut Camera, &mut Transform, &mut GlobalTransform),
                With<super::super::CodemodRttCamera>,
            >,
        )> = SystemState::new(world);

        let (mut state, all_entities, globals, mut rtt_cams) = sys.get_mut(world).expect("surface test resources");
        apply_camera_tracking(
            inputs,
            &mut state,
            &all_entities,
            &globals,
            &mut rtt_cams,
            |owner, cam, kind, active| {
                statuses.push((owner.mod_id.to_string(), cam.get(), kind, active));
            },
        );
    }

    #[test]
    fn node_camera_transform_tracks_neg_z_forward_y_up_with_game_local_offset_and_rejects_degenerate() {
        // Rotated +90 deg about Y: local -Z -> world -X, local +Y -> world +Y, local +X -> world +Z.
        let rot = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let xf = GlobalTransform::from(Transform {
            translation: Vec3::new(10.0, 20.0, 30.0),
            rotation: rot,
            scale: Vec3::new(70.0, 70.0, 70.0),
        });
        // Game-local offset: +2 right (+X), +5 forward (+Y -> Bevy -Z), +3 up (+Z -> Bevy +Y).
        let cam = safe_node_camera_transform(&xf, [2.0, 5.0, 3.0]).unwrap();
        assert_eq!(cam.scale, Vec3::ONE);
        let expected_pos = Vec3::new(10.0, 20.0, 30.0) + rot * Vec3::new(2.0, 3.0, -5.0);
        assert!((cam.translation - expected_pos).length() < 1e-4);
        assert!(((cam.rotation * Vec3::NEG_Z) - (rot * Vec3::NEG_Z)).length() < 1e-4);
        assert!(((cam.rotation * Vec3::Y) - (rot * Vec3::Y)).length() < 1e-4);

        // Zero-scale or NaN matrix safely returns None instead of panicking or emitting NaN.
        let zero = GlobalTransform::from(Transform::from_scale(Vec3::ZERO));
        assert!(safe_node_camera_transform(&zero, [0.0; 3]).is_none());
        let nan = GlobalTransform::from(Transform::from_xyz(f32::NAN, 0.0, 0.0));
        assert!(safe_node_camera_transform(&nan, [0.0; 3]).is_none());
        assert!(safe_node_camera_transform(&xf, [0.0, f32::INFINITY, 0.0]).is_none());
    }

    #[test]
    fn camera_binding_tracks_live_node_handles_stale_ids_and_restores_manual_pose() {
        let (mut app, bridge) = setup_app();
        let owner = test_owner("dual-scope", 1);
        let cam = spawn_cam(&bridge, &owner, 1);
        app.update();

        let node = app
            .world_mut()
            .spawn((
                crate::codemod_scene::AuthoredPoint,
                Transform::from_xyz(5.0, 6.0, 7.0),
                GlobalTransform::from_xyz(5.0, 6.0, 7.0),
            ))
            .id();

        let mut statuses = Vec::new();
        let binding = BindingInput {
            owner: owner.clone(),
            camera: cam,
            model: node.to_bits(),
            node: node.to_bits(),
            kind: BindingKind::Camera,
            offset: [1.0, 2.0, 3.0],
            priority: 0,
        };
        run_cameras(&mut app, std::slice::from_ref(&binding), &mut statuses);
        assert_eq!(statuses.last(), Some(&("dual-scope".into(), 1, BindingKind::Camera, true)));

        let cam_entity = app.world().resource::<CodemodRenderFxState>().rtt_cameras
            [&(owner.clone(), cam)]
            .camera_entity;
        let tf = app.world().get::<Transform>(cam_entity).unwrap();
        assert!((tf.translation - Vec3::new(6.0, 9.0, 5.0)).length() < 1e-4);

        // Despawn target node -> stale ID is safely ignored, status turns false, manual pose restored.
        app.world_mut().despawn(node);
        run_cameras(&mut app, &[binding], &mut statuses);
        assert_eq!(
            statuses.last(),
            Some(&("dual-scope".into(), 1, BindingKind::Camera, false))
        );
        let restored = app.world().get::<Transform>(cam_entity).unwrap();
        assert_eq!(restored.translation, nvf_play::space::to_bevy([1.0, 2.0, 3.0]));

        // Garbage Entity bits (u64::MAX) never panic.
        let garbage = BindingInput {
            owner,
            camera: cam,
            model: u64::MAX,
            node: u64::MAX,
            kind: BindingKind::Camera,
            offset: [0.0; 3],
            priority: 0,
        };
        run_cameras(&mut app, &[garbage], &mut statuses);
    }

    #[test]
    fn surface_binding_preserves_shared_nif_material_last_wins_and_restores_cleanly() {
        let (mut app, bridge) = setup_app();
        let owner_a = test_owner("mod_a", 1);
        let owner_b = test_owner("mod_b", 1);
        let cam_a = spawn_cam(&bridge, &owner_a, 1);
        let cam_b = spawn_cam(&bridge, &owner_b, 2);
        app.update();

        let shared_tex = app.world_mut().resource_mut::<Assets<Image>>().add(Image::default());
        let shared_nif = app.world_mut().resource_mut::<Assets<NifMaterial>>().add(
            nvf_assets::nif_material(StandardMaterial {
                base_color: Color::srgba(0.2, 0.4, 0.6, 1.0),
                base_color_texture: Some(shared_tex.clone()),
                unlit: false,
                ..default()
            }),
        );

        let screen = app
            .world_mut()
            .spawn((Mesh3d::default(), MeshMaterial3d(shared_nif.clone())))
            .id();
        let sibling_using_shared = app
            .world_mut()
            .spawn((Mesh3d::default(), MeshMaterial3d(shared_nif.clone())))
            .id();

        let img_a = app.world().resource::<CodemodRenderFxState>().rtt_cameras
            [&(owner_a.clone(), cam_a)]
            .image
            .id();
        let img_b = app.world().resource::<CodemodRenderFxState>().rtt_cameras
            [&(owner_b.clone(), cam_b)]
            .image
            .id();

        let mut statuses = Vec::new();
        let gate = OpticGate {
            has_scope: false,
            is_aiming: false,
            third_person: false,
            native_lens_3d: false,
        };

        // Sorted (priority, owner, ...) highest last -> owner_b wins deterministically.
        let b_a = BindingInput {
            owner: owner_a.clone(),
            camera: cam_a,
            model: screen.to_bits(),
            node: screen.to_bits(),
            kind: BindingKind::Surface,
            offset: [0.0; 3],
            priority: 1,
        };
        let b_b = BindingInput {
            owner: owner_b.clone(),
            camera: cam_b,
            model: screen.to_bits(),
            node: screen.to_bits(),
            kind: BindingKind::Surface,
            offset: [0.0; 3],
            priority: 2,
        };
        run_surfaces(&mut app, &[b_a.clone(), b_b], gate, &mut statuses);

        // Shared asset was NEVER mutated, sibling still uses original texture.
        let orig_asset = app
            .world()
            .resource::<Assets<NifMaterial>>()
            .get(&shared_nif)
            .unwrap();
        assert_eq!(orig_asset.base.base_color_texture.as_ref().map(Handle::id), Some(shared_tex.id()));
        assert!(!orig_asset.base.unlit);
        assert_eq!(
            app.world().get::<MeshMaterial3d<NifMaterial>>(sibling_using_shared).unwrap().0,
            shared_nif
        );

        let bound_handle = app
            .world()
            .get::<MeshMaterial3d<NifMaterial>>(screen)
            .unwrap()
            .0
            .clone();
        assert_ne!(bound_handle, shared_nif);
        let bound_mat = app
            .world()
            .resource::<Assets<NifMaterial>>()
            .get(&bound_handle)
            .unwrap();
        assert_eq!(bound_mat.base.base_color_texture.as_ref().map(Handle::id), Some(img_b));
        assert!(bound_mat.base.unlit);

        // Remove b_b -> b_a takes over without losing original snapshot!
        run_surfaces(&mut app, &[b_a], gate, &mut statuses);
        let bound_mat = app
            .world()
            .resource::<Assets<NifMaterial>>()
            .get(&bound_handle)
            .unwrap();
        assert_eq!(bound_mat.base.base_color_texture.as_ref().map(Handle::id), Some(img_a));

        // Remove all bindings -> exact original handle restored and private clone freed.
        run_surfaces(&mut app, &[], gate, &mut statuses);
        assert_eq!(
            app.world().get::<MeshMaterial3d<NifMaterial>>(screen).unwrap().0,
            shared_nif
        );
        assert!(app.world().resource::<Assets<NifMaterial>>().get(&bound_handle).is_none());
        assert!(app.world().get::<ProjectedCopy>(screen).is_none());
    }

    #[test]
    fn optic_binds_directly_to_lens_mount_gated_and_falls_back_to_vanilla_if_lost() {
        let (mut app, bridge) = setup_app();
        let owner = test_owner("dual-scope", 1);
        let cam = spawn_cam(&bridge, &owner, 1);
        app.update();

        let weapon = app.world_mut().spawn(Visibility::Inherited).id();
        let mount = app
            .world_mut()
            .spawn((
                crate::scope_lens::LensMount { radius: 1.35 },
                Visibility::Inherited,
                ChildOf(weapon),
            ))
            .id();

        let binding = BindingInput {
            owner: owner.clone(),
            camera: cam,
            model: weapon.to_bits(),
            node: mount.to_bits(),
            kind: BindingKind::Optic,
            offset: [0.0; 3],
            priority: 10,
        };
        let mut statuses = Vec::new();

        // Hipfire (has_scope = true, is_aiming = false): disc NOT spawned, camera gated off,
        // mount ready -> suppression remains true for alignment start.
        run_surfaces(
            &mut app,
            std::slice::from_ref(&binding),
            OpticGate {
                has_scope: true,
                is_aiming: false,
                third_person: false,
                native_lens_3d: false,
            },
            &mut statuses,
        );
        {
            let st = app.world().resource::<CodemodRenderFxState>();
            assert!(st.scene.optic_disc.is_none());
            assert!(st.scene.gated_cameras.contains(&(owner.clone(), cam)));
            assert!(vanilla_scope_suppressed(Some(&bridge), Some(st)));
            let cam_ent = st.rtt_cameras[&(owner.clone(), cam)].camera_entity;
            assert!(!app.world().get::<Camera>(cam_ent).unwrap().is_active);
        }

        // ADS (has_scope = true, is_aiming = true, visible): disc mounted directly on LensMount!
        run_surfaces(
            &mut app,
            std::slice::from_ref(&binding),
            OpticGate {
                has_scope: true,
                is_aiming: true,
                third_person: false,
                native_lens_3d: false,
            },
            &mut statuses,
        );
        let disc_ent = {
            let st = app.world().resource::<CodemodRenderFxState>();
            let disc = st.scene.optic_disc.as_ref().expect("optic disc mounted");
            assert_eq!(disc.mount, mount);
            assert!(!st.scene.gated_cameras.contains(&(owner.clone(), cam)));
            assert!(st.scene.optic_active);
            assert!(vanilla_scope_suppressed(Some(&bridge), Some(st)));
            let cam_ent = st.rtt_cameras[&(owner.clone(), cam)].camera_entity;
            // Only the adaptive scheduler can admit the camera after ungating.
            assert!(!app.world().get::<Camera>(cam_ent).unwrap().is_active);
            assert!(!st.rtt_cameras[&(owner.clone(), cam)].rendered_once);
            disc.disc
        };
        assert_eq!(
            app.world().get::<RenderLayers>(disc_ent),
            Some(&RenderLayers::layer(crate::sky::ARMS_LAYER))
        );

        // Even if mod also called SuppressVanillaScope(true), losing the mount falls back to vanilla!
        bridge.apply_actions(&[Phase3cAction::Command {
            owner: owner.clone(),
            command: Phase3cCommand::SuppressVanillaScope(true),
        }]);
        app.world_mut().despawn(mount);
        run_surfaces(
            &mut app,
            &[binding],
            OpticGate {
                has_scope: true,
                is_aiming: true,
                third_person: false,
                native_lens_3d: false,
            },
            &mut statuses,
        );
        {
            let st = app.world().resource::<CodemodRenderFxState>();
            assert!(st.scene.optic_disc.is_none());
            assert!(st.scene.optic_lost);
            assert!(!vanilla_scope_suppressed(Some(&bridge), Some(st)));
        }
    }

    #[test]
    fn optic_binds_directly_to_scope_lens_mesh_restores_and_yields_to_native_3d() {
        let (mut app, bridge) = setup_app();
        let owner = test_owner("dual_scope_mesh", 1);
        let cam = spawn_cam(&bridge, &owner, 1);
        app.update();

        let orig_glass = app.world_mut().resource_mut::<Assets<NifMaterial>>().add(
            nvf_assets::nif_material(StandardMaterial {
                base_color: Color::srgba(0.1, 0.2, 0.3, 0.5),
                alpha_mode: AlphaMode::Blend,
                ..default()
            }),
        );
        let weapon = app.world_mut().spawn(Visibility::Inherited).id();
        let scope_lens = app
            .world_mut()
            .spawn((
                Name::new("ScopeLens"),
                Mesh3d::default(),
                MeshMaterial3d(orig_glass.clone()),
                Visibility::Inherited,
                ChildOf(weapon),
            ))
            .id();

        let binding = BindingInput {
            owner: owner.clone(),
            camera: cam,
            model: weapon.to_bits(),
            node: scope_lens.to_bits(),
            kind: BindingKind::Optic,
            offset: [0.0; 3],
            priority: 5,
        };
        let mut statuses = Vec::new();

        // ADS: direct ScopeLens mesh gets first-person RTT NifMaterial + ARMS_LAYER + NotShadowCaster.
        run_surfaces(
            &mut app,
            std::slice::from_ref(&binding),
            OpticGate {
                has_scope: true,
                is_aiming: true,
                third_person: false,
                native_lens_3d: false,
            },
            &mut statuses,
        );
        let bound_mat = app
            .world()
            .get::<MeshMaterial3d<NifMaterial>>(scope_lens)
            .unwrap()
            .0
            .clone();
        assert_ne!(bound_mat, orig_glass);
        assert!(
            app.world()
                .resource::<Assets<NifMaterial>>()
                .get(&bound_mat)
                .unwrap()
                .extension
                .first_person
        );
        assert_eq!(
            app.world().get::<RenderLayers>(scope_lens),
            Some(&RenderLayers::layer(crate::sky::ARMS_LAYER))
        );
        assert!(app.world().get::<NotShadowCaster>(scope_lens).is_some());

        // Built-in 3D scope active -> Optic yields and restores original ScopeLens glass cleanly.
        run_surfaces(
            &mut app,
            &[binding],
            OpticGate {
                has_scope: true,
                is_aiming: true,
                third_person: false,
                native_lens_3d: true,
            },
            &mut statuses,
        );
        assert_eq!(
            app.world()
                .get::<MeshMaterial3d<NifMaterial>>(scope_lens)
                .unwrap()
                .0,
            orig_glass
        );
        assert!(app.world().get::<RenderLayers>(scope_lens).is_none());
        assert!(app.world().get::<NotShadowCaster>(scope_lens).is_none());
    }
}
