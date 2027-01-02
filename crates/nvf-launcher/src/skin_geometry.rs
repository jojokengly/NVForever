//! How a style's pictures are cut and laid, and how its sizes fit the window (#6949;
//! docs/design/launcher-custom-themes.md, "Phase 4") [design]. Numbers in, numbers out: nothing here draws.

use eframe::egui::epaint::MarginF32;
use eframe::egui::{pos2, vec2, Rect, Vec2};
use serde::Deserialize;

/// The keys a style's `icons` can have: the launcher's pages and links.
#[cfg(test)]
pub const ICON_KEYS: [&str; 10] = ["home", "settings", "mods", "code_mods", "game", "coop", "benchmark", "website", "github", "introduction"];

/// The least size of a page inside its margins, in points.
pub const MIN_CONTENT_HEIGHT: f32 = 300.0;
pub const MIN_CONTENT_WIDTH: f32 = 500.0;
/// The width of the launcher's side bar, in points.
pub const SIDE_BAR_WIDTH: f32 = 190.0;
/// Sizes are fitted to the window in steps of this many points, so that they do not flicker while it is dragged.
pub const SNAP_STEP: f32 = 8.0;
/// The most repeats along one way; where more would fit, this many are stretched.
pub const MAX_TILES_PER_EDGE: usize = 64;

/// How a picture fills what is between its corners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeMode {
    #[default]
    Stretch,
    /// The four edges repeat, the centre is stretched.
    Tile,
    /// The four edges and the centre repeat: a bar of any length keeps its texture's size.
    Repeat,
}

/// The corner of the page a decoration stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

/// So many of a picture's own pixels in from each side; in `skin.json` `[left, top, right, bottom]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(from = "[u32; 4]")]
pub struct Insets {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Insets {
    pub const ZERO: Insets = Insets::new(0, 0, 0, 0);

    pub const fn new(left: u32, top: u32, right: u32, bottom: u32) -> Insets {
        Insets { left, top, right, bottom }
    }
}

impl From<[u32; 4]> for Insets {
    fn from([left, top, right, bottom]: [u32; 4]) -> Insets {
        Insets::new(left, top, right, bottom)
    }
}

/// How a picture is cut so that it fits any size: its corners keep their size, its edges and its middle
/// fill what is left ([`nine_slice`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slice {
    /// The picture's size in its own pixels.
    pub size: [u32; 2],
    /// How much of each side is frame, in the same pixels.
    pub insets: Insets,
    /// How far in from each side what is on it stands, in the same pixels.
    pub text: Insets,
    /// How wide its rim is at each side, in the same pixels: inside it is a button's face, or the
    /// screen a page shows on. Where the picture does not say, `text`.
    pub face: Insets,
    /// How round the corners of that are, in the same pixels.
    pub corner: u32,
    /// The picture's pixels per point: 1 or 2.
    pub density: u8,
    pub edge: EdgeMode,
}

impl Slice {
    /// `pixels` of the picture in points.
    pub fn points(&self, pixels: u32) -> f32 {
        pixels as f32 / f32::from(self.density)
    }

    /// The picture's size in points when it is drawn as it is.
    pub fn natural(&self) -> Vec2 {
        vec2(self.points(self.size[0]), self.points(self.size[1]))
    }

    /// How far in from each side what is on it stands, in points.
    pub fn margin(&self) -> MarginF32 {
        self.sides(self.text)
    }

    /// How wide its rim is at each side, in points.
    pub fn rim(&self) -> MarginF32 {
        self.sides(self.face)
    }

    fn sides(&self, of: Insets) -> MarginF32 {
        let [left, top, right, bottom] = [of.left, of.top, of.right, of.bottom].map(|v| self.points(v));
        MarginF32 { left, right, top, bottom }
    }
}

/// The sizes a style gives the window, in points.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default)]
pub struct Metrics {
    pub top_bar_height: f32,
    pub content_margin: f32,
    pub card_margin: f32,
    pub side_bar_margin: f32,
    pub bottom_bar_height: f32,
    pub bottom_bar_padding: f32,
    pub warning_padding: f32,
    /// Where the place for the theme's dropdown ends in the top bar's picture, from the bar's left
    /// end. 0: the picture has none.
    pub theme_box_end: f32,
}

