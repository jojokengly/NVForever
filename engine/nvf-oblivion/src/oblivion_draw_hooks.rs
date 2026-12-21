//! Extracted Native Oblivion parchment UI drawers & bridge observers.
//!
//! Moved out of monolithic `nvf-play` (`book_menu`, `chargen`, `creator`, `dialogue_menu`,
//! `levelup`, `menu`, `message_menu`, `quick_loot`, `repair`, `ui_sounds`) into `nvf-oblivion`
//! so `nvf-play` stays lean and FNV-only while all TES4 UI lives in `nvf-oblivion`.

use bevy::prelude::*;
use nvf_play::{PlaySet, PlayState};

pub(crate) use dialogue_hook::live_oblivion_disposition;

pub(crate) fn install(app: &mut App) {
    app.add_systems(
        Update,
        (
            book_hook::draw_oblivion,
            chargen_hook::forward_oblivion_altar_requests,
            chargen_hook::draw_oblivion_chargen,
            creator_hook::draw_oblivion,
            dialogue_hook::draw_oblivion,
            levelup_hook::draw_oblivion,
            menu_hook::draw_oblivion_container_barter,
            message_hook::draw_oblivion,
            quick_loot_hook::draw_oblivion,
            repair_hook::draw_oblivion,
            tab_sfx_hook::oblivion_journal_tab_sfx,
        )
            .in_set(PlaySet::Ui)
            .run_if(nvf_assets::data::oblivion_game),
    );
    app.add_systems(
        Update,
        crate::oblivion_menu::submenus::draw_lockpick
            .in_set(PlaySet::Ui)
            .after(nvf_play::menu::open_menus)
            .run_if(nvf_assets::data::oblivion_game),
    );
    app.add_systems(
        Update,
        crate::oblivion_wait_controls::draw_oblivion
            .in_set(PlaySet::Ui)
            .after(nvf_play::menu::open_menus)
            .run_if(in_state(PlayState::Menu))
            .run_if(nvf_assets::data::oblivion_game),
    );
    app.add_systems(
        Last,
        chargen_hook::enforce_oblivion_chargen_cursor.run_if(nvf_assets::data::oblivion_game),
    );
}

mod book_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use fnv_game::game::{menus, OpenBook};
    use nvf_assets::GameData;
    use nvf_play::book_menu::{parse_book_text, BookButton, BookMenuRoot, BookView};
    use nvf_play::script::ScriptState;
    use nvf_play::ui_pointer::Button;
    use std::sync::Arc;

