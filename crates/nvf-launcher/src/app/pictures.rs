//! A player-made theme's background picture in the window (phase 2 of #6949;
//! docs/design/launcher-custom-themes.md, "Background") [design]: which picture each slot wants,
//! loading it through [`crate::picture_loader`], and drawing it behind the see-through panels.

use super::themes::Editor;
use super::*;
use crate::custom_theme::{self as custom, Custom, Fit, Panels, Picture, PARTS};
use crate::picture_loader::{self as loader, Event, Loader, Request, Slot, Source};
use crate::readable::{self, Floor};
use crate::theme::Palette;
use crate::theme_picture::{self as pic, Range, Reason, Stamp};

/// Why Save waits for a picked picture.
pub(super) const LOADING: &str = "Loading the picture…";

/// Where a slot's picture comes from.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Want {
    /// A file in a saved theme's folder, read in place.
    InFolder(PathBuf),
    /// A file the player picked, read from where it is and copied into the theme on Save.
    Picked(PathBuf),
}

impl Want {
    pub(super) fn path(&self) -> &Path {
        match self {
            Want::InFolder(p) | Want::Picked(p) => p,
        }
    }

    /// The folder holding the picture: a switch to another theme drops the old picture at once,
    /// a new picture in the same theme keeps the old one drawn until the new one is ready.
    fn folder(&self) -> Option<&Path> {
        self.path().parent()
    }
}

/// How far a slot's picture has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Load {
    #[default]
    None,
    Loading,
    Ready,
    Failed(Reason),
}

/// One slot: the theme in use, or the editor's draft.
#[derive(Default)]
pub(super) struct SlotPic {
    /// What the slot shows: `Err` when theme.json names a file the rules refuse.
    want: Option<Result<Want, Reason>>,
    max_side: u32,
    generation: u64,
    load: Load,
    /// The picture drawn (kept while a new picture of the same theme loads), and the colours it
    /// holds.
    texture: Option<egui::TextureHandle>,
    range: Range,
    /// A picked file's bytes, as read (Save writes them into the theme).
    bytes: Option<Arc<Vec<u8>>>,
    /// The file's stamp when it was read.
    stamp: Option<Stamp>,
    /// The next load is the player's (Use, Refresh): a file a crash marker names is tried.
    pub(super) retry: bool,
    /// The window icon's pixels (only the icon's slots keep them), straight alpha.
    icon: Option<Arc<egui::IconData>>,
}

impl SlotPic {
    /// Why the slot shows no picture, if it wants one.
    pub(super) fn reason(&self) -> Option<Reason> {
        match (&self.want, self.load) {
            (Some(Err(r)), _) => Some(*r),
            (_, Load::Failed(r)) => Some(r),
            _ => None,
        }
    }

    /// What the editor shows of it.
    fn view(&self) -> PicView {
        PicView { load: self.load, reason: self.reason(), thumb: self.texture.clone() }
    }

    /// Ready to draw: the texture, its size in pixels and its colours.
    fn drawn(&self) -> Option<(&egui::TextureHandle, Vec2, Range)> {
        self.texture.as_ref().map(|t| {
            let [w, h] = t.size();
            (t, Vec2::new(w as f32, h as f32), self.range)
        })
    }
}

/// The background pictures.
#[derive(Default)]
pub(super) struct Pictures {
    loader: Option<Loader>,
    generation: u64,
    in_use: SlotPic,
    draft: SlotPic,
    /// A theme's button pictures and icon (phase 3): the theme in use's, then the draft's.
    parts: [[SlotPic; PARTS]; 2],
    /// The longest side a picture is drawn from (the card's largest texture, at most
    /// [`pic::TARGET`]); 0 until the first frame reads it (egui says 2048 before then).
    max_side: u32,
    /// The picture a crashed launcher's marker named, read once at start.
    skip: Option<Option<(PathBuf, Stamp)>>,
    /// The floor, worked out once per palette and picture colours.
    floor: Option<(Palette, Color32, Color32, Floor)>,
    /// The generation of the custom icon the window has (`None`: NVForever's own, which it
    /// opens with).
    icon_sent: Option<u64>,
}

/// The slot of picture `index` (`custom_theme::part_keys`) of the theme in use, or of the draft.
pub(super) fn part(draft: bool, index: usize) -> Slot {
    Slot::Part { draft, index: index as u8 }
}

