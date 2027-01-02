//! Post-animation snapshots for opted-in Code Mods. Scene IDs include the
//! entity generation; raw handles are never accepted as independent targets.
use crate::{
    codemod_vfx::CodemodVfxState,
    nif_mirror::{self, Rigs, VisualRootCache, Visuals},
    scope_lens::LensMount,
};
use bevy::{
    math::Affine3A,
    mesh::{PrimitiveTopology, VertexAttributeValues},
    prelude::*,
};
use nvf_codemods::{
    codemod_p2a::fnv_codemod::{
        phase3c::{NodePose, Phase3cHost},
        phase5::{self, BindingKind, Geometry, Model, Node},
    },
    codemod_p3c::Phase3cBridge,
};
use nvf_play::space::{to_bevy, to_game};
use std::collections::{BTreeMap, HashMap};

pub struct ScenePlugin;
impl Plugin for ScenePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            PostUpdate,
            sockets.before(bevy::transform::TransformSystems::Propagate),
        )
        .add_systems(
            PostUpdate,
            (snapshot, follow_props)
                .chain()
                .after(crate::codemod_render_fx::publish_player_view)
                .after(bevy::transform::TransformSystems::Propagate)
                .before(bevy::camera::visibility::VisibilitySystems::CheckVisibility),
        );
    }
}

#[derive(Component)]
pub(crate) struct AuthoredPoint;
#[derive(Default)]
struct Points {
    revision: u64,
    roots: Vec<(Entity, String)>,
    spawned: BTreeMap<(Entity, String), Entity>,
}
fn sockets(mut commands: Commands, bridge: Option<Res<Phase3cBridge>>, mut prev: Local<Points>) {
    let Some(s) = bridge.as_deref().map(Phase3cBridge::scene) else {
        return;
    };
    if !s.active() && prev.roots.is_empty() {
        return;
    }
    let roots: Vec<_> = s
        .requests()
        .into_iter()
        .filter_map(|r| {
            let m = s.model(r)?;
            Some((Entity::try_from_bits(m.root)?, m.asset.clone()))
        })
        .collect();
    let revision = s.revision();
    if roots == prev.roots && revision == prev.revision {
        return;
    }
    // Preserve socket identities across unrelated edits so live bindings do not break.
    let mut old_points = std::mem::take(&mut prev.spawned);
    for (parent, asset) in &roots {
        for (name, a) in s.definitions(asset) {
            if name == "optic" {
                continue;
            }
            let forward = Vec3::from_array(a.forward).normalize_or_zero();
            let right = forward.cross(Vec3::from_array(a.up)).normalize_or_zero();
            let up = right.cross(forward);
            let rotation = Quat::from_mat3(&Mat3::from_cols(right, up, -forward));
            let tf = Transform::from_translation(Vec3::from_array(a.pos)).with_rotation(rotation);
            let key = (*parent, name.clone());
            if let Some(id) = old_points
                .remove(&key)
                .filter(|&id| commands.get_entity(id).is_ok())
            {
                commands.entity(id).insert(tf);
                prev.spawned.insert(key, id);
            } else if commands.get_entity(*parent).is_ok() {
                let id = commands
                    .spawn((AuthoredPoint, Name::new(name), tf, ChildOf(*parent)))
                    .id();
                prev.spawned.insert(key, id);
            }
        }
    }
    for id in old_points.into_values() {
        commands.entity(id).try_despawn();
    }
    prev.revision = revision;
    prev.roots = roots;
}
fn axes(xf: Affine3A, view: bool) -> NodePose {
    let p = local_axes(xf, view);
    let game = |a| to_game(Vec3::from_array(a));
    NodePose {
        pos: game(p.pos),
        right: game(p.right),
        forward: game(p.forward),
        up: game(p.up),
    }
}
fn local_axes(xf: Affine3A, view: bool) -> NodePose {
    let map = |axis| xf.transform_vector3(axis).normalize_or_zero();
    let forward = map(if view { Vec3::NEG_Z } else { Vec3::X });
    let right = forward
        .cross(map(if view { Vec3::Y } else { Vec3::Z }))
        .normalize_or_zero();
    NodePose {
        pos: Vec3::from(xf.translation).to_array(),
        forward: forward.to_array(),
        right: right.to_array(),
        up: right.cross(forward).to_array(),
    }
}
fn relative(p: &NodePose, eye: &NodePose) -> NodePose {
    let vec = |a| Vec3::from_array(a);
    let project = |d: Vec3| {
        [
            d.dot(vec(eye.right)),
            d.dot(vec(eye.forward)),
            d.dot(vec(eye.up)),
        ]
    };
    NodePose {
        pos: project(vec(p.pos) - vec(eye.pos)),
        right: project(vec(p.right)),
        forward: project(vec(p.forward)),
        up: project(vec(p.up)),
    }
}
fn inverse(xf: Affine3A) -> [[f32; 3]; 4] {
    let to_local = xf.inverse();
    let dir = |a: Vec3| to_local.transform_vector3(to_bevy(a.to_array())).to_array();
    [
        dir(Vec3::X),
        dir(Vec3::Y),
        dir(Vec3::Z),
        to_local.translation.into(),
    ]
}
type Parts<'w, 's> = Query<
    'w,
    's,
    (
        &'static GlobalTransform,
        Option<&'static Transform>,
        Option<&'static Children>,
        Option<&'static Name>,
        Option<&'static Mesh3d>,
        Option<&'static LensMount>,
        Has<AuthoredPoint>,
    ),
