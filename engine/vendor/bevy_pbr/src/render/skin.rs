use core::mem::{self, size_of};

use bevy_asset::{prelude::AssetChanged, Assets};
use bevy_camera::visibility::ViewVisibility;
use bevy_ecs::prelude::*;
use bevy_math::{Affine3A, Mat4};
use bevy_mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy_platform::collections::{hash_map::Entry, HashMap};
use bevy_render::render_resource::{Buffer, BufferDescriptor};
use bevy_render::settings::WgpuLimits;
use bevy_render::sync_world::{MainEntity, MainEntityHashMap, MainEntityHashSet};
use bevy_render::{
    batching::NoAutomaticBatching,
    render_resource::BufferUsages,
    renderer::{RenderDevice, RenderQueue},
    Extract,
};
use bevy_transform::prelude::GlobalTransform;
use offset_allocator::{Allocation, Allocator};
use smallvec::SmallVec;
use tracing::error;

/// Maximum number of joints supported for skinned meshes.
///
/// It is used to allocate buffers.
/// The correctness of the value depends on the GPU/platform.
/// The current value is chosen because it is guaranteed to work everywhere.
/// To allow for bigger values, a check must be made for the limits
/// of the GPU at runtime, which would mean not using consts anymore.
pub const MAX_JOINTS: usize = 256;

/// The total number of joints we support.
///
/// This is 256 GiB worth of joint matrices, which we will never hit under any
/// reasonable circumstances.
const MAX_TOTAL_JOINTS: u32 = 1024 * 1024 * 1024;

/// The number of joints that we allocate at a time.
///
/// Some hardware requires that uniforms be allocated on 256-byte boundaries, so
/// we need to allocate 4 64-byte matrices at a time to satisfy alignment
/// requirements.
const JOINTS_PER_ALLOCATION_UNIT: u32 = (256 / size_of::<Mat4>()) as u32;

/// The location of the first joint matrix in the skin uniform buffer.
#[derive(Clone, Copy)]
pub struct SkinByteOffset {
    /// The byte offset of the first joint matrix.
    pub byte_offset: u32,
}

impl SkinByteOffset {
    /// Index to be in address space based on the size of a skin uniform.
    const fn from_index(index: usize) -> Self {
        SkinByteOffset {
            byte_offset: (index * size_of::<Mat4>()) as u32,
        }
    }

    /// Returns this skin index in elements (not bytes).
    ///
    /// Each element is a 4x4 matrix.
    pub fn index(&self) -> u32 {
        self.byte_offset / size_of::<Mat4>() as u32
    }
}

/// The GPU buffers containing joint matrices for all skinned meshes.
///
/// This is double-buffered: we store the joint matrices of each mesh for the
/// previous frame in addition to those of each mesh for the current frame. This
/// is for motion vector calculation. Every frame, we swap buffers and overwrite
/// the joint matrix buffer from two frames ago with the data for the current
/// frame.
///
/// Notes on implementation: see comment on top of the `extract_skins` system.
#[derive(Resource)]
pub struct SkinUniforms {
    /// The CPU-side buffer that stores the joint matrices for skinned meshes in
    /// the current frame.
    pub current_staging_buffer: Vec<Mat4>,
    /// The GPU-side buffer that stores the joint matrices for skinned meshes in
    /// the current frame.
    pub current_buffer: Buffer,
    /// The GPU-side buffer that stores the joint matrices for skinned meshes in
    /// the previous frame.
    pub prev_buffer: Buffer,
    /// The offset allocator that manages the placement of the joints within the
    /// [`Self::current_buffer`].
    allocator: Allocator,
    /// Allocation information that we keep about each skin.
    skin_uniform_info: MainEntityHashMap<SkinUniformInfo>,
    /// The total number of joints in the scene.
    ///
    /// We use this as part of our heuristic to decide whether to use
    /// fine-grained change detection.
    total_joints: usize,
}

