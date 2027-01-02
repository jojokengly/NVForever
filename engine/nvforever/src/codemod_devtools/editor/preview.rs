//! [design] Catalog images are orthographic depth-buffered views of the same
//! mesh parts used for the ghost. No second world camera or simulated reference.
use super::*;
use crate::codemod_gltf::{self, CodeModAssetBudget, ParsedGltfNode};
use nvf_assets::model::ModelCtx;
use nvf_codemods::codemod_p2a::{Phase2aBridge, MAX_MOD_ASSET_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Browser {
    favorites: Vec<Asset>,
    recent: Vec<Asset>,
    #[serde(skip)]
    view: View,
}

#[derive(Default)]
struct View {
    group: usize,
    signature: String,
    dirty: bool,
    selected: Option<Asset>,
    yaw: f32,
    pitch: f32,
    ghost: bool,
    visible: Vec<Asset>,
    cache: VecDeque<(Asset, Thumb)>,
    model: Option<(Asset, Model)>,
    large: Option<Thumb>,
}

enum Thumb {
    Pending(egui::ColorImage),
    Ready(egui::TextureHandle),
    Missing,
}
impl Thumb {
    fn draw(&mut self, ui: &mut egui::Ui, size: f32) -> egui::Response {
        if let Self::Pending(image) = self {
            *self = Self::Ready(ui.ctx().load_texture(
                "catalog mesh",
                std::mem::take(image),
                egui::TextureOptions::LINEAR,
            ));
        }
        if let Self::Ready(texture) = self {
            ui.add(
                egui::Image::new((texture.id(), egui::Vec2::splat(size)))
                    .sense(egui::Sense::click()),
            )
        } else {
            ui.add_sized([size, size], egui::Button::new("—"))
                .on_hover_text("No preview mesh available")
        }
    }
}

// Form IDs for runtime definitions and placed file references can change on reload.
fn same(a: &Asset, b: &Asset) -> bool {
    match (a, b) {
        (Asset::Mod(_, a, k), Asset::Mod(_, b, l))
        | (Asset::File(_, a, k), Asset::File(_, b, l)) => a == b && k == l,
        _ => a == b,
    }
}
impl Browser {
    pub(super) fn filters(&mut self, ui: &mut egui::Ui) -> bool {
        let v = &mut self.view;
        let mut changed = std::mem::take(&mut v.dirty);
        ui.horizontal_wrapped(|ui| {
            for (i, label) in [
                "All",
                "Favorites",
                "Recent",
                "Game",
                "Mod forms",
                "Vehicles",
                "Files",
            ]
            .into_iter()
            .enumerate()
            {
                changed |= ui.selectable_value(&mut v.group, i, label).changed();
            }
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut v.signature)
                        .desired_width(95.)
                        .hint_text("Type · STAT")
                        .char_limit(4),
                )
                .changed();
            if ui.button("Refresh previews").clicked() {
                v.cache.clear();
                v.model = None;
                v.large = None;
            }
        });
        if let Some(asset) = v.selected.clone() {
            ui.horizontal(|ui| {
                if let Some(img) = &mut v.large {
                    img.draw(ui, 128.);
                } else {
                    ui.spinner();
                }
                ui.vertical(|ui| {
                    ui.label(asset.label());
                    let yaw = ui
                        .add(egui::Slider::new(&mut v.yaw, -180.0..=180.).text("Placement yaw °"));
                    let pitch =
                        ui.add(egui::Slider::new(&mut v.pitch, -90.0..=90.).text("View tilt °"));
                    if yaw.changed() || pitch.changed() {
                        v.large = None;
                    }
                    ui.horizontal_wrapped(|ui| {
                        if v.model.as_ref().is_some_and(|(_, m)| m.parts.is_empty()) {
                            ui.label("No mesh available");
                        } else {
                            ui.checkbox(&mut v.ghost, "Ghost");
                        }
                        if ui.button("Reset").clicked() {
                            v.yaw = 0.;
                            v.pitch = 0.;
                            v.large = None;
                        }
                        if ui.button("Close preview").clicked() {
                            v.selected = None;
                            v.model = None;
                            v.large = None;
                        }
                    });
                });
            });
        }
        changed
    }
    pub(super) fn accepts_asset(&self, a: &Asset) -> bool {
        match self.view.group {
            1 => self.favorites.iter().any(|x| same(x, a)),
            2 => self.recent.iter().any(|x| same(x, a)),
            3 => matches!(a, Asset::Game(_)),
            4 => matches!(a, Asset::Mod(..)),
            5 => matches!(a, Asset::Vehicle(..)),
            6 => matches!(a, Asset::File(..)),
            _ => true,
        }
    }
    pub(super) fn accepts(&self, row: &Row) -> bool {
        self.accepts_asset(&row.asset)
            && (self.view.signature.is_empty()
                || matches!(row.asset, Asset::Game(_))
                    && row
                        .name
                        .get(..self.view.signature.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(&self.view.signature)))
    }
    pub(super) fn row(&mut self, ui: &mut egui::Ui, asset: &Asset) {
        let v = &mut self.view;
        let favorite = self.favorites.iter().position(|x| same(x, asset));
        if ui
            .small_button(if favorite.is_some() { "★" } else { "☆" })
            .on_hover_text("Toggle favorite")
            .clicked()
        {
            if let Some(i) = favorite {
                self.favorites.remove(i);
            } else {
                self.favorites.push(asset.clone());
            }
            v.dirty = true;
        }
        let response = if let Some((_, image)) = v.cache.iter_mut().find(|(a, _)| same(a, asset)) {
            image.draw(ui, 32.)
        } else {
            let r = ui.add_sized([32., 32.], egui::Button::new("…"));
            if ui.is_rect_visible(r.rect) && v.visible.len() < 64 {
                v.visible.push(asset.clone());
            }
            r
        };
        if response.on_hover_text("Preview and rotate").clicked() {
            v.selected = Some(asset.clone());
            v.yaw = 0.;
            v.pitch = 0.;
            v.ghost = true;
            v.model = None;
            v.large = None;
        }
    }
    pub(super) fn yaw(&self, a: &Asset) -> f32 {
        if self.view.selected.as_ref().is_some_and(|s| same(s, a)) {
            self.view.yaw.to_radians()
        } else {
            0.
        }
    }
    pub(super) fn picked(&mut self, a: &Asset) {
        self.recent.retain(|x| !same(x, a));
        self.recent.insert(0, a.clone());
        self.recent.truncate(24);
        self.view.dirty = true;
        self.view.ghost = false;
    }
}

