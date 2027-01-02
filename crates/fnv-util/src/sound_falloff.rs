//! Physical outdoor sound attenuation model (ISO 9613-1 & ISO 9613-2).
//!
//! Shared between `fnv-game` (code-mod / session override storage), `fnv-combat`
//! (`fx::Sound`), and `nvf-play` (`sfx::distance_gain`).

/// Bethesda Gamebryo / Creation Engine unit scale: 128 game units = 6 ft = 1.8288 m
/// (`geckwiki.com/index.php/Units`).
pub const DEFAULT_UNITS_PER_METER: f32 = 128.0 / 1.8288;

/// Standard 1/1-octave band center frequencies (Hz) used by ISO 9613-2.
pub const OCTAVE_BANDS_HZ: [f32; 8] = [63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];

/// Fraction of `[ref_distance, max_distance]` over which a smooth raised-cosine
/// taper fades gain to zero at `max_distance` so distant cutoffs do not click.
pub const DEFAULT_TAIL_FADE_FRACTION: f32 = 0.10;

/// Safety cap on acoustic propagation delay (seconds) so bad coordinates never wedge
/// queued sounds indefinitely (~2.0 km at 344 m/s).
pub const MAX_PROPAGATION_DELAY_SECS: f32 = 6.0;

/// Parameters for a per-sound physical outdoor attenuation curve.
///
/// Gain relative to `distance <= ref_distance`:
/// - Spherical (or generalized) divergence: `(r0 / r)^spread_exponent`
/// - Multi-band ISO 9613-1 atmospheric absorption across [`OCTAVE_BANDS_HZ`]:
///   `sqrt(sum_k w_k * 10^(-2 * alpha_k * (r - r0) / 20))`
/// - Optional excess ground attenuation in dB per decade of `r / r0`:
///   `10^(-ground_db_per_decade * log10(r / r0) / 20)`
/// - Smooth raised-cosine fade to zero over the final `tail_fade_fraction` of
///   `[ref_distance, max_distance]` (when `max_distance > ref_distance`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalFalloff {
    /// Full-volume reference radius `r0` in game units (`> 0`).
    pub ref_distance: f32,
    /// Audible cutoff radius in game units. When `<= ref_distance`, no cutoff is applied.
    pub max_distance: f32,
    /// Game units per meter (default [`DEFAULT_UNITS_PER_METER`]).
    pub units_per_meter: f32,
    /// Pressure spreading exponent (`1.0` = exact inverse-distance law, -6.02 dB / doubling).
    pub spread_exponent: f32,
    /// Normalized octave-band energy weights (`sum == 1.0`, non-negative).
    pub band_weights: [f32; 8],
    /// Pure-tone atmospheric absorption coefficients (dB/m) for [`OCTAVE_BANDS_HZ`].
    pub band_alpha_db_per_m: [f32; 8],
    /// Optional excess ground attenuation (dB per decade of distance ratio `r / r0`).
    pub ground_db_per_decade: f32,
    /// Optional exact static attenuation override in positive dB (avoids integer truncation).
    pub static_attenuation_db: Option<f32>,
    /// Raised-cosine end fade fraction of `[ref_distance, max_distance]` (`0.0..=0.5`).
    pub tail_fade_fraction: f32,
    /// Speed of sound in air (m/s) for acoustic propagation delay (`0.0` = disabled).
    pub speed_of_sound_m_s: f32,
    /// When `true`, `sync_script_sounds` leaves the authored `SOUN` `max_distance`
    /// untouched (preserving weapon `shoot_3d` -> `shoot_dist` handoff radii).
    pub preserve_max_distance: bool,
}

impl Default for PhysicalFalloff {
    fn default() -> Self {
        Self {
            ref_distance: 2.0 * DEFAULT_UNITS_PER_METER,
            max_distance: 200.0 * DEFAULT_UNITS_PER_METER,
            units_per_meter: DEFAULT_UNITS_PER_METER,
            spread_exponent: 1.0,
            band_weights: [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0],
            band_alpha_db_per_m: [0.0; 8],
            ground_db_per_decade: 0.0,
            static_attenuation_db: None,
            tail_fade_fraction: DEFAULT_TAIL_FADE_FRACTION,
            speed_of_sound_m_s: 0.0,
            preserve_max_distance: false,
        }
    }
}

