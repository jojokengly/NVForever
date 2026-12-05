use core::ops::Range;

use bevy_camera::{Camera, Camera3d};
use bevy_core_pipeline::core_3d::TransparentSortingInfo3d;
use bevy_ecs::{
    entity::{Entity, EntityHash},
    query::With,
    system::{Local, Query, ResMut},
};
use bevy_material::{descriptor::CachedRenderPipelineId, labels::DrawFunctionId};
use bevy_math::FloatOrd;
use bevy_platform::collections::HashSet;
use bevy_render::{
    material_bind_groups::MaterialBindGroupIndex,
    render_phase::{
        CachedRenderPipelinePhaseItem, PhaseItem, PhaseItemExtraIndex, SortedPhaseItem,
        ViewSortedRenderPhases,
    },
    sync_world::MainEntity,
    view::{ExtractedView, RetainedViewEntity},
    Extract,
};
use indexmap::IndexMap;

pub struct Transmissive3d {
    /// This item contributes to the scene color copied for the remaining items.
    pub before_copy: bool,
    pub sorting_info: TransparentSortingInfo3d,
    pub distance: f32,
    pub pipeline: CachedRenderPipelineId,
    pub entity: (Entity, MainEntity),
    pub draw_function: DrawFunctionId,
    pub batch_range: Range<u32>,
    pub extra_index: PhaseItemExtraIndex,
    /// Whether the mesh in question is indexed (uses an index buffer in
    /// addition to its vertex buffer).
    pub indexed: bool,
    /// Cached `(packed_layout_group, bind_group_index)` so `SetMaterialBindGroup`
    /// skips per-draw hash lookups and equal-distance items tie-break by slab.
    pub cached_material_bind_group: Option<(u32, MaterialBindGroupIndex)>,
}

impl PhaseItem for Transmissive3d {
    /// For now, automatic batching is disabled for transmissive items because their rendering is
    /// split into multiple steps depending on [`crate::ScreenSpaceTransmission::steps`],
    /// which the batching system doesn't currently know about.
    ///
    /// Having batching enabled would cause the same item to be drawn multiple times across different
    /// steps, whenever the batching range crossed a step boundary.
    ///
    /// Eventually, we could add support for this by having the batching system break up the batch ranges
    /// using the same logic as the transmissive pass, but for now it's simpler to just disable batching.
    const AUTOMATIC_BATCHING: bool = false;
    const PHASE_SLOT: Option<usize> = Some(3);

    #[inline]
    fn entity(&self) -> Entity {
        self.entity.0
    }

    #[inline]
    fn main_entity(&self) -> MainEntity {
        self.entity.1
    }

    #[inline]
    fn draw_function(&self) -> DrawFunctionId {
        self.draw_function
    }

    #[inline]
    fn batch_range(&self) -> &Range<u32> {
        &self.batch_range
    }

    #[inline]
    fn batch_range_mut(&mut self) -> &mut Range<u32> {
        &mut self.batch_range
    }

    #[inline]
    fn extra_index(&self) -> PhaseItemExtraIndex {
        self.extra_index.clone()
    }

    #[inline]
    fn batch_range_and_extra_index_mut(&mut self) -> (&mut Range<u32>, &mut PhaseItemExtraIndex) {
        (&mut self.batch_range, &mut self.extra_index)
    }

    #[inline]
    fn cached_material_bind_group(&self) -> Option<(u32, MaterialBindGroupIndex)> {
        let (packed_layout_group, group_index) = self.cached_material_bind_group?;
        let layout_group = packed_layout_group & 0x3fff_ffff;
        (layout_group != 0).then_some((layout_group, group_index))
    }
}

impl SortedPhaseItem for Transmissive3d {
    // NOTE: Values increase towards the camera. Back-to-front ordering for transmissive means we need an ascending sort.
    type SortKey = (bool, FloatOrd);

    #[inline]
    fn sort_key(&self) -> Self::SortKey {
        (!self.before_copy, FloatOrd(self.distance))
    }

    #[inline]
    fn sort(items: &mut IndexMap<(Entity, MainEntity), Transmissive3d, EntityHash>) {
        items.sort_by_key(|_, item| {
            (
                item.sort_key(),
                item.cached_material_bind_group
                    .map(|(lg, bg)| (lg & 0x3fff_ffff, bg.0, lg >> 30)),
                item.draw_function,
                item.pipeline,
            )
        });
    }

    fn recalculate_sort_keys(
        items: &mut IndexMap<(Entity, MainEntity), Self, EntityHash>,
        view: &ExtractedView,
    ) {
        // Determine the distance to the view for each phase item.
        let rangefinder = view.rangefinder3d();
        for item in items.values_mut() {
            item.distance = item.sorting_info.sort_distance(&rangefinder);
        }
    }

    #[inline]
    fn indexed(&self) -> bool {
        self.indexed
    }
}

impl CachedRenderPipelinePhaseItem for Transmissive3d {
    #[inline]
    fn cached_pipeline(&self) -> CachedRenderPipelineId {
        self.pipeline
    }
}

pub fn extract_transmissive_camera_phases(
    mut transmissive_3d_phases: ResMut<ViewSortedRenderPhases<Transmissive3d>>,
    cameras: Extract<Query<(Entity, &Camera), With<Camera3d>>>,
    mut live_entities: Local<HashSet<RetainedViewEntity>>,
) {
    live_entities.clear();

    for (main_entity, camera) in &cameras {
        if !camera.is_active {
            continue;
        }

        // This is the main camera, so use the first subview index (0).
        let retained_view_entity = RetainedViewEntity::new(main_entity.into(), None, 0);

        transmissive_3d_phases.prepare_for_new_frame(retained_view_entity);
        live_entities.insert(retained_view_entity);
    }

    transmissive_3d_phases.retain(|view_entity, _| live_entities.contains(view_entity));
}