>;

type Faces = std::sync::Arc<[[[f32; 3]; 3]]>;
struct Shape {
    faces: Faces,
    min: Vec3,
    max: Vec3,
    used: u64,
}
#[derive(Default)]
struct GeometryCache(HashMap<AssetId<Mesh>, Shape>);
fn cache_shape(mesh: &Mesh, limit: usize, frame: u64) -> Option<Shape> {
    if mesh.primitive_topology() != PrimitiveTopology::TriangleList {
        return None;
    }
    let VertexAttributeValues::Float32x3(vertices) =
        mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION).ok()??
    else {
        return None;
    };
    let indices = mesh.try_indices_option().ok()?;
    let count = indices.map_or(vertices.len(), |i| i.len()) / 3;
    if count == 0 || count > limit {
        return None;
    }
    let index = |i| match indices {
        Some(bevy::mesh::Indices::U16(x)) => x[i] as usize,
        Some(bevy::mesh::Indices::U32(x)) => x[i] as usize,
        None => i,
    };
    let mut faces = Vec::with_capacity(count);
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for i in 0..count {
        let mut tri = [[0.; 3]; 3];
        for (j, p) in tri.iter_mut().enumerate() {
            *p = *vertices.get(index(i * 3 + j))?;
            let v = Vec3::from_array(*p);
            if !v.is_finite() {
                return None;
            }
            min = min.min(v);
            max = max.max(v);
        }
        faces.push(tri);
    }
    Some(Shape {
        faces: faces.into(),
        min,
        max,
        used: frame,
    })
}
fn capture_shape(
    cache: &mut GeometryCache,
    meshes: &Assets<Mesh>,
    mesh: &Mesh3d,
    xf: Affine3A,
    id: u64,
    model: &mut Model,
    remaining: &mut usize,
) -> Option<[[f32; 3]; 2]> {
    let limit = (*remaining).min(phase5::MAX_TRIANGLES.saturating_sub(model.triangle_count()));
    let key = mesh.0.id();
    let g = match cache.0.entry(key) {
        std::collections::hash_map::Entry::Vacant(v) => {
            v.insert(cache_shape(meshes.get(key)?, limit, model.frame)?)
        }
        std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
    };
    if g.faces.len() > limit {
        return None;
    }
    g.used = model.frame;
    *remaining -= g.faces.len();
    let map = |v| to_game(xf.transform_vector3(v));
    let transform = [
        map(Vec3::X),
        map(Vec3::Y),
        map(Vec3::Z),
        to_game(xf.translation.into()),
    ];
    model.geometry.push(Geometry {
        entity: id,
        local: g.faces.clone(),
        transform,
    });
    let center = xf.transform_point3((g.min + g.max) * 0.5);
    let half = xf.matrix3.abs() * ((g.max - g.min) * 0.5);
    let a = Vec3::from_array(to_game(center - half));
    let b = Vec3::from_array(to_game(center + half));
    Some([a.min(b).to_array(), a.max(b).to_array()])
}
#[allow(clippy::too_many_arguments)]
fn snapshot(
    bridge: Option<Res<Phase3cBridge>>,
    rigs: Rigs,
    visuals: Visuals,
    cache: Option<Res<VisualRootCache>>,
    parts: Parts,
    meshes: Res<Assets<Mesh>>,
    combat: Option<Res<nvf_play::combat::Combat>>,
    cameras: Query<&GlobalTransform, With<nvf_play::PlayerCamera>>,
    mut frame: Local<u64>,
    mut geometry: Local<GeometryCache>,
    mut changes: MessageReader<AssetEvent<Mesh>>,
) {
    let Some(bridge) = bridge.as_deref() else {
        return;
    };
    let scene = bridge.scene();
    if !scene.active() {
        geometry.0.clear();
        changes.clear();
        return;
    }
    for change in changes.read() {
        if let AssetEvent::Modified { id } | AssetEvent::Removed { id } = change {
            geometry.0.remove(id);
        }
    }
    *frame = frame.wrapping_add(1);
    let view = bridge.player_view();
    let eye = cameras
        .single()
        .ok()
        .map(|c| axes(c.affine(), true))
        .unwrap_or_default();
    let mut result = Vec::new();
    let mut remaining = 65536usize;
    for reference in scene.requests() {
        let mut model = Model {
            reference,
            frame: *frame,
            ..Default::default()
        };
        let root = if reference == 0x14 {
            let (Some(v), Some(body), Some(c)) =
                (view.as_ref(), rigs.1.as_deref(), combat.as_deref())
            else {
                continue;
            };
            let Some(w) = c.player_weapon() else { continue };
            let Some(root) = body.held_model(w) else {
                continue;
            };
            model.form = w.0;
            model.asset = body.held_asset().unwrap_or_default().to_owned();
            model.editor_id = v.weapon_editor_id.clone().unwrap_or_default();
            model.scoped = v.has_scope;
            model.drawn = v.weapon_drawn;
            model.aiming = v.is_aiming;
            model.mods = u32::from(c.player_weapon_mods());
            model.sight = body.sighting_node(w).map(Entity::to_bits);
            root
        } else {
            let Some(root) = nif_mirror::root_of_cached(
                reference,
                fnv_game::nif_blocks::ModelView::Reference,
                &rigs,
                &visuals,
                cache.as_deref(),
            ) else {
                continue;
            };
            model.drawn = true;
            if let Ok((_, _, _, Some(name), ..)) = parts.get(root) {
                model.asset = name.as_str().chars().take(256).collect();
            }
            root
        };
        let Ok((world, ..)) = parts.get(root) else {
            continue;
        };
        if world.affine().matrix3.determinant().abs() < 1e-9 {
            continue;
        }
        model.root = root.to_bits();
        model.inverse = inverse(world.affine());
        let mut todo = vec![(root, None)];
        while let Some((e, parent)) = todo.pop() {
            let Ok((xf, local, children, name, mesh, lens, point)) = parts.get(e) else {
                continue;
            };
            let id = e.to_bits();
            if let Some(l) = lens.filter(|_| model.scoped && parent == Some(model.root)) {
                model.optic = Some(id);
                model.radius = l.radius;
            }
            let as_view = lens.is_some() || point;
            let world = axes(xf.affine(), as_view);
            let bounds = mesh.and_then(|m| {
                capture_shape(
                    &mut geometry,
                    &meshes,
                    m,
                    xf.affine(),
                    id,
                    &mut model,
                    &mut remaining,
                )
            });
            model.nodes.push(Node {
                entity: id,
                parent,
                name: name
                    .map(|v| v.as_str().chars().take(256).collect())
                    .unwrap_or_default(),
                mesh: mesh.is_some(),
                local: local
                    .map(|t| local_axes(t.compute_affine(), as_view))
                    .unwrap_or_default(),
                camera: relative(&world, &eye),
                world,
                bounds,
            });
            if model.nodes.len() >= phase5::MAX_NODES {
                break;
            }
            if let Some(kids) = children {
                let room = phase5::MAX_NODES.saturating_sub(model.nodes.len() + todo.len());
                todo.extend(kids.iter().take(room).map(|ch| (ch, Some(id))));
            }
        }
        result.push(model);
    }
    geometry.0.retain(|_, g| g.used == *frame);
    scene.publish(result);
}

