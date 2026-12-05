use crate::{
    render_asset::{AssetExtractionError, PrepareAssetError, RenderAsset},
    render_resource::{DefaultImageSampler, Sampler, SamplerId, Texture, TextureView},
    renderer::{RenderDevice, RenderQueue},
};
use bevy_asset::{AssetId, RenderAssetUsages};
use bevy_ecs::system::{lifetimeless::SRes, Local, SystemParamItem};
use bevy_image::{Image, ImageSampler};
use bevy_log::warn;
use bevy_math::{AspectRatio, UVec2};
use bevy_platform::collections::HashMap;
use wgpu::{
    AddressMode, CompareFunction, Extent3d, FilterMode, MipmapFilterMode, SamplerBorderColor,
    SamplerDescriptor, TexelCopyBufferLayout, TextureFormat, TextureUsages,
};
use wgpu_types::{TextureDescriptor, TextureViewDescriptor};

/// Semantic key for deduplicating [`Sampler`] objects created by [`GpuImage::prepare_asset`].
///
/// Without deduplication, every [`Image`] with [`ImageSampler::Descriptor`] creates a distinct
/// `VkSampler` and [`SamplerId`], overflowing `SAMPLER_BINDLESS_LIMIT` and causing bindless
/// material allocators to spill into many slabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SamplerCacheKey {
    address_mode_u: AddressMode,
    address_mode_v: AddressMode,
    address_mode_w: AddressMode,
    mag_filter: FilterMode,
    min_filter: FilterMode,
    mipmap_filter: MipmapFilterMode,
    lod_min_clamp_bits: u32,
    lod_max_clamp_bits: u32,
    compare: Option<CompareFunction>,
    anisotropy_clamp: u16,
    border_color: Option<SamplerBorderColor>,
}

impl SamplerCacheKey {
    #[inline]
    fn from_wgpu(desc: &SamplerDescriptor<'_>) -> Self {
        Self {
            address_mode_u: desc.address_mode_u,
            address_mode_v: desc.address_mode_v,
            address_mode_w: desc.address_mode_w,
            mag_filter: desc.mag_filter,
            min_filter: desc.min_filter,
            mipmap_filter: desc.mipmap_filter,
            lod_min_clamp_bits: desc.lod_min_clamp.to_bits(),
            lod_max_clamp_bits: desc.lod_max_clamp.to_bits(),
            compare: desc.compare,
            anisotropy_clamp: desc.anisotropy_clamp,
            border_color: desc.border_color,
        }
    }
}

/// Per-device cache of deduplicated [`Sampler`]s used by [`GpuImage::prepare_asset`].
///
/// Keyed by the active [`DefaultImageSampler`]'s [`SamplerId`] so device recovery
/// (which recreates [`DefaultImageSampler`]) automatically flushes stale handles.
#[derive(Default)]
pub struct GpuImageSamplerCache {
    device_epoch: Option<SamplerId>,
    samplers: HashMap<SamplerCacheKey, Sampler>,
}

impl GpuImageSamplerCache {
    #[inline]
    fn get_or_create(
        &mut self,
        default_sampler: &DefaultImageSampler,
        render_device: &RenderDevice,
        wgpu_desc: &SamplerDescriptor<'_>,
    ) -> Sampler {
        let epoch = default_sampler.id();
        if self.device_epoch != Some(epoch) {
            self.samplers.clear();
            self.device_epoch = Some(epoch);
        }
        let key = SamplerCacheKey::from_wgpu(wgpu_desc);
        self.samplers
            .entry(key)
            .or_insert_with(|| render_device.create_sampler(wgpu_desc))
            .clone()
    }
}

/// The GPU-representation of an [`Image`].
/// Consists of the [`Texture`], its [`TextureView`] and the corresponding [`Sampler`], and the texture's size.
#[derive(Debug, Clone)]
pub struct GpuImage {
    pub texture: Texture,
    pub texture_view: TextureView,
    pub sampler: Sampler,
    pub texture_descriptor: TextureDescriptor<Option<&'static str>, &'static [TextureFormat]>,
    pub texture_view_descriptor: Option<TextureViewDescriptor<Option<&'static str>>>,
    pub had_data: bool,
}

impl RenderAsset for GpuImage {
    type SourceAsset = Image;
    type Param = (
        SRes<RenderDevice>,
        SRes<RenderQueue>,
        SRes<DefaultImageSampler>,
        Local<'static, GpuImageSamplerCache>,
    );

    #[inline]
    fn asset_usage(image: &Self::SourceAsset) -> RenderAssetUsages {
        image.asset_usage
    }

    fn take_gpu_data(
        source: &mut Self::SourceAsset,
        previous_gpu_asset: Option<&Self>,
    ) -> Result<Self::SourceAsset, AssetExtractionError> {
        let data = source.data.take();

        // check if this image originally had data and no longer does, that implies it
        // has already been extracted
        let valid_upload = data.is_some() || previous_gpu_asset.is_none_or(|prev| !prev.had_data);

        valid_upload
            .then(|| Self::SourceAsset {
                data,
                ..source.clone()
            })
            .ok_or(AssetExtractionError::AlreadyExtracted)
    }

    #[inline]
    fn byte_len(image: &Self::SourceAsset) -> Option<usize> {
        image.data.as_ref().map(Vec::len)
    }

