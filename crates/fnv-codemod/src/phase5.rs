//! API 0.5. Model snapshots are published after pose propagation. Commands
//! participate in the same commit/rollback and retirement as Render FX.
use crate::{modifiers::OwnerScope, owned_handles::HandleToken, phase3c::NodePose};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard},
};

mod equipment;
pub use equipment::{IdentifiedEquipment, Loadout};

pub const MAX_WATCH: usize = 8;
pub const MAX_NODES: usize = 512;
pub const MAX_POINTS: usize = 128;
pub const MAX_BINDINGS: usize = 32;
pub const MAX_TRIANGLES: usize = 32768;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Attachment {
    pub pos: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub radius: f32,
}
impl Attachment {
    pub fn validate(&self) -> Result<(), String> {
        let [x, y, z] = self.forward;
        let [a, b, c] = self.up;
        let cross = [y * c - z * b, z * a - x * c, x * b - y * a];
        if !self.pos.iter().all(|v| v.abs() <= 100000.)
            || !self.forward.iter().chain(&self.up).all(|v| v.abs() <= 1.01)
            || cross.iter().map(|v| v * v).sum::<f32>() < 0.0001
            || !(0.001..=1000.).contains(&self.radius)
        {
            return Err("invalid attachment pose or radius".into());
        }
        Ok(())
    }
}
pub fn key(asset: &str, name: &str) -> Result<(String, String), String> {
    let path = asset.replace('\\', "/").to_ascii_lowercase();
    if path.len() > 256
        || path.split('/').any(|s| matches!(s, "" | "." | ".."))
        || path.contains(':')
        || path.chars().any(char::is_control)
        || name.is_empty()
        || name.len() > 64
        || name.chars().any(char::is_control)
    {
        return Err("expected relative asset and a named socket".into());
    }
    Ok((
        path.strip_prefix("meshes/").unwrap_or(&path).to_owned(),
        name.to_ascii_lowercase(),
    ))
}

