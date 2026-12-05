use super::*;
use crate::MemSource;

#[test]
fn incremental_update_and_value_gen_track_real_changes_only() {
    let xml = r#"<menu name="M">
      <rect name="A"><user0>10</user0><user1><copy src="me()" trait="user0"/><add>5</add></user1></rect>
      <rect name="B"><user0><copy src="sibling(A)" trait="user1"/><mul>2</mul></user0><string>hello</string></rect>
    </menu>"#;
    let src = MemSource::default().with("m.xml", xml);
    let mut ui = Ui::new();
    let _menu = ui.load_menu(&src, "m.xml").unwrap();
    ui.update();
    assert_eq!(ui.get_float("M/A/user1"), Some(15.0));
    assert_eq!(ui.get_float("M/B/user0"), Some(30.0));

    assert!(ui.set_float("M/A/user0", 20.0));
    ui.update();
    assert_eq!(ui.get_float("M/A/user1"), Some(25.0));
    assert_eq!(ui.get_float("M/B/user0"), Some(50.0));
    assert!(ui.dirty_exprs.is_empty());

    // No-op writes leave value_gen unchanged.
    let vgen_before = ui.value_gen();
    assert!(ui.set_float("M/A/user0", 20.0));
    assert!(ui.set_string("M/B/string", "hello"));
    assert_eq!(ui.value_gen(), vgen_before);
    assert_eq!(ui.update(), 0);

    // Incremental update propagates A/user0 -> A/user1 -> B/user0 without full scan.
    ui.evaluations = 0;
    assert!(ui.set_float("M/A/user0", 100.0));
    assert!(ui.value_gen() > vgen_before);
    let changed = ui.update();
    assert_eq!(changed, 2);
    assert_eq!(ui.evaluations, 2);
    assert_eq!(ui.get_float("M/A/user1"), Some(105.0));
    assert_eq!(ui.get_float("M/B/user0"), Some(210.0));
}

#[test]
fn trait_path_cache_rejects_unloaded_tiles_and_keeps_missing_visible_semantics() {
    let xml = r#"<menu name="M"><rect name="Box"><x>1</x></rect></menu>"#;
    let src = MemSource::default().with("m.xml", xml);
    let mut ui = Ui::new();
    let menu = ui.load_menu(&src, "m.xml").unwrap();
    ui.update();

    // An implicit default for scripts does not add a slot to the authored tile.
    assert_eq!(ui.get_float("M/Box/visible"), None);
    assert!(!ui.set_float("M/Box/visible", 0.0));

    // Cached path lookup works and invalidates when tile is unloaded.
    assert!(ui.set_float("M/Box/x", 42.0));
    assert_eq!(ui.get_float("M/Box/x"), Some(42.0));
    assert!(!ui.trait_path_cache_last.slots.is_empty());

    let box_id = ui.find_tile("M/Box").unwrap();
    ui.unload_tile(box_id);
    assert_eq!(ui.cached_trait_path("M/Box/x", Count::FromLast), None);
    assert_eq!(ui.get_float("M/Box/x"), None);
    assert_eq!(ui.missing_visibility_target("M/Box/visible", Count::FromLast), None);
    assert!(ui.is_live(menu));
}

