//! How a theme and a style go together (docs/design/launcher-custom-themes.md, "Phase 4"): both
//! go half of the way. A light theme leans to the paper and the accent of the style that is worn, a dark
//! one to Mojave amber, which the styles are made for, and the style's pictures lean to the theme.
//! Colours in, colours out; pictures in, pictures out.
//! The numbers are judged by eye on pictures of the window [design].

use crate::readable::{self, lab, rgb, Lab};
use crate::skin::{colour, Ink};
use crate::theme::{self, contrast, Field, Palette};
use crate::theme_picture::{Decoded, Range};
use eframe::egui::Color32;
use serde::Deserialize;

/// The contrast bent words keep: a little over the table's [`readable::TEXT`].
const WORDS: f32 = 5.0;

/// How far a theme goes towards the style that is worn, and the style's pictures towards the theme (0 to 1).
const WAY: f32 = 0.5;

/// What a colour of the palette is, for how it leans. A new colour has to be put into one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// What words and frames lie on.
    Surface,
    Selection,
    Accent,
    Words,
    /// A word for what is well: it leans in a dark theme only.
    Well,
    /// A word that has to be told from the others: it stays, and only gets readable.
    Mark,
    /// Words on a fill of the accent or of red, which [`fit`] picks.
    On,
}

fn group(f: Field) -> Group {
    match f {
        Field::Bg | Field::Panel | Field::Card | Field::Button | Field::ButtonHover | Field::ButtonActive | Field::Selected | Field::Line => Group::Surface,
        Field::Selection => Group::Selection,
        Field::Gold | Field::GoldHover | Field::GoldDim | Field::GoldText | Field::AccentText => Group::Accent,
        Field::Text | Field::Weak => Group::Words,
        Field::Good | Field::Winner => Group::Well,
        Field::Bad | Field::Loser | Field::Separator => Group::Mark,
        Field::OnGold | Field::OnBad => Group::On,
    }
}

/// The colours of the palette in one of `groups`.
fn of_groups(groups: &'static [Group]) -> impl Iterator<Item = Field> {
    Field::ALL.into_iter().filter(|&f| groups.contains(&group(f)))
}

/// The `"blend"` of a style.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Blend {
    #[serde(deserialize_with = "colour")]
    pub paper: Color32,
    #[serde(deserialize_with = "colour")]
    accent: Color32,
    /// Words for a light theme, for a style that has none of its own in every theme.
    pub ink: Option<Ink>,
    play: Play,
    /// How far in from the left and from the top the page's edges begin to darken, in the picture's pixels.
    shade: [f32; 2],
}

/// How Play's picture tells its face from the metal round it.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
struct Play {
    /// The face's OKLab lightness.
    light: f32,
    /// The width of the frame in pixels; without it the face is what has a strong colour.
    frame: Option<f32>,
}

impl Blend {
    /// The colours the theme `p` is drawn in while the style is worn.
    pub fn colours(&self, p: &Palette) -> Palette {
        if !theme::dark_text(p) {
            return towards_amber(p);
        }
        let t = WAY;
        let mut q = *p;
        let (bg, paper, accent) = (lab(p.bg), lab(self.paper), lab(self.accent));
        // Every surface keeps its step from the page.
        for f in of_groups(&[Group::Surface]) {
            let c = lab(p.get(f));
            q.set(f, rgb(mix(c, Lab { l: paper.l + (c.l - bg.l) * 0.9, ..paper }, t)));
        }
        q.selection = rgb(mix(lab(p.selection), Lab { l: paper.l - 0.12, a: paper.a + 0.01, b: paper.b + 0.03 }, t));
        for f in of_groups(&[Group::Accent]) {
            let c = lab(p.get(f));
            q.set(f, rgb(mix(c, Lab { l: (c.l + accent.l) / 2.0, ..accent }, t * 0.85)));
        }
        // Words turn from black to a brown ink.
        for f in of_groups(&[Group::Words]) {
            let c = lab(p.get(f));
            q.set(f, rgb(mix(c, Lab { l: c.l, a: 0.012, b: 0.028 }, t * 0.8)));
        }
        fit(&mut q, Color32::BLACK);
        q
    }
}