impl Default for Metrics {
    fn default() -> Metrics {
        Metrics { top_bar_height: 60.0, content_margin: 16.0, card_margin: 16.0, side_bar_margin: 12.0, bottom_bar_height: 56.0, bottom_bar_padding: 4.0, warning_padding: 0.0, theme_box_end: 0.0 }
    }
}

impl Metrics {
    /// These sizes in `window`: where its page would get less than [`MIN_CONTENT_WIDTH`] x
    /// [`MIN_CONTENT_HEIGHT`], first the top bar, then the page's margin, then the bottom bar give way.
    pub fn fit(mut self, window: Vec2) -> Metrics {
        let [w, h] = [window.x, window.y].map(|v| (v / SNAP_STEP).floor() * SNAP_STEP);
        let less = |size: f32, least: f32, short: f32| size - short.clamp(0.0, (size - least).max(0.0));
        let short = |m: &Metrics| MIN_CONTENT_HEIGHT - (h - m.top_bar_height - m.bottom_bar_height - 2.0 * m.content_margin);
        self.top_bar_height = less(self.top_bar_height, 60.0, short(&self));
        self.content_margin = less(self.content_margin, 8.0, short(&self) / 2.0);
        self.bottom_bar_height = less(self.bottom_bar_height, 48.0, short(&self));
        let narrow = MIN_CONTENT_WIDTH - (w - SIDE_BAR_WIDTH - 2.0 * self.content_margin);
        self.content_margin = less(self.content_margin, 8.0, narrow / 2.0);
        self
    }
}

/// One textured piece: where it goes in points, and what of the picture it shows (0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliceQuad {
    pub rect: Rect,
    pub uv: Rect,
}

/// `r` with across and down in each other's place when `down`, so that one piece of code serves both ways.
fn turned(r: Rect, down: bool) -> Rect {
    if down { Rect::from_min_max(pos2(r.min.y, r.min.x), pos2(r.max.y, r.max.x)) } else { r }
}

impl SliceQuad {
    fn turned(self, down: bool) -> SliceQuad {
        SliceQuad { rect: turned(self.rect, down), uv: turned(self.uv, down) }
    }

    /// What it shows from `from` to `to` of its width.
    fn part(self, from: f32, to: f32) -> SliceQuad {
        let (mut rect, mut uv) = (self.rect, self.uv);
        let at = |x: f32| self.uv.min.x + (self.uv.max.x - self.uv.min.x) * ((x - self.rect.min.x) / (self.rect.max.x - self.rect.min.x));
        (uv.min.x, uv.max.x) = (at(from), at(to));
        (rect.min.x, rect.max.x) = (from, to);
        SliceQuad { rect, uv }
    }

    /// Whether it is the middle under [`EdgeMode::Tile`]: one stretched piece, the same in a joint as below it.
    fn is_stretched(&self, edge: EdgeMode) -> bool {
        edge == EdgeMode::Tile && self.uv.min.y > 0.0 && self.uv.max.y < 1.0
    }
}

/// `[a, b]`, made smaller together where they do not fit into `room`.
fn fitted([a, b]: [f32; 2], room: f32) -> [f32; 2] {
    let k = if a + b > room { room / (a + b) } else { 1.0 };
    [a * k, b * k]
}

/// One way through a cut picture, across or down: its three runs.
struct Axis {
    /// Where they begin and end on the screen, in whole pixels.
    px: [f32; 4],
    /// The same in the picture (0 to 1).
    uv: [f32; 4],
    /// How long they are in the picture, in its pixels, as is `size`.
    span: [f32; 3],
    size: f32,
    /// The screen's pixels to one of the picture's, and to a point.
    scale: f32,
    ppp: f32,
}

impl Axis {
    /// `None`: there is nothing to draw, or the numbers are none.
    fn new(ends: [f32; 2], size: u32, sides: [u32; 2], density: u8, ppp: f32) -> Option<Axis> {
        let [start, end] = ends.map(|v| (v * ppp).round());
        let room = end - start;
        if size == 0 || !room.is_finite() || room <= 0.0 {
            return None;
        }
        let (size, scale) = (size as f32, ppp / f32::from(density));
        let [before, after] = fitted(sides.map(|v| v as f32), size);
        let corners = [before * scale, after * scale];
        if !(corners[0] + corners[1]).is_finite() {
            return None;
        }
        let [first, last] = fitted(corners, room);
        let first = (start + first).round().clamp(start, end);
        let last = (end - last).round().clamp(first, end);
        let uv = [0.0, (before / size).clamp(0.0, 1.0), ((size - after) / size).clamp(0.0, 1.0), 1.0];
        Some(Axis { px: [start, first, last, end], uv, span: [before, (size - before - after).max(0.0), after], size, scale, ppp })
    }