#[test]
fn authored_and_cloned_visibility_targets_require_unique_complete_paths() {
    let src = MemSource::default().with("menu.xml", r#"
        <menu name="M">
            <rect name="Row"/><rect name="Row"><image name="Icon"/></rect>
            <rect name="Row:Label"/>
            <rect name="Hidden"><visible>&false;</visible></rect>
            <template name="QuestRow"><rect name="Quest"/></template>
        </menu>
    "#);
    let mut ui = Ui::new();
    ui.load_menu(&src, "menu.xml").unwrap();
    let target = |ui: &Ui, path: &str| ui.missing_visibility_target(path, Count::FromLast);
    for path in ["M/Row/visible", "M/*/visible", "M/Hidden/visible", "M/QuestRow/visible", "strings()/visible"] {
        assert_eq!(target(&ui, path), None, "{path}");
    }
    for path in ["M/Row:0", "M/Row:1", "M/Row:Label", "M/*/Icon"] {
        assert_eq!(target(&ui, &format!("{path}/Visible")), ui.find_tile(path));
        assert!(ui.find_tile(path).is_some(), "{path}");
    }
    assert_eq!(target(&ui, "M/Quest/visible"), None);
    let quest = ui.add_from_template(&src, "M", "QuestRow", None).unwrap();
    assert_eq!(target(&ui, "M/Quest/visible"), Some(quest));
    assert_eq!(ui.get_float("M/Quest/visible"), None);
}

#[test]
fn set_trait_expr_invalidates_incremental_dependents_and_reevaluates() {
    let xml = r#"<menu name="M">
      <rect name="A"><user0>10</user0><user1><copy src="me()" trait="user0"/><add>5</add></user1></rect>
      <rect name="B"><user0><copy src="sibling(A)" trait="user1"/><mul>2</mul></user0></rect>
    </menu>"#;
    let src = MemSource::default().with("m.xml", xml);
    let mut ui = Ui::new();
    let _menu = ui.load_menu(&src, "m.xml").unwrap();
    ui.update();
    ui.update();
    assert!(ui.set_float("M/A/user0", 20.0));
    ui.update();
    assert!(ui.dirty_exprs.is_empty());

    let a_id = ui.find_tile("M/A").unwrap();
    ui.set_trait_expr(
        a_id,
        "user1",
        vec![
            crate::expr::Op {
                kind: crate::expr::OpKind::Copy,
                arg: crate::expr::Arg::Const(crate::Value::Num(70.0)),
            },
            crate::expr::Op {
                kind: crate::expr::OpKind::Add,
                arg: crate::expr::Arg::Const(crate::Value::Num(32.0)),
            },
        ],
    );
    assert!(!ui.dirty_exprs.is_empty());
    ui.update();
    assert_eq!(ui.get_float("M/A/user1"), Some(102.0));
    assert_eq!(ui.get_float("M/B/user0"), Some(204.0));
}


#[test]
fn cached_reads_match_the_path_walk_through_dupes_trait_edits_and_slot_reuse() {
    let src = MemSource::default().with("m.xml", r#"<menu name="M">
      <rect name="Branch"><text name="Leaf"><y>1</y></text></rect>
      <rect name="Branch"><text name="Leaf"><x>2</x><string>Second</string></text></rect>
      <rect name="Branch"><text name="Leaf"><x>3</x><string>Last</string></text></rect>
    </menu>"#);
    let mut ui = Ui::new();
    let root = ui.load_menu(&src, "m.xml").unwrap();
    let duplicate = ui.new_tile("menu", "m", None, Origin::Injected);
    ui.roots.push(duplicate);
    ui.set_trait(duplicate, "only_on_duplicate", Value::Num(99.0));
    let earlier = ui.find_tile("M/Branch/Leaf").unwrap();
    let paths = [
        "", "/", "m", "M/only_on_duplicate", "M/Branch/Leaf", "M/Branch/Leaf/x",
        "m//BRANCH\\Leaf///X", "M/*/*/string", "M/Branch:0/Leaf/X", "M/Branch:1/Leaf/x",
        "M/*:2/Leaf/x", "M/*:3/Leaf/x", "M/Branch:99/Leaf/x", "M/Branch/Leaf/string",
        "M/Branch/Leaf/Miss", "M/Branch/Leaf/_動",
    ];
    let compare = |ui: &mut Ui| {
        for count in [Count::FromFirst, Count::FromLast] {
            for path in paths {
                let slot = ui.find_trait_counted_uncached(path, count);
                let value = slot.map(|(t, k)| ui.tile(t).traits[k].value.clone());
                assert_eq!(ui.get_counted_cached(path, count).cloned(), value, "{path} {count:?}");
                assert_eq!(ui.cached_trait_path(path, count), Some(slot), "{path} {count:?}");
                assert_eq!(ui.find_trait_counted(path, count), slot, "{path} {count:?}");
            }
        }
    };
    compare(&mut ui);
    assert_eq!(ui.get_float_cached("M/Branch/Leaf/x"), Some(2.0));
    assert_eq!(ui.get_float_cached("M/Branch:0/Leaf/x"), Some(3.0));
    assert!(ui.get_counted_cached("M/Branch:1/Leaf/x", Count::FromFirst).is_none());
    assert_eq!(ui.get_counted_cached("M/Branch:1/Leaf/x", Count::FromLast).map(Value::num), Some(2.0));

    for (name, value) in [("x", 11.0), ("Miss", 21.0), ("_動", 31.0)] {
        ui.set_trait(earlier, name, Value::Num(value));
        compare(&mut ui);
    }
    assert_eq!(ui.get_float_cached("M/Branch/Leaf/x"), Some(11.0));
    assert!(ui.remove_trait(earlier, "y")); // Compacts the cached x slot.
    compare(&mut ui);
    ui.set_trait_expr(earlier, "x", vec![crate::expr::Op {
        kind: crate::expr::OpKind::Copy,
        arg: crate::expr::Arg::Const(Value::Num(42.0)),
    }]);
    ui.update();
    assert_eq!(ui.get_float_cached("M/Branch/Leaf/x"), Some(42.0));
    ui.unload_tile(earlier);
    assert!(ui.inject_text(&src, "M/Branch", "<text name=\"Leaf\"><x>17</x></text>"));
    let replacement = ui.find_tile("M/Branch/Leaf").unwrap();
    assert_ne!(earlier, replacement);
    assert!(!ui.is_live(earlier));
    compare(&mut ui);

    ui.unload_tile(root);
    assert_eq!(ui.get_float_cached("M/only_on_duplicate"), Some(99.0));
}

#[test]
fn saturated_path_caches_admit_new_hits_and_misses_in_both_count_modes() {
    let src = MemSource::default().with("m.xml", "<menu name=\"M\"><x>7</x></menu>");
    let mut ui = Ui::new();
    ui.load_menu(&src, "m.xml").unwrap();
    for count in [Count::FromFirst, Count::FromLast] {
        for i in 0..TraitPathCache::CAPACITY {
            assert!(ui.get_counted_cached(&format!("M/absent{i}"), count).is_none());
        }
        assert_eq!(ui.get_counted_cached("M/x", count).map(Value::num), Some(7.0));
        assert!(ui.get_counted_cached("M/new_miss", count).is_none());
        assert!(matches!(ui.cached_trait_path("M/x", count), Some(Some(_))));
        assert_eq!(ui.cached_trait_path("M/new_miss", count), Some(None));
        assert_eq!(ui.cached_trait_path("M/absent0", count), None);
    }
    assert_eq!(ui.trait_path_cache_first.slots.len(), TraitPathCache::CAPACITY);
    assert_eq!(ui.trait_path_cache_last.slots.len(), TraitPathCache::CAPACITY);
}

#[test]
fn prehashed_walk_checks_the_full_trait_name_after_a_hash_match() {
    let mut ui = Ui::new();
    let root = ui.new_tile("menu", "M", None, Origin::Code);
    ui.roots.push(root);
    ui.set_trait(root, "_first", Value::Num(1.0));
    ui.set_trait(root, "_wanted", Value::Num(2.0));
    let first = ui.tile(root).trait_index("_first").unwrap();
    ui.tiles[root.index as usize].trait_hashes[first] = trait_key("_wanted");
    assert_eq!(ui.get_float_cached("M/_WANTED"), Some(2.0));
}

#[test]
fn injections_preserve_unrelated_paths_and_update_affected_paths_immediately() {
    let src = MemSource::default()
        .with("hud.xml", r#"<menu name="HUD"><rect name="Prefab"><text name="Item"><x>1</x></text></rect><text name="Label"><string>old</string></text></menu>"#)
        .with("other.xml", r#"<menu name="Other"><rect name="Row"/><rect name="Row"><x>7</x></rect></menu>"#);
    let mut ui = Ui::new();
    ui.load_menu(&src, "hud.xml").unwrap();
    ui.load_menu(&src, "other.xml").unwrap();

    let first = "HUD/Prefab/Item/x";
    let last = "HUD/Prefab/Item:0/x";
    let miss = "HUD/Prefab/Item:1/x";
    let unrelated = ["HUD/Label/string", "Other/Row/x", "Other/Row:0/missing", "Missing/Row/x"];
    for count in [Count::FromLast, Count::FromFirst] {
        assert_eq!(ui.get_counted_cached(first, count).map(Value::num), Some(1.0));
        assert_eq!(ui.get_counted_cached(last, count).map(Value::num), Some(1.0));
        assert_eq!(ui.get_counted_cached(miss, count), None);
        for path in unrelated {
            ui.get_counted_cached(path, count);
        }
    }

    assert!(ui.inject_text(&src, "HUD/Prefab", r#"<text name="Item"><x>2</x></text>"#));
    for count in [Count::FromLast, Count::FromFirst] {
        let walks = ui.trait_path_walks.load(Ordering::Relaxed);
        for path in unrelated {
            ui.get_counted_cached(path, count);
        }
        assert_eq!(ui.get_counted_cached(first, count).map(Value::num), Some(1.0));
        assert_eq!(ui.trait_path_walks.load(Ordering::Relaxed), walks);
        assert_eq!(ui.get_counted_cached(last, count).map(Value::num), Some(2.0));
        assert_eq!(ui.get_counted_cached(miss, count).map(Value::num), Some(1.0));
    }

    assert!(ui.set_float(last, 3.0));
    assert_eq!(ui.get_float_cached(last), Some(3.0));
    assert!(ui.set_string("HUD/Label/string", "new"));
    assert_eq!(ui.get_counted_cached("HUD/Label/string", Count::FromLast), Some(&Value::Str("new".into())));
}

#[test]
fn trait_buckets_verify_names_even_when_short_keys_collide() {
    let mut ui = Ui::new();
    let root = ui.screen();
    ui.set_trait(root, "_AT@", Value::Num(1.0));
    ui.set_trait(root, "_at`", Value::Num(2.0));
    for i in 0..32 {
        ui.set_trait(root, &format!("user{i}"), Value::Num(3.0));
    }
    assert_eq!(trait_key("_AT@"), trait_key("_at`"));
    assert_eq!(ui.get_float_cached("screen()/_at@"), Some(1.0));
    assert_eq!(ui.get_float_cached("screen()/_AT`"), Some(2.0));
    assert!(ui.remove_trait(root, "_AT@"));
    assert_eq!(ui.get_float_cached("screen()/_at@"), None);
    assert_eq!(ui.get_float_cached("screen()/_AT`"), Some(2.0));
}

#[test]
fn trait_walk_accepts_deep_paths_with_mixed_separators_and_whitespace() {
    let mut ui = Ui::new();
    let mut root = ui.screen();
    for _ in 0..24 {
        root = ui.new_tile("rect", "Depth", Some(root), Origin::Code);
    }
    ui.set_trait(root, "_動", Value::Num(9.0));
    let relative = format!("{} _動 /\u{2003}\\", " Depth \\//\u{2003}/".repeat(24));
    let absolute = format!("/ SCREEN() / {relative}");
    assert_eq!(ui.find_trait_in(ui.screen(), &relative), Some((root, 0)));
    assert_eq!(ui.get_float_cached(&absolute), Some(9.0));
}

#[test]
fn trait_path_cache_tracks_leaf_revisions_and_ambiguous_earlier_siblings() {
    let source = MemSource::default().with("m.xml", r#"<menu name="M">
        <rect name="Only"><z>1</z><x>7</x></rect>
        <rect name="Other"/>
        <rect name="Branch"><text name="Leaf"/></rect>
        <rect name="Branch"><text name="Leaf"><x>9</x></text></rect>
    </menu>"#);
    let mut ui = Ui::new();
    ui.load_menu(&source, "m.xml").unwrap();
    let only = ui.find_tile("M/Only").unwrap();
    let other = ui.find_tile("M/Other").unwrap();
    let earlier = ui.find_tile("M/Branch/Leaf").unwrap();
    let unique = "M/Only/x";
    let duplicate = "M/Branch/Leaf/x";
    let wildcard = "M/*/Leaf/x";
    let fixed = "M/*:0/Leaf/x";
    let miss = "M/Other/x";
    let paths = [unique, duplicate, wildcard, fixed, miss];
    let counts = [Count::FromLast, Count::FromFirst];
    let prime = |ui: &mut Ui| {
        for count in counts {
            for path in paths {
                let expected = ui.find_trait_counted_uncached(path, count);
                assert_eq!(ui.find_trait_counted_cached(path, count), expected, "{path} {count:?}");
            }
        }
    };
    prime(&mut ui);

    for add in [true, false] {
        if add {
            ui.set_trait(other, "x", Value::Num(16.0));
        } else {
            assert!(ui.remove_trait(other, "x"));
        }
        for count in counts {
            // A populated, valid entry is the fast return before any uncached walk.
            for path in [unique, fixed] {
                let expected = ui.find_trait_counted_uncached(path, count);
                let walks = ui.trait_path_walks.load(Ordering::Relaxed);
                assert_eq!(ui.find_trait_counted_cached(path, count), expected);
                assert_eq!(ui.trait_path_walks.load(Ordering::Relaxed), walks);
            }
            assert_eq!(ui.cached_trait_path(miss, count), None);
        }
        prime(&mut ui);
    }

    ui.set_trait(only, "new", Value::Num(2.0));
    for count in counts {
        assert_eq!(ui.cached_trait_path(unique, count), None);
    }
    prime(&mut ui);
    assert!(ui.remove_trait(only, "z"));
    for count in counts {
        assert_eq!(ui.cached_trait_path(unique, count), None);
        assert_eq!(ui.find_trait_counted_cached(unique, count), Some((only, 0)));
    }

    prime(&mut ui);
    ui.set_trait(earlier, "x", Value::Num(11.0));
    for count in counts {
        for path in [duplicate, wildcard] {
            assert_eq!(ui.cached_trait_path(path, count), None);
            assert_eq!(ui.find_trait_counted_uncached(path, count), Some((earlier, 0)));
            assert_eq!(ui.find_trait_counted_cached(path, count), Some((earlier, 0)));
        }
    }
}
