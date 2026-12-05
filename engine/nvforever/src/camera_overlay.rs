//! JohnnyGuitar NVSE 3D camera overlay renderer (`JG_CameraOverlayRef_PreIS` and
//! `JG_CameraOverlayRef_PreUI`; `docs/spec-notes/ext-jg-nif-camera.md`).
//!
//! - **Vanilla fast-path [design]:** when no script has watched either built-in camera
//!   overlay reference (`CAMERA_OVERLAY_PRE_IS` / `CAMERA_OVERLAY_PRE_UI`), this module
//!   spawns no entities, cameras, render targets or UI nodes (`O(1)` set check per frame).
//! - **`PreIS` (`OVERLAY_PRE_IS_LAYER`) [design]:** a camera-attached holder under the main
//!   `WorldCamera` rotated by `world::game_to_bevy()` (so game `+Y` looks straight ahead
//!   along Bevy `-Z`, `+X` right, `+Z` up). The main camera renders `OVERLAY_PRE_IS_LAYER`
//!   before tonemapping and `ImageSpaceGrade`; sun/reflection/scope/extra cameras exclude it.
//! - **`PreUI` (`OVERLAY_PRE_UI_LAYER`) [design]:** a lazily spawned offscreen `Camera3d`
//!   (`order: -5`, transparent clear) synced to the main camera's perspective FOV/aspect,
//!   composited full-screen via `ImageNode` at `GlobalZIndex(PRE_UI_Z_INDEX)` (`-2`, after
//!   `ImageSpaceGrade` and strictly under HUD/UI tiles and loading screens). The offscreen
//!   camera stays inactive whenever `PreUI` has no attached children or a loading screen is up.
//! - **Loading screen suppression [documented: JohnnyGuitar NVSE 5.28 release notes,
//!   "Don't render camera overlays during loading screen"]:** while `Loading::active()` is
//!   true, both stages are hidden and the `PreUI` offscreen camera is deactivated.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ImageRenderTarget, RenderTarget};
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::AmbientLight;
use bevy::pbr::ScreenSpaceTransmission;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::window::PrimaryWindow;
use fnv_game::nvse_jg_nif::{CAMERA_OVERLAY_PRE_IS, CAMERA_OVERLAY_PRE_UI};
use nvf_play::loading::Loading;
use nvf_play::script::ScriptState;
use nvf_play::RefVisual;
use std::sync::Arc;

/// Render layer of 3D camera overlays drawn before image-space post-processing
/// (`JG_CameraOverlayRef_PreIS`) [design].
pub const OVERLAY_PRE_IS_LAYER: usize = 18;

/// Render layer of 3D camera overlays drawn after image-space post-processing and
/// before HUD/UI (`JG_CameraOverlayRef_PreUI`) [design].
pub const OVERLAY_PRE_UI_LAYER: usize = 19;

/// UI Z-index of the `PreUI` full-screen composite (`ImageNode`), strictly under
/// HUD/menu tiles (`>= 0`) and under the 2D scope mask (`-1`) [design].
pub const PRE_UI_Z_INDEX: i32 = -2;

/// Near/far clip planes of the `PreUI` offscreen overlay camera [design: allows close
/// camera-space overlay planes placed nearer than the world camera's 5.0 near plane].
const PRE_UI_NEAR: f32 = 0.1;
const PRE_UI_FAR: f32 = 10_000.0;

/// Consecutive idle frames (zero visible `Mesh3d` descendants or loading cover active)
/// after which the `PreUI` offscreen `Camera3d`, its HDR/depth view targets, and the
/// `Bgra8UnormSrgb` composite target image are reclaimed to release ~125 MB of VRAM [design].
pub(crate) const PRE_UI_IDLE_RECLAIM_FRAMES: u32 = 120;

/// Which JohnnyGuitar camera overlay stage a root belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverlayStage {
    PreIs,
    PreUi,
}

/// Marker on a spawned camera overlay holder (`RefVisual(CAMERA_OVERLAY_*)`).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraOverlayRoot {
    pub stage: OverlayStage,
}

/// Marker on the built-in `"Scene Root"` child under a [`CameraOverlayRoot`].
#[derive(Component, Debug, Clone, Copy)]
pub struct CameraOverlaySceneRoot;

