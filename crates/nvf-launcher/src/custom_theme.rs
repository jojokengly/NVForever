//! Player-made themes on disk: `<home>/themes/<folder>/theme.json`, their names and the
//! INI's `Theme=custom:<folder>` (docs/design/launcher-custom-themes.md, "Where themes live"
//! and "theme.json"). All of it [design].

use crate::theme::{builtin, Field, Palette, THEMES};
use eframe::egui::Color32;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The theme-format number this launcher writes. A file with less gets the colours it lacks
/// from its built-in theme, and the update popup.
pub const FORMAT: u64 = 1;
/// `[Launcher] Theme=custom:<folder>`.
pub const PREFIX: &str = "custom:";
pub const FILE: &str = "theme.json";
/// `theme.json` is not read past this size.
pub const MAX_FILE: u64 = 64 * 1024;
pub const MAX_NAME: usize = 40;
pub const MAX_AUTHOR: usize = 60;
pub const MAX_CORNER: u8 = 16;
/// The folder of a save under way, removed at start when a save was cut short.
const STAGING: &str = ".staging-";

/// One player-made theme.
#[derive(Debug, Clone, PartialEq)]
pub struct Custom {
    /// Its folder under `themes`: the id after `custom:`.
    pub folder: String,
    pub name: String,
    pub author: String,
    /// The built-in theme it was made from (its id).
    pub based_on: &'static str,
    /// Simple mode (Background and Accent) rather than Advanced.
    pub simple: bool,
    pub background: Color32,
    pub accent: Color32,
    /// Colours the player picked by hand: Simple mode never works them out again.
    pub hand_picked: BTreeSet<Field>,
    /// The colours and look switches, as saved.
    pub palette: Palette,
    /// Some colours were missing from the file (an older format) and came from the built-in.
    pub filled: bool,
    /// The file's format number.
    pub version: u64,
    /// Whether it passed the readability table when it was last saved.
    pub passed: bool,
    /// The background picture's settings (phase 2): the `picture` object as the file holds
    /// it, read through [`Picture`]'s methods, so values this launcher does not understand
    /// are written back unchanged.
    pub picture: Option<Picture>,
    /// The button pictures (phase 3): the `buttons` object as the file holds it (a key for each
    /// kind: play, regular, tab), read through [`Custom::part_file`] and the like, so values
    /// this launcher does not understand are written back unchanged.
    pub buttons: Option<Map<String, Value>>,
    /// The window icon (phase 3): the `icon` object as the file holds it.
    pub icon: Option<Map<String, Value>>,
    /// The custom heading font (phase 5): the `font` object as the file holds it.
    pub font: Option<Map<String, Value>>,
    /// The file's fields this launcher does not know, written back unchanged.
    pub extra: Map<String, Value>,
}

/// How the background picture fills the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Fills the window, cropped ([`Across`], [`Down`]).
    Cover,
    /// Whole inside the window, the rest in the background colour.
    Contain,
    /// Fills the window, its proportions changed.
    Stretch,
}

impl Fit {
    pub const ALL: [Fit; 3] = [Fit::Cover, Fit::Contain, Fit::Stretch];

    pub fn key(self) -> &'static str {
        ["cover", "contain", "stretch"][self as usize]
    }

    pub fn label(self) -> &'static str {
        ["Cover", "Contain", "Stretch"][self as usize]
    }
}

/// The button kinds that can have pictures, as theme.json's `buttons` keys: the order of
/// [`crate::theme::Kind::Play`], `Regular` and `Tab`.
pub const BUTTON_KINDS: [&str; 3] = ["play", "regular", "tab"];
/// The window icon's index among the pictures a theme can hold: after the button pictures
/// (kind * 3 + state, the state 0 normal, 1 hover, 2 pressed).
pub const ICON_PART: usize = 9;
/// How many pictures a theme can hold beside the background: nine button pictures and the icon.
pub const PARTS: usize = 10;
/// The longest side a button picture is drawn from; bigger ones are shrunk to it.
pub const BUTTON_SIDE: u32 = 1024;
/// The longest side the window icon is drawn from.
pub const ICON_SIDE: u32 = 256;

/// The theme.json keys of picture `part`: the file name and the `copied` flag. `None` past
/// the last picture.
pub fn part_keys(part: usize) -> Option<(&'static str, &'static str)> {
    (part < PARTS).then(|| [("file", "copied"), ("hover_file", "hover_copied"), ("pressed_file", "pressed_copied")][part % 3])
}

/// What the editor calls picture `part`.
pub fn part_label(part: usize) -> &'static str {
    [
        "Play button",
        "Play button (hover)",
        "Play button (pressed)",
        "Regular buttons",
        "Regular buttons (hover)",
        "Regular buttons (pressed)",
        "Tabs",
        "Tabs (hover)",
        "Tabs (pressed)",
        "Window icon",
    ][part]
}

/// The longest side picture `part` is drawn from.
pub fn part_side(part: usize) -> u32 {
    if part == ICON_PART { ICON_SIDE } else { BUTTON_SIDE }
}

/// The panels' opacity over a new picture, in whole percent.
pub const DEFAULT_OPACITY: i64 = 40;
/// The opacity of the boxes in the pages over a new picture: firmer, for they hold long texts.
const DEFAULT_BOX_OPACITY: i64 = 60;
/// And of the buttons, which have to look like buttons.
const DEFAULT_BUTTON_OPACITY: i64 = 70;
/// The one of a theme file that does not say: what a new picture had when those were written.
const UNSAID_OPACITY: i64 = 85;

/// How the launcher's panels lie over a background picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panels {
    /// The page and each bar are one see-through panel.
    Even,
    /// A backing behind each thing they draw, and the picture untouched between.
    Items,
}

impl Panels {
    pub const ALL: [Panels; 2] = [Panels::Even, Panels::Items];

    pub fn key(self) -> &'static str {
        match self {
            Panels::Even => "even",
            Panels::Items => "items",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Panels::Even => "Even",
            Panels::Items => "Behind items",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Panels::Even => "The picture shows evenly through the page and the bars.",
            Panels::Items => "Only what the launcher draws has a backing. The picture shows at full strength between.",
        }
    }
}

/// Which part of a picture stays in view, from side to side, when Cover cuts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Across {
    Left,
    Centre,
    Right,
}

impl Across {
    pub const ALL: [Across; 3] = [Across::Left, Across::Centre, Across::Right];

    pub fn key(self) -> &'static str {
        ["left", "centre", "right"][self as usize]
    }

    pub fn label(self) -> &'static str {
        ["Left", "Centre", "Right"][self as usize]
    }

    /// How much of what is cut off goes at the left, 0 to 1.
    pub fn share(self) -> f32 {
        self as u8 as f32 / 2.0
    }
}

/// [`Across`], from top to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Down {
    Top,
    Middle,
    Bottom,
}

impl Down {
    pub const ALL: [Down; 3] = [Down::Top, Down::Middle, Down::Bottom];

    pub fn key(self) -> &'static str {
        ["top", "middle", "bottom"][self as usize]
    }

    pub fn label(self) -> &'static str {
        ["Top", "Middle", "Bottom"][self as usize]
    }

    /// How much of what is cut off goes at the top, 0 to 1.
    pub fn share(self) -> f32 {
        self as u8 as f32 / 2.0
    }
}