impl PhysicalFalloff {
    /// Normalize non-negative band weights to sum to `1.0`. Falls back to 1 kHz unit weight
    /// if all entries are zero or non-finite.
    pub fn normalize_weights(raw: [f32; 8]) -> [f32; 8] {
        let mut clean = [0.0f32; 8];
        let mut sum = 0.0f32;
        for (i, &w) in raw.iter().enumerate() {
            if w.is_finite() && w > 0.0 {
                clean[i] = w;
                sum += w;
            }
        }
        if sum <= 0.0 {
            return [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        }
        for w in &mut clean {
            *w /= sum;
        }
        clean
    }

    /// Evaluate linear pressure gain in `[0.0, 1.0]` at `distance_units` from the listener.
    pub fn gain(&self, distance_units: f32) -> f32 {
        if !distance_units.is_finite() {
            return 0.0;
        }
        let r0_u = self.ref_distance.max(1.0);
        if self.preserve_max_distance && self.max_distance > 0.0 && distance_units >= self.max_distance {
            return 0.0;
        }
        if distance_units <= r0_u {
            return 1.0;
        }
        let has_cutoff = self.max_distance.is_finite() && self.max_distance > r0_u;
        if has_cutoff && distance_units >= self.max_distance {
            return 0.0;
        }

        let upm = if self.units_per_meter.is_finite() && self.units_per_meter > 0.0 {
            self.units_per_meter
        } else {
            DEFAULT_UNITS_PER_METER
        };
        let r0_m = r0_u / upm;
        let r_m = distance_units / upm;
        let dr_m = (r_m - r0_m).max(0.0);
        let ratio = r_m / r0_m;

        // Geometric spreading: (r0 / r)^spread_exponent
        let exp = if self.spread_exponent.is_finite() && self.spread_exponent >= 0.0 {
            self.spread_exponent
        } else {
            1.0
        };
        let spread = ratio.powf(-exp);

        // Multi-band ISO 9613-1 atmospheric absorption (energy-integrated across 8 octave bands)
        let mut energy = 0.0f64;
        let mut weight_sum = 0.0f64;
        for i in 0..8 {
            let w = self.band_weights[i];
            if !w.is_finite() || w <= 0.0 {
                continue;
            }
            let a = if self.band_alpha_db_per_m[i].is_finite() && self.band_alpha_db_per_m[i] > 0.0 {
                self.band_alpha_db_per_m[i]
            } else {
                0.0
            };
            let db_loss = (a * dr_m) as f64;
            // Energy decays as 10^(-db_loss / 10)
            let band_energy = 10.0f64.powf(-db_loss / 10.0);
            energy += (w as f64) * band_energy;
            weight_sum += w as f64;
        }
        let atm = if weight_sum > 0.0 {
            (energy / weight_sum).sqrt() as f32
        } else {
            1.0
        };

        // Optional excess ground attenuation in dB/decade
        let ground = if self.ground_db_per_decade.is_finite() && self.ground_db_per_decade > 0.0 {
            let db_gr = self.ground_db_per_decade * ratio.log10().max(0.0);
            10.0f32.powf(-db_gr / 20.0)
        } else {
            1.0
        };

        // Smooth raised-cosine fade to zero over the tail of [r0, max_distance]
        let tail = if has_cutoff && self.tail_fade_fraction.is_finite() && self.tail_fade_fraction > 0.0 {
            let frac = self.tail_fade_fraction.clamp(0.0, 0.5);
            let span = self.max_distance - r0_u;
            let fade_start = self.max_distance - span * frac;
            if distance_units > fade_start && self.max_distance > fade_start {
                let u = ((distance_units - fade_start) / (self.max_distance - fade_start)).clamp(0.0, 1.0);
                0.5 * (1.0 + (std::f32::consts::PI * u).cos())
            } else {
                1.0
            }
        } else {
            1.0
        };

        (spread * atm * ground * tail).clamp(0.0, 1.0)
    }

    /// Acoustic propagation delay in seconds at `distance_units` from the listener
    /// (`0.0` when disabled, non-finite, or within `ref_distance`).
    pub fn delay_secs(&self, distance_units: f32) -> f32 {
        if !distance_units.is_finite()
            || !self.speed_of_sound_m_s.is_finite()
            || self.speed_of_sound_m_s <= 0.0
        {
            return 0.0;
        }
        let r0_u = self.ref_distance.max(1.0);
        if distance_units <= r0_u {
            return 0.0;
        }
        let upm = if self.units_per_meter.is_finite() && self.units_per_meter > 0.0 {
            self.units_per_meter
        } else {
            DEFAULT_UNITS_PER_METER
        };
        let dr_m = (distance_units - r0_u) / upm;
        (dr_m / self.speed_of_sound_m_s).clamp(0.0, MAX_PROPAGATION_DELAY_SECS)
    }
}

/// Classify a `SOUN` editor ID into a modlist-agnostic acoustic class for gunshots and
/// explosions. Works across vanilla FNV, DLCs, TTW, JSRS Sound Mod, and MNTL EWSP.
pub fn classify_sound_edid(edid: &str, is_2d: bool, is_loop: bool) -> Option<&'static str> {
    if is_2d || is_loop {
        return None;
    }
    let e = edid.to_ascii_lowercase();
    // Skip UI, footsteps, mechanics, loops, dry fires, reloads, and 2D-named records.
    if e.starts_with("ui")
        || e.starts_with("fst")
        || e.starts_with("amb")
        || e.contains("2d")
        || e.contains("lpm")
        || e.contains("loop")
        || e.contains("dryfire")
        || e.contains("reload")
        || e.contains("equip")
        || e.contains("cache")
        || e.contains("incoming")
        || e.contains("noammo")
        || e.contains("jam")
        || e.contains("click")
        || e.contains("idle")
        || e.contains("block")
        || e.contains("holster")
    {
        return None;
    }

