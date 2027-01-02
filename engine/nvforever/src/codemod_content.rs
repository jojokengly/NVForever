//! Engine rendering and AI bridge for Code Mods 0.2 Phase 2C (`content` `.glb`
//! world objects & layered `.glb` model swaps, plus `ai-patrols` directive sync).

use bevy::camera::visibility::RenderLayers;
use bevy::image::CompressedImageFormatSupport;
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
use bevy::prelude::*;
use nvf_assets::model::{ModelCache, ModelCtx, PreparedModel};
use nvf_assets::{GameData, NifMaterial, TextureCache};
use nvf_codemods::codemod_p2a::Phase2aBridge;
use nvf_codemods::codemod_p2c::{FormModelSwap, ModelVisualEntry, Phase2cBridge};
use nvf_play::sim::SimState;
use nvf_play::{space, RefVisual};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// Optional NIF model-loading resources bundled alongside the `Assets<Mesh>` /
/// `Assets<Image>` / `Assets<SkinnedMeshInverseBindposes>` stores that both
/// `ModelCtx` and the glTF loader share, avoiding Bevy B0001 aliasing conflicts
/// and allowing systems to run in minimal test `App`s without `GameData`.
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct CodemodNifCtx<'w> {
    pub cache: Option<ResMut<'w, ModelCache>>,
    pub meshes: ResMut<'w, Assets<Mesh>>,
    pub materials: Option<ResMut<'w, Assets<NifMaterial>>>,
    pub images: ResMut<'w, Assets<Image>>,
    pub textures: Option<ResMut<'w, TextureCache>>,
    pub data: Option<Res<'w, GameData>>,
    pub formats: Option<Res<'w, CompressedImageFormatSupport>>,
    pub bindposes: Option<ResMut<'w, Assets<SkinnedMeshInverseBindposes>>>,
}

impl<'w> CodemodNifCtx<'w> {
    pub(crate) fn into_assets(self) -> CodemodAssetsCtx<'w> {
        match (
            self.cache,
            self.materials,
            self.textures,
            self.data,
            self.bindposes,
        ) {
            (Some(cache), Some(materials), Some(textures), Some(data), Some(bindposes)) => {
                CodemodAssetsCtx::WithNif(ModelCtx {
                    cache,
                    meshes: self.meshes,
                    materials,
                    images: self.images,
                    textures,
                    data,
                    formats: self.formats,
                    bindposes,
                })
            }
            (_, _, _, _, bindposes) => CodemodAssetsCtx::WithoutNif {
                meshes: self.meshes,
                images: self.images,
                bindposes,
                formats: self.formats,
            },
        }
    }
}

/// Unified runtime asset context holding either a live [`ModelCtx`] or the raw
/// Bevy mesh/image/bindpose stores when `GameData` is not mounted.
pub(crate) enum CodemodAssetsCtx<'w> {
    WithNif(ModelCtx<'w>),
    WithoutNif {
        meshes: ResMut<'w, Assets<Mesh>>,
        images: ResMut<'w, Assets<Image>>,
        bindposes: Option<ResMut<'w, Assets<SkinnedMeshInverseBindposes>>>,
        formats: Option<Res<'w, CompressedImageFormatSupport>>,
    },
}

impl<'w> CodemodAssetsCtx<'w> {
    pub(crate) fn load_nif(&mut self, raw_path: &str) -> Result<Arc<PreparedModel>, String> {
        let Some(vfs_path) = nif_vfs_path(raw_path) else {
            return Err(format!("not a valid game-data .nif path: `{raw_path}`"));
        };
        let Self::WithNif(ctx) = self else {
            return Err(format!(
                "game data unavailable to load .nif `{vfs_path}`"
            ));
        };
        ctx.model(&vfs_path)
            .ok_or_else(|| format!("game-data .nif `{vfs_path}` not found or failed to decode"))
    }

    pub(crate) fn meshes_mut(&mut self) -> &mut Assets<Mesh> {
        match self {
            Self::WithNif(ctx) => &mut ctx.meshes,
            Self::WithoutNif { meshes, .. } => meshes,
        }
    }

    pub(crate) fn images_mut(&mut self) -> &mut Assets<Image> {
        match self {
            Self::WithNif(ctx) => &mut ctx.images,
            Self::WithoutNif { images, .. } => images,
        }
    }

    pub(crate) fn formats(&self) -> Option<&CompressedImageFormatSupport> {
        match self {
            Self::WithNif(ctx) => ctx.formats.as_deref(),
            Self::WithoutNif { formats, .. } => formats.as_deref(),
        }
    }

    pub(crate) fn split_for_gltf(
        &mut self,
    ) -> (
        &mut Assets<Mesh>,
        &mut Assets<Image>,
        Option<&mut Assets<SkinnedMeshInverseBindposes>>,
    ) {
        match self {
            Self::WithNif(ctx) => (
                &mut *ctx.meshes,
                &mut *ctx.images,
                Some(&mut *ctx.bindposes),
            ),
            Self::WithoutNif {
                meshes,
                images,
                bindposes,
                ..
            } => (&mut **meshes, &mut **images, bindposes.as_deref_mut()),
        }
    }
}

/// Matches `phase2a::validate_path_segments` (plus disallowing `:` drive letters
/// and empty paths) across both `/` and `\` separators so filenames containing
/// `..` inside a segment (e.g. `part..v2.nif`) remain valid while traversal
/// segments (`.` / `..`) are rejected.
fn has_valid_nif_segments(rest: &str) -> bool {
    !rest.is_empty()
        && !rest.contains(':')
        && rest.split(['/', '\\']).all(|segment| {
            !segment.is_empty()
                && !matches!(segment, "." | "..")
                && !segment.ends_with([' ', '.'])
                && !segment
                    .chars()
                    .any(|c| c.is_control() || "<>\"|?*".contains(c))
        })
}

