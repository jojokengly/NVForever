//! Typed 0.5 scene imports, installed alongside the 0.4 lifecycle.
use super::Data;
use crate::{
    owned_handles::{HandleKind, HandleToken},
    phase3c::NodePose,
    phase5 as api,
};
use std::sync::Arc;
wasmtime::component::bindgen!({path:"../../schemas/codemod/wit-v05",world:"scene-host"});
use nvforever::api::scene as wit;
fn vec([x, y, z]: [f32; 3]) -> wit::Vector {
    wit::Vector { x, y, z }
}
fn xyz(v: wit::Vector) -> [f32; 3] {
    [v.x, v.y, v.z]
}
fn pose(p: &NodePose) -> wit::Pose {
    wit::Pose {
        pos: vec(p.pos),
        forward: vec(p.forward),
        up: vec(p.up),
        right: vec(p.right),
    }
}
fn node(n: &api::Node) -> wit::NodeInfo {
    wit::NodeInfo {
        id: n.entity,
        parent: n.parent,
        name: n.name.clone(),
        mesh: n.mesh,
        local: pose(&n.local),
        world: pose(&n.world),
        camera: pose(&n.camera),
        extent: n.bounds.map(|[min, max]| wit::Bounds {
            min: vec(min),
            max: vec(max),
        }),
    }
}
fn kind(k: wit::BindingKind) -> api::BindingKind {
    match k {
        wit::BindingKind::Surface => api::BindingKind::Surface,
        wit::BindingKind::Camera => api::BindingKind::Camera,
        wit::BindingKind::Optic => api::BindingKind::Optic,
        wit::BindingKind::Prop => api::BindingKind::Prop,
    }
}
impl Data {
    fn scene05(&self, write: bool) -> Result<api::Scene, String> {
        if self.api < crate::ApiVersion::V05 || self.motion {
            return Err("scene requires 0.5 gameplay".into());
        }
        self.v031_stage("scene", "game.read", write)
            .map_err(|e| e.message)?;
        self.scope
            .state()
            .scene()
            .ok_or_else(|| "no scene provider".into())
    }
    fn command05(&mut self, c: api::Command) -> Result<(), String> {
        let owner = self.scope.owner.clone();
        self.scope.state().record_scene(&owner, c)
    }
    fn snapshot05(&self, id: u64) -> Result<Arc<api::Model>, String> {
        self.scene05(false)?.snapshot(&self.scope.owner, id)
    }
    fn token05(&self, k: api::BindingKind, h: u64) -> Result<HandleToken, String> {
        let (permission, ty) = if k == api::BindingKind::Prop {
            ("vfx.draw", HandleKind::MeshInstance)
        } else {
            ("render.rtt", HandleKind::RenderCamera)
        };
        self.permit(permission).map_err(|e| e.message)?;
        let token = HandleToken::new(h).ok_or("invalid handle")?;
        self.scope
            .state()
            .handles()
            .get(&self.scope.owner, token, ty)
            .map_err(|e| e.to_string())?;
        Ok(token)
    }
}
impl wit::Host for Data {
    fn model(&mut self, reference: u32) -> Result<Option<wit::ModelInfo>, String> {
        let s = self.scene05(true)?;
        if reference == 0 {
            return Err("invalid reference".into());
        }
        if s.watch(&self.scope.owner, reference)? {
            self.command05(api::Command::Watch(reference, true))?;
            return Ok(None);
        }
        Ok(s.model(reference).map(|m| wit::ModelInfo {
            id: m.root,
            frame: m.frame,
            reference,
            form: m.form,
            asset: m.asset.clone(),
            editor_id: m.editor_id.clone(),
            scoped: m.scoped,
            drawn: m.drawn,
            aiming: m.aiming,
            mods: m.mods,
            optic: m.optic,
            sight: m.sight,
            radius: m.radius,
        }))
    }
    fn unwatch(&mut self, r: u32) -> Result<(), String> {
        self.scene05(true)?;
        self.command05(api::Command::Watch(r, false))?;
        Ok(())
    }
    fn nodes(&mut self, id: u64, start: u32, count: u32) -> Result<Vec<wit::NodeInfo>, String> {
        if count > 64 {
            return Err("at most 64 nodes per page".into());
        }
        Ok(self
            .snapshot05(id)?
            .nodes
            .iter()
            .skip(start as usize)
            .take(count as usize)
            .map(node)
            .collect())
    }
    fn node(&mut self, id: u64, n: u64) -> Result<wit::NodeInfo, String> {
        self.snapshot05(id)?
            .node(n)
            .map(node)
            .ok_or_else(|| "unknown node".into())
    }
    fn find(&mut self, id: u64, name: String) -> Result<Option<wit::NodeInfo>, String> {
        if name.len() > 256 {
            return Err("node name too long".into());
        }
        Ok(self
            .snapshot05(id)?
            .nodes
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(&name))
            .map(node))
    }
    fn raycast(
        &mut self,
        id: u64,
        origin: wit::Vector,
        direction: wit::Vector,
        distance: f32,
    ) -> Result<Option<wit::Hit>, String> {
        let scene = self.scene05(false)?;
        let m = scene.snapshot(&self.scope.owner, id)?;
        scene.ray_budget(&self.scope.owner)?;
        Ok(m.raycast(xyz(origin), xyz(direction), distance)?
            .map(|(node, distance, p, n)| wit::Hit {
                node,
                distance,
                point: vec(p),
                normal: vec(n),
            }))
    }
    fn define(&mut self, asset: String, p: wit::Socket) -> Result<(), String> {
        self.scene05(true)?;
        self.permit("anim.play").map_err(|e| e.message)?;
        let (path, name) = api::key(&asset, &p.name)?;
        let point = api::Attachment {
            pos: xyz(p.pos),
            forward: xyz(p.forward),
            up: xyz(p.up),
            radius: p.radius,
        };
        point.validate()?;
        self.command05(api::Command::Define(path, name, Some(point)))?;
        Ok(())
    }
    fn undefine(&mut self, asset: String, name: String) -> Result<(), String> {
        self.scene05(true)?;
        self.permit("anim.play").map_err(|e| e.message)?;
        let (path, name) = api::key(&asset, &name)?;
        self.command05(api::Command::Define(path, name, None))?;
        Ok(())
    }
    fn bind(&mut self, spec: wit::Constraint) -> Result<(), String> {
        let s = self.scene05(true)?;
        let k = kind(spec.kind);
        let token = self.token05(k, spec.handle)?;
        let owner = self.scope.owner.clone();
        let m = s.snapshot(&owner, spec.model)?;
        let n = m.node(spec.node).ok_or("missing node")?;
        if k == api::BindingKind::Surface && !n.mesh {
            return Err("surface must be a mesh".into());
        }
        if k == api::BindingKind::Optic && (!m.scoped || m.optic != Some(spec.node)) {
            return Err("missing equipped optic".into());
        }
        let offset = xyz(spec.offset);
        if !offset.iter().all(|v| v.abs() <= 10000.) || !(-100..=100).contains(&spec.priority) {
            return Err("constraint out of range".into());
        }
        self.command05(api::Command::Bind(api::Binding {
            owner,
            camera: token,
            model: m.root,
            node: spec.node,
            kind: k,
            offset,
            priority: spec.priority,
        }))?;
        Ok(())
    }
    fn unbind(&mut self, k: wit::BindingKind, h: u64) -> Result<(), String> {
        self.scene05(true)?;
        let k = kind(k);
        let t = self.token05(k, h)?;
        self.command05(api::Command::Unbind(t, k))?;
        Ok(())
    }
    fn bound(&mut self, k: wit::BindingKind, h: u64) -> Result<bool, String> {
        let s = self.scene05(false)?;
        let k = kind(k);
        Ok(s.bound(&self.scope.owner, self.token05(k, h)?, k))
    }
}