    /// What run `i` shows of the picture where it is `px` long on the screen: half a pixel less at a cut
    /// unless it is drawn at its own size, so that nothing from beyond the cut bleeds in.
    fn shown(&self, i: usize, px: f32) -> [f32; 2] {
        let (from, to) = (self.uv[i], self.uv[i + 1]);
        if (px - self.span[i]).abs() < 1e-3 {
            return [from, to];
        }
        let half = 0.5 / self.size;
        let inwards = |v: f32, by: f32| if v > 0.0 && v < 1.0 { (v + by).clamp(0.0, 1.0) } else { v };
        let (a, b) = (inwards(from, half), inwards(to, -half));
        if a <= b { [a, b] } else { [((from + to) * 0.5).clamp(0.0, 1.0); 2] }
    }

    /// The pieces of run `i`, one or its repeats: from and to in points, and the same in the picture.
    fn pieces(&self, i: usize, repeats: bool) -> Vec<[f32; 4]> {
        let (start, end) = (self.px[i], self.px[i + 1]);
        let (room, tile) = (end - start, self.span[i] * self.scale);
        if room <= 0.0 {
            return Vec::new();
        }
        if !repeats || !tile.is_finite() || tile <= 0.0 {
            let [a, b] = self.shown(i, room);
            return vec![[start / self.ppp, end / self.ppp, a, b]];
        }
        let count = (room / tile).ceil();
        let grown = count > MAX_TILES_PER_EDGE as f32;
        let count = if grown { MAX_TILES_PER_EDGE as f32 } else { count.max(1.0) };
        let [a, b] = self.shown(i, if grown { room / count } else { tile });
        let mut out = Vec::new();
        let mut from = start;
        for k in 1..=count as usize {
            let (k, last) = (k as f32, k == count as usize);
            let way = if grown { room * k / count } else { k * tile };
            let to = if last { end } else { (start + way).round().clamp(from, end) };
            if to > from {
                let cut = last && !grown && to - from < tile;
                out.push([from / self.ppp, to / self.ppp, a, if cut { a + (b - a) * ((to - from) / tile) } else { b }]);
                from = to;
            }
        }
        out
    }
}

/// The pieces of the picture `cut` laid over `dest`, on whole pixels of the screen, so that they meet
/// without a gap. Corners too large for `dest` get smaller together. Nothing when there is no room, or
/// a number is none.
pub fn nine_slice(dest: Rect, cut: &Slice, ppp: f32) -> Vec<SliceQuad> {
    let Insets { left, top, right, bottom } = cut.insets;
    let across = Axis::new([dest.min.x, dest.max.x], cut.size[0], [left, right], cut.density, ppp);
    let down = Axis::new([dest.min.y, dest.max.y], cut.size[1], [top, bottom], cut.density, ppp);
    let (Some(across), Some(down)) = (across, down) else { return Vec::new() };
    let mut quads = Vec::with_capacity(9);
    for (row, column) in (0..9).map(|i| (i / 3, i % 3)) {
        let repeats = match cut.edge {
            EdgeMode::Stretch => false,
            EdgeMode::Tile => (row, column) != (1, 1),
            EdgeMode::Repeat => true,
        };
        let columns = across.pieces(column, repeats && column == 1);
        for [y0, y1, v0, v1] in down.pieces(row, repeats && row == 1) {
            quads.extend(columns.iter().map(|&[x0, x1, u0, u1]| SliceQuad { rect: Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)), uv: Rect::from_min_max(pos2(u0, v0), pos2(u1, v1)) }));
        }
    }
    quads
}

/// The longest way over which the end of a run fades in, in points.
const JOINT: f32 = 64.0;

/// The end of a run of repeats that does not come out even, drawn once more over it. The last repeat is
/// cut where the corner begins, so the two do not meet; this one is laid from the corner backwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Joint {
    pub quad: SliceQuad,
    /// How solid it is where it begins and where it ends.
    pub alpha: [f32; 2],
    /// It lies at the end of a column, else at that of a row.
    pub down: bool,
}

