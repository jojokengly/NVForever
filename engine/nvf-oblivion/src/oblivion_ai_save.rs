//! Persistent Radiant AI data. The host supplies the resource adapter because
//! nvf-oblivion depends on nvf-play.
use bevy::prelude::*;
use fnv_save::PluginRemap;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AiPayload {
    pub bounty: i32,
    /// Calendar day (`days_passed.floor()`) on which `NpcProgress::completed` was recorded (`P2-A2`).
    /// Absent (`None`) in older saves for backward-compatible restore.
    pub completed_day: Option<i64>,
    pub npcs: Vec<NpcProgress>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NpcProgress {
    pub id: u32,
    pub pos: [f32; 3],
    pub completed: Vec<FormId>,
    pub count: u32,
    pub unconscious: f32,
    pub chatter: f32,
    pub provoked: bool,
}

impl AiPayload {
    pub fn remap(&mut self, order: &PluginRemap) {
        self.npcs.retain_mut(|npc| {
            let Some(id) = order.map(npc.id) else {
                return false;
            };
            npc.id = id;
            npc.completed = npc
                .completed
                .iter()
                .filter_map(|p| order.map(p.0).map(FormId))
                .collect();
            true
        });
    }
}

pub trait AiPersistence: Resource<Mutability = bevy::ecs::component::Mutable> {
    fn save_payload(&self) -> AiPayload;
    fn restore_payload(&mut self, payload: AiPayload);
}

pub fn hook<T: AiPersistence>() -> nvf_play::save::SaveHook {
    nvf_play::save::SaveHook {
        key: "oblivion_ai_v1",
        save: |world| {
            if !nvf_assets::data::oblivion_game() {
                return None;
            }
            serde_json::to_value(world.get_resource::<T>()?.save_payload()).ok()
        },
        load: |world, value| {
            if nvf_assets::data::oblivion_game() {
                if let (Some(mut state), Ok(payload)) = (
                    world.get_resource_mut::<T>(),
                    serde_json::from_value(value.clone()),
                ) {
                    state.restore_payload(payload);
                }
            }
        },
        remap: Some(|v: &mut Value, order| {
            if let Ok(mut payload) = serde_json::from_value::<AiPayload>(v.clone()) {
                payload.remap(order);
                if let Ok(mapped) = serde_json::to_value(payload) {
                    *v = mapped;
                }
            }
        }),
    }
}

pub(crate) fn reset_runtime(world: &mut World) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    use crate::{oblivion_combat::*, oblivion_magic::*};
    fn reset_res<T: Resource + Default>(world: &mut World) {
        if world.contains_resource::<T>() {
            world.insert_resource(T::default());
        }
    }
    reset_res::<OblivionCombatState>(world);
    reset_res::<OblivionActiveArrows>(world);
    reset_res::<OblivionMagicRuntime>(world);
    reset_res::<OblivionMagicActorEffects>(world);
    reset_res::<crate::navmesh::OblivionRuntimeNavCache>(world);
    crate::navmesh::clear_shared_nav_cache();
    if let Some(mut menu) = world.get_resource_mut::<crate::oblivion_menu::OblivionMenuState>() {
        menu.active_spell = None;
    }
}

#[test]
fn wave_h_ai_progress() {
    let mut payload: AiPayload = serde_json::from_str("{}").unwrap();
    assert_eq!(payload.completed_day, None, "legacy saves without completed_day deserialize cleanly");
    payload.bounty = 77;
    payload.completed_day = Some(42);
    payload.npcs.push(NpcProgress {
        id: 0x01000001,
        completed: vec![FormId(0x01000002)],
        count: 3,
        ..Default::default()
    });
    let bytes = serde_json::to_vec(&payload).unwrap();
    let mut cold: AiPayload = serde_json::from_slice(&bytes).unwrap();
    let saved = ["base", "mod"].map(|name| fnv_save::PluginEntry {
        name: name.into(),
        size: 1,
    });
    cold.remap(&PluginRemap::from_names(
        &saved,
        &["base".into(), "new".into(), "mod".into()],
    ));
    assert_eq!(cold.bounty, 77);
    assert_eq!(cold.completed_day, Some(42));
    assert_eq!(cold.npcs[0].id, 0x02000001);
    assert_eq!(cold.npcs[0].completed, [FormId(0x02000002)]);
    assert_eq!(cold.npcs[0].count, 3);
}