#[derive(Clone, Debug, Default)]
pub struct Node {
    pub entity: u64,
    pub parent: Option<u64>,
    pub name: String,
    pub mesh: bool,
    pub local: NodePose,
    pub world: NodePose,
    pub camera: NodePose,
    pub bounds: Option<[[f32; 3]; 2]>,
}
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub root: u64,
    pub frame: u64,
    pub inverse: [[f32; 3]; 4],
    pub reference: u32,
    pub form: u32,
    pub asset: String,
    pub editor_id: String,
    pub scoped: bool,
    pub drawn: bool,
    pub aiming: bool,
    pub mods: u32,
    pub optic: Option<u64>,
    pub sight: Option<u64>,
    pub radius: f32,
    pub nodes: Vec<Node>,
    pub geometry: Vec<Geometry>,
}
#[derive(Clone, Debug)]
pub struct Geometry {
    pub entity: u64,
    /// Static vertex data shared by all snapshots of this shape.
    pub local: Arc<[[[f32; 3]; 3]]>,
    pub transform: [[f32; 3]; 4],
}
impl Geometry {
    fn world(&self, p: [f32; 3]) -> [f32; 3] {
        let [x, y, z, t] = self.transform;
        std::array::from_fn(|i| t[i] + p[0] * x[i] + p[1] * y[i] + p[2] * z[i])
    }
}
pub type Hit = (u64, f32, [f32; 3], [f32; 3]);
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross([x, y, z]: [f32; 3], [a, b, c]: [f32; 3]) -> [f32; 3] {
    [y * c - z * b, z * a - x * c, x * b - y * a]
}
impl Model {
    fn convert(&self, p: [f32; 3], point: bool) -> Option<[f32; 3]> {
        let [x, y, z, t] = self.inverse;
        let out: [f32; 3] = std::array::from_fn(|i| {
            x[i] * p[0] + y[i] * p[1] + z[i] * p[2] + if point { t[i] } else { 0. }
        });
        out.iter().all(|v| v.is_finite()).then_some(out)
    }
    pub fn triangle_count(&self) -> usize {
        self.geometry.iter().map(|g| g.local.len()).sum()
    }
    pub fn node(&self, entity: u64) -> Option<&Node> {
        self.nodes.iter().find(|n| n.entity == entity)
    }
    /// Double-sided Möller–Trumbore, in the same coordinate space as the snapshot.
    pub fn raycast(&self, o: [f32; 3], d: [f32; 3], max: f32) -> Result<Option<Hit>, String> {
        let len = dot(d, d).sqrt();
        if !len.is_finite()
            || len < 1e-6
            || !o.iter().all(|x| x.is_finite())
            || !(0.0..=1000000.).contains(&max)
        {
            return Err("invalid ray".into());
        }
        let dir = d.map(|x| x / len);
        let mut best = None;
        let mut nearest = max;
        for (t, tri) in self
            .geometry
            .iter()
            .flat_map(|g| g.local.iter().map(move |tri| (g, tri)))
            .take(MAX_TRIANGLES)
        {
            let [a, b, c] = tri.map(|p| t.world(p));
            let e = sub(b, a);
            let f = sub(c, a);
            let h = cross(dir, f);
            let det = dot(e, h);
            if det.abs() < 1e-7 {
                continue;
            }
            let s = sub(o, a);
            let u = dot(s, h) / det;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = cross(s, e);
            let v = dot(dir, q) / det;
            if v < 0. || u + v > 1. {
                continue;
            }
            let dist = dot(f, q) / det;
            if !(0.0..=nearest).contains(&dist) {
                continue;
            }
            nearest = dist;
            let n = cross(e, f);
            let mag = dot(n, n).sqrt();
            best = Some((
                t.entity,
                dist,
                std::array::from_fn(|i| o[i] + dist * dir[i]),
                n.map(|x| x / mag),
            ));
        }
        Ok(best)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BindingKind {
    Surface,
    Camera,
    Optic,
    Prop,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub owner: OwnerScope,
    pub camera: HandleToken,
    pub model: u64,
    pub node: u64,
    pub kind: BindingKind,
    pub offset: [f32; 3],
    pub priority: i32,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Equip(Option<Loadout>),
    Watch(u32, bool),
    Define(String, String, Option<Attachment>),
    Bind(Binding),
    Unbind(HandleToken, BindingKind),
}
type Slot = (OwnerScope, HandleToken, BindingKind);
#[derive(Default)]
struct State {
    equipment: BTreeMap<OwnerScope, Loadout>,
    identified: Vec<IdentifiedEquipment>,
    watchers: BTreeSet<(OwnerScope, u32)>,
    models: BTreeMap<u32, Arc<Model>>,
    points: BTreeMap<(String, String, OwnerScope), Attachment>,
    revision: u64,
    bindings: BTreeMap<Slot, Binding>,
    live: BTreeSet<Slot>,
    rays: BTreeMap<OwnerScope, u8>,
    inspecting: bool,
    selected: u32,
    preview: BTreeMap<(String, String), Attachment>,
}
#[derive(Default, Clone)]
pub struct Scene(Arc<Mutex<State>>);
impl Scene {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn active(&self) -> bool {
        let s = self.lock();
        s.inspecting || !s.watchers.is_empty() || !s.points.is_empty() || !s.equipment.is_empty()
    }
    pub fn set_inspecting(&self, on: bool) {
        let mut s = self.lock();
        s.inspecting = on;
        if !on && !s.preview.is_empty() {
            s.preview.clear();
            s.revision = s.revision.wrapping_add(1);
        }
        if !on {
            s.prune();
        }
    }
    pub fn inspect_reference(&self, r: u32) {
        self.lock().selected = r;
    }
    pub fn preview(
        &self,
        asset: &str,
        name: &str,
        point: Option<Attachment>,
    ) -> Result<(), String> {
        let key = key(asset, name)?;
        let mut s = self.lock();
        if !s.inspecting {
            return Err("inspector closed".into());
        }
        if s.preview.get(&key) == point.as_ref() {
            return Ok(());
        }
        if let Some(p) = point {
            p.validate()?;
            if s.preview.len() >= MAX_POINTS && !s.preview.contains_key(&key) {
                return Err("preview limit".into());
            }
            s.preview.insert(key, p);
        } else {
            s.preview.remove(&key);
        }
        s.revision = s.revision.wrapping_add(1);
        Ok(())
    }
    pub fn model_point(&self, r: u32, p: [f32; 3]) -> Option<[f32; 3]> {
        self.model(r)?.convert(p, true)
    }
    pub fn model_direction(&self, r: u32, p: [f32; 3]) -> Option<[f32; 3]> {
        let d = self.model(r)?.convert(p, false)?;
        let len = dot(d, d).sqrt();
        (len > 1e-6).then(|| d.map(|x| x / len))
    }
    pub fn requests(&self) -> BTreeSet<u32> {
        let s = self.lock();
        let mut ids = s.watchers.iter().map(|p| p.1).collect::<BTreeSet<_>>();
        if s.inspecting {
            ids.insert(if s.selected == 0 { 0x14 } else { s.selected });
        }
        ids
    }
    pub fn revision(&self) -> u64 {
        self.lock().revision
    }
    pub fn definition(&self, asset: &str, name: &str) -> Option<Attachment> {
        let (path, n) = key(asset, name).ok()?;
        let s = self.lock();
        if let Some(p) = s.preview.get(&(path.clone(), n.clone())) {
            return Some(*p);
        }
        s.points
            .iter()
            .rev()
            .find(|((a, b, _), _)| *a == path && *b == n)
            .map(|(_, p)| *p)
    }
    pub fn definitions(&self, asset: &str) -> Vec<(String, Attachment)> {
        let Ok((path, _)) = key(asset, "x") else {
            return Vec::new();
        };
        let s = self.lock();
        s.points
            .iter()
            .filter(|((a, _, _), _)| a == &path)
            .map(|((_, n, _), p)| (n.clone(), *p))
            .chain(
                s.preview
                    .iter()
                    .filter(|((a, _), _)| a == &path)
                    .map(|((_, n), p)| (n.clone(), *p)),
            )
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .collect()
    }
    pub fn model(&self, r: u32) -> Option<Arc<Model>> {
        self.lock().models.get(&r).cloned()
    }
    pub fn snapshot(&self, owner: &OwnerScope, id: u64) -> Result<Arc<Model>, String> {
        let s = self.lock();
        s.models
            .values()
            .find(|m| m.root == id && s.watchers.contains(&(owner.clone(), m.reference)))
            .cloned()
            .ok_or_else(|| "model unloaded or not watched".into())
    }
    pub fn watch(&self, owner: &OwnerScope, r: u32) -> Result<bool, String> {
        let s = self.lock();
        if s.watchers.contains(&(owner.clone(), r)) {
            return Ok(false);
        }
        if s.watchers.iter().filter(|(o, _)| o == owner).count() >= MAX_WATCH
            || s.watchers.len() >= 64
        {
            return Err("scene watch limit".into());
        }
        Ok(true)
    }
    pub fn ray_budget(&self, owner: &OwnerScope) -> Result<(), String> {
        let mut s = self.lock();
        let count = s.rays.entry(owner.clone()).or_default();
        if *count >= 8 {
            return Err("model ray budget exhausted".into());
        }
        *count += 1;
        Ok(())
    }
    pub fn publish(&self, models: Vec<Model>) {
        let mut s = self.lock();
        s.rays.clear();
        s.models = models
            .into_iter()
            .map(|m| (m.reference, Arc::new(m)))
            .collect();
        s.prune();
    }
    pub fn bindings(&self) -> Vec<Binding> {
        let mut b: Vec<_> = self.lock().bindings.values().cloned().collect();
        b.sort_by_key(|v| v.priority);
        b
    }
    pub fn set_status(&self, owner: &OwnerScope, h: HandleToken, k: BindingKind, on: bool) {
        let mut s = self.lock();
        let slot = (owner.clone(), h, k);
        if on && s.bindings.contains_key(&slot) {
            s.live.insert(slot);
        } else {
            s.live.remove(&slot);
        }
    }
    pub fn bound(&self, owner: &OwnerScope, h: HandleToken, k: BindingKind) -> bool {
        self.lock().live.contains(&(owner.clone(), h, k))
    }
    /// Count pending writes in the current transaction, so a burst cannot
    /// appear to succeed and then be discarded at commit.
    pub(crate) fn preflight<'a>(
        &self,
        owner: &OwnerScope,
        pending: impl Iterator<Item = &'a Command>,
        cmd: &'a Command,
    ) -> Result<(), String> {
        let s = self.lock();
        let mut points = s
            .points
            .keys()
            .filter(|(_, _, o)| o == owner)
            .map(|(a, n, _)| (a.as_str(), n.as_str()))
            .collect::<BTreeSet<_>>();
        let mut watches = s
            .watchers
            .iter()
            .filter(|(o, _)| o == owner)
            .map(|(_, r)| *r)
            .collect::<BTreeSet<_>>();
        let mut bindings = s
            .bindings
            .keys()
            .filter(|(o, _, _)| o == owner)
            .map(|(_, h, k)| (*h, *k))
            .collect::<BTreeSet<_>>();
        let other = (
            s.points.len() - points.len(),
            s.watchers.len() - watches.len(),
            s.bindings.len() - bindings.len(),
        );
        let mut writes = 0;
        for c in pending.chain(std::iter::once(cmd)) {
            writes += 1;
            if writes > 256 {
                return Err("scene command budget exhausted".into());
            }
            match c {
                Command::Equip(Some(loadout)) => loadout.validate()?,
                Command::Equip(None) => {}
                Command::Watch(r, on) => {
                    if *on {
                        watches.insert(*r);
                    } else {
                        watches.remove(r);
                    }
                }
                Command::Define(path, n, p) => {
                    if p.is_some() {
                        points.insert((path, n));
                    } else {
                        points.remove(&(path.as_str(), n.as_str()));
                    }
                }
                Command::Bind(b) => {
                    bindings.insert((b.camera, b.kind));
                }
                Command::Unbind(t, k) => {
                    bindings.remove(&(*t, *k));
                }
            }
        }
        if points.len() > MAX_POINTS || points.len() + other.0 > MAX_POINTS * 4 {
            return Err("scene attachment quota".into());
        }
        if bindings.len() > MAX_BINDINGS || bindings.len() + other.2 > MAX_BINDINGS * 4 {
            return Err("scene binding quota".into());
        }
        if watches.len() > MAX_WATCH || watches.len() + other.1 > 64 {
            return Err("scene watch quota".into());
        }
        Ok(())
    }
    pub fn apply(&self, owner: &OwnerScope, cmd: &Command) {
        let mut s = self.lock();
        match cmd {
            Command::Equip(loadout) => s.set_equipment(owner, *loadout),
            Command::Watch(r, true) => {
                if s.watchers.len() < 64
                    && s.watchers.iter().filter(|(o, _)| o == owner).count() < MAX_WATCH
                {
                    s.watchers.insert((owner.clone(), *r));
                }
            }
            Command::Watch(r, false) => {
                s.watchers.remove(&(owner.clone(), *r));
                s.prune();
            }
            Command::Define(asset, name, point) => {
                let k = (asset.clone(), name.clone(), owner.clone());
                if s.points.get(&k) == point.as_ref() {
                    return;
                }
                if let Some(p) = point {
                    if !s.points.contains_key(&k)
                        && (s.points.len() >= MAX_POINTS * 4
                            || s.points.keys().filter(|(_, _, o)| o == owner).count() >= MAX_POINTS)
                    {
                        return;
                    }
                    s.points.insert(k, *p);
                } else {
                    s.points.remove(&k);
                }
                s.revision = s.revision.wrapping_add(1)
            }
            Command::Bind(b) => {
                let k = (owner.clone(), b.camera, b.kind);
                if b.owner != *owner
                    || !s.valid(b)
                    || (!s.bindings.contains_key(&k)
                        && (s.bindings.len() >= MAX_BINDINGS * 4
                            || s.bindings.keys().filter(|(o, _, _)| o == owner).count()
                                >= MAX_BINDINGS))
                {
                    return;
                }
                if s.bindings.get(&k) != Some(b) {
                    s.live.remove(&k);
                    s.bindings.insert(k, b.clone());
                }
            }
            Command::Unbind(h, k) => {
                let x = (owner.clone(), *h, *k);
                s.bindings.remove(&x);
                s.live.remove(&x);
            }
        }
    }
    pub fn release(&self, owner: &OwnerScope, h: HandleToken) {
        let mut s = self.lock();
        s.bindings.retain(|(o, t, _), _| o != owner || *t != h);
        s.live.retain(|(o, t, _)| o != owner || *t != h);
    }
    pub fn retire(&self, owner: &OwnerScope) {
        let mut s = self.lock();
        s.watchers.retain(|(o, _)| o != owner);
        s.rays.remove(owner);
        s.set_equipment(owner, None);
        let count = s.points.len();
        s.points.retain(|(_, _, o), _| o != owner);
        if count != s.points.len() {
            s.revision = s.revision.wrapping_add(1)
        }
        s.prune();
    }
}
impl State {
    fn valid(&self, b: &Binding) -> bool {
        self.models.values().any(|m| {
            m.root == b.model
                && self.watchers.contains(&(b.owner.clone(), m.reference))
                && m.node(b.node).is_some_and(|n| match b.kind {
                    BindingKind::Optic => m.scoped && m.optic == Some(b.node),
                    BindingKind::Surface => n.mesh,
                    _ => true,
                })
        })
    }
    fn prune(&mut self) {
        let mut bindings = std::mem::take(&mut self.bindings);
        bindings.retain(|_, b| self.valid(b));
        self.live.retain(|k| bindings.contains_key(k));
        self.bindings = bindings;
        self.models
            .retain(|r, _| self.inspecting || self.watchers.iter().any(|(_, id)| id == r));
    }
}

#[cfg(test)]
mod tests;