#[derive(Default)]
struct Model {
    parts: Vec<(Handle<Mesh>, Mat4)>,
    triangles: Vec<[Vec3; 3]>,
}
impl Model {
    fn capture(&mut self, mesh: &Mesh, m: Mat4) {
        use bevy::mesh::VertexAttributeValues;
        let Ok(VertexAttributeValues::Float32x3(points)) =
            mesh.try_attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            return;
        };
        let Ok(indices) = mesh.try_indices_option() else {
            return;
        };
        let count = indices.map_or(points.len(), |i| i.len()) / 3;
        let stride = count.div_ceil(12000).max(1);
        let limit = 24000usize.saturating_sub(self.triangles.len());
        let mut add = |indices: [usize; 3]| {
            if indices.iter().all(|&i| i < points.len()) {
                let t = indices.map(|i| m.transform_point3(Vec3::from_array(points[i])));
                if t.iter().all(|v| v.is_finite()) {
                    self.triangles.push(t);
                }
            }
        };
        if let Some(indices) = indices {
            let mut it = indices.iter();
            for _ in 0..count.div_ceil(stride).min(limit) {
                let (Some(a), Some(b), Some(c)) = (it.next(), it.next(), it.next()) else {
                    break;
                };
                add([a, b, c]);
                if stride > 1 {
                    let _ = it.nth((stride - 1) * 3 - 1);
                }
            }
        } else {
            for i in (0..count).step_by(stride).take(limit) {
                add([3 * i, 3 * i + 1, 3 * i + 2]);
            }
        }
    }
    fn gltf(&mut self, nodes: Vec<ParsedGltfNode>, parent: Mat4, meshes: &mut Assets<Mesh>) {
        for node in nodes {
            let m = parent * node.transform.to_matrix();
            for p in node.primitives {
                self.capture(&p.mesh, m);
                self.parts.push((meshes.add(p.mesh), m));
            }
            self.gltf(node.children, m, meshes);
        }
    }
    fn render(&self, size: usize, yaw: f32, pitch: f32) -> Thumb {
        if self.triangles.is_empty() {
            return Thumb::Missing;
        }
        let rotation = Quat::from_rotation_x(pitch) * Quat::from_rotation_y(yaw);
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for p in self.triangles.iter().flatten() {
            let p = rotation * *p;
            lo = lo.min(p);
            hi = hi.max(p);
        }
        let scale = size as f32 * 0.87 / (hi - lo).truncate().max_element().max(0.001);
        let center = (lo + hi) * 0.5;
        let mut image = egui::ColorImage::filled([size, size], egui::Color32::from_rgb(25, 31, 40));
        let mut depth = vec![f32::NEG_INFINITY; size * size];
        // Bound work even on assets with thousands of overlapping full-screen faces.
        let mut remaining = size * size * 80;
        for tri in &self.triangles {
            let [a, b, c] = tri.map(|p| {
                (rotation * p - center) * Vec3::new(scale, -scale, scale)
                    + Vec3::splat(size as f32 * 0.5)
            });
            let n = (b - a).cross(c - a);
            if !n.is_finite() || n.z.abs() < 0.0001 {
                continue;
            }
            let light = n.normalize().dot(Vec3::new(-0.4, -0.6, 0.68)).abs();
            let shade = (65. + 175. * light) as u8;
            let color =
                egui::Color32::from_rgb(shade.saturating_sub(20), shade, shade.saturating_add(12));
            let low = a.min(b).min(c).floor().max(Vec3::ZERO).as_uvec3();
            let high = a
                .max(b)
                .max(c)
                .ceil()
                .min(Vec3::splat(size as f32))
                .as_uvec3();
            let area =
                high.x.saturating_sub(low.x) as usize * high.y.saturating_sub(low.y) as usize;
            if area > remaining {
                break;
            }
            remaining -= area;
            for y in low.y..high.y {
                for x in low.x..high.x {
                    let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a.truncate();
                    let u = q.perp_dot((c - a).truncate()) / n.z;
                    let v = (b - a).truncate().perp_dot(q) / n.z;
                    let z = a.z + u * (b.z - a.z) + v * (c.z - a.z);
                    let i = y as usize * size + x as usize;
                    if u >= 0. && v >= 0. && u + v <= 1. && z > depth[i] {
                        depth[i] = z;
                        image.pixels[i] = color;
                    }
                }
            }
        }
        Thumb::Pending(image)
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct Sources<'w> {
    play: Option<Res<'w, nvf_play::PlayWorld>>,
    packages: Option<Res<'w, Phase2aBridge>>,
    content: Option<Res<'w, Phase2cBridge>>,
    vehicles: Option<Res<'w, Phase2dBridge>>,
    budget: Option<Res<'w, CodeModAssetBudget>>,
    models: ModelCtx<'w>,
}
impl Sources<'_> {
    // None means a game archive worker is still preparing the model.
    fn load(&mut self, asset: &Asset) -> Option<Model> {
        let mut out = Model::default();
        let (owner, path) = match asset {
            Asset::Game(id) => (
                "",
                self.play
                    .as_ref()
                    .and_then(|p| nvf_play::dropped::model_path(&p.0, FormId(*id), 0)),
            ),
            Asset::Mod(id, o, _) => (
                o.as_str(),
                self.content.as_ref().and_then(|b| b.editor_model(*id)),
            ),
            Asset::Vehicle(o, k) => (
                o.as_str(),
                self.vehicles
                    .as_ref()
                    .and_then(|b| b.editor_vehicle_model(o, k)),
            ),
            Asset::File(_, o, path) => (o.as_str(), Some(path.clone())),
        };
        let Some(path) = path else { return Some(out) };
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".nif") {
            let model = if lower.starts_with("assets/") {
                self.packages
                    .as_ref()
                    .and_then(|b| {
                        b.read_mod_asset(owner, &path, &[".nif"], MAX_MOD_ASSET_BYTES)
                            .ok()
                    })
                    .and_then(|bytes| self.models.model_from_bytes(&path, &bytes).ok())
                    .map(std::sync::Arc::new)
            } else {
                self.models.model_with_cpu_ready(&path)?
            };
            if let Some(model) = model {
                let basis = Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2);
                for shape in &model.shapes {
                    let m = basis * Mat4::from(shape.transform);
                    if let Some(mesh) = shape
                        .cpu
                        .as_deref()
                        .or_else(|| self.models.meshes.get(&shape.mesh))
                    {
                        out.capture(mesh, m);
                    }
                    out.parts.push((shape.mesh.clone(), m));
                }
            }
        } else if lower.ends_with(".glb") || lower.ends_with(".gltf") {
            if let Some(parsed) = self.packages.as_ref().and_then(|b| {
                codemod_gltf::load_mod_gltf(
                    self.budget.as_deref().copied().unwrap_or_default(),
                    b,
                    owner,
                    &path,
                    None,
                )
                .ok()
            }) {
                out.gltf(parsed.roots, Mat4::IDENTITY, &mut self.models.meshes);
            }
        } else if lower.starts_with("procedural:") || matches!(asset, Asset::Vehicle(..)) {
            let mesh = if matches!(asset, Asset::Vehicle(..)) {
                crate::codemod_vfx::procedural_mesh(&path)
                    .unwrap_or_else(|| Mesh::from(Cuboid::new(96., 48., 180.)))
            } else {
                match lower.as_str() {
                    "procedural:sphere" => Mesh::from(Sphere::new(32.)),
                    "procedural:cylinder" => Mesh::from(Cylinder::new(24., 64.)),
                    "procedural:plane" => Mesh::from(Plane3d::new(Vec3::Y, Vec2::splat(32.))),
                    _ => Mesh::from(Cuboid::new(48., 48., 48.)),
                }
            };
            out.capture(&mesh, Mat4::IDENTITY);
            out.parts
                .push((self.models.meshes.add(mesh), Mat4::IDENTITY));
        }
        Some(out)
    }
}

