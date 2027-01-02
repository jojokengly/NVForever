//! Debug overlays (`GizmoConfigGroup`) for soft-body physics.

use bevy::prelude::*;
use std::time::Instant;

/// Gizmo group for soft-body collision shapes and skin-weight dots.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct SoftBodyGizmos;

/// Cycle mode for the debug shapes overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShapesDebugMode {
    #[default]
    Off,
    ShapesAndWeights,
    ShapesOnly,
}

impl ShapesDebugMode {
    /// Cycles `Off -> ShapesAndWeights -> ShapesOnly -> Off`.
    #[cfg(test)]
    pub fn cycle(self) -> Self {
        match self {
            Self::Off => Self::ShapesAndWeights,
            Self::ShapesAndWeights => Self::ShapesOnly,
            Self::ShapesOnly => Self::Off,
        }
    }

    pub fn show_shapes(self) -> bool {
        matches!(self, Self::ShapesAndWeights | Self::ShapesOnly)
    }

    pub fn show_weights(self) -> bool {
        matches!(self, Self::ShapesAndWeights)
    }
}

/// Kind of soft-body debug sphere drawn in the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugShapeKind {
    Primary,
    Secondary,
    MalePrimary,
}

/// Debug sphere entry representing one soft-body collision volume.
#[derive(Debug, Clone, Copy)]
pub struct DebugShapeSphere {
    pub center: Vec3,
    pub radius: f32,
    pub kind: DebugShapeKind,
    pub compressed: bool,
}

/// Debug capsule entry representing an arm, hand, or weapon collider.
#[derive(Debug, Clone, Copy)]
pub struct DebugShapeCapsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    pub is_weapon: bool,
}

/// Debug marker representing a sampled skin-weight vertex in world space.
#[derive(Debug, Clone, Copy)]
pub struct DebugWeightDot {
    pub world_pos: Vec3,
    pub is_chest: bool,
    pub is_secondary: bool,
    pub weight: f32,
}

