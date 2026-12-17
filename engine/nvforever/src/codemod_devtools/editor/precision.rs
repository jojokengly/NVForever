//! [design] World axes in game units. Only screen-space hit testing uses pixels.
use super::*;
use fnv_phys::{Filter, Key, PhysWorld};
use fnv_util::words::tr;

const AXES: [Vec3; 3] = [Vec3::X, Vec3::NEG_Z, Vec3::Y];
const REACH: f32 = 20000.;

// [design] Draw the handles on the same perspective rays at a shorter
// distance. A solid mesh can otherwise completely hide its own controls.
// Keep the original game-space axis for hit testing and drag calculations.
fn foreground(camera: Vec3, base: Vec3, length: f32) -> (Vec3, f32) {
    let fraction = (48.0 / camera.distance(base).max(1.)).min(1.);
    (camera.lerp(base, fraction), length * fraction)
}

struct Drag {
    target: Target,
    axis: usize,
    start: Pose,
    anchor: f32,
}

pub(super) struct Precision {
    locked: [bool; 3],
    grid: bool,
    spacing: f32,
    angles: bool,
    degrees: f32,
    surface: bool,
    drop_requested: bool,
    preview: bool,
    message: &'static str,
    target: Option<Target>,
    drag: Option<Drag>,
    dropped: Option<Pose>,
}
impl Default for Precision {
    fn default() -> Self {
        Self {
            locked: [false; 3],
            grid: false,
            spacing: 16.,
            angles: false,
            degrees: 15.,
            surface: false,
            drop_requested: false,
            preview: false,
            message: "",
            target: None,
            drag: None,
            dropped: None,
        }
    }
}

// Closest point on an infinite axis to the forward cursor ray. Reject
// end-on views where tiny pointer changes would cause very large jumps.
fn along(ray: Ray3d, base: Vec3, axis: Vec3) -> Option<f32> {
    let offset = ray.origin - base;
    let direction = *ray.direction;
    let cosine = direction.dot(axis);
    let denom = 1. - cosine * cosine;
    if denom < 0.0025 {
        return None;
    }
    let t = (cosine * offset.dot(axis) - offset.dot(direction)) / denom;
    let value = offset.dot(axis) + t * cosine;
    (t >= 0. && value.is_finite()).then_some(value)
}

fn proximity(cursor: Vec2, base: Vec2, end: Vec2) -> Option<f32> {
    let line = end - base;
    let delta = cursor - base;
    if delta.length_squared() < 14. * 14. || line.length_squared() < 20. * 20. {
        return None;
    }
    let t = delta.dot(line) / line.length_squared();
    let distance = (delta - line * t.min(1.)).length_squared();
    (t > 0. && distance <= 8. * 8.).then_some(distance)
}

fn snapped(value: f32, step: f32) -> f32 {
    (value / step).round() * step
}

// Snap the bottom of an existing reference collider. Objects without
// reference bounds (including vehicle handles) use their pivot instead.
fn landing(
    world: &mut PhysWorld,
    target: Target,
    old: Pose,
    pose: Pose,
    lift: f32,
) -> Option<([f32; 3], f32)> {
    let mut filter = Filter {
        no_dynamic: true,
        no_actors: true,
        ..default()
    };
    let mut offset = 0.;
    if let Target::Ref(id) = target {
        filter.exclude.push(Key::Ref(id));
        if let Some((lo, _)) = world.ref_collision_box(id) {
            offset = (old.pos[2] - lo[2]) * pose.scale / old.scale;
        }
    }
    let mut origin = pose.pos;
    origin[2] += lift;
    let down = [0., 0., -1.];
    let hit = world
        .queries_for_ray(origin, down, REACH, &filter)
        .ray(origin, down, REACH, &filter)?;
    if hit.normal[2] <= 0. || hit.distance <= 0. {
        return None;
    }
    let z = hit.point[2] + offset;
    (z.abs() <= 10_000_000.).then_some((hit.point, z))
}