/// Sets `items` in `m`; a key it has keeps its place in the file.
fn put(m: &mut Map<String, Value>, items: impl IntoIterator<Item = (&'static str, Value)>) {
    m.extend(items.into_iter().map(|(k, v)| (k.to_string(), v)));
}

/// The object `m` holds under `key`, if it is one.
fn object(m: &Map<String, Value>, key: &str) -> Option<Map<String, Value>> {
    m.get(key)?.as_object().cloned()
}

/// theme.json's `picture` object: `file` (a name in the theme's folder), `fit`, `position_x` and
/// `position_y`, `panels`, `panel_opacity`, `box_opacity` and `button_opacity` (whole percent) and `copied` (the launcher copied the file there, so it may
/// replace or remove it). Kept as the file holds it; unknown keys and values stay.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Picture(pub Map<String, Value>);

impl Picture {
    /// A picture `file` in the theme's folder, with the default fit and opacity.
    pub fn new(file: &str, copied: bool) -> Picture {
        let mut m = Map::new();
        put(&mut m, [("file", file.into()), ("fit", Fit::Cover.key().into()), ("panels", Panels::Even.key().into()), ("panel_opacity", DEFAULT_OPACITY.into()), ("box_opacity", DEFAULT_BOX_OPACITY.into()), ("button_opacity", DEFAULT_BUTTON_OPACITY.into()), ("copied", copied.into())]);
        Picture(m)
    }

    /// Names `file`, the other settings kept.
    pub fn set_file(&mut self, file: &str, copied: bool) {
        put(&mut self.0, [("file", file.into()), ("copied", copied.into())]);
    }

    /// The `file` string, as written (its rules are checked where it is read).
    pub fn file(&self) -> Option<&str> {
        self.0.get("file").and_then(Value::as_str)
    }

    /// The fit, Cover for a missing or unknown value; `None` beside it when the value is not
    /// one this launcher knows (the editor then shows no fit picked).
    pub fn fit(&self) -> (Fit, bool) {
        match self.0.get("fit").and_then(Value::as_str).and_then(|k| Fit::ALL.into_iter().find(|f| f.key() == k)) {
            Some(f) => (f, true),
            None => (Fit::Cover, !self.0.contains_key("fit")),
        }
    }

    pub fn set_fit(&mut self, fit: Fit) {
        self.0.insert("fit".into(), fit.key().into());
    }

    /// How the panels lie over it: behind the items for a missing value (a theme from before there was
    /// a choice) or an unknown one; `false` beside it when the value is not one this launcher knows.
    pub fn panels(&self) -> (Panels, bool) {
        match self.0.get("panels").and_then(Value::as_str).and_then(|k| Panels::ALL.into_iter().find(|p| p.key() == k)) {
            Some(p) => (p, true),
            None => (Panels::Items, !self.0.contains_key("panels")),
        }
    }

    pub fn set_panels(&mut self, panels: Panels) {
        self.0.insert("panels".into(), panels.key().into());
    }

    /// Which part of it Cover keeps in view: the middle for a missing or unknown value.
    pub fn position(&self) -> (Across, Down) {
        let said = |key| self.0.get(key).and_then(Value::as_str);
        let across = Across::ALL.into_iter().find(|a| said("position_x") == Some(a.key()));
        let down = Down::ALL.into_iter().find(|d| said("position_y") == Some(d.key()));
        (across.unwrap_or(Across::Centre), down.unwrap_or(Down::Middle))
    }

    /// [`Picture::position`] as shares of what Cover cuts off, 0 to 1 each way.
    pub fn at(&self) -> eframe::egui::Vec2 {
        let (across, down) = self.position();
        eframe::egui::vec2(across.share(), down.share())
    }

    pub fn set_across(&mut self, across: Across) {
        self.0.insert("position_x".into(), across.key().into());
    }

    pub fn set_down(&mut self, down: Down) {
        self.0.insert("position_y".into(), down.key().into());
    }

    /// The opacity the player asked for, in percent: an integer as written (drawing clamps
    /// it), or [`UNSAID_OPACITY`] for a missing or non-integer value.
    pub fn request(&self) -> i64 {
        self.0.get("panel_opacity").and_then(Value::as_i64).unwrap_or(UNSAID_OPACITY)
    }

    pub fn set_request(&mut self, percent: u8) {
        self.0.insert("panel_opacity".into(), percent.into());
    }

    /// How solid the boxes in the pages were asked to be, in percent; `None` in a theme that does not
    /// say (one from before there was a choice): solid.
    pub fn box_request(&self) -> Option<i64> {
        self.0.get("box_opacity").and_then(Value::as_i64)
    }

    pub fn set_box_request(&mut self, percent: u8) {
        self.0.insert("box_opacity".into(), percent.into());
    }

    /// The same for the buttons, tabs, dropdowns and text boxes.
    pub fn button_request(&self) -> Option<i64> {
        self.0.get("button_opacity").and_then(Value::as_i64)
    }

    pub fn set_button_request(&mut self, percent: u8) {
        self.0.insert("button_opacity".into(), percent.into());
    }

    /// Whether the launcher copied the file into the folder: only `true` counts.
    pub fn copied(&self) -> bool {
        self.0.get("copied") == Some(&Value::Bool(true))
    }
}

impl Custom {
    /// A new theme made from `palette`, based on the built-in `based_on`.
    pub fn new(name: &str, based_on: &'static str, palette: Palette) -> Custom {
        Custom {
            folder: String::new(),
            name: name.to_string(),
            author: String::new(),
            based_on,
            simple: true,
            background: palette.bg,
            accent: palette.gold,
            hand_picked: BTreeSet::new(),
            palette,
            filled: false,
            version: FORMAT,
            passed: true,
            picture: None,
            buttons: None,
            icon: None,
            font: None,
            extra: Map::new(),
        }
    }

    pub fn id(&self) -> String {
        format!("{PREFIX}{}", self.folder)
    }

    pub fn base(&self) -> &'static Palette {
        &builtin(self.based_on).palette
    }

    /// The colours Simple mode gives for this theme's Background and Accent, with the
    /// hand-picked ones and the look switches kept, and the Background it used.
    pub fn simple_palette(&self) -> (Palette, Color32) {
        let (mut p, used) = crate::readable::derive(self.base(), self.background, self.accent, self.palette.scanlines);
        for &f in &self.hand_picked {
            p.set(f, self.palette.get(f));
        }
        p.corner = self.palette.corner;
        p.upper_headings = self.palette.upper_headings;
        p.glow = self.palette.glow;
        p.scanlines = self.palette.scanlines;
        (p, used)
    }

    /// Takes the background picture away, a `picture` value this launcher could not read
    /// included.
    pub fn remove_picture(&mut self) {
        self.picture = None;
        self.extra.remove("picture");
    }

    /// The file name of picture `part` (see [`part_keys`]), as written, if it has one.
    pub fn part_file(&self, part: usize) -> Option<&str> {
        let (file, _) = part_keys(part)?;
        self.part_map(part)?.get(file).and_then(Value::as_str)
    }

    /// Whether the launcher copied the file of picture `part` into the folder: only `true`
    /// counts.
    pub fn part_copied(&self, part: usize) -> bool {
        let Some((_, copied)) = part_keys(part) else { return false };
        self.part_map(part).and_then(|m| m.get(copied)) == Some(&Value::Bool(true))
    }

    /// Whether theme.json has a `file` for picture `part`, a string or not. One that is not a
    /// string shows nothing, and stays until the player removes or replaces it.
    pub fn part_named(&self, part: usize) -> bool {
        part_keys(part).is_some_and(|(file, _)| self.part_map(part).is_some_and(|m| m.contains_key(file)))
    }

    fn part_map(&self, part: usize) -> Option<&Map<String, Value>> {
        if part == ICON_PART {
            return self.icon.as_ref();
        }
        self.buttons.as_ref()?.get(*BUTTON_KINDS.get(part / 3)?)?.as_object()
    }

    /// Names `file` for picture `part`, the rest of its entry (and unknown keys) kept.
    pub fn set_part(&mut self, part: usize, file: &str, copied: bool) {
        let Some((file_key, copied_key)) = part_keys(part) else { return };
        let named = [(file_key, file.into()), (copied_key, copied.into())];
        if part == ICON_PART {
            self.extra.remove("icon");
            put(self.icon.get_or_insert_default(), named);
        } else {
            self.extra.remove("buttons");
            let (buttons, kind) = (self.buttons.get_or_insert_default(), BUTTON_KINDS[part / 3]);
            let mut entry = object(buttons, kind).unwrap_or_default();
            put(&mut entry, named);
            put(buttons, [(kind, entry.into())]);
        }
    }

    /// Takes picture `part` away. The normal picture of a button kind (or the icon) takes the
    /// kind's whole entry with it (its hover and pressed pictures have nothing to go over); a
    /// hover or pressed one only itself.
    pub fn clear_part(&mut self, part: usize) {
        let Some((file_key, copied_key)) = part_keys(part) else { return };
        if part == ICON_PART {
            self.icon = None;
            self.extra.remove("icon");
        } else if part.is_multiple_of(3) {
            if let Some(b) = self.buttons.as_mut() {
                b.remove(BUTTON_KINDS[part / 3]);
            }
        } else if let Some(Value::Object(m)) = self.buttons.as_mut().and_then(|b| b.get_mut(BUTTON_KINDS[part / 3])) {
            m.remove(file_key);
            m.remove(copied_key);
        }
        if self.buttons.as_ref().is_some_and(Map::is_empty) {
            self.buttons = None;
        }
    }

    /// The heading font's file name, as written in `theme.json`, if it has one.
    pub fn font_file(&self) -> Option<&str> {
        self.font.as_ref()?.get("file").and_then(Value::as_str)
    }

    /// Whether the launcher copied the heading font into the theme folder: only `true` counts.
    pub fn font_copied(&self) -> bool {
        self.font.as_ref().and_then(|m| m.get("copied")) == Some(&Value::Bool(true))
    }

    /// Whether `theme.json` has a `file` entry in `font`, whether a string or not.
    pub fn font_named(&self) -> bool {
        self.font.as_ref().is_some_and(|m| m.contains_key("file"))
    }

    /// Names `file` for the theme's heading font, keeping any unknown keys in `font`.
    pub fn set_font(&mut self, file: &str, copied: bool) {
        self.extra.remove("font");
        put(self.font.get_or_insert_default(), [("file", file.into()), ("copied", copied.into())]);
    }

    /// Removes the theme's heading font, including any unreadable `font` value in `extra`.
    pub fn remove_font(&mut self) {
        self.font = None;
        self.extra.remove("font");
    }

    /// `theme.json`'s text.
    pub fn to_json(&self) -> String {
        let p = &self.palette;
        let mut o = self.extra.clone();
        let mut simple = Map::new();
        put(&mut simple, [("background", hex(self.background).into()), ("accent", hex(self.accent).into())]);
        let mut pal = object(&o, "palette").unwrap_or_default();
        put(&mut pal, Field::ALL.map(|f| (f.key(), hex(p.get(f)).into())));
        let mut look = object(&o, "look").unwrap_or_default();
        put(&mut look, [("corner", p.corner.into()), ("upper_headings", p.upper_headings.into()), ("glow", p.glow.into()), ("scanlines", p.scanlines.into())]);
        put(
            &mut o,
            [
                ("version", FORMAT.into()),
                ("name", self.name.clone().into()),
                ("author", self.author.clone().into()),
                ("based_on", self.based_on.into()),
                ("mode", if self.simple { "simple" } else { "advanced" }.into()),
                ("simple", simple.into()),
                ("hand_picked", self.hand_picked.iter().map(|f| f.key()).collect::<Vec<_>>().into()),
                ("palette", pal.into()),
                ("look", look.into()),
                ("passed", self.passed.into()),
            ],
        );
        // Without a picture, a `picture` value this launcher could not read stays as it was
        // (in `extra`); `remove_picture` takes that away too.
        let pictures = [
            ("picture", self.picture.as_ref().map(|p| &p.0)),
            ("buttons", self.buttons.as_ref()),
            ("icon", self.icon.as_ref()),
            ("font", self.font.as_ref()),
        ];
        put(&mut o, pictures.into_iter().filter_map(|(k, m)| Some((k, m?.clone().into()))));
        let mut s = serde_json::to_string_pretty(&Value::Object(o)).unwrap_or_default();
        s.push('\n');
        s
    }

    /// Reads `theme.json`'s text for the theme in `folder`. Missing colours come from the
    /// built-in it names (Classic when it names none it knows) and mark the theme `filled`.
    pub fn from_json(folder: &str, text: &str) -> Result<Custom, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("theme.json is not readable: {e}"))?;
        let Value::Object(mut o) = v else { return Err("theme.json is not a JSON object".into()) };
        // A `picture` (`buttons`, `icon`) that is not an object stays in `extra` as it is, and
        // shows nothing.
        let mut take = |k: &str| {
            let m = object(&o, k)?;
            o.remove(k);
            Some(m)
        };
        let (picture, buttons, icon, font) = (take("picture").map(Picture), take("buttons"), take("icon"), take("font"));
        let text = |k: &str| o.get(k).and_then(Value::as_str).unwrap_or_default();
        let colour = |k: &str, key: &str| o.get(k)?.get(key)?.as_str().and_then(parse_hex);
        let look = |key: &str| o.get("look").and_then(|l| l.get(key));
        let based_on = builtin(text("based_on")).id;
        let mut palette = builtin(based_on).palette;
        let version = o.get("version").and_then(Value::as_u64).unwrap_or(0);
        let mut filled = version < FORMAT;
        for f in Field::ALL {
            match colour("palette", f.key()) {
                Some(c) => palette.set(f, c),
                None => filled = true,
            }
        }
        if let Some(c) = look("corner").and_then(Value::as_u64) {
            palette.corner = c.min(MAX_CORNER as u64) as u8;
        }
        for (key, slot) in [("upper_headings", &mut palette.upper_headings), ("glow", &mut palette.glow), ("scanlines", &mut palette.scanlines)] {
            *slot = look(key).and_then(Value::as_bool).unwrap_or(*slot);
        }
        let hand_picked = o
            .get("hand_picked")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).filter_map(Field::from_key).collect())
            .unwrap_or_default();
        let name = text("name").trim();
        // The shown name is the file's when it maps to this folder (a folder renamed by hand
        // keeps the folder's name, written back on the next save).
        let name = if !name.is_empty() && folder_name(name) == folder { name.to_string() } else { folder.to_string() };
        let c = Custom {
            folder: folder.to_string(),
            name,
            author: one_line(text("author"), MAX_AUTHOR),
            based_on,
            simple: text("mode") != "advanced",
            background: colour("simple", "background").unwrap_or(palette.bg),
            accent: colour("simple", "accent").unwrap_or(palette.gold),
            hand_picked,
            palette,
            filled,
            version,
            passed: o.get("passed").and_then(Value::as_bool).unwrap_or(true),
            picture,
            buttons,
            icon,
            font,
            extra: Map::new(),
        };
        for k in ["version", "name", "author", "based_on", "mode", "simple", "hand_picked", "passed"] {
            o.remove(k);
        }
        // The palette and look objects stay in `extra` only for their unknown keys.
        for (k, known) in [("palette", &[][..]), ("look", &["corner", "upper_headings", "glow", "scanlines"][..])] {
            if let Some(Value::Object(m)) = o.get_mut(k) {
                m.retain(|key, _| !known.contains(&key.as_str()) && Field::from_key(key).is_none());
            }
        }
        Ok(Custom { extra: o, ..c })
    }
}