/// Color for a skin-weight dot: pink for chest/primary, orange for secondary, grey for stiff,
/// with saturation and brightness scaled by `weight`.
pub fn weight_dot_color(dot: &DebugWeightDot) -> Color {
    let w = if dot.weight.is_finite() {
        dot.weight.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if w <= 0.01 || (!dot.is_chest && !dot.is_secondary) {
        let v = 0.25 + 0.25 * w;
        return Color::srgb(v, v, v);
    }

    let base_grey = 0.22 + 0.13 * w;
    let (tr, tg, tb) = if dot.is_chest {
        (1.0, 0.42, 0.72) // pink for chest/primary
    } else {
        (1.0, 0.55, 0.12) // orange for secondary
    };
    Color::srgb(
        base_grey + (tr - base_grey) * w,
        base_grey + (tg - base_grey) * w,
        base_grey + (tb - base_grey) * w,
    )
}

/// Computes an orthonormal basis `(u, v)` perpendicular to `axis`.
fn perpendicular_basis(axis: Vec3) -> (Vec3, Vec3) {
    let dir = axis.normalize_or_zero();
    let reference = if dir.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let u = dir.cross(reference).normalize_or_zero();
    let v = dir.cross(u).normalize_or_zero();
    (u, v)
}

/// Draws all soft-body spheres, capsules, and weight dots across the entire crowd with no cap.
///
/// Compressed spheres turn bright red. Returns elapsed drawing time in microseconds for logging.
pub fn draw_debug_overlays(
    gizmos: &mut Gizmos<SoftBodyGizmos>,
    spheres: &[DebugShapeSphere],
    capsules: &[DebugShapeCapsule],
    dots: &[DebugWeightDot],
    show_shapes: bool,
    show_weights: bool,
) -> u64 {
    let start = Instant::now();

    if show_shapes {
        let red = Color::srgb(1.0, 0.12, 0.12);
        let primary_col = Color::srgb(0.25, 1.0, 0.55);
        let secondary_col = Color::srgb(1.0, 0.65, 0.20);
        let male_primary_col = Color::srgb(0.35, 0.75, 1.0);
        let arm_col = Color::srgb(0.25, 0.85, 1.0);
        let weapon_col = Color::srgb(1.0, 0.90, 0.20);

        for s in spheres {
            if !s.center.is_finite() || !s.radius.is_finite() || s.radius <= 0.0 {
                continue;
            }
            let color = if s.compressed {
                red
            } else {
                match s.kind {
                    DebugShapeKind::Primary => primary_col,
                    DebugShapeKind::Secondary => secondary_col,
                    DebugShapeKind::MalePrimary => male_primary_col,
                }
            };
            gizmos.sphere(Isometry3d::from_translation(s.center), s.radius, color);
        }

        for c in capsules {
            if !c.a.is_finite() || !c.b.is_finite() || !c.radius.is_finite() || c.radius <= 0.0 {
                continue;
            }
            let color = if c.is_weapon { weapon_col } else { arm_col };
            gizmos.sphere(Isometry3d::from_translation(c.a), c.radius, color);
            let axis = c.b - c.a;
            if axis.length_squared() > 1e-6 {
                gizmos.sphere(Isometry3d::from_translation(c.b), c.radius, color);
                let (u, v) = perpendicular_basis(axis);
                let r = c.radius;
                for offset in [u * r, -u * r, v * r, -v * r] {
                    gizmos.line(c.a + offset, c.b + offset, color);
                }
            }
        }
    }

    if show_weights {
        const HALF: f32 = 0.6;
        for dot in dots {
            if !dot.world_pos.is_finite() {
                continue;
            }
            let p = dot.world_pos;
            let color = weight_dot_color(dot);
            gizmos.line(p - Vec3::X * HALF, p + Vec3::X * HALF, color);
            gizmos.line(p - Vec3::Y * HALF, p + Vec3::Y * HALF, color);
            gizmos.line(p - Vec3::Z * HALF, p + Vec3::Z * HALF, color);
        }
    }

    start.elapsed().as_micros() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_debug_mode_cycles_in_order() {
        let m0 = ShapesDebugMode::Off;
        assert!(!m0.show_shapes() && !m0.show_weights());

        let m1 = m0.cycle();
        assert_eq!(m1, ShapesDebugMode::ShapesAndWeights);
        assert!(m1.show_shapes() && m1.show_weights());

        let m2 = m1.cycle();
        assert_eq!(m2, ShapesDebugMode::ShapesOnly);
        assert!(m2.show_shapes() && !m2.show_weights());

        assert_eq!(m2.cycle(), ShapesDebugMode::Off);
    }

    #[test]
    fn weight_dot_color_maps_regions_and_scales_by_weight() {
        let chest_hi = weight_dot_color(&DebugWeightDot {
            world_pos: Vec3::ZERO,
            is_chest: true,
            is_secondary: false,
            weight: 1.0,
        })
        .to_srgba();
        let chest_lo = weight_dot_color(&DebugWeightDot {
            world_pos: Vec3::ZERO,
            is_chest: true,
            is_secondary: false,
            weight: 0.25,
        })
        .to_srgba();
        let secondary_hi = weight_dot_color(&DebugWeightDot {
            world_pos: Vec3::ZERO,
            is_chest: false,
            is_secondary: true,
            weight: 1.0,
        })
        .to_srgba();
        let stiff = weight_dot_color(&DebugWeightDot {
            world_pos: Vec3::ZERO,
            is_chest: false,
            is_secondary: false,
            weight: 0.8,
        })
        .to_srgba();

        // Pink has higher blue than orange; orange has higher green than blue.
        assert!(chest_hi.red > chest_hi.green && chest_hi.blue > chest_hi.green);
        assert!(secondary_hi.red > secondary_hi.green && secondary_hi.green > secondary_hi.blue);
        // Stronger weight produces brighter color.
        assert!(chest_hi.red > chest_lo.red);
        // Stiff dots are neutral grey.
        assert!((stiff.red - stiff.green).abs() < 1e-5 && (stiff.green - stiff.blue).abs() < 1e-5);
    }
}
