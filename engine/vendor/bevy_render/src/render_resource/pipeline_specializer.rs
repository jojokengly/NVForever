use bevy_material::descriptor::{
    CachedComputePipelineId, CachedRenderPipelineId, ComputePipelineDescriptor,
    RenderPipelineDescriptor,
};

use crate::render_resource::PipelineCache;
use bevy_ecs::resource::Resource;
use bevy_log::error;
use bevy_material::specialize::SpecializedMeshPipelineError;
use bevy_mesh::{MeshVertexBufferLayoutRef, VertexBufferLayout};
use bevy_platform::{
    collections::{
        hash_map::{Entry, RawEntryMut, VacantEntry},
        HashMap,
    },
    hash::FixedHasher,
};
use bevy_utils::default;
use core::hash::{BuildHasher, Hash, Hasher};

/// A trait that allows constructing different variants of a render pipeline from a key.
///
/// Note: This is intended for modifying your pipeline descriptor on the basis of a key. If your key
/// contains no data then you don't need to specialize. For example, if you are using the
/// [`AsBindGroup`](crate::render_resource::AsBindGroup) without the `#[bind_group_data]` attribute,
/// you don't need to specialize. Instead, create the pipeline directly from [`PipelineCache`] and
/// store its ID.
///
/// See [`SpecializedRenderPipelines`] for more info.
pub trait SpecializedRenderPipeline {
    /// The key that defines each "variant" of the render pipeline.
    type Key: Clone + Hash + PartialEq + Eq;

    /// Construct a new render pipeline based on the provided key.
    fn specialize(&self, key: Self::Key) -> RenderPipelineDescriptor;
}

/// A convenience cache for creating different variants of a render pipeline based on some key.
///
/// Some render pipelines may need to be configured differently depending on the exact situation.
/// This cache allows constructing different render pipelines for each situation based on a key,
/// making it easy to A) construct the necessary pipelines, and B) reuse already constructed
/// pipelines.
///
/// Note: This is intended for modifying your pipeline descriptor on the basis of a key. If your key
/// contains no data then you don't need to specialize. For example, if you are using the
/// [`AsBindGroup`](crate::render_resource::AsBindGroup) without the `#[bind_group_data]` attribute,
/// you don't need to specialize. Instead, create the pipeline directly from [`PipelineCache`] and
/// store its ID.
#[derive(Resource)]
pub struct SpecializedRenderPipelines<S: SpecializedRenderPipeline> {
    cache: HashMap<S::Key, CachedRenderPipelineId>,
}

impl<S: SpecializedRenderPipeline> Default for SpecializedRenderPipelines<S> {
    fn default() -> Self {
        Self { cache: default() }
    }
}

impl<S: SpecializedRenderPipeline> SpecializedRenderPipelines<S> {
    /// Get or create a specialized instance of the pipeline corresponding to `key`.
    pub fn specialize(
        &mut self,
        cache: &PipelineCache,
        pipeline_specializer: &S,
        key: S::Key,
    ) -> CachedRenderPipelineId {
        *self.cache.entry(key.clone()).or_insert_with(|| {
            let descriptor = pipeline_specializer.specialize(key);
            cache.queue_render_pipeline(descriptor)
        })
    }
}

/// A trait that allows constructing different variants of a compute pipeline from a key.
///
/// Note: This is intended for modifying your pipeline descriptor on the basis of a key. If your key
/// contains no data then you don't need to specialize. For example, if you are using the
/// [`AsBindGroup`](crate::render_resource::AsBindGroup) without the `#[bind_group_data]` attribute,
/// you don't need to specialize. Instead, create the pipeline directly from [`PipelineCache`] and
/// store its ID.
///
/// See [`SpecializedComputePipelines`] for more info.
pub trait SpecializedComputePipeline {
    /// The key that defines each "variant" of the compute pipeline.
    type Key: Clone + Hash + PartialEq + Eq;

    /// Construct a new compute pipeline based on the provided key.
    fn specialize(&self, key: Self::Key) -> ComputePipelineDescriptor;
}

/// A convenience cache for creating different variants of a compute pipeline based on some key.
///
/// Some compute pipelines may need to be configured differently depending on the exact situation.
/// This cache allows constructing different compute pipelines for each situation based on a key,
/// making it easy to A) construct the necessary pipelines, and B) reuse already constructed
/// pipelines.
///
/// Note: This is intended for modifying your pipeline descriptor on the basis of a key. If your key
/// contains no data then you don't need to specialize. For example, if you are using the
/// [`AsBindGroup`](crate::render_resource::AsBindGroup) without the `#[bind_group_data]` attribute,
/// you don't need to specialize. Instead, create the pipeline directly from [`PipelineCache`] and
/// store its ID.
#[derive(Resource)]
pub struct SpecializedComputePipelines<S: SpecializedComputePipeline> {
    cache: HashMap<S::Key, CachedComputePipelineId>,
}