/// Strip an optional `game:/` prefix via [`phase2a::game_asset_path`] (or accept
/// legacy bare `meshes\...nif` / `meshes/...nif` paths) and return the normalized
/// VFS path when `path` refers to a `.nif` model with valid path segments.
pub(crate) fn nif_vfs_path(path: &str) -> Option<String> {
    let trimmed = path.trim();
    if let Some(rest) = nvf_codemods::codemod_p2a::fnv_codemod::phase2a::game_asset_path(trimmed) {
        if rest.to_ascii_lowercase().ends_with(".nif") && has_valid_nif_segments(rest) {
            return Some(fnv_vfs::normalize(rest));
        }
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if (lower.starts_with("meshes\\") || lower.starts_with("meshes/"))
        && lower.ends_with(".nif")
        && has_valid_nif_segments(trimmed)
    {
        return Some(fnv_vfs::normalize(trimmed));
    }
    None
}

/// Whether `path` requests a `.nif` model (case-insensitively after trimming),
/// independent of whether [`nif_vfs_path`] accepts its segments, so malformed or
/// disallowed `.nif` paths fail closed instead of falling through to placeholder
/// geometry or debris bodies.
pub(crate) fn is_nif_asset_path(path: &str) -> bool {
    path.trim().to_ascii_lowercase().ends_with(".nif")
}

/// Whether `path` requests a game-data `.nif` model (`game:/...nif`, `meshes/...nif`,
/// `meshes\...nif`, or `data/meshes/...nif` / `data\meshes\...nif`), excluding legacy
/// package paths under `assets/...nif` so validated API `< 0.4.1` mods still reach the
/// existing compatibility fallback box in content and vehicle rendering while missing or
/// malformed game `.nif` paths fail strictly.
pub(crate) fn is_game_nif_asset_path(path: &str) -> bool {
    let trimmed = path.trim();
    if !is_nif_asset_path(trimmed) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("game:/")
        || lower.starts_with("meshes/")
        || lower.starts_with("meshes\\")
        || lower.starts_with("data/meshes/")
        || lower.starts_with("data\\meshes\\")
}

/// Spawn an already-prepared [`PreparedModel`] under a Bevy Y-up `root_transform`,
/// inserting a `game_to_bevy()` (`Rx(-90°)`) frame child so Z-up NIF geometry
/// stands upright, preserving the `NiNode` hierarchy and `hidden_at_rest` shapes
/// (`Visibility::Hidden`), optionally applying `render_layer` to every spawned
/// entity, and returning `(root, parts_with_vis)`.
pub(crate) fn spawn_prepared_nif_with_vis(
    commands: &mut Commands,
    root_transform: Transform,
    visibility: Visibility,
    render_layer: Option<&RenderLayers>,
    model: &PreparedModel,
) -> (Entity, BTreeMap<String, (Entity, Transform, Visibility)>) {
    let mut root_cmd = commands.spawn((root_transform, visibility));
    if let Some(layer) = render_layer {
        root_cmd.insert(layer.clone());
    }
    let root = root_cmd.id();

    let mut frame_cmd = commands.spawn((
        crate::world::game_to_bevy(),
        Visibility::Inherited,
        ChildOf(root),
    ));
    if let Some(layer) = render_layer {
        frame_cmd.insert(layer.clone());
    }
    let nif_frame = frame_cmd.id();

    let mut needed = vec![false; model.nodes.len()];
    for s in &model.shapes {
        let mut cur = s.node;
        while let Some(idx) = cur {
            if needed[idx] {
                break;
            }
            needed[idx] = true;
            cur = model.nodes[idx].parent;
        }
    }

    let mut node_entities: Vec<Option<Entity>> = vec![None; model.nodes.len()];
    let mut parts: BTreeMap<String, (Entity, Transform, Visibility)> = BTreeMap::new();
    let mut remaining = needed.iter().filter(|&&b| b).count();
    while remaining > 0 {
        let mut progressed = false;
        for idx in 0..model.nodes.len() {
            if !needed[idx] || node_entities[idx].is_some() {
                continue;
            }
            let n = &model.nodes[idx];
            let parent_e = match n.parent {
                None => nif_frame,
                Some(p) => match node_entities[p] {
                    Some(pe) => pe,
                    None => continue,
                },
            };
            let local_tf = Transform::from_matrix(Mat4::from(n.local));
            let node_vis = Visibility::Inherited;
            let mut node_cmd = commands.spawn((local_tf, node_vis, ChildOf(parent_e)));
            if let Some(layer) = render_layer {
                node_cmd.insert(layer.clone());
            }
            if let Some(name) = &n.name {
                node_cmd.insert(Name::new(name.clone()));
            }
            if let Some(mode) = n.billboard {
                let (_, bind, _) = n.local.to_scale_rotation_translation();
                node_cmd.insert(nvf_assets::model::Billboard { mode, bind });
            }
            let node_e = node_cmd.id();
            if let Some(name) = &n.name {
                parts.entry(name.clone()).or_insert((node_e, local_tf, node_vis));
            }
            node_entities[idx] = Some(node_e);
            remaining -= 1;
            progressed = true;
        }
        if !progressed {
            break;
        }
    }

    for (_, s) in model.shapes_at_rest() {
        let (parent_e, local_aff) = match s.node.and_then(|idx| node_entities[idx]) {
            Some(pe) => (pe, s.own),
            None => (nif_frame, s.transform),
        };
        let local_tf = Transform::from_matrix(Mat4::from(local_aff));
        let mut shape_cmd = commands.spawn((
            Mesh3d(s.mesh.clone()),
            MeshMaterial3d(s.material.clone()),
            local_tf,
            Visibility::Inherited,
            ChildOf(parent_e),
        ));
        if let Some(layer) = render_layer {
            shape_cmd.insert(layer.clone());
        }
        if let Some(name) = &s.name {
            shape_cmd.insert(Name::new(name.clone()));
        }
        let shape_e = shape_cmd.id();
        if let Some(name) = &s.name {
            parts
                .entry(name.clone())
                .or_insert((shape_e, local_tf, Visibility::Inherited));
        }
    }

    for s in model.shapes.iter().filter(|s| s.hidden_at_rest) {
        let (parent_e, local_aff) = match s.node.and_then(|idx| node_entities[idx]) {
            Some(pe) => (pe, s.own),
            None => (nif_frame, s.transform),
        };
        let vis = Visibility::Hidden;
        let local_tf = Transform::from_matrix(Mat4::from(local_aff));
        let mut shape_cmd = commands.spawn((
            Mesh3d(s.mesh.clone()),
            MeshMaterial3d(s.material.clone()),
            local_tf,
            vis,
            ChildOf(parent_e),
        ));
        if let Some(layer) = render_layer {
            shape_cmd.insert(layer.clone());
        }
        if let Some(name) = &s.name {
            shape_cmd.insert(Name::new(name.clone()));
        }
        let shape_e = shape_cmd.id();
        if let Some(name) = &s.name {
            parts.entry(name.clone()).or_insert((shape_e, local_tf, vis));
        }
    }

    (root, parts)
}

/// Spawn an already-prepared [`PreparedModel`], returning `(root, named_parts)`.
pub(crate) fn spawn_prepared_nif(
    commands: &mut Commands,
    root_transform: Transform,
    visibility: Visibility,
    render_layer: Option<&RenderLayers>,
    model: &PreparedModel,
) -> (Entity, BTreeMap<String, (Entity, Transform)>) {
    let (root, parts) = spawn_prepared_nif_with_vis(
        commands,
        root_transform,
        visibility,
        render_layer,
        model,
    );
    (
        root,
        parts.into_iter().map(|(k, (e, tf, _))| (k, (e, tf))).collect(),
    )
}

pub(crate) type NifPartsWithVisMap = BTreeMap<String, (Entity, Transform, Visibility)>;
pub(crate) type NifPartsMap = BTreeMap<String, (Entity, Transform)>;

/// Load a game-data `.nif` through [`CodemodAssetsCtx`] and spawn it, preserving
/// each named part's original [`Visibility`]. Returns `Err(String)` without
/// spawning any placeholder entity when missing or invalid.
pub(crate) fn spawn_game_nif_with_vis(
    commands: &mut Commands,
    assets: &mut CodemodAssetsCtx<'_>,
    path: &str,
    root_transform: Transform,
    visibility: Visibility,
    render_layer: Option<&RenderLayers>,
) -> Result<(Entity, NifPartsWithVisMap), String> {
    let model = assets.load_nif(path)?;
    Ok(spawn_prepared_nif_with_vis(
        commands,
        root_transform,
        visibility,
        render_layer,
        &model,
    ))
}

/// Load a game-data `.nif` (`game:/...nif` or legacy `meshes\...nif`) through
/// [`CodemodAssetsCtx`] and spawn it under a Bevy Y-up root entity, returning
/// `(root, named_parts)`. Returns `Err(String)` without spawning any placeholder
/// geometry when the model cannot be found or decoded.
pub(crate) fn spawn_game_nif(
    commands: &mut Commands,
    assets: &mut CodemodAssetsCtx<'_>,
    path: &str,
    root_transform: Transform,
    visibility: Visibility,
    render_layer: Option<&RenderLayers>,
) -> Result<(Entity, NifPartsMap), String> {
    let (root, parts) = spawn_game_nif_with_vis(
        commands,
        assets,
        path,
        root_transform,
        visibility,
        render_layer,
    )?;
    Ok((
        root,
        parts.into_iter().map(|(k, (e, tf, _))| (k, (e, tf))).collect(),
    ))
}

/// Convert a Phase 2C `AiOrderSpec` into `fnv_ai::CodemodDirective`.
pub fn to_ai_directive(
    token: u64,
    order: &nvf_codemods::codemod_p2a::fnv_codemod::phase2c::AiOrderSpec,
) -> fnv_ai::CodemodDirective {
    use fnv_ai::{CodemodDirective, CodemodDirectiveKind, CodemodMoveSpeed};
    use nvf_codemods::codemod_p2a::fnv_codemod::phase2c::{AiOrderSpec, MoveSpeed};
    let map_speed = |s: MoveSpeed| match s {
        MoveSpeed::Walk => CodemodMoveSpeed::Walk,
        MoveSpeed::Jog => CodemodMoveSpeed::Jog,
        MoveSpeed::Run => CodemodMoveSpeed::Run,
    };
    let kind = match order {
        AiOrderSpec::Follow { target, distance } => CodemodDirectiveKind::Follow {
            target: fnv_sim::FormId(*target),
            distance: *distance,
        },
        AiOrderSpec::Patrol {
            waypoints,
            loop_route,
            speed,
            wait_secs,
        } => CodemodDirectiveKind::Patrol {
            waypoints: waypoints.clone(),
            loop_route: *loop_route,
            speed: map_speed(*speed),
            wait_secs: *wait_secs,
            current_wp: 0,
            wait_remaining: 0.0,
        },
        AiOrderSpec::Guard { pos, radius } => CodemodDirectiveKind::Guard {
            pos: *pos,
            radius: *radius,
        },
        AiOrderSpec::MoveTo { pos, speed } => CodemodDirectiveKind::MoveTo {
            pos: *pos,
            speed: map_speed(*speed),
        },
        AiOrderSpec::Sandbox { pos, radius } => CodemodDirectiveKind::Sandbox {
            pos: *pos,
            radius: *radius,
        },
        AiOrderSpec::Attack { target } => CodemodDirectiveKind::Attack {
            target: fnv_sim::FormId(*target),
        },
    };
    CodemodDirective {
        handle_token: token,
        kind,
    }
}

/// Marker component for a spawned Phase 2C `.glb`/procedural visual root.
#[derive(Component)]
#[require(crate::place_layers::InCurrentPlace)]
pub struct CodemodContentVisual;

/// [design] Link a replacement back to its reference without adding a
/// second RefVisual to the gameplay registries.
#[derive(Component)]
pub(crate) struct SwappedModel(pub u32);

#[derive(Resource, Default)]
pub struct CodemodContentState {
    last_epoch: u64,
    /// Spawned runtime world-object visuals keyed by world `ref_id`.
    runtime_entities: BTreeMap<u32, (ModelVisualEntry, Entity)>,
    /// Active layered model swaps keyed by `ref_id`: `(swap, spawned_glb_entity, hidden_originals)`.
    swapped_refs: BTreeMap<u32, (FormModelSwap, Entity, Vec<Entity>)>,
    /// Failed `.nif` runtime world-object loads keyed by `ref_id` -> `model_asset`,
    /// avoiding repeated retry/warning logs until the ref is retired or its path changes.
    failed_runtime_nifs: BTreeMap<u32, String>,
    /// Failed `.nif` model swaps keyed by `ref_id` -> `FormModelSwap`,
    /// avoiding repeated retry/warning logs until the swap changes or is unregistered.
    failed_swaps: BTreeMap<u32, FormModelSwap>,
}

impl CodemodContentState {
    fn should_skip_failed_runtime_nif(&self, ref_id: u32, model_asset: &str) -> bool {
        self.failed_runtime_nifs
            .get(&ref_id)
            .is_some_and(|failed| failed == model_asset)
    }

    fn record_failed_runtime_nif(&mut self, ref_id: u32, model_asset: String) {
        self.failed_runtime_nifs.insert(ref_id, model_asset);
    }

    fn should_skip_failed_swap(&self, ref_id: u32, swap: &FormModelSwap) -> bool {
        self.failed_swaps.get(&ref_id) == Some(swap)
    }

    fn record_failed_swap(&mut self, ref_id: u32, swap: FormModelSwap) {
        self.failed_swaps.insert(ref_id, swap);
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_model_entity(
    commands: &mut Commands,
    assets: &mut CodemodAssetsCtx<'_>,
    materials: &mut Assets<StandardMaterial>,
    pbr_materials: Option<&mut Assets<crate::codemod_gltf_pbr::CodemodPbrMaterial>>,
    asset_cache: Option<&mut crate::codemod_gltf_pbr::CodemodAssetCache>,
    bridge2a: Option<&Phase2aBridge>,
    mod_id: &str,
    model_asset: &str,
    transform: Transform,
    attach_ref_visual: Option<u32>,
) -> Option<Entity> {
    let lower = model_asset.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("procedural:") {
        let meshes = assets.meshes_mut();
        let mesh = match rest {
            "sphere" => meshes.add(Sphere::new(32.0)),
            "cylinder" => meshes.add(Cylinder::new(24.0, 64.0)),
            "plane" => meshes.add(Plane3d::default().mesh().size(64.0, 64.0)),
            _ => meshes.add(Cuboid::new(48.0, 48.0, 48.0)),
        };
        let mat = materials.add(StandardMaterial {
            base_color: Color::srgb(0.85, 0.65, 0.25),
            perceptual_roughness: 0.45,
            metallic: 0.2,
            ..default()
        });
        let mut e = commands.spawn((
            Mesh3d(mesh),
            MeshMaterial3d(mat),
            transform,
            Visibility::Inherited,
            CodemodContentVisual,
        ));
        if let Some(rid) = attach_ref_visual {
            e.insert(RefVisual(rid));
        }
        return Some(e.id());
    }
    if is_game_nif_asset_path(model_asset) {
        return match spawn_game_nif(
            commands,
            assets,
            model_asset,
            transform,
            Visibility::Inherited,
            None,
        ) {
            Ok((root, _)) => {
                commands.entity(root).insert(CodemodContentVisual);
                if let Some(rid) = attach_ref_visual {
                    commands.entity(root).insert(RefVisual(rid));
                }
                Some(root)
            }
            Err(err) => {
                warn!("codemod[{mod_id}]: content NIF `{model_asset}` load failed: {err}");
                None
            }
        };
    }
    if let Some(id) = attach_ref_visual
        .filter(|_| lower.starts_with("assets/") && lower.ends_with(".nif") && bridge2a.is_some())
    {
        return Some(
            commands
                .spawn((
                    transform,
                    Visibility::Inherited,
                    CodemodContentVisual,
                    RefVisual(id),
                    PendingNif {
                        owner: mod_id.to_owned(),
                        path: model_asset.to_owned(),
                    },
                ))
                .id(),
        );
    }
    if (lower.ends_with(".glb") || lower.ends_with(".gltf")) && bridge2a.is_some() {
        if let Some(b2a) = bridge2a {
            let (meshes, images, inverse_bindposes) = assets.split_for_gltf();
            match crate::codemod_gltf::load_and_spawn_gltf(
                commands,
                b2a,
                mod_id,
                model_asset,
                None,
                transform,
                Visibility::Inherited,
                asset_cache,
                meshes,
                materials,
                pbr_materials,
                images,
                inverse_bindposes,
            ) {
                Ok((root, _)) => {
                    commands.entity(root).insert(CodemodContentVisual);
                    if let Some(rid) = attach_ref_visual {
                        commands.entity(root).insert(RefVisual(rid));
                    }
                    return Some(root);
                }
                Err(err) => {
                    warn!("codemod[{mod_id}]: content glTF `{model_asset}` load failed: {err}");
                }
            }
        }
    }
    // Fallback upright beacon box if a non-NIF asset could not be decoded.
    let mesh = assets.meshes_mut().add(Cuboid::new(36.0, 64.0, 36.0));
    let mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.25, 0.78, 0.72),
        perceptual_roughness: 0.5,
        ..default()
    });
    let mut e = commands.spawn((
        Mesh3d(mesh),
        MeshMaterial3d(mat),
        transform,
        Visibility::Inherited,
        CodemodContentVisual,
    ));
    if let Some(rid) = attach_ref_visual {
        e.insert(RefVisual(rid));
    }
    Some(e.id())
}