/// `#RRGGBB`.
pub fn hex(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

/// `#RRGGBB` (case ignored, the `#` optional, spaces around trimmed).
pub fn parse_hex(s: &str) -> Option<Color32> {
    let s = s.trim();
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    Some(Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

fn one_line(s: &str, max: usize) -> String {
    s.lines().next().unwrap_or_default().trim().chars().take(max).collect()
}

/// The folder a theme's name gives: characters a Windows folder name cannot hold, and a
/// trailing dot or space, become `-`.
pub fn folder_name(name: &str) -> String {
    let mut s: String = name.trim().chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).collect();
    // Trailing dots and spaces (one byte each) become `-`: Windows drops them.
    let n = s.len() - s.trim_end_matches(['.', ' ']).len();
    s.truncate(s.len() - n);
    s.push_str(&"-".repeat(n));
    s
}

/// A name Windows keeps for a device (`CON`, `NUL`, `COM1`, `LPT¹`…), whatever its extension.
pub(crate) fn reserved(folder: &str) -> bool {
    let stem = folder.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let port = |p: &str| stem.strip_prefix(p).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"));
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || port("COM") || port("LPT")
}

/// The folder for a theme named `name`, or why the name is refused. `taken` are the other
/// themes' folders (the theme's own is left out of it when renaming).
pub fn check_name(name: &str, taken: &[&str]) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the theme a name.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("A theme's name has at most {MAX_NAME} characters."));
    }
    if let Some(c) = name.chars().find(|c| ";#=[]".contains(*c)) {
        return Err(format!("A theme's name cannot hold \"{c}\"."));
    }
    if name.starts_with('.') {
        return Err("A theme's name cannot start with a dot.".into());
    }
    if THEMES.iter().any(|t| t.name.eq_ignore_ascii_case(name) || t.id.eq_ignore_ascii_case(name)) {
        return Err("That is a built-in theme's name.".into());
    }
    let folder = folder_name(name);
    if reserved(&folder) {
        return Err("Windows keeps that name for itself: pick another.".into());
    }
    if taken.iter().any(|t| t.to_lowercase() == folder.to_lowercase()) {
        return Err("Another theme has that name.".into());
    }
    Ok(folder)
}

