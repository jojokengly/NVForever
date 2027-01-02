//! [design] Session authoring. The owner executes its own commands with its
//! normal permissions and lifecycle. Never edit a package or a game archive.
use super::*;
use nvf_codemods::codemod_p2a::fnv_codemod::{
    phase3b::{self, Phase3bHost},
    ApiVersion,
};
use nvf_codemods::codemod_p3b::{EnvironmentKind, EnvironmentSpec};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Page {
    #[default]
    Library,
    Cells,
    Files,
}

#[derive(Default)]
pub(super) struct Author {
    page: Page,
    pub(super) owner: String,
    key: String,
    name: String,
    size: f32,
    outside: bool,
    shell: Option<String>,
    cells: Vec<Cell>,
    current: Option<(String, String)>,
    generation: Option<(u64, Option<u32>)>,
    sources: BTreeMap<HandleToken, String>,
    action: Option<Action>,
    pending: Option<(u32, u8)>,
    pub(super) made: Option<super::project::Room>,
    files: super::files::Browser,
}

struct Cell {
    owner: String,
    key: String,
    name: String,
    kind: EnvironmentKind,
    source: String,
}
enum Action {
    Create,
    Enter(String),
    Exit,
    Model(String),
}
const HELP: &str = "Start an active Luau mod such as live-layout. Cells need world.build and models need content.define.";

// Escape data for double-quoted Luau literals. Decimal escapes are padded so
// a following digit cannot change their value.
pub(super) fn literal(input: &str) -> String {
    use std::fmt::Write;
    let mut out = String::from("\"");
    for c in input.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0'..='\x1f' | '\x7f' => {
                let _ = write!(out, "\\{:03}", c as u32);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}
pub(super) fn define(
    key: &str,
    name: &str,
    half: f32,
    shell: Option<&str>,
) -> Result<String, String> {
    phase3b::validate_world_key("Cell key", key)?;
    phase3b::validate_world_text("Cell name", name)?;
    if !(128.0..=8192.0).contains(&half) {
        return Err("Choose a width between 256 and 16384 units".into());
    }
    let shell = shell.map_or_else(|| "nil".to_owned(), literal);
    Ok(format!(
        "assert(world_builder.define_interior_cell({{\n  cell_key={}, name={}, shell_asset={shell},\n  bounds_min={{x=-{half},y=-{half},z=-128}}, bounds_max={{x={half},y={half},z={half}}},\n  ambient_color={{r=0.68,g=0.72,b=0.8,a=1}}, ambient_intensity=1,\n  fog_color={{r=0.32,g=0.38,b=0.45,a=1}}, fog_near=1024, fog_far=16384,\n  default_spawn={{pos={{x=0,y=0,z=0}},yaw=0}}\n}}))",
        literal(key),
        literal(name)
    ))
}