// Constraints never reparent a guest prop. On release the native local
// transform is intact. Update descendants together before visibility.
type PropTree<'w, 's> = Query<
    'w,
    's,
    (
        &'static Transform,
        Option<&'static Children>,
        Option<&'static ChildOf>,
    ),
>;
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn follow_props(
    bridge: Option<Res<Phase3cBridge>>,
    vfx: Option<Res<CodemodVfxState>>,
    tree: PropTree,
    mut poses: Query<&mut GlobalTransform>,
    mut previous: Local<HashMap<Entity, ()>>,
    mut commands: Commands,
    body: Option<Res<crate::player_body::PlayerBody>>,
    authored: Query<(), With<AuthoredPoint>>,
    meshes: Query<Has<part_view::Original>, With<Mesh3d>>,
    mut first_parts: Local<HashMap<Entity, bool>>,
) {
    let (Some(bridge), Some(vfx)) = (bridge.as_deref(), vfx.as_deref()) else {
        return;
    };
    let scene = bridge.scene();
    if !scene.active() && previous.is_empty() {
        return;
    }
    let mut targets = BTreeMap::new();
    let mut first_roots = BTreeMap::new();
    let mut next_parts = HashMap::new();
    for b in scene
        .bindings()
        .into_iter()
        .filter(|b| b.kind == BindingKind::Prop)
    {
        scene.set_status(&b.owner, b.camera, b.kind, false);
        let Some(root) = vfx.mesh_root_entity(&b.owner, b.camera) else {
            continue;
        };
        let Some(anchor) = Entity::try_from_bits(b.node) else {
            continue;
        };
        let Ok(pose) = poses.get(anchor) else {
            continue;
        };
        let Ok(model) = scene.snapshot(&b.owner, b.model) else {
            continue;
        };
        let Some(node) = model.node(b.node) else {
            continue;
        };
        let pos = pose.translation();
        let f = to_bevy(node.world.forward);
        let up = to_bevy(node.world.up);
        if f.length_squared() < 0.9 || up.length_squared() < 0.9 {
            continue;
        }
        let rot = Transform::IDENTITY.looking_to(f, up).rotation;
        if !pos.is_finite() || !rot.is_finite() {
            continue;
        }
        let Ok((local, ..)) = tree.get(root) else {
            continue;
        };
        let tf = Transform {
            translation: pos + rot * to_bevy(b.offset),
            rotation: rot,
            scale: local.scale,
        };
        let global = if model.reference == 0x14 && authored.contains(anchor) {
            // The viewmodel camera applies nonuniform scale for its own FOV.
            // Inherit that affine transform just like the gun and lens do.
            first_roots.insert(
                root,
                body.as_deref().is_some_and(|p| p.first_person_drawn()) && model.drawn,
            );
            pose.mul_transform(Transform {
                translation: to_bevy(b.offset),
                scale: local.scale,
                ..default()
            })
        } else {
            GlobalTransform::from(tf)
        };
        targets.insert(root, global);
        scene.set_status(&b.owner, b.camera, b.kind, true);
    }
    let current = targets.keys().copied().map(|e| (e, ())).collect();
    for root in previous.keys().copied() {
        if targets.contains_key(&root) {
            continue;
        }
        let Ok((t, _, p)) = tree.get(root) else {
            continue;
        };
        let global = p
            .and_then(|p| poses.get(p.parent()).ok())
            .map_or_else(|| GlobalTransform::from(*t), |g| g.mul_transform(*t));
        targets.insert(root, global);
    }
    *previous = current;
    for (root, tf) in targets {
        let mut stack = vec![(root, tf)];
        while let Some((e, g)) = stack.pop() {
            if let Some(&shown) = first_roots.get(&root).filter(|_| meshes.contains(e)) {
                if first_parts.get(&e) != Some(&shown) || !meshes.get(e).unwrap_or(false) {
                    commands.queue(move |world: &mut World| part_view::present(world, e, shown));
                }
                next_parts.insert(e, shown);
            }
            if let Ok(mut target) = poses.get_mut(e) {
                *target = g;
            }
            if let Ok((_, Some(children), _)) = tree.get(e) {
                for child in children.iter() {
                    if let Ok((t, ..)) = tree.get(child) {
                        stack.push((child, g.mul_transform(*t)));
                    }
                }
            }
        }
    }
    for &e in first_parts.keys() {
        if !next_parts.contains_key(&e) {
            commands.queue(move |world: &mut World| part_view::restore(world, e));
        }
    }
    *first_parts = next_parts;
}