impl<S: SpecializedComputePipeline> Default for SpecializedComputePipelines<S> {
    fn default() -> Self {
        Self { cache: default() }
    }
}

impl<S: SpecializedComputePipeline> SpecializedComputePipelines<S> {
    /// Get or create a specialized instance of the pipeline corresponding to `key`.
    pub fn specialize(
        &mut self,
        cache: &PipelineCache,
        specialize_pipeline: &S,
        key: S::Key,
    ) -> CachedComputePipelineId {
        *self.cache.entry(key.clone()).or_insert_with(|| {
            let descriptor = specialize_pipeline.specialize(key);
            cache.queue_compute_pipeline(descriptor)
        })
    }
}

/// A trait that allows constructing different variants of a render pipeline from a key and the
/// particular mesh's vertex buffer layout.
///
/// See [`SpecializedMeshPipelines`] for more info.
pub trait SpecializedMeshPipeline {
    /// The key that defines each "variant" of the render pipeline.
    type Key: Clone + Hash + PartialEq + Eq;

    /// Construct a new render pipeline based on the provided key and vertex layout.
    ///
    /// The returned pipeline descriptor should have a single vertex buffer, which is derived from
    /// `layout`.
    fn specialize(
        &self,
        key: Self::Key,
        layout: &MeshVertexBufferLayoutRef,
    ) -> Result<RenderPipelineDescriptor, SpecializedMeshPipelineError>;
}

/// A cache of different variants of a render pipeline based on a key and the particular mesh's
/// vertex buffer layout.
#[derive(Resource)]
pub struct SpecializedMeshPipelines<S: SpecializedMeshPipeline> {
    mesh_layout_cache: HashMap<(MeshVertexBufferLayoutRef, S::Key), CachedRenderPipelineId>,
    vertex_layout_cache: VertexLayoutCache<S>,
    unique_pipelines: UniquePipelineCache,
}

type VertexLayoutCache<S> = HashMap<
    VertexBufferLayout,
    HashMap<<S as SpecializedMeshPipeline>::Key, CachedRenderPipelineId>,
>;

type UniquePipelineCache = HashMap<VertexBufferLayout, Vec<CachedRenderPipelineId>>;

