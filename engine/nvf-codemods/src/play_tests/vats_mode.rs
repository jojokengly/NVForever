use crate::hooks_impl::combat_hooks_from_p4b;
use nvf_play::vats_mode::codemod_test_support::{check_actor, check_objects};

#[test]
fn code_mod_hit_chance_uses_the_live_vats_chance() {
    use crate::codemods::m3b_tests::{load_hooks, sim};
    nvf_play::vats_mode::codemod_test_support::check_vats_mode(sim(), load_hooks);
}

#[test]
fn custom_weakpoint_preview_to_queued_spot_and_resolution() {
    use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
    use fnv_codemod::owned_handles::HandleToken;
    use fnv_codemod::phase4b::{EventV04, Phase4bCommand, Phase4bHost, VatsPartSpec, VatsTarget};

    const ACTOR: u32 = 0x0010_0042;
    let bridge = crate::codemod_p4b::Phase4bBridge::new();
    let owner = OwnerScope::new(
        SessionEpoch(1),
        "vats-e2e-mod",
        InstanceGeneration(1),
        TierKind::Gameplay,
    );
    let tok = HandleToken::new(777).unwrap();
    bridge
        .execute(Phase4bCommand::RegisterVatsPart {
            owner,
            token: tok,
            target: VatsTarget::ActorRef(ACTOR),
            spec: VatsPartSpec {
                part_id: "core_reactor".into(),
                display_name: "Core Reactor".into(),
                bone_or_node: "Spine2".into(),
                local_offset: [0.0, 0.0, 20.0],
                hit_radius: 12.0,
                hit_chance_mod: -10.0,
                damage_mult: 3.0,
                max_hp: 50.0,
                destructible: true,
            },
        })
        .unwrap();

    check_actor(combat_hooks_from_p4b(bridge.clone()), ACTOR, tok.get());
    let events = bridge.drain_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EventV04::VatsPartHit { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, EventV04::VatsPartDestroyed { .. }))
    );
}

#[test]
fn distinct_vehicle_and_rig_ref_ids_preview_queue_and_resolve_object_impacts() {
    use fnv_codemod::modifiers::{InstanceGeneration, OwnerScope, SessionEpoch, TierKind};
    use fnv_codemod::owned_handles::HandleToken;
    use fnv_codemod::phase4b::{EventV04, Phase4bCommand, Phase4bHost, VatsPartSpec, VatsTarget};

    const VEHICLE_REF: u32 = 0x0001_2345;
    const RIG_REF: u32 = 0x0001_2346;
    let vehicle_handle = HandleToken::new(99).unwrap();
    let rig_handle = HandleToken::new(107).unwrap();
    let veh_wp = HandleToken::new(920).unwrap();
    let rig_wp = HandleToken::new(921).unwrap();

    let bridge = crate::codemod_p4b::Phase4bBridge::new();
    let owner = OwnerScope::new(
        SessionEpoch(1),
        "veh-rig-e2e-mod",
        InstanceGeneration(1),
        TierKind::Gameplay,
    );
    // Bind distinct world-reference FormIDs to distinct Vehicle/Rig HandleTokens.
    bridge.bind_vehicle_ref(vehicle_handle, VEHICLE_REF);
    bridge.bind_rig_ref(rig_handle, RIG_REF);
    assert_eq!(
        bridge.vehicle_token_for_ref(99),
        None,
        "raw HandleToken must never alias as FormId"
    );
    assert_eq!(
        bridge.vehicle_token_for_ref(VEHICLE_REF),
        Some(vehicle_handle)
    );
    assert_eq!(bridge.rig_token_for_ref(RIG_REF), Some(rig_handle));

    bridge
        .execute(Phase4bCommand::RegisterVatsPart {
            owner: owner.clone(),
            token: veh_wp,
            target: VatsTarget::Vehicle(vehicle_handle),
            spec: VatsPartSpec {
                part_id: "axle".into(),
                display_name: "Front Axle".into(),
                bone_or_node: "Axle_F".into(),
                local_offset: [0.0, 0.0, 10.0],
                hit_radius: 18.0,
                hit_chance_mod: 0.0,
                damage_mult: 2.5,
                max_hp: 40.0,
                destructible: true,
            },
        })
        .unwrap();
    bridge
        .execute(Phase4bCommand::RegisterVatsPart {
            owner,
            token: rig_wp,
            target: VatsTarget::Rig(rig_handle),
            spec: VatsPartSpec {
                part_id: "core".into(),
                display_name: "Power Core".into(),
                bone_or_node: "Spine".into(),
                local_offset: [0.0, 0.0, 15.0],
                hit_radius: 14.0,
                hit_chance_mod: 0.0,
                damage_mult: 4.0,
                max_hp: 30.0,
                destructible: true,
            },
        })
        .unwrap();

    check_objects(
        combat_hooks_from_p4b(bridge.clone()),
        VEHICLE_REF,
        RIG_REF,
        veh_wp.get(),
        rig_wp.get(),
        || {
            let evs0 = bridge.drain_events();
            assert!(
                evs0.iter()
                    .any(|e| matches!(e, EventV04::VatsPartHit { .. }))
            );
            assert!(
                evs0.iter()
                    .any(|e| matches!(e, EventV04::VatsPartDestroyed { .. }))
            );
        },
    );
    let evs1 = bridge.drain_events();
    assert!(
        evs1.iter()
            .any(|e| matches!(e, EventV04::VatsPartHit { .. }))
    );
    assert!(
        evs1.iter()
            .any(|e| matches!(e, EventV04::VatsPartDestroyed { .. }))
    );
}