impl Pictures {
    /// The readability floor of `palette` over a picture holding `range`, drawn with `fit`
    /// (Contain's bars are the background colour) over the opaque `bg` (cached).
    pub(super) fn floor(&mut self, palette: &Palette, range: Range, fit: Fit) -> Floor {
        let (mut dark, mut light) = range.over(palette.bg);
        if fit == Fit::Contain {
            let bg = palette.bg;
            dark = Color32::from_rgb(dark.r().min(bg.r()), dark.g().min(bg.g()), dark.b().min(bg.b()));
            light = Color32::from_rgb(light.r().max(bg.r()), light.g().max(bg.g()), light.b().max(bg.b()));
        }
        match self.floor {
            Some((p, d, l, f)) if p == *palette && d == dark && l == light => f,
            _ => {
                let f = readable::min_panel_alpha_over(palette, dark, light);
                self.floor = Some((*palette, dark, light, f));
                f
            }
        }
    }

    pub(super) fn slot(&mut self, slot: Slot) -> &mut SlotPic {
        match slot {
            Slot::InUse => &mut self.in_use,
            Slot::Draft => &mut self.draft,
            Slot::Part { draft, index } => &mut self.parts[draft as usize][(index as usize).min(PARTS - 1)],
        }
    }

    fn at(&self, slot: Slot) -> &SlotPic {
        match slot {
            Slot::InUse => &self.in_use,
            Slot::Draft => &self.draft,
            Slot::Part { draft, index } => &self.parts[draft as usize][(index as usize).min(PARTS - 1)],
        }
    }