mod part_view;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn socket_local_basis_round_trips_without_world_axis_conversion() {
        let t =
            Affine3A::from_rotation_translation(Quat::from_rotation_y(0.51), Vec3::new(2., 3., 7.));
        let pose = local_axes(t, true);
        assert_eq!(pose.pos, [2., 3., 7.]);
        let root = Affine3A::from_scale_rotation_translation(
            Vec3::new(2., 3., 1.),
            Quat::from_rotation_x(0.5),
            Vec3::new(4., 3., 1.),
        );
        let scene = phase5::Scene::default();
        scene.set_inspecting(true);
        scene.publish(vec![Model {
            root: 12,
            reference: 20,
            inverse: inverse(root),
            ..Default::default()
        }]);
        let world = axes(root * t, true);
        let back = scene.model_point(20, world.pos).unwrap();
        assert!(Vec3::from_array(back).distance(Vec3::from_array(pose.pos)) < 0.001);
        let f = scene.model_direction(20, world.forward).unwrap();
        assert!(Vec3::from_array(f).distance(Vec3::from_array(pose.forward)) < 0.001);
    }

    #[test]
    fn geometry_cache_tracks_motion_and_respects_capture_limit() {
        let mut assets = Assets::<Mesh>::default();
        let mesh = Mesh3d(assets.add(Mesh::from(Cuboid::new(2., 2., 2.))));
        let mut cache = GeometryCache::default();
        let mut m = Model::default();
        let mut left = 11;
        assert!(capture_shape(
            &mut cache,
            &assets,
            &mesh,
            Affine3A::IDENTITY,
            12,
            &mut m,
            &mut left
        )
        .is_none());
        left = 12;
        for depth in [5., 10.] {
            let xf = Affine3A::from_translation(Vec3::new(0., 0., -depth));
            assert!(capture_shape(&mut cache, &assets, &mesh, xf, 12, &mut m, &mut left).is_some());
            let hit = m.raycast([0.; 3], [0., 1., 0.], 50.).unwrap().unwrap();
            assert!((hit.1 - (depth - 1.)).abs() < 1e-4);
            assert_eq!(cache.0.len(), 1);
            assert_eq!(left, 0);
            left = 12;
            m.geometry.clear();
        }
    }
}