/// A name for a new theme made from `base`: "<Built-in> custom", then "… 2" and on.
pub fn suggest_name(base: &str, taken: &[&str]) -> String {
    let first = format!("{base} custom");
    (1..1000)
        .map(|n| if n == 1 { first.clone() } else { format!("{first} {n}") })
        .find(|n| check_name(n, taken).is_ok())
        .unwrap_or(first)
}

/// What `[Launcher] Theme` names.
#[derive(Debug, PartialEq)]
pub enum Lookup<'a> {
    Builtin(&'static crate::theme::Theme),
    Custom(&'a Custom),
    /// A custom theme that is not there (its folder as the INI spells it): Classic is shown
    /// and the INI is left as it is.
    Missing(String),
}

/// The theme `id` names: `custom:<folder>` (the folder compared ignoring case) or a built-in
/// (exact spelling; anything else is Classic).
pub fn lookup<'a>(customs: &'a [Custom], id: &str) -> Lookup<'a> {
    match id.strip_prefix(PREFIX) {
        Some(folder) => match customs.iter().find(|c| c.folder.to_lowercase() == folder.to_lowercase()) {
            Some(c) => Lookup::Custom(c),
            None => Lookup::Missing(folder.to_string()),
        },
        None => Lookup::Builtin(builtin(id)),
    }
}

/// `[Launcher] ThemeUpdateSeen` with the update popup for `folder` at this format recorded:
/// `folder@format` entries with `|` between them (a character no theme folder holds).
pub fn seen_with(seen: &str, folder: &str) -> String {
    let mark = format!("{folder}@{FORMAT}");
    let mut all: Vec<&str> = seen.split('|').filter(|s| !s.is_empty() && *s != mark).collect();
    all.push(&mark);
    all.join("|")
}

/// Whether the update popup for `folder` at this format was shown already.
pub fn seen_has(seen: &str, folder: &str) -> bool {
    let mark = format!("{folder}@{FORMAT}");
    seen.split('|').any(|s| s == mark)
}

/// What the theme editor says about files dropped on the launcher while it is open.
pub const MODS_LINE: &str = "Close the theme editor to install mods.";
pub const ONE_PICTURE: &str = "Only one picture is used.";

/// Files dropped on the theme editor: the first picture among them (its index), by its
/// extension, or a file with no extension or `.jfif` (its first bytes decide when it loads);
/// and the line the editor says, if any: other files are not mods while the editor is open.
/// `is_file` says whether a path is a file (a folder is never a picture).
pub fn drop_route(paths: &[&Path], is_file: impl Fn(&Path) -> bool) -> (Option<usize>, Option<&'static str>) {
    let maybe = |p: &Path| match p.extension().and_then(|e| e.to_str()) {
        None => is_file(p),
        Some(e) if e.eq_ignore_ascii_case("jfif") => is_file(p),
        Some(_) => crate::theme_picture::has_picture_extension(&p.to_string_lossy()),
    };
    let first = paths.iter().position(|p| maybe(p));
    let line = match first {
        None => Some(MODS_LINE),
        Some(_) if paths.len() > 1 => Some(ONE_PICTURE),
        Some(_) => None,
    };
    (first, line)
}

/// The stem a copied background picture is written under.
const BACKGROUND: &str = "background";

/// The stem a copied heading font is written under.
const HEADING_FONT: &str = "heading-font";

/// The stem a copied picture `part` is written under: `button-play`, `button-play-hover`,
/// `button-play-pressed` (and `regular`, `tab`), or `icon`.
fn part_stem(part: usize) -> String {
    if part == ICON_PART {
        return "icon".into();
    }
    format!("button-{}{}", BUTTON_KINDS[part / 3], ["", "-hover", "-pressed"][part % 3])
}

/// The name the launcher writes a copied picture under: `<stem>.<ext>`, else the first free
/// `<stem>-N.<ext>` (never an existing file) in `folder`.
fn free_name(folder: &Path, stem: &str, ext: &str) -> String {
    std::iter::once(format!("{stem}.{ext}"))
        .chain((2..).map(|i| format!("{stem}-{i}.{ext}")))
        .find(|n| std::fs::symlink_metadata(folder.join(n)).is_err())
        .expect("a free name")
}

/// Whether the launcher made a picture file of this name, so it may delete it (with `copied`
/// true): `<stem>(-N).(png|jpg|webp)`, lowercase.
fn own_name(stem: &str, name: &str) -> bool {
    let Some((n, "png" | "jpg" | "webp")) = name.rsplit_once('.') else { return false };
    let numbered = |rest: &str| rest.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    n.strip_prefix(stem).is_some_and(|rest| rest.is_empty() || numbered(rest))
}

fn deletable(file: Option<&str>, copied: bool, stem: &str) -> Option<String> {
    file.filter(|f| copied && own_name(stem, f) && crate::theme_picture::check_file(f).is_ok()).map(str::to_string)
}

/// The file of `theme`'s picture the launcher may delete: copied by it, under its own name.
pub fn deletable_picture(theme: &Custom) -> Option<String> {
    let p = theme.picture.as_ref()?;
    deletable(p.file(), p.copied(), BACKGROUND)
}

/// The same for its picture `part`.
pub fn deletable_part(theme: &Custom, part: usize) -> Option<String> {
    deletable(theme.part_file(part), theme.part_copied(part), &part_stem(part))
}

/// Whether the launcher made a font file of this name, so it may delete it (with `copied` true):
/// `<stem>(-N).(ttf|otf)`, lowercase.
fn own_font_name(stem: &str, name: &str) -> bool {
    let Some((n, "ttf" | "otf")) = name.rsplit_once('.') else { return false };
    let numbered = |rest: &str| rest.strip_prefix('-').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    n.strip_prefix(stem).is_some_and(|rest| rest.is_empty() || numbered(rest))
}

/// The heading font file of `theme` the launcher may delete: copied by it, under its own name.
pub fn deletable_font(theme: &Custom) -> Option<String> {
    theme
        .font_file()
        .filter(|f| theme.font_copied() && own_font_name(HEADING_FONT, f) && crate::fonts::check_file(f).is_ok())
        .map(str::to_string)
}

/// Files copied by the launcher in `before` that are no longer named by any slot (background,
/// button/icon part, or heading font) in `after`. Deduplicated, preserving order.
pub fn files_to_bin(before: &Custom, after: &Custom) -> Vec<String> {
    let mut kept = std::collections::HashSet::new();
    if let Some(f) = after.picture.as_ref().and_then(|p| p.file()) {
        kept.insert(f);
    }
    for i in 0..PARTS {
        if let Some(f) = after.part_file(i) {
            kept.insert(f);
        }
    }
    if let Some(f) = after.font_file() {
        kept.insert(f);
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let olds = deletable_picture(before)
        .into_iter()
        .chain((0..PARTS).filter_map(|i| deletable_part(before, i)))
        .chain(deletable_font(before));
    for old in olds {
        if !kept.contains(old.as_str()) && seen.insert(old.clone()) {
            out.push(old);
        }
    }
    out
}

/// A picture to write with the theme: its bytes and extension (from its first bytes).
pub struct NewPicture<'a> {
    pub bytes: &'a [u8],
    pub ext: &'static str,
}

/// A heading font to write with the theme: its bytes and extension (`ttf` or `otf`).
pub struct NewFont<'a> {
    pub bytes: &'a [u8],
    pub ext: &'static str,
}

/// Total size in bytes of regular files directly inside `folder`, skipping names in `skip`.
pub fn folder_bytes(folder: &Path, skip: &[&str]) -> u64 {
    let Ok(entries) = std::fs::read_dir(folder) else { return 0 };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            if skip.contains(&name.as_str()) {
                return None;
            }
            let meta = std::fs::symlink_metadata(e.path()).ok()?;
            meta.is_file().then_some(meta.len())
        })
        .fold(0u64, u64::saturating_add)
}