/// [design] ModelCtx owns mesh/material access. Defer NIF preparation until
/// after the glTF system has released those stores.
#[derive(Component)]
pub(crate) struct PendingNif {
    owner: String,
    path: String,
}

pub(crate) fn attach_nifs(
    mut commands: Commands,
    pending: Query<(Entity, &PendingNif)>,
    mut models: nvf_assets::model::ModelCtx,
    bridge: Option<Res<Phase2aBridge>>,
) {
    use nvf_codemods::codemod_p2a::MAX_MOD_ASSET_BYTES;
    for (root, nif) in &pending {
        commands.entity(root).remove::<PendingNif>();
        let path = &nif.path;
        let result = if path.starts_with("assets/") {
            bridge.as_deref().ok_or_else(|| "package unavailable".to_owned())
                .and_then(|b| b.read_mod_asset(&nif.owner, path, &[".nif"], MAX_MOD_ASSET_BYTES))
                .and_then(|bytes| models.model_from_bytes(path, &bytes))
                .map(std::sync::Arc::new)
        } else {
            models.model(path).ok_or_else(|| "mesh unavailable".to_owned())
        };
        match result {
            Ok(model) => {
                // NIF geometry is Z up. The shared content root is Y up.
                let basis = Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2);
                for shape in &model.shapes {
                    commands.spawn((
                        Mesh3d(shape.mesh.clone()),
                        MeshMaterial3d(shape.material.clone()),
                        Transform::from_matrix(basis * Mat4::from(shape.transform)),
                        ChildOf(root),
                    ));
                }
            }
            Err(err) => warn!("codemod[{}]: could not load NIF {path}: {err}", nif.owner),
        }
    }
}

