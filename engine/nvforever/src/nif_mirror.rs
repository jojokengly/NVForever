//! The drawn nodes for JIP's NIF block functions (fnv_game::nif_blocks;
//! docs/design/nif-blocks.md): each frame the scripts' node changes are applied to the
//! entities of the reference they name, and the node tree of every reference a script
//! asked about is told back. A reference's root is its actor rig (each player model
//! separately, `PlayerBody::script_rig`), told as the skeleton's root node
//! (`Scene Root` [observed: the original's head parents end there, #2132]), else the
//! topmost entity drawing it. A shape's NiMaterialProperty values (JIP's Get/SetMaterialPropertyValue)
//! are read from the reference's model file, once per model, with the scripts' changes
//! over them; a change draws the shape with its own copy of the material. The vertices of
//! the shapes a script asked for (SUP's NifBlockGetVerticles) are told back each frame.
//! A created item drawn as flat shapes (`nvf_play::dropped`, a weapon on the ground) has
//! no node entities: its tree is told from its model file (names, parents, local
//! transforms), with the scripts' set transforms over it (#2132).

use crate::limbs::ActorRig;
use bevy::prelude::*;
use bevy::ecs::entity::EntityHashMap;
use bevy::platform::collections::HashMap as FastHashMap;
use std::cell::OnceCell;
use bevy::camera::primitives::Aabb;
use fnv_game::nif_blocks::{ModelView, NodeInfo, SceneEdit, SceneIdentity, SceneNode, SceneTarget};
use fnv_sim::FormId;
use nvf_assets::{bone_overrides::BoneOverrideSystems, GameData, NifHidden, NifMaterial};
use nvf_play::script::ScriptState;
use nvf_play::RefVisual;
pub(crate) use nvf_play::visual_root_cache::VisualRootCache;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub struct NifMirrorPlugin;

#[path = "nif_attach_model_probe.rs"]
mod attach_model_probe;

impl Plugin for NifMirrorPlugin {
    fn build(&self, app: &mut App) {
        attach_model_probe::install(app);
        crate::camera_overlay::install(app);
        crate::nif_attachments::install(app);
        nvf_play::visual_root_cache::install(app);
        app.configure_sets(PostUpdate, MirrorSystems.before(BoneOverrideSystems::Record));
        app.add_systems(
            PostUpdate,
            (
                crate::camera_overlay::sync,
                crate::nif_attachments::produce,
                attach_model_nodes,
                mirror,
            )
                .chain()
                .in_set(MirrorSystems)
                .before(TransformSystems::Propagate),
        );
    }
}

/// [design] The scripted NIF edits ([`mirror`]), for systems that must see their material
/// changes applied (mesh_terrain_blend.rs converts after them).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct MirrorSystems;

type ModelOwner = (u32, ModelView);

struct PublishedModel {
    root: Entity,
    root_told: Option<Transform>,
    rig: Option<(Arc<nvf_assets::actor::PreparedSkeleton>, Vec<Entity>)>,
    walked: Vec<(Entity, Option<usize>)>,
    bounds: PublishedBounds,
    model: Option<String>,
}

impl PublishedModel {
    fn matches_rig(&self, rig: Option<(Entity, &ActorRig)>) -> bool {
        match (&self.rig, rig) {
            (None, None) => true,
            (Some((skel, nodes)), Some((_, rig))) => Arc::ptr_eq(skel, &rig.skel) && nodes.as_slice() == rig.nodes.as_slice(),
            _ => false,
        }
    }
}

type OwnerSlot = (ModelOwner, Option<usize>);

/// Translate a changed ECS entity back to every published model that uses it.
#[derive(Default)]
struct PublishedModels {
    pages: HashMap<ModelOwner, PublishedModel>,
    owners: EntityHashMap<Vec<OwnerSlot>>,
}

impl PublishedModels {
    fn clear(&mut self) {
        self.pages.clear();
        self.owners.clear();
    }

    #[cfg(test)]
    fn contains_key(&self, owner: &ModelOwner) -> bool {
        self.pages.contains_key(owner)
    }

    fn remove(&mut self, owner: &ModelOwner) {
        if let Some(page) = self.pages.remove(owner) {
            for entity in std::iter::once(page.root).chain(page.walked.into_iter().map(|(e, _)| e)) {
                if let Some(slots) = self.owners.get_mut(&entity) {
                    slots.retain(|(old, _)| old != owner);
                    if slots.is_empty() {
                        self.owners.remove(&entity);
                    }
                }
            }
        }
    }

    fn insert(&mut self, owner: ModelOwner, page: PublishedModel) {
        self.remove(&owner);
        if page.walked.first().is_none_or(|(e, _)| *e != page.root) {
            // A non-actor root is not published but changes to its children still
            // invalidate the tree (including an empty tree gaining its first child).
            self.owners.entry(page.root).or_default().push((owner, None));
        }
        for (slot, &(entity, _)) in page.walked.iter().enumerate() {
            self.owners.entry(entity).or_default().push((owner, Some(slot)));
        }
        self.pages.insert(owner, page);
    }

    fn owner_slots(&self, entity: Entity) -> impl Iterator<Item = OwnerSlot> + '_ {
        self.owners.get(&entity).into_iter().flatten().copied()
    }
}

#[derive(Default)]
struct PublicationChanges {
    rebuild: HashSet<ModelOwner>,
    bounds: HashMap<ModelOwner, Vec<usize>>,
    poses: HashMap<ModelOwner, Vec<usize>>,
}

/// What the mirror keeps between frames: the references it logged, the held transforms,
/// the models' material values, the scripts' material values and the shapes drawn with
/// their own material since.
#[derive(Default)]
struct Memory {
    logged: std::collections::HashSet<u32>,
    // File-only models retain the explicitly legacy name-based contract.
    held: HashMap<(u32, ModelView, String), Held>,
    // Entity-backed edits live only as long as this exact model and node.
    bound_held: HashMap<(u32, ModelView, SceneIdentity), OrderedHeld>,
    // Cold writes wait by name, pin the first available model, then promote once.
    pending_held: HashMap<(u32, ModelView, String), PendingHeld>,
    edit_order: u64,
    tables: HashMap<String, HashMap<String, [f32; 9]>>,
    materials: HashMap<(u32, ModelView, String), [f32; 9]>,
    alpha_props: HashMap<(u32, ModelView, String), [f32; 2]>,
    stencil_props: HashMap<(u32, ModelView, String), [f32; 3]>,
    owned: HashMap<Entity, Handle<NifMaterial>>,
    /// Shapes whose `AlphaMode::Opaque` was promoted to `AlphaMode::Blend` by a runtime
    /// `SetMaterialPropertyValue` alpha edit (`id == 7`, `< 1.0`) so raising alpha back to
    /// `>= 1.0` restores `AlphaMode::Opaque` [design].
    alpha_promoted_opaque: HashSet<Entity>,
    attachment_materials: HashMap<Entity, [f32; 9]>,
    attachment_alpha: HashMap<Entity, [f32; 2]>,
    attachment_stencil: HashMap<Entity, [f32; 3]>,
    /// Each model's shapes' NiAlphaProperty and NiStencilProperty values, by shape name.
    props: HashMap<String, HashMap<String, Props>>,
    /// Each model's node tree as its file holds it, for items drawn as flat shapes.
    files: HashMap<String, Vec<FileNode>>,
    /// Monotonic revision bumped whenever `held` or `materials` changes, used to skip
    /// rebuilding unchanged `drawn_flat` model trees every frame [design].
    flat_revision: u64,
    /// Last `(model, flat_revision)` published to `game.scene` for each `drawn_flat` ref [design].
    flat_published: HashMap<u32, (String, u64)>,
    /// Reusable per-node sphere buckets for `compute_node_bounds` to avoid allocating
    /// hundreds of `Vec`s per watched rig each frame [design].
    bounds_scratch: Vec<Vec<(Vec3, f32)>>,
    bounds_out: Vec<Option<[f32; 4]>>,
    sphere_scratch: Vec<Option<NodeSphere>>,
    walk_scratch: Vec<(Entity, Option<usize>)>,
    walk_stack: Vec<(Entity, Option<usize>)>,
    search_stack: Vec<Entity>,
    dirty_refs: HashSet<u32>,
    pose_dirty_refs: HashSet<u32>,
    removed_entities: HashSet<Entity>,
    removed_bounds: HashSet<Entity>,
    published_models: PublishedModels,
    publication_changes: PublicationChanges,
    publication_session: Option<Arc<()>>,
    publication_has_data: bool,
}

/// A node of a model file: its name, its parent's index, its local transform.
#[derive(Clone)]
struct FileNode {
    name: String,
    parent: Option<usize>,
    translation: Vec3,
    rotation: Quat,
    scale: f32,
}

/// A model file's nodes and shapes (under meshes), depth first from its root, children in
/// stored order, as `walk` tells drawn ones.
/// A reference's node tree from its model file's nodes (`file`): names (a repeated name
/// as "name:0", "name:1" …), parents and local transforms, with the scripts' held
/// transforms and materials over them.
fn file_scene(
    r: FormId,
    file: &[FileNode],
    table: &HashMap<String, [f32; 9]>,
    held: &HashMap<(u32, ModelView, String), Held>,
    materials: &HashMap<(u32, ModelView, String), [f32; 9]>,
) -> Vec<SceneNode> {
    let mut seen: HashMap<String, u32> = HashMap::new();
    file.iter()
        .map(|f| {
            let n = seen.entry(f.name.to_ascii_lowercase()).or_insert(0);
            let shown = if *n == 0 { f.name.clone() } else { format!("{}:{}", f.name, *n - 1) };
            *n += 1;
            let h = held.get(&(r.0, ModelView::Reference, shown.clone())).copied().unwrap_or_default();
            let (z, y, x) = h.rotation.unwrap_or(f.rotation).to_euler(EulerRot::ZYX);
            let material = materials.get(&(r.0, ModelView::Reference, shown.clone())).or_else(|| table.get(&f.name)).copied();
            SceneNode {
                name: shown,
                parent: f.parent,
                translation: h.translation.unwrap_or(f.translation).to_array(),
                rotation: [x.to_degrees(), y.to_degrees(), z.to_degrees()],
                scale: h.scale.unwrap_or(f.scale),
                flags: 0,
                material,
                info: None,
            }
        })
        .collect()
}

fn file_tree(data: &GameData, model: &str) -> Vec<FileNode> {
    let mut out = Vec::new();
    if model.is_empty() {
        return out;
    }
    let Some(bytes) = data.read(&format!("meshes\\{model}")) else { return out };
    let Ok(file) = fnv_nif::NifFile::parse(&bytes, Some(&data.schema)) else { return out };
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &data.schema);
    let objects = fnv_nif::scene::scene_objects(&file, &dec);
    let by_block: HashMap<usize, &fnv_nif::scene::SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut stack: Vec<(usize, Option<usize>)> = objects.iter().filter(|o| o.parent.is_none()).map(|o| (o.block, None)).rev().collect();
    let mut seen = std::collections::HashSet::new();
    while let Some((b, parent)) = stack.pop() {
        let Some(o) = by_block.get(&b).filter(|_| seen.insert(b)) else { continue };
        let t = &o.transform;
        // The stored rows taken as columns: the angles the original reads of a file's node
        // [observed: GetNifBlockRotation of the 10mm pistol's ProjectileNode, 90 0 90, is
        // this matrix's; the transpose nvf_assets::nif_spawn draws with gives its inverse].
        let m = Mat3::from_cols_array(&t.rotation);
        let at = out.len();
        out.push(FileNode { name: o.name.clone().unwrap_or_default(), parent, translation: Vec3::from_array(t.translation), rotation: Quat::from_mat3(&m), scale: t.scale });
        stack.extend(o.children.iter().rev().map(|&c| (c, Some(at))));
    }
    out
}

/// The node trees of the model files AttachModel attaches, read for the scene mirror
/// (`SceneMirror::wanted_models`), so a script reads an attached model's nodes in the
/// statement after its AttachModel (#5922): names, parents and local transforms as the
/// file holds them, a few files a frame.
fn attach_model_nodes(mut script: Option<ResMut<ScriptState>>, data: Option<Res<GameData>>) {
    let (Some(rt), Some(data)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), data) else { return };
    for model in rt.game.scene.wanted_models().into_iter().take(4) {
        let nodes = file_tree(&data, &model)
            .into_iter()
            .map(|f| {
                let (z, y, x) = f.rotation.to_euler(EulerRot::ZYX);
                SceneNode {
                    name: f.name,
                    parent: f.parent,
                    translation: f.translation.to_array(),
                    rotation: [x.to_degrees(), y.to_degrees(), z.to_degrees()],
                    scale: f.scale,
                    flags: 0,
                    material: None,
                    info: None,
                }
            })
            .collect();
        rt.game.scene.set_model_nodes(&model, nodes);
    }
}

/// A shape's alpha (flags, threshold) and stencil (flags, reference, mask) properties.
type Props = (Option<[f32; 2]>, Option<[f32; 3]>);

/// Each named shape's NiAlphaProperty and NiStencilProperty values in a model file (under
/// meshes), for JohnnyGuitar's Get…PropertyValue [documented: nif.xml's fields;
/// hypothesis: the functions' item order is the fields'].
fn property_table(data: &GameData, model: &str) -> HashMap<String, Props> {
    let mut out: HashMap<String, Props> = HashMap::new();
    if model.is_empty() {
        return out;
    }
    let Some(bytes) = data.read(&format!("meshes\\{model}")) else { return out };
    let Ok(file) = fnv_nif::NifFile::parse(&bytes, Some(&data.schema)) else { return out };
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &data.schema);
    for i in 0..file.blocks.len() {
        let Some(s) = dec.get(i as i32) else { continue };
        let Some(name) = s.text("name").filter(|n| !n.is_empty()) else { continue };
        for &r in s.refs("properties").unwrap_or_default() {
            let (Some(b), Some(p)) = (file.blocks.get(r as usize), dec.get(r)) else { continue };
            let int = |k: &str| p.int(k).map(|v| v as f32);
            let e = out.entry(name.to_string()).or_default();
            match b.type_name.as_str() {
                "NiAlphaProperty" => e.0 = Some([int("flags").unwrap_or(0.0), int("threshold").unwrap_or(0.0)]),
                "NiStencilProperty" => {
                    let reference = int("stencil_ref").or_else(|| int("stencil_reference")).unwrap_or(0.0);
                    let mask = int("stencil_mask").unwrap_or(0.0);
                    e.1 = Some([int("flags").unwrap_or(0.0), reference, mask]);
                }
                _ => {}
            }
        }
    }
    out
}

/// Zero-allocation ASCII case-insensitive `&str` key for deduplicating sibling/node names
/// during `nif_mirror` scene publishing [design].
#[derive(Clone, Copy)]
struct CiStr<'a>(&'a str);

impl PartialEq for CiStr<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(other.0)
    }
}

impl Eq for CiStr<'_> {}

impl std::hash::Hash for CiStr<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for b in self.0.bytes() {
            state.write_u8(b.to_ascii_lowercase());
        }
        state.write_u8(0xff);
    }
}

type NodeSphere = (Vec3, f32);

fn node_sphere(entity: Entity, globals: &Query<&GlobalTransform>, boxes: &Query<&Aabb>) -> Option<NodeSphere> {
    let b = boxes.get(entity).ok()?;
    let aff = globals.get(entity).ok()?.affine();
    let centre = Vec3::from(aff.transform_point3a(b.center));
    let m = aff.matrix3;
    let scale = m.x_axis.length().max(m.y_axis.length()).max(m.z_axis.length());
    Some((centre, Vec3::from(b.half_extents).length() * scale))
}

fn enclosing_bound(own: Vec3, spheres: impl Iterator<Item = NodeSphere> + Clone) -> [f32; 4] {
    let (centre, radius) = if spheres.clone().next().is_none() {
        (own, 0.0)
    } else {
        let (lo, hi) = spheres.clone().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), (c, r)| (lo.min(c - r), hi.max(c + r)),
        );
        let mid = (lo + hi) / 2.0;
        (mid, spheres.map(|(c, r)| c.distance(mid) + r).fold(0.0, f32::max))
    };
    let g = nvf_play::space::to_game(centre);
    [g[0], g[1], g[2], radius]
}

/// A depth-first walk makes each subtree a contiguous range of the ordered sphere
/// contributors. Keep the exact spheres and reread only changed slots.
struct PublishedBounds {
    spheres: Vec<Option<NodeSphere>>,
    members: Vec<usize>,
    buckets: Vec<std::ops::Range<usize>>,
    dirty: Vec<bool>,
    dirty_slots: Vec<usize>,
}

impl PublishedBounds {
    fn new(walked: &[(Entity, Option<usize>)], spheres: &[Option<NodeSphere>]) -> Self {
        let mut members = Vec::new();
        let mut buckets = Vec::with_capacity(walked.len());
        for (slot, sphere) in spheres.iter().enumerate() {
            let start = members.len();
            if sphere.is_some() {
                members.push(slot);
            }
            buckets.push(start..members.len());
        }
        for (slot, &(_, parent)) in walked.iter().enumerate().rev() {
            if let Some(parent) = parent {
                buckets[parent].end = buckets[parent].end.max(buckets[slot].end);
            }
        }
        Self { spheres: spheres.to_vec(), members, buckets, dirty: vec![false; walked.len()], dirty_slots: Vec::new() }
    }

    fn mark_dirty(&mut self, slot: usize) {
        if !self.dirty[slot] {
            self.dirty[slot] = true;
            self.dirty_slots.push(slot);
        }
    }

    fn refresh(
        &mut self,
        walked: &[(Entity, Option<usize>)],
        changed: &[usize],
        globals: &Query<&GlobalTransform>,
        boxes: &Query<&Aabb>,
        tree: &mut [SceneNode],
    ) -> bool {
        for slot in self.dirty_slots.drain(..) {
            self.dirty[slot] = false;
        }
        for &slot in changed {
            let sphere = node_sphere(walked[slot].0, globals, boxes);
            if sphere.is_some() != self.spheres[slot].is_some() {
                // The cached bucket membership is no longer valid.
                return false;
            }
            if let (Some((old_centre, old_radius)), Some((centre, radius))) = (self.spheres[slot], sphere)
            {
                if old_centre.to_array().map(f32::to_bits) == centre.to_array().map(f32::to_bits)
                    && old_radius.to_bits() == radius.to_bits()
                {
                    let identity = tree.get(slot).and_then(|node| node.info.as_deref())
                        .and_then(|info| info.identity);
                    if identity.map(|id| id.node) != Some(walked[slot].0.to_bits()) {
                        return false;
                    }
                    continue;
                }
            }
            self.spheres[slot] = sphere;
            // A subtree without contributors still publishes its node origin.
            self.mark_dirty(slot);
            if sphere.is_some() {
                let mut ancestor = walked[slot].1;
                while let Some(parent) = ancestor {
                    self.mark_dirty(parent);
                    ancestor = walked[parent].1;
                }
            }
        }
        self.dirty_slots.sort_unstable();
        for &slot in &self.dirty_slots {
            let Some(node) = tree.get_mut(slot) else { return false };
            let entity = walked[slot].0;
            let Some(info) = node.info.as_deref_mut().filter(|info| {
                info.identity.is_some_and(|id| id.node == entity.to_bits())
            }) else { return false };
            info.bound = globals.get(entity).ok().map(|global| {
                let spheres = self.members[self.buckets[slot].clone()].iter().filter_map(|&i| self.spheres[i]);
                enclosing_bound(global.translation(), spheres)
            });
        }
        true
    }
}