/// Oblivion-mode BSA Book & Scroll parchment reader (leaves FNV `draw` untouched).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion(
    mut commands: Commands,
    script: Res<ScriptState>,
    mut view: ResMut<BookView>,
    roots: Query<Entity, With<BookMenuRoot>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
    mut shown: Local<Option<(u64, usize)>>,
) {
    use crate::oblivion_menu::assets::paths;
    use crate::oblivion_menu::style::{body_text, BACKDROP_SCRIM, INK_DARK};
    use crate::oblivion_menu::submenus::{
        spawn_book_reader_bsa, spawn_bsa_bg_or_load, BookReaderView,
    };

    let open: Option<&Arc<OpenBook>> = script
        .rt
        .as_ref()
        .filter(|rt| rt.game.menu == Some(menus::BOOK))
        .and_then(|rt| rt.game.open_book.as_ref());

    let Some(book) = open else {
        if shown.is_some() || !roots.is_empty() {
            for e in &roots {
                commands.entity(e).despawn();
            }
            *shown = None;
        }
        return;
    };

    let book_changed = shown.is_none_or(|(s, _)| s != book.serial);
    let step = if book.is_scroll { 1 } else { 2 };
    let cleaned = parse_book_text(&book.text);
    let body = if cleaned.is_empty() {
        book.title.clone()
    } else {
        cleaned
    };
    let chars_per_page = if book.is_scroll { 950 } else { 520 };
    let mut pages: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in body.split_inclusive(|c: char| c.is_whitespace()) {
        if !cur.is_empty() && cur.len() + word.len() > chars_per_page {
            pages.push(std::mem::take(&mut cur));
        }
        cur.push_str(word);
    }
    if !cur.is_empty() || pages.is_empty() {
        pages.push(cur);
    }
    if book_changed {
        view.active_serial = Some(book.serial);
        view.page = 0;
        view.hover = None;
    }
    view.page_step = step;
    view.total_pages = pages.len().max(1);
    let max_page = BookView::max_page_for(view.total_pages, step);
    if view.page > max_page {
        view.page = max_page;
    }

    let now = Some((book.serial, view.page));
    if now == *shown && !roots.is_empty() {
        return;
    }
    *shown = now;
    for e in &roots {
        commands.entity(e).despawn();
    }

    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    for tex in [
        paths::BOOK_BG,
        paths::BOOK_MARK,
        paths::SCROLL_BG,
        paths::SCROLL_ROLL,
        paths::ARROW_LEFT,
        paths::ARROW_RIGHT,
        paths::BUTTON_SHORT_OFF,
    ] {
        let _ = bsa.get(tex, data.as_deref(), &mut images, formats.as_deref());
    }

    let reader_view = BookReaderView {
        title: book.title.clone(),
        is_scroll: book.is_scroll,
        pages,
        current_page: view.page,
    };
    let can_take = book.can_take;
    let can_prev = view.can_prev();
    let can_next = view.can_next();
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    commands
        .spawn((
            BookMenuRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(104),
            Name::new("Oblivion real-BSA book/scroll reader"),
        ))
        .with_children(|root| {
            spawn_book_reader_bsa(root, kit_ref, bsa_ref, &reader_view);
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(10.0),
                ..default()
            })
            .with_children(|bar| {
                if can_prev {
                    bar.spawn((
                        Button,
                        BookButton::Previous,
                        Node {
                            width: Val::Px(96.0),
                            height: Val::Px(32.0),
                            position_type: PositionType::Relative,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|b| {
                        spawn_bsa_bg_or_load(b, bsa_ref, paths::BUTTON_SHORT_OFF, Color::WHITE);
                        b.spawn(body_text("Prev (A)", 13.0, INK_DARK));
                    });
                }
                if can_take {
                    bar.spawn((
                        Button,
                        BookButton::Take,
                        Node {
                            width: Val::Px(96.0),
                            height: Val::Px(32.0),
                            position_type: PositionType::Relative,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|b| {
                        spawn_bsa_bg_or_load(b, bsa_ref, paths::BUTTON_SHORT_OFF, Color::WHITE);
                        b.spawn(body_text("Take (E)", 13.0, INK_DARK));
                    });
                }
                bar.spawn((
                    Button,
                    BookButton::Close,
                    Node {
                        width: Val::Px(96.0),
                        height: Val::Px(32.0),
                        position_type: PositionType::Relative,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                ))
                .with_children(|b| {
                    spawn_bsa_bg_or_load(b, bsa_ref, paths::BUTTON_SHORT_OFF, Color::WHITE);
                    b.spawn(body_text("Close (Tab)", 13.0, INK_DARK));
                });
                if can_next {
                    bar.spawn((
                        Button,
                        BookButton::Next,
                        Node {
                            width: Val::Px(96.0),
                            height: Val::Px(32.0),
                            position_type: PositionType::Relative,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|b| {
                        spawn_bsa_bg_or_load(b, bsa_ref, paths::BUTTON_SHORT_OFF, Color::WHITE);
                        b.spawn(body_text("Next (D)", 13.0, INK_DARK));
                    });
                }
            });
        });
}
}

mod chargen_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use nvf_assets::GameData;
    use nvf_play::chargen::{
        canonical_oblivion_birthsigns, canonical_oblivion_classes, canonical_oblivion_races,
        with_game, ChargenMenus, ChargenRoot, OpenMenu,
    };
    use nvf_play::script::ScriptState;
    use nvf_play::sim::SimState;

    pub(super) fn enforce_oblivion_chargen_cursor(
        st: Option<Res<ChargenMenus>>,
        mut windows: Query<&mut bevy::window::CursorOptions, With<bevy::window::PrimaryWindow>>,
    ) {
        if st.is_some_and(|s| matches!(s.open, Some(OpenMenu::Oblivion(_))) && !s.answered) {
            if let Ok(mut cursor) = windows.single_mut() {
                if !cursor.visible || cursor.grab_mode != bevy::window::CursorGrabMode::None {
                    cursor.visible = true;
                    cursor.grab_mode = bevy::window::CursorGrabMode::None;
                }
            }
        }
    }

    pub(super) fn forward_oblivion_altar_requests(
        script: Option<ResMut<ScriptState>>,
        sim: Option<ResMut<SimState>>,
        mut open_obl_sub: MessageWriter<crate::oblivion_menu::live_submenus::OpenOblivionSubmenu>,
    ) {
        let (Some(mut script), Some(mut sim)) = (script, sim) else { return };
        let altar_reqs: Vec<fnv_game::oblivion_chargen::OblivionMenuKind> = with_game(
            &mut script,
            &mut sim,
            |g| {
                let mut out = Vec::new();
                g.oblivion_scripts.menu_requests.retain(|s| {
                    match fnv_game::oblivion_chargen::OblivionMenuKind::from_request_name(s) {
                        Some(
                            k @ (fnv_game::oblivion_chargen::OblivionMenuKind::SpellMaking
                            | fnv_game::oblivion_chargen::OblivionMenuKind::Enchantment),
                        ) => {
                            out.push(k);
                            false
                        }
                        _ => true,
                    }
                });
                out
            },
        )
        .unwrap_or_default();
        for k in altar_reqs {
            match k {
                fnv_game::oblivion_chargen::OblivionMenuKind::SpellMaking => {
                    info!("oblivion chargen: forwarding ShowSpellmaking to live altar");
                    open_obl_sub.write(crate::oblivion_menu::live_submenus::OpenOblivionSubmenu::Spellmaking);
                }
                fnv_game::oblivion_chargen::OblivionMenuKind::Enchantment => {
                    info!("oblivion chargen: forwarding ShowEnchantment to live altar");
                    open_obl_sub.write(crate::oblivion_menu::live_submenus::OpenOblivionSubmenu::Enchanting {
                        sigil_stone: None,
                    });
                }
                _ => {}
            }
        }
    }

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion_chargen(
    mut control: Option<ResMut<nvf_play::control::PlayerControl>>,
    (mut portrait_owned, preview): (Local<bool>, Res<crate::oblivion_test_aid::ClassPreview>),
    mut cam_orbit: Local<Option<(f32, f32, f32)>>,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut mouse_motion: MessageReader<bevy::input::mouse::MouseMotion>,
    mut mouse_wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut commands: Commands,
    mut st: ResMut<ChargenMenus>,
    roots: Query<Entity, With<ChargenRoot>>,
    mut hud_view: Option<ResMut<nvf_play::hud::HudView>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
) {
    use crate::oblivion_menu::style::BACKDROP_SCRIM;
    use crate::oblivion_menu::submenus::{
        spawn_chargen_panel_bsa, spawn_text_input_bsa, ChargenCardView, TextInputView,
    };

    if let Some(ctrl) = control.as_deref_mut() {
        let race = !st.answered && matches!(&st.open, Some(OpenMenu::Oblivion(m))
            if m.kind == fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu);
        if race {
            let (yaw, pitch, dist) = cam_orbit.get_or_insert((-0.12, 0.0, 42.0));
            let cursor_x = windows
                .single()
                .ok()
                .and_then(|w| w.cursor_position())
                .map_or(800.0, |p| p.x);
            let over_preview = cursor_x > 496.0;
            let dragging = mouse_buttons.pressed(MouseButton::Right)
                || (mouse_buttons.pressed(MouseButton::Left) && over_preview);
            if dragging {
                let mut delta = Vec2::ZERO;
                for ev in mouse_motion.read() {
                    delta += ev.delta;
                }
                *yaw = (*yaw - delta.x * 0.008).rem_euclid(std::f32::consts::TAU);
                *pitch = (*pitch + delta.y * 0.004).clamp(-0.35, 0.35);
            } else {
                mouse_motion.clear();
            }
            if over_preview {
                let mut wy = 0.0f32;
                for ev in mouse_wheel.read() {
                    wy += match ev.unit {
                        bevy::input::mouse::MouseScrollUnit::Line => ev.y,
                        bevy::input::mouse::MouseScrollUnit::Pixel => ev.y / 60.0,
                    };
                }
                if wy.abs() > 0.01 {
                    *dist = (*dist * 0.90f32.powf(wy.clamp(-4.0, 4.0))).clamp(22.0, 92.0);
                }
            } else {
                mouse_wheel.clear();
            }
            // Pull camera drop slightly lower when zoomed out to full-body so feet/torso frame nicely.
            let drop = 3.0 + ((*dist - 42.0).max(0.0) * 0.25);
            ctrl.portrait = Some(nvf_play::control::Portrait {
                yaw: *yaw,
                distance: *dist,
                drop,
                pitch: *pitch,
                shift: 14.0,
            });
        } else {
            if *portrait_owned {
                ctrl.portrait = None;
            }
            *cam_orbit = None;
            mouse_motion.clear();
            mouse_wheel.clear();
        }
        *portrait_owned = race;
    }
    if st.open.is_some() && !st.answered {
        if let Some(hv) = hud_view.as_deref_mut() {
            hv.shown = false;
        }
    }
    if !st.dirty && (!roots.is_empty() || st.open.is_none()) {
        return;
    }
    st.dirty = false;
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(open) = st.open.as_ref().filter(|_| !st.answered) else {
        return;
    };

    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    match open {
        OpenMenu::Name(n) => {
            let view = TextInputView {
                prompt: n.prompt.clone(),
                value: n.text.clone(),
            };
            commands
                .spawn((
                    ChargenRoot,
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    BackgroundColor(BACKDROP_SCRIM),
                    GlobalZIndex(nvf_play::interface::TOP_MENU_Z),
                    Name::new("Oblivion real-BSA name input"),
                ))
                .with_children(|r| {
                    spawn_text_input_bsa(r, kit_ref, bsa_ref, &view);
                });
        }
        OpenMenu::Oblivion(m) => {
            let sel_race = m.races.get(m.selected_race);
            let hair_name = m
                .hair_options
                .get(m.hair_idx)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| "Default".into());
            let eye_name = m
                .eye_options
                .get(m.eye_idx)
                .map(|(_, n)| n.clone())
                .unwrap_or_else(|| "Default".into());
            let mut face_sliders_pct = [0i16; 6];
            for (dst, &src) in face_sliders_pct.iter_mut().zip(m.face_sliders.iter()) {
                *dst = (src * 100.0).round().clamp(-100.0, 100.0) as i16;
            }
            let view = ChargenCardView {
                draft: m.draft.clone(),
                player_name: m.player_name.clone(),
                female: m.female,
                races: m.races.iter().map(|r| r.name.clone()).collect(),
                classes: m.classes.iter().map(|c| c.name.clone()).collect(),
                birthsigns: m.birthsigns.iter().map(|b| b.name.clone()).collect(),
                selected_race: m.selected_race,
                selected_class: m.selected_class,
                selected_birthsign: m.selected_birthsign,
                race_tab: m.race_tab,
                editing_name: m.editing_name,
                hair_name,
                hair_color_idx: m.hair_color_idx,
                eye_name,
                face_sliders_pct,
                race_attributes: sel_race.map_or([40; 8], |r| r.base_attributes),
                magicka_bonus: sel_race.map_or(0, |r| r.magicka_bonus.round() as i32),
            };
            let menu_label = match m.kind {
                fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu => "Race",
                fnv_game::oblivion_chargen::OblivionMenuKind::ClassMenu => preview.0.as_deref().unwrap_or("Class"),
                fnv_game::oblivion_chargen::OblivionMenuKind::BirthsignMenu => "Birthsign",
                fnv_game::oblivion_chargen::OblivionMenuKind::SewerExitReview => "Sewer Exit Review",
                _ => "Character Chronicle",
            };
            let sewer_cursor = (m.kind == fnv_game::oblivion_chargen::OblivionMenuKind::SewerExitReview)
                .then_some(m.sewer_choice_idx);
            let race = menu_label == "Race";
            commands
                .spawn((
                    ChargenRoot,
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        padding: UiRect::left(Val::Px(if race { 24.0 } else { 0.0 })),
                        align_items: AlignItems::Center,
                        justify_content: if race { JustifyContent::FlexStart } else { JustifyContent::Center },
                        ..default()
                    },
                    GlobalZIndex(nvf_play::interface::TOP_MENU_Z),
                    Name::new("Oblivion real-BSA chargen"),
                ))
                .with_children(|r| {
                    crate::oblivion_menu::submenus::spawn_chargen_panel_for_kind_bsa(
                        r,
                        kit_ref,
                        bsa_ref,
                        &view,
                        Some(menu_label),
                        sewer_cursor,
                    );
                });
        }
        _ => {
            let races = canonical_oblivion_races();
            let classes = canonical_oblivion_classes();
            let birthsigns = canonical_oblivion_birthsigns();
            let view = ChargenCardView {
                draft: None,
                player_name: "Prisoner".into(),
                female: false,
                races: races.into_iter().map(|r| r.name).collect(),
                classes: classes.into_iter().map(|c| c.name).collect(),
                birthsigns: birthsigns.into_iter().map(|b| b.name).collect(),
                selected_race: 0,
                selected_class: 0,
                selected_birthsign: 0,
                ..Default::default()
            };
            commands
                .spawn((
                    ChargenRoot,
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    BackgroundColor(BACKDROP_SCRIM),
                    GlobalZIndex(nvf_play::interface::TOP_MENU_Z),
                    Name::new("Oblivion real-BSA chargen"),
                ))
                .with_children(|r| {
                    spawn_chargen_panel_bsa(r, kit_ref, bsa_ref, &view);
                });
        }
    }
}
}

mod creator_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use nvf_assets::GameData;
    use nvf_play::creator::{CreatorMenu, CreatorRoot, RowView};

/// hides the gameplay HUD underneath; leaves FNV `draw` untouched).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion(
    mut commands: Commands,
    mut st: ResMut<CreatorMenu>,
    roots: Query<Entity, With<CreatorRoot>>,
    mut hud_view: Option<ResMut<nvf_play::hud::HudView>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
) {
    use crate::oblivion_menu::{
        assets::{paths, spawn_bsa_nine_slice},
        style::{spawn_bitmap_text, spawn_bsa_rule, spawn_title, INK_BODY, INK_DARK, MAGICKA_BLUE},
        submenus::{spawn_bsa_hscroll, spawn_real_button, spawn_scroll_part},
    };

    if st.model.is_some() && !st.answered {
        if let Some(hv) = hud_view.as_deref_mut() {
            hv.shown = false;
        }
    }
    if !st.dirty && (!roots.is_empty() || st.model.is_none()) {
        return;
    }
    st.dirty = false;
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(m) = st.model.as_ref().filter(|_| !st.answered) else {
        st.clear_hits();
        return;
    };
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    commands
        .spawn((
            CreatorRoot,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(18.0),
                top: Val::Px(28.0),
                width: Val::Percent(40.0),
                height: Val::Auto,
                ..default()
            },
            GlobalZIndex(nvf_play::interface::TOP_MENU_Z),
            Name::new("Oblivion real-BSA character creator"),
        ))
        .with_children(|r| {
            spawn_bsa_nine_slice(r, bsa_ref, Val::Px(430.0), Val::Px(568.0), 22.0, Color::WHITE, |col| {
                let face = kit_ref.body_face.as_ref().or(kit_ref.subhead_face.as_ref());
                spawn_title(col, kit_ref, "Enter character name.", 21.0, INK_DARK);
                spawn_bsa_rule(col, bsa_ref);
                let rows = m.rows();
                let first = m.row().saturating_sub(3).min(rows.len().saturating_sub(7));
                for (idx, row) in rows.into_iter().enumerate().skip(first).take(7) {
                    let ink = if idx == m.row() { MAGICKA_BLUE } else { INK_BODY };
                    match m.view(row) {
                        RowView::Slider { label, fraction, .. } => {
                            spawn_bitmap_text(col, face, &label, 15.0, ink);
                            spawn_bsa_hscroll(col, Some(bsa_ref), fraction, 24.0);
                        }
                        view => {
                            let (label, value) = match view {
                                RowView::Choice { label, value, .. } | RowView::CustomPreset { label, value, .. } => (label, value),
                                RowView::SavePreset { label, name, .. } => (label, name),
                                RowView::Swatches { label, at, .. } => (label, at.map(|i| (i + 1).to_string()).unwrap_or_default()),
                                RowView::Slider { .. } => continue,
                            };
                            spawn_bitmap_text(col, face, if label == "Sex" { "Gender" } else { &label }, 15.0, ink);
                            col.spawn(Node {
                                width: Val::Percent(100.0), height: Val::Px(34.0),
                                align_items: AlignItems::Center, justify_content: JustifyContent::SpaceBetween,
                                overflow: Overflow::clip(), ..default()
                            }).with_children(|line| {
                                for path in [paths::HSCROLL_LEFT, paths::HSCROLL_RIGHT] {
                                    if path == paths::HSCROLL_RIGHT { spawn_title(line, kit_ref, &value, 18.0, ink); }
                                    line.spawn(Node { width: Val::Px(60.0), height: Val::Px(22.0), ..default() })
                                        .with_children(|cap| spawn_scroll_part(cap, Some(bsa_ref), path));
                                }
                            });
                        }
                    }
                }
                col.spawn(Node { flex_grow: 1.0, ..default() });
                col.spawn(Node { justify_content: JustifyContent::FlexEnd, ..default() }).with_children(|bar| {
                    spawn_real_button(bar, Some(bsa_ref), paths::BUTTON_SHORT_OFF, "Done", 108.0, 32.0, INK_DARK);
                });
            });
        });
}
}