fn constants_bit_eq(
    a: &[(alloc::borrow::Cow<'static, str>, f64)],
    b: &[(alloc::borrow::Cow<'static, str>, f64)],
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|((ka, va), (kb, vb))| ka == kb && va.to_bits() == vb.to_bits())
}

/// Returns `true` iff every functional GPU field of `a` and `b` is bit-identical
/// (ignoring only the debug `label`, and comparing `f32`/`f64` bias and shader
/// override constants by exact bit pattern).
fn descriptors_functionally_identical(
    a: &RenderPipelineDescriptor,
    b: &RenderPipelineDescriptor,
) -> bool {
    let RenderPipelineDescriptor {
        label: _,
        layout: a_layout,
        immediate_size: a_immediate,
        vertex: a_vertex,
        primitive: a_primitive,
        depth_stencil: a_depth,
        multisample: a_multisample,
        fragment: a_fragment,
        zero_initialize_workgroup_memory: a_zero_init,
    } = a;
    let RenderPipelineDescriptor {
        label: _,
        layout: b_layout,
        immediate_size: b_immediate,
        vertex: b_vertex,
        primitive: b_primitive,
        depth_stencil: b_depth,
        multisample: b_multisample,
        fragment: b_fragment,
        zero_initialize_workgroup_memory: b_zero_init,
    } = b;

    if a_immediate != b_immediate
        || a_zero_init != b_zero_init
        || a_primitive != b_primitive
        || a_multisample != b_multisample
        || a_layout != b_layout
    {
        return false;
    }

    if a_vertex.shader != b_vertex.shader
        || a_vertex.shader_defs != b_vertex.shader_defs
        || a_vertex.entry_point != b_vertex.entry_point
        || a_vertex.buffers != b_vertex.buffers
        || !constants_bit_eq(&a_vertex.constants, &b_vertex.constants)
    {
        return false;
    }

    let depth_eq = match (a_depth, b_depth) {
        (None, None) => true,
        (Some(da), Some(db)) => {
            da == db
                && da.bias.slope_scale.to_bits() == db.bias.slope_scale.to_bits()
                && da.bias.clamp.to_bits() == db.bias.clamp.to_bits()
        }
        _ => false,
    };
    if !depth_eq {
        return false;
    }

    match (a_fragment, b_fragment) {
        (None, None) => true,
        (Some(fa), Some(fb)) => {
            fa.shader == fb.shader
                && fa.shader_defs == fb.shader_defs
                && fa.entry_point == fb.entry_point
                && fa.targets == fb.targets
                && constants_bit_eq(&fa.constants, &fb.constants)
        }
        _ => false,
    }
}

impl<S: SpecializedMeshPipeline> Default for SpecializedMeshPipelines<S> {
    fn default() -> Self {
        Self {
            mesh_layout_cache: Default::default(),
            vertex_layout_cache: Default::default(),
            unique_pipelines: Default::default(),
        }
    }
}

impl<S: SpecializedMeshPipeline> SpecializedMeshPipelines<S> {
    #[inline]
    pub fn get_pipeline(
        &self,
        key: &S::Key,
        layout: &MeshVertexBufferLayoutRef,
    ) -> Option<CachedRenderPipelineId> {
        let hash = {
            let mut hasher = self.mesh_layout_cache.hasher().build_hasher();
            layout.hash(&mut hasher);
            key.hash(&mut hasher);
            hasher.finish()
        };

        self.mesh_layout_cache
            .raw_entry()
            .from_hash(hash, |(l, k)| l == layout && k == key)
            .map(|(_, id)| *id)
    }

    /// Construct a new render pipeline based on the provided key and the mesh's vertex buffer
    /// layout.
    #[inline]
    pub fn specialize(
        &mut self,
        cache: &PipelineCache,
        pipeline_specializer: &S,
        key: S::Key,
        layout: &MeshVertexBufferLayoutRef,
    ) -> Result<CachedRenderPipelineId, SpecializedMeshPipelineError> {
        return match self.mesh_layout_cache.entry((layout.clone(), key.clone())) {
            Entry::Occupied(entry) => Ok(*entry.into_mut()),
            Entry::Vacant(entry) => specialize_slow(
                &mut self.vertex_layout_cache,
                &mut self.unique_pipelines,
                cache,
                pipeline_specializer,
                key,
                layout,
                entry,
            ),
        };

        #[cold]
        fn specialize_slow<S>(
            vertex_layout_cache: &mut VertexLayoutCache<S>,
            unique_pipelines: &mut UniquePipelineCache,
            cache: &PipelineCache,
            specialize_pipeline: &S,
            key: S::Key,
            layout: &MeshVertexBufferLayoutRef,
            entry: VacantEntry<
                (MeshVertexBufferLayoutRef, S::Key),
                CachedRenderPipelineId,
                FixedHasher,
            >,
        ) -> Result<CachedRenderPipelineId, SpecializedMeshPipelineError>
        where
            S: SpecializedMeshPipeline,
        {
            let descriptor = specialize_pipeline
                .specialize(key.clone(), layout)
                .map_err(|mut err| {
                    {
                        let SpecializedMeshPipelineError::MissingVertexAttribute(err) = &mut err;
                        err.pipeline_type = Some(core::any::type_name::<S>());
                    }
                    err
                })?;
            // Different MeshVertexBufferLayouts can produce the same final VertexBufferLayout
            // We want compatible vertex buffer layouts to use the same pipelines, so we must "deduplicate" them
            let layout_map = match vertex_layout_cache
                .raw_entry_mut()
                .from_key(&descriptor.vertex.buffers[0])
            {
                RawEntryMut::Occupied(entry) => entry.into_mut(),
                RawEntryMut::Vacant(entry) => {
                    entry
                        .insert(descriptor.vertex.buffers[0].clone(), Default::default())
                        .1
                }
            };
            Ok(*entry.insert(match layout_map.entry(key) {
                Entry::Occupied(entry) => {
                    if cfg!(debug_assertions) {
                        let matches = cache
                            .with_render_pipeline_descriptor(*entry.get(), |stored_descriptor| {
                                descriptors_functionally_identical(stored_descriptor, &descriptor)
                            })
                            .unwrap_or(true);
                        if !matches {
                            error!(
                                "The cached pipeline descriptor for {} is not \
                                    equal to the generated descriptor for the given key. \
                                    This means the SpecializePipeline implementation uses \
                                    unused' MeshVertexBufferLayout information to specialize \
                                    the pipeline. This is not allowed because it would invalidate \
                                    the pipeline cache.",
                                core::any::type_name::<S>()
                            );
                        }
                    }
                    *entry.into_mut()
                }
                Entry::Vacant(vacant) => {
                    let bucket = match unique_pipelines
                        .raw_entry_mut()
                        .from_key(&descriptor.vertex.buffers[0])
                    {
                        RawEntryMut::Occupied(e) => e.into_mut(),
                        RawEntryMut::Vacant(e) => {
                            e.insert(descriptor.vertex.buffers[0].clone(), Vec::new()).1
                        }
                    };
                    let id = bucket
                        .iter()
                        .copied()
                        .find(|&existing_id| {
                            cache
                                .with_render_pipeline_descriptor(existing_id, |existing| {
                                    descriptors_functionally_identical(existing, &descriptor)
                                })
                                .unwrap_or(false)
                        })
                        .unwrap_or_else(|| {
                            let new_id = cache.queue_render_pipeline(descriptor);
                            bucket.push(new_id);
                            new_id
                        });
                    *vacant.insert(id)
                }
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render_resource::{
        CompareFunction, DepthBiasState, DepthStencilState, Face, FragmentState, StencilState,
        TextureFormat,
    };
    use bevy_asset::RenderAssetUsages;
    use bevy_mesh::{Mesh, MeshVertexBufferLayouts, PrimitiveTopology};

    struct DummySpecializer;

    #[derive(Clone, Hash, PartialEq, Eq)]
    struct DummyKey {
        label: &'static str,
        cull_mode: Option<Face>,
        bias_slope: u32,
        shader_def: Option<&'static str>,
        has_fragment: bool,
    }

    impl SpecializedMeshPipeline for DummySpecializer {
        type Key = DummyKey;

        fn specialize(
            &self,
            key: Self::Key,
            layout: &MeshVertexBufferLayoutRef,
        ) -> Result<RenderPipelineDescriptor, SpecializedMeshPipelineError> {
            let mut desc = RenderPipelineDescriptor {
                label: Some(key.label.into()),
                depth_stencil: Some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(CompareFunction::GreaterEqual),
                    stencil: StencilState::default(),
                    bias: DepthBiasState {
                        constant: 0,
                        slope_scale: f32::from_bits(key.bias_slope),
                        clamp: 0.0,
                    },
                }),
                ..default()
            };
            desc.primitive.cull_mode = key.cull_mode;
            desc.vertex
                .buffers
                .push(layout.0.get_layout(&[Mesh::ATTRIBUTE_POSITION.at_shader_location(0)])?);
            if let Some(def) = key.shader_def {
                desc.vertex.shader_defs.push(def.into());
            }
            if key.has_fragment {
                desc.fragment = Some(FragmentState::default());
            }
            Ok(desc)
        }
    }

    #[test]
    fn specialize_deduplicates_functionally_identical_mesh_pipelines() {
        let (device, _queue) = crate::test_utils::create_dummy_device();
        let cache = PipelineCache::new(device, true);
        let mut pipelines = SpecializedMeshPipelines::<DummySpecializer>::default();

        let mut layouts = MeshVertexBufferLayouts::default();
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32, 0.0, 0.0]]);
        let layout = mesh.get_mesh_vertex_buffer_layout(&mut layouts);

        let k1 = DummyKey {
            label: "prepass_a",
            cull_mode: Some(Face::Back),
            bias_slope: 0.0f32.to_bits(),
            shader_def: None,
            has_fragment: false,
        };
        let k2 = DummyKey {
            label: "prepass_b",
            ..k1.clone()
        };
        let k_neg_zero = DummyKey {
            bias_slope: (-0.0f32).to_bits(),
            ..k1.clone()
        };
        let k_cull = DummyKey {
            cull_mode: None,
            ..k1.clone()
        };
        let k_def = DummyKey {
            shader_def: Some("SKINNED"),
            ..k1.clone()
        };
        let k_frag = DummyKey {
            has_fragment: true,
            ..k1.clone()
        };

        let id1 = pipelines
            .specialize(&cache, &DummySpecializer, k1, &layout)
            .unwrap();
        let id2 = pipelines
            .specialize(&cache, &DummySpecializer, k2, &layout)
            .unwrap();
        let id_neg_zero = pipelines
            .specialize(&cache, &DummySpecializer, k_neg_zero, &layout)
            .unwrap();
        let id_cull = pipelines
            .specialize(&cache, &DummySpecializer, k_cull, &layout)
            .unwrap();
        let id_def = pipelines
            .specialize(&cache, &DummySpecializer, k_def, &layout)
            .unwrap();
        let id_frag = pipelines
            .specialize(&cache, &DummySpecializer, k_frag, &layout)
            .unwrap();

        assert_eq!(id1, id2, "identical functional descriptors share one pipeline ID");
        assert_ne!(id1, id_neg_zero, "bit-distinct depth bias floats must not merge");
        assert_ne!(id1, id_cull);
        assert_ne!(id1, id_def);
        assert_ne!(id1, id_frag);
    }
}
