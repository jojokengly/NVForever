//! [design] Adaptive frame/pixel budget scheduler for Code Mods 0.5 RTT cameras.
//!
//! Preserves 100% of legacy `<= 512x512` (up to `6` cameras, `1_572_864` px/frame)
//! scheduling behavior while capping per-frame GPU pixel load when 0.5 mods
//! allocate up to `2048x2048` RTT targets and adapting to frame-time pressure.

use nvf_codemods::codemod_p2a::fnv_codemod::phase3c::{MAX_GLOBAL_RENDER_CAMERAS, MAX_RTT_DIM, MAX_RTT_DIM_V05};

/// Legacy global per-frame pixel budget (`6 * 512 * 512 = 1_572_864` px).
/// Workloads at or below this ceiling are never throttled or deferred.
pub const LEGACY_FRAME_PIXEL_BUDGET: u64 =
    MAX_GLOBAL_RENDER_CAMERAS as u64 * MAX_RTT_DIM as u64 * MAX_RTT_DIM as u64;

/// Maximum per-frame RTT pixel budget under healthy frame times (`2048 * 2048`).
pub const ADAPTIVE_MAX_FRAME_PIXELS: u64 = MAX_RTT_DIM_V05 as u64 * MAX_RTT_DIM_V05 as u64;

/// Healthy frame time threshold (20 ms, ~50 FPS) below which full budget applies.
const HEALTHY_FRAME_SECS: f32 = 0.020;

/// Pressure frame time threshold (33.3 ms, ~30 FPS) at which budget reaches floor.
const PRESSURE_FRAME_SECS: f32 = 1.0 / 30.0;

#[derive(Clone, Debug)]
pub(super) struct AdaptiveRttBudget {
    pub smoothed_frame_secs: f32,
}

impl Default for AdaptiveRttBudget {
    fn default() -> Self {
        Self {
            smoothed_frame_secs: 1.0 / 60.0,
        }
    }
}

impl AdaptiveRttBudget {
    pub fn observe_frame_dt(&mut self, real_dt: f32) {
        if !real_dt.is_finite() || real_dt <= 0.0 {
            return;
        }
        let clamped = real_dt.clamp(1.0 / 240.0, 0.25);
        self.smoothed_frame_secs = self.smoothed_frame_secs * 0.85 + clamped * 0.15;
    }

    pub fn frame_pixel_budget(&self) -> u64 {
        if self.smoothed_frame_secs <= HEALTHY_FRAME_SECS {
            return ADAPTIVE_MAX_FRAME_PIXELS;
        }
        if self.smoothed_frame_secs >= PRESSURE_FRAME_SECS {
            return LEGACY_FRAME_PIXEL_BUDGET;
        }
        let t = ((self.smoothed_frame_secs - HEALTHY_FRAME_SECS)
            / (PRESSURE_FRAME_SECS - HEALTHY_FRAME_SECS))
            .clamp(0.0, 1.0);
        let span = (ADAPTIVE_MAX_FRAME_PIXELS - LEGACY_FRAME_PIXEL_BUDGET) as f32;
        LEGACY_FRAME_PIXEL_BUDGET + (span * (1.0 - t)).round() as u64
    }

    /// Effective update period in seconds for a camera of `cam_pixels`.
    /// Never slows down legacy workloads whose total enabled demand fits inside
    /// [`LEGACY_FRAME_PIXEL_BUDGET`].
    pub fn effective_period_secs(
        &self,
        base_period_secs: f32,
        cam_pixels: u64,
        total_enabled_pixels: u64,
    ) -> f32 {
        if total_enabled_pixels <= LEGACY_FRAME_PIXEL_BUDGET {
            return base_period_secs;
        }
        let budget = self.frame_pixel_budget().max(1);
        if cam_pixels <= budget {
            return base_period_secs;
        }
        base_period_secs * (cam_pixels as f32 / budget as f32)
    }
}

pub(super) struct CameraScheduleEntry<'a, K> {
    pub key: K,
    pub enabled: bool,
    pub gated_off: bool,
    pub priority_optic: bool,
    pub pixels: u64,
    pub update_hz: f32,
    pub accum_secs: &'a mut f32,
    pub rendered_once: &'a mut bool,
    pub active_out: &'a mut bool,
}

