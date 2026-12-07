use super::*;
use bevy::ecs::system::SystemState;
use fnv_ui::MemSource;

fn with_fonts(test: impl FnOnce(&mut FontKit<'_>)) {
    let mut world = World::new();
    let mut fonts = TileFonts::default();
    for (number, height) in [(1, 20.0), (2, 30.0)] {
        fonts.faces.insert(number, Face {
            font: plain_font(height, 10.0),
            image: Some((Handle::default(), Vec2::ONE)),
            vector: None,
        });
    }
    world.insert_resource(fonts);
    world.init_resource::<Assets<Image>>();
    let mut state = SystemState::<FontKit>::new(&mut world);
    test(&mut state.get_mut(&mut world).unwrap());
}

fn hud() -> (Ui, MemSource) {
    let source = MemSource::default().with("hud.xml", r#"
        <menu name="HUDMainMenu"><text name="Vanilla"><string>Stock</string><font>1</font></text></menu>
    "#);
    let mut ui = Ui::new();
    ui.load_menu(&source, "hud.xml").unwrap();
    (ui, source)
}

fn dimension(ui: &Ui, text: &str, dimension: &str) -> Option<f64> {
    ui.get_float(&format!("HUDMainMenu/{text}/{dimension}"))
}

#[test]
fn publishes_missing_axes_before_sibling_evaluation() {
    let (mut ui, source) = hud();
    assert!(ui.inject_text(&source, HUD_MENU, r#"
        <text name="Both"><string>ABC</string><font>1</font></text>
        <text name="Width"><string>ABC</string><font>1</font><width><copy>99</copy></width></text>
        <text name="Height"><string>ABC</string><font>1</font><height><copy>88</copy></height></text>
        <text name="Authored"><string>ABC</string><width><copy>77</copy></width><height>66</height></text>
        <rect name="Frame"><height><copy src="sibling(Both)" trait="height"/></height></rect>
    "#));
    ui.update();
    let authored = [("Width", "width"), ("Height", "height"), ("Authored", "width"), ("Authored", "height")].map(|(name, axis)| {
        let tile = ui.find_tile(&format!("HUDMainMenu/{name}")).unwrap();
        (tile, axis, ui.trait_write_serial(tile, axis).unwrap())
    });
    with_fonts(|kit| kit.write_widths(&mut ui));
    ui.update();
    for (tile, axis, serial) in authored {
        assert_eq!(ui.trait_write_serial(tile, axis), Some(serial));
    }
    for (tile, width, height) in [
        ("Both", 30.0, 20.0),
        ("Width", 99.0, 20.0),
        ("Height", 30.0, 88.0),
        ("Authored", 77.0, 66.0),
    ] {
        assert_eq!(dimension(&ui, tile, "width"), Some(width), "{tile}");
        assert_eq!(dimension(&ui, tile, "height"), Some(height), "{tile}");
    }
    assert_eq!(dimension(&ui, "Frame", "height"), Some(20.0));
    assert_eq!(dimension(&ui, "Vanilla", "height"), None);
}

#[test]
fn remeasures_string_font_and_wrap_changes_and_clears_empty_text() {
    let (mut ui, source) = hud();
    assert!(ui.inject_text(&source, HUD_MENU, r#"
        <text name="Words"><string>AAA</string><font>1</font><wrapwidth>100</wrapwidth></text>
    "#));
    ui.update();
    let tile = ui.find_tile("HUDMainMenu/Words").unwrap();
    with_fonts(|kit| {
        kit.write_widths(&mut ui);
        let initial = dimension(&ui, "Words", "height").unwrap();
        ui.set_trait_str(tile, "string", "AAA\nAAA");
        kit.write_widths(&mut ui);
        let multiline = dimension(&ui, "Words", "height").unwrap();
        assert!(multiline > initial);
        ui.set_trait(tile, "font", Value::Num(2.0));
        kit.write_widths(&mut ui);
        let larger_font = dimension(&ui, "Words", "height").unwrap();
        assert!(larger_font > multiline);
        ui.set_trait_str(tile, "string", "AAA AAA AAA");
        kit.write_widths(&mut ui);
        let unwrapped = dimension(&ui, "Words", "height").unwrap();
        ui.set_trait(tile, "wrapwidth", Value::Num(35.0));
        kit.write_widths(&mut ui);
        assert!(dimension(&ui, "Words", "height").unwrap() > unwrapped);
        ui.set_trait_str(tile, "string", "");
        kit.write_widths(&mut ui);
        assert_eq!(dimension(&ui, "Words", "height"), Some(0.0));
        assert_eq!(dimension(&ui, "Words", "width"), Some(0.0));
    });
}

#[test]
fn stock_hud_does_not_publish_text_height() {
    let (mut ui, _) = hud();
    assert!(!ui.has_mod_added_tiles(ui.menu(HUD_MENU).unwrap()));
    with_fonts(|kit| {
        kit.write_widths(&mut ui);
        let writes = ui.trait_write_counts();
        kit.settle_after_scripts(&mut ui);
        assert_eq!(ui.trait_write_counts(), writes);
    });
    assert_eq!(dimension(&ui, "Vanilla", "height"), None);
}

#[test]
fn same_value_writes_relinquish_both_injected_dimensions() {
    let (mut ui, source) = hud();
    assert!(ui.inject_text(&source, HUD_MENU, r#"
        <rect name="Overlay"><text name="Words"><string>AAA</string><font>1</font></text></rect>
    "#));
    ui.update();
    let text = "Overlay/Words";
    let path = "HUDMainMenu/Overlay/Words";
    with_fonts(|kit| {
        kit.write_widths(&mut ui);
        let width = dimension(&ui, text, "width").unwrap();
        let height = dimension(&ui, text, "height").unwrap();
        assert!(ui.set_float(&format!("{path}/width"), width));
        assert!(ui.set_string(&format!("{path}/string"), "AAAA\nAAAA"));
        kit.write_widths(&mut ui);
        assert_eq!(dimension(&ui, text, "width"), Some(width));
        let larger = dimension(&ui, text, "height").unwrap();
        assert!(larger > height);

        assert!(ui.set_float(&format!("{path}/height"), larger));
        assert!(ui.set_string(&format!("{path}/string"), ""));
        kit.write_widths(&mut ui);
        assert_eq!(dimension(&ui, text, "height"), Some(larger));
        assert_eq!(dimension(&ui, text, "width"), Some(width));
    });
}

#[test]
fn injected_heading_and_weight_under_bare_clips_measure_height_without_clipping_overlay() {
    let (mut ui, source) = hud();
    assert!(ui.inject_text(&source, HUD_MENU, r#"
        <rect name="Loot">
            <x>100</x><y>200</y><width>350</width><height>120</height>
            <locus>&true;</locus><clips>&true;</clips>
            <_indent>8</_indent>
            <rect name="Headline"><locus>&true;</locus>
                <text name="Title"><string>Refrigerator</string><font>1</font>
                    <y><copy>0</copy><sub src="me()" trait="height"/><mul>0.5</mul></y>
                </text>
            </rect>
            <text name="Weight"><string>0/200</string><font>1</font>
                <y><copy src="parent()" trait="_indent"/></y>
            </text>
            <rect name="List"><locus>&true;</locus>
                <y>
                    <copy src="parent()" trait="_indent"/>
                    <add>
                        <copy src="parent()" trait="_indent"/>
                        <div>2</div>
                        <add src="sibling(Weight)" trait="height"/>
                    </add>
                </y>
            </rect>
            <rect name="KeyHint"><locus>&true;</locus><y>128</y>
                <text name="Button"><string>Take</string><font>1</font></text>
            </rect>
        </rect>
        <template name="item_row">
            <rect name="Item0"><locus>&true;</locus><clips>&true;</clips>
                <width>334</width>
                <height><copy src="child(Label)" trait="height"/><add>10</add></height>
                <text name="Label"><string>Dirty Water</string><font>1</font></text>
                <rect name="Meter">
                    <height><copy src="child(Dummy)" trait="height"/><add>10</add><div>2.5</div></height>
                    <text name="Dummy"><string>ABCDEFG</string><font>1</font><visible>0</visible></text>
                </rect>
            </rect>
        </template>
    "#));
    ui.add_from_template(&source, "HUDMainMenu/Loot/List", "item_row", None).unwrap();
    ui.update();
    with_fonts(|kit| kit.settle_after_scripts(&mut ui));

    // Title height is measured and centers it on the top border (y = -10).
    assert_eq!(dimension(&ui, "Loot/Headline/Title", "height"), Some(20.0));
    assert_eq!(dimension(&ui, "Loot/Headline/Title", "y"), Some(-10.0));
    // Weight height is measured and pushes the item list clear below the header & weight line.
    assert_eq!(dimension(&ui, "Loot/Weight", "height"), Some(20.0));
    assert_eq!(dimension(&ui, "Loot/List", "y"), Some(32.0));
    // Both direct row label and nested template dummy text measure height.
    assert_eq!(dimension(&ui, "Loot/List/Item0/Label", "height"), Some(20.0));
    assert_eq!(dimension(&ui, "Loot/List/Item0", "height"), Some(30.0));
    assert_eq!(dimension(&ui, "Loot/List/Item0/Meter", "height"), Some(12.0));

    // HUD overlay layout does NOT crop children to bare `<clips>` rects, so the overhanging
    // title above y=0 and the key hint below height=120 both stay unclipped.
    let loot = ui.find_tile("HUDMainMenu/Loot").unwrap();
    let items = super::layout::layout_hud_overlay(&ui, loot, &|_, _, _| (10.0, 20.0), false);
    let find = |name: &str| items.iter().find(|i| ui.tile(i.tile).name == name).unwrap();
    assert_eq!(find("Title").clip, None);
    assert_eq!(find("Title").rect.top, 190.0);
    assert_eq!(find("Weight").clip, None);
    assert_eq!(find("Weight").rect.top, 208.0);
    assert_eq!(find("Item0").rect.top, 232.0);
    assert!(find("Item0").rect.top >= find("Weight").rect.top + find("Weight").rect.height);
    assert_eq!(find("Button").clip, None);
    assert_eq!(find("Button").rect.top, 328.0);
}

#[test]
fn uio_included_hud_prefab_publishes_heading_and_weight_heights_without_resizing_vanilla() {
    let source = MemSource::default()
        .with(
            r"menus\main\hud_main_menu.xml",
            r#"<menu name="HUDMainMenu"><text name="Vanilla"><string>Stock</string><font>1</font></text></menu>"#,
        )
        .with_loose(
            r"menus\prefabs\loot\loot.xml",
            r#"<rect name="Loot">
                <x>100</x><y>200</y><width>350</width><height>120</height>
                <locus>&true;</locus><clips>&true;</clips>
                <_indent>8</_indent>
                <rect name="Headline"><locus>&true;</locus>
                    <text name="Title"><string>Refrigerator</string><font>1</font>
                        <y><copy>0</copy><sub src="me()" trait="height"/><mul>0.5</mul></y>
                    </text>
                </rect>
                <text name="Weight"><string>0/200</string><font>1</font>
                    <y><copy src="parent()" trait="_indent"/></y>
                </text>
                <rect name="List"><locus>&true;</locus>
                    <y>
                        <copy src="parent()" trait="_indent"/>
                        <add>
                            <copy src="parent()" trait="_indent"/>
                            <div>2</div>
                            <add src="sibling(Weight)" trait="height"/>
                        </add>
                    </y>
                </rect>
                <rect name="KeyHint"><locus>&true;</locus><y>128</y>
                    <text name="Button"><string>Take</string><font>1</font></text>
                </rect>
            </rect>"#,
        )
        .with("uio/public/loot.txt", "loot\\loot.xml::hudmainmenu\ntrue");
    let mut ui = Ui::new();
    ui.configure_uio(&source, |_| true);
    ui.load_menu(&source, r"menus\main\hud_main_menu.xml").unwrap();
    ui.update();

    let title = ui.find_tile("HUDMainMenu/Loot/Headline/Title").unwrap();
    assert!(matches!(ui.tile(title).origin, fnv_ui::Origin::File { loose: true, .. }));
    assert!(ui.mod_tile_drawn(title, None));
    assert!(!ui.mod_tile_drawn(ui.find_tile("HUDMainMenu/Vanilla").unwrap(), None));

    with_fonts(|kit| {
        kit.write_widths(&mut ui);
        ui.update();
    });
    assert_eq!(dimension(&ui, "Loot/Headline/Title", "height"), Some(20.0));
    assert_eq!(dimension(&ui, "Loot/Headline/Title", "y"), Some(-10.0));
    assert_eq!(dimension(&ui, "Loot/Weight", "height"), Some(20.0));
    assert_eq!(dimension(&ui, "Loot/List", "y"), Some(32.0));
    assert_eq!(dimension(&ui, "Vanilla", "height"), None);

    let loot = ui.find_tile("HUDMainMenu/Loot").unwrap();
    let items = super::layout::layout_hud_overlay(&ui, loot, &|_, _, _| (10.0, 20.0), false);
    let find = |name: &str| items.iter().find(|i| ui.tile(i.tile).name == name).unwrap();
    assert_eq!(find("Title").clip, None);
    assert_eq!(find("Title").rect.top, 190.0);
    assert_eq!(find("Button").clip, None);
    assert_eq!(find("Button").rect.top, 328.0);
}

#[test]
fn post_script_settle_preserves_script_owned_heights_and_is_idempotent() {
    let (mut ui, source) = hud();
    assert!(ui.inject_text(&source, HUD_MENU, r#"
        <rect name="Clip"><_clip>0</_clip><clips><copy src="me()" trait="_clip"/></clips><rect name="Wrapper">
            <text name="Auto"><string>ABC</string><font>1</font>
                <y><copy src="me()" trait="height"/><div>-2</div></y>
            </text>
            <text name="Same"><string>ABC</string><font>1</font></text>
            <text name="Different"><string>ABC</string><font>1</font></text>
        </rect></rect>
    "#));
    let heading = "Clip/Wrapper/Auto";
    let scripted = [
        (ui.find_tile("HUDMainMenu/Clip/Wrapper/Same").unwrap(), 20.0),
        (ui.find_tile("HUDMainMenu/Clip/Wrapper/Different").unwrap(), 61.0),
    ];
    with_fonts(|kit| {
        ui.update();
        kit.write_widths(&mut ui);
        assert_eq!(dimension(&ui, heading, "height"), Some(20.0));
        let script_writes = scripted.map(|(tile, value)| {
            let before = ui.trait_write_serial(tile, "height").unwrap();
            assert_eq!(ui.tile(tile).get("height").map(Value::num), Some(20.0));
            let path = format!("{}/height", ui.path_of(tile));
            assert!(ui.set_counted(&path, fnv_ui::Count::FromFirst, Value::Num(value)));
            let after = ui.trait_write_serial(tile, "height").unwrap();
            assert_ne!(before, after);
            (tile, value, after)
        });

        for clips in [1.0, 0.0] {
            assert!(ui.set_counted("HUDMainMenu/Clip/_clip", fnv_ui::Count::FromFirst, Value::Num(clips)));
            kit.settle_after_scripts(&mut ui);
            assert_eq!(dimension(&ui, heading, "width"), Some(30.0));
            assert_eq!(dimension(&ui, heading, "height"), Some(20.0));
            assert_eq!(dimension(&ui, heading, "y"), Some(-10.0));
            for (tile, value, serial) in script_writes {
                assert_eq!(ui.tile(tile).get("height").map(Value::num), Some(value));
                assert_eq!(ui.trait_write_serial(tile, "height"), Some(serial));
            }
            kit.write_widths(&mut ui);
        }
        let writes = ui.trait_write_counts();
        kit.settle_after_scripts(&mut ui);
        assert_eq!(ui.trait_write_counts(), writes);
    });
}

#[test]
fn globals_samples_publish_font_height_for_vui_card_info_and_preserve_authored_height() {
    let source = MemSource::default()
        .with(
            r"menus\globals.xml",
            r#"<rect name="Strings">
                <text name="font2"><string>A</string><font>2</font><visible>0</visible></text>
                <text name="authored"><string>A</string><font>2</font><height>77</height><visible>0</visible></text>
                <_VUI+FontH_2><copy src="child(font2)" trait="height"/></_VUI+FontH_2>
                <_VUI+FontW_2><copy src="child(font2)" trait="width"/></_VUI+FontW_2>
            </rect>"#,
        )
        .with(
            "stats.xml",
            r#"<menu name="StatsMenu">
                <rect name="Card">
                    <font>2</font>
                    <height>
                        <copy src="me" trait="font"/>
                        <copy src="globals" trait="_VUI+FontH_"/>
                        <add>18</add>
                    </height>
                </rect>
            </menu>"#,
        );
    let mut ui = Ui::new();
    assert!(ui.load_globals(&source));
    ui.load_menu(&source, "stats.xml").unwrap();
    ui.update();
    assert_eq!(ui.get_float("StatsMenu/Card/height"), Some(18.0), "before font measurement");

    with_fonts(|kit| {
        kit.write_globals_widths(&mut ui);
        ui.update();
        assert_eq!(ui.get_float("globals()/font2/width"), Some(10.0));
        assert_eq!(ui.get_float("globals()/font2/height"), Some(30.0));
        assert_eq!(ui.get_float("globals()/_VUI+FontH_2"), Some(30.0));
        assert_eq!(ui.get_float("StatsMenu/Card/height"), Some(48.0), "card_info height includes measured font height");
        assert_eq!(ui.get_float("globals()/authored/width"), Some(10.0));
        assert_eq!(ui.get_float("globals()/authored/height"), Some(77.0), "authored height stays untouched");

        // Second pass with unchanged inputs must be a no-op.
        let writes = ui.trait_write_counts();
        kit.write_globals_widths(&mut ui);
        assert_eq!(ui.trait_write_counts(), writes);
    });
}
