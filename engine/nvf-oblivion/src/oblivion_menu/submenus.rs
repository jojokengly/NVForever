//! All 13 Oblivion interactive sub-menus backed by 100% real vanilla BSA DDS artwork
//! (Gate 1 — zero fake flat solid-color boxes, zero `unsafe`, zero `.unwrap()`/`.expect()`):
//!
//!  1. Container / Corpse Loot (`ref_05`, `ref_06`)
//!  2. Multi-Page Illustrated Book / Scroll Reader
//!  3. Dialogue (LIVE-hooked from `dialogue_menu.rs` via [`spawn_dialogue_parchment`])
//!  4. Persuasion Wheel (`PERS_FRAME`, `PERS_GLASS`, `PERS_ADMIRE_*`, `PERS_SELECTOR`, `PERS_BALL`)
//!  5. Barter / Haggle (`CONT_BG` + `HSCROLL_*` haggle slider + Buy/Sell tabs)
//!  6. Tumbler Lockpicking (LIVE-hooked from `lockpick.rs` via [`draw_lockpick`])
//!  7. Alchemy (`ALCHEMY_BG` 1024×1024)
//!  8. Winged-Gold Spellmaking & Enchanting Altars (`ref_14`, `ref_15`)
//!  9. Armor Repair & Recharge (`REPAIR_BG`, `RECHARGE_BG`)
//! 10. Sleep / Wait (`GEN_*` 9-slice + `HSCROLL_*` 1–24h slider)
//! 11. Level-Up (`LEVEL_UP_BG` + `LEVEL_UP_TRIM` + attribute icons + `+1..+5`)
//! 12. Chargen (real 13 Birthsigns + 21 Classes + Custom Class + Race/FaceGen)
//! 13. MessageBox / TextInput (`MSG_BG`, `MSG_FRAME_TOP/BOTTOM`, `BUTTON_SHORT_OFF/ON`)

use super::assets::{
    attribute_icon_path, birthsign_large_icon_path, class_small_icon_path, magic_effect_icon_path,
    normalize_icon_path, paths, spawn_bsa_bg_layer, spawn_bsa_image, spawn_bsa_ribbon_meter,
    OblivionBsaAssets,
};
use super::style::{
    body_text, spawn_rule, spawn_title, OblivionUiKit, BACKDROP_SCRIM, CRIMSON, FATIGUE_GREEN,
    INK_BODY, INK_DARK, INK_MUTED, MAGICKA_BLUE,
};
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::oblivion_magic::MagicSchool;
use fnv_game::oblivion_rpg::{attribute_multiplier, OblivionAttribute};
use fnv_game::oblivion_systems::{LockTier, PersuasionAction, PersuasionWheel};
use nvf_assets::GameData;

// =============================================================================
// Shared Real-BSA Lazy-Hydration Helpers (Zero Missing Textures, Zero Panic)
// =============================================================================

/// Deferred BSA texture request resolved at the end of the frame against `GameData`
/// and cached inside `OblivionBsaAssets`.
#[derive(Component, Clone, Debug)]
struct BsaImgSlot {
    path: String,
    tint: Color,
}

fn hydrate_bsa_img_slots(world: &mut World) {
    let mut query = world.query::<(Entity, &BsaImgSlot)>();
    let pending: Vec<(Entity, String, Color)> = query
        .iter(world)
        .map(|(e, s)| (e, s.path.clone(), s.tint))
        .collect();
    if pending.is_empty() {
        return;
    }
    if !world.contains_resource::<OblivionBsaAssets>() {
        world.init_resource::<OblivionBsaAssets>();
    }
    let mut resolved = Vec::with_capacity(pending.len());
    world.resource_scope(|world, mut bsa: Mut<OblivionBsaAssets>| {
        world.resource_scope(|world, mut images: Mut<Assets<Image>>| {
            let data = world.get_resource::<GameData>();
            let formats = world.get_resource::<CompressedImageFormatSupport>();
            for (entity, path, tint) in pending {
                let handle = bsa.get(&path, data, &mut images, formats);
                resolved.push((entity, handle, tint, super::assets::button_rect(&path)));
            }
        });
    });
    for (entity, handle, tint, rect) in resolved {
        if let Ok(mut ec) = world.get_entity_mut(entity) {
            ec.remove::<BsaImgSlot>();
            if let Some(h) = handle {
                ec.insert(ImageNode {
                    rect,
                    color: tint,
                    image_mode: NodeImageMode::Stretch,
                    ..ImageNode::new(h)
                });
            }
        }
    }
}

/// Spawn a full-bleed real BSA background layer (`ImageNode` immediately if cached,
/// otherwise queued for same-frame hydration via `GameData`).
pub(crate) fn spawn_bsa_bg_or_load(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    path: &str,
    tint: Color,
) {
    if let Some(h) = bsa.peek(path) {
        if let Some(rect) = super::assets::button_rect(path) {
            p.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                ImageNode { rect: Some(rect), color: tint, ..ImageNode::new(h) },
                Pickable::IGNORE,
            ));
        } else {
            spawn_bsa_bg_layer(p, h, tint);
        }
    } else {
        queue_bsa_bg(p, path, tint);
    }
}

/// Spawn a sized real BSA image (`ImageNode` immediately if cached, otherwise queued
/// for same-frame hydration via `GameData`).
pub(crate) fn spawn_bsa_img_or_load(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    path: &str,
    width: Val,
    height: Val,
    tint: Color,
) {
    if let Some(h) = bsa.peek(path) {
        spawn_bsa_image(p, h, width, height, tint);
    } else {
        queue_bsa_img(p, path, width, height, tint);
    }
}

/// Queue a full-bleed real BSA background texture without requiring `&OblivionBsaAssets`.
fn queue_bsa_bg(p: &mut ChildSpawnerCommands, path: &str, tint: Color) {
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        },
        BsaImgSlot {
            path: path.to_string(),
            tint,
        },
        Pickable::IGNORE,
    ));
    p.commands().queue(hydrate_bsa_img_slots);
}

/// Queue a sized real BSA image without requiring `&OblivionBsaAssets`.
fn queue_bsa_img(p: &mut ChildSpawnerCommands, path: &str, width: Val, height: Val, tint: Color) {
    p.spawn((
        Node {
            width,
            height,
            flex_shrink: 0.0,
            ..default()
        },
        BsaImgSlot {
            path: path.to_string(),
            tint,
        },
        Pickable::IGNORE,
    ));
    p.commands().queue(hydrate_bsa_img_slots);
}

/// Spawn a real BSA 9-slice generic ornamental frame using cached or lazy-loaded textures.
fn spawn_gen_nine_slice<F>(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    width: Val,
    height: Val,
    border_px: f32,
    center_tint: Color,
    content: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    if let Some(cache) = bsa {
        return super::assets::spawn_bsa_nine_slice(p, cache, width, height, border_px, center_tint, content);
    }
    let bg = queue_bsa_bg;
    p.spawn(Node {
        width,
        height,
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        padding: UiRect::all(Val::Px(border_px)),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        bg(root, paths::GEN_CENTER, center_tint);
        // Horizontal edges
        root.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(border_px),
                right: Val::Px(border_px),
                top: Val::Px(0.0),
                height: Val::Px(border_px),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|e| bg(e, paths::GEN_EDGE_TOP, Color::WHITE));
        root.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(border_px),
                right: Val::Px(border_px),
                bottom: Val::Px(0.0),
                height: Val::Px(border_px),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|e| bg(e, paths::GEN_EDGE_BOTTOM, Color::WHITE));
        // Vertical edges
        root.spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(border_px),
                bottom: Val::Px(border_px),
                left: Val::Px(0.0),
                width: Val::Px(border_px),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|e| bg(e, paths::GEN_EDGE_LEFT, Color::WHITE));
        root.spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(border_px),
                bottom: Val::Px(border_px),
                right: Val::Px(0.0),
                width: Val::Px(border_px),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|e| bg(e, paths::GEN_EDGE_RIGHT, Color::WHITE));
        // Corners
        for (path, l, r, t, b) in [
            (paths::GEN_TL, Val::Px(0.0), Val::Auto, Val::Px(0.0), Val::Auto),
            (paths::GEN_TR, Val::Auto, Val::Px(0.0), Val::Px(0.0), Val::Auto),
            (paths::GEN_BL, Val::Px(0.0), Val::Auto, Val::Auto, Val::Px(0.0)),
            (paths::GEN_BR, Val::Auto, Val::Px(0.0), Val::Auto, Val::Px(0.0)),
        ] {
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: l,
                    right: r,
                    top: t,
                    bottom: b,
                    width: Val::Px(border_px),
                    height: Val::Px(border_px),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|c| bg(c, path, Color::WHITE));
        }
        content(root);
    });
}

/// Spawn a full-bleed real BSA background layer cropped to its painted top-left UV
/// sub-rect `(0..u_frac, 0..v_frac)` so DDS textures with power-of-2 transparent
/// padding fill their container cleanly with zero drift.
fn spawn_bsa_bg_cropped(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    path: &str,
    u_frac: f32,
    v_frac: f32,
    tint: Color,
) {
    let u_pct = 100.0 / u_frac.max(0.05);
    let v_pct = 100.0 / v_frac.max(0.05);
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            overflow: Overflow::clip(),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|clip| {
        clip.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(u_pct),
                height: Val::Percent(v_pct),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|inner| {
            if let Some(cache) = bsa {
                spawn_bsa_bg_or_load(inner, cache, path, tint);
            } else {
                queue_bsa_bg(inner, path, tint);
            }
        });
    });
}

/// Spawn a sized real BSA image cropped to its painted top-left UV sub-rect.
#[allow(clippy::too_many_arguments)]
fn spawn_bsa_img_cropped(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    path: &str,
    width: Val,
    height: Val,
    u_frac: f32,
    v_frac: f32,
    tint: Color,
) {
    let u_pct = 100.0 / u_frac.max(0.05);
    let v_pct = 100.0 / v_frac.max(0.05);
    p.spawn((
        Node {
            width,
            height,
            position_type: PositionType::Relative,
            overflow: Overflow::clip(),
            flex_shrink: 0.0,
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|clip| {
        clip.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(u_pct),
                height: Val::Percent(v_pct),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|inner| {
            if let Some(cache) = bsa {
                spawn_bsa_bg_or_load(inner, cache, path, tint);
            } else {
                queue_bsa_bg(inner, path, tint);
            }
        });
    });
}

/// Crisp white/cream Oblivion overlay text with bold dark outline shadow (no opaque box).
fn outlined_text(
    text: impl Into<String>,
    size_u: f32,
    color: Color,
) -> super::style::SerifLabel {
    let mut label = body_text(text, size_u, color);
    label.outlined = true;
    label
}

/// Spawn a real BSA Oblivion parchment button (`BUTTON_SHORT/LONG_OFF/ON` or `CONT_BTN_*`)
/// cropped to its painted plate so text sits centered on the real parchment button.
pub(crate) fn spawn_real_button(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    tex_path: &str,
    label: &str,
    width_px: f32,
    height_px: f32,
    text_color: Color,
) {
    spawn_real_button_with_action(p, bsa, tex_path, label, width_px, height_px, text_color, None);
}

/// Reusable scrollable-list viewport helper shared across Alchemy, Spellmaking,
/// Enchanting, Repair, and Recharge (`T141` / `P1-B7`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollViewport {
    pub offset: usize,
    pub page_size: usize,
}

impl ScrollViewport {
    pub const fn new(offset: usize, page_size: usize) -> Self {
        Self { offset, page_size }
    }

    pub fn max_offset(self, total: usize) -> usize {
        total.saturating_sub(self.page_size.max(1))
    }

    pub fn clamped_offset(self, total: usize) -> usize {
        self.offset.min(self.max_offset(total))
    }

    pub fn scroll_by(offset: &mut usize, delta: i32, total: usize, page_size: usize) {
        let max_off = total.saturating_sub(page_size.max(1));
        if delta < 0 {
            *offset = offset.saturating_sub(delta.unsigned_abs() as usize).min(max_off);
        } else {
            *offset = offset.saturating_add(delta as usize).min(max_off);
        }
    }

    pub fn range(self, total: usize) -> std::ops::Range<usize> {
        let start = self.clamped_offset(total);
        let end = (start + self.page_size.max(1)).min(total);
        start..end
    }
}

/// Spawns compact clickable Up/Down scroll controls when a list exceeds `page_size`.
fn spawn_list_scroll_bar(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    column: u8,
    offset: usize,
    page_size: usize,
    total: usize,
) {
    if total <= page_size {
        return;
    }
    let vp = ScrollViewport::new(offset, page_size);
    let r = vp.range(total);
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::axes(Val::Px(4.0), Val::Px(1.0)),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|bar| {
        spawn_real_button_with_action(
            bar,
            bsa,
            paths::BUTTON_SHORT_OFF,
            "Up",
            48.0,
            22.0,
            INK_DARK,
            Some(super::live_submenus::SubmenuAction::ScrollList { column, delta: -1 }),
        );
        bar.spawn((
            body_text(format!("{}-{} / {total}", r.start + 1, r.end), 11.0, INK_MUTED),
            Pickable::IGNORE,
        ));
        spawn_real_button_with_action(
            bar,
            bsa,
            paths::BUTTON_SHORT_OFF,
            "Down",
            56.0,
            22.0,
            INK_DARK,
            Some(super::live_submenus::SubmenuAction::ScrollList { column, delta: 1 }),
        );
    });
}

/// Variant of [`spawn_real_button`] that optionally attaches a clickable
/// [`super::live_submenus::SubmenuAction`] directly onto the in-frame button.
///
/// Only action-bearing buttons are pickable (`Pickable::default()`); decorative
/// actionless buttons use `Pickable::IGNORE` (`T141` / `P2-B8`).
#[allow(clippy::too_many_arguments)]
fn spawn_real_button_with_action(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    tex_path: &str,
    label: &str,
    width_px: f32,
    height_px: f32,
    text_color: Color,
    action: Option<super::live_submenus::SubmenuAction>,
) {
    let pickable = if action.is_some() {
        Pickable::default()
    } else {
        Pickable::IGNORE
    };
    let mut ec = p.spawn((
        Node {
            width: Val::Px(width_px),
            height: Val::Px(height_px),
            position_type: PositionType::Relative,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            flex_shrink: 0.0,
            ..default()
        },
        pickable,
    ));
    if let Some(act) = action {
        ec.insert(act);
    }
    ec.with_children(|btn| {
        if let Some(cache) = bsa {
            spawn_bsa_bg_or_load(btn, cache, tex_path, Color::WHITE);
        } else {
            queue_bsa_bg(btn, tex_path, Color::WHITE);
        }
        btn.spawn((body_text(label, 15.0, text_color), ZIndex(1), Pickable::IGNORE));
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_real_button_with_hook(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    tex_path: &str,
    label: &str,
    width_px: f32,
    height_px: f32,
    text_color: Color,
    hook: Option<&mut dyn FnMut(&mut EntityCommands)>,
) {
    let pickable = if hook.is_some() {
        Pickable::default()
    } else {
        Pickable::IGNORE
    };
    let mut ec = p.spawn((
        Node {
            width: Val::Px(width_px),
            height: Val::Px(height_px),
            position_type: PositionType::Relative,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            flex_shrink: 0.0,
            ..default()
        },
        pickable,
    ));
    if let Some(h) = hook {
        h(&mut ec);
    }
    ec.with_children(|btn| {
        if let Some(cache) = bsa {
            spawn_bsa_bg_or_load(btn, cache, tex_path, Color::WHITE);
        } else {
            queue_bsa_bg(btn, tex_path, Color::WHITE);
        }
        btn.spawn((body_text(label, 15.0, text_color), ZIndex(1), Pickable::IGNORE));
    });
}

// [observed: Oblivion - Textures - Compressed.bsa, shared/horizontal_scrollbar_*.dds]
// The line ends at texel 723. Stretching the entire DDS leaves a gap before the right cap.
pub(crate) fn spawn_scroll_part(p: &mut ChildSpawnerCommands, bsa: Option<&OblivionBsaAssets>, path: &str) {
    let (u, v) = match path {
        paths::HSCROLL_LEFT => (50.0 / 64.0, 37.0 / 64.0),
        paths::HSCROLL_RIGHT => (51.0 / 64.0, 42.0 / 64.0),
        paths::HSCROLL_LINE => (723.0 / 1024.0, 1.0),
        paths::HSCROLL_MARKER => (40.0 / 64.0, 34.0 / 64.0),
        _ => (1.0, 1.0),
    };
    spawn_bsa_bg_cropped(p, bsa, path, u, v, Color::WHITE);
}

/// Spawn an authentic gold horizontal slider (`HSCROLL_LEFT` + `HSCROLL_LINE` + `HSCROLL_MARKER`
/// + `HSCROLL_RIGHT`) matching `ref_15.jpg`.
///
/// Uses flex spacers so the marker stays strictly between the left and right arrow caps at
/// every track width.
pub(crate) fn spawn_bsa_hscroll(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    frac: f32,
    height_px: f32,
) {
    spawn_bsa_hscroll_with_hooks(p, bsa, frac, height_px, None, None, None);
}

#[allow(clippy::too_many_arguments)]
fn spawn_bsa_hscroll_with_hooks(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    frac: f32,
    height_px: f32,
    on_track: Option<&mut dyn FnMut(&mut EntityCommands)>,
    on_left_spacer: Option<&mut dyn FnMut(&mut EntityCommands)>,
    on_right_spacer: Option<&mut dyn FnMut(&mut EntityCommands)>,
) {
    let clamped = if frac.is_finite() {
        frac.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cap_px = (height_px * 0.78).round();
    let knob_px = (height_px * 0.85).round();
    let img = |parent: &mut ChildSpawnerCommands, path: &str, w: f32, h: f32| {
        parent
            .spawn((
                Node {
                    width: Val::Px(w),
                    height: Val::Px(h),
                    flex_shrink: 0.0,
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|slot| {
                spawn_scroll_part(slot, bsa, path);
            });
    };
    let bg = |parent: &mut ChildSpawnerCommands, path: &str| spawn_scroll_part(parent, bsa, path);
    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(height_px),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: Val::Px(0.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|row| {
        img(row, paths::HSCROLL_LEFT, cap_px, cap_px);
        let mut track_ec = row.spawn(Node {
            flex_grow: 1.0,
            min_width: Val::Px(0.0),
            height: Val::Px(height_px),
            position_type: PositionType::Relative,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            overflow: Overflow::clip(),
            ..default()
        });
        if let Some(h) = on_track {
            h(&mut track_ec);
        }
        track_ec.with_children(|track| {
            track
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        right: Val::Px(0.0),
                        top: Val::Px(((height_px - 6.0) * 0.5).max(0.0)),
                        height: Val::Px(6.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|line| bg(line, paths::HSCROLL_LINE));
            // Flex spacers clamp the marker cleanly between 0% and right cap edge.
            let mut left_ec = track.spawn((
                Node {
                    flex_grow: clamped.max(0.001),
                    flex_basis: Val::Px(0.0),
                    min_width: Val::Px(0.0),
                    ..default()
                },
                Pickable::IGNORE,
            ));
            if let Some(h) = on_left_spacer {
                h(&mut left_ec);
            }
            track
                .spawn((
                    Node {
                        width: Val::Px(knob_px),
                        height: Val::Px(height_px),
                        flex_shrink: 0.0,
                        position_type: PositionType::Relative,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|knob| bg(knob, paths::HSCROLL_MARKER));
            let mut right_ec = track.spawn((
                Node {
                    flex_grow: (1.0 - clamped).max(0.001),
                    flex_basis: Val::Px(0.0),
                    min_width: Val::Px(0.0),
                    ..default()
                },
                Pickable::IGNORE,
            ));
            if let Some(h) = on_right_spacer {
                h(&mut right_ec);
            }
        });
        img(row, paths::HSCROLL_RIGHT, cap_px, cap_px);
    });
}

/// Spawn a real BSA ribbon meter (`RIBBON_EMPTY_1` + clipped `RIBBON_FULL_*`).
fn spawn_real_ribbon(
    p: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    full_path: &str,
    frac: f32,
    height_px: f32,
) {
    if let Some(cache) = bsa {
        spawn_bsa_ribbon_meter(p, cache, paths::RIBBON_EMPTY_1, full_path, frac, height_px);
        return;
    }
    let clamped = if frac.is_finite() {
        frac.clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(height_px),
        position_type: PositionType::Relative,
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|track| {
        queue_bsa_bg(track, paths::RIBBON_EMPTY_1, Color::WHITE);
        track
            .spawn(Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(clamped * 100.0),
                height: Val::Percent(100.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|fill| queue_bsa_bg(fill, full_path, Color::WHITE));
    });
}

/// Spawn a clean section header banner with ornamental rule and shared numeric column
/// icons (removes the stretched `INV_HEADER_*` background that distorted icons behind
/// `"Apparel"` — `ref_05/06/30`, `T107`).
fn spawn_section_header(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    _header_path: &str,
    label: &str,
) {
    p.spawn((
        Node {
            width: Val::Percent(100.0),
            height: Val::Px(28.0),
            position_type: PositionType::Relative,
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            padding: UiRect::axes(Val::Px(10.0), Val::Px(2.0)),
            border: UiRect::bottom(Val::Px(1.0)),
            ..default()
        },
        BorderColor::all(Color::srgba(0.42, 0.27, 0.12, 0.45)),
        BackgroundColor(Color::srgba(0.32, 0.20, 0.08, 0.10)),
    ))
    .with_children(|hdr| {
        hdr.spawn(body_text(label, 14.5, MAGICKA_BLUE));
        hdr.spawn(Node {
            width: Val::Px(168.0),
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::SpaceAround,
            align_items: AlignItems::Center,
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|cols| {
            spawn_bsa_img_or_load(cols, bsa, paths::INV_SMALL_VALUE, Val::Px(16.0), Val::Px(16.0), Color::WHITE);
            spawn_bsa_img_or_load(cols, bsa, paths::INV_SMALL_WEIGHT, Val::Px(16.0), Val::Px(16.0), Color::WHITE);
            spawn_bsa_img_or_load(cols, bsa, paths::INV_SMALL_DAMAGE, Val::Px(16.0), Val::Px(16.0), Color::WHITE);
            spawn_bsa_img_or_load(cols, bsa, paths::INV_SMALL_HEALTH, Val::Px(16.0), Val::Px(16.0), Color::WHITE);
        });
    });
}

// =============================================================================
// 1. Container / Corpse Loot (`ref_05`, `ref_06`)
// =============================================================================

/// Category header classification for Container / Barter lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContainerSection {
    Weapons,
    Armor,
    Alchemy,
    #[default]
    Misc,
}

impl ContainerSection {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Weapons => "Weapons",
            Self::Armor => "Apparel",
            Self::Alchemy => "Alchemy",
            Self::Misc => "Misc",
        }
    }

    pub const fn header_path(self) -> &'static str {
        match self {
            Self::Weapons => paths::INV_HEADER_WEAPON,
            Self::Armor => paths::INV_HEADER_ARMOR,
            Self::Alchemy => paths::INV_HEADER_ALCHEMY,
            Self::Misc => paths::INV_HEADER_MISC,
        }
    }

    pub const fn fallback_icon(self) -> &'static str {
        match self {
            Self::Weapons => paths::DEFAULT_WEAPON_ICON,
            Self::Armor => paths::DEFAULT_ARMOR_ICON,
            Self::Alchemy => paths::DEFAULT_POTION_ICON,
            Self::Misc => paths::DEFAULT_CLUTTER_ICON,
        }
    }
}

/// One lootable / barterable item row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContainerItemRow {
    pub name: String,
    pub count: u32,
    pub value: i32,
    pub weight: f32,
    pub power: Option<i32>,
    pub condition: Option<u32>,
    pub section: ContainerSection,
    pub icon_raw: Option<String>,
}

/// View model for Container / Corpse Loot (`ref_05`, `ref_06`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContainerMenuView {
    pub title: String,
    pub showing_container: bool,
    pub player_gold: u32,
    pub carry_weight: f32,
    pub max_weight: f32,
    pub selected: usize,
    pub items: Vec<ContainerItemRow>,
}

/// Authentic Oblivion Container / Corpse Loot menu (`ref_05`, `ref_06`).
pub fn spawn_container_menu_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &ContainerMenuView,
) {
    super::style::spawn_bsa_book_shell(
        p,
        bsa,
        Val::Px(548.0),
        Val::Px(620.0),
        UiRect::left(Val::Px(18.0)),
        paths::SHARED_PAPER_NO_TABS,
        |sheet| {
            sheet
                .spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(0.0), Val::Px(4.0)),
                    flex_shrink: 0.0,
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|hdr| {
                    spawn_title(hdr, kit, &view.title, 20.0, INK_DARK);
                    hdr.spawn(body_text(
                        if view.showing_container { "Container" } else { "Inventory" },
                        12.5,
                        INK_MUTED,
                    ));
                });

            // Item rows grouped by section header (`INV_HEADER_*`).
            let mut last_sec: Option<ContainerSection> = None;
            sheet
                .spawn(Node {
                    width: Val::Percent(100.0),
                    flex_grow: 1.0,
                    min_height: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Stretch,
                    row_gap: Val::Px(3.0),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|list| {
                    for (idx, item) in view.items.iter().enumerate().take(9) {
                        if last_sec != Some(item.section) {
                            last_sec = Some(item.section);
                            spawn_section_header(list, bsa, item.section.header_path(), item.section.label());
                        }
                        let is_sel = idx == view.selected;
                        let icon_path = item
                            .icon_raw
                            .as_deref()
                            .map(normalize_icon_path)
                            .unwrap_or_else(|| item.section.fallback_icon().to_string());
                        list.spawn((
                            SackAction::Row(view.showing_container,idx), Pickable::default(),
                            Node {
                                width: Val::Percent(100.0),
                                min_height: Val::Px(38.0),
                                position_type: PositionType::Relative,
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::SpaceBetween,
                                padding: UiRect::axes(Val::Px(10.0), Val::Px(3.0)),
                                column_gap: Val::Px(6.0),
                                border: UiRect::all(Val::Px(if is_sel { 1.5 } else { 0.0 })),
                                overflow: Overflow::clip(),
                                ..default()
                            },
                            BorderColor::all(if is_sel {
                                Color::srgb(0.45, 0.25, 0.09)
                            } else {
                                Color::NONE
                            }),
                            BackgroundColor(if is_sel {
                                Color::srgba(0.99, 0.96, 0.86, 0.88)
                            } else {
                                Color::NONE
                            }),
                        ))
                        .observe(sack_click)
                        .with_children(|row| {
                            row.spawn(Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::FlexStart,
                                column_gap: Val::Px(8.0),
                                flex_grow: 1.0,
                                min_width: Val::Px(0.0),
                                overflow: Overflow::clip(),
                                ..default()
                            })
                            .with_children(|left| {
                                spawn_bsa_img_or_load(
                                    left,
                                    bsa,
                                    &icon_path,
                                    Val::Px(26.0),
                                    Val::Px(26.0),
                                    Color::WHITE,
                                );
                                let label = if item.count > 1 {
                                    format!("{} ({})", item.name, item.count)
                                } else {
                                    item.name.clone()
                                };
                                left.spawn(body_text(label, 13.5, INK_DARK));
                            });
                            row.spawn(Node {
                                width: Val::Px(168.0),
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                flex_shrink: 0.0,
                                ..default()
                            })
                            .with_children(|nums| {
                                for cell in [
                                    format!("{}", item.value),
                                    format!("{:.1}", item.weight),
                                    item.power.map_or_else(String::new, |v| format!("{v}")),
                                    item.condition.map_or_else(String::new, |v| format!("{v}")),
                                ] {
                                    nums.spawn(Node {
                                        width: Val::Px(42.0),
                                        justify_content: JustifyContent::Center,
                                        align_items: AlignItems::Center,
                                        flex_shrink: 0.0,
                                        ..default()
                                    })
                                    .with_children(|c| {
                                        c.spawn(body_text(cell, 12.5, INK_BODY));
                                    });
                                }
                            });
                        });
                    }
                });

            // Footer: Gold & Weight (`ref_05`).
            sheet
                .spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::top(Val::Px(6.0)),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|foot| {
                    foot.spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(4.0),
                        ..default()
                    })
                    .with_children(|g| {
                        spawn_bsa_img_or_load(g, bsa, paths::INV_SMALL_VALUE, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                        g.spawn(body_text(format!("{}", view.player_gold), 14.0, INK_DARK));
                    });
                    foot.spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(4.0),
                        ..default()
                    })
                    .with_children(|w| {
                        spawn_bsa_img_or_load(w, bsa, paths::INV_SMALL_WEIGHT, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                        w.spawn(body_text(
                            format!("{:.0}/{:.0}", view.carry_weight, view.max_weight),
                            14.0,
                            INK_DARK,
                        ));
                    });
                });

            // Bottom control bar inside the parchment shell: `Take All` + toggle icons + `Exit`.
            sheet
                .spawn(Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(44.0),
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::top(Val::Px(6.0)),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|bar| {
                    bar.spawn((SackAction::TakeAll, Pickable::default(),Node {width:px(148),height:px(38),flex_shrink:0.,..default()}))
                        .observe(sack_click).with_children(|button| {
                            spawn_real_button(button, Some(bsa), paths::CONT_BTN_SHORT_OFF, "Take All", 148.0, 38.0, INK_DARK);
                        });
                    bar.spawn((SackAction::Switch(view.showing_container), Pickable::default(), Node {
                        column_gap: Val::Px(10.0),
                        align_items: AlignItems::Center,
                        ..default()
                    }))
                    .observe(sack_click)
                    .with_children(|mid| {
                        spawn_bsa_img_or_load(
                            mid,
                            bsa,
                            if view.showing_container {
                                paths::CONT_ICON_INV_OFF
                            } else {
                                paths::CONT_ICON_INV_ON
                            },
                            Val::Px(34.0),
                            Val::Px(34.0),
                            Color::WHITE,
                        );
                        spawn_bsa_img_or_load(
                            mid,
                            bsa,
                            if view.showing_container {
                                paths::CONT_ICON_CONT_ON
                            } else {
                                paths::CONT_ICON_CONT_OFF
                            },
                            Val::Px(34.0),
                            Val::Px(34.0),
                            Color::WHITE,
                        );
                    });
                    bar.spawn((SackAction::Exit, Pickable::default(),Node {width:px(106),height:px(38),flex_shrink:0.,..default()}))
                        .observe(sack_click).with_children(|button| {
                            spawn_real_button(button, Some(bsa), paths::CONT_BTN_SHORT_OFF, "Exit", 106.0, 38.0, INK_DARK);
                        });
                });
        },
    );
}