/// Schedule RTT camera updates for the current frame under the adaptive pixel
/// budget, returning total pixels admitted this frame.
pub(super) fn schedule_rtt_cameras<K: Ord>(
    budget: &mut AdaptiveRttBudget,
    real_dt: f32,
    entries: &mut [CameraScheduleEntry<'_, K>],
) -> u64 {
    budget.observe_frame_dt(real_dt);
    let dt = if real_dt.is_finite() && real_dt > 0.0 {
        real_dt
    } else {
        0.0
    };

    let mut total_enabled_pixels: u64 = 0;
    for entry in entries.iter() {
        if entry.enabled && !entry.gated_off {
            total_enabled_pixels = total_enabled_pixels.saturating_add(entry.pixels);
        }
    }

    let frame_budget = budget.frame_pixel_budget();
    let legacy_fast_path = total_enabled_pixels <= LEGACY_FRAME_PIXEL_BUDGET;

    struct DueCandidate<'a, K> {
        idx: usize,
        key: &'a K,
        unrendered: bool,
        priority_optic: bool,
        overdue_ratio: f32,
        effective_period: f32,
    }

    // Track effective periods in a parallel array before sorting.
    let mut periods = vec![0.0f32; entries.len()];
    let mut due_indices: Vec<usize> = Vec::new();

    for (idx, entry) in entries.iter_mut().enumerate() {
        *entry.active_out = false;
        if !entry.enabled {
            *entry.accum_secs = 0.0;
            continue;
        }
        if entry.gated_off {
            *entry.accum_secs = 0.0;
            *entry.rendered_once = false;
            continue;
        }
        let base_period = 1.0 / entry.update_hz.max(1.0);
        let effective_period =
            budget.effective_period_secs(base_period, entry.pixels, total_enabled_pixels);
        periods[idx] = effective_period;

        if !*entry.rendered_once {
            due_indices.push(idx);
            continue;
        }
        *entry.accum_secs += dt;
        if *entry.accum_secs >= effective_period {
            due_indices.push(idx);
        }
    }

    if due_indices.is_empty() {
        return 0;
    }

    if legacy_fast_path {
        let mut spent = 0u64;
        for idx in due_indices {
            let entry = &mut entries[idx];
            *entry.active_out = true;
            if !*entry.rendered_once {
                *entry.rendered_once = true;
                *entry.accum_secs = 0.0;
            } else {
                *entry.accum_secs %= periods[idx];
            }
            spent = spent.saturating_add(entry.pixels);
        }
        return spent;
    }

    let mut candidates: Vec<DueCandidate<'_, K>> = due_indices
        .into_iter()
        .map(|idx| {
            let entry = &entries[idx];
            let effective_period = periods[idx].max(1e-5);
            let overdue_ratio = if !*entry.rendered_once {
                f32::MAX
            } else {
                *entry.accum_secs / effective_period
            };
            DueCandidate {
                idx,
                key: &entry.key,
                unrendered: !*entry.rendered_once,
                priority_optic: entry.priority_optic,
                overdue_ratio,
                effective_period,
            }
        })
        .collect();

    candidates.sort_by(|a, b| {
        b.unrendered
            .cmp(&a.unrendered)
            .then_with(|| b.priority_optic.cmp(&a.priority_optic))
            .then_with(|| b.overdue_ratio.total_cmp(&a.overdue_ratio))
            .then_with(|| a.key.cmp(b.key))
    });

    let admitted: Vec<(usize, f32)> = {
        let mut spent = 0u64;
        let mut chosen = Vec::new();
        for c in candidates {
            let pixels = entries[c.idx].pixels;
            if spent == 0 || spent.saturating_add(pixels) <= frame_budget {
                spent = spent.saturating_add(pixels);
                chosen.push((c.idx, c.effective_period));
            }
        }
        chosen
    };

    let mut total_spent = 0u64;
    for (idx, effective_period) in admitted {
        let entry = &mut entries[idx];
        *entry.active_out = true;
        if !*entry.rendered_once {
            *entry.rendered_once = true;
            *entry.accum_secs = 0.0;
        } else {
            *entry.accum_secs %= effective_period;
        }
        total_spent = total_spent.saturating_add(entry.pixels);
    }
    total_spent
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestCam {
        id: u32,
        enabled: bool,
        gated_off: bool,
        priority_optic: bool,
        pixels: u64,
        update_hz: f32,
        accum_secs: f32,
        rendered_once: bool,
        active: bool,
    }

    impl TestCam {
        fn new(id: u32, dim: u32, update_hz: f32) -> Self {
            Self {
                id,
                enabled: true,
                gated_off: false,
                priority_optic: false,
                pixels: dim as u64 * dim as u64,
                update_hz,
                accum_secs: 0.0,
                rendered_once: false,
                active: false,
            }
        }
    }

    fn run_step(budget: &mut AdaptiveRttBudget, dt: f32, cams: &mut [TestCam]) -> u64 {
        let mut entries: Vec<_> = cams
            .iter_mut()
            .map(|c| CameraScheduleEntry {
                key: c.id,
                enabled: c.enabled,
                gated_off: c.gated_off,
                priority_optic: c.priority_optic,
                pixels: c.pixels,
                update_hz: c.update_hz,
                accum_secs: &mut c.accum_secs,
                rendered_once: &mut c.rendered_once,
                active_out: &mut c.active,
            })
            .collect();
        schedule_rtt_cameras(budget, dt, &mut entries)
    }

    #[test]
    fn legacy_six_512_cameras_run_unthrottled_even_under_frame_pressure() {
        let mut budget = AdaptiveRttBudget {
            smoothed_frame_secs: 0.050,
        };
        assert_eq!(budget.frame_pixel_budget(), LEGACY_FRAME_PIXEL_BUDGET);

        let mut cams: Vec<_> = (0..6).map(|i| TestCam::new(i, 512, 60.0)).collect();
        let spent = run_step(&mut budget, 0.050, &mut cams);
        assert_eq!(spent, 6 * 512 * 512);
        assert!(cams.iter().all(|c| c.active && c.rendered_once));

        let spent2 = run_step(&mut budget, 1.0 / 60.0, &mut cams);
        assert_eq!(spent2, 6 * 512 * 512);
        assert!(cams.iter().all(|c| c.active));
    }

    #[test]
    fn two_2048_cameras_alternate_without_starvation_within_frame_budget() {
        let mut budget = AdaptiveRttBudget::default();
        let mut cams = vec![TestCam::new(1, 2048, 60.0), TestCam::new(2, 2048, 60.0)];

        // Frame 1: cam 1 renders first, cam 2 deferred (still unrendered).
        let spent1 = run_step(&mut budget, 1.0 / 60.0, &mut cams);
        assert_eq!(spent1, 2048 * 2048);
        assert!(cams[0].active && !cams[1].active);

        // Frame 2: cam 2 has !rendered_once so it goes first.
        let spent2 = run_step(&mut budget, 1.0 / 60.0, &mut cams);
        assert_eq!(spent2, 2048 * 2048);
        assert!(!cams[0].active && cams[1].active);

        // Frame 3: cam 1 waited longest, so it wins cleanly.
        let spent3 = run_step(&mut budget, 1.0 / 60.0, &mut cams);
        assert_eq!(spent3, 2048 * 2048);
        assert!(cams[0].active && !cams[1].active);
    }

    #[test]
    fn high_res_camera_adapts_cadence_under_frame_pressure_without_starving() {
        let mut budget = AdaptiveRttBudget {
            smoothed_frame_secs: PRESSURE_FRAME_SECS,
        };
        assert_eq!(budget.frame_pixel_budget(), LEGACY_FRAME_PIXEL_BUDGET);

        let mut cams = vec![TestCam::new(1, 2048, 60.0)];
        // Initial frame still renders immediately so texture is never black.
        run_step(&mut budget, 1.0 / 60.0, &mut cams);
        assert!(cams[0].active);

        // Next 16.67ms frame is scaled back because 4.19M > 1.57M (~2.67x period = ~44ms).
        run_step(&mut budget, 1.0 / 60.0, &mut cams);
        assert!(!cams[0].active);

        // After accumulating past the scaled period, it renders again.
        run_step(&mut budget, 0.035, &mut cams);
        assert!(cams[0].active);
    }

    #[test]
    fn gated_optic_camera_spends_zero_pixels_until_ungated() {
        let mut budget = AdaptiveRttBudget::default();
        let mut cams = vec![TestCam::new(1, 1024, 30.0)];
        cams[0].gated_off = true;
        cams[0].priority_optic = true;

        assert_eq!(run_step(&mut budget, 0.016, &mut cams), 0);
        assert!(!cams[0].active);

        // Un-gating renders on the very same frame.
        cams[0].gated_off = false;
        assert_eq!(run_step(&mut budget, 0.016, &mut cams), 1024 * 1024);
        assert!(cams[0].active);
    }
}
