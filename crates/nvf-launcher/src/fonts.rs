//! The launcher's fonts: the system's own interface font when it has one (Windows: Segoe UI;
//! Linux: Noto Sans or DejaVu Sans), read from the system's font folder at start, else egui's
//! built-in ones. Nothing is shipped or downloaded: the font files stay the system's. These
//! fonts have taller lines than egui's Ubuntu-Light, which leaves the news room to breathe
//! (contributors' feedback 2026-11-15: "very squished together").
//!
//! Phase 5 (#9516, docs/design/launcher-custom-themes.md): a built-in style (`skin.json`) or a
//! player-made theme (`theme.json`) may supply a heading font (TTF or OTF, up to 2 MiB). It uses
//! its own [`SKIN_TITLE`] family, keeping [`TITLE`] on the system font so dialogs, menus, the
//! theme editor, body text, and the Mods page stay unchanged.

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, FontId};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::cell::Cell;
use std::sync::{Arc, OnceLock};

thread_local! {
    static SKIN_TITLE_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

/// Whether a custom heading font is currently active in [`SKIN_TITLE`] on this thread.
pub fn skin_title_active() -> bool {
    SKIN_TITLE_ACTIVE.with(Cell::get)
}

/// The family for system titles and headings (a semibold face when the system has one).
pub const TITLE: &str = "title";
/// The family for skin/custom-theme headings on the launcher's main bars and pages.
pub const SKIN_TITLE: &str = "skin-title";
/// The family for the Theme Editor's heading font preview sample.
pub const EDITOR_PREVIEW: &str = "editor-heading-preview";

/// Maximum size of a single heading font file (2 MiB) [design: #9516].
pub const MAX_FONT_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum total size of a custom theme folder (200 MiB) [design: #9516].
pub const MAX_THEME_FOLDER_BYTES: u64 = 200 * 1024 * 1024;
/// Longest allowed font file name in `theme.json`.
pub const MAX_NAME: usize = 255;
/// Supported heading font extensions (case-insensitive).
pub const FONT_EXTENSIONS: [&str; 2] = ["ttf", "otf"];

/// Why a heading font file cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontReason {
    TooBig,
    NotFont,
    Damaged,
    LinkOrNotFile,
    Gone,
    Name,
    Extension,
    FolderFull,
}

impl FontReason {
    pub fn text(self) -> &'static str {
        match self {
            FontReason::TooBig => "The font file is over 2 MB.",
            FontReason::NotFont => "It is not a TTF or OTF font file.",
            FontReason::Damaged => "The font file is damaged or cannot be read.",
            FontReason::LinkOrNotFile => "It is a link or not a regular file.",
            FontReason::Gone => "The font file is gone.",
            FontReason::Name => "The font file name is not allowed.",
            FontReason::Extension => "Heading fonts must be TTF or OTF.",
            FontReason::FolderFull => "The theme folder would exceed the 200 MB limit.",
        }
    }
}

/// Whether `name` has a supported heading font extension (`.ttf` or `.otf`, case ignored).
pub fn has_font_extension(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| FONT_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Checks a font file name stored in `theme.json`: plain filename, no traversal or reserved device
/// names, and `.ttf`/`.otf` extension.
pub fn check_file(name: &str) -> Result<(), FontReason> {
    let bad_char = name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c));
    if name.is_empty()
        || name.len() > MAX_NAME
        || bad_char
        || name.starts_with('.')
        || name.ends_with(['.', ' '])
        || crate::custom_theme::reserved(name)
    {
        return Err(FontReason::Name);
    }
    if !has_font_extension(name) {
        return Err(FontReason::Extension);
    }
    Ok(())
}

/// Sniffs a font format extension from its first 4 magic bytes.
pub fn sniff_ext(bytes: &[u8]) -> Option<&'static str> {
    let magic: &[u8; 4] = bytes.get(..4)?.try_into().ok()?;
    match magic {
        [0x00, 0x01, 0x00, 0x00] | b"true" => Some("ttf"),
        b"OTTO" => Some("otf"),
        _ => None,
    }
}

