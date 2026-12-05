//! Lossless retention policy for the graphics and speculative file caches.

use super::{FULL_RAM_MB, FULL_VRAM_MB, GPU_PRESSURE, MB, MIN_LIMITS, RAM_PRESSURE, TELL_SHARE};
use nvf_assets::{release::ResidencyLimits, KeepLimits};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Pressure {
    #[default]
    Normal,
    Soft,
    High,
    Critical,
}

type Hysteresis = (f64, f64);

const MARKS: [(Pressure, Hysteresis, Hysteresis); 3] = [
    (Pressure::Critical, (TELL_SHARE, 0.90), (0.96, 0.91)),
    (Pressure::High, GPU_PRESSURE, RAM_PRESSURE),
    (Pressure::Soft, (0.72, 0.66), (0.85, 0.78)),
];

pub(super) fn watermarks(effective_mb: u64) -> (u64, u64, u64) {
    let [critical, high, soft] =
        MARKS.map(|(_, (on, _), _)| (effective_mb as f64 * on).ceil() as u64);
    (soft, high, critical)
}

impl Pressure {
    /// Promote immediately. Hold a tier until every available reading clears its lower mark.
    pub(super) fn next(self, gpu: Option<f64>, ram: Option<f64>) -> Self {
        for (tier, gpu_marks, ram_marks) in MARKS {
            let mark = |thresholds: (f64, f64)| {
                if self >= tier {
                    thresholds.1
                } else {
                    thresholds.0
                }
            };
            if gpu.is_some_and(|share| share >= mark(gpu_marks))
                || ram.is_some_and(|share| share >= mark(ram_marks))
            {
                return tier;
            }
        }
        Self::Normal
    }
}

/// Use the lower of capacity and live allowance when both are known. Unified memory gets a
/// fraction of RAM. A missing discrete reading gets the same allowance as a small card.
pub(super) fn effective_mb(
    capacity: Option<u64>,
    budget: Option<u64>,
    ram: Option<u64>,
    integrated: bool,
    override_mb: Option<u64>,
) -> u64 {
    if let Some(test) = override_mb {
        return test;
    }
    if integrated {
        return ram.map_or(2048, |total| (total / 4).max(1));
    }
    super::capped(capacity, budget).unwrap_or(2048)
}

#[derive(Debug, PartialEq)]
pub(super) struct Policy {
    pub(super) models: KeepLimits,
    pub(super) cpu_models: KeepLimits,
    pub(super) cold_image_bytes: u64,
    cold_image_min_secs: f64,
    pub(super) read_ahead_bytes: u64,
    pub(super) attachment_idle_frames: usize,
}

impl Policy {
    pub(super) fn new(
        (gpu_mb, unified): (u64, bool),
        ram_mb: Option<u64>,
        free_ram_mb: Option<u64>,
        pressure: Pressure,
        ram_pressure: Pressure,
    ) -> Self {
        let full = KeepLimits::default();
        let ram_share = ram_mb.map_or(1.0, |ram| ram as f64 / FULL_RAM_MB as f64);
        // Preserve the original RAM-based retention on unified memory. The RAM
        // fraction still bounds bytes set aside for cold images and read-ahead.
        let scale = if unified { ram_share } else { (gpu_mb as f64 / FULL_VRAM_MB as f64).min(ram_share) }.min(2.0);
        // [design] Keep recently unused images through a quick turn or equipment swap.
        let (retention, cold_divisor, read_divisor, cold_image_min_secs, attachment_idle_frames) = match pressure {
            Pressure::Normal => (1.0, 16, 64, 20.0, 3),
            Pressure::Soft => (0.5, 32, 128, 15.0, 3),
            Pressure::High => (0.25, 64, 256, 5.0, 2),
            Pressure::Critical => (0.0, 0, 0, 2.0, 2),
        };
        let retain = |scale: f64, share: f64| {
            if share == 0.0 {
                KeepLimits { secs: 0.0, max: 0 }
            } else {
                KeepLimits {
                    secs: (full.secs * scale * share).max(MIN_LIMITS.secs),
                    max: ((full.max as f64 * scale * share) as usize).max(MIN_LIMITS.max),
                }
            }
        };
        let models = if pressure == Pressure::Critical { MIN_LIMITS } else { retain(scale, retention) };
        // Prepare once and keep the CPU geometry warm through GPU pressure. Only
        // the independent RAM tier and the RAM-derived cache scale shorten its life.
        let ram_retention = match ram_pressure {
            Pressure::Normal => 1.0,
            Pressure::Soft => 0.5,
            Pressure::High => 0.25,
            Pressure::Critical => 0.0,
        };
        let cpu_models = retain(ram_share.min(2.0), ram_retention);
        let gpu_bytes = gpu_mb.saturating_mul(MB);
        let free_bytes = free_ram_mb.unwrap_or(512).saturating_mul(MB);
        let cold_image_bytes = if unified && pressure == Pressure::Normal {
            u64::MAX
        } else {
            gpu_bytes.checked_div(cold_divisor).unwrap_or(0)
        };
        let read_ahead_bytes = gpu_bytes
            .checked_div(read_divisor)
            .unwrap_or(0)
            .min(free_bytes / 16);
        Self {
            models,
            cpu_models,
            cold_image_bytes,
            cold_image_min_secs,
            read_ahead_bytes,
            attachment_idle_frames,
        }
    }