/// The colours of the dark theme `p`, part of the way to those of Mojave amber.
fn towards_amber(p: &Palette) -> Palette {
    let amber = theme::builtin("mojave").palette;
    if *p == amber {
        return amber;
    }
    let mut q = *p;
    let mut lean = |groups: &'static [Group], t: f32| {
        for f in of_groups(groups) {
            q.set(f, rgb(mix(lab(p.get(f)), lab(amber.get(f)), t)));
        }
    };
    lean(&[Group::Surface, Group::Selection], WAY * 0.8);
    // Less of what tells one theme from another.
    lean(&[Group::Accent, Group::Words, Group::Well], WAY * 0.62);
    fit(&mut q, Color32::WHITE);
    q
}

/// Moves what the new grounds made hard to read towards `end`, black or white.
fn fit(q: &mut Palette, end: Color32) {
    let grounds = [q.bg, q.panel, q.card, q.button, q.selected, q.button_hover, q.button_active, q.selection];
    let scanlines = q.scanlines;
    let mut fit = |f: Field, on: &[Color32], least: f32| q.set(f, readable::reach(q.get(f), end, on, least, scanlines));
    fit(Field::Text, &grounds, WORDS);
    fit(Field::Weak, &grounds[..7], WORDS);
    for f in [Field::GoldText, Field::AccentText].into_iter().chain(of_groups(&[Group::Well, Group::Mark])) {
        fit(f, &grounds[..5], WORDS);
    }
    for f in [Field::Gold, Field::GoldDim] {
        fit(f, &grounds[..3], readable::MARK);
    }
    // One ink has to read on the accent and on its hover, whose step shrinks until one does.
    let hover = lab(q.gold_hover);
    for k in (0..=10).rev() {
        q.gold_hover = rgb(mix(lab(q.gold), hover, k as f32 / 10.0));
        q.on_gold = ink_on(q.on_gold, &[q.gold, q.gold_hover]);
        if contrast(q.on_gold, q.gold).min(contrast(q.on_gold, q.gold_hover)) >= readable::TEXT {
            break;
        }
    }
    q.on_bad = ink_on(q.on_bad, &[q.bad]);
}

/// What a picture of a style is, for its colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// A frame round something on the page: metal that gets lighter with a light page.
    Frame,
    /// A bar, or a button on one: it stays as dark as it is, for its own pale words.
    Bar,
    /// The page's frame.
    Page,
    /// The landscape behind the page.
    Scene,
    /// A page's icon: all of it shines.
    Icon,
    /// A lit line round or beside something.
    Ornament,
    /// The same in a picture that was made for light themes, so it is light enough.
    LightOrnament,
    /// The button of the open page, with its light.
    OpenPage,
    /// The Play button, in the accent's colour; it gets lighter with a light page.
    Play,
    /// Drawn as it is in every theme.
    Keep,
}

/// Gives a style's pictures the colours that go with one theme.
#[derive(Debug, Clone, Copy)]
pub struct Painter {
    accent: Lab,
    /// The theme's own ground, whose hue the metal leans to.
    ground: Lab,
    play: Play,
    /// How far the pictures go towards the theme (0 to 1).
    art: f32,
    /// Whether frames get lighter, for a light page.
    light: bool,
}

/// Edges of the page that darken towards its frame, as old paper does. Drawn under the frame, not into its
/// picture: where a repeat of that picture is cut it is drawn twice, which shows in all that is see-through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shade {
    /// How far in from the left and from the top the frame ends, in its picture's pixels.
    pub start: [f32; 2],
    /// How dark it gets there (0 to 1).
    pub depth: f32,
}

impl Shade {
    /// How far the dark reaches into the page, in the picture's pixels.
    pub const REACH: f32 = 50.0;

    /// The dark at `across` and `down`, each the way from the nearer side's frame in parts of [`Self::REACH`].
    pub fn at(&self, across: f32, down: f32) -> Color32 {
        let near = |way: f32| (1.0 - way).clamp(0.0, 1.0).powi(2);
        let dark = (1.0 - (1.0 - near(across)) * (1.0 - near(down))) * self.depth;
        Color32::from_rgb(74, 44, 18).gamma_multiply(dark)
    }
}

