//! [design] The project stores data, never executable user-supplied snippets.
//! Engine entity IDs and handles only live in the per-session binding map.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Room {
    pub owner: String,
    pub key: String,
    pub name: String,
    pub width: f32,
    pub shell: Option<String>,
    pub outside: bool,
}
impl Room {
    pub(super) fn code(&self) -> Result<String, String> {
        if let Some(s) = &self.shell {
            if !files::package_model(s) || s.to_ascii_lowercase().ends_with(".nif") {
                return Err("Invalid room shell".into());
            }
        }
        author::define(
            &self.key,
            &self.name,
            self.width / 2.,
            self.shell.as_deref(),
        )
    }
    pub(super) fn id(&self) -> String {
        format!("room/{}/{}", self.owner, self.key)
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Object {
    pub asset: Asset,
    pub pose: Pose,
    pub reference: Option<u32>,
}
impl Object {
    pub fn line(&self, cell: Option<&str>) -> Result<String, String> {
        if !self.pose.valid() {
            return Err("Invalid object pose".into());
        }
        let p = self.pose;
        if let Some(id) = self.reference {
            let Asset::Game(base) = self.asset else {
                return Err("Only authored game references can be overridden".into());
            };
            if id == 0 || id == FormId::PLAYER_REF.0 || FormId(id).is_dynamic() {
                return Err("Invalid reference override".into());
            }
            let data = serde_json::to_string(&(id, base, p.pos, p.rot, p.scale))
                .map_err(|e| e.to_string())?;
            return Ok(format!(
                "-- Move 0x{id:08X} · base=0x{base:08X} · x={} y={} z={}\nassert(mod_interop.call_mod(\":live-layout\", \"pose\", {}))",
                p.pos[0],p.pos[1],p.pos[2],author::literal(&data)
            ));
        }
        let mut line = match &self.asset {
            Asset::Mod(_, _, key) => {
                let base = format!(
                    "assert(content.resolve_runtime_form({}))",
                    author::literal(key)
                );
                let [x, y, z] = p.pos;
                let [u, v, w] = p.rot;
                format!(
                    "assert(content.spawn_world_ref({{base={base},position={{x={x},y={y},z={z}}},rotation={{x={u},y={v},z={w}}},scale={}}}))",
                    p.scale
                )
            }
            Asset::File(_, _, path) => {
                if !files::package_model(path) && !files::game_model(path) {
                    return Err("Unsupported mesh path".into());
                }
                files::source(path, p)
            }
            Asset::Vehicle(_, key) => {
                if !vehicle_key(key) {
                    return Err("Unsupported vehicle key".into());
                }
                if cell.is_some() {
                    return Err("Vehicles require an exterior scene".into());
                }
                format!("assert({})", self.asset.source(p))
            }
            Asset::Game(id) => {
                if *id == 0 || FormId(*id).is_dynamic() || *id == FormId::PLAYER_BASE.0 {
                    return Err("Invalid base form".into());
                }
                format!("assert({})", self.asset.source(p))
            }
        };
        if let Some(c) = cell {
            line = line.replacen(
                "content.spawn_world_ref({base=",
                &format!("content.spawn_world_ref({{cell={c},base="),
                1,
            );
        }
        Ok(line)
    }
}
pub(super) fn vehicle_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" _-./:".contains(&b))
}
#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Area {
    pub objects: BTreeMap<u64, Object>,
    pub groups: Vec<Vec<u64>>,
}
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Project {
    pub rooms: BTreeMap<String, Room>,
    pub areas: BTreeMap<String, Area>,
    pub prefabs: BTreeMap<String, Vec<Object>>,
    pub next: u64,
}
pub(super) fn area(scene: &Scene) -> String {
    let Some(loc) = scene.location.as_deref() else {
        return String::new();
    };
    if let Some(id) = loc.interior {
        if let Some(room) = scene
            .builder
            .as_deref()
            .and_then(|b| b.interior_cell_by_form(id))
        {
            return format!("room/{}/{}", room.owner.mod_id, room.spec.cell_key);
        }
        format!("interior/{id}")
    } else {
        format!("world/{}", loc.world)
    }
}
const LIMIT: u64 = 8 * 1024 * 1024;
pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub(super) fn exists(name: &str) -> Result<bool, String> {
    let dir = folder()?;
    Ok(project_path(&dir, name, false)?.exists() || project_path(&dir, name, true)?.exists())
}
fn folder() -> Result<PathBuf, String> {
    Ok(fnv_install::EngineHome::default_root()
        .ok_or("Engine home unavailable")?
        .join("Forge")
        .join("Projects"))
}
fn project_path(root: &Path, name: &str, auto: bool) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err("Use 1–48 letters, digits, - or _ for the project name".into());
    }
    Ok(root.join(format!(
        "layout-{name}{}.json",
        if auto { ".auto" } else { "" }
    )))
}
#[derive(Deserialize)]
struct Saved {
    version: u32,
    project: Project,
    preview: preview::Browser,
}
impl Project {
    pub fn place_count(&self) -> usize {
        self.areas.values().map(|a| a.objects.len()).sum()
    }
    fn validate(&self) -> Result<(), String> {
        if self.place_count() > 4096
            || self.rooms.len() > 128
            || self.prefabs.len() > 128
            || self.next > 1_000_000_000
        {
            return Err("Project exceeds editing limits".into());
        }
        for (id, room) in &self.rooms {
            if id != &room.id() {
                return Err("Room key mismatch".into());
            }
            room.code()?;
        }
        let mut unique = std::collections::BTreeSet::new();
        for a in self.areas.values() {
            if a.objects.keys().any(|id| *id == 0 || !unique.insert(*id)) {
                return Err("Invalid project object ID".into());
            }
            if a.groups
                .iter()
                .any(|g| g.len() > 256 || g.iter().any(|id| *id == 0 || *id > self.next))
            {
                return Err("Invalid project group".into());
            }
            if a.objects.len() > 1024
                || a.objects.keys().any(|k| *k > self.next)
                || a.groups.len() > 1024
            {
                return Err("Invalid area layout".into());
            }
            for obj in a.objects.values() {
                obj.line(None)?;
            }
        }
        for prefab in self.prefabs.values() {
            if prefab.len() > 256 {
                return Err("Prefab too large".into());
            }
            for obj in prefab {
                obj.line(None)?;
            }
        }
        Ok(())
    }
    pub fn save(
        &self,
        preview: &preview::Browser,
        name: &str,
        auto: bool,
    ) -> Result<String, String> {
        let home = fnv_install::EngineHome::default_root().ok_or("Engine home unavailable")?;
        let root = folder()?;
        fnv_install::guard_write(&root, None).map_err(|e| e.to_string())?;
        fnv_vfs::anchored::AnchoredDir::open(&home)
            .and_then(|dir| {
                dir.walk(
                    &[
                        std::ffi::OsStr::new("Forge"),
                        std::ffi::OsStr::new("Projects"),
                    ],
                    true,
                )
            })
            .map_err(|e| e.to_string())?;
        self.write(&root, preview, name, auto)
    }
    fn write(
        &self,
        root: &Path,
        preview: &preview::Browser,
        name: &str,
        auto: bool,
    ) -> Result<String, String> {
        self.validate()?;
        let path = project_path(root, name, auto)?;
        #[derive(Serialize)]
        struct Store<'a> {
            version: u32,
            project: &'a Project,
            preview: &'a preview::Browser,
        }
        let bytes = serde_json::to_vec_pretty(&Store {
            version: 1,
            project: self,
            preview,
        })
        .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > LIMIT {
            return Err("Project exceeds 8 MiB".into());
        }
        fs::create_dir_all(root).map_err(|e| e.to_string())?;
        fnv_vfs::anchored::AnchoredDir::open(root)
            .and_then(|dir| dir.publish(path.file_name().unwrap(), |f| f.write_all(&bytes)))
            .map_err(|e| e.to_string())?;
        Ok(format!("Saved {}", path.display()))
    }
    pub fn open(name: &str, auto: bool) -> Result<(Self, preview::Browser), String> {
        Self::read(&folder()?, name, auto)
    }
    fn read(root: &Path, name: &str, auto: bool) -> Result<(Self, preview::Browser), String> {
        let path = project_path(root, name, auto)?;
        let mut bytes = Vec::new();
        let (file, _) = fnv_vfs::anchored::AnchoredDir::open(root)
            .and_then(|dir| dir.open_relative_file(Path::new(path.file_name().unwrap())))
            .map_err(|e| e.to_string())?;
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > LIMIT {
            return Err("Project too large".into());
        }
        let save: Saved = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if save.version != 1 {
            return Err("Unsupported project version".into());
        }
        save.project.validate()?;
        Ok((save.project, save.preview))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_roundtrip_preserves_rooms_and_uses_separate_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut p = Project::default();
        let b = preview::Browser::default();
        p.next = 1;
        p.areas.entry("world/1".into()).or_default().objects.insert(
            1,
            Object {
                asset: Asset::Game(7),
                pose: Pose::at([1., 2., 3.]),
                reference: Some(8),
            },
        );
        p.write(root, &b, "bar", false).unwrap();
        p.areas.clear();
        p.write(root, &b, "bar", true).unwrap();
        let saved = Project::read(root, "bar", false).unwrap().0;
        assert_eq!(saved.place_count(), 1);
        assert_eq!(Project::read(root, "bar", true).unwrap().0.place_count(), 0);
        assert!(p.write(root, &b, "../x", false).is_err());
    }
}