mod dialogue_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use nvf_assets::GameData;
    use nvf_play::dialogue_menu::{DialogueMenu, MenuView};

    pub(crate) fn live_oblivion_disposition(g: &fnv_game::Game<'_>, actor: fnv_sim::FormId) -> u8 {
        fnv_game::oblivion_scripts::effective_disposition(g, actor, fnv_sim::FormId::PLAYER_REF)
            .round()
            .clamp(0.0, 100.0) as u8
    }

/// Oblivion-mode parchment dialogue drawer (leaves FNV `draw` completely untouched).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion(
    mut commands: Commands,
    menu: Res<DialogueMenu>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<crate::oblivion_menu::submenus::OblivionDialogueRoot>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
    mut last_key: Local<Option<(MenuView, usize, u8, u8)>>,
) {
    let actor = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.dialogue.as_ref().map(|c| c.actor))
        .unwrap_or(fnv_sim::FormId(0));

    let (disposition, services) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| {
            let g = &rt.game;
            let disp = live_oblivion_disposition(g, actor);
            let mask = g.services(actor);
            let base_id = g.world.placed.get(actor).map(|p| p.base).unwrap_or(actor);
            let is_npc = g
                .data
                .actors
                .get(&base_id)
                .is_none_or(|d| &d.sig == b"NPC_");
            (
                disp,
                crate::oblivion_menu::submenus::OblivionDialogServices::from_mask(
                    actor, mask, is_npc,
                ),
            )
        })
        .unwrap_or_else(|| {
            (
                50,
                crate::oblivion_menu::submenus::OblivionDialogServices {
                    actor,
                    offers_persuade: true,
                    ..Default::default()
                },
            )
        });

    let key = menu
        .view
        .as_ref()
        .map(|v| (v.clone(), menu.selected, disposition, services.bitmask()));
    if key == *last_key {
        return;
    }
    for e in &roots {
        commands.entity(e).despawn();
    }
    *last_key = key;
    let Some(view) = menu.view.as_ref() else { return };
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    use crate::oblivion_menu::assets::paths;
    for p in [
        paths::DLG_BARTER,
        paths::DLG_BARTER_HIT,
        paths::DLG_GOODBYE,
        paths::DLG_GOODBYE_HIT,
        paths::DLG_PERSUASION,
        paths::DLG_PERSUASION_HIT,
        paths::DLG_RECHARGING,
        paths::DLG_RECHARGING_HIT,
        paths::DLG_REPAIRING,
        paths::DLG_REPAIRING_HIT,
        paths::DLG_SPELL_BARTER,
        paths::DLG_SPELL_BARTER_HIT,
        paths::DLG_TRAINING,
        paths::DLG_TRAINING_HIT,
        paths::DLG_SEL_FULL,
        paths::RIBBON_EMPTY_1,
        paths::RIBBON_FULL_GREEN,
    ] {
        let _ = bsa.get(p, data.as_deref(), &mut images, formats.as_deref());
    }
    crate::oblivion_menu::submenus::spawn_dialogue_parchment_services_bsa(
        &mut commands,
        &kit,
        Some(&*bsa),
        view,
        menu.selected,
        menu.list.as_ref(),
        disposition,
        services,
    );
}
}

