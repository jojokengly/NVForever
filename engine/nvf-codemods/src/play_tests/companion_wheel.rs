use bevy::prelude::*;
use fnv_game::companion_wheel::Command;
use fnv_sim::FormId;
use nvf_play::{
    PlayState,
    companion_wheel::{WheelInput, WheelScreen},
    script::ScriptState,
};

/// A wheel open on a teammate whose Code Mod registered a programmatic dialogue root
/// for it: the fixture shared by the two tests below (#9728).
fn teammate_wheel_app() -> App {
    use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
    use fnv_codemod::owned_handles::HandleToken;
    use fnv_codemod::phase2c::{
        DialogueChoice, DialogueTarget, Phase2cAction, Phase2cCommand, Phase2cHost,
    };
    const COMPANION: u32 = 0x7701;
    let bridge = crate::codemod_p2c::Phase2cBridge::default();
    bridge.apply_actions(&[Phase2cAction::Command(
        Phase2cCommand::RegisterDialogueRoot {
            owner: OwnerScope::new(
                SessionEpoch(1),
                "test-mod".to_owned(),
                InstanceGeneration(1),
                TierKind::Gameplay,
            ),
            token: HandleToken::new(1).unwrap(),
            target: DialogueTarget::ActorRef(COMPANION),
            node_id: "root".into(),
            greeting: "Hello from the mod".into(),
            choices: vec![DialogueChoice {
                id: "bye".into(),
                text: "Bye".into(),
                check: None,
                goodbye: true,
            }],
        },
    )]);
    let hooks = nvf_play::codemod_hooks::CodemodDialogueHooks(std::sync::Arc::new(bridge.clone()));
    let mut app = nvf_play::companion_wheel::codemod_test_support::teammate_wheel_app(hooks);
    app.insert_resource(bridge);
    app
}

#[test]
fn talk_on_a_teammates_wheel_opens_its_code_mod_dialogue_root() {
    let mut app = teammate_wheel_app();
    app.world_mut()
        .resource_mut::<bevy::ecs::message::Messages<WheelInput>>()
        .write(WheelInput::Use(Command::Talk));
    app.update();
    let bridge = app.world().resource::<crate::codemod_p2c::Phase2cBridge>();
    let active = bridge
        .active_dialogue()
        .expect("Talk opens the Code Mod dialogue root");
    assert_eq!(active.node_id, "root");
    assert_eq!(active.line_text.as_deref(), Some("Hello from the mod"));
    assert_eq!(active.speaker_name, "Test Companion");
    assert_eq!(active.choices.len(), 1);
    assert!(
        active.choices[0].goodbye,
        "a choice without a check is offered"
    );
    assert!(
        app.world().resource::<WheelScreen>().0.is_none(),
        "the wheel closes for the dialogue"
    );
    assert!(matches!(
        app.world().resource::<NextState<PlayState>>(),
        NextState::Pending(PlayState::Playing)
    ));
    let script = app.world().resource::<ScriptState>();
    let game = &script.rt.as_ref().unwrap().game;
    assert!(
        game.dialogue.is_none(),
        "no authored GREETING conversation starts"
    );
    assert_eq!(game.companions.wheel, None);
}

#[test]
fn a_wheels_other_commands_stay_the_authored_ones_with_a_root_registered() {
    let mut app = teammate_wheel_app();
    app.world_mut()
        .resource_mut::<bevy::ecs::message::Messages<WheelInput>>()
        .write(WheelInput::Use(Command::BackUp));
    app.update();
    assert!(
        app.world()
            .resource::<crate::codemod_p2c::Phase2cBridge>()
            .active_dialogue()
            .is_none(),
        "Back Up is not Talk"
    );
    let script = app.world().resource::<ScriptState>();
    let game = &script.rt.as_ref().unwrap().game;
    assert!(
        game.companions.back_ups.contains_key(&FormId(0x7701)),
        "the authored Back Up command ran"
    );
    assert!(
        app.world().resource::<WheelScreen>().0.is_some(),
        "the wheel stays open as before"
    );
}
