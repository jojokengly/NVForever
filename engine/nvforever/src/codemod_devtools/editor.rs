//! [design] Live layout editing uses game coordinates throughout. The camera is
//! borrowed only for rendering. The simulation keeps the player's real pose.
mod author;
mod construction;
mod environment;
mod files;
mod package;
mod precision;
mod preview;
mod project;
mod properties;
mod studio;
pub(super) fn install_preview(app: &mut App) {
    preview::install(app)
}

use super::{CodemodDevToolsState, DevToolsTab};
use bevy::{
    camera::primitives::Aabb,
    input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll},
    prelude::*,
};
use bevy_egui::egui;
use nvf_play::live_tool::LiveTool;

const TOOL: &str = "Code Mod live layout";

pub(super) fn hold_controls(
    mut ed: ResMut<Editor>,
    panel: Res<CodemodDevToolsState>,
    mut live: ResMut<LiveTool>,
) {
    if ed.active && panel.open && panel.tab == DevToolsTab::Edit {
        if live.who().is_some_and(|who| who != TOOL) {
            ed.close();
            ed.status = "Close the other live tool first.".into();
            return;
        }
        live.open(TOOL);
        live.set_typing(ed.typing);
    } else if live.who() == Some(TOOL) {
        live.close();
    }
}