/// `<home>/themes`.
pub fn dir(home: &Path) -> PathBuf {
    home.join("themes")
}

/// The themes in `themes` (a missing folder holds none), by folder name ignoring case, and a
/// line for each folder skipped. With `at_start`, leftovers of cut-short saves are removed.
pub fn scan(themes: &Path, at_start: bool) -> (Vec<Custom>, Vec<String>) {
    let mut found = Vec::new();
    let mut notes = Vec::new();
    let Ok(entries) = std::fs::read_dir(themes) else { return (found, notes) };
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    for e in entries.flatten() {
        let Ok(name) = e.file_name().into_string() else { continue };
        let path = e.path();
        if !path.is_dir() {
            continue;
        }
        if name.starts_with(STAGING) && at_start {
            let _ = std::fs::remove_dir_all(&path);
        }
        if name.starts_with('.') {
            continue;
        }
        dirs.push((name, path));
    }
    dirs.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()).then(a.0.cmp(&b.0)));
    for (folder, path) in dirs {
        if found.iter().any(|c: &Custom| c.folder.to_lowercase() == folder.to_lowercase()) {
            notes.push(format!("Theme folder \"{folder}\" was skipped: another has the same name."));
            continue;
        }
        let file = path.join(FILE);
        match read_capped(&file).and_then(|t| Custom::from_json(&folder, &t)) {
            Ok(c) => found.push(c),
            Err(e) if file.exists() => notes.push(format!("Theme \"{folder}\" was skipped: {e}")),
            Err(_) => {}
        }
    }
    (found, notes)
}

fn read_capped(file: &Path) -> Result<String, String> {
    let len = std::fs::metadata(file).map_err(|e| e.to_string())?.len();
    if len > MAX_FILE {
        return Err(format!("theme.json is over {} KB", MAX_FILE / 1024));
    }
    std::fs::read_to_string(file).map_err(|e| e.to_string())
}

/// Writes `theme` into `themes/<theme.folder>`: a new theme through a staging folder and one
/// rename, so a cut-short save leaves no half theme; an existing one file by file.
#[cfg(test)]
pub fn save(themes: &Path, theme: &Custom) -> Result<(), String> {
    save_with(themes, &mut theme.clone(), None, Vec::new(), None).map(|_| ())
}

/// [`save`] with a new picture: written first under [`free_name`] (into the staging folder
/// for a new theme), then theme.json naming it (`copied` true) last, so theme.json never names
/// a file that is not there. Returns the picture's name. A failure removes the new picture.
///
/// `parts` are new button pictures and the icon (their index, see [`part_keys`]), written the
/// same way: each names its file in the theme (`copied` true) and a failure removes them all.
/// `font` is an optional new heading font (`heading-font.ttf` / `.otf`, capped by the 200 MiB
/// theme folder limit).
pub fn save_with(
    themes: &Path,
    theme: &mut Custom,
    picture: Option<NewPicture>,
    parts: Vec<(usize, NewPicture)>,
    font: Option<NewFont>,
) -> Result<Option<String>, String> {
    let dest = themes.join(&theme.folder);
    let incoming = picture
        .as_ref()
        .map_or(0u64, |p| p.bytes.len() as u64)
        .saturating_add(parts.iter().fold(0u64, |acc, (_, p)| acc.saturating_add(p.bytes.len() as u64)))
        .saturating_add(font.as_ref().map_or(0u64, |f| f.bytes.len() as u64));
    let existing = if dest.is_dir() { folder_bytes(&dest, &[FILE]) } else { 0 };
    if incoming > 0 && existing.saturating_add(incoming) > crate::fonts::MAX_THEME_FOLDER_BYTES {
        return Err(crate::fonts::FontReason::FolderFull.text().into());
    }
    let write = |folder: &Path, theme: &mut Custom| -> Result<Option<String>, String> {
        let mut made: Vec<String> = Vec::new();
        let mut copy = |stem: &str, bytes: &[u8], ext: &str| -> Result<String, String> {
            let n = free_name(folder, stem, ext);
            fnv_install::write_whole(&folder.join(&n), bytes).map_err(|e| e.to_string())?;
            made.push(n.clone());
            Ok(n)
        };
        let mut all = || {
            let mut name = None;
            if let Some(p) = &picture {
                let n = copy(BACKGROUND, p.bytes, p.ext)?;
                theme.picture.get_or_insert_default().set_file(&n, true);
                name = Some(n);
            }
            for (part, p) in &parts {
                let n = copy(&part_stem(*part), p.bytes, p.ext)?;
                theme.set_part(*part, &n, true);
            }
            if let Some(f) = &font {
                let n = copy(HEADING_FONT, f.bytes, f.ext)?;
                theme.set_font(&n, true);
            }
            fnv_install::write_whole(&folder.join(FILE), theme.to_json().as_bytes()).map_err(|e| e.to_string())?;
            Ok(name)
        };
        let written = all();
        if written.is_err() {
            for n in &made {
                let _ = std::fs::remove_file(folder.join(n));
            }
        }
        written
    };
    if dest.is_dir() {
        return write(&dest, theme);
    }
    std::fs::create_dir_all(themes).map_err(|e| format!("{}: {e}", themes.display()))?;
    let staging = themes.join(format!("{STAGING}{}", uuid::Uuid::new_v4().simple()));
    let made = std::fs::create_dir(&staging).map_err(|e| e.to_string()).and_then(|_| {
        let name = write(&staging, theme)?;
        std::fs::rename(&staging, &dest).map_err(|e| e.to_string())?;
        Ok(name)
    });
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    made
}