    // Explosions
    if e.contains("explosion") {
        return Some(if e.contains("nuke") {
            "explosion_nuke"
        } else if e.contains("artillery") || e.contains("helios") || e.contains("thermite") {
            "explosion_artillery"
        } else if e.contains("missile") {
            "explosion_missile"
        } else if e.contains("grenade")
            || e.contains("mine")
            || e.contains("collar")
            || e.contains("molotov")
            || e.contains("geck")
        {
            "explosion_grenade"
        } else if e.contains("robot") {
            "explosion_robot"
        } else {
            "explosion_small"
        });
    }

    // Gunshots (vanilla WPN*, JSRS2wpn*, MNTL*, and standard *Fire3D*/*Shot3D* naming)
    if e.contains("fire3d") || e.contains("shot3d") {
        if e.contains("dist") {
            return Some("gunshot_distant");
        }
        if e.contains("missile") {
            return None;
        }
        if e.contains("sil") || e.contains("sup") {
            return Some("gunshot_suppressed");
        }
        if e.contains("laser")
            || e.contains("plasma")
            || e.contains("gauss")
            || e.contains("tesla")
            || e.contains("holo")
            || e.contains("alien")
            || e.contains("sonic")
            || e.contains("multiplas")
            || e.contains("tribeam")
            || e.contains("arc")
        {
            return Some("gunshot_energy");
        }
        if e.contains("shotgun") || e.contains("caravan") {
            return Some("gunshot_shotgun");
        }
        if e.contains("smg")
            || e.contains("minigun")
            || e.contains("lmg")
            || e.contains("auto")
            || e.contains("gatling")
        {
            return Some("gunshot_smg");
        }
        if e.contains("rifle")
            || e.contains("sniper")
            || e.contains("carbine")
            || e.contains("repeat")
            || e.contains("hunting")
            || e.contains("amr")
            || e.contains("brush")
            || e.contains("varmint")
            || e.contains("service")
            || e.contains("marksman")
            || e.contains("cowboy")
            || e.contains("trail")
            || e.contains("ranger")
        {
            return Some("gunshot_rifle");
        }
        return Some("gunshot_pistol");
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserved_maximum_applies_inside_the_reference_radius() {
        for ref_distance in [100.0, 200.0] {
            let pf = PhysicalFalloff { ref_distance, max_distance: 100.0, preserve_max_distance: true, ..Default::default() };
            assert_eq!(pf.gain(99.0), 1.0);
            assert_eq!(pf.gain(100.0), 0.0);
            assert_eq!(pf.gain(250.0), 0.0);
        }
    }

    #[test]
    fn pure_spherical_spreading_matches_inverse_distance_law() {
        let pf = PhysicalFalloff {
            ref_distance: 2.0 * DEFAULT_UNITS_PER_METER,
            max_distance: 0.0, // no cutoff
            band_alpha_db_per_m: [0.0; 8],
            ..Default::default()
        };
        assert_eq!(pf.gain(0.0), 1.0);
        assert_eq!(pf.gain(pf.ref_distance), 1.0);
        // Doubling distance drops pressure by exactly 0.5 (-6.0206 dB)
        assert!((pf.gain(pf.ref_distance * 2.0) - 0.5).abs() < 1e-6);
        assert!((pf.gain(pf.ref_distance * 4.0) - 0.25).abs() < 1e-6);
        assert!((pf.gain(pf.ref_distance * 10.0) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn atmospheric_absorption_matches_single_band_decibels() {
        let mut alphas = [0.0f32; 8];
        alphas[4] = 0.01; // 10 dB/km at 1 kHz
        let pf = PhysicalFalloff {
            ref_distance: DEFAULT_UNITS_PER_METER, // 1 m
            max_distance: 0.0,
            band_weights: [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0],
            band_alpha_db_per_m: alphas,
            ..Default::default()
        };
        let d_m = 101.0; // dr = 100 m -> 1.0 dB air absorption loss
        let expected = (1.0 / d_m) * 10.0f32.powf(-1.0 / 20.0);
        assert!((pf.gain(d_m * DEFAULT_UNITS_PER_METER) - expected).abs() < 1e-6);
    }

    #[test]
    fn cutoff_tail_tapers_smoothly_to_zero_and_handles_non_finite() {
        let pf = PhysicalFalloff {
            ref_distance: 140.0,
            max_distance: 10_000.0,
            tail_fade_fraction: 0.10,
            ..Default::default()
        };
        assert_eq!(pf.gain(10_000.0), 0.0);
        assert_eq!(pf.gain(20_000.0), 0.0);
        assert_eq!(pf.gain(f32::NAN), 0.0);
        assert_eq!(pf.gain(f32::INFINITY), 0.0);
        // Inside fade window (span = 9860, fade_start = 9014; 9507 u is halfway), taper is 0.5
        let no_fade = PhysicalFalloff { tail_fade_fraction: 0.0, ..pf };
        assert!((pf.gain(9_507.0) - 0.5 * no_fade.gain(9_507.0)).abs() < 1e-6);
    }

    #[test]
    fn normalize_weights_falls_back_when_empty() {
        let w = PhysicalFalloff::normalize_weights([0.0; 8]);
        assert_eq!(w, [0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        let w2 = PhysicalFalloff::normalize_weights([1.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert!((w2[0] - 0.25).abs() < 1e-6);
        assert!((w2[1] - 0.75).abs() < 1e-6);
    }

    #[test]
    fn delay_secs_matches_distance_over_speed_of_sound() {
        let off = PhysicalFalloff::default();
        assert_eq!(off.delay_secs(10_000.0), 0.0);

        let pf = PhysicalFalloff {
            ref_distance: 2.0 * DEFAULT_UNITS_PER_METER,
            speed_of_sound_m_s: 344.2,
            ..Default::default()
        };
        assert_eq!(pf.delay_secs(pf.ref_distance), 0.0);
        // At 346.2 m (344.2 m past r0), delay is exactly 1.0 s.
        let d_u = 346.2 * DEFAULT_UNITS_PER_METER;
        assert!((pf.delay_secs(d_u) - 1.0).abs() < 1e-4);
        assert_eq!(pf.delay_secs(f32::NAN), 0.0);
        assert_eq!(pf.delay_secs(1_000_000.0), MAX_PROPAGATION_DELAY_SECS);
    }

    #[test]
    fn classifies_vanilla_jsrs_mntl_and_explosion_edids() {
        assert_eq!(classify_sound_edid("WPNMissileLauncherFire3D", false, false), None);
        assert_eq!(classify_sound_edid("WPN9mmFire3D", false, false), Some("gunshot_pistol"));
        assert_eq!(classify_sound_edid("JSRS2wpn10mmPistolFire3DDIST", false, false), Some("gunshot_distant"));
        assert_eq!(classify_sound_edid("JSRS2wpn10mmsilFire3D", false, false), Some("gunshot_suppressed"));
        assert_eq!(classify_sound_edid("WPNRifleLaserFire3D", false, false), Some("gunshot_energy"));
        assert_eq!(classify_sound_edid("JSRS2wpnHuntingShotgunFire3D", false, false), Some("gunshot_shotgun"));
        assert_eq!(classify_sound_edid("WPN10mmSMGFire3D", false, false), Some("gunshot_smg"));
        assert_eq!(classify_sound_edid("WPNCowRepeatFire3D", false, false), Some("gunshot_rifle"));
        assert_eq!(classify_sound_edid("WPN9mmFire2D", false, false), None);
        assert_eq!(classify_sound_edid("JSRS2wpn10mmPistolDryFire", false, false), None);
        assert_eq!(classify_sound_edid("FXExplosionGrenadeFrag", false, false), Some("explosion_grenade"));
        assert_eq!(classify_sound_edid("FXExplosionArtilleryMortar", false, false), Some("explosion_artillery"));
        assert_eq!(classify_sound_edid("FXExplosionNukeSmall3D", false, false), Some("explosion_nuke"));
        assert_eq!(classify_sound_edid("FXExplosionNukeSmall2D", true, false), None);
        assert_eq!(classify_sound_edid("FXExplosionMissileFragHigh", false, false), Some("explosion_missile"));
        assert_eq!(classify_sound_edid("FXExplosionRobotDeath", false, false), Some("explosion_robot"));
        assert_eq!(classify_sound_edid("FXBulletImpactMetalH", false, false), None);
    }
}
