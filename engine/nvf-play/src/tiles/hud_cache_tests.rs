use super::*;
use fnv_ui::MemSource;

#[test]
fn layout_visible_prunes_hidden_subtrees_without_measuring_hidden_text() {
    let xml = r#"<menu name="M">
      <rect name="Shown"><visible>&true;</visible><text name="T1"><string>hi</string></text></rect>
      <rect name="Hidden"><visible>&false;</visible><text name="T2"><string>never</string></text></rect>
    </menu>"#;
    let src = MemSource::default().with("m.xml", xml);
    let mut ui = Ui::new();
    let root = ui.load_menu(&src, "m.xml").unwrap();
    ui.update();

    let calls = std::cell::Cell::new(0usize);
    let measure = |_font: f64, text: &str, _wrap: Option<f64>| {
        assert_ne!(text, "never", "hidden subtree text must not be measured");
        calls.set(calls.get() + 1);
        (10.0, 10.0)
    };
    let items = layout::layout_visible(&ui, root, &measure, false);
    assert_eq!(calls.get(), 1);
    assert!(items.iter().all(|i| i.visible));
    assert_eq!(items.len(), 2, "Shown rect + Shown/T1 text");
}

#[test]
fn runtime_images_revision_advances_on_set_touch_and_remove() {
    let mut images = crate::tiles::runtime_images::RuntimeImages::default();
    let r0 = images.revision();
    images.set("hud_icon", Handle::default(), Vec2::splat(16.0));
    let r1 = images.revision();
    assert!(r1 > r0);
    assert!(images.touch("hud_icon"));
    let r2 = images.revision();
    assert!(r2 > r1);
    assert!(images.remove("hud_icon"));
    let r3 = images.revision();
    assert!(r3 > r2);
    assert!(!images.remove("hud_icon"));
    assert_eq!(images.revision(), r3);
}

#[test]
fn ui_instance_id_separates_recreated_ui_trees_and_pad_glyphs_key_tracks_loads() {
    use bevy::ecs::system::RunSystemOnce;

    let a = Ui::new();
    let b = Ui::new();
    assert_ne!(a.instance_id(), b.instance_id(), "new Ui instances must never alias");
    assert_eq!(a.shape(), b.shape());
    assert_eq!(a.value_gen(), b.value_gen());

    // PadGlyphs state_key must change when glyph images load or change.
    let mut glyphs = crate::pad::PadGlyphs::default();
    let k0 = glyphs.state_key();
    let mut images = Assets::<Image>::default();
    let h1 = images.add(Image::default());
    let h2 = images.add(Image::default());
    glyphs.set_test_glyph(0, h1, 1.0);
    let k1 = glyphs.state_key();
    assert_ne!(k1, k0, "loading a glyph must change PadGlyphs::state_key");
    glyphs.set_test_glyph(0, h2, 1.5);
    assert_ne!(glyphs.state_key(), k1, "changing glyph handle/aspect must change state_key");

    // FontKit::write_widths must not alias between two fresh Ui instances with identical
    // shape/value_gen (e.g. across a save load).
    let mut world = World::new();
    world.init_resource::<TileFonts>();
    world.init_resource::<Assets<Image>>();
    let xml = r#"<menu name="HUDMainMenu"><text name="ModClock"><string>12:00</string></text></menu>"#;
    let src = MemSource::default().with("hud.xml", xml);
    let mut ui1 = Ui::new();
    ui1.load_menu(&src, "hud.xml").unwrap();
    let mut ui2 = Ui::new();
    ui2.load_menu(&src, "hud.xml").unwrap();
    assert_eq!(ui1.shape(), ui2.shape());
    assert_eq!(ui1.value_gen(), ui2.value_gen());
    assert_ne!(ui1.instance_id(), ui2.instance_id());

    world
        .run_system_once(move |mut kit: FontKit| {
            kit.write_widths(&mut ui1);
            let k1 = kit.fonts.widths_last_gen.unwrap();
            assert_eq!(k1.0, ui1.instance_id());
            assert!(kit.fonts.width_candidates.as_ref().unwrap().matches(&ui1));

            kit.write_widths(&mut ui2);
            let k2 = kit.fonts.widths_last_gen.unwrap();
            assert_eq!(k2.0, ui2.instance_id());
            assert!(kit.fonts.width_candidates.as_ref().unwrap().matches(&ui2));
            assert!(!kit.fonts.width_candidates.as_ref().unwrap().matches(&ui1));
            assert_ne!(k1, k2);
        })
        .unwrap();
}