mod levelup_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use nvf_assets::GameData;
    use nvf_play::levelup::{LevelUpMenu, LevelUpRoot, OblivionLevelUpBtn, OblivionLevelUpState};
    use nvf_play::script::ScriptState;

/// Oblivion-mode BSA Level-Up parchment drawer (leaves FNV `draw_menu` untouched).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion(
    mut commands: Commands,
    st: Res<LevelUpMenu>,
    obl_lu: Res<OblivionLevelUpState>,
    roots: Query<Entity, With<LevelUpRoot>>,
    script: Option<Res<ScriptState>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
    mut last_key: Local<Option<(bool, u64)>>,
) {
    use crate::oblivion_menu::assets::paths;
    use crate::oblivion_menu::style::{
        body_text, BACKDROP_SCRIM, CRIMSON, INK_DARK, INK_MUTED,
    };
    use crate::oblivion_menu::submenus::{
        spawn_bsa_bg_or_load, spawn_level_up_panel_bsa, LevelUpView,
    };

    let open = st.open.is_some() && !st.answered;
    let key = open.then_some((open, obl_lu.revision));
    if key == *last_key && (!roots.is_empty() || key.is_none()) {
        return;
    }
    *last_key = key;
    for e in &roots {
        commands.entity(e).despawn();
    }
    if !open {
        return;
    }

    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    for tex in [
        paths::LEVEL_UP_BG,
        paths::LEVEL_UP_TRIM,
        paths::SHARED_PAPER_SELECTOR,
        paths::BUTTON_SHORT_OFF,
        paths::BUTTON_SHORT_ON,
    ] {
        let _ = bsa.get(tex, data.as_deref(), &mut images, formats.as_deref());
    }

    let (next_level, attr_skill_ups) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
        .map_or((2, [0; 8]), |o| (o.level + 1, o.level_attr_skill_ups));

    let view = LevelUpView {
        next_level,
        attr_skill_ups,
        chosen: obl_lu.chosen.clone(),
    };
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    commands
        .spawn((
            LevelUpRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(nvf_play::interface::TOP_MENU_Z),
            Name::new("Oblivion real-BSA level-up"),
        ))
        .with_children(|root| {
            spawn_level_up_panel_bsa(root, kit_ref, bsa_ref, &view);
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                justify_content: JustifyContent::Center,
                column_gap: Val::Px(6.0),
                row_gap: Val::Px(4.0),
                max_width: Val::Px(620.0),
                ..default()
            })
            .with_children(|bar| {
                for attr in fnv_game::oblivion_rpg::OblivionAttribute::ALL {
                    let picked = obl_lu.chosen.contains(&attr);
                    let bonus = view.bonus_for(attr);
                    bar.spawn((
                        Node {
                            height: Val::Px(30.0),
                            padding: UiRect::axes(Val::Px(10.0), Val::Px(3.0)),
                            position_type: PositionType::Relative,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        OblivionLevelUpBtn::Toggle(attr),
                        Pickable::default(),
                    ))
                    .with_children(|b| {
                        spawn_bsa_bg_or_load(
                            b,
                            bsa_ref,
                            if picked {
                                paths::BUTTON_SHORT_ON
                            } else {
                                paths::BUTTON_SHORT_OFF
                            },
                            Color::WHITE,
                        );
                        b.spawn(body_text(
                            format!("{} +{bonus}", attr.name()),
                            12.0,
                            if picked { CRIMSON } else { INK_DARK },
                        ));
                    });
                }
                let exit_ready = obl_lu.chosen.len() == 3;
                bar.spawn((
                    Node {
                        height: Val::Px(30.0),
                        padding: UiRect::axes(Val::Px(14.0), Val::Px(3.0)),
                        position_type: PositionType::Relative,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    OblivionLevelUpBtn::Confirm,
                    if exit_ready {
                        Pickable::default()
                    } else {
                        Pickable::IGNORE
                    },
                ))
                .with_children(|b| {
                    spawn_bsa_bg_or_load(
                        b,
                        bsa_ref,
                        if exit_ready {
                            paths::BUTTON_SHORT_ON
                        } else {
                            paths::BUTTON_SHORT_OFF
                        },
                        if exit_ready {
                            Color::WHITE
                        } else {
                            Color::srgba(0.65, 0.62, 0.56, 0.72)
                        },
                    );
                    b.spawn(body_text(
                        if exit_ready {
                            "Exit".to_string()
                        } else {
                            format!("Exit ({}/3)", obl_lu.chosen.len())
                        },
                        12.5,
                        if exit_ready { INK_DARK } else { INK_MUTED },
                    ));
                });
                bar.spawn((
                    Node {
                        height: Val::Px(30.0),
                        padding: UiRect::axes(Val::Px(14.0), Val::Px(3.0)),
                        position_type: PositionType::Relative,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    OblivionLevelUpBtn::Cancel,
                    Pickable::default(),
                ))
                .with_children(|b| {
                    spawn_bsa_bg_or_load(b, bsa_ref, paths::BUTTON_SHORT_OFF, Color::WHITE);
                    b.spawn(body_text("Cancel (Esc)", 12.5, INK_DARK));
                });
            });
        });
}
}