// =============================================================================
// 2. Multi-Page Illustrated Book / Scroll Reader
// =============================================================================

/// View model for Oblivion Books (`BOOK_BG` 2048×1024) and Scrolls (`SCROLL_BG` + `SCROLL_ROLL`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BookReaderView {
    pub title: String,
    pub is_scroll: bool,
    pub pages: Vec<String>,
    pub current_page: usize,
}

pub fn spawn_book_reader_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &BookReaderView,
) {
    if view.is_scroll {
        // Rolled parchment scroll (`ref_26.jpg` / `D125`): widen parchment & roller, reserve
        // Viewport-constrained parchment scroll (`ref_26.jpg` / `T107`): outer height stays
        // inside the viewport, the middle writing viewport uses `min_height: 0` with top
        // clearance below the baked ribbon bow and rule, and the bottom roller never shrinks
        // so `Take`/`Exit` remain permanently visible.
        p.spawn(Node {
            width: Val::Percent(64.0),
            max_width: Val::Px(780.0),
            height: Val::Percent(88.0),
            max_height: Val::Vh(90.0),
            position_type: PositionType::Relative,
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|scroll| {
            scroll
                .spawn(Node {
                    width: Val::Percent(94.0),
                    flex_grow: 1.0,
                    flex_shrink: 1.0,
                    min_height: Val::Px(0.0),
                    position_type: PositionType::Relative,
                    flex_direction: FlexDirection::Row,
                    padding: UiRect::new(Val::Px(82.0), Val::Px(56.0), Val::Px(156.0), Val::Px(28.0)),
                    column_gap: Val::Px(12.0),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|sheet| {
                    spawn_bsa_bg_cropped(sheet, Some(bsa), paths::SCROLL_BG, 0.967, 0.762, Color::WHITE);
                    sheet
                        .spawn(Node {
                            flex_grow: 1.0,
                            flex_shrink: 1.0,
                            min_width: Val::Px(0.0),
                            min_height: Val::Px(0.0),
                            height: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(10.0),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|body| {
                            let txt = view.pages.get(view.current_page).map_or("", String::as_str);
                            super::style::spawn_script_block(
                                body,
                                kit,
                                txt,
                                21.0,
                                500.0,
                                Color::srgb(0.24, 0.11, 0.045),
                            );
                        });
                    // Visible right scroll control (`ref_26.jpg`).
                    sheet
                        .spawn((
                            Node {
                                width: Val::Px(20.0),
                                height: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::SpaceBetween,
                                flex_shrink: 0.0,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|sb| {
                            spawn_bsa_img_or_load(sb, bsa, paths::SCROLL_UP, Val::Px(16.0), Val::Px(16.0), Color::WHITE);
                            sb.spawn(Node {
                                width: Val::Px(8.0),
                                flex_grow: 1.0,
                                min_height: Val::Px(0.0),
                                position_type: PositionType::Relative,
                                ..default()
                            })
                            .with_children(|tr| {
                                spawn_bsa_bg_or_load(tr, bsa, paths::SCROLL_VERT, Color::WHITE);
                            });
                            spawn_bsa_img_or_load(sb, bsa, paths::SCROLL_DOWN, Val::Px(16.0), Val::Px(16.0), Color::WHITE);
                        });
                });

            // Non-shrinking bottom wooden roller cylinder (`SCROLL_ROLL`, `Take`/`Exit` always visible).
            scroll
                .spawn(Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(86.0),
                    flex_shrink: 0.0,
                    position_type: PositionType::Relative,
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::horizontal(Val::Px(74.0)),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|roller| {
                    spawn_bsa_bg_cropped(roller, Some(bsa), paths::SCROLL_ROLL, 0.582, 0.578, Color::WHITE);
                    spawn_real_button(roller, Some(bsa), paths::BUTTON_SHORT_OFF, "Take", 112.0, 36.0, INK_DARK);
                    spawn_real_button(roller, Some(bsa), paths::BUTTON_SHORT_OFF, "Exit", 112.0, 36.0, INK_DARK);
                });
        });
    } else {
        // Leather-bound two-page open book spread (`ref_31.jpg` / `D125`, `BOOK_BG` 2048×1024).
        p.spawn(Node {
            width: Val::Px(960.0),
            height: Val::Px(680.0),
            position_type: PositionType::Relative,
            flex_direction: FlexDirection::Column,
            padding: UiRect::new(Val::Px(66.0), Val::Px(66.0), Val::Px(46.0), Val::Px(34.0)),
            row_gap: Val::Px(8.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|book| {
            spawn_bsa_bg_cropped(book, Some(bsa), paths::BOOK_BG, 0.562, 0.833, Color::WHITE);
            // Deeper spine gutter shade down the center crease (`ref_31.jpg`).
            book.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(47.2),
                    top: Val::Px(12.0),
                    width: Val::Px(54.0),
                    height: Val::Percent(94.0),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.18, 0.09, 0.03, 0.22)),
                Pickable::IGNORE,
            ));
            // Silk ribbon (`BOOK_MARK`).
            book.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(48.6),
                    top: Val::Px(10.0),
                    width: Val::Px(26.0),
                    height: Val::Percent(92.0),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|bm| {
                spawn_bsa_bg_cropped(bm, Some(bsa), paths::BOOK_MARK, 0.547, 0.820, Color::WHITE);
            });

            let left_idx = view.current_page;
            let right_idx = left_idx + 1;
            let left_txt = view.pages.get(left_idx).map_or("", String::as_str);
            let show_title = left_idx == 0
                && !view.title.is_empty()
                && !left_txt
                    .trim_start()
                    .to_ascii_lowercase()
                    .starts_with(&view.title.trim().to_ascii_lowercase());
            book.spawn(Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                flex_direction: FlexDirection::Row,
                column_gap: Val::Px(74.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|spread| {
                spread
                    .spawn(Node {
                        width: Val::Percent(46.0),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween,
                        row_gap: Val::Px(6.0),
                        ..default()
                    })
                    .with_children(|lp| {
                        lp.spawn(Node {
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(10.0),
                            ..default()
                        })
                        .with_children(|col| {
                            if show_title {
                                spawn_title(col, kit, &view.title, 26.0, INK_DARK);
                            }
                            col.spawn(body_text(left_txt, 20.0, Color::srgb(0.22, 0.12, 0.05)));
                        });
                        // Left footer: larger page number + `Prev` button dimmed when on page 1 (`ref_31.jpg`, `T107`).
                        let has_prev = left_idx > 0;
                        lp.spawn(Node {
                            width: Val::Percent(100.0),
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            padding: UiRect::left(Val::Percent(44.0)),
                            ..default()
                        })
                        .with_children(|lf| {
                            lf.spawn(body_text(format!("{}", left_idx + 1), 20.0, Color::srgb(0.22, 0.12, 0.05)));
                            spawn_real_button(
                                lf,
                                Some(bsa),
                                paths::BUTTON_SHORT_OFF,
                                "Prev",
                                96.0,
                                34.0,
                                if has_prev { INK_DARK } else { INK_DARK.with_alpha(0.38) },
                            );
                        });
                    });
                spread
                    .spawn(Node {
                        width: Val::Percent(46.0),
                        flex_direction: FlexDirection::Column,
                        justify_content: JustifyContent::SpaceBetween,
                        row_gap: Val::Px(6.0),
                        ..default()
                    })
                    .with_children(|rp| {
                        let txt = view.pages.get(right_idx).map_or("", String::as_str);
                        let has_next = right_idx + 1 < view.pages.len();
                        rp.spawn(body_text(txt, 20.0, Color::srgb(0.22, 0.12, 0.05)));
                        // Right footer: `Next` dimmed when at end + page number center + `Exit` right (`ref_31.jpg`, `T107`).
                        rp.spawn(Node {
                            width: Val::Percent(100.0),
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            ..default()
                        })
                        .with_children(|rf| {
                            spawn_real_button(
                                rf,
                                Some(bsa),
                                paths::BUTTON_SHORT_OFF,
                                "Next",
                                96.0,
                                34.0,
                                if has_next { INK_DARK } else { INK_DARK.with_alpha(0.38) },
                            );
                            rf.spawn(body_text(
                                if right_idx < view.pages.len() {
                                    format!("{}", right_idx + 1)
                                } else {
                                    String::new()
                                },
                                20.0,
                                Color::srgb(0.22, 0.12, 0.05),
                            ));
                            spawn_real_button(rf, Some(bsa), paths::BUTTON_SHORT_OFF, "Exit", 96.0, 34.0, INK_DARK);
                        });
                    });
            });
        });
    }
}

// =============================================================================
// 3. Oblivion Dialog (LIVE-hooked into `dialogue_menu.rs`)
// =============================================================================

/// Marker component for the live Oblivion parchment dialogue root.
#[derive(Component)]
pub struct OblivionDialogueRoot;

/// Service icon actions along the bottom bar of Oblivion's Dialogue menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OblivionServiceKind {
    Persuade,
    Barter,
    SpellMerchant,
    Recharge,
    Repair,
    Train,
    Goodbye,
}

/// Live NPC dialogue service availability (derived from TES4 `NPC_.AIDT.services`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OblivionDialogServices {
    pub actor: fnv_sim::FormId,
    pub offers_persuade: bool,
    pub offers_barter: bool,
    pub offers_spells: bool,
    pub offers_recharge: bool,
    pub offers_repair: bool,
    pub offers_training: bool,
}

impl Default for OblivionDialogServices {
    fn default() -> Self {
        Self {
            actor: fnv_sim::FormId(0),
            offers_persuade: false,
            offers_barter: false,
            offers_spells: false,
            offers_recharge: false,
            offers_repair: false,
            offers_training: false,
        }
    }
}

impl OblivionDialogServices {
    /// TES4 `AIDT` service bit for Spell Merchant (`0x0000_8000`).
    pub const TES4_SPELLS: u32 = 1 << 15;
    /// Combined buy/sell item category bits in TES4 `AIDT.services`.
    pub const TES4_BARTER_MASK: u32 = 0x0000_3FFF;

    /// Compute live service availability from an NPC's `AIDT.services` mask and record kind.
    pub fn from_mask(actor: fnv_sim::FormId, mask: u32, is_npc: bool) -> Self {
        Self {
            actor,
            offers_persuade: is_npc,
            offers_barter: (mask & Self::TES4_BARTER_MASK) != 0,
            offers_spells: (mask & Self::TES4_SPELLS) != 0,
            offers_recharge: (mask & fnv_game::services::RECHARGE) != 0,
            offers_repair: (mask & fnv_game::services::REPAIR) != 0,
            offers_training: (mask & fnv_game::services::TRAINING) != 0,
        }
    }

    pub const fn offers(&self, kind: OblivionServiceKind) -> bool {
        match kind {
            OblivionServiceKind::Persuade => self.offers_persuade,
            OblivionServiceKind::Barter => self.offers_barter,
            OblivionServiceKind::SpellMerchant => self.offers_spells,
            OblivionServiceKind::Recharge => self.offers_recharge,
            OblivionServiceKind::Repair => self.offers_repair,
            OblivionServiceKind::Train => self.offers_training,
            OblivionServiceKind::Goodbye => true,
        }
    }

    pub const fn bitmask(&self) -> u8 {
        (self.offers_persuade as u8)
            | ((self.offers_barter as u8) << 1)
            | ((self.offers_spells as u8) << 2)
            | ((self.offers_recharge as u8) << 3)
            | ((self.offers_repair as u8) << 4)
            | ((self.offers_training as u8) << 5)
    }
}

/// Clickable button component on each Oblivion dialogue service icon & Goodbye button.
#[derive(Component, Clone, Copy, Debug)]
pub struct OblivionDialogServiceButton {
    pub kind: OblivionServiceKind,
    pub actor: fnv_sim::FormId,
    pub enabled: bool,
}

/// Pure view model for Oblivion dialog service icons and disposition header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OblivionDialogView {
    pub speaker: String,
    pub disposition: u8,
    pub subtitle: Option<String>,
    pub topics: Vec<(String, bool)>,
    pub selected: usize,
    pub offers_barter: bool,
    pub offers_persuade: bool,
    pub offers_training: bool,
    pub offers_repair: bool,
}

/// Spawn the live Oblivion dialogue UI directly from `dialogue_menu.rs` (exact public
/// signature preserved!). Uses real BSA 9-slice parchment, all 6 service icons + Goodbye
/// (+ `_HIT` active/hover variants), `DLG_SEL_FULL` selection banner, and Disposition ribbon
/// (`RIBBON_EMPTY_1` + `RIBBON_FULL_GREEN`). Keeps the subtle lower-left framing so the NPC's
/// face stays zoomed & visible above!
#[allow(clippy::too_many_arguments)]
pub fn spawn_dialogue_parchment(
    commands: &mut Commands,
    kit: &OblivionUiKit,
    view: &nvf_play::dialogue_menu::MenuView,
    selected: usize,
    list_id: Option<&nvf_play::dialogue::ListId>,
    disposition: u8,
) {
    let default_services = OblivionDialogServices {
        actor: fnv_sim::FormId(0),
        offers_persuade: true,
        ..Default::default()
    };
    spawn_dialogue_parchment_services_bsa(
        commands,
        kit,
        None,
        view,
        selected,
        list_id,
        disposition,
        default_services,
    );
}

/// Live Oblivion dialogue spawner with preloaded `OblivionBsaAssets` and real NPC
/// `AIDT.services` flags wiring all 6 service icons + Goodbye as clickable buttons.
#[allow(clippy::too_many_arguments)]
pub fn spawn_dialogue_parchment_services_bsa(
    commands: &mut Commands,
    kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &nvf_play::dialogue_menu::MenuView,
    selected: usize,
    list_id: Option<&nvf_play::dialogue::ListId>,
    disposition: u8,
    services: OblivionDialogServices,
) {
    commands
        .spawn((
            OblivionDialogueRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::FlexEnd,
                justify_content: JustifyContent::FlexStart,
                padding: UiRect::new(Val::Px(34.0), Val::Px(34.0), Val::Px(24.0), Val::Px(24.0)),
                ..default()
            },
            GlobalZIndex(92),
            Pickable::IGNORE,
            Name::new("Oblivion real-BSA dialogue"),
        ))
        .with_children(|root| {
            spawn_dialogue_parchment_inner(
                root,
                kit,
                bsa,
                view,
                selected,
                list_id,
                disposition,
                services,
            );
        });
}

/// Direct real-BSA dialogue builder when caller holds `&OblivionBsaAssets`.
#[allow(clippy::too_many_arguments)]
pub fn spawn_dialogue_parchment_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &nvf_play::dialogue_menu::MenuView,
    selected: usize,
    list_id: Option<&nvf_play::dialogue::ListId>,
    disposition: u8,
) {
    let default_services = OblivionDialogServices {
        actor: fnv_sim::FormId(0),
        offers_persuade: true,
        ..Default::default()
    };
    spawn_dialogue_parchment_inner(
        p,
        kit,
        Some(bsa),
        view,
        selected,
        list_id,
        disposition,
        default_services,
    );
}

