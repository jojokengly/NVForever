//! Real overlay measurements against the controls installed by nvf-touch.
use bevy::prelude::*;
use nvf_touch::{TouchVisual, overlay_test_support::*};

fn sample_overlay_readings(view_size: Vec2) -> crate::perf_overlay::Readings {
    use crate::upscaler::{DlssModel, DrawnUpscale, UpscaleQuality, UpscalerChoice};
    let choice = UpscalerChoice::Sgsr2(UpscaleQuality::UltraPerformance);
    let render = UVec2::new(((view_size.x * 0.33).round() as u32).max(1), ((view_size.y * 0.33).round() as u32).max(1));
    let output = UVec2::new(view_size.x.round() as u32, view_size.y.round() as u32);
    crate::perf_overlay::Readings {
        frame: Some(crate::perf_overlay::FrameReading {
            fps: 120.0,
            mean_ms: 8.33,
            worst_ms: 14.0,
            low_ms: 14.2,
            slowest_ms: 16.0,
            shown_fps: Some(120.0),
        }),
        cpu: Some(45.0),
        game_cores: Some(2.4),
        gpu: Some(82.0),
        gpu_game: true,
        vram_mb: Some((4200, 8000)),
        vram_capacity_mb: Some(8000),
        game_ram_mb: Some(3800),
        ram_share: Some(0.32),
        vram_warn: false,
        ram_warn: false,
        split: None,
        loaded: None,
        upscale: Some(crate::perf_overlay::Upscale {
            effective: choice,
            model: DlssModel::Default,
            drawn: Some(DrawnUpscale::Upscaled { choice, render, output }),
            window: Some(output),
        }),
    }
}

fn measured_panel_for_mode(size: Vec2, scale: f32, row_flags: crate::perf_overlay::Rows) -> Vec2 {
    let readings = sample_overlay_readings(size);
    crate::perf_overlay::measured_panel_footprint_px(&readings, row_flags, scale, size)
}

#[derive(Clone, Copy)]
struct OverlayCheckFlags {
    editing: bool,
    editor_bottom: bool,
    gyro_enabled: bool,
}

fn assert_overlay_clears_all_obstacles(
    cfg: &Config,
    size: Vec2,
    stick_center: Vec2,
    scale: f32,
    row_flags: crate::perf_overlay::Rows,
    flags: OverlayCheckFlags,
) -> (f32, f32) {
    let obstacles = collect_touch_overlay_obstacles(
        cfg,
        size,
        stick_center,
        nvf_play::touch_safe_area::SafeInsets::default(),
        nvf_play::touch_safe_area::SafeInsets::default(),
        true,
        false,
        flags.editing,
        false,
        flags.editor_bottom,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        flags.gyro_enabled,
        true,
    );
    let panel_px = measured_panel_for_mode(size, scale, row_flags);
    let offset = crate::perf_overlay::resolve_panel_offset(panel_px, scale, size, &obstacles);
    let panel_rect = crate::perf_overlay::panel_rect_from_offset_vh(offset.0, offset.1, panel_px, size);
    for (idx, obs) in obstacles.iter().enumerate() {
        assert!(
            panel_rect.intersect(*obs).is_empty(),
            "preset={} size={size} scale={scale} rows={row_flags:?} editing={} gyro={}: panel {panel_rect:?} intersects obstacle #{idx} {obs:?}",
            cfg.preset_name,
            flags.editing,
            flags.gyro_enabled
        );
    }
    assert!(panel_rect.min.x >= 0.0 && panel_rect.max.x <= size.x + 0.5);
    assert!(panel_rect.min.y >= 0.0 && panel_rect.max.y <= size.y + 0.5);
    offset
}

