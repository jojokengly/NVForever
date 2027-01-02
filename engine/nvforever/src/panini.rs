//! Analytical Panini stereographic cylindrical projection for wide and ultrawide
//! displays (`Display › Screen`: `panini-projection`, `panini-strength`) [design].
//!
//! Traditional rectilinear perspective stretches objects horizontally toward the left and
//! right edges by `sec(phi)` at azimuth `phi`, which becomes pronounced on 21:9 and 32:9
//! monitors under Hor+ FOV scaling. Panini projection projects rays from the unit cylinder
//! `(sin(phi), y * cos(phi), cos(phi))` through `(0, 0, -d)` with `d in [0, 1]`:
//!
//! - `d = 0`: exact rectilinear perspective (identity).
//! - `d = 1`: full stereographic cylindrical projection (1:1 local horizontal/vertical
//!   aspect ratio along the horizon, zero peripheral stretching).
//! - For every `d`, vertical lines of constant azimuth stay strictly straight.
//!
//! The isotropic scale `scale = 1 + d / cos(phi_max)` maps the four screen corners
//! `(±1, ±1)` exactly onto the perspective frame corners `(±1, ±1)`, keeping the entire
//! horizontal field of view inside `[0, 1] × [0, 1]` with zero out-of-bounds sampling and
//! zero black bars.
//!
//! Applied in `imagespace.wesl` only to the 3D world view (never HUD/UI menus), and
//! automatically bypassed in the character creator studio, weapon scopes, V.A.T.S.
//! targeting, while the Pip-Boy menu is raised, while the console or in-game editor is
//! open, and during minigame tables (darts, pool, poker, etc.) so 2D overlays and 3D
//! cursor raycasts stay pixel-aligned.

use bevy::prelude::*;
use nvf_play::panini::PaniniWarp;
#[cfg(test)]
pub use nvf_play::panini::{panini_uv_to_rectilinear_uv, rectilinear_uv_to_panini_uv};

/// Default Panini compression distance `d` when enabled (`50%`) [design].
pub const DEFAULT_STRENGTH: f32 = 0.50;

const MIN_VFOV_RAD: f32 = 0.01;
const MAX_VFOV_RAD: f32 = std::f32::consts::PI - 0.01;
const MIN_ASPECT: f32 = 0.1;
const MAX_ASPECT: f32 = 16.0;

/// User-facing Panini projection settings (`Display › Screen`) [design].
///
/// Off by default (`enabled: false`), leaving standard perspective bit-identical with zero
/// extra GPU work.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct PaniniSettings {
    pub enabled: bool,
    pub strength: f32,
}

impl Default for PaniniSettings {
    fn default() -> Self {
        Self { enabled: false, strength: DEFAULT_STRENGTH }
    }
}

/// Effective Panini strength `d` (`0.0..=1.0`) for the current frame [design].
///
/// Returns `0.0` (exact perspective no-op) when disabled or when the 3D view hosts a
/// mode that relies on unwarped perspective alignment (character creator studio, weapon
/// scope, V.A.T.S. targeting, or fully raised Pip-Boy menu). While the Pip-Boy eases up
/// or down (`pipboy_ease` in `0.0..=1.0`), smoothly fades the warp out so there is no
/// abrupt jump.
pub fn effective_strength(
    settings: PaniniSettings,
    in_studio: bool,
    pipboy_ease: f32,
    scoped: bool,
    vats_marking: bool,
) -> f32 {
    if !settings.enabled
        || in_studio
        || scoped
        || vats_marking
        || !settings.strength.is_finite()
    {
        return 0.0;
    }
    let base = settings.strength.clamp(0.0, 1.0);
    if base <= 0.0 {
        return 0.0;
    }
    let pip = if pipboy_ease.is_finite() { pipboy_ease.clamp(0.0, 1.0) } else { 0.0 };
    (base * (1.0 - pip)).clamp(0.0, 1.0)
}