#[derive(Component)]
struct Ghost(Asset, Handle<Mesh>);

fn preview_rotation(asset: &Asset, yaw: f32) -> f32 {
    if matches!(asset, Asset::Vehicle(..)) {
        yaw
    } else {
        -yaw
    }
}

fn needs_preview(editor: Res<Editor>, ghosts: Query<(), With<Ghost>>) -> bool {
    let v = &editor.preview.view;
    v.selected.is_some()
        || !v.visible.is_empty()
        || !ghosts.is_empty()
        || (!editor.active && !v.cache.is_empty())
}

fn drive(
    mut editor: ResMut<Editor>,
    mut sources: Sources,
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut ghosts: Query<(Entity, &Ghost, &mut Transform)>,
) {
    let flight = editor.flight.filter(|_| editor.active);
    let v = &mut editor.preview.view;
    let Some(flight) = flight else {
        for (e, _, _) in &mut ghosts {
            commands.entity(e).despawn();
        }
        if v.selected.is_some() || !v.cache.is_empty() || !v.visible.is_empty() {
            v.selected = None;
            v.model = None;
            v.large = None;
            v.visible.clear();
            v.cache.clear();
        }
        return;
    };
    let visible = std::mem::take(&mut v.visible);
    if let Some(asset) = v.selected.as_ref().filter(|_| v.model.is_none()) {
        if let Some(model) = sources.load(asset) {
            v.model = Some((asset.clone(), model));
        }
    } else if let Some(a) = visible
        .into_iter()
        .find(|a| !v.cache.iter().any(|(x, _)| same(x, a)))
    {
        if let Some(model) = sources.load(&a) {
            v.cache.push_front((a, model.render(56, 0.55, 0.36)));
            v.cache.truncate(96);
        }
    }
    if let Some((asset, model)) = &v.model {
        if v.large.is_none() {
            v.large = Some(model.render(
                176,
                preview_rotation(asset, v.yaw.to_radians()),
                v.pitch.to_radians(),
            ));
        }
    }
    let target = v
        .model
        .as_ref()
        .filter(|(_, m)| v.ghost && !m.parts.is_empty());
    let mut kept = false;
    for (e, ghost, mut transform) in &mut ghosts {
        if let Some((asset, _)) =
            target.filter(|(a, m)| same(a, &ghost.0) && m.parts[0].0 == ghost.1 && !kept)
        {
            *transform = placement(flight, asset, v.yaw);
            kept = true;
        } else {
            commands.entity(e).despawn();
        }
    }
    if let Some((asset, model)) = target.filter(|_| !kept) {
        let root = commands
            .spawn((
                Ghost(asset.clone(), model.parts[0].0.clone()),
                placement(flight, asset, v.yaw),
                Visibility::Inherited,
            ))
            .id();
        let mat = materials.add(StandardMaterial {
            base_color: Color::srgba(0.15, 0.92, 1., 0.38),
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            cull_mode: None,
            ..default()
        });
        for (handle, m) in &model.parts {
            if m.is_finite() && m.determinant().abs() > 1e-12 {
                commands.spawn((
                    Mesh3d(handle.clone()),
                    MeshMaterial3d(mat.clone()),
                    Transform::from_matrix(*m),
                    ChildOf(root),
                    bevy::light::NotShadowCaster,
                ));
            }
        }
    }
}
fn placement(flight: Transform, asset: &Asset, degrees: f32) -> Transform {
    Transform::from_translation(flight.translation + flight.forward() * 240.).with_rotation(
        Quat::from_rotation_y(preview_rotation(asset, degrees.to_radians())),
    )
}
pub(super) fn install(app: &mut App) {
    app.add_systems(
        PostUpdate,
        drive
            .after(super::update)
            .before(bevy::transform::TransformSystems::Propagate)
            .run_if(resource_exists::<nvf_assets::GameData>)
            .run_if(needs_preview),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_filters_and_history_survive_runtime_renumbering() {
        let mut browser = Browser::default();
        let old = Asset::Mod(7, "workshop".into(), "bench".into());
        let new = Asset::Mod(42, "workshop".into(), "bench".into());
        browser.favorites.push(old.clone());
        browser.view.group = 1;
        assert!(browser.accepts_asset(&new));
        assert!(!browser.accepts_asset(&Asset::Game(7)));
        browser.view.group = 2;
        browser.picked(&old);
        browser.picked(&new);
        assert_eq!(browser.recent.len(), 1);
        for id in 0..24 {
            browser.picked(&Asset::Game(id));
        }
        assert_eq!(browser.recent.len(), 24);
        assert!(!browser.accepts_asset(&old));
        browser.view.group = 0;
        browser.view.signature = "stat".into();
        assert!(browser.accepts(&Row::new("STAT · bench".into(), Asset::Game(2))));
        assert!(!browser.accepts(&Row::new("DOOR · gate".into(), Asset::Game(3))));
    }

    #[test]
    fn turntable_rasterizes_real_mesh_and_rotates_silhouette() {
        let mut model = Model::default();
        model.capture(&Mesh::from(Cuboid::new(9., 3., 1.)), Mat4::IDENTITY);
        let Thumb::Pending(front) = model.render(56, 0., 0.) else {
            panic!("missing front")
        };
        let Thumb::Pending(side) = model.render(56, std::f32::consts::FRAC_PI_2, 0.) else {
            panic!("missing side")
        };
        assert_ne!(front.pixels, side.pixels);
        assert_ne!(front.pixels[28 * 56 + 28], front.pixels[0]);
        assert_ne!(side.pixels[28 * 56 + 28], side.pixels[0]);
    }

    #[test]
    fn ghost_tracks_flight_and_uses_asset_rotation_convention() {
        let flight = Transform::from_xyz(10., 5., 12.).with_rotation(Quat::from_rotation_y(0.77));
        let reference = placement(flight, &Asset::Game(4), 90.);
        let vehicle = placement(flight, &Asset::Vehicle("m".into(), "v".into()), 90.);
        assert_eq!(
            reference.translation,
            flight.translation + flight.forward() * 240.
        );
        assert!((reference.rotation * Vec3::X - Vec3::Z).length() < 0.001);
        assert!((vehicle.rotation * Vec3::X + Vec3::Z).length() < 0.001);
    }
}