mod menu_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use nvf_assets::GameData;
    use nvf_play::menu::model::{Command, Mode, Side};
    use nvf_play::menu::{ActiveMenu, MenuInput, OblivionContainerBarterRoot};
    use fnv_sim::FormId;
    use nvf_play::sim::SimState;

#[derive(Component, Clone, Copy)]
struct OblivionMenuCmdBtn(Command);

fn on_oblivion_menu_cmd_click(
    click: On<PointerClick>,
    btns: Query<&OblivionMenuCmdBtn>,
    mut out: MessageWriter<MenuInput>,
) {
    if let Ok(btn) = btns.get(click.entity) {
        out.write(MenuInput(btn.0));
    }
}

type OblivionMenuDrawKey = (usize, usize, usize, usize, i64, bool);

/// Oblivion-mode BSA Container / Corpse Loot & Barter parchment drawer
/// (leaves FNV `draw` completely untouched; Inventory is handled by `oblivion_menu::draw_journal`).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion_container_barter(
    mut commands: Commands,
    active: Res<ActiveMenu>,
    roots: Query<Entity, With<OblivionContainerBarterRoot>>,
    sim: Res<SimState>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
    mut last_key: Local<Option<OblivionMenuDrawKey>>,
) {
    use crate::oblivion_menu::assets::paths;
    use crate::oblivion_menu::style::{body_text, BACKDROP_SCRIM, INK_DARK};
    use crate::oblivion_menu::submenus::{
        spawn_bsa_bg_or_load, spawn_container_menu_bsa, BarterMenuView,
        ContainerItemRow, ContainerMenuView, ContainerSection,
    };

    let Some(m) = active
        .0
        .as_ref()
        .filter(|m| matches!(m.mode, Mode::Container(_) | Mode::Barter(_)))
    else {
        if !roots.is_empty() {
            for e in &roots {
                commands.entity(e).despawn();
            }
            *last_key = None;
        }
        return;
    };

    let side_idx = m.focus as usize;
    let active_list = m.list(m.focus);
    let sel = m.selected[side_idx].min(active_list.rows.len().saturating_sub(1));
    let is_barter = matches!(m.mode, Mode::Barter(_));
    let other_side = if m.focus == Side::Container {
        Side::Player
    } else {
        Side::Container
    };
    let key = (
        side_idx,
        sel,
        active_list.rows.len(),
        active_list.rows.iter().map(|row| row.count.max(0) as usize).sum(),
        m.list(Side::Player).rows.len() as i64,
        is_barter,
    );
    if *last_key == Some(key) && !roots.is_empty() {
        return;
    }
    *last_key = Some(key);
    for e in &roots {
        commands.entity(e).despawn();
    }

    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    for tex in [
        paths::CONT_BG,
        paths::CONT_BOX_BG_1,
        paths::CONT_BTN_SHORT_OFF,
        paths::CONT_ICON_CONT_ON,
        paths::CONT_ICON_CONT_OFF,
        paths::CONT_ICON_INV_ON,
        paths::CONT_ICON_INV_OFF,
        paths::CONT_SELECT_FRAME,
        paths::BUTTON_SHORT_OFF,
    ] {
        let _ = bsa.get(tex, data.as_deref(), &mut images, formats.as_deref());
    }

    let items: Vec<ContainerItemRow> = active_list
        .rows
        .iter()
        .map(|row| {
            let section = match row.kind {
                Some(fnv_sim::forms::ItemKind::Weapon | fnv_sim::forms::ItemKind::Ammo) => {
                    ContainerSection::Weapons
                }
                Some(fnv_sim::forms::ItemKind::Armor) => ContainerSection::Armor,
                Some(fnv_sim::forms::ItemKind::Aid) => ContainerSection::Alchemy,
                _ => ContainerSection::Misc,
            };
            let icon_raw = row.icon.clone().or_else(|| {
                sim.forms.get(row.item).and_then(|b| match &b.data {
                    fnv_sim::forms::BaseData::Item(it) => it.icon.clone(),
                    _ => None,
                })
            });
            ContainerItemRow {
                name: row.name.clone(),
                count: row.count.max(1) as u32,
                value: row.value.unwrap_or(0),
                weight: row.weight.unwrap_or(0.0),
                power: None,
                condition: row.condition.map(|c| (c * 100.0).round() as u32),
                section,
                icon_raw,
            }
        })
        .collect();

    let player_gold = sim
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
        .and_then(|inv| {
            inv.iter()
                .find(|(id, _)| *id == fnv_game::oblivion_scripts::GOLD_001)
                .map(|(_, c)| c)
        })
        .unwrap_or(0)
        .max(0) as u32;
    let carry_weight = m.list(Side::Player).weight as f32;
    let max_weight = 200.0;
    let title = match m.mode {
        Mode::Container(id) | Mode::Barter(id) => sim
            .base_of(id.0)
            .and_then(|b| sim.name(b))
            .map(|n| n.into_owned())
            .unwrap_or_else(|| {
                if is_barter {
                    "Merchant".to_string()
                } else {
                    "Container".to_string()
                }
            }),
        Mode::Inventory => "Inventory".to_string(),
    };
    let showing_container = m.focus == Side::Container;
    let merchant_gold = 800u32;
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    commands
        .spawn((
            OblivionContainerBarterRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(98),
            Name::new("Oblivion real-BSA container/barter"),
        ))
        .with_children(|root| {
            if is_barter {
                let view = BarterMenuView {
                    merchant_name: title,
                    merchant_gold,
                    player_gold,
                    buy_tab: showing_container,
                    haggle_pct: 0,
                    selected: sel,
                    items,
                };
                // Route Barter clicks in shared Menu mode directly into `MenuInput` once (`P1-B2`).
                let active_side = if showing_container { Side::Container } else { Side::Player };
                let mut on_row = |ec: &mut EntityCommands, idx: usize| {
                    ec.insert((OblivionMenuCmdBtn(Command::Select(active_side, idx)), Pickable::default()))
                        .observe(on_oblivion_menu_cmd_click);
                };
                let mut on_buy_tab = |ec: &mut EntityCommands| {
                    ec.insert((OblivionMenuCmdBtn(Command::Focus(Side::Container)), Pickable::default()))
                        .observe(on_oblivion_menu_cmd_click);
                };
                let mut on_sell_tab = |ec: &mut EntityCommands| {
                    ec.insert((OblivionMenuCmdBtn(Command::Focus(Side::Player)), Pickable::default()))
                        .observe(on_oblivion_menu_cmd_click);
                };
                let mut on_confirm = |ec: &mut EntityCommands| {
                    ec.insert((OblivionMenuCmdBtn(Command::Accept), Pickable::default()))
                        .observe(on_oblivion_menu_cmd_click);
                };
                let mut on_close = |ec: &mut EntityCommands| {
                    ec.insert((OblivionMenuCmdBtn(Command::Close), Pickable::default()))
                        .observe(on_oblivion_menu_cmd_click);
                };
                let mut hooks = crate::oblivion_menu::submenus::BarterControlHooks {
                    on_row: Some(&mut on_row),
                    on_buy_tab: Some(&mut on_buy_tab),
                    on_sell_tab: Some(&mut on_sell_tab),
                    on_haggle_down: None,
                    on_haggle_up: None,
                    on_confirm: Some(&mut on_confirm),
                    on_close: Some(&mut on_close),
                };
                crate::oblivion_menu::submenus::spawn_barter_menu_with_hooks_bsa(
                    root,
                    kit_ref,
                    bsa_ref,
                    &view,
                    &mut hooks,
                );
            } else {
                let view = ContainerMenuView {
                    title,
                    showing_container,
                    player_gold,
                    carry_weight,
                    max_weight,
                    selected: sel,
                    items,
                };
                spawn_container_menu_bsa(root, kit_ref, bsa_ref, &view);
            }
            // Live clickable controls wired directly into `MenuInput` for Barter.
            // Container already renders its inner Take All / toggle / Exit footer cleanly
            // inside its parchment shell, and responds to E / A / Tab / Esc.
            if is_barter {
                root.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(8.0),
                    ..default()
                })
                .with_children(|bar| {
                    let actions: [(&str, Command); 4] = [
                        ("Queue Item (E)", Command::One),
                        ("Switch Side (A/D)", Command::Focus(other_side)),
                        ("Accept Trade (F)", Command::Accept),
                        ("Exit (Esc)", Command::Close),
                    ];
                    for (label, cmd) in actions {
                        bar.spawn((
                            Node {
                                height: Val::Px(32.0),
                                padding: UiRect::axes(Val::Px(12.0), Val::Px(4.0)),
                                position_type: PositionType::Relative,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            OblivionMenuCmdBtn(cmd),
                            Pickable::default(),
                        ))
                        .with_children(|b| {
                            spawn_bsa_bg_or_load(b, bsa_ref, paths::BUTTON_SHORT_OFF, Color::WHITE);
                            b.spawn(body_text(label, 12.5, INK_DARK));
                        })
                        .observe(on_oblivion_menu_cmd_click);
                    }
                });
            }
        });
}
}