    pub(super) fn apply(self, keep: &mut KeepLimits, residency: &mut ResidencyLimits) {
        *keep = self.models;
        residency.cpu_models = Some(self.cpu_models);
        residency.cold_image_bytes = self.cold_image_bytes;
        residency.cold_image_min_secs = self.cold_image_min_secs;
        residency.read_ahead_bytes = self.read_ahead_bytes;
        residency.attachment_idle_frames = self.attachment_idle_frames;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budgets_scale_across_cards_and_are_capped_by_free_ram() {
        let mut prev = 0;
        for gib in [2, 4, 6, 8, 12, 16, 24, 32] {
            let mb = gib * 1024;
            let p = Policy::new(
                (mb, false),
                Some(64 * 1024),
                Some(8 * 1024),
                Pressure::Normal,
                Pressure::Normal,
            );
            assert_eq!(p.cold_image_bytes / MB, mb / 16);
            assert_eq!(p.read_ahead_bytes / MB, (mb / 64).min(512));
            assert!(p.models.max >= prev);
            prev = p.models.max;
        }
        let p = Policy::new(
            (24 * 1024, false),
            Some(8 * 1024),
            Some(256),
            Pressure::Normal,
            Pressure::Normal,
        );
        assert_eq!(p.read_ahead_bytes / MB, 16);
        assert_eq!(p.models.max, KeepLimits::default().max / 2);
    }

    #[test]
    fn live_drop_promotes_without_a_change_in_usage() {
        let usage = 3700.0;
        let mut tier = Pressure::Normal;
        for (budget, expected) in [
            (8192, Pressure::Normal),
            (5120, Pressure::Soft),
            (4250, Pressure::High),
            (3800, Pressure::Critical),
        ] {
            let cap = effective_mb(Some(8192), Some(budget), None, false, None);
            assert_eq!(cap, budget);
            tier = tier.next(Some(usage / cap as f64), None);
            assert_eq!(tier, expected);
        }
        let p = Policy::new((3800, false), Some(16 * 1024), Some(2000), tier, Pressure::Normal);
        assert_eq!(p.models, MIN_LIMITS);
        assert_eq!(p.cpu_models, KeepLimits::default());
        let ram_critical = Policy::new((3800, false), Some(16 * 1024), Some(100), tier, Pressure::Critical);
        assert_eq!(ram_critical.cpu_models, KeepLimits { secs: 0.0, max: 0 });
        assert_eq!(p.cold_image_bytes, 0);
        assert_eq!(p.attachment_idle_frames, 2);
        assert_eq!(p.read_ahead_bytes, 0);
        assert_eq!(tier.next(Some(0.92), None), Pressure::Critical);
        assert_eq!(tier.next(Some(0.88), None), Pressure::High);
        assert_eq!(Pressure::High.next(Some(0.70), Some(0.82)), Pressure::High);
        assert_eq!(Pressure::High.next(Some(0.70), Some(0.75)), Pressure::Soft);
        assert_eq!(
            Pressure::Soft.next(Some(0.65), Some(0.75)),
            Pressure::Normal
        );
    }

    #[test]
    fn normal_unified_memory_keeps_main_ram_retention() {
        let ram = Some(FULL_RAM_MB);
        let allowance = effective_mb(None, None, ram, true, None);
        let p = Policy::new((allowance, true), ram, ram, Pressure::Normal, Pressure::Normal);
        assert_eq!(p.models, KeepLimits::default());
        assert_eq!(p.cold_image_min_secs, 20.0);
        assert_eq!(p.cold_image_bytes, u64::MAX);
    }

    #[test]
    fn unified_memory_fallback_and_exact_simulation() {
        assert_eq!(effective_mb(None, None, None, false, None), 2048);
        assert_eq!(effective_mb(Some(6144), None, None, false, None), 6144);
        assert_eq!(
            effective_mb(Some(6144), Some(8192), None, false, None),
            6144
        );
        assert_eq!(effective_mb(None, None, Some(6144), true, None), 1536);
        assert_eq!(
            effective_mb(Some(6144), Some(4096), None, false, Some(24 * 1024)),
            24 * 1024
        );
    }
}
