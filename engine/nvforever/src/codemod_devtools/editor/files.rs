//! [design] Index filenames on demand. Loads go through the normal package
//! reader or mounted game VFS, never through paths typed in the search box.
use super::{
    author::{eval, literal},
    *,
};
use fnv_vfs::anchored::AnchoredDir;
use nvf_codemods::codemod_p2a::fnv_codemod::phase2c::validate_optional_model_path;
use std::path::Path;

#[derive(Default)]
pub(super) struct Browser {
    game: bool,
    query: String,
    owner: Option<String>,
    paths: Vec<String>,
    filter: Option<String>,
    hits: Vec<usize>,
    warning: String,
}
pub(super) fn package_model(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    path.starts_with("assets/")
        && [".glb", ".gltf", ".nif"]
            .iter()
            .any(|ext| lower.ends_with(ext))
        && validate_optional_model_path(Some(path)).is_ok()
}

pub(super) fn game_model(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    (lower.starts_with("meshes/") || lower.starts_with("meshes\\"))
        && lower.ends_with(".nif")
        && validate_optional_model_path(Some(path)).is_ok()
}

fn scan(root: &Path) -> Result<(Vec<String>, bool), String> {
    let anchor = AnchoredDir::open(root).map_err(|e| e.to_string())?;
    let mut pending = vec!["assets".to_string()];
    let mut paths = Vec::new();
    let mut budget = 32768usize;
    let mut partial = false;
    while let Some(prefix) = pending.pop() {
        let parts: Vec<_> = prefix.split('/').map(std::ffi::OsStr::new).collect();
        let dir = match anchor.walk(&parts, false) {
            Ok(d) => d,
            Err(e) if prefix == "assets" && e.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => {
                partial = true;
                continue;
            }
        };
        let result = dir.visit_entries(|name, is_dir| {
            if budget == 0 {
                return Err(std::io::Error::other("index limit"));
            }
            budget -= 1;
            let Some(name) = name.to_str() else {
                return Ok(());
            };
            if name.starts_with('.') || name.contains(['/', '\\']) {
                return Ok(());
            }
            let path = format!("{prefix}/{name}");
            if is_dir {
                if parts.len() < 12 {
                    pending.push(path);
                } else {
                    partial = true;
                }
            } else if package_model(&path) && anchor.open_relative_file(Path::new(&path)).is_ok() {
                paths.push(path);
            }
            Ok(())
        });
        if result.is_err() {
            partial = true;
        }
        if budget == 0 {
            break;
        }
    }
    paths.sort();
    Ok((paths, partial))
}

pub(super) fn key(path: &str) -> String {
    let id = path.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    format!("layout.mesh.{id:016x}")
}
pub(super) fn source(path: &str, p: Pose) -> String {
    command(path, p, None)
}

// Copying a layout should not return early from a mod callback. The editor
// requests the actual bridge ID so it can select exactly the new instance.
pub(super) fn command(path: &str, p: Pose, live: Option<bool>) -> String {
    let k = literal(&key(path));
    let model = literal(path);
    let vec = |[x, y, z]: [f32; 3]| format!("{{x={x},y={y},z={z}}}");
    // Durable bindings can outlive the definition after a save load or
    // reload. Only reuse handles recorded by this generation of the Lua VM.
    let lookup = match live {
        Some(false) => "nil".into(),
        Some(true) => format!("content.resolve_runtime_form({k})"),
        None => format!("_nvf_layout_forms[{k}]"),
    };
    let mut code = format!(
        "do\n  _nvf_layout_forms = _nvf_layout_forms or {{}}\n  local base = {lookup}\n  if not base then\n    base = assert(content.define_world_object({{key={k},name=\"Layout model\",kind=\"static\",model={model}}})).form_id\n  end\n"
    );
    let spawn = format!(
        "assert(content.spawn_world_ref({{base=base,position={},rotation={},scale={}}}))",
        vec(p.pos),
        vec(p.rot),
        p.scale
    );
    if live.is_some() {
        code.push_str(&format!(
            "  local placed = {spawn}\n  _nvf_layout_forms[{k}] = base\n  return placed.ref_id"
        ));
    } else {
        code.push_str(&format!("  {spawn}\n  _nvf_layout_forms[{k}] = base"));
    }
    code.push_str("\nend");
    code
}