#[allow(clippy::too_many_arguments)]
fn spawn_dialogue_parchment_inner(
    root: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &nvf_play::dialogue_menu::MenuView,
    selected: usize,
    list_id: Option<&nvf_play::dialogue::ListId>,
    disposition: u8,
    services: OblivionDialogServices,
) {
    let img_cropped = |parent: &mut ChildSpawnerCommands, path: &str, w: Val, h: Val, u: f32, v: f32, tint: Color| {
        spawn_bsa_img_cropped(parent, bsa, path, w, h, u, v, tint);
    };

    // Authentic transparent full-screen Oblivion dialogue overlay (`ref_25.jpg`, `ref_29.jpg`):
    // zero opaque parchment box covering the zoomed NPC face!
    let _ = (kit, disposition);
    root.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            right: Val::Px(0.0),
            top: Val::Px(0.0),
            bottom: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::FlexEnd,
            padding: UiRect::new(Val::Px(36.0), Val::Px(46.0), Val::Px(24.0), Val::Px(34.0)),
            row_gap: Val::Px(8.0),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|layer| {
        // Subtle floating subtitle line near bottom-center when NPC is speaking.
        if let Some(line) = &view.line {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                layer
                    .spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Percent(22.0),
                            right: Val::Percent(22.0),
                            bottom: Val::Px(28.0),
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|sub| {
                        sub.spawn(outlined_text(trimmed, 16.5, Color::srgba(0.99, 0.97, 0.92, 0.98)));
                    });
            }
        }

        // Bottom row: left vertical gold scrollbar + outlined topic list + service icon row,
        // right NPC speaker name (`ref_25.jpg`, `ref_29.jpg`).
        layer
            .spawn((
                Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::FlexEnd,
                    justify_content: JustifyContent::SpaceBetween,
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|bottom| {
                // Bottom-left column: scrollbar + topics stacked above service icons row.
                bottom
                    .spawn((
                        Node {
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::FlexStart,
                            row_gap: Val::Px(12.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|left| {
                        // Gold vertical scrollbar + white-outlined Kingthings-style topic choices.
                        left.spawn((
                            Node {
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Stretch,
                                column_gap: Val::Px(12.0),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|topic_row| {
                            // Authentic thin vertical golden dialogue scrollbar (`DLG_SCROLL_*`).
                            let total = view.choices.len();
                            let scroll_frac = if total <= 6 {
                                0.0
                            } else {
                                (selected as f32 / (total.saturating_sub(1)) as f32).clamp(0.0, 1.0)
                            };
                            topic_row
                                .spawn((
                                    Node {
                                        width: Val::Px(18.0),
                                        min_height: Val::Px(224.0),
                                        flex_direction: FlexDirection::Column,
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::SpaceBetween,
                                        flex_shrink: 0.0,
                                        ..default()
                                    },
                                    Pickable::IGNORE,
                                ))
                                .with_children(|sb| {
                                    img_cropped(sb, paths::DLG_SCROLL_UP, Val::Px(14.0), Val::Px(18.0), 0.578, 0.781, Color::WHITE);
                                    sb.spawn((
                                        Node {
                                            width: Val::Px(6.0),
                                            flex_grow: 1.0,
                                            position_type: PositionType::Relative,
                                            align_items: AlignItems::Center,
                                            justify_content: JustifyContent::Center,
                                            ..default()
                                        },
                                        Pickable::IGNORE,
                                    ))
                                    .with_children(|track| {
                                        spawn_bsa_bg_cropped(track, bsa, paths::DLG_SCROLL_LINE, 0.938, 0.706, Color::WHITE);
                                        track
                                            .spawn((
                                                Node {
                                                    position_type: PositionType::Absolute,
                                                    top: Val::Percent((scroll_frac * 82.0).clamp(0.0, 82.0)),
                                                    width: Val::Px(12.0),
                                                    height: Val::Px(14.0),
                                                    ..default()
                                                },
                                                Pickable::IGNORE,
                                            ))
                                            .with_children(|mk| {
                                                spawn_bsa_bg_cropped(mk, bsa, paths::DLG_SCROLL_MARKER, 0.516, 0.609, Color::WHITE);
                                            });
                                    });
                                    img_cropped(sb, paths::DLG_SCROLL_DOWN, Val::Px(14.0), Val::Px(18.0), 0.641, 0.781, Color::WHITE);
                                });

                            // Topic choices floating directly over the scene (`ref_25.jpg`, `ref_29.jpg`).
                            topic_row
                                .spawn(Node {
                                    min_width: Val::Px(250.0),
                                    flex_direction: FlexDirection::Column,
                                    justify_content: JustifyContent::FlexStart,
                                    row_gap: Val::Px(3.0),
                                    padding: UiRect::top(Val::Px(6.0)),
                                    ..default()
                                })
                                .with_children(|list| {
                                    let start = selected.saturating_sub(4);
                                    for (idx, row) in view.choices.iter().enumerate().skip(start).take(6) {
                                        let is_sel = idx == selected;
                                        list.spawn((
                                            nvf_play::ui_pointer::Button,
                                            nvf_play::dialogue::ChoiceButton(idx, list_id.cloned()),
                                            Node {
                                                padding: UiRect::axes(Val::Px(4.0), Val::Px(1.0)),
                                                ..default()
                                            },
                                        ))
                                        .with_children(|c| {
                                            let color = if is_sel {
                                                Color::srgb(0.99, 0.90, 0.50)
                                            } else if row.short {
                                                Color::srgb(0.96, 0.45, 0.42)
                                            } else if row.darkened {
                                                Color::srgba(0.76, 0.74, 0.68, 0.72)
                                            } else {
                                                Color::srgba(0.99, 0.98, 0.94, 0.99)
                                            };
                                            c.spawn(outlined_text(&row.label, 22.5, color));
                                        });
                                    }
                                });
                        });

                        // Small square gold-framed BSA service icons row at very bottom-left (`ref_25.jpg`, `ref_29.jpg`).
                        left.spawn(Node {
                            flex_direction: FlexDirection::Row,
                            column_gap: Val::Px(10.0),
                            align_items: AlignItems::Center,
                            padding: UiRect::left(Val::Px(28.0)),
                            ..default()
                        })
                        .with_children(|svcs| {
                            for (kind, normal, hit) in [
                                (OblivionServiceKind::Persuade, paths::DLG_PERSUASION, paths::DLG_PERSUASION_HIT),
                                (OblivionServiceKind::Barter, paths::DLG_BARTER, paths::DLG_BARTER_HIT),
                                (OblivionServiceKind::SpellMerchant, paths::DLG_SPELL_BARTER, paths::DLG_SPELL_BARTER_HIT),
                                (OblivionServiceKind::Recharge, paths::DLG_RECHARGING, paths::DLG_RECHARGING_HIT),
                                (OblivionServiceKind::Repair, paths::DLG_REPAIRING, paths::DLG_REPAIRING_HIT),
                                (OblivionServiceKind::Train, paths::DLG_TRAINING, paths::DLG_TRAINING_HIT),
                            ] {
                                if !services.offers(kind) {
                                    continue;
                                }
                                let tex = if matches!(kind, OblivionServiceKind::Persuade) {
                                    normal
                                } else {
                                    hit
                                };
                                svcs.spawn((
                                    Node {
                                        width: Val::Px(34.0),
                                        height: Val::Px(34.0),
                                        align_items: AlignItems::Center,
                                        justify_content: JustifyContent::Center,
                                        ..default()
                                    },
                                    OblivionDialogServiceButton {
                                        kind,
                                        actor: services.actor,
                                        enabled: true,
                                    },
                                    Pickable::default(),
                                ))
                                .with_children(|b| {
                                    img_cropped(b, tex, Val::Px(34.0), Val::Px(34.0), 0.703, 0.703, Color::WHITE);
                                });
                            }

                            // Exit / Goodbye icon right at the end of the row (`ref_25.jpg`, `ref_29.jpg`).
                            svcs.spawn((
                                Node {
                                    width: Val::Px(34.0),
                                    height: Val::Px(34.0),
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::Center,
                                    ..default()
                                },
                                OblivionDialogServiceButton {
                                    kind: OblivionServiceKind::Goodbye,
                                    actor: services.actor,
                                    enabled: true,
                                },
                                Pickable::default(),
                            ))
                            .with_children(|bye| {
                                img_cropped(
                                    bye,
                                    if view.goodbye {
                                        paths::DLG_GOODBYE_HIT
                                    } else {
                                        paths::DLG_GOODBYE
                                    },
                                    Val::Px(34.0),
                                    Val::Px(34.0),
                                    0.703,
                                    0.703,
                                    Color::WHITE,
                                );
                            });
                        });
                    });

                // Bottom-right: NPC speaker name in crisp outlined white text (`ref_25.jpg`, `ref_29.jpg`).
                bottom
                    .spawn((
                        Node {
                            padding: UiRect::bottom(Val::Px(4.0)),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|name| {
                        name.spawn(outlined_text(&view.speaker, 28.0, Color::srgba(0.99, 0.98, 0.94, 0.99)));
                    });
            });
    });
}

// =============================================================================
// 4. Persuasion Wheel (`PERS_FRAME`, `PERS_GLASS`, `PERS_ADMIRE_*`, `PERS_SELECTOR`, `PERS_BALL`)
// =============================================================================

/// Pure UI state model for the 4-wedge Oblivion Persuasion Wheel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersuasionWheelView {
    pub npc_name: String,
    pub disposition: u8,
    pub wedges: [(PersuasionAction, u8); 4],
    pub selected: Option<PersuasionAction>,
    pub used: [bool; 4],
    pub bribe_cost: u32,
    pub status: Option<String>,
}

impl PersuasionWheelView {
    pub fn from_wheel(
        npc_name: impl Into<String>,
        wheel: &PersuasionWheel,
        selected: Option<PersuasionAction>,
    ) -> Self {
        Self {
            npc_name: npc_name.into(),
            disposition: wheel.disposition,
            wedges: [
                (PersuasionAction::Admire, wheel.wedge_size(PersuasionAction::Admire)),
                (PersuasionAction::Boast, wheel.wedge_size(PersuasionAction::Boast)),
                (PersuasionAction::Joke, wheel.wedge_size(PersuasionAction::Joke)),
                (PersuasionAction::Coerce, wheel.wedge_size(PersuasionAction::Coerce)),
            ],
            selected,
            used: [false; 4],
            bribe_cost: 5 + u32::from(wheel.disposition / 12),
            status: None,
        }
    }

    pub const fn action_label(action: PersuasionAction) -> &'static str {
        match action {
            PersuasionAction::Admire => "Admire",
            PersuasionAction::Boast => "Boast",
            PersuasionAction::Joke => "Joke",
            PersuasionAction::Coerce => "Coerce",
        }
    }
}

fn admire_texture_for_size(size: u8) -> &'static str {
    match size {
        0..=1 => paths::PERS_ADMIRE_25,
        2 => paths::PERS_ADMIRE_50,
        3 => paths::PERS_ADMIRE_75,
        _ => paths::PERS_ADMIRE_100,
    }
}

/// Build the real-BSA Oblivion Persuasion Wheel card (legacy signature preserved!).
pub fn spawn_persuasion_wheel(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    view: &PersuasionWheelView,
) {
    spawn_persuasion_wheel_inner(p, kit, None, view);
}

/// Build the real-BSA Oblivion Persuasion Wheel card with cached handles.
pub fn spawn_persuasion_wheel_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &PersuasionWheelView,
) {
    spawn_persuasion_wheel_inner(p, kit, Some(bsa), view);
}

/// Clockwise rotation (in Bevy Y-down UI space) matching `PERS_FRAME` rim labels
/// (`ref_20.jpg`: Admire = Top, Joke = Right, Coerce = Bottom, Boast = Left).
const fn persuasion_action_angle(action: PersuasionAction) -> f32 {
    match action {
        PersuasionAction::Admire => 0.0,
        PersuasionAction::Joke => std::f32::consts::FRAC_PI_2,
        PersuasionAction::Coerce => std::f32::consts::PI,
        PersuasionAction::Boast => -std::f32::consts::FRAC_PI_2,
    }
}

fn spawn_persuasion_wheel_inner(
    p: &mut ChildSpawnerCommands,
    _kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &PersuasionWheelView,
) {
    // Enlarged toward ~1/4 viewport width with tighter controls underneath (`ref_20.jpg`, `T107`).
    const WHEEL_SIZE: f32 = 384.0;
    const SEL_W: f32 = 176.0;
    const SEL_H: f32 = 130.0;
    const BALL_SIZE: f32 = 20.0;
    const BALL_RADIUS: f32 = 76.0;

    let bg = |parent: &mut ChildSpawnerCommands, path: &str, tint: Color| {
        if let Some(cache) = bsa {
            spawn_bsa_bg_or_load(parent, cache, path, tint);
        } else {
            queue_bsa_bg(parent, path, tint);
        }
    };
    let selected_action = view.selected.unwrap_or(PersuasionAction::Coerce);
    let sel_angle = persuasion_action_angle(selected_action);

    // Authentic transparent top-left Oblivion Persuasion Wheel (`ref_20.jpg`):
    // zero opaque parchment box covering the NPC's face!
    p.spawn((
        Node {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::FlexStart,
            row_gap: Val::Px(6.0),
            padding: UiRect::new(Val::Px(4.0), Val::Px(8.0), Val::Px(2.0), Val::Px(4.0)),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|col| {
        // Ornate brass 4-quadrant compass wheel with all 4 distinct sized wedges (`admire_*.dds`
        // rotated to Admire=Top, Joke=Right, Coerce=Bottom, Boast=Left), rim frame on top,
        // independently aligned selector + ball cursor, and crisp center disposition badge.
        col.spawn(Node {
            width: Val::Px(WHEEL_SIZE),
            height: Val::Px(WHEEL_SIZE),
            position_type: PositionType::Relative,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_children(|wheel| {
            // Render ALL 4 distinct sector wedges (`P0-2`): each `admire_*.dds` is already
            // centered on the same 512x512 canvas as `frame.dds` pointing UP (Admire).
            // Rotating a full-square overlay by `persuasion_action_angle(action)` aligns all
            // 4 varying-size orange/yellow sectors seamlessly inside the brass crossbars.
            for &(action, size) in &view.wedges {
                let angle = persuasion_action_angle(action);
                let is_used = view.used[action as usize];
                let tint = if is_used {
                    Color::srgba(0.55, 0.55, 0.55, 0.45)
                } else {
                    Color::WHITE
                };
                wheel
                    .spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                        UiTransform {
                            rotation: Rot2::radians(angle),
                            ..default()
                        },
                        ZIndex(0),
                        Pickable::IGNORE,
                    ))
                    .with_children(|w| {
                        bg(w, admire_texture_for_size(size), tint);
                    });
            }

            // Interactive hit targets — one per visible persuasion quadrant (`T141` / `P1-B1`).
            // Textures and labels remain `Pickable::IGNORE` so quadrant clicks always resolve cleanly.
            for (action, left, top, w, h) in [
                (PersuasionAction::Admire, 118.0, 26.0, 148.0, 126.0),
                (PersuasionAction::Joke, 232.0, 118.0, 126.0, 148.0),
                (PersuasionAction::Coerce, 118.0, 232.0, 148.0, 126.0),
                (PersuasionAction::Boast, 26.0, 118.0, 126.0, 148.0),
            ] {
                let is_used = view.used[action as usize];
                wheel
                    .spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(left),
                            top: Val::Px(top),
                            width: Val::Px(w),
                            height: Val::Px(h),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        },
                        ZIndex(5),
                        super::live_submenus::SubmenuAction::PersuadeWedge(action),
                        Pickable::default(),
                    ))
                    .with_children(|seg| {
                        seg.spawn((
                            outlined_text(
                                PersuasionWheelView::action_label(action),
                                15.0,
                                if is_used {
                                    Color::srgba(0.75, 0.75, 0.72, 0.55)
                                } else {
                                    Color::srgba(0.99, 0.97, 0.90, 0.96)
                                },
                            ),
                            Pickable::IGNORE,
                        ));
                    });
            }

            // Ornate compass brass frame drawn OVER the 4 wedges so the diagonal crossbars
            // cleanly separate the sectors (`PERS_GLASS` stays omitted: additive in TES4).
            wheel
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        top: Val::Px(0.0),
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    ZIndex(1),
                    Pickable::IGNORE,
                ))
                .with_children(|frame| {
                    bg(frame, paths::PERS_FRAME, Color::WHITE);
                });

            // Glowing green V-shaped active quadrant selector (`PERS_SELECTOR`) + orb cursor
            // (`PERS_BALL`), rotated together around the wheel center to match `selected_action`.
            wheel
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(0.0),
                        top: Val::Px(0.0),
                        width: Val::Percent(100.0),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    UiTransform {
                        rotation: Rot2::radians(sel_angle),
                        ..default()
                    },
                    ZIndex(2),
                    Pickable::IGNORE,
                ))
                .with_children(|sel_rot| {
                    // `selector.dds` visible content is `(0..239, 0..207)` of 256x256,
                    // tip at bottom center = wheel center.
                    sel_rot
                        .spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Px((WHEEL_SIZE - SEL_W) * 0.5),
                                top: Val::Px(WHEEL_SIZE * 0.5 - SEL_H),
                                width: Val::Px(SEL_W),
                                height: Val::Px(SEL_H),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|sel| {
                            spawn_bsa_bg_cropped(
                                sel,
                                bsa,
                                paths::PERS_SELECTOR,
                                0.938,
                                0.812,
                                Color::srgba(0.68, 1.0, 0.72, 0.78),
                            );
                        });

                    // Small ball cursor inside the active wedge (`PERS_BALL`), clear of center badge.
                    sel_rot
                        .spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Px((WHEEL_SIZE - BALL_SIZE) * 0.5),
                                top: Val::Px(WHEEL_SIZE * 0.5 - BALL_RADIUS - BALL_SIZE * 0.5),
                                width: Val::Px(BALL_SIZE),
                                height: Val::Px(BALL_SIZE),
                                ..default()
                            },
                            ZIndex(3),
                            Pickable::IGNORE,
                        ))
                        .with_children(|ball| {
                            spawn_bsa_bg_cropped(
                                ball,
                                bsa,
                                paths::PERS_BALL,
                                0.625,
                                0.625,
                                Color::WHITE,
                            );
                        });
                });

            // Center circular disposition number (`54`, `ref_20.jpg`).
            wheel
                .spawn((
                    Node {
                        width: Val::Px(46.0),
                        height: Val::Px(46.0),
                        border_radius: BorderRadius::all(Val::Px(23.0)),
                        border: UiRect::all(Val::Px(2.0)),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    BorderColor::all(Color::srgba(0.88, 0.78, 0.44, 0.96)),
                    BackgroundColor(Color::srgba(0.11, 0.21, 0.11, 0.90)),
                    ZIndex(4),
                    Pickable::IGNORE,
                ))
                .with_children(|center| {
                    center.spawn(outlined_text(
                        format!("{}", view.disposition),
                        23.0,
                        Color::srgb(0.98, 1.0, 0.92),
                    ));
                });
        });

        // Two-row real parchment buttons directly underneath matching `ref_20.jpg` (`T107` / `P1-B1`).
        col.spawn(Node {
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(10.0),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            width: Val::Px(WHEEL_SIZE),
            ..default()
        })
        .with_children(|row1| {
            spawn_real_button_with_action(
                row1,
                bsa,
                paths::BUTTON_SHORT_OFF,
                "Bribe",
                120.0,
                36.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::PersuadeBribe),
            );
            spawn_real_button_with_action(
                row1,
                bsa,
                paths::BUTTON_SHORT_OFF,
                "Rotate",
                120.0,
                36.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::PersuadeRotate),
            );
        });
        col.spawn(Node {
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(10.0),
            width: Val::Px(WHEEL_SIZE),
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_children(|row2| {
            spawn_real_button_with_action(
                row2,
                bsa,
                paths::BUTTON_SHORT_OFF,
                "Start",
                120.0,
                36.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::PersuadeStart),
            );
            spawn_real_button_with_action(
                row2,
                bsa,
                paths::BUTTON_SHORT_OFF,
                "Done",
                120.0,
                36.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::Close),
            );
        });

        // Floating white-outlined Bribe hint (`ref_20.jpg`).
        let bribe_gold = view.bribe_cost.max(1);
        let bribe_bonus = 6 + u32::from(view.disposition / 18);
        col.spawn((
            Node {
                padding: UiRect::new(Val::Px(22.0), Val::Px(0.0), Val::Px(4.0), Val::Px(0.0)),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|hint| {
            hint.spawn((
                outlined_text(
                    format!("Bribe: {bribe_gold}gp for {bribe_bonus} bonus."),
                    19.5,
                    Color::srgba(0.99, 0.98, 0.94, 0.99),
                ),
                Pickable::IGNORE,
            ));
            if let Some(st) = view.status.as_deref() {
                hint.spawn((
                    outlined_text(st, 15.0, Color::srgba(0.95, 0.92, 0.78, 0.96)),
                    Pickable::IGNORE,
                ));
            }
        });
    });

    // Bottom-right outlined NPC speaker name (`ref_20.jpg`: "Chorrol Guard").
    if !view.npc_name.is_empty() {
        p.spawn((
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(28.0),
                bottom: Val::Px(22.0),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|name| {
            name.spawn(outlined_text(
                &view.npc_name,
                26.0,
                Color::srgba(0.99, 0.98, 0.94, 0.99),
            ));
        });
    }
}

// =============================================================================
// 5. Barter / Haggle (`CONT_BG` + `HSCROLL_*` + Buy/Sell tabs)
// =============================================================================

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BarterMenuView {
    pub merchant_name: String,
    pub merchant_gold: u32,
    pub player_gold: u32,
    pub buy_tab: bool,
    pub haggle_pct: u8,
    pub selected: usize,
    pub items: Vec<ContainerItemRow>,
}

/// Command adapter hooks so Barter clicks reach either `live_submenus::SubmenuAction`
/// or `menu::MenuInput` cleanly without double dispatch (`T141` / `P1-B2`).
#[derive(Default)]
pub struct BarterControlHooks<'a> {
    #[allow(clippy::type_complexity)]
    pub on_row: Option<&'a mut dyn FnMut(&mut EntityCommands, usize)>,
    pub on_buy_tab: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_sell_tab: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_haggle_down: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_haggle_up: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_confirm: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_close: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
}

pub fn spawn_barter_menu_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &BarterMenuView,
) {
    use super::live_submenus::SubmenuAction;
    let mut on_row = |ec: &mut EntityCommands, idx: usize| {
        ec.insert((SubmenuAction::BarterSelect(idx), Pickable::default()));
    };
    let mut on_buy_tab = |ec: &mut EntityCommands| {
        ec.insert((SubmenuAction::BarterTab(true), Pickable::default()));
    };
    let mut on_sell_tab = |ec: &mut EntityCommands| {
        ec.insert((SubmenuAction::BarterTab(false), Pickable::default()));
    };
    let mut on_haggle_down = |ec: &mut EntityCommands| {
        ec.insert((SubmenuAction::BarterHaggleDelta(-5), Pickable::default()));
    };
    let mut on_haggle_up = |ec: &mut EntityCommands| {
        ec.insert((SubmenuAction::BarterHaggleDelta(5), Pickable::default()));
    };
    let mut on_confirm = |ec: &mut EntityCommands| {
        ec.insert((SubmenuAction::BarterTransact, Pickable::default()));
    };
    let mut on_close = |ec: &mut EntityCommands| {
        ec.insert((SubmenuAction::Close, Pickable::default()));
    };
    let mut hooks = BarterControlHooks {
        on_row: Some(&mut on_row),
        on_buy_tab: Some(&mut on_buy_tab),
        on_sell_tab: Some(&mut on_sell_tab),
        on_haggle_down: Some(&mut on_haggle_down),
        on_haggle_up: Some(&mut on_haggle_up),
        on_confirm: Some(&mut on_confirm),
        on_close: Some(&mut on_close),
    };
    spawn_barter_menu_with_hooks_bsa(p, kit, bsa, view, &mut hooks);
}

