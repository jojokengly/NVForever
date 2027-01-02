//! The clock the generated-panel test fields read their pictures back by (`bc5_field.rs`,
//! `pbr_field.rs`, `pbr_field/reflect.rs`): it counts a rendered frame only when every
//! panel's pipeline, and the blit that writes the field's target, were ready in it (#10533).
//!
//! Bevy draws a frame without the meshes whose pipelines are still being built, so a field
//! that counted every rendered frame could read an empty target back when the pipeline
//! cache was empty. The fields keep their own time limits; past one, [`FieldClock::waited_for`]
//! says what was not ready.

use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bevy::pbr::SpecializedMaterialPipelineCache;
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::render_resource::{CachedPipelineState, PipelineCache, PipelineDescriptor, TextureFormat};
use bevy::render::sync_world::MainEntity;
use bevy::render::view::{ExtractedView, ViewTarget};
use bevy::render::{Render, RenderApp, RenderSystems};

/// The format of every field's target.
pub(crate) const TARGET_FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

/// What the clock watches: the field's cameras, its panels and its target's size.
#[derive(Clone, Default)]
struct Watched {
    cameras: Vec<Entity>,
    panels: Vec<Entity>,
    size: UVec2,
}

#[derive(Default)]
struct Shared {
    frames: AtomicU64,
    watched: Mutex<Watched>,
    last: Mutex<Readiness>,
}

/// One field's clock (`F`: the field's own resource, to tell the clocks apart), shared by
/// the main and the render world.
#[derive(Resource)]
pub(crate) struct FieldClock<F: Send + Sync + 'static>(Arc<Shared>, PhantomData<fn() -> F>);

impl<F: Send + Sync + 'static> Default for FieldClock<F> {
    fn default() -> Self {
        Self(Arc::default(), PhantomData)
    }
}

impl<F: Send + Sync + 'static> Clone for FieldClock<F> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<F: Send + Sync + 'static> FieldClock<F> {
    /// Put the clock in both worlds. `false`: there is no render world.
    pub fn install(app: &mut App) -> bool {
        let clock = Self::default();
        let Some(render) = app.get_sub_app_mut(RenderApp) else { return false };
        // After the render graph and the command submission.
        render.insert_resource(clock.clone()).add_systems(Render, count::<F>.in_set(RenderSystems::Cleanup));
        app.insert_resource(clock);
        true
    }

    /// Watch these cameras, each drawing every one of these panels to a target of `size`.
    pub fn watch(&self, cameras: &[Entity], panels: &[Entity], size: UVec2) {
        *self.0.watched.lock().unwrap_or_else(PoisonError::into_inner) = Watched { cameras: cameras.to_vec(), panels: panels.to_vec(), size };
    }

    /// The frames rendered so far with everything ready.
    pub fn frames(&self) -> u64 {
        self.0.frames.load(Ordering::Acquire)
    }

    /// What the last frame still waited for, for the time limit's message.
    pub fn waited_for(&self) -> String {
        self.0.last.lock().unwrap_or_else(PoisonError::into_inner).describe()
    }

    fn note(&self, seen: Readiness) {
        if seen.ready() {
            self.0.frames.fetch_add(1, Ordering::AcqRel);
        }
        *self.0.last.lock().unwrap_or_else(PoisonError::into_inner) = seen;
    }

    #[cfg(test)]
    pub fn set_frames(&self, frames: u64) {
        self.0.frames.store(frames, Ordering::Release);
    }
}

/// What one rendered frame had ready.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Readiness {
    /// The cameras drawn to their targets, of `cameras`.
    drawn: usize,
    cameras: usize,
    /// The panels whose pipeline was ready, over those cameras, of `panels`.
    ready: usize,
    panels: usize,
    /// The blit onto the target was ready.
    blit: bool,
}

impl Readiness {
    fn ready(&self) -> bool {
        self.cameras > 0 && self.panels > 0 && self.drawn == self.cameras && self.ready == self.panels && self.blit
    }

    fn describe(&self) -> String {
        let blit = if self.blit { "ready" } else { "not ready" };
        format!("last frame: {} of {} field cameras drawn, {} of {} panel pipelines ready, target blit {blit}", self.drawn, self.cameras, self.ready, self.panels)
    }
}

fn count<F: Send + Sync + 'static>(
    clock: Res<FieldClock<F>>, views: Query<(&ExtractedView, &ExtractedCamera), With<ViewTarget>>,
    materials: Option<Res<SpecializedMaterialPipelineCache>>, pipelines: Res<PipelineCache>,
) {
    let watched = clock.0.watched.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if watched.cameras.is_empty() {
        return;
    }
    let mut seen = Readiness { cameras: watched.cameras.len(), panels: watched.cameras.len() * watched.panels.len(), blit: blit_ready(&pipelines), ..default() };
    for &camera in &watched.cameras {
        let camera = MainEntity::from(camera);
        let Some((view, _)) = views.iter().find(|(v, c)| v.retained_view_entity.main_entity == camera && c.physical_target_size == Some(watched.size)) else { continue };
        seen.drawn += 1;
        let Some(drawn) = materials.as_ref().and_then(|m| m.get(&view.retained_view_entity)) else { continue };
        seen.ready += watched.panels.iter().filter(|&&p| drawn.get(&MainEntity::from(p)).is_some_and(|&id| pipelines.get_render_pipeline(id).is_some())).count();
    }
    clock.note(seen);
}

/// Whether the blits onto a target of [`TARGET_FORMAT`] are built, and at least one is.
fn blit_ready(cache: &PipelineCache) -> bool {
    let mut any = false;
    for cached in cache.pipelines() {
        let PipelineDescriptor::RenderPipelineDescriptor(d) = &cached.descriptor else { continue };
        let onto_target = d.fragment.as_ref().and_then(|f| f.targets.first()?.as_ref()).is_some_and(|t| t.format == TARGET_FORMAT);
        if d.label.as_deref() == Some("blit pipeline") && onto_target {
            if !matches!(cached.state, CachedPipelineState::Ok(_)) {
                return false;
            }
            any = true;
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #10533: a frame counts only with every camera drawn, every panel's pipeline built
    /// and the blit built; what is not ready is named.
    #[test]
    fn only_a_frame_with_every_pipeline_ready_counts() {
        let clock = FieldClock::<()>::default();
        let all = Readiness { drawn: 2, cameras: 2, ready: 14, panels: 14, blit: true };
        for short in [Readiness::default(), Readiness { drawn: 1, ..all }, Readiness { ready: 13, ..all }, Readiness { ready: 0, ..all }, Readiness { blit: false, ..all }] {
            clock.note(short);
            assert_eq!(clock.frames(), 0, "{short:?}");
        }
        assert!(clock.waited_for().contains("target blit not ready"), "{}", clock.waited_for());
        clock.note(Readiness { ready: 5, ..all });
        assert!(clock.waited_for().contains("5 of 14 panel pipelines ready"), "{}", clock.waited_for());
        clock.note(all);
        clock.note(all);
        assert_eq!(clock.frames(), 2);
        // A pipeline built anew (the reflection cube attached) stops the count again.
        clock.note(Readiness { ready: 13, ..all });
        assert_eq!(clock.frames(), 2);
    }
}