    /// Converts the extracted image into a [`GpuImage`].
    fn prepare_asset(
        image: Self::SourceAsset,
        _: AssetId<Self::SourceAsset>,
        (render_device, render_queue, default_sampler, sampler_cache): &mut SystemParamItem<
            Self::Param,
        >,
        previous_asset: Option<&Self>,
    ) -> Result<Self, PrepareAssetError<Self::SourceAsset>> {
        let had_data = image.data.is_some();
        let texture = if let Some(prev) = previous_asset
            && prev.texture_descriptor == image.texture_descriptor
            && (!had_data
                || prev
                    .texture_descriptor
                    .usage
                    .contains(TextureUsages::COPY_DST))
            && let Some(block_bytes) = image.texture_descriptor.format.block_copy_size(None)
        {
            if let Some(ref data) = image.data {
                let (block_width, block_height) =
                    image.texture_descriptor.format.block_dimensions();

                // queue copy
                render_queue.write_texture(
                    prev.texture.as_image_copy(),
                    data,
                    TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(image.width() / block_width * block_bytes),
                        rows_per_image: Some(image.height() / block_height),
                    },
                    image.texture_descriptor.size,
                );
            }

            if !image.copy_on_resize {
                // TODO else could clear here? probably not necessary as textures without data are only useful as render
                // targets and will normally be overwritten immediately anyway
            }

            // reuse previous texture
            prev.texture.clone()
        } else if let Some(ref data) = image.data {
            render_device.create_texture_with_data(
                render_queue,
                &image.texture_descriptor,
                image.data_order,
                data,
            )
        } else {
            let new_texture = render_device.create_texture(&image.texture_descriptor);
            if image.copy_on_resize {
                if let Some(previous) = previous_asset {
                    let mut command_encoder =
                        render_device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("copy_image_on_resize"),
                        });
                    let copy_size = Extent3d {
                        width: image
                            .texture_descriptor
                            .size
                            .width
                            .min(previous.texture_descriptor.size.width),
                        height: image
                            .texture_descriptor
                            .size
                            .height
                            .min(previous.texture_descriptor.size.height),
                        depth_or_array_layers: image
                            .texture_descriptor
                            .size
                            .depth_or_array_layers
                            .min(previous.texture_descriptor.size.depth_or_array_layers),
                    };

                    command_encoder.copy_texture_to_texture(
                        previous.texture.as_image_copy(),
                        new_texture.as_image_copy(),
                        copy_size,
                    );
                    render_queue.submit([command_encoder.finish()]);
                } else {
                    warn!("No previous asset to copy from for image: {:?}", image);
                }
            }
            new_texture
        };

        let texture_view = if let Some(prev) = previous_asset.as_ref()
            && prev.texture_descriptor == image.texture_descriptor
            && prev
                .texture_descriptor
                .usage
                .contains(TextureUsages::COPY_DST)
            && prev.texture_view_descriptor == image.texture_view_descriptor
        {
            prev.texture_view.clone()
        } else {
            image
                .texture_view_descriptor
                .as_ref()
                .map(|desc| texture.create_view(desc))
                .unwrap_or_else(|| texture.create_view(&TextureViewDescriptor::default()))
        };
        let sampler = match image.sampler {
            ImageSampler::Default => (***default_sampler).clone(),
            ImageSampler::Descriptor(descriptor) => {
                let wgpu_desc = descriptor.as_wgpu();
                sampler_cache.get_or_create(default_sampler, render_device, &wgpu_desc)
            }
        };

        Ok(GpuImage {
            texture,
            texture_view,
            sampler,
            texture_descriptor: image.texture_descriptor,
            texture_view_descriptor: image.texture_view_descriptor,
            had_data,
        })
    }
}

impl GpuImage {
    /// Returns the aspect ratio (width / height) of a 2D image.
    #[inline]
    pub fn aspect_ratio(&self) -> AspectRatio {
        AspectRatio::try_from_pixels(
            self.texture_descriptor.size.width,
            self.texture_descriptor.size.height,
        )
        .expect(
            "Failed to calculate aspect ratio: Image dimensions must be positive, non-zero values",
        )
    }

    /// Returns the size of a 2D image.
    #[inline]
    pub fn size_2d(&self) -> UVec2 {
        UVec2::new(
            self.texture_descriptor.size.width,
            self.texture_descriptor.size.height,
        )
    }

    /// Gets the view format of this image.
    /// If the view format is not explicitly provided, falls back to the base image format
    #[inline]
    pub fn view_format(&self) -> TextureFormat {
        self.texture_view_descriptor
            .as_ref()
            .and_then(|view_desc| view_desc.format)
            .unwrap_or(self.texture_descriptor.format)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_cache_key_ignores_label_and_tracks_all_fields() {
        let a = SamplerDescriptor {
            label: Some("tex_a"),
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::ClampToEdge,
            anisotropy_clamp: 16,
            ..Default::default()
        };
        let b = SamplerDescriptor {
            label: Some("tex_b"),
            ..a
        };
        let c = SamplerDescriptor {
            address_mode_v: AddressMode::Repeat,
            ..a
        };
        let d = SamplerDescriptor {
            anisotropy_clamp: 4,
            ..a
        };
        assert_eq!(SamplerCacheKey::from_wgpu(&a), SamplerCacheKey::from_wgpu(&b));
        assert_ne!(SamplerCacheKey::from_wgpu(&a), SamplerCacheKey::from_wgpu(&c));
        assert_ne!(SamplerCacheKey::from_wgpu(&a), SamplerCacheKey::from_wgpu(&d));
    }
}