use nvforever::api::jobs as jobs_wit;

fn job_status_from_wit(s: jobs_wit::JobStatus) -> super::jobs::HostJobStatus {
    use super::jobs::HostJobStatus;
    match s {
        jobs_wit::JobStatus::Queued => HostJobStatus::Queued,
        jobs_wit::JobStatus::Running => HostJobStatus::Running,
        jobs_wit::JobStatus::Yielded => HostJobStatus::Yielded,
        jobs_wit::JobStatus::Completed => HostJobStatus::Completed,
        jobs_wit::JobStatus::Cancelled => HostJobStatus::Cancelled,
        jobs_wit::JobStatus::Failed => HostJobStatus::Failed(String::new()),
    }
}

impl jobs_wit::Host for Data {
    fn fuel_headroom(&mut self) -> u64 {
        if self.api < crate::ApiVersion::V05 || self.motion {
            return 0;
        }
        self.call_start_frame_fuel
            .saturating_sub(super::jobs::JOB_FUEL_RESERVE)
    }

    fn sync_telemetry(
        &mut self,
        metrics: jobs_wit::JobMetrics,
        active: Vec<jobs_wit::JobSnapshot>,
    ) {
        if self.api < crate::ApiVersion::V05 || self.motion {
            return;
        }
        let mod_id = self.id.clone();
        let mapped_metrics = super::jobs::OwnerJobMetrics {
            mod_id: mod_id.clone(),
            active_jobs: metrics.active_jobs as usize,
            max_jobs: metrics.max_jobs as usize,
            steps_last_tick: metrics.steps_last_tick,
            work_last_tick: metrics.work_last_tick,
            work_quota_per_tick: metrics.work_quota_per_tick,
            max_steps_per_tick: metrics.max_steps_per_tick,
            total_steps: metrics.total_steps,
            total_work_units: metrics.total_work_units,
            completed_jobs: metrics.completed_jobs,
            cancelled_jobs: metrics.cancelled_jobs,
            failed_jobs: metrics.failed_jobs,
            throttled_ticks: metrics.throttled_ticks,
            fuel_guarded_ticks: metrics.fuel_guarded_ticks,
        };
        let mapped_active = active
            .into_iter()
            .take(super::jobs::MAX_HOST_JOBS_PER_OWNER)
            .map(|j| super::jobs::HostJobSnapshot {
                id: j.id,
                mod_id: mod_id.clone(),
                name: j.name,
                priority: j.priority,
                status: job_status_from_wit(j.status),
                steps_run: j.steps_run,
                work_units: j.work_units,
            })
            .collect();
        self.guest_jobs
            .update(&mod_id, mapped_metrics, mapped_active);
    }
}