use fnv_sim::FormId;
use nvf_codemods::{
    codemod_p2a::fnv_codemod::owned_handles::HandleToken,
    codemod_p2c::Phase2cBridge,
    codemod_p2d::Phase2dBridge,
};
use nvf_play::{
    phys::PhysState,
    script::{with_world, ScriptState},
    sim::SimState,
    space::{to_bevy, to_game},
    Location, PlayState, PlayerCamera, RefRepose, RefVisual,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Ref(u32),
    Vehicle(HandleToken),
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Pose {
    pos: [f32; 3],
    rot: [f32; 3],
    scale: f32,
}
impl Pose {
    fn at(pos: [f32; 3]) -> Self {
        Self {
            pos,
            rot: [0.; 3],
            scale: 1.,
        }
    }
    fn valid(self) -> bool {
        self.pos.iter().all(|v| v.abs() <= 10_000_000.)
            && self.rot.iter().all(|v| v.is_finite())
            && (0.05..=50.).contains(&self.scale)
    }
    fn quaternion(self) -> [f32; 4] {
        let [x, y, z] = self.rot;
        Quat::from_euler(EulerRot::XYZ, x, y, z).to_array()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
enum Asset {
    Game(u32),
    Mod(u32, String, String),
    Vehicle(String, String),
    File(u32, String, String),
}
impl Asset {
    fn label(&self) -> String {
        match self {
            Self::Game(id) => format!("Game · {id:08X}"),
            Self::Mod(_, owner, key) | Self::File(_, owner, key) | Self::Vehicle(owner, key) => {
                format!("{owner} / {key}")
            }
        }
    }
    fn source(&self, p: Pose) -> String {
        let vec = |[x, y, z]: [f32; 3]| format!("{{x={x}, y={y}, z={z}}}");
        let at = vec(p.pos);
        match self {
            Self::File(_, _, path) => files::source(path, p),
            Self::Vehicle(_, key) => {
                let [x, y, z, w] = p.quaternion();
                format!("vehicles.spawn_vehicle({key:?}, {at}, {{x={x}, y={y}, z={z}, w={w}}})")
            }
            Self::Game(id) | Self::Mod(id, ..) => format!(
                "content.spawn_world_ref({{base=0x{id:08X}, position={at}, rotation={}, scale={}}})",
                vec(p.rot),
                p.scale
            ),
        }
    }
}
#[derive(Clone)]
struct Row {
    name: String,
    search: String,
    asset: Asset,
}
impl Row {
    fn new(name: String, asset: Asset) -> Self {
        Self {
            search: name.to_lowercase(),
            name,
            asset,
        }
    }
}
#[derive(Clone)]
struct Selection {
    target: Target,
    asset: Asset,
    pose: Pose,
    original: Pose,
}
#[derive(Clone, Copy)]
struct Grab {
    depth: f32,
    offset: Vec3,
    origin: Vec3,
    dir: Vec3,
}
impl Grab {
    fn start(ray: Ray3d, point: Vec3) -> Self {
        let depth = (point - ray.origin).dot(*ray.direction).clamp(8., 20000.);
        Self {
            depth,
            offset: point - ray.get_point(depth),
            origin: ray.origin,
            dir: *ray.direction,
        }
    }
    fn drag(&mut self, ray: Ray3d, wheel: f32) -> Option<[f32; 3]> {
        if wheel == 0. && ray.origin == self.origin && *ray.direction == self.dir {
            return None;
        }
        self.origin = ray.origin;
        self.dir = *ray.direction;
        self.depth = (self.depth * (wheel * 0.1).exp()).clamp(8., 20000.);
        Some(to_game(ray.get_point(self.depth) + self.offset))
    }
}
#[derive(Default, Resource)]
pub(super) struct Editor {
    active: bool,
    studio: studio::Studio,
    preview: preview::Browser,
    precision: precision::Precision,
    author: author::Author,
    session: Option<(u64, Location)>,
    flight: Option<Transform>,
    restore: Option<(Entity, Transform)>,
    selected: Option<Selection>,
    grab: Option<Grab>,
    step: f32,
    game: Vec<Row>,
    mods: Vec<Row>,
    refresh: bool,
    show_mods: bool,
    search: String,
    spawn: Option<Asset>,
    change: Option<Pose>,
    status: String,
    layout: BTreeMap<Target, String>,
    scaled: std::collections::BTreeSet<u32>,
    hits: Vec<usize>,
    filter: Option<(bool, String)>,
    over_ui: bool,
    typing: bool,
}
pub(super) fn active(editor: Res<Editor>) -> bool {
    editor.active
}
impl Editor {
    pub(super) fn focus(&mut self, ctx: &egui::Context) {
        self.over_ui = ctx.is_pointer_over_egui() || ctx.egui_is_using_pointer();
        self.typing = ctx.egui_wants_keyboard_input();
    }
    pub(super) fn import_socket_for_forge(
        &mut self,
        socket: super::model_inspector::SocketDefinition,
    ) -> Result<(bool, String), String> {
        let updated = self.studio.data.upsert_socket(socket)?;
        self.studio.dirty = true;
        Ok((updated, self.author.owner.clone()))
    }
    pub(super) fn play_requested(&mut self) -> bool {
        if std::mem::take(&mut self.studio.play) {
            self.close();
            true
        } else {
            false
        }
    }
    fn close(&mut self) {
        self.studio.autosave(&self.preview, &mut self.status, true);
        self.active = false;
        self.flight = None;
        self.grab = None;
        self.change = None;
        self.spawn = None;
        self.author.cancel();
        self.selected = None;
    }
    fn catalog(&mut self, sim: &SimState, c: Option<&Phase2cBridge>, d: Option<&Phase2dBridge>) {
        if self.game.is_empty() {
            for (&FormId(id), b) in &sim.forms.bases {
                if matches!(&b.sig, b"LVLI" | b"PROJ" | b"GLOB" | b"GMST" | b"ECZN")
                    || id == FormId::PLAYER_BASE.0
                {
                    continue;
                }
                self.game.push(Row::new(
                    format!(
                        "{} · {} {} · {id:08X}",
                        String::from_utf8_lossy(&b.sig),
                        b.name.as_deref().unwrap_or(""),
                        b.edid.as_deref().unwrap_or("")
                    ),
                    Asset::Game(id),
                ));
            }
            for (name, &id) in &sim.forms.edids {
                if sim.forms.sig(id) == Some(*b"STAT") {
                    self.game.push(Row::new(
                        format!("STAT · {name} · {:08X}", id.0),
                        Asset::Game(id.0),
                    ));
                }
            }
            self.game.sort_by(|a, b| a.name.cmp(&b.name));
        }
        self.mods.clear();
        if let Some(c) = c {
            for (id, owner, key, name) in c.editor_forms() {
                self.mods.push(Row::new(
                    format!("{owner} · {key} · {name} · {id:08X}"),
                    Asset::Mod(id, owner, key),
                ));
            }
        }
        if let Some(d) = d {
            for (owner, key) in d.editor_vehicles() {
                self.mods.push(Row::new(
                    format!("Vehicle · {owner} · {key}"),
                    Asset::Vehicle(owner, key),
                ));
            }
        }
        self.filter = None;
        self.refresh = false;
    }
    fn remember(&mut self, s: &Selection) {
        if self.layout.len() < 1024 || self.layout.contains_key(&s.target) {
            self.layout.insert(
                s.target,
                format!(
                    "-- {} · {:?}\n{}",
                    s.asset.label().replace(['\r', '\n'], " "),
                    s.target,
                    studio::line(s)
                ),
            );
        } else {
            self.status = "Layout full. Copy and clear the list before recording more.".into();
        }
    }
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, snapshot: &super::DevToolsSnapshot) {
        if std::mem::take(&mut self.studio.testing) {
            self.active = true;
            self.refresh = true;
            self.status = "Playtest finished. Editing resumed.".into();
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .toggle_value(&mut self.active, "Live world editor")
                .changed()
            {
                if self.active {
                    self.status.clear();
                    self.refresh = true;
                    self.step = 5.;
                } else {
                    self.close();
                }
            }
            if self.active && ui.button("Return to player").clicked() {
                self.flight = None;
                self.grab = None;
            }
            if !self.layout.is_empty() {
                if ui
                    .button(format!("Copy layout ({})", self.layout.len()))
                    .clicked()
                {
                    ui.ctx()
                        .copy_text(self.layout.values().cloned().collect::<Vec<_>>().join("\n"));
                }
                if ui.button("Clear list").clicked() {
                    self.layout.clear();
                }
            }
        });
        if !self.active {
            ui.label(&self.status);
            return;
        }
        ui.label("WASD fly · Q/E down/up · Shift fast · Right drag look · Left drag move · Wheel adjusts reach");
        ui.label("Pad · Sticks fly/look · LB/RB down/up · Hold A to grab at center · D-pad adjusts reach");
        ui.colored_label(egui::Color32::LIGHT_YELLOW,"Use a test save. Edits can persist. Exports move existing game references and spawn new placements.");
        self.author.owner_ui(ui, snapshot);
        if self
            .studio
            .ui(ui, self.selected.as_ref(), &self.author.owner)
        {
            ui.label(&self.status);
            return;
        }
        if let Some(s) = &self.selected {
            ui.collapsing("Precision and snapping", |ui| self.precision.ui(ui));
            ui.separator();
            ui.label(format!("{}  ·  {:?}", s.asset.label(), s.target));
            let mut p = s.pose;
            ui.horizontal_wrapped(|ui| {
                ui.label("Nudge");
                for n in [0.1, 1., 5., 25., 100.] {
                    ui.selectable_value(&mut self.step, n, n.to_string());
                }
                if ui.button("Restore pose").clicked() {
                    p = s.original;
                }
                if ui.button("Copy Luau").clicked() {
                    ui.ctx().copy_text(studio::line(s));
                }
            });
            egui::Grid::new("live_pose").show(ui, |ui| {
                for (i, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                    ui.label(axis);
                    if ui.small_button("−").clicked() {
                        p.pos[i] -= self.step;
                    }
                    ui.add(egui::DragValue::new(&mut p.pos[i]).speed(0.25));
                    if ui.small_button("+").clicked() {
                        p.pos[i] += self.step;
                    }
                    let mut deg = p.rot[i].to_degrees();
                    if ui
                        .add(egui::DragValue::new(&mut deg).speed(0.5).suffix("°"))
                        .changed()
                    {
                        p.rot[i] = deg.to_radians();
                    }
                    ui.end_row();
                }
            });
            if matches!(s.target, Target::Ref(_)) {
                ui.horizontal(|ui| {
                    ui.label("Scale");
                    ui.add(
                        egui::DragValue::new(&mut p.scale)
                            .speed(0.01)
                            .range(0.05..=50.),
                    );
                });
            }
            if p != s.pose {
                self.change = Some(p);
            }
        } else {
            ui.label("Click an object in the world, or place one from the library.");
        }
        ui.separator();
        if self.author.ui(ui, snapshot, &mut self.preview) {
            ui.label(&self.status);
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.show_mods, false, "Game assets");
            ui.selectable_value(&mut self.show_mods, true, "Code Mods");
            if ui.button("Refresh").clicked() {
                self.refresh = true;
            }
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Name, type, ID or mod"));
        });
        if self.show_mods {
            ui.label("Placement runs in the owning Luau mod. Select the result in the scene.");
        }
        ui.label(&self.status);
        if self.preview.filters(ui) {
            self.filter = None;
            self.studio.dirty = true;
        }
        let needle = self.search.trim().to_lowercase();
        let rows = if self.show_mods {
            &self.mods
        } else {
            &self.game
        };
        let filter = (self.show_mods, needle);
        if self.filter.as_ref() != Some(&filter) {
            self.hits = rows
                .iter()
                .enumerate()
                .filter_map(|(i, r)| {
                    (r.search.contains(&filter.1) && self.preview.accepts(r)).then_some(i)
                })
                .collect();
            self.filter = Some(filter);
        }
        ui.weak(format!(
            "{} matches · Click to place ahead",
            self.hits.len()
        ));
        egui::ScrollArea::vertical()
            .id_salt(("library", self.show_mods))
            .max_height(175.)
            .show_rows(
                ui,
                ui.spacing().interact_size.y.max(34.),
                self.hits.len(),
                |ui, visible| {
                    for &i in &self.hits[visible] {
                        let row = &rows[i];
                        let enabled = match &row.asset {
                            Asset::Game(_) => true,
                            Asset::File(..) => false,
                            Asset::Mod(_, owner, _) | Asset::Vehicle(owner, _) => {
                                snapshot.mods.iter().any(|m| {
                                    m.mod_id == *owner
                                        && m.runtime.is_script()
                                        && m.status == super::ModRuntimeStatus::Active
                                })
                            }
                        };
                        ui.horizontal(|ui| {
                            self.preview.row(ui, &row.asset);
                            if ui
                                .add_enabled(
                                    enabled,
                                    egui::Button::new(format!("+  {}", row.name)).truncate(),
                                )
                                .on_disabled_hover_text(
                                    "Placement requires an active Luau owner in developer mode",
                                )
                                .on_hover_text(&row.name)
                                .clicked()
                            {
                                self.spawn = Some(row.asset.clone());
                            }
                        });
                    }
                },
            );
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Scene<'w, 's> {
    nav: Option<Res<'w, crate::nav::NavState>>,
    inspector: properties::Inspector<'w, 's>,
    visibility: MessageWriter<'w, nvf_play::RefChanged>,
    sim: Option<ResMut<'w, SimState>>,
    script: Option<ResMut<'w, ScriptState>>,
    physics: Option<ResMut<'w, PhysState>>,
    builder: Option<Res<'w, nvf_codemods::codemod_p3b::Phase3bBridge>>,
    content: Option<Res<'w, Phase2cBridge>>,
    vehicles: Option<Res<'w, Phase2dBridge>>,
    rendered: Option<Res<'w, crate::codemod_vehicles::CodemodVehiclesRenderState>>,
    play: Option<Res<'w, nvf_play::PlayWorld>>,
    data: Option<Res<'w, nvf_assets::GameData>>,
    swaps: Query<'w, 's, &'static crate::codemod_content::SwappedModel>,
    location: Option<Res<'w, Location>>,
    playing: Option<Res<'w, State<PlayState>>>,
    refs: Query<'w, 's, &'static RefVisual, Without<nvf_play::DrawOnly>>,
    visuals: nvf_play::PickVisuals<'w, 's>,
    place_filter: nvf_play::activate::PickPlace<'w>,
    other_bounds: Query<
        'w,
        's,
        (
            Entity,
            &'static Aabb,
            &'static GlobalTransform,
            &'static InheritedVisibility,
        ),
        Without<RefVisual>,
    >,
    coop: Option<Res<'w, crate::coop::Coop>>,
    plugin_editor: Option<Res<'w, nvf_play::editor::Editor>>,
    parents: Query<'w, 's, &'static ChildOf>,
    messages: MessageWriter<'w, RefRepose>,
}

fn reference(sim: &SimState, id: u32) -> Option<(u32, Pose)> {
    if id == FormId::PLAYER_REF.0 || !sim.present(id) {
        return None;
    }
    let form = FormId(id);
    let (base, pos, rot) = if let Some(r) = sim.world.peek(form) {
        if r.shot {
            return None;
        }
        (r.base, r.pos, r.rot)
    } else {
        let r = sim.refs.get(form)?;
        (r.base, r.pos, r.rot)
    };
    let pose = Pose {
        pos,
        rot,
        scale: sim.ref_scale(id),
    };
    pose.valid().then_some((base.0, pose))
}

impl Scene<'_, '_> {
    fn target(&self, e: Entity) -> Option<Target> {
        for parent in std::iter::once(e).chain(self.parents.iter_ancestors(e)) {
            if let Some(token) = self.rendered.as_ref().and_then(|r| r.editor_token(parent)) {
                return Some(Target::Vehicle(token));
            }
            if let Ok(swap) = self.swaps.get(parent) {
                return Some(Target::Ref(swap.0));
            }
            if let Ok(r) = self.refs.get(parent) {
                return Some(Target::Ref(r.0));
            }
        }
        None
    }
    // Use the same collision and bounds rules as the console. Most NIF
    // meshes no longer have CPU vertex buffers by the time a user clicks.
    fn pick(&mut self, ray: Ray3d) -> Option<Selection> {
        let sim = self.sim.as_deref()?;
        let place = self.place_filter.get(sim);
        let reach = 20000.;
        let hit = nvf_play::console::pick_under_with_chassis(
            ray.origin,
            *ray.direction,
            reach,
            self.physics.as_deref_mut(),
            &self.visuals,
            |id| id != FormId::PLAYER_REF.0,
            place,
            |id| {
                self.rendered
                    .as_ref()
                    .is_some_and(|r| r.editor_collider(id).is_some())
            },
        );
        let mut limit = hit.pick_limit(reach);
        let mut best = hit.picked.map(|id| {
            self.rendered
                .as_ref()
                .and_then(|r| r.editor_collider(id))
                .map_or(Target::Ref(id), Target::Vehicle)
        });
        // glTF child meshes can have a reference or vehicle only on an ancestor.
        for (e, bounds, gt, vis) in &self.other_bounds {
            if !vis.get() {
                continue;
            }
            let Some(t) = nvf_play::activate::pick::ray_box(
                ray.origin,
                *ray.direction,
                &gt.affine(),
                bounds.center.into(),
                bounds.half_extents.into(),
            ) else {
                continue;
            };
            if !(0.0..limit).contains(&t) {
                continue;
            }
            let Some(target) = self.target(e) else {
                continue;
            };
            if let Target::Ref(id) = target {
                if id == FormId::PLAYER_REF.0
                    || !sim.present(id)
                    || place.is_some_and(|p| !p.holds(id))
                {
                    continue;
                }
            }
            best = Some(target);
            limit = t;
        }
        self.read(best?)
    }
    fn read(&self, target: Target) -> Option<Selection> {
        let (asset, pose) = match target {
            Target::Ref(id) => {
                let (base, p) = reference(self.sim.as_deref()?, id)?;
                let asset = self
                    .content
                    .as_ref()
                    .and_then(|c| c.editor_form(base))
                    .map_or(Asset::Game(base), |(owner, key)| {
                        if key.starts_with("layout.mesh.") {
                            if let Some(path) = self
                                .content
                                .as_ref()
                                .and_then(|b| b.editor_model(base))
                                .filter(|p| files::key(p) == key)
                            {
                                return Asset::File(base, owner, path);
                            }
                        }
                        Asset::Mod(base, owner, key)
                    });
                (asset, p)
            }
            Target::Vehicle(token) => {
                let b = self.vehicles.as_ref()?;
                let v = b.editor_vehicle(token)?;
                let q = Quat::from_array(v.rot);
                let q = if q.length_squared() > 1e-8 && q.length_squared().is_finite() {
                    q.normalize()
                } else {
                    Quat::IDENTITY
                };
                let (x, y, z) = q.to_euler(EulerRot::XYZ);
                (
                    Asset::Vehicle(v.owner, v.key),
                    Pose {
                        pos: v.pos,
                        rot: [x, y, z],
                        scale: 1.,
                    },
                )
            }
        };
        pose.valid().then_some(Selection {
            target,
            asset,
            pose,
            original: pose,
        })
    }
    fn apply(&mut self, s: &Selection, p: Pose) -> Result<(), String> {
        if !p.valid() {
            return Err("Invalid position, angle or scale".into());
        }
        match s.target {
            Target::Vehicle(token) => {
                let phys = self.physics.as_deref_mut().ok_or("Physics unavailable")?;
                if !self
                    .vehicles
                    .as_ref()
                    .is_some_and(|b| b.editor_move_vehicle(phys, token, p.pos, p.quaternion()))
                {
                    return Err("Vehicle unavailable, occupied or connected".into());
                }
            }
            Target::Ref(id) => {
                let sim = self.sim.as_deref_mut().ok_or("World unavailable")?;
                let (base, old) = reference(sim, id).ok_or("Reference no longer available")?;
                if !matches!(s.asset, Asset::Game(b) | Asset::Mod(b, ..) | Asset::File(b,..) if b == base)
                {
                    return Err("Reference changed".into());
                }
                let script = self
                    .script
                    .as_deref_mut()
                    .ok_or("Script runtime unavailable")?;
                Phase2cBridge::editor_move_ref(script, sim, id, p.pos, p.rot, p.scale)?;
                if let Some(c) = &self.content {
                    c.editor_repose(id, p.pos, p.rot, p.scale);
                }
                if let (Some(phys), Some(play)) =
                    (self.physics.as_deref_mut(), self.play.as_deref())
                {
                    let ctx = nvf_play::phys::LoadCtx {
                        d: &play.0,
                        sim,
                        data: self.data.as_deref(),
                    };
                    phys.editor_repose(&ctx, id, old.scale != p.scale);
                }
                self.messages.write(RefRepose { form_id: id });
            }
        }
        Ok(())
    }
    fn place(&mut self, asset: Asset, p: Pose) -> Result<studio::Placed, String> {
        use studio::Placed;
        if let Asset::File(_, owner, path) = &asset {
            return files::Browser::replay(self, owner, path, p).map(Placed::Alias);
        }
        if !p.valid() {
            return Err("Invalid camera position".into());
        }
        let sim = self.sim.as_deref_mut().ok_or("World unavailable")?;
        let script = self
            .script
            .as_deref_mut()
            .ok_or("Script runtime unavailable")?;
        match &asset {
            Asset::File(..) => Err("Use Model files to place this asset".into()),
            Asset::Game(id) => {
                let base = FormId(*id);
                let play = &self.play.as_ref().ok_or("Game data unavailable")?.0;
                if !matches!(
                    sim.forms.sig(base).as_ref(),
                    Some(b"NPC_" | b"CREA" | b"LIGH")
                ) && (!nvf_play::dropped::draws_model(play, base, 0)
                    || nvf_play::dropped::model_path(play, base, 0).is_none())
                {
                    return Err("No placeable world model for this record".into());
                }
                let rt = script.rt.as_mut().ok_or("Script runtime unavailable")?;
                let cell = sim
                    .world
                    .peek(FormId::PLAYER_REF)
                    .and_then(|s| s.cell)
                    .ok_or("Player cell unavailable")?;
                let cell = sim.refs.exterior_cell_at(cell, p.pos).unwrap_or(cell);
                let id = with_world(rt, sim, |rt| {
                    rt.game.create_at(base, Some(cell), p.pos, p.rot)
                })?;
                if p.scale != 1. {
                    Phase2cBridge::editor_move_ref(script, sim, id.0, p.pos, p.rot, p.scale)?;
                    self.messages.write(RefRepose { form_id: id.0 });
                }
                Ok(Placed::Live(
                    Selection {
                        target: Target::Ref(id.0),
                        asset,
                        pose: p,
                        original: p,
                    },
                    None,
                ))
            }
            Asset::Mod(_, owner, _) | Asset::Vehicle(owner, _) => {
                // Use the owner's normal quotas, validation, handles and retirement.
                // Only numeric data and validated registry keys reach the Luau expression.
                match &asset {
                    Asset::Mod(id, _, key)
                        if self
                            .content
                            .as_ref()
                            .and_then(|c| c.editor_form(*id))
                            .as_ref()
                            != Some(&(owner.clone(), key.clone())) =>
                    {
                        return Err("Definition changed. Refresh the library.".into());
                    }
                    Asset::Vehicle(_, key)
                        if !key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b" _-./:".contains(&b)) =>
                    {
                        return Err("Unsupported vehicle key".into());
                    }
                    _ => {}
                }
                let expr = asset.source(p);
                let slot = format!("_forge_vehicle_{}", uuid::Uuid::new_v4().simple());
                let source = match &asset {
                    Asset::Mod(..) => format!("return assert({expr}).ref_id"),
                    _ => format!("{slot} = assert({expr})"),
                };
                let before = self
                    .vehicles
                    .as_ref()
                    .map(|v| v.render_snapshot())
                    .unwrap_or_default();
                let result = nvf_codemods::codemods::eval_layout(script, sim, owner, &source)?;
                if !result.ok {
                    return Err(result.output);
                }
                if let Asset::Vehicle(_, key) = &asset {
                    let bridge = self
                        .vehicles
                        .as_deref()
                        .ok_or("Vehicle bridge unavailable")?;
                    let token = bridge
                        .render_snapshot()
                        .into_iter()
                        .find(|v| {
                            v.mod_id == *owner
                                && !before.iter().any(|x| x.token == v.token)
                                && bridge
                                    .editor_vehicle(v.token)
                                    .is_some_and(|row| row.key == *key)
                        })
                        .ok_or("The vehicle was not registered")?
                        .token;
                    return Ok(Placed::Live(
                        Selection {
                            target: Target::Vehicle(token),
                            asset,
                            pose: p,
                            original: p,
                        },
                        Some(slot),
                    ));
                }
                result
                    .output
                    .trim()
                    .parse()
                    .map(Placed::Alias)
                    .map_err(|_| "No reference ID returned".into())
            }
        }
    }
}

