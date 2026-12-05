use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use fnv_phys::character::{Character, CharacterStep};
use fnv_sim::FormId;

use crate::codemod_p2b::{Phase2bEvent, Phase2bEventQueue, Phase2bHook};
use crate::script::{with_world, ScriptState};
use crate::sim::SimState;

#[derive(Message)]
pub(super) struct JumpStarted(FormId);

#[derive(SystemParam)]
pub(super) struct JumpEvents<'w> {
    script: Option<Res<'w, ScriptState>>,
    out: MessageWriter<'w, JumpStarted>,
    p2b: Option<ResMut<'w, Phase2bEventQueue>>,
}

impl JumpEvents<'_> {
    pub(super) fn record(&mut self, actor: FormId, step: &CharacterStep) {
        if step.jump_started {
            if self.script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.has_itr_jump_start_handlers()) {
                self.out.write(JumpStarted(actor));
            }
            if let Some(q) = self.p2b.as_deref_mut().filter(|q| q.wants(Phase2bHook::Jump)) {
                q.push(Phase2bEvent::Jump { actor, feet: step.feet });
            }
        }
    }

    pub(super) fn wants_ground_info(&self) -> bool {
        self.p2b
            .as_deref()
            .is_some_and(|q| q.wants(Phase2bHook::MovementTick) || q.wants(Phase2bHook::Footstep))
    }

    pub(super) fn record_movement(&mut self, actor: FormId, dt: f32, c: &Character, step: &CharacterStep) {
        if let Some(q) = self.p2b.as_deref_mut().filter(|q| q.wants(Phase2bHook::MovementTick)) {
            q.push(Phase2bEvent::MovementTick {
                actor,
                dt,
                feet: step.feet,
                velocity: c.get_velocity(),
                grounded: step.grounded,
                swimming: step.swimming,
                sliding: step.sliding,
                wall_normal: c.ground_info().wall_contact_normal,
            });
        }
    }
}

pub(super) fn dispatch(mut jumps: MessageReader<JumpStarted>, mut script: Option<ResMut<ScriptState>>, mut sim: Option<ResMut<SimState>>) {
    for &JumpStarted(actor) in jumps.read() {
        if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
            with_world(rt, sim, |rt| rt.game.itr_jump_start(actor));
        }
    }
}

#[cfg(test)]
mod tests;
