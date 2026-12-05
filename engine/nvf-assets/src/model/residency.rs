//! Detach GPU assets from idle CPU-backed static models while retaining prepared geometry.

use super::*;
use crate::release::ImageHints;
use bevy::asset::VisitAssetDependencies;

type TextureKey = (String, TextureUsage);

pub(super) struct CpuModel {
    model: PreparedModel,
    materials: Vec<CpuMaterial>,
}

struct CpuMaterial {
    material: NifMaterial,
    textures: Vec<Option<TextureKey>>,
}

pub(super) fn has_cpu(model: &PreparedModel) -> bool {
    model.shapes.iter().any(|shape| shape.cpu.is_some())
}

pub(super) fn can_demote(model: &PreparedModel) -> bool {
    model.rig.is_none()
        && model.shapes.iter().all(|shape| {
            shape
                .cpu
                .as_ref()
                .is_some_and(|mesh| mesh.asset_usage == RenderAssetUsages::RENDER_WORLD)
        })
}

impl CpuModel {
    pub(super) fn capture(
        model: &PreparedModel,
        materials: &Assets<NifMaterial>,
        keys: &HashMap<AssetId<Image>, &TextureKey>,
    ) -> Option<Self> {
        let materials = model
            .shapes
            .iter()
            .map(|shape| {
                let mut material = materials.get(&shape.material)?.clone();
                let mut textures = Vec::new();
                for slot in image_slots(&mut material) {
                    textures.push(match slot.take() {
                        Some(image) => Some((*keys.get(&image.id())?).clone()),
                        None => None,
                    });
                }
                // StandardMaterial enables additional image slots in some feature sets.
                // Keep the resident asset when any dependencies cannot be reconstructed.
                let mut unhandled = false;
                material.base.visit_dependencies(&mut |_| unhandled = true);
                (!unhandled).then_some(CpuMaterial { material, textures })
            })
            .collect::<Option<Vec<_>>>()?;
        let mut model = model.clone();
        for shape in &mut model.shapes {
            shape.mesh = Handle::default();
            shape.material = Handle::default();
        }
        Some(Self { model, materials })
    }

    pub(super) fn restore(&self, sink: &mut impl ModelSink) -> Option<PreparedModel> {
        let materials = self
            .materials
            .iter()
            .map(|recipe| {
                let mut material = recipe.material.clone();
                for (slot, key) in image_slots(&mut material).into_iter().zip(&recipe.textures) {
                    if let Some(key) = key {
                        *slot = Some(sink.reload_texture(key)?);
                    }
                }
                Some(material)
            })
            .collect::<Option<Vec<_>>>()?;
        let mut model = self.model.clone();
        for (shape, material) in model.shapes.iter_mut().zip(materials) {
            let mesh = shape
                .cpu
                .as_deref()
                .expect("only complete CPU meshes are demoted");
            shape.mesh = sink.mesh(mesh.clone());
            shape.material = sink.material(material);
        }
        Some(model)
    }
}

// Image dependencies set by NIF preparation. Shader parameters and CPU geometry
// stay in the template while each image is represented by its cache key.
fn image_slots(m: &mut NifMaterial) -> [&mut Option<Handle<Image>>; 11] {
    [
        &mut m.base.base_color_texture,
        &mut m.base.emissive_texture,
        &mut m.base.normal_map_texture,
        &mut m.base.metallic_roughness_texture,
        &mut m.base.occlusion_texture,
        &mut m.base.specular_texture,
        &mut m.base.depth_map,
        &mut m.extension.holes_texture,
        &mut m.extension.facegen_offset,
        &mut m.extension.env_cube,
        &mut m.extension.env_mask,
    ]
}

pub(super) fn note_images(
    model: &PreparedModel,
    hints: &mut ImageHints,
    materials: &Assets<NifMaterial>,
    since: f64,
    now: f64,
) {
    let rig = model
        .rig
        .iter()
        .flat_map(|r| &r.shapes)
        .map(|shape| &shape.material);
    for material in model.shapes.iter().map(|shape| &shape.material).chain(rig) {
        hints.note(materials, material, since, now);
    }
}

#[cfg(test)]
mod tests;