/// The world-space bounding sphere of every node in `tree` and what lies under it: of its
/// shapes' boxes, or the node's own place (radius 0) without any. Computes all nodes in one
/// `O(N + S * depth)` pass (only visiting entities that actually carry an `Aabb`) and reuses
/// `buckets` across rigs to avoid per-node heap allocations [design].
fn compute_node_bounds_into(
    tree: &[(Entity, Option<usize>)],
    globals: &Query<&GlobalTransform>,
    boxes: &Query<&Aabb>,
    buckets: &mut Vec<Vec<(Vec3, f32)>>,
    out: &mut Vec<Option<[f32; 4]>>,
    spheres: &mut Vec<Option<NodeSphere>>,
) {
    if buckets.len() < tree.len() {
        buckets.resize_with(tree.len(), Vec::new);
    }
    for b in buckets.iter_mut().take(tree.len()) {
        b.clear();
    }
    spheres.clear();
    for (k, &(e, _)) in tree.iter().enumerate() {
        let sphere = node_sphere(e, globals, boxes);
        spheres.push(sphere);
        if let Some(sphere) = sphere {
            let mut up = Some(k);
            while let Some(i) = up {
                buckets[i].push(sphere);
                up = tree[i].1;
            }
        }
    }
    out.clear();
    out.extend(tree.iter().zip(buckets.iter()).map(|(&(entity, _), bucket)| {
        globals.get(entity).ok().map(|global| enclosing_bound(global.translation(), bucket.iter().copied()))
    }));
}

#[cfg(test)]
fn compute_node_bounds(
    tree: &[(Entity, Option<usize>)],
    globals: &Query<&GlobalTransform>,
    boxes: &Query<&Aabb>,
    buckets: &mut Vec<Vec<(Vec3, f32)>>,
) -> Vec<Option<[f32; 4]>> {
    let mut out = Vec::new();
    compute_node_bounds_into(tree, globals, boxes, buckets, &mut out, &mut Vec::new());
    out
}

/// What the mirror reads beside the nodes: their places in the world and boxes (bounds),
/// and the particle systems.
/// With the simulation: the played world, where the references stand (outside a game turn
/// the game's own world is a stand-in, `nvf_play::script::with_world`).
type Extra<'w, 's> = (Query<'w, 's, &'static GlobalTransform>, Query<'w, 's, &'static Aabb>, Option<ResMut<'w, crate::particles::Particles>>, Option<Res<'w, crate::world::WorldData>>, Option<Res<'w, nvf_play::sim::SimState>>);

/// Each named shape's NiMaterialProperty values in a model file (under meshes), in
/// GetMaterialPropertyValue's order: specular R G B, emissive R G B, glossiness, alpha,
/// emissive mult [documented: the page's value IDs; the fields: nif.xml
/// NiMaterialProperty]. The emissive mult is 1 in files without it.
fn material_table(data: &GameData, model: &str) -> HashMap<String, [f32; 9]> {
    let mut out = HashMap::new();
    if model.is_empty() {
        return out;
    }
    let Some(bytes) = data.read(&format!("meshes\\{model}")) else { return out };
    let Ok(file) = fnv_nif::NifFile::parse(&bytes, Some(&data.schema)) else { return out };
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &data.schema);
    for i in 0..file.blocks.len() {
        let Some(s) = dec.get(i as i32) else { continue };
        let Some(name) = s.text("name").filter(|n| !n.is_empty()) else { continue };
        for &r in s.refs("properties").unwrap_or_default() {
            if !file.blocks.get(r as usize).is_some_and(|b| b.type_name == "NiMaterialProperty") {
                continue;
            }
            let Some(m) = dec.get(r) else { continue };
            let c = |f: &str| m.floats(f).filter(|v| v.len() >= 3).map_or([0.0; 3], |v| [v[0], v[1], v[2]]);
            let (sp, em) = (c("specular_color"), c("emissive_color"));
            let v = [sp[0], sp[1], sp[2], em[0], em[1], em[2], m.float("glossiness").unwrap_or(0.0), m.float("alpha").unwrap_or(1.0), m.float("emissive_mult").unwrap_or(1.0)];
            out.entry(name.to_string()).or_insert(v);
        }
    }
    out
}

/// A shape's material drawn with these values: the specular tint, the emitted light
/// (colour times mult), the roughness of the glossiness, the alpha [hypothesis: the
/// spawn's own display tuning of the emitted light is not redone here]. `changed` is the
/// index of the value the script set (the others are written back as they were). On a
/// material shaded from an authored set (#2981) the glossiness and the specular colour go to
/// its legacy look, so an edit of another value leaves the set's roughness and highlight as
/// they are, and the scripted values apply if the set comes off
/// (`nvf_assets::authored::set_legacy_roughness`, `set_legacy_specular_tint`); a specular
/// colour the script itself set is drawn at once. When a script writes material alpha
/// (`changed == 7`) below `1.0` onto an `AlphaMode::Opaque` shape, promote it to
/// `AlphaMode::Blend` and record `promoted_opaque` so resetting alpha to `>= 1.0` restores
/// `AlphaMode::Opaque` without altering pre-existing `Mask`/`Blend` modes [design].
fn set_material(m: &mut NifMaterial, v: &[f32; 9], changed: usize, promoted_opaque: &mut bool) {
    nvf_assets::authored::set_legacy_specular_tint(m, Color::linear_rgb(v[0], v[1], v[2]), changed < 3);
    m.base.emissive = LinearRgba::rgb(v[3] * v[8], v[4] * v[8], v[5] * v[8]);
    nvf_assets::authored::set_legacy_roughness(m, nvf_assets::nif_spawn::gloss_roughness(v[6]));
    let alpha = v[7].clamp(0.0, 1.0);
    m.base.base_color.set_alpha(alpha);
    if changed == 7 {
        if alpha < 1.0 {
            if m.base.alpha_mode == AlphaMode::Opaque {
                m.base.alpha_mode = AlphaMode::Blend;
                *promoted_opaque = true;
                nvf_assets::authored::recheck_height(m);
            }
        } else if *promoted_opaque {
            m.base.alpha_mode = AlphaMode::Opaque;
            *promoted_opaque = false;
        }
    }
}

/// Read fallback `NiMaterialProperty` values `[spec r,g,b, emis r,g,b, gloss, alpha, mult]`
/// from a drawn shape entity's persistent `NifMaterial` when the shape is an equipped
/// biped/first-person mesh not present in the actor's base `MODL` file or `AttachModel`
/// table [design]. Returns `None` for non-mesh bone/transform nodes.
fn live_material_values(
    e: Entity,
    drawn: &DrawnMaterials,
    assets: Option<&Assets<NifMaterial>>,
) -> Option<[f32; 9]> {
    let assets = assets?;
    let (handle, blend, drawing, fading, holed, projected) = drawn.get(e).ok()?;
    let handle = nvf_assets::nif_surface_blend::source_material(handle, blend)?;
    let persistent = nvf_play::fade::persistent_material(handle, drawing, fading, holed, projected);
    let m = assets.get(persistent)?;
    let spec = m.base.specular_tint.to_linear();
    let em = m.base.emissive;
    let gloss = ((1.0 - m.base.perceptual_roughness).clamp(0.0, 1.0) * 100.0).max(1.0);
    Some([spec.red, spec.green, spec.blue, em.red, em.green, em.blue, gloss, m.base.base_color.alpha(), 1.0])
}

/// Apply live `NiAlphaProperty` values (`[flags, threshold]`) to a shape's private
/// `NifMaterial` via the engine's canonical `nif_spawn::alpha_mode` mapping [design]. A
/// height map the new mode no longer allows comes off (`authored::recheck_height`); going
/// back to opaque does not put it on again [design].
fn set_alpha_property(m: &mut NifMaterial, v: &[f32; 2]) {
    m.base.alpha_mode = nvf_assets::nif_spawn::alpha_mode(v[0].round() as i64, v[1].round() as i64);
    nvf_assets::authored::recheck_height(m);
}

/// Apply live `NiStencilProperty` draw-mode bits (`flags` bits 10-11) to a shape's
/// private `NifMaterial` [documented: nif.xml StencilDrawMode; design: Bevy's
/// `StandardMaterial` does not expose per-material hardware stencil ref/mask]. A double-sided
/// shape takes no height map (`authored::recheck_height`).
fn set_stencil_property(m: &mut NifMaterial, v: &[f32; 3]) {
    let (double_sided, cull_mode) = nvf_assets::nif_spawn::stencil_cull(v[0].round() as i64);
    m.base.double_sided = double_sided;
    m.base.cull_mode = cull_mode;
    nvf_assets::authored::recheck_height(m);
}

/// Shape material components queried by [`mirror`] and [`mutate_shape_material`].
type DrawnMaterials<'w, 's> = Query<
    'w,
    's,
    (
        Option<&'static MeshMaterial3d<NifMaterial>>,
        Option<&'static crate::mesh_terrain_blend::BlendShape>,
        Option<&'static nvf_assets::nif_material::MaterialOverride>,
        Option<&'static nvf_play::fade::Fading>,
        Option<&'static nvf_assets::nif_material::HoledCopy>,
        Option<&'static nvf_assets::nif_material::ProjectedCopy>,
    ),
>;

/// Snapshot of a live particle system's name, emitter object name, and script values.
type EmitterSummary = (String, Option<String>, [f32; 21]);

/// Clone-on-write a shape entity's `NifMaterial` (sharing one private copy across
/// multiple edits in the same frame via `made_now` / `owned`) and run `mutate`.
/// While a fade or `SetActorAlpha` owns a see-through copy (`nvf_play::fade::Fading`),
/// edits target the mesh's own persistent material and refresh the see-through copy in
/// place so the edit survives when the fade ends [design, #3105]. While an effect shader's
/// holes play (`HoledCopy`) or an extra camera projects onto the shape (`ProjectedCopy`),
/// edits target the material beneath, which they then copy again [design, #5134].
#[allow(clippy::too_many_arguments)]
fn mutate_shape_material(
    e: Entity,
    drawn: &DrawnMaterials,
    assets: Option<&mut Assets<NifMaterial>>,
    owned: &mut HashMap<Entity, Handle<NifMaterial>>,
    made_now: &mut HashMap<Entity, Handle<NifMaterial>>,
    commands: &mut Commands,
    mutate: impl FnOnce(&mut NifMaterial),
) {
    let Some(assets) = assets else { return };
    let Ok((handle, blend, drawing, fading, holed, projected)) = drawn.get(e) else { return };
    let Some(handle) = nvf_assets::nif_surface_blend::source_material(handle, blend) else { return };
    // A private copy made earlier in this drain is not drawn yet (deferred
    // insert): a later edit of the same shape goes to that copy, or a second
    // copy of the old material would win with the first edit lost (#2981).
    let source = match made_now.get(&e) {
        Some(h) => h.clone(),
        None => nvf_play::fade::persistent_material(handle, drawing, fading, holed, projected).clone(),
    };
    // Beneath a holed or projected copy an edit in place would not be seen (their owners copy
    // the material again when the mark's source changes): a fresh copy then (#5134). Only a
    // mark naming the copy worn counts (the material resolved through it differs).
    let marked = !made_now.contains_key(&e) && *nvf_play::fade::persistent_material(handle, drawing, fading, None, None) != source;
    let h = match owned.get(&e).filter(|h| **h == source && !marked).cloned() {
        Some(h) => {
            if let Some(mut m) = assets.get_mut(&h) {
                mutate(&mut m);
            }
            h
        }
        None => {
            let Some(mut m) = assets.get(&source).cloned() else { return };
            mutate(&mut m);
            let h = assets.add(m);
            owned.insert(e, h.clone());
            made_now.insert(e, h.clone());
            h
        }
    };
    nvf_play::fade::put_own_material(commands, e, h, handle, drawing, fading, holed, projected);
}

/// Drop the private material copies (`Memory::owned`) that `keep` no longer wants: their
/// shape despawned, or something else's material is on it now.
fn prune_owned(owned: &mut HashMap<Entity, Handle<NifMaterial>>, keep: impl Fn(Entity, &Handle<NifMaterial>) -> bool) {
    owned.retain(|e, h| keep(*e, h));
}

/// Whether shape `e` lives and wears `h` as its own material (seen through a mesh-terrain
/// blend, a fade's see-through copy and an effect shader's holed copy).
fn wears(drawn: &DrawnMaterials, e: Entity, h: &Handle<NifMaterial>) -> bool {
    drawn.get(e).is_ok_and(|(m, blend, drawing, fading, holed, projected)| {
        nvf_assets::nif_surface_blend::source_material(m, blend).is_some_and(|m| nvf_play::fade::persistent_material(m, drawing, fading, holed, projected) == h)
    })
}

/// A node transform a script set, held over the animation.
#[derive(Clone, Copy, Default)]
struct Held {
    translation: Option<Vec3>,
    rotation: Option<Quat>,
    scale: Option<f32>,
}

#[derive(Default)]
struct PendingHeld {
    model: Option<u64>,
    value: OrderedHeld,
}

/// Per-property chronology matters when different pending names later resolve to
/// one node, or an old pending request meets a newer already-bound request.
#[derive(Clone, Copy, Default)]
struct OrderedHeld {
    value: Held,
    order: [u64; 3],
}

/// Draw-only entities (the full-detail ring, `nvf_play::DrawOnly`) are not the game's: the
/// scripts' NIF functions never find them.
pub(crate) type Visuals<'w, 's> = Query<'w, 's, (Entity, &'static RefVisual, Option<&'static ChildOf>), (crate::lights::NotLightSource, Without<nvf_play::DrawOnly>)>;

/// Distinguish an explicit NIF rename from factory entity labels on actor roots.
/// The marker dies with the entity; it is not a FormId/name override for a new rig.
#[derive(Component)]
pub(crate) struct RenamedNifNode;

/// Marks a node entity created by `InsertNode` so `PlayerBody`'s `Animator` can bind
/// KF tracks targeting inserted attachment points (e.g. B42 Inject's `B42AttachPointL`)
/// without clobbering script-posed nodes that no clip drives [design].
#[derive(Component)]
pub(crate) struct InsertedNode;

pub(crate) type NodeQuery<'w, 's> = Query<'w, 's, (Option<&'static Name>, &'static mut Transform, Option<&'static Children>, Has<NifHidden>, Has<RenamedNifNode>, Option<&'static crate::nif_attachments::AttachedNode>)>;

/// The actors' rigs and both built player models.
pub(crate) type Rigs<'w, 's> = (Query<'w, 's, (Entity, &'static ActorRig)>, Option<Res<'w, crate::player_body::PlayerBody>>);

pub(crate) fn concrete_view(r: u32, view: ModelView) -> ModelView {
    if r != FormId::PLAYER_REF.0 { ModelView::Reference }
    else if view == ModelView::Reference { ModelView::ThirdPerson }
    else { view }
}

fn selected_player_rig<T>(view: ModelView, third: impl FnOnce() -> Option<T>, first: impl FnOnce() -> Option<T>) -> Option<T> {
    if view == ModelView::FirstPerson { first() } else { third() }
}

/// A reference's rig: its root entity and the rig.
fn rig_of(r: u32, view: ModelView, rigs: &Rigs) -> Option<(Entity, ActorRig)> {
    let (actors, player) = rigs;
    if r == FormId::PLAYER_REF.0 {
        // Player callers resolve the current-view sentinel before selecting a rig.
        if view == ModelView::Reference { return None; }
        return player.as_deref().and_then(|p| selected_player_rig(view, || p.script_rig(false), || p.script_rig(true)));
    }
    actors.iter().find(|(_, a)| a.reference == r).map(|(e, a)| (e, a.clone()))
}

/// The root entity of a reference's drawing.
pub(crate) fn root_of(r: u32, view: ModelView, rigs: &Rigs, visuals: &Visuals) -> Option<Entity> {
    if let Some((e, _)) = rig_of(r, view, rigs) {
        return Some(e);
    }
    if r == FormId::PLAYER_REF.0 { return None; }
    visuals.iter().filter(|(_, v, _)| v.0 == r).find(|(_, _, p)| p.is_none_or(|p| visuals.get(p.parent()).map_or(true, |(_, v, _)| v.0 != r))).map(|(e, _, _)| e)
}

fn cached_visual_root(reference: u32, visuals: &Visuals, cache: &VisualRootCache) -> Option<Entity> {
    cache.entities(reference).iter().copied().find(|&entity| {
        visuals.get(entity).ok().is_some_and(|(_, visual, parent)| {
            visual.0 == reference
                && parent.is_none_or(|p| visuals.get(p.parent()).map_or(true, |(_, v, _)| v.0 != reference))
        })
    })
}

/// Cached root lookup for sibling systems (`nif_attachments`, `extra_camera`) [design].
pub(crate) fn root_of_cached(
    r: u32,
    view: ModelView,
    rigs: &Rigs,
    visuals: &Visuals,
    cache: Option<&VisualRootCache>,
) -> Option<Entity> {
    if let Some((e, _)) = rig_of(r, view, rigs) {
        return Some(e);
    }
    if r == FormId::PLAYER_REF.0 {
        return None;
    }
    if let Some(cache) = cache {
        return cached_visual_root(r, visuals, cache);
    }
    visuals
        .iter()
        .filter(|(_, v, _)| v.0 == r)
        .find(|(_, _, p)| p.is_none_or(|p| visuals.get(p.parent()).map_or(true, |(_, v, _)| v.0 != r)))
        .map(|(e, _, _)| e)
}

/// Zero-clone view of an actor's skeleton node names for per-frame mirror walks [design].
#[derive(Default)]
struct RigNamesRef<'a> {
    root: Option<Entity>,
    names: &'a [Option<String>],
    slots: Option<&'a EntityHashMap<usize>>,
}

fn walk_ref(
    root: Entity,
    nodes: &NodeQuery,
    is_rig_root: bool,
    out: &mut Vec<(Entity, Option<usize>)>,
    stack: &mut Vec<(Entity, Option<usize>)>,
) {
    out.clear();
    stack.clear();
    let top = if is_rig_root {
        out.push((root, None));
        Some(0)
    } else {
        None
    };
    if let Ok((_, _, Some(ch), _, _, _)) = nodes.get(root) {
        stack.extend(ch.iter().rev().map(|c| (c, top)));
    }
    while let Some((e, parent)) = stack.pop() {
        let at = out.len();
        out.push((e, parent));
        if let Ok((_, _, Some(ch), _, _, _)) = nodes.get(e) {
            stack.extend(ch.iter().rev().map(|c| (c, Some(at))));
        }
    }
}

fn name_of_ref<'a>(e: Entity, nodes: &'a NodeQuery, rig: &RigNamesRef<'a>) -> &'a str {
    let (name, renamed) = nodes.get(e).ok().map_or((None, false), |n| (n.0, n.4));
    borrowed_name(e, name, renamed, rig.root, |e| rig.name_of(e))
}

impl<'a> RigNamesRef<'a> {
    fn name_of(&self, entity: Entity) -> Option<&'a str> {
        let slot = *self.slots?.get(&entity)?;
        self.names[slot].as_deref()
    }
}

fn borrowed_name<'a>(
    entity: Entity,
    name: Option<&'a Name>,
    renamed: bool,
    rig_root: Option<Entity>,
    skeleton: impl FnOnce(Entity) -> Option<&'a str>,
) -> &'a str {
    let name = name.map(Name::as_str);
    if let (true, Some(name)) = (renamed, name) {
        return name;
    }
    if rig_root == Some(entity) {
        skeleton(entity).or(name).unwrap_or_default()
    } else {
        name.or_else(|| skeleton(entity)).unwrap_or_default()
    }
}

#[cfg(test)]
fn walk(root: Entity, nodes: &NodeQuery, rig: &RigNames) -> Vec<(Entity, Option<usize>)> {
    let mut out = Vec::new();
    walk_ref(root, nodes, rig.is_root(root), &mut out, &mut Vec::new());
    out
}

/// An actor's skeleton node names, by entity (its node entities carry no `Name`), and its
/// root entity (named by the skeleton, not by the `Name` the spawn gives it).
#[derive(Default)]
pub(crate) struct RigNames {
    root: Option<Entity>,
    names: EntityHashMap<String>,
}