pub fn spawn_barter_menu_with_hooks_bsa<'a>(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &BarterMenuView,
    hooks: &mut BarterControlHooks<'a>,
) {
    // Authentic left-book Oblivion Barter panel (`ref_30.jpg`): leaves the NPC's face
    // clearly visible on the right, highlights the active row with a crisp white strip,
    // and floats a compact item-type tooltip card directly to the right of the selected row.
    let selected_item = view.items.get(view.selected);
    let _ = kit;

    p.spawn(Node {
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::FlexStart,
        column_gap: Val::Px(0.0),
        ..default()
    })
    .with_children(|spread| {
        super::style::spawn_bsa_book_shell(
            spread,
            bsa,
            Val::Px(548.0),
            Val::Px(640.0),
            UiRect::left(Val::Px(18.0)),
            paths::SHARED_PAPER_NO_TABS,
            |book| {
                // Categorized item list with blue/gold divider headers (`=== Weapons ===`, `=== Apparel ===`).
                book.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_grow: 1.0,
                    min_height: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(3.0),
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|list| {
                    if view.items.is_empty() {
                        list.spawn((
                            body_text(
                                if view.buy_tab {
                                    "Merchant has no items for sale."
                                } else {
                                    "No items to sell."
                                },
                                14.0,
                                INK_MUTED,
                            ),
                            Pickable::IGNORE,
                        ));
                    }
                    let mut last_sec: Option<ContainerSection> = None;
                    let start = view.selected.saturating_sub(6);
                    for (idx, item) in view.items.iter().enumerate().skip(start).take(9) {
                        if last_sec != Some(item.section) {
                            last_sec = Some(item.section);
                            spawn_section_header(list, bsa, item.section.header_path(), item.section.label());
                        }
                        let is_sel = idx == view.selected;
                        let icon_path = item
                            .icon_raw
                            .as_deref()
                            .map(normalize_icon_path)
                            .unwrap_or_else(|| item.section.fallback_icon().to_string());
                        let mut row_ec = list.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                min_height: Val::Px(40.0),
                                position_type: PositionType::Relative,
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::SpaceBetween,
                                padding: UiRect::axes(Val::Px(10.0), Val::Px(4.0)),
                                column_gap: Val::Px(8.0),
                                border: UiRect::all(Val::Px(if is_sel { 1.5 } else { 0.0 })),
                                ..default()
                            },
                            BorderColor::all(if is_sel {
                                Color::srgb(0.45, 0.34, 0.18)
                            } else {
                                Color::NONE
                            }),
                            BackgroundColor(if is_sel {
                                Color::srgba(0.98, 0.96, 0.90, 0.92)
                            } else {
                                Color::NONE
                            }),
                        ));
                        if let Some(h) = hooks.on_row.as_deref_mut() {
                            h(&mut row_ec, idx);
                        }
                        row_ec.with_children(|row| {
                            row.spawn((
                                Node {
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(8.0),
                                    flex_grow: 1.0,
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|left| {
                                spawn_bsa_img_or_load(
                                    left,
                                    bsa,
                                    &icon_path,
                                    Val::Px(28.0),
                                    Val::Px(28.0),
                                    Color::WHITE,
                                );
                                let label = if item.count > 1 {
                                    format!("{} ({})", item.name, item.count)
                                } else {
                                    item.name.clone()
                                };
                                left.spawn((body_text(label, 14.0, INK_DARK), Pickable::IGNORE));
                            });
                            row.spawn((
                                Node {
                                    width: Val::Px(168.0),
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|nums| {
                                for cell in [
                                    format!("{}", item.value),
                                    format!("{:.1}", item.weight),
                                    item.power.map_or_else(String::new, |v| format!("{v}")),
                                    item.condition.map_or_else(String::new, |v| format!("{v}")),
                                ] {
                                    nums.spawn((
                                        Node {
                                            width: Val::Px(42.0),
                                            justify_content: JustifyContent::Center,
                                            align_items: AlignItems::Center,
                                            flex_shrink: 0.0,
                                            ..default()
                                        },
                                        Pickable::IGNORE,
                                    ))
                                    .with_children(|c| {
                                        c.spawn((body_text(cell, 13.5, INK_BODY), Pickable::IGNORE));
                                    });
                                }
                            });
                        });
                    }
                });

                // Player gold + merchant name & merchant gold row (`ref_30.jpg`).
                book.spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                    ..default()
                })
                .with_children(|gold_row| {
                    gold_row
                        .spawn(Node {
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(4.0),
                            ..default()
                        })
                        .with_children(|pg| {
                            spawn_bsa_img_or_load(pg, bsa, paths::INV_SMALL_VALUE, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                            pg.spawn(body_text(format!("{}", view.player_gold), 14.5, INK_DARK));
                        });
                    gold_row
                        .spawn(Node {
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(6.0),
                            ..default()
                        })
                        .with_children(|mg| {
                            mg.spawn(body_text(&view.merchant_name, 14.5, INK_DARK));
                            spawn_bsa_img_or_load(mg, bsa, paths::INV_SMALL_VALUE, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                            mg.spawn(body_text(format!("{}", view.merchant_gold), 14.5, INK_DARK));
                        });
                });

                // Bottom 5 category tabs (`INV_TAB_*`, `ref_30.jpg`).
                book.spawn(Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(42.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceAround,
                    ..default()
                })
                .with_children(|tabs| {
                    for icon in [
                        paths::INV_TAB_ALL,
                        paths::INV_TAB_WEAPONS,
                        paths::INV_TAB_APPAREL,
                        paths::INV_TAB_ALCHEMY,
                        paths::INV_TAB_MISC,
                    ] {
                        spawn_bsa_img_or_load(tabs, bsa, icon, Val::Px(32.0), Val::Px(32.0), Color::WHITE);
                    }
                });

                // Bottom footer bar: Haggle `-`/`+` | Buy/Sell confirm | player/merchant bag tabs | `Exit`.
                book.spawn(Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(42.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::horizontal(Val::Px(4.0)),
                    column_gap: Val::Px(4.0),
                    ..default()
                })
                .with_children(|bar| {
                    bar.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(3.0),
                        ..default()
                    })
                    .with_children(|hag| {
                        spawn_real_button_with_hook(
                            hag,
                            Some(bsa),
                            paths::BUTTON_SHORT_OFF,
                            "-",
                            28.0,
                            28.0,
                            INK_DARK,
                            hooks.on_haggle_down.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
                        );
                        hag.spawn((
                            body_text(format!("{}%", view.haggle_pct), 12.5, INK_DARK),
                            Pickable::IGNORE,
                        ));
                        spawn_real_button_with_hook(
                            hag,
                            Some(bsa),
                            paths::BUTTON_SHORT_OFF,
                            "+",
                            28.0,
                            28.0,
                            INK_DARK,
                            hooks.on_haggle_up.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
                        );
                    });
                    spawn_real_button_with_hook(
                        bar,
                        Some(bsa),
                        paths::BUTTON_SHORT_OFF,
                        if view.buy_tab { "Buy" } else { "Sell" },
                        76.0,
                        30.0,
                        INK_DARK,
                        hooks.on_confirm.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
                    );
                    bar.spawn(Node {
                        column_gap: Val::Px(6.0),
                        align_items: AlignItems::Center,
                        ..default()
                    })
                    .with_children(|mid| {
                        let mut sell_ec = mid.spawn(Node {
                            width: Val::Px(36.0),
                            height: Val::Px(36.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        });
                        if let Some(h) = hooks.on_sell_tab.as_deref_mut() {
                            h(&mut sell_ec);
                        }
                        sell_ec.with_children(|slot| {
                            spawn_bsa_img_or_load(
                                slot,
                                bsa,
                                if view.buy_tab {
                                    paths::CONT_ICON_INV_OFF
                                } else {
                                    paths::CONT_ICON_INV_ON
                                },
                                Val::Px(36.0),
                                Val::Px(36.0),
                                Color::WHITE,
                            );
                        });
                        let mut buy_ec = mid.spawn(Node {
                            width: Val::Px(36.0),
                            height: Val::Px(36.0),
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::Center,
                            ..default()
                        });
                        if let Some(h) = hooks.on_buy_tab.as_deref_mut() {
                            h(&mut buy_ec);
                        }
                        buy_ec.with_children(|slot| {
                            spawn_bsa_img_or_load(
                                slot,
                                bsa,
                                if view.buy_tab {
                                    paths::CONT_ICON_CONT_ON
                                } else {
                                    paths::CONT_ICON_CONT_OFF
                                },
                                Val::Px(36.0),
                                Val::Px(36.0),
                                Color::WHITE,
                            );
                        });
                    });
                    spawn_real_button_with_hook(
                        bar,
                        Some(bsa),
                        paths::BUTTON_SHORT_OFF,
                        "Exit",
                        76.0,
                        30.0,
                        INK_DARK,
                        hooks.on_close.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
                    );
                });
            },
        );

        // Right-side floating item-type tooltip card (`ref_30.jpg`, e.g. `Light Armor`),
        // aligned vertically beside the active row rather than across the merchant's eyes.
        if let Some(sel) = selected_item {
            let kind_icon = match sel.section {
                ContainerSection::Weapons => paths::INV_SMALL_DAMAGE,
                ContainerSection::Armor => paths::INV_SMALL_ARMOR,
                ContainerSection::Alchemy => paths::INV_SMALL_HEALTH,
                ContainerSection::Misc => paths::INV_SMALL_VALUE,
            };
            let tip_top = (64.0 + (view.selected.min(7) as f32) * 44.0).min(410.0);
            super::style::spawn_bsa_popup_card(
                spread,
                bsa,
                156.0,
                Val::Px(578.0),
                Val::Px(tip_top),
                |card| {
                    card.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(6.0),
                        ..default()
                    })
                    .with_children(|r| {
                        spawn_bsa_img_or_load(r, bsa, kind_icon, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                        r.spawn(body_text(sel.section.label(), 13.0, INK_DARK));
                    });
                },
            );
        }
    });
}

// =============================================================================
// 6. Tumbler Lockpicking (LIVE-hooked in `lockpick.rs` — 100% real `LOCK_*` DDS)
// =============================================================================

/// Pure geometry describing one brass tumbler pin inside the Oblivion lock cylinder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TumblerPinGeometry {
    pub index: usize,
    pub is_set: bool,
    /// Height fraction `[0.0, 1.0]` from bottom of cylinder (`1.0` = pinned at top shear line).
    pub height_frac: f32,
}

/// Build the 5-pin tumbler layout for a given `LockTier` (pins beyond `tier.tumbler_count()`
/// render already seated at the shear line).
pub fn tumbler_pin_geometry(tier: LockTier, set_flags: &[bool]) -> [TumblerPinGeometry; 5] {
    let active_count = tier.tumbler_count();
    std::array::from_fn(|i| {
        let is_set = i >= active_count || set_flags.get(i).copied().unwrap_or(false);
        TumblerPinGeometry {
            index: i,
            is_set,
            height_frac: if is_set {
                0.88
            } else {
                0.25 + (i as f32 * 0.08).min(0.32)
            },
        }
    })
}

/// Pure view model for the Oblivion tumbler lockpicking panel.
#[derive(Clone, Debug, PartialEq)]
pub struct TumblerLockView {
    pub lock_name: String,
    pub tier_label: String,
    pub security_skill: u32,
    pub lockpicks: u32,
    pub pins: [TumblerPinGeometry; 5],
    pub selected_pin: usize,
    pub active_count: usize,
    pub has_skeleton_key: bool,
    pub status: Option<String>,
    pub auto_chance: f32,
}

/// Marker component for the live Oblivion tumbler lockpicking root.
#[derive(Component)]
pub struct OblivionLockpickRoot;

/// Live Bevy UI system rendering Oblivion's real-BSA 1–5 pin tumbler lockpicking mechanism
/// backed by real [`nvf_play::lockpick::OblivionTumblerState`] spring physics (hooked in `lockpick.rs`).
#[allow(clippy::too_many_arguments)]
pub fn draw_lockpick(
    mut commands: Commands,
    screen: Res<nvf_play::lockpick::LockpickScreen>,
    roots: Query<Entity, With<OblivionLockpickRoot>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut kit: Local<OblivionUiKit>,
    mut bsa: Local<OblivionBsaAssets>,
    mut last_key: Local<Option<String>>,
) {
    let key = screen.0.as_ref().map(|s| {
        if let Some(obl) = s.oblivion.as_ref() {
            let heights: [i32; 5] = std::array::from_fn(|i| (obl.pins[i].height * 40.0).round() as i32);
            let set_mask: u8 = obl
                .session
                .tumblers_set
                .iter()
                .enumerate()
                .fold(0u8, |acc, (i, &v)| acc | ((v as u8) << i));
            format!(
                "{}:{}:{}:{:?}:{}:{}:{:?}",
                s.name,
                obl.session.picks_remaining,
                obl.selected,
                heights,
                set_mask,
                obl.security,
                s.status
            )
        } else {
            format!(
                "{}:{}:{:.0}:{}:{:?}",
                s.name,
                s.game.pins,
                s.game.force_chance(),
                s.game.skill,
                s.status
            )
        }
    });
    if key == *last_key {
        return;
    }
    for e in &roots {
        commands.entity(e).despawn();
    }
    *last_key = key;
    let Some(s) = screen.0.as_ref() else { return };
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    for tex in [
        paths::LOCK_BASE,
        paths::LOCK_BOLT,
        paths::LOCK_MECH,
        paths::LOCK_GEAR_L,
        paths::LOCK_GEAR_R,
        paths::LOCK_TUMBLER,
        paths::LOCK_SPRING,
        paths::LOCK_PICK,
        paths::LOCK_SKELETON_KEY,
        paths::LOCK_WINDOW,
        paths::BUTTON_LONG_OFF,
        paths::BUTTON_SHORT_OFF,
    ] {
        let _ = bsa.get(tex, data.as_deref(), &mut images, formats.as_deref());
    }

    let view = if let Some(obl) = s.oblivion.as_ref() {
        let active_count = obl.active_count();
        let pins: [TumblerPinGeometry; 5] = std::array::from_fn(|i| {
            let is_set = i >= active_count || obl.session.tumblers_set.get(i).copied().unwrap_or(false);
            let height_frac = if is_set {
                1.0
            } else {
                obl.pins[i].height.clamp(0.0, 1.0)
            };
            TumblerPinGeometry {
                index: i,
                is_set,
                height_frac,
            }
        });
        TumblerLockView {
            lock_name: s.name.clone(),
            tier_label: format!("{:?}", obl.session.tier),
            security_skill: u32::from(
                fnv_game::oblivion_systems::LockpickSession::effective_security(
                    obl.security,
                    obl.session.has_skeleton_key,
                ),
            ),
            lockpicks: obl.session.picks_remaining,
            pins,
            selected_pin: obl.selected,
            active_count,
            has_skeleton_key: obl.session.has_skeleton_key,
            status: s.status.clone(),
            auto_chance: obl.auto_chance(),
        }
    } else {
        let tier = nvf_play::lockpick::OblivionTumblerState::tier_from_level(s.game.level);
        TumblerLockView {
            lock_name: s.name.clone(),
            tier_label: format!("{tier:?}"),
            security_skill: s.game.skill.max(0.0).round() as u32,
            lockpicks: s.game.pins.max(0) as u32,
            pins: tumbler_pin_geometry(tier, &[]),
            selected_pin: 0,
            active_count: tier.tumbler_count(),
            has_skeleton_key: false,
            status: s.status.clone(),
            auto_chance: s.game.force_chance(),
        }
    };

    commands
        .spawn((
            OblivionLockpickRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(BACKDROP_SCRIM),
            GlobalZIndex(105),
            Name::new("Oblivion real-BSA tumbler lockpick"),
        ))
        .with_children(|r| {
            spawn_lockpick_bsa(r, &kit, &bsa, &view);
        });
}

/// Legacy signature preserved — forwards to real-BSA lockpick layout using lazy hydration.
pub fn spawn_lockpick_parchment(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    view: &TumblerLockView,
) {
    spawn_lockpick_inner(p, kit, None, view);
}

/// Real-BSA Oblivion tumbler lockpicking layout (`LOCK_BASE`, `LOCK_BOLT`, `LOCK_MECH`,
/// `LOCK_GEAR_L`, `LOCK_GEAR_R`, `LOCK_TUMBLER`, `LOCK_SPRING`, `LOCK_PICK`, `LOCK_WINDOW`).
pub fn spawn_lockpick_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &TumblerLockView,
) {
    spawn_lockpick_inner(p, kit, Some(bsa), view);
}

fn spawn_lockpick_inner(
    p: &mut ChildSpawnerCommands,
    _kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &TumblerLockView,
) {
    // Authentic Oblivion Lockpicking layout (`ref_32.jpg`, M-04a/b):
    // - Centered planked wood door backdrop (`LOCK_BASE`, cropped to [0..853, 0..821])
    // - Centered ornate brass lockplate (`LOCK_MECH`, cropped to [0..317, 0..212])
    // - 5 springs (`LOCK_SPRING`) + 5 brass tumbler pins (`LOCK_TUMBLER`) snugly aligned
    //   INSIDE the 5 vertical slots of the brass lockplate
    // - Horizontal toothed brass bolt (`LOCK_BOLT`) spanning across the lockplate
    // - 2 brass gears (`LOCK_GEAR_L`, `LOCK_GEAR_R`) seated BELOW the toothed bolt
    // - Iron pick (`LOCK_PICK`) or `LOCK_SKELETON_KEY` inside the horizontal bolt channel
    //   with its tip directly under the currently selected tumbler pin
    // - Zero clunky yellow debug border rectangle!
    // [documented: menus/lockpick_menu.xml] base 853x821, mech at (262,188),
    // pin slots start at x=292 with 51 units between centers. [design] Scale by 0.8.
    const BOARD_W: f32 = 682.4;
    const BOARD_H: f32 = 656.8;

    p.spawn(Node {
        width: Val::Px(BOARD_W),
        height: Val::Px(BOARD_H),
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::axes(Val::Px(32.0), Val::Px(24.0)),
        overflow: Overflow::visible(),
        ..default()
    })
    .with_children(|root| {
        // Clip only the wood door backdrop so the lockpick shaft can extend cleanly past the left edge (`T113 P1`).
        root.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                overflow: Overflow::clip(),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|bg_clip| {
            spawn_bsa_bg_cropped(bg_clip, bsa, paths::LOCK_BASE, 853.0 / 1024.0, 821.0 / 1024.0, Color::WHITE);
        });

        // Top wood-plank labels: `Lock Level: <tier>` (left) & `Picks Left: <n>` (right).
        root.spawn((
            Node {
                width: Val::Percent(100.0),
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::FlexStart,
                ..default()
            },
            ZIndex(5),
        ))
        .with_children(|hdr| {
            hdr.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                ..default()
            })
            .with_children(|lvl| {
                lvl.spawn(outlined_text("Lock Level:", 18.0, Color::srgba(0.99, 0.97, 0.90, 0.98)));
                lvl.spawn(outlined_text(&view.tier_label, 18.0, Color::srgba(0.99, 0.97, 0.90, 0.98)));
            });
            let pick_label = if view.has_skeleton_key {
                "Skeleton Key".to_string()
            } else {
                format!("Picks Left: {}", view.lockpicks)
            };
            hdr.spawn(outlined_text(pick_label, 18.0, Color::srgba(0.99, 0.97, 0.90, 0.98)));
        });

        // Mechanical brass cylinder chamber (`ref_32.jpg`).
        root.spawn(Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            right: Val::Px(0.0),
            top: Val::Px(0.0),
            height: Val::Px(430.0),
            ..default()
        })
        .with_children(|chamber| {
            // Centered ornate brass lockplate (`LOCK_MECH`).
            chamber
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(209.6),
                        top: Val::Px(150.4),
                        width: Val::Px(252.0),
                        height: Val::Px(169.6),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|m| {
                    spawn_bsa_bg_cropped(m, bsa, paths::LOCK_MECH, 317.0 / 512.0, 212.0 / 256.0, Color::WHITE);
                });

            // 5 coiled springs + 5 brass tumbler pins snugly aligned inside the 5 vertical slots
            // of the brass lockplate.
            chamber
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(233.6),
                        top: Val::Px(210.4),
                        width: Val::Px(204.0),
                        height: Val::Px(150.0),
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::FlexStart,
                        ..default()
                    },
                    ZIndex(2),
                ))
                .with_children(|pins| {
                    for pin in view.pins {
                        let active = pin.index < view.active_count;
                        let is_selected = active && pin.index == view.selected_pin;
                        // Spring compresses from 66px (resting low) down to 14px (seated at shear line).
                        let spring_h =
                            (66.0 - pin.height_frac.clamp(0.0, 1.0) * 52.0).clamp(14.0, 66.0);
                        let pin_tint = if is_selected {
                            Color::srgb(1.0, 0.99, 0.90)
                        } else if pin.is_set {
                            Color::srgba(1.0, 0.95, 0.78, 0.98)
                        } else {
                            Color::srgba(0.90, 0.84, 0.72, 0.94)
                        };
                        pins.spawn((
                            nvf_play::ui_pointer::Button,
                            crate::oblivion_lockpick_input::OblivionTumblerPinHit(
                                pin.index,
                            ),
                            Pickable::default(),
                            Node {
                                width: Val::Px(40.8),
                                height: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::FlexStart,
                                ..default()
                            },
                        ))
                        .with_children(|slot| {
                            spawn_bsa_img_cropped(
                                slot,
                                bsa,
                                paths::LOCK_SPRING,
                                Val::Px(22.0),
                                Val::Px(spring_h),
                                47.0 / 64.0,
                                121.0 / 128.0,
                                Color::WHITE,
                            );
                            spawn_bsa_img_cropped(
                                slot,
                                bsa,
                                paths::LOCK_TUMBLER,
                                Val::Px(28.0),
                                Val::Px(64.0),
                                0.562,
                                0.789,
                                pin_tint,
                            );
                        });
                    }
                });

            // Horizontal toothed brass bolt (`LOCK_BOLT`) positioned across the lockplate
            // directly underneath the 5 tumbler slots (`ref_32.jpg`).
            chamber
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(80.0),
                        top: Val::Px(286.0),
                        width: Val::Px(572.0),
                        height: Val::Px(168.0),
                        ..default()
                    },
                    ZIndex(3),
                    Pickable::IGNORE,
                ))
                .with_children(|b| {
                    spawn_bsa_bg_cropped(b, bsa, paths::LOCK_BOLT, 715.0 / 1024.0, 210.0 / 256.0, Color::WHITE);
                });

            // Vertical brass bolt end-cap bracket (`LOCK_LOOP`, upright right catch per `ref_32.jpg`).
            chamber
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(575.0),
                        top: Val::Px(274.0),
                        width: Val::Px(72.0),
                        height: Val::Px(193.6),
                        ..default()
                    },
                    ZIndex(5),
                    Pickable::IGNORE,
                ))
                .with_children(|cap| {
                    spawn_bsa_bg_cropped(cap, bsa, paths::LOCK_LOOP, 90.0 / 128.0, 242.0 / 256.0, Color::WHITE);
                });

            // 2 brass gears seated snugly BELOW the toothed horizontal brass bolt (`ref_32.jpg`, M-04a/b).
            chamber
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(233.0),
                        top: Val::Px(418.0),
                        width: Val::Px(78.0),
                        height: Val::Px(78.0),
                        ..default()
                    },
                    ZIndex(4),
                    Pickable::IGNORE,
                ))
                .with_children(|g| {
                    spawn_bsa_bg_cropped(g, bsa, paths::LOCK_GEAR_L, 0.781, 0.789, Color::WHITE);
                });
            chamber
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(348.0),
                        top: Val::Px(418.0),
                        width: Val::Px(78.0),
                        height: Val::Px(78.0),
                        ..default()
                    },
                    ZIndex(4),
                    Pickable::IGNORE,
                ))
                .with_children(|g| {
                    spawn_bsa_bg_cropped(g, bsa, paths::LOCK_GEAR_R, 0.781, 0.789, Color::WHITE);
                });

            // Iron lockpick (`LOCK_PICK`) or Skeleton Key extending far left past the lockplate
            // with its hooked tip aligned directly under the selected tumbler pin (`ref_32.jpg`).
            let slot_center_x = 254.0 + (view.selected_pin.min(4) as f32) * 40.8;
            let pick_w = 460.0;
            let pick_left = slot_center_x - pick_w + 18.0;
            let (pick_tex, pu, pv) = if view.has_skeleton_key {
                (paths::LOCK_SKELETON_KEY, 0.730, 0.828)
            } else {
                (paths::LOCK_PICK, 0.508, 0.969)
            };
            chamber
                .spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(pick_left),
                        top: Val::Px(352.0),
                        width: Val::Px(pick_w),
                        height: Val::Px(30.0),
                        ..default()
                    },
                    ZIndex(6),
                    Pickable::IGNORE,
                ))
                .with_children(|pick| {
                    spawn_bsa_bg_cropped(pick, bsa, pick_tex, pu, pv, Color::WHITE);
                });
        });

        // Bottom wood-plank footer: `Skill: <n>` (left) + `Auto Attempt` & `Close` centered-bottom.
        root.spawn((
            Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(6.0),
                ..default()
            },
            ZIndex(5),
        ))
        .with_children(|footer| {
            if let Some(status) = view.status.as_deref() {
                footer.spawn(outlined_text(status, 13.5, Color::srgb(0.99, 0.90, 0.58)));
            }
            footer
                .spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                })
                .with_children(|foot| {
                    foot.spawn(outlined_text(
                        format!("Skill: {}", view.security_skill),
                        22.0,
                        Color::srgba(0.99, 0.98, 0.92, 0.99),
                    ));
                    foot.spawn(Node {
                        column_gap: Val::Px(14.0),
                        align_items: AlignItems::Center,
                        ..default()
                    })
                    .with_children(|btns| {
                        btns.spawn((
                            nvf_play::ui_pointer::Button,
                            nvf_play::lockpick::screen::LockButton(
                                nvf_play::lockpick::LockpickInput::Force(None),
                            ),
                            Node {
                                width: Val::Px(198.0),
                                height: Val::Px(34.0),
                                position_type: PositionType::Relative,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                        ))
                        .with_children(|b| {
                            b.spawn(outlined_text(format!("Auto Attempt [{:.0}%]", view.auto_chance), 18.0, Color::WHITE));
                        });

                        btns.spawn((
                            nvf_play::ui_pointer::Button,
                            nvf_play::lockpick::screen::LockButton(nvf_play::lockpick::LockpickInput::Exit),
                            Node {
                                width: Val::Px(106.0),
                                height: Val::Px(34.0),
                                position_type: PositionType::Relative,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                        ))
                        .with_children(|b| {
                            b.spawn(outlined_text("Close", 18.0, Color::WHITE));
                        });
                    });
                });
        });
    });
}