impl Author {
    pub(super) fn cancel(&mut self) {
        self.action = None;
        self.pending = None;
    }
    pub(super) fn resolve(&mut self, scene: &Scene) -> Result<Option<Selection>, String> {
        let Some((alias, remaining)) = self.pending.take() else {
            return Ok(None);
        };
        let bridge = scene
            .content
            .as_deref()
            .ok_or("Content bridge unavailable")?;
        let id = bridge.resolve_world_ref(alias);
        if id != alias {
            if let Some(s) = scene.read(Target::Ref(id)) {
                return Ok(Some(s));
            }
        }
        if remaining == 0 {
            return Err("Placement did not reach the active world.".into());
        }
        self.pending = Some((alias, remaining - 1));
        Ok(None)
    }
    pub(super) fn owner_ui(&mut self, ui: &mut egui::Ui, snap: &super::super::DevToolsSnapshot) {
        let owners: Vec<_> = snap
            .mods
            .iter()
            .filter(|m| {
                m.runtime.is_script()
                    && m.status == super::super::ModRuntimeStatus::Active
                    && m.api >= ApiVersion::V02
            })
            .collect();
        if !owners.iter().any(|m| m.mod_id == self.owner) {
            self.owner = owners
                .iter()
                .find(|m| m.mod_id == "live-layout")
                .or(owners.first())
                .map(|m| m.mod_id.clone())
                .unwrap_or_default();
            self.shell = None;
        }
        let before = self.owner.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label("Author as");
            for m in &owners {
                ui.selectable_value(&mut self.owner, m.mod_id.clone(), &m.mod_id);
            }
        });
        if self.owner != before {
            self.shell = None;
            self.action = None;
        }
    }
    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        snap: &super::super::DevToolsSnapshot,
        preview: &mut preview::Browser,
    ) -> bool {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.page, Page::Library, "Library");
            ui.selectable_value(&mut self.page, Page::Cells, "Cells");
            ui.selectable_value(&mut self.page, Page::Files, "Model files");
        });
        let owners: Vec<_> = snap
            .mods
            .iter()
            .filter(|m| {
                m.runtime.is_script()
                    && m.status == super::super::ModRuntimeStatus::Active
                    && m.api >= ApiVersion::V02
            })
            .collect();
        if self.page == Page::Library {
            return false;
        }
        let owner = owners.iter().find(|m| m.mod_id == self.owner);
        if owner.is_none() {
            ui.label(HELP);
        }
        if self.page == Page::Files {
            if let Some((path, shell)) = self.files.ui(ui, &self.owner, preview) {
                if shell {
                    self.shell = Some(path);
                    self.page = Page::Cells;
                } else {
                    self.action = Some(Action::Model(path));
                }
            }
            return true;
        }
        if let Some((owner, key)) = &self.current {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Here · {owner} / {key}"));
                if ui.button("Return outside").clicked() {
                    self.action = Some(Action::Exit);
                }
            });
        }
        let Some(m) = owner else {
            return true;
        };
        if m.api < ApiVersion::V03 {
            ui.label("Cells require API 0.3 or later.");
            return true;
        }
        if self.size == 0. {
            self.size = 2048.;
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.key)
                    .desired_width(155.)
                    .hint_text("Unique cell key"),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.name)
                    .desired_width(180.)
                    .hint_text("Display name"),
            );
            ui.label("Width");
            ui.add(
                egui::DragValue::new(&mut self.size)
                    .range(256.0..=16384.)
                    .speed(16.),
            );
        });
        if m.api < ApiVersion::V031 {
            self.outside = false;
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.outside, false, "Interior");
            ui.add_enabled_ui(m.api >= ApiVersion::V031, |ui| {
                ui.selectable_value(&mut self.outside, true, "Open air");
            });
            if ui.button("Create cell").clicked() {
                self.action = Some(Action::Create);
            }
        });
        if let Some(shell) = &self.shell {
            ui.label(format!("Shell · {shell}"));
            if ui.button("Remove shell").clicked() {
                self.shell = None;
            }
        } else {
            ui.weak("Empty floor at Z = 0. Choose a GLB or glTF shell from Model files.");
        }
        egui::ScrollArea::vertical()
            .id_salt("cells")
            .max_height(155.)
            .show(ui, |ui| {
                for c in self.cells.iter().filter(|c| c.owner == self.owner) {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Enter").clicked() {
                            self.action = Some(Action::Enter(c.key.clone()));
                        }
                        if !c.source.is_empty() && ui.button("Copy cell").clicked() {
                            ui.ctx().copy_text(c.source.clone());
                        }
                        ui.label(format!("{} · {} · {:?}", c.key, c.name, c.kind));
                    });
                }
            });
        true
    }

    pub(super) fn tick(
        &mut self,
        scene: &mut Scene,
        mut at: Pose,
        preview: &preview::Browser,
    ) -> Result<Option<String>, String> {
        if self.page == Page::Library {
            return Ok(None);
        }
        if self.page == Page::Files {
            self.files.refresh(scene, &self.owner);
        }
        let Some(action) = self.action.take() else {
            self.sync(scene);
            return Ok(None);
        };
        if let Action::Model(path) = action {
            at.rot[2] = preview.yaw(&Asset::File(0, self.owner.clone(), path.clone()));
            let alias = self.files.place(scene, &self.owner, path, at)?;
            self.pending = Some((alias, 60));
            return Ok(Some("Placing model…".into()));
        }
        let bridge = scene
            .builder
            .as_deref()
            .ok_or("World builder unavailable")?
            .clone();
        let owner = &self.owner;
        let msg = match action {
            Action::Create => {
                let key = self.key.trim();
                let name = self.name.trim();
                let source = define(key, name, self.size * 0.5, self.shell.as_deref())?;
                if self.cells.iter().any(|c| c.key == key && &c.owner == owner) {
                    return Err("This owner already has a cell with that key.".into());
                }
                // Commit first. Environment writes need the live, registered token.
                eval(scene, owner, &source)?;
                let record = bridge
                    .snapshot_interiors()
                    .1
                    .into_iter()
                    .find(|r| r.owner.mod_id.as_ref() == owner.as_str() && r.spec.cell_key == key)
                    .ok_or("Cell was not registered")?;
                if self.outside {
                    bridge.set_cell_environment(
                        &record.owner,
                        record.token,
                        EnvironmentSpec {
                            kind: EnvironmentKind::Exterior,
                            climate: None,
                        },
                    )?;
                }
                self.made = Some(super::project::Room {
                    owner: owner.clone(),
                    key: key.to_string(),
                    name: name.to_string(),
                    width: self.size,
                    shell: self.shell.clone(),
                    outside: self.outside,
                });
                let mut export = format!("local cell = {source}");
                if self.outside {
                    export.push_str("\n-- Run after the definition commits, e.g. from the next frame:\n-- assert(world_builder.set_cell_environment(cell, {kind=\"exterior\"}))");
                }
                export.push_str(&format!(
                    "\n-- Enter from this mod:\n-- assert(world_builder.teleport_to_interior({}))",
                    literal(key)
                ));
                self.sources.insert(record.token, export);
                format!("Created {key}. Choose Enter to travel.")
            }
            Action::Enter(key) => {
                eval(
                    scene,
                    owner,
                    &format!(
                        "assert(world_builder.teleport_to_interior({}))",
                        literal(&key)
                    ),
                )?;
                "Travel requested. Reopen the editor if loading closes it.".into()
            }
            Action::Exit => {
                let (owner, _) = self.current.as_ref().ok_or("No runtime cell selected")?;
                eval(scene, owner, "assert(world_builder.exit_interior())")?;
                "Return requested.".into()
            }
            Action::Model(_) => unreachable!(),
        };
        self.sync(scene);
        Ok(Some(msg))
    }
    fn sync(&mut self, scene: &Scene) {
        let Some(bridge) = scene.builder.as_deref() else {
            return;
        };
        let here = scene.location.as_deref().and_then(|l| l.interior);
        let generation = (bridge.editor_generation(), here);
        if self.generation == Some(generation) {
            return;
        }
        self.generation = Some(generation);
        self.current = None;
        let cells = bridge.snapshot_interiors().1;
        self.sources
            .retain(|token, _| cells.iter().any(|r| r.token == *token));
        self.cells = cells
            .into_iter()
            .map(|r| {
                let s = r.spec;
                let owner = r.owner.mod_id.to_string();
                if here == Some(r.form_id) {
                    self.current = Some((owner.clone(), s.cell_key.clone()));
                }
                let source = self.sources.get(&r.token).cloned().unwrap_or_default();
                Cell {
                    owner,
                    key: s.cell_key,
                    name: s.name,
                    kind: r.env.kind,
                    source,
                }
            })
            .collect();
    }
}