/// Effective Panini strength `d` (`0.0..=1.0`) for the current frame, also returning
/// `0.0` while an exact-pointer overlay is active (open console, in-game editor, or
/// minigame table such as darts, pool, or poker) [design].
pub fn effective_strength_with_overlays(
    settings: PaniniSettings,
    in_studio: bool,
    pipboy_ease: f32,
    scoped: bool,
    vats_marking: bool,
    exact_overlay_open: bool,
) -> f32 {
    if exact_overlay_open {
        return 0.0;
    }
    effective_strength(settings, in_studio, pipboy_ease, scoped, vats_marking)
}

/// Packs analytical Panini projection parameters for `ImageSpaceGrade::panini` [design]:
/// - `x`: compression distance `d` (`0.0` = inactive no-op, up to `1.0`)
/// - `y`: `tan(hfov / 2) / scale`
/// - `z`: `1.0 / scale`, where `scale = 1.0 + d / cos(hfov / 2)`
/// - `w`: `0.0` (reserved)
///
/// Returns `Vec4::ZERO` whenever `strength <= 0.0` or any input is non-finite / non-positive.
pub fn uniform_params(vfov_rad: f32, aspect_ratio: f32, strength: f32) -> Vec4 {
    if !strength.is_finite()
        || strength <= 0.0
        || !vfov_rad.is_finite()
        || !aspect_ratio.is_finite()
        || vfov_rad <= 0.0
        || aspect_ratio <= 0.0
    {
        return Vec4::ZERO;
    }
    let d = strength.clamp(0.0, 1.0);
    let vfov = vfov_rad.clamp(MIN_VFOV_RAD, MAX_VFOV_RAD);
    let aspect = aspect_ratio.clamp(MIN_ASPECT, MAX_ASPECT);
    let tan_y = (vfov * 0.5).tan();
    let tan_x = tan_y * aspect;
    let cos_max = 1.0 / (1.0 + tan_x * tan_x).sqrt();
    let scale = 1.0 + d / cos_max;
    Vec4::new(d, tan_x / scale, 1.0 / scale, 0.0)
}

/// Inverse Panini mapping from output screen UV (`0..=1`) to source perspective UV (`0..=1`).
/// Exact CPU mirror of `imagespace.wesl::panini_uv`.
#[cfg(test)]
pub fn panini_uv(uv: Vec2, params: Vec4) -> Vec2 {
    panini_uv_to_rectilinear_uv(uv, params)
}

pub struct PaniniPlugin;

impl Plugin for PaniniPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PaniniSettings>().add_systems(
            PostUpdate,
            update_panini.after(bevy::camera::CameraUpdateSystems),
        );
    }
}