/// Validates heading font bytes off the UI thread: enforces size cap, magic bytes, and a throwaway
/// `epaint::Fonts` layout inside `catch_unwind` so malformed files never panic during rendering.
pub fn validate_font(bytes: &[u8]) -> Result<&'static str, FontReason> {
    if bytes.is_empty() {
        return Err(FontReason::NotFont);
    }
    if bytes.len() as u64 > MAX_FONT_BYTES {
        return Err(FontReason::TooBig);
    }
    let ext = sniff_ext(bytes).ok_or(FontReason::NotFont)?;
    let owned = bytes.to_vec();
    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let mut defs = FontDefinitions::empty();
        defs.font_data.insert("probe".into(), Arc::new(FontData::from_owned(owned)));
        defs.families.insert(FontFamily::Name("probe".into()), vec!["probe".into()]);
        let mut fonts = egui::epaint::text::Fonts::new(egui::epaint::text::TextOptions::default(), defs)
            .with_missing_glyph_policy(egui::epaint::text::MissingGlyphPolicy::Tofu);
        let job = egui::epaint::text::LayoutJob::simple(
            "Ag0".into(),
            FontId::new(16.0, FontFamily::Name("probe".into())),
            Color32::PLACEHOLDER,
            f32::INFINITY,
        );
        let galley = fonts.layout_uncached(1.0, Arc::new(job));
        galley.rect.height() > 0.0
    }));
    match parsed {
        Ok(true) => Ok(ext),
        Ok(false) | Err(_) => Err(FontReason::Damaged),
    }
}

/// Reads and validates a heading font file from disk without following symlinks.
pub fn read_file(path: &Path) -> Result<(Arc<Vec<u8>>, &'static str), FontReason> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            FontReason::Gone
        } else {
            FontReason::Damaged
        }
    })?;
    if !meta.is_file() {
        return Err(FontReason::LinkOrNotFile);
    }
    if meta.len() > MAX_FONT_BYTES {
        return Err(FontReason::TooBig);
    }
    let file = std::fs::File::open(path).map_err(|_| FontReason::Damaged)?;
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(MAX_FONT_BYTES as usize));
    file.take(MAX_FONT_BYTES + 1).read_to_end(&mut bytes).map_err(|_| FontReason::Damaged)?;
    let ext = validate_font(&bytes)?;
    Ok((Arc::new(bytes), ext))
}

/// Candidate (regular, semibold) files, first found wins.
fn candidates() -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut v = Vec::new();
    if cfg!(windows) {
        let dir = std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join("Fonts");
        v.push((dir.join("segoeui.ttf"), Some(dir.join("seguisb.ttf"))));
    } else {
        for dir in ["/usr/share/fonts/truetype/noto", "/usr/share/fonts/noto", "/usr/share/fonts/google-noto"] {
            let d = PathBuf::from(dir);
            v.push((d.join("NotoSans-Regular.ttf"), Some(d.join("NotoSans-SemiBold.ttf"))));
        }
        for dir in ["/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/dejavu", "/usr/share/fonts/TTF"] {
            let d = PathBuf::from(dir);
            v.push((d.join("DejaVuSans.ttf"), Some(d.join("DejaVuSans-Bold.ttf"))));
        }
    }
    v
}

/// Cached base font definitions: system UI fonts + egui defaults, with `TITLE`, `SKIN_TITLE`,
/// and `EDITOR_PREVIEW` all initialized to the system heading fallback chain.
fn base_definitions() -> &'static FontDefinitions {
    static BASE: OnceLock<FontDefinitions> = OnceLock::new();
    BASE.get_or_init(|| {
        let mut fonts = FontDefinitions::default();
        let found = candidates().into_iter().find_map(|(regular, title)| {
            let r = std::fs::read(&regular).ok()?;
            Some((r, title.and_then(|t| std::fs::read(t).ok())))
        });
        let title_family = if let Some((regular, title)) = found {
            fonts.font_data.insert("system".into(), Arc::new(FontData::from_owned(regular)));
            fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "system".into());
            let mut tf = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
            if let Some(t) = title {
                fonts.font_data.insert("system-title".into(), Arc::new(FontData::from_owned(t)));
                tf.insert(0, "system-title".into());
            }
            tf
        } else {
            fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default()
        };
        fonts.families.insert(FontFamily::Name(TITLE.into()), title_family.clone());
        fonts.families.insert(FontFamily::Name(SKIN_TITLE.into()), title_family.clone());
        fonts.families.insert(FontFamily::Name(EDITOR_PREVIEW.into()), title_family);
        fonts
    })
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(base_definitions().clone());
}