// =============================================================================
// 7. Alchemy (`ALCHEMY_BG` 1024×1024)
// =============================================================================

/// One selectable ingredient row displayed inside the Alchemy parchment inset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlchemyIngredientChoice {
    pub id: fnv_sim::FormId,
    pub name: String,
    pub count: u32,
    pub icon_raw: Option<String>,
    pub selected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlchemyView {
    pub mortar_tier: String,
    pub apparatus_icons: [Option<String>; 4],
    pub apparatus_names: [Option<String>; 4],
    pub ingredients: [Option<String>; 4],
    pub available_ingredients: Vec<AlchemyIngredientChoice>,
    pub scroll_offset: usize,
    pub result_name: Option<String>,
    pub result_effects: Vec<String>,
    pub status: Option<String>,
}

pub fn spawn_alchemy_panel(p: &mut ChildSpawnerCommands, kit: &OblivionUiKit, view: &AlchemyView) {
    spawn_alchemy_inner(p, kit, None, view);
}

pub fn spawn_alchemy_panel_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &AlchemyView,
) {
    spawn_alchemy_inner(p, kit, Some(bsa), view);
}

fn spawn_alchemy_inner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &AlchemyView,
) {
    let bg = |parent: &mut ChildSpawnerCommands, path: &str| {
        if let Some(cache) = bsa {
            spawn_bsa_bg_or_load(parent, cache, path, Color::WHITE);
        } else {
            queue_bsa_bg(parent, path, Color::WHITE);
        }
    };
    let img = |parent: &mut ChildSpawnerCommands, path: &str, w: f32, h: f32, tint: Color| {
        if let Some(cache) = bsa {
            spawn_bsa_img_or_load(parent, cache, path, Val::Px(w), Val::Px(h), tint);
        } else {
            queue_bsa_img(parent, path, Val::Px(w), Val::Px(h), tint);
        }
    };
    p.spawn(Node {
        width: Val::Px(680.0),
        height: Val::Px(580.0),
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::new(Val::Px(122.0), Val::Px(122.0), Val::Px(104.0), Val::Px(65.0)),
        row_gap: Val::Px(8.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        bg(root, paths::ALCHEMY_BG);

        // [design] Align the apparatus with the four sockets painted into ALCHEMY_BG.
        spawn_title(root, kit, view.result_name.as_deref().unwrap_or("Alchemy"), 21.0, INK_DARK);
        root.spawn(Node {
            width: Val::Percent(100.0),
            height: Val::Px(74.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            column_gap: Val::Px(16.0),
            ..default()
        }).with_children(|sockets| {
            for (i, label) in ["Mortar", "Alembic", "Calcinator", "Retort"].iter().enumerate() {
                sockets.spawn(Node {
                    width: Val::Px(60.0),
                    height: Val::Px(62.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    overflow: Overflow::clip(),
                    ..default()
                }).with_children(|sock| {
                    if let Some(icon) = view.apparatus_icons[i].as_deref() {
                        img(sock, &normalize_icon_path(icon), 33.0, 33.0, Color::WHITE);
                    }
                    sock.spawn(body_text(*label, 11.0, INK_MUTED));
                });
            }
        });
        root.spawn(Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            min_height: Val::Px(0.0),
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(14.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|body| {
            // Left: clickable vertical ingredient icons + counts + names.
            body.spawn(Node {
                width: Val::Percent(49.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|left| {
                left.spawn(body_text("Ingredients", 14.0, INK_DARK));

                if view.available_ingredients.is_empty() {
                    left.spawn(body_text("No ingredients carried.", 12.5, INK_MUTED));
                } else {
                    const PAGE_SIZE: usize = 9;
                    let range = ScrollViewport::new(view.scroll_offset, PAGE_SIZE)
                        .range(view.available_ingredients.len());
                    for ing in &view.available_ingredients[range] {
                        let icon_path = ing
                            .icon_raw
                            .as_deref()
                            .map(normalize_icon_path)
                            .unwrap_or_else(|| paths::DEFAULT_POTION_ICON.to_string());
                        left.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                min_height: Val::Px(32.0),
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::SpaceBetween,
                                padding: UiRect::axes(Val::Px(6.0), Val::Px(2.0)),
                                column_gap: Val::Px(6.0),
                                border: UiRect::all(Val::Px(if ing.selected { 1.5 } else { 0.0 })),
                                ..default()
                            },
                            BorderColor::all(if ing.selected {
                                Color::srgb(0.45, 0.25, 0.09)
                            } else {
                                Color::NONE
                            }),
                            BackgroundColor(if ing.selected {
                                Color::srgba(0.99, 0.96, 0.86, 0.88)
                            } else {
                                Color::NONE
                            }),
                            super::live_submenus::SubmenuAction::AlchemyToggleIngredient(
                                ing.id,
                                ing.name.clone(),
                            ),
                            Pickable::default(),
                        ))
                        .with_children(|row| {
                            row.spawn((
                                Node {
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(6.0),
                                    min_width: Val::Px(0.0),
                                    flex_grow: 1.0,
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|il| {
                                img(il, &icon_path, 24.0, 24.0, Color::WHITE);
                                il.spawn((body_text(&ing.name, 12.5, INK_DARK), Pickable::IGNORE));
                            });
                            row.spawn((
                                body_text(format!("x{}", ing.count), 12.0, INK_MUTED),
                                Pickable::IGNORE,
                            ));
                        });
                    }
                    spawn_list_scroll_bar(
                        left,
                        bsa,
                        0,
                        view.scroll_offset,
                        PAGE_SIZE,
                        view.available_ingredients.len(),
                    );
                }
            });

            // Right: 4 selected slots + shared potion/poison effects.
            body.spawn(Node {
                width: Val::Percent(48.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(6.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|right| {
                right.spawn(body_text("Selected Ingredients", 14.0, INK_DARK));

                for (i, ing) in view.ingredients.iter().enumerate() {
                    right
                        .spawn(Node {
                            width: Val::Percent(100.0),
                            min_height: Val::Px(30.0),
                            position_type: PositionType::Relative,
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                            ..default()
                        })
                        .with_children(|s| {

                            s.spawn(body_text(format!("{}.", i + 1), 11.5, INK_MUTED));
                            s.spawn(body_text(ing.as_deref().unwrap_or("Empty"), 12.5, INK_DARK));
                        });
                }


                for eff in &view.result_effects {
                    right.spawn(body_text(format!("- {eff}"), 12.5, INK_BODY));
                }
                if let Some(st) = view.status.as_deref() {
                    right.spawn(body_text(st, 12.0, INK_MUTED));
                }
            });
        });

        // Single in-frame button row (`Create` / `Exit`) — zero duplicate external strip (`T113 P0`).
        root.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(124.0),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|btns| {
            spawn_real_button_with_action(
                btns,
                bsa,
                paths::BUTTON_SHORT_OFF,
                "Create",
                112.0,
                34.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::AlchemyCreate),
            );
            spawn_real_button_with_action(
                btns,
                bsa,
                paths::BUTTON_SHORT_OFF,
                "Exit",
                100.0,
                34.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::Close),
            );
        });
    });
}

// =============================================================================
// 8. Winged-Gold Spellmaking & Enchanting Altars (`ref_14`, `ref_15`)
// =============================================================================

/// One effect listed in Known Effects / Added Effects at a Spellmaking or Enchanting altar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AltarEffectRow {
    pub name: String,
    pub school: MagicSchool,
    pub summary: String,
}

/// Optional inner popup matching `ref_15.jpg` when configuring one added effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AltarEffectConfig {
    pub effect_name: String,
    pub school: MagicSchool,
    pub attribute_label: String,
    pub range_label: String,
    pub magnitude: u32,
    pub area: u32,
    pub duration: u32,
}

/// View model for the ornate winged-gold Spellmaking Altar (`ref_14`, `ref_15`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpellmakingView {
    pub spell_name: String,
    pub magicka_cost: u32,
    pub spell_value: u32,
    pub player_gold: u32,
    pub known_effects: Vec<AltarEffectRow>,
    pub added_effects: Vec<AltarEffectRow>,
    pub known_scroll: usize,
    pub added_scroll: usize,
    pub active_config: Option<AltarEffectConfig>,
    pub notice: Option<String>,
}

/// Draw the ornate winged-gold Spellmaking Altar (`SPELLMAKING_BG`, `ref_14.jpg`, `ref_15.jpg`).
pub fn spawn_spellmaking_altar_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &SpellmakingView,
) {
    spawn_spellmaking_altar_inner(p, kit, bsa, view);
}

/// View model for the Enchanting Altar (`ENCHANTING_BG`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnchantingView {
    pub item_icon: Option<String>,
    pub item_label: Option<String>,
    pub source_icon: Option<String>,
    pub sigil_uses: Option<u32>,
    pub item_name: String,
    pub soul_gem_name: String,
    pub charge_cost: u32,
    pub enchant_cost: u32,
    pub player_gold: u32,
    pub known_effects: Vec<AltarEffectRow>,
    pub added_effects: Vec<AltarEffectRow>,
    pub known_scroll: usize,
    pub added_scroll: usize,
    pub active_config: Option<AltarEffectConfig>,
}

/// Draw the ornate Enchanting Altar (`ENCHANTING_BG`) using dedicated geometry
/// separated from Spellmaking (`T113 P0`): counters above name, working in-frame
/// `Add Item` + `Add Soul Gem` selectors, and zero duplicate external controls.
pub fn spawn_enchanting_altar_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &EnchantingView,
) {
    spawn_enchanting_altar_inner(p, kit, bsa, view);
}

/// Inner effect configuration popup matching `ref_15.jpg` with live clickable
/// Attribute, Range, Magnitude/Area/Duration sliders, Ok, and Cancel controls.
fn spawn_altar_effect_config_popup(
    root: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    cfg: &AltarEffectConfig,
    cost_or_charge: u32,
    gold_cost: u32,
    player_gold: u32,
) {
    spawn_gen_nine_slice(
        root,
        Some(bsa),
        Val::Percent(100.0),
        Val::Percent(100.0),
        16.0,
        Color::WHITE,
        |pop| {
            pop.spawn(Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::axes(Val::Px(16.0), Val::Px(8.0)),
                row_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|inner| {
                inner
                    .spawn(Node {
                        width: Val::Percent(100.0),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        column_gap: Val::Px(8.0),
                        ..default()
                    })
                    .with_children(|hdr| {
                        spawn_bsa_img_or_load(
                            hdr,
                            bsa,
                            magic_effect_icon_path(&cfg.effect_name, cfg.school),
                            Val::Px(32.0),
                            Val::Px(32.0),
                            Color::WHITE,
                        );
                        spawn_title(hdr, kit, &cfg.effect_name, 22.0, INK_DARK);
                    });

                for (lbl, val, act) in [
                    (
                        "Attribute:",
                        cfg.attribute_label.as_str(),
                        super::live_submenus::SubmenuAction::AltarCycleAttribute,
                    ),
                    (
                        "Range:",
                        cfg.range_label.as_str(),
                        super::live_submenus::SubmenuAction::AltarCycleRange,
                    ),
                ] {
                    inner
                        .spawn((
                            Node {
                                width: Val::Percent(100.0),
                                justify_content: JustifyContent::SpaceBetween,
                                align_items: AlignItems::Center,
                                padding: UiRect::axes(Val::Px(8.0), Val::Px(3.0)),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.95, 0.90, 0.78, 0.35)),
                            act,
                            Pickable::default(),
                        ))
                        .with_children(|r| {
                            r.spawn(body_text(lbl, 15.0, INK_DARK));
                            r.spawn(body_text(format!("{val}  < >"), 15.0, MAGICKA_BLUE));
                        });
                }

                for (field, lbl, val, max) in [
                    (0u8, "Magnitude:", cfg.magnitude, 100u32),
                    (1u8, "Area:", cfg.area, 100u32),
                    (2u8, "Duration:", cfg.duration, 120u32),
                ] {
                    inner
                        .spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|r| {
                            r.spawn(Node { width: Val::Px(92.0), ..default() })
                                .with_children(|l| { l.spawn(body_text(lbl, 14.5, INK_DARK)); });
                            r.spawn(Node { width: Val::Px(34.0), ..default() })
                                .with_children(|v| { v.spawn(body_text(format!("{val}"), 14.5, INK_BODY)); });
                            spawn_real_button_with_action(
                                r,
                                Some(bsa),
                                paths::BUTTON_SHORT_OFF,
                                "-",
                                30.0,
                                24.0,
                                INK_DARK,
                                Some(super::live_submenus::SubmenuAction::AltarConfigDelta {
                                    field,
                                    delta: -5,
                                }),
                            );
                            r.spawn(Node { flex_grow: 1.0, ..default() })
                                .with_children(|s| {
                                    spawn_bsa_hscroll(s, Some(bsa), val as f32 / max as f32, 22.0);
                                });
                            spawn_real_button_with_action(
                                r,
                                Some(bsa),
                                paths::BUTTON_SHORT_OFF,
                                "+",
                                30.0,
                                24.0,
                                INK_DARK,
                                Some(super::live_submenus::SubmenuAction::AltarConfigDelta {
                                    field,
                                    delta: 5,
                                }),
                            );
                        });
                }

                inner
                    .spawn(Node {
                        width: Val::Percent(100.0),
                        justify_content: JustifyContent::SpaceAround,
                        align_items: AlignItems::Center,
                        ..default()
                    })
                    .with_children(|stats| {
                        for (icon, value) in [
                            (paths::SMALL_SPELL_COST, cost_or_charge),
                            (paths::INV_SMALL_VALUE, gold_cost),
                            (paths::INV_SMALL_VALUE, player_gold),
                        ] {
                            stats
                                .spawn(Node {
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(4.0),
                                    ..default()
                                })
                                .with_children(|s| {
                                    spawn_bsa_img_or_load(s, bsa, icon, Val::Px(18.0), Val::Px(18.0), Color::WHITE);
                                    s.spawn(body_text(format!("{value}"), 14.0, INK_DARK));
                                });
                        }
                    });

                inner
                    .spawn(Node {
                        width: Val::Percent(100.0),
                        justify_content: JustifyContent::Center,
                        column_gap: Val::Px(16.0),
                        ..default()
                    })
                    .with_children(|btns| {
                        spawn_real_button_with_action(
                            btns,
                            Some(bsa),
                            paths::BUTTON_SHORT_OFF,
                            "Ok",
                            96.0,
                            32.0,
                            INK_DARK,
                            Some(super::live_submenus::SubmenuAction::AltarConfigOk),
                        );
                        spawn_real_button_with_action(
                            btns,
                            Some(bsa),
                            paths::BUTTON_SHORT_OFF,
                            "Cancel",
                            104.0,
                            32.0,
                            INK_DARK,
                            Some(super::live_submenus::SubmenuAction::AltarConfigCancel),
                        );
                    });
            });
        },
    );
}

fn spawn_altar_effect_columns(
    root: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    known_label: &str,
    known: &[AltarEffectRow],
    added: &[AltarEffectRow],
    known_scroll: usize,
    added_scroll: usize,
) {
    const PAGE_SIZE: usize = 7;
    root.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        min_width: Val::Px(0.0),
        flex_direction: FlexDirection::Row,
        column_gap: Val::Px(14.0),
        padding: UiRect::horizontal(Val::Px(6.0)),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|cols| {
        for (idx, (heading, rows, scroll_off)) in [
            (known_label, known, known_scroll),
            (
                if known_label == "Sigil stone effects" {
                    "Effects to be applied"
                } else {
                    "Added Effects"
                },
                added,
                added_scroll,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            if idx == 1 && known_label == "Known Effects" {
                spawn_bsa_img_or_load(cols, bsa, r"textures\menus\shared\shared_border_vertical_1.dds", Val::Px(10.0), Val::Percent(100.0), Color::WHITE);
            }
            cols.spawn(Node {
                flex_grow: 1.0,
                flex_basis: Val::Px(0.0),
                min_width: Val::Px(0.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(5.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|col| {
                col.spawn(body_text(heading, 14.5, super::style::INK_ROYAL_BLUE));
                spawn_rule(col);
                let range = ScrollViewport::new(scroll_off, PAGE_SIZE).range(rows.len());
                for eff in &rows[range] {
                    let mut ec = col.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(8.0),
                        padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                        ..default()
                    });
                    if idx == 0 && known_label != "Sigil stone effects" {
                        ec.insert((
                            super::live_submenus::SubmenuAction::AltarAddEffect(
                                eff.name.clone(),
                                eff.school,
                            ),
                            Pickable::default(),
                        ));
                    }
                    ec.with_children(|r| {
                        spawn_bsa_img_or_load(
                            r,
                            bsa,
                            magic_effect_icon_path(&eff.name, eff.school),
                            Val::Px(24.0),
                            Val::Px(24.0),
                            Color::WHITE,
                        );
                        r.spawn((
                            Node {
                                flex_direction: FlexDirection::Column,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|t| {
                            t.spawn((body_text(&eff.name, 13.0, INK_DARK), Pickable::IGNORE));
                            if !eff.summary.is_empty() {
                                t.spawn((body_text(&eff.summary, 10.5, INK_MUTED), Pickable::IGNORE));
                            }
                        });
                    });
                }
                spawn_list_scroll_bar(col, Some(bsa), idx as u8, scroll_off, PAGE_SIZE, rows.len());
            });
        }
    });
}

fn spawn_spellmaking_altar_inner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &SpellmakingView,
) {
    let title = if view.spell_name.is_empty() || view.spell_name == "Custom Spell" {
        "Name Spell"
    } else {
        &view.spell_name
    };
    p.spawn(Node {
        width: Val::Px(740.0),
        height: Val::Px(610.0),
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::new(Val::Px(80.0), Val::Px(80.0), Val::Px(121.0), Val::Px(70.0)),
        row_gap: Val::Px(8.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        spawn_bsa_bg_or_load(root, bsa, paths::SPELLMAKING_BG, Color::WHITE);

        if let Some(cfg) = view.active_config.as_ref() {
            spawn_altar_effect_config_popup(
                root,
                kit,
                bsa,
                cfg,
                view.magicka_cost,
                view.spell_value,
                view.player_gold,
            );
            return;
        }

        // Spell name recess (clickable to rename) + baked cost metric row.
        root.spawn((
            Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                justify_content: JustifyContent::Center,
                padding: UiRect::top(Val::Px(8.0)),
                ..default()
            },
            super::live_submenus::SubmenuAction::AltarOpenNameInput,
            Pickable::default(),
        ))
        .with_children(|hdr| {
            spawn_title(hdr, kit, title, 22.0, super::style::INK_ROYAL_BLUE);
        });

        root.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::SpaceAround,
            align_items: AlignItems::Center,
            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
            ..default()
        })
        .with_children(|metrics| {
            for (icon, value) in [
                (paths::SMALL_SPELL_COST, view.magicka_cost),
                (r"textures\menus\icons\icon_small_value.dds", view.spell_value),
                (paths::INV_SMALL_VALUE, view.player_gold),
            ] {
                metrics
                    .spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(5.0),
                        ..default()
                    })
                    .with_children(|m| {
                        spawn_bsa_img_or_load(m, bsa, icon, Val::Px(20.0), Val::Px(20.0), Color::WHITE);
                        m.spawn(body_text(format!("{value}"), 15.5, INK_DARK));
                    });
            }
        });

        spawn_altar_effect_columns(
            root,
            bsa,
            "Known Effects",
            &view.known_effects,
            &view.added_effects,
            view.known_scroll,
            view.added_scroll,
        );

        if let Some(msg) = view.notice.as_deref() {
            root.spawn(Node {
                width: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|n| {
                n.spawn(body_text(msg, 12.0, INK_MUTED));
            });
        }

        root.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(124.0),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|btns| {
            spawn_real_button_with_action(
                btns,
                Some(bsa),
                paths::BUTTON_SHORT_OFF,
                "Create",
                98.0,
                32.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::AltarCreate),
            );
            spawn_real_button_with_action(
                btns,
                Some(bsa),
                paths::BUTTON_SHORT_OFF,
                "Exit",
                88.0,
                32.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::Close),
            );
        });
    });
}

