//! Private adapter for nvforever's actor cache. Keep the original face image
//! alive until the head material has taken its handle.
use super::{ActorCtx, ActorWorld, Appearance, Handle, Image, SkinTint};
use bevy::render::render_resource::TextureFormat;
use fnv_actor::resolve::oblivion_biped::neck_seam_tint;

pub(super) fn prepare(
    a: &Appearance,
    world: &ActorWorld,
    ctx: &mut ActorCtx,
    fgts: Option<&[f64]>,
    skins: &mut Vec<SkinTint>,
) -> Option<Skin> {
    let head = a.parts.iter().find(|p| p.role == "head:head")?;
    let mut cache = world.facegen.lock().expect("facegen cache");
    let face = cache.face_offset(ctx, &head.model, fgts?)?;
    let image = ctx.models.images.get(&face)?;
    if image.texture_descriptor.format != TextureFormat::Rgba16Float {
        return None;
    }
    let w = image.texture_descriptor.size.width as usize;
    let h = image.texture_descriptor.size.height as usize;
    let pixels: Vec<[f32; 3]> = image
        .data
        .as_deref()?
        .as_chunks::<8>()
        .0
        .iter()
        .map(|pixel| {
            std::array::from_fn(|i| {
                half::f16::from_le_bytes([pixel[i * 2], pixel[i * 2 + 1]]).to_f32()
            })
        })
        .collect();
    let mean = neck_seam_tint(w, h, &pixels)?;
    let bytes = mean
        .into_iter()
        .chain([0.0])
        .flat_map(|v| half::f16::from_f32(v).to_le_bytes())
        .collect();
    let offset = ctx
        .models
        .images
        .add(nvf_assets::texture::checked_image(1, 1, 1, TextureFormat::Rgba16Float, bytes).ok()?);
    let textures = a
        .parts
        .iter()
        .filter(|p| p.role.starts_with("body:"))
        .filter_map(|p| p.texture.as_deref());
    for path in textures
        .chain(a.body_texture.as_deref())
        .chain(a.leg_texture.as_deref())
        .chain(a.hand_texture.as_deref())
        .chain(a.foot_texture.as_deref())
    {
        let texture = fnv_vfs::texture_path(path);
        if !skins.iter().any(|s| s.texture == texture) {
            skins.push(SkinTint {
                hand: Some(path) == a.hand_texture.as_deref(),
                texture,
                egt: String::new(),
                offset: Some(Some(offset.clone())),
            });
        }
    }
    Some(Skin {
        _face: face,
        applied: false,
    })
}

pub(super) struct Skin {
    _face: Handle<Image>,
    applied: bool,
}

impl Skin {
    pub(super) fn record(
        &mut self,
        cache: &mut super::FaceGenCache,
        stats: &mut super::ActorStats,
    ) {
        if !self.applied {
            self.applied = true;
            cache.skins_tinted += 1;
            stats.skins_tinted += 1;
        }
    }
}
