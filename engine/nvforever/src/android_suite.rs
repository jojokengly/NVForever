//! Automated Android PR playtest suite pass runner (`--android-suite <config.json>`).
//! Runs one deterministic measurement/capture pass in `:game`, locks the pass's
//! graphics/overlay/frame-pace settings against `NVForever.ini`, captures a PNG
//! screenshot with the performance overlay visible, computes frame-time percentiles
//! (median FPS, avg ms, p95/p99 ms, 1% low FPS) and hardware telemetry averages,
//! and writes a JSON result before exiting cleanly.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bevy::light::ShadowFilteringMethod;
use bevy::prelude::*;
use bevy::render::renderer::RenderAdapterInfo;
use bevy::render::view::screenshot::{save_to_disk, Screenshot, ScreenshotCaptured};
use bevy::window::PrimaryWindow;
use serde::{Deserialize, Serialize};

use crate::fsr::FsrSupport;
use crate::frame_pace::{DisplaySync, FramePace};
use crate::graphics::Graphics;
use crate::lod::LodState;
use crate::memory_budget::MemoryBudget;
use crate::perf_overlay::{self, FpsCounter, Low, Rows};
use crate::upscaler::{self, DrawnUpscale, UpscaleDrawn, UpscalerStatus};
use crate::world::Streamer;

const WORLD_WAIT_TIMEOUT_SECS: f32 = 90.0;
const SCREENSHOT_SETTLE_TIMEOUT_SECS: f32 = 5.0;
const TELEMETRY_SAMPLE_INTERVAL_SECS: f32 = 0.5;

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
}

#[derive(Resource, Clone)]
struct LoadedConfig(SuitePassConfig);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    WaitingForWorld,
    Warmup,
    Measure,
    WaitingForScreenshot,
    Done,
}

#[derive(Resource)]
struct SuiteState {
    phase: Phase,
    phase_elapsed: f32,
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
}

impl Default for SuiteState {
    fn default() -> Self {
        Self {
            phase: Phase::WaitingForWorld,
            phase_elapsed: 0.0,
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
                app.insert_resource(LoadedConfig(cfg))
                    .init_resource::<SuiteState>()
                    .add_systems(
                        PostStartup,
                        apply_pass_settings.after(nvf_play::settings::apply_stored),
                    )
                    .add_systems(Update, (enforce_pass_settings, tick).chain());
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
                error!("android-suite: {} {err}", cfg.id);
                finish_pass(world, &cfg, &state, Some(err), AppExit::error());
                state.phase = Phase::Done;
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
            if state.phase_elapsed >= cfg.measure_secs.max(0.5) {
                let rows = overlay_rows_for(&cfg.overlay_mode);
                sample_telemetry(world, &mut state, &rows);
                let disk_ready = cfg.screenshot.as_ref().is_none_or(|p| state.screenshot_captured && p.is_file());
                if disk_ready {
                    finish_pass(world, &cfg, &state, None, AppExit::Success);
                    state.phase = Phase::Done;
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
                finish_pass(world, &cfg, &state, None, AppExit::Success);
                state.phase = Phase::Done;
            }
        }
        Phase::Done => {}
    }

    world.insert_resource(state);
}

fn finish_pass(world: &mut World, cfg: &SuitePassConfig, state: &SuiteState, error: Option<String>, exit: AppExit) {
    let stats = compute_frame_stats(&state.frame_times_ms);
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
}
