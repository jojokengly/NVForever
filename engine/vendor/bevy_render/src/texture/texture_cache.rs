use crate::{
    render_resource::{Texture, TextureView},
    renderer::RenderDevice,
};
use bevy_ecs::{prelude::ResMut, resource::Resource};
use bevy_platform::collections::{hash_map::Entry, HashMap};
use wgpu::{TextureAspect, TextureDescriptor, TextureFormat, TextureViewDescriptor};

/// The internal representation of a [`CachedTexture`] used to track whether it was recently used
/// and is currently taken.
struct CachedTextureMeta {
    texture: Texture,
    default_view: TextureView,
    depth_view: Option<TextureView>,
    stencil_view: Option<TextureView>,
    taken: bool,
    frames_since_last_use: usize,
}

/// A cached GPU [`Texture`] with corresponding [`TextureView`].
///
/// This is useful for textures that are created repeatedly (each frame) in the rendering process
/// to reduce the amount of GPU memory allocations.
#[derive(Clone)]
pub struct CachedTexture {
    pub texture: Texture,
    pub default_view: TextureView,
    pub depth_view: Option<TextureView>,
    pub stencil_view: Option<TextureView>,
}

fn aspect_views_for_format(format: TextureFormat) -> (bool, bool) {
    match format.channels() {
        wgpu_types::TextureChannel::DEPTH_STENCIL => (true, true),
        wgpu_types::TextureChannel::DEPTH => (true, false),
        wgpu_types::TextureChannel::STENCIL => (false, true),
        _ => (false, false),
    }
}

fn create_cached_aspect_views(
    texture: &Texture,
    format: TextureFormat,
) -> (Option<TextureView>, Option<TextureView>) {
    let (has_depth, has_stencil) = aspect_views_for_format(format);
    let depth_view = has_depth.then(|| {
        texture.create_view(&TextureViewDescriptor {
            aspect: TextureAspect::DepthOnly,
            ..Default::default()
        })
    });
    let stencil_view = has_stencil.then(|| {
        texture.create_view(&TextureViewDescriptor {
            aspect: TextureAspect::StencilOnly,
            ..Default::default()
        })
    });
    (depth_view, stencil_view)
}

/// This resource caches textures that are created repeatedly in the rendering process and
/// are only required for one frame.
#[derive(Resource, Default)]
pub struct TextureCache {
    textures: HashMap<TextureDescriptor<'static>, Vec<CachedTextureMeta>>,
}

impl TextureCache {
    /// Retrieves a texture that matches the `descriptor`. If no matching one is found a new
    /// [`CachedTexture`] is created.
    pub fn get(
        &mut self,
        render_device: &RenderDevice,
        descriptor: TextureDescriptor<'static>,
    ) -> CachedTexture {
        match self.textures.entry(descriptor) {
            Entry::Occupied(mut entry) => {
                for texture in entry.get_mut().iter_mut() {
                    if !texture.taken {
                        texture.frames_since_last_use = 0;
                        texture.taken = true;
                        return CachedTexture {
                            texture: texture.texture.clone(),
                            default_view: texture.default_view.clone(),
                            depth_view: texture.depth_view.clone(),
                            stencil_view: texture.stencil_view.clone(),
                        };
                    }
                }

                let texture = render_device.create_texture(entry.key());
                tracing::trace!("render target residency: allocated {} estimated bytes for {:?}", texture_bytes(entry.key()), entry.key().label);
                let default_view = texture.create_view(&TextureViewDescriptor::default());
                let (depth_view, stencil_view) =
                    create_cached_aspect_views(&texture, entry.key().format);
                entry.get_mut().push(CachedTextureMeta {
                    texture: texture.clone(),
                    default_view: default_view.clone(),
                    depth_view: depth_view.clone(),
                    stencil_view: stencil_view.clone(),
                    frames_since_last_use: 0,
                    taken: true,
                });
                CachedTexture {
                    texture,
                    default_view,
                    depth_view,
                    stencil_view,
                }
            }
            Entry::Vacant(entry) => {
                let texture = render_device.create_texture(entry.key());
                tracing::trace!("render target residency: allocated {} estimated bytes for {:?}", texture_bytes(entry.key()), entry.key().label);
                let default_view = texture.create_view(&TextureViewDescriptor::default());
                let (depth_view, stencil_view) =
                    create_cached_aspect_views(&texture, entry.key().format);
                entry.insert(vec![CachedTextureMeta {
                    texture: texture.clone(),
                    default_view: default_view.clone(),
                    depth_view: depth_view.clone(),
                    stencil_view: stencil_view.clone(),
                    taken: true,
                    frames_since_last_use: 0,
                }]);
                CachedTexture {
                    texture,
                    default_view,
                    depth_view,
                    stencil_view,
                }
            }
        }
    }

    /// Drop the pool's idle references under memory pressure. A texture requested by any
    /// view this frame is excluded. Existing render passes still hold their own references.
    /// Keep at least two idle frames of grace. Returns estimated bytes retired.
    pub fn trim_idle(&mut self, keep_idle_frames: usize) -> u64 {
        let keep_idle_frames = keep_idle_frames.max(2);
        let mut bytes = 0u64;
        self.textures.retain(|descriptor, textures| {
            textures.retain(|entry| {
                if entry.taken || entry.frames_since_last_use < keep_idle_frames {
                    return true;
                }
                bytes = bytes.saturating_add(texture_bytes(descriptor));
                false
            });
            !textures.is_empty()
        });
        bytes
    }

    /// Estimated bytes currently held by the pool.
    pub fn estimated_bytes(&self) -> u64 {
        self.textures.iter().map(|(descriptor, textures)| {
            texture_bytes(descriptor).saturating_mul(textures.len() as u64)
        }).sum()
    }

    /// Returns `true` if the texture cache contains no textures.
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }

    /// Updates the cache and only retains recently used textures.
    pub fn update(&mut self) {
        self.textures.retain(|_, textures| {
            for texture in textures.iter_mut() {
                texture.frames_since_last_use += 1;
                texture.taken = false;
            }

            textures.retain(|texture| texture.frames_since_last_use < 3);
            !textures.is_empty()
        });
    }
}

fn texture_bytes(descriptor: &TextureDescriptor<'_>) -> u64 {
    let (bw, bh) = descriptor.format.block_dimensions();
    let block_bytes = u64::from(descriptor.format.block_copy_size(None).unwrap_or(4));
    (0..descriptor.mip_level_count).map(|level| {
        let size = descriptor.size.mip_level_size(level, descriptor.dimension);
        u64::from(size.width.div_ceil(bw))
            * u64::from(size.height.div_ceil(bh))
            * u64::from(size.depth_or_array_layers)
            * block_bytes
            * u64::from(descriptor.sample_count)
    }).sum()
}

/// Updates the [`TextureCache`] to only retains recently used textures.
pub fn update_texture_cache_system(mut texture_cache: ResMut<TextureCache>) {
    texture_cache.update();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_aspect_views_match_texture_format_channels() {
        assert_eq!(aspect_views_for_format(TextureFormat::Depth32Float), (true, false));
        assert_eq!(aspect_views_for_format(TextureFormat::Depth24Plus), (true, false));
        assert_eq!(aspect_views_for_format(TextureFormat::Depth24PlusStencil8), (true, true));
        assert_eq!(aspect_views_for_format(TextureFormat::Depth32FloatStencil8), (true, true));
        assert_eq!(aspect_views_for_format(TextureFormat::Stencil8), (false, true));
        assert_eq!(aspect_views_for_format(TextureFormat::Rgba16Float), (false, false));
    }
}