/// [design] Created models normally draw at unit scale after every physics
/// redraw. Only override roots explicitly resized by this editor, for this world.
pub(super) fn scale_created(
    mut editor: ResMut<Editor>,
    sim: Option<Res<SimState>>,
    mut roots: Query<(&nvf_play::dropped::DroppedRoot, &mut Transform)>,
) {
    if editor.scaled.is_empty() {
        return;
    }
    let Some(sim) = sim else {
        return;
    };
    if editor.session.map(|s| s.0) != Some(sim.world.instance_id()) {
        editor.scaled.clear();
        return;
    }
    editor
        .scaled
        .retain(|id| sim.world.peek(FormId(*id)).is_some_and(|r| !r.deleted()));
    for (r, mut t) in &mut roots {
        if editor.scaled.contains(&r.0) {
            let scale = Vec3::splat(sim.ref_scale(r.0));
            if t.scale != scale {
                t.scale = scale;
            }
        }
    }
}

pub(super) fn restore(
    mut ed: ResMut<Editor>,
    mut cameras: Query<&mut Transform, With<PlayerCamera>>,
) {
    if let Some((e, t)) = ed.restore.take() {
        if let Ok(mut cam) = cameras.get_mut(e) {
            *cam = t;
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Controls<'w, 's> {
    keys: Res<'w, ButtonInput<KeyCode>>,
    buttons: Res<'w, ButtonInput<MouseButton>>,
    motion: Res<'w, AccumulatedMouseMotion>,
    scroll: Res<'w, AccumulatedMouseScroll>,
    time: Res<'w, Time<Real>>,
    pads: Query<'w, 's, &'static Gamepad>,
    windows: Query<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
}
fn stick(v: Vec2) -> Vec2 {
    let n = v.length();
    if n <= 0.18 {
        Vec2::ZERO
    } else {
        v / n * ((n - 0.18) / 0.82).min(1.)
    }
}
fn fly(t: &mut Transform, controls: &Controls, mouse: bool, pad: Option<&Gamepad>) {
    let keys = &controls.keys;
    let dt = controls.time.delta_secs().min(0.1);
    let mut d = Vec2::ZERO;
    let mut axis = Vec3::ZERO;
    if mouse && !keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]) {
        if controls.buttons.pressed(MouseButton::Right) {
            d = controls.motion.delta * 0.003;
        }
        let key = |a, b| u8::from(keys.pressed(a)) as f32 - u8::from(keys.pressed(b)) as f32;
        axis = Vec3::new(
            key(KeyCode::KeyD, KeyCode::KeyA),
            key(KeyCode::KeyW, KeyCode::KeyS),
            key(KeyCode::KeyE, KeyCode::KeyQ),
        );
    }
    if let Some(pad) = pad {
        d += stick(pad.right_stick()) * Vec2::new(1., -1.) * dt * 2.4;
        let lift = u8::from(pad.pressed(GamepadButton::RightTrigger)) as f32
            - u8::from(pad.pressed(GamepadButton::LeftTrigger)) as f32;
        axis += stick(pad.left_stick()).extend(lift);
    }
    if d != Vec2::ZERO {
        let (y, x, _) = t.rotation.to_euler(EulerRot::YXZ);
        t.rotation = Quat::from_euler(EulerRot::YXZ, y - d.x, (x - d.y).clamp(-1.56, 1.56), 0.);
    }
    let direction = *t.right() * axis.x + *t.forward() * axis.y + Vec3::Y * axis.z;
    let speed = if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
        1800.
    } else {
        420.
    };
    t.translation += direction.clamp_length_max(1.) * speed * dt;
}