/// The [`Joint`]s of what [`nine_slice`] draws with the same arguments: none along a way where nothing
/// repeats, the repeats come out even or are so many that they are stretched.
pub fn joints(dest: Rect, cut: &Slice, ppp: f32) -> Vec<Joint> {
    let mut out = Vec::new();
    for down in [false, true].into_iter().filter(|_| cut.edge != EdgeMode::Stretch) {
        let Insets { left, top, right, bottom } = cut.insets;
        let sides = if down { [cut.size[1], top, bottom] } else { [cut.size[0], left, right] };
        let ([size, before, after], density) = (sides.map(|v| v as f32), f32::from(cut.density));
        let mut whole = turned(dest, down);
        // In points: one repeat, and the run between the corners.
        let tile = (size - before - after) / density;
        let run = whole.width() - (before + after) / density;
        let over = run % tile;
        if tile <= 0.0 || run <= 0.0 || run / tile > MAX_TILES_PER_EDGE as f32 || over * ppp < 1.0 || (tile - over) * ppp < 1.0 {
            continue;
        }
        let end = ((whole.max.x - after / density) * ppp).round() / ppp;
        let start = end - JOINT.min(run / 2.0).min(tile);
        // Begun this much earlier, the run ends with a whole repeat.
        whole.min.x -= tile - over;
        for q in nine_slice(turned(whole, down), cut, ppp).into_iter().map(|q| q.turned(down)).filter(|q| !q.is_stretched(cut.edge)) {
            let (from, to) = (q.rect.min.x.max(start), q.rect.max.x.min(end));
            if to > from {
                let alpha = [from, to].map(|v| ((v - start) / (end - start)).clamp(0.0, 1.0));
                out.push(Joint { quad: q.part(from, to).turned(down), alpha, down });
            }
        }
    }
    out
}

/// A piece of a picture that [`crossed`] lays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crossed {
    pub quad: SliceQuad,
    /// How much of its colour shows at its corners: left and right at the top, then at the bottom.
    pub colour: [f32; 4],
    /// Whether it covers what lies below; else it only adds its colour to it.
    pub covers: bool,
}

impl Crossed {
    fn turned(self, down: bool) -> Crossed {
        let [a, b, c, d] = self.colour;
        Crossed { quad: self.quad.turned(down), colour: if down { [a, c, b, d] } else { self.colour }, ..self }
    }

    /// It as it is up to `start`, and from there to `end` ever less of it.
    fn fade_out(self, start: f32, end: f32, edge: EdgeMode) -> Vec<Crossed> {
        let (a, b) = (self.quad.rect.min.x, self.quad.rect.max.x);
        if b <= start || a >= end || self.quad.is_stretched(edge) {
            return vec![self];
        }
        let part = |from: f32, to: f32| {
            let [c, d, e, f] = self.colour;
            let [[tl, bl], [tr, br]] = [from, to].map(|v| {
                let (way, left) = ((v - a) / (b - a), 1.0 - ((v - start) / (end - start)).clamp(0.0, 1.0));
                [(c + (d - c) * way) * left, (e + (f - e) * way) * left]
            });
            Crossed { quad: self.quad.part(from, to), colour: [tl, tr, bl, br], ..self }
        };
        if start > a { vec![part(a, start), part(start, b)] } else { vec![part(a, b)] }
    }
}