/// Writes `ImageSpaceGrade::panini` and [`PaniniWarp`] on every graded 3D perspective
/// camera after `CameraUpdateSystems` has updated `aspect_ratio` and any split-screen FOV
/// adjustment.
#[allow(clippy::too_many_arguments)]
fn update_panini(
    mut commands: Commands,
    settings: Res<PaniniSettings>,
    creator: Option<Res<nvf_play::creator::CreatorMenu>>,
    pip: Option<Res<nvf_play::pipboy::PipBoy>>,
    scope: Option<Res<nvf_play::aim_zoom::Scope>>,
    vats: Option<Res<nvf_play::vats_mode::VatsMode>>,
    console: Option<Res<nvf_play::console::Console>>,
    editor: Option<Res<nvf_play::editor::Editor>>,
    minigames: Option<Res<nvf_play::minigame_hooks::MinigameState>>,
    mut cams: Query<(Entity, &Projection, &mut crate::imagespace::ImageSpaceGrade, Option<&mut PaniniWarp>)>,
) {
    let in_studio = creator.as_deref().is_some_and(nvf_play::creator::CreatorMenu::in_studio);
    let pip_ref = pip.as_deref();
    let pipboy = pip_ref
        .filter(|p| p.on_arm() && !p.live)
        .map_or(0.0, |p| crate::player_body::pipboy_ease(p.clip_time));
    let scoped = scope.as_deref().is_some_and(|s| s.on);
    let vats_active = vats
        .as_deref()
        .is_some_and(|v| v.active() || v.real_time_active());
    let exact_overlay_open = pip_ref.is_some_and(|p| p.on_arm() && p.live)
        || console.as_deref().is_some_and(|c| c.open)
        || editor.as_deref().is_some_and(|e| e.on)
        || minigames.as_deref().is_some_and(|m| m.table_open || m.poker_open);
    let d = effective_strength_with_overlays(
        *settings,
        in_studio,
        pipboy,
        scoped,
        vats_active,
        exact_overlay_open,
    );
    for (entity, projection, mut grade, warp) in &mut cams {
        let want = match projection {
            Projection::Perspective(p) if d > 0.0 => uniform_params(p.fov, p.aspect_ratio, d),
            _ => Vec4::ZERO,
        };
        if grade.panini != want {
            grade.panini = want;
        }
        match warp {
            Some(mut w) => {
                if w.0 != want {
                    w.0 = want;
                }
            }
            None if want != Vec4::ZERO => {
                commands.entity(entity).insert(PaniniWarp(want));
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imagespace::ImageSpaceGrade;

    fn forward_panini_ndc(ray: Vec3, vfov_rad: f32, aspect: f32, d: f32) -> (Vec2, Vec2) {
        let tan_y = (vfov_rad * 0.5).tan();
        let tan_x = tan_y * aspect;
        let cos_max = 1.0 / (1.0 + tan_x * tan_x).sqrt();
        let scale = 1.0 + d / cos_max;
        let persp_ndc = Vec2::new((ray.x / ray.z) / tan_x, (ray.y / ray.z) / tan_y);
        let r_xz = ray.x.hypot(ray.z);
        let sin_phi = ray.x / r_xz;
        let cos_phi = ray.z / r_xz;
        let panini_ndc = Vec2::new(
            (sin_phi / (cos_phi + d)) * (scale / tan_x),
            ((ray.y / r_xz) / (cos_phi + d)) * (scale / tan_y),
        );
        (panini_ndc, persp_ndc)
    }

    #[test]
    fn default_settings_are_off_and_zero_cost() {
        let s = PaniniSettings::default();
        assert!(!s.enabled);
        assert_eq!(s.strength, DEFAULT_STRENGTH);
        let d = effective_strength(s, false, 0.0, false, false);
        assert_eq!(d, 0.0);
        let params = uniform_params(nvf_play::free_cam::vertical_fov(75.0), 21.0 / 9.0, d);
        assert_eq!(params, Vec4::ZERO);
        let uv = Vec2::new(0.17, 0.83);
        assert_eq!(panini_uv(uv, params), uv);
    }

    #[test]
    fn zero_strength_is_exact_identity() {
        let vfov = nvf_play::free_cam::vertical_fov(90.0);
        let params = uniform_params(vfov, 32.0 / 9.0, 0.0);
        assert_eq!(params, Vec4::ZERO);
        for iu in 0..=10 {
            for iv in 0..=10 {
                let uv = Vec2::new(iu as f32 / 10.0, iv as f32 / 10.0);
                assert_eq!(panini_uv(uv, params), uv);
            }
        }
    }

    #[test]
    fn vertical_lines_stay_straight() {
        let vfov = nvf_play::free_cam::vertical_fov(90.0);
        for aspect in [16.0 / 9.0, 21.0 / 9.0, 32.0 / 9.0] {
            for d in [0.25, 0.5, 0.75, 1.0] {
                let params = uniform_params(vfov, aspect, d);
                for iu in 0..=20 {
                    let u = iu as f32 / 20.0;
                    let ref_x = panini_uv(Vec2::new(u, 0.5), params).x;
                    for iv in 0..=20 {
                        let v = iv as f32 / 20.0;
                        let got_x = panini_uv(Vec2::new(u, v), params).x;
                        assert!(
                            (got_x - ref_x).abs() < 1e-6,
                            "aspect={aspect} d={d} u={u} v={v}: {got_x} != {ref_x}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn symmetry_center_and_monotonicity() {
        let vfov = nvf_play::free_cam::vertical_fov(85.0);
        let params = uniform_params(vfov, 32.0 / 9.0, 0.75);
        let center = panini_uv(Vec2::splat(0.5), params);
        assert!((center - Vec2::splat(0.5)).length() < 1e-6);

        // Odd symmetry around (0.5, 0.5) in both axes.
        for iu in 0..=10 {
            for iv in 0..=10 {
                let u = iu as f32 / 10.0;
                let v = iv as f32 / 10.0;
                let a = panini_uv(Vec2::new(u, v), params);
                let b = panini_uv(Vec2::new(1.0 - u, 1.0 - v), params);
                assert!(((a.x + b.x) - 1.0).abs() < 1e-5, "u={u} v={v}: {a} vs {b}");
                assert!(((a.y + b.y) - 1.0).abs() < 1e-5, "u={u} v={v}: {a} vs {b}");
            }
        }

        // Strict monotonicity along horizontal and vertical slices.
        for iv in [0, 5, 10] {
            let v = iv as f32 / 10.0;
            let mut prev = -1.0_f32;
            for iu in 0..=20 {
                let x = panini_uv(Vec2::new(iu as f32 / 20.0, v), params).x;
                assert!(x > prev, "not monotonic in x at v={v}: {x} <= {prev}");
                prev = x;
            }
        }
        for iu in [0, 5, 10] {
            let u = iu as f32 / 10.0;
            let mut prev = -1.0_f32;
            for iv in 0..=20 {
                let y = panini_uv(Vec2::new(u, iv as f32 / 20.0), params).y;
                assert!(y > prev, "not monotonic in y at u={u}: {y} <= {prev}");
                prev = y;
            }
        }
    }

    #[test]
    fn full_screen_containment_and_exact_corners_across_aspects_and_fovs() {
        for aspect in [4.0 / 3.0, 16.0 / 9.0, 21.0 / 9.0, 32.0 / 9.0] {
            for fov_deg in [55.0_f32, 75.0, 90.0, 110.0] {
                let vfov = nvf_play::free_cam::vertical_fov(fov_deg);
                for d in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
                    let params = uniform_params(vfov, aspect, d);
                    for iu in 0..=20 {
                        for iv in 0..=20 {
                            let uv = Vec2::new(iu as f32 / 20.0, iv as f32 / 20.0);
                            let src = panini_uv(uv, params);
                            assert!(
                                (0.0..=1.0).contains(&src.x) && (0.0..=1.0).contains(&src.y),
                                "out of bounds aspect={aspect} fov={fov_deg} d={d} uv={uv} -> {src}"
                            );
                        }
                    }
                    // The four corners stay pinned to the four corners of the perspective frame.
                    for corner in [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE] {
                        let got = panini_uv(corner, params);
                        assert!(
                            (got - corner).length() < 1e-5,
                            "corner drift aspect={aspect} fov={fov_deg} d={d}: {corner} -> {got}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn forward_inverse_round_trip_and_peripheral_aspect_correction() {
        let vfov = nvf_play::free_cam::vertical_fov(75.0);
        let aspect = 32.0 / 9.0;
        let tan_y = (vfov * 0.5).tan();
        let tan_x = tan_y * aspect;

        for d in [0.25_f32, 0.5, 0.75, 1.0] {
            let params = uniform_params(vfov, aspect, d);
            for fx in [-1.0_f32, -0.6, -0.2, 0.0, 0.2, 0.6, 1.0] {
                for fy in [-0.8_f32, -0.3, 0.0, 0.3, 0.8] {
                    let ray = Vec3::new(fx * tan_x, fy * tan_y, 1.0);
                    let (panini_ndc, persp_ndc) = forward_panini_ndc(ray, vfov, aspect, d);
                    let got_uv = panini_uv(panini_ndc * 0.5 + Vec2::splat(0.5), params);
                    let got_ndc = got_uv * 2.0 - Vec2::ONE;
                    assert!(
                        (got_ndc - persp_ndc).length() < 1e-5,
                        "round-trip error d={d}: got {got_ndc}, expected {persp_ndc}"
                    );
                }
            }
        }

        // At 55 deg off-center on the horizon, perspective stretches horizontally by sec(55 deg)
        // (~1.74x), whereas full stereographic Panini (d = 1.0) restores a 1.00x local aspect.
        let phi = 55.0_f32.to_radians();
        let eps = 1e-3_f32;
        let (p_hi, r_hi) = forward_panini_ndc(Vec3::new((phi + eps).sin(), 0.0, (phi + eps).cos()), vfov, aspect, 1.0);
        let (p_lo, r_lo) = forward_panini_ndc(Vec3::new((phi - eps).sin(), 0.0, (phi - eps).cos()), vfov, aspect, 1.0);
        let (pv_hi, rv_hi) = forward_panini_ndc(Vec3::new(phi.sin(), eps.tan(), phi.cos()), vfov, aspect, 1.0);
        let (pv_lo, rv_lo) = forward_panini_ndc(Vec3::new(phi.sin(), (-eps).tan(), phi.cos()), vfov, aspect, 1.0);
        let persp_stretch = (aspect * (r_hi.x - r_lo.x)) / (rv_hi.y - rv_lo.y);
        let panini_stretch = (aspect * (p_hi.x - p_lo.x)) / (pv_hi.y - pv_lo.y);
        assert!((persp_stretch - 1.0 / phi.cos()).abs() < 0.01, "persp={persp_stretch}");
        assert!((panini_stretch - 1.0).abs() < 0.01, "panini={panini_stretch}");
    }

    #[test]
    fn bypasses_special_camera_modes_and_handles_invalid_inputs() {
        let on = PaniniSettings { enabled: true, strength: 0.8 };
        assert!((effective_strength(on, false, 0.0, false, false) - 0.8).abs() < 1e-6);
        assert_eq!(effective_strength(on, true, 0.0, false, false), 0.0, "studio");
        assert_eq!(effective_strength(on, false, 1.0, false, false), 0.0, "full Pip-Boy");
        assert!((effective_strength(on, false, 0.5, false, false) - 0.4).abs() < 1e-6, "Pip-Boy ease");
        assert_eq!(effective_strength(on, false, 0.0, true, false), 0.0, "weapon scope");
        assert_eq!(effective_strength(on, false, 0.0, false, true), 0.0, "VATS marking");

        assert_eq!(effective_strength(PaniniSettings { enabled: true, strength: f32::NAN }, false, 0.0, false, false), 0.0);
        assert_eq!(uniform_params(f32::NAN, 16.0 / 9.0, 0.5), Vec4::ZERO);
        assert_eq!(uniform_params(1.0, f32::INFINITY, 0.5), Vec4::ZERO);
        assert_eq!(uniform_params(-1.0, 16.0 / 9.0, 0.5), Vec4::ZERO);
        assert_eq!(uniform_params(1.0, 0.0, 0.5), Vec4::ZERO);
        assert_eq!(uniform_params(1.0, 16.0 / 9.0, -0.2), Vec4::ZERO);
    }

    #[test]
    fn update_panini_syncs_live_perspective_camera_and_resets_when_bypassed() {
        let mut app = App::new();
        app.add_plugins(PaniniPlugin);
        let vfov = nvf_play::free_cam::vertical_fov(90.0);
        let aspect = 21.0 / 9.0;
        let cam = app
            .world_mut()
            .spawn((
                Projection::Perspective(PerspectiveProjection { fov: vfov, aspect_ratio: aspect, ..default() }),
                ImageSpaceGrade::default(),
            ))
            .id();

        // Off by default -> exact Vec4::ZERO and no warp component added.
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert!(app.world().get::<PaniniWarp>(cam).is_none());

        // Enabling populates exact analytical uniforms and syncs PaniniWarp.
        app.world_mut().resource_mut::<PaniniSettings>().enabled = true;
        app.update();
        let expected = uniform_params(vfov, aspect, DEFAULT_STRENGTH);
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, expected);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, expected);

        // Raising a weapon scope bypasses Panini cleanly.
        app.insert_resource(nvf_play::aim_zoom::Scope { on: true, ..Default::default() });
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);

        // Lowering the scope restores Panini.
        app.world_mut().resource_mut::<nvf_play::aim_zoom::Scope>().on = false;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, expected);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, expected);

        // Live glance Pip-Boy bypasses Panini cleanly so its projected pointer matches.
        let mut pip = nvf_play::pipboy::PipBoy::default();
        pip.phase = nvf_play::pipboy::Phase::Up;
        pip.frame = nvf_play::pipboy::Frame::Device;
        pip.live = true;
        app.insert_resource(pip);
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);
        *app.world_mut().resource_mut::<nvf_play::pipboy::PipBoy>() = Default::default();
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, expected);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, expected);

        // VATS marking, firing, and real-time modes all bypass Panini cleanly.
        app.init_resource::<nvf_play::vats_mode::VatsMode>();
        app.world_mut().resource_mut::<nvf_play::vats_mode::VatsMode>().phase = nvf_play::vats_mode::Phase::Marking;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);
        app.world_mut().resource_mut::<nvf_play::vats_mode::VatsMode>().phase = nvf_play::vats_mode::Phase::Firing;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);
        *app.world_mut().resource_mut::<nvf_play::vats_mode::VatsMode>() = nvf_play::vats_mode::VatsMode::for_test_real_time();
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);

        // Returning to Off restores Panini, then disabling the setting returns to Vec4::ZERO.
        *app.world_mut().resource_mut::<nvf_play::vats_mode::VatsMode>() = Default::default();
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, expected);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, expected);

        // Open console bypasses Panini cleanly.
        app.init_resource::<nvf_play::console::Console>();
        app.world_mut().resource_mut::<nvf_play::console::Console>().open = true;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);
        app.world_mut().resource_mut::<nvf_play::console::Console>().open = false;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, expected);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, expected);

        // In-game editor bypasses Panini cleanly.
        app.init_resource::<nvf_play::editor::Editor>();
        app.world_mut().resource_mut::<nvf_play::editor::Editor>().on = true;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);
        app.world_mut().resource_mut::<nvf_play::editor::Editor>().on = false;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, expected);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, expected);

        // Minigame tables (darts, pool, poker, etc.) bypass Panini cleanly.
        app.init_resource::<nvf_play::minigame_hooks::MinigameState>();
        app.world_mut().resource_mut::<nvf_play::minigame_hooks::MinigameState>().table_open = true;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);
        app.world_mut().resource_mut::<nvf_play::minigame_hooks::MinigameState>().table_open = false;
        app.world_mut().resource_mut::<nvf_play::minigame_hooks::MinigameState>().poker_open = true;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);
        app.world_mut().resource_mut::<nvf_play::minigame_hooks::MinigameState>().poker_open = false;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, expected);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, expected);

        app.world_mut().resource_mut::<PaniniSettings>().enabled = false;
        app.update();
        assert_eq!(app.world().get::<ImageSpaceGrade>(cam).unwrap().panini, Vec4::ZERO);
        assert_eq!(app.world().get::<PaniniWarp>(cam).unwrap().0, Vec4::ZERO);
    }

    #[test]
    fn uv_helpers_round_trip_at_21_9_and_32_9_and_identity_when_disabled() {
        let off_center = [
            Vec2::new(0.14, 0.36),
            Vec2::new(0.28, 0.64),
            Vec2::new(0.50, 0.50),
            Vec2::new(0.76, 0.39),
            Vec2::new(0.89, 0.61),
        ];
        let vfov = nvf_play::free_cam::vertical_fov(75.0);
        for aspect in [21.0 / 9.0, 32.0 / 9.0] {
            let off_params = uniform_params(vfov, aspect, 0.0);
            for &uv in &off_center {
                assert_eq!(panini_uv_to_rectilinear_uv(uv, off_params), uv);
                assert_eq!(rectilinear_uv_to_panini_uv(uv, off_params), uv);
            }
            for d in [0.25_f32, 0.5, 0.75, 1.0] {
                let params = uniform_params(vfov, aspect, d);
                for &screen_uv in &off_center {
                    let rect_uv = panini_uv_to_rectilinear_uv(screen_uv, params);
                    let back_uv = rectilinear_uv_to_panini_uv(rect_uv, params);
                    assert!(
                        (back_uv - screen_uv).length() < 1e-5,
                        "aspect={aspect} d={d} uv={screen_uv} -> {rect_uv} -> {back_uv}"
                    );
                }
            }
        }
    }
}
