//! [design] A project is separate from live entity bindings. Re-opening a
//! project only loads data. Applying the current area is an explicit action.
use super::project::{Object, Project};
use super::*;
use std::collections::{BTreeSet, VecDeque};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Page {
    #[default]
    Library,
    Project,
    Properties,
    Build,
    Weather,
}
#[derive(Clone)]
enum Action {
    New,
    Save,
    Open(bool),
    Apply,
    Rooms,
    Undo,
    Redo,
    Delete,
    Copy,
    Duplicate,
    Paste,
    Group,
    Ungroup,
    Store,
    Load(String),
    Validate,
    Build,
    Select(u64),
    ImportSockets,
    ApplySocket(usize),
    RemoveSocket(usize),
}
#[derive(Clone)]
struct Delta {
    id: u64,
    untracked: bool,
    before: Option<Object>,
    after: Option<Object>,
}
struct Request {
    object: Object,
    id: Option<u64>,
}
struct Pending {
    alias: u32,
    remaining: u8,
    id: Option<u64>,
}
#[derive(Default)]
pub(super) struct Studio {
    pub data: Project,
    pub area: String,
    pub play: bool,
    pub testing: bool,
    issued: BTreeSet<u64>,
    pub dirty: bool,
    page: Page,
    name: String,
    prefab: String,
    action: Option<Action>,
    bindings: BTreeMap<u64, Target>,
    releases: BTreeMap<u64, String>,
    undo: Vec<Vec<Delta>>,
    redo: Vec<Vec<Delta>>,
    group: BTreeSet<Target>,
    clipboard: Vec<Object>,
    queue: VecDeque<Request>,
    pending: Option<Pending>,
    dragging: bool,
    last_save: Option<std::time::Instant>,
    last_error: String,
    build: Option<package::Build>,
    current_name: String,
    owned_name: Option<String>,
    socket_import: String,
}
pub(super) enum Placed {
    Live(Selection, Option<String>),
    Alias(u32),
}