    /// The next load's number.
    fn next(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    /// Every slot: the background's two, then the parts'.
    fn slots() -> impl Iterator<Item = Slot> {
        [Slot::InUse, Slot::Draft].into_iter().chain((0..PARTS).flat_map(|i| [part(false, i), part(true, i)]))
    }

    /// The longest side a slot's picture is drawn from.
    fn cap(&self, slot: Slot) -> u32 {
        match slot {
            Slot::Part { index, .. } => self.max_side.min(custom::part_side(index as usize)),
            _ => self.max_side,
        }
    }

    /// Takes the loader's news.
    fn poll(&mut self, ctx: &egui::Context) {
        let Some(l) = &self.loader else { return };
        let mut stale = Vec::new();
        for e in l.poll() {
            match e {
                Event::Read { slot, generation, bytes, stamp } => {
                    let s = self.slot(slot);
                    if s.generation == generation {
                        s.stamp = Some(stamp);
                        if matches!(s.want, Some(Ok(Want::Picked(_)))) {
                            s.bytes = Some(bytes);
                        }
                    }
                }
                Event::Done { slot, generation, result } => {
                    let s = self.slot(slot);
                    if s.generation != generation {
                        continue;
                    }
                    match result {
                        Ok(d) => {
                            let image = egui::ColorImage::from_rgba_premultiplied([d.width as usize, d.height as usize], &d.rgba);
                            let name = match slot {
                                Slot::InUse => "theme-picture-in-use".to_string(),
                                Slot::Draft => "theme-picture-draft".to_string(),
                                Slot::Part { draft, index } => format!("theme-part-{}-{index}", if draft { "draft" } else { "in-use" }),
                            };
                            if matches!(slot, Slot::Part { index, .. } if index as usize == custom::ICON_PART) {
                                s.icon = Some(Arc::new(egui::IconData { rgba: straight(&d.rgba), width: d.width, height: d.height }));
                            }
                            s.texture = Some(ctx.load_texture(name, image, texture_options()));
                            s.range = d.range;
                            s.load = Load::Ready;
                        }
                        Err(r) => {
                            s.texture = None;
                            s.load = Load::Failed(r);
                        }
                    }
                }
                Event::Stat { path, stamp } => {
                    for slot in Self::slots() {
                        let s = self.slot(slot);
                        let same = matches!(&s.want, Some(Ok(w)) if w.path() == path);
                        if same && s.load != Load::Loading && stamp != s.stamp {
                            stale.push(slot);
                        }
                    }
                }
            }
        }
        for slot in stale {
            self.reload(slot, false);
        }
    }

    /// Sets what a slot wants; a change starts a load.
    pub(super) fn want(&mut self, slot: Slot, want: Option<Result<Want, Reason>>, home: Option<&Path>, ctx: &egui::Context) {
        let max_side = self.cap(slot);
        let s = self.slot(slot);
        if s.want == want && (s.max_side == max_side || s.load != Load::Ready) {
            return;
        }
        // The old picture stays drawn until the new one is ready: for the draft whenever it
        // had one (a picture replaced while Show is on), for the theme in use within the same
        // theme (a switch to another theme drops it at once).
        let same_theme = match (&s.want, &want) {
            (Some(Ok(a)), Some(Ok(b))) => slot == Slot::Draft || a.folder() == b.folder(),
            _ => false,
        };
        let new_file = s.want != want;
        s.want = want;
        if new_file {
            s.bytes = None;
            s.stamp = None;
        }
        if !same_theme {
            s.texture = None;
            s.icon = None;
        }
        if matches!(s.want, Some(Ok(_))) {
            self.start(home, ctx);
            let retry = std::mem::take(&mut self.slot(slot).retry);
            self.reload(slot, retry);
        } else {
            s.load = Load::None;
            let g = self.next();
            self.slot(slot).generation = g;
            if let Some(l) = &self.loader {
                l.cancel(slot, g);
            }
        }
    }

    /// Gives the draft the in-use slot's picture when both want the same file and it is
    /// ready (no second decode); false when they differ.
    fn share(&mut self, draft: &Option<Result<Want, Reason>>) -> bool {
        let same = draft.is_some() && *draft == self.in_use.want && self.in_use.load == Load::Ready && self.in_use.max_side == self.max_side;
        if !same {
            return false;
        }
        if self.draft.want != *draft || self.draft.load != Load::Ready {
            let g = self.next();
            if let Some(l) = &self.loader {
                l.cancel(Slot::Draft, g);
            }
            let s = &self.in_use;
            self.draft = SlotPic { want: s.want.clone(), max_side: s.max_side, generation: g, load: Load::Ready, texture: s.texture.clone(), range: s.range, stamp: s.stamp, ..SlotPic::default() };
        }
        true
    }

    fn start(&mut self, home: Option<&Path>, ctx: &egui::Context) {
        if self.loader.is_some() {
            return;
        }
        let skip = self.skip.get_or_insert_with(|| home.and_then(loader::left_marker)).clone();
        let ctx = ctx.clone();
        self.loader = Some(Loader::start(loader::Config::new(home.map(Path::to_path_buf)), skip, move || ctx.request_repaint()));
    }

    /// Loads the slot's picture again (`retry`: the player asked, a skipped file is tried).
    pub(super) fn reload(&mut self, slot: Slot, retry: bool) {
        let (g, max_side) = (self.next(), self.cap(slot));
        let s = self.slot(slot);
        let Some(Ok(want)) = s.want.clone() else { return };
        s.generation = g;
        s.max_side = max_side;
        s.load = Load::Loading;
        let source = match (&want, &s.bytes) {
            (Want::Picked(_), Some(b)) if !retry => Source::Bytes(b.clone()),
            (Want::Picked(p), _) => Source::File { path: p.clone(), in_place: false },
            (Want::InFolder(p), _) => Source::File { path: p.clone(), in_place: true },
        };
        if let Some(l) = &self.loader {
            l.load(Request { slot, generation: g, source, max_side, retry });
        }
    }

    /// Looks at the in-use picture's file again (the window regained focus, the dropdown
    /// opened): a changed file loads again, a file that did not answer is tried again.
    pub(super) fn recheck(&mut self) {
        if self.loader.is_none() {
            return;
        }
        for slot in Self::slots() {
            let s = self.slot(slot);
            match (s.want.clone(), s.load) {
                (Some(Ok(_)), Load::Failed(Reason::NoAnswer)) => self.reload(slot, false),
                (Some(Ok(w)), Load::Ready) => {
                    if let Some(l) = &self.loader {
                        l.stat(w.path().to_path_buf(), matches!(w, Want::InFolder(_)));
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether a picture is still loading (the screenshot aid waits for it).
    pub(super) fn loading(&self) -> bool {
        Self::slots().any(|s| self.at(s).load == Load::Loading)
    }

    /// Whether a loader thread has a file under `folder` open (Windows cannot rename or bin it).
    #[cfg(windows)]
    pub(super) fn reading_under(&self, folder: &Path) -> bool {
        self.loader.as_ref().is_some_and(|l| l.reading_under(folder))
    }
}

/// RGBA bytes with straight alpha, from the premultiplied ones the textures hold.
pub(super) fn straight(rgba: &[u8]) -> Vec<u8> {
    let mut out = rgba.to_vec();
    for p in out.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    out
}

pub(crate) fn texture_options() -> egui::TextureOptions {
    // Linear with mipmaps: a 3840 px picture drawn at 1080 px would shimmer without them.
    egui::TextureOptions {
        magnification: egui::TextureFilter::Linear,
        minification: egui::TextureFilter::Linear,
        wrap_mode: egui::TextureWrapMode::ClampToEdge,
        mipmap_mode: Some(egui::TextureFilter::Linear),
    }
}

/// The file theme.json's `picture` names in a saved theme's `folder`, or why it is refused.
pub(super) fn in_folder(folder: &Path, theme: &Custom) -> Option<Result<Want, Reason>> {
    let file = match &theme.picture {
        Some(p) => p.file(),
        // A `picture` this launcher could not read is kept, but shows nothing.
        None => return theme.extra.contains_key("picture").then_some(Err(Reason::Name)),
    };
    let Some(file) = file else { return Some(Err(Reason::Name)) };
    Some(pic::check_file(file).map(|()| Want::InFolder(folder.join(file))))
}

/// The alpha the panels are drawn at over a picture for the opacity the player asked for.
pub(super) fn panel_alpha(request: i64, panels: Panels) -> u8 {
    let alpha = readable::alpha_of(readable::asked_percent(request));
    match panels {
        Panels::Even => alpha,
        // 255 stands for no picture, and this one shows between the items however solid they are.
        Panels::Items => alpha.min(254),
    }
}

/// The alpha the boxes in the pages, or the buttons, are drawn at over a picture: 255 (as without one)
/// for a theme that does not say, never for one that does.
fn item_alpha(request: Option<i64>) -> u8 {
    request.map_or(255, |r| readable::alpha_of(readable::asked_percent(r)).min(254))
}

impl App {
    /// Once per frame, before anything is drawn: the loader's news, what each slot wants, then
    /// the frame's picture painted under everything and the panels' opacity set.
    pub(super) fn background_picture(&mut self, ctx: &egui::Context) {
        let max = ctx.input(|i| i.max_texture_side).min(pic::TARGET as usize) as u32;
        self.pictures.max_side = max.max(1);
        if ctx.input(|i| i.raw.events.iter().any(|e| matches!(e, egui::Event::WindowFocused(true)))) {
            self.pictures.recheck();
        }
        self.pictures.poll(ctx);
        let home = self.home.as_ref().map(|h| h.root.clone());
        let in_use = self.in_use_folder().and_then(|(dir, c)| in_folder(&dir, c));
        self.pictures.want(Slot::InUse, in_use, home.as_deref(), ctx);
        let draft = self.draft_picture();
        // Editing the theme in use: its picture is decoded once and drawn for both.
        if !self.pictures.share(&draft) {
            self.pictures.want(Slot::Draft, draft, home.as_deref(), ctx);
        }
        self.styles(ctx);
        self.paint_background(ctx);
        self.part_pictures(ctx);
    }

    /// The frame's picture: the editor's while Show is on, else the theme in use's.
    fn paint_background(&mut self, ctx: &egui::Context) {
        // A style has bars and frames of its own, so the theme's picture rests under it.
        if self.styled() {
            theme::set_panels(255, false);
            theme::set_items(255, 255);
            return;
        }
        let palette = theme::shown();
        let showing_draft = self.themes.editor.as_ref().is_some_and(|e| e.show);
        let draft = self.themes.editor.as_ref().and_then(|e| e.draft.picture.as_ref());
        let in_use = self.custom_in_use().and_then(|c| c.picture.as_ref());
        let (settings, slot) = frame_source(showing_draft, draft, in_use);
        let drawn = self.pictures.at(slot).drawn().map(|(t, size, _)| (t.clone(), size));
        let even = settings.as_ref().is_some_and(|s| s.panels().0 == Panels::Even);
        let mut alpha = 255;
        let mut items = (255, 255);
        if let (Some(settings), Some((texture, size))) = (settings, drawn) {
            let a = panel_alpha(settings.request(), settings.panels().0);
            if a < 255 {
                let screen = ctx.content_rect();
                let painter = ctx.layer_painter(egui::LayerId::background());
                // An opaque backdrop, for a picture with see-through parts; Contain's bars are the
                // background colour.
                painter.rect_filled(screen, 0.0, palette.bg);
                let (rect, uv) = pic::place(screen, size, settings.fit().0, settings.at());
                painter.image(texture.id(), rect, uv, Color32::WHITE);
                alpha = a;
                items = (item_alpha(settings.box_request()), item_alpha(settings.button_request()));
            }
        }
        theme::set_panels(alpha, even);
        theme::set_items(items.0, items.1);
    }

    /// The dropdown's note on the theme in use's picture: why it is not shown.
    pub(super) fn picture_note(&self) -> Option<String> {
        if self.styled() {
            let has = self.custom_in_use().is_some_and(|c| c.picture.is_some());
            return has.then(|| "The background picture rests while a style is on.".to_string());
        }
        self.pictures.in_use.reason().map(|r| format!("Background picture not shown. {}", r.text()))
    }

    /// The picture the editor's draft wants.
    fn draft_picture(&self) -> Option<Result<Want, Reason>> {
        let ed = self.themes.editor.as_ref()?;
        if let Some(p) = &ed.pick {
            return Some(Ok(p.clone()));
        }
        in_folder(&self.saved_folder()?, &ed.draft)
    }
}

/// What the editor's picture section asks of the App.
pub(super) enum PicAct {
    /// Use the path typed in the box.
    Typed,
    /// The system's file dialog.
    Choose,
    /// A picture already in the theme's folder, by name.
    List(String),
    Remove,
    /// Read the folder's list again and try the picture again.
    Refresh,
}

/// What the editor shows of one of the draft's pictures.
pub(super) struct PicView {
    pub(super) load: Load,
    pub(super) reason: Option<Reason>,
    pub(super) thumb: Option<egui::TextureHandle>,
}

/// Windows' file picker, for a picture.
#[cfg(windows)]
fn choose(title: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().set_title(title).add_filter("Pictures", &pic::EXTENSIONS).pick_file()
}

/// Off Windows the button opens a file dialog program or the path box instead ([`App::choose_picture`]).
#[cfg(not(windows))]
fn choose(_: &str) -> Option<PathBuf> {
    None
}

/// A typed picture path: quotes from Windows' "Copy as path" taken off, `~` for the home
/// folder, `file://` addresses (with `%XX` escapes), and only full paths.
fn typed_path(text: &str, home: Option<&Path>) -> Result<PathBuf, Reason> {
    let t = text.trim();
    let t = ['"', '\''].iter().find_map(|q| t.strip_prefix(*q).and_then(|t| t.strip_suffix(*q))).unwrap_or(t).trim();
    let decoded;
    let t = match t.strip_prefix("file://") {
        Some(rest) => {
            decoded = percent_decode(rest).ok_or(Reason::PlainPath)?;
            // file:///C:/x on Windows.
            let b = decoded.as_bytes();
            if b.len() > 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' { &decoded[1..] } else { decoded.as_str() }
        }
        None => t,
    };
    let path = match (t.strip_prefix('~'), home) {
        (Some(""), Some(h)) => h.to_path_buf(),
        (Some(rest), Some(h)) if rest.starts_with(['/', '\\']) => h.join(&rest[1..]),
        _ => PathBuf::from(t),
    };
    if t.is_empty() || !path.is_absolute() {
        return Err(Reason::Relative);
    }
    Ok(path)
}

/// `%XX` escapes decoded by hand (no crate for one line); an invalid one is refused.
fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The picture files in a theme's folder that theme.json may name: by name only (no file is
/// opened on the UI thread), regular files, sorted.
pub(super) fn folder_pictures(folder: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| pic::check_file(n).is_ok())
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

/// The extension a copied picture is saved under, from its first bytes.
fn ext_of(bytes: &[u8]) -> Option<&'static str> {
    match pic::sniff(bytes).ok()? {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::WebP => Some("webp"),
        _ => None,
    }
}

impl Pictures {
    /// After Save & Apply: the draft's picture becomes the theme in use's, now at `path`, without
    /// loading it again (a renamed folder keeps it too).
    pub(super) fn promote(&mut self, path: Option<PathBuf>) {
        let g = self.next();
        let Some(path) = path else {
            self.in_use = SlotPic::default();
            self.draft = SlotPic::default();
            return;
        };
        let want = Some(Ok(Want::InFolder(path.clone())));
        let stamp = pic::stamp(&path, true);
        let (texture, max_side, range) = (self.draft.texture.clone(), self.draft.max_side, self.draft.range);
        let load = if texture.is_some() { Load::Ready } else { self.draft.load };
        for s in [&mut self.in_use, &mut self.draft] {
            *s = SlotPic { want: want.clone(), max_side, generation: g, load, texture: texture.clone(), range, stamp, ..SlotPic::default() };
        }
        if let Some(l) = &self.loader {
            l.cancel(Slot::InUse, g);
            l.cancel(Slot::Draft, g);
        }
        if texture.is_none() {
            self.reload(Slot::InUse, false);
        }
    }

    /// What the editor shows: the draft's background picture, its button pictures and icon (by
    /// their index), and the floor of the edited colours over the background picture (over any
    /// picture until it has loaded).
    pub(super) fn view(&mut self, palette: &Palette, fit: Fit) -> (PicView, [PicView; PARTS], Floor) {
        let range = if self.draft.texture.is_some() { self.draft.range } else { Range::ALL };
        let floor = self.floor(palette, range, fit);
        (self.draft.view(), std::array::from_fn(|i| self.parts[1][i].view()), floor)
    }

    /// The picture `pick`ed in this edit for the draft's `slot`, once it has loaded: what Save
    /// copies into the theme (nothing for one in its folder), or the line why Save waits. A
    /// damaged file is never saved. `label` is what the line calls it.
    pub(super) fn picked(&self, slot: Slot, label: &str, pick: &Want) -> Result<Option<custom::NewPicture<'_>>, String> {
        let s = self.at(slot);
        let refused = match (s.load, &s.bytes, pick) {
            (Load::Failed(r), ..) => r,
            (Load::Ready, Some(bytes), Want::Picked(_)) => match ext_of(bytes) {
                Some(ext) => return Ok(Some(custom::NewPicture { bytes, ext })),
                None => Reason::NotPicture,
            },
            (Load::Ready, _, Want::InFolder(_)) => return Ok(None),
            _ => return Err(LOADING.to_string()),
        };
        Err(format!("{label} not usable. {} Remove it or pick another.", refused.text()))
    }
}

impl App {
    /// The edited theme's folder, once it was saved.
    pub(super) fn saved_folder(&self) -> Option<PathBuf> {
        Some(self.themes_dir()?.join(self.themes.editor.as_ref()?.saved.as_ref()?))
    }

    /// The file's name when it is a picture in the edited theme's own folder.
    pub(super) fn own_file(&self, path: &Path) -> Option<String> {
        let parent = std::fs::canonicalize(path.parent()?).ok()?;
        let name = path.file_name()?.to_str()?;
        (parent == std::fs::canonicalize(self.saved_folder()?).ok()? && pic::check_file(name).is_ok()).then(|| name.to_string())
    }

    /// Uses a picture file the player gave (typed, chosen, dropped) in the editor's draft: in
    /// place when it is in the theme's own folder, else read from where it is and copied on Save.
    pub(super) fn use_picture(&mut self, path: PathBuf) {
        if let Some(name) = self.own_file(&path) {
            self.pick_listed(name);
            return;
        }
        let Some(ed) = self.themes.editor.as_mut() else { return };
        ed.draft.picture.get_or_insert_with(|| Picture::new("", false)).set_file("", false);
        ed.draft.extra.remove("picture");
        ed.pick = Some(Want::Picked(path));
        self.pictures.draft.retry = true;
    }

    /// Uses a picture in the theme's own folder, by name: `copied` stays only for the file
    /// already in use.
    fn pick_listed(&mut self, name: String) {
        let Some(folder) = self.saved_folder() else { return };
        let Some(ed) = self.themes.editor.as_mut() else { return };
        let settings = ed.draft.picture.get_or_insert_with(|| Picture::new(&name, false));
        settings.set_file(&name, settings.file() == Some(name.as_str()) && settings.copied());
        ed.draft.extra.remove("picture");
        ed.pick = Some(Want::InFolder(folder.join(name)));
        self.pictures.draft.retry = true;
    }

    /// The picture whose path the player typed in one of the editor's boxes; the editor says so
    /// when it is none.
    pub(super) fn typed(&mut self, text: impl Fn(&Editor) -> &String) -> Option<PathBuf> {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        let path = typed_path(self.themes.editor.as_ref().map_or("", |e| text(e)), home.as_deref());
        path.map_err(|r| self.editor_said(r.text(), true)).ok()
    }

    /// Asks for the edited theme's background picture, or its picture `part`, with the system's file
    /// dialog. Off Windows the answer comes later ([`App::picture_chosen`]).
    pub(super) fn choose_picture(&mut self, part: Option<usize>) {
        let title = part.map_or("Background picture", custom::part_label);
        if cfg!(windows) {
            if let Some(path) = choose(title) {
                self.use_chosen(part, path);
            }
        } else if let Some(ed) = &self.themes.editor {
            let ask = PathBox::new(title, PathKind::File, PathFor::ThemePicture { editor: ed.id, part });
            let typed = part.map_or(&ed.path_text, |i| &ed.part_text[i]).clone();
            self.ask_path(ask.with_text(&typed));
        }
    }

    /// The file dialog's answer to [`App::choose_picture`]: dropped when that `editor` is closed.
    pub(super) fn picture_chosen(&mut self, editor: u64, part: Option<usize>, path: PathBuf) {
        if self.themes.editor.as_ref().is_some_and(|e| e.is(editor)) {
            self.use_chosen(part, path);
        }
    }

    fn use_chosen(&mut self, part: Option<usize>, path: PathBuf) {
        match part {
            Some(i) => self.use_part(i, path),
            None => self.use_picture(path),
        }
    }

    pub(super) fn picture_act(&mut self, act: PicAct) {
        match act {
            PicAct::Typed => {
                if let Some(p) = self.typed(|e| &e.path_text) {
                    self.use_picture(p);
                }
            }
            PicAct::Choose => self.choose_picture(None),
            PicAct::List(name) => self.pick_listed(name),
            PicAct::Remove => {
                if let Some(ed) = self.themes.editor.as_mut() {
                    ed.draft.remove_picture();
                    ed.pick = None;
                }
            }
            PicAct::Refresh => {
                self.refresh_picture_list();
                self.pictures.reload(Slot::Draft, true);
            }
        }
    }

    /// Reads the edited theme's folder for its pictures again.
    pub(super) fn refresh_picture_list(&mut self) {
        let files = self.saved_folder().map(|d| folder_pictures(&d)).unwrap_or_default();
        if let Some(ed) = self.themes.editor.as_mut() {
            ed.files = files;
        }
    }
}

/// The frame's picture settings and the slot that draws them: the editor's draft while Show is
/// on (none when the draft has none, even if the theme in use has one: Show shows the draft as
/// it is), else the theme in use's. With none, the frame's panels stay opaque.
fn frame_source(show: bool, draft: Option<&Picture>, in_use: Option<&Picture>) -> (Option<Picture>, Slot) {
    if show {
        (draft.cloned(), Slot::Draft)
    } else {
        (in_use.cloned(), Slot::InUse)
    }
}

/// The file theme.json names for picture `part` in a saved theme's `folder`, or why it is
/// refused; `None` when it names none.
pub(super) fn part_in_folder(folder: &Path, theme: &Custom, part: usize) -> Option<Result<Want, Reason>> {
    let Some(file) = theme.part_file(part) else { return theme.part_named(part).then_some(Err(Reason::Name)) };
    Some(pic::check_file(file).map(|()| Want::InFolder(folder.join(file))))
}

impl Pictures {
    /// The picture of `index` as the buttons draw it, once it is ready.
    pub(super) fn part_pic(&self, draft: bool, index: usize) -> Option<crate::button_look::Pic> {
        let s = &self.parts[draft as usize][index];
        s.drawn().map(|(t, _, range)| crate::button_look::Pic { id: t.id(), range, slice: None, ink: None })
    }

    /// The icon the window needs now, when it has another one: the theme in use's once it has
    /// loaded, `Some(None)` for NVForever's own. Counted as given.
    pub(super) fn icon_change(&mut self) -> Option<Option<Arc<egui::IconData>>> {
        let s = &self.parts[0][custom::ICON_PART];
        let icon = s.icon.clone().filter(|_| s.load == Load::Ready);
        let generation = icon.as_ref().map(|_| s.generation);
        if generation == self.icon_sent {
            return None;
        }
        self.icon_sent = generation;
        Some(icon)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::builtin;

    #[test]
    fn show_draws_the_draft_as_it_is() {
        let pic = Picture::new("background.png", true);
        // Show on, the draft without a picture: none drawn, though the theme in use has one.
        assert_eq!(frame_source(true, None, Some(&pic)), (None, Slot::Draft));
        assert_eq!(frame_source(true, Some(&pic), None), (Some(pic.clone()), Slot::Draft));
        // Show off: the theme in use's, whatever the draft holds.
        assert_eq!(frame_source(false, Some(&pic), None), (None, Slot::InUse));
        assert_eq!(frame_source(false, None, Some(&pic)), (Some(pic.clone()), Slot::InUse));
    }

    #[test]
    fn the_file_theme_json_names() {
        let dir = Path::new("/home/x/themes");
        let mut t = Custom::new("Pink", "classic", builtin("classic").palette);
        t.folder = "Pink".into();
        assert_eq!(in_folder(&dir.join("Pink"), &t), None);
        t.picture = Some(Picture::new("background.png", true));
        assert_eq!(in_folder(&dir.join("Pink"), &t), Some(Ok(Want::InFolder(dir.join("Pink").join("background.png")))));
        t.picture = Some(Picture::new("../escape.png", true));
        assert_eq!(in_folder(&dir.join("Pink"), &t), Some(Err(Reason::Name)));
        t.picture = Some(Picture::new("a.gif", true));
        assert_eq!(in_folder(&dir.join("Pink"), &t), Some(Err(Reason::Extension)));
        // A `picture` that is not an object is kept raw and shows nothing.
        t.picture = None;
        t.extra.insert("picture".into(), "background.png".into());
        assert_eq!(in_folder(&dir.join("Pink"), &t), Some(Err(Reason::Name)));
    }

    #[test]
    fn the_panels_are_as_solid_as_asked() {
        for panels in Panels::ALL {
            assert_eq!(panel_alpha(50, panels), 128);
            assert_eq!(panel_alpha(90, panels), 230);
            assert_eq!(panel_alpha(-5, panels), 0);
        }
        // All the way up an even panel hides the picture; backings leave it between the items.
        assert_eq!(panel_alpha(150, Panels::Even), 255);
        assert_eq!(panel_alpha(100, Panels::Items), 254);
    }

    #[test]
    fn boxes_and_buttons_are_solid_until_the_theme_says() {
        assert_eq!(item_alpha(None), 255);
        assert_eq!((item_alpha(Some(60)), item_alpha(Some(-5))), (153, 0));
        // Said to be solid is not unsaid: a switched-off button then has the others' ground.
        assert_eq!(item_alpha(Some(100)), 254);
    }

    #[test]
    fn typed_paths() {
        let home = Path::new(if cfg!(windows) { "C:\\Users\\me" } else { "/home/me" });
        let abs = if cfg!(windows) { "C:\\Pictures\\a b.png" } else { "/pics/a b.png" };
        assert_eq!(typed_path(abs, Some(home)), Ok(PathBuf::from(abs)));
        assert_eq!(typed_path(&format!("  \"{abs}\" "), Some(home)), Ok(PathBuf::from(abs)));
        assert_eq!(typed_path("~/a.png", Some(home)), Ok(home.join("a.png")));
        assert_eq!(typed_path("a.png", Some(home)), Err(Reason::Relative));
        assert_eq!(typed_path("", Some(home)), Err(Reason::Relative));
        assert_eq!(typed_path("file:///x/%zz.png", None), Err(Reason::PlainPath));
        if cfg!(windows) {
            assert_eq!(typed_path("file:///C:/Pictures/a%20b.png", None), Ok(PathBuf::from("C:/Pictures/a b.png")));
        } else {
            assert_eq!(typed_path("file:///pics/a%20b.png", None), Ok(PathBuf::from("/pics/a b.png")));
        }
    }

    #[test]
    fn the_folder_list_holds_allowed_picture_names_only() {
        let d = std::env::temp_dir().join(format!("nvf-folder-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub.png")).unwrap();
        for n in ["b.png", "A.jpg", "theme.json", "c.gif", ".hidden.png"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        assert_eq!(folder_pictures(&d), vec!["A.jpg".to_string(), "b.png".to_string()]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_new_theme_drops_the_old_picture_and_a_new_file_keeps_it() {
        let a = Want::InFolder("/t/A/background.png".into());
        let b = Want::InFolder("/t/A/background-2.png".into());
        let c = Want::InFolder("/t/B/background.png".into());
        assert_eq!(a.folder(), b.folder());
        assert_ne!(a.folder(), c.folder());
    }

    /// The window opens with NVForever's icon (main.rs) and only the loader reads a theme's: one
    /// that loads replaces it, one that does not leaves it, and a theme without one puts it back.
    #[test]
    fn the_window_icon_waits_for_the_loader() {
        let root = std::env::temp_dir().join(format!("nvf-window-icon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for folder in ["Good", "Broken"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        image::RgbaImage::from_pixel(8, 8, image::Rgba([10, 200, 30, 255])).save(root.join("Good/icon.png")).unwrap();
        std::fs::write(root.join("Broken/icon.png"), b"not a picture").unwrap();
        let ctx = egui::Context::default();
        let mut p = Pictures { max_side: 2048, ..Pictures::default() };
        let wants = |p: &mut Pictures, folder: Option<&str>| {
            let file = folder.map(|f| Ok(Want::InFolder(root.join(f).join("icon.png"))));
            p.want(part(false, custom::ICON_PART), file, Some(&root), &ctx);
        };
        // Runs frames until the loader has answered; every change of icon they asked for.
        let settle = |p: &mut Pictures| {
            let start = std::time::Instant::now();
            let mut changes = Vec::new();
            loop {
                let loading = p.loading();
                changes.extend(p.icon_change());
                if !loading {
                    return changes;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "the loader did not answer");
                std::thread::sleep(Duration::from_millis(5));
                p.poll(&ctx);
            }
        };
        assert_eq!(settle(&mut p).len(), 0, "a theme without an icon keeps the one the window opened with");
        wants(&mut p, Some("Good"));
        assert!(p.icon_change().is_none(), "nothing changes before the loader has the picture");
        let given = settle(&mut p);
        let [Some(icon)] = &given[..] else { panic!("one change, to the theme's icon: {}", given.len()) };
        assert_eq!((icon.width, icon.height), (8, 8));
        assert!(icon.rgba.as_chunks::<4>().0.iter().all(|c| *c == [10, 200, 30, 255]));
        assert!(p.icon_change().is_none(), "given once");
        // A theme whose icon does not load: NVForever's is back, once.
        wants(&mut p, Some("Broken"));
        assert!(matches!(settle(&mut p)[..], [None]));
        wants(&mut p, Some("Good"));
        assert!(matches!(settle(&mut p)[..], [Some(_)]));
        wants(&mut p, None);
        assert!(matches!(settle(&mut p)[..], [None]));
        drop(p);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