pub fn skin_uniforms_from_world(device: Res<RenderDevice>, mut commands: Commands) {
    let buffer_usages = (if skins_use_uniform_buffers(&device.limits()) {
        BufferUsages::UNIFORM
    } else {
        BufferUsages::STORAGE
    }) | BufferUsages::COPY_DST;

    // Create the current and previous buffer with the minimum sizes.
    //
    // These will be swapped every frame.
    let current_buffer = device.create_buffer(&BufferDescriptor {
        label: Some("skin uniform buffer"),
        size: MAX_JOINTS as u64 * size_of::<Mat4>() as u64,
        usage: buffer_usages,
        mapped_at_creation: false,
    });
    let prev_buffer = device.create_buffer(&BufferDescriptor {
        label: Some("skin uniform buffer"),
        size: MAX_JOINTS as u64 * size_of::<Mat4>() as u64,
        usage: buffer_usages,
        mapped_at_creation: false,
    });

    let res = SkinUniforms {
        current_staging_buffer: vec![],
        current_buffer,
        prev_buffer,
        allocator: Allocator::new(MAX_TOTAL_JOINTS),
        skin_uniform_info: MainEntityHashMap::default(),
        total_joints: 0,
    };

    commands.insert_resource(res);
}

impl SkinUniforms {
    /// Returns the current offset in joints of the skin in the buffer.
    pub fn skin_index(&self, skin: MainEntity) -> Option<u32> {
        self.skin_uniform_info
            .get(&skin)
            .map(SkinUniformInfo::offset)
    }

    /// Returns the current offset in bytes of the skin in the buffer.
    pub fn skin_byte_offset(&self, skin: MainEntity) -> Option<SkinByteOffset> {
        self.skin_uniform_info.get(&skin).map(|skin_uniform_info| {
            SkinByteOffset::from_index(skin_uniform_info.offset() as usize)
        })
    }

    /// Returns an iterator over all skins in the scene.
    pub fn all_skins(&self) -> impl Iterator<Item = &MainEntity> {
        self.skin_uniform_info.keys()
    }
}

/// Allocation information about each skin.
struct SkinUniformInfo {
    /// The allocation of the joints within the [`SkinUniforms::current_buffer`].
    allocation: Allocation,
    /// Number of joints allocated for this skin.
    num_joints: usize,
}

/// Frame-local scratch storage for [`extract_skins`] so sibling submeshes sharing
/// the same skeleton (`SkinnedMesh::joints`) probe `changed_transforms` only once.
#[derive(Default)]
pub struct ExtractSkinsScratch {
    initialized_this_frame: MainEntityHashSet,
    skeleton_cache: HashMap<(Entity, usize), CachedSkeletonJoints>,
}

struct CachedSkeletonJoints {
    joints: Vec<Entity>,
    changed_joints: SmallVec<[(u16, Affine3A); 32]>,
}

impl SkinUniformInfo {
    /// The offset in joints within the [`SkinUniforms::current_staging_buffer`].
    fn offset(&self) -> u32 {
        self.allocation.offset * JOINTS_PER_ALLOCATION_UNIT
    }
}

/// Returns true if skinning must use uniforms (and dynamic offsets) because
/// storage buffers aren't supported on the current platform.
pub fn skins_use_uniform_buffers(limits: &WgpuLimits) -> bool {
    bevy_render::storage_buffers_are_unsupported(limits)
}