pub(super) fn eval(scene: &mut Scene, owner: &str, source: &str) -> Result<String, String> {
    let script = scene
        .script
        .as_deref_mut()
        .ok_or("Script runtime unavailable")?;
    let sim = scene.sim.as_deref_mut().ok_or("World unavailable")?;
    let result = nvf_codemods::codemods::eval_layout(script, sim, owner, source)?;
    if result.ok {
        Ok(result.output)
    } else {
        Err(result.output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_codemods::codemod_p2a::fnv_codemod::{Host, Package};
    use std::{sync::Arc, time::Duration};

    #[test]
    fn cell_input_is_bounded_and_luau_strings_preserve_data() {
        assert!(define("", "Room", 512., None).is_err());
        assert!(define("two words", "Room", 512., None).is_err());
        assert!(define("room", " ", 512., None).is_err());
        for width in [0., f32::NAN, 8193.] {
            assert!(define("room", "Room", width, None).is_err());
        }
        assert_eq!(literal("a\"b\\c\n2"), r#""a\"b\\c\0102""#);
    }

    #[test]
    fn starter_executes_cell_travel_and_unregistered_model_commands() {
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
        let content = Phase2cBridge::default();
        host.set_dev_mode(true);
        host.set_phase3b_host(Arc::new(builder.clone())).unwrap();
        host.set_phase2c_host(Arc::new(content.clone())).unwrap();
        host.load_package_in_game(&package, dir.path(), None, game)
            .unwrap();
        host.set_dev_mode(false);
        assert!(host.eval_layout("live-layout", "1 + 1", game).is_err());
        host.set_dev_mode(true);
        let mut run = |code: &str| {
            let result = host.eval_layout("live-layout", code, game).unwrap();
            assert!(result.ok, "{}: {}", code, result.output);
        };
        run(&define("studio", "Room \"A\"", 512., None).unwrap());
        let row = builder.snapshot_interiors().1.pop().unwrap();
        assert_eq!(row.spec.name, "Room \"A\"");
        assert_eq!(row.spec.bounds_min, [-512., -512., -128.]);
        builder
            .set_cell_environment(
                &row.owner,
                row.token,
                EnvironmentSpec {
                    kind: EnvironmentKind::Exterior,
                    climate: None,
                },
            )
            .unwrap();
        assert_eq!(
            builder.environment_of(row.form_id).kind,
            EnvironmentKind::Exterior
        );
        run("assert(world_builder.teleport_to_interior('studio'))");
        let travel = builder.drain_pending_travels().pop().unwrap();
        assert_eq!(travel.travel.interior, Some(row.form_id));
        let pose = Pose::at([12., -8., 4.]);
        for path in ["assets/set/chair.glb", "meshes/props/test.nif"] {
            run(&files::command(path, pose, Some(false)));
            run(&files::source(path, pose));
        }
        let entries = content.runtime_visuals_snapshot();
        assert_eq!(entries.len(), 4);
        assert!(entries.values().all(|v| v.position == pose.pos));
        assert_eq!(content.editor_forms().len(), 2);
        run(r#"
            local item = assert(content.define_misc({key="gear", name="Gears", model="assets/gear.glb"}))
            assert(content.spawn_world_ref({base=item.form_id, position={x=1,y=2,z=3}}))
        "#);
        assert!(content.runtime_visuals_snapshot().values().any(|v| {
            v.mod_id == "live-layout"
                && v.model_asset == "assets/gear.glb"
                && v.position == [1., 2., 3.]
        }));
        host.reload_in_game(&package, game).unwrap();
        assert!(content.editor_forms().is_empty());
        assert!(content.runtime_visuals_snapshot().is_empty());
        let replay = files::source("assets/set/chair.glb", pose);
        let result = host.eval_layout("live-layout", &replay, game).unwrap();
        assert!(result.ok, "{}", result.output);
        assert_eq!(content.editor_forms().len(), 1);
        assert!(content
            .runtime_visuals_snapshot()
            .values()
            .any(|v| v.model_asset == "assets/set/chair.glb"));
    }
}