/// [design] A runtime model belongs to the cell of its live reference. Two
/// interiors can legitimately use identical local coordinates.
pub(crate) fn show_current_cell(
    location: Option<Res<nvf_play::Location>>,
    sim: Option<Res<SimState>>,
    destruct: Option<Res<crate::codemod_destruct::CodemodDestructAssets>>,
    mut roots: Query<(Entity, &RefVisual, &mut Visibility), With<CodemodContentVisual>>,
) {
    let (Some(location), Some(sim)) = (location, sim) else {return};
    for (entity, reference, mut visibility) in &mut roots {
        if destruct.as_deref().is_some_and(|d| d.is_hidden_original(entity)) {
            continue;
        }
        let Some(r) = sim.world.peek(fnv_sim::FormId(reference.0)) else { continue };
        let Some(cell) = r.cell else {continue};
        let here = match location.interior {
            Some(id) => id == cell.0,
            None => sim.refs.world_of(cell).is_some_and(|world| world.0 == location.world),
        };
        let next = if here && r.enabled() && !r.deleted() {Visibility::Inherited} else {Visibility::Hidden};
        if *visibility != next { *visibility = next; }
    }
}

/// `ai-pursuit.set-approach` (#8668): the mods' rings onto their actors, the ids a mod
/// holds for spawned references made world references first. After
/// [`drive_codemod_content`], so a ring asked for with an order lands with it.
pub fn apply_codemod_approaches(
    bridge1: Option<Res<nvf_codemods::codemod_p2b1::Phase2b1Bridge>>,
    bridge2c: Option<Res<Phase2cBridge>>,
    residents: Option<ResMut<crate::residents::Residents>>,
) {
    let (Some(bridge1), Some(mut residents)) = (bridge1, residents) else { return };
    let rings = bridge1.drain_ai_approaches();
    if rings.is_empty() {
        return;
    }
    let rings = rings
        .into_iter()
        .map(|(actor, ring)| (bridge2c.as_deref().map_or(actor, |b| b.resolve_world_ref(actor)), ring))
        .collect();
    residents.apply_codemod_approaches(rings);
}