fn spawn_enchanting_altar_inner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &EnchantingView,
) {
    let header = if view.item_name.is_empty() {
        "Name Enchanted Item"
    } else {
        &view.item_name
    };
    let gem_label = if view.soul_gem_name.is_empty() {
        "Add Soul Gem"
    } else {
        &view.soul_gem_name
    };

    p.spawn(Node {
        width: Val::Px(740.0),
        height: Val::Px(620.0),
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::new(Val::Px(112.0), Val::Px(112.0), Val::Px(76.0), Val::Px(95.0)),
        row_gap: Val::Px(8.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        spawn_bsa_bg_or_load(root, bsa, paths::ENCHANTING_BG, Color::WHITE);

        if let Some(cfg) = view.active_config.as_ref() {
            spawn_altar_effect_config_popup(
                root,
                kit,
                bsa,
                cfg,
                view.charge_cost,
                view.enchant_cost,
                view.player_gold,
            );
            return;
        }

        // Counters placed ABOVE the item name (`T113 P0 Enchanting`).
        root.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::SpaceAround,
            align_items: AlignItems::Center,
            padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
            ..default()
        })
        .with_children(|metrics| {
            let counters = if let Some(uses) = view.sigil_uses {
                [(paths::SMALL_SPELL_COST, view.charge_cost), (paths::SMALL_CHARGE, uses)]
            } else {
                [(r"textures\menus\icons\icon_small_value.dds", view.enchant_cost), (paths::INV_SMALL_VALUE, view.player_gold)]
            };
            for (icon, value) in counters {
                metrics
                    .spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(5.0),
                        ..default()
                    })
                    .with_children(|m| {
                        spawn_bsa_img_or_load(m, bsa, icon, Val::Px(20.0), Val::Px(20.0), Color::WHITE);
                        m.spawn(body_text(format!("{value}"), 15.5, INK_DARK));
                    });
            }
        });

        // Item name header (clickable to rename).
        root.spawn((
            Node {
                width: Val::Percent(100.0),
                height: Val::Px(42.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            super::live_submenus::SubmenuAction::AltarOpenNameInput,
            Pickable::default(),
        ))
        .with_children(|hdr| {
            spawn_title(hdr, kit, header, 21.0, super::style::INK_ROYAL_BLUE);
        });

        // The silver frame already contains the two ruled slot outlines.
        root.spawn(Node {
            width: Val::Percent(100.0),
            height: Val::Px(48.0),
            column_gap: Val::Px(14.0),
            ..default()
        }).with_children(|slots| {
            use super::live_submenus::SubmenuAction;
            for (label, icon, action) in [
                (view.item_label.as_deref().unwrap_or("Add Item"), view.item_icon.as_deref(), SubmenuAction::EnchantCycleItem),
                (gem_label, view.source_icon.as_deref(), SubmenuAction::EnchantCycleSoulGem),
            ] {
                slots.spawn((Node {
                    flex_grow: 1.0,
                    flex_basis: Val::Px(0.0),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    overflow: Overflow::clip(),
                    ..default()
                }, action, Pickable::default())).with_children(|slot| {
                    if let Some(path) = icon {
                        spawn_bsa_img_or_load(slot, bsa, &normalize_icon_path(path), Val::Px(34.0), Val::Px(34.0), Color::WHITE);
                    }
                    if label.len() > 17 {
                        slot.spawn(body_text(label, 16.0, INK_DARK));
                    } else {
                        spawn_title(slot, kit, label, 20.0, INK_DARK);
                    }
                });
            }
        });
        spawn_altar_effect_columns(
            root,
            bsa,
            if view.sigil_uses.is_some() {
                "Sigil stone effects"
            } else {
                "Applicable Effects"
            },
            &view.known_effects,
            &view.added_effects,
            view.known_scroll,
            view.added_scroll,
        );

        // Single in-frame button bar inset well clear of the lower altar jewel.
        root.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(124.0),
            padding: UiRect::bottom(Val::Px(6.0)),
            flex_shrink: 0.0,
            ..default()
        })
        .with_children(|btns| {
            spawn_real_button_with_action(
                btns,
                Some(bsa),
                paths::BUTTON_SHORT_OFF,
                "Create",
                90.0,
                30.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::AltarCreate),
            );
            spawn_real_button_with_action(
                btns,
                Some(bsa),
                paths::BUTTON_SHORT_OFF,
                "Exit",
                82.0,
                30.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::Close),
            );
        });
    });
}

// =============================================================================
// 9. Armor Repair & Enchantment Recharge (`REPAIR_BG`, `RECHARGE_BG`)
// =============================================================================

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepairView {
    pub hammer_count: u32,
    pub armorer_skill: u8,
    pub items: Vec<(String, f32)>,
    pub selected: usize,
    pub scroll_offset: usize,
}

pub fn spawn_repair_panel(p: &mut ChildSpawnerCommands, kit: &OblivionUiKit, view: &RepairView) {
    spawn_repair_inner(p, kit, None, view, None);
}

pub fn spawn_repair_panel_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &RepairView,
) {
    spawn_repair_inner(p, kit, Some(bsa), view, None);
}

/// Renders the Repair panel with an optional status line inset strictly inside the
/// inner parchment opening clear of the left brass chain/column trim.
pub fn spawn_repair_panel_with_status_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &RepairView,
    status: Option<&str>,
) {
    spawn_repair_inner(p, kit, Some(bsa), view, status);
}

fn spawn_repair_inner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &RepairView,
    status: Option<&str>,
) {
    p.spawn(Node {
        width: Val::Px(580.0),
        height: Val::Px(620.0),
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        // Inset ALL text strictly inside the inner opening clear of the left brass chain/column trim (`T115 P0`).
        padding: UiRect::new(Val::Px(108.0), Val::Px(108.0), Val::Px(114.0), Val::Px(104.0)),
        row_gap: Val::Px(4.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        if let Some(cache) = bsa {
            spawn_bsa_bg_or_load(root, cache, paths::REPAIR_BG, Color::WHITE);
        } else {
            queue_bsa_bg(root, paths::REPAIR_BG, Color::WHITE);
        }
        spawn_title(root, kit, "Repair Equipment", 22.0, INK_DARK);
        root.spawn(body_text(
            format!(
                "Repair Hammers: {}  |  Armorer Skill: {}",
                view.hammer_count, view.armorer_skill
            ),
            13.5,
            INK_MUTED,
        ));
        spawn_rule(root);
        root.spawn(Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            min_width: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(3.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|list| {
            if view.items.is_empty() {
                list.spawn(body_text(
                    "All weapons and armor are in pristine condition.",
                    14.0,
                    FATIGUE_GREEN,
                ));
            } else {
                const PAGE_SIZE: usize = 7;
                let range = ScrollViewport::new(view.scroll_offset, PAGE_SIZE)
                    .range(view.items.len());
                for (actual_idx, (name, cond)) in view.items[range.clone()].iter().enumerate() {
                    let row_idx = range.start + actual_idx;
                    let is_sel = row_idx == view.selected;
                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(2.0),
                            padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                            border: UiRect::all(Val::Px(if is_sel { 1.5 } else { 0.0 })),
                            ..default()
                        },
                        BorderColor::all(if is_sel {
                            Color::srgb(0.45, 0.34, 0.18)
                        } else {
                            Color::NONE
                        }),
                        BackgroundColor(if is_sel {
                            Color::srgba(0.98, 0.96, 0.88, 0.85)
                        } else {
                            Color::NONE
                        }),
                        super::live_submenus::SubmenuAction::RepairSelect(row_idx),
                        Pickable::default(),
                    ))
                    .with_children(|row| {
                        row.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                justify_content: JustifyContent::SpaceBetween,
                                column_gap: Val::Px(8.0),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|r| {
                            r.spawn((body_text(name, 13.5, INK_DARK), Pickable::IGNORE));
                            r.spawn((
                                body_text(format!("{:.0}%", cond * 100.0), 13.0, INK_BODY),
                                Pickable::IGNORE,
                            ));
                        });
                        spawn_real_ribbon(row, bsa, paths::RIBBON_FULL_GREEN, *cond, 12.0);
                    });
                }
                spawn_list_scroll_bar(list, bsa, 0, view.scroll_offset, PAGE_SIZE, view.items.len());
            }
        });
        if let Some(msg) = status {
            root.spawn(body_text(msg, 12.5, CRIMSON));
        }
        root.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(12.0),
            ..default()
        })
        .with_children(|btns| {
            spawn_real_button_with_action(
                btns,
                bsa,
                paths::BUTTON_LONG_OFF,
                "Repair All",
                136.0,
                32.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::RepairAll),
            );
            spawn_real_button_with_action(
                btns,
                bsa,
                paths::BUTTON_SHORT_OFF,
                "Exit",
                96.0,
                32.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::Close),
            );
        });
    });
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RechargeView {
    pub soul_gem_name: String,
    pub soul_charge: u32,
    pub items: Vec<(String, f32)>,
    pub selected: usize,
    pub scroll_offset: usize,
}

pub fn spawn_recharge_panel_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &RechargeView,
) {
    p.spawn(Node {
        width: Val::Px(540.0),
        height: Val::Px(520.0),
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::new(Val::Px(46.0), Val::Px(46.0), Val::Px(48.0), Val::Px(40.0)),
        row_gap: Val::Px(8.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        spawn_bsa_bg_or_load(root, bsa, paths::RECHARGE_BG, Color::WHITE);
        spawn_title(root, kit, "Recharge Items", 22.0, INK_DARK);
        root.spawn(body_text(
            format!("{}  |  Charge: {}", view.soul_gem_name, view.soul_charge),
            13.5,
            MAGICKA_BLUE,
        ));
        spawn_rule(root);
        root.spawn(Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(6.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|list| {
            if view.items.is_empty() {
                list.spawn(body_text(
                    "No enchanted weapons require recharging.",
                    13.5,
                    INK_MUTED,
                ));
            } else {
                const PAGE_SIZE: usize = 7;
                let range = ScrollViewport::new(view.scroll_offset, PAGE_SIZE)
                    .range(view.items.len());
                for (actual_idx, (name, frac)) in view.items[range.clone()].iter().enumerate() {
                    let row_idx = range.start + actual_idx;
                    let is_sel = row_idx == view.selected;
                    list.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(2.0),
                            padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                            border: UiRect::all(Val::Px(if is_sel { 1.5 } else { 0.0 })),
                            ..default()
                        },
                        BorderColor::all(if is_sel {
                            Color::srgb(0.24, 0.34, 0.62)
                        } else {
                            Color::NONE
                        }),
                        BackgroundColor(if is_sel {
                            Color::srgba(0.95, 0.97, 1.0, 0.85)
                        } else {
                            Color::NONE
                        }),
                        super::live_submenus::SubmenuAction::RechargeSelect(row_idx),
                        Pickable::default(),
                    ))
                    .with_children(|row| {
                        row.spawn((
                            Node {
                                width: Val::Percent(100.0),
                                justify_content: JustifyContent::SpaceBetween,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|r| {
                            r.spawn((body_text(name, 13.5, INK_DARK), Pickable::IGNORE));
                            r.spawn((
                                body_text(format!("{:.0}%", frac * 100.0), 13.0, INK_BODY),
                                Pickable::IGNORE,
                            ));
                        });
                        spawn_real_ribbon(row, Some(bsa), paths::RIBBON_FULL_BLUE, *frac, 12.0);
                    });
                }
                spawn_list_scroll_bar(
                    list,
                    Some(bsa),
                    0,
                    view.scroll_offset,
                    PAGE_SIZE,
                    view.items.len(),
                );
            }
        });
        root.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            column_gap: Val::Px(12.0),
            ..default()
        })
        .with_children(|btns| {
            spawn_real_button_with_action(
                btns,
                Some(bsa),
                paths::BUTTON_SHORT_OFF,
                "Recharge",
                116.0,
                32.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::RechargeApply),
            );
            spawn_real_button_with_action(
                btns,
                Some(bsa),
                paths::BUTTON_SHORT_OFF,
                "Exit",
                96.0,
                32.0,
                INK_DARK,
                Some(super::live_submenus::SubmenuAction::Close),
            );
        });
    });
}

// =============================================================================
// 10. Sleep / Wait (`GEN_*` 9-slice + `HSCROLL_*` 1–24h slider)
// =============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SleepWaitView {
    pub is_sleep: bool,
    pub hours: u8,
}

impl SleepWaitView {
    pub fn clamped_hours(&self) -> u8 {
        self.hours.clamp(1, 24)
    }
}

/// Interactive entity hooks injected by `crate::oblivion_wait_controls` (`T141` / `P1-B3`).
#[derive(Default)]
pub struct SleepWaitControlHooks<'a> {
    pub on_track: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_left_spacer: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_right_spacer: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_hours_label: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_date_label: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_accept: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
    pub on_cancel: Option<&'a mut dyn FnMut(&mut EntityCommands)>,
}

pub fn spawn_sleep_wait_panel(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    view: &SleepWaitView,
) {
    let mut hooks = SleepWaitControlHooks::default();
    spawn_sleep_wait_inner(p, kit, None, view, None, &mut hooks);
}

pub fn spawn_sleep_wait_panel_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &SleepWaitView,
) {
    let mut hooks = SleepWaitControlHooks::default();
    spawn_sleep_wait_inner(p, kit, Some(bsa), view, None, &mut hooks);
}

/// Renders the Sleep/Wait panel with an optional weekday/time/date line cleanly below the hours readout.
pub fn spawn_sleep_wait_panel_with_date_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &SleepWaitView,
    date_label: Option<&str>,
) {
    let mut hooks = SleepWaitControlHooks::default();
    spawn_sleep_wait_inner(p, kit, Some(bsa), view, date_label, &mut hooks);
}

/// Renders the Sleep/Wait panel while wiring interactive track and Accept/Cancel hooks (`P1-B3`).
pub fn spawn_sleep_wait_panel_with_hooks_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &SleepWaitView,
    date_label: Option<&str>,
    hooks: &mut SleepWaitControlHooks<'_>,
) {
    spawn_sleep_wait_inner(p, kit, Some(bsa), view, date_label, hooks);
}

fn spawn_sleep_wait_inner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &SleepWaitView,
    date_label: Option<&str>,
    hooks: &mut SleepWaitControlHooks<'_>,
) {
    let hrs = view.clamped_hours();
    let slider_frac = (hrs.saturating_sub(1) as f32 / 23.0).clamp(0.0, 1.0);
    spawn_gen_nine_slice(p, bsa, Val::Px(460.0), Val::Auto, 18.0, Color::WHITE, |c| {
        c.spawn(Node {
            width: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(10.0),
            padding: UiRect::new(Val::Px(18.0), Val::Px(18.0), Val::Px(14.0), Val::Px(12.0)),
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|inner| {
            spawn_title(
                inner,
                kit,
                if view.is_sleep {
                    "How long should I sleep?"
                } else {
                    "How long should I wait?"
                },
                20.0,
                INK_DARK,
            );
            spawn_bsa_hscroll_with_hooks(
                inner,
                bsa,
                slider_frac,
                24.0,
                hooks.on_track.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
                hooks.on_left_spacer.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
                hooks.on_right_spacer.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
            );
            inner
                .spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(2.0),
                    ..default()
                })
                .with_children(|readout| {
                    let mut hrs_ec = readout.spawn((
                        body_text(
                            format!("{hrs} hour{}", if hrs == 1 { "" } else { "s" }),
                            16.0,
                            MAGICKA_BLUE,
                        ),
                        Pickable::IGNORE,
                    ));
                    if let Some(h) = hooks.on_hours_label.as_deref_mut() {
                        h(&mut hrs_ec);
                    }
                    let date_str = date_label.unwrap_or("").trim();
                    if !date_str.is_empty() || hooks.on_date_label.is_some() {
                        let mut date_ec = readout.spawn((
                            body_text(date_str, 13.0, INK_MUTED),
                            Pickable::IGNORE,
                        ));
                        if let Some(h) = hooks.on_date_label.as_deref_mut() {
                            h(&mut date_ec);
                        }
                    }
                });
            inner
                .spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::Center,
                    column_gap: Val::Px(14.0),
                    ..default()
                })
                .with_children(|btns| {
                    spawn_real_button_with_hook(
                        btns,
                        bsa,
                        paths::BUTTON_SHORT_OFF,
                        if view.is_sleep { "Sleep" } else { "Wait" },
                        108.0,
                        32.0,
                        INK_DARK,
                        hooks.on_accept.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
                    );
                    spawn_real_button_with_hook(
                        btns,
                        bsa,
                        paths::BUTTON_SHORT_OFF,
                        "Cancel",
                        108.0,
                        32.0,
                        INK_DARK,
                        hooks.on_cancel.as_mut().map(|f| &mut **f as &mut dyn FnMut(&mut EntityCommands)),
                    );
                });
        });
    });
}

// =============================================================================
// 11. Level-Up (`LEVEL_UP_BG` + `LEVEL_UP_TRIM` + attribute icons + `+1..+5`)
// =============================================================================

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LevelUpView {
    pub next_level: u32,
    pub attr_skill_ups: [u8; 8],
    pub chosen: Vec<OblivionAttribute>,
}

impl LevelUpView {
    /// Toggle an attribute choice while enforcing Oblivion's 3-distinct-attribute rule.
    pub fn toggle_attribute(&mut self, attr: OblivionAttribute) {
        if let Some(pos) = self.chosen.iter().position(|&a| a == attr) {
            self.chosen.remove(pos);
        } else if self.chosen.len() < 3 {
            self.chosen.push(attr);
        }
    }

    /// Return the `+1..=+5` bonus for `attr` using canonical `oblivion_rpg` multipliers.
    pub fn bonus_for(&self, attr: OblivionAttribute) -> u8 {
        if attr == OblivionAttribute::Luck {
            1
        } else {
            attribute_multiplier(self.attr_skill_ups[attr.index()])
        }
    }
}

pub fn spawn_level_up_panel(p: &mut ChildSpawnerCommands, kit: &OblivionUiKit, view: &LevelUpView) {
    spawn_level_up_inner(p, kit, None, view);
}

pub fn spawn_level_up_panel_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &LevelUpView,
) {
    spawn_level_up_inner(p, kit, Some(bsa), view);
}

fn spawn_level_up_inner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &LevelUpView,
) {
    let bg = |parent: &mut ChildSpawnerCommands, path: &str| {
        if let Some(cache) = bsa {
            spawn_bsa_bg_or_load(parent, cache, path, Color::WHITE);
        } else {
            queue_bsa_bg(parent, path, Color::WHITE);
        }
    };
    let img = |parent: &mut ChildSpawnerCommands, path: &str, w: Val, h: Val| {
        if let Some(cache) = bsa {
            spawn_bsa_img_or_load(parent, cache, path, w, h, Color::WHITE);
        } else {
            queue_bsa_img(parent, path, w, h, Color::WHITE);
        }
    };

    p.spawn(Node {
        width: Val::Px(540.0),
        height: Val::Px(590.0),
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::all(Val::Px(42.0)),
        row_gap: Val::Px(6.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        bg(root, paths::LEVEL_UP_BG);
        bg(root, paths::LEVEL_UP_TRIM);
        spawn_title(root, kit, &format!("Advance to Level {}", view.next_level), 24.0, MAGICKA_BLUE);
        root.spawn(body_text(
            format!("Choose 3 attributes ({} / 3 selected)", view.chosen.len()),
            13.5,
            INK_MUTED,
        ));
        spawn_rule(root);
        root.spawn(Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(4.0),
            ..default()
        })
        .with_children(|list| {
            for attr in OblivionAttribute::ALL {
                let bonus = view.bonus_for(attr);
                let picked = view.chosen.contains(&attr);
                list.spawn(Node {
                    width: Val::Percent(100.0),
                    position_type: PositionType::Relative,
                    flex_direction: FlexDirection::Row,
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(4.0)),
                    ..default()
                })
                .with_children(|r| {
                    if picked {
                        bg(r, paths::SHARED_PAPER_SELECTOR);
                    }
                    r.spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(10.0),
                        ..default()
                    })
                    .with_children(|left| {
                        img(left, attribute_icon_path(attr.name()), Val::Px(28.0), Val::Px(28.0));
                        left.spawn(body_text(attr.name(), 14.5, INK_DARK));
                    });
                    r.spawn(body_text(
                        format!("+{bonus}"),
                        15.0,
                        if picked { CRIMSON } else { INK_MUTED },
                    ));
                });
            }
        });
        root.spawn(Node {
            width: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_children(|btn| {
            spawn_real_button(btn, bsa, paths::BUTTON_SHORT_OFF, "Ok", 108.0, 32.0, INK_DARK);
        });
    });
}

// =============================================================================
// 12. Chargen (real 13 Birthsigns + 21 Classes + Custom Class + Race/FaceGen)
// =============================================================================

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChargenCardView {
    pub draft: Option<nvf_play::chargen::ClassDraft>,
    pub player_name: String,
    pub female: bool,
    pub races: Vec<String>,
    pub classes: Vec<String>,
    pub birthsigns: Vec<String>,
    pub selected_race: usize,
    pub selected_class: usize,
    pub selected_birthsign: usize,
    pub race_tab: u8,
    pub editing_name: bool,
    pub hair_name: String,
    pub hair_color_idx: usize,
    pub eye_name: String,
    pub face_sliders_pct: [i16; 6],
    pub race_attributes: [u8; 8],
    pub magicka_bonus: i32,
}

