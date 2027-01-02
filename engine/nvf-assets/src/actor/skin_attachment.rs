//! Skin joints supplied by a worn part's NIF. Each part owns its own extra bones.

use super::{PartShape, PreparedPart, PreparedSkeleton};
use bevy::{
    ecs::{lifecycle::HookContext, world::DeferredWorld},
    mesh::skinning::SkinnedMeshInverseBindposes,
    prelude::*,
};
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone)]
pub struct PreparedSkinNode {
    pub name: Option<String>,
    pub parent_block: Option<usize>,
    /// A placeholder matching a base bone needs no usable part-local bind pose.
    pub local: Option<Transform>,
}

#[derive(Debug)]
pub struct LiveBone {
    pub name: Option<String>,
    pub entity: Entity,
    pub parent: Option<u32>,
    pub bind: Transform,
}

/// Attached to the actor's skeleton root. Base indices match [`PreparedSkeleton`];
/// removed part indices are retired so a stale index cannot address a new outfit.
#[derive(Component, Debug)]
pub struct LiveSkeleton {
    base: Vec<LiveBone>,
    extra: BTreeMap<u32, LiveBone>,
    next_index: u32,
    parts: HashMap<Entity, WornBones>,
}

#[derive(Debug)]
struct WornBones {
    owners: usize,
    indices: Vec<u32>,
    roots: Vec<Entity>,
}

impl LiveSkeleton {
    pub(super) fn new(skel: &PreparedSkeleton, nodes: &[Entity]) -> Self {
        let base = nodes
            .iter()
            .enumerate()
            .map(|(i, &entity)| LiveBone {
                name: skel.names.get(i).cloned().flatten(),
                entity,
                parent: (i > 0).then(|| skel.parents.get(i).copied().flatten().unwrap_or(0) as u32),
                bind: skel.locals[i],
            })
            .collect();
        Self {
            base,
            extra: BTreeMap::new(),
            next_index: nodes.len() as u32,
            parts: HashMap::new(),
        }
    }

    pub fn bones(&self) -> impl Iterator<Item = (u32, &LiveBone)> {
        self.base
            .iter()
            .enumerate()
            .map(|(i, bone)| (i as u32, bone))
            .chain(self.extra.iter().map(|(&i, bone)| (i, bone)))
    }

    /// A base bone takes precedence over part bones. Duplicate part names resolve
    /// to the first attached instance here; skinning uses each joint's block identity.
    pub fn bone(&self, name: &str) -> Option<u32> {
        self.bones()
            .find_map(|(i, b)| (b.name.as_deref() == Some(name)).then_some(i))
    }

    /// Names in index order, omitting unnamed and removed bones.
    pub fn bone_names(&self) -> impl Iterator<Item = &str> {
        self.bones().filter_map(|(_, b)| b.name.as_deref())
    }

    pub fn get(&self, index: u32) -> Option<&LiveBone> {
        self.base
            .get(index as usize)
            .or_else(|| self.extra.get(&index))
    }

    pub fn parent(&self, index: u32) -> Option<u32> {
        self.get(index)?.parent
    }

    /// A count that changes whenever bones are attached: with the number of bones, it
    /// tells one set of attached bones from another of the same size.
    pub fn generation(&self) -> u32 {
        self.next_index
    }

    fn attach(&mut self, key: Entity, bones: Vec<(Entity, LiveBone)>, owners: usize) {
        let mut part = WornBones {
            owners,
            indices: Vec::with_capacity(bones.len()),
            roots: Vec::new(),
        };
        let mut indices = HashMap::new();
        for (parent, mut bone) in bones {
            bone.parent = indices.get(&parent).copied().or_else(|| {
                part.roots.push(bone.entity);
                self.base
                    .iter()
                    .position(|b| b.entity == parent)
                    .map(|i| i as u32)
            });
            let index = self.next_index;
            self.next_index += 1;
            indices.insert(bone.entity, index);
            self.extra.insert(index, bone);
            part.indices.push(index);
        }
        self.parts.insert(key, part);
    }

    fn remove_owner(&mut self, key: Entity) -> Option<Vec<Entity>> {
        let part = self.parts.get_mut(&key)?;
        part.owners -= 1;
        if part.owners != 0 {
            return None;
        }
        let part = self.parts.remove(&key)?;
        for index in part.indices {
            self.extra.remove(&index);
        }
        Some(part.roots)
    }
}