/// Sync Phase 2C AI directives, runtime `.glb` world objects, and layered `.glb` model swaps.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn drive_codemod_content(
    mut commands: Commands,
    bridge2c: Option<Res<Phase2cBridge>>,
    bridge2a: Option<Res<Phase2aBridge>>,
    sim: Option<Res<SimState>>,
    mut residents: Option<ResMut<crate::residents::Residents>>,
    mut state: ResMut<CodemodContentState>,
    mut roots: Query<&mut Transform, With<CodemodContentVisual>>,
    nif_ctx: CodemodNifCtx,
    mut materials: ResMut<Assets<StandardMaterial>>,
    (mut pbr_materials, mut asset_cache): (
        Option<ResMut<Assets<crate::codemod_gltf_pbr::CodemodPbrMaterial>>>,
        Option<ResMut<crate::codemod_gltf_pbr::CodemodAssetCache>>,
    ),
    mut ref_visuals: Query<
        (Entity, &RefVisual, &GlobalTransform, &mut Visibility),
        Without<CodemodContentVisual>,
    >,
) {
    let Some(bridge2c) = bridge2c else {
        return;
    };
    let mut assets = nif_ctx.into_assets();

    // 1. Drain pending `ai-patrols` directives into `Residents::ai`.
    let (ai_sets, ai_clears) = bridge2c.drain_ai_updates();
    if !ai_sets.is_empty() || !ai_clears.is_empty() {
        if let Some(ref mut res) = residents {
            res.apply_codemod_ai(ai_sets, ai_clears);
        }
    }

    let epoch = bridge2c.visual_epoch();
    let swaps = bridge2c.model_swaps_snapshot();
    let epoch_changed = epoch != state.last_epoch;

    // 2. Sync runtime world objects (`define-world-object` + `spawn-world-ref`).
    if epoch_changed {
        let wanted = bridge2c.runtime_visuals_snapshot();
        state.failed_runtime_nifs.retain(|id, asset| {
            wanted.get(id).is_some_and(|entry| entry.model_asset == *asset)
        });
        // Despawn retired runtime visuals.
        let retired: Vec<u32> = state
            .runtime_entities
            .keys()
            .copied()
            .filter(|id| {
                let old = &state.runtime_entities[id].0;
                wanted.get(id).is_none_or(|v| v.mod_id != old.mod_id || v.model_asset != old.model_asset)
            })
            .collect();
        for ref_id in retired {
            if let Some((_, entity)) = state.runtime_entities.remove(&ref_id) {
                commands.entity(entity).try_despawn();
            }
        }
        // Spawn new runtime visuals upright (`space::view_rotation`).
        for (ref_id, entry) in wanted {
            if state.should_skip_failed_runtime_nif(ref_id, &entry.model_asset) {
                continue;
            }
            let pos = space::to_bevy(entry.position);
            let game_rot = Quat::from_euler(
                EulerRot::ZYX,
                -entry.rotation[2],
                -entry.rotation[1],
                -entry.rotation[0],
            );
            let rot = space::view_rotation(game_rot);
            let transform = Transform {
                translation: pos,
                rotation: rot,
                scale: Vec3::splat(entry.scale),
            };
            // A transform-only change must not reload a model on every drag frame.
            if let Some((old, root)) = state.runtime_entities.get_mut(&ref_id) {
                if *old != entry {
                    if let Ok(mut current) = roots.get_mut(*root) {
                        *current = transform;
                    }
                    *old = entry;
                }
                continue;
            }
            if let Some(entity) = spawn_model_entity(
                &mut commands,
                &mut assets,
                &mut materials,
                pbr_materials.as_deref_mut(),
                asset_cache.as_deref_mut(),
                bridge2a.as_deref(),
                &entry.mod_id,
                &entry.model_asset,
                transform,
                Some(ref_id),
            ) {
                state.failed_runtime_nifs.remove(&ref_id);
                state.runtime_entities.insert(ref_id, (entry, entity));
            } else if is_game_nif_asset_path(&entry.model_asset) {
                state.record_failed_runtime_nif(ref_id, entry.model_asset);
            }
        }
        state.last_epoch = epoch;
    }

    // 3. Sync layered `.glb`/`.gltf` model swaps on vanilla/mod `RefVisual` entities.
    let Some(sim) = sim else {
        return;
    };
    if swaps.is_empty() && state.swapped_refs.is_empty() && state.failed_swaps.is_empty() {
        return;
    }

    // Forget failed swaps that were changed or unregistered.
    state.failed_swaps.retain(|&ref_id, failed_swap| {
        sim.base_of(ref_id)
            .and_then(|b| swaps.get(&b.0))
            .is_some_and(|current| current == &*failed_swap)
    });

    // Restore any refs whose base form no longer has an active model swap, whose swap changed,
    // or whose original `RefVisual` entities have all been despawned (e.g. cell unload).
    let mut to_restore = Vec::new();
    for (&ref_id, (active_swap, root, originals)) in &state.swapped_refs {
        let all_unloaded = originals.iter().all(|e| ref_visuals.get(*e).is_err());
        let current_swap = sim
            .base_of(ref_id)
            .and_then(|b| swaps.get(&b.0));
        if all_unloaded || current_swap != Some(active_swap) {
            to_restore.push(ref_id);
        } else if let Some(gt) = originals.iter().find_map(|e| ref_visuals.get(*e).ok().map(|(_, _, gt, _)| *gt)) {
            if let Ok(mut t) = roots.get_mut(*root) {
                let (scale, rot, translation) = safe_decompose_transform(&gt);
                let rotation = rot * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
                let next = Transform { translation, rotation, scale };
                if *t != next {
                    *t = next;
                }
            }
        }
    }
    for ref_id in to_restore {
        if let Some((_, glb_entity, originals)) = state.swapped_refs.remove(&ref_id) {
            commands.entity(glb_entity).try_despawn();
            for orig in originals {
                if let Ok((_, _, _, mut vis)) = ref_visuals.get_mut(orig) {
                    *vis = Visibility::Inherited;
                }
            }
        }
    }

    if swaps.is_empty() {
        return;
    }

    // Group matching visible `RefVisual` entities by `ref_id` so multi-shape refs swap once cleanly.
    let mut candidates: BTreeMap<u32, (FormModelSwap, Vec3, Quat, Vec3, Vec<Entity>)> = BTreeMap::new();
    let already_swapped: BTreeSet<u32> = state.swapped_refs.keys().copied().collect();
    for (entity, rv, gt, _) in &ref_visuals {
        if already_swapped.contains(&rv.0) {
            continue;
        }
        let Some(base) = sim.base_of(rv.0) else {
            continue;
        };
        let Some(swap) = swaps.get(&base.0) else {
            continue;
        };
        if state.should_skip_failed_swap(rv.0, swap) {
            continue;
        }
        let (scale, rot, trans) = safe_decompose_transform(gt);
        candidates
            .entry(rv.0)
            .and_modify(|e| e.4.push(entity))
            .or_insert_with(|| (swap.clone(), trans, rot, scale, vec![entity]));
    }

    for (ref_id, (swap, trans, rot, orig_scale, originals)) in candidates {
        // `RefVisual` lives under the -90° X world root (Z-up NIF -> Y-up Bevy);
        // right-multiply +90° X so Y-up glTF/GLB assets stand upright with vanilla yaw.
        let upright_rot = rot * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let transform = Transform {
            translation: trans,
            rotation: upright_rot,
            scale: orig_scale,
        };
        let Some(glb_entity) = spawn_model_entity(
            &mut commands,
            &mut assets,
            &mut materials,
            pbr_materials.as_deref_mut(),
            asset_cache.as_deref_mut(),
            bridge2a.as_deref(),
            &swap.mod_id,
            &swap.model_asset,
            transform,
            None,
        ) else {
            if is_game_nif_asset_path(&swap.model_asset) {
                state.record_failed_swap(ref_id, swap);
            }
            continue;
        };
        state.failed_swaps.remove(&ref_id);
        commands.entity(glb_entity).insert(SwappedModel(ref_id));
        for &orig in &originals {
            if let Ok((_, _, _, mut vis)) = ref_visuals.get_mut(orig) {
                *vis = Visibility::Hidden;
            }
        }
        // Drawn where the reference is, which may be the place staged behind a door.
        if let Some(&orig) = originals.first() {
            commands.entity(glb_entity).insert(crate::place_layers::InPlaceOf::new(orig));
        }
        state.swapped_refs.insert(ref_id, (swap, glb_entity, originals));
    }
}