/// What [`nine_slice`] and [`joints`] draw with the same arguments, for a picture whose edges are
/// see-through: where a joint fades in, the run below it fades out, so that nothing lies there twice.
/// How see-through an edge is must not change along it.
pub fn crossed(dest: Rect, cut: &Slice, ppp: f32) -> Vec<Crossed> {
    let joints = joints(dest, cut, ppp);
    let mut out: Vec<Crossed> = nine_slice(dest, cut, ppp).into_iter().map(|quad| Crossed { quad, colour: [1.0; 4], covers: true }).collect();
    for down in [false, true] {
        let own: Vec<Crossed> = joints
            .iter()
            .filter(|j| j.down == down)
            .map(|j| Crossed { quad: j.quad.turned(down), colour: [j.alpha[0], j.alpha[1], j.alpha[0], j.alpha[1]], covers: false })
            .collect();
        let ends = own.iter().map(|c| (c.quad.rect.min.x, c.quad.rect.max.x)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        if let Some((start, end)) = ends {
            out = out.into_iter().flat_map(|c| c.turned(down).fade_out(start, end, cut.edge)).map(|c| c.turned(down)).collect();
        }
        out.extend(own.into_iter().map(|c| c.turned(down)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`nine_slice`] with what makes up its cut one by one.
    fn sliced(dest: Rect, size: [u32; 2], insets: Insets, density: u8, ppp: f32, edge: EdgeMode) -> Vec<SliceQuad> {
        nine_slice(dest, &Slice { size, insets, text: Insets::ZERO, face: Insets::ZERO, corner: 0, density, edge }, ppp)
    }

    fn joined(dest: Rect, size: [u32; 2], insets: Insets, density: u8, ppp: f32, edge: EdgeMode) -> Vec<Joint> {
        joints(dest, &Slice { size, insets, text: Insets::ZERO, face: Insets::ZERO, corner: 0, density, edge }, ppp)
    }

    fn assert_quads_valid(quads: &[SliceQuad], dest: Rect, ppp: f32) {
        let x0 = (dest.min.x * ppp).round() / ppp;
        let y0 = (dest.min.y * ppp).round() / ppp;
        let x1 = (dest.max.x * ppp).round() / ppp;
        let y1 = (dest.max.y * ppp).round() / ppp;
        let expected_area = f64::from(x1 - x0) * f64::from(y1 - y0);

        let mut area_sum = 0.0_f64;
        for q in quads {
            assert!(q.rect.min.x.is_finite() && q.rect.min.y.is_finite());
            assert!(q.rect.max.x.is_finite() && q.rect.max.y.is_finite());
            assert!(q.rect.width() > 0.0 && q.rect.height() > 0.0);
            assert!(q.rect.min.x >= x0 - 1e-5 && q.rect.max.x <= x1 + 1e-5);
            assert!(q.rect.min.y >= y0 - 1e-5 && q.rect.max.y <= y1 + 1e-5);

            assert!(q.uv.min.x.is_finite() && q.uv.min.y.is_finite());
            assert!(q.uv.max.x.is_finite() && q.uv.max.y.is_finite());
            assert!(q.uv.min.x >= 0.0 && q.uv.min.x <= q.uv.max.x && q.uv.max.x <= 1.0);
            assert!(q.uv.min.y >= 0.0 && q.uv.min.y <= q.uv.max.y && q.uv.max.y <= 1.0);
            area_sum += f64::from(q.rect.width()) * f64::from(q.rect.height());
        }
        let tol = (expected_area * 1e-5).max(1e-3);
        assert!(
            (area_sum - expected_area).abs() <= tol,
            "area mismatch: sum={area_sum} expected={expected_area} dest={dest:?} ppp={ppp}"
        );
    }

    #[test]
    fn nine_slice_sweep_shared_edges_area_and_monotonic_uvs() {
        let rects = [
            Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 80.0)),
            Rect::from_min_size(pos2(13.3, 27.7), vec2(150.5, 44.2)),
            Rect::from_min_size(pos2(10.0, 10.0), vec2(20.0, 14.0)),
            Rect::from_min_size(pos2(5.25, 9.75), vec2(600.0, 320.0)),
        ];
        let inset_cases = [
            Insets::ZERO,
            Insets::new(12, 12, 12, 12),
            Insets::new(8, 16, 24, 6),
            Insets::new(40, 40, 40, 40),
            Insets::new(100, 100, 100, 100), // exceeds small dest and texture
        ];
        let ppps = [0.75_f32, 1.0, 1.25, 1.5, 2.0];
        let densities = [1_u8, 2];

        for &dest in &rects {
            for &insets in &inset_cases {
                for &density in &densities {
                    for &ppp in &ppps {
                        let quads = sliced(
                            dest,
                            [64, 64],
                            insets,
                                            density,
                            ppp,
                            EdgeMode::Stretch,
                        );
                        assert!(!quads.is_empty());
                        assert!(quads.len() <= 9);
                        assert_quads_valid(&quads, dest, ppp);

                        // Group by row (exact min.y) and verify shared horizontal edges & monotonic U.
                        let mut rows: Vec<Vec<SliceQuad>> = Vec::new();
                        for &q in &quads {
                            if let Some(row) = rows
                                .iter_mut()
                                .find(|r| r[0].rect.min.y.to_bits() == q.rect.min.y.to_bits())
                            {
                                row.push(q);
                            } else {
                                rows.push(vec![q]);
                            }
                        }

                        // Rows share exact vertical boundaries and monotonic V.
                        for pair in rows.windows(2) {
                            assert_eq!(
                                pair[0][0].rect.max.y.to_bits(),
                                pair[1][0].rect.min.y.to_bits(),
                                "adjacent rows must share exact y edge"
                            );
                            assert!(pair[0][0].uv.max.y <= pair[1][0].uv.min.y + 1e-6);
                        }

                        // Within each row, adjacent quads share exact x edge and monotonic U.
                        let x0 = (dest.min.x * ppp).round() / ppp;
                        let x1 = (dest.max.x * ppp).round() / ppp;
                        for row in &rows {
                            assert_eq!(row.first().unwrap().rect.min.x.to_bits(), x0.to_bits());
                            assert_eq!(row.last().unwrap().rect.max.x.to_bits(), x1.to_bits());
                            let width_sum: f32 = row.iter().map(|q| q.rect.width()).sum();
                            assert!((width_sum - (x1 - x0)).abs() <= 1e-4);
                            for pair in row.windows(2) {
                                assert_eq!(
                                    pair[0].rect.max.x.to_bits(),
                                    pair[1].rect.min.x.to_bits(),
                                    "adjacent quads in a row must share exact x edge"
                                );
                                assert!(pair[0].uv.max.x <= pair[1].uv.min.x + 1e-6);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn nine_slice_degenerate_inputs_empty_no_nans() {
        let bad_rects = [
            Rect::from_min_size(pos2(0.0, 0.0), vec2(0.0, 0.0)),
            Rect::from_min_size(pos2(10.0, 10.0), vec2(0.0, 50.0)),
            Rect::from_min_size(pos2(10.0, 10.0), vec2(50.0, 0.0)),
            Rect::from_min_max(pos2(50.0, 50.0), pos2(10.0, 10.0)), // inverted
            Rect::from_min_size(pos2(0.0, 0.0), vec2(0.1, 0.1)),    // rounds to 0 px at 1x
            Rect::from_min_size(pos2(f32::NAN, 0.0), vec2(100.0, 100.0)),
            Rect::from_min_size(pos2(0.0, 0.0), vec2(f32::INFINITY, 100.0)),
        ];
        for r in bad_rects {
            assert!(sliced(r, [64, 64], Insets::new(8, 8, 8, 8), 1, 1.0, EdgeMode::Stretch).is_empty());
            assert!(sliced(r, [64, 64], Insets::new(8, 8, 8, 8), 1, 1.0, EdgeMode::Tile).is_empty());
        }

        let ok = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 50.0));
        assert!(sliced(ok, [0, 64], Insets::ZERO, 1, 1.0, EdgeMode::Stretch).is_empty());
        assert!(sliced(ok, [64, 0], Insets::ZERO, 1, 1.0, EdgeMode::Stretch).is_empty());
        assert!(sliced(ok, [64, 64], Insets::ZERO, 1, 0.0, EdgeMode::Stretch).is_empty());
        assert!(sliced(ok, [64, 64], Insets::ZERO, 1, -1.0, EdgeMode::Stretch).is_empty());
        assert!(sliced(ok, [64, 64], Insets::ZERO, 1, f32::NAN, EdgeMode::Stretch).is_empty());
    }

    #[test]
    fn tile_mode_caps_at_64_and_covers_dest() {
        // Huge dest with tiny 4 px tile center -> would need > 64 tiles without growth.
        let dest = Rect::from_min_size(pos2(0.0, 0.0), vec2(2000.0, 200.0));
        let quads = sliced(
            dest,
            [12, 12],
            Insets::new(4, 4, 4, 4),
            1,
            1.0,
            EdgeMode::Tile,
        );
        // Max quads: 4 corners + 1 center + 4 edges * 64 tiles = 261
        assert!(quads.len() <= 4 + 1 + 4 * MAX_TILES_PER_EDGE);
        // Top edge row has min.y == 0.0: 2 corners + <= 64 tiles = <= 66
        let top_row_count = quads
            .iter()
            .filter(|q| q.rect.min.y.to_bits() == 0.0_f32.to_bits())
            .count();
        assert!(top_row_count <= 2 + MAX_TILES_PER_EDGE);
        assert!(top_row_count > 3, "top edge should be tiled");
        assert_quads_valid(&quads, dest, 1.0);
    }

    #[test]
    fn repeat_tiles_the_centre_too() {
        let dest = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 20.0));
        let quads_of = |edge| sliced(dest, [40, 20], Insets::new(10, 0, 10, 0), 1, 1.0, edge);
        let centre = |quads: &[SliceQuad]| {
            let mut c: Vec<Rect> = quads
                .iter()
                .map(|q| q.rect)
                .filter(|r| r.min.x >= 10.0 && r.max.x <= 90.0)
                .collect();
            c.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
            c
        };
        assert_eq!(centre(&quads_of(EdgeMode::Tile)).len(), 1, "Tile stretches the centre");

        let quads = quads_of(EdgeMode::Repeat);
        assert_quads_valid(&quads, dest, 1.0);
        let c = centre(&quads);
        assert!(c.iter().all(|r| r.width() <= 20.0), "no wider than the picture's own middle: {c:?}");
        assert_eq!((c[0].min.x, c[c.len() - 1].max.x), (10.0, 90.0));
        for pair in c.windows(2) {
            assert_eq!(pair[0].max.x.to_bits(), pair[1].min.x.to_bits(), "no gap and no overlap");
        }

        // Both ways at once, and with insets all round.
        let tall = Rect::from_min_size(pos2(3.0, 5.0), vec2(170.0, 130.0));
        let quads = sliced(tall, [40, 40], Insets::new(10, 10, 10, 10), 1, 1.5, EdgeMode::Repeat);
        assert_quads_valid(&quads, tall, 1.5);
        assert!(quads.iter().all(|q| q.rect.width() <= 20.7 && q.rect.height() <= 20.7));
    }

    /// What a horizontal or vertical run of `quads` shows at the position `at`, as a place in the
    /// picture (`down`: along the height).
    fn shown_at(quads: &[SliceQuad], across: f32, at: f32, down: bool) -> f32 {
        let p = if down { pos2(across, at) } else { pos2(at, across) };
        let q = quads.iter().find(|q| q.rect.contains(p)).unwrap_or_else(|| panic!("nothing at {p:?}"));
        if down {
            q.uv.min.y + (at - q.rect.min.y) / q.rect.height() * q.uv.height()
        } else {
            q.uv.min.x + (at - q.rect.min.x) / q.rect.width() * q.uv.width()
        }
    }

    #[test]
    fn a_cut_repeat_fades_into_one_that_ends_where_the_corner_begins() {
        // A middle of 100 in a run of 250: two and a half times.
        for (down, edge) in [(false, EdgeMode::Repeat), (false, EdgeMode::Tile), (true, EdgeMode::Repeat), (true, EdgeMode::Tile)] {
            let turn = |a: f32, b: f32| if down { vec2(b, a) } else { vec2(a, b) };
            let dest = Rect::from_min_size(pos2(7.0, 9.0), turn(280.0, 40.0));
            let size = if down { [40, 130] } else { [130, 40] };
            let insets = if down { Insets::new(10, 20, 10, 10) } else { Insets::new(20, 10, 10, 10) };
            let start = if down { dest.min.y } else { dest.min.x };
            let across = if down { dest.min.x } else { dest.min.y } + 3.0;
            let end = start + 270.0;
            let quads = sliced(dest, size, insets, 1, 1.0, edge);
            assert!((shown_at(&quads, across, end - 0.5, down) - 119.5 / 130.0).abs() > 0.2, "the run is cut in its middle");

            let fades = joined(dest, size, insets, 1, 1.0, edge);
            assert!(!fades.is_empty() && fades.iter().all(|f| f.down == down), "{fades:?}");
            let over: Vec<SliceQuad> = fades.iter().map(|f| f.quad).collect();
            // At its end it shows what stands beside the corner in the picture, and hides the cut run.
            assert!((shown_at(&over, across, end - 0.5, down) - 119.5 / 130.0).abs() < 2e-3);
            for f in &fades {
                let (from, to) = if down { (f.quad.rect.min.y, f.quad.rect.max.y) } else { (f.quad.rect.min.x, f.quad.rect.max.x) };
                assert_eq!((f.alpha, to), ([0.0, 1.0], end));
                assert!(to - from >= 24.0 && to - from <= 100.0, "{from} to {to}");
                assert!(dest.contains_rect(f.quad.rect));
                assert!(f.quad.uv.min.x >= 0.0 && f.quad.uv.max.x <= 1.0 && f.quad.uv.min.y >= 0.0 && f.quad.uv.max.y <= 1.0);
            }
            // Under Tile the middle is one stretched piece: nothing to join there.
            let middle = if down { 27.0 } else { 29.0 };
            let inside = over.iter().any(|q| q.rect.contains(if down { pos2(middle, end - 1.0) } else { pos2(end - 1.0, middle) }));
            assert_eq!(inside, edge == EdgeMode::Repeat);
        }
    }

    #[test]
    fn nothing_to_join_where_the_repeats_fit_or_nothing_repeats() {
        let run = |width: f32, edge| joined(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 20.0)), [40, 20], Insets::new(10, 0, 10, 0), 1, 1.0, edge);
        assert!(run(100.0, EdgeMode::Repeat).is_empty(), "four whole ones");
        assert!(run(95.0, EdgeMode::Stretch).is_empty());
        assert!(!run(95.0, EdgeMode::Repeat).is_empty());
        // No room between the corners, and more repeats than are drawn one by one (they are stretched).
        assert!(run(20.0, EdgeMode::Repeat).is_empty() && run(12.0, EdgeMode::Repeat).is_empty());
        assert!(run(20.0 + 20.0 * MAX_TILES_PER_EDGE as f32 + 5.0, EdgeMode::Repeat).is_empty());
        for bad in [0.0, -1.0, f32::NAN] {
            assert!(joined(Rect::from_min_size(pos2(0.0, 0.0), vec2(95.0, 20.0)), [40, 20], Insets::new(10, 0, 10, 0), 1, bad, EdgeMode::Repeat).is_empty());
        }
        assert!(joined(Rect::from_min_size(pos2(f32::NAN, 0.0), vec2(95.0, 20.0)), [40, 20], Insets::ZERO, 1, 1.0, EdgeMode::Repeat).is_empty());
        assert!(joined(Rect::from_min_size(pos2(0.0, 0.0), vec2(95.0, 20.0)), [0, 20], Insets::ZERO, 1, 1.0, EdgeMode::Repeat).is_empty());
    }

    #[test]
    fn the_introduction_has_an_icon_key() {
        assert_eq!(ICON_KEYS.len(), 10);
        assert!(ICON_KEYS.contains(&"introduction"));
    }

    #[test]
    fn nine_slice_zero_insets_keep_outer_uv_edges() {
        let dest = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 80.0));
        let quads = sliced(dest, [64, 64], Insets::ZERO, 1, 1.0, EdgeMode::Stretch);
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].uv, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
    }

    #[test]
    fn nine_slice_three_slice_zero_vertical_insets_keep_outer_v() {
        let dest = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 48.0));
        let quads = sliced(dest, [64, 32], Insets::new(8, 0, 8, 0), 1, 1.0, EdgeMode::Stretch);
        assert_eq!(quads.len(), 3);
        for q in &quads {
            assert_eq!(q.uv.min.y, 0.0);
            assert_eq!(q.uv.max.y, 1.0);
        }
        assert_eq!(quads[0].uv.min.x, 0.0);
        assert_eq!(quads[2].uv.max.x, 1.0);
    }

    #[test]
    fn nine_slice_overflowing_inputs_return_empty_without_nan() {
        let huge = Rect::from_min_max(pos2(-1e38, 0.0), pos2(1e38, 10.0));
        assert!(sliced(huge, [64, 64], Insets::new(8, 8, 8, 8), 1, 2.0, EdgeMode::Tile).is_empty());
    }

    #[test]
    fn sizes_give_way_where_the_window_is_small() {
        let most = Metrics { top_bar_height: 120.0, content_margin: 48.0, bottom_bar_height: 160.0, warning_padding: 16.0, ..Metrics::default() };
        // At 900 x 560 the page keeps its least size.
        let m = most.fit(vec2(900.0, 560.0));
        assert!(560.0 - m.top_bar_height - m.bottom_bar_height - 2.0 * m.content_margin >= MIN_CONTENT_HEIGHT);
        assert!(896.0 - SIDE_BAR_WIDTH - 2.0 * m.content_margin >= MIN_CONTENT_WIDTH);
        assert_eq!((m.top_bar_height, m.warning_padding), (60.0, 16.0));
        // Nothing moves within a step, and nothing gives way where there is room.
        assert_eq!(m, most.fit(vec2(903.9, 567.9)));
        assert_eq!(most.fit(vec2(1920.0, 1080.0)), most);
        // In a tiny window each stops at its least.
        let tiny = most.fit(vec2(300.0, 200.0));
        assert_eq!((tiny.top_bar_height, tiny.content_margin, tiny.bottom_bar_height), (60.0, 8.0, 48.0));
    }
}