pub fn spawn_chargen_panel(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    view: &ChargenCardView,
) {
    spawn_chargen_inner(p, kit, None, view, None, None);
}

pub fn spawn_chargen_panel_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &ChargenCardView,
) {
    spawn_chargen_inner(p, kit, Some(bsa), view, None, None);
}

/// Renders the Oblivion chargen card with an explicit active menu heading and optional
/// Sewer Exit Review cursor (`0=Edit Race, 1=Edit Birthsign, 2=Edit Class, 3=Exit Sewers`).
pub fn spawn_chargen_panel_for_kind_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &ChargenCardView,
    active_menu: Option<&str>,
    sewer_choice_idx: Option<usize>,
) {
    spawn_chargen_inner(p, kit, Some(bsa), view, active_menu, sewer_choice_idx);
}

fn race_lore_summary(race_name: &str) -> &'static str {
    let low = race_name.to_ascii_lowercase();
    if low.contains("argonian") {
        "Reptilian inhabitants of Black Marsh, naturally resistant to disease and poison, able to breathe underwater."
    } else if low.contains("breton") {
        "Human-elf descendants of High Rock with innate affinity for magic and strong resistance to hostile spells."
    } else if low.contains("dark") || low.contains("dunmer") {
        "Ashen-skinned elves of Morrowind known for agility, fire resistance, and balanced skill in blade and magic."
    } else if low.contains("high") || low.contains("altmer") {
        "Golden elves of Summerset Isle gifted with vast magicka reserves, though vulnerable to elemental damage."
    } else if low.contains("imperial") {
        "Cosmopolitan natives of Cyrodiil prized for diplomacy, commerce, discipline, and martial versatility."
    } else if low.contains("khajiit") {
        "Feline people of Elsweyr blessed with keen night vision, stealth, speed, and agile unarmed combat."
    } else if low.contains("nord") {
        "Hardy northern warriors of Skyrim hardened against frost and skilled with heavy blades and blunt weapons."
    } else if low.contains("orc") || low.contains("orsimer") {
        "Proud stronghold smiths and berserkers famed for unmatched endurance, armor craft, and spell resistance."
    } else if low.contains("redguard") {
        "Swarthy warriors of Hammerfell admired as the finest natural swordfighters in Tamriel, immune to most toxins."
    } else if low.contains("wood") || low.contains("bosmer") {
        "Forest folk of Valenwood unmatched in archery, stealth, and woodcraft, with resistance to natural diseases."
    } else {
        "A proud citizen of Tamriel ready to forge their destiny across the Imperial Province."
    }
}

use nvf_play::chargen::CardAction;

fn card_button(
    parent: &mut ChildSpawnerCommands,
    bsa: Option<&OblivionBsaAssets>,
    label: &str,
    action: CardAction,
) {
    let (wide, w) = match label {
        "Custom Class" => (true, 160.0),
        "Randomize" => (true, 138.0),
        _ => (false, 104.0),
    };
    parent.spawn((Node::default(), Pickable::default(), action)).with_children(|slot| {
        let path = if wide { paths::BUTTON_LONG_OFF } else { paths::BUTTON_SHORT_OFF };
        spawn_real_button(slot, bsa, path, label, w, 32.0, INK_DARK);
    });
}

fn spawn_race_only_chargen_panel(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &ChargenCardView,
    heading: &str,
) {
    let sel_race = view
        .races
        .get(view.selected_race)
        .map(String::as_str)
        .unwrap_or("Imperial");
    let arrow_img = |parent: &mut ChildSpawnerCommands, path: &str, action: CardAction| {
        parent
            .spawn((
                nvf_play::ui_pointer::Button,
                Node {
                    width: Val::Px(56.0),
                    height: Val::Px(22.0),
                    flex_shrink: 0.0,
                    ..default()
                },
                Pickable::default(),
                action,
            ))
            .with_children(|slot| {
                spawn_scroll_part(slot, bsa, path);
            });
    };
    let selector_row = |parent: &mut ChildSpawnerCommands,
                        label: &str,
                        value: &str,
                        left: CardAction,
                        right: CardAction| {
        parent
            .spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                ..default()
            })
            .with_children(|grp| {
                grp.spawn(body_text(label, 12.5, INK_MUTED));
                grp.spawn(Node {
                    width: Val::Percent(100.0),
                    min_height: Val::Px(30.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    column_gap: Val::Px(6.0),
                    padding: UiRect::axes(Val::Px(6.0), Val::Px(2.0)),
                    position_type: PositionType::Relative,
                    ..default()
                })
                .with_children(|row| {
                    arrow_img(row, paths::HSCROLL_LEFT, left);
                    spawn_title(row, kit, value, 17.5, INK_DARK);
                    arrow_img(row, paths::HSCROLL_RIGHT, right);
                });
            });
    };

    // Dedicated Race & Appearance left panel leaving the 3D character fully visible on the right.
    spawn_gen_nine_slice(p, bsa, Val::Px(476.0), Val::Px(616.0), 18.0, Color::WHITE, |c| {
        c.spawn(Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::SpaceBetween,
            row_gap: Val::Px(8.0),
            padding: UiRect::all(Val::Px(10.0)),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|inner| {
            inner
                .spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(8.0),
                    ..default()
                })
                .with_children(|top| {
                    spawn_title(top, kit, heading, 20.0, INK_DARK);
                    spawn_rule(top);

                    // 3 customization sub-tabs: Identity | Hair & Eyes | Face.
                    top.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_direction: FlexDirection::Row,
                        justify_content: JustifyContent::SpaceBetween,
                        column_gap: Val::Px(6.0),
                        ..default()
                    })
                    .with_children(|tabs| {
                        for (idx, label) in [(0u8, "Identity"), (1u8, "Hair & Eyes"), (2u8, "Face")] {
                            let active = view.race_tab == idx;
                            tabs.spawn((
                                nvf_play::ui_pointer::Button,
                                CardAction::RaceTab(idx),
                                Pickable::default(),
                                Node {
                                    flex_grow: 1.0,
                                    height: Val::Px(28.0),
                                    align_items: AlignItems::Center,
                                    justify_content: JustifyContent::Center,
                                    border: UiRect::all(Val::Px(if active { 2.0 } else { 1.0 })),
                                    ..default()
                                },
                                BackgroundColor(if active {
                                    Color::srgba(0.56, 0.38, 0.18, 0.34)
                                } else {
                                    Color::srgba(0.28, 0.19, 0.11, 0.10)
                                }),
                                BorderColor::all(if active {
                                    Color::srgb(0.46, 0.25, 0.10)
                                } else {
                                    Color::srgba(0.40, 0.28, 0.16, 0.45)
                                }),
                            ))
                            .with_children(|tab| {
                                tab.spawn((
                                    body_text(label, 13.0, if active { CRIMSON } else { INK_DARK }),
                                    Pickable::IGNORE,
                                ));
                            });
                        }
                    });

                    match view.race_tab {
                        0 => {
                            // Clickable Name input recess (click to type, Enter to confirm).
                            top.spawn(Node {
                                width: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(2.0),
                                ..default()
                            })
                            .with_children(|name_grp| {
                                name_grp.spawn(body_text(
                                    if view.editing_name {
                                        "Name (typing — press Enter when done)"
                                    } else {
                                        "Name (click to edit)"
                                    },
                                    12.0,
                                    if view.editing_name { CRIMSON } else { INK_MUTED },
                                ));
                                let shown_name = if view.editing_name {
                                    format!("{}|", view.player_name)
                                } else {
                                    view.player_name.clone()
                                };
                                name_grp
                                    .spawn((
                                        nvf_play::ui_pointer::Button,
                                        CardAction::ToggleNameEdit,
                                        Pickable::default(),
                                        Node {
                                            width: Val::Percent(100.0),
                                            min_height: Val::Px(32.0),
                                            align_items: AlignItems::Center,
                                            padding: UiRect::axes(Val::Px(10.0), Val::Px(4.0)),
                                            border: UiRect::all(Val::Px(if view.editing_name {
                                                2.0
                                            } else {
                                                1.0
                                            })),
                                            ..default()
                                        },
                                        BackgroundColor(if view.editing_name {
                                            Color::srgba(0.98, 0.94, 0.82, 0.78)
                                        } else {
                                            Color::srgba(0.28, 0.19, 0.11, 0.09)
                                        }),
                                        BorderColor::all(if view.editing_name {
                                            CRIMSON
                                        } else {
                                            Color::srgba(0.42, 0.30, 0.18, 0.55)
                                        }),
                                    ))
                                    .with_children(|box_node| {
                                        box_node.spawn((
                                            body_text(shown_name, 15.0, INK_DARK),
                                            Pickable::IGNORE,
                                        ));
                                    });
                            });

                            // Gender & Race arrow selectors.
                            selector_row(
                                top,
                                "Gender",
                                if view.female { "Female" } else { "Male" },
                                CardAction::Gender,
                                CardAction::Gender,
                            );
                            selector_row(
                                top,
                                "Race",
                                sel_race,
                                CardAction::Race(-1),
                                CardAction::Race(1),
                            );

                            // Direct 2-column clickable grid of all 10 playable races.
                            top.spawn(Node {
                                width: Val::Percent(100.0),
                                display: Display::Grid,
                                grid_template_columns: vec![
                                    RepeatedGridTrack::flex(2, 1.0),
                                ],
                                row_gap: Val::Px(4.0),
                                column_gap: Val::Px(6.0),
                                ..default()
                            })
                            .with_children(|grid| {
                                for (i, name) in view.races.iter().enumerate() {
                                    let sel = i == view.selected_race;
                                    grid.spawn((
                                        nvf_play::ui_pointer::Button,
                                        CardAction::Choose(i),
                                        Pickable::default(),
                                        Node {
                                            min_height: Val::Px(26.0),
                                            align_items: AlignItems::Center,
                                            justify_content: JustifyContent::Center,
                                            padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                                            border: UiRect::all(Val::Px(if sel { 1.5 } else { 1.0 })),
                                            ..default()
                                        },
                                        BackgroundColor(if sel {
                                            Color::srgba(0.56, 0.36, 0.16, 0.36)
                                        } else {
                                            Color::srgba(0.28, 0.19, 0.11, 0.08)
                                        }),
                                        BorderColor::all(if sel {
                                            CRIMSON
                                        } else {
                                            Color::srgba(0.42, 0.30, 0.18, 0.35)
                                        }),
                                    ))
                                    .with_children(|cell| {
                                        cell.spawn((
                                            body_text(
                                                name,
                                                12.0,
                                                if sel { CRIMSON } else { INK_DARK },
                                            ),
                                            TextLayout::no_wrap(),
                                            Pickable::IGNORE,
                                        ));
                                    });
                                }
                            });

                            // Racial attributes + lore summary.
                            let a = view.race_attributes;
                            let bonus = if view.magicka_bonus > 0 {
                                format!("  |  +{} Magicka", view.magicka_bonus)
                            } else {
                                String::new()
                            };
                            top.spawn(Node {
                                width: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(4.0),
                                padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                                ..default()
                            })
                            .with_children(|lore| {
                                spawn_rule(lore);
                                lore.spawn(body_text(
                                    format!(
                                        "STR {}  INT {}  WIL {}  AGI {}  SPD {}  END {}  PER {}{}",
                                        a[0], a[1], a[2], a[3], a[4], a[5], a[6], bonus
                                    ),
                                    11.5,
                                    MAGICKA_BLUE,
                                ));
                                lore.spawn(body_text(race_lore_summary(sel_race), 13.5, INK_BODY));
                            });
                        }
                        1 => {
                            let hair_lbl = if view.hair_name.is_empty() {
                                "Default"
                            } else {
                                view.hair_name.as_str()
                            };
                            let eye_lbl = if view.eye_name.is_empty() {
                                "Default"
                            } else {
                                view.eye_name.as_str()
                            };
                            selector_row(
                                top,
                                "Hair Style",
                                hair_lbl,
                                CardAction::Hair(-1),
                                CardAction::Hair(1),
                            );
                            let swatches = nvf_play::chargen::OBLIVION_HAIR_COLORS;
                            let active_swatch = view.hair_color_idx % swatches.len();
                            top.spawn(Node {
                                width: Val::Percent(100.0),
                                flex_direction: FlexDirection::Column,
                                row_gap: Val::Px(6.0),
                                ..default()
                            })
                            .with_children(|sec| {
                                sec.spawn(body_text(
                                    format!("Hair Color: {}", swatches[active_swatch].1),
                                    13.0,
                                    INK_MUTED,
                                ));
                                sec.spawn(Node {
                                    width: Val::Percent(100.0),
                                    display: Display::Grid,
                                    grid_template_columns: vec![
                                        RepeatedGridTrack::flex(6, 1.0),
                                    ],
                                    row_gap: Val::Px(6.0),
                                    column_gap: Val::Px(6.0),
                                    ..default()
                                })
                                .with_children(|grid| {
                                    for (i, (rgb, _)) in swatches.iter().enumerate() {
                                        let picked = i == active_swatch;
                                        grid.spawn((
                                            nvf_play::ui_pointer::Button,
                                            CardAction::HairColor(i),
                                            Pickable::default(),
                                            Node {
                                                height: Val::Px(28.0),
                                                border: UiRect::all(Val::Px(if picked {
                                                    2.5
                                                } else {
                                                    1.0
                                                })),
                                                ..default()
                                            },
                                            BackgroundColor(Color::srgb_u8(rgb[0], rgb[1], rgb[2])),
                                            BorderColor::all(if picked {
                                                Color::srgb(0.95, 0.80, 0.34)
                                            } else {
                                                Color::srgb(0.24, 0.16, 0.10)
                                            }),
                                        ));
                                    }
                                });
                            });
                            selector_row(
                                top,
                                "Eye Color",
                                eye_lbl,
                                CardAction::Eyes(-1),
                                CardAction::Eyes(1),
                            );
                            top.spawn(Node {
                                width: Val::Percent(100.0),
                                padding: UiRect::top(Val::Px(8.0)),
                                ..default()
                            })
                            .with_children(|tip| {
                                tip.spawn(body_text(
                                    "Class and Birthsign are chosen as you progress through the Imperial Prison tutorial, and can be revised again at the Sewer Exit.",
                                    12.5,
                                    INK_MUTED,
                                ));
                            });
                        }
                        _ => {
                            const SLIDER_NAMES: [&str; 6] = [
                                "Complexion",
                                "Skin Tone",
                                "Brow Ridge",
                                "Jaw Width",
                                "Nose Bridge",
                                "Cheekbones",
                            ];
                            for (i, label) in SLIDER_NAMES.iter().enumerate() {
                                let pct = view.face_sliders_pct[i];
                                let frac = (f32::from(pct) / 200.0 + 0.5).clamp(0.0, 1.0);
                                top.spawn(Node {
                                    width: Val::Percent(100.0),
                                    flex_direction: FlexDirection::Column,
                                    row_gap: Val::Px(2.0),
                                    ..default()
                                })
                                .with_children(|grp| {
                                    grp.spawn(Node {
                                        width: Val::Percent(100.0),
                                        justify_content: JustifyContent::SpaceBetween,
                                        ..default()
                                    })
                                    .with_children(|hdr| {
                                        hdr.spawn(body_text(*label, 12.5, INK_DARK));
                                        hdr.spawn(body_text(format!("{pct:+}"), 12.0, INK_MUTED));
                                    });
                                    grp.spawn(Node {
                                        width: Val::Percent(100.0),
                                        flex_direction: FlexDirection::Row,
                                        align_items: AlignItems::Center,
                                        column_gap: Val::Px(6.0),
                                        ..default()
                                    })
                                    .with_children(|row| {
                                        arrow_img(
                                            row,
                                            paths::HSCROLL_LEFT,
                                            CardAction::FaceSlider(i, -1),
                                        );
                                        row.spawn(Node {
                                            flex_grow: 1.0,
                                            ..default()
                                        })
                                        .with_children(|bar| {
                                            spawn_bsa_hscroll(bar, bsa, frac, 20.0);
                                        });
                                        arrow_img(
                                            row,
                                            paths::HSCROLL_RIGHT,
                                            CardAction::FaceSlider(i, 1),
                                        );
                                    });
                                });
                            }
                        }
                    }
                });

            inner
                .spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(4.0),
                    padding: UiRect::top(Val::Px(4.0)),
                    ..default()
                })
                .with_children(|foot| {
                    foot.spawn(body_text(
                        "Drag preview / Right-drag: Rotate  |  Scroll: Zoom",
                        11.0,
                        INK_MUTED,
                    ));
                    foot.spawn(Node {
                        width: Val::Percent(100.0),
                        justify_content: JustifyContent::SpaceBetween,
                        align_items: AlignItems::Center,
                        ..default()
                    })
                    .with_children(|btns| {
                        card_button(btns, bsa, "Randomize", CardAction::Randomize);
                        card_button(btns, bsa, "Done", CardAction::Accept);
                    });
                });
        });
    });
}

// [documented: UESP Oblivion:Birthsigns, original game sign effects]
fn sign_description(sign: &str) -> &'static str {
    match sign {
        "The Apprentice" => "The Apprentice grants 100 extra points of Magicka, but makes you 100% weaker to magic.",
        "The Atronach" => "Gain 150 Magicka and absorb 50% of incoming spells. Your Magicka no longer regenerates naturally.",
        "The Lady" => "The Lady grants 10 points each to Willpower and Endurance.",
        "The Lord" => "Blood of the North restores Health. Trollkin makes you 25% weaker to fire.",
        "The Lover" => "Lover's Kiss paralyzes a foe for 10 seconds at the cost of 120 Fatigue.",
        "The Mage" => "The Mage grants 50 extra points of Magicka.",
        "The Ritual" => "Mara's Gift restores Health. Blessed Word turns the undead.",
        "The Serpent" => "The Serpent damages a foe, cures poison and dispels magic at the cost of Fatigue.",
        "The Shadow" => "Moonshadow grants 60 seconds of invisibility once a day.",
        "The Steed" => "The Steed grants 20 points of Speed.",
        "The Thief" => "The Thief grants 10 points each to Agility, Speed and Luck.",
        "The Tower" => "Tower Key opens an average lock. Tower Warden reflects damage.",
        "The Warrior" => "The Warrior grants 10 points each to Strength and Endurance.",
        _ => "",
    }
}