impl RigNames {
    pub(crate) fn is_root(&self, e: Entity) -> bool {
        self.root == Some(e)
    }

    pub(crate) fn name_of(&self, e: Entity) -> Option<&str> {
        self.names.get(&e).map(String::as_str)
    }
}

pub(crate) fn rig_names(r: u32, view: ModelView, rigs: &Rigs) -> RigNames {
    rig_of(r, view, rigs)
        .map(|(root, a)| RigNames { root: Some(root), names: a.nodes.iter().zip(&a.skel.names).filter_map(|(e, n)| n.clone().map(|n| (*e, n))).collect() })
        .unwrap_or_default()
}

/// The node of that name under `root`: exactly, else without regard to case.
pub(crate) fn find(root: Entity, name: &str, nodes: &NodeQuery, rig: &RigNames) -> Option<Entity> {
    find_named(root, name, nodes, rig.root, |e| rig.name_of(e), &mut Vec::new())
}

fn find_ref(
    root: Entity, name: &str, nodes: &NodeQuery, rig: RigNamesRef<'_>, stack: &mut Vec<Entity>,
) -> Option<Entity> {
    find_named(root, name, nodes, rig.root, |e| rig.name_of(e), stack)
}

fn find_named<'a>(
    root: Entity, name: &str, nodes: &'a NodeQuery, rig_root: Option<Entity>,
    skeleton: impl Fn(Entity) -> Option<&'a str>, stack: &mut Vec<Entity>,
) -> Option<Entity> {
    let mut fallback = None;
    let exact = search_depth_first(root, nodes, rig_root == Some(root), stack, |entity, node| {
        let (live_name, renamed) = node.unwrap_or_default();
        let candidate = borrowed_name(entity, live_name, renamed, rig_root, &skeleton);
        if candidate == name {
            return true;
        }
        if fallback.is_none() && candidate.eq_ignore_ascii_case(name) {
            fallback = Some(entity);
        }
        false
    });
    exact.or(fallback)
}