impl Precision {
    pub(super) fn ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Lock position"));
            for (lock, label) in self.locked.iter_mut().zip(["X", "Y", "Z"]) {
                ui.toggle_value(lock, label);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.grid, tr("Grid"));
            ui.add(
                egui::DragValue::new(&mut self.spacing)
                    .range(0.25..=4096.)
                    .speed(0.25),
            );
            ui.checkbox(&mut self.angles, tr("Angle snap"));
            ui.add(
                egui::DragValue::new(&mut self.degrees)
                    .range(0.1..=180.)
                    .suffix("°"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled(
                !self.locked[2],
                egui::Checkbox::new(&mut self.surface, tr("Follow ground")),
            );
            let response =
                ui.add_enabled(!self.locked[2], egui::Button::new(tr("Drop to surface")));
            self.preview = response.hovered();
            self.drop_requested |= response.clicked();
        });
        if !self.message.is_empty() {
            ui.small(self.message);
        }
    }

    fn quantize(&self, old: Pose, mut pose: Pose) -> Pose {
        for i in 0..3 {
            if self.locked[i] {
                pose.pos[i] = old.pos[i]
            } else if self.grid && pose.pos[i] != old.pos[i] {
                pose.pos[i] = snapped(pose.pos[i], self.spacing)
            }
            if self.angles && pose.rot[i] != old.rot[i] {
                pose.rot[i] = snapped(pose.rot[i], self.degrees.to_radians())
            }
        }
        pose
    }

    pub(super) fn constrain(&self, old: Pose, proposed: Pose, scene: &mut Scene) -> Pose {
        if !proposed.valid() {
            return proposed;
        }
        if self.dropped == Some(proposed) {
            return proposed;
        }
        let mut p = self.quantize(old, proposed);
        // Explicit vertical axis drags take precedence over ground following.
        if self.surface
            && !self.locked[2]
            && self.drag.as_ref().is_none_or(|d| d.axis != 2)
            && p.pos != old.pos
            && p.valid()
        {
            if let (Some(target), Some(phys)) = (self.target, scene.physics.as_deref_mut()) {
                if let Some((_, z)) = landing(&mut phys.world, target, old, p, 32.) {
                    p.pos[2] = z
                }
            }
        }
        p
    }

    fn grid_guide(&self, p: Pose, gizmos: &mut Gizmos) {
        if !self.grid {
            return;
        }
        let [x, y, z] = p.pos;
        let x = snapped(x, self.spacing);
        let y = snapped(y, self.spacing);
        let size = self.spacing * 5.;
        for i in -5..=5 {
            let d = self.spacing * i as f32;
            let color = Color::srgba(0.5, 0.8, 1., if i == 0 { 0.75 } else { 0.3 });
            gizmos.line(
                to_bevy([x + d, y - size, z]),
                to_bevy([x + d, y + size, z]),
                color,
            );
            gizmos.line(
                to_bevy([x - size, y + d, z]),
                to_bevy([x + size, y + d, z]),
                color,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn gizmo(
        &mut self,
        scene: &mut Scene,
        controls: &Controls,
        camera: &Camera,
        flight: &Transform,
        cursor: Option<Vec2>,
        selection: Option<&Selection>,
        gizmos: &mut Gizmos,
    ) -> (bool, Option<Pose>) {
        let drop_now = std::mem::take(&mut self.drop_requested);
        let preview = std::mem::take(&mut self.preview);
        self.dropped = None;
        let target = selection.map(|s| s.target);
        if self.target != target {
            self.drag = None;
            self.message = "";
            self.target = target;
        }
        let Some(s) = selection else {
            if drop_now {
                self.message = tr("Select an object first")
            }
            return (false, None);
        };
        let p = s.pose;
        let base = to_bevy(p.pos);
        self.grid_guide(p, gizmos);
        if (drop_now || preview || self.surface) && !self.locked[2] {
            let result = scene
                .physics
                .as_deref_mut()
                .and_then(|phys| landing(&mut phys.world, s.target, p, p, 0.));
            if let Some((hit, z)) = result {
                let end = to_bevy(hit);
                let color = Color::srgb(1., 0.78, 0.14);
                gizmos.line(base, end, color);
                for axis in [Vec3::X, Vec3::Z] {
                    gizmos.line(end - axis * 6., end + axis * 6., color);
                }
                if drop_now {
                    self.drag = None;
                    let mut pose = p;
                    pose.pos[2] = z;
                    self.dropped = Some(pose);
                    self.message = "";
                    return (true, Some(pose));
                }
            } else if drop_now {
                self.message = tr("No solid surface below selection");
                return (true, None);
            }
        }
        let held = controls.buttons.pressed(MouseButton::Left);
        if !held
            || controls.buttons.just_pressed(MouseButton::Left)
            || self
                .drag
                .as_ref()
                .is_some_and(|d| d.target != s.target || self.locked[d.axis])
        {
            self.drag = None
        }
        let transform = GlobalTransform::from(*flight);
        let project = |point| camera.world_to_viewport(&transform, point).ok();
        let origin = project(base);
        // Measure the projected length at the selection's depth, including zoom.
        let probe = (base - flight.translation).length().max(1.) * 0.1;
        let length = origin
            .zip(project(base + flight.right() * probe))
            .map_or(40., |(a, b)| {
                (probe * 90. / a.distance(b).max(0.01)).clamp(1., 5000.)
            });
        let mut nearest = None;
        let mut best = f32::INFINITY;
        for (i, axis) in AXES.into_iter().enumerate() {
            if self.locked[i] {
                continue;
            }
            if let (Some(c), Some(start), Some(end)) =
                (cursor, origin, project(base + axis * length))
            {
                if let Some(distance) = proximity(c, start, end) {
                    if distance < best {
                        nearest = Some(i);
                        best = distance;
                    }
                }
            }
        }
        let active = self.drag.as_ref().map(|d| d.axis).or(nearest);
        let colors = [
            Color::srgb(1., 0.2, 0.2),
            Color::srgb(0.2, 1., 0.3),
            Color::srgb(0.2, 0.6, 1.),
        ];
        let (start, size) = foreground(flight.translation, base, length);
        for (i, axis) in AXES.into_iter().enumerate() {
            let end = start + axis * size;
            if self.locked[i] {
                gizmos.line(start, end, Color::srgba(0.55, 0.55, 0.55, 0.5));
            } else {
                let color = if active == Some(i) {
                    Color::srgb(1., 0.85, 0.12)
                } else {
                    colors[i]
                };
                gizmos.arrow(start, end, color);
                if self.drag.as_ref().is_some_and(|d| d.axis == i) {
                    gizmos.line(start - axis * size * 4., start + axis * size * 4., color);
                }
            }
        }
        let Some(ray) = cursor.and_then(|c| camera.viewport_to_world(&transform, c).ok()) else {
            return (self.drag.is_some(), None);
        };
        if controls.buttons.just_pressed(MouseButton::Left) {
            self.message = "";
            if let Some(axis) = nearest {
                if let Some(anchor) = along(ray, base, AXES[axis]) {
                    self.drag = Some(Drag {
                        target: s.target,
                        axis,
                        start: p,
                        anchor,
                    });
                    return (true, None);
                }
            }
        }
        let Some(d) = &self.drag else {
            return (false, None);
        };
        let Some(value) = along(ray, to_bevy(d.start.pos), AXES[d.axis]) else {
            return (true, None);
        };
        let mut next = p;
        next.pos[d.axis] = d.start.pos[d.axis] + (value - d.anchor);
        (
            true,
            (next.valid() && self.quantize(p, next) != p).then_some(next),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn foreground_handles_stay_on_pick_rays() {
        let eye = Vec3::new(12., 50., -7.);
        for depth in [20., 240., 3000.] {
            let base = eye + Vec3::new(0.4, 0.2, -1.) * depth;
            let (start, size) = foreground(eye, base, depth * 0.1);
            assert!(start.distance(eye) <= 48.001);
            for axis in AXES {
                let drawn = start + size * axis - eye;
                let picked = base + depth * 0.1 * axis - eye;
                assert!(drawn.normalize().dot(picked.normalize()) > 0.99999);
            }
        }
    }
    #[test]
    fn center_stays_free_and_end_on_axes_are_ignored() {
        let hit = |x, y| proximity(Vec2::new(x, y), Vec2::ZERO, Vec2::new(90., 0.)).is_some();
        assert!(!hit(10., 0.) && !hit(-20., 0.) && !hit(50., 10.));
        assert!(hit(60., 4.) && hit(94., 0.));
        assert_eq!(
            along(Ray3d::new(Vec3::ZERO, Dir3::X), Vec3::ZERO, Vec3::X),
            None
        );
    }
    #[test]
    fn axis_drag_preserves_the_pick_offset_in_game_space() {
        for axis in AXES {
            let normal = if axis == Vec3::Y { Vec3::X } else { Vec3::Y };
            let ray = |distance: f32| {
                Ray3d::new(
                    normal * 100.,
                    Dir3::new(axis * distance - normal * 100.).unwrap(),
                )
            };
            let a = along(ray(20.), Vec3::ZERO, axis).unwrap();
            let b = along(ray(-15.), Vec3::ZERO, axis).unwrap();
            assert!((b - a + 35.).abs() < 0.001);
        }
    }
    #[test]
    fn snap_preserves_locks_scale_and_untouched_components() {
        let tool = Precision {
            grid: true,
            angles: true,
            locked: [true, false, false],
            ..default()
        };
        let old = Pose {
            rot: [0.11, 0., 0.],
            ..Pose::at([3., 5., 7.])
        };
        let next = tool.quantize(
            old,
            Pose {
                pos: [22., -25., 7.],
                rot: [0.11, 29f32.to_radians(), 0.],
                scale: 2.,
            },
        );
        assert_eq!(next.pos, [3., -32., 7.]);
        assert_eq!(next.rot[0], 0.11);
        assert!((next.rot[1].to_degrees() - 30.).abs() < 0.001);
        assert_eq!(next.scale, 2.);
    }
    #[test]
    fn drop_ignores_self_and_places_collider_bottom_on_floor() {
        let mut world = PhysWorld::new(default());
        let pose = Pose::at([0., 0., 100.]);
        assert!(world.add_static_box(10, pose.pos, [5.; 3]));
        assert!(landing(&mut world, Target::Ref(10), pose, pose, 0.).is_none());
        assert!(world.add_static_box(11, [0., 0., -5.], [50., 50., 5.]));
        let (_, z) = landing(&mut world, Target::Ref(10), pose, pose, 0.).unwrap();
        assert!((z - 5.).abs() < 0.01);
        let scaled = Pose { scale: 2., ..pose };
        let (_, z) = landing(&mut world, Target::Ref(10), pose, scaled, 0.).unwrap();
        assert!((z - 10.).abs() < 0.01);
        let beyond = Pose::at([100., 100., 100.]);
        assert!(landing(&mut world, Target::Ref(10), pose, beyond, 0.).is_none());
    }
}