/// Uploads the buffers containing the joints to the GPU.
pub fn prepare_skins(
    render_device: Res<RenderDevice>,
    render_queue: Res<RenderQueue>,
    uniform: ResMut<SkinUniforms>,
) {
    let uniform = uniform.into_inner();

    if uniform.current_staging_buffer.is_empty() {
        return;
    }

    // Swap current and previous buffers.
    mem::swap(&mut uniform.current_buffer, &mut uniform.prev_buffer);

    // Resize the buffers if necessary. Include extra space equal to `MAX_JOINTS`
    // because we need to be able to bind a full uniform buffer's worth of data
    // if skins use uniform buffers on this platform.
    let needed_size = (uniform.current_staging_buffer.len() as u64 + MAX_JOINTS as u64)
        * size_of::<Mat4>() as u64;
    if uniform.current_buffer.size() < needed_size {
        let mut new_size = uniform.current_buffer.size();
        while new_size < needed_size {
            // 1.5× growth factor.
            new_size = (new_size + new_size / 2).next_multiple_of(4);
        }

        // Create the new buffers.
        let buffer_usages = if skins_use_uniform_buffers(&render_device.limits()) {
            BufferUsages::UNIFORM
        } else {
            BufferUsages::STORAGE
        } | BufferUsages::COPY_DST;
        uniform.current_buffer = render_device.create_buffer(&BufferDescriptor {
            label: Some("skin uniform buffer"),
            usage: buffer_usages,
            size: new_size,
            mapped_at_creation: false,
        });
        uniform.prev_buffer = render_device.create_buffer(&BufferDescriptor {
            label: Some("skin uniform buffer"),
            usage: buffer_usages,
            size: new_size,
            mapped_at_creation: false,
        });

        // We've created a new `prev_buffer` but we don't have the previous joint
        // data needed to fill it out correctly. Use the current joint data
        // instead.
        //
        // TODO: This is a bug - will cause motion blur to ignore joint movement
        // for one frame.
        render_queue.write_buffer(
            &uniform.prev_buffer,
            0,
            bytemuck::must_cast_slice(&uniform.current_staging_buffer[..]),
        );
    }

    // Write the data from `uniform.current_staging_buffer` into
    // `uniform.current_buffer`.
    render_queue.write_buffer(
        &uniform.current_buffer,
        0,
        bytemuck::must_cast_slice(&uniform.current_staging_buffer[..]),
    );

    // We don't need to write `uniform.prev_buffer` because we already wrote it
    // last frame, and the data should still be on the GPU.
}

// Notes on implementation:
// We define the uniform binding as an array<mat4x4<f32>, N> in the shader,
// where N is the maximum number of Mat4s we can fit in the uniform binding,
// which may be as little as 16kB or 64kB. But, we may not need all N.
// We may only need, for example, 10.
//
// If we used uniform buffers ‘normally’ then we would have to write a full
// binding of data for each dynamic offset binding, which is wasteful, makes
// the buffer much larger than it needs to be, and uses more memory bandwidth
// to transfer the data, which then costs frame time So @superdump came up
// with this design: just bind data at the specified offset and interpret
// the data at that offset as an array<T, N> regardless of what is there.
//
// So instead of writing N Mat4s when you only need 10, you write 10, and
// then pad up to the next dynamic offset alignment. Then write the next.
// And for the last dynamic offset binding, make sure there is a full binding
// of data after it so that the buffer is of size
// `last dynamic offset` + `array<mat4x4<f32>>`.
//
// Then when binding the first dynamic offset, the first 10 entries in the array
// are what you expect, but if you read the 11th you’re reading ‘invalid’ data
// which could be padding or could be from the next binding.
//
// In this way, we can pack ‘variable sized arrays’ into uniform buffer bindings
// which normally only support fixed size arrays. You just have to make sure
// in the shader that you only read the values that are valid for that binding.
pub fn extract_skins(
    skin_uniforms: ResMut<SkinUniforms>,
    skinned_meshes: Extract<Query<(Entity, &SkinnedMesh)>>,
    changed_skinned_meshes: Extract<
        Query<
            (Entity, &ViewVisibility, &SkinnedMesh),
            Or<(
                Changed<ViewVisibility>,
                Changed<SkinnedMesh>,
                AssetChanged<SkinnedMesh>,
            )>,
        >,
    >,
    skinned_mesh_inverse_bindposes: Extract<Res<Assets<SkinnedMeshInverseBindposes>>>,
    changed_transforms: Extract<Query<(Entity, &GlobalTransform), Changed<GlobalTransform>>>,
    joints: Extract<Query<&GlobalTransform>>,
    mut removed_skinned_meshes_query: Extract<RemovedComponents<SkinnedMesh>>,
    mut scratch: Local<ExtractSkinsScratch>,
) {
    let skin_uniforms = skin_uniforms.into_inner();
    let ExtractSkinsScratch {
        initialized_this_frame,
        skeleton_cache,
    } = &mut *scratch;
    initialized_this_frame.clear();
    skeleton_cache.clear();

    // Find skins that have become visible or invisible on this frame. Allocate,
    // reallocate, or free space for them as necessary.
    add_or_delete_skins(
        skin_uniforms,
        &changed_skinned_meshes,
        &skinned_mesh_inverse_bindposes,
        &joints,
        initialized_this_frame,
    );

    // Extract the transforms for all joints from the scene, and write them into
    // the staging buffer at the appropriate spot. Skip entirely when no
    // `GlobalTransform` changed this frame.
    if !changed_transforms.is_empty() {
        for (skin_entity, skin) in &skinned_meshes {
            extract_joints_for_skin(
                skin_entity.into(),
                skin,
                skin_uniforms,
                initialized_this_frame,
                skeleton_cache,
                &skinned_mesh_inverse_bindposes,
                |joint| {
                    changed_transforms
                        .get(joint)
                        .ok()
                        .map(|(_, transform)| transform.affine())
                },
            );
        }
    }

    // Delete skins that became invisible.
    for skinned_mesh_entity in removed_skinned_meshes_query.read() {
        // Only remove a skin if we didn't pick it up in `add_or_delete_skins`.
        // It's possible that a necessary component was removed and re-added in
        // the same frame.
        let main_entity = MainEntity::from(skinned_mesh_entity);
        if !initialized_this_frame.contains(&main_entity) {
            remove_skin(skin_uniforms, main_entity);
        }
    }

    initialized_this_frame.clear();
    skeleton_cache.clear();
}