#[test]
fn watched_hud_widths_match_full_scan_through_expressions_overflow_and_tile_reuse() {
    use bevy::ecs::system::RunSystemOnce;
    use crate::interface::font_tex_tests::OwnedFontFiles;

    let source = MemSource::default().with("watched.xml", r#"<menu name="HUDMainMenu">
      <_label>A</_label><_font>1</_font><_width>2</_width>
      <rect name="Info">
        <_font><copy src="parent()" trait="_font"/></_font>
        <_label><copy src="parent()" trait="_label"/></_label>
        <text name="Template"><_NVFHudTemplate>1</_NVFHudTemplate>
          <font><copy src="parent()" trait="_font"/></font>
          <string><copy src="parent()" trait="_label"/></string>
          <width><copy src="parent()" trait="_font"/></width>
        </text>
      </rect>
      <text name="Clock"><noise>0</noise><_NVFMeasured>1</_NVFMeasured>
        <font><copy src="parent()" trait="_font"/></font>
        <string><copy src="parent()" trait="_label"/></string>
        <width><copy src="parent()" trait="_width"/></width>
      </text>
      <text name="Held"><font>1</font><string>Held</string><_NVFMeasured>1</_NVFMeasured>
        <width><copy src="sibling(Clock)" trait="width"/></width>
      </text>
      <text name="Later"><font>1</font><string>Later</string></text>
      <text name="Reserved"><font>1</font><string>Fixed</string><width>300</width></text>
      <rect name="ClockWidth"><user0><copy src="sibling(Clock)" trait="width"/></user0></rect>
      <rect name="Messages"><text name="Notice"><_NVFHudNotice>text</_NVFHudNotice>
        <font>1</font><string>Notice</string>
      </text></rect>
    </menu>"#);
    let fonts = || {
        let mut fonts = TileFonts { extra: Some(BTreeMap::new()), ..Default::default() };
        for (slot, advance) in [(1, 7.0), (7, 13.0)] {
            fonts.faces.insert(slot, Face {
                font: plain_font(23.0, advance),
                image: Some((Handle::default(), Vec2::splat(64.0))),
                vector: None,
            });
        }
        fonts
    };
    let files = OwnedFontFiles::new(&[]);
    let mut world = World::new();
    world.insert_resource(files.data());
    world.insert_resource(fonts());
    world.init_resource::<Assets<Image>>();
    world.run_system_once(move |mut kit: FontKit| {
        let paths = ["Info/Template", "Clock", "Held", "Later", "Reserved", "Messages/Notice"];
        let make = || {
            let mut ui = Ui::new();
            ui.load_menu(&source, "watched.xml").unwrap();
            ui.update();
            ui
        };
        let tile = |ui: &Ui, path| ui.find_tile(&format!("HUDMainMenu/{path}")).unwrap();
        let width = |ui: &Ui, path| ui.tile(tile(ui, path)).get("width").map(Value::num);
        let mut ui = make();
        let mut oracle = make();
        let mut oracle_fonts = fonts();
        let compare = |kit: &mut FontKit<'_>, ui: &mut Ui, oracle: &mut Ui, oracle_fonts: &mut TileFonts| {
            kit.write_widths(ui);
            std::mem::swap(&mut *kit.fonts, oracle_fonts);
            kit.fonts.width_candidates = None;
            kit.fonts.width_cursor = None; // Rebuild candidates and walk all text tiles.
            kit.write_widths(oracle);
            std::mem::swap(&mut *kit.fonts, oracle_fonts);
            for path in paths {
                assert_eq!(width(ui, path).map(f64::to_bits), width(oracle, path).map(f64::to_bits), "{path}");
            }
        };
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        let topology = std::sync::Arc::clone(kit.fonts.width_candidates.as_ref().unwrap());
        let original_clock = tile(&ui, "Clock");
        let original_known = width(&ui, "Info/Template").unwrap();
        let clock_width = width(&ui, "Clock").unwrap();
        assert!(original_known > 0.0 && clock_width > 2.0);
        assert_eq!(width(&ui, "Reserved"), Some(300.0));
        assert_eq!(width(&ui, "Messages/Notice"), None);
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);

        for tree in [&mut ui, &mut oracle] {
            assert!(tree.set_string("HUDMainMenu/_label", "Wider words"));
            assert!(tree.set_float("HUDMainMenu/_font", 7.0));
            tree.update();
            assert_eq!(tree.tile(tile(tree, "Clock")).get("font").map(Value::num), Some(7.0));
            assert!(tree.set_float("HUDMainMenu/Reserved/width", 321.0));
        }
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert!(width(&ui, "Info/Template").unwrap() > original_known);
        assert!(width(&ui, "Clock").unwrap() > clock_width);
        assert_eq!(width(&ui, "Reserved"), Some(321.0));
        assert!(std::sync::Arc::ptr_eq(&topology, kit.fonts.width_candidates.as_ref().unwrap()));

        // A clean frame keeps the width expression held before the next expression pass.
        for tree in [&mut ui, &mut oracle] {
            assert!(tree.set_float("HUDMainMenu/_width", 17.0));
        }
        let held_width = width(&ui, "Clock");
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        ui.update();
        oracle.update();
        assert_eq!(width(&ui, "Clock"), held_width);
        assert_eq!(width(&oracle, "Clock"), held_width);

        let cursor = kit.fonts.width_cursor.unwrap();
        let held = tile(&ui, "Held");
        let held_serial = ui.trait_write_serial(held, "width");
        let held_before = width(&ui, "Held");
        for tree in [&mut ui, &mut oracle] {
            // Reverse the history order and dirty the same tile more than once.
            assert!(tree.set_string("HUDMainMenu/Later/string", "Last in DFS"));
            assert!(tree.set_string("HUDMainMenu/Clock/string", "Intermediate"));
            assert!(tree.set_string("HUDMainMenu/Clock/string", "Longer clock text"));
            assert!(tree.set_string("HUDMainMenu/Clock/string", "Longer clock text"));
            assert!(tree.set_string("HUDMainMenu/Info/Template/string", "Known before mods"));
        }
        let mut mixed = Vec::new();
        assert!(ui.width_tile_changes(cursor, &mut mixed));
        let clock = tile(&ui, "Clock");
        assert_eq!(mixed, [tile(&ui, "Later"), clock, clock, clock, tile(&ui, "Info/Template")]);
        let writes_before = ui.trait_write_counts().0;
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert_eq!(ui.trait_write_counts().0 - writes_before, 3);
        for path in ["Info/Template", "Clock", "Held", "Later"] {
            assert_eq!(ui.trait_write_serial(tile(&ui, path), "width"),
                oracle.trait_write_serial(tile(&oracle, path), "width"), "{path}");
        }
        assert_eq!(ui.trait_write_serial(held, "width"), held_serial);
        ui.update();
        oracle.update();
        // `Later` wrote after `Held` was held, bumping the UI generation so both incremental
        // and full-scan trees re-evaluate `Held` identically to `Clock`'s new width.
        assert_eq!(width(&ui, "Held").map(f64::to_bits), width(&oracle, "Held").map(f64::to_bits));
        assert_ne!(width(&ui, "Held"), held_before);
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);

        let cursor = kit.fonts.width_cursor.unwrap();
        let clock = tile(&ui, "Clock");
        let held_width = width(&ui, "Clock");
        let original_slot = kit.fonts.width_expressions[&clock];
        let original_serial = ui.trait_write_serial(clock, "width");
        ui.watch_tiles([clock]);
        let generic = ui.watched_tile_cursor();
        for tree in [&mut ui, &mut oracle] {
            let clock = tile(tree, "Clock");
            for i in 0..300 {
                tree.set_trait(clock, "noise", Value::Num(f64::from(i)));
            }
            assert!(tree.remove_trait(clock, "noise")); // Shifts the held width slot.
            assert!(tree.set_float("HUDMainMenu/_width", 23.0));
        }
        let mut events = Vec::new();
        assert!(ui.width_tile_changes(cursor, &mut events));
        assert!(events.is_empty());
        assert!(!ui.watched_tile_changes(generic, &mut events));
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        let compacted = ui.tile(clock).trait_index("width").unwrap();
        assert_ne!(compacted, original_slot);
        assert_eq!(kit.fonts.width_expressions[&clock], compacted);
        assert_eq!(ui.trait_write_serial(clock, "width"), original_serial);
        ui.update();
        oracle.update();
        assert_eq!(width(&ui, "Clock"), held_width);
        assert_eq!(width(&oracle, "Clock"), held_width);
        assert_eq!(
            ui.tile(tile(&ui, "ClockWidth")).get("user0"),
            oracle.tile(tile(&oracle, "ClockWidth")).get("user0"),
        );

        for tree in [&mut ui, &mut oracle] {
            assert!(tree.remove_trait(tile(tree, "Clock"), "width"));
            assert!(tree.inject_text(&source, "HUDMainMenu/Clock", r#"
                <unused>1</unused><WiDtH><copy src="parent()" trait="_width"/></WiDtH>
            "#));
            tree.update();
        }
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        let replaced = kit.fonts.width_expressions[&clock];
        assert_ne!(replaced, compacted);
        assert_eq!(ui.tile(clock).traits[replaced].name, "WiDtH");

        let cursor = kit.fonts.width_cursor.unwrap();
        assert!(ui.set_string("HUDMainMenu/Clock/string", "Wider words"));
        assert!(oracle.set_string("HUDMainMenu/Clock/string", "Wider words"));
        assert!(ui.width_tile_changes(cursor, &mut events));
        assert_eq!(events, [clock]);
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);

        let cursor = kit.fonts.width_cursor.unwrap();
        for tree in [&mut ui, &mut oracle] {
            let clock = tile(tree, "Clock");
            for i in 0..300 {
                tree.set_trait(clock, "string", Value::Str(format!("Clock {i}")));
            }
        }
        assert!(!ui.width_tile_changes(cursor, &mut Vec::new()));
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert_eq!(width(&ui, "Reserved"), Some(321.0));
        let template = tile(&ui, "Info/Template");
        assert!(kit.fonts.width_expressions.contains_key(&template));
        for tree in [&mut ui, &mut oracle] {
            assert!(tree.remove_trait(tile(tree, "Info/Template"), "width"));
        }
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert!(!kit.fonts.width_expressions.contains_key(&template));
        for tree in [&mut ui, &mut oracle] {
            assert!(tree.remove_trait(tile(tree, "Reserved"), "width"));
            assert!(tree.remove_trait(tile(tree, "Info/Template"), "_NVFHudTemplate"));
        }
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert!(width(&ui, "Reserved").is_some_and(|width| width != 321.0));
        assert_eq!(width(&ui, "Messages/Notice"), None);
        assert!(std::sync::Arc::ptr_eq(&topology, kit.fonts.width_candidates.as_ref().unwrap()));
        assert!(ui.tile(tile(&ui, "Reserved")).get(fnv_game::ui_hud::MEASURED_MARK).is_some());

        for tree in [&mut ui, &mut oracle] {
            let template = tile(tree, "Info/Template");
            tree.set_trait(template, "_nvfhudtemplate", Value::Num(1.0));
            let notice = tile(tree, "Messages/Notice");
            assert!(tree.remove_trait(notice, crate::tiles::notices::ROLE));
        }
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert!(kit.fonts.known_width_tiles.contains(&template));
        assert!(width(&ui, "Messages/Notice").is_some());

        for tree in [&mut ui, &mut oracle] {
            tree.unload_tile(tile(tree, "Clock"));
            assert!(tree.inject_text(&source, "HUDMainMenu", r#"<text name="Clock"><font>1</font><string>Reused</string></text>"#));
        }
        assert_ne!(tile(&ui, "Clock"), original_clock);
        assert!(!ui.is_live(original_clock));
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert!(!std::sync::Arc::ptr_eq(&topology, kit.fonts.width_candidates.as_ref().unwrap()));
        ui = make();
        oracle = make();
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);

        // Deferred reads still get the known-first measurement function and candidates.
        let (measure, candidates) = kit.widths(&ui).unwrap();
        assert!(candidates.matches(&ui));
        fnv_game::ui_hud::write_text_widths(&mut oracle, &*measure);
        assert_eq!(width(&ui, "Info/Template"), width(&oracle, "Info/Template"));

        let prior = width(&ui, "Info/Template");
        for tree in [&mut ui, &mut oracle] {
            let template = tile(tree, "Info/Template");
            tree.set_trait(template, "font", Value::Num(7.0));
            tree.set_trait(template, "string", Value::Str("A newly loaded font".into()));
        }
        let image = kit.fonts.faces.get_mut(&7).unwrap().image.take();
        let oracle_image = oracle_fonts.faces.get_mut(&7).unwrap().image.take();
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert_eq!(width(&ui, "Info/Template"), prior);
        assert!(!kit.fonts.known_width_fonts_ready);
        assert!(kit.widths(&ui).is_none());
        kit.fonts.faces.get_mut(&7).unwrap().image = image;
        oracle_fonts.faces.get_mut(&7).unwrap().image = oracle_image;
        // A watched input triggers the retry after the face becomes usable.
        for tree in [&mut ui, &mut oracle] {
            let template = tile(tree, "Info/Template");
            tree.set_trait(template, "font", Value::Num(7.0));
        }
        compare(&mut kit, &mut ui, &mut oracle, &mut oracle_fonts);
        assert!(kit.fonts.known_width_fonts_ready);
        assert!(width(&ui, "Info/Template").unwrap() > prior.unwrap());
    }).unwrap();
}

