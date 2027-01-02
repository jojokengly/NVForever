//! [design] Edit the instance consumed by the seat and AI systems, never its shared definition.
use super::*;
use fnv_codemod::phase2d::{validate_ai_drive_spec, validate_vehicle_spec};

impl Phase2dBridge {
    pub fn editor_seat_settings(
        &self,
        token: HandleToken,
        seat: usize,
    ) -> Option<(usize, Option<[f32; 3]>, Option<f32>)> {
        let state = self.lock();
        let v = state.vehicles.get(&token)?;
        Some((
            v.spec.seats.len(),
            v.spec.seats.get(seat).map(|s| s.local_pos),
            v.ai_drive.as_ref().map(|a| a.max_speed),
        ))
    }

    pub fn editor_set_seat(&self, token: HandleToken, index: usize, pos: [f32; 3]) -> bool {
        let mut state = self.lock();
        let Some(v) = state.vehicles.get_mut(&token) else {
            return false;
        };
        if !matches!(v.seats.get(index), Some(None)) || !pos.iter().all(|x| x.abs() <= 4096.) {
            return false;
        }
        let mut spec = v.spec.clone();
        let Some(seat) = spec.seats.get_mut(index) else {
            return false;
        };
        seat.local_pos = pos;
        if validate_vehicle_spec(&spec).is_err() {
            return false;
        }
        v.spec = spec;
        true
    }

    pub fn editor_set_drive_speed(&self, token: HandleToken, speed: f32) -> bool {
        let mut state = self.lock();
        let Some(v) = state.vehicles.get_mut(&token) else {
            return false;
        };
        let Some(mut ai) = v.ai_drive.clone() else {
            return false;
        };
        ai.max_speed = speed;
        if validate_ai_drive_spec(&ai).is_err() {
            return false;
        }
        v.ai_drive = Some(ai);
        v.ai_drive_dirty = true;
        true
    }
}
impl Phase2dBridge {
    pub fn editor_forces(&self, token: HandleToken) -> Option<(f32, f32, bool)> {
        let st = self.lock();
        let v = st.vehicles.get(&token)?;
        let t = v.spec.tuning.unwrap_or_default();
        Some((
            t.engine_force,
            t.brake_force,
            matches!(v.spec.drive_kind, DriveKind::Wheeled | DriveKind::Bike),
        ))
    }
    pub fn editor_set_forces(
        &self,
        phys: &mut nvf_play::phys::PhysState,
        token: HandleToken,
        engine: f32,
        brake: f32,
    ) -> bool {
        let mut st = self.lock();
        let Some(v) = st.vehicles.get_mut(&token) else {
            return false;
        };
        if !v.spawned_in_phys || !phys.world.set_vehicle_forces(v.phys_id, engine, brake) {
            return false;
        }
        let t = v.spec.tuning.get_or_insert_default();
        t.engine_force = engine;
        t.brake_force = brake;
        true
    }
}