/// Searches for all skins that have become visible or invisible this frame and
/// allocations for them as necessary.
fn add_or_delete_skins(
    skin_uniforms: &mut SkinUniforms,
    changed_skinned_meshes: &Query<
        (Entity, &ViewVisibility, &SkinnedMesh),
        Or<(
            Changed<ViewVisibility>,
            Changed<SkinnedMesh>,
            AssetChanged<SkinnedMesh>,
        )>,
    >,
    skinned_mesh_inverse_bindposes: &Assets<SkinnedMeshInverseBindposes>,
    joints: &Query<&GlobalTransform>,
    initialized_this_frame: &mut MainEntityHashSet,
) {
    // Find every skinned mesh that changed one of (1) visibility; (2) joint
    // entities (part of `SkinnedMesh`); (3) the associated
    // `SkinnedMeshInverseBindposes` asset.
    for (skinned_mesh_entity, skinned_mesh_view_visibility, skinned_mesh) in changed_skinned_meshes
    {
        // Remove the skin if it existed last frame.
        let skinned_mesh_entity = MainEntity::from(skinned_mesh_entity);
        initialized_this_frame.insert(skinned_mesh_entity);
        remove_skin(skin_uniforms, skinned_mesh_entity);

        // If the skin is invisible, we're done.
        if !(*skinned_mesh_view_visibility).get() {
            continue;
        }

        // Initialize the skin.
        add_skin(
            skinned_mesh_entity,
            skinned_mesh,
            skin_uniforms,
            skinned_mesh_inverse_bindposes,
            joints,
        );
    }
}

/// Extracts all joints for a single skin and writes their transforms into the
/// CPU staging buffer, sharing per-skeleton changed-joint lookups across
/// sibling submeshes that reference the same `skin.joints` sequence.
fn extract_joints_for_skin(
    skin_entity: MainEntity,
    skin: &SkinnedMesh,
    skin_uniforms: &mut SkinUniforms,
    initialized_this_frame: &MainEntityHashSet,
    skeleton_cache: &mut HashMap<(Entity, usize), CachedSkeletonJoints>,
    skinned_mesh_inverse_bindposes: &Assets<SkinnedMeshInverseBindposes>,
    get_changed_transform: impl FnMut(Entity) -> Option<Affine3A>,
) {
    extract_joints_into_staging(
        skin_entity,
        skin,
        &skin_uniforms.skin_uniform_info,
        &mut skin_uniforms.current_staging_buffer,
        initialized_this_frame,
        skeleton_cache,
        skinned_mesh_inverse_bindposes,
        get_changed_transform,
    );
}