#[test]
fn runtime_images_set_recipient_axes_invalidates_hud_cache_without_changing_stamp() {
    let xml = r#"<menu name="HUDMainMenu"><image name="LocalMap"><filename>nvf:local_map</filename></image></menu>"#;
    let src = MemSource::default().with("hud.xml", xml);
    let mut ui = Ui::new();
    let menu = ui.load_menu(&src, "hud.xml").unwrap();
    let recipient = ui.tile(menu).children[0];

    let mut images = crate::tiles::runtime_images::RuntimeImages::default();
    images.set("local_map", Handle::default(), Vec2::splat(64.0));
    let stamp0 = images.stamp("local_map");
    let rev0 = images.revision();
    let pres0 = images.presentation_revision();
    let key0 = HudCacheKey::build(&ui, menu, false, false, 0, 0, 0, Some(&images), 0, 1.0);

    // Updating recipient axes rotates the HUD minimap without bumping texture revision or stamp,
    // so presentation_revision and HudCacheKey must advance while stamp() stays unchanged.
    assert!(images.set_recipient_axes("local_map", recipient, 0.0, 1.0));
    assert_eq!(images.stamp("local_map"), stamp0);
    assert_eq!(images.revision(), rev0);
    let pres1 = images.presentation_revision();
    assert!(pres1 > pres0);
    let key1 = HudCacheKey::build(&ui, menu, false, false, 0, 0, 0, Some(&images), 0, 1.0);
    assert_ne!(key1, key0);

    // Idempotent axes update leaves presentation_revision and HudCacheKey stable.
    assert!(images.set_recipient_axes("local_map", recipient, 0.0, 1.0));
    assert_eq!(images.presentation_revision(), pres1);
    assert_eq!(HudCacheKey::build(&ui, menu, false, false, 0, 0, 0, Some(&images), 0, 1.0), key1);

    // Another rotation advances presentation_revision and invalidates HudCacheKey again.
    assert!(images.set_recipient_axes("local_map", recipient, -1.0, 0.0));
    assert_eq!(images.stamp("local_map"), stamp0);
    assert!(images.presentation_revision() > pres1);
    assert_ne!(HudCacheKey::build(&ui, menu, false, false, 0, 0, 0, Some(&images), 0, 1.0), key1);
}