impl Browser {
    pub(super) fn refresh(&mut self, scene: &Scene, owner: &str) {
        if self.owner.as_deref() == Some(owner) {
            return;
        }
        self.owner = Some(owner.to_owned());
        self.paths.clear();
        self.warning.clear();
        self.filter = None;
        if self.game {
            if let Some(data) = scene.data.as_deref() {
                self.paths = data.vfs.paths(game_model);
            } else {
                self.warning = "Game data is unavailable".into();
            }
        } else if let Some((_, root)) = scene
            .script
            .as_deref()
            .map(nvf_codemods::codemods::watched_mod_dirs)
            .unwrap_or_default()
            .into_iter()
            .find(|(id, _)| id == owner)
        {
            match scan(&root) {
                Ok((paths, partial)) => {
                    self.paths = paths;
                    if partial {
                        self.warning =
                            "Some entries were inaccessible or outside scan limits.".into();
                    }
                }
                Err(e) => self.warning = e,
            }
        }
    }
    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        owner: &str,
        preview: &mut preview::Browser,
    ) -> Option<(String, bool)> {
        ui.horizontal_wrapped(|ui| {
            let before = self.game;
            ui.selectable_value(&mut self.game, false, "Package assets");
            ui.selectable_value(&mut self.game, true, "Game meshes");
            if ui.button("Rescan").clicked() || before != self.game {
                self.owner = None;
            }
            ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Search file or folder"));
        });
        if self.owner.as_deref() != Some(owner) {
            ui.label("Indexing models…");
            return None;
        }
        if !self.warning.is_empty() {
            ui.label(&self.warning);
        }
        if preview.filters(ui) {
            self.filter = None;
        }
        let needle = self.query.trim().to_lowercase();
        if self.filter.as_ref() != Some(&needle) {
            self.hits = self
                .paths
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    (p.to_lowercase().contains(&needle)
                        && preview.accepts_asset(&Asset::File(0, owner.to_string(), p.clone())))
                    .then_some(i)
                })
                .collect();
            self.filter = Some(needle);
        }
        ui.weak(format!(
            "{} files · Place a visual, or use a glTF model as a room shell",
            self.hits.len()
        ));
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt(("raw_files", self.game))
            .max_height(210.)
            .show_rows(
                ui,
                ui.spacing().interact_size.y.max(34.),
                self.hits.len(),
                |ui, range| {
                    for &i in &self.hits[range] {
                        let path = &self.paths[i];
                        ui.horizontal(|ui| {
                            preview.row(ui, &Asset::File(0, owner.to_string(), path.clone()));
                            if ui
                                .add_enabled(!owner.is_empty(), egui::Button::new("Place"))
                                .clicked()
                            {
                                chosen = Some((path.clone(), false));
                            }
                            if !self.game
                                && !path.to_ascii_lowercase().ends_with(".nif")
                                && ui.button("Shell").clicked()
                            {
                                chosen = Some((path.clone(), true));
                            }
                            ui.add(egui::Label::new(path.as_str()).truncate())
                                .on_hover_text(path);
                        });
                    }
                },
            );
        chosen
    }
    pub(super) fn place(
        &self,
        scene: &mut Scene,
        owner: &str,
        path: String,
        at: Pose,
    ) -> Result<u32, String> {
        if !at.valid()
            || self.owner.as_deref() != Some(owner)
            || self.paths.binary_search(&path).is_err()
        {
            return Err("Refresh files before placing.".into());
        }
        Self::replay(scene, owner, &path, at)
    }

    pub(super) fn replay(
        scene: &mut Scene,
        owner: &str,
        path: &str,
        at: Pose,
    ) -> Result<u32, String> {
        if !at.valid() {
            return Err("Invalid placement".into());
        }
        if game_model(path) {
            if !scene.data.as_deref().is_some_and(|d| d.vfs.exists(path)) {
                return Err("Model is no longer mounted.".into());
            }
        } else {
            if !package_model(path) {
                return Err("Invalid package path".into());
            }
            let root =
                nvf_codemods::codemods::watched_mod_dirs(scene.script.as_deref().ok_or("No package")?)
                    .into_iter()
                    .find(|(id, _)| id == owner)
                    .ok_or("Package unloaded")?
                    .1;
            AnchoredDir::open(&root)
                .and_then(|dir| dir.open_relative_file(Path::new(path)))
                .map_err(|_| "Model unavailable. Rescan files.")?;
        }
        let bridge = scene
            .content
            .as_deref()
            .ok_or("Content bridge unavailable")?;
        let target = key(path);
        let active = bridge
            .editor_forms()
            .into_iter()
            .find(|(_, id, k, _)| id == owner && k == &target);
        if let Some((base, ..)) = &active {
            if bridge.editor_model(*base).as_deref() != Some(path) {
                return Err("The model key is already in use.".into());
            }
        }
        let code = command(path, at, Some(active.is_some()));
        eval(scene, owner, &code)?
            .parse()
            .map_err(|_| "No placement ID was returned.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scans_nested_assets_only_and_keeps_their_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("assets/room")).unwrap();
        for name in [
            "outside.glb",
            "assets/sound.wav",
            "assets/room/table.glb",
            "assets/chair.gltf",
            "assets/desk.nif",
        ] {
            std::fs::write(dir.path().join(name), b"test").unwrap();
        }
        let (files, partial) = scan(dir.path()).unwrap();
        assert!(!partial);
        assert_eq!(
            files,
            [
                "assets/chair.gltf",
                "assets/desk.nif",
                "assets/room/table.glb"
            ]
        );
        assert!(!package_model("assets/../outside.glb"));
        assert!(!game_model("textures/no.nif"));
        assert!(game_model(r"meshes\room\door.nif"));
        assert_ne!(key("assets/a.glb"), key("assets/b.glb"));
    }
}
