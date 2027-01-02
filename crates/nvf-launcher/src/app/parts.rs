//! A player-made theme's button pictures and window icon (phase 3 of #6949;
//! docs/design/launcher-custom-themes.md, "Pictures (phases 2 and 3)") [design]: which file each
//! picture wants (the theme in use's, the editor's draft), the looks the buttons draw this
//! frame, the window icon, and what the editor's rows do.

use super::pictures::{part, part_in_folder, Want};
use super::*;
use crate::button_look::{self, Look};
use crate::custom_theme::{ICON_PART, PARTS};
use crate::theme_picture::Reason;
use eframe::egui::IconData;

/// What the editor's picture rows ask of the App.
pub(super) enum PartAct {
    /// Use the path typed in picture `.0`'s box.
    Typed(usize),
    /// The system's file dialog, for picture `.0`.
    Choose(usize),
    Remove(usize),
}

/// The window icon NVForever's own icon.
pub fn default_icon() -> Option<IconData> {
    eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon-64.png")).ok()
}

/// The pixels of `icon` in a square of `side` pixels: a picture that is not square stands in the
/// middle with nothing beside it, never squashed. Scaled with its colours premultiplied, so that
/// the black of see-through pixels does not darken its edge.
#[cfg(any(windows, test))]
fn icon_at(icon: &IconData, side: u32) -> Option<Vec<u8>> {
    use image::{imageops, RgbaImage};
    let mut picture = RgbaImage::from_raw(icon.width, icon.height, icon.rgba.clone())?;
    for p in picture.pixels_mut() {
        p.0 = Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]).to_array();
    }
    let long = icon.width.max(icon.height);
    let mut square = RgbaImage::new(long, long);
    imageops::replace(&mut square, &picture, ((long - icon.width) / 2).into(), ((long - icon.height) / 2).into());
    Some(super::pictures::straight(&imageops::resize(&square, side, side, imageops::FilterType::Lanczos3)))
}

/// Gives the window `icon`.
#[cfg(not(windows))]
fn set_window_icon(ctx: &egui::Context, _frame: &eframe::Frame, icon: Arc<IconData>) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(icon)));
}

/// Gives the window `icon`. Windows holds two for a window: the title bar shows the small one and
/// Alt+Tab the large one [documented: Microsoft Learn, "WM_SETICON message"], which is the
/// taskbar's too (winit's name for it). egui's command sets the small one only, so both are set
/// here, each at the size it is drawn at (16 and 32 px at 100 %), as eframe does for the icon the
/// window opens with.
#[cfg(windows)]
fn set_window_icon(_ctx: &egui::Context, frame: &eframe::Frame, icon: Arc<IconData>) {
    use winit::{platform::windows::WindowExtWindows, window::Icon};
    let Some(window) = frame.winit_window() else { return };
    let sized = |side: f64| {
        let side = (side * window.scale_factor()).round() as u32;
        Icon::from_rgba(icon_at(&icon, side)?, side, side).ok()
    };
    if let (Some(small), Some(large)) = (sized(16.0), sized(32.0)) {
        window.set_window_icon(Some(small));
        window.set_taskbar_icon(Some(large));
    }
}

impl App {
    /// Once per frame, before anything is drawn: what each picture wants, and the looks the buttons
    /// draw this frame (the draft's while Show is on, else the theme in use's). A picture nobody
    /// wants any more is dropped, so its texture is freed.
    pub(super) fn part_pictures(&mut self, ctx: &egui::Context) {
        let home = self.home.as_ref().map(|h| h.root.clone());
        for i in 0..PARTS {
            let in_use = self.in_use_folder().and_then(|(dir, c)| part_in_folder(&dir, c, i));
            self.pictures.want(part(false, i), in_use, home.as_deref(), ctx);
            let draft = self.draft_part_want(i);
            self.pictures.want(part(true, i), draft, home.as_deref(), ctx);
        }
        let show = self.themes.editor.as_ref().is_some_and(|e| e.show);
        let mut looks = [None; 3];
        for (k, look) in looks.iter_mut().enumerate() {
            *look = self.pictures.part_pic(show, k * 3).map(|normal| Look {
                normal,
                hover: self.pictures.part_pic(show, k * 3 + 1),
                pressed: self.pictures.part_pic(show, k * 3 + 2),
                selected: None,
                disabled: None,
                on_page: true,
            });
        }
        // A style dresses the buttons in place of the theme's pictures.
        if let Some(worn) = self.skins.worn().filter(|_| self.styled()) {
            looks = worn.looks;
        }
        button_look::set(looks);
    }

