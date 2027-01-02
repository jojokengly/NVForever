//! [design] Persist typed world-builder operations only. Mesh arrays go through
//! normal editor placement so their transforms have a single source of truth.
use super::author::literal;
use super::*;
use nvf_codemods::codemod_p2a::fnv_codemod::{phase2a, phase3b};
use serde::{Deserialize, Serialize};

type Point = [f32; 3];

pub(super) struct Definition {
    pub key: String,
    pub code: String,
    pub shell: Option<String>,
    pub outside: bool,
}

pub(super) fn open_air(scene: &Scene, owner: &str, key: &str) -> Result<(), String> {
    use nvf_codemods::codemod_p3b::{EnvironmentKind, EnvironmentSpec};
    use phase3b::Phase3bHost;
    let bridge = scene.builder.as_deref().ok_or("Room bridge unavailable")?;
    let r = bridge
        .snapshot_interiors()
        .1
        .into_iter()
        .find(|r| r.owner.mod_id.as_ref() == owner && r.spec.cell_key == key)
        .ok_or("Room not available")?;
    bridge.set_cell_environment(
        &r.owner,
        r.token,
        EnvironmentSpec {
            kind: EnvironmentKind::Exterior,
            climate: None,
        },
    )?;
    Ok(())
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Brush {
    Raise,
    Lower,
    Flatten,
    Smooth,
}

#[derive(Serialize, Deserialize)]
enum Edit {
    Sculpt(Brush, Point, f32, f32),
    Region(Option<String>, Point, f32),
    Door(Option<String>, Point, Option<String>, Point, f32, String),
    Room {
        name: String,
        min: Point,
        max: Point,
        ambient: [f32; 4],
        intensity: f32,
        fog: [f32; 4],
        near: f32,
        far: f32,
        audio: Option<String>,
        shell: Option<String>,
        spawn: Point,
        yaw: f32,
        fast: bool,
        #[serde(default)]
        outside: bool,
    },
}

fn vector([x, y, z]: Point) -> String {
    format!("{{x={x},y={y},z={z}}}")
}
fn color([r, g, b, a]: [f32; 4]) -> String {
    format!("{{r={r},g={g},b={b},a={a}}}")
}
fn optional(s: &Option<String>) -> String {
    s.as_deref().map_or_else(|| "nil".into(), literal)
}

// [design] Preserve the original global index across owner and replay phase filters.
const MAX_EDITS: usize = 1024;
fn generated_key(index: usize) -> String {
    format!("forge_build_{index}")
}

fn checked_edits<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<(String, Edit)>, D::Error> {
    use serde::de::Error;
    let edits = Vec::<(String, Edit)>::deserialize(deserializer)?;
    validate_edits(&edits).map_err(D::Error::custom)?;
    Ok(edits)
}

fn validate_edits(edits: &[(String, Edit)]) -> Result<(), String> {
    if edits.len() > MAX_EDITS {
        return Err("Too many construction edits".into());
    }
    for (owner, edit) in edits {
        phase3b::validate_world_key("Construction owner", owner)?;
        edit.validate()?;
    }
    Ok(())
}

impl Edit {
    fn validate(&self) -> Result<(), String> {
        let point = |p: &Point| Pose::at(*p).valid();
        let heading = |yaw: &f32| yaw.abs() <= 36000.;
        let cell = |key: &Option<String>| {
            if let Some(k) = key {
                phase3b::validate_world_key("Room key", k)?;
            }
            Ok::<(), String>(())
        };
        let valid = match self {
            Self::Sculpt(_, p, r, h) => point(p) && (16.0..=2048.).contains(r) && h.abs() <= 512.,
            Self::Region(key, [x, y, z], r) => {
                cell(key)?;
                (16.0..=1024.).contains(r)
                    && point(&[x - r, y - r, z - 16.])
                    && point(&[x + r, y + r, z + 96.])
            }
            Self::Door(src, p, dst, q, yaw, prompt) => {
                cell(src)?;
                cell(dst)?;
                phase3b::validate_world_text("Door prompt", prompt)?;
                src != dst && point(p) && point(q) && heading(yaw)
            }
            Self::Room {
                name,
                min,
                max,
                ambient,
                intensity,
                fog,
                near,
                far,
                audio,
                shell,
                spawn,
                yaw,
                ..
            } => {
                phase3b::validate_world_text("Room name", name)?;
                if let Some(path) = shell {
                    phase2a::validate_asset_path(
                        path,
                        phase3b::ALLOWED_MESH_EXTENSIONS,
                        false,
                        "Room shell",
                    )?;
                }
                if let Some(path) = audio {
                    phase2a::validate_asset_path(
                        path,
                        phase3b::ALLOWED_AUDIO_EXTENSIONS,
                        false,
                        "Room audio",
                    )?;
                }
                point(min)
                    && point(max)
                    && point(spawn)
                    && heading(yaw)
                    && min.iter().zip(max).all(|(a, b)| a < b)
                    && ambient.iter().chain(fog).all(|v| (0.0..=1.).contains(v))
                    && (0.0..=8.).contains(intensity)
                    && (0.0..=10_000_000.).contains(far)
                    && (0.0..=*far).contains(near)
            }
        };
        if !valid {
            return Err("Invalid construction coordinates, bounds or settings".into());
        }
        Ok(())
    }
    fn command(&self, index: usize) -> Result<String, String> {
        self.validate()?;
        let key = literal(&generated_key(index));
        let call = match self {
            Self::Sculpt(brush, p, r, h) => {
                let brush = match brush {
                    Brush::Raise => "raise",
                    Brush::Lower => "lower",
                    Brush::Flatten => "flatten",
                    Brush::Smooth => "smooth",
                };
                format!(
                    "set_terrain_sculpt_layer({key},{{brush=\"{brush}\",center={},\
                    radius={r},delta_height={h},falloff=0.5}})",
                    vector(*p),
                )
            }
            Self::Region(cell, [x, y, z], r) => {
                let (a, b, c, d) = (x - r, x + r, y - r, y + r);
                format!(
                    "bake_navmesh_region({{region_key={key},cell={},\
                    bounds_min={},bounds_max={},\
                    surfaces={{{{p0={},p1={},p2={},p3={}}}}}}})",
                    optional(cell),
                    vector([a, c, z - 16.]),
                    vector([b, d, z + 96.]),
                    vector([a, c, *z]),
                    vector([b, c, *z]),
                    vector([b, d, *z]),
                    vector([a, d, *z]),
                )
            }
            Self::Door(src, p, dst, q, yaw, prompt) => format!(
                "register_door_portal({{portal_key={key},src_cell={},src_pos={},src_radius=96,\
                    dst_cell={},dst_pos={},dst_yaw={yaw},\
                    prompt_text={}}})",
                optional(src),
                vector(*p),
                optional(dst),
                vector(*q),
                literal(prompt),
            ),
            Self::Room {
                name,
                min,
                max,
                ambient,
                intensity,
                fog,
                near,
                far,
                audio,
                shell,
                spawn,
                yaw,
                fast,
                ..
            } => format!(
                "define_interior_cell({{cell_key={key},name={},\
                    bounds_min={},bounds_max={},\
                    ambient_color={},ambient_intensity={intensity},\
                    fog_color={},fog_near={near},fog_far={far},\
                    ambient_audio={},shell_asset={},\
                    default_spawn={{pos={},yaw={yaw}}},allow_fast_travel={fast}}})",
                literal(name),
                vector(*min),
                vector(*max),
                color(*ambient),
                color(*fog),
                optional(audio),
                optional(shell),
                vector(*spawn),
            ),
        };
        Ok(format!("assert(world_builder.{call})"))
    }
}

#[derive(Clone, Copy)]
enum Action {
    Wall,
    Floor,
    Ceiling,
    Mark,
    Link,
    Copy,
    Sculpt(Brush),
    Bake,
    Start,
    Path,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Tool {
    #[serde(deserialize_with = "checked_edits")]
    edits: Vec<(String, Edit)>,
    #[serde(skip)]
    live: Live,
}
struct Live {
    action: Option<Action>,
    queue: Vec<(Asset, Pose)>,
    cols: usize,
    rows: usize,
    pitch: f32,
    height: f32,
    radius: f32,
    delta: f32,
    door: Option<(String, Option<String>, Point)>,
    prompt: String,
    start: Option<(Location, Point)>,
    path: Vec<Point>,
}
impl Default for Live {
    fn default() -> Self {
        Self {
            action: None,
            queue: vec![],
            cols: 3,
            rows: 2,
            pitch: 128.,
            height: 256.,
            radius: 128.,
            delta: 32.,
            door: None,
            prompt: "Enter".into(),
            start: None,
            path: vec![],
        }
    }
}

impl Live {
    fn array(
        &self,
        kind: Action,
        at: Pose,
        selection: &Selection,
    ) -> Result<Vec<(Asset, Pose)>, String> {
        let mut result = Vec::new();
        let (sin, cos) = selection.pose.rot[2].sin_cos();
        for i in 0..self.cols {
            for j in 0..self.rows {
                let x = i as f32 * self.pitch;
                let y = j as f32 * self.pitch;
                let (y, z) = match kind {
                    Action::Wall => (0., y),
                    Action::Ceiling => (y, self.height),
                    _ => (y, 0.),
                };
                let mut pose = selection.pose;
                // References turn with negated Euler angles (fnv_world::transform::ref_rotation).
                pose.pos = [
                    at.pos[0] + cos * x + sin * y,
                    at.pos[1] - sin * x + cos * y,
                    at.pos[2] + z,
                ];
                if !pose.valid() {
                    return Err("Array outside world bounds".into());
                }
                // A freshly placed module usually sits exactly at the cursor.
                // Keep that instance instead of stacking a second one on it.
                if Vec3::from(pose.pos).distance(Vec3::from(selection.pose.pos)) > 0.001 {
                    result.push((selection.asset.clone(), pose));
                }
            }
        }
        Ok(result)
    }
    fn link(&self, owner: &str, dst: Option<String>, at: Pose) -> Result<Edit, String> {
        let (_, src, p) = self
            .door
            .as_ref()
            .filter(|(id, ..)| id == owner)
            .ok_or("Mark an entrance first")?;
        if src == &dst {
            return Err("Choose a different room or exterior".into());
        }
        Ok(Edit::Door(
            src.clone(),
            *p,
            dst,
            at.pos,
            at.rot[2].to_degrees(),
            self.prompt.clone(),
        ))
    }
}

impl Tool {
    pub(super) fn drain(&mut self) -> Vec<(Asset, Pose)> {
        std::mem::take(&mut self.live.queue)
    }
    pub(super) fn rooms(&self, owner: &str) -> Result<Vec<Definition>, String> {
        validate_edits(&self.edits)?;
        let mut rooms = Vec::new();
        for (i, (id, edit)) in self.edits.iter().enumerate() {
            if id != owner {
                continue;
            }
            if let Edit::Room { shell, outside, .. } = edit {
                rooms.push(Definition {
                    key: generated_key(i),
                    code: edit.command(i)?,
                    shell: shell.clone(),
                    outside: *outside,
                });
            }
        }
        Ok(rooms)
    }
    pub(super) fn jobs(&self, owner: &str) -> Result<Vec<String>, String> {
        validate_edits(&self.edits)?;
        self.edits
            .iter()
            .enumerate()
            .filter(|(_, (id, e))| id == owner && !matches!(e, Edit::Room { .. }))
            .map(|(i, (_, e))| e.command(i))
            .collect()
    }
    #[cfg(test)]
    pub(super) fn source(&self, owner: &str) -> Result<String, String> {
        Ok(self.jobs(owner)?.join("\n"))
    }
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, selected: Option<&Selection>, owner: &str) {
        let l = &mut self.live;
        ui.collapsing("Construction",|ui|{
            ui.label("Select an oriented module. Arrays retain its scale and rotation.");
            ui.add(egui::Slider::new(&mut l.cols,1..=8).text("Columns"));
            ui.add(egui::Slider::new(&mut l.rows,1..=8).text("Rows / courses"));
            ui.add(egui::Slider::new(&mut l.pitch,1.0..=1024.).text("Spacing"));
            ui.add(egui::Slider::new(&mut l.height,0.0..=2048.).text("Ceiling rise"));
            ui.add_enabled_ui(selected.is_some_and(|s|!matches!(s.asset,Asset::Vehicle(..))),|ui|{
                ui.horizontal_wrapped(|ui|{
                    for (label,a) in [("Wall",Action::Wall),("Floor",Action::Floor),("Ceiling",Action::Ceiling)]{
                        if ui.button(label).clicked(){l.action=Some(a)}
                    }
                });
            });
            ui.separator();
            ui.label("World builder · requires world.build");
            if ui.button("Duplicate current room shell and settings").clicked(){l.action=Some(Action::Copy)}
            ui.label("One-way portal · mark the entrance, travel, then set arrival. Repeat for return.");
            if ui.button("Mark entrance").clicked(){l.action=Some(Action::Mark)}
            ui.text_edit_singleline(&mut l.prompt);
            if ui.add_enabled(l.door.as_ref().is_some_and(|(id,..)|id==owner),egui::Button::new("Link arrival here")).clicked(){l.action=Some(Action::Link)}
            ui.separator();
            ui.label("Exterior sculpt · generated surface and collider. Patches apply by coordinates across all exterior worldspaces; lowering cannot cut through base terrain.");
            ui.add(egui::Slider::new(&mut l.radius,16.0..=1024.).text("Brush radius / nav half-width"));
            ui.add(egui::Slider::new(&mut l.delta,1.0..=256.).text("Raise / lower amount"));
            ui.horizontal_wrapped(|ui|{
                for (label,b) in [("Raise",Brush::Raise),("Lower",Brush::Lower),("Flatten",Brush::Flatten),("Smooth",Brush::Smooth)] {
                    if ui.button(label).clicked(){l.action=Some(Action::Sculpt(b))}
                }
            });
            ui.label("Runtime walkable square · adds to the live graph, leaves base NAVM unchanged. Place on clear level ground.");
            if ui.button("Bake walkable square").clicked(){l.action=Some(Action::Bake)}
            if ui.button("Mark path start").clicked(){l.action=Some(Action::Start)}
            if ui.add_enabled(l.start.is_some(),egui::Button::new("Preview live path to cursor")).clicked(){l.action=Some(Action::Path)}
            if ui.button("Clear preview").clicked(){l.start=None;l.path.clear()}
        });
    }

    pub(super) fn tick(
        &mut self,
        scene: &mut Scene,
        at: Pose,
        selected: Option<&Selection>,
        owner: &str,
        gizmos: &mut Gizmos,
    ) -> Result<Option<String>, String> {
        let l = &mut self.live;
        if let Some((loc, _)) = &l.start {
            if scene.location.as_deref() != Some(loc) {
                l.start = None;
                l.path.clear()
            } else {
                for w in l.path.windows(2) {
                    gizmos.line(
                        to_bevy(w[0]) + Vec3::Y * 4.,
                        to_bevy(w[1]) + Vec3::Y * 4.,
                        Color::srgb(0.1, 1., 0.5),
                    );
                }
            }
        }
        let Some(action) = l.action.take() else {
            return Ok(None);
        };
        if !at.valid() {
            return Err("Invalid cursor pose".into());
        }
        let loc = *scene.location.as_deref().ok_or("Location unavailable")?;
        let room = || {
            let id = loc.interior.ok_or("Enter an authored room first")?;
            scene
                .builder
                .as_deref()
                .and_then(|b| b.interior_cell_by_form(id))
                .filter(|r| r.owner.mod_id.as_ref() == owner)
                .ok_or("Use a room owned by the selected mod")
        };
        let cell = || {
            loc.interior
                .map(|_| room().map(|r| r.spec.cell_key))
                .transpose()
        };
        let edit = match action {
            Action::Wall | Action::Floor | Action::Ceiling => {
                let selection = selected.ok_or("Select a module first")?;
                if matches!(selection.asset, Asset::Vehicle(..)) {
                    return Err("Select a building module".into());
                }
                let batch = l.array(action, at, selection)?;
                l.queue.extend(batch);
                return Ok(Some(format!("Queued {} modules", l.queue.len())));
            }
            Action::Mark => {
                l.door = Some((owner.into(), cell()?, at.pos));
                return Ok(Some("Entrance marked".into()));
            }
            Action::Link => l.link(owner, cell()?, at)?,
            Action::Copy => {
                let record = room()?;
                let s = record.spec;
                let a = s.ambient_color;
                let f = s.fog_color;
                Edit::Room {
                    name: format!("{} (copy)", s.name),
                    min: s.bounds_min,
                    max: s.bounds_max,
                    ambient: [a.r, a.g, a.b, a.a],
                    intensity: s.ambient_intensity,
                    fog: [f.r, f.g, f.b, f.a],
                    near: s.fog_near,
                    far: s.fog_far,
                    audio: s.ambient_audio,
                    shell: s.shell_asset,
                    spawn: s.default_spawn.pos,
                    yaw: s.default_spawn.yaw,
                    fast: s.allow_fast_travel,
                    outside: record.env.kind == nvf_codemods::codemod_p3b::EnvironmentKind::Exterior,
                }
            }
            Action::Sculpt(b) => {
                if loc.interior.is_some() {
                    return Err("Sculpt terrain outdoors".into());
                }
                Edit::Sculpt(
                    b,
                    at.pos,
                    l.radius,
                    if matches!(b, Brush::Raise | Brush::Lower) {
                        l.delta
                    } else {
                        0.
                    },
                )
            }
            Action::Bake => Edit::Region(cell()?, at.pos, l.radius),
            Action::Start => {
                l.start = Some((loc, at.pos));
                l.path.clear();
                return Ok(Some("Path start marked".into()));
            }
            Action::Path => {
                l.path.clear();
                let (_, p) = l.start.ok_or("Mark a path start here")?;
                let space = loc
                    .interior
                    .map_or(fnv_nav::Space::World(loc.world), fnv_nav::Space::Interior);
                l.path = scene
                    .nav
                    .as_deref()
                    .ok_or("Navigation unavailable")?
                    .find_navmesh_path(space, p, at.pos)?;
                return Ok(Some(format!("Live route · {} points", l.path.len())));
            }
        };
        let index = self.edits.len();
        if index >= MAX_EDITS {
            return Err("Construction edit limit reached".into());
        }
        phase3b::validate_world_key("Construction owner", owner)?;
        author::eval(scene, owner, &edit.command(index)?)?;
        if matches!(&edit, Edit::Room { outside: true, .. }) {
            open_air(scene, owner, &generated_key(index))?;
        }
        if matches!(action, Action::Link) {
            l.door = None
        }
        self.edits.push((owner.into(), edit));
        Ok(Some(format!("Applied forge_build_{index}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_codemods::codemod_p2a::fnv_codemod::{Host, Package};
    use std::{sync::Arc, time::Duration};

    #[test]
    fn modular_arrays_follow_selected_yaw_and_cursor_height() {
        let mut pose = Pose::at([0.; 3]);
        pose.rot[2] = std::f32::consts::FRAC_PI_2;
        let selected = Selection {
            target: Target::Ref(7),
            asset: Asset::Game(9),
            pose,
            original: pose,
        };
        let live = Live::default();
        let aligned = live.array(Action::Wall, pose, &selected).unwrap();
        assert_eq!(aligned.len(), 5);
        assert!(aligned.iter().all(|(_, p)| p.pos != pose.pos));
        let cursor = Pose::at([10., 20., 30.]);
        let wall = live.array(Action::Wall, cursor, &selected).unwrap();
        assert_eq!(wall.len(), 6);
        assert_eq!(wall[1].1.pos, [10., 20., 158.]);
        assert!((wall[2].1.pos[1] + 108.).abs() < 0.001);
        let floor = live.array(Action::Floor, cursor, &selected).unwrap();
        assert!((floor[1].1.pos[0] - 138.).abs() < 0.001);
        assert_eq!(floor[1].1.pos[2], 30.);
        assert_eq!(
            live.array(Action::Ceiling, cursor, &selected).unwrap()[1]
                .1
                .pos[2],
            286.
        );
    }

    #[test]
    fn construction_replay_commits_room_portal_terrain_and_nav() {
        let dir = tempfile::tempdir().unwrap();
        let package = Package::open(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent().unwrap().parent().unwrap().join("examples/codemods/live-layout"),
        )
        .unwrap();
        let mut script = nvf_play::script::fixtures::over_plugins(&[]);
        let game = &mut script.rt.as_mut().unwrap().game;
        let mut host = Host::new(None, 123, Duration::ZERO).unwrap();
        let builder = nvf_codemods::codemod_p3b::Phase3bBridge::new();
        host.set_dev_mode(true);
        host.set_phase3b_host(Arc::new(builder.clone())).unwrap();
        host.set_phase2c_host(Arc::new(Phase2cBridge::default()))
            .unwrap();
        host.load_package_in_game(&package, dir.path(), None, game)
            .unwrap();
        let mut tool = Tool::default();
        let owner = "live-layout";
        let prompt = "Open \"studio\"";
        let cell = Some("forge_build_0".to_string());
        for edit in [
            Edit::Room {
                name: "Studio".into(),
                min: [-512.; 3],
                max: [512.; 3],
                ambient: [1.; 4],
                intensity: 1.,
                fog: [0.; 4],
                near: 10.,
                far: 2048.,
                audio: None,
                shell: None,
                spawn: [0.; 3],
                yaw: 0.,
                fast: false,
                outside: true,
            },
            Edit::Door(None, [10.; 3], cell.clone(), [0.; 3], 90., prompt.into()),
            Edit::Region(cell, [0.; 3], 128.),
            Edit::Sculpt(Brush::Raise, [0.; 3], 128., 32.),
        ] {
            tool.edits.push((owner.into(), edit));
        }
        assert!(tool.source("other").unwrap().is_empty());
        assert!(tool.rooms("other").unwrap().is_empty());
        let rooms = tool.rooms(owner).unwrap();
        assert_eq!(rooms.len(), 1);
        assert_eq!(rooms[0].key, "forge_build_0");
        assert!(rooms[0].shell.is_none());
        assert!(rooms[0].outside);
        let jobs = tool.jobs(owner).unwrap();
        assert_eq!(jobs.len(), 3);
        assert_eq!(tool.source(owner).unwrap(), jobs.join("\n"));
        assert!(!tool.source(owner).unwrap().contains("define_interior_cell"));
        assert!(jobs[0].contains("forge_build_1"));
        assert!(jobs[1].contains("forge_build_2"));
        assert!(jobs[2].contains("forge_build_3"));
        for source in std::iter::once(&rooms[0].code).chain(&jobs) {
            let result = host.eval_layout(owner, source, game).unwrap();
            assert!(result.ok, "{source}: {}", result.output);
        }
        assert_eq!(builder.snapshot_portals().1[0].spec.prompt_text, prompt);
        assert_eq!(
            builder.snapshot_navmesh_regions()[0].cell_form_id,
            Some(builder.snapshot_interiors().1[0].form_id)
        );
        assert_eq!(builder.evaluate_terrain_sculpt(0., 0., 0.), 32.);
    }

    #[test]
    fn construction_rejects_invalid_project_fields_and_preserves_room_indices() {
        let mut tool = Tool::default();
        let owner = "layout";
        let patch = || Edit::Sculpt(Brush::Raise, [0.; 3], 64., 12.);
        tool.edits.push(("other".into(), patch()));
        tool.edits.push((
            owner.into(),
            Edit::Room {
                name: "Room".into(),
                min: [-512.; 3],
                max: [512.; 3],
                ambient: [1.; 4],
                intensity: 1.,
                fog: [0.; 4],
                near: 0.,
                far: 100.,
                audio: None,
                shell: Some("assets/a.glb".into()),
                spawn: [0.; 3],
                yaw: 0.,
                fast: false,
                outside: true,
            },
        ));
        let rooms = tool.rooms(owner).unwrap();
        assert_eq!(rooms[0].key, "forge_build_1");
        assert_eq!(rooms[0].shell.as_deref(), Some("assets/a.glb"));
        assert!(tool.jobs(owner).unwrap().is_empty());
        if let Edit::Room { shell, .. } = &mut tool.edits[1].1 {
            *shell = Some("assets/../a.glb".into());
        }
        assert!(tool.rooms(owner).is_err());
        assert!(tool.jobs(owner).is_err());
        assert!(Edit::Region(Some("bad key".into()), [0.; 3], 128.)
            .command(0)
            .is_err());
        assert!(Edit::Sculpt(Brush::Lower, [f32::NAN; 3], 64., 1.)
            .command(0)
            .is_err());
        assert!(Edit::Region(None, [0.; 3], f32::INFINITY)
            .command(0)
            .is_err());
        tool.edits = (0..=MAX_EDITS).map(|_| (owner.into(), patch())).collect();
        assert!(tool.jobs(owner).is_err());
    }

    #[test]
    fn linked_door_stores_camera_heading_degrees() {
        let live = Live {
            door: Some(("live-layout".into(), None, [10., 20., 30.])),
            ..Live::default()
        };

        for (heading_deg, pitch) in [(90.0_f32, 0.0_f32), (135.0, 0.35), (270.0, -0.25)] {
            let flight = Transform::from_translation(Vec3::new(0., 64., 0.))
                .with_rotation(nvf_play::space::look_rotation(
                    heading_deg.to_radians(),
                    pitch,
                ));
            let at = cursor_pose(&flight);
            let edit = live
                .link("live-layout", Some("forge_build_0".into()), at)
                .unwrap();
            let Edit::Door(_, _, _, _, yaw, _) = edit else {
                panic!("expected linked door edit");
            };
            assert!(
                (yaw - heading_deg).abs() < 0.01,
                "expected linked door arrival yaw {heading_deg}°, got {yaw}°"
            );
            let cmd = edit.command(1).unwrap();
            assert!(
                cmd.contains(&format!("dst_yaw={yaw}")),
                "generated portal command must carry camera heading: {cmd}"
            );
        }
    }
}