/// Register a held model's nodes on an actor's skeleton (the weapon in hand, the
/// Animator's extra nodes: `##Slide`, `##Crank`; #8910), so whatever reads the
/// skeleton by name or index (code mods' `visual-bones`, bone overrides) finds them
/// after the skeleton's own bones and any worn part's. Each entry is the node's parent
/// entity and the node; list parents before their children. A parent that is not an
/// earlier entry must be a base bone, else the node becomes a root without a parent.
/// `holder` is the model's top entity: when it is despawned the nodes are dropped
/// again (and their indices retired), while the entities themselves go with it.
pub fn attach_held_nodes(
    commands: &mut Commands,
    actor: Entity,
    holder: Entity,
    bones: Vec<(Entity, LiveBone)>,
) {
    if bones.is_empty() {
        return;
    }
    commands.entity(holder).insert(HeldNodesOwner { actor });
    commands.queue(move |world: &mut World| {
        if let Some(mut skeleton) = world.get_mut::<LiveSkeleton>(actor) {
            skeleton.attach(holder, bones, 1);
        }
    });
}

#[derive(Component)]
#[component(on_remove = remove_held_owner)]
struct HeldNodesOwner {
    actor: Entity,
}

fn remove_held_owner(mut world: DeferredWorld, ctx: HookContext) {
    let Some(&HeldNodesOwner { actor }) = world.get::<HeldNodesOwner>(ctx.entity) else {
        return;
    };
    let holder = ctx.entity;
    world.commands().queue(move |world: &mut World| {
        if let Some(mut skeleton) = world.get_mut::<LiveSkeleton>(actor) {
            // The holder's despawn takes the node entities with it.
            skeleton.remove_owner(holder);
        }
    });
}

// Outfit replacement already despawns a part's meshes. Keep the hierarchy alive
// until its last skinned mesh (including any second material layer) goes away.
#[derive(Component)]
#[component(on_remove = remove_skin_owner)]
struct SkinOwner {
    actor: Entity,
    part: Entity,
}

fn remove_skin_owner(mut world: DeferredWorld, ctx: HookContext) {
    let Some(&SkinOwner { actor, part }) = world.get::<SkinOwner>(ctx.entity) else {
        return;
    };
    world.commands().queue(move |world: &mut World| {
        let Some(roots) = world
            .get_mut::<LiveSkeleton>(actor)
            .and_then(|mut s| s.remove_owner(part))
        else {
            return;
        };
        for root in roots {
            if let Ok(entity) = world.get_entity_mut(root) {
                entity.despawn();
            }
        }
    });
}

#[derive(Default)]
pub(super) struct SkinAttachment {
    joints: HashMap<usize, Entity>,
    bones: Vec<(Entity, LiveBone)>,
    pending_binds: Vec<(
        usize,
        Entity,
        Handle<SkinnedMeshInverseBindposes>,
        usize,
        bevy::math::Affine3A,
    )>,
    pub(super) owners: Vec<Entity>,
}

/// Ordered target aliases and optional partial-skin matching hints for one channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelBoneRules {
    pub left_bones: Vec<String>,
    pub right_bones: Vec<String>,
    pub parent_bone: String,
    pub fallback_substrings: Vec<String>,
}