/// Renames a theme's folder (a name change on Save & Apply).
pub fn rename(themes: &Path, from: &str, to: &str) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    let (a, b) = (themes.join(from), themes.join(to));
    if b.exists() && from.to_lowercase() != to.to_lowercase() {
        return Err("Another theme has that name.".into());
    }
    std::fs::rename(&a, &b).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_ini_ids() {
        let mut t = Custom::new("Hot Pink", "mojave", builtin("mojave").palette);
        t.folder = "Hot Pink".into();
        let all = [t.clone()];
        assert_eq!(lookup(&all, &t.id()), Lookup::Custom(&all[0]));
        assert_eq!(lookup(&all, "custom:hot pink"), Lookup::Custom(&all[0]));
        assert_eq!(lookup(&all, "custom:Gone"), Lookup::Missing("Gone".into()));
        assert_eq!(lookup(&all, "phosphor"), Lookup::Builtin(&THEMES[2]));
        assert_eq!(lookup(&all, "Hot Pink"), Lookup::Builtin(&THEMES[0]));
        assert_eq!(lookup(&all, ""), Lookup::Builtin(&THEMES[0]));
        // The INI keeps what Save & Apply writes.
        let ini = fnv_install::ini_set("", "Launcher", "Theme", &t.id());
        assert_eq!(fnv_install::ini_get(&ini, "Launcher", "Theme").as_deref(), Some("custom:Hot Pink"));
    }

    #[test]
    fn popup_seen_once_per_format() {
        assert!(!seen_has("", "A"));
        let s = seen_with("", "A");
        assert!(seen_has(&s, "A") && !seen_has(&s, "B"));
        let s = seen_with(&s, "B");
        assert_eq!(seen_with(&s, "A"), format!("B@{FORMAT}|A@{FORMAT}"));
        assert!(!seen_has("A@0", "A"));
    }

    #[test]
    fn drops_while_editing() {
        let files = |p: &Path| !p.ends_with("folder");
        let route = |names: &[&str]| {
            let paths: Vec<&Path> = names.iter().map(Path::new).collect();
            drop_route(&paths, files)
        };
        assert_eq!(route(&["/x/wallpaper.PNG"]), (Some(0), None));
        assert_eq!(route(&["a.zip", "b.webp"]), (Some(1), Some(ONE_PICTURE)));
        assert_eq!(route(&["mod.7z"]), (None, Some(MODS_LINE)));
        assert_eq!(route(&[]), (None, Some(MODS_LINE)));
        // No extension or .jfif: a file goes to the picture (its bytes decide), a folder does not.
        assert_eq!(route(&["/x/photo.jfif"]), (Some(0), None));
        assert_eq!(route(&["/x/photo"]), (Some(0), None));
        assert_eq!(route(&["/x/folder"]), (None, Some(MODS_LINE)));
    }

    #[test]
    fn picture_file_names() {
        for ok in ["background.png", "background.jpg", "background.webp", "background-2.png", "background-10.jpg"] {
            assert!(own_name(BACKGROUND, ok), "{ok}");
        }
        for not in ["Background.png", "background.jpeg", "background-.png", "background-x.png", "holiday.png", "background.png.txt", "background-2.PNG"] {
            assert!(!own_name(BACKGROUND, not), "{not}");
        }
        let dir = std::env::temp_dir().join(format!("nvf-picture-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, BACKGROUND, "png"), "background.png");
        std::fs::write(dir.join("background.png"), b"x").unwrap();
        std::fs::write(dir.join("background-2.png"), b"x").unwrap();
        assert_eq!(free_name(&dir, BACKGROUND, "png"), "background-3.png");
        assert_eq!(free_name(&dir, BACKGROUND, "jpg"), "background.jpg");
        // Once the first is gone its name is used again (no endless numbers).
        std::fs::remove_file(dir.join("background.png")).unwrap();
        assert_eq!(free_name(&dir, BACKGROUND, "png"), "background.png");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_the_launchers_own_copies_may_be_deleted() {
        let mut t = Custom::new("A", "classic", builtin("classic").palette);
        t.picture = Some(Picture::new("background.png", true));
        assert_eq!(deletable_picture(&t).as_deref(), Some("background.png"));
        // A file the player placed, or one theme.json points at by hand, is never deleted.
        t.picture = Some(Picture::new("background.png", false));
        assert_eq!(deletable_picture(&t), None);
        t.picture = Some(Picture::new("holiday.png", true));
        assert_eq!(deletable_picture(&t), None);
        let mut raw = Picture::new("background.png", true);
        raw.0.insert("copied".into(), "yes".into());
        t.picture = Some(raw);
        assert_eq!(deletable_picture(&t), None);
    }

    #[test]
    fn a_new_picture_is_written_before_theme_json_names_it() {
        let dir = std::env::temp_dir().join(format!("nvf-picture-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut t = Custom::new("Pink", "classic", builtin("classic").palette);
        t.folder = "Pink".into();
        t.picture = Some(Picture::new("", false));
        t.picture.as_mut().unwrap().set_request(70);
        // A new theme: through the staging folder.
        let name = save_with(&dir, &mut t, Some(NewPicture { bytes: b"one", ext: "png" }), Vec::new(), None).unwrap();
        assert_eq!(name.as_deref(), Some("background.png"));
        assert_eq!(std::fs::read(dir.join("Pink/background.png")).unwrap(), b"one");
        let back = Custom::from_json("Pink", &std::fs::read_to_string(dir.join("Pink").join(FILE)).unwrap()).unwrap();
        let p = back.picture.unwrap();
        assert_eq!((p.file(), p.copied(), p.request()), (Some("background.png"), true, 70));
        // An existing theme: the next free name, never the file there.
        let name = save_with(&dir, &mut t, Some(NewPicture { bytes: b"two", ext: "png" }), Vec::new(), None).unwrap();
        assert_eq!(name.as_deref(), Some("background-2.png"));
        assert_eq!(std::fs::read(dir.join("Pink/background.png")).unwrap(), b"one");
        // Saved without a picture, theme.json has no `picture` key.
        t.remove_picture();
        save_with(&dir, &mut t, None, Vec::new(), None).unwrap();
        assert!(!std::fs::read_to_string(dir.join("Pink").join(FILE)).unwrap().contains("\"picture\""));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn button_pictures_and_icon_round_trip_with_unknown_values() {
        let text = r##"{"version": 2, "name": "X", "buttons": {"play": {"file": "a.png", "hover_file": "b.png", "copied": true, "future": [1, 2]}, "regular": 5, "wide": {"x": 1}}, "icon": {"file": "i.png", "copied": false, "size": 9}}"##;
        let mut t = Custom::from_json("X", text).unwrap();
        assert_eq!((t.part_file(0), t.part_copied(0), t.part_file(1), t.part_file(2)), (Some("a.png"), true, Some("b.png"), None));
        assert_eq!((t.part_file(ICON_PART), t.part_copied(ICON_PART)), (Some("i.png"), false));
        // A kind that is not an object shows nothing and stays as it was.
        assert_eq!(t.part_file(3), None);
        let back: Value = serde_json::from_str(&t.to_json()).unwrap();
        let orig: Value = serde_json::from_str(text).unwrap();
        for k in ["buttons", "icon"] {
            assert_eq!(back[k], orig[k], "{k}");
        }
        let again = Custom::from_json("X", &t.to_json()).unwrap();
        assert_eq!((again.buttons.clone(), again.icon.clone()), (t.buttons.clone(), t.icon.clone()));
        // Setting a picture keeps what else the entry holds.
        t.set_part(2, "c.png", true);
        t.clear_part(1);
        let v: Value = serde_json::from_str(&t.to_json()).unwrap();
        assert_eq!(v["buttons"]["play"]["pressed_file"], "c.png");
        assert_eq!(v["buttons"]["play"]["future"], serde_json::json!([1, 2]));
        assert!(v["buttons"]["play"].get("hover_file").is_none());
        // Removing a kind's normal picture takes its entry; the other kinds stay.
        t.clear_part(0);
        let v: Value = serde_json::from_str(&t.to_json()).unwrap();
        assert!(v["buttons"].get("play").is_none());
        assert_eq!(v["buttons"]["wide"]["x"], 1);
        // The icon, removed, leaves no key; with no buttons left there is no `buttons` either.
        t.clear_part(ICON_PART);
        t.buttons = None;
        let s = t.to_json();
        assert!(!s.contains("\"icon\"") && !s.contains("\"buttons\""));
    }

    #[test]
    fn a_theme_without_button_pictures_writes_none() {
        let t = Custom::new("A", "classic", builtin("classic").palette);
        let s = t.to_json();
        assert!(!s.contains("buttons") && !s.contains("icon"));
    }

    #[test]
    fn part_names_are_the_launchers_own() {
        assert!(own_name(&part_stem(0), "button-play.png") && own_name(&part_stem(0), "button-play-2.webp"));
        assert!(own_name(&part_stem(1), "button-play-hover.jpg") && !own_name(&part_stem(0), "button-play-hover.jpg"));
        assert!(own_name(&part_stem(ICON_PART), "icon.png") && !own_name(&part_stem(ICON_PART), "icon.gif") && !own_name(&part_stem(ICON_PART), "icon-x.png"));
        assert!(!own_name(&part_stem(3), "button-play.png"));
    }

    #[test]
    fn new_button_pictures_are_written_before_theme_json_names_them() {
        let dir = std::env::temp_dir().join(format!("nvf-part-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut t = Custom::new("Pink", "classic", builtin("classic").palette);
        t.folder = "Pink".into();
        let parts = vec![(0, NewPicture { bytes: b"a", ext: "png" }), (ICON_PART, NewPicture { bytes: b"b", ext: "webp" })];
        save_with(&dir, &mut t, None, parts, None).unwrap();
        assert_eq!(std::fs::read(dir.join("Pink/button-play.png")).unwrap(), b"a");
        let back = Custom::from_json("Pink", &std::fs::read_to_string(dir.join("Pink").join(FILE)).unwrap()).unwrap();
        assert_eq!((back.part_file(0), back.part_copied(0), back.part_file(ICON_PART)), (Some("button-play.png"), true, Some("icon.webp")));
        assert_eq!(deletable_part(&back, 0).as_deref(), Some("button-play.png"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_to_bin_skips_files_still_named_by_any_slot() {
        // Unshared old copied picture and part are binned.
        let mut before = Custom::new("A", "classic", builtin("classic").palette);
        before.picture = Some(Picture::new("background.png", true));
        before.set_part(0, "button-play.png", true);
        let mut after = Custom::new("A", "classic", builtin("classic").palette);
        after.picture = None;
        after.set_part(0, "button-play-2.png", true);
        assert_eq!(files_to_bin(&before, &after), vec!["background.png", "button-play.png"]);

        // Play had copied button-play.png; Regular now also names it; Play switches to another file.
        let mut after_shared_part = Custom::new("A", "classic", builtin("classic").palette);
        after_shared_part.set_part(0, "button-play-2.png", true);
        after_shared_part.set_part(3, "button-play.png", false);
        assert_eq!(files_to_bin(&before, &after_shared_part), vec!["background.png"]);

        // Background had copied background.png; a part now names it; Background is cleared.
        let mut after_shared_bg = Custom::new("A", "classic", builtin("classic").palette);
        after_shared_bg.picture = None;
        after_shared_bg.set_part(0, "button-play-2.png", true);
        after_shared_bg.set_part(3, "background.png", false);
        assert_eq!(files_to_bin(&before, &after_shared_bg), vec!["button-play.png"]);

        // Files the player placed (copied: false) are never binned.
        let mut before_user = Custom::new("A", "classic", builtin("classic").palette);
        before_user.set_part(0, "button-play.png", false);
        let after_empty = Custom::new("A", "classic", builtin("classic").palette);
        assert!(files_to_bin(&before_user, &after_empty).is_empty());
    }

    #[test]
    fn hex_round_trip() {
        for c in [Color32::BLACK, Color32::from_rgb(0xFF, 0x69, 0xB4), Color32::from_rgb(1, 2, 3)] {
            assert_eq!(parse_hex(&hex(c)), Some(c));
        }
        assert_eq!(parse_hex("ff69b4"), Some(Color32::from_rgb(0xFF, 0x69, 0xB4)));
        for bad in ["", "#FFF", "#GG0000", "#FF69B4FF", "red"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn names() {
        assert_eq!(check_name("Hot Pink", &[]), Ok("Hot Pink".into()));
        assert_eq!(check_name("  Hot Pink ", &[]), Ok("Hot Pink".into()));
        assert_eq!(check_name("a/b:c", &[]), Ok("a-b-c".into()));
        assert_eq!(check_name("trailing.", &[]), Ok("trailing-".into()));
        for bad in ["", "   ", "a;b", "a#b", "a=b", "[x]", ".hidden", "classic", "Mojave Amber", "PHOSPHOR", "con", "Nul.txt", "COM1", "lpt9", &"x".repeat(41)] {
            assert!(check_name(bad, &[]).is_err(), "{bad}");
        }
        assert!(check_name("COM0", &[]).is_ok());
        assert!(check_name("Console", &[]).is_ok());
        assert!(check_name(&"x".repeat(40), &[]).is_ok());
        assert!(check_name("hot pink", &["Hot Pink"]).is_err());
        assert!(check_name("a/b", &["a-b"]).is_err());
        assert_eq!(suggest_name("Classic", &[]), "Classic custom");
        assert_eq!(suggest_name("Classic", &["classic custom", "Classic custom 2"]), "Classic custom 3");
    }

    #[test]
    fn json_round_trip_keeps_unknown_fields() {
        let mut t = Custom::new("Hot Pink", "mojave", builtin("mojave").palette);
        t.folder = "Hot Pink".into();
        t.author = "someone".into();
        t.hand_picked.insert(Field::Text);
        t.palette.bg = Color32::from_rgb(0xFF, 0x69, 0xB4);
        t.palette.corner = 9;
        let mut v: Value = serde_json::from_str(&t.to_json()).unwrap();
        v["future"] = "kept".into();
        v["palette"]["future_colour"] = "#010203".into();
        v["look"]["future_switch"] = true.into();
        let back = Custom::from_json("Hot Pink", &v.to_string()).unwrap();
        assert_eq!(back.palette, t.palette);
        assert_eq!(back.hand_picked, t.hand_picked);
        assert_eq!((back.name.as_str(), back.author.as_str(), back.based_on), ("Hot Pink", "someone", "mojave"));
        assert!(!back.filled);
        let again: Value = serde_json::from_str(&back.to_json()).unwrap();
        assert_eq!(again["future"], "kept");
        assert_eq!(again["palette"]["future_colour"], "#010203");
        assert_eq!(again["look"]["future_switch"], true);
        assert_eq!(again["palette"]["bg"], "#FF69B4");
    }

    #[test]
    fn picture_round_trip_and_remove() {
        let mut t = Custom::new("Pic", "classic", builtin("classic").palette);
        t.folder = "Pic".into();
        // A phase-1 file has no `picture`, and none is written.
        let v: Value = serde_json::from_str(&t.to_json()).unwrap();
        assert!(v.get("picture").is_none());
        t.picture = Some(Picture::new("background.png", true));
        let mut v: Value = serde_json::from_str(&t.to_json()).unwrap();
        v["picture"]["future"] = "kept".into();
        let mut back = Custom::from_json("Pic", &v.to_string()).unwrap();
        let p = back.picture.clone().unwrap();
        assert_eq!((p.file(), p.fit(), p.request(), p.copied()), (Some("background.png"), (Fit::Cover, true), 40, true));
        assert_eq!(p.position(), (Across::Centre, Down::Middle));
        assert!(!back.extra.contains_key("picture"));
        let again: Value = serde_json::from_str(&back.to_json()).unwrap();
        assert_eq!(again["picture"]["future"], "kept");
        let mut q = p.clone();
        q.set_fit(Fit::Contain);
        q.set_request(40);
        assert_eq!((q.fit(), q.request()), ((Fit::Contain, true), 40));
        // Even for a new picture; a theme saved before there was a choice stays as it was.
        assert_eq!(p.panels(), (Panels::Even, true));
        q.set_panels(Panels::Items);
        assert_eq!(q.panels(), (Panels::Items, true));
        q.0.remove("panels");
        assert_eq!(q.panels(), (Panels::Items, true));
        q.0.insert("panels".into(), "glass".into());
        assert_eq!(q.panels(), (Panels::Items, false));
        assert!(Fit::ALL.iter().all(|f| !f.label().is_empty() && f.label().to_lowercase() == f.key()));
        back.remove_picture();
        let gone = Custom::from_json("Pic", &back.to_json()).unwrap();
        assert!(gone.picture.is_none());
        assert!(!gone.to_json().contains("\"picture\""));
    }

    #[test]
    fn the_position_is_kept_in_the_theme() {
        // A theme from before there was a choice stands in the centre, as it did.
        let mut p = Picture(Map::new());
        assert_eq!(p.position(), (Across::Centre, Down::Middle));
        assert!(!p.0.contains_key("position_x") && !p.0.contains_key("position_y"));
        p.set_across(Across::Right);
        p.set_down(Down::Top);
        assert_eq!((p.position(), p.at()), ((Across::Right, Down::Top), eframe::egui::vec2(1.0, 0.0)));
        assert_eq!((p.0["position_x"].as_str(), p.0["position_y"].as_str()), (Some("right"), Some("top")));
        // One this launcher does not know: drawn in the middle, and kept until the player picks.
        p.0.insert("position_x".into(), "golden".into());
        assert_eq!(p.position(), (Across::Centre, Down::Top));
        assert_eq!(p.0["position_x"], "golden");
        assert_eq!(Across::ALL.map(|a| a.share()), [0.0, 0.5, 1.0]);
        assert_eq!(Down::ALL.map(|d| d.share()), [0.0, 0.5, 1.0]);
        assert!(Across::ALL.iter().all(|a| a.label().to_lowercase() == a.key()));
        assert!(Down::ALL.iter().all(|d| d.label().to_lowercase() == d.key()));
    }

    #[test]
    fn the_opacity_of_boxes_and_buttons_is_kept_in_the_theme() {
        let p = Picture::new("background.png", true);
        assert_eq!((p.request(), p.box_request(), p.button_request()), (40, Some(60), Some(70)));
        // A theme from before there was a choice does not say, and nothing is written for it.
        let mut p = Picture(Map::new());
        assert_eq!((p.box_request(), p.button_request()), (None, None));
        p.set_file("other.png", true);
        assert!(!p.0.contains_key("box_opacity") && !p.0.contains_key("button_opacity"));
        p.set_box_request(25);
        p.set_button_request(35);
        assert_eq!((p.0["box_opacity"].as_i64(), p.0["button_opacity"].as_i64()), (Some(25), Some(35)));
        p.0.insert("box_opacity".into(), "half".into());
        assert_eq!((p.box_request(), p.0["box_opacity"].as_str()), (None, Some("half")));
    }

    #[test]
    fn picture_values_not_understood_are_kept() {
        let text = r##"{"version":1,"based_on":"classic","picture":{"file":"a.png","fit":"tile","panel_opacity":150,"copied":"yes"}}"##;
        let t = Custom::from_json("X", text).unwrap();
        let p = t.picture.clone().unwrap();
        assert_eq!(p.fit(), (Fit::Cover, false));
        assert_eq!(p.request(), 150);
        assert!(!p.copied());
        let v: Value = serde_json::from_str(&t.to_json()).unwrap();
        assert_eq!((v["picture"]["fit"].as_str(), v["picture"]["panel_opacity"].as_i64(), v["picture"]["copied"].as_str()), (Some("tile"), Some(150), Some("yes")));
        // Non-integer opacity: the default is used and the value written back.
        let t = Custom::from_json("X", r##"{"picture":{"file":"a.png","panel_opacity":50.5}}"##).unwrap();
        assert_eq!(t.picture.as_ref().unwrap().request(), 85);
        assert!(t.to_json().contains("50.5"));
        // A `picture` that is not an object: no picture, kept as it is, and Remove drops it.
        let mut t = Custom::from_json("X", r##"{"picture":"me.png"}"##).unwrap();
        assert!(t.picture.is_none());
        assert!(t.to_json().contains("\"me.png\""));
        t.remove_picture();
        assert!(!t.to_json().contains("me.png"));
    }

    #[test]
    fn superscript_ports_are_reserved() {
        for n in ["COM\u{b9}", "lpt\u{b3}.png", "COM9", "con.png"] {
            assert!(reserved(n), "{n}");
        }
        for n in ["COM10", "COM0", "COMX", "console"] {
            assert!(!reserved(n), "{n}");
        }
    }

    #[test]
    fn missing_fields_come_from_the_base() {
        let t = Custom::from_json("Old", r##"{"version":0,"based_on":"phosphor","palette":{"bg":"#101010"},"look":{"corner":99}}"##).unwrap();
        assert!(t.filled);
        assert_eq!(t.palette.bg, Color32::from_rgb(0x10, 0x10, 0x10));
        assert_eq!(t.palette.gold, builtin("phosphor").palette.gold);
        assert_eq!(t.palette.corner, MAX_CORNER);
        // A folder renamed by hand: the folder is the name.
        let t = Custom::from_json("Renamed", r#"{"name":"Original"}"#).unwrap();
        assert_eq!((t.name.as_str(), t.based_on), ("Renamed", "classic"));
        assert!(Custom::from_json("x", "[1]").is_err());
        assert!(Custom::from_json("x", "{").is_err());
    }

    /// Screenshot aid: `NVF_THEME_SAMPLES=<home>/themes cargo test -p nvf-launcher --lib
    /// write_sample_themes -- --ignored` writes four themes to look at with
    /// `NVF_LAUNCHER_SHOT`: hot pink, a light one, an unreadable one and one from an older format.
    #[test]
    #[ignore = "screenshot aid: writes sample themes to NVF_THEME_SAMPLES"]
    fn write_sample_themes() {
        let Some(dir) = std::env::var_os("NVF_THEME_SAMPLES").map(PathBuf::from) else { return };
        let simple = |name: &str, base: &'static str, bg: Color32, accent: Color32| {
            let mut t = Custom::new(name, base, builtin(base).palette);
            t.folder = folder_name(name);
            t.background = bg;
            t.accent = accent;
            t.palette = t.simple_palette().0;
            t
        };
        let pink = simple("Hot Pink", "classic", Color32::from_rgb(0xFF, 0x69, 0xB4), Color32::from_rgb(0x7A, 0x1F, 0xA2));
        let light = simple("Paper", "mojave", Color32::from_rgb(0xF4, 0xF1, 0xE8), Color32::from_rgb(0x1F, 0x5F, 0xA8));
        let mut flat = Custom::new("Unreadable", "phosphor", builtin("phosphor").palette);
        flat.folder = "Unreadable".into();
        flat.simple = false;
        flat.palette.text = flat.palette.bg;
        flat.palette.weak = flat.palette.bg;
        flat.passed = false;
        for t in [&pink, &light, &flat] {
            save(&dir, t).unwrap();
        }
        let old = dir.join("Older");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(FILE), r##"{"version":0,"name":"Older","based_on":"classic","palette":{"bg":"#202830"}}"##).unwrap();
    }

    #[test]
    fn scan_save_and_rename() {
        let root = std::env::temp_dir().join(format!("nvf-themes-{}", uuid::Uuid::new_v4().simple()));
        let themes = dir(&root);
        assert!(scan(&themes, true).0.is_empty());
        let mut t = Custom::new("Hot Pink", "classic", builtin("classic").palette);
        t.folder = check_name(&t.name, &[]).unwrap();
        save(&themes, &t).unwrap();
        std::fs::create_dir_all(themes.join(".staging-left")).unwrap();
        std::fs::create_dir_all(themes.join("broken")).unwrap();
        std::fs::write(themes.join("broken").join(FILE), "{").unwrap();
        std::fs::create_dir_all(themes.join("big")).unwrap();
        std::fs::write(themes.join("big").join(FILE), " ".repeat(MAX_FILE as usize + 1)).unwrap();
        let (found, notes) = scan(&themes, true);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Hot Pink");
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(!themes.join(".staging-left").exists());
        t.palette.text = Color32::WHITE;
        save(&themes, &t).unwrap();
        rename(&themes, "Hot Pink", "Pinker").unwrap();
        let (found, _) = scan(&themes, false);
        assert!(found.iter().any(|c| c.folder == "Pinker"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn heading_font_round_trips_and_bins_replaced_copy() {
        let root = std::env::temp_dir().join(format!("nvf-theme-font-{}", uuid::Uuid::new_v4().simple()));
        let dir = dir(&root);
        let mut t = Custom::new("Font Test", "classic", builtin("classic").palette);
        t.folder = check_name(&t.name, &[]).unwrap();
        let bytes = crate::fonts::tests::test_ttf_bytes();
        save_with(&dir, &mut t, None, Vec::new(), Some(NewFont { bytes: &bytes, ext: "ttf" })).unwrap();
        assert_eq!(t.font_file(), Some("heading-font.ttf"));
        assert!(t.font_copied());
        assert!(t.font_named());

        // Unknown keys inside `font` round-trip unchanged.
        let mut obj = t.font.clone().unwrap();
        obj.insert("future_key".into(), serde_json::json!(42));
        t.font = Some(obj);
        let reparsed = Custom::from_json(&t.folder, &t.to_json()).unwrap();
        assert_eq!(reparsed.font_file(), Some("heading-font.ttf"));
        assert!(reparsed.font_copied());
        assert_eq!(reparsed.font.as_ref().unwrap().get("future_key"), Some(&serde_json::json!(42)));

        // Replacing a launcher-copied font queues the old copy for deletion.
        let mut after = reparsed.clone();
        after.set_font("heading-font-2.ttf", true);
        assert_eq!(files_to_bin(&reparsed, &after), vec!["heading-font.ttf"]);

        // A hand-placed font (`copied: false`) is never deleted.
        let mut hand = Custom::new("Hand Font", "classic", builtin("classic").palette);
        hand.set_font("custom.ttf", false);
        let mut removed = hand.clone();
        removed.remove_font();
        assert!(files_to_bin(&hand, &removed).is_empty());

        // Saving over the 200 MiB theme folder cap is refused cleanly.
        let huge = NewFont { bytes: &bytes, ext: "ttf" };
        let filler = dir.join(&t.folder).join("filler.bin");
        let file = std::fs::File::create(&filler).unwrap();
        file.set_len(crate::fonts::MAX_THEME_FOLDER_BYTES).unwrap();
        drop(file);
        let err = save_with(&dir, &mut t, None, Vec::new(), Some(huge)).unwrap_err();
        assert_eq!(err, crate::fonts::FontReason::FolderFull.text());
        let _ = std::fs::remove_dir_all(&root);
    }
}