    /// Once per frame: gives the window the icon of the theme in use once it has loaded, or
    /// NVForever's own back.
    pub(super) fn window_icon(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        // On Windows eframe sets the icon the window opened with in the first frame that finds the
        // window active, over any set before it [documented: eframe 0.37, src/native/app_icon.rs],
        // so a theme's waits for the focus. It waits for the window too: `icon_change` gives it once.
        if cfg!(windows) && (ctx.input(|i| i.viewport().focused) != Some(true) || frame.winit_window().is_none()) {
            return;
        }
        let Some(icon) = self.pictures.icon_change() else { return };
        if let Some(icon) = icon.or_else(|| default_icon().map(Arc::new)) {
            set_window_icon(ctx, frame, icon);
        }
    }

    /// The file the editor's draft wants for picture `i`.
    fn draft_part_want(&self, i: usize) -> Option<Result<Want, Reason>> {
        let ed = self.themes.editor.as_ref()?;
        if let Some(p) = &ed.picks[i] {
            return Some(Ok(p.clone()));
        }
        part_in_folder(&self.saved_folder()?, &ed.draft, i)
    }

    /// Uses a picture file the player gave in the editor's draft for picture `i`: in place when
    /// it is in the theme's own folder, else read from where it is and copied on Save.
    pub(super) fn use_part(&mut self, i: usize, path: PathBuf) {
        let own = self.own_file(&path);
        let Some(ed) = self.themes.editor.as_mut() else { return };
        let copied = own.is_some() && ed.draft.part_file(i) == own.as_deref() && ed.draft.part_copied(i);
        ed.draft.set_part(i, own.as_deref().unwrap_or_default(), copied);
        ed.picks[i] = Some(if own.is_some() { Want::InFolder(path) } else { Want::Picked(path) });
        self.pictures.slot(part(true, i)).retry = true;
    }

    pub(super) fn part_act(&mut self, act: PartAct) {
        match act {
            PartAct::Typed(i) => {
                if let Some(p) = self.typed(|e| &e.part_text[i]) {
                    self.use_part(i, p);
                }
            }
            PartAct::Choose(i) => self.choose_picture(Some(i)),
            PartAct::Remove(i) => {
                if let Some(ed) = self.themes.editor.as_mut() {
                    ed.draft.clear_part(i);
                    // A kind's normal picture takes its hover and pressed ones with it.
                    let end = if i != ICON_PART && i % 3 == 0 { i + 3 } else { i + 1 };
                    ed.picks[i..end].fill(None);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(rgba: &[u8], side: usize, x: usize, y: usize) -> [u8; 4] {
        rgba[(y * side + x) * 4..][..4].try_into().unwrap()
    }

    #[test]
    fn an_icon_that_is_not_square_keeps_its_shape() {
        let red = [200, 40, 40, 255];
        for (width, height) in [(64, 32), (32, 64)] {
            let icon = IconData { rgba: red.repeat(64 * 32), width, height };
            let out = icon_at(&icon, 16).unwrap();
            assert_eq!(out.len(), 16 * 16 * 4);
            assert_eq!(pixel(&out, 16, 8, 8), red, "{width} x {height}");
            let (edge, end) = if width > height { ((8, 1), (1, 8)) } else { ((1, 8), (8, 1)) };
            // The scaling leaves a trace of a step or two there.
            assert!(pixel(&out, 16, edge.0, edge.1)[3] < 4, "{width} x {height}: nothing beside it");
            assert_eq!(pixel(&out, 16, end.0, end.1), red, "{width} x {height}: as long as the square");
        }
    }

    #[test]
    fn an_icon_with_see_through_corners_gets_no_dark_rim() {
        // A light disc; the pixels round it are black and see-through, as the loader gives them.
        let disc = |i: i32| if (i % 64 - 32).pow(2) + (i / 64 - 32).pow(2) < 900 { [240, 240, 240, 255] } else { [0; 4] };
        let icon = IconData { rgba: (0..64 * 64).flat_map(disc).collect(), width: 64, height: 64 };
        for p in icon_at(&icon, 16).unwrap().as_chunks::<4>().0 {
            assert!(p[3] < 32 || p[0] >= 230, "a dark pixel at the edge: {p:?}");
        }
    }
}