mod message_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use nvf_assets::GameData;
    use nvf_play::message_menu::{BoxRoot, MessagePanel, PanelView};
    use nvf_play::script_hud::BoxButton;
    use nvf_play::ui_pointer::Button;

/// Oblivion-mode BSA MessageBox parchment drawer (leaves FNV `draw` untouched).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion(
    mut commands: Commands,
    panel: Res<MessagePanel>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<BoxRoot>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
    mut shown: Local<Option<(PanelView, usize)>>,
) {
    use crate::oblivion_menu::assets::paths;
    use crate::oblivion_menu::style::{body_text, BACKDROP_SCRIM, INK_DARK};
    use crate::oblivion_menu::submenus::{
        spawn_bsa_bg_or_load, spawn_message_box_bsa, MessageBoxView,
    };

    let key = panel.view.as_ref().map(|v| (v.clone(), panel.selected));
    if key == *shown && (!roots.is_empty() || key.is_none()) {
        return;
    }
    *shown = key;
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(view) = panel.view.as_ref() else { return };
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    for tex in [
        paths::MSG_BG,
        paths::MSG_FRAME_TOP,
        paths::MSG_FRAME_BOTTOM,
        paths::BUTTON_SHORT_OFF,
        paths::BUTTON_SHORT_ON,
    ] {
        let _ = bsa.get(tex, data.as_deref(), &mut images, formats.as_deref());
    }

    let buttons = if view.buttons.is_empty() {
        vec!["OK".to_string()]
    } else {
        view.buttons.clone()
    };
    let msg_view = MessageBoxView {
        title: view.title.clone().unwrap_or_default(),
        body: view.text.clone(),
        buttons: buttons.clone(),
        selected: panel.selected,
    };
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    commands
        .spawn((
            BoxRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(108),
            Name::new("Oblivion real-BSA message box"),
        ))
        .with_children(|root| {
            spawn_message_box_bsa(root, kit_ref, bsa_ref, &msg_view);
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Wrap,
                justify_content: JustifyContent::Center,
                column_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|bar| {
                for (i, label) in buttons.iter().enumerate() {
                    let tex = if i == panel.selected {
                        paths::BUTTON_SHORT_ON
                    } else {
                        paths::BUTTON_SHORT_OFF
                    };
                    bar.spawn((
                        Button,
                        BoxButton(i),
                        Node {
                            min_width: Val::Px(96.0),
                            height: Val::Px(32.0),
                            padding: UiRect::axes(Val::Px(12.0), Val::Px(4.0)),
                            position_type: PositionType::Relative,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|b| {
                        spawn_bsa_bg_or_load(b, bsa_ref, tex, Color::WHITE);
                        b.spawn(body_text(label, 13.0, INK_DARK));
                    });
                }
            });
        });
}
}