#[allow(clippy::too_many_arguments)]
fn extract_joints_into_staging(
    skin_entity: MainEntity,
    skin: &SkinnedMesh,
    skin_uniform_info: &MainEntityHashMap<SkinUniformInfo>,
    staging_buffer: &mut [Mat4],
    initialized_this_frame: &MainEntityHashSet,
    skeleton_cache: &mut HashMap<(Entity, usize), CachedSkeletonJoints>,
    skinned_mesh_inverse_bindposes: &Assets<SkinnedMeshInverseBindposes>,
    mut get_changed_transform: impl FnMut(Entity) -> Option<Affine3A>,
) {
    // If we initialized the skin this frame, we already populated all
    // the joints, so there's no need to populate them again.
    if !initialized_this_frame.is_empty() && initialized_this_frame.contains(&skin_entity) {
        return;
    }

    // Fetch information about the skin.
    let Some(skin_uniform_info) = skin_uniform_info.get(&skin_entity) else {
        return;
    };
    let Some(skinned_mesh_inverse_bindposes) =
        skinned_mesh_inverse_bindposes.get(&skin.inverse_bindposes)
    else {
        return;
    };
    let Some(&root_joint) = skin.joints.first() else {
        return;
    };

    let base_offset = skin_uniform_info.offset() as usize;
    let inv_bindposes: &[Mat4] = skinned_mesh_inverse_bindposes;

    if skin.joints.len() <= u16::MAX as usize {
        let key = (root_joint, skin.joints.len());
        match skeleton_cache.entry(key) {
            Entry::Occupied(occ) => {
                let cached = occ.get();
                if cached.joints == skin.joints {
                    for &(joint_index, affine) in &cached.changed_joints {
                        let idx = joint_index as usize;
                        if let Some(inv_bindpose) = inv_bindposes.get(idx) {
                            staging_buffer[base_offset + idx] = affine * *inv_bindpose;
                        }
                    }
                    return;
                }
                // Key collision with different joint order/membership: fall back below.
            }
            Entry::Vacant(vac) => {
                let mut changed_joints: SmallVec<[(u16, Affine3A); 32]> = SmallVec::new();
                for (joint_index, &joint) in skin.joints.iter().enumerate() {
                    let Some(affine) = get_changed_transform(joint) else {
                        continue;
                    };
                    changed_joints.push((joint_index as u16, affine));
                    if let Some(inv_bindpose) = inv_bindposes.get(joint_index) {
                        staging_buffer[base_offset + joint_index] = affine * *inv_bindpose;
                    }
                }
                vac.insert(CachedSkeletonJoints {
                    joints: skin.joints.clone(),
                    changed_joints,
                });
                return;
            }
        }
    }

    // Fallback: direct per-joint extraction.
    for (joint_index, (&joint, skinned_mesh_inverse_bindpose)) in skin
        .joints
        .iter()
        .zip(inv_bindposes.iter())
        .enumerate()
    {
        let Some(affine) = get_changed_transform(joint) else {
            continue;
        };
        staging_buffer[base_offset + joint_index] = affine * *skinned_mesh_inverse_bindpose;
    }
}