/// Marker on the lazily spawned offscreen `Camera3d` rendering [`OVERLAY_PRE_UI_LAYER`].
#[derive(Component, Debug, Clone, Copy)]
pub struct CameraOverlayPreUiCamera;

/// Marker on the full-screen `ImageNode` compositing [`OVERLAY_PRE_UI_LAYER`] under HUD/UI.
#[derive(Component, Debug, Clone, Copy)]
pub struct CameraOverlayPreUiNode;

struct PreIsStage {
    camera: Entity,
    root: Entity,
    scene_root: Entity,
}

struct PreUiTarget {
    image: Handle<Image>,
    ui_node: Entity,
    size: UVec2,
}

struct PreUiStage {
    camera: Option<Entity>,
    root: Entity,
    scene_root: Entity,
    target: Option<PreUiTarget>,
    idle_frames: u32,
}

/// Runtime state of the camera overlay roots and lazy `PreUI` offscreen pass.
#[derive(Resource, Default)]
pub(crate) struct CameraOverlayState {
    session: Option<Arc<()>>,
    pre_is: Option<PreIsStage>,
    pre_ui: Option<PreUiStage>,
}

impl CameraOverlayState {
    fn is_empty(&self) -> bool {
        self.pre_is.is_none() && self.pre_ui.is_none()
    }
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CameraOverlayState>();
}

fn new_target_image(images: &mut Assets<Image>, size: UVec2) -> Handle<Image> {
    let mut image = Image::new_fill(
        Extent3d {
            width: size.x.max(1),
            height: size.y.max(1),
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[0, 0, 0, 0],
        TextureFormat::Bgra8UnormSrgb,
        RenderAssetUsages::default(),
    );
    image.texture_descriptor.usage =
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::RENDER_ATTACHMENT;
    images.add(image)
}

fn overlay_projection(main: Option<&Projection>) -> Projection {
    let (fov, aspect_ratio) = match main {
        Some(Projection::Perspective(p)) => (p.fov, p.aspect_ratio),
        _ => (PerspectiveProjection::default().fov, PerspectiveProjection::default().aspect_ratio),
    };
    Projection::Perspective(PerspectiveProjection {
        fov,
        aspect_ratio,
        near: PRE_UI_NEAR,
        far: PRE_UI_FAR,
        ..default()
    })
}

fn teardown_pre_is(commands: &mut Commands, stage: PreIsStage) {
    commands.entity(stage.root).try_despawn();
}

fn teardown_pre_ui_target(
    commands: &mut Commands,
    stage: &mut PreUiStage,
    images: Option<&mut Assets<Image>>,
) {
    if let Some(target) = stage.target.take() {
        commands.entity(target.ui_node).try_despawn();
        if let Some(images) = images {
            images.remove(&target.image);
        }
    }
    if let Some(camera) = stage.camera.take() {
        commands.entity(camera).try_despawn();
    }
}

fn teardown_pre_ui(
    commands: &mut Commands,
    mut stage: PreUiStage,
    images: Option<&mut Assets<Image>>,
) {
    teardown_pre_ui_target(commands, &mut stage, images);
    commands.entity(stage.root).try_despawn();
}

fn teardown_all(
    commands: &mut Commands,
    state: &mut CameraOverlayState,
    images: Option<&mut Assets<Image>>,
) {
    if let Some(stage) = state.pre_is.take() {
        teardown_pre_is(commands, stage);
    }
    if let Some(stage) = state.pre_ui.take() {
        teardown_pre_ui(commands, stage, images);
    }
}

pub(crate) type PreUiCams<'w, 's> = Query<
    'w,
    's,
    (&'static mut Camera, &'static mut Projection),
    (With<CameraOverlayPreUiCamera>, Without<crate::fly::FlyCam>),
>;

pub(crate) type OverlayNodes<'w, 's> = Query<
    'w,
    's,
    (&'static mut Visibility, Option<&'static Children>, Has<Mesh3d>),
    (Without<CameraOverlayPreUiNode>, Without<CameraOverlayPreUiCamera>),
>;

/// Returns `true` iff at least one descendant of `root` has a [`Mesh3d`] and no
/// ancestor below `root` has `Visibility::Hidden`.
///
/// Empty or hidden holder subtrees (such as `gr_holominimap.txt` attaching a hidden holder
/// under `JG_CameraOverlayRef_PreUI`) return `false` so the offscreen `PreUI` camera stays
/// inactive and its ~125 MB render target can be reclaimed while idle.
fn has_visible_mesh_descendant(root: Entity, overlay_nodes: &OverlayNodes) -> bool {
    let Ok((_, Some(root_children), _)) = overlay_nodes.get(root) else {
        return false;
    };
    let mut stack: Vec<Entity> = root_children.iter().collect();
    while let Some(entity) = stack.pop() {
        let Ok((vis, children, has_mesh)) = overlay_nodes.get(entity) else {
            continue;
        };
        if *vis == Visibility::Hidden {
            continue;
        }
        if has_mesh {
            return true;
        }
        if let Some(children) = children {
            stack.extend(children.iter());
        }
    }
    false
}

fn spawn_pre_ui_ui_node(
    commands: &mut Commands,
    image: Handle<Image>,
    visibility: Visibility,
) -> Entity {
    commands
        .spawn((
            Name::new("JG Camera Overlay PreUI Picture"),
            CameraOverlayPreUiNode,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                ..default()
            },
            ImageNode::new(image),
            GlobalZIndex(PRE_UI_Z_INDEX),
            Pickable::IGNORE,
            visibility,
        ))
        .id()
}