fn spawn_chargen_inner(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: Option<&OblivionBsaAssets>,
    view: &ChargenCardView,
    active_menu: Option<&str>,
    sewer_choice_idx: Option<usize>,
) {
    // Dedicated Race-only left panel instead of 3 crowded columns when `ChargenKind::Race` is active (`T115 P0`).
    if sewer_choice_idx.is_none()
        && active_menu.is_some_and(|m| m.eq_ignore_ascii_case("race"))
    {
        spawn_race_only_chargen_panel(p, kit, bsa, view, "Enter character name.");
        return;
    }

    let img = |parent: &mut ChildSpawnerCommands, path: &str, w: Val, h: Val| {
        if let Some(cache) = bsa {
            spawn_bsa_img_or_load(parent, cache, path, w, h, Color::WHITE);
        } else {
            queue_bsa_img(parent, path, w, h, Color::WHITE);
        }
    };
    let bg = |parent: &mut ChildSpawnerCommands, path: &str| {
        if let Some(cache) = bsa {
            spawn_bsa_bg_or_load(parent, cache, path, Color::WHITE);
        } else {
            queue_bsa_bg(parent, path, Color::WHITE);
        }
    };

    let sel_birthsign = view
        .birthsigns
        .get(view.selected_birthsign)
        .map(String::as_str)
        .unwrap_or("The Warrior");
    let sel_class = view
        .classes
        .get(view.selected_class)
        .map(String::as_str)
        .unwrap_or("Warrior");
    let blue = super::style::INK_ROYAL_BLUE;
    if let Some(cursor) = sewer_choice_idx {
        spawn_gen_nine_slice(p, bsa, Val::Px(590.0), Val::Px(265.0), 22.0, Color::WHITE, |card| {
            card.spawn(Node {
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceEvenly,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                ..default()
            }).with_children(|list| {
                spawn_title(list, kit, "Before exiting the sewers, you may revise", 19.0, INK_BODY);
                spawn_title(list, kit, "your character.", 19.0, INK_BODY);
                for (i, label) in ["Edit Race", "Edit Birthsign", "Edit Class", "Finished - Exit Sewers"].iter().enumerate() {
                    list.spawn((Node::default(), Pickable::default(), CardAction::Choose(i))).with_children(|entry| {
                        spawn_title(entry, kit, label, 20.0, if cursor == i { blue } else { INK_DARK });
                    });
                }
            });
        });
        return;
    }
    if let Some(draft) = &view.draft {
        let choices = draft.options();
        let Some(&current) = choices.get(draft.cursor) else { return };
        let (heading, selected, art) = match draft.page {
            0 => {
                let class = match current { "Combat" => "warrior", "Magic" => "mage", _ => "thief" };
                ("Choose your specialization.", &[][..], format!(r"textures\menus\level_up\class_creation\class_creation_{class}.dds"))
            }
            1 => ("Choose two favored attributes.", draft.attributes.as_slice(),
                format!(r"textures\menus\level_up\attributes_icons\attributes_icon_large_{}.dds", current.to_ascii_lowercase())),
            _ => ("Choose seven major skills.", draft.skills.as_slice(),
                format!(r"textures\menus\class\attributes\load_image_{}.dds", current.to_ascii_lowercase().replace(" armor", "_armor"))),
        };
        spawn_gen_nine_slice(p, bsa, Val::Px(790.0), Val::Px(540.0), 24.0, Color::WHITE, |card| {
            spawn_title(card, kit, heading, 20.0, INK_DARK);
            card.spawn(Node {
                flex_grow: 1.0, column_gap: Val::Px(22.0), padding: UiRect::all(Val::Px(16.0)), ..default()
            }).with_children(|row| {
                row.spawn(Node {
                    width: Val::Px(230.0), flex_direction: FlexDirection::Column, row_gap: Val::Px(6.0), ..default()
                }).with_children(|list| {
                    let first = draft.cursor.saturating_sub(5).min(choices.len().saturating_sub(11));
                    for (i, label) in choices.iter().enumerate().skip(first).take(11) {
                        list.spawn(Node { height: Val::Px(28.0), ..default() }).insert((Pickable::default(), CardAction::Choose(i))).with_children(|entry| {
                            if draft.cursor == i { bg(entry, paths::SHARED_PAPER_SELECTOR); }
                            spawn_title(entry, kit, label, 20.0, if selected.contains(&i) { CRIMSON } else { blue });
                        });
                    }
                });
                img(row, r"textures\menus\shared\shared_border_vertical_1.dds", Val::Px(12.0), Val::Px(370.0));
                row.spawn(Node {
                    flex_grow: 1.0, flex_direction: FlexDirection::Column, align_items: AlignItems::Center,
                    row_gap: Val::Px(12.0), ..default()
                }).with_children(|detail| {
                    // [observed: Oblivion - Textures - Compressed.bsa, menus/class/attributes]
                    // The cards occupy the top 352 pixels. Conjuration uses a narrower atlas.
                    let (u, v) = match draft.page {
                        0 => (368.0 / 512.0, 1.0),
                        1 => (1.0, 1.0),
                        _ => (if current == "Conjuration" { 1.0 } else { 0.5 }, 352.0 / 512.0),
                    };
                    detail.spawn(Node {
                        width: Val::Px(224.0), height: Val::Px(if draft.page == 1 { 224.0 } else { 308.0 }),
                        ..default()
                    }).with_children(|slot| spawn_bsa_bg_cropped(slot, bsa, &art, u, v, Color::WHITE));
                    spawn_title(detail, kit, current, 21.0, INK_DARK);
                    if draft.page != 0 {
                        detail.spawn(body_text(format!("Space to select or remove ({})", selected.len()), 16.0, INK_BODY));
                    }
                });
            });
            card.spawn(Node {
                justify_content: JustifyContent::FlexEnd, column_gap: Val::Px(14.0), ..default()
            }).with_children(|bar| {
                card_button(bar, bsa, "Back", CardAction::Back);
                card_button(bar, bsa, "Ok", CardAction::Accept);
            });
        });
        return;
    }
    let birth = active_menu == Some("Birthsign");
    // Capture-only views of the custom class choices, using the RPG roster.
    if let Some(page) = active_menu.filter(|p| p.starts_with("class_")) {
        use fnv_game::oblivion_rpg::OblivionAttribute;
        let title = match page {
            "class_spec" => "Choose a Specialization",
            "class_attributes" => "Choose Two Favored Attributes",
            "class_skills" => "Choose Seven Major Skills",
            _ => "Create a Custom Class",
        };
        spawn_gen_nine_slice(p, bsa, Val::Px(830.0), Val::Px(500.0), 24.0, Color::WHITE, |card| {
            spawn_title(card, kit, title, 26.0, INK_DARK);
            card.spawn(Node {
                width: Val::Percent(100.0), justify_content: JustifyContent::SpaceEvenly,
                padding: UiRect::top(Val::Px(32.0)), ..default()
            }).with_children(|row| {
                if page == "class_attributes" {
                    for group in OblivionAttribute::ALL.chunks(4) {
                        row.spawn(Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(22.0), ..default() })
                            .with_children(|col| {
                                for attr in group {
                                    col.spawn(Node { column_gap: Val::Px(10.0), ..default() }).with_children(|entry| {
                                        img(entry, attribute_icon_path(attr.name()), Val::Px(42.0), Val::Px(42.0));
                                        spawn_title(entry, kit, attr.name(), 22.0, blue);
                                    });
                                }
                            });
                    }
                } else if page == "class_custom" {
                    for label in ["Specialization", "Favored Attributes", "Major Skills"] {
                        spawn_title(row, kit, label, 21.0, blue);
                    }
                } else {
                    for (spec, skills) in super::stats::grouped_skills() {
                        row.spawn(Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(12.0), ..default() })
                            .with_children(|col| {
                                spawn_title(col, kit, spec.name(), 24.0, blue);
                                for skill in skills {
                                    if page == "class_skills" {
                                        col.spawn(Node { column_gap: Val::Px(8.0), ..default() }).with_children(|entry| {
                                            img(entry, paths::SHARED_PAPER_SELECTOR, Val::Px(22.0), Val::Px(22.0));
                                            spawn_title(entry, kit, skill.name(), 19.0, INK_DARK);
                                        });
                                    } else {
                                        spawn_title(col, kit, skill.name(), 17.0, INK_DARK);
                                    }
                                }
                            });
                    }
                }
            });
        });
        return;
    }
    if birth || active_menu == Some("Class") {
        let (items, selected) = if birth { (&view.birthsigns, view.selected_birthsign) } else { (&view.classes, view.selected_class) };
        spawn_gen_nine_slice(p, bsa, Val::Px(830.0), Val::Px(560.0), 24.0, Color::WHITE, |card| {
            if !birth {
                spawn_title(card, kit, "Select a class or create a custom class.", 20.0, INK_DARK);
            }
            card.spawn(Node {
                width: Val::Percent(100.0), flex_grow: 1.0, column_gap: Val::Px(18.0),
                padding: UiRect::all(Val::Px(12.0)), ..default()
            }).with_children(|row| {
                row.spawn(Node {
                    width: Val::Px(220.0), flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(7.0), ..default()
                }).with_children(|list| {
                    let first = selected.saturating_sub(6).min(items.len().saturating_sub(12));
                    for (idx, label) in items.iter().enumerate().skip(first).take(12) {
                        list.spawn(Node {
                            height: Val::Px(28.0), align_items: AlignItems::Center,
                            padding: UiRect::horizontal(Val::Px(5.0)), ..default()
                        }).insert((Pickable::default(), CardAction::Choose(idx))).with_children(|entry| {
                            if idx == selected { bg(entry, paths::SHARED_PAPER_SELECTOR); }
                            spawn_title(entry, kit, label, 21.0, blue);
                        });
                    }
                });
                img(row, r"textures\menus\shared\shared_border_vertical_1.dds", Val::Px(12.0), Val::Px(404.0));
                if birth {
                    row.spawn(Node {
                        flex_direction: FlexDirection::Column, width: Val::Px(474.0),
                        align_items: AlignItems::Center, row_gap: Val::Px(16.0), ..default()
                    }).with_children(|detail| {
                        if let Some(path) = birthsign_large_icon_path(sel_birthsign) {
                            img(detail, path, Val::Px(456.0), Val::Px(300.0));
                        }
                        super::style::spawn_bitmap_multiline(
                            detail, kit.body_face.as_ref().or(kit.subhead_face.as_ref()),
                            sign_description(sel_birthsign), 18.0, Some(430.0), INK_BODY,
                        );
                    });
                } else if let Some(class) = nvf_play::chargen::canonical_oblivion_classes().into_iter().find(|c| c.name == sel_class) {
                    let path = format!(r"textures\menus\level_up\class_creation\class_creation_{}.dds", class.name.to_ascii_lowercase());
                    // [observed: Oblivion - Textures - Compressed.bsa, menus/level_up/class_creation]
                    // The 21 paintings end by column 368 in their 512px textures.
                    row.spawn(Node { width: Val::Px(268.0), height: Val::Px(374.0), ..default() })
                        .with_children(|slot| spawn_bsa_bg_cropped(slot, bsa, &path, 368.0 / 512.0, 1.0, Color::WHITE));
                    row.spawn(Node {
                        flex_direction: FlexDirection::Column, align_items: AlignItems::FlexEnd,
                        flex_grow: 1.0, row_gap: Val::Px(5.0), ..default()
                    }).with_children(|stats| {
                        spawn_title(stats, kit, "Specialization", 20.0, blue);
                        stats.spawn(body_text(class.specialization.name(), 17.0, INK_BODY));
                        spawn_title(stats, kit, "Favored Attributes", 19.0, blue);
                        for attr in class.favored_attributes {
                            stats.spawn(body_text(attr.name(), 17.0, INK_BODY));
                        }
                        spawn_title(stats, kit, "Major Skills", 20.0, blue);
                        for skill in class.major_skills {
                            let name = skill.name();
                            stats.spawn(body_text(name, 17.0, INK_BODY));
                        }
                    });
                }
            });
            card.spawn(Node {
                width: Val::Percent(100.0), justify_content: JustifyContent::FlexEnd,
                column_gap: Val::Px(14.0), ..default()
            }).with_children(|bar| {
                if !birth { card_button(bar, bsa, "Custom Class", CardAction::Custom); }
                card_button(bar, bsa, "Done", CardAction::Accept);
            });
        });
        return;
    }
    let heading = active_menu.unwrap_or("Character Chronicle");

    spawn_gen_nine_slice(p, bsa, Val::Percent(96.0), Val::Px(560.0), 18.0, Color::WHITE, |c| {
        c.spawn(Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(10.0),
            padding: UiRect::all(Val::Px(8.0)),
            ..default()
        })
        .with_children(|inner| {
            spawn_title(inner, kit, heading, 24.0, MAGICKA_BLUE);
            spawn_rule(inner);
            inner
                .spawn(Node {
                    width: Val::Percent(100.0),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Row,
                    column_gap: Val::Px(12.0),
                    ..default()
                })
                .with_children(|cols| {
                    // Column 1: Race & FaceGen preview controls.
                    spawn_gen_nine_slice(cols, bsa, Val::Percent(32.0), Val::Percent(100.0), 10.0, Color::WHITE, |card| {
                        card.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(5.0),
                            padding: UiRect::all(Val::Px(4.0)),
                            ..default()
                        })
                        .with_children(|col| {
                            spawn_title(col, kit, "Race & FaceGen", 18.0, INK_DARK);
                            spawn_rule(col);
                            for (i, label) in view.races.iter().take(10).enumerate() {
                                let sel = i == view.selected_race;
                                col.spawn(Node {
                                    width: Val::Percent(100.0),
                                    position_type: PositionType::Relative,
                                    padding: UiRect::axes(Val::Px(6.0), Val::Px(2.0)),
                                    ..default()
                                })
                                .with_children(|r| {
                                    if sel {
                                        bg(r, paths::SHARED_PAPER_SELECTOR);
                                    }
                                    r.spawn(body_text(label, 13.0, if sel { CRIMSON } else { INK_BODY }));
                                });
                            }
                        });
                    });

                    // Column 2: Class list with real `small_*.dds` class icons + Custom Class button.
                    spawn_gen_nine_slice(cols, bsa, Val::Percent(34.0), Val::Percent(100.0), 10.0, Color::WHITE, |card| {
                        card.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_grow: 1.0,
                            flex_direction: FlexDirection::Column,
                            row_gap: Val::Px(4.0),
                            padding: UiRect::all(Val::Px(4.0)),
                            ..default()
                        })
                        .with_children(|col| {
                            spawn_title(col, kit, "Class", 18.0, INK_DARK);
                            spawn_rule(col);
                            if let Some(cls_icon) = class_small_icon_path(sel_class) {
                                col.spawn(Node {
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(8.0),
                                    ..default()
                                })
                                .with_children(|hdr| {
                                    img(hdr, cls_icon, Val::Px(40.0), Val::Px(40.0));
                                    hdr.spawn(body_text(sel_class, 15.0, MAGICKA_BLUE));
                                });
                            }
                            for (i, label) in view.classes.iter().take(7).enumerate() {
                                let sel = i == view.selected_class;
                                col.spawn(Node {
                                    width: Val::Percent(100.0),
                                    position_type: PositionType::Relative,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(6.0),
                                    padding: UiRect::axes(Val::Px(6.0), Val::Px(2.0)),
                                    ..default()
                                })
                                .with_children(|r| {
                                    if sel {
                                        bg(r, paths::SHARED_PAPER_SELECTOR);
                                    }
                                    if let Some(p_icon) = class_small_icon_path(label) {
                                        img(r, p_icon, Val::Px(20.0), Val::Px(20.0));
                                    }
                                    r.spawn(body_text(label, 12.5, if sel { CRIMSON } else { INK_BODY }));
                                });
                            }
                            spawn_real_button(col, bsa, paths::BUTTON_LONG_OFF, "Custom Class", 140.0, 28.0, INK_DARK);
                        });
                    });

                    // Column 3: Birthsign with large authentic birthsign DDS illustration.
                    spawn_gen_nine_slice(cols, bsa, Val::Percent(34.0), Val::Percent(100.0), 10.0, Color::WHITE, |card| {
                        card.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(6.0),
                            padding: UiRect::all(Val::Px(4.0)),
                            ..default()
                        })
                        .with_children(|col| {
                            spawn_title(col, kit, "Birthsign", 18.0, INK_DARK);
                            spawn_rule(col);
                            if let Some(art) = birthsign_large_icon_path(sel_birthsign) {
                                img(col, art, Val::Px(150.0), Val::Px(150.0));
                            }
                            col.spawn(body_text(sel_birthsign, 14.5, MAGICKA_BLUE));
                            for (i, label) in view.birthsigns.iter().take(5).enumerate() {
                                let sel = i == view.selected_birthsign;
                                col.spawn(body_text(
                                    label,
                                    12.5,
                                    if sel { CRIMSON } else { INK_BODY },
                                ));
                            }
                        });
                    });
                });
        });
    });
}

// =============================================================================
// 13. MessageBox / TextInput (`MSG_BG`, `MSG_FRAME_TOP`, `MSG_FRAME_BOTTOM`)
// =============================================================================

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageBoxView {
    pub title: String,
    pub body: String,
    pub buttons: Vec<String>,
    pub selected: usize,
}

pub fn spawn_message_box_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &MessageBoxView,
) {
    // Centered ornate vine-carved wooden border + aged parchment popup (`ref_23.jpg`).
    const BORDER: f32 = 16.0;
    p.spawn(Node {
        width: Val::Px(540.0),
        min_height: Val::Px(250.0),
        position_type: PositionType::Relative,
        padding: UiRect::all(Val::Px(BORDER)),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|frame| {
        super::style::spawn_bsa_carved_frame_edges(
            frame,
            bsa,
            BORDER,
            Color::srgb(0.92, 0.84, 0.72),
        );
        frame
            .spawn(Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                position_type: PositionType::Relative,
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::axes(Val::Px(28.0), Val::Px(20.0)),
                row_gap: Val::Px(12.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|root| {
                spawn_bsa_bg_cropped(root, Some(bsa), paths::MSG_BG, 0.694, 0.759, Color::WHITE);
                if !view.title.is_empty() {
                    spawn_title(root, kit, &view.title, 21.0, Color::srgb(0.32, 0.18, 0.08));
                    spawn_rule(root);
                }
                root.spawn(body_text(&view.body, 15.0, Color::srgb(0.28, 0.16, 0.08)));
                root.spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::Center,
                    column_gap: Val::Px(12.0),
                    ..default()
                })
                .with_children(|bar| {
                    for (i, label) in view.buttons.iter().enumerate() {
                        let tex = if i == view.selected {
                            paths::BUTTON_SHORT_ON
                        } else {
                            paths::BUTTON_SHORT_OFF
                        };
                        spawn_real_button(bar, Some(bsa), tex, label, 114.0, 32.0, Color::srgb(0.32, 0.18, 0.08));
                    }
                });
            });
    });
}

/// View model for Oblivion's Quest Updated popup (`ref_23.jpg`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestUpdatedPopupView {
    pub quest_title: String,
    pub date_label: String,
    pub body: String,
    pub icon_path: Option<String>,
}

/// Render an authentic Oblivion `Quest updated` popup (`ref_23.jpg`):
/// ornate vine-carved wooden border, aged parchment, `Quest updated` header,
/// quest icon + dark-blue title + crimson date + dark-brown body + centered `Continue`.
pub fn spawn_quest_updated_popup_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &QuestUpdatedPopupView,
) {
    const BORDER: f32 = 18.0;
    p.spawn(Node {
        width: Val::Px(740.0),
        min_height: Val::Px(264.0),
        position_type: PositionType::Relative,
        padding: UiRect::all(Val::Px(BORDER)),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|frame| {
        super::style::spawn_bsa_carved_frame_edges(
            frame,
            bsa,
            BORDER,
            Color::srgb(0.92, 0.84, 0.72),
        );
        frame
            .spawn(Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                position_type: PositionType::Relative,
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::axes(Val::Px(24.0), Val::Px(16.0)),
                row_gap: Val::Px(9.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|root| {
                spawn_bsa_bg_cropped(root, Some(bsa), paths::MSG_BG, 0.694, 0.759, Color::WHITE);
                // Centered `Quest updated` header + subtle divider.
                root.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: Val::Px(6.0),
                    ..default()
                })
                .with_children(|hdr| {
                    spawn_title(hdr, kit, "Quest updated", 24.0, Color::srgb(0.24, 0.13, 0.05));
                    spawn_rule(hdr);
                });
                // Quest icon + dark-blue title + rich crimson date (`ref_23.jpg`).
                root.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(14.0),
                    ..default()
                })
                .with_children(|qrow| {
                    let icon = view
                        .icon_path
                        .as_deref()
                        .unwrap_or("textures\\menus\\icons\\quest\\icon_amulet_of_king.dds");
                    spawn_bsa_img_or_load(qrow, bsa, icon, Val::Px(46.0), Val::Px(46.0), Color::WHITE);
                    qrow.spawn(Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(2.0),
                        ..default()
                    })
                    .with_children(|meta| {
                        spawn_title(meta, kit, &view.quest_title, 24.0, super::style::INK_ROYAL_BLUE);
                        meta.spawn(body_text(&view.date_label, 16.0, CRIMSON));
                    });
                });
                root.spawn(body_text(&view.body, 18.0, Color::srgb(0.20, 0.11, 0.045)));
                // Centered unboxed Continue action (`ref_23.jpg` / `D125`).
                root.spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::Center,
                    padding: UiRect::top(Val::Px(6.0)),
                    ..default()
                })
                .with_children(|bar| {
                    spawn_title(bar, kit, "Continue", 22.0, Color::srgb(0.24, 0.13, 0.05));
                });
            });
    });
}

// =============================================================================
// 14. Loading Screen (`ref_22.jpg` — 100% verified BSA textures)
// =============================================================================

/// View model for Oblivion's parchment Loading Screen (`ref_22.jpg`).
#[derive(Clone, Debug, PartialEq)]
pub struct LoadingScreenView {
    pub tip_text: String,
    pub progress: f32,
    pub art_path: Option<String>,
}

impl Default for LoadingScreenView {
    fn default() -> Self {
        Self {
            tip_text: String::new(),
            progress: 0.0,
            art_path: None,
        }
    }
}

/// Render an authentic Oblivion Loading Screen (`ref_22.jpg`):
/// full-bleed sepia Cyrodiil map parchment backdrop (`LOADING_BG`), ornate carved
/// wooden illustration frame, cream tip text box, red ribbon progress bar with
/// brass slider clasp, and `"Loading..."` label.
pub fn spawn_loading_screen_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &LoadingScreenView,
) {
    let art = view
        .art_path
        .as_deref()
        .unwrap_or(paths::LOADING_DEFAULT_ART);
    let pct = if view.progress.is_finite() {
        view.progress.clamp(0.0, 1.0)
    } else {
        0.0
    };

    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Percent(100.0),
        position_type: PositionType::Relative,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        // Sepia parchment backdrop fills widescreen edges around the fitted 4:3 loading illustration.
        spawn_bsa_bg_or_load(root, bsa, paths::LOADING_BG, Color::WHITE);

        // Fitted 4:3 illustration frame so the inner cream band & tip text stay locked inside
        // the illustration's own bounds at every aspect ratio (`T115 P1`).
        root.spawn(Node {
            height: Val::Percent(100.0),
            max_width: Val::Percent(100.0),
            aspect_ratio: Some(4.0 / 3.0),
            position_type: PositionType::Relative,
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::FlexEnd,
            padding: UiRect::bottom(Val::Percent(4.2)),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|illu| {
            spawn_bsa_bg_or_load(illu, bsa, art, Color::WHITE);

            // Tip overlaid strictly inside the fitted illustration's inner cream band.
            illu.spawn(Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(25.0),
                right: Val::Percent(25.0),
                bottom: Val::Percent(30.0),
                height: Val::Percent(12.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                padding: UiRect::axes(Val::Px(4.0), Val::Px(1.0)),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|tip| {
                tip.spawn(body_text(&view.tip_text, 15.5, Color::srgb(0.20, 0.10, 0.04)));
            });

            // Shorter red ribbon progress bar with left/right brass terminals (`ref_22.jpg`).
            illu.spawn(Node {
                width: Val::Px(188.0),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: Val::Px(8.0),
                ..default()
            })
            .with_children(|prog| {
                prog.spawn(Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(20.0),
                    position_type: PositionType::Relative,
                    overflow: Overflow::clip(),
                    ..default()
                })
                .with_children(|bar| {
                    spawn_real_ribbon(bar, Some(bsa), paths::RIBBON_FULL_RED, pct, 20.0);
                    // Left & right brass terminal caps (`RIBBON_SLIDER`).
                    bar.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Px(14.0),
                            height: Val::Px(20.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|cap| {
                        spawn_bsa_bg_cropped(cap, Some(bsa), paths::RIBBON_SLIDER, 0.75, 0.875, Color::WHITE);
                    });
                    bar.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            right: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Px(14.0),
                            height: Val::Px(20.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|cap| {
                        spawn_bsa_bg_cropped(cap, Some(bsa), paths::RIBBON_SLIDER, 0.75, 0.875, Color::WHITE);
                    });
                    bar.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Percent((pct * 88.0).clamp(0.0, 88.0)),
                            top: Val::Px(-1.0),
                            width: Val::Px(20.0),
                            height: Val::Px(22.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|clasp| {
                        spawn_bsa_bg_cropped(clasp, Some(bsa), paths::RIBBON_SLIDER, 0.75, 0.875, Color::WHITE);
                    });
                });
                spawn_title(prog, kit, "Loading...", 23.0, Color::srgb(0.22, 0.11, 0.04));
            });
        });
    });
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextInputView {
    pub prompt: String,
    pub value: String,
}

pub fn spawn_text_input_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    view: &TextInputView,
) {
    spawn_message_box_bsa(
        p,
        kit,
        bsa,
        &MessageBoxView {
            title: view.prompt.clone(),
            body: if view.value.is_empty() {
                "_".to_string()
            } else {
                format!("{}_", view.value)
            },
            buttons: vec!["Ok".to_string(), "Cancel".to_string()],
            selected: 0,
        },
    );
}

#[derive(Component, Clone, Copy)]
pub(crate) enum SackAction {
    Switch(bool),
    Row(bool, usize),
    TakeAll,
    Exit,
}

impl SackAction {
    fn commands(self) -> [Option<nvf_play::menu::model::Command>; 2] {
        use nvf_play::menu::model::{Command, Side};
        match self {
            Self::Switch(container) => [Some(Command::Focus(if container {Side::Player} else {Side::Container})), None],
            Self::Row(container, i) => [
                Some(Command::Hover(if container {Side::Container} else {Side::Player}, i)),
                Some(Command::OneSingle),
            ],
            Self::TakeAll => [Some(Command::TakeAll), None],
            Self::Exit => [Some(Command::Close), None],
        }
    }
}

fn sack_click(click: On<PointerClick>, buttons: Query<&SackAction>, mut out: MessageWriter<nvf_play::menu::MenuInput>) {
    if click.button != PointerButton::Primary { return; }
    if let Ok(action) = buttons.get(click.entity) {
        for command in action.commands().into_iter().flatten() {
            out.write(nvf_play::menu::MenuInput(command));
        }
    }
}

#[test]
fn sack_mouse_commands() {
    use nvf_play::menu::model::{Command, Side};
    assert!(matches!(SackAction::Row(true,1).commands(),[Some(Command::Hover(Side::Container,1)),Some(Command::OneSingle)]));
    assert!(matches!(SackAction::TakeAll.commands()[0],Some(Command::TakeAll)));
    assert!(matches!(SackAction::Exit.commands()[0],Some(Command::Close)));
}