impl Blend {
    /// What draws the style's pictures for the theme `p`; none in Mojave amber, where they stay as they are.
    pub fn painter(&self, p: &Palette) -> Option<Painter> {
        if *p == theme::builtin("mojave").palette {
            return None;
        }
        let light = theme::dark_text(p);
        let ground = lab(if light { p.bg } else { p.panel });
        Some(Painter { accent: lab(p.gold), ground, play: self.play, art: WAY, light })
    }

    /// The dark edges of the page in the theme `p`; none in a dark one.
    pub fn page_shade(&self, p: &Palette) -> Option<Shade> {
        theme::dark_text(p).then_some(Shade { start: self.shade, depth: WAY / 2.0 })
    }
}

impl Painter {
    /// Recolours `d`, and measures its colours again.
    pub fn paint(&self, role: Role, d: &mut Decoded) {
        if role == Role::Keep {
            return;
        }
        self.recolour(role, d);
        d.range = Range::of(&d.rgba);
    }

    fn recolour(&self, role: Role, d: &mut Decoded) {
        let (w, h) = (d.width.max(1) as usize, d.height as usize);
        let frame = self.play.frame.filter(|_| role == Role::Play);
        // A picture has far fewer colours than pixels: the last answer for each of some is kept.
        let mut known = vec![(0u32, [0u8; 3]); 1 << 14];
        for (i, px) in d.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = px[3] as u32;
            if a == 0 {
                continue;
            }
            let face = frame.map(|frame| {
                let (x, y) = (i % w, i / w);
                step(frame, frame + 5.0, x.min(y).min(w - 1 - x).min(h - 1 - y) as f32)
            });
            let key = u32::from_le_bytes(*px);
            let slot = (key.wrapping_mul(0x9E37_79B1) >> 18) as usize;
            if face.is_none() && known[slot].0 == key {
                px[..3].copy_from_slice(&known[slot].1);
                continue;
            }
            let own = |v: u8| ((v as u32 * 255 + a / 2) / a).min(255) as u8;
            let c = self.colour(role, lab(Color32::from_rgb(own(px[0]), own(px[1]), own(px[2]))), face);
            let new = [c.r(), c.g(), c.b()].map(|v| ((v as u32 * a + 127) / 255) as u8);
            px[..3].copy_from_slice(&new);
            known[slot] = (key, new);
        }
    }

    /// The colour for the one that is `s` in the picture. `face`: how far the pixel is Play's face, where
    /// its place says so.
    fn colour(&self, role: Role, s: Lab, face: Option<f32>) -> Color32 {
        let t = self.art;
        let c = s.a.hypot(s.b);
        // The metal: the theme's own hue, a touch of it, and daylight on what meets a light page.
        let lean = if role == Role::Scene { 0.6 } else { 0.35 } * t;
        let [ga, gb] = hue(self.ground, 0.01);
        let mut metal = Lab { l: s.l, a: s.a + (ga * c - s.a) * lean, b: s.b + (gb * c - s.b) * lean };
        if self.light && matches!(role, Role::Frame | Role::Page | Role::Icon | Role::Ornament | Role::Play) {
            metal.l += (1.0 - (1.0 - s.l) * 0.45 - s.l) * t;
        }
        // What shines, and Play: the accent.
        let warm = step(0.0, 0.03, s.b) * step(-0.05, -0.01, s.a);
        let shines = match role {
            Role::Scene | Role::Keep => 0.0,
            Role::Icon => 1.0,
            Role::Play => face.unwrap_or_else(|| step(0.05, 0.10, c)),
            Role::Ornament | Role::LightOrnament => step(0.02, 0.06, c),
            Role::OpenPage => warm * step(0.05, 0.09, c) * step(0.42, 0.6, s.l),
            Role::Frame | Role::Bar | Role::Page => warm * step(0.055, 0.095, c) * step(0.6, 0.75, s.l),
        };
        if shines == 0.0 {
            return rgb(metal);
        }
        let accent = self.accent.a.hypot(self.accent.b);
        let [ha, hb] = hue(self.accent, 0.04);
        let lit = match role {
            Role::Play => Lab { l: self.accent.l + (s.l - self.play.light) * 0.6, ..self.accent },
            Role::Icon => Lab { l: s.l, a: ha * c.max(accent * 0.7), b: hb * c.max(accent * 0.7) },
            _ => {
                let strong = c * (accent / 0.13).clamp(0.3, 1.4);
                Lab { l: s.l, a: ha * strong, b: hb * strong }
            }
        };
        rgb(mix(metal, lit, shines * t))
    }
}