#[test]
fn full_and_minimal_overlay_avoid_all_touch_buttons_across_presets_and_scales() {
    use crate::perf_overlay::{Low, Rows};
    let minimal_rows = Rows {
        fps: true,
        graph: false,
        split: false,
        cpu: false,
        gpu: false,
        vram: false,
        ram: false,
        loaded: false,
        upscale: true,
        version: true,
        low: Low::OnePercent,
    };
    let full_rows = Rows { upscale: true, ..Rows::default() };
    let full_with_graph = Rows { graph: true, upscale: true, ..Rows::default() };
    let sizes = [
        Vec2::new(2772.0, 1272.0),
        Vec2::new(2400.0, 1080.0),
        Vec2::new(1920.0, 1080.0),
        Vec2::new(924.0, 424.0),
        Vec2::new(1280.0, 720.0),
    ];
    let playing_gyro = OverlayCheckFlags { editing: false, editor_bottom: false, gyro_enabled: true };
    for size in sizes {
        for scale in [1.0, 1.25] {
            for row_flags in [minimal_rows, full_rows, full_with_graph] {
                for preset_name in ["classic", "explorer", "combat", "claw", "compact", "wide", "controller"] {
                    let mut cfg = Config::default();
                    cfg.apply_preset(preset_name);
                    let stick_center = cfg.center(Target::Stick, size);
                    assert_overlay_clears_all_obstacles(&cfg, size, stick_center, scale, row_flags, playing_gyro);
                }

                // Custom user layout: Reload moved above 45% or below 45% where a tall overlay could reach.
                let mut custom_high = Config::default();
                custom_high.buttons[3].center = Vec2::new(0.88, 0.30);
                let stick_center = custom_high.center(Target::Stick, size);
                assert_overlay_clears_all_obstacles(&custom_high, size, stick_center, scale, row_flags, playing_gyro);

                let mut custom_mid = Config::default();
                custom_mid.buttons[3].center = Vec2::new(0.88, 0.48);
                assert_overlay_clears_all_obstacles(&custom_mid, size, stick_center, scale, row_flags, playing_gyro);
            }
        }

        // Hidden touch controls and active controller keep the exact desktop anchor.
        let cfg = Config::default();
        let stick_center = cfg.center(Target::Stick, size);
        assert!(
            collect_touch_overlay_obstacles(
                &cfg, size, stick_center, default(), default(), true, false, false, false, false, false, false,
                true, false, false, false, false, false, true, true,
            ).is_empty(),
            "hidden touch controls produce no obstacles at {size}"
        );
        assert!(
            collect_touch_overlay_obstacles(
                &cfg, size, stick_center, default(), default(), true, false, false, false, false, false, false,
                false, true, false, false, false, false, true, true,
            ).is_empty(),
            "controller input produces no obstacles at {size}"
        );

        // Southpaw with Gyro enabled (playing AND layout-editing) clears all buttons
        // including mirrored Gyro and EditorPanel; outside the top editor bar it keeps the
        // exact default top-right placement.
        let southpaw = Config::preset(true);
        let sp_stick = southpaw.center(Target::Stick, size);
        for row_flags in [minimal_rows, full_rows] {
            let offset_play = assert_overlay_clears_all_obstacles(&southpaw, size, sp_stick, 1.0, row_flags, playing_gyro);
            assert_eq!(
                offset_play,
                crate::perf_overlay::default_offset_vh(1.0),
                "southpaw + Gyro (playing, {row_flags:?}) at {size} must keep default top-right corner"
            );
            // Top-docked editor bar is avoided without overlap; bottom-docked editor restores top-right corner.
            assert_overlay_clears_all_obstacles(
                &southpaw,
                size,
                sp_stick,
                1.0,
                row_flags,
                OverlayCheckFlags { editing: true, editor_bottom: false, gyro_enabled: true },
            );
            let offset_edit_bottom = assert_overlay_clears_all_obstacles(
                &southpaw,
                size,
                sp_stick,
                1.0,
                row_flags,
                OverlayCheckFlags { editing: true, editor_bottom: true, gyro_enabled: true },
            );
            assert_eq!(
                offset_edit_bottom,
                crate::perf_overlay::default_offset_vh(1.0),
                "southpaw + Gyro (editing bottom-docked, {row_flags:?}) at {size} must keep default top-right corner"
            );
        }
    }
}