/// Allocates space for a new skin in the buffers, and populates its joints.
fn add_skin(
    skinned_mesh_entity: MainEntity,
    skinned_mesh: &SkinnedMesh,
    skin_uniforms: &mut SkinUniforms,
    skinned_mesh_inverse_bindposes: &Assets<SkinnedMeshInverseBindposes>,
    joints: &Query<&GlobalTransform>,
) {
    // Allocate space for the joints.
    let Some(allocation) = skin_uniforms.allocator.allocate(
        skinned_mesh
            .joints
            .len()
            .div_ceil(JOINTS_PER_ALLOCATION_UNIT as usize) as u32,
    ) else {
        error!(
            "Out of space for skin: {:?}. Tried to allocate space for {:?} joints.",
            skinned_mesh_entity,
            skinned_mesh.joints.len()
        );
        return;
    };

    // Store that allocation.
    let skin_uniform_info = SkinUniformInfo {
        allocation,
        num_joints: skinned_mesh.joints.len(),
    };

    let skinned_mesh_inverse_bindposes =
        skinned_mesh_inverse_bindposes.get(&skinned_mesh.inverse_bindposes);

    for (joint_index, &joint) in skinned_mesh.joints.iter().enumerate() {
        // Calculate the initial joint matrix.
        let skinned_mesh_inverse_bindpose =
            skinned_mesh_inverse_bindposes.and_then(|skinned_mesh_inverse_bindposes| {
                skinned_mesh_inverse_bindposes.get(joint_index)
            });
        let joint_matrix = match (skinned_mesh_inverse_bindpose, joints.get(joint)) {
            (Some(skinned_mesh_inverse_bindpose), Ok(transform)) => {
                transform.affine() * *skinned_mesh_inverse_bindpose
            }
            _ => Mat4::IDENTITY,
        };

        // Write in the new joint matrix, growing the staging buffer if
        // necessary.
        let buffer_index = skin_uniform_info.offset() as usize + joint_index;
        if skin_uniforms.current_staging_buffer.len() < buffer_index + 1 {
            skin_uniforms
                .current_staging_buffer
                .resize(buffer_index + 1, Mat4::IDENTITY);
        }
        skin_uniforms.current_staging_buffer[buffer_index] = joint_matrix;
    }

    // Record the number of joints.
    skin_uniforms.total_joints += skinned_mesh.joints.len();

    skin_uniforms
        .skin_uniform_info
        .insert(skinned_mesh_entity, skin_uniform_info);
}

/// Deallocates a skin and removes it from the [`SkinUniforms`].
fn remove_skin(skin_uniforms: &mut SkinUniforms, skinned_mesh_entity: MainEntity) {
    let Some(old_skin_uniform_info) = skin_uniforms.skin_uniform_info.remove(&skinned_mesh_entity)
    else {
        return;
    };

    // Free the allocation.
    skin_uniforms
        .allocator
        .free(old_skin_uniform_info.allocation);

    // Update the total number of joints.
    skin_uniforms.total_joints -= old_skin_uniform_info.num_joints;
}