/// Safely decompose a `GlobalTransform`, guarding against singular/zero-scale matrices
/// that would panic inside `to_scale_rotation_translation()`.
fn safe_decompose_transform(gt: &GlobalTransform) -> (Vec3, Quat, Vec3) {
    if gt.affine().matrix3.determinant().abs() > 1e-8 {
        gt.to_scale_rotation_translation()
    } else {
        (Vec3::ONE, Quat::IDENTITY, gt.translation())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_decompose_transform_handles_singular_and_scaled_matrices() {
        let singular = GlobalTransform::from(Transform {
            translation: Vec3::new(10.0, 20.0, 30.0),
            rotation: Quat::IDENTITY,
            scale: Vec3::ZERO,
        });
        let (s, r, t) = safe_decompose_transform(&singular);
        assert_eq!(s, Vec3::ONE);
        assert_eq!(r, Quat::IDENTITY);
        assert_eq!(t, Vec3::new(10.0, 20.0, 30.0));

        let valid = GlobalTransform::from(Transform {
            translation: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::from_rotation_y(0.75),
            scale: Vec3::new(1.5, 1.5, 1.5),
        });
        let (s2, r2, t2) = safe_decompose_transform(&valid);
        assert!((s2 - Vec3::splat(1.5)).length() < 1e-4);
        assert!((r2 * Vec3::X - Quat::from_rotation_y(0.75) * Vec3::X).length() < 1e-4);
        assert!((t2 - Vec3::new(1.0, 2.0, 3.0)).length() < 1e-4);
    }

    #[test]
    fn is_nif_asset_path_and_vfs_strip_match_valid_and_reject_invalid() {
        assert_eq!(
            nif_vfs_path("game:/meshes/synthetic/crate01.nif").as_deref(),
            Some("meshes\\synthetic\\crate01.nif")
        );
        assert_eq!(
            nif_vfs_path("game:/meshes/synthetic/CRATE01.NIF").as_deref(),
            Some("meshes\\synthetic\\crate01.nif")
        );
        assert_eq!(
            nif_vfs_path("game:/meshes/part..v2.nif").as_deref(),
            Some("meshes\\part..v2.nif")
        );
        assert_eq!(
            nif_vfs_path(r"meshes\synthetic\wall01.nif").as_deref(),
            Some("meshes\\synthetic\\wall01.nif")
        );
        assert_eq!(
            nif_vfs_path("meshes/part..v2.nif").as_deref(),
            Some("meshes\\part..v2.nif")
        );

        // `is_nif_asset_path` classifies requested `.nif` paths independently so
        // disallowed/malformed `.nif` paths fail closed instead of falling through.
        for nif in [
            "game:/meshes/synthetic/prop.nif",
            "game:/meshes/part..v2.nif",
            "meshes/synthetic/prop.NIF",
            "assets/synthetic/prop.nif",
            "game:/../escape.nif",
            "meshes/../escape.nif",
        ] {
            assert!(is_nif_asset_path(nif), "expected NIF classification for {nif:?}");
        }

        for rejected_vfs in [
            "assets/synthetic/prop.nif",
            "game:/meshes/synthetic/prop.glb",
            "game:/../escape.nif",
            "game:/meshes/./prop.nif",
            "game:/C:/meshes/bad.nif",
            "game:/meshes/bad\0.nif",
            "meshes/../escape.nif",
            "procedural:box",
            "textures/synthetic/tex.dds",
        ] {
            assert!(
                nif_vfs_path(rejected_vfs).is_none(),
                "expected nif_vfs_path rejection for {rejected_vfs:?}"
            );
        }

        for non_nif in [
            "game:/meshes/synthetic/prop.glb",
            "procedural:box",
            "textures/synthetic/tex.dds",
        ] {
            assert!(
                !is_nif_asset_path(non_nif),
                "expected non-NIF classification for {non_nif:?}"
            );
        }
    }

    #[test]
    fn missing_game_nif_returns_err_and_spawns_no_fallback_cuboid() {
        use bevy::ecs::system::RunSystemOnce;

        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>();

        let result = app
            .world_mut()
            .run_system_once(
                |mut commands: Commands,
                 nif_ctx: CodemodNifCtx,
                 mut materials: ResMut<Assets<StandardMaterial>>| {
                    let mut assets = nif_ctx.into_assets();
                    let nif_err = spawn_game_nif(
                        &mut commands,
                        &mut assets,
                        "game:/meshes/missing_dlc_test.nif",
                        Transform::IDENTITY,
                        Visibility::Inherited,
                        None,
                    );
                    let content_res = spawn_model_entity(
                        &mut commands,
                        &mut assets,
                        &mut materials,
                        None,
                        None,
                        None,
                        "test-mod",
                        "game:/meshes/missing_dlc_test.nif",
                        Transform::IDENTITY,
                        Some(0x1234),
                    );
                    (nif_err, content_res)
                },
            )
            .unwrap();

        assert!(result.0.is_err(), "missing NIF must return Err");
        assert!(
            result.1.is_none(),
            "codemod_content must not spawn a fallback Cuboid for missing NIF"
        );
        let mesh_count = app
            .world_mut()
            .query::<&Mesh3d>()
            .iter(app.world())
            .count();
        assert_eq!(mesh_count, 0, "no placeholder mesh entity may be spawned");
    }

    #[test]
    fn spawn_prepared_nif_creates_real_meshes_named_parts_hidden_shapes_and_render_layers() {
        use bevy::math::Affine3A;
        use bevy::mesh::PrimitiveTopology;
        use bevy::asset::RenderAssetUsages;
        use nvf_assets::model::{ModelNode, PreparedShape};

        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<NifMaterial>>();

        let make_tri = |offset_z: f32| {
            let mut m = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
            m.insert_attribute(
                Mesh::ATTRIBUTE_POSITION,
                vec![
                    [0.0, 0.0, offset_z],
                    [10.0, 0.0, offset_z],
                    [0.0, 10.0, offset_z],
                ],
            );
            m
        };
        let vis_mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(make_tri(0.0));
        let hid_mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(make_tri(5.0));
        let mat = app.world_mut().resource_mut::<Assets<NifMaterial>>().add(NifMaterial::default());

        let blank_shape = |mesh, name: &str, node| PreparedShape {
            mesh,
            material: mat.clone(),
            transform: Affine3A::IDENTITY,
            name: Some(name.to_owned()),
            ancestors: vec![],
            node,
            own: Affine3A::IDENTITY,
            cpu: None,
            segments: vec![],
            external_emittance: false,
            look: nvf_assets::material_anim::Look::stored([0.0; 3], 1.0, 1.0),
            missing_diffuse: None,
            block: 1,
            skin: None,
            hidden_at_rest: false,
        };
        let mut hidden_shape = blank_shape(hid_mesh.clone(), "HiddenCap", Some(0));
        hidden_shape.hidden_at_rest = true;
        let prepared = PreparedModel {
            nodes: vec![ModelNode {
                name: Some("TurretPivot".into()),
                parent: None,
                local: Affine3A::from_translation(Vec3::new(0.0, 0.0, 12.0)),
                billboard: None,
                addon: None,
                damage_stages: None,
            }],
            shapes: vec![
                blank_shape(vis_mesh.clone(), "BarrelMesh", Some(0)),
                hidden_shape,
            ],
            ..Default::default()
        };

        let layer = RenderLayers::layer(35);
        let (root, parts) = {
            let mut commands = app.world_mut().commands();
            let out = spawn_prepared_nif(
                &mut commands,
                Transform::from_translation(Vec3::new(1.0, 2.0, 3.0)),
                Visibility::Visible,
                Some(&layer),
                &prepared,
            );
            app.world_mut().flush();
            out
        };

        assert!(parts.contains_key("TurretPivot"));
        assert!(parts.contains_key("BarrelMesh"));
        assert!(parts.contains_key("HiddenCap"));
        assert_eq!(app.world().get::<RenderLayers>(root), Some(&layer));

        let (turret_e, turret_tf) = parts["TurretPivot"];
        assert!((turret_tf.translation - Vec3::new(0.0, 0.0, 12.0)).length() < 1e-4);
        assert_eq!(app.world().get::<RenderLayers>(turret_e), Some(&layer));

        let (barrel_e, _) = parts["BarrelMesh"];
        assert_eq!(app.world().get::<Mesh3d>(barrel_e).unwrap().0.id(), vis_mesh.id());
        assert_eq!(app.world().get::<Visibility>(barrel_e), Some(&Visibility::Inherited));
        assert_eq!(app.world().get::<RenderLayers>(barrel_e), Some(&layer));

        let (hidden_e, _) = parts["HiddenCap"];
        assert_eq!(app.world().get::<Mesh3d>(hidden_e).unwrap().0.id(), hid_mesh.id());
        assert_eq!(app.world().get::<Visibility>(hidden_e), Some(&Visibility::Hidden));
        assert_eq!(app.world().get::<RenderLayers>(hidden_e), Some(&layer));
    }

    #[test]
    fn failed_nif_loads_are_remembered_and_cleared_on_change() {
        let mut state = CodemodContentState::default();
        let ref_id = 0x0012_3456;
        let path_a = "game:/meshes/missing_a.nif";
        let path_b = "game:/meshes/missing_b.nif";

        // Runtime visual failure tracking.
        assert!(!state.should_skip_failed_runtime_nif(ref_id, path_a));
        state.record_failed_runtime_nif(ref_id, path_a.into());
        assert!(state.should_skip_failed_runtime_nif(ref_id, path_a));
        assert!(!state.should_skip_failed_runtime_nif(ref_id, path_b));
        state
            .failed_runtime_nifs
            .retain(|id, asset| *id == ref_id && asset == path_b);
        assert!(!state.should_skip_failed_runtime_nif(ref_id, path_a));

        // Layered model-swap failure tracking.
        let swap_a = FormModelSwap {
            mod_id: "mod-a".into(),
            model_asset: path_a.into(),
        };
        let swap_b = FormModelSwap {
            mod_id: "mod-a".into(),
            model_asset: path_b.into(),
        };
        assert!(!state.should_skip_failed_swap(ref_id, &swap_a));
        state.record_failed_swap(ref_id, swap_a.clone());
        assert!(state.should_skip_failed_swap(ref_id, &swap_a));
        assert!(!state.should_skip_failed_swap(ref_id, &swap_b));
        state
            .failed_swaps
            .retain(|&id, failed| id == ref_id && *failed == swap_b);
        assert!(!state.should_skip_failed_swap(ref_id, &swap_a));
    }

    #[test]
    fn legacy_package_nif_uses_fallback_box_while_broken_game_nif_fails_strictly() {
        use bevy::ecs::system::RunSystemOnce;

        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>();

        let (legacy_pkg, broken_game) = app
            .world_mut()
            .run_system_once(
                |mut commands: Commands,
                 nif_ctx: CodemodNifCtx,
                 mut materials: ResMut<Assets<StandardMaterial>>| {
                    let mut assets = nif_ctx.into_assets();
                    let legacy = spawn_model_entity(
                        &mut commands,
                        &mut assets,
                        &mut materials,
                        None,
                        None,
                        None,
                        "legacy-mod",
                        "assets/meshes/legacy_prop.nif",
                        Transform::IDENTITY,
                        Some(0x1111),
                    );
                    let broken = spawn_model_entity(
                        &mut commands,
                        &mut assets,
                        &mut materials,
                        None,
                        None,
                        None,
                        "game-mod",
                        "game:/../escape.nif",
                        Transform::IDENTITY,
                        Some(0x2222),
                    );
                    (legacy, broken)
                },
            )
            .unwrap();

        assert!(
            legacy_pkg.is_some(),
            "legacy package assets/*.nif must fall through to the compatibility fallback box"
        );
        assert!(
            broken_game.is_none(),
            "malformed game:/ .nif must fail strictly without a fallback box"
        );
        let mesh_count = app
            .world_mut()
            .query::<&Mesh3d>()
            .iter(app.world())
            .count();
        assert_eq!(mesh_count, 1, "only legacy package assets/*.nif spawns a fallback box");
    }

    #[test]
    fn show_current_cell_keeps_destruct_hidden_original_hidden() {
        use crate::codemod_destruct::{spawn_and_sync_destructibles, CodemodDestructAssets};
        use nvf_codemods::codemod_p2a::fnv_codemod::modifiers::{
            InstanceGeneration, OwnerScope, SessionEpoch, TierKind,
        };
        use nvf_codemods::codemod_p2a::fnv_codemod::owned_handles::HandleToken;
        use nvf_codemods::codemod_p2a::fnv_codemod::phase4b::{
            DestructTarget, DestructibleSpec, FractureStage, Phase4bCommand, Phase4bHost,
        };
        use nvf_codemods::codemod_p4b::Phase4bBridge;

        const DESTROYED_REF: u32 = 0x5555;
        const INTACT_REF: u32 = 0x5556;

        let mut sim = SimState::over_placed([
            nvf_play::sim::placed_ref(DESTROYED_REF),
            nvf_play::sim::placed_ref(INTACT_REF),
        ]);
        sim.world.set_enabled(fnv_sim::FormId(DESTROYED_REF), true).unwrap();
        sim.world.set_enabled(fnv_sim::FormId(INTACT_REF), true).unwrap();

        let owner = OwnerScope::new(
            SessionEpoch(1),
            "destruct-mod",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let tok = HandleToken::new(888).unwrap();
        let p4b = Phase4bBridge::new();
        p4b.execute(Phase4bCommand::RegisterDestructible {
            owner: owner.clone(),
            token: tok,
            target: DestructTarget::WorldRef(DESTROYED_REF),
            spec: DestructibleSpec {
                max_hp: 100.0,
                stages: vec![FractureStage {
                    hp_threshold: 50.0,
                    replacement_asset: Some("assets/rubble.glb".into()),
                    sound_asset: None,
                    vfx_id: None,
                }],
                debris: None,
                disable_collision_on_breach: false,
                invalidate_navmesh: false,
            },
        })
        .unwrap();

        let mut app = App::new();
        app.insert_resource(sim)
            .insert_resource(nvf_play::Location {
                world: 0,
                interior: Some(0x200),
            })
            .insert_resource(p4b.clone())
            .init_resource::<CodemodDestructAssets>()
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<Image>>()
            .add_systems(
                Update,
                (spawn_and_sync_destructibles, show_current_cell).chain(),
            );

        let destroyed = app
            .world_mut()
            .spawn((
                CodemodContentVisual,
                RefVisual(DESTROYED_REF),
                GlobalTransform::from(Transform::IDENTITY),
                Visibility::Inherited,
            ))
            .id();
        let intact = app
            .world_mut()
            .spawn((
                CodemodContentVisual,
                RefVisual(INTACT_REF),
                GlobalTransform::from(Transform::IDENTITY),
                Visibility::Hidden,
            ))
            .id();

        p4b.execute(Phase4bCommand::FractureProp {
            owner,
            token: tok,
            impact_point: [0.0; 3],
            impulse: [0.0; 3],
            damage: 60.0,
        })
        .unwrap();

        app.update();
        app.update();

        assert!(
            app.world()
                .resource::<CodemodDestructAssets>()
                .is_hidden_original(destroyed),
            "destruct system must record the destroyed mod object in hidden_originals"
        );
        assert!(
            !app.world()
                .resource::<CodemodDestructAssets>()
                .is_hidden_original(intact),
            "undestroyed sibling must not be in hidden_originals"
        );
        assert_eq!(
            *app.world().get::<Visibility>(destroyed).unwrap(),
            Visibility::Hidden,
            "destroyed mod object recorded in hidden_originals must stay hidden across show_current_cell"
        );
        assert_eq!(
            *app.world().get::<Visibility>(intact).unwrap(),
            Visibility::Inherited,
            "undestroyed sibling in the current cell must restore to Visibility::Inherited"
        );
    }
}