mod quick_loot_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use nvf_assets::GameData;
    use nvf_play::quick_loot::{OblivionQuickLootRoot, QuickLoot, VISIBLE};
    use nvf_play::PlayState;


/// Oblivion-mode parchment Quick Loot overlay (leaves FNV amber `draw` untouched).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion(
    mut commands: Commands,
    state: Res<State<PlayState>>,
    ql: Res<QuickLoot>,
    hidden: Option<Res<nvf_play::hud::HudHidden>>,
    roots: Query<Entity, With<OblivionQuickLootRoot>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
    mut last_key: Local<Option<(u32, usize, usize, bool)>>,
) {
    use crate::oblivion_menu::assets::{paths, spawn_bsa_nine_slice};
    use crate::oblivion_menu::style::{
        body_text, spawn_rule, spawn_title, CRIMSON, GOLD_ACCENT, INK_DARK, INK_MUTED,
    };

    let playing = *state.get() == PlayState::Playing;
    let shown = ql.shown.as_ref().filter(|_| playing && !hidden.is_some_and(|h| h.on));
    let key = shown.map(|s| (s.target, s.selected(), s.rows().len(), s.crime));
    if key == *last_key {
        return;
    }
    *last_key = key;
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(s) = shown else { return };
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    for p in [
        paths::GEN_CENTER,
        paths::GEN_TL,
        paths::GEN_TR,
        paths::GEN_BL,
        paths::GEN_BR,
        paths::GEN_EDGE_TOP,
        paths::GEN_EDGE_BOTTOM,
        paths::GEN_EDGE_LEFT,
        paths::GEN_EDGE_RIGHT,
    ] {
        let _ = bsa.get(p, data.as_deref(), &mut images, formats.as_deref());
    }

    let sel = s.selected();
    let first = s.first();
    let visible_rows = s.rows().len().saturating_sub(first).clamp(1, VISIBLE);
    let card_w = 344.0f32;
    let card_h = 98.0 + visible_rows as f32 * 30.0;
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    commands
        .spawn((
            OblivionQuickLootRoot,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(55.0),
                top: Val::Percent(40.0),
                width: Val::Px(card_w),
                height: Val::Px(card_h),
                ..default()
            },
            GlobalZIndex(70),
            Pickable::IGNORE,
            Name::new("Oblivion parchment quick loot"),
        ))
        .with_children(|root| {
            spawn_bsa_nine_slice(
                root,
                bsa_ref,
                Val::Px(card_w),
                Val::Px(card_h),
                18.0,
                Color::WHITE.with_alpha(0.97),
                |card| {
                    card.spawn(Node {
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween,
                        padding: UiRect::new(Val::Px(14.0), Val::Px(14.0), Val::Px(10.0), Val::Px(10.0)),
                        row_gap: Val::Px(4.0),
                        overflow: Overflow::clip(),
                        ..default()
                    })
                    .with_children(|inner| {
                        // Header row (container name + position counter)
                        inner
                            .spawn(Node {
                                width: Val::Percent(100.0),
                                flex_shrink: 0.0,
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(8.0),
                                ..default()
                            })
                            .with_children(|hdr| {
                                spawn_title(
                                    hdr,
                                    kit_ref,
                                    &s.title,
                                    16.0,
                                    if s.crime { CRIMSON } else { INK_DARK },
                                );
                                if !s.rows().is_empty() {
                                    hdr.spawn(body_text(
                                        format!("{}/{}", sel + 1, s.rows().len()),
                                        11.5,
                                        INK_MUTED,
                                    ));
                                }
                            });
                        spawn_rule(inner);

                        // Item rows container
                        inner
                            .spawn(Node {
                                width: Val::Percent(100.0),
                                flex_grow: 1.0,
                                min_height: Val::Px(0.0),
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(3.0),
                                overflow: Overflow::clip(),
                                ..default()
                            })
                            .with_children(|list| {
                                if s.rows().is_empty() {
                                    list.spawn(body_text("Empty", 13.0, INK_MUTED));
                                } else {
                                    for (idx, row) in
                                        s.rows().iter().enumerate().skip(first).take(VISIBLE)
                                    {
                                        let is_sel = idx == sel;
                                        list.spawn((
                                            Node {
                                                width: Val::Percent(100.0),
                                                height: Val::Px(26.0),
                                                flex_shrink: 0.0,
                                                flex_direction: FlexDirection::Row,
                                                justify_content: JustifyContent::SpaceBetween,
                                                align_items: AlignItems::Center,
                                                column_gap: Val::Px(8.0),
                                                padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                                                border: UiRect::left(Val::Px(if is_sel { 3.0 } else { 0.0 })),
                                                overflow: Overflow::clip(),
                                                ..default()
                                            },
                                            BorderColor::all(if s.crime { CRIMSON } else { GOLD_ACCENT }),
                                            BackgroundColor(if is_sel {
                                                Color::srgba(0.56, 0.34, 0.14, 0.24)
                                            } else {
                                                Color::NONE
                                            }),
                                        ))
                                        .with_children(|r| {
                                            let label = if row.count > 1 {
                                                format!("{} ({})", row.name, row.count)
                                            } else {
                                                row.name.clone()
                                            };
                                            r.spawn(Node {
                                                flex_grow: 1.0,
                                                min_width: Val::Px(0.0),
                                                overflow: Overflow::clip(),
                                                ..default()
                                            })
                                            .with_children(|left| {
                                                left.spawn(body_text(
                                                    label,
                                                    13.0,
                                                    if s.crime { CRIMSON } else { INK_DARK },
                                                ));
                                            });
                                            if let Some(v) = row.value {
                                                r.spawn(Node {
                                                    flex_shrink: 0.0,
                                                    ..default()
                                                })
                                                .with_children(|right| {
                                                    right.spawn(body_text(
                                                        format!("{v}g"),
                                                        12.0,
                                                        INK_MUTED,
                                                    ));
                                                });
                                            }
                                        });
                                    }
                                }
                            });

                        spawn_rule(inner);
                        // Dedicated non-clipping bottom prompt footer
                        inner
                            .spawn(Node {
                                width: Val::Percent(100.0),
                                flex_shrink: 0.0,
                                flex_direction: FlexDirection::Row,
                                justify_content: JustifyContent::Center,
                                align_items: AlignItems::Center,
                                ..default()
                            })
                            .with_children(|foot| {
                                foot.spawn(body_text(
                                    if s.crime {
                                        "E: Steal  |  R: Open"
                                    } else {
                                        "E: Take  |  R: Open"
                                    },
                                    11.5,
                                    INK_MUTED,
                                ));
                            });
                    });
                },
            );
        });
}
}

