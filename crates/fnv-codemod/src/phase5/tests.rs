use super::*;
use crate::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
fn owner(id: &str, g: u64) -> OwnerScope {
    OwnerScope::new(
        SessionEpoch(1),
        id,
        InstanceGeneration(g),
        TierKind::Gameplay,
    )
}
fn model(id: u64, scoped: bool) -> Model {
    Model {
        root: id,
        reference: 20,
        scoped,
        optic: scoped.then_some(123),
        nodes: vec![Node {
            entity: 123,
            mesh: true,
            ..Default::default()
        }],
        ..Default::default()
    }
}
#[test]
fn generation_and_mount_changes_revoke_both_pose_and_binding() {
    let scene = Scene::default();
    let a = owner("a", 1);
    let b = owner("a", 2);
    let h = HandleToken::new(3).unwrap();
    let bind = Command::Bind(Binding {
        owner: a.clone(),
        camera: h,
        model: 42,
        node: 123,
        kind: BindingKind::Optic,
        offset: [0.; 3],
        priority: 0,
    });
    scene.apply(&a, &Command::Watch(20, true));
    scene.publish(vec![model(42, false)]);
    scene.apply(&a, &bind);
    assert!(scene.bindings().is_empty());
    scene.publish(vec![model(42, true)]);
    scene.apply(&a, &bind);
    scene.set_status(&a, h, BindingKind::Optic, true);
    assert!(scene.bound(&a, h, BindingKind::Optic));
    assert!(scene.snapshot(&b, 42).is_err());
    scene.release(&b, h);
    assert_eq!(scene.bindings().len(), 1);
    scene.publish(vec![model(43, true)]);
    assert!(scene.snapshot(&a, 42).is_err());
    assert!(!scene.bound(&a, h, BindingKind::Optic));
    assert!(scene.bindings().is_empty());
    scene.retire(&a);
    assert!(!scene.active());
}
#[test]
fn ray_nearest_surface_and_invalid_directions() {
    let mut m = model(5, true);
    for z in [4., 2.] {
        m.geometry.push(Geometry {
            entity: 123,
            local: Arc::from([[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]]]),
            transform: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., z]],
        });
    }
    let hit = m
        .raycast([0.2, 0.2, 0.], [0., 0., 10.], 5.)
        .unwrap()
        .unwrap();
    assert_eq!(hit, (123, 2., [0.2, 0.2, 2.], [0., 0., 1.]));
    assert!(m.raycast([0.; 3], [0.; 3], 1.).is_err());
    assert!(m.raycast([f32::NAN; 3], [1.; 3], 1.).is_err());
    assert!(m.raycast([0.; 3], [0., 0., 1.], 1.).unwrap().is_none());
}
#[test]
fn point_resolution_and_preview_are_reversible() {
    let s = Scene::default();
    let a = owner("a", 1);
    let b = owner("b", 1);
    let point = |r| Attachment {
        pos: [0.; 3],
        forward: [1., 0., 0.],
        up: [0., 1., 0.],
        radius: r,
    };
    assert!(key("../outside", "bad").is_err());
    assert!(point(f32::NAN).validate().is_err());
    let (asset, name) = key("Meshes/Weapons/Hand.nif", "Optic").unwrap();
    for (owner, r) in [(&a, 1.), (&b, 2.)] {
        s.apply(
            owner,
            &Command::Define(asset.clone(), name.clone(), Some(point(r))),
        );
    }
    let get = || s.definition("weapons\\hand.nif", "optic");
    assert_eq!(get(), Some(point(2.)));
    s.set_inspecting(true);
    s.preview(&asset, &name, Some(point(3.))).unwrap();
    assert_eq!(get(), Some(point(3.)));
    s.set_inspecting(false);
    assert_eq!(get(), Some(point(2.)));
    s.retire(&b);
    assert_eq!(get(), Some(point(1.)));
    s.retire(&a);
    assert_eq!(get(), None);
}
#[test]
fn watch_and_ray_limits_reset_at_correct_boundaries() {
    let s = Scene::default();
    let a = owner("a", 1);
    for r in 1..=MAX_WATCH as u32 {
        s.apply(&a, &Command::Watch(r, true));
    }
    assert!(s.watch(&a, 20).is_err());
    s.apply(&a, &Command::Watch(1, false));
    assert_eq!(s.watch(&a, 20), Ok(true));
    for _ in 0..8 {
        s.ray_budget(&a).unwrap();
    }
    assert!(s.ray_budget(&a).is_err());
    s.publish(vec![]);
    s.ray_budget(&a).unwrap();
}

#[test]
fn preflight_counts_staged_points_and_other_owners_separately() {
    let s = Scene::default();
    let a = owner("a", 1);
    let b = owner("b", 1);
    let def = |n: usize| {
        Command::Define(
            "test.nif".into(),
            format!("point{n}"),
            Some(Attachment {
                pos: [0.; 3],
                forward: [1., 0., 0.],
                up: [0., 1., 0.],
                radius: 1.,
            }),
        )
    };
    let staged: Vec<_> = (0..MAX_POINTS).map(def).collect();
    assert!(s.preflight(&a, staged.iter(), &def(MAX_POINTS)).is_err());
    assert!(s.preflight(&a, staged.iter(), &def(0)).is_ok());
    for c in &staged {
        s.apply(&a, c);
    }
    assert!(s.preflight(&b, std::iter::empty(), &def(0)).is_ok());
    s.retire(&a);
    assert!(s
        .preflight(&a, std::iter::empty(), &def(MAX_POINTS))
        .is_ok());
}