impl Studio {
    fn room(&self) -> Option<&project::Area> {
        self.data.areas.get(&self.area)
    }
    fn objects(&mut self) -> &mut BTreeMap<u64, Object> {
        &mut self
            .data
            .areas
            .entry(self.area.clone())
            .or_default()
            .objects
    }
    fn id(&self, t: Target) -> Option<u64> {
        self.bindings
            .iter()
            .find_map(|(i, b)| (*b == t).then_some(*i))
    }
    fn alloc(&mut self, t: Target) -> u64 {
        if let Some(i) = self.id(t) {
            return i;
        }
        self.data.next += 1;
        self.bindings.insert(self.data.next, t);
        self.data.next
    }
    fn record(&mut self, deltas: Vec<Delta>, drag: bool) {
        if deltas.is_empty() {
            return;
        }
        let merge = self.dragging
            && drag
            && self
                .undo
                .last()
                .is_some_and(|old| old.iter().map(|d| d.id).eq(deltas.iter().map(|d| d.id)));
        if merge {
            for (prev, next) in self.undo.last_mut().unwrap().iter_mut().zip(deltas) {
                prev.after = next.after
            }
        } else {
            if self.undo.len() >= 128 {
                self.undo.remove(0);
            }
            self.undo.push(deltas)
        }
        self.redo.clear();
        self.dragging = drag;
        self.dirty = true
    }
    pub fn reset_area(&mut self, key: String) {
        self.area = key;
        self.undo.clear();
        self.redo.clear();
        self.group.clear();
        self.queue.clear();
        self.pending = None;
        self.dragging = false;
        self.action = None;
    }
    fn targets(&self, primary: &Selection) -> BTreeSet<Target> {
        let mut group = self.group.clone();
        group.insert(primary.target);
        if let Some(ids) = self.id(primary.target).and_then(|id| {
            self.room()
                .and_then(|r| r.groups.iter().find(|ids| ids.contains(&id)))
        }) {
            group.extend(ids.iter().filter_map(|i| self.bindings.get(i)).copied());
        }
        group
    }
    pub fn select(&mut self, old: Option<&Selection>, new: Option<&Selection>, extend: bool) {
        self.dragging = false;
        if !extend {
            self.group.clear()
        } else if let Some(next) = new {
            if let Some(s) = old {
                self.group.insert(s.target);
            }
            self.group.remove(&next.target);
        }
    }
    pub fn group_guides(&self, scene: &Scene, s: &Selection, g: &mut Gizmos) {
        for target in self.targets(s) {
            if let Some(other) = scene.read(target).filter(|_| target != s.target) {
                let at = to_bevy(other.pose.pos);
                g.line(to_bevy(s.pose.pos), at, Color::srgb(0.99, 0.7, 0.2));
                g.sphere(at, 6., Color::srgb(1., 0.8, 0.1));
            }
        }
    }
    fn object(s: &Selection) -> Object {
        Object {
            asset: s.asset.clone(),
            pose: s.pose,
            reference: match s.target {
                Target::Ref(id) if id != 0 && !FormId(id).is_dynamic() => Some(id),
                _ => None,
            },
        }
    }
    fn target_quat(target: Target, rot: [f32; 3]) -> Quat {
        let [x, y, z] = rot;
        match target {
            Target::Ref(_) => Quat::from_euler(EulerRot::XYZ, -x, -y, -z),
            Target::Vehicle(_) => Quat::from_euler(EulerRot::XYZ, x, y, z),
        }
    }
    fn target_rot(target: Target, q: Quat) -> [f32; 3] {
        let (x, y, z) = q.to_euler(EulerRot::XYZ);
        match target {
            Target::Ref(_) => [-x, -y, -z],
            Target::Vehicle(_) => [x, y, z],
        }
    }
    fn group_pose(
        primary_target: Target,
        primary: Pose,
        to: Pose,
        other_target: Target,
        other: Pose,
    ) -> Pose {
        let a = Self::target_quat(primary_target, primary.rot);
        let b = Self::target_quat(primary_target, to.rot);
        let q = b * a.inverse();
        let k = to.scale / primary.scale;
        let p = Vec3::from_array(to.pos)
            + q * (Vec3::from_array(other.pos) - Vec3::from_array(primary.pos)) * k;
        Pose {
            pos: p.to_array(),
            rot: Self::target_rot(other_target, q * Self::target_quat(other_target, other.rot)),
            scale: other.scale * k,
        }
    }
    pub fn transform(
        &mut self,
        scene: &mut Scene,
        primary: &Selection,
        p: Pose,
        drag: bool,
    ) -> Result<Vec<Selection>, String> {
        if p == primary.pose {
            return Ok(Vec::new());
        }
        let mut moves = Vec::new();
        for target in self.targets(primary) {
            let old = scene
                .read(target)
                .ok_or("Selection changed. Select the group again.")?;
            let mut next = old.clone();
            next.pose = if target == primary.target {
                p
            } else {
                Self::group_pose(primary.target, primary.pose, p, target, old.pose)
            };
            if !next.pose.valid() || matches!(target, Target::Vehicle(_)) && next.pose.scale != 1. {
                return Err("Group transform out of range".into());
            }
            Self::object(&next).line(None)?;
            moves.push((old, next));
        }
        for (i, (old, next)) in moves.iter().enumerate() {
            if let Err(err) = scene.apply(old, next.pose) {
                for (before, after) in moves[..i].iter().rev() {
                    let _ = scene.apply(after, before.pose);
                }
                return Err(err);
            }
        }
        let mut changes = Vec::new();
        for (old, next) in &moves {
            let id = self.alloc(old.target);
            let after = Self::object(next);
            let untracked = self.objects().insert(id, after.clone()).is_none();
            changes.push(Delta {
                id,
                untracked,
                before: Some(Self::object(old)),
                after: Some(after),
            });
        }
        self.record(changes, drag);
        Ok(moves.into_iter().map(|(_, n)| n).collect())
    }
    fn bind(&mut self, s: &Selection, id: Option<u64>, release: Option<String>) {
        let obj = Self::object(s);
        if obj.line(None).is_err() {
            return;
        }
        let key = if let Some(id) = id {
            self.bindings.insert(id, s.target);
            id
        } else {
            self.alloc(s.target)
        };
        self.issued.insert(key);
        if let Some(name) = release {
            self.releases.insert(key, name);
        }
        self.objects().insert(key, obj.clone());
        if id.is_none() {
            self.record(
                vec![Delta {
                    id: key,
                    untracked: false,
                    before: None,
                    after: Some(obj),
                }],
                false,
            );
        }
    }
    pub fn ui(&mut self, ui: &mut egui::Ui, selected: Option<&Selection>, owner: &str) -> bool {
        if self.name.is_empty() && !ui.ctx().egui_wants_keyboard_input() {
            self.name = "Workshop".into();
            if self.current_name.is_empty() {
                self.current_name = self.name.clone();
            }
        }
        ui.horizontal_wrapped(|ui| {
            for (name, page) in [
                ("Place", Page::Library),
                ("Project", Page::Project),
                ("Inspector", Page::Properties),
                ("Build", Page::Build),
                ("Weather", Page::Weather),
            ] {
                ui.selectable_value(&mut self.page, page, name);
            }
            if ui
                .button("Playtest")
                .on_hover_text("Return to the player. Reopen DevTools to continue editing.")
                .clicked()
            {
                self.play = true;
                self.testing = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.undo.is_empty(), egui::Button::new("Undo"))
                .clicked()
            {
                self.action = Some(Action::Undo)
            }
            if ui
                .add_enabled(!self.redo.is_empty(), egui::Button::new("Redo"))
                .clicked()
            {
                self.action = Some(Action::Redo)
            }
            ui.add_enabled_ui(selected.is_some(), |ui| {
                for (t, cmd) in [
                    ("Duplicate", Action::Duplicate),
                    ("Copy", Action::Copy),
                    ("Delete", Action::Delete),
                    ("Group", Action::Group),
                    ("Ungroup", Action::Ungroup),
                ] {
                    if ui.button(t).clicked() {
                        self.action = Some(cmd)
                    }
                }
            });
            if ui
                .add_enabled(!self.clipboard.is_empty(), egui::Button::new("Paste"))
                .clicked()
            {
                self.action = Some(Action::Paste)
            }
            ui.weak("Shift-click to add to selection");
        });
        if self.build.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Checking package…");
            });
        }
        if self.pending.is_some() || !self.queue.is_empty() {
            ui.label(format!(
                "Placing {} remaining",
                self.queue.len() + usize::from(self.pending.is_some())
            ));
        }
        match self.page {
            Page::Library => return false,
            Page::Build => self.data.construction.ui(ui, selected, owner),
            Page::Properties => self.data.properties.ui(ui, selected, owner),
            Page::Weather => self.data.environment.ui(ui, selected, owner),
            Page::Project => {
                ui.label(format!(
                    "{}  ·  {} objects across {} areas",
                    self.area,
                    self.data.place_count(),
                    self.data.areas.len()
                ));
                ui.horizontal_wrapped(|ui| {
                    ui.label("Project");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.name)
                            .char_limit(48)
                            .desired_width(145.),
                    );
                    for (label, a) in [
                        ("New", Action::New),
                        ("Save", Action::Save),
                        ("Open", Action::Open(false)),
                        ("Recover autosave", Action::Open(true)),
                    ] {
                        if ui.button(label).clicked() {
                            self.action = Some(a)
                        }
                    }
                });
                ui.weak("Open loads the project data. Restore rooms before applying a saved area in a fresh session. Existing world objects stay in place.");
                ui.horizontal_wrapped(|ui| {
                    for (label, a) in [
                        ("Restore rooms", Action::Rooms),
                        ("Apply current area", Action::Apply),
                        ("Validate", Action::Validate),
                        ("Build ZIP", Action::Build),
                    ] {
                        if ui.button(label).clicked() {
                            self.action = Some(a)
                        }
                    }
                });
                ui.weak("Creates a separate package copy. Include all required grants in the selected Luau owner.");
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.prefab)
                            .hint_text("Prefab name")
                            .char_limit(48)
                            .desired_width(140.),
                    );
                    if ui.button("Save selection").clicked() {
                        self.action = Some(Action::Store)
                    }
                    for name in self.data.prefabs.keys() {
                        if ui.button(format!("+ {name}")).clicked() {
                            self.action = Some(Action::Load(name.clone()))
                        }
                    }
                });
                ui.separator();
                ui.collapsing(
                    format!("Model Sockets (0.5) ({})", self.data.sockets.len()),
                    |ui| {
                        ui.weak("Import Luau scene.define(...) or JSON socket definitions for API 0.5 export.");
                        ui.add(
                            egui::TextEdit::multiline(&mut self.socket_import)
                                .desired_rows(2)
                                .desired_width(f32::INFINITY)
                                .hint_text(
                                    "Paste scene.define(\"relative/path.nif\",{name=\"optic\",...}) or JSON",
                                ),
                        );
                        if ui.button("Import Sockets").clicked() {
                            self.action = Some(Action::ImportSockets);
                        }
                        if !self.data.sockets.is_empty() {
                            ui.separator();
                            let sockets = self.data.sockets.clone();
                            for (idx, sock) in sockets.iter().enumerate() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.monospace(format!(
                                        "{} :: {} ({:.2}, {:.2}, {:.2}) r={:.2}",
                                        sock.asset,
                                        sock.name,
                                        sock.pos.x,
                                        sock.pos.y,
                                        sock.pos.z,
                                        sock.radius
                                    ));
                                    if ui.small_button("Apply").clicked() {
                                        self.action = Some(Action::ApplySocket(idx));
                                    }
                                    if ui.small_button("Copy Luau").clicked() {
                                        ui.ctx().copy_text(sock.to_luau());
                                    }
                                    if ui.small_button("Copy JSON").clicked() {
                                        if let Ok(json) = sock.to_json_pretty() {
                                            ui.ctx().copy_text(json);
                                        }
                                    }
                                    if ui.small_button("Remove").clicked() {
                                        self.action = Some(Action::RemoveSocket(idx));
                                    }
                                });
                            }
                        }
                    },
                );
                ui.separator();
                if let Some(a) = self.data.areas.get(&self.area) {
                    egui::ScrollArea::vertical()
                        .max_height(170.)
                        .id_salt("layout-list")
                        .show(ui, |ui| {
                            for (id, o) in &a.objects {
                                if ui
                                    .selectable_label(
                                        self.bindings.get(id).is_some_and(|t| {
                                            selected.is_some_and(|s| s.target == *t)
                                        }),
                                        format!("#{id}  {}", o.asset.label()),
                                    )
                                    .clicked()
                                {
                                    self.action = Some(Action::Select(*id))
                                }
                            }
                        });
                }
            }
        }
        true
    }
}

