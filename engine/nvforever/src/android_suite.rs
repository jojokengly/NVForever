//! Automated Android PR playtest suite pass runner (`--android-suite <config.json>`).
//! Runs one deterministic measurement/capture pass in `:game`, locks the pass's
//! graphics/overlay/frame-pace settings against `NVForever.ini`, captures a PNG
//! screenshot with the performance overlay visible, computes frame-time percentiles
//! (median FPS, avg ms, p95/p99 ms, 1% low FPS) and hardware telemetry averages,
//! and writes a JSON result before exiting cleanly.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::core_pipeline::core_3d::{
    main_pass_store_ops, DiscardUnusedMainPassAttachments, Opaque3d, PreserveMainPassAttachments,
    Transparent3d,
};
use bevy::core_pipeline::oit::OrderIndependentTransparencySettings;
use bevy::core_pipeline::prepass::{DepthPrepass, ViewPrepassTextures};
use bevy::light::ShadowFilteringMethod;
use bevy::pbr::{MeshMaterial3d, ScreenSpaceTransmission, Transmissive3d, ViewTransmissionTexture};
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::gpu_readback::{ReadbackComplete, ReadbackOnce};
use bevy::render::render_phase::{ViewBinnedRenderPhases, ViewSortedRenderPhases};
use bevy::render::render_resource::{
    CachedPipelineState, PipelineCache, PipelineDescriptor,
};
use bevy::render::renderer::{RenderAdapter, RenderAdapterInfo, RenderDevice};
use bevy::render::view::screenshot::{save_to_disk, Screenshot, ScreenshotCaptured};
use bevy::render::view::{ExtractedView, ViewDepthStencilTexture, ViewTarget};
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::window::PrimaryWindow;
use serde::{Deserialize, Serialize};

use crate::fly::WorldCamera;
use crate::fsr::FsrSupport;
use crate::frame_pace::{DisplaySync, FramePace};
use crate::graphics::Graphics;
use crate::lod::LodState;
use crate::memory_budget::MemoryBudget;
use crate::perf_overlay::{self, FpsCounter, Low, Rows, TouchHudObstacles};
use crate::pipeline_prewarm::{
    PrewarmPending, ANDROID_PREWARM_MAX_IN_FLIGHT, ANDROID_PREWARM_SLICE,
};
use crate::reflection::{ReflectionCamera, WATER_LAYER};
use crate::upscaler::{self, DrawnUpscale, UpscaleDrawn, UpscalerStatus};
use crate::water::{WaterCache, WaterMaterial};
use crate::world::{
    LateMeshes, Streamer, ANDROID_COVERED_UPLOAD_BYTES_PER_FRAME, ANDROID_LATE_MESH_MARKS_PER_FRAME,
};