/// The direction of a colour's hue: whole from the chroma `full`, and shorter towards grey, which has none.
fn hue(c: Lab, full: f32) -> [f32; 2] {
    let chroma = c.a.hypot(c.b).max(0.001);
    let k = step(0.0, full, chroma) / chroma;
    [c.a * k, c.b * k]
}

/// 0 up to `lo`, 1 from `hi`, and a soft step between.
fn step(lo: f32, hi: f32, v: f32) -> f32 {
    let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `ink`, or black or white where it does not read on all of `fills`.
fn ink_on(ink: Color32, fills: &[Color32]) -> Color32 {
    if fills.iter().all(|f| contrast(ink, *f) >= readable::TEXT) { ink } else { readable::best_ink(fills) }
}

/// The colour between `x` (at 0) and `y` (at 1).
fn mix(x: Lab, y: Lab, t: f32) -> Lab {
    let of = |x: f32, y: f32| x + (y - x) * t;
    Lab { l: of(x.l, y.l), a: of(x.a, y.a), b: of(x.b, y.b) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::custom_theme::{parse_hex, Custom};
    use serde_json::Value;

    pub(crate) const BLOCK: &str = r##"{"paper":"#D8CBA6","accent":"#8A4A16","play":{"light":0.87,"frame":3},"shade":[20,24],
        "ink":{"text":"#F6E2BC","weak":"#E2CDA4","accent":"#FFD59F","good":"#B7D98A","bad":"#FF9E6E","plate":"#1E1B12"}}"##;

    fn of(block: &str) -> Option<Blend> {
        serde_json::from_str(block).ok()
    }

    fn blend() -> Blend {
        of(BLOCK).unwrap()
    }

    /// A theme as a player makes it from two colours.
    pub(crate) fn made(base: &'static str, background: Color32, accent: Color32) -> Palette {
        let mut t = Custom::new("made", base, theme::builtin(base).palette);
        (t.background, t.accent) = (background, accent);
        t.simple_palette().0
    }

    /// Light themes: made from two colours, and two whose every colour was picked by hand.
    pub(crate) fn light_themes() -> Vec<(&'static str, Palette)> {
        let hex = |s: &str| parse_hex(s).unwrap();
        let mut all: Vec<_> = [("white", "mojave", "#FFFFFF", "#9A4A10"), ("blue white", "classic", "#E6EEF8", "#1F5FA8"), ("parchment", "mojave", "#EFE6CF", "#8A3B12")]
            .map(|(name, base, b, a)| (name, made(base, hex(b), hex(a))))
            .into();
        let picked = |rows: [&str; 5], words: [&str; 2]| {
            let mut p = theme::builtin("mojave").palette;
            let [bg, panel, card, button, held] = rows.map(hex);
            (p.bg, p.panel, p.card, p.button, p.scanlines) = (bg, panel, card, button, false);
            for f in [Field::ButtonHover, Field::ButtonActive, Field::Selected, Field::Selection, Field::Line] {
                p.set(f, held);
            }
            (p.text, p.weak, p.bad, p.good, p.winner, p.loser) = (hex(words[0]), hex(words[1]), hex("#A01818"), hex("#1F6B2A"), hex("#1F6B2A"), hex("#7A5200"));
            (p.on_gold, p.on_bad) = (Color32::WHITE, Color32::WHITE);
            p
        };
        let accents = |mut p: Palette, a: &str| {
            for f in [Field::Gold, Field::GoldHover, Field::GoldDim, Field::GoldText, Field::AccentText, Field::Separator] {
                p.set(f, hex(a));
            }
            p
        };
        all.push(("hand-picked cream", accents(picked(["#EFE6CF", "#F5EEDC", "#FAF5E8", "#E2D6B8", "#C9B98F"], ["#2A2015", "#5C4E3A"]), "#8A3B12")));
        all.push(("hand-picked white", accents(picked(["#FFFFFF", "#F6F7F9", "#FFFFFF", "#E8EBF0", "#C5CCD8"], ["#111827", "#4B5563"]), "#1D4ED8")));
        all
    }

    /// Dark themes: the built-in ones and one a player made.
    pub(crate) fn dark_themes() -> Vec<(&'static str, Palette)> {
        let mut all: Vec<_> = theme::THEMES.iter().map(|t| (t.id, t.palette)).filter(|(_, p)| !theme::dark_text(p)).collect();
        all.push(("night blue", made("classic", Color32::from_rgb(0x0B, 0x17, 0x30), Color32::from_rgb(0x58, 0xB4, 0xFF))));
        all
    }

    #[test]
    fn a_blend_is_read_whole_or_not_at_all() {
        let b = of(BLOCK).unwrap();
        assert_eq!((b.paper, b.play, b.shade), (parse_hex("#D8CBA6").unwrap(), Play { light: 0.87, frame: Some(3.0) }, [20.0, 24.0]));
        assert_eq!(b.ink.unwrap().plate, parse_hex("#1E1B12").unwrap());
        let without = |key: &str| {
            let mut v: Value = serde_json::from_str(BLOCK).unwrap();
            assert!(v.as_object_mut().unwrap().remove(key).is_some());
            of(&v.to_string())
        };
        assert_eq!(without("ink").unwrap().ink, None);
        for key in ["paper", "accent", "play", "shade"] {
            assert_eq!(without(key), None, "{key} is missing");
        }
        for (right, wrong) in [
            ("#D8CBA6", "paper"),
            ("#8A4A16", "rust"),
            (r#""light":0.87"#, r#""light":"bright""#),
            (r#""frame":3"#, r#""frame":"wide""#),
            ("[20,24]", "[20]"),
            ("#FF9E6E", "red"),
        ] {
            assert!(BLOCK.contains(right), "{right}");
            assert_eq!(of(&BLOCK.replace(right, wrong)), None, "{wrong}");
        }
        assert_eq!(of("7"), None);
    }

    #[test]
    fn a_dark_theme_goes_part_of_the_way_to_mojave_amber() {
        let (b, amber) = (blend(), theme::builtin("mojave").palette);
        assert_eq!(b.colours(&amber), amber);
        for (name, p) in dark_themes().into_iter().filter(|(name, _)| *name != "mojave") {
            let q = b.colours(&p);
            assert!(!theme::dark_text(&q), "{name} turned light");
            for (f, part) in [(Field::Bg, 0.4), (Field::Panel, 0.4), (Field::Card, 0.4), (Field::Button, 0.4), (Field::Gold, 0.31), (Field::GoldHover, 0.31)] {
                let want = rgb(mix(lab(p.get(f)), lab(amber.get(f)), part));
                assert!(readable::distance(q.get(f), want) < 0.01, "{name} {f:?}: {:?}, not {want:?}", q.get(f));
            }
            let hard: Vec<_> = readable::misses(&q).into_iter().filter(|m| m.hard).collect();
            assert!(hard.is_empty(), "{name}: {hard:?}");
            assert_eq!((q.corner, q.scanlines), (p.corner, p.scanlines), "{name}");
        }
    }

    #[test]
    fn pictures_go_half_way_in_every_theme_but_amber() {
        let b = blend();
        assert!(b.painter(&theme::builtin("mojave").palette).is_none());
        for (name, p) in dark_themes().into_iter().chain(light_themes()).filter(|(name, _)| *name != "mojave") {
            assert_eq!(b.painter(&p).map(|painter| painter.art), Some(0.5), "{name}");
            assert_eq!(b.page_shade(&p).map(|s| (s.depth, s.start)), theme::dark_text(&p).then_some((0.25, [20.0, 24.0])), "{name}");
        }
    }

    #[test]
    fn a_light_theme_takes_on_the_styles_paper_and_accent() {
        for (name, p) in light_themes() {
            let far = |q: &Palette| readable::distance(q.bg, blend().paper);
            let part = far(&blend().colours(&p)) / far(&p);
            assert!((0.33..0.67).contains(&part), "{name}: {part}");
            let hue = |c: Color32| lab(c).b.atan2(lab(c).a).to_degrees();
            let (own, bent) = (hue(p.gold), hue(blend().colours(&p).gold));
            assert!((bent - hue(blend().accent)).abs() <= (own - hue(blend().accent)).abs() + 1.0, "{name}: the accent went from {own} to {bent} degrees");
        }
    }

    /// Backgrounds and accents all round the hue circle, as light as a light theme can be and as dark.
    #[test]
    fn bent_colours_read_and_stay_light() {
        let mut all: Vec<(String, Palette)> = light_themes().into_iter().map(|(n, p)| (n.to_string(), p)).collect();
        for step in 0..=5 {
            for turn in 0..6 {
                for hue in 0..6 {
                    let at = |l: f32, chroma: f32, h: i32| {
                        let h = (h as f32 * 60.0).to_radians();
                        rgb(Lab { l, a: chroma * h.cos(), b: chroma * h.sin() })
                    };
                    let (b, a) = (at(0.6 + step as f32 * 0.08, 0.05, turn), at(0.35 + step as f32 * 0.08, 0.12, hue));
                    for base in ["mojave", "classic"] {
                        all.push((format!("{base} {b:?} {a:?}"), made(base, b, a)));
                    }
                }
            }
        }
        let mut seen = 0;
        for (name, p) in all.iter().filter(|(_, p)| theme::dark_text(p)) {
            seen += 1;
            let q = blend().colours(p);
            assert!(theme::dark_text(&q), "{name} turned dark");
            let hard: Vec<_> = readable::misses(&q).into_iter().filter(|m| m.hard).collect();
            assert!(hard.is_empty(), "{name}: {hard:?}");
            assert!(contrast(q.gold, q.bg) >= readable::MARK, "{name}: the accent is lost on the page");
        }
        assert!(seen > 300, "only {seen} light themes");
    }

    /// A picture of `side` x `side` with `middle` inside a border of `edge` pixels of `rim`, as a file
    /// decodes: premultiplied.
    fn picture(side: u32, edge: u32, rim: [u8; 4], middle: [u8; 4]) -> Decoded {
        let mut rgba = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let out = x < edge || y < edge || x >= side - edge || y >= side - edge;
                let [r, g, b, a] = if out { rim } else { middle };
                let m = |v: u8| ((v as u32 * a as u32 + 127) / 255) as u8;
                rgba.extend([m(r), m(g), m(b), a]);
            }
        }
        Decoded { width: side, height: side, range: Range::of(&rgba), rgba }
    }

    fn at(d: &Decoded, x: u32, y: u32) -> [u8; 4] {
        d.rgba[((y * d.width + x) * 4) as usize..][..4].try_into().unwrap()
    }

    fn colour(px: [u8; 4]) -> Color32 {
        let un = |v: u8| ((v as u32 * 255 + px[3] as u32 / 2) / px[3] as u32).min(255) as u8;
        Color32::from_rgb(un(px[0]), un(px[1]), un(px[2]))
    }

    fn chroma(c: Color32) -> f32 {
        lab(c).a.hypot(lab(c).b)
    }

    /// The degrees between the hues of two colours.
    fn turn(x: Color32, y: Color32) -> f32 {
        let h = |c: Color32| lab(c).b.atan2(lab(c).a).to_degrees();
        let d = (h(x) - h(y)).rem_euclid(360.0);
        d.min(360.0 - d)
    }

    const AMBER: [u8; 4] = [255, 182, 66, 255];
    const STEEL: [u8; 4] = [70, 68, 62, 255];

    #[test]
    fn a_pages_edge_gets_dark_from_its_frame_inwards() {
        let dark = blend().page_shade(&light_themes()[0].1).unwrap();
        assert_eq!((dark.at(0.0, 0.0).a(), dark.at(0.0, 9.0).a(), dark.at(1.0, 1.0).a()), (64, 64, 0));
    }

    /// Whether `c` is about half way from `from` to that colour in the accent's hue.
    fn half_way(c: Color32, from: Color32, p: &Palette) -> bool {
        let (x, c, accent) = (lab(from), lab(c), lab(p.gold));
        let strong = chroma(from) * (chroma(p.gold) / 0.13).clamp(0.3, 1.4) / chroma(p.gold);
        let (a, b) = (accent.a * strong - x.a, accent.b * strong - x.b);
        let whole = a * a + b * b;
        whole < 0.0025 || (0.35..0.65).contains(&(((c.a - x.a) * a + (c.b - x.b) * b) / whole))
    }

    #[test]
    fn what_shines_goes_half_way_to_the_accent_and_the_metal_stays() {
        for (name, p) in dark_themes().into_iter().filter(|(name, _)| *name != "mojave") {
            let painter = blend().painter(&p).unwrap();
            for role in [Role::Frame, Role::Bar, Role::Page, Role::Icon, Role::Ornament, Role::OpenPage] {
                for alpha in [255, 120] {
                    let mut d = picture(40, 6, [STEEL[0], STEEL[1], STEEL[2], alpha], [AMBER[0], AMBER[1], AMBER[2], alpha]);
                    painter.paint(role, &mut d);
                    let (metal, lamp) = (at(&d, 0, 0), at(&d, 20, 20));
                    assert!(half_way(colour(lamp), colour(AMBER), &p), "{name} {role:?}: the lamp is {:?}, the accent {:?}", colour(lamp), p.gold);
                    if role != Role::Icon {
                        let moved = readable::distance(colour(metal), colour(STEEL));
                        assert!(moved < 0.03, "{name} {role:?}: the metal moved {moved}");
                    }
                    assert_eq!((metal[3], lamp[3]), (alpha, alpha));
                    assert!(d.rgba.chunks(4).all(|c| c[..3].iter().all(|v| *v <= c[3])), "{name} {role:?}: not premultiplied");
                    assert_eq!(d.range, Range::of(&d.rgba));
                }
            }
            let mut d = picture(40, 6, STEEL, AMBER);
            painter.paint(Role::Keep, &mut d);
            assert_eq!(at(&d, 20, 20), AMBER);
        }
    }

    #[test]
    fn a_theme_without_a_hue_dims_the_lamps() {
        for accent in [Color32::from_gray(230), Color32::from_rgb(232, 230, 226)] {
            let p = made("mojave", Color32::from_gray(12), accent);
            let painter = blend().painter(&p).unwrap();
            for role in [Role::Icon, Role::Ornament, Role::OpenPage, Role::Bar, Role::Play] {
                let mut d = picture(40, 6, STEEL, AMBER);
                painter.paint(role, &mut d);
                let part = chroma(colour(at(&d, 20, 20))) / chroma(colour(AMBER));
                assert!((0.35..0.6).contains(&part), "{role:?}: {part}");
            }
        }
    }

    #[test]
    fn play_leans_to_the_accent_inside_its_frame() {
        let phosphor = theme::builtin("phosphor").palette;
        let mut d = picture(40, 0, STEEL, AMBER);
        blend().painter(&phosphor).unwrap().paint(Role::Play, &mut d);
        assert!(half_way(colour(at(&d, 20, 20)), colour(AMBER), &phosphor), "{:?}", colour(at(&d, 20, 20)));
        assert!(turn(colour(at(&d, 1, 20)), colour(AMBER)) < 25.0, "the frame is metal, whatever its colour");
        // Without a frame's width its colour tells the face.
        let mut own = blend();
        own.play.frame = None;
        let mut d = picture(40, 4, STEEL, AMBER);
        own.painter(&phosphor).unwrap().paint(Role::Play, &mut d);
        assert!(half_way(colour(at(&d, 5, 20)), colour(AMBER), &phosphor));
        assert!(readable::distance(colour(at(&d, 1, 20)), colour(STEEL)) < 0.03);
    }

    #[test]
    fn half_way_frames_get_lighter_and_bars_stay_dark() {
        let (_, white) = light_themes()[0];
        let painter = blend().painter(&white).unwrap();
        // At the edge, where Play is frame and not face.
        let light = |role: Role| {
            let mut d = picture(40, 6, STEEL, STEEL);
            painter.paint(role, &mut d);
            lab(colour(at(&d, 1, 20))).l
        };
        let was = lab(colour(STEEL)).l;
        assert!([Role::Frame, Role::Page, Role::Play].iter().all(|r| light(*r) > was + 0.1));
        for role in [Role::Bar, Role::OpenPage, Role::Scene, Role::LightOrnament] {
            assert!((light(role) - was).abs() < 0.01, "{role:?}");
        }
    }
}