impl ChannelBoneRules {
    pub fn matches_left(&self, name: &str) -> bool {
        self.left_bones.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    pub fn matches_right(&self, name: &str) -> bool {
        self.right_bones.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    pub fn matches(&self, name: &str) -> bool {
        self.matches_left(name) || self.matches_right(name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialSkinFallbackRules {
    pub primary: ChannelBoneRules,
    pub secondary: ChannelBoneRules,
}

impl Default for PartialSkinFallbackRules {
    fn default() -> Self {
        let channel = |name: &str, parent: &str| ChannelBoneRules {
            left_bones: vec![format!("{name}.L")],
            right_bones: vec![format!("{name}.R")],
            parent_bone: parent.into(),
            fallback_substrings: Vec::new(),
        };
        Self {
            primary: channel("soft_primary", "Bip01 Spine2"),
            secondary: channel("soft_secondary", "Bip01 Pelvis"),
        }
    }
}

impl PartialSkinFallbackRules {
    fn parent(&self, name: &str, base: &PreparedSkeleton) -> Option<usize> {
        let channels = [&self.primary, &self.secondary];
        let channel = channels.into_iter().find(|c| c.matches(name)).or_else(|| {
            let lower = name.to_ascii_lowercase();
            channels.into_iter().find(|c| {
                c.fallback_substrings.iter().any(|hint| {
                    !hint.is_empty() && lower.contains(&hint.to_ascii_lowercase())
                })
            })
        })?;
        base.by_name.get(&channel.parent_bone).copied().or_else(|| {
            base.by_name.iter().filter_map(|(n, &i)| {
                n.eq_ignore_ascii_case(&channel.parent_bone).then_some(i)
            }).min()
        })
    }
}

/// Compute a rigid local bind transform under `parent_bind_world` that cancels `inv_bind`
/// in bind pose (`parent_bind_world * local * inv_bind == I`), keeping vertices rigidly
/// attached to their configured parent with zero stretching [design].
fn rigid_fallback_local(parent_bind_world: bevy::math::Affine3A, inv_bind: Mat4) -> Option<Transform> {
    if !inv_bind.is_finite() || inv_bind.determinant().abs() < 1e-6 {
        return None;
    }
    let bone_world = inv_bind.inverse();
    let parent_mat = Mat4::from(parent_bind_world);
    if !parent_mat.is_finite() || parent_mat.determinant().abs() < 1e-6 {
        return None;
    }
    let local_mat = parent_mat.inverse() * bone_world;
    if !local_mat.is_finite() {
        return None;
    }
    let (scale, rotation, translation) = local_mat.to_scale_rotation_translation();
    if !scale.is_finite() || !rotation.is_finite() || !translation.is_finite() || rotation.length_squared() <= 1e-12 {
        return None;
    }
    Some(Transform {
        translation,
        rotation: rotation.normalize(),
        scale,
    })
}

impl SkinAttachment {
    /// Resolve a path before spawning anything. Only a match on the base skeleton
    /// ends a part-local walk by name; the NIF's parent links identify every other node.
    fn path(
        &self,
        mut block: usize,
        base: &PreparedSkeleton,
        nodes: &[Entity],
        extra: &HashMap<usize, PreparedSkinNode>,
    ) -> Option<(Entity, Vec<usize>)> {
        let mut path = Vec::new();
        loop {
            let joint = extra.get(&block)?;
            if let Some(entity) = joint
                .name
                .as_ref()
                .and_then(|name| base.by_name.get(name))
                .map(|&i| nodes[i])
                .or_else(|| self.joints.get(&block).copied())
            {
                return Some((entity, path));
            }
            if path.len() >= extra.len() {
                return None;
            }
            joint.local?;
            path.push(block);
            block = joint.parent_block?;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn bind(
        &mut self,
        commands: &mut Commands,
        base: &PreparedSkeleton,
        nodes: &[Entity],
        part: &PreparedPart,
        shape: &PartShape,
        partial: bool,
        rules: Option<&PartialSkinFallbackRules>,
    ) -> Option<(Vec<Entity>, bool)> {
        let (binds_handle, names) = shape.skin.as_ref()?;
        let extra = &part.skin_nodes;
        if let Some(joints) = names
            .iter()
            .map(|name| base.by_name.get(name).map(|&i| nodes[i]))
            .collect()
        {
            return Some((joints, false));
        }
        let paths: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                if let Some(&index) = base.by_name.get(name) {
                    return Some((nodes[index], Vec::new()));
                }
                self.path(*shape.skin_blocks.get(i)?, base, nodes, extra)
            })
            .collect();
        if paths.iter().any(Option::is_none) && (!partial || paths.iter().all(Option::is_none)) {
            return None;
        }
        let mut has_extra = false;
        let joints = names
            .iter()
            .enumerate()
            .zip(paths)
            .map(|((joint_i, name), path)| {
                let Some((mut parent, chain)) = path else {
                    if binds_handle != &Handle::default() {
                        if let Some(parent_idx) = rules.and_then(|r| r.parent(name, base)) {
                            if let (Some(&parent_entity), Some(&parent_bind)) =
                                (nodes.get(parent_idx), base.bind_world.get(parent_idx))
                            {
                                has_extra = true;
                                let entity = commands
                                    .spawn((
                                        Name::new(name.clone()),
                                        Transform::IDENTITY,
                                        Visibility::Inherited,
                                        ChildOf(parent_entity),
                                    ))
                                    .id();
                                let bone_idx = self.bones.len();
                                self.bones.push((
                                    parent_entity,
                                    LiveBone {
                                        name: Some(name.clone()),
                                        entity,
                                        parent: None,
                                        bind: Transform::IDENTITY,
                                    },
                                ));
                                self.pending_binds.push((
                                    bone_idx,
                                    entity,
                                    binds_handle.clone(),
                                    joint_i,
                                    parent_bind,
                                ));
                                return entity;
                            }
                        }
                    }
                    return nodes[0];
                };
                has_extra |= !base.by_name.contains_key(name);
                for block in chain.into_iter().rev() {
                    // Another joint of this mesh may already have spawned this ancestor.
                    parent = *self.joints.entry(block).or_insert_with(|| {
                        let joint = &extra[&block];
                        let bind = joint.local.expect("validated part-local bind");
                        let mut entity =
                            commands.spawn((bind, Visibility::Inherited, ChildOf(parent)));
                        if let Some(name) = &joint.name {
                            entity.insert(Name::new(name.clone()));
                        }
                        let entity = entity.id();
                        self.bones.push((
                            parent,
                            LiveBone {
                                name: joint.name.clone(),
                                entity,
                                parent: None,
                                bind,
                            },
                        ));
                        entity
                    });
                }
                parent
            })
            .collect();
        Some((joints, has_extra))
    }

    pub(super) fn finish(
        self,
        commands: &mut Commands,
        actor: Entity,
        base: &PreparedSkeleton,
        nodes: &[Entity],
    ) {
        let Some(&owner) = self.owners.first() else {
            return;
        };
        let count = self.owners.len();
        let mut bones = self.bones;
        let pending_binds = self.pending_binds;
        let fallback = LiveSkeleton::new(base, nodes);
        commands.queue(move |world: &mut World| {
            let resolved: Vec<(usize, Entity, Transform)> = pending_binds
                .into_iter()
                .filter_map(|(bone_idx, entity, binds_handle, joint_i, parent_bind)| {
                    let inv_bind = world
                        .get_resource::<Assets<SkinnedMeshInverseBindposes>>()?
                        .get(&binds_handle)?
                        .get(joint_i)
                        .copied()?;
                    let local = rigid_fallback_local(parent_bind, inv_bind)?;
                    Some((bone_idx, entity, local))
                })
                .collect();
            for (bone_idx, entity, local) in resolved {
                if let Some((_, bone)) = bones.get_mut(bone_idx) {
                    bone.bind = local;
                }
                if let Some(mut transform) = world.get_mut::<Transform>(entity) {
                    *transform = local;
                }
            }
            let Ok(mut root) = world.get_entity_mut(actor) else {
                return;
            };
            if !root.contains::<LiveSkeleton>() {
                root.insert(fallback);
            }
            root.get_mut::<LiveSkeleton>()
                .expect("skeleton registered")
                .attach(owner, bones, count);
        });
        for shape in self.owners {
            commands
                .entity(shape)
                .insert(SkinOwner { actor, part: owner });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_skin_prefers_exact_aliases_and_requires_a_present_parent() {
        let skel = PreparedSkeleton {
            by_name: HashMap::from([("Frame".into(), 2), ("Base".into(), 1)]),
            ..Default::default()
        };
        let mut rules = PartialSkinFallbackRules::default();
        assert_eq!(rules.parent("Panel.L", &skel), None);
        rules.primary.parent_bone = "FRAME".into();
        rules.primary.left_bones.push("Panel.L".into());
        rules.primary.fallback_substrings.push("panel".into());
        rules.secondary.parent_bone = "Base".into();
        rules.secondary.right_bones.push("Panel.B".into());
        assert_eq!(rules.parent("PANEL.l", &skel), Some(2));
        assert_eq!(rules.parent("AuxPanel", &skel), Some(2));
        assert_eq!(rules.parent("Panel.B", &skel), Some(1));
        assert_eq!(rules.parent("Unknown", &skel), None);
        rules.secondary.parent_bone = "Absent".into();
        assert_eq!(rules.parent("Panel.B", &skel), None);
    }

    #[test]
    fn rigid_fallback_local_cancels_inverse_bind_in_bind_pose() {
        let parent_bind = bevy::math::Affine3A::from_rotation_translation(
            Quat::from_rotation_z(0.4),
            Vec3::new(0.0, 2.0, 90.0),
        );
        let bone_world = Mat4::from_rotation_translation(
            Quat::from_rotation_x(-0.2),
            Vec3::new(-6.0, 10.0, 95.0),
        );
        let inv_bind = bone_world.inverse();
        let local = rigid_fallback_local(parent_bind, inv_bind).expect("finite fallback local");
        let product = Mat4::from(parent_bind) * local.to_matrix() * inv_bind;
        assert!(product.abs_diff_eq(Mat4::IDENTITY, 1e-4), "got {product:?}");
    }

    #[test]
    fn partial_skin_resolves_missing_primary_under_spine2_with_exact_bind_product() {
        use bevy::asset::RenderAssetUsages;
        use bevy::ecs::world::CommandQueue;
        use bevy::math::Affine3A;
        use bevy::mesh::PrimitiveTopology;
        use std::sync::Arc;

        let mut world = World::new();
        world.init_resource::<Assets<SkinnedMeshInverseBindposes>>();

        let spine2_bind = Affine3A::from_rotation_translation(
            Quat::from_rotation_z(0.25),
            Vec3::new(0.0, 1.5, 92.0),
        );
        let base = PreparedSkeleton {
            names: vec![Some("Bip01".into()), Some("Bip01 Spine2".into())],
            parents: vec![None, Some(0)],
            locals: vec![
                Transform::IDENTITY,
                Transform::from_matrix(Mat4::from(spine2_bind)),
            ],
            bind_world: vec![Affine3A::IDENTITY, spine2_bind],
            by_name: HashMap::from([("Bip01".into(), 0), ("Bip01 Spine2".into(), 1)]),
            bbx_half_width: None,
        };
        let nodes = vec![
            world.spawn(Transform::IDENTITY).id(),
            world.spawn(Transform::from_matrix(Mat4::from(spine2_bind))).id(),
        ];
        world.entity_mut(nodes[0]).insert(LiveSkeleton::new(&base, &nodes));

        let primary_world = Mat4::from_rotation_translation(
            Quat::from_rotation_x(-0.15),
            Vec3::new(-4.5, 8.0, 96.0),
        );
        let primary_inv_bind = primary_world.inverse();
        let binds_handle = world
            .resource_mut::<Assets<SkinnedMeshInverseBindposes>>()
            .add(SkinnedMeshInverseBindposes::from(vec![
                Mat4::from(spine2_bind).inverse(),
                primary_inv_bind,
            ]));
        let shape = PartShape {
            name: Some("outfit".into()),
            mesh: Handle::default(),
            material: Handle::default(),
            props: crate::nif_spawn::Props::default(),
            cpu: Arc::new(Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())),
            skin: Some((binds_handle, vec!["Bip01 Spine2".into(), "soft_primary.L".into()])),
            skin_blocks: Vec::new(),
            transform: Affine3A::IDENTITY,
            cap: false,
            partitions: Arc::default(),
            ancestors: Vec::new(),
            own: Affine3A::IDENTITY,
            geometry_index: 0,
            initial_hidden: false,
            hidden_ancestors: Vec::new(),
        };
        let part = PreparedPart::default();

        // With allow_partial_skin = false, missing bones still fail to bind.
        let mut strict = SkinAttachment::default();
        let mut strict_q = CommandQueue::default();
        let strict_res = strict.bind(
            &mut Commands::new(&mut strict_q, &world),
            &base,
            &nodes,
            &part,
            &shape,
            false,
            None,
        );
        assert!(strict_res.is_none());

        // With allow_partial_skin = true and a real bindposes handle, soft_primary.L becomes
        // a child of Bip01 Spine2 whose deferred Transform and LiveBone::bind satisfy
        // parent_bind * local * inv_bind == I.
        let owner = world.spawn_empty().id();
        let mut attach = SkinAttachment::default();
        let mut queue = CommandQueue::default();
        let bound = {
            let mut commands = Commands::new(&mut queue, &world);
            let res = attach.bind(&mut commands, &base, &nodes, &part, &shape, true, Some(&PartialSkinFallbackRules::default()));
            attach.owners.push(owner);
            attach.finish(&mut commands, nodes[0], &base, &nodes);
            res
        };
        queue.apply(&mut world);

        let (joints, has_extra) = bound.expect("partial skin should bind");
        assert!(has_extra);
        assert_eq!(joints[0], nodes[1]);
        let primary_ent = joints[1];
        assert_eq!(world.get::<ChildOf>(primary_ent).unwrap().parent(), nodes[1]);

        let ent_local = *world.get::<Transform>(primary_ent).unwrap();
        let live = world.get::<LiveSkeleton>(nodes[0]).unwrap();
        let live_idx = live.bone("soft_primary.L").expect("soft_primary.L registered on LiveSkeleton");
        let live_bone = live.get(live_idx).unwrap();
        assert_eq!(live_bone.entity, primary_ent);
        assert!(Mat4::from(ent_local.compute_affine())
            .abs_diff_eq(Mat4::from(live_bone.bind.compute_affine()), 1e-5));
        let product = Mat4::from(spine2_bind) * ent_local.to_matrix() * primary_inv_bind;
        assert!(product.abs_diff_eq(Mat4::IDENTITY, 1e-4), "got {product:?}");
    }
}