/// Visit just the DFS frontier. Children are pushed in reverse to preserve authored order.
fn search_depth_first<'a>(
    root: Entity, nodes: &'a NodeQuery, include_root: bool, stack: &mut Vec<Entity>,
    mut matches: impl FnMut(Entity, Option<(Option<&'a Name>, bool)>) -> bool,
) -> Option<Entity> {
    stack.clear();
    let root_node = nodes.get(root).ok();
    if include_root && matches(root, root_node.as_ref().map(|n| (n.0, n.4))) {
        return Some(root);
    }
    if let Some((_, _, Some(children), _, _, _)) = root_node {
        stack.extend(children.iter().rev());
    }
    while let Some(entity) = stack.pop() {
        let node = nodes.get(entity).ok();
        if matches(entity, node.as_ref().map(|n| (n.0, n.4))) {
            return Some(entity);
        }
        if let Some((_, _, Some(children), _, _, _)) = node {
            stack.extend(children.iter().rev());
        }
    }
    None
}

type HeldModels = HashMap<(u32, ModelView, String), Held>;

fn remember_transform(view: ModelView, edit: &SceneEdit, held: &mut HeldModels) -> bool {
    match edit {
        SceneEdit::Translation { r, node, v } => {
            held.entry((r.0, view, node.clone())).or_default().translation = Some(Vec3::from(*v));
        }
        SceneEdit::Rotation { r, node, v } => {
            let [x, y, z] = v.map(f32::to_radians);
            held.entry((r.0, view, node.clone())).or_default().rotation = Some(Quat::from_euler(EulerRot::ZYX, z, y, x));
        }
        SceneEdit::Scale { r, node, v } => {
            held.entry((r.0, view, node.clone())).or_default().scale = Some(*v);
        }
        _ => return false,
    }
    true
}

/// Resolve an opaque published identity only inside the actual current model.
/// Entity bits include the generation; live query membership rejects stale rig
/// selections, and ancestry rejects a node moved outside this model subtree.
pub(crate) fn bound_entity(root: Entity, identity: SceneIdentity, nodes: &NodeQuery, rig: &RigNames) -> Option<Entity> {
    bound_entity_ref(root, identity, nodes, rig.is_root(root), &mut Vec::new())
}

fn bound_entity_ref(
    root: Entity, identity: SceneIdentity, nodes: &NodeQuery, is_rig_root: bool, stack: &mut Vec<Entity>,
) -> Option<Entity> {
    if identity.model != root.to_bits() || nodes.get(root).is_err() {
        return None;
    }
    let target = Entity::try_from_bits(identity.node)?;
    search_depth_first(root, nodes, is_rig_root, stack, |entity, node| {
        entity == target && node.is_some()
    })
}

/// The usual shallow hierarchy can validate a generational identity without walking
/// siblings. A deeper hierarchy uses the existing walk to preserve its full range.
fn bound_entity_fast(
    root: Entity,
    identity: SceneIdentity,
    parents: &Query<&ChildOf>,
    nodes: &NodeQuery,
    is_rig_root: bool,
    deep: impl FnOnce() -> Option<Entity>,
) -> Option<Entity> {
    if identity.model != root.to_bits() {
        return None;
    }
    let target = Entity::try_from_bits(identity.node)?;
    nodes.get(target).ok()?;
    if target == root {
        return is_rig_root.then_some(root);
    }
    let mut at = target;
    for _ in 0..32 {
        at = parents.get(at).ok()?.parent();
        nodes.get(at).ok()?;
        if at == root {
            return Some(target);
        }
    }
    deep()
}

fn hold_value(edit: &SceneEdit, held: &mut OrderedHeld, order: u64) -> bool {
    match edit {
        SceneEdit::Translation { v, .. } => {
            held.value.translation = Some(Vec3::from(*v));
            held.order[0] = order;
        }
        SceneEdit::Rotation { v, .. } => {
            let [x, y, z] = v.map(f32::to_radians);
            held.value.rotation = Some(Quat::from_euler(EulerRot::ZYX, z, y, x));
            held.order[1] = order;
        }
        SceneEdit::Scale { v, .. } => {
            held.value.scale = Some(*v);
            held.order[2] = order;
        }
        _ => return false,
    }
    true
}

fn merge_held(target: &mut OrderedHeld, source: OrderedHeld) {
    if source.value.translation.is_some() && source.order[0] > target.order[0] {
        target.value.translation = source.value.translation;
        target.order[0] = source.order[0];
    }
    if source.value.rotation.is_some() && source.order[1] > target.order[1] {
        target.value.rotation = source.value.rotation;
        target.order[1] = source.order[1];
    }
    if source.value.scale.is_some() && source.order[2] > target.order[2] {
        target.value.scale = source.value.scale;
        target.order[2] = source.order[2];
    }
}

/// A held rotation is in the scripts' angles, whose rotation is the transpose (the
/// inverse) of the one a node is drawn with (`fnv_game::nif_blocks::SceneNode::rotation`).
fn apply_value(entity: Entity, held: Held, nodes: &mut NodeQuery) -> bool {
    let Ok((_, current, _, _, _, _)) = nodes.get(entity) else { return false };
    let next = Transform {
        translation: held.translation.unwrap_or(current.translation),
        rotation: held.rotation.map_or(current.rotation, |q| q.inverse()),
        scale: held.scale.map_or(current.scale, Vec3::splat),
    };
    if next.translation.to_array().map(f32::to_bits) == current.translation.to_array().map(f32::to_bits)
        && next.rotation.to_array().map(f32::to_bits) == current.rotation.to_array().map(f32::to_bits)
        && next.scale.to_array().map(f32::to_bits) == current.scale.to_array().map(f32::to_bits)
    {
        return false;
    }
    let Ok((_, mut transform, _, _, _, _)) = nodes.get_mut(entity) else { return false };
    *transform = next;
    true
}

#[cfg(test)]
fn apply_held(root: Entity, node: &str, held: Held, nodes: &mut NodeQuery, rig: &RigNames) {
    if let Some(entity) = find(root, node, nodes, rig) {
        apply_value(entity, held, nodes);
    }
}

fn tell_pose(node: &mut SceneNode, transform: Transform) {
    let (z, y, x) = transform.rotation.inverse().to_euler(EulerRot::ZYX);
    node.translation = transform.translation.to_array();
    node.rotation = [x.to_degrees(), y.to_degrees(), z.to_degrees()];
    node.scale = transform.scale.x;
}

/// The material side of [`mirror`]: the data files, the shapes' materials, the assets.
type Materials<'w, 's> = (Option<Res<'w, GameData>>, DrawnMaterials<'w, 's>, Option<ResMut<'w, Assets<NifMaterial>>>);

/// The roots of created items (`nvf_play::dropped`) and the entities with children: an
/// item whose shapes hang straight from its root is drawn flat.
type Dropped<'w, 's> = (Query<'w, 's, (&'static nvf_play::dropped::DroppedRoot, Option<&'static nvf_play::dropped::DroppedModel>, Option<&'static Children>)>, Query<'w, 's, (), With<Children>>);

/// On the node of a light a script attached (JIP's AttachLight) to the player's or an actor's
/// model: it goes with them, so the bounce light's capture leaves it out of the room
/// (rtgi_collect/capture.rs) [design]. Said when it is attached, as the player's rigs hang under
/// the world's root and not under its reference.
#[derive(Component)]
pub(crate) struct OnActor;

/// Per-frame O(1) lookup index for [`mirror_game`], built with a single scan over
/// `rigs`, `dropped`, and `visuals` instead of rescanning every `RefVisual` for each
/// watched or edited reference (`O(V + R + D + W)` instead of `O(W * V)`).
#[derive(Default)]
struct MirrorIndex<'a> {
    player_third: Option<IndexedRig<ActorRig>>,
    player_first: Option<IndexedRig<ActorRig>>,
    rigs_by_ref: HashMap<u32, IndexedRig<&'a ActorRig>>,
    visual_roots: HashMap<u32, Entity>,
    flat_by_ref: HashMap<u32, &'a str>,
}

// The slot map is built once per requested rig per mirror pass. The names
// themselves always remain in the shared skeleton.
struct IndexedRig<T> {
    root: Entity,
    rig: T,
    name_slots: OnceCell<EntityHashMap<usize>>,
}

impl<T> IndexedRig<T> {
    fn new((root, rig): (Entity, T)) -> Self {
        Self { root, rig, name_slots: OnceCell::new() }
    }
}

impl<'a> MirrorIndex<'a> {
    fn build_from_cache(
        wanted_refs: &HashSet<u32>,
        rigs: &'a Rigs,
        visuals: &Visuals,
        (roots, nested): &'a Dropped,
        cache: &VisualRootCache,
    ) -> Self {
        if wanted_refs.is_empty() {
            return Self::default();
        }
        let (actors, player) = rigs;
        let (player_third, player_first) = if wanted_refs.contains(&FormId::PLAYER_REF.0) {
            match player.as_deref() {
                Some(p) => (p.script_rig(false), p.script_rig(true)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        let mut rigs_by_ref = HashMap::new();
        for (e, a) in actors.iter() {
            if wanted_refs.contains(&a.reference) {
                rigs_by_ref.entry(a.reference).or_insert_with(|| IndexedRig::new((e, a)));
            }
        }
        let mut flat_by_ref = HashMap::new();
        for (d, m, ch) in roots.iter() {
            if wanted_refs.contains(&d.0)
                && !flat_by_ref.contains_key(&d.0)
                && ch.is_some_and(|c| c.iter().all(|e| !nested.contains(e)))
            {
                flat_by_ref.insert(d.0, flat_model_path(m));
            }
        }
        let mut visual_roots = HashMap::new();
        for &r in wanted_refs {
            if r == FormId::PLAYER_REF.0 || rigs_by_ref.contains_key(&r) {
                continue;
            }
            if let Some(e) = cached_visual_root(r, visuals, cache) {
                visual_roots.insert(r, e);
            }
        }
        Self {
            player_third: player_third.map(IndexedRig::new),
            player_first: player_first.map(IndexedRig::new),
            rigs_by_ref,
            visual_roots,
            flat_by_ref,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn build(
        wanted_refs: &HashSet<u32>,
        rigs: &'a Rigs,
        visuals: &Visuals,
        (roots, nested): &'a Dropped,
    ) -> Self {
        if wanted_refs.is_empty() {
            return Self::default();
        }
        let (actors, player) = rigs;
        let (player_third, player_first) = if wanted_refs.contains(&FormId::PLAYER_REF.0) {
            match player.as_deref() {
                Some(p) => (p.script_rig(false), p.script_rig(true)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        let mut rigs_by_ref = HashMap::new();
        for (e, a) in actors.iter() {
            if wanted_refs.contains(&a.reference) {
                rigs_by_ref.entry(a.reference).or_insert_with(|| IndexedRig::new((e, a)));
            }
        }
        let mut flat_by_ref = HashMap::new();
        for (d, m, ch) in roots.iter() {
            if wanted_refs.contains(&d.0)
                && !flat_by_ref.contains_key(&d.0)
                && ch.is_some_and(|c| c.iter().all(|e| !nested.contains(e)))
            {
                // The drop's path is under meshes already; the tables here take it without.
                flat_by_ref.insert(d.0, flat_model_path(m));
            }
        }
        let needs_visuals = wanted_refs
            .iter()
            .any(|&r| r != FormId::PLAYER_REF.0 && !rigs_by_ref.contains_key(&r));
        let mut visual_roots = HashMap::new();
        if needs_visuals {
            for (e, v, p) in visuals.iter() {
                if !wanted_refs.contains(&v.0)
                    || v.0 == FormId::PLAYER_REF.0
                    || rigs_by_ref.contains_key(&v.0)
                    || visual_roots.contains_key(&v.0)
                {
                    continue;
                }
                if p.is_none_or(|p| visuals.get(p.parent()).map_or(true, |(_, pv, _)| pv.0 != v.0)) {
                    visual_roots.insert(v.0, e);
                }
            }
        }
        Self {
            player_third: player_third.map(IndexedRig::new),
            player_first: player_first.map(IndexedRig::new),
            rigs_by_ref,
            visual_roots,
            flat_by_ref,
        }
    }

    fn rig_entry(&self, r: u32, view: ModelView) -> Option<(Entity, &ActorRig, &OnceCell<EntityHashMap<usize>>)> {
        if r == FormId::PLAYER_REF.0 {
            if view == ModelView::Reference { return None; }
            let player = selected_player_rig(
                view, || self.player_third.as_ref(), || self.player_first.as_ref(),
            )?;
            return Some((player.root, &player.rig, &player.name_slots));
        }
        let entry = self.rigs_by_ref.get(&r)?;
        Some((entry.root, entry.rig, &entry.name_slots))
    }

    fn rig_of(&self, r: u32, view: ModelView) -> Option<(Entity, &ActorRig)> {
        self.rig_entry(r, view).map(|(root, rig, _)| (root, rig))
    }

    fn root_of(&self, r: u32, view: ModelView) -> Option<Entity> {
        if let Some((e, _)) = self.rig_of(r, view) {
            return Some(e);
        }
        if r == FormId::PLAYER_REF.0 { return None; }
        self.visual_roots.get(&r).copied()
    }

    fn rig_names_ref(&self, r: u32, view: ModelView) -> RigNamesRef<'_> {
        let Some((root, rig, slots)) = self.rig_entry(r, view) else { return RigNamesRef::default() };
        let names = &rig.skel.names;
        let slots = slots.get_or_init(|| {
            rig.nodes.iter().zip(names).enumerate().filter_map(|(i, (&e, name))| {
                name.as_ref().map(|_| (e, i))
            }).collect()
        });
        RigNamesRef { root: Some(root), names, slots: Some(slots) }
    }

    fn drawn_flat(&self, r: u32) -> Option<&str> {
        self.flat_by_ref.get(&r).copied()
    }
}

fn edit_ref(edit: &SceneEdit) -> Option<FormId> {
    match edit {
        SceneEdit::Translation { r, .. }
        | SceneEdit::Rotation { r, .. }
        | SceneEdit::Scale { r, .. }
        | SceneEdit::Flags { r, .. }
        | SceneEdit::ChildFlags { r, .. }
        | SceneEdit::Rename { r, .. }
        | SceneEdit::Remove { r, .. }
        | SceneEdit::Insert { r, .. }
        | SceneEdit::Attach { r, .. }
        | SceneEdit::Light { r, .. }
        | SceneEdit::Material { r, .. }
        | SceneEdit::AlphaProperty { r, .. }
        | SceneEdit::StencilProperty { r, .. }
        | SceneEdit::Particle { r, .. } => Some(*r),
        SceneEdit::ForModel { edit, .. } => edit_ref(edit),
    }
}

/// The model of `r` when it is a created item drawn as flat shapes (no node entities).
fn flat_model_path(model: Option<&nvf_play::dropped::DroppedModel>) -> &str {
    let path = model.map(|m| m.0.as_str()).unwrap_or_default();
    path.get(..7).filter(|p| p.eq_ignore_ascii_case("meshes\\")).map_or(path, |_| &path[7..])
}

#[cfg(test)]
fn drawn_flat(r: u32, (roots, nested): &Dropped) -> Option<String> {
    roots.iter().find(|(d, _, ch)| d.0 == r && ch.is_some_and(|c| c.iter().all(|e| !nested.contains(e))))
        .map(|(_, model, _)| flat_model_path(model).to_owned())
}

/// The shapes' meshes, for SUP's NifBlockGetVerticles.
type Shapes<'w, 's> = (Query<'w, 's, &'static Mesh3d>, Option<Res<'w, Assets<Mesh>>>);

type MetadataTicks = (
    Option<Ref<'static, Children>>,
    Option<Ref<'static, ChildOf>>,
    Option<Ref<'static, NifHidden>>,
    Option<Ref<'static, Name>>,
    Option<Ref<'static, RenamedNifNode>>,
    Option<Ref<'static, crate::nif_attachments::AttachedNode>>,
    Option<Ref<'static, GlobalTransform>>,
    Option<Ref<'static, Aabb>>,
);
type OwnerTicks<'w, 's> = Query<'w, 's, (Entity, MetadataTicks, Option<Ref<'static, Transform>>)>;

#[derive(bevy::ecs::system::SystemParam)]
struct MirrorNodeSet<'w, 's> {
    set: ParamSet<'w, 's, (NodeQuery<'w, 's>, OwnerTicks<'w, 's>)>,
}

#[cfg(test)]
#[derive(bevy::ecs::system::SystemParam)]
struct ChangedNodes<'w, 's> {
    ticks: Query<'w, 's, MetadataTicks>,
}

fn metadata_flags(
    (children, parent, hidden, name, renamed, attached, global, bounds): bevy::ecs::query::QueryItem<'_, '_, MetadataTicks>,
) -> (bool, bool) {
    let metadata = children.is_some_and(|v| v.is_changed()) || parent.is_some_and(|v| v.is_changed())
        || hidden.is_some_and(|v| v.is_changed()) || name.is_some_and(|v| v.is_changed())
        || renamed.is_some_and(|v| v.is_changed()) || attached.is_some_and(|v| v.is_changed());
    let bounds = global.is_some_and(|v| v.is_changed()) || bounds.is_some_and(|v| v.is_changed());
    (metadata, bounds)
}

enum MirrorNodes<'a, 'w, 's> {
    Live(&'a mut MirrorNodeSet<'w, 's>),
    #[cfg(test)]
    Fixture(NodeQuery<'w, 's>, Option<&'a ChangedNodes<'w, 's>>),
}

impl MirrorNodes<'_, '_, '_> {
    fn nodes(&mut self) -> NodeQuery<'_, '_> {
        match self {
            Self::Live(nodes) => nodes.set.p0(),
            #[cfg(test)]
            Self::Fixture(nodes, _) => nodes.reborrow(),
        }
    }

    fn tracks_changes(&self) -> bool {
        match self {
            Self::Live(_) => true,
            #[cfg(test)]
            Self::Fixture(_, changed) => changed.is_some(),
        }
    }

    fn collect_changes(&mut self, models: &PublishedModels, changes: &mut PublicationChanges) {
        match self {
            Self::Live(nodes) => {
                let ticks = nodes.set.p1();
                for (entity, metadata, transform) in ticks.iter_many(models.owners.keys().copied()).flatten() {
                    let (metadata, bounds) = metadata_flags(metadata);
                    let pose = transform.is_some_and(|v| v.is_changed());
                    if metadata || bounds || pose {
                        changes.record_owner_flags(&models.owners[&entity], metadata, bounds, pose);
                    }
                }
            }
            #[cfg(test)]
            Self::Fixture(nodes, Some(changed)) => {
                let mut lens = nodes.transmute_lens_filtered::<Entity, Changed<Transform>>();
                let poses = lens.query();
                for (&entity, slots) in &models.owners {
                    let (metadata, bounds) = changed.ticks.get(entity).map_or((false, false), metadata_flags);
                    let pose = poses.contains(entity);
                    if metadata || bounds || pose {
                        changes.record_owner_flags(slots, metadata, bounds, pose);
                    }
                }
            }
            #[cfg(test)]
            Self::Fixture(_, None) => {}
        }
    }
}

impl PublicationChanges {
    fn record_owner_flags(&mut self, slots: &[OwnerSlot], metadata: bool, bounds: bool, pose: bool) {
        for &(owner, slot) in slots {
            if metadata {
                self.rebuild.insert(owner);
            }
            if let (true, Some(slot)) = (bounds, slot) {
                self.bounds.entry(owner).or_default().push(slot);
            }
            if let (true, Some(slot)) = (pose, slot) {
                self.poses.entry(owner).or_default().push(slot);
            }
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct RemovedNodes<'w, 's> {
    hidden: RemovedComponents<'w, 's, NifHidden>,
    children: RemovedComponents<'w, 's, Children>,
    parent: RemovedComponents<'w, 's, ChildOf>,
    transform: RemovedComponents<'w, 's, Transform>,
    attached: RemovedComponents<'w, 's, crate::nif_attachments::AttachedNode>,
    aabb: RemovedComponents<'w, 's, Aabb>,
    global: RemovedComponents<'w, 's, GlobalTransform>,
    name: RemovedComponents<'w, 's, Name>,
    renamed: RemovedComponents<'w, 's, RenamedNifNode>,
}

impl RemovedNodes<'_, '_> {
    fn drain_into(&mut self, out: &mut HashSet<Entity>, bounds: &mut HashSet<Entity>) {
        out.extend(self.hidden.read());
        out.extend(self.children.read());
        out.extend(self.parent.read());
        out.extend(self.transform.read());
        out.extend(self.attached.read());
        bounds.extend(self.aabb.read());
        bounds.extend(self.global.read());
        out.extend(self.name.read());
        out.extend(self.renamed.read());
    }

    fn drain(&mut self) {
        self.hidden.read().for_each(drop);
        self.children.read().for_each(drop);
        self.parent.read().for_each(drop);
        self.transform.read().for_each(drop);
        self.attached.read().for_each(drop);
        self.aabb.read().for_each(drop);
        self.global.read().for_each(drop);
        self.name.read().for_each(drop);
        self.renamed.read().for_each(drop);
    }
}

#[allow(clippy::too_many_arguments)]
fn mirror(
    mut script: Option<ResMut<ScriptState>>,
    rigs: Rigs,
    visuals: Visuals,
    visual_cache: Option<Res<VisualRootCache>>,
    parents: Query<&ChildOf>,
    mut nodes: MirrorNodeSet,
    mut removed_nodes: RemovedNodes,
    commands: Commands,
    mut mem: Local<Memory>,
    materials: Materials,
    shapes: Shapes,
    extra: Extra,
    dropped: Dropped,
) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        removed_nodes.drain();
        mem.published_models.clear();
        mem.flat_published.clear();
        mem.publication_session = None;
        return;
    };
    mirror_game_with_nodes(
        &mut rt.game,
        rigs,
        visuals,
        parents,
        MirrorNodes::Live(&mut nodes),
        Some(&mut removed_nodes),
        commands,
        &mut mem,
        materials,
        shapes,
        extra,
        dropped,
        visual_cache.as_deref(),
    );
}

/// The real mirror producer, separated from ScriptState acquisition so authored
/// CPU controls can exercise the PlayerBody-to-script-to-ECS pipeline without a
/// game-data loader or renderer.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
fn mirror_game(
    game: &mut fnv_game::game::Game<'_>,
    rigs: Rigs,
    visuals: Visuals,
    parents: Query<&ChildOf>,
    nodes: NodeQuery,
    commands: Commands,
    mem: &mut Memory,
    materials: Materials,
    shapes: Shapes,
    extra: Extra,
    dropped: Dropped,
) {
    mirror_game_impl(game, rigs, visuals, parents, nodes, None, None, commands, mem, materials, shapes, extra, dropped, None);
}

// Existing CPU fixtures supply separate queries so they can compare against the
// original change-tick path.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn mirror_game_impl<'w, 's>(
    game: &mut fnv_game::game::Game<'_>,
    rigs: Rigs,
    visuals: Visuals,
    parents: Query<&ChildOf>,
    nodes: NodeQuery<'w, 's>,
    changed_nodes: Option<&ChangedNodes<'w, 's>>,
    removed_nodes: Option<&mut RemovedNodes>,
    commands: Commands,
    mem: &mut Memory,
    materials: Materials,
    shapes: Shapes,
    extra: Extra,
    dropped: Dropped,
    visual_cache: Option<&VisualRootCache>,
) {
    mirror_game_with_nodes(
        game, rigs, visuals, parents, MirrorNodes::Fixture(nodes, changed_nodes), removed_nodes,
        commands, mem, materials, shapes, extra, dropped, visual_cache,
    );
}

#[allow(clippy::too_many_arguments)]
fn mirror_game_with_nodes(
    game: &mut fnv_game::game::Game<'_>,
    rigs: Rigs,
    visuals: Visuals,
    parents: Query<&ChildOf>,
    mut queries: MirrorNodes,
    removed_nodes: Option<&mut RemovedNodes>,
    mut commands: Commands,
    mem: &mut Memory,
    (data, drawn, mut assets): Materials,
    (shapes, meshes): Shapes,
    (globals, boxes, mut particles, world, sim): Extra,
    dropped: Dropped,
    visual_cache: Option<&VisualRootCache>,
) {
    let Memory {
        logged,
        held,
        bound_held,
        pending_held,
        edit_order,
        tables,
        materials,
        alpha_props,
        stencil_props,
        owned,
        alpha_promoted_opaque,
        attachment_materials,
        attachment_alpha,
        attachment_stencil,
        props,
        files,
        flat_revision,
        flat_published,
        bounds_scratch,
        bounds_out,
        sphere_scratch,
        walk_scratch,
        walk_stack,
        search_stack,
        dirty_refs,
        pose_dirty_refs,
        removed_entities,
        removed_bounds,
        published_models,
        publication_changes: changes,
        publication_session,
        publication_has_data,
    } = mem;
    let session = game.scene.attachment_session();
    let has_data = data.is_some();
    if publication_session.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &session))
        || *publication_has_data != has_data
        || data.as_ref().is_some_and(|data| data.is_changed())
    {
        published_models.clear();
        flat_published.clear();
        files.clear();
        tables.clear();
        props.clear();
        *publication_session = Some(session);
        *publication_has_data = has_data;
    }
    game.scene.use_separate_player_models();
    let edits = game.scene.take_targeted_edits();
    dirty_refs.clear();
    pose_dirty_refs.clear();
    for queued in &edits {
        if let Some(r) = edit_ref(&queued.edit) {
            if matches!(&queued.edit, SceneEdit::Translation { .. } | SceneEdit::Rotation { .. } | SceneEdit::Scale { .. }) {
                // Script setters may already have written a provisional pose in the mirror.
                pose_dirty_refs.insert(r.0);
            } else {
                dirty_refs.insert(r.0);
            }
        }
    }
    dirty_refs.extend(held.keys().map(|(r, _, _)| *r));
    removed_entities.clear();
    removed_bounds.clear();
    if let Some(removed) = removed_nodes {
        removed.drain_into(removed_entities, removed_bounds);
    }
    // Collect watched refs and wanted vertices upfront so a single per-frame pass
    // indexes rigs, flat drops, and RefVisual roots for every ref touched this frame.
    let mut watched: Vec<FormId> = game.scene.watched().collect();
    // The player's and created references' trees, every frame from the first, when the
    // load order's scripts use NIF block functions; a load order without them walks
    // only the watched trees (docs/design/nif-blocks.md, #2133, #5247).
    if game.scene.tells_created_trees() {
        let mut seen_watched: HashSet<u32> = watched.iter().map(|r| r.0).collect();
        let created = rigs.0.iter().map(|(_, a)| a.reference).filter(|r| r >> 24 == 0xFF).chain(dropped.0.iter().map(|(d, _, _)| d.0));
        for r in std::iter::once(FormId::PLAYER_REF.0).chain(created) {
            if seen_watched.insert(r) {
                watched.push(FormId(r));
            }
        }
    }
    let wanted: Vec<(FormId, String)> = game.scene.wanted_vertices().cloned().collect();
    let mut wanted_refs: HashSet<u32> = HashSet::with_capacity(
        edits.len() + held.len() + pending_held.len() + bound_held.len() + watched.len() + wanted.len(),
    );
    for queued in &edits {
        if let Some(r) = edit_ref(&queued.edit) {
            wanted_refs.insert(r.0);
        }
    }
    wanted_refs.extend(held.keys().map(|(r, _, _)| *r));
    wanted_refs.extend(pending_held.keys().map(|(r, _, _)| *r));
    wanted_refs.extend(bound_held.keys().map(|(r, _, _)| *r));
    wanted_refs.extend(watched.iter().map(|r| r.0));
    wanted_refs.extend(wanted.iter().map(|(r, _)| r.0));
    let index = if wanted_refs.is_empty() {
        MirrorIndex::default()
    } else if let Some(visual_cache) = visual_cache {
        MirrorIndex::build_from_cache(&wanted_refs, &rigs, &visuals, &dropped, visual_cache)
    } else {
        MirrorIndex::build(&wanted_refs, &rigs, &visuals, &dropped)
    };
    let mut nodes = queries.nodes();
    let mut edits_rest = Vec::new();
    for queued in edits {
        let (view, edit) = queued.edit.into_model();
        let Some(r) = edit_ref(&edit) else { continue };
        let view = concrete_view(r.0, view);
        // File-only publications deliberately keep their original legacy contract:
        // transforms are remembered even when no RefVisual root can be resolved,
        // and non-transforms still reach the original name-based handlers below.
        if queued.target == SceneTarget::Legacy && index.drawn_flat(r.0).is_some() {
            if remember_transform(view, &edit, held) {
                *flat_revision = flat_revision.wrapping_add(1);
            } else {
                edits_rest.push((view, edit, None));
            }
            continue;
        }
        // Never wrap chronology and let an old entity request beat a later one.
        // The file-only legacy route above keeps its existing behavior.
        let Some(order) = edit_order.checked_add(1) else { continue };
        *edit_order = order;
        let root = index.root_of(r.0, view);
        if matches!(queued.target, SceneTarget::Legacy | SceneTarget::Model(_)) {
            let captured = match queued.target { SceneTarget::Model(model) => Some(model), _ => None };
            if captured.is_some_and(|model| root.is_none_or(|root| root.to_bits() != model || nodes.get(root).is_err())) {
                continue;
            }
            let name = match &edit {
                SceneEdit::Translation { node, .. } | SceneEdit::Rotation { node, .. }
                | SceneEdit::Scale { node, .. } => Some(node),
                _ => None,
            };
            if let Some(name) = name {
                let model = captured.or_else(|| root.filter(|root| nodes.get(*root).is_ok()).map(Entity::to_bits));
                let pending = pending_held.entry((r.0, view, name.clone())).or_default();
                // Acquiring the first root must retain the other TRS components
                // requested while cold. An explicit request in a new model replaces
                // a pending value from the old model; absence never unpins one.
                if let Some(model) = model {
                    if pending.model.is_some_and(|old| old != model) { pending.value = OrderedHeld::default(); }
                    pending.model = Some(model);
                }
                hold_value(&edit, &mut pending.value, order);
                continue;
            }
            // Main's prepublication structural edits are consume-once name lookups
            // on an already drawn root, never deferred destructive requests.
            if root.is_some() { edits_rest.push((view, edit, None)); }
            continue;
        }
        let Some(root) = root else { continue };
        let entity = match queued.target {
            SceneTarget::Node(identity) => {
                let is_rig_root = index.rig_of(r.0, view).is_some();
                let Some(entity) = bound_entity_fast(root, identity, &parents, &nodes, is_rig_root, || {
                    bound_entity_ref(root, identity, &nodes, is_rig_root, search_stack)
                }) else { continue };
                if matches!(&edit, SceneEdit::Translation { .. } | SceneEdit::Rotation { .. } | SceneEdit::Scale { .. }) {
                    let value = bound_held.entry((r.0, view, identity)).or_insert_with(|| {
                        pose_dirty_refs.insert(r.0);
                        OrderedHeld::default()
                    });
                    hold_value(&edit, value, order);
                    continue;
                }
                entity
            }
            SceneTarget::Legacy | SceneTarget::Model(_) | SceneTarget::Missing => continue,
        };
        edits_rest.push((view, edit, Some(entity)));
    }
    // The private material copies made in this drain, by shape (`SceneEdit::Material`).
    let mut made_now: HashMap<Entity, Handle<NifMaterial>> = HashMap::new();
    for (view, edit, entity) in edits_rest {
        let Some(r) = edit_ref(&edit) else { continue };
        let Some(root) = index.root_of(r.0, view) else { continue };
        // Cold compatibility and the legacy file path resolve once by name/index. Keeping
        // an absent entity is significant: particle/material handlers historically
        // did work before or without finding a concrete shape.
        let entity = entity.or_else(|| match &edit {
            SceneEdit::ChildFlags { node, child, .. } => find_ref(root, node, &nodes, index.rig_names_ref(r.0, view), search_stack)
                .and_then(|p| nodes.get(p).ok().and_then(|(_, _, ch, _, _, _)| ch.and_then(|c| c.iter().nth(*child)))),
            SceneEdit::Insert { target, .. } | SceneEdit::Attach { target, .. } | SceneEdit::Light { target, .. } => find_ref(root, target, &nodes, index.rig_names_ref(r.0, view), search_stack),
            SceneEdit::Flags { node, .. } | SceneEdit::Rename { node, .. }
            | SceneEdit::Remove { node, .. } | SceneEdit::Material { node, .. }
            | SceneEdit::AlphaProperty { node, .. } | SceneEdit::StencilProperty { node, .. }
            | SceneEdit::Particle { node, .. } => find_ref(root, node, &nodes, index.rig_names_ref(r.0, view), search_stack),
            _ => None,
        });
        match edit {
            SceneEdit::ForModel { .. } => {}
            SceneEdit::Translation { .. } | SceneEdit::Rotation { .. } | SceneEdit::Scale { .. } => {}
            // Published ChildFlags captures the actual child identity; the cold
            // compatibility branch resolves its name/index once above.
            SceneEdit::Flags { flags, .. } | SceneEdit::ChildFlags { flags, .. } => {
                if let Some(entity) = entity {
                    let hidden = flags & 1 != 0;
                    // Compare at execution so sequential flag edits see one another.
                    commands.entity(entity).queue(move |mut entity: bevy::ecs::world::EntityWorldMut| {
                        match (hidden, entity.contains::<NifHidden>()) {
                            (true, false) => { entity.insert(NifHidden); }
                            (false, true) => { entity.remove::<NifHidden>(); }
                            _ => {}
                        }
                        let visibility = if hidden { Visibility::Hidden } else { Visibility::Inherited };
                        if !entity.get_mut::<crate::player_body::BipedShape>().is_some_and(|mut shape| shape.remember_visibility(visibility))
                            && entity.get::<Visibility>() != Some(&visibility)
                        {
                            entity.insert(visibility);
                        }
                    });
                }
            }
            SceneEdit::Rename { node, to, .. } => {
                if let Some(entity) = entity {
                    commands.entity(entity).insert((Name::new(to.clone()), RenamedNifNode));
                    if let Some(value) = held.remove(&(r.0, view, node)) {
                        held.insert((r.0, view, to), value);
                        *flat_revision = flat_revision.wrapping_add(1);
                    }
                }
            }
            SceneEdit::Remove { node, .. } => {
                if let Some(entity) = entity {
                    commands.entity(entity).despawn();
                    bound_held.retain(|(reference, model, identity), _| !(*reference == r.0 && *model == view && identity.node == entity.to_bits()));
                }
                if held.remove(&(r.0, view, node)).is_some() {
                    *flat_revision = flat_revision.wrapping_add(1);
                }
            }
            SceneEdit::Insert { name, as_parent, .. } => {
                let Some(t) = entity else { continue };
                let new = commands.spawn((Name::new(name), Transform::IDENTITY, Visibility::Inherited, InsertedNode)).id();
                if as_parent {
                    let above = parents.get(t).map(|p| p.parent()).unwrap_or(root);
                    commands.entity(above).add_child(new);
                    commands.entity(new).add_child(t);
                } else {
                    commands.entity(t).add_child(new);
                }
            }
            // The attachment producer consumed structural registration before this
            // mirror, with a deferred-command barrier before publication.
            SceneEdit::Attach { .. } => {}
            // JIP's AttachLight: a node of that name under the target at the offset, lit
            // by the LIGH's colour, brightness and radius as a muzzle flash's light is
            // (`crate::shot_fx`; docs/spec-notes/ext-unlisted-commands.md §2.1).
            SceneEdit::Light { target, name, light, offset, .. } => {
                let Some(t) = entity else { continue };
                let data = world.as_deref().and_then(|w| fnv_world::lighting::light_data(w.lo, w.schema, light.0));
                let new = commands.spawn((Name::new(name), Transform::from_translation(Vec3::from(offset)), Visibility::Inherited)).id();
                // Under the player's or an actor's node, said here: their rigs need not be above it.
                if r.0 == FormId::PLAYER_REF.0 || index.rig_of(r.0, view).is_some() {
                    commands.entity(new).insert(OnActor);
                }
                if let Some(l) = data.filter(|l| l.radius > 0.0) {
                    let color = crate::lights::display_color(l.color.map(|b| b as f32 / 255.0));
                    let intensity = crate::lights::lumens(l.fade.max(0.0), crate::sky::light_unit());
                    // It casts lamp shadows as a placed light does (`crate::light_shadows`).
                    commands.entity(new).insert((
                        PointLight { color, intensity, range: l.radius, shadow_maps_enabled: false, ..default() },
                        crate::light_shadows::ShadowSource(crate::light_shadows::SourceKind::Attached),
                    ));
                    info!("nif mirror: light {:08X} on {:08X}'s {target}, radius {:.0}", light.0, r.0, l.radius);
                }
                commands.entity(t).add_child(new);
            }
            // A placed or attached/overlay model's particle system of that name (or
            // emitting from a node of that name), changed while it lives (JohnnyGuitar's
            // SetNiPSysModifierValue / SetParticleEmitterSpawnRate). Attached nodes
            // mutate only their own instance's emitter, never a namesake placed system.
            SceneEdit::Particle { node, id, v, .. } => {
                let attached = entity.and_then(|e| nodes.get(e).ok()).and_then(|n| n.5).cloned();
                if let Some(attached) = attached {
                    let Some(owner) = attached.emitter_owner else { continue };
                    if let Some(p) = particles.as_deref_mut() {
                        for d in crate::particles::instance_systems(p, owner) {
                            if d.name.eq_ignore_ascii_case(&node) || d.emitter.object.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&node)) {
                                crate::particles::set_script_value(d, id, v);
                            }
                        }
                    }
                    continue;
                }
                if let Some(p) = particles.as_deref_mut() {
                    for d in crate::particles::placed_systems(p, r.0) {
                        if d.name.eq_ignore_ascii_case(&node) || d.emitter.object.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(&node)) {
                            crate::particles::set_script_value(d, id, v);
                        }
                    }
                }
            }
            // The mirror has the value already; the shape is drawn with its own copy of
            // the material from now on [hypothesis: the original's change is this
            // reference's; the page's note puts an inventory reference's on the base].
            SceneEdit::Material { node, id, v, .. } => {
                // The player's base MODL is not an owned first-person shape source.
                // Refuse this unqualified path instead of borrowing third-person data.
                let attached = entity.and_then(|e| nodes.get(e).ok()).and_then(|n| n.5).cloned();
                let vals = if let Some(attached) = attached {
                    let Some(initial) = attached.material else { continue };
                    let values = attachment_materials.entry(entity.expect("attached entity")).or_insert(initial);
                    values[id] = v;
                    *values
                } else {
                    let start = if view != ModelView::FirstPerson {
                        data.as_deref().and_then(|d| {
                            let model = fnv_game::nif_blocks::model_of(game, r).unwrap_or_default();
                            let table = tables.entry(model.clone()).or_insert_with(|| material_table(d, &model));
                            let base = node.split(':').next().unwrap_or(&node);
                            table.get(&node).or_else(|| table.get(base)).copied()
                        })
                    } else {
                        None
                    }
                    .or_else(|| entity.and_then(|e| live_material_values(e, &drawn, assets.as_deref())));
                    let Some(start) = start else { continue };
                    let vals = materials.entry((r.0, view, node.clone())).or_insert(start);
                    vals[id] = v;
                    *flat_revision = flat_revision.wrapping_add(1);
                    *vals
                };
                let Some(e) = entity else { continue };
                let mut promoted = alpha_promoted_opaque.contains(&e);
                mutate_shape_material(e, &drawn, assets.as_deref_mut(), owned, &mut made_now, &mut commands, |m| {
                    set_material(m, &vals, id, &mut promoted);
                });
                if promoted {
                    alpha_promoted_opaque.insert(e);
                } else {
                    alpha_promoted_opaque.remove(&e);
                }
            }
            // Live NiAlphaProperty override (JohnnyGuitar's SetAlphaPropertyValue):
            // updates the drawn shape's private NifMaterial `alpha_mode` across items 0..=5.
            SceneEdit::AlphaProperty { node, item, v, .. } => {
                if item >= 6 { continue; }
                let attached = entity.and_then(|e| nodes.get(e).ok()).and_then(|n| n.5).cloned();
                let vals = if let Some(attached) = attached {
                    let Some(initial) = attached.source.alpha else { continue };
                    let values = attachment_alpha.entry(entity.expect("attached entity")).or_insert(initial);
                    if !fnv_game::nif_blocks::alpha_item_set(values, item, v) { continue; }
                    *values
                } else {
                    if view == ModelView::FirstPerson { continue; }
                    let Some(d) = data.as_deref() else { continue };
                    let model = fnv_game::nif_blocks::model_of(game, r).unwrap_or_default();
                    let table = props.entry(model.clone()).or_insert_with(|| property_table(d, &model));
                    let base = node.split(':').next().unwrap_or(&node);
                    let Some(start) = table.get(&node).or_else(|| table.get(base)).and_then(|p| p.0) else { continue };
                    let vals = alpha_props.entry((r.0, view, node.clone())).or_insert(start);
                    if !fnv_game::nif_blocks::alpha_item_set(vals, item, v) { continue; }
                    *vals
                };
                let Some(e) = entity else { continue };
                alpha_promoted_opaque.remove(&e);
                mutate_shape_material(e, &drawn, assets.as_deref_mut(), owned, &mut made_now, &mut commands, |m| {
                    set_alpha_property(m, &vals);
                });
            }
            // Live NiStencilProperty override (JohnnyGuitar's SetStencilPropertyValue):
            // updates the drawn shape's private NifMaterial `double_sided` / `cull_mode`
            // when drawMode (item 1) changes; other items (0, 2..=7) stay mirrored.
            SceneEdit::StencilProperty { node, item, v, .. } => {
                if item >= 8 { continue; }
                let attached = entity.and_then(|e| nodes.get(e).ok()).and_then(|n| n.5).cloned();
                let vals = if let Some(attached) = attached {
                    let Some(initial) = attached.source.stencil else { continue };
                    let values = attachment_stencil.entry(entity.expect("attached entity")).or_insert(initial);
                    if !fnv_game::nif_blocks::stencil_item_set(values, item, v) { continue; }
                    *values
                } else {
                    if view == ModelView::FirstPerson { continue; }
                    let Some(d) = data.as_deref() else { continue };
                    let model = fnv_game::nif_blocks::model_of(game, r).unwrap_or_default();
                    let table = props.entry(model.clone()).or_insert_with(|| property_table(d, &model));
                    let base = node.split(':').next().unwrap_or(&node);
                    let Some(start) = table.get(&node).or_else(|| table.get(base)).and_then(|p| p.1) else { continue };
                    let vals = stencil_props.entry((r.0, view, node.clone())).or_insert(start);
                    if !fnv_game::nif_blocks::stencil_item_set(vals, item, v) { continue; }
                    *vals
                };
                if item == 1 {
                    if let Some(e) = entity {
                        mutate_shape_material(e, &drawn, assets.as_deref_mut(), owned, &mut made_now, &mut commands, |m| {
                            set_stencil_property(m, &vals);
                        });
                    }
                }
            }
        }
    }
    // The held transforms, over this frame's pose.
    for ((r, view, node), &value) in held.iter() {
        let Some(root) = index.root_of(*r, *view) else { continue };
        if let Some(entity) = find_ref(root, node, &nodes, index.rig_names_ref(*r, *view), search_stack) {
            apply_value(entity, value, &mut nodes);
        }
    }
    // Name-based startup holds acquire a model as soon as it exists. They may
    // wait for a late child only in that model, then become concrete node holds.
    pending_held.retain(|&(r, view, ref name), pending| {
        let Some(root) = index.root_of(r, view) else { return pending.model.is_none() };
        if nodes.get(root).is_err() { return pending.model.is_none() }
        let model = root.to_bits();
        if pending.model.is_some_and(|captured| captured != model) { return false }
        pending.model = Some(model);
        let Some(entity) = find_ref(root, name, &nodes, index.rig_names_ref(r, view), search_stack) else { return true };
        if nodes.get(entity).is_err() { return true }
        let identity = SceneIdentity { model, node: entity.to_bits() };
        let value = bound_held.entry((r, view, identity)).or_insert_with(|| {
            pose_dirty_refs.insert(r);
            OrderedHeld::default()
        });
        merge_held(value, pending.value);
        false
    });
    // An edit holds over animation only while this exact model/node lives. A
    // disappearance, immediate root replacement, child ABA or subtree departure expires it.
    bound_held.retain(|&(r, view, identity), value| {
        let entity = index.root_of(r, view).and_then(|root| {
            let is_rig_root = index.rig_of(r, view).is_some();
            bound_entity_fast(root, identity, &parents, &nodes, is_rig_root, || {
                bound_entity_ref(root, identity, &nodes, is_rig_root, search_stack)
            })
        });
        let Some(entity) = entity else {
            pose_dirty_refs.insert(r);
            return false;
        };
        if apply_value(entity, value.value, &mut nodes) {
            pose_dirty_refs.insert(r);
        }
        true
    });
    attachment_materials.retain(|e, _| {
        let alive = nodes.get(*e).is_ok_and(|n| n.5.is_some());
        if !alive { owned.remove(e); }
        alive
    });
    attachment_alpha.retain(|e, _| {
        let alive = nodes.get(*e).is_ok_and(|n| n.5.is_some());
        if !alive { owned.remove(e); }
        alive
    });
    attachment_stencil.retain(|e, _| {
        let alive = nodes.get(*e).is_ok_and(|n| n.5.is_some());
        if !alive { owned.remove(e); }
        alive
    });
    // A private copy is kept only while its shape lives and still wears it (or took it in
    // this drain, the insert being deferred): a despawned shape's entry is never read again
    // and would hold the copy and its images for the session (#5134).
    prune_owned(owned, |e, h| made_now.contains_key(&e) || wears(&drawn, e, h));
    alpha_promoted_opaque.retain(|e| owned.contains_key(e));
    // The trees of the references scripts asked about.
    // Once scripts use the NIF functions (a reference was asked about; the set never
    // shrinks), the player's tree and those of references scripts created (actors placed
    // with PlaceAtMe, dropped items) are told every frame, watched or not: the original
    // has their 3D at once, so a script's first read finds it [observed: the nif-blocks
    // set's first reads of the player, of Doc's copy and of the pistol, #2132]. Any other
    // reference is told from the frame after a script first asks about it. A game whose
    // scripts never use them walks no tree here.
    let placed_particle_refs: HashSet<u32> = particles.as_deref().map(crate::particles::placed_ref_set).unwrap_or_default();
    changes.rebuild.clear();
    changes.bounds.retain(|owner, slots| {
        slots.clear();
        published_models.pages.contains_key(owner)
    });
    changes.poses.retain(|owner, slots| {
        slots.clear();
        published_models.pages.contains_key(owner)
    });
    let tracks_changes = queries.tracks_changes();
    if tracks_changes && !published_models.owners.is_empty() {
        let models = &*published_models;
        // Read each owner's metadata, bounds and local pose after the held edits.
        queries.collect_changes(models, changes);
        for &entity in removed_entities.iter() {
            changes.rebuild.extend(models.owner_slots(entity).map(|(owner, _)| owner));
        }
        for &entity in removed_bounds.iter() {
            changes.rebuild.extend(models.owner_slots(entity).map(|(owner, _)| owner));
        }
    }
    let nodes = queries.nodes();
    for r in watched {
        if let Some(model) = index.drawn_flat(r.0) {
            published_models.remove(&(r.0, ModelView::Reference));
            if flat_published.get(&r.0).is_some_and(|(m, rev)| m == model && *rev == *flat_revision)
                && game.scene.has_tree(r, ModelView::Reference)
            {
                continue;
            }
            let Some(d) = data.as_deref() else { continue };
            if !files.contains_key(model) {
                files.insert(model.to_owned(), file_tree(d, model));
            }
            if !tables.contains_key(model) {
                tables.insert(model.to_owned(), material_table(d, model));
            }
            let file = &files[model];
            let table = &tables[model];
            let tree = file_scene(r, file, table, held, materials);
            if logged.insert(r.0 ^ 0x4000_0000) {
                info!("nif mirror: {:08X} told from its model file {model:?} (drawn flat), {} nodes, first {:?}", r.0, tree.len(), tree.iter().take(4).map(|n| n.name.as_str()).collect::<Vec<_>>());
            }
            game.scene.set_tree(r, tree);
            flat_published.insert(r.0, (model.to_string(), *flat_revision));
            continue;
        }
        flat_published.remove(&r.0);
        let views: &[ModelView] = if r == FormId::PLAYER_REF {
            &[ModelView::ThirdPerson, ModelView::FirstPerson]
        } else { &[ModelView::Reference] };
        for &view in views {
            let Some(root) = index.root_of(r.0, view) else {
                if logged.insert(r.0) {
                    info!("nif mirror: {:08X} watched, not drawn", r.0);
                }
                published_models.remove(&(r.0, view));
                game.scene.forget_model(r, view);
                continue;
            };
            // A rig resource can outlive the root's drawable Transform query.
            // Observing that absence must not publish authority for a later node.
            if nodes.get(root).is_err() {
                published_models.remove(&(r.0, view));
                game.scene.forget_model(r, view);
                continue;
            }
            // A player rig's root is told in the reference's own frame (its position and
            // angles), as the world positions compose it back (`fnv_game::nif_blocks::
            // node_place`): its pose, not the entity's transform, which the first-person
            // lens holds at the eye and the third person in the world. Without it a
            // first-person node's world position was the player's feet [observed: B42
            // True Leaning's `B42TLCamB` at the feet, its sideways ray along the ground].
            let posed = rigs.1.as_deref().filter(|_| r == FormId::PLAYER_REF).and_then(|p| p.posed_root(view == ModelView::FirstPerson));
            let root_told = posed.and_then(|p| {
                let placed = sim.as_deref()?.world.peek(r)?;
                let (rp, ra) = (placed.pos, placed.rot);
                let rr = Quat::from_euler(EulerRot::ZYX, ra[2], ra[1], ra[0]);
                Some(Transform { translation: rr.inverse() * (p.translation - Vec3::from(rp)), rotation: rr.inverse() * p.rotation, scale: p.scale })
            });
            let owner = (r.0, view);
            let rig_info = index.rig_of(r.0, view);
            let has_placed_particles = view != ModelView::FirstPerson && placed_particle_refs.contains(&r.0);
            // First-person metadata must come from the actual first-person model.
            let model = if view == ModelView::FirstPerson { None } else { fnv_game::nif_blocks::model_of(game, r) };
            if let Some(page) = published_models.pages.get_mut(&owner).filter(|page| {
                tracks_changes
                    && !has_placed_particles
                    && !dirty_refs.contains(&r.0)
                    && !pose_dirty_refs.contains(&r.0)
                    && !changes.rebuild.contains(&owner)
                    && page.root == root
                    && page.model == model
                    && page.matches_rig(rig_info)
            }) {
                if let Some(tree) = game.scene.identified_tree_mut(r, view, root.to_bits()).filter(|tree| tree.len() == page.walked.len()) {
                    let mut refreshed = true;
                    let slots = changes.poses.get(&owner).into_iter().flatten().copied();
                    let root_slot = (rig_info.is_some() && page.root_told != root_told && !tree.is_empty()).then_some(0);
                    for slot in slots.chain(root_slot) {
                        let entity = page.walked[slot].0;
                        let Ok((_, transform, _, _, _, _)) = nodes.get(entity) else {
                            refreshed = false;
                            break;
                        };
                        if tree[slot].info.as_deref().and_then(|info| info.identity).map(|id| id.node) != Some(entity.to_bits()) {
                            refreshed = false;
                            break;
                        }
                        let told = root_told.filter(|_| slot == 0 && rig_info.is_some()).unwrap_or(*transform);
                        tell_pose(&mut tree[slot], told);
                    }
                    if refreshed && changes.bounds.get(&owner).is_none_or(|slots| {
                        slots.is_empty() || page.bounds.refresh(&page.walked, slots, &globals, &boxes, tree)
                    }) {
                        page.root_told = root_told;
                        continue;
                    }
                }
            }
            let rig = index.rig_names_ref(r.0, view);
            walk_ref(root, &nodes, rig.root == Some(root), walk_scratch, walk_stack);
            let walked = walk_scratch.as_slice();
            if let (Some(d), Some(m)) = (data.as_deref(), model.as_deref()) {
                tables.entry(m.to_string()).or_insert_with(|| material_table(d, m));
                props.entry(m.to_string()).or_insert_with(|| property_table(d, m));
            }
            let table = model.as_deref().and_then(|m| tables.get(m));
            let prop_table = model.as_deref().and_then(|m| props.get(m));
            let systems: Vec<(String, Option<String>, [f32; 21])> = if !has_placed_particles { Vec::new() } else { particles
                .as_deref_mut()
                .map(|p| crate::particles::placed_systems(p, r.0).into_iter().map(|d| (d.name.clone(), d.emitter.object.clone(), crate::particles::script_values(d))).collect())
                .unwrap_or_default() };
            compute_node_bounds_into(walked, &globals, &boxes, bounds_scratch, bounds_out, sphere_scratch);
            let mut attached_emitters: HashMap<Entity, Vec<EmitterSummary>> = HashMap::new();
            if let Some(p) = particles.as_deref_mut() {
                for &(e, _) in walked {
                    if let Some(owner) = nodes.get(e).ok().and_then(|n| n.5).and_then(|a| a.emitter_owner) {
                        attached_emitters.entry(owner).or_insert_with(|| {
                            crate::particles::instance_systems(p, owner)
                                .into_iter()
                                .map(|d| (d.name.clone(), d.emitter.object.clone(), crate::particles::script_values(d)))
                                .collect()
                        });
                    }
                }
            }
            let mut seen: FastHashMap<CiStr<'_>, u32> = FastHashMap::with_capacity(walked.len());
            let mut has_attached_emitters = false;
            let tree: Vec<SceneNode> = walked
                .iter()
                .enumerate()
                .filter_map(|(k, &(e, parent))| {
                    let base = name_of_ref(e, &nodes, &rig);
                    let (_, t, _, hidden, _, attached) = nodes.get(e).ok()?;
                    has_attached_emitters |= attached.and_then(|node| node.emitter_owner).is_some();
                    let t = root_told.filter(|_| k == 0 && rig.root == Some(e)).unwrap_or(*t);
                    // A name seen before gets ":0", ":1" … [observed: "Object", "Object:0"].
                    let n = seen.entry(CiStr(base)).or_insert(0);
                    let shown = if *n == 0 { base.to_string() } else { format!("{base}:{}", *n - 1) };
                    *n += 1;
                    // Told in the scripts' angles: the drawn rotation's inverse (`apply_value`).
                    let (z, y, x) = t.rotation.inverse().to_euler(EulerRot::ZYX);
                    let material = if let Some(attached) = attached {
                        attachment_materials.get(&e).copied().or(attached.material)
                    } else {
                        let base_mat = if view == ModelView::FirstPerson {
                            None
                        } else {
                            table.and_then(|t| t.get(base)).copied()
                        };
                        (!materials.is_empty())
                            .then(|| materials.get(&(r.0, view, shown.clone())).copied())
                            .flatten()
                            .or(base_mat)
                            .or_else(|| live_material_values(e, &drawn, assets.as_deref()))
                    };
                    let (alpha, stencil) = if let Some(attached) = attached {
                        (
                            attachment_alpha.get(&e).copied().or(attached.source.alpha),
                            attachment_stencil.get(&e).copied().or(attached.source.stencil),
                        )
                    } else {
                        let (base_alpha, base_stencil) = prop_table.and_then(|p| p.get(base)).copied().unwrap_or_default();
                        (
                            (!alpha_props.is_empty()).then(|| alpha_props.get(&(r.0, view, shown.clone())).copied()).flatten().or(base_alpha),
                            (!stencil_props.is_empty()).then(|| stencil_props.get(&(r.0, view, shown.clone())).copied()).flatten().or(base_stencil),
                        )
                    };
                    let emitter = if let Some(attached) = attached {
                        attached.emitter_owner
                            .and_then(|owner| attached_emitters.get(&owner))
                            .and_then(|list| list.iter().find(|(n, o, _)| n.eq_ignore_ascii_case(base) || o.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(base))).map(|s| s.2))
                    } else {
                        systems.iter().find(|(n, o, _)| n.eq_ignore_ascii_case(base) || o.as_deref().is_some_and(|o| o.eq_ignore_ascii_case(base))).map(|s| s.2)
                    };
                    let info = NodeInfo { identity: Some(SceneIdentity { model: root.to_bits(), node: e.to_bits() }), bound: bounds_out[k], emitter, alpha, stencil };
                    Some(SceneNode {
                        name: shown,
                        parent,
                        translation: t.translation.to_array(),
                        rotation: [x.to_degrees(), y.to_degrees(), z.to_degrees()],
                        scale: t.scale.x,
                        flags: attached.map_or(0, |n| n.source.flags & !1) | u32::from(hidden),
                        material,
                        info: Some(Box::new(info)),
                    })
                })
                .collect();
            // A model drawn without its nodes' names, or without node entities (a cell model's,
            // TestTraps' pitching machine, #3128), is told from its file instead, as
            // a flat-drawn item is, so scripts and FireWeapon find its nodes by name.
            let unnamed = tree.iter().all(|n| n.name.is_empty() || n.name.starts_with(':'));
            if let (true, ModelView::Reference, Some(d), Some(model)) = (unnamed, view, data.as_deref(), model.as_deref()) {
                let file = files.entry(model.to_string()).or_insert_with(|| file_tree(d, model));
                if !file.is_empty() {
                    let table = tables.entry(model.to_string()).or_insert_with(|| material_table(d, model));
                    let tree = file_scene(r, file, table, held, materials);
                    if logged.insert(r.0 ^ 0x2000_0000) {
                        info!("nif mirror: {:08X} drawn without node names: told from its model file {model:?}, {} nodes, first {:?}", r.0, tree.len(), tree.iter().take(4).map(|n| n.name.as_str()).collect::<Vec<_>>());
                    }
                    published_models.remove(&(r.0, view));
                    game.scene.set_tree(r, tree);
                    continue;
                }
            }
            if logged.insert(r.0 | 0x8000_0000) {
                info!("nif mirror: {:08X} told, {} nodes, first {:?}", r.0, tree.len(), tree.iter().take(4).map(|n| n.name.as_str()).collect::<Vec<_>>());
            }
            let complete = tree.len() == walked.len();
            game.scene.set_identified_model_for(r, view, root.to_bits(), tree);
            if complete && !has_placed_particles && !has_attached_emitters {
                let rig = rig_info.map(|(_, rig)| (Arc::clone(&rig.skel), rig.nodes.clone()));
                let bounds = PublishedBounds::new(walked, sphere_scratch);
                published_models.insert(owner, PublishedModel { root, root_told, rig, walked: walked.to_vec(), bounds, model });
            } else {
                published_models.remove(&owner);
            }
        }
    }
    // The vertices of the shapes scripts asked about (SUP's NifBlockGetVerticles), in the
    // shape's own space as its mesh holds them; none for a mesh kept on the GPU only
    // [hypothesis: a skinned shape's are its bind pose].
    for (r, node) in wanted {
        let view = concrete_view(r.0, ModelView::Reference);
        let verts = index
            .root_of(r.0, view)
            .and_then(|root| find_ref(root, &node, &nodes, index.rig_names_ref(r.0, view), search_stack))
            .and_then(|e| shapes.get(e).ok())
            .and_then(|m| meshes.as_deref()?.get(&m.0))
            // `try_`: a mesh extracted to the render world gives none, where `attribute` panics (#2202).
            .and_then(|mesh| match mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION).ok()?? {
                bevy::mesh::VertexAttributeValues::Float32x3(v) => Some(v.clone()),
                _ => None,
            });
        game.scene.set_vertices(r, &node, verts);
    }
}


#[cfg(test)]
pub(crate) fn install_test_mirror(app: &mut App) {
    app.add_systems(PostUpdate, mirror.in_set(MirrorSystems));
}

#[cfg(test)]
#[path = "nif_mirror/player_models_tests.rs"]
mod player_models_tests;

#[cfg(test)]
#[path = "nif_mirror/bounds_and_cache_tests.rs"]
mod bounds_and_cache_tests;

#[cfg(test)]
#[path = "nif_attachments/tests.rs"]
mod attachment_tests;

#[cfg(test)]
#[path = "camera_overlay/tests.rs"]
mod camera_overlay_tests;

#[cfg(test)]
#[path = "nif_mirror/visual_index_tests.rs"]
mod visual_index_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn indexed_mirror_matches_full_publication_on_pose_and_same_size_reparent() {
        const REFS: [u32; 2] = [0x1241, 0x1242];

        #[derive(Resource)]
        struct MirrorTest {
            game: fnv_game::game::Game<'static>,
            indexed: bool,
        }

        #[allow(clippy::too_many_arguments)]
        fn publish(
            mut test: ResMut<MirrorTest>,
            rigs: Rigs,
            visuals: Visuals,
            parents: Query<&ChildOf>,
            mut nodes: MirrorNodeSet,
            mut removed: RemovedNodes,
            commands: Commands,
            mut memory: Local<Memory>,
            materials: Materials,
            shapes: Shapes,
            extra: Extra,
            dropped: Dropped,
        ) {
            let MirrorTest { game, indexed } = &mut *test;
            if *indexed {
                mirror_game_with_nodes(
                    game, rigs, visuals, parents, MirrorNodes::Live(&mut nodes),
                    Some(&mut removed), commands, &mut memory, materials, shapes, extra, dropped, None,
                );
            } else {
                mirror_game_impl(
                    game, rigs, visuals, parents, nodes.set.p0(), None,
                    Some(&mut removed), commands, &mut memory, materials, shapes, extra, dropped, None,
                );
            }
        }

        fn rig(world: &mut World, name: &str, x: f32) -> (Entity, ActorRig) {
            let root = world.spawn(Transform::IDENTITY).id();
            let local = Transform::from_xyz(x, 0.0, 0.0);
            let bone = world.spawn((
                local, GlobalTransform::from(local),
                Aabb::from_min_max(-Vec3::ONE, Vec3::ONE), ChildOf(root),
            )).id();
            let skel = nvf_assets::actor::PreparedSkeleton {
                names: vec![Some(name.into()), Some("SharedBone".into())],
                parents: vec![None, Some(0)],
                locals: vec![Transform::IDENTITY, local],
                ..Default::default()
            };
            (root, ActorRig {
                reference: FormId::PLAYER_REF.0, base: FormId::PLAYER_BASE.0,
                body: FormId::PLAYER_BASE.0, skeleton: format!("authored-{name}.nif"),
                skel: Arc::new(skel), nodes: vec![root, bone], base_scale: 1.0,
            })
        }

        fn particles(world: &mut World) {
            use nvf_assets::particles::{Emitter, ParticleSystemDef};

            let owner = world.spawn_empty().id();
            let entity = world.spawn_empty().id();
            let mut particles = crate::particles::Particles::default();
            let def = ParticleSystemDef {
                name: "Animated".into(), max: 16, material: Handle::default(),
                look: nvf_assets::material_anim::Look::stored([0.0; 3], 1.0, 1.0),
                emitter: Emitter {
                    frame: bevy::math::Affine3A::IDENTITY, size: Vec3::ONE, round: false,
                    speed: 1.0, speed_variation: 0.0, declination: 0.0, declination_variation: 0.0,
                    planar_angle: 0.0, planar_angle_variation: 0.0, color: [1.0; 4],
                    radius: 1.0, radius_variation: 0.0, life: 1.0, life_variation: 0.0,
                    mesh: None, keyed: Vec::new(), object: None,
                },
                rate: 2.0, rate_keys: None, active: vec![(0.0, true)], period: 1.0, loops: true,
                sequences: Vec::new(), max_emitters: 0, grow_time: 0.0, fade_time: 0.0,
                base_scale: 1.0, system_scale: 1.0, color: None, color_keys: None, rotation: None,
                gravity: Vec::new(), drag: Vec::new(), bombs: Vec::new(), colliders: Vec::new(),
                strip: None, subtextures: Vec::new(), mover: None, alpha_keys: None, soft: 0.0,
            };
            crate::particles::seed_test_system(
                &mut particles, owner, REFS[1], false, "authored.nif", def, Handle::default(), entity,
            );
            world.insert_resource(particles);
        }

        fn run(indexed: bool) -> Vec<Option<SceneNode>> {
            let mut app = App::new();
            let forms = Box::leak(Box::<fnv_sim::FormStore>::default());
            let refs = Box::leak(Box::<fnv_sim::RefTable>::default());
            let mut game = crate::outfits::tests::game(fnv_sim::World::new(forms, refs, Default::default()));
            for r in REFS {
                game.scene.watch(FormId(r));
            }
            let mut roots = REFS.map(|r| app.world_mut().spawn((RefVisual(r), Transform::IDENTITY)).id());
            let a = app.world_mut().spawn((Name::new("Node"), Transform::IDENTITY, ChildOf(roots[0]))).id();
            let b = app.world_mut().spawn((Name::new("Node"), Transform::from_xyz(2.0, 0.0, 0.0), ChildOf(roots[1]))).id();
            let branch = app.world_mut().spawn((Name::new("Branch"), Transform::IDENTITY, ChildOf(roots[1]))).id();
            let empty = app.world_mut().spawn((Name::new("Empty"), Transform::IDENTITY, ChildOf(branch))).id();
            let box_for = |size| Aabb::from_min_max(-Vec3::splat(size), Vec3::splat(size));
            let other = app.world_mut().spawn((Name::new("Static"), Transform::IDENTITY, GlobalTransform::from_xyz(-4.0, 1.0, 3.0), box_for(2.0), ChildOf(branch))).id();
            let nested = app.world_mut().spawn((Name::new("Nested"), Transform::IDENTITY, ChildOf(branch))).id();
            let moving = app.world_mut().spawn((Name::new("Animated"), Transform::IDENTITY, GlobalTransform::from_xyz(4.0, 2.0, 1.0), box_for(1.0), ChildOf(branch))).id();
            let leaf = app.world_mut().spawn((Name::new("Leaf"), Transform::IDENTITY, box_for(0.5), ChildOf(nested))).id();
            let drop_id = 0xFF00_0012;
            let dropped = app.world_mut().spawn((nvf_play::dropped::DroppedRoot(drop_id), RefVisual(drop_id), Transform::IDENTITY)).id();
            let drop_branch = app.world_mut().spawn((Name::new("DropBranch"), Transform::IDENTITY, ChildOf(dropped))).id();
            let drop_shape = app.world_mut().spawn((Name::new("DropShape"), Transform::IDENTITY, box_for(3.0), ChildOf(drop_branch))).id();
            game.scene.watch(FormId(drop_id));
            game.scene.watch(FormId::PLAYER_REF);
            let third = rig(app.world_mut(), "ThirdRoot", 3.0);
            let first = rig(app.world_mut(), "FirstRoot", 7.0);
            let third_bone = third.1.nodes[1];
            let first_bone = first.1.nodes[1];
            app.insert_resource(crate::player_body::PlayerBody::synthetic_script_models(third.clone(), Some(first)));
            app.insert_resource(MirrorTest { game, indexed }).add_systems(Update, publish);
            let mut out = Vec::new();
            let mut bounds = Vec::new();
            let mut overlap = Vec::new();
            let mut rigs = Vec::new();
            for frame in 0..40 {
                match frame {
                    2 => app.world_mut().get_mut::<Transform>(a).unwrap().translation.x = 7.0,
                    3 => {
                        app.world_mut().entity_mut(a).insert(ChildOf(roots[1]));
                        app.world_mut().entity_mut(b).insert(ChildOf(roots[0]));
                    }
                    4 => { app.world_mut().entity_mut(b).insert(Name::new("Renamed")); }
                    5 => { app.world_mut().entity_mut(a).remove::<Transform>(); }
                    6 => {
                        app.world_mut().resource_mut::<MirrorTest>().game.scene.push_edit(SceneEdit::Translation {
                            r: FormId(REFS[0]), node: "Renamed".into(), v: [3.0, 2.0, 1.0],
                        });
                        app.world_mut().entity_mut(b).insert(Aabb::from_min_max(-Vec3::ONE, Vec3::ONE));
                        app.world_mut().spawn((Name::new("Renamed"), Transform::from_xyz(9.0, 0.0, 0.0), ChildOf(roots[0])));
                    }
                    7 => {
                        app.world_mut().entity_mut(b).insert((
                            Aabb::from_min_max(-Vec3::splat(3.0), Vec3::splat(3.0)),
                            GlobalTransform::from_xyz(4.0, 0.0, 0.0),
                            Transform::from_xyz(4.0, 0.0, 0.0),
                        ));
                    }
                    8 => { app.world_mut().entity_mut(b).remove::<Aabb>(); }
                    9 => { app.world_mut().entity_mut(b).remove::<Name>(); }
                    10 => { app.world_mut().despawn(b); }
                    11 => {
                        app.world_mut().spawn((Name::new("Node"), Transform::IDENTITY, ChildOf(roots[0])));
                    }
                    12 => {
                        app.world_mut().despawn(roots[0]);
                        roots[0] = app.world_mut().spawn((RefVisual(REFS[0]), Transform::IDENTITY)).id();
                        app.world_mut().spawn((Name::new("Node"), Transform::from_xyz(6.0, 0.0, 0.0), ChildOf(roots[0])));
                    }
                    14 => {
                        app.world_mut().entity_mut(moving).insert(GlobalTransform::from(Transform::from_xyz(9.0, -1.0, 2.0).with_scale(Vec3::new(1.0, 3.0, 2.0))));
                        app.world_mut().entity_mut(empty).insert(GlobalTransform::from_xyz(2.0, 1.0, 3.0));
                        app.world_mut().entity_mut(drop_shape).insert(GlobalTransform::from_xyz(-4.0, 3.0, 0.0));
                        app.world_mut().entity_mut(third_bone).insert(GlobalTransform::from_xyz(-4.0, 1.0, 0.0));
                        app.world_mut().entity_mut(first_bone).insert(GlobalTransform::from_xyz(-2.0, 3.0, 0.0));
                    }
                    15 => { app.world_mut().entity_mut(moving).remove::<GlobalTransform>(); }
                    16 => { app.world_mut().entity_mut(moving).insert(GlobalTransform::from_xyz(2.0, 4.0, 6.0)); }
                    17 => { app.world_mut().entity_mut(moving).remove::<Aabb>(); }
                    18 => { app.world_mut().entity_mut(moving).insert(box_for(5.0)); }
                    19 => {
                        let replacement = rig(app.world_mut(), "FirstRoot", 11.0);
                        app.insert_resource(crate::player_body::PlayerBody::synthetic_script_models(third.clone(), Some(replacement)));
                    }
                    20 => particles(app.world_mut()),
                    21 => { app.insert_resource(crate::particles::Particles::default()); }
                    22 => { app.world_mut().entity_mut(moving).insert(NifHidden); }
                    23 => { app.world_mut().entity_mut(moving).remove::<NifHidden>(); }
                    24 => {
                        app.world_mut().entity_mut(moving).insert(crate::nif_attachments::AttachedNode {
                            source: nvf_assets::model::ModelObject {
                                block: 4, name: Some("Animated".into()), parent: None, local: Transform::IDENTITY,
                                flags: 0, material: None, alpha: Some([7.0, 11.0]), stencil: None, shape: None, rig_node: None,
                            },
                            material: Some([0.25; 9]), emitter_owner: None,
                        });
                    }
                    25 => { app.world_mut().entity_mut(moving).remove::<crate::nif_attachments::AttachedNode>(); }
                    26 => {
                        let mut shared = rig(app.world_mut(), "FirstRoot", 17.0);
                        shared.1.nodes[1] = third_bone;
                        app.insert_resource(crate::player_body::PlayerBody::synthetic_script_models(third.clone(), Some(shared)));
                    }
                    27 => app.world_mut().get_mut::<Transform>(third_bone).unwrap().translation.x = -0.0,
                    28 => {
                        app.world_mut().despawn(roots[0]);
                        roots[0] = app.world_mut().spawn((RefVisual(REFS[0]), Transform::IDENTITY)).id();
                    }
                    29 => {
                        app.world_mut().spawn((Name::new("Node"), Transform::from_xyz(17.0, 0.0, 0.0), ChildOf(roots[0])));
                    }
                    30 => {
                        app.world_mut().entity_mut(leaf).insert(GlobalTransform::from_xyz(8.0, -2.0, 1.0));
                        app.world_mut().entity_mut(other).insert(GlobalTransform::from_xyz(-9.0, 4.0, 0.0));
                        app.world_mut().entity_mut(moving).insert(box_for(3.0));
                    }
                    31 => { app.world_mut().entity_mut(roots[1]).insert(GlobalTransform::from_xyz(5.0, 2.0, 1.0)); }
                    32 => {
                        app.world_mut().entity_mut(other).insert(GlobalTransform::from_xyz(-3.0, 6.0, 8.0));
                        app.world_mut().entity_mut(leaf).remove::<GlobalTransform>();
                    }
                    33 => { app.world_mut().entity_mut(leaf).insert(GlobalTransform::from_xyz(60.0, 9.0, 3.0)); }
                    34 => { app.world_mut().entity_mut(leaf).insert(GlobalTransform::from_xyz(70.0, 11.0, 2.0)); }
                    35 => {
                        let mut test = app.world_mut().resource_mut::<MirrorTest>();
                        let tree = test.game.scene.identified_tree_mut(
                            FormId(REFS[1]), ModelView::Reference, roots[1].to_bits(),
                        ).unwrap();
                        tree.iter_mut().find_map(|node| {
                            node.info.as_deref_mut().filter(|info| {
                                info.identity.is_some_and(|id| id.node == leaf.to_bits())
                            })
                        }).unwrap().identity = None;
                        app.world_mut().entity_mut(leaf).insert(GlobalTransform::from_xyz(80.0, 13.0, 4.0));
                    }
                    36 => { app.world_mut().entity_mut(leaf).insert(GlobalTransform::from_xyz(90.0, 12.0, 4.0)); }
                    37 => {
                        // Ticked contributors with the same bits leave their bounds alone.
                        app.world_mut().get_mut::<GlobalTransform>(leaf).unwrap().set_changed();
                        app.world_mut().get_mut::<Aabb>(moving).unwrap().set_changed();
                        app.world_mut().entity_mut(empty).insert(GlobalTransform::from_xyz(-0.0, 4.0, 1.0));
                    }
                    38 => {
                        // One equal contributor must leave a sibling's dirty propagation intact.
                        app.world_mut().get_mut::<GlobalTransform>(leaf).unwrap().set_changed();
                        app.world_mut().entity_mut(moving).insert(GlobalTransform::from_xyz(-160.0, 3.0, 4.0));
                    }
                    39 => {
                        app.world_mut().entity_mut(moving).insert(ChildOf(nested));
                        app.world_mut().entity_mut(leaf).insert(ChildOf(branch));
                    }
                    _ => {}
                }
                app.update();
                let scene = &mut app.world_mut().resource_mut::<MirrorTest>().into_inner().game.scene;
                for r in REFS {
                    for name in ["Node", "Renamed"] {
                        out.push(scene.node_for_model(FormId(r), ModelView::Reference, name));
                    }
                }
                for (r, name) in [(REFS[1], "Branch"), (REFS[1], "Empty"), (REFS[1], "Animated"), (drop_id, "DropBranch")] {
                    bounds.push(scene.node_for_model(FormId(r), ModelView::Reference, name));
                }
                overlap.push(scene.node_for_model(FormId(REFS[1]), ModelView::Reference, "Nested"));
                for view in [ModelView::ThirdPerson, ModelView::FirstPerson] {
                    rigs.push(scene.node_for_model(FormId::PLAYER_REF, view, "SharedBone"));
                }
            }
            let bound = |i: usize| bounds[i].as_ref().and_then(|node| node.info.as_ref()).and_then(|info| info.bound);
            assert_ne!(bound(13 * 4), bound(14 * 4));
            assert_eq!(bound(14 * 4 + 1).unwrap()[3], 0.0);
            assert!(bound(15 * 4 + 2).is_none());
            assert!(bound(16 * 4 + 2).unwrap()[3] > 0.0);
            assert_eq!(bound(17 * 4 + 2).unwrap()[3], 0.0);
            assert!(bound(18 * 4 + 2).unwrap()[3] > 0.0);
            assert_ne!(bound(13 * 4 + 3), bound(14 * 4 + 3));
            let emitter = |frame: usize| bounds[frame * 4 + 2].as_ref().unwrap().info.as_ref().unwrap().emitter.is_some();
            assert!(emitter(20));
            assert!(!emitter(21));
            assert_ne!(rigs[13 * 2], rigs[14 * 2]);
            assert_ne!(rigs[13 * 2 + 1], rigs[14 * 2 + 1]);
            assert_eq!(rigs[19 * 2 + 1].as_ref().unwrap().translation[0], 11.0);
            let animated = |frame: usize| bounds[frame * 4 + 2].as_ref().unwrap();
            assert_ne!(animated(22).flags & 1, 0);
            assert_eq!(animated(23).flags & 1, 0);
            assert_eq!(animated(24).material, Some([0.25; 9]));
            assert_eq!(animated(25).material, animated(23).material);
            assert_eq!(rigs[27 * 2].as_ref().unwrap().translation, rigs[27 * 2 + 1].as_ref().unwrap().translation);
            assert!(out[28 * 4].is_none());
            assert_eq!(out[29 * 4].as_ref().unwrap().translation[0], 17.0);
            assert_ne!(bound(29 * 4), bound(30 * 4));
            assert_ne!(bound(32 * 4), bound(33 * 4));
            assert_ne!(bound(33 * 4), bound(34 * 4));
            assert_ne!(bound(34 * 4), bound(35 * 4));
            assert_ne!(bound(35 * 4), bound(36 * 4));
            assert_eq!(bound(36 * 4).map(|b| b.map(f32::to_bits)), bound(37 * 4).map(|b| b.map(f32::to_bits)));
            assert_ne!(bound(36 * 4 + 1), bound(37 * 4 + 1));
            assert_ne!(bound(37 * 4), bound(38 * 4));
            out.extend(bounds);
            out.extend(overlap);
            out.extend(rigs);
            out
        }

        fn float_bits(node: &SceneNode) -> Vec<u32> {
            let mut out = Vec::new();
            out.extend(node.translation.map(f32::to_bits));
            out.extend(node.rotation.map(f32::to_bits));
            out.push(node.scale.to_bits());
            out.extend(node.material.into_iter().flatten().map(f32::to_bits));
            if let Some(info) = &node.info {
                out.extend(info.bound.into_iter().flatten().map(f32::to_bits));
                out.extend(info.emitter.into_iter().flatten().map(f32::to_bits));
                out.extend(info.alpha.into_iter().flatten().map(f32::to_bits));
                out.extend(info.stencil.into_iter().flatten().map(f32::to_bits));
            }
            out
        }

        let indexed = run(true);
        let full = run(false);
        assert_eq!(indexed, full);
        for (fast, reference) in indexed.iter().zip(&full) {
            assert_eq!(fast.as_ref().map(float_bits), reference.as_ref().map(float_bits));
        }
        assert_eq!(indexed[8].as_ref().unwrap().translation[0], 7.0);
        assert_eq!(indexed[12].as_ref().unwrap().translation[0], 2.0);
        assert!(indexed[16].is_none() && indexed[17].is_some());
        assert!(indexed[22].is_none());
        assert_eq!(indexed[48].as_ref().unwrap().translation[0], 6.0);
    }

    /// An opaque, single-sided material wearing a height map, as a set's `_p` puts it on.
    fn height_mapped(images: &mut Assets<Image>) -> NifMaterial {
        let mut m = NifMaterial::default();
        let legacy = nvf_assets::authored::LegacyLook {
            normal: None,
            specular: None,
            roughness: 0.5,
            reflectance: 0.5,
            metallic: 0.0,
            tangents: true,
            specular_tint: Color::WHITE,
            parallax: nvf_assets::authored::Parallax::default(),
            scripted_tint: None,
        };
        nvf_assets::authored::Parallax::height(images.add(Image::default()), 0.03).put(&mut m.base);
        m.extension.height_overlay = true;
        m.extension.legacy = Some(legacy);
        m
    }

    /// #5134: a despawned shape's private copy is dropped, so its last strong handle goes; a
    /// live shape wearing it keeps it.
    #[test]
    fn owned_copies_of_despawned_shapes_are_dropped() {
        let mut world = World::new();
        world.init_resource::<Assets<NifMaterial>>();
        let (kept, gone) = {
            let mut assets = world.resource_mut::<Assets<NifMaterial>>();
            (assets.add(NifMaterial::default()), assets.add(NifMaterial::default()))
        };
        let live = world.spawn(MeshMaterial3d(kept.clone())).id();
        let dead = world.spawn(MeshMaterial3d(gone.clone())).id();
        let gone_id = gone.id();
        let owned = HashMap::from([(live, kept.clone()), (dead, gone)]);
        world.despawn(dead);
        let owned_out = world
            .run_system_once(move |drawn: DrawnMaterials| {
                let mut out = owned.clone();
                prune_owned(&mut out, |e, h| wears(&drawn, e, h));
                out
            })
            .unwrap();
        assert_eq!(owned_out.keys().copied().collect::<Vec<_>>(), vec![live]);
        assert!(!owned_out.values().any(|h| h.id() == gone_id));
    }

    /// #5134 (d): a script's material edit while an effect shader's holes play goes to the
    /// material beneath the holed copy, as the mark's source, the holed copy staying worn (no
    /// frame without holes); the play copies the edited material (the old holed copy goes), a
    /// second edit makes a fresh private copy the play copies again, and the play's end gives
    /// the last edited material back, unholed.
    #[test]
    fn a_script_material_edit_during_holes_is_kept_when_the_play_ends() {
        fn edit(app: &mut App, e: Entity, owned: HashMap<Entity, Handle<NifMaterial>>, vals: [f32; 9], changed: usize) -> HashMap<Entity, Handle<NifMaterial>> {
            let mut owned_in = owned;
            app.world_mut()
                .run_system_once(move |drawn: DrawnMaterials, mut assets: ResMut<Assets<NifMaterial>>, mut commands: Commands| {
                    let mut owned = std::mem::take(&mut owned_in);
                    let mut made_now = HashMap::new();
                    mutate_shape_material(e, &drawn, Some(&mut assets), &mut owned, &mut made_now, &mut commands, |m| {
                        let mut promoted = false;
                        set_material(m, &vals, changed, &mut promoted);
                    });
                    owned
                })
                .unwrap()
        }
        let worn = |app: &App, e: Entity| app.world().get::<MeshMaterial3d<NifMaterial>>(e).unwrap().0.clone();
        let mat = |app: &App, h: &Handle<NifMaterial>| app.world().resource::<Assets<NifMaterial>>().get(h).cloned();
        let mark = |app: &App, e: Entity| app.world().get::<nvf_assets::nif_material::HoledCopy>(e).map(|h| (h.source.clone(), h.copy.clone()));
        let (mut app, _files, mesh, own, _) = crate::effect_shaders::holes_fixture(0xFF00_0013);
        app.update();
        let first_holed = worn(&app, mesh);
        assert_eq!(mark(&app, mesh), Some((own.clone(), first_holed.clone())));

        let owned = edit(&mut app, mesh, HashMap::new(), [0.2, 0.3, 0.4, 0.9, 0.1, 0.2, 20.0, 1.0, 1.0], 3);
        let private = owned[&mesh].clone();
        assert_ne!(private, own);
        assert_ne!(private, first_holed, "the edit copies the material beneath the holed copy");
        assert_eq!(worn(&app, mesh), first_holed, "the holed copy stays worn until the play copies the edit");
        assert_eq!(mark(&app, mesh), Some((private.clone(), first_holed.clone())));
        app.update();
        let (source, holed) = mark(&app, mesh).expect("still holed");
        assert_eq!(source, private);
        assert_eq!(worn(&app, mesh), holed);
        assert!(mat(&app, &first_holed).is_none(), "the old holed copy is gone");
        let m = mat(&app, &holed).unwrap();
        assert_eq!(m.base.emissive, LinearRgba::rgb(0.9, 0.1, 0.2));
        assert!(m.extension.holes_texture.is_some());

        // A second edit makes a fresh private copy (one changed in place would not be seen
        // beneath the holed copy), and the play copies it again.
        let owned = edit(&mut app, mesh, owned, [0.2, 0.3, 0.4, 0.1, 0.8, 0.1, 20.0, 1.0, 1.0], 4);
        let second = owned[&mesh].clone();
        assert_ne!(second, private);
        assert_eq!(worn(&app, mesh), holed);
        app.update();
        let (source, holed) = mark(&app, mesh).expect("still holed");
        assert_eq!(source, second);
        assert_eq!(worn(&app, mesh), holed);
        assert_eq!(mat(&app, &holed).unwrap().base.emissive, LinearRgba::rgb(0.1, 0.8, 0.1));
        let private = second;

        app.world_mut().resource_mut::<crate::effect_shaders::PlaybackTestGame>().0.script_looks.shaders.clear();
        app.update();
        assert_eq!(worn(&app, mesh), private);
        let m = mat(&app, &private).expect("the edited material exists");
        assert!(m.extension.holes_texture.is_none());
        assert_eq!(m.base.emissive, LinearRgba::rgb(0.1, 0.8, 0.1));
        assert_eq!(m.base.alpha_mode, AlphaMode::Opaque);
        assert!(mark(&app, mesh).is_none());
    }

    /// A live alpha or stencil edit that makes the shape blended or double-sided takes its
    /// height map off (#5134); back to opaque, it stays off.
    #[test]
    fn alpha_and_stencil_edits_recheck_the_height_map() {
        let mut images = Assets::<Image>::default();
        let baseline = nvf_assets::authored::Parallax::default();
        // Blend on (flags bit 0, source 6 / destination 7): blended.
        let mut m = height_mapped(&mut images);
        set_alpha_property(&mut m, &[(1 | (6 << 1) | (7 << 5)) as f32, 0.0]);
        assert!(matches!(m.base.alpha_mode, AlphaMode::Blend));
        assert!(m.base.depth_map.is_none());
        assert!(!m.extension.height_overlay);
        assert_eq!(nvf_assets::authored::Parallax::of(&m.base), baseline, "the legacy look's parallax fields");
        // Back to opaque: one way, the height map is not put on again.
        set_alpha_property(&mut m, &[0.0, 0.0]);
        assert!(matches!(m.base.alpha_mode, AlphaMode::Opaque));
        assert!(m.base.depth_map.is_none());
        // Stencil draw mode 3 (both sides, flags bits 10-11).
        let mut m = height_mapped(&mut images);
        set_stencil_property(&mut m, &[(3 << 10) as f32, 0.0, 0.0]);
        assert!(m.base.double_sided);
        assert!(m.base.depth_map.is_none());
        assert!(!m.extension.height_overlay);
        // An edit that keeps it opaque and single-sided leaves it on.
        let mut m = height_mapped(&mut images);
        set_alpha_property(&mut m, &[0.0, 0.0]);
        set_stencil_property(&mut m, &[0.0, 0.0, 0.0]);
        assert!(m.base.depth_map.is_some());
    }

    /// The light in the air draws solid cores of some shapes (solid_cores.rs, #3032), loose
    /// entities of their own: switching it on and off leaves the shapes' components (their
    /// archetype) and children, the reference's root, the node walk and a dropped item's flat
    /// look as they were.
    #[test]
    fn the_lights_solid_cores_leave_the_model_as_it_is() {
        use crate::solid_cores::tests as cores;
        const R: u32 = 7;
        let mut app = cores::app(Some(true));
        let m = cores::add(&mut app, cores::tank());
        let plain = cores::add(&mut app, nvf_assets::nif_material(StandardMaterial::default()));
        // A reference drawn as two flat shapes of its cell, one with a core; one with nodes.
        let w = app.world_mut();
        let cell = w.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
        let root = w.spawn((nvf_play::RefVisual(8), Transform::IDENTITY, Visibility::Inherited)).id();
        let item = w.spawn((nvf_play::dropped::DroppedRoot(9), nvf_play::dropped::DroppedModel("meshes\\item.nif".into()), Transform::IDENTITY, Visibility::Inherited)).id();
        let shapes = [(&m, cell, R), (&plain, cell, R), (&m, root, 8), (&m, item, 9)].map(|(m, parent, r)| {
            let e = cores::place(&mut app, m);
            app.world_mut().entity_mut(e).insert((nvf_play::RefVisual(r), Name::new("Shape"), ChildOf(parent)));
            e
        });
        app.world_mut().spawn((Transform::IDENTITY, Visibility::Inherited, Name::new("Below"), ChildOf(shapes[2])));
        let mut told = |on: bool| {
            app.insert_resource(crate::medium_air_demand::AirDraws(on));
            app.update();
            assert_eq!(cores::cores(&mut app).len(), if on { 3 } else { 0 });
            let w = app.world_mut();
            let kept = [cell, root, item, shapes[0], shapes[1], shapes[2], shapes[3]].map(|e| (w.entity(e).archetype().id(), w.get::<Children>(e).map(|c| c.to_vec())));
            let seen = w
                .run_system_once(move |rigs: Rigs, visuals: Visuals, nodes: NodeQuery, dropped: Dropped| {
                    let tops = [R, 8, 9].map(|r| root_of(r, ModelView::Reference, &rigs, &visuals));
                    let drawn: Vec<Entity> = visuals.iter().map(|v| v.0).collect();
                    (tops, drawn, walk(root, &nodes, &RigNames::default()), drawn_flat(9, &dropped))
                })
                .unwrap();
            (kept, seen)
        };
        let off = told(false);
        assert_eq!(off.1.2.len(), 2, "the shape and the node below it");
        assert_eq!(off.1.3.as_deref(), Some("item.nif"));
        for on in [true, false, true] {
            assert!(told(on) == off, "light {on}");
        }
    }

    /// #2981: a script's alpha-only edit writes every value back, glossiness included; on an
    /// authored material the set's roughness and reflectance stay, the glossiness goes to the
    /// legacy look and applies when the look is restored. A legacy material takes it at once.
    #[test]
    fn a_material_edit_keeps_an_authored_roughness_and_restores_the_scripted_gloss() {
        use nvf_assets::authored::{restore, LegacyLook, AUTHORED_MARK};
        let look = LegacyLook { normal: None, specular: None, roughness: 0.6, reflectance: 2.0, metallic: 0.0, tangents: true, specular_tint: Color::WHITE, parallax: Default::default(), scripted_tint: None };
        let mut m = nvf_assets::nif_material(StandardMaterial { perceptual_roughness: 0.8, reflectance: 0.5, ..default() });
        m.extension.emissive_rule.w = AUTHORED_MARK;
        m.extension.legacy = Some(look.clone());
        // Specular, emissive, glossiness 50, alpha 0.5 (the edit), emissive mult.
        let v = [1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 50.0, 0.5, 1.0];
        let mut promoted = false;
        set_material(&mut m, &v, 7, &mut promoted);
        assert_eq!((m.base.perceptual_roughness, m.base.reflectance, m.base.base_color.alpha()), (0.8, 0.5, 0.5));
        let scripted = nvf_assets::nif_spawn::gloss_roughness(50.0);
        let kept = m.extension.legacy.clone().unwrap();
        assert_eq!(kept.roughness, scripted);
        restore(&mut m, &kept);
        assert_eq!((m.base.perceptual_roughness, m.base.reflectance), (scripted, 2.0));
        // A legacy material: drawn and kept alike.
        let mut l = nvf_assets::nif_material(StandardMaterial::default());
        l.extension.legacy = Some(look);
        let mut promoted_l = false;
        set_material(&mut l, &v, 7, &mut promoted_l);
        assert_eq!((l.base.perceptual_roughness, l.extension.legacy.unwrap().roughness), (scripted, scripted));
        // No legacy look (no set possible): as before.
        let mut plain = nvf_assets::nif_material(StandardMaterial::default());
        let mut promoted_p = false;
        set_material(&mut plain, &v, 7, &mut promoted_p);
        assert_eq!(plain.base.perceptual_roughness, scripted);
    }

    /// #2981: Bevy draws `specular_tint x reflectance`, and the mirror writes the stored
    /// specular colour back on every edit. An alpha-only edit on an authored shape whose stored
    /// colour is black keeps the set's highlight (white tint) and leaves the black colour for
    /// the legacy look; a colour the script sets itself is drawn; a legacy shape takes the
    /// stored colour as before.
    #[test]
    fn an_alpha_edit_keeps_an_authored_highlight_whatever_the_stored_specular_colour() {
        use nvf_assets::authored::{restore, LegacyLook, AUTHORED_MARK};
        let look = LegacyLook { normal: None, specular: None, roughness: 0.6, reflectance: 2.0, metallic: 0.0, tangents: true, specular_tint: Color::WHITE, parallax: Default::default(), scripted_tint: None };
        let black = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 10.0, 0.5, 1.0];
        let mut m = nvf_assets::nif_material(StandardMaterial { reflectance: 0.5, ..default() });
        m.extension.emissive_rule.w = AUTHORED_MARK;
        m.extension.legacy = Some(look.clone());
        let mut promoted = false;
        set_material(&mut m, &black, 7, &mut promoted);
        assert_eq!((m.base.specular_tint, m.base.reflectance), (Color::WHITE, 0.5), "the set's highlight stays");
        assert_eq!(m.base.base_color.alpha(), 0.5);
        let kept = m.extension.legacy.clone().unwrap();
        assert_eq!(kept.specular_tint, Color::linear_rgb(0.0, 0.0, 0.0));
        let mut restored = m.clone();
        restore(&mut restored, &kept);
        assert_eq!(restored.base.specular_tint, Color::linear_rgb(0.0, 0.0, 0.0), "the scripted colour applies once the set is off");
        // The script sets the colour itself: drawn at once, set or not.
        let red = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 10.0, 0.5, 1.0];
        set_material(&mut m, &red, 0, &mut promoted);
        assert_eq!(m.base.specular_tint, Color::linear_rgb(1.0, 0.0, 0.0));
        // A legacy shape, and one with no legacy look: the stored colour, as before.
        let mut l = nvf_assets::nif_material(StandardMaterial::default());
        l.extension.legacy = Some(look);
        let mut promoted_l = false;
        set_material(&mut l, &black, 7, &mut promoted_l);
        let mut plain = nvf_assets::nif_material(StandardMaterial::default());
        let mut promoted_p = false;
        set_material(&mut plain, &black, 7, &mut promoted_p);
        for x in [&l, &plain] {
            assert_eq!(x.base.specular_tint, Color::linear_rgb(0.0, 0.0, 0.0));
        }
    }

    /// Runtime `SetMaterialPropertyValue` trait 7 (material alpha) below `1.0` promotes an
    /// `AlphaMode::Opaque` shape to `AlphaMode::Blend`, restores `AlphaMode::Opaque` when
    /// raised back to `>= 1.0`, and preserves pre-existing `Mask`/`Blend`/`Add` modes.
    #[test]
    fn runtime_material_alpha_promotes_opaque_to_blend_and_restores() {
        let mut opaque = nvf_assets::nif_material(StandardMaterial::default());
        assert_eq!(opaque.base.alpha_mode, AlphaMode::Opaque);
        let mut promoted = false;

        // Non-alpha edit (trait 3) leaves Opaque untouched even if v[7] < 1.0.
        let emissive_only = [0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 10.0, 0.4, 1.0];
        set_material(&mut opaque, &emissive_only, 3, &mut promoted);
        assert_eq!(opaque.base.alpha_mode, AlphaMode::Opaque);
        assert!(!promoted);

        // Trait 7 alpha < 1.0 (e.g. 0.0) promotes Opaque -> Blend.
        let fade_out = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 10.0, 0.0, 1.0];
        set_material(&mut opaque, &fade_out, 7, &mut promoted);
        assert_eq!(opaque.base.alpha_mode, AlphaMode::Blend);
        assert_eq!(opaque.base.base_color.alpha(), 0.0);
        assert!(promoted);

        // Trait 7 alpha >= 1.0 restores Opaque.
        let full_opaque = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 10.0, 1.0, 1.0];
        set_material(&mut opaque, &full_opaque, 7, &mut promoted);
        assert_eq!(opaque.base.alpha_mode, AlphaMode::Opaque);
        assert_eq!(opaque.base.base_color.alpha(), 1.0);
        assert!(!promoted);

        // Pre-existing Mask, Blend, and Add modes are preserved across < 1.0 and >= 1.0 edits.
        for initial_mode in [AlphaMode::Mask(0.5), AlphaMode::Blend, AlphaMode::Add] {
            let mut mat = nvf_assets::nif_material(StandardMaterial {
                alpha_mode: initial_mode,
                ..default()
            });
            let mut mat_promoted = false;
            set_material(&mut mat, &fade_out, 7, &mut mat_promoted);
            assert_eq!(mat.base.alpha_mode, initial_mode);
            assert!(!mat_promoted);
            set_material(&mut mat, &full_opaque, 7, &mut mat_promoted);
            assert_eq!(mat.base.alpha_mode, initial_mode);
            assert!(!mat_promoted);
        }
    }

    #[test]
    fn a_light_source_is_not_a_references_root() {
        const R: u32 = 0x301;
        fn root(world: &mut World) -> Option<Entity> {
            world.run_system_once(|rigs: Rigs, visuals: Visuals| root_of(R, ModelView::Reference, &rigs, &visuals)).unwrap()
        }
        // Without a parent, so that each entity passes the test on its parent and only the
        // filter on light sources can leave it out.
        let mut world = World::new();
        world.spawn((PointLight::default(), RefVisual(R)));
        world.spawn((SpotLight::default(), RefVisual(R)));
        assert_eq!(root(&mut world), None, "its light sources alone");
        let drawn = world.spawn((Transform::IDENTITY, RefVisual(R))).id();
        assert_eq!(root(&mut world), Some(drawn), "not a light source beside it");
    }

    /// #2701: the full-detail ring's draw-only copy of a reference (`nvf_play::DrawOnly`) is
    /// never what the scripts' NIF functions find: only the loaded cell's own entity.
    #[test]
    fn a_draw_only_entity_is_not_a_references_root() {
        const R: u32 = 0x302;
        fn root(world: &mut World) -> Option<Entity> {
            world.run_system_once(|rigs: Rigs, visuals: Visuals| root_of(R, ModelView::Reference, &rigs, &visuals)).unwrap()
        }
        let mut world = World::new();
        world.spawn((Transform::IDENTITY, RefVisual(R), nvf_play::DrawOnly));
        assert_eq!(root(&mut world), None, "the ring's copy alone");
        assert_eq!(world.run_system_once(|v: Visuals| v.iter().count()).unwrap(), 0);
        let drawn = world.spawn((Transform::IDENTITY, RefVisual(R))).id();
        assert_eq!(root(&mut world), Some(drawn), "the loaded cell's entity");
    }

    #[test]
    fn held_entity_resolution_checks_ancestry_depth_and_membership() {
        let mut world = World::new();
        let root = world.spawn(Transform::IDENTITY).id();
        let child = world.spawn((Transform::IDENTITY, ChildOf(root))).id();
        let other = world.spawn(Transform::IDENTITY).id();
        let gap = world.spawn(ChildOf(root)).id();
        let below_gap = world.spawn((Transform::IDENTITY, ChildOf(gap))).id();
        let mut deep = child;
        for _ in 0..32 {
            deep = world.spawn((Transform::IDENTITY, ChildOf(deep))).id();
        }
        world.run_system_once(move |parents: Query<&ChildOf>, mut nodes: NodeQuery| {
            let identity = |e: Entity| SceneIdentity { model: root.to_bits(), node: e.to_bits() };
            let fast = |e, rig| bound_entity_fast(root, identity(e), &parents, &nodes, rig, || panic!("shallow lookup"));
            assert_eq!(fast(child, false), Some(child));
            assert_eq!(fast(other, false), None);
            assert_eq!(fast(below_gap, false), None);
            assert_eq!(fast(root, false), None);
            assert_eq!(fast(root, true), Some(root));
            assert_eq!(bound_entity_fast(root, identity(deep), &parents, &nodes, false, || {
                bound_entity(root, identity(deep), &nodes, &RigNames::default())
            }), Some(deep));

            let held = Held { translation: Some(Vec3::X), ..Default::default() };
            assert!(apply_value(child, held, &mut nodes));
            assert!(!apply_value(child, held, &mut nodes));
            assert_eq!(nodes.get(child).unwrap().1.translation, Vec3::X);
        }).unwrap();
    }

    #[test]
    fn explicitly_selected_player_root_does_not_fall_back_to_another_rig() {
        let mut world = World::new();
        let third = world.spawn(Transform::IDENTITY).id();
        let first = world.spawn(Transform::IDENTITY).id();
        assert_eq!(selected_player_rig(ModelView::ThirdPerson, || Some(third), || Some(first)), Some(third));
        assert_eq!(selected_player_rig(ModelView::FirstPerson, || Some(third), || Some(first)), Some(first));
        assert_eq!(selected_player_rig(ModelView::FirstPerson, || Some(third), || None::<Entity>), None);
        assert_eq!(selected_player_rig(ModelView::ThirdPerson, || None::<Entity>, || Some(first)), None);
    }

    #[test]
    fn legacy_default_is_third_person_and_explicit_selection_stays_concrete() {
        assert_eq!(concrete_view(FormId::PLAYER_REF.0, ModelView::Reference), ModelView::ThirdPerson);
        assert_eq!(concrete_view(FormId::PLAYER_REF.0, ModelView::FirstPerson), ModelView::FirstPerson);
        assert_eq!(concrete_view(0x301, ModelView::FirstPerson), ModelView::Reference);
    }

    #[test]
    fn borrowed_name_search_preserves_dfs_precedence_and_bound_identity() {
        let mut world = World::new();
        let root = world.spawn((Transform::IDENTITY, Name::new("spawn name"))).id();
        let fallback = world.spawn((Transform::IDENTITY, Name::new("TARGET"), ChildOf(root))).id();
        let exact = world.spawn((Transform::IDENTITY, ChildOf(fallback))).id();
        let later = world.spawn((Transform::IDENTITY, Name::new("target"), ChildOf(root))).id();
        let renamed = world.spawn((
            Transform::IDENTITY, Name::new("renamed"), RenamedNifNode, ChildOf(root),
        )).id();
        let outsider = world.spawn(Transform::IDENTITY).id();

        world.run_system_once(move |nodes: NodeQuery| {
            let source = [(root, "skeleton"), (exact, "target"), (renamed, "old name")];
            let names: Vec<_> = source.iter().map(|(_, name)| Some((*name).to_owned())).collect();
            let slots: EntityHashMap<_> = source.into_iter().enumerate().map(|(i, (e, _))| (e, i)).collect();
            let make_ref = || RigNamesRef { root: Some(root), names: &names, slots: Some(&slots) };
            let owned = RigNames {
                root: Some(root),
                names: source.into_iter().map(|(e, name)| (e, name.to_owned())).collect(),
            };
            let mut stack = Vec::new();
            for (name, expected) in [
                ("target", Some(exact)), ("TaRgEt", Some(fallback)),
                ("skeleton", Some(root)), ("spawn name", None),
                ("renamed", Some(renamed)), ("old name", None),
            ] {
                assert_eq!(find_ref(root, name, &nodes, make_ref(), &mut stack), expected);
                assert_eq!(find(root, name, &nodes, &owned), expected);
            }
            for (entity, expected) in [
                (root, Some(root)), (exact, Some(exact)), (later, Some(later)), (outsider, None),
            ] {
                let identity = SceneIdentity { model: root.to_bits(), node: entity.to_bits() };
                assert_eq!(bound_entity_ref(root, identity, &nodes, true, &mut stack), expected);
                assert_eq!(bound_entity(root, identity, &nodes, &owned), expected);
            }
            let root_identity = SceneIdentity { model: root.to_bits(), node: root.to_bits() };
            assert_eq!(bound_entity_ref(root, root_identity, &nodes, false, &mut stack), None);
        }).unwrap();
    }

    #[test]
    fn tagged_held_edits_use_each_rigs_names_and_transform_entities() {
        let mut world = World::new();
        let third = world.spawn(Transform::IDENTITY).id();
        let first = world.spawn(Transform::IDENTITY).id();
        // Skeleton entities have no Name. Both rigs reuse the same authored bone
        // name; choosing the right rig's skeleton map matters as much as its root.
        let third_bone = world.spawn((Transform::from_xyz(30.0, 0.0, 0.0), ChildOf(third))).id();
        let first_bone = world.spawn((Transform::from_xyz(10.0, 0.0, 0.0), ChildOf(first))).id();
        let third_names = RigNames { root: Some(third), names: [(third, "ThirdRoot".into()), (third_bone, "SharedBone".into())].into_iter().collect() };
        let first_names = RigNames { root: Some(first), names: [(first, "FirstRoot".into()), (first_bone, "SharedBone".into())].into_iter().collect() };
        let mut held = HeldModels::new();
        for (view, edit) in [
            (ModelView::FirstPerson, SceneEdit::Translation { r: FormId::PLAYER_REF, node: "SharedBone".into(), v: [1.0, 2.0, 3.0] }),
            (ModelView::FirstPerson, SceneEdit::Scale { r: FormId::PLAYER_REF, node: "SharedBone".into(), v: 2.0 }),
            (ModelView::ThirdPerson, SceneEdit::Scale { r: FormId::PLAYER_REF, node: "SharedBone".into(), v: 3.0 }),
        ] {
            let (view, edit) = SceneEdit::ForModel { view, edit: Box::new(edit) }.into_model();
            assert!(remember_transform(view, &edit, &mut held));
        }
        assert_eq!(held.len(), 2, "one held entry per concrete player model");
        world.run_system_once(move |mut nodes: NodeQuery| {
            for view in [ModelView::ThirdPerson, ModelView::FirstPerson] {
                let (root, names) = selected_player_rig(view, || Some((third, &third_names)), || Some((first, &first_names))).unwrap();
                assert_eq!(find(root, "SharedBone", &nodes, names), Some(if view == ModelView::FirstPerson { first_bone } else { third_bone }));
                apply_held(root, "SharedBone", held[&(FormId::PLAYER_REF.0, view, "SharedBone".into())], &mut nodes, names);
            }
        }).unwrap();
        assert_eq!(world.get::<Transform>(first_bone).unwrap().translation, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(world.get::<Transform>(third_bone).unwrap().translation, Vec3::new(30.0, 0.0, 0.0));
        assert_eq!(world.get::<Transform>(first_bone).unwrap().scale, Vec3::splat(2.0));
        assert_eq!(world.get::<Transform>(third_bone).unwrap().scale, Vec3::splat(3.0));
    }

    /// #3105: a script material edit (`mutate_shape_material`) made while a presence fade
    /// (or overlapping `SetActorAlpha`) runs targets the mesh's own persistent material,
    /// refreshes the see-through copy in place at the combined opacity, and survives after
    /// the fade ends.
    #[test]
    fn a_script_material_edit_during_a_fade_is_kept_after_the_fade_ends() {
        let mut world = World::new();
        world.init_resource::<Assets<NifMaterial>>();
        let mut mat = nvf_assets::nif_material(StandardMaterial::default());
        mat.extension.depth_write = true;
        let own = world.resource_mut::<Assets<NifMaterial>>().add(mat);
        let e = world.spawn(MeshMaterial3d(own.clone())).id();
        // Start both presence fade (0.5) and actor alpha (0.5) -> combined factor 0.25.
        nvf_play::fade::apply_factor(&mut world, e, nvf_play::fade::FadeChannel::Presence, Some(0.5));
        nvf_play::fade::apply_factor(&mut world, e, nvf_play::fade::FadeChannel::ActorAlpha, Some(0.5));
        let fade_copy = world.get::<nvf_play::fade::Fading>(e).unwrap().copy().clone();
        let mut owned = HashMap::new();
        let mut made_now = HashMap::new();
        // First script edit during the fade: emissive + alpha = 0.8 + glossiness.
        let vals = [0.2, 0.3, 0.4, 0.9, 0.1, 0.2, 20.0, 0.8, 1.0];
        let mut owned_out = std::mem::take(&mut owned);
        let mut made_out = std::mem::take(&mut made_now);
        world.run_system_once(move |drawn: DrawnMaterials, mut assets: ResMut<Assets<NifMaterial>>, mut commands: Commands| {
            mutate_shape_material(e, &drawn, Some(&mut assets), &mut owned_out, &mut made_out, &mut commands, |m| {
                let mut promoted = false;
                set_material(m, &vals, 3, &mut promoted);
            });
            // A second edit in the same frame updates the same private persistent copy.
            let vals2 = [0.2, 0.3, 0.4, 0.9, 0.5, 0.2, 20.0, 0.8, 1.0];
            mutate_shape_material(e, &drawn, Some(&mut assets), &mut owned_out, &mut made_out, &mut commands, |m| {
                let mut promoted = false;
                set_material(m, &vals2, 4, &mut promoted);
            });
            assert_eq!(owned_out.len(), 1);
        }).unwrap();
        let edited = world.get::<nvf_play::fade::Fading>(e).expect("still fading").original().clone();
        assert_ne!(edited, own, "edit created a private persistent material");
        // While fading: the see-through copy shows the edited emissive and 0.8 * 0.25 alpha.
        {
            let mats = world.resource::<Assets<NifMaterial>>();
            let drawn = mats.get(&fade_copy).unwrap();
            assert_eq!(drawn.base.emissive, LinearRgba::rgb(0.9, 0.5, 0.2));
            assert!((drawn.base.base_color.alpha() - 0.8 * 0.25).abs() < 1e-6);
            // The persistent material itself keeps full edited alpha (0.8) and opaque mode.
            let base = mats.get(&edited).unwrap();
            assert_eq!(base.base.emissive, LinearRgba::rgb(0.9, 0.5, 0.2));
            assert!((base.base.base_color.alpha() - 0.8).abs() < 1e-6);
            assert_eq!(base.base.alpha_mode, AlphaMode::Opaque);
            assert!(base.extension.depth_write);
        }
        // End both fades: the edited material is put back, not the pre-edit original.
        nvf_play::fade::apply_factor(&mut world, e, nvf_play::fade::FadeChannel::Presence, None);
        nvf_play::fade::apply_factor(&mut world, e, nvf_play::fade::FadeChannel::ActorAlpha, None);
        assert!(world.get::<nvf_play::fade::Fading>(e).is_none());
        assert_eq!(world.get::<MeshMaterial3d<NifMaterial>>(e).unwrap().0, edited);
        let final_mat = world.resource::<Assets<NifMaterial>>().get(&edited).unwrap();
        assert_eq!(final_mat.base.emissive, LinearRgba::rgb(0.9, 0.5, 0.2));
        assert!((final_mat.base.base_color.alpha() - 0.8).abs() < 1e-6);
        assert_eq!(final_mat.base.alpha_mode, AlphaMode::Opaque);
    }

    #[test]
    fn mirror_index_matches_root_of_and_drawn_flat_across_hierarchies_and_drops() {
        const PARENT_CHILD_REF: u32 = 0x401;
        const CHILD_UNDER_OTHER_REF: u32 = 0x402;
        const LIGHT_ONLY_REF: u32 = 0x403;
        const DRAW_ONLY_REF: u32 = 0x404;
        const FLAT_DROP_REF: u32 = 0xFF00_0010;
        const NESTED_DROP_REF: u32 = 0xFF00_0011;
        const MISSING_REF: u32 = 0x4200_1234;

        let mut world = World::new();
        // Hierarchy where parent and child share the same RefVisual: parent wins.
        let top = world.spawn((Transform::IDENTITY, RefVisual(PARENT_CHILD_REF))).id();
        world.spawn((Transform::IDENTITY, RefVisual(PARENT_CHILD_REF), ChildOf(top)));
        // RefVisual entity parented under a different RefVisual: still its own root.
        let nested_other = world.spawn((Transform::IDENTITY, RefVisual(CHILD_UNDER_OTHER_REF), ChildOf(top))).id();
        // Light-only and DrawOnly entities are excluded.
        world.spawn((PointLight::default(), RefVisual(LIGHT_ONLY_REF)));
        world.spawn((Transform::IDENTITY, RefVisual(DRAW_ONLY_REF), nvf_play::DrawOnly));
        // Flat dropped item (children have no children of their own).
        let flat_root = world.spawn((
            nvf_play::dropped::DroppedRoot(FLAT_DROP_REF),
            nvf_play::dropped::DroppedModel("Meshes\\weapons\\pistol.nif".into()),
        )).id();
        world.spawn((Transform::IDENTITY, ChildOf(flat_root)));
        // Nested dropped item (child has a grandchild, so not drawn flat).
        let nested_root = world.spawn((
            nvf_play::dropped::DroppedRoot(NESTED_DROP_REF),
            nvf_play::dropped::DroppedModel("meshes\\clutter\\box.nif".into()),
        )).id();
        let nested_mid = world.spawn((Transform::IDENTITY, ChildOf(nested_root))).id();
        world.spawn((Transform::IDENTITY, ChildOf(nested_mid)));

        let all_refs = [
            PARENT_CHILD_REF,
            CHILD_UNDER_OTHER_REF,
            LIGHT_ONLY_REF,
            DRAW_ONLY_REF,
            FLAT_DROP_REF,
            NESTED_DROP_REF,
            MISSING_REF,
            FormId::PLAYER_REF.0,
        ];
        world.run_system_once(move |rigs: Rigs, visuals: Visuals, dropped: Dropped| {
            let wanted: HashSet<u32> = all_refs.into_iter().collect();
            let index = MirrorIndex::build(&wanted, &rigs, &visuals, &dropped);
            for r in all_refs {
                for view in [ModelView::Reference, ModelView::ThirdPerson, ModelView::FirstPerson] {
                    assert_eq!(
                        index.root_of(r, view),
                        root_of(r, view, &rigs, &visuals),
                        "root mismatch for 0x{r:08X} ({view:?})",
                    );
                }
                assert_eq!(
                    index.drawn_flat(r).map(str::to_string),
                    drawn_flat(r, &dropped),
                    "drawn_flat mismatch for 0x{r:08X}",
                );
            }
            assert_eq!(index.root_of(PARENT_CHILD_REF, ModelView::Reference), Some(top));
            assert_eq!(index.root_of(CHILD_UNDER_OTHER_REF, ModelView::Reference), Some(nested_other));
            assert_eq!(index.root_of(LIGHT_ONLY_REF, ModelView::Reference), None);
            assert_eq!(index.root_of(DRAW_ONLY_REF, ModelView::Reference), None);
            assert_eq!(index.drawn_flat(FLAT_DROP_REF), Some("weapons\\pistol.nif"));
            assert_eq!(index.drawn_flat(NESTED_DROP_REF), None);
            assert_eq!(index.root_of(MISSING_REF, ModelView::Reference), None);
        }).unwrap();
    }

    #[test]
    fn mirror_index_handles_thousands_of_watched_undrawn_refs_and_scene_visuals() {
        let mut world = World::new();
        let mut expected_root = None;
        for i in 0..2_000u32 {
            let r = 0x0010_0000 + i;
            let parent = world.spawn((Transform::IDENTITY, RefVisual(r))).id();
            world.spawn((Transform::IDENTITY, RefVisual(r), ChildOf(parent)));
            if i == 1_500 {
                expected_root = Some((r, parent));
            }
        }
        let (drawn_ref, drawn_entity) = expected_root.unwrap();
        let mut wanted: HashSet<u32> = (0..1_600u32).map(|i| 0x4200_0000 + i).collect();
        wanted.insert(drawn_ref);

        world.run_system_once(move |rigs: Rigs, visuals: Visuals, dropped: Dropped| {
            let index = MirrorIndex::build(&wanted, &rigs, &visuals, &dropped);
            assert_eq!(index.root_of(drawn_ref, ModelView::Reference), Some(drawn_entity));
            assert_eq!(index.visual_roots.len(), 1, "unwatched scene visuals must not populate the index");
            for i in 0..1_600u32 {
                assert_eq!(index.root_of(0x4200_0000 + i, ModelView::Reference), None);
            }
        }).unwrap();
    }
}
