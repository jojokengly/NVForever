//! #9728: a Code Mod companion keeps the regular companion wheel. E opens the wheel even
//! when a programmatic dialogue root is registered for the companion, and the wheel's Talk
//! opens that root instead of the authored GREETING topic. An ordinary NPC with a dialogue
//! root still opens it on E.
use super::*;
use crate::codemod_hooks::{ActivatorPromptView, CodemodDialogueHooks, DialogueHooks};
use fnv_phys::HitVolume;
use std::sync::{Arc, Mutex};

const GREETING: &str = "Hello from the mod";

struct MockDialogueRoot {
    actor_ref: u32,
    opened: Mutex<Option<(String, String, String)>>,
}

impl MockDialogueRoot {
    fn new(actor_ref: u32) -> Arc<Self> {
        Arc::new(Self {
            actor_ref,
            opened: Mutex::new(None),
        })
    }
}

impl DialogueHooks for MockDialogueRoot {
    fn activator_prompt(&self, _: u32, _: Option<u32>) -> Option<ActivatorPromptView> {
        None
    }
    fn resolve_bridge_ref(&self, world_ref: u32) -> u32 {
        world_ref
    }
    fn resolve_world_ref(&self, raw_ref: u32) -> u32 {
        raw_ref
    }
    fn try_open_dialogue(
        &self,
        _rt: &mut crate::script::Runtime,
        _sim: &mut crate::sim::SimState,
        actor_ref: FormId,
        _actor_base: Option<u32>,
        speaker_name: &str,
    ) -> bool {
        if actor_ref.0 != self.actor_ref {
            return false;
        }
        *self.opened.lock().unwrap() = Some((
            "root".into(),
            GREETING.into(),
            speaker_name.to_owned(),
        ));
        true
    }
    fn export_runtime_forms_section(&self) -> Option<fnv_save::RuntimeFormsSection> {
        None
    }
}

/// A living actor's hit capsule of `form_id` standing at `x` on the view line (front at
/// x - 20).
fn actor_at(app: &mut App, form_id: u32, x: f32) {
    let v = HitVolume { feet: [x, 0.0, 0.0], radius: 20.0, height: 130.0, dead: false };
    app.world_mut().resource_mut::<PhysState>().world.set_actor_volume(form_id, v);
}

/// The scripts running in `app`, with `NPC_REF` the player's teammate.
fn npc_ref_is_a_teammate(app: &mut App) {
    let mut script = crate::script::ScriptState::over_no_plugins();
    script.rt.as_mut().unwrap().game.extra.entry(FormId(NPC_REF)).or_default().teammate = true;
    app.insert_resource(script);
}

#[test]
fn e_on_a_code_mod_companion_opens_the_wheel_not_its_dialogue_root() {
    let mut app = scene(&[]);
    npc_ref_is_a_teammate(&mut app);
    let mock = MockDialogueRoot::new(NPC_REF);
    app.insert_resource(CodemodDialogueHooks(mock.clone()));
    actor_at(&mut app, NPC_REF, 120.0);
    app.update();
    press_e(&mut app);
    let script = app.world().resource::<crate::script::ScriptState>();
    let game = &script.rt.as_ref().unwrap().game;
    assert_eq!(game.companions.wheel, Some(FormId(NPC_REF)), "E opens the companion wheel");
    assert!(game.dialogue.is_none(), "no authored conversation starts");
    assert!(
        mock.opened.lock().unwrap().is_none(),
        "the dialogue root waits for the wheel's Talk"
    );
}

#[test]
fn an_ordinary_npcs_dialogue_root_still_opens_on_e() {
    let mut app = scene(&[]);
    app.insert_resource(crate::script::ScriptState::over_no_plugins());
    let mock = MockDialogueRoot::new(NPC_REF);
    app.insert_resource(CodemodDialogueHooks(mock.clone()));
    actor_at(&mut app, NPC_REF, 120.0);
    app.update();
    press_e(&mut app);
    let active = mock.opened.lock().unwrap().clone().expect("the Code Mod dialogue root opens");
    assert_eq!(active.0, "root");
    assert_eq!(active.1, GREETING);
    assert_eq!(active.2, "Rick Lancer");
    let script = app.world().resource::<crate::script::ScriptState>();
    assert_eq!(script.rt.as_ref().unwrap().game.companions.wheel, None, "no companion wheel for an ordinary NPC");
}