/// Placement pose 240 game units ahead of the flight camera, with `rot[2]` set
/// to the camera's compass heading in radians (0 = north / game +Y, +pi/2 = east / game +X,
/// matching `nvf_play::space::look_rotation`).
fn cursor_pose(flight: &Transform) -> Pose {
    let mut pose = Pose::at(to_game(flight.translation + flight.forward() * 240.));
    let (yaw, _, _) = flight.rotation.to_euler(EulerRot::YXZ);
    pose.rot[2] = (-yaw).rem_euclid(std::f32::consts::TAU);
    pose
}

pub(super) fn update(
    mut ed: ResMut<Editor>,
    panel: Res<CodemodDevToolsState>,
    mut scene: Scene,
    controls: Controls,
    mut cameras: Query<(Entity, &Camera, &mut Transform), With<PlayerCamera>>,

    mut gizmos: Gizmos,
) {
    let ed = &mut *ed;
    if !ed.active {
        return;
    }
    if scene
        .coop
        .as_ref()
        .is_some_and(|c| c.is_host() || c.is_guest())
        || scene.plugin_editor.as_ref().is_some_and(|e| e.on)
    {
        ed.close();
        ed.status = "Exit co-op or the plugin editor before editing a live layout.".into();
        return;
    }
    if !panel.open
        || panel.tab != DevToolsTab::Edit
        || !scene
            .playing
            .as_ref()
            .is_some_and(|p| *p.get() == PlayState::Playing)
    {
        ed.close();
        return;
    }
    let (Some(sim), Some(loc)) = (scene.sim.as_deref(), scene.location.as_deref()) else {
        ed.close();
        return;
    };
    let loc = *loc;
    let session = (sim.world.instance_id(), loc);
    if ed.session != Some(session) {
        ed.studio.autosave(&ed.preview, &mut ed.status, true);
        ed.studio.reset_area(project::area(&scene));
        if let Some(previous) = ed.session {
            ed.layout.clear();
            ed.session = Some(session);
            ed.refresh = true;
            if previous.0 != session.0 {
                ed.close();
                ed.scaled.clear();
                ed.game.clear();
                ed.mods.clear();
                ed.filter = None;
                ed.author = default();
                ed.studio.detach();
                ed.status = "New game or save loaded. Re-enable to edit here.".into();
                return;
            }
            ed.selected = None;
            ed.grab = None;
            ed.flight = None;
            ed.change = None;
            ed.spawn = None;
            ed.author.cancel();
            ed.status = "Location changed. Editing the current area.".into();
        }
        ed.session = Some(session);
    }
    if ed.refresh {
        ed.catalog(sim, scene.content.as_deref(), scene.vehicles.as_deref());
    }
    let (Ok((entity, camera, mut transform)), Ok(window)) =
        (cameras.single_mut(), controls.windows.single())
    else {
        ed.close();
        return;
    };
    ed.restore = Some((entity, *transform));
    let mut flight = ed.flight.unwrap_or(*transform);
    let interactive = window.focused && !ed.over_ui && !ed.typing;
    let pad = controls
        .pads
        .single()
        .ok()
        .filter(|_| window.focused && !ed.typing);
    let pad_grab = pad.is_some_and(|p| p.pressed(GamepadButton::South));
    if interactive || pad.is_some() {
        fly(&mut flight, &controls, interactive, pad);
    }
    *transform = flight;
    ed.flight = Some(flight);
    if !window.focused || ed.typing || (!controls.buttons.pressed(MouseButton::Left) && !pad_grab) {
        ed.grab = None;
    }
    let at = cursor_pose(&flight);
    match ed.author.resolve(&scene) {
        Ok(Some(s)) => {
            ed.status.clear();
            ed.studio.raw(&s);
            ed.preview.picked(&s.asset);
            ed.remember(&s);
            ed.selected = Some(s);
        }
        Err(error) => ed.status = error,
        Ok(None) => {}
    }
    match ed.author.tick(&mut scene, at, &ed.preview) {
        Ok(Some(msg)) => {
            ed.status = msg;
            ed.refresh = true;
        }
        Err(err) => ed.status = err,
        Ok(None) => {}
    }
    if let Some(id) = loc.interior {
        if let Some(cell) = scene
            .builder
            .as_ref()
            .and_then(|b| b.interior_cell_by_form(id))
            .filter(|r| r.spec.shell_asset.is_none())
        {
            // [design] The engine's empty-cell floor has collision but no mesh.
            let [x0, y0, _] = cell.spec.bounds_min;
            let [x1, y1, _] = cell.spec.bounds_max;
            let z = cell.spec.default_spawn.pos[2];
            let tint = Color::srgba(0.45, 0.72, 0.82, 0.55);
            for i in 0..=32 {
                let u = i as f32 / 32.;
                let x = x0 + (x1 - x0) * u;
                let y = y0 + (y1 - y0) * u;
                gizmos.line(to_bevy([x, y0, z]), to_bevy([x, y1, z]), tint);
                gizmos.line(to_bevy([x0, y, z]), to_bevy([x1, y, z]), tint);
            }
        }
    }
    ed.studio.shortcuts(&controls, interactive);
    studio::Studio::tick(ed, &mut scene, at, &mut gizmos);
    let cursor = if pad_grab {
        camera.logical_viewport_rect().map(|r| r.center())
    } else {
        window.cursor_position().filter(|_| interactive)
    };
    let (handle, pose) = ed.precision.gizmo(
        &mut scene,
        &controls,
        camera,
        &flight,
        cursor,
        ed.selected.as_ref(),
        &mut gizmos,
    );
    if let Some(p) = pose {
        ed.change = Some(p);
    }
    if handle {
        ed.grab = None;
    }
    if let Some(ray) = cursor.filter(|_| !handle).and_then(|cursor| {
        camera
            .viewport_to_world(&GlobalTransform::from(flight), cursor)
            .ok()
    }) {
        if controls.buttons.just_pressed(MouseButton::Left)
            || pad.is_some_and(|p| p.just_pressed(GamepadButton::South))
        {
            ed.status.clear();
            let selected = scene.pick(ray);
            ed.studio.select(
                ed.selected.as_ref(),
                selected.as_ref(),
                controls
                    .keys
                    .any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]),
            );
            ed.grab = selected
                .as_ref()
                .map(|s| Grab::start(ray, to_bevy(s.pose.pos)));
            ed.selected = selected;
        } else if let Some(grab) = &mut ed.grab {
            let reach = if pad_grab {
                pad.map_or(0., |p| {
                    p.dpad().y * controls.time.delta_secs().min(0.1) * 12.
                })
            } else {
                controls.scroll.delta.y.clamp(-5., 5.)
            };
            if let (Some(pos), Some(s)) = (grab.drag(ray, reach), &ed.selected) {
                let next = Pose { pos, ..s.pose };
                if next != s.pose {
                    ed.change = Some(next);
                }
            }
        }
    }
    if let Some(mut s) = ed.selected.take() {
        if let Some(p) = ed.change.take() {
            let p = ed.precision.constrain(s.pose, p, &mut scene);
            if p != s.pose {
                match ed
                    .studio
                    .transform(&mut scene, &s, p, handle || ed.grab.is_some())
                {
                    Ok(moved) => {
                        s.pose = p;
                        ed.status.clear();
                        for item in moved {
                            if let Target::Ref(id) = item.target {
                                if FormId(id).is_dynamic() {
                                    ed.scaled.insert(id);
                                }
                            }
                            ed.remember(&item);
                        }
                    }
                    Err(msg) => {
                        ed.grab = None;
                        ed.status = msg;
                    }
                }
            }
        } else if let Some(live) = scene.read(s.target) {
            s.pose = live.pose;
        } else {
            ed.grab = None;
            return;
        }
        ed.studio.group_guides(&scene, &s, &mut gizmos);
        ed.selected = Some(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_without_cpu_mesh_moves_real_world_ref_and_resizes_only_edited_root() {
        use bevy::ecs::system::RunSystemOnce;
        let mut forms = fnv_sim::FormStore::default();
        let base = FormId(0x800);
        forms.sigs.insert(base, *b"STAT");
        let forms = Box::leak(Box::new(forms));
        let refs = Box::leak(Box::new(fnv_sim::RefTable::default()));
        let mut world = fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default());
        let id = world.place(base, None, [0., 100., 0.], [0.; 3], 1).unwrap();
        let mut app = App::new();
        let loc = Location {
            world: 1,
            interior: None,
        };
        let mut ed = Editor {
            session: Some((world.instance_id(), loc)),
            ..default()
        };
        ed.scaled.insert(id.0);
        app.insert_resource(SimState { forms, refs, world })
            .insert_resource(nvf_play::script::fixtures::over_plugins(&[]))
            .insert_resource(ed)
            .add_message::<nvf_play::RefChanged>()
            .add_message::<RefRepose>();
        let w = app.world_mut();
        w.spawn((
            RefVisual(id.0),
            Aabb::from_min_max(Vec3::splat(-10.), Vec3::splat(10.)),
            GlobalTransform::from_translation(Vec3::new(0., 0., -100.)),
            InheritedVisibility::VISIBLE,
        ));
        let root = w
            .spawn((nvf_play::dropped::DroppedRoot(id.0), Transform::IDENTITY))
            .id();
        let untouched = w
            .spawn((
                nvf_play::dropped::DroppedRoot(id.0 + 1),
                Transform::IDENTITY,
            ))
            .id();
        w.run_system_once(move |mut scene: Scene| {
            let s = scene.pick(Ray3d::new(Vec3::ZERO, Dir3::NEG_Z)).unwrap();
            assert_eq!(s.target, Target::Ref(id.0));
            scene
                .apply(
                    &s,
                    Pose {
                        pos: [1., 80., 2.],
                        rot: [0.; 3],
                        scale: 2.,
                    },
                )
                .unwrap();
        })
        .unwrap();
        w.run_system_once(scale_created).unwrap();
        assert_eq!(
            w.resource::<SimState>().world.peek(id).unwrap().pos,
            [1., 80., 2.]
        );
        assert_eq!(w.get::<Transform>(root).unwrap().scale, Vec3::splat(2.));
        assert_eq!(w.get::<Transform>(untouched).unwrap().scale, Vec3::ONE);
    }

    #[test]
    fn live_editor_captures_game_controls_and_releases_only_its_own_hold() {
        use bevy::ecs::system::RunSystemOnce;
        let mut app = App::new();
        app.init_resource::<LiveTool>()
            .insert_resource(Editor {
                active: true,
                typing: true,
                ..default()
            })
            .insert_resource(CodemodDevToolsState {
                open: true,
                tab: DevToolsTab::Edit,
                ..default()
            });
        let w = app.world_mut();
        w.run_system_once(hold_controls).unwrap();
        assert!(w.resource::<LiveTool>().holds() && w.resource::<LiveTool>().typing());
        w.resource_mut::<CodemodDevToolsState>().open = false;
        w.run_system_once(hold_controls).unwrap();
        assert!(!w.resource::<LiveTool>().is_open() && w.resource::<LiveTool>().holds());
        w.run_system_once(nvf_play::live_tool::settle).unwrap();
        assert!(!w.resource::<LiveTool>().holds());
        w.resource_mut::<LiveTool>().open("other");
        w.run_system_once(hold_controls).unwrap();
        assert_eq!(w.resource::<LiveTool>().who(), Some("other"));
    }

    #[test]
    fn controller_dead_zone_and_diagonals_are_bounded() {
        assert_eq!(stick(Vec2::splat(0.08)), Vec2::ZERO);
        assert!(stick(Vec2::ONE).length() <= 1.);
        assert!(stick(Vec2::X * 0.5).x > 0.);
    }

    #[test]
    fn grab_keeps_pick_offset_and_wheel_changes_reach_in_game_space() {
        let ray = Ray3d::new(Vec3::ZERO, Dir3::NEG_Z);
        let mut grab = Grab::start(ray, Vec3::new(10., 20., -120.));
        assert_eq!(grab.drag(ray, 0.), None);
        let moved = Ray3d::new(Vec3::new(4., 7., 0.), Dir3::NEG_Z);
        assert_eq!(grab.drag(moved, 0.), Some([14., 120., 27.]));
        assert!(grab.drag(moved, 1.).unwrap()[1] > 120.);
        assert_eq!(grab.drag(moved, -1000.).unwrap()[1], 8.);
        assert_eq!(grab.drag(moved, 1000.).unwrap()[1], 20000.);
    }

    #[test]
    fn edits_replace_one_layout_entry_and_never_alias_vehicle_tokens() {
        let mut ed = Editor::default();
        let p = Pose::at([1., 2., 3.]);
        let mut s = Selection {
            target: Target::Ref(2),
            asset: Asset::Game(42),
            pose: p,
            original: p,
        };
        ed.remember(&s);
        s.pose.pos[0] = 12.;
        ed.remember(&s);
        assert_eq!(ed.layout.len(), 1);
        let line = &ed.layout[&s.target];
        assert!(line.contains("base=0x0000002A") && line.contains("x=12"));
        s.target = Target::Vehicle(HandleToken::new(2).unwrap());
        s.asset = Asset::Vehicle("test".into(), "cart".into());
        ed.remember(&s);
        assert_eq!(ed.layout.len(), 2);
        assert!(ed.layout[&s.target].contains("vehicles.spawn_vehicle(\"cart\""));
        assert!(ed.layout[&s.target].contains("w=1"));
    }

    #[test]
    fn close_cancels_pending_changes_and_restores_camera() {
        let mut app = App::new();
        let t = Transform::from_xyz(1., 2., 3.);
        let id = app
            .world_mut()
            .spawn((PlayerCamera, Transform::IDENTITY))
            .id();
        let mut ed = Editor {
            active: true,
            restore: Some((id, t)),
            flight: Some(Transform::IDENTITY),
            change: Some(Pose::at([0.; 3])),
            spawn: Some(Asset::Game(42)),
            ..default()
        };
        ed.close();
        assert!(ed.flight.is_none() && ed.change.is_none() && ed.spawn.is_none());
        app.insert_resource(ed).add_systems(First, restore);
        app.update();
        assert_eq!(app.world().get::<Transform>(id), Some(&t));
        assert!(app.world().resource::<Editor>().restore.is_none());
    }

    #[test]
    fn layout_limit_still_allows_updates_to_tracked_placements() {
        let mut ed = Editor::default();
        let p = Pose::at([0.; 3]);
        let mut s = Selection {
            target: Target::Ref(0),
            asset: Asset::Game(1),
            pose: p,
            original: p,
        };
        for id in 0..=1024 {
            s.target = Target::Ref(id);
            ed.remember(&s);
        }
        assert_eq!(ed.layout.len(), 1024);
        assert!(ed.status.contains("full"));
        s.target = Target::Ref(0);
        s.pose.pos[0] = 100.;
        ed.remember(&s);
        assert!(ed.layout[&s.target].contains("x=100"));
    }

    #[test]
    fn invalid_pose_never_reaches_the_world() {
        assert!(!Pose::at([f32::NAN; 3]).valid());
        let mut p = Pose::at([1.; 3]);
        p.scale = 0.;
        assert!(!p.valid());
        p.scale = 50.;
        assert!(p.valid());
        p.rot[0] = f32::INFINITY;
        assert!(!p.valid());
    }

    #[test]
    fn click_to_select_without_movement_records_no_edit() {
        use bevy::ecs::system::RunSystemOnce;
        let ray = Ray3d::new(Vec3::ZERO, Dir3::NEG_Z);
        let point = Vec3::new(0., 0., -100.);
        let mut grab = Grab::start(ray, point);
        assert!(grab.drag(ray, 0.).is_none());
        let moved_ray = Ray3d::new(Vec3::new(10., 0., 0.), Dir3::NEG_Z);
        assert!(grab.drag(moved_ray, 0.).is_some());

        let mut app = App::new();
        app.add_message::<nvf_play::RefChanged>()
            .add_message::<RefRepose>();
        let pose = Pose::at([10., 20., 30.]);
        let selection = Selection {
            target: Target::Ref(0x1234),
            asset: Asset::Game(0x800),
            pose,
            original: pose,
        };
        let mut studio = studio::Studio::default();
        app.world_mut()
            .run_system_once(move |mut scene: Scene| {
                let moved = studio.transform(&mut scene, &selection, pose, true).unwrap();
                assert!(moved.is_empty());
                assert!(!studio.dirty);
                assert_eq!(studio.data.place_count(), 0);
            })
            .unwrap();
    }
}