// NOTE: The skinned joints uniform buffer has to be bound at a dynamic offset per
// entity and so cannot currently be batched on WebGL 2.
pub fn no_automatic_skin_batching(
    mut commands: Commands,
    query: Query<Entity, (With<SkinnedMesh>, Without<NoAutomaticBatching>)>,
    render_device: Res<RenderDevice>,
) {
    if !skins_use_uniform_buffers(&render_device.limits()) {
        return;
    }

    for entity in &query {
        commands.entity(entity).try_insert(NoAutomaticBatching);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_math::Vec3;

    #[test]
    fn skeleton_shared_cache_reuses_changed_joints_and_falls_back_on_mismatch() {
        let mut world = World::new();
        let joint_entities: Vec<Entity> = (0..8).map(|_| world.spawn_empty().id()).collect();
        let submeshes: Vec<MainEntity> = (0..4)
            .map(|_| MainEntity::from(world.spawn_empty().id()))
            .collect();
        let mismatched_submesh = MainEntity::from(world.spawn_empty().id());
        let idle_joints: Vec<Entity> = (0..4).map(|_| world.spawn_empty().id()).collect();
        let idle_submeshes: Vec<MainEntity> = (0..3)
            .map(|_| MainEntity::from(world.spawn_empty().id()))
            .collect();

        let mut bindposes = Assets::<SkinnedMeshInverseBindposes>::default();
        let inv_a: Vec<Mat4> = (0..8)
            .map(|i| Mat4::from_translation(Vec3::new(i as f32, 0.0, 0.0)))
            .collect();
        let inv_b: Vec<Mat4> = (0..8)
            .map(|i| Mat4::from_translation(Vec3::new(0.0, i as f32 + 1.0, 0.0)))
            .collect();
        let handle_a = bindposes.add(SkinnedMeshInverseBindposes::from(inv_a.clone()));
        let handle_b = bindposes.add(SkinnedMeshInverseBindposes::from(inv_b.clone()));
        let handle_idle = bindposes.add(SkinnedMeshInverseBindposes::from(vec![Mat4::IDENTITY; 4]));

        let mut staging = vec![Mat4::IDENTITY; 128];
        let mut allocator = Allocator::new(MAX_TOTAL_JOINTS);
        let mut info = MainEntityHashMap::default();
        let mut alloc_skin = |e: MainEntity, n: usize| {
            let allocation = allocator
                .allocate(n.div_ceil(JOINTS_PER_ALLOCATION_UNIT as usize) as u32)
                .unwrap();
            let offset = allocation.offset * JOINTS_PER_ALLOCATION_UNIT;
            info.insert(e, SkinUniformInfo { allocation, num_joints: n });
            offset as usize
        };

        let offsets: Vec<usize> = submeshes.iter().map(|&e| alloc_skin(e, 8)).collect();
        let mismatch_offset = alloc_skin(mismatched_submesh, 8);
        let idle_offsets: Vec<usize> = idle_submeshes.iter().map(|&e| alloc_skin(e, 4)).collect();

        // Only joints 2 and 5 changed this frame.
        let mut changed_map: HashMap<Entity, Affine3A> = HashMap::default();
        let aff2 = Affine3A::from_translation(Vec3::new(10.0, 20.0, 30.0));
        let aff5 = Affine3A::from_translation(Vec3::new(-5.0, 2.0, 7.0));
        changed_map.insert(joint_entities[2], aff2);
        changed_map.insert(joint_entities[5], aff5);

        let initialized = MainEntityHashSet::default();
        let mut skeleton_cache: HashMap<(Entity, usize), CachedSkeletonJoints> = HashMap::default();

        // Run extraction over 4 sibling submeshes sharing `joint_entities` (with two different bindposes).
        let mut lookup_count = 0usize;
        for (i, &e) in submeshes.iter().enumerate() {
            let skin = SkinnedMesh {
                inverse_bindposes: if i % 2 == 0 {
                    handle_a.clone()
                } else {
                    handle_b.clone()
                },
                joints: joint_entities.clone(),
            };
            extract_joints_into_staging(
                e,
                &skin,
                &info,
                &mut staging,
                &initialized,
                &mut skeleton_cache,
                &bindposes,
                |joint| {
                    lookup_count += 1;
                    changed_map.get(&joint).copied()
                },
            );
        }
        // Only the first submesh probed the 8 joints; siblings 2..4 did zero lookups.
        assert_eq!(lookup_count, 8);
        for (i, &off) in offsets.iter().enumerate() {
            let inv = if i % 2 == 0 { &inv_a } else { &inv_b };
            assert_eq!(staging[off + 2], aff2 * inv[2]);
            assert_eq!(staging[off + 5], aff5 * inv[5]);
            assert_eq!(staging[off], Mat4::IDENTITY);
        }

        // Mismatched bone order with the same `(joints[0], len)` key falls back accurately.
        let mut permuted = joint_entities.clone();
        permuted.swap(2, 5);
        let mismatch_skin = SkinnedMesh {
            inverse_bindposes: handle_a.clone(),
            joints: permuted,
        };
        extract_joints_into_staging(
            mismatched_submesh,
            &mismatch_skin,
            &info,
            &mut staging,
            &initialized,
            &mut skeleton_cache,
            &bindposes,
            |joint| {
                lookup_count += 1;
                changed_map.get(&joint).copied()
            },
        );
        assert_eq!(lookup_count, 16);
        assert_eq!(staging[mismatch_offset + 2], aff5 * inv_a[2]);
        assert_eq!(staging[mismatch_offset + 5], aff2 * inv_a[5]);

        // Idle skeleton: first submesh probes 4 joints, siblings 2..3 do zero lookups and zero writes.
        let before_idle = lookup_count;
        for &e in &idle_submeshes {
            let skin = SkinnedMesh {
                inverse_bindposes: handle_idle.clone(),
                joints: idle_joints.clone(),
            };
            extract_joints_into_staging(
                e,
                &skin,
                &info,
                &mut staging,
                &initialized,
                &mut skeleton_cache,
                &bindposes,
                |joint| {
                    lookup_count += 1;
                    changed_map.get(&joint).copied()
                },
            );
        }
        assert_eq!(lookup_count - before_idle, 4);
        for &off in &idle_offsets {
            for j in 0..4 {
                assert_eq!(staging[off + j], Mat4::IDENTITY);
            }
        }
    }
}