impl Studio {
    fn set_present(&mut self, scene: &mut Scene, id: u64, yes: bool) -> Result<(), String> {
        let target = *self.bindings.get(&id).ok_or("No live placement")?;
        match target {
            Target::Ref(r) => {
                let sim = scene.sim.as_deref_mut().ok_or("World unavailable")?;
                if !FormId(r).is_dynamic() {
                    return Err(
                        "Delete only removes created objects. Restore a game reference instead."
                            .into(),
                    );
                }
                let state = sim
                    .world
                    .peek(FormId(r))
                    .ok_or("Placement no longer exists")?;
                if state.deleted() || state.shot {
                    return Err("Placement no longer exists".into());
                }
                sim.world
                    .set_enabled(FormId(r), yes)
                    .map_err(|e| e.to_string())?;
                scene.visibility.write(nvf_play::RefChanged::new(r));
                if let (Some(phys), Some(play)) =
                    (scene.physics.as_deref_mut(), scene.play.as_deref())
                {
                    phys.sync_ref(
                        &nvf_play::phys::LoadCtx {
                            d: &play.0,
                            sim,
                            data: scene.data.as_deref(),
                        },
                        r,
                    );
                }
            }
            Target::Vehicle(_) => {
                let var = self
                    .releases
                    .get(&id)
                    .ok_or("Delete only removes vehicles created by this tool")?
                    .clone();
                let current = scene.read(target).ok_or("Vehicle unavailable")?;
                let Asset::Vehicle(owner, _) = &current.asset else {
                    return Err("Vehicle changed".into());
                };
                if yes {
                    return Err("Restore the vehicle with a new spawn".into());
                }
                scene.apply(&current, current.pose)?;
                author::eval(
                    scene,
                    owner,
                    &format!("assert(mod_scope.release_handle({var}))\n{var}=nil"),
                )?;
                self.bindings.remove(&id);
                self.releases.remove(&id);
            }
        }
        Ok(())
    }
    fn replay(
        &mut self,
        scene: &mut Scene,
        changes: &[Delta],
        forward: bool,
    ) -> Result<(), String> {
        let mut applied = Vec::new();
        for d in changes {
            let (from, to) = if forward {
                (&d.before, &d.after)
            } else {
                (&d.after, &d.before)
            };
            let result = (|| -> Result<(), String> {
                if let Some(obj) = to {
                    if from.is_none() && matches!(obj.asset, Asset::Vehicle(..)) {
                        let Placed::Live(s, release) = scene.place(obj.asset.clone(), obj.pose)?
                        else {
                            return Err("Vehicle was not created".into());
                        };
                        self.bind(&s, Some(d.id), release);
                    } else {
                        if from.is_none() {
                            self.set_present(scene, d.id, true)?;
                        }
                        let target = *self
                            .bindings
                            .get(&d.id)
                            .ok_or("Object no longer available")?;
                        let current = scene.read(target).ok_or("Placement no longer present")?;
                        scene.apply(&current, obj.pose)?;
                    }
                    if !forward && d.untracked {
                        self.objects().remove(&d.id);
                    } else {
                        self.objects().insert(d.id, obj.clone());
                    }
                } else {
                    self.set_present(scene, d.id, false)?;
                    self.objects().remove(&d.id);
                }
                Ok(())
            })();
            if let Err(msg) = result {
                for prior in applied.iter().rev() {
                    let _ = self.replay(scene, std::slice::from_ref(prior), !forward);
                }
                return Err(msg);
            }
            applied.push(d.clone());
        }
        self.dirty = true;
        Ok(())
    }
    fn capture(&mut self, scene: &Scene, primary: &Selection) -> Result<Vec<Object>, String> {
        let targets = self.targets(primary);
        if targets.len() > 256 {
            return Err("Select at most 256 objects".into());
        }
        let mut items = vec![];
        for t in targets {
            let s = scene.read(t).ok_or("Object no longer available")?;
            let mut item = Self::object(&s);
            item.reference = None;
            item.pose.pos =
                (Vec3::from_array(item.pose.pos) - Vec3::from_array(primary.pose.pos)).to_array();
            item.line(None)?;
            items.push(item)
        }
        Ok(items)
    }
    fn paste(&mut self, items: Vec<Object>, origin: [f32; 3]) {
        for mut object in items {
            object.reference = None;
            object.pose.pos =
                (Vec3::from_array(origin) + Vec3::from_array(object.pose.pos)).to_array();
            self.queue.push_back(Request { object, id: None });
        }
    }
    fn command(
        &mut self,
        action: Action,
        scene: &mut Scene,
        at: Pose,
        ed: &mut Editor,
    ) -> Result<String, String> {
        let primary = || {
            ed.selected
                .as_ref()
                .ok_or_else(|| "Select an object".to_string())
        };
        match action {
            Action::New => {
                if !project::valid_name(&self.name) {
                    return Err("Enter a project name".into());
                }
                if self.name == self.current_name {
                    return Err("Choose a different name before starting a new project".into());
                }
                if project::exists(&self.name)? {
                    return Err("Project exists. Open or recover it instead.".into());
                }
                self.autosave(&ed.preview, &mut ed.status, true);
                if self.dirty {
                    return Err("Save the current project before switching".into());
                }
                self.detach();
                self.reset_area(self.area.clone());
                self.current_name = self.name.clone();
                self.owned_name = Some(self.name.clone());
                self.data = Project::default();
                ed.selected = None;
                ed.layout.clear();
                ed.author.cancel();
                return Ok("New project. Earlier world edits remain in the game.".into());
            }
            Action::Save => {
                let name = self.name.clone();
                return self.save_with(&name, project::exists, |data, name| {
                    data.save(&ed.preview, name, false)
                });
            }
            Action::Open(auto) => {
                let (data, preview) = Project::open(&self.name, auto)?;
                self.open_loaded(
                    self.name.clone(),
                    auto,
                    data,
                    &mut ed.status,
                    |st, status| st.autosave(&ed.preview, status, true),
                )?;
                ed.author.cancel();
                ed.preview = preview;
                ed.selected = None;
                ed.layout.clear();
                ed.filter = None;
                ed.refresh = true;
                return Ok("Loaded project data. Apply the current area when ready.".into());
            }
            Action::Rooms => {
                let owner = &ed.author.owner;
                for construction::Definition {
                    key, code, outside, ..
                } in self.data.construction.rooms(owner)?
                {
                    let bridge = scene.builder.as_deref().ok_or("Room bridge unavailable")?;
                    if !bridge
                        .snapshot_interiors()
                        .1
                        .iter()
                        .any(|r| r.owner.mod_id.as_ref() == owner && r.spec.cell_key == key)
                    {
                        author::eval(scene, owner, &code)?;
                        if outside {
                            construction::open_air(scene, owner, &key)?;
                        }
                    }
                }
                for room in self.data.rooms.values() {
                    let bridge = scene.builder.as_deref().ok_or("No room bridge")?.clone();
                    if bridge.snapshot_interiors().1.iter().any(|r| {
                        r.owner.mod_id.as_ref() == room.owner && r.spec.cell_key == room.key
                    }) {
                        continue;
                    }
                    author::eval(scene, &room.owner, &room.code()?)?;
                    if room.outside {
                        construction::open_air(scene, &room.owner, &room.key)?;
                    }
                }
                return Ok("Room definitions restored".into());
            }
            Action::Apply => {
                if self.pending.is_some() || !self.queue.is_empty() {
                    return Err("Finish the current batch first".into());
                }
                let objs = self
                    .room()
                    .ok_or("No placements in this area")?
                    .objects
                    .clone();
                for (id, object) in objs {
                    self.queue.push_back(Request {
                        object,
                        id: Some(id),
                    })
                }
                return Ok(format!("Applying {} objects", self.queue.len()));
            }
            Action::Select(id) => {
                ed.selected = self.bindings.get(&id).and_then(|t| scene.read(*t));
                if ed.selected.is_none() {
                    return Err("Apply this area to select its placements".into());
                }
            }
            Action::Validate | Action::Build => {
                if !project::valid_name(&self.name) {
                    return Err("Invalid project name".into());
                }
                let owner = &ed.author.owner;
                for obj in self.data.areas.values().flat_map(|a| a.objects.values()) {
                    match &obj.asset {
                        Asset::Game(base) => {
                            let sim = scene.sim.as_deref().ok_or("World unavailable")?;
                            if let Some(r) = obj.reference {
                                if sim.refs.get(FormId(r)).is_none_or(|s| s.base.0 != *base) {
                                    return Err(format!("Missing or changed reference {r:08X}"));
                                }
                            } else if sim.forms.sig(FormId(*base)).is_none() {
                                return Err(format!("Missing base form {base:08X}"));
                            }
                        }
                        Asset::Vehicle(o, k)
                            if scene
                                .vehicles
                                .as_ref()
                                .and_then(|v| v.editor_vehicle_model(o, k))
                                .is_none() =>
                        {
                            return Err(format!("Missing vehicle {o}/{k}"));
                        }
                        Asset::Mod(_, o, k)
                            if scene.content.as_ref().is_none_or(|c| {
                                !c.editor_forms()
                                    .iter()
                                    .any(|(_, m, key, _)| o == m && key == k)
                            }) =>
                        {
                            return Err(format!("Missing asset {o}/{k}"));
                        }
                        _ => {}
                    }
                }
                let sim = scene.sim.as_deref().ok_or("World unavailable")?;
                let (code, assets) = self.data.export(owner, |world, pos| {
                    sim.refs.world_cell_at(FormId(world), pos).map(|c| c.0)
                })?;
                if self.build.is_some() {
                    return Err("A package check is already running".into());
                }
                self.build = Some(package::build(
                    scene,
                    owner,
                    &self.name,
                    &code,
                    &assets,
                    matches!(action, Action::Build),
                )?);
                return Ok("Checking files and dependencies…".into());
            }
            Action::Undo | Action::Redo => {
                let forward = matches!(action, Action::Redo);
                let v = if forward {
                    &mut self.redo
                } else {
                    &mut self.undo
                }
                .pop()
                .ok_or("No history in this area")?;
                let result = self.replay(scene, &v, forward);
                let dest = if forward == result.is_ok() {
                    &mut self.undo
                } else {
                    &mut self.redo
                };
                dest.push(v);
                result?;
                self.dragging = false;
                self.group.clear();
                ed.selected = None;
                ed.grab = None;
                ed.layout.clear();
                ed.scaled
                    .extend(self.bindings.values().filter_map(|t| match t {
                        Target::Ref(id) if FormId(*id).is_dynamic() => Some(*id),
                        _ => None,
                    }));
                if let Some(a) = self.room() {
                    for (id, obj) in &a.objects {
                        if let Some(t) = self.bindings.get(id) {
                            ed.layout.insert(*t, obj.line(None)?);
                        }
                    }
                }
            }
            Action::Delete => {
                let mut changes = vec![];
                for target in self.targets(primary()?) {
                    let id = self.id(target).ok_or("Only placed items can be removed")?;
                    let obj = self.objects().get(&id).ok_or("Missing placement")?.clone();
                    if obj.reference.is_some() || !self.issued.contains(&id) {
                        return Err("Restore the original game reference instead".into());
                    }
                    changes.push(Delta {
                        id,
                        untracked: false,
                        before: Some(obj),
                        after: None,
                    });
                }
                self.replay(scene, &changes, true)?;
                for target in self.targets(primary()?) {
                    ed.layout.remove(&target);
                }
                self.record(changes, false);
                ed.selected = None;
                self.group.clear();
            }
            Action::Group | Action::Ungroup => {
                let targets = self.targets(primary()?);
                let mut entries = Vec::with_capacity(targets.len());
                for t in targets {
                    let s = scene.read(t).ok_or("Selection changed")?;
                    let obj = Self::object(&s);
                    obj.line(None)?;
                    entries.push((t, obj));
                }
                let mut ids = vec![];
                for (t, obj) in entries {
                    let id = self.alloc(t);
                    self.objects().entry(id).or_insert(obj);
                    ids.push(id);
                }
                let area = self.data.areas.get_mut(&self.area).unwrap();
                area.groups.retain(|g| !g.iter().any(|id| ids.contains(id)));
                if matches!(action, Action::Group) && ids.len() > 1 {
                    area.groups.push(ids);
                }
                self.group.clear();
                self.dirty = true;
            }
            Action::Copy => {
                self.clipboard = self.capture(scene, primary()?)?;
                return Ok(format!("Copied {} objects", self.clipboard.len()));
            }
            Action::Paste => self.paste(self.clipboard.clone(), at.pos),
            Action::Duplicate => {
                let s = primary()?;
                let mut pos = s.pose.pos;
                pos[0] += ed.step;
                let items = self.capture(scene, s)?;
                self.paste(items, pos)
            }
            Action::Store => {
                if !project::valid_name(&self.prefab) {
                    return Err("Enter a prefab name using letters, numbers, - or _".into());
                }
                let items = self.capture(scene, primary()?)?;
                self.data.prefabs.insert(self.prefab.clone(), items);
                self.dirty = true;
            }
            Action::Load(key) => {
                let items = self.data.prefabs.get(&key).ok_or("Prefab missing")?.clone();
                self.paste(items, at.pos)
            }
            Action::ImportSockets => {
                let parsed = super::super::model_inspector::parse_socket_import(&self.socket_import)?;
                let count = parsed.len();
                for sock in parsed {
                    self.data.upsert_socket(sock)?;
                }
                self.dirty = true;
                return Ok(format!("Imported {count} model socket(s) into Forge project"));
            }
            Action::ApplySocket(idx) => {
                let sock = self
                    .data
                    .sockets
                    .get(idx)
                    .ok_or("Socket entry no longer exists")?
                    .clone();
                let owner = &ed.author.owner;
                author::eval(scene, owner, &sock.to_luau_statement())?;
                return Ok(format!(
                    "Applied {}/{} to active mod '{}'",
                    sock.asset, sock.name, owner
                ));
            }
            Action::RemoveSocket(idx) => {
                if idx >= self.data.sockets.len() {
                    return Err("Socket entry no longer exists".into());
                }
                let removed = self.data.sockets.remove(idx);
                self.dirty = true;
                return Ok(format!("Removed {}/{} from Forge project", removed.asset, removed.name));
            }
        }
        Ok(String::new())
    }
    fn process(
        &mut self,
        scene: &mut Scene,
        ed: &mut Editor,
        at: Pose,
        gizmos: &mut Gizmos,
    ) -> Result<(), String> {
        if self.build.as_ref().is_some_and(|job| job.is_finished()) {
            ed.status = self
                .build
                .take()
                .unwrap()
                .join()
                .map_err(|_| "Package worker interrupted")??;
        }
        if (self.pending.is_some() || !self.queue.is_empty()) && self.action.take().is_some() {
            ed.status = "Finish placing objects before editing the project".into();
        }
        if let Some(action) = self.action.take() {
            ed.status = self.command(action, scene, at, ed)?;
        }
        let owner = &ed.author.owner;
        let feedback = match self.page {
            Page::Properties => {
                self.data
                    .properties
                    .tick(scene, at, ed.selected.as_ref(), owner, gizmos)?
            }
            Page::Weather => {
                self.data
                    .environment
                    .tick(scene, at, ed.selected.as_ref(), owner, gizmos)?
            }
            Page::Build => {
                self.data
                    .construction
                    .tick(scene, at, ed.selected.as_ref(), owner, gizmos)?
            }
            _ => None,
        };
        if let Some(note) = feedback {
            self.dirty = true;
            ed.status = note
        }
        for (asset, pose) in self.data.construction.drain() {
            self.queue.push_back(Request {
                object: Object {
                    asset,
                    pose,
                    reference: None,
                },
                id: None,
            });
        }
        if let Some(mut pending) = self.pending.take() {
            let id = scene
                .content
                .as_deref()
                .ok_or("Content unavailable")?
                .resolve_world_ref(pending.alias);
            if let Some(s) = scene.read(Target::Ref(id)).filter(|_| id != pending.alias) {
                self.placed(s, pending.id, None, ed);
            } else if pending.remaining > 0 {
                pending.remaining -= 1;
                self.pending = Some(pending);
                return Ok(());
            } else {
                return Err("Placement did not reach this area".into());
            }
        }
        if let Some(asset) = ed.spawn.take() {
            let mut pose = at;
            pose.rot[2] = ed.preview.yaw(&asset);
            self.queue.push_back(Request {
                object: Object {
                    asset,
                    pose,
                    reference: None,
                },
                id: None,
            });
        }
        if let Some(Request { object, id }) = self.queue.pop_front() {
            if !object.pose.valid() {
                return Err("Invalid saved transform".into());
            }
            if id.is_none()
                && (self.room().is_some_and(|a| a.objects.len() >= 1024)
                    || self.data.place_count() >= 4096)
            {
                return Err("Project placement limit reached".into());
            }
            let existing = object
                .reference
                .map(Target::Ref)
                .or_else(|| id.and_then(|k| self.bindings.get(&k).copied()));
            if let Some(mut current) = existing.and_then(|t| scene.read(t)) {
                if current.asset != object.asset {
                    return Err("Reference no longer matches the project".into());
                }
                scene.apply(&current, object.pose)?;
                current.pose = object.pose;
                if let Some(key) = id {
                    self.bindings.insert(key, current.target);
                }
                if let Target::Ref(id) = current.target {
                    if FormId(id).is_dynamic() {
                        ed.scaled.insert(id);
                    }
                }
                ed.remember(&current);
                ed.selected = Some(current)
            } else if object.reference.is_some() {
                return Err("The original reference is unavailable".into());
            } else {
                let mut asset = object.asset;
                if let Asset::Mod(ref mut base, ref owner, ref key) = asset {
                    *base = scene
                        .content
                        .as_deref()
                        .ok_or("Content unavailable")?
                        .editor_forms()
                        .iter()
                        .find(|(_, o, k, _)| o == owner && k == key)
                        .map(|r| r.0)
                        .ok_or("Refresh the owner's definitions")?;
                }
                match scene.place(asset, object.pose)? {
                    Placed::Live(s, release) => self.placed(s, id, release, ed),
                    Placed::Alias(alias) => {
                        self.pending = Some(Pending {
                            alias,
                            remaining: 120,
                            id,
                        })
                    }
                }
            }
        }
        Ok(())
    }
    fn placed(&mut self, s: Selection, id: Option<u64>, release: Option<String>, ed: &mut Editor) {
        self.group.clear();
        if let Target::Ref(id) = s.target {
            if FormId(id).is_dynamic() {
                ed.scaled.insert(id);
            }
        }
        self.bind(&s, id, release);
        ed.preview.picked(&s.asset);
        ed.status.clear();
        ed.remember(&s);
        ed.selected = Some(s)
    }
    pub(super) fn tick(ed: &mut Editor, scene: &mut Scene, at: Pose, gizmos: &mut Gizmos) {
        let mut studio = std::mem::take(&mut ed.studio);
        if let Some(room) = ed.author.made.take() {
            studio.data.rooms.insert(room.id(), room);
            studio.dirty = true;
        }
        if let Err(e) = studio.process(scene, ed, at, gizmos) {
            ed.status = e;
            studio.queue.clear()
        }
        studio.autosave(&ed.preview, &mut ed.status, false);
        ed.studio = studio;
    }
    fn is_owned(&self, name: &str) -> bool {
        self.owned_name.as_deref() == Some(name)
    }
    fn check_overwrite(
        &self,
        name: &str,
        exists: impl FnOnce(&str) -> Result<bool, String>,
    ) -> Result<(), String> {
        if !self.is_owned(name) && exists(name)? {
            return Err(
                "Project exists. Choose a different name to save, or open it with no unsaved edits."
                    .into(),
            );
        }
        Ok(())
    }
    fn save_with(
        &mut self,
        name: &str,
        exists: impl FnOnce(&str) -> Result<bool, String>,
        write: impl FnOnce(&Project, &str) -> Result<String, String>,
    ) -> Result<String, String> {
        self.check_overwrite(name, exists)?;
        let msg = write(&self.data, name)?;
        self.current_name = name.to_owned();
        self.owned_name = Some(name.to_owned());
        self.dirty = false;
        Ok(msg)
    }
    fn open_loaded(
        &mut self,
        name: String,
        auto: bool,
        data: Project,
        status: &mut String,
        autosave: impl FnOnce(&mut Self, &mut String),
    ) -> Result<(), String> {
        if self.dirty {
            if name == self.current_name || self.current_name.is_empty() {
                let verb = if auto { "recovering" } else { "reopening" };
                let msg = if self.is_owned(&self.current_name) {
                    format!("Save the current project before {verb} it.")
                } else {
                    format!(
                        "Unsaved edits in this session. Save under a different name before {verb}."
                    )
                };
                return Err(msg);
            }
            autosave(self, status);
            if self.dirty {
                return Err("Save the current project before switching".into());
            }
        }
        self.load_opened(name, data);
        Ok(())
    }
    fn load_opened(&mut self, name: String, data: Project) {
        self.reset_area(self.area.clone());
        self.detach();
        self.current_name = name.clone();
        self.owned_name = Some(name);
        self.data = data;
        self.dirty = false;
    }
    fn autosave_with(
        &mut self,
        status: &mut String,
        force: bool,
        exists: impl FnOnce(&str) -> Result<bool, String>,
        write: impl FnOnce(&Project, &str) -> Result<String, String>,
    ) {
        let target = if self.current_name.is_empty() {
            self.name.clone()
        } else {
            self.current_name.clone()
        };
        if !self.dirty
            || target.is_empty()
            || (!force && self.last_save.is_some_and(|i| i.elapsed().as_secs() < 5))
        {
            return;
        }
        self.last_save = Some(std::time::Instant::now());
        if let Err(msg) = self.check_overwrite(&target, exists) {
            if self.last_error != msg {
                *status = format!("Autosave: {msg}");
                self.last_error = msg;
            }
            return;
        }
        match write(&self.data, &target) {
            Ok(_) => {
                self.owned_name = Some(target);
                self.dirty = false;
                self.last_error.clear();
            }
            Err(msg) => {
                if self.last_error != msg {
                    *status = format!("Autosave: {msg}");
                    self.last_error = msg;
                }
            }
        }
    }
    pub(super) fn autosave(&mut self, b: &preview::Browser, status: &mut String, force: bool) {
        self.autosave_with(status, force, project::exists, |data, target| {
            data.save(b, target, true)
        });
    }
    pub(super) fn raw(&mut self, s: &Selection) {
        self.bind(s, None, None);
    }
}
pub(super) fn line(s: &Selection) -> String {
    Studio::object(s)
        .line(None)
        .unwrap_or_else(|_| "-- Cannot export this reference".to_owned())
}
impl Studio {
    pub fn detach(&mut self) {
        self.bindings.clear();
        self.releases.clear();
        self.issued.clear();
    }
    pub fn shortcuts(&mut self, c: &Controls, interactive: bool) {
        if c.buttons.just_released(MouseButton::Left) {
            self.dragging = false
        }
        if !interactive {
            return;
        }
        if c.keys.just_pressed(KeyCode::Delete) {
            self.action = Some(Action::Delete)
        }
        if c.keys
            .any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])
        {
            for (key, cmd) in [
                (KeyCode::KeyZ, Action::Undo),
                (KeyCode::KeyY, Action::Redo),
                (KeyCode::KeyD, Action::Duplicate),
                (KeyCode::KeyS, Action::Save),
                (KeyCode::KeyC, Action::Copy),
                (KeyCode::KeyV, Action::Paste),
                (KeyCode::KeyG, Action::Group),
            ] {
                if c.keys.just_pressed(key) {
                    self.action = Some(cmd)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn group_rotation_and_scale_preserve_pivot() {
        let a = Pose::at([0.; 3]);
        let mut b = Pose::at([5., 4., 0.]);
        b.rot[2] = std::f32::consts::FRAC_PI_2;
        b.scale = 2.;
        let p = Studio::group_pose(Target::Ref(1), a, b, Target::Ref(2), Pose::at([1., 0., 0.]));
        assert!((Vec3::from_array(p.pos) - Vec3::new(5., 2., 0.)).length() < 0.001);
        assert!((p.rot[2] - std::f32::consts::FRAC_PI_2).abs() < 0.001);
        assert!((p.scale - 2.).abs() < 0.001);
    }
    #[test]
    fn mixed_group_rotates_ref_and_vehicle_in_same_world_direction() {
        let ref_target = Target::Ref(0x1234);
        let veh_target = Target::Vehicle(HandleToken::new(7).unwrap());
        let quarter = std::f32::consts::FRAC_PI_2;

        // WorldRef as pivot rotated by rot[2] = +pi/2 (world Rz(-pi/2), +X -> -Y).
        let ref_from = Pose::at([0., 0., 0.]);
        let mut ref_to = ref_from;
        ref_to.rot[2] = quarter;
        let veh_from = Pose::at([1., 0., 0.]);
        let veh_next = Studio::group_pose(ref_target, ref_from, ref_to, veh_target, veh_from);
        assert!(
            (Vec3::from_array(veh_next.pos) - Vec3::new(0., -1., 0.)).length() < 0.001,
            "vehicle orbiting ref pivot must move in the same world direction"
        );
        let ref_world_q = Studio::target_quat(ref_target, ref_to.rot);
        let veh_world_q = Quat::from_array(veh_next.quaternion());
        assert!(
            ref_world_q.angle_between(veh_world_q) < 0.001,
            "vehicle rotation must match the ref pivot's world rotation"
        );

        // Vehicle as pivot rotated by rot[2] = +pi/2 (world Rz(+pi/2), +X -> +Y).
        let veh_pivot_from = Pose::at([0., 0., 0.]);
        let mut veh_pivot_to = veh_pivot_from;
        veh_pivot_to.rot[2] = quarter;
        let ref_other_from = Pose::at([1., 0., 0.]);
        let ref_next = Studio::group_pose(
            veh_target,
            veh_pivot_from,
            veh_pivot_to,
            ref_target,
            ref_other_from,
        );
        assert!(
            (Vec3::from_array(ref_next.pos) - Vec3::new(0., 1., 0.)).length() < 0.001,
            "ref orbiting vehicle pivot must move in the same world direction"
        );
        let veh_pivot_world_q = Quat::from_array(veh_pivot_to.quaternion());
        let ref_next_world_q = Studio::target_quat(ref_target, ref_next.rot);
        assert!(
            veh_pivot_world_q.angle_between(ref_next_world_q) < 0.001,
            "ref rotation must match the vehicle pivot's world rotation"
        );
    }
    #[test]
    fn open_refuses_to_discard_unsaved_edits_in_unowned_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let preview = preview::Browser::default();
        let existing = Project { next: 7, ..Project::default() };
        existing.write(root, &preview, "Workshop", false).unwrap();

        let mut st = Studio {
            name: "Workshop".into(),
            current_name: "Workshop".into(),
            area: "world/1".into(),
            dirty: true,
            ..Studio::default()
        };
        st.data.next = 1;
        st.data.areas.entry("world/1".into()).or_default().objects.insert(
            1,
            Object {
                asset: Asset::Game(0x800),
                pose: Pose::at([1., 2., 3.]),
                reference: None,
            },
        );

        let mut status = String::new();
        for auto in [false, true] {
            let err = st.open_loaded(
                "Workshop".into(),
                auto,
                Project { next: 7, ..Project::default() },
                &mut status,
                |s, st_msg| {
                    s.autosave_with(
                        st_msg,
                        true,
                        |n| project::exists_in(root, n),
                        |d, n| d.write(root, &preview, n, true),
                    );
                },
            );
            assert!(
                err.is_err(),
                "Open/Recover (auto={auto}) must refuse while unowned session has unsaved edits"
            );
            assert!(st.dirty);
            assert_eq!(st.owned_name, None);
            assert_eq!(st.data.place_count(), 1);
        }

        // Saving under a different name clears dirty, allowing Open of Workshop afterwards.
        st.save_with(
            "Outpost",
            |n| project::exists_in(root, n),
            |d, n| d.write(root, &preview, n, false),
        )
        .unwrap();
        assert!(!st.dirty);
        st.open_loaded(
            "Workshop".into(),
            false,
            Project { next: 7, ..Project::default() },
            &mut status,
            |_, _| {},
        )
        .unwrap();
        assert_eq!(st.owned_name.as_deref(), Some("Workshop"));
        assert_eq!(st.data.next, 7);
    }
    #[test]
    fn owned_dirty_project_refuses_same_name_open_and_recover_including_after_failed_autosave() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let preview = preview::Browser::default();

        let mut st = Studio {
            name: "Workshop".into(),
            current_name: "Workshop".into(),
            area: "world/1".into(),
            ..Studio::default()
        };
        st.data.next = 1;
        st.data.areas.entry("world/1".into()).or_default().objects.insert(
            1,
            Object {
                asset: Asset::Game(0x800),
                pose: Pose::at([1., 2., 3.]),
                reference: None,
            },
        );
        st.save_with(
            "Workshop",
            |n| project::exists_in(root, n),
            |d, n| d.write(root, &preview, n, false),
        )
        .unwrap();
        assert_eq!(st.owned_name.as_deref(), Some("Workshop"));
        assert!(!st.dirty);

        // Make an unsaved edit inside the 5-second autosave cooldown.
        st.data.next = 2;
        st.data.areas.entry("world/1".into()).or_default().objects.insert(
            2,
            Object {
                asset: Asset::Game(0x801),
                pose: Pose::at([4., 5., 6.]),
                reference: None,
            },
        );
        st.dirty = true;
        st.last_save = Some(std::time::Instant::now());

        let mut status = String::new();
        st.autosave_with(
            &mut status,
            false,
            |n| project::exists_in(root, n),
            |d, n| d.write(root, &preview, n, true),
        );
        assert!(st.dirty, "non-forced autosave within 5s must leave dirty set");

        // Same-name Open and Recover must both refuse while owned project is dirty.
        for auto in [false, true] {
            let res = st.open_loaded(
                "Workshop".into(),
                auto,
                Project { next: 1, ..Project::default() },
                &mut status,
                |_, _| {},
            );
            assert!(
                res.is_err(),
                "owned dirty project must refuse same-name Open/Recover (auto={auto})"
            );
            assert!(st.dirty);
            assert_eq!(st.data.place_count(), 2);
        }

        // Simulate a failed forced autosave and confirm Open, Recover, and switching all refuse.
        st.autosave_with(
            &mut status,
            true,
            |_| Ok(false),
            |_, _| Err("disk full".into()),
        );
        assert!(status.contains("disk full"));
        assert!(st.dirty);

        for auto in [false, true] {
            assert!(st
                .open_loaded(
                    "Workshop".into(),
                    auto,
                    Project { next: 1, ..Project::default() },
                    &mut status,
                    |_, _| {},
                )
                .is_err());
            assert!(st.dirty);
            assert_eq!(st.data.place_count(), 2);
        }
        assert!(st
            .open_loaded(
                "Other".into(),
                false,
                Project { next: 3, ..Project::default() },
                &mut status,
                |s, st_msg| {
                    s.autosave_with(
                        st_msg,
                        true,
                        |_| Ok(false),
                        |_, _| Err("disk full".into()),
                    );
                },
            )
            .is_err());
        assert!(st.dirty);
        assert_eq!(st.current_name, "Workshop");
        assert_eq!(st.data.place_count(), 2);

        // Once saved cleanly, same-name Open and Recover succeed.
        st.save_with(
            "Workshop",
            |n| project::exists_in(root, n),
            |d, n| d.write(root, &preview, n, false),
        )
        .unwrap();
        assert!(!st.dirty);
        for auto in [false, true] {
            st.open_loaded(
                "Workshop".into(),
                auto,
                Project { next: 1, ..Project::default() },
                &mut status,
                |_, _| {},
            )
            .unwrap();
            assert_eq!(st.owned_name.as_deref(), Some("Workshop"));
            assert_eq!(st.data.next, 1);
            assert!(!st.dirty);
        }
    }
    #[test]
    fn unserializable_target_is_rejected_and_does_not_poison_save() {
        use bevy::ecs::system::RunSystemOnce;
        let dir = tempfile::tempdir().unwrap();
        let mut forms = fnv_sim::FormStore::default();
        let valid_base = FormId(0x800);
        let temp_base = FormId(0xFF00_0002);
        forms.sigs.insert(valid_base, *b"STAT");
        forms.sigs.insert(temp_base, *b"STAT");
        let forms = Box::leak(Box::new(forms));
        let refs = Box::leak(Box::new(fnv_sim::RefTable::default()));
        let mut world = fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default());
        let valid_ref = world.place(valid_base, None, [0., 0., 0.], [0.; 3], 1).unwrap();
        let temp_ref = world.place(temp_base, None, [10., 0., 0.], [0.; 3], 1).unwrap();

        let mut app = App::new();
        app.insert_resource(SimState { forms, refs, world })
            .insert_resource(nvf_play::script::fixtures::over_plugins(&[]))
            .add_message::<nvf_play::RefChanged>()
            .add_message::<RefRepose>();

        let studio = app
            .world_mut()
            .run_system_once(move |mut scene: Scene| {
                let mut st = Studio {
                    area: "world/1".into(),
                    ..Studio::default()
                };
                let valid_sel = scene.read(Target::Ref(valid_ref.0)).unwrap();
                st.transform(&mut scene, &valid_sel, Pose::at([5., 0., 0.]), false)
                    .unwrap();
                assert_eq!(st.data.place_count(), 1);

                let temp_sel = scene.read(Target::Ref(temp_ref.0)).unwrap();
                assert!(
                    st.transform(&mut scene, &temp_sel, Pose::at([20., 0., 0.]), false)
                        .is_err(),
                    "moving a runtime-only temporary clone must be rejected before recording"
                );
                assert_eq!(st.data.place_count(), 1);

                let bad_vehicle = Selection {
                    target: Target::Vehicle(HandleToken::new(9).unwrap()),
                    asset: Asset::Vehicle("test-mod".into(), "bad!key".into()),
                    pose: Pose::at([0., 0., 0.]),
                    original: Pose::at([0., 0., 0.]),
                };
                st.raw(&bad_vehicle);
                assert_eq!(st.data.place_count(), 1);
                st
            })
            .unwrap();

        assert!(
            studio
                .data
                .write(dir.path(), &preview::Browser::default(), "Workshop", false)
                .is_ok(),
            "project save must succeed after rejecting unserializable targets"
        );
    }
    #[test]
    fn unowned_session_refuses_to_overwrite_existing_project_or_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let preview = preview::Browser::default();
        let existing = Project { next: 7, ..Project::default() };
        existing.write(root, &preview, "Workshop", false).unwrap();
        existing.write(root, &preview, "Workshop", true).unwrap();
        let orig_saved = std::fs::read(root.join("layout-Workshop.json")).unwrap();
        let orig_auto = std::fs::read(root.join("layout-Workshop.auto.json")).unwrap();

        let mut st = Studio {
            name: "Workshop".into(),
            current_name: "Workshop".into(),
            dirty: true,
            ..Studio::default()
        };
        let mut status = String::new();
        st.autosave_with(
            &mut status,
            true,
            |n| project::exists_in(root, n),
            |d, n| d.write(root, &preview, n, true),
        );
        assert!(st.dirty);
        assert!(status.contains("Project exists"));
        assert_eq!(std::fs::read(root.join("layout-Workshop.auto.json")).unwrap(), orig_auto);

        assert!(st
            .save_with(
                "Workshop",
                |n| project::exists_in(root, n),
                |d, n| d.write(root, &preview, n, false),
            )
            .is_err());
        assert_eq!(std::fs::read(root.join("layout-Workshop.json")).unwrap(), orig_saved);

        assert!(st
            .save_with(
                "Outpost",
                |n| project::exists_in(root, n),
                |d, n| d.write(root, &preview, n, false),
            )
            .is_ok());
        assert!(!st.dirty);
        assert_eq!(st.owned_name.as_deref(), Some("Outpost"));
        // Subsequent saves to the owned project succeed.
        st.dirty = true;
        assert!(st
            .save_with(
                "Outpost",
                |n| project::exists_in(root, n),
                |d, n| d.write(root, &preview, n, false),
            )
            .is_ok());
    }
    #[test]
    fn open_detaches_live_bindings_even_when_name_matches() {
        let mut st = Studio {
            name: "Workshop".into(),
            current_name: "Workshop".into(),
            ..Studio::default()
        };
        st.bindings.insert(1, Target::Ref(0xFF00_0001));
        st.releases.insert(1, "_forge_vehicle_1".into());
        st.issued.insert(1);
        let mut loaded = Project { next: 1, ..Project::default() };
        loaded.areas.entry("world/1".into()).or_default().objects.insert(
            1,
            Object {
                asset: Asset::Game(0x1234),
                pose: Pose::at([1., 2., 3.]),
                reference: None,
            },
        );
        st.load_opened("Workshop".into(), loaded);
        assert!(st.bindings.is_empty());
        assert!(st.releases.is_empty());
        assert!(st.issued.is_empty());
        assert_eq!(st.owned_name.as_deref(), Some("Workshop"));
    }
    #[test]
    fn history_coalesces_one_drag_and_resets_on_area_change() {
        let mut st = Studio::default();
        for _ in 0..3 {
            st.record(
                vec![Delta {
                    id: 1,
                    untracked: false,
                    before: None,
                    after: None,
                }],
                true,
            )
        }
        assert_eq!(st.undo.len(), 1);
        st.reset_area("world/1".into());
        assert!(st.undo.is_empty());
    }
}