const WORLD_WAIT_TIMEOUT_SECS: f32 = 90.0;
const SCREENSHOT_SETTLE_TIMEOUT_SECS: f32 = 5.0;
const TELEMETRY_SAMPLE_INTERVAL_SECS: f32 = 0.5;
/// Clean GPU/frame drain frames before exiting a pass so scene transitions never stack GPU work [#7981].
const EXIT_DRAIN_FRAMES: u8 = 10;
const EXIT_DRAIN_MIN_SECS: f32 = 0.30;

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct SuitePassConfig {
    pub id: String,
    pub title: String,
    pub pr: String,
    pub warmup_secs: f32,
    pub measure_secs: f32,
    pub screenshot: Option<PathBuf>,
    pub shadow_filter: String,
    pub frame_cap: u32,
    pub vsync: bool,
    pub overlay_mode: String,
    #[serde(default = "default_true")]
    pub tbdr_discard: bool,
    pub result_json: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct FrameStats {
    pub frames: usize,
    pub measured_duration_secs: f64,
    pub avg_fps: f64,
    pub median_fps: f64,
    pub one_percent_low_fps: f64,
    pub avg_ms: f64,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub min_ms: f64,
    pub max_ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SuitePassResult {
    pub id: String,
    pub title: String,
    pub pr: String,
    pub status: String,
    pub error: Option<String>,
    pub adapter_name: Option<String>,
    pub adapter_backend: Option<String>,
    pub adapter_driver: Option<String>,
    pub adapter_driver_info: Option<String>,
    pub memory_budget_line: Option<String>,
    pub requested_upscaler: String,
    pub effective_upscaler: String,
    pub drawn_upscaler: String,
    pub render_size: Option<[u32; 2]>,
    pub output_size: Option<[u32; 2]>,
    pub shadow_filter: String,
    pub frame_cap: u32,
    pub vsync: bool,
    pub tbdr_discard: bool,
    pub warmup_secs: f32,
    pub measure_secs: f32,
    #[serde(flatten)]
    pub stats: FrameStats,
    pub cpu_pct_avg: Option<f64>,
    pub game_cores_avg: Option<f64>,
    pub gpu_pct_avg: Option<f64>,
    pub gpu_scope: String,
    pub ram_process_mb: Option<u64>,
    pub ram_share_pct: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_budget_mb: Option<u64>,
    pub vram_capacity_mb: Option<u64>,
    pub screenshot_path: Option<String>,
    pub screenshot_saved: bool,
    pub overlay_rows_snapshot: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tdr_slice_diag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlay_diag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub water_diag: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct WaterRenderDiag {
    transmissive_items: usize,
    opaque_items: usize,
    transparent_items: usize,
    has_transmission_comp: bool,
    has_transmission_tex: bool,
    has_prepass_depth: bool,
    has_msaa: bool,
    has_tbdr_discard: bool,
    has_oit: bool,
    depth_shared: bool,
    has_resolve_target: bool,
    msaa_color_shared: bool,
    preserve_depth: bool,
    preserve_msaa_color: bool,
    depth_usage: String,
    depth_load_op: String,
    depth_store_op_estimated: String,
    msaa_store_op_estimated: String,
    gpu_preprocessing_mode: String,
    water_pipelines_ok: usize,
    water_pipelines_queued: usize,
    water_pipelines_creating: usize,
    water_pipelines_err: usize,
    first_pipeline_err: Option<String>,
    downlevel_flags: String,
    max_storage_per_stage: u32,
}

#[derive(Resource, Clone, Default)]
struct WaterDiagShared(Arc<Mutex<WaterRenderDiag>>);

#[derive(Resource, Clone)]
struct LoadedConfig(SuitePassConfig);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    WaitingForWorld,
    Warmup,
    Measure,
    WaitingForScreenshot,
    Cooldown,
    Done,
}

#[derive(Resource)]
struct SuiteState {
    phase: Phase,
    phase_elapsed: f32,
    cooldown_frames: u8,
    pending_error: Option<String>,
    pending_exit: AppExit,
    telemetry_timer: f32,
    frame_times_ms: Vec<f32>,
    cpu_samples: Vec<f32>,
    cores_samples: Vec<f32>,
    gpu_samples: Vec<f32>,
    gpu_game_only: Option<bool>,
    ram_mb_last: Option<u64>,
    ram_share_last: Option<f64>,
    vram_mb_last: Option<(u64, u64)>,
    vram_cap_last: Option<u64>,
    overlay_snapshot: Vec<String>,
    screenshot_triggered: bool,
    screenshot_captured: bool,
    water_readback_triggered: bool,
    water_diag_logged: bool,
    water_readback_summary: Option<String>,
    water_diag_summary: Option<String>,
}

impl SuiteState {
    fn enter_cooldown(&mut self, error: Option<String>, exit: AppExit) {
        self.phase = Phase::Cooldown;
        self.phase_elapsed = 0.0;
        self.cooldown_frames = 0;
        self.pending_error = error;
        self.pending_exit = exit;
    }

    fn cooldown_ready(&mut self, dt_safe: f32) -> bool {
        self.phase_elapsed += dt_safe;
        self.cooldown_frames = self.cooldown_frames.saturating_add(1);
        self.cooldown_frames >= EXIT_DRAIN_FRAMES && self.phase_elapsed >= EXIT_DRAIN_MIN_SECS
    }
}

impl Default for SuiteState {
    fn default() -> Self {
        Self {
            phase: Phase::WaitingForWorld,
            phase_elapsed: 0.0,
            cooldown_frames: 0,
            pending_error: None,
            pending_exit: AppExit::Success,
            telemetry_timer: 0.0,
            frame_times_ms: Vec::with_capacity(1024),
            cpu_samples: Vec::new(),
            cores_samples: Vec::new(),
            gpu_samples: Vec::new(),
            gpu_game_only: None,
            ram_mb_last: None,
            ram_share_last: None,
            vram_mb_last: None,
            vram_cap_last: None,
            overlay_snapshot: Vec::new(),
            screenshot_triggered: false,
            screenshot_captured: false,
            water_readback_triggered: false,
            water_diag_logged: false,
            water_readback_summary: None,
            water_diag_summary: None,
        }
    }
}

static CACHED_CONFIG: OnceLock<(PathBuf, Result<SuitePassConfig, String>)> = OnceLock::new();

fn read_config(path: &Path) -> Result<SuitePassConfig, String> {
    let (_, result) = CACHED_CONFIG.get_or_init(|| {
        let res = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read suite config {}: {e}", path.display()))
            .and_then(|raw| {
                serde_json::from_str::<SuitePassConfig>(&raw)
                    .map_err(|e| format!("invalid suite config {}: {e}", path.display()))
            });
        (path.to_path_buf(), res)
    });
    result.clone()
}

/// Whether `--android-suite` asks for VSync off (`PresentMode::AutoNoVsync`) before window creation.
pub(crate) fn is_no_vsync(path: Option<&Path>) -> bool {
    let Some(path) = path else { return false };
    read_config(path).is_ok_and(|cfg| !cfg.vsync)
}

/// Optional `#5101` TBDR attachment discard override from `--android-suite` config JSON.
pub(crate) fn tbdr_discard(path: Option<&Path>) -> Option<bool> {
    let path = path?;
    read_config(path).ok().map(|cfg| cfg.tbdr_discard)
}

pub(crate) struct AndroidSuitePlugin(pub PathBuf);

impl Plugin for AndroidSuitePlugin {
    fn build(&self, app: &mut App) {
        match read_config(&self.0) {
            Ok(cfg) => {
                let shared = WaterDiagShared::default();
                app.insert_resource(LoadedConfig(cfg))
                    .insert_resource(shared.clone())
                    .init_resource::<SuiteState>()
                    .add_systems(
                        PostStartup,
                        apply_pass_settings.after(nvf_play::settings::apply_stored),
                    )
                    .add_systems(Update, (enforce_pass_settings, tick).chain());
                // Capture runtime main_pass_store_ops + GpuPreprocessingMode on ALL passes
                // (emits one startup diagnostic line per pass and feeds Probe C on water passes).
                if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
                    render_app
                        .insert_resource(shared)
                        .add_systems(
                            Render,
                            capture_water_render_diag.in_set(RenderSystems::Cleanup),
                        );
                }
            }
            Err(err) => {
                error!("android-suite: {err}");
                app.add_systems(Update, |mut commands: Commands| {
                    commands.write_message(AppExit::error());
                });
            }
        }
    }
}

fn is_water_pass(cfg: &SuitePassConfig) -> bool {
    cfg.id.contains("water") || cfg.pr == "#7983"
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn capture_water_render_diag(
    shared: Res<WaterDiagShared>,
    views: Query<(
        Entity,
        &ExtractedView,
        &ExtractedCamera,
        Has<ScreenSpaceTransmission>,
        Option<&ViewTransmissionTexture>,
        Option<&ViewPrepassTextures>,
        Option<&ViewTarget>,
        Option<&ViewDepthStencilTexture>,
        Has<Msaa>,
        Has<OrderIndependentTransparencySettings>,
        Has<DiscardUnusedMainPassAttachments>,
        Option<&PreserveMainPassAttachments>,
    )>,
    depth_textures: Query<(Entity, &ViewDepthStencilTexture)>,
    view_targets: Query<(Entity, &ViewTarget)>,
    transmissive_phases: Option<Res<ViewSortedRenderPhases<Transmissive3d>>>,
    opaque_phases: Option<Res<ViewBinnedRenderPhases<Opaque3d>>>,
    transparent_phases: Option<Res<ViewSortedRenderPhases<Transparent3d>>>,
    pipeline_cache: Option<Res<PipelineCache>>,
    gpu_preprocessing: Option<Res<bevy::render::batching::gpu_preprocessing::GpuPreprocessingSupport>>,
    adapter: Option<Res<RenderAdapter>>,
    device: Option<Res<RenderDevice>>,
    mut startup_logged: Local<bool>,
) {
    let gpu_preprocessing_mode = gpu_preprocessing
        .as_ref()
        .map_or("none", |s| {
            use bevy::render::batching::gpu_preprocessing::GpuPreprocessingMode;
            match s.max_supported_mode {
                GpuPreprocessingMode::None => "None",
                GpuPreprocessingMode::PreprocessingOnly => "PreprocessingOnly",
                GpuPreprocessingMode::Culling => "Culling",
            }
        })
        .to_string();
    let mut diag = WaterRenderDiag {
        downlevel_flags: adapter.as_ref().map_or_else(
            || "none".into(),
            |a| format!("{:?}", a.get_downlevel_capabilities().flags),
        ),
        max_storage_per_stage: device
            .as_ref()
            .map_or(0, |d| d.limits().max_storage_buffers_per_shader_stage),
        depth_usage: "none".into(),
        depth_load_op: "none".into(),
        depth_store_op_estimated: "none".into(),
        msaa_store_op_estimated: "none".into(),
        gpu_preprocessing_mode,
        ..Default::default()
    };

    if let Some((
        view_entity,
        view,
        _cam,
        has_tx_comp,
        tx_tex,
        prepass_tex,
        target,
        depth_tex,
        has_msaa,
        has_oit,
        has_tbdr,
        preserve,
    )) = views.iter().find(|(_, _, cam, ..)| cam.order == 0)
    {
        let preserve_flags = preserve.copied().unwrap_or_default();
        diag.has_transmission_comp = has_tx_comp;
        diag.has_transmission_tex = tx_tex.is_some();
        diag.has_prepass_depth = prepass_tex.is_some_and(|t| t.depth.is_some());
        diag.has_msaa = has_msaa;
        diag.has_oit = has_oit;
        diag.has_tbdr_discard = has_tbdr;
        diag.preserve_depth = preserve_flags.depth;
        diag.preserve_msaa_color = preserve_flags.msaa_color;

        let has_resolve_target = target.is_some_and(|t| t.get_color_attachment().resolve_target.is_some());
        let msaa_color_shared = has_tbdr
            && target.and_then(|t| t.sampled_main_texture()).is_some_and(|sampled| {
                view_targets.iter().any(|(entity, other)| {
                    entity != view_entity
                        && other
                            .sampled_main_texture()
                            .is_some_and(|other| other.id() == sampled.id())
                })
            });
        diag.has_resolve_target = has_resolve_target;
        diag.msaa_color_shared = msaa_color_shared;

        if let Some(depth) = depth_tex {
            let depth_texture = depth.texture();
            let usage = depth_texture.usage();
            let depth_shared = has_tbdr
                && depth_textures.iter().any(|(entity, other)| {
                    entity != view_entity && other.texture().id() == depth_texture.id()
                });
            diag.depth_shared = depth_shared;
            diag.depth_usage = format!("{usage:?}");
            let (d_op, c_op) = main_pass_store_ops(
                has_tbdr,
                has_oit,
                usage,
                depth_shared,
                has_resolve_target,
                msaa_color_shared,
                preserve_flags,
            );
            let att = depth.get_attachment(d_op);
            diag.depth_load_op = att
                .depth_ops
                .map_or_else(|| "none".into(), |o| format!("{:?}", o.load));
            diag.depth_store_op_estimated = format!("{d_op:?}");
            diag.msaa_store_op_estimated = format!("{c_op:?}");
            if !*startup_logged {
                *startup_logged = true;
                info!(
                    "android-v4.2-startup: main_pass_store_ops=({:?}, {:?}) depth_usage={:?} tbdr_discard={} preserve=({},{}) gpu_preprocessing={}",
                    d_op,
                    c_op,
                    usage,
                    has_tbdr,
                    preserve_flags.depth,
                    preserve_flags.msaa_color,
                    diag.gpu_preprocessing_mode,
                );
            }
        }
        if let Some(phases) = transmissive_phases.as_ref() {
            diag.transmissive_items = phases
                .get(&view.retained_view_entity)
                .map_or(0, |p| p.items.len());
        }
        if let Some(phases) = opaque_phases.as_ref() {
            diag.opaque_items = phases
                .get(&view.retained_view_entity)
                .map_or(0, |p| p.multidrawable_meshes.len() + p.batchable_meshes.len() + p.unbatchable_meshes.len());
        }
        if let Some(phases) = transparent_phases.as_ref() {
            diag.transparent_items = phases
                .get(&view.retained_view_entity)
                .map_or(0, |p| p.items.len());
        }
    }

    if let Some(cache) = pipeline_cache.as_ref() {
        for p in cache.pipelines() {
            let is_water = match &p.descriptor {
                PipelineDescriptor::RenderPipelineDescriptor(r) => r
                    .fragment
                    .as_ref()
                    .and_then(|f| f.shader.path())
                    .is_some_and(|path| path.path().to_string_lossy().contains("water")),
                _ => false,
            };
            if !is_water {
                continue;
            }
            match &p.state {
                CachedPipelineState::Ok(_) => diag.water_pipelines_ok += 1,
                CachedPipelineState::Queued => diag.water_pipelines_queued += 1,
                CachedPipelineState::Creating(_) => diag.water_pipelines_creating += 1,
                CachedPipelineState::Err(err) => {
                    diag.water_pipelines_err += 1;
                    if diag.first_pipeline_err.is_none() {
                        diag.first_pipeline_err = Some(format!("{err}"));
                    }
                }
            }
        }
    }

    if let Ok(mut guard) = shared.0.lock() {
        *guard = diag;
    }
}

fn trigger_water_readback(world: &mut World) {
    let Some(counter) = world
        .get_resource::<WaterCache>()
        .and_then(|c| c.seen_counter().cloned())
    else {
        info!("android-suite-water: seen_counter=None (no WaterMaterial built yet)");
        return;
    };
    world
        .commands()
        .spawn((Name::new("Suite water pixel readback"), ReadbackOnce::buffer(counter)))
        .observe(|ev: On<ReadbackComplete>, mut st: ResMut<SuiteState>| {
            let bytes = ev.data.as_slice();
            let msg = if bytes.len() >= 16 {
                let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                let gen = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
                let frame = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
                let time = f32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
                format!("count={count} gen={gen} frame={frame} time={time:.2}")
            } else {
                format!("short_len={}", bytes.len())
            };
            info!("android-suite-water: seen_readback {msg}");
            st.water_readback_summary = Some(msg);
        });
}

struct WaterMainDiag {
    cache_mats: usize,
    asset_mats: usize,
    mirror_active_mats: usize,
    sky_fallback_mats: usize,
    reflection_cam_active: bool,
    has_seen_buf: bool,
    water_entities: usize,
    inherited_visible_entities: usize,
    view_visible_entities: usize,
    water_layer_entities: usize,
    nearest_summary: String,
    cam_summary: String,
}

fn format_water_diag(
    id: &str,
    main: &WaterMainDiag,
    render: &WaterRenderDiag,
    readback: Option<&str>,
) -> String {
    format!(
        "{id}: ProbeA[entities={} inherited_vis={} frustum_vis={} water_layer={} nearest=({}) cam=({})] ProbeB[cache_mats={} asset_mats={} mirror_active={} sky_fallback={} refl_cam_active={} has_seen={} pipelines_ok/q/c/err={}/{}/{}/{} err={:?} tx_comp={} tbdr_discard={} preserve_depth={} preserve_msaa={}] ProbeC[tx_draws={} opaque_bins={} transparent_draws={} prepass_depth={} tx_tex={} msaa={} oit={} depth_shared={} resolve_target={} msaa_shared={} depth_usage={} depth_load={} store_ops_estimated=({},{}) gpu_preprocessing={} downlevel={} max_sb={} readback=({})]",
        main.water_entities,
        main.inherited_visible_entities,
        main.view_visible_entities,
        main.water_layer_entities,
        main.nearest_summary,
        main.cam_summary,
        main.cache_mats,
        main.asset_mats,
        main.mirror_active_mats,
        main.sky_fallback_mats,
        main.reflection_cam_active,
        main.has_seen_buf,
        render.water_pipelines_ok,
        render.water_pipelines_queued,
        render.water_pipelines_creating,
        render.water_pipelines_err,
        render.first_pipeline_err,
        render.has_transmission_comp,
        render.has_tbdr_discard,
        render.preserve_depth,
        render.preserve_msaa_color,
        render.transmissive_items,
        render.opaque_items,
        render.transparent_items,
        render.has_prepass_depth,
        render.has_transmission_tex,
        render.has_msaa,
        render.has_oit,
        render.depth_shared,
        render.has_resolve_target,
        render.msaa_color_shared,
        render.depth_usage,
        render.depth_load_op,
        render.depth_store_op_estimated,
        render.msaa_store_op_estimated,
        render.gpu_preprocessing_mode,
        render.downlevel_flags,
        render.max_storage_per_stage,
        readback.unwrap_or("pending"),
    )
}

fn collect_water_diag(world: &mut World, cfg: &SuitePassConfig, state: &SuiteState) -> String {
    let (cache_mats, has_seen_buf) = world
        .get_resource::<WaterCache>()
        .map_or((0, false), |c| (c.len(), c.seen_counter().is_some()));

    let (asset_mats, mirror_active_mats, sky_fallback_mats) = world
        .get_resource::<Assets<WaterMaterial>>()
        .map_or((0, 0, 0), |assets| {
            let mut total = 0usize;
            let mut mirror = 0usize;
            let mut fallback = 0usize;
            for (_, mat) in assets.iter() {
                total += 1;
                if mat.params.reflection_plane.w > 0.5 {
                    mirror += 1;
                } else {
                    fallback += 1;
                }
            }
            (total, mirror, fallback)
        });

    let reflection_cam_active = {
        let mut q = world.query_filtered::<&Camera, With<ReflectionCamera>>();
        q.iter(world).any(|c| c.is_active)
    };

    let gfx = world.get_resource::<Graphics>();
    let water_fx = gfx.is_some_and(|g| g.water_effects);
    let water_refl = gfx.is_some_and(|g| g.water_reflections);

    let (cam_pos, cam_summary) = {
        let mut q = world.query_filtered::<(
            &Camera,
            &GlobalTransform,
            Option<&ScreenSpaceTransmission>,
            Has<DepthPrepass>,
            Option<&Msaa>,
            Option<&RenderLayers>,
            Has<DiscardUnusedMainPassAttachments>,
        ), WorldCamera>();
        if let Some((cam, gt, tx, prepass, msaa, layers, tbdr)) = q.iter(world).next() {
            let p = gt.translation();
            let has_water_layer = layers.is_some_and(|l| l.intersects(&RenderLayers::layer(WATER_LAYER)));
            (
                Some(p),
                format!(
                    "pos=({:.1},{:.1},{:.1}) active={} water_layer={} tx_steps={:?} prepass={} msaa={:?} tbdr={} fx={} refl={}",
                    p.x,
                    p.y,
                    p.z,
                    cam.is_active,
                    has_water_layer,
                    tx.map(|t| t.steps),
                    prepass,
                    msaa,
                    tbdr,
                    water_fx,
                    water_refl,
                ),
            )
        } else {
            (None, format!("none fx={water_fx} refl={water_refl}"))
        }
    };

    let (
        water_entities,
        inherited_visible_entities,
        view_visible_entities,
        water_layer_entities,
        nearest_summary,
    ) = {
        let mut q = world.query::<(
            &MeshMaterial3d<WaterMaterial>,
            Option<&Aabb>,
            Option<&GlobalTransform>,
            Option<&InheritedVisibility>,
            Option<&ViewVisibility>,
            Option<&RenderLayers>,
        )>();
        let mut total = 0usize;
        let mut inh_vis = 0usize;
        let mut view_vis = 0usize;
        let mut layer_hits = 0usize;
        let mut nearest: Option<(f32, Vec3, Option<Vec3>)> = None;
        for (_, aabb, gt, iv, vv, layers) in q.iter(world) {
            total += 1;
            if iv.is_some_and(|v| v.get()) {
                inh_vis += 1;
            }
            if vv.is_some_and(|v| v.get()) {
                view_vis += 1;
            }
            if layers.is_some_and(|l| l.intersects(&RenderLayers::layer(WATER_LAYER))) {
                layer_hits += 1;
            }
            if let (Some(cp), Some(gt)) = (cam_pos, gt) {
                let pos = gt.translation();
                let dist = cp.distance(pos);
                let half = aabb.map(|b| Vec3::from(b.half_extents));
                if nearest.is_none_or(|(d, _, _)| dist < d) {
                    nearest = Some((dist, pos, half));
                }
            }
        }
        let nearest_str = match nearest {
            Some((dist, pos, Some(half))) => format!(
                "dist={dist:.1} pos=({:.1},{:.1},{:.1}) half=({:.1},{:.1},{:.1})",
                pos.x, pos.y, pos.z, half.x, half.y, half.z
            ),
            Some((dist, pos, None)) => format!("dist={dist:.1} pos=({:.1},{:.1},{:.1}) half=none", pos.x, pos.y, pos.z),
            None => "none".into(),
        };
        (total, inh_vis, view_vis, layer_hits, nearest_str)
    };

    let render = world
        .get_resource::<WaterDiagShared>()
        .and_then(|s| s.0.lock().ok().map(|g| g.clone()))
        .unwrap_or_default();

    let main_diag = WaterMainDiag {
        cache_mats,
        asset_mats,
        mirror_active_mats,
        sky_fallback_mats,
        reflection_cam_active,
        has_seen_buf,
        water_entities,
        inherited_visible_entities,
        view_visible_entities,
        water_layer_entities,
        nearest_summary,
        cam_summary,
    };

    format_water_diag(
        &cfg.id,
        &main_diag,
        &render,
        state.water_readback_summary.as_deref(),
    )
}

fn collect_tdr_slice_diag(world: &World) -> String {
    let late = world.get_resource::<LateMeshes>();
    let prewarm_pending = world.get_resource::<PrewarmPending>().is_some_and(|p| p.0);
    match late {
        Some(l) => format!(
            "late_meshes[waiting={} peak_waiting={} peak_per_frame={} cap={} deferred_frames={} total_marked={}] upload_cap_mb={} prewarm_slice={}/{} prewarm_pending={}",
            l.waiting_len(),
            l.peak_waiting(),
            l.peak_marked_in_frame(),
            ANDROID_LATE_MESH_MARKS_PER_FRAME,
            l.deferred_frames(),
            l.total_marked(),
            ANDROID_COVERED_UPLOAD_BYTES_PER_FRAME >> 20,
            ANDROID_PREWARM_SLICE,
            ANDROID_PREWARM_MAX_IN_FLIGHT,
            prewarm_pending,
        ),
        None => format!(
            "late_meshes=none upload_cap_mb={} late_cap={} prewarm_slice={}/{} prewarm_pending={}",
            ANDROID_COVERED_UPLOAD_BYTES_PER_FRAME >> 20,
            ANDROID_LATE_MESH_MARKS_PER_FRAME,
            ANDROID_PREWARM_SLICE,
            ANDROID_PREWARM_MAX_IN_FLIGHT,
            prewarm_pending,
        ),
    }
}

fn collect_overlay_diag(world: &World) -> String {
    match world.get_resource::<TouchHudObstacles>() {
        Some(obs) => {
            let top_right_max_y = obs
                .rects
                .iter()
                .filter(|r| obs.window_size.x > 0.0 && r.max.x >= obs.window_size.x * 0.55 && r.min.y <= obs.window_size.y * 0.45)
                .map(|r| r.max.y)
                .fold(0.0_f32, f32::max);
            format!(
                "window={:.0}x{:.0} obstacles={} top_right_reserved_bottom_px={:.1}",
                obs.window_size.x,
                obs.window_size.y,
                obs.rects.len(),
                top_right_max_y,
            )
        }
        None => "obstacles=none".into(),
    }
}

fn overlay_rows_for(mode: &str) -> Rows {
    if mode.eq_ignore_ascii_case("minimal") {
        Rows {
            fps: true,
            graph: false,
            split: false,
            cpu: false,
            gpu: false,
            vram: false,
            ram: false,
            loaded: false,
            upscale: true,
            version: true,
            low: Low::OnePercent,
        }
    } else {
        Rows {
            fps: true,
            graph: false,
            split: false,
            cpu: true,
            gpu: true,
            vram: true,
            ram: true,
            loaded: false,
            upscale: true,
            version: true,
            low: Low::OnePercent,
        }
    }
}

fn parse_shadow_filter(name: &str) -> ShadowFilteringMethod {
    if name.eq_ignore_ascii_case("hardware2x2") || name.eq_ignore_ascii_case("fast") {
        ShadowFilteringMethod::Hardware2x2
    } else {
        ShadowFilteringMethod::Gaussian
    }
}

fn apply_pass_settings(world: &mut World) {
    let cfg = world.resource::<LoadedConfig>().0.clone();
    enforce_on_world(world, &cfg);
    info!(
        "android-suite: pass {} ({}) configured (shadow={}, cap={}, vsync={}, overlay={})",
        cfg.id, cfg.pr, cfg.shadow_filter, cfg.frame_cap, cfg.vsync, cfg.overlay_mode
    );
}

fn enforce_pass_settings(world: &mut World) {
    let cfg = world.resource::<LoadedConfig>().0.clone();
    enforce_on_world(world, &cfg);
}

fn enforce_on_world(world: &mut World, cfg: &SuitePassConfig) {
    crate::mobile_performance::disable_thermal(world);
    let desired_rows = overlay_rows_for(&cfg.overlay_mode);
    if let Some(mut counter) = world.get_resource_mut::<FpsCounter>() {
        if !counter.show || counter.rows != desired_rows {
            counter.show = true;
            counter.rows = desired_rows;
        }
    }
    let desired_sync = if cfg.vsync {
        DisplaySync::Vsync
    } else {
        DisplaySync::Off
    };
    if let Some(mut pace) = world.get_resource_mut::<FramePace>() {
        if pace.sync != desired_sync || pace.cap != cfg.frame_cap {
            pace.sync = desired_sync;
            pace.cap = cfg.frame_cap;
        }
    }
    let desired_shadow = parse_shadow_filter(&cfg.shadow_filter);
    if let Some(mut graphics) = world.get_resource_mut::<Graphics>() {
        if graphics.shadow_filter != desired_shadow {
            graphics.shadow_filter = desired_shadow;
        }
    }
}

fn sample_telemetry(world: &mut World, state: &mut SuiteState, rows: &Rows) {
    if let Some(r) = perf_overlay::last_readings(world) {
        if let Some(cpu) = r.cpu {
            if cpu.is_finite() {
                state.cpu_samples.push(cpu);
            }
        }
        if let Some(cores) = r.game_cores {
            if cores.is_finite() {
                state.cores_samples.push(cores);
            }
        }
        if let Some(gpu) = r.gpu {
            if gpu.is_finite() {
                state.gpu_samples.push(gpu);
                state.gpu_game_only = Some(r.gpu_game);
            }
        }
        if r.game_ram_mb.is_some() {
            state.ram_mb_last = r.game_ram_mb;
        }
        if r.ram_share.is_some() {
            state.ram_share_last = r.ram_share;
        }
        if r.vram_mb.is_some() {
            state.vram_mb_last = r.vram_mb;
        }
        if r.vram_capacity_mb.is_some() {
            state.vram_cap_last = r.vram_capacity_mb;
        }
        state.overlay_snapshot = perf_overlay::snapshot_rows(&r, rows);
    }
}

fn tick(world: &mut World) {
    let cfg = world.resource::<LoadedConfig>().0.clone();
    let dt = world.resource::<Time<Real>>().delta_secs();
    let dt_safe = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };

    let mut state = world.remove_resource::<SuiteState>().expect("SuiteState present");
    state.phase_elapsed += dt_safe;

    match state.phase {
        Phase::WaitingForWorld => {
            let world_ready = {
                let streamer = world.get_resource::<Streamer>();
                let lod = world.get_resource::<LodState>();
                let cover = world.get_resource::<nvf_play::loading::Loading>();
                let cells_ok = streamer.is_some_and(|s| {
                    let side = (2 * s.radius + 1) as usize;
                    let want = if s.interior.is_some() { 1 } else { side * side };
                    s.loaded.len() >= want && s.settled
                });
                let lod_ok = lod.is_none_or(|l| l.gen_pending() == 0);
                let cover_ok = cover.is_none_or(|c| !c.starting());
                cells_ok && lod_ok && cover_ok
            };
            if world_ready {
                info!("android-suite: {} world settled after {:.2}s; warming up for {:.1}s", cfg.id, state.phase_elapsed, cfg.warmup_secs);
                state.phase = Phase::Warmup;
                state.phase_elapsed = 0.0;
            } else if state.phase_elapsed >= WORLD_WAIT_TIMEOUT_SECS {
                let err = format!("world did not settle within {WORLD_WAIT_TIMEOUT_SECS}s");
                error!("android-suite: {} {err}; draining GPU before exit", cfg.id);
                state.enter_cooldown(Some(err), AppExit::error());
            }
        }
        Phase::Warmup => {
            if state.phase_elapsed >= cfg.warmup_secs.max(0.5) {
                info!("android-suite: {} warmup complete; measuring for {:.1}s", cfg.id, cfg.measure_secs);
                state.phase = Phase::Measure;
                state.phase_elapsed = 0.0;
                state.telemetry_timer = TELEMETRY_SAMPLE_INTERVAL_SECS;
            }
        }
        Phase::Measure => {
            if dt.is_finite() && dt > 0.0 {
                state.frame_times_ms.push(dt * 1000.0);
            }
            state.telemetry_timer += dt_safe;
            if state.telemetry_timer >= TELEMETRY_SAMPLE_INTERVAL_SECS {
                state.telemetry_timer = 0.0;
                let rows = overlay_rows_for(&cfg.overlay_mode);
                sample_telemetry(world, &mut state, &rows);
            }
            // Capture the screenshot ~0.75s into measurement so overlay rows have fresh live values.
            if !state.screenshot_triggered && state.phase_elapsed >= 0.75_f32.min(cfg.measure_secs * 0.5) {
                state.screenshot_triggered = true;
                if let Some(shot_path) = &cfg.screenshot {
                    if let Some(parent) = shot_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let path_for_obs = shot_path.clone();
                    world
                        .commands()
                        .spawn(Screenshot::primary_window())
                        .observe(save_to_disk(shot_path.clone()))
                        .observe(move |_ev: On<ScreenshotCaptured>, mut st: ResMut<SuiteState>| {
                            st.screenshot_captured = true;
                            info!("android-suite: screenshot captured -> {}", path_for_obs.display());
                        });
                } else {
                    state.screenshot_captured = true;
                }
            }
            if !state.water_readback_triggered && is_water_pass(&cfg) && state.phase_elapsed >= 0.4 {
                state.water_readback_triggered = true;
                trigger_water_readback(world);
            }
            if !state.water_diag_logged && is_water_pass(&cfg) && state.phase_elapsed >= 1.25_f32.min(cfg.measure_secs * 0.8) {
                state.water_diag_logged = true;
                let summary = collect_water_diag(world, &cfg, &state);
                info!("android-suite-water: {summary}");
                state.water_diag_summary = Some(summary);
            }
            if state.phase_elapsed >= cfg.measure_secs.max(0.5) {
                let rows = overlay_rows_for(&cfg.overlay_mode);
                sample_telemetry(world, &mut state, &rows);
                let disk_ready = cfg.screenshot.as_ref().is_none_or(|p| state.screenshot_captured && p.is_file());
                if disk_ready {
                    state.enter_cooldown(None, AppExit::Success);
                } else {
                    state.phase = Phase::WaitingForScreenshot;
                    state.phase_elapsed = 0.0;
                }
            }
        }
        Phase::WaitingForScreenshot => {
            let disk_ready = cfg.screenshot.as_ref().is_none_or(|p| state.screenshot_captured && p.is_file());
            if disk_ready || state.phase_elapsed >= SCREENSHOT_SETTLE_TIMEOUT_SECS {
                if !disk_ready {
                    warn!("android-suite: {} screenshot file did not appear on disk within {}s", cfg.id, SCREENSHOT_SETTLE_TIMEOUT_SECS);
                }
                state.enter_cooldown(None, AppExit::Success);
            }
        }
        Phase::Cooldown => {
            // `phase_elapsed` was already incremented at the top of `tick`; pass 0.0 so we don't double-count.
            if state.cooldown_ready(0.0) {
                let err = state.pending_error.clone();
                let exit = state.pending_exit.clone();
                finish_pass(world, &cfg, &state, err, exit);
                state.phase = Phase::Done;
            }
        }
        Phase::Done => {}
    }

    world.insert_resource(state);
}

fn finish_pass(world: &mut World, cfg: &SuitePassConfig, state: &SuiteState, error: Option<String>, exit: AppExit) {
    let stats = compute_frame_stats(&state.frame_times_ms);
    let tdr_slice_diag = Some(collect_tdr_slice_diag(world));
    let overlay_diag = Some(collect_overlay_diag(world));
    if let Some(ref d) = tdr_slice_diag {
        info!("android-suite-tdr: {}: {d}", cfg.id);
    }
    if let Some(ref d) = overlay_diag {
        info!("android-suite-overlay: {}: {d}", cfg.id);
    }
    let water_diag = if is_water_pass(cfg) {
        Some(
            state
                .water_diag_summary
                .clone()
                .unwrap_or_else(|| collect_water_diag(world, cfg, state)),
        )
    } else {
        None
    };
    let window_size = {
        let mut q = world.query_filtered::<&Window, With<PrimaryWindow>>();
        q.iter(world).next().map(Window::physical_size)
    };
    let adapter = world.get_resource::<RenderAdapterInfo>();
    let budget = world.get_resource::<MemoryBudget>();
    let graphics = world.get_resource::<Graphics>();
    let fsr_supported = world.get_resource::<FsrSupport>().is_some_and(|s| s.0);
    let upscaler_status = world.get_resource::<UpscalerStatus>();
    let drawn = world.get_resource::<UpscaleDrawn>().and_then(UpscaleDrawn::get);

    let requested = graphics.map(|g| g.upscaler).unwrap_or_default();
    let effective = upscaler::effective_temporal(requested, fsr_supported, upscaler_status);
    let (drawn_upscaler, render_size, output_size) = match drawn {
        Some(DrawnUpscale::Upscaled { choice, render, output }) => (
            choice.describe(),
            Some([render.x, render.y]),
            Some([output.x, output.y]),
        ),
        Some(DrawnUpscale::Native { choice, output }) => (
            format!("{} (native fallback)", choice.describe()),
            Some([output.x, output.y]),
            Some([output.x, output.y]),
        ),
        None => (
            effective.describe(),
            window_size.map(|s| [s.x, s.y]),
            window_size.map(|s| [s.x, s.y]),
        ),
    };

    let mean = |vals: &[f32]| -> Option<f64> {
        (!vals.is_empty()).then(|| vals.iter().map(|&v| f64::from(v)).sum::<f64>() / vals.len() as f64)
    };

    let gpu_scope = match (state.gpu_samples.is_empty(), state.gpu_game_only) {
        (true, _) => "unavailable",
        (false, Some(true)) => "game",
        (false, _) => "device",
    }
    .to_string();

    let vram_used_mb = state.vram_mb_last.map(|(u, _)| u).or_else(|| budget.and_then(|b| b.vram_use_mb.map(|(u, _)| u)));
    let vram_budget_mb = state.vram_mb_last.map(|(_, b)| b).or_else(|| budget.and_then(|b| b.vram_use_mb.map(|(_, bud)| bud))).or_else(|| budget.and_then(|b| b.vram_mb));
    let vram_capacity_mb = state.vram_cap_last.or_else(|| budget.and_then(|b| b.vram_capacity_mb));
    let ram_share_pct = state.ram_share_last.or_else(|| budget.and_then(|b| b.ram_share)).map(|s| s * 100.0);
    let screenshot_saved = cfg.screenshot.as_ref().is_some_and(|p| p.is_file());

    let result = SuitePassResult {
        id: cfg.id.clone(),
        title: cfg.title.clone(),
        pr: cfg.pr.clone(),
        status: if error.is_some() { "error".into() } else { "ok".into() },
        error,
        adapter_name: adapter.map(|a| a.name.clone()),
        adapter_backend: adapter.map(|a| format!("{:?}", a.backend)),
        adapter_driver: adapter.map(|a| a.driver.clone()),
        adapter_driver_info: adapter.map(|a| a.driver_info.clone()),
        memory_budget_line: budget.and_then(|b| b.startup_line.clone()),
        requested_upscaler: requested.describe(),
        effective_upscaler: effective.describe(),
        drawn_upscaler,
        render_size,
        output_size,
        shadow_filter: cfg.shadow_filter.clone(),
        frame_cap: cfg.frame_cap,
        vsync: cfg.vsync,
        tbdr_discard: cfg.tbdr_discard,
        warmup_secs: cfg.warmup_secs,
        measure_secs: cfg.measure_secs,
        stats: stats.clone(),
        cpu_pct_avg: mean(&state.cpu_samples),
        game_cores_avg: mean(&state.cores_samples),
        gpu_pct_avg: mean(&state.gpu_samples),
        gpu_scope,
        ram_process_mb: state.ram_mb_last,
        ram_share_pct,
        vram_used_mb,
        vram_budget_mb,
        vram_capacity_mb,
        screenshot_path: cfg.screenshot.as_ref().map(|p| p.display().to_string()),
        screenshot_saved,
        overlay_rows_snapshot: state.overlay_snapshot.clone(),
        tdr_slice_diag,
        overlay_diag,
        water_diag,
    };

    if let Some(parent) = cfg.result_json.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    match serde_json::to_string_pretty(&result) {
        Ok(json) => {
            if let Err(e) = std::fs::write(&cfg.result_json, json) {
                error!("android-suite: failed to write {}: {e}", cfg.result_json.display());
            }
        }
        Err(e) => error!("android-suite: failed to serialize result: {e}"),
    }
    info!(
        "android-suite: {} finished ({} frames, median {:.1} FPS / {:.2} ms, avg {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, 1% low {:.1} FPS, screenshot_saved={})",
        cfg.id,
        stats.frames,
        stats.median_fps,
        stats.median_ms,
        stats.avg_ms,
        stats.p95_ms,
        stats.p99_ms,
        stats.one_percent_low_fps,
        screenshot_saved
    );
    crate::crash::flush_logs();
    world.commands().write_message(exit);
}

pub(crate) fn compute_frame_stats(samples_ms: &[f32]) -> FrameStats {
    if samples_ms.is_empty() {
        return FrameStats::default();
    }
    let mut sorted: Vec<f64> = samples_ms
        .iter()
        .copied()
        .filter(|ms| ms.is_finite() && *ms > 0.0)
        .map(f64::from)
        .collect();
    if sorted.is_empty() {
        return FrameStats::default();
    }
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let sum_ms: f64 = sorted.iter().sum();
    let measured_duration_secs = sum_ms / 1000.0;
    let avg_ms = sum_ms / n as f64;
    let avg_fps = if measured_duration_secs > 0.0 {
        n as f64 / measured_duration_secs
    } else {
        0.0
    };
    let median_ms = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    };
    let median_fps = if median_ms > 0.0 { 1000.0 / median_ms } else { 0.0 };
    let percentile = |p: f64| -> f64 {
        let idx = ((p * (n - 1) as f64).ceil() as usize).min(n - 1);
        sorted[idx]
    };
    let p95_ms = percentile(0.95);
    let p99_ms = percentile(0.99);
    let slow_count = (n / 100).max(1);
    let slow_mean_ms = sorted[n - slow_count..].iter().sum::<f64>() / slow_count as f64;
    let one_percent_low_fps = if slow_mean_ms > 0.0 {
        1000.0 / slow_mean_ms
    } else {
        0.0
    };
    FrameStats {
        frames: n,
        measured_duration_secs,
        avg_fps,
        median_fps,
        one_percent_low_fps,
        avg_ms,
        median_ms,
        p95_ms,
        p99_ms,
        min_ms: sorted[0],
        max_ms: sorted[n - 1],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_stats_calculates_median_percentiles_and_one_percent_low() {
        let mut samples = vec![10.0_f32; 95];
        samples.extend([20.0_f32; 4]);
        samples.push(50.0_f32);
        let stats = compute_frame_stats(&samples);
        assert_eq!(stats.frames, 100);
        assert!((stats.median_ms - 10.0).abs() < 1e-6);
        assert!((stats.median_fps - 100.0).abs() < 1e-6);
        assert!((stats.p95_ms - 20.0).abs() < 1e-6);
        assert!((stats.p99_ms - 50.0).abs() < 1e-6);
        assert!((stats.one_percent_low_fps - 20.0).abs() < 1e-6);
        assert!((stats.min_ms - 10.0).abs() < 1e-6);
        assert!((stats.max_ms - 50.0).abs() < 1e-6);
    }

    #[test]
    fn config_roundtrips_json_cleanly() {
        let cfg = SuitePassConfig {
            id: "01_5137".into(),
            title: "Telemetry".into(),
            pr: "#5137".into(),
            warmup_secs: 4.0,
            measure_secs: 3.0,
            screenshot: Some(PathBuf::from("shot.png")),
            shadow_filter: "gaussian".into(),
            frame_cap: 60,
            vsync: true,
            overlay_mode: "full".into(),
            tbdr_discard: false,
            result_json: PathBuf::from("result.json"),
        };
        let raw = serde_json::to_string(&cfg).unwrap();
        let parsed: SuitePassConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.id, "01_5137");
        assert_eq!(parsed.frame_cap, 60);
        assert!(parsed.vsync);
    }

    #[test]
    fn water_diag_formats_expected_fields() {
        let diag = WaterRenderDiag {
            transmissive_items: 4,
            opaque_items: 120,
            transparent_items: 8,
            has_transmission_comp: true,
            has_transmission_tex: true,
            has_prepass_depth: true,
            has_msaa: false,
            has_oit: false,
            depth_shared: false,
            has_resolve_target: false,
            msaa_color_shared: false,
            has_tbdr_discard: true,
            preserve_depth: false,
            preserve_msaa_color: false,
            depth_usage: "RENDER_ATTACHMENT | COPY_SRC".into(),
            depth_load_op: "Load".into(),
            depth_store_op_estimated: "Discard".into(),
            msaa_store_op_estimated: "Store".into(),
            gpu_preprocessing_mode: "PreprocessingOnly".into(),
            water_pipelines_ok: 2,
            water_pipelines_queued: 0,
            water_pipelines_creating: 0,
            water_pipelines_err: 0,
            first_pipeline_err: None,
            downlevel_flags: "FRAGMENT_WRITABLE_STORAGE".into(),
            max_storage_per_stage: 8,
        };
        let main = WaterMainDiag {
            cache_mats: 3,
            asset_mats: 3,
            mirror_active_mats: 2,
            sky_fallback_mats: 1,
            reflection_cam_active: true,
            has_seen_buf: true,
            water_entities: 12,
            inherited_visible_entities: 12,
            view_visible_entities: 4,
            water_layer_entities: 12,
            nearest_summary: "dist=120.0 pos=(65700.0,-2200.0,-90800.0) half=(2048.0,1.0,2048.0)".into(),
            cam_summary: "pos=(65664.0,-90752.0,-2178.0)".into(),
        };
        let line = format_water_diag(
            "03_7983_cottonwood_cove_water",
            &main,
            &diag,
            Some("count=42 gen=1 frame=12 time=4.50"),
        );
        assert!(line.contains("ProbeA[entities=12 inherited_vis=12 frustum_vis=4"));
        assert!(line.contains("ProbeB[cache_mats=3 asset_mats=3 mirror_active=2 sky_fallback=1"));
        assert!(line.contains("pipelines_ok/q/c/err=2/0/0/0"));
        assert!(line.contains("ProbeC[tx_draws=4 opaque_bins=120 transparent_draws=8"));
        assert!(line.contains("store_ops_estimated=(Discard,Store)"));
        assert!(line.contains("gpu_preprocessing=PreprocessingOnly"));
        assert!(line.contains("oit=false depth_shared=false resolve_target=false msaa_shared=false"));
        assert!(line.contains("downlevel=FRAGMENT_WRITABLE_STORAGE"));
        assert!(line.contains("count=42"));
    }

    #[test]
    fn world_settle_timeout_routes_through_cooldown_before_exiting() {
        let mut state = SuiteState::default();
        state.enter_cooldown(Some("world did not settle within 90s".into()), AppExit::error());
        assert!(state.phase == Phase::Cooldown);
        assert_eq!(state.pending_error.as_deref(), Some("world did not settle within 90s"));
        assert_eq!(state.pending_exit, AppExit::error());

        // Stay in cooldown until both frame count and minimum drain time are satisfied.
        for _ in 0..(EXIT_DRAIN_FRAMES - 1) {
            assert!(!state.cooldown_ready(0.05));
        }
        assert!(state.cooldown_ready(0.05));
    }
}
