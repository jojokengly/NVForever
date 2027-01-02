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
#[serde(default)]
pub(super) struct Project {
    pub rooms: BTreeMap<String, Room>,
    pub areas: BTreeMap<String, Area>,
    pub prefabs: BTreeMap<String, Vec<Object>>,
    pub properties: properties::Tool,
    pub construction: construction::Tool,
    pub environment: environment::Tool,
    #[serde(default)]
    pub sockets: Vec<super::super::model_inspector::SocketDefinition>,
    pub next: u64,
}
impl Project {
    pub fn upsert_socket(
        &mut self,
        socket: super::super::model_inspector::SocketDefinition,
    ) -> Result<bool, String> {
        let key = socket.normalized_key()?;
        socket.to_attachment()?;
        if let Some(existing) = self
            .sockets
            .iter_mut()
            .find(|s| s.normalized_key().ok().as_ref() == Some(&key))
        {
            *existing = socket;
            return Ok(true);
        }
        if self.sockets.len() >= 256 {
            return Err("Socket definition limit (256) reached.".into());
        }
        self.sockets.push(socket);
        Ok(false)
    }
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
pub(super) fn exists_in(dir: &Path, name: &str) -> Result<bool, String> {
    Ok(project_path(dir, name, false)?.exists() || project_path(dir, name, true)?.exists())
}
pub(super) fn exists(name: &str) -> Result<bool, String> {
    exists_in(&folder()?, name)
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
        self.properties.validate()?;
        self.environment.validate()?;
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
        self.construction.rooms("")?;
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
        if self.sockets.len() > 256 {
            return Err("Too many model socket definitions".into());
        }
        let mut socket_keys = std::collections::BTreeSet::new();
        for socket in &self.sockets {
            let key = socket.normalized_key()?;
            socket.to_attachment()?;
            if !socket_keys.insert(key) {
                return Err("Duplicate model socket definition".into());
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
    pub(super) fn write(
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
    #[cfg(test)]
    pub fn source(&self, owner: &str) -> Result<(String, Vec<String>), String> {
        self.export(owner, |_, _| None)
    }
    pub fn export(
        &self,
        owner: &str,
        resolve: impl Fn(u32, [f32; 3]) -> Option<u32>,
    ) -> Result<(String, Vec<String>), String> {
        self.validate()?;
        if owner.is_empty() {
            return Err("Choose a Luau owner".into());
        }
        let mut assets = Vec::new();
        let mut jobs = Vec::new();
        let mut init = String::new();
        for room in self.rooms.values() {
            if room.owner != owner {
                return Err(format!("Room {} belongs to {}", room.key, room.owner));
            }
            let k = author::literal(&room.key);
            if let Some(path) = &room.shell {
                assets.push(path.clone())
            }
            init += &format!("  rooms[{k}] = {}\n", room.code()?);
            if room.outside {
                jobs.push(format!(
                    "assert(world_builder.set_cell_environment(rooms[{k}], {{kind=\"exterior\"}}))"
                ))
            }
        }
        let mut copied = BTreeMap::new();
        for super::construction::Definition {
            key,
            code: cmd,
            shell,
            outside,
        } in self.construction.rooms(owner)?
        {
            if let Some(path) = shell {
                assets.push(path);
            }
            let id = format!("room/{owner}/{key}");
            if self.rooms.contains_key(&id) {
                return Err("Duplicate room key".into());
            }
            init += &format!("  rooms[{}] = {cmd}\n", author::literal(&key));
            if outside {
                jobs.push(format!(
                    "assert(world_builder.set_cell_environment(rooms[{}], {{kind=\"exterior\"}}))",
                    author::literal(&key)
                ));
            }
            copied.insert(id, key);
        }
        for (area, group) in &self.areas {
            let world = area
                .strip_prefix("world/")
                .map(str::parse::<u32>)
                .transpose()
                .map_err(|_| "Invalid world ID")?;
            let cell = if let Some(key) = self
                .rooms
                .get(area)
                .map(|r| &r.key)
                .or_else(|| copied.get(area))
            {
                Some(format!(
                    "tonumber((assert(mod_interop.call_mod(\":live-layout\", \"cell\", {}))))",
                    author::literal(key)
                ))
            } else if let Some(num) = area.strip_prefix("interior/") {
                Some(num.parse::<u32>().map_err(|_| "Invalid cell")?.to_string())
            } else if area.starts_with("room/") && !group.objects.is_empty() {
                return Err("The room definition is missing".into());
            } else {
                None
            };
            for obj in group.objects.values() {
                match &obj.asset {
                    Asset::Vehicle(o, _) | Asset::File(_, o, _) | Asset::Mod(_, o, _)
                        if o != owner =>
                    {
                        return Err(format!("{} needs its own package", o));
                    }
                    Asset::File(_, _, path) => assets.push(path.clone()),
                    _ => {}
                }
                if let Some(world) = world {
                    if matches!(obj.asset, Asset::Vehicle(..)) {
                        jobs.push(format!("local current, err = mod_interop.call_mod(\":live-layout\", \"world\", \"\")\nif not current then\n  local message = type(err) == \"table\" and err.message or tostring(err)\n  if not string.find(message, \"rate limit\", 1, true) then error(message) end\nend\nif tonumber(current) ~= {world} then return false end\n{}",obj.line(None)?));
                    } else if obj.reference.is_none() {
                        let target = resolve(world, obj.pose.pos)
                            .ok_or("No exterior cell at this position")?;
                        jobs.push(obj.line(Some(&target.to_string()))?);
                    } else {
                        jobs.push(obj.line(None)?);
                    }
                } else if cell.is_some() {
                    jobs.push(obj.line(cell.as_deref())?);
                } else {
                    return Err("Unrecognized project area".into());
                }
            }
        }
        jobs.extend(self.construction.jobs(owner)?);
        for code in [
            self.environment.source(owner)?,
            self.properties.source(owner)?,
        ] {
            if !code.trim().is_empty() {
                jobs.push(code)
            }
        }
        for socket in &self.sockets {
            socket.to_attachment()?;
            jobs.push(socket.to_luau_statement());
        }
        if jobs.len() > 256 {
            return Err("Split the project to fit the mod's 256-reference quota".into());
        }
        let mut code = String::from(
            "-- Generated by the live world editor\nlocal previous_init, previous_event = on_init, on_event\nlocal rooms, deferred, cooldown = {}, {}, 0\nlocal jobs = {\n",
        );
        for job in jobs {
            code += &format!("  function()\n{job}\n  end,\n")
        }
        code += "}\nfunction on_init()\n  if previous_init then previous_init() end\n";
        code += &init;
        code += "  events.subscribe(\"tick\")\nend\nfunction on_event(kind, data)\n  if previous_event then previous_event(kind, data) end\n  if kind ~= \"tick\" then return end\n  local job\n  if #jobs > 0 then job = table.remove(jobs, 1)\n  elseif #deferred > 0 then\n    if cooldown > 0 then cooldown -= 1 return end\n    job = table.remove(deferred, 1)\n    cooldown = 30\n  end\n  if job then\n    local ok, result = pcall(job)\n    if not ok then log.warn(tostring(result))\n    elseif result == false then table.insert(deferred, job) end\n  end\nend\n";
        assets.sort();
        assets.dedup();
        Ok((code, assets))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read_v1(project: serde_json::Value) -> Result<Project, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = project_path(dir.path(), "legacy", false).unwrap();
        let save = serde_json::json!({
            "version": 1,
            "project": project,
            "preview": preview::Browser::default()
        });
        std::fs::write(path, serde_json::to_vec(&save).unwrap()).unwrap();
        Project::read(dir.path(), "legacy", false).map(|(project, _)| project)
    }

    #[test]
    fn v1_without_environment_opens_with_existing_inspector_edits() {
        let mut project = serde_json::to_value(Project::default()).unwrap();
        project.as_object_mut().unwrap().remove("environment").unwrap();
        project["properties"]["edits"] = serde_json::json!([["demo", 42, {"Aggression": 2}]]);
        let loaded = read_v1(project).unwrap();
        assert!(loaded.environment.source("demo").unwrap().is_empty());
        assert!(loaded.properties.source("demo").unwrap().contains("Aggression"));
    }

    #[test]
    fn load_validates_weather_for_every_owner() {
        let mut project = serde_json::to_value(Project::default()).unwrap();
        project["environment"]["owners"] = serde_json::json!({
            "demo": {"zones": {}, "sky": null, "speed": 1.0},
            "other": {"zones": {}, "sky": null, "speed": 4.0}
        });
        assert!(read_v1(project.clone()).is_ok());
        project["environment"]["owners"]["other"]["speed"] = serde_json::json!(4.1);
        assert!(read_v1(project).is_err());
    }

    #[test]
    fn v1_without_properties_opens_with_empty_edits() {
        let project = read_v1(serde_json::json!({
            "rooms": {}, "areas": {}, "prefabs": {}, "next": 7
        })).unwrap();
        assert_eq!(project.next, 7);
        assert!(project.properties.source("demo").unwrap().is_empty());
    }

    #[test]
    fn v1_without_construction_preserves_inspector_edits() {
        let project = read_v1(serde_json::json!({
            "rooms": {}, "areas": {}, "prefabs": {}, "next": 8,
            "properties": {"edits": [["demo", 42, {"Aggression": 2}]]}
        })).unwrap();
        assert!(project.construction.rooms("demo").unwrap().is_empty());
        assert!(project.construction.jobs("demo").unwrap().is_empty());
        assert!(project.properties.source("demo").unwrap().contains("Aggression"));
    }

    #[test]
    fn load_checks_each_property_and_the_replay_limit() {
        let load = |edits: Vec<serde_json::Value>| {
            let mut project = serde_json::to_value(Project::default()).unwrap();
            project["properties"]["edits"] = edits.into();
            read_v1(project)
        };
        let valid = serde_json::json!(["demo", 42, {"Aggression": 2}]);
        let invalid = serde_json::json!(["other", 43, {"Aggression": 4}]);
        assert!(load(vec![valid.clone(); 256]).is_ok());
        assert!(load(vec![valid.clone(); 257]).is_err());
        assert!(load(vec![valid, invalid]).is_err());
    }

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
        let code = saved.source("owner").unwrap().0;
        assert!(code.contains(":live-layout") && !code.contains("spawn_world_ref"));
        assert_eq!(Project::read(root, "bar", true).unwrap().0.place_count(), 0);
        assert!(p.write(root, &b, "../x", false).is_err());
    }
    #[test]
    fn exterior_export_binds_each_reference_to_its_authored_cell() {
        let mut p = Project {
            next: 2,
            ..Default::default()
        };
        let a = p.areas.entry("world/12".into()).or_default();
        a.objects.insert(
            1,
            Object {
                asset: Asset::Game(99),
                pose: Pose::at([30., 12., 7.]),
                reference: None,
            },
        );
        a.objects.insert(
            2,
            Object {
                asset: Asset::Vehicle("example".into(), "truck".into()),
                pose: Pose::at([0.; 3]),
                reference: None,
            },
        );
        assert!(p.source("example").is_err());
        let src = p
            .export("example", |world, pos| {
                assert_eq!(world, 12);
                assert_eq!(pos, [30., 12., 7.]);
                Some(245)
            })
            .unwrap()
            .0;
        assert!(src.contains("cell=245,base="));
        assert!(src.contains("~= 12 then return false"));
    }
    #[test]
    fn room_placement_keeps_owner_and_key() {
        let room = Room {
            owner: "example".into(),
            key: "depot".into(),
            name: "Depot".into(),
            width: 512.,
            shell: None,
            outside: true,
        };
        let mut p = Project::default();
        let key = room.id();
        p.rooms.insert(key.clone(), room);
        p.next = 1;
        p.areas.entry(key).or_default().objects.insert(
            1,
            Object {
                asset: Asset::Mod(55, "example".into(), "chair".into()),
                pose: Pose::at([0.; 3]),
                reference: None,
            },
        );
        let (code, _) = p.source("example").unwrap();
        assert!(
            code.contains("set_cell_environment")
                && code.contains("resolve_runtime_form")
                && code.contains("cell=tonumber")
        );
        assert!(p.source("wrong").is_err());
    }
    #[test]
    fn sockets_roundtrip_and_export_scene_define_statements() {
        use super::super::super::model_inspector::{SocketDefinition, Vec3Data};
        let mut p = Project::default();
        let sock = SocketDefinition {
            asset: "weapons/rifle.nif".into(),
            name: "optic".into(),
            pos: Vec3Data {
                x: 0.0,
                y: 8.5,
                z: 2.25,
            },
            forward: Vec3Data {
                x: 0.0,
                y: 1.0,
                z: 0.0,
            },
            up: Vec3Data {
                x: 0.0,
                y: 0.0,
                z: 1.0,
            },
            radius: 1.0,
        };
        assert!(!p.upsert_socket(sock.clone()).unwrap());
        assert!(p.upsert_socket(sock).unwrap());
        assert_eq!(p.sockets.len(), 1);
        let (code, _) = p.source("forge-studio").unwrap();
        assert!(code.contains(r#"assert(scene.define("weapons/rifle.nif""#));
    }
}
