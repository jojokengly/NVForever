use nvf_play::pipboy::data::codemod_test_support::{CELL, check_other_map, check_show_location};

/// #9044: the World Map Show Location opens centres on the quest's first target, its
/// marker drawn (the quest need not be the active one) and the highlight box on it; the
/// pointer that stood still keeps off the box until it moves. A quest with no target on
/// the map leaves the map where it was.
#[test]
fn show_location_centres_the_world_map_on_the_quests_target() {
    use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
    use fnv_codemod::owned_handles::HandleToken;
    use fnv_codemod::phase2c1::{
        ObjectiveState, ObjectiveTarget, Phase2c1Action, Phase2c1Command, Phase2c1Host, QuestSpec,
    };
    let bridge = crate::codemod_p2c1::Phase2c1Bridge::new();
    let owner = OwnerScope::new(
        SessionEpoch(1),
        "show-location",
        InstanceGeneration(1),
        TierKind::Gameplay,
    );
    let mut actions = Vec::new();
    for (n, key, target) in [
        (
            10,
            "active",
            ObjectiveTarget::WorldPos {
                worldspace: 1,
                position: [0.0, 3.0 * CELL, 0.0],
            },
        ),
        (
            11,
            "elsewhere",
            ObjectiveTarget::WorldPos {
                worldspace: 1,
                position: [CELL, 2.5 * CELL, 0.0],
            },
        ),
        (12, "nowhere", ObjectiveTarget::None),
    ] {
        let spec = QuestSpec {
            quest_key: key.into(),
            title: key.into(),
            description: String::new(),
            priority: 50,
            active: false,
        };
        actions.push(Phase2c1Action::Command(Phase2c1Command::RegisterQuest {
            owner: owner.clone(),
            token: HandleToken::new(n).unwrap(),
            spec,
        }));
        actions.push(Phase2c1Action::Command(
            Phase2c1Command::SetQuestObjective {
                owner: owner.clone(),
                quest_key: key.into(),
                obj_id: 1,
                text: key.into(),
                target,
                state: ObjectiveState::Active,
            },
        ));
    }
    bridge.apply_actions(&actions);
    let form = |key: &str| {
        bridge
            .quests_snapshot()
            .into_iter()
            .find(|q| q.quest_key == key)
            .unwrap()
            .form_id
    };
    let (active, elsewhere, nowhere) = (form("active"), form("elsewhere"), form("nowhere"));
    check_show_location(
        crate::hooks_impl::world_hooks_from_p2c1(bridge),
        active,
        elsewhere,
        nowhere,
    );
}

/// #9772: a quest target in a worldspace with another map is marked at the door out, and
/// the way there drawn whole at raw coordinates on the map shown: walks, and the jumps
/// through the doors. Show Location centres on that door. A target on this map has its
/// marker and line as before, and one no door leads to has neither.
#[test]
fn a_target_on_another_map_is_marked_at_the_door_out() {
    use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
    use fnv_codemod::owned_handles::HandleToken;
    use fnv_codemod::phase2c1::{
        ObjectiveState, ObjectiveTarget, Phase2c1Action, Phase2c1Command, Phase2c1Host, QuestSpec,
    };
    let bridge = crate::codemod_p2c1::Phase2c1Bridge::new();
    let owner = OwnerScope::new(
        SessionEpoch(1),
        "other-map",
        InstanceGeneration(1),
        TierKind::Gameplay,
    );
    let far = [1000.0, 7000.0, 0.0];
    let mut actions = Vec::new();
    for (n, key, world) in [(10, "here", 1), (11, "there", 2), (12, "no way", 3)] {
        let spec = QuestSpec {
            quest_key: key.into(),
            title: key.into(),
            description: String::new(),
            priority: 50,
            active: false,
        };
        let target = ObjectiveTarget::WorldPos {
            worldspace: world,
            position: far,
        };
        actions.push(Phase2c1Action::Command(Phase2c1Command::RegisterQuest {
            owner: owner.clone(),
            token: HandleToken::new(n).unwrap(),
            spec,
        }));
        actions.push(Phase2c1Action::Command(
            Phase2c1Command::SetQuestObjective {
                owner: owner.clone(),
                quest_key: key.into(),
                obj_id: 1,
                text: key.into(),
                target,
                state: ObjectiveState::Active,
            },
        ));
    }
    bridge.apply_actions(&actions);
    let form = |key: &str| {
        bridge
            .quests_snapshot()
            .into_iter()
            .find(|q| q.quest_key == key)
            .unwrap()
            .form_id
    };
    let (here, there, no_way) = (form("here"), form("there"), form("no way"));
    check_other_map(
        crate::hooks_impl::world_hooks_from_p2c1(bridge),
        here,
        there,
        no_way,
        far,
    );
}