mod repair_hook {
    use bevy::image::CompressedImageFormatSupport;
    use bevy::prelude::*;
    use nvf_assets::GameData;
    use nvf_play::repair::{view, RepairButton, RepairRoot, RepairServices};
    use nvf_play::script::ScriptState;
    use nvf_play::sim::SimState;
    use nvf_play::ui_pointer::Button;

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_oblivion(
    mut commands: Commands,
    mut menu: ResMut<RepairServices>,
    script: Option<ResMut<ScriptState>>,
    mut sim: ResMut<SimState>,
    combat: Option<Res<nvf_play::combat::Combat>>,
    roots: Query<Entity, With<RepairRoot>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut kit: Local<crate::oblivion_menu::style::OblivionUiKit>,
    mut bsa: Local<crate::oblivion_menu::assets::OblivionBsaAssets>,
) {
    use crate::oblivion_menu::assets::paths;
    use crate::oblivion_menu::style::{body_text, BACKDROP_SCRIM, INK_DARK};
    use crate::oblivion_menu::submenus::{
        spawn_bsa_bg_or_load, spawn_repair_panel_bsa, RepairView,
    };

    let Some(open) = menu.0.as_mut() else {
        for e in &roots {
            commands.entity(e).despawn();
        }
        return;
    };
    let Some(rt) = script.and_then(|s| s.into_inner().rt.as_mut()) else {
        return;
    };
    let v = view(rt, &mut sim, combat.as_deref(), open);
    if open.drawn.as_ref() == Some(&v) && !roots.is_empty() {
        return;
    }
    for e in &roots {
        commands.entity(e).despawn();
    }
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());
    for tex in [
        paths::REPAIR_BG,
        paths::RIBBON_EMPTY_1,
        paths::RIBBON_FULL_GREEN,
        paths::BUTTON_LONG_OFF,
        paths::BUTTON_SHORT_OFF,
    ] {
        let _ = bsa.get(tex, data.as_deref(), &mut images, formats.as_deref());
    }

    let repair_view = RepairView {
        hammer_count: 1,
        armorer_skill: v.skill.clamp(0, 100) as u8,
        items: v
            .rows
            .iter()
            .map(|r| (r.name.clone(), r.condition))
            .collect(),
        selected: v.selected,
        scroll_offset: v.selected.saturating_sub(6),
    };
    let total_cost = v.total;
    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    commands
        .spawn((
            RepairRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(nvf_play::interface::TOP_MENU_Z),
            Name::new("Oblivion real-BSA repair"),
        ))
        .with_children(|root| {
            spawn_repair_panel_bsa(root, kit_ref, bsa_ref, &repair_view);
            root.spawn(Node {
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(10.0),
                ..default()
            })
            .with_children(|bar| {
                for (label, btn) in [
                    (format!("Repair All ({total_cost}g) (A)"), RepairButton::All),
                    ("Done (E/Esc)".to_string(), RepairButton::Done),
                ] {
                    bar.spawn((
                        Button,
                        btn,
                        Node {
                            height: Val::Px(32.0),
                            padding: UiRect::axes(Val::Px(12.0), Val::Px(4.0)),
                            position_type: PositionType::Relative,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                    ))
                    .with_children(|b| {
                        spawn_bsa_bg_or_load(b, bsa_ref, paths::BUTTON_LONG_OFF, Color::WHITE);
                        b.spawn(body_text(label, 12.5, INK_DARK));
                    });
                }
            });
        });

    open.drawn = Some(v);
}
}

mod tab_sfx_hook {
    use bevy::prelude::*;
    use nvf_play::menu::model::Mode;
    use nvf_play::menu::ActiveMenu;
    use nvf_play::ui_sounds::{UiEvent, UiMenu, UiSound};

    pub(super) fn oblivion_journal_tab_sfx(
        active: Option<Res<ActiveMenu>>,
        obl_menu: Option<Res<crate::oblivion_menu::OblivionMenuState>>,
        mut last_obl_tab: Local<Option<crate::oblivion_menu::OblivionTab>>,
        mut out: MessageWriter<UiSound>,
    ) {
        let Some(om) = obl_menu.as_deref() else { return };
        let in_inv = active
            .as_deref()
            .and_then(|a| a.0.as_ref())
            .is_some_and(|m| m.mode == Mode::Inventory);
        if in_inv {
            if let Some(prev) = *last_obl_tab {
                if prev != om.tab {
                    out.write(UiSound {
                        menu: UiMenu::Inventory,
                        event: UiEvent::Switch,
                    });
                }
            }
            *last_obl_tab = Some(om.tab);
        } else {
            *last_obl_tab = None;
        }
    }
}