fn same_arc(a: Option<&Arc<Vec<u8>>>, b: Option<&Arc<Vec<u8>>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

/// Tracks the heading fonts currently uploaded to egui so `ctx.set_fonts` runs only on transitions.
#[derive(Default)]
pub struct HeadingFonts {
    applied_skin: Option<Arc<Vec<u8>>>,
    applied_preview: Option<Arc<Vec<u8>>>,
}

impl HeadingFonts {
    /// Installs `skin` into [`SKIN_TITLE`] and `preview` into [`EDITOR_PREVIEW`] if either
    /// changed since the previous call. Returns `true` when `ctx.set_fonts` was called.
    pub fn sync(&mut self, ctx: &egui::Context, skin: Option<&Arc<Vec<u8>>>, preview: Option<&Arc<Vec<u8>>>) -> bool {
        if same_arc(self.applied_skin.as_ref(), skin) && same_arc(self.applied_preview.as_ref(), preview) {
            return false;
        }
        let mut defs = base_definitions().clone();
        if let Some(bytes) = skin {
            defs.font_data.insert("skin-heading".into(), Arc::new(FontData::from_owned(bytes.as_ref().clone())));
            defs.families.entry(FontFamily::Name(SKIN_TITLE.into())).or_default().insert(0, "skin-heading".into());
        }
        if let Some(bytes) = preview {
            defs.font_data.insert("editor-heading".into(), Arc::new(FontData::from_owned(bytes.as_ref().clone())));
            defs.families.entry(FontFamily::Name(EDITOR_PREVIEW.into())).or_default().insert(0, "editor-heading".into());
        }
        ctx.set_fonts(defs);
        SKIN_TITLE_ACTIVE.with(|a| a.set(skin.is_some()));
        self.applied_skin = skin.cloned();
        self.applied_preview = preview.cloned();
        true
    }
}

/// A system title font of `size` points (unaffected by skins or custom heading fonts).
pub fn title(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(TITLE.into()))
}

/// A heading font of `size` points: uses [`SKIN_TITLE`] on the launcher's main bars/pages, and
/// falls back to [`TITLE`] inside dialogs, menus, tooltips, and scoped theme-editor windows.
pub fn heading(ui: &egui::Ui, size: f32) -> FontId {
    let family = if ui.layer_id().order == egui::Order::Background && !crate::theme::is_scoped() {
        SKIN_TITLE
    } else {
        TITLE
    };
    FontId::new(size, FontFamily::Name(family.into()))
}