#[test]
fn floating_stick_displaced_from_config_avoids_overlay_overlap() {
    let cfg = Config::default();
    let size = Vec2::new(1280.0, 720.0);
    let default_stick = cfg.center(Target::Stick, size);
    // Active floating movement contact placed high on the right where an avoided overlay can sit.
    let active_contact_origin = Vec2::new(0.72, 0.22);
    let displaced_stick = active_contact_origin * size;
    let obstacles = collect_touch_overlay_obstacles(
        &cfg,
        size,
        displaced_stick,
        default(),
        default(),
        true,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        true,
        true,
    );
    let stick_d = cfg.diameter(Target::Stick, size);
    let expected_stick_rect = Rect::from_center_size(displaced_stick, Vec2::splat(stick_d));
    let stale_config_rect = Rect::from_center_size(default_stick, Vec2::splat(stick_d));
    assert!(
        obstacles.contains(&expected_stick_rect),
        "obstacles must record active floating contact stick origin {displaced_stick}"
    );
    assert!(
        !obstacles.contains(&stale_config_rect),
        "obstacles must not record stale config origin {default_stick} while displaced"
    );

    let full_rows = crate::perf_overlay::Rows {
        upscale: true,
        graph: true,
        ..crate::perf_overlay::Rows::default()
    };
    assert_overlay_clears_all_obstacles(
        &cfg,
        size,
        displaced_stick,
        1.0,
        full_rows,
        OverlayCheckFlags { editing: false, editor_bottom: false, gyro_enabled: true },
    );
}

#[test]
fn touch_captions_use_no_wrap_and_two_line_wrapped_caption_never_overlaps_fps_overlay() {
    // 1. Verify spawned TouchVisual::Caption nodes enforce LineBreak::NoWrap so short labels
    //    such as "Pip-Boy" stay on a single line instead of wrapping to "Pip-\nBoy".
    let mut app = App::new();
    app.init_resource::<Assets<Image>>();
    app.add_systems(Startup, labels);
    app.update();
    let mut caption_q = app.world_mut().query::<(&TouchVisual, &Text, &TextLayout)>();
    let captions: Vec<_> = caption_q
        .iter(app.world())
        .filter(|(v, _, _)| matches!(v, TouchVisual::Caption))
        .collect();
    assert_eq!(captions.len(), BUTTON_COUNT, "every touch button must spawn a caption");
    for (_, text, layout) in captions {
        assert_eq!(
            layout.linebreak,
            LineBreak::NoWrap,
            "touch button caption {:?} must enforce LineBreak::NoWrap",
            text.0
        );
    }

    // 2. Even if a caption wraps onto 2 lines (e.g. "Pip-\nBoy" at 2 * 16px = 32px below
    //    top=102%), the resolved perf overlay ("FPS" top row) must still clear it cleanly.
    let cfg = Config::default();
    let rows = crate::perf_overlay::Rows { upscale: true, ..crate::perf_overlay::Rows::default() };
    for size in [Vec2::new(2772.0, 1272.0), Vec2::new(924.0, 424.0), Vec2::new(1280.0, 720.0)] {
        let stick_center = cfg.center(Target::Stick, size);
        let obstacles = collect_touch_overlay_obstacles(
            &cfg, size, stick_center, default(), default(), true, false, false, false, false,
            false, false, false, false, false, false, false, false, true, true,
        );
        let panel_px = measured_panel_for_mode(size, 1.0, rows);
        let offset = crate::perf_overlay::resolve_panel_offset(panel_px, 1.0, size, &obstacles);
        let panel_rect = crate::perf_overlay::panel_rect_from_offset_vh(offset.0, offset.1, panel_px, size);

        // Check Pip-Boy button (TAB_BUTTON) with a simulated 2-line wrapped caption box.
        let target = Target::Button(TAB_BUTTON);
        let d = cfg.diameter(target, size);
        let geom = cfg.appearance.geometry(d);
        let center = cfg.center(target, size);
        let button_rect = Rect::from_center_size(center, Vec2::new(geom.width, geom.height));
        let caption_top = button_rect.min.y + geom.height * (CAPTION_TOP_PERCENT * 0.01);
        let two_line_caption_rect = Rect::from_corners(
            Vec2::new(button_rect.min.x, caption_top),
            Vec2::new(button_rect.max.x, (caption_top + 2.0 * CAPTION_LINE_HEIGHT_PX).min(size.y)),
        );
        assert!(
            panel_rect.intersect(two_line_caption_rect).is_empty(),
            "at {size}, FPS overlay {panel_rect:?} must not clip 2-line wrapped Pip-Boy caption {two_line_caption_rect:?}"
        );
    }
}
