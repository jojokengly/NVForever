//! Render weapon props at the arms' depth. Restore the exact prior components
//! on unbind, without mutating material assets shared by other mesh instances.
use crate::codemod_gltf_pbr::CodemodPbrMaterial;
use bevy::{camera::visibility::RenderLayers, light::NotShadowCaster, prelude::*};
use nvf_assets::NifMaterial;

#[derive(Component)]
pub(crate) struct Original {
    nif: Option<MeshMaterial3d<NifMaterial>>,
    layers: Option<RenderLayers>,
    no_shadow: bool,
    standard: Option<MeshMaterial3d<StandardMaterial>>,
    pbr: Option<MeshMaterial3d<CodemodPbrMaterial>>,
}

pub(super) fn present(world: &mut World, entity: Entity, visible: bool) {
    let layers = if visible {
        RenderLayers::layer(crate::sky::ARMS_LAYER)
    } else {
        RenderLayers::none()
    };
    let Ok(mut e) = world.get_entity_mut(entity) else {
        return;
    };
    if e.contains::<Original>() {
        e.insert(layers);
        return;
    }
    let original = Original {
        nif: e.get::<MeshMaterial3d<NifMaterial>>().cloned(),
        layers: e.get::<RenderLayers>().cloned(),
        no_shadow: e.contains::<NotShadowCaster>(),
        standard: e.get::<MeshMaterial3d<StandardMaterial>>().cloned(),
        pbr: e.get::<MeshMaterial3d<CodemodPbrMaterial>>().cloned(),
    };
    let base = if let Some(src) = &original.standard {
        world
            .get_resource::<Assets<StandardMaterial>>()
            .and_then(|a| a.get(&src.0))
            .cloned()
    } else if let Some(src) = &original.pbr {
        world
            .get_resource::<Assets<CodemodPbrMaterial>>()
            .and_then(|a| a.get(&src.0))
            .map(|p| p.base.clone())
    } else {
        None
    };
    let mut mat = if let Some(src) = &original.nif {
        let Some(mat) = world
            .get_resource::<Assets<NifMaterial>>()
            .and_then(|a| a.get(&src.0))
        else {
            return;
        };
        mat.clone()
    } else if let Some(base) = base {
        nvf_assets::nif_material(base)
    } else {
        return;
    };
    mat.base.fog_enabled = false;
    mat.extension.first_person = true;
    let handle = world.resource_mut::<Assets<NifMaterial>>().add(mat);
    world
        .entity_mut(entity)
        .remove::<(
            MeshMaterial3d<StandardMaterial>,
            MeshMaterial3d<CodemodPbrMaterial>,
        )>()
        .insert((original, layers, NotShadowCaster, MeshMaterial3d(handle)));
}

pub(super) fn restore(world: &mut World, entity: Entity) {
    let Ok(mut e) = world.get_entity_mut(entity) else {
        return;
    };
    let Some(orig) = e.take::<Original>() else {
        return;
    };
    e.remove::<MeshMaterial3d<NifMaterial>>();
    if let Some(m) = orig.nif {
        e.insert(m);
    }
    if let Some(m) = orig.standard {
        e.insert(m);
    }
    if let Some(m) = orig.pbr {
        e.insert(m);
    }
    if let Some(l) = orig.layers {
        e.insert(l);
    } else {
        e.remove::<RenderLayers>();
    }
    if !orig.no_shadow {
        e.remove::<NotShadowCaster>();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modular_prop_preserves_shared_material_and_restores_layers() {
        let mut w = World::new();
        w.init_resource::<Assets<StandardMaterial>>();
        w.init_resource::<Assets<NifMaterial>>();
        let h = w
            .resource_mut::<Assets<StandardMaterial>>()
            .add(StandardMaterial::default());
        let id = w
            .spawn((MeshMaterial3d(h.clone()), RenderLayers::layer(2)))
            .id();
        present(&mut w, id, true);
        assert!(w.get::<MeshMaterial3d<NifMaterial>>(id).is_some());
        assert!(
            w.resource::<Assets<StandardMaterial>>()
                .get(&h)
                .unwrap()
                .fog_enabled
        );
        present(&mut w, id, false);
        assert_eq!(w.get::<RenderLayers>(id), Some(&RenderLayers::none()));
        restore(&mut w, id);
        assert_eq!(w.get::<RenderLayers>(id), Some(&RenderLayers::layer(2)));
        assert_eq!(w.get::<MeshMaterial3d<StandardMaterial>>(id).unwrap().0, h);
        assert!(w.get::<NotShadowCaster>(id).is_none());
    }
}