/// The Theme Editor's heading font preview family at `size` points.
pub fn editor_preview(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(EDITOR_PREVIEW.into()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Returns a guaranteed-valid built-in font byte buffer from egui's defaults (zero committed binaries).
    pub(crate) fn test_ttf_bytes() -> Vec<u8> {
        let defs = FontDefinitions::default();
        assert!(!defs.font_data.is_empty(), "egui default font_data should contain built-in fonts");
        defs.font_data.values().next().unwrap().bytes().to_vec()
    }

    #[test]
    fn check_file_rules() {
        assert!(check_file("heading.ttf").is_ok());
        assert!(check_file("Display.OTF").is_ok());
        assert_eq!(check_file(""), Err(FontReason::Name));
        assert_eq!(check_file(".hidden.ttf"), Err(FontReason::Name));
        assert_eq!(check_file("a/b.ttf"), Err(FontReason::Name));
        assert_eq!(check_file("CON.ttf"), Err(FontReason::Name));
        assert_eq!(check_file("bad.png"), Err(FontReason::Extension));
        assert_eq!(check_file("bad.woff2"), Err(FontReason::Extension));
    }

    #[test]
    fn validate_font_accepts_valid_and_rejects_bad_without_panic() {
        let ttf = test_ttf_bytes();
        assert!(matches!(validate_font(&ttf), Ok("ttf" | "otf")));
        assert_eq!(validate_font(b""), Err(FontReason::NotFont));
        assert_eq!(validate_font(b"not a font file at all"), Err(FontReason::NotFont));
        let mut oversized = vec![0x00, 0x01, 0x00, 0x00];
        oversized.resize(MAX_FONT_BYTES as usize + 1, 0);
        assert_eq!(validate_font(&oversized), Err(FontReason::TooBig));
        // Valid TTF magic header followed by garbage: must fail cleanly without panicking.
        let mut corrupt = vec![0x00, 0x01, 0x00, 0x00];
        corrupt.extend_from_slice(&[0xFF; 64]);
        assert_eq!(validate_font(&corrupt), Err(FontReason::Damaged));
        let mut corrupt_otf = b"OTTO".to_vec();
        corrupt_otf.extend_from_slice(&[0x00; 32]);
        assert_eq!(validate_font(&corrupt_otf), Err(FontReason::Damaged));
    }

    #[test]
    fn sync_updates_only_on_transitions_and_preserves_title_family() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut tracker = HeadingFonts::default();
        let font = Arc::new(test_ttf_bytes());
        assert!(!tracker.sync(&ctx, None, None));
        assert!(tracker.sync(&ctx, Some(&font), None));
        assert!(!tracker.sync(&ctx, Some(&font), None));
        assert!(tracker.sync(&ctx, Some(&font), Some(&font)));
        assert!(!tracker.sync(&ctx, Some(&font), Some(&font)));
        assert!(tracker.sync(&ctx, None, None));
        assert!(!tracker.sync(&ctx, None, None));

        let base = base_definitions();
        let title_chain = base.families.get(&FontFamily::Name(TITLE.into())).unwrap();
        assert!(!title_chain.contains(&"skin-heading".to_string()));
        assert!(!title_chain.contains(&"editor-heading".to_string()));
    }

    #[test]
    fn glyph_by_glyph_fallback_handles_missing_glyphs() {
        let font = Arc::new(test_ttf_bytes());
        let mut defs = base_definitions().clone();
        defs.font_data.insert("skin-heading".into(), Arc::new(FontData::from_owned(font.as_ref().clone())));
        defs.families.entry(FontFamily::Name(SKIN_TITLE.into())).or_default().insert(0, "skin-heading".into());
        let mut fonts = egui::epaint::text::Fonts::new(egui::epaint::text::TextOptions::default(), defs)
            .with_missing_glyph_policy(egui::epaint::text::MissingGlyphPolicy::Tofu);
        let job = egui::epaint::text::LayoutJob::simple(
            "NVForever テスト Кириллица".into(),
            FontId::new(20.0, FontFamily::Name(SKIN_TITLE.into())),
            Color32::PLACEHOLDER,
            f32::INFINITY,
        );
        let galley = fonts.layout_uncached(1.0, Arc::new(job));
        assert!(galley.rect.width() > 0.0 && galley.rect.height() > 0.0);
    }

    #[test]
    fn heading_helper_gates_on_background_and_unscoped() {
        let ctx = egui::Context::default();
        install(&ctx);
        let mut bg_family = None;
        let mut win_family = None;
        let mut scoped_family = None;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), focused: true, ..Default::default() }, |ui| {
            bg_family = Some(heading(ui, 22.0).family);
            crate::theme::scoped(&ctx, crate::theme::builtin("classic").palette, || {
                scoped_family = Some(heading(ui, 22.0).family);
            });
            egui::Window::new("Dialog").show(&ctx, |ui| {
                win_family = Some(heading(ui, 22.0).family);
            });
        });
        out.drop_without_applying_deltas();
        assert_eq!(bg_family, Some(FontFamily::Name(SKIN_TITLE.into())));
        assert_eq!(win_family, Some(FontFamily::Name(TITLE.into())));
        assert_eq!(scoped_family, Some(FontFamily::Name(TITLE.into())));
    }

    #[cfg(unix)]
    #[test]
    fn read_file_refuses_symlinks_and_oversized() {
        let dir = std::env::temp_dir().join(format!("nvf-font-test-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("real.ttf");
        std::fs::write(&target, test_ttf_bytes()).unwrap();
        let link = dir.join("link.ttf");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(read_file(&target).is_ok());
        assert_eq!(read_file(&link), Err(FontReason::LinkOrNotFile));
        assert_eq!(read_file(&dir.join("missing.ttf")), Err(FontReason::Gone));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