fn spawn_pre_ui_camera(
    commands: &mut Commands,
    proj: Projection,
    layer: RenderLayers,
    is_active: bool,
    target_image: Option<Handle<Image>>,
) -> Entity {
    // Opt out of world screen-space transmission (`steps: 0` keeps shader bind-group
    // layouts valid via the 1x1 fallback without allocating/copying a full-res transmission
    // target) and MSAA.
    let mut cam_cmd = commands.spawn((
        Name::new("JG Camera Overlay PreUI Camera"),
        CameraOverlayPreUiCamera,
        Camera3d::default(),
        Camera {
            order: -5,
            is_active,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
        proj,
        Tonemapping::Linear,
        Msaa::Off,
        ScreenSpaceTransmission {
            steps: 0,
            ..default()
        },
        AmbientLight {
            color: Color::WHITE,
            brightness: 500.0,
            ..default()
        },
        Transform::IDENTITY,
        layer,
    ));
    if let Some(image) = target_image {
        cam_cmd.insert(RenderTarget::Image(ImageRenderTarget::from(image)));
    }
    cam_cmd.id()
}

pub(crate) type PreUiUiNodes<'w, 's> = Query<
    'w,
    's,
    (&'static mut Visibility, &'static mut ImageNode),
    With<CameraOverlayPreUiNode>,
>;

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync(
    mut script: Option<ResMut<ScriptState>>,
    mut state: ResMut<CameraOverlayState>,
    commands: Commands,
    main_cam: Query<(Entity, &Projection), crate::fly::WorldCamera>,
    pre_ui_cams: PreUiCams,
    overlay_nodes: OverlayNodes,
    pre_ui_ui: PreUiUiNodes,
    window: Query<&Window, With<PrimaryWindow>>,
    images: Option<ResMut<Assets<Image>>>,
    loading: Option<Res<Loading>>,
) {
    let game = script
        .as_deref_mut()
        .and_then(|s| s.rt.as_mut())
        .map(|rt| &rt.game);
    sync_game(
        game,
        &mut state,
        commands,
        main_cam,
        pre_ui_cams,
        overlay_nodes,
        pre_ui_ui,
        window,
        images,
        loading.as_deref().is_some_and(Loading::active),
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_game(
    game: Option<&fnv_game::Game<'_>>,
    state: &mut CameraOverlayState,
    mut commands: Commands,
    main_cam: Query<(Entity, &Projection), crate::fly::WorldCamera>,
    mut pre_ui_cams: PreUiCams,
    mut overlay_nodes: OverlayNodes,
    mut pre_ui_ui: PreUiUiNodes,
    window: Query<&Window, With<PrimaryWindow>>,
    mut images: Option<ResMut<Assets<Image>>>,
    loading_active: bool,
) {
    let Some(game) = game else {
        if !state.is_empty() || state.session.is_some() {
            teardown_all(&mut commands, state, images.as_deref_mut());
            state.session = None;
        }
        return;
    };

    let session = game.scene.attachment_session();
    if state
        .session
        .as_ref()
        .is_none_or(|old| !Arc::ptr_eq(old, &session))
    {
        teardown_all(&mut commands, state, images.as_deref_mut());
        state.session = Some(session);
    }

    // O(1) vanilla empty fast-path: do nothing until a script actually touches an overlay ref.
    let want_pre_is = game.scene.is_watched(CAMERA_OVERLAY_PRE_IS);
    let want_pre_ui = game.scene.is_watched(CAMERA_OVERLAY_PRE_UI);
    if !want_pre_is && !want_pre_ui && state.is_empty() {
        return;
    }

    let main = main_cam.iter().next();

    // ---- Stage 1: JG_CameraOverlayRef_PreIS (drawn by main camera before ImageSpaceGrade) ----
    if want_pre_is {
        let desired_vis = if loading_active {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        let alive = state.pre_is.as_ref().is_some_and(|s| {
            main.is_some_and(|(cam, _)| cam == s.camera)
                && overlay_nodes.get(s.root).is_ok()
                && overlay_nodes.get(s.scene_root).is_ok()
        });
        if !alive {
            if let Some(old) = state.pre_is.take() {
                teardown_pre_is(&mut commands, old);
            }
            if let Some((cam_entity, _)) = main {
                let layer = RenderLayers::layer(OVERLAY_PRE_IS_LAYER);
                let root = commands
                    .spawn((
                        Name::new("JG Camera Overlay PreIS"),
                        CameraOverlayRoot {
                            stage: OverlayStage::PreIs,
                        },
                        RefVisual(CAMERA_OVERLAY_PRE_IS.0),
                        crate::world::game_to_bevy(),
                        desired_vis,
                        layer.clone(),
                        ChildOf(cam_entity),
                    ))
                    .id();
                let scene_root = commands
                    .spawn((
                        Name::new("Scene Root"),
                        CameraOverlaySceneRoot,
                        Transform::IDENTITY,
                        Visibility::Inherited,
                        layer,
                        ChildOf(root),
                    ))
                    .id();
                state.pre_is = Some(PreIsStage {
                    camera: cam_entity,
                    root,
                    scene_root,
                });
            }
        } else if let Some(stage) = &state.pre_is {
            if let Ok((mut vis, _, _)) = overlay_nodes.get_mut(stage.root) {
                if *vis != desired_vis {
                    *vis = desired_vis;
                }
            }
        }
    } else if let Some(old) = state.pre_is.take() {
        teardown_pre_is(&mut commands, old);
    }

    // ---- Stage 2: JG_CameraOverlayRef_PreUI (offscreen Camera3d composited under HUD/UI) ----
    let proj = overlay_projection(main.map(|(_, p)| p));
    let size = window
        .iter()
        .next()
        .map(|w| UVec2::new(w.physical_width().max(1), w.physical_height().max(1)))
        .unwrap_or(UVec2::new(1280, 720));
    sync_pre_ui_stage(
        want_pre_ui,
        loading_active,
        proj,
        size,
        state,
        &mut commands,
        &mut pre_ui_cams,
        &mut overlay_nodes,
        &mut pre_ui_ui,
        images.as_deref_mut(),
    );
}

#[allow(clippy::too_many_arguments)]
fn sync_pre_ui_stage(
    want_pre_ui: bool,
    loading_active: bool,
    proj: Projection,
    size: UVec2,
    state: &mut CameraOverlayState,
    commands: &mut Commands,
    pre_ui_cams: &mut PreUiCams,
    overlay_nodes: &mut OverlayNodes,
    pre_ui_ui: &mut PreUiUiNodes,
    mut images: Option<&mut Assets<Image>>,
) {
    if want_pre_ui {
        let alive = state.pre_ui.as_ref().is_some_and(|s| {
            overlay_nodes.get(s.root).is_ok() && overlay_nodes.get(s.scene_root).is_ok()
        });
        if !alive {
            if let Some(old) = state.pre_ui.take() {
                teardown_pre_ui(commands, old, images.as_deref_mut());
            }
            let layer = RenderLayers::layer(OVERLAY_PRE_UI_LAYER);
            let target_image = images
                .as_deref_mut()
                .map(|imgs| new_target_image(imgs, size));
            let camera = spawn_pre_ui_camera(
                commands,
                proj.clone(),
                layer.clone(),
                false,
                target_image.clone(),
            );
            let target = target_image.map(|image| {
                let ui_node = spawn_pre_ui_ui_node(commands, image.clone(), Visibility::Hidden);
                PreUiTarget {
                    image,
                    ui_node,
                    size,
                }
            });
            // Keep `root` standalone (Camera sits at Transform::IDENTITY) so reclaiming
            // the idle offscreen camera never despawns attached PreUI models.
            let root = commands
                .spawn((
                    Name::new("JG Camera Overlay PreUI"),
                    CameraOverlayRoot {
                        stage: OverlayStage::PreUi,
                    },
                    RefVisual(CAMERA_OVERLAY_PRE_UI.0),
                    crate::world::game_to_bevy(),
                    Visibility::Hidden,
                    layer.clone(),
                ))
                .id();
            let scene_root = commands
                .spawn((
                    Name::new("Scene Root"),
                    CameraOverlaySceneRoot,
                    Transform::IDENTITY,
                    Visibility::Inherited,
                    layer,
                    ChildOf(root),
                ))
                .id();
            state.pre_ui = Some(PreUiStage {
                camera: Some(camera),
                root,
                scene_root,
                target,
                idle_frames: 0,
            });
        } else if let Some(stage) = state.pre_ui.as_mut() {
            // PreUI only activates its offscreen camera and composite node when at least one
            // visible Mesh3d descendant exists under its root (and no loading screen is up).
            let active = !loading_active && has_visible_mesh_descendant(stage.root, overlay_nodes);
            let desired_vis = if active {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };

            if let Ok((mut vis, _, _)) = overlay_nodes.get_mut(stage.root) {
                if *vis != desired_vis {
                    *vis = desired_vis;
                }
            }

            if active {
                stage.idle_frames = 0;
                let camera_alive = match stage.camera {
                    Some(camera) => pre_ui_cams.get(camera).is_ok(),
                    None => false,
                };
                if !camera_alive {
                    teardown_pre_ui_target(commands, stage, images.as_deref_mut());
                    let layer = RenderLayers::layer(OVERLAY_PRE_UI_LAYER);
                    let target_image = images
                        .as_deref_mut()
                        .map(|imgs| new_target_image(imgs, size));
                    let camera = spawn_pre_ui_camera(
                        commands,
                        proj.clone(),
                        layer,
                        true,
                        target_image.clone(),
                    );
                    let target = target_image.map(|image| {
                        let ui_node =
                            spawn_pre_ui_ui_node(commands, image.clone(), desired_vis);
                        PreUiTarget {
                            image,
                            ui_node,
                            size,
                        }
                    });
                    stage.camera = Some(camera);
                    stage.target = target;
                } else if let Some(camera) = stage.camera {
                    if let Ok((mut cam, mut cam_proj)) = pre_ui_cams.get_mut(camera) {
                        if !cam.is_active {
                            cam.is_active = true;
                        }
                        if let (Projection::Perspective(cur), Projection::Perspective(want)) =
                            (&*cam_proj, &proj)
                        {
                            if (cur.fov - want.fov).abs() > 1e-5
                                || (cur.aspect_ratio - want.aspect_ratio).abs() > 1e-5
                            {
                                *cam_proj = proj.clone();
                            }
                        }
                    }

                    if let Some(imgs) = images.as_deref_mut() {
                        let need_resize = stage
                            .target
                            .as_ref()
                            .is_none_or(|t| t.size != size || pre_ui_ui.get(t.ui_node).is_err());
                        if need_resize {
                            let old_target = stage.target.take();
                            let new_image = new_target_image(imgs, size);
                            commands
                                .entity(camera)
                                .insert(RenderTarget::Image(ImageRenderTarget::from(
                                    new_image.clone(),
                                )));
                            let ui_node = if let Some(old) = old_target {
                                imgs.remove(&old.image);
                                if let Ok((mut vis, mut img_node)) = pre_ui_ui.get_mut(old.ui_node) {
                                    img_node.image = new_image.clone();
                                    *vis = desired_vis;
                                    old.ui_node
                                } else {
                                    spawn_pre_ui_ui_node(commands, new_image.clone(), desired_vis)
                                }
                            } else {
                                spawn_pre_ui_ui_node(commands, new_image.clone(), desired_vis)
                            };
                            stage.target = Some(PreUiTarget {
                                image: new_image,
                                ui_node,
                                size,
                            });
                        } else if let Some(target) = &stage.target {
                            if let Ok((mut vis, _)) = pre_ui_ui.get_mut(target.ui_node) {
                                if *vis != desired_vis {
                                    *vis = desired_vis;
                                }
                            }
                        }
                    }
                }
            } else {
                stage.idle_frames = stage.idle_frames.saturating_add(1);
                if stage.idle_frames > PRE_UI_IDLE_RECLAIM_FRAMES {
                    teardown_pre_ui_target(commands, stage, images.as_deref_mut());
                } else {
                    if let Some(camera) = stage.camera {
                        if let Ok((mut cam, _)) = pre_ui_cams.get_mut(camera) {
                            if cam.is_active {
                                cam.is_active = false;
                            }
                        }
                    }
                    if let Some(target) = &stage.target {
                        if let Ok((mut vis, _)) = pre_ui_ui.get_mut(target.ui_node) {
                            if *vis != Visibility::Hidden {
                                *vis = Visibility::Hidden;
                            }
                        }
                    }
                }
            }
        }
    } else if let Some(old) = state.pre_ui.take() {
        teardown_pre_ui(commands, old, images.as_deref_mut());
    }
}

#[cfg(test)]
mod reclaim_tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn run_pre_ui(
        mut state: ResMut<CameraOverlayState>,
        mut commands: Commands,
        mut pre_ui_cams: PreUiCams,
        mut overlay_nodes: OverlayNodes,
        mut pre_ui_ui: PreUiUiNodes,
        mut images: Option<ResMut<Assets<Image>>>,
    ) {
        sync_pre_ui_stage(
            true,
            false,
            overlay_projection(None),
            UVec2::new(1280, 720),
            &mut state,
            &mut commands,
            &mut pre_ui_cams,
            &mut overlay_nodes,
            &mut pre_ui_ui,
            images.as_deref_mut(),
        );
    }

    #[test]
    fn pre_ui_hidden_holder_reclaims_after_idle_and_respawns_on_visible_mesh() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Image>>()
            .add_systems(Update, run_pre_ui);
        install(&mut app);

        app.update();
        let scene_root = app
            .world_mut()
            .query_filtered::<Entity, With<CameraOverlaySceneRoot>>()
            .single(app.world())
            .unwrap();

        let hidden_holder = app
            .world_mut()
            .spawn((
                Name::new("HiddenOverlayHolder"),
                Transform::IDENTITY,
                Visibility::Hidden,
                ChildOf(scene_root),
            ))
            .id();
        let _hidden_mesh = app
            .world_mut()
            .spawn((
                Name::new("HiddenOverlayMesh"),
                Mesh3d::default(),
                Transform::IDENTITY,
                Visibility::Inherited,
                ChildOf(hidden_holder),
            ))
            .id();

        app.update();
        assert!(
            !app.world_mut()
                .query::<(&Camera, &CameraOverlayPreUiCamera)>()
                .single(app.world())
                .unwrap()
                .0
                .is_active,
            "hidden Mesh3d subtree must keep PreUI camera inactive"
        );

        for _ in 0..=PRE_UI_IDLE_RECLAIM_FRAMES {
            app.update();
        }
        assert_eq!(
            app.world_mut()
                .query::<&CameraOverlayPreUiCamera>()
                .iter(app.world())
                .count(),
            0,
            "idle PreUI camera must be reclaimed after PRE_UI_IDLE_RECLAIM_FRAMES"
        );
        assert_eq!(
            app.world().resource::<Assets<Image>>().len(),
            0,
            "idle PreUI target image must be reclaimed"
        );
        assert!(
            app.world().get_entity(hidden_holder).is_ok(),
            "attached overlay holders must survive camera reclaim"
        );

        // Unhiding the holder must re-spawn and activate PreUI on the exact same frame.
        *app.world_mut().get_mut::<Visibility>(hidden_holder).unwrap() = Visibility::Inherited;
        app.update();
        {
            let (cam, transmission, _) = app
                .world_mut()
                .query::<(&Camera, &ScreenSpaceTransmission, &CameraOverlayPreUiCamera)>()
                .single(app.world())
                .unwrap();
            assert!(cam.is_active, "visible Mesh3d must immediately activate PreUI camera");
            assert_eq!(transmission.steps, 0, "PreUI camera must opt out of transmission");
        }
        assert_eq!(app.world().resource::<Assets<Image>>().len(), 1);
    }
}
