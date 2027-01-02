use super::*;

#[test]
fn only_the_latest_complete_override_set_reaches_the_rig() {
    let previous = Arc::new(HashMap::from([("idle.kf".into(), vec!["previous/idle.kf".into()])]));
    let stale = Arc::new(HashMap::from([("idle.kf".into(), vec!["stale/idle.kf".into()])]));
    let newest = Arc::new(HashMap::from([("idle.kf".into(), vec!["new/idle.kf".into()])]));
    let mut view = PlayerOverrides {
        paths: vec!["stale/idle.kf".into()],
        active: previous.clone(),
        pending: Some(stale),
        asked: None,
    };
    view.activate_ready(|_| false);
    assert!(Arc::ptr_eq(&view.active, &previous));

    view.paths = vec!["new/idle.kf".into(), "new/walk.kf".into()];
    view.pending = Some(newest.clone());
    view.activate_ready(|path| path.ends_with("idle.kf"));
    assert!(Arc::ptr_eq(&view.active, &previous));
    view.activate_ready(|_| true);
    assert!(Arc::ptr_eq(&view.active, &newest));
    assert!(view.pending.is_none());
}

#[test]
fn files_are_read_ahead_a_few_at_once_and_after_the_set_in_use() {
    let mut ahead = AheadReads::default();
    assert!(ahead.renew(Some((0..AHEAD_AT_ONCE + 3).map(|i| format!("{i}.kf")).collect())));
    assert!(ahead.next(true, |_| false).is_empty(), "the set in use waits for its own");
    let first = ahead.next(false, |_| false);
    assert_eq!((first.len(), first[0].as_str()), (AHEAD_AT_ONCE, "0.kf"));
    assert!(ahead.next(false, |_| false).is_empty(), "none of them is in");
    assert_eq!(ahead.next(false, |p| p == "0.kf" || p == "1.kf"), ["8.kf", "9.kf"]);
    assert_eq!(ahead.next(false, |_| true), ["10.kf"]);
    assert!(ahead.next(false, |_| true).is_empty());
}

#[test]
fn an_empty_list_ends_the_last_one() {
    let mut ahead = AheadReads::default();
    ahead.renew(Some((0..20).map(|i| format!("{i}.kf")).collect()));
    assert_eq!(ahead.next(false, |_| true).len(), AHEAD_AT_ONCE);
    assert!(!ahead.renew(None), "nothing new: it goes on");
    assert_eq!(ahead.next(false, |_| true).len(), AHEAD_AT_ONCE);
    assert!(ahead.renew(Some(Vec::new())));
    assert!(ahead.next(false, |_| true).is_empty());
}
