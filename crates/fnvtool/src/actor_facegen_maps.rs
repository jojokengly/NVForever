//! `fnvtool actor facegen-maps` (fnv.actor.facegen_maps/1, docs/spec-notes/actors.md §4.5):
//! the FaceGen colour offsets this project computes from an NPC's and its race's FGTS and
//! the `.egt` files, against the ready-made colour maps the game ships per NPC
//! (`textures\characters\facemods\` and `bodymods\`). For each count of modes added
//! (0 to all) the mean error over all maps, and per mode the share of it the maps hold (1:
//! added as computed, 0: absent). Numbers only: no picture of a map is written.

use fnv_actor::facegen::{add_coefficients, Egt};
use fnv_actor::records::{Npc, Race};
use fnv_actor::ActorForms;
use fnv_dds::Dds;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// A map's value for an offset of `o` colour units is `ZERO + o / 2` [observed: the fit
/// this command reports, actors.md §4.5].
const ZERO: f64 = 127.5;
const UNITS_PER_STEP: f64 = 2.0;

/// The body maps' side in texels, where the body `.egt` files' is 32 [observed: every
/// one].
const BODY_MAP_SIDE: usize = 8;

/// RACE body part "Upper Body Texture" and head part "Head" (their INDX).
const BODY_TEXTURE: u32 = 3;
const HEAD: u32 = 0;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Face,
    Body,
}

/// The `.egt` (archive path) that `kind` of map is made from, for a race and sex.
fn egt_path(race: &Race, female: bool, kind: Kind) -> Option<String> {
    let (parts, index) = match kind {
        Kind::Face => (&race.head, HEAD),
        Kind::Body => (&race.body, BODY_TEXTURE),
    };
    let model = parts[usize::from(female)].iter().find(|p| p.index == index)?.model.as_deref()?;
    let path = fnv_actor::resolve::mesh_path(model);
    Some(match path.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.egt"),
        None => path,
    })
}

/// Where the game keeps an NPC's map: a folder per plugin, the file named by the FormID
/// within the plugin [observed: the archives' file names].
fn map_path(npc: &Npc, plugin: &str, kind: Kind) -> String {
    let (plugin, id) = (plugin.to_ascii_lowercase(), npc.id.0 & 0x00FF_FFFF);
    match kind {
        Kind::Face => format!("textures\\characters\\facemods\\{plugin}\\{id:08x}_0.dds"),
        Kind::Body => format!("textures\\characters\\bodymods\\{plugin}\\{id:08x}modbody{}.dds", if npc.female { "female" } else { "male" }),
    }
}

/// Every `stride`-th texel each way of an `.egt`'s modes, scaled: per mode the red, green
/// and blue values one after the other.
struct Basis {
    rows: usize,
    columns: usize,
    modes: Vec<Vec<f32>>,
    /// The modes' products with each other.
    gram: Vec<Vec<f64>>,
}

fn picks(rows: usize, columns: usize, stride: usize) -> impl Iterator<Item = (usize, usize)> {
    let start = move |n: usize| if n > stride { stride / 2 } else { 0 };
    (start(rows)..rows).step_by(stride).flat_map(move |y| (start(columns)..columns).step_by(stride).map(move |x| (y, x)))
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter().zip(b).map(|(x, y)| f64::from(*x) * f64::from(*y)).sum()
}

/// The file with every mode's image averaged down to `side` texels a side (as it is when
/// that does not divide it evenly).
fn shrunk(egt: Egt, side: usize) -> Egt {
    if !egt.rows.is_multiple_of(side) || !egt.columns.is_multiple_of(side) {
        return egt;
    }
    let (sy, sx) = (egt.rows / side, egt.columns / side);
    let mean = |c: &Vec<i8>| -> Vec<i8> {
        (0..side * side)
            .map(|i| {
                let sum: f32 = (0..sy * sx).map(|j| f32::from(c[(i / side * sy + j / sx) * egt.columns + i % side * sx + j % sx])).sum();
                (sum / (sy * sx) as f32).round() as i8
            })
            .collect()
    };
    let modes = egt.modes.iter().map(|(scale, img)| (*scale, [mean(&img[0]), mean(&img[1]), mean(&img[2])])).collect();
    Egt { rows: side, columns: side, modes, ..egt }
}

impl Basis {
    fn new(egt: &Egt, stride: usize) -> Basis {
        let modes: Vec<Vec<f32>> = egt.modes[..egt.symmetric]
            .iter()
            .map(|(scale, img)| img.iter().flat_map(|c| picks(egt.rows, egt.columns, stride).map(move |(y, x)| scale * f32::from(c[y * egt.columns + x]))).collect())
            .collect();
        let gram = modes.par_iter().map(|a| modes.iter().map(|b| dot(a, b)).collect()).collect();
        Basis { rows: egt.rows, columns: egt.columns, modes, gram }
    }
}

/// A map's offsets at a basis's texels (the `.egt`'s first row is the map's last), or why
/// it cannot be compared.
fn map_offsets(dds: &[u8], b: &Basis, stride: usize) -> Result<Vec<f32>, String> {
    let d = Dds::parse(dds).map_err(|e| e.to_string())?;
    let (w, h) = (d.header.width as usize, d.header.height as usize);
    if !w.is_multiple_of(b.columns) || !h.is_multiple_of(b.rows) {
        return Err(format!("map {w}x{h}, modes {}x{}", b.columns, b.rows));
    }
    let top = d.levels.first().and_then(|f| f.first()).ok_or("no level")?;
    let px = if d.format.block_bytes().is_some() {
        fnv_dds::decode_blocks(d.format, d.header.width, d.header.height, top)
    } else {
        fnv_dds::to_rgba8(d.format, top)
    }
    .ok_or_else(|| format!("format {} not decoded", d.format.name()))?;
    let (sx, sy) = (w / b.columns, h / b.rows);
    Ok((0..3)
        .flat_map(|k| {
            let px = &px;
            picks(b.rows, b.columns, stride).map(move |(y, x)| {
                // The mean of the map's texels over the mode's one.
                let mut sum = 0.0;
                for j in 0..sy {
                    for i in 0..sx {
                        sum += f64::from(px[((h - 1 - (y * sy + j)) * w + x * sx + i) * 4 + k]);
                    }
                }
                ((sum / (sx * sy) as f64 - ZERO) * UNITS_PER_STEP) as f32
            })
        })
        .collect())
}

/// One map compared: the mean error (map steps) with the first n modes added, n = 0…all,
/// and its part of the equations for the shares.
struct Fit {
    errors: Vec<f64>,
    products: Vec<Vec<f64>>,
    target: Vec<f64>,
}

fn fit(b: &Basis, weights: &[f64], map: &[f32]) -> Fit {
    let mut left = map.to_vec();
    let mean = |v: &[f32]| v.iter().map(|x| f64::from(x.abs())).sum::<f64>() / v.len().max(1) as f64 / UNITS_PER_STEP;
    let w = |m: usize| weights.get(m).copied().unwrap_or(0.0);
    let mut errors = vec![mean(&left)];
    for (m, mode) in b.modes.iter().enumerate() {
        let k = w(m) as f32;
        left.iter_mut().zip(mode).for_each(|(l, v)| *l -= k * v);
        errors.push(mean(&left));
    }
    let n = b.modes.len();
    Fit {
        errors,
        products: (0..n).map(|i| (0..n).map(|j| w(i) * w(j) * b.gram[i][j]).collect()).collect(),
        target: (0..n).map(|i| w(i) * dot(&b.modes[i], map)).collect(),
    }
}

/// Solve a symmetric system by elimination with pivoting; an unknown nothing determines
/// comes out as `None`.
fn solve(mut a: Vec<Vec<f64>>, mut t: Vec<f64>) -> Vec<Option<f64>> {
    let n = t.len();
    let floor = a.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs())) * 1e-12;
    let mut pivot_row = vec![None; n];
    let mut row = 0;
    for (c, slot) in pivot_row.iter_mut().enumerate() {
        let Some(p) = (row..n).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs())).filter(|&p| a[p][c].abs() > floor) else { continue };
        a.swap(row, p);
        t.swap(row, p);
        let (pivot, tp) = (a[row].clone(), t[row]);
        for r in (0..n).filter(|&r| r != row) {
            let k = a[r][c] / pivot[c];
            if k != 0.0 {
                a[r].iter_mut().zip(&pivot).for_each(|(x, y)| *x -= k * y);
                t[r] -= k * tp;
            }
        }
        *slot = Some(row);
        row += 1;
    }
    pivot_row.iter().enumerate().map(|(c, r)| r.map(|r| t[r] / a[r][c])).collect()
}

fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// `plugins`: the load order's names; `used`: the modes the game code adds
/// ([`fnv_actor::facegen::TEXTURE_MODES`]); `per_npc`: a row for every map.
pub fn report(forms: &ActorForms, plugins: &[String], read: impl Fn(&str) -> Option<Vec<u8>> + Sync, kind: Kind, stride: usize, per_npc: bool) -> Value {
    let stride = stride.max(1);
    let used = fnv_actor::facegen::TEXTURE_MODES;
    let mut work = Vec::new();
    for npc in forms.npcs.values() {
        let Some(race) = npc.race.and_then(|r| forms.races.get(&r)) else { continue };
        let Some(own) = npc.facegen.as_ref().filter(|f| !f.fgts.is_empty()) else { continue };
        let (Some(egt), Some(plugin)) = (egt_path(race, npc.female, kind), plugins.get(usize::from(npc.id.plugin_index()))) else { continue };
        let weights = match &race.facegen[usize::from(npc.female)] {
            Some(r) => add_coefficients(&own.fgts, &r.fgts),
            None => own.fgts.clone(),
        };
        work.push((npc, race, egt.to_ascii_lowercase(), map_path(npc, plugin, kind), weights));
    }
    let mut bases: BTreeMap<&str, Option<Basis>> = BTreeMap::new();
    for (_, _, egt, _, _) in &work {
        bases.entry(egt).or_insert_with(|| {
            let egt = Egt::parse(&read(egt)?).ok()?;
            Some(Basis::new(&if kind == Kind::Body { shrunk(egt, BODY_MAP_SIDE) } else { egt }, stride))
        });
    }
    let done: Vec<(usize, Result<Fit, String>)> = work
        .par_iter()
        .enumerate()
        .filter_map(|(i, (_, _, egt, map, weights))| {
            let bytes = read(map)?;
            let r = match &bases[egt.as_str()] {
                Some(b) => map_offsets(&bytes, b, stride).map(|m| fit(b, weights, &m)),
                None => Err(format!("{egt} not read")),
            };
            Some((i, r))
        })
        .collect();
    let no_map = work.len() - done.len();

    let modes = done.iter().filter_map(|(_, r)| r.as_ref().ok()).map(|f| f.target.len()).max().unwrap_or(0);
    let (mut sums, mut worst, mut best) = (vec![0.0; modes + 1], vec![0.0f64; modes + 1], vec![0usize; modes + 1]);
    let (mut a, mut t) = (vec![vec![0.0; modes]; modes], vec![0.0; modes]);
    let (mut rows, mut refused, mut n) = (Vec::new(), Vec::new(), 0usize);
    for (i, r) in &done {
        let (npc, race, egt, _, _) = &work[*i];
        let name = json!({ "id": npc.id.to_string(), "edid": npc.edid, "race": race.edid, "egt": egt });
        let f = match r {
            Ok(f) if f.target.len() == modes => f,
            Ok(f) => {
                refused.push(json!({ "npc": name, "why": format!("{} modes", f.target.len()) }));
                continue;
            }
            Err(e) => {
                refused.push(json!({ "npc": name, "why": e }));
                continue;
            }
        };
        n += 1;
        for (k, e) in f.errors.iter().enumerate() {
            sums[k] += e;
            worst[k] = worst[k].max(*e);
        }
        let own_best = (0..=modes).min_by(|&x, &y| f.errors[x].total_cmp(&f.errors[y])).unwrap_or(0);
        best[own_best] += 1;
        for x in 0..modes {
            t[x] += f.target[x];
            for y in 0..modes {
                a[x][y] += f.products[x][y];
            }
        }
        rows.push((f.errors[used.min(modes)], json!({ "npc": name, "error_used": round(f.errors[used.min(modes)]), "error_all": round(f.errors[modes]), "best": own_best })));
    }
    rows.sort_by(|x, y| y.0.total_cmp(&x.0));
    let cuts: Vec<Value> = (0..=modes)
        .map(|k| json!({ "modes": k, "mean": round(sums[k] / n.max(1) as f64), "worst": round(worst[k]), "best_for": best[k] }))
        .collect();
    let shares: Vec<Value> = solve(a, t).into_iter().map(|s| json!(s.map(round))).collect();
    let rows: Vec<Value> = rows.into_iter().map(|r| r.1).take(if per_npc { usize::MAX } else { 20 }).collect();
    json!({
        "schema": "fnv.actor.facegen_maps/1",
        "kind": if kind == Kind::Face { "face" } else { "body" },
        "load_order": plugins,
        "maps": n, "npcs_without_map": no_map, "refused": refused,
        "modes_used": used,
        "by_modes_added": cuts,
        "share_per_mode": shares,
        "worst_first": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn egt() -> Egt {
        let image = |s: i32| std::array::from_fn(|k| (0..16).map(|i| ((i * 37 + s * 53 + k as i32 * 19) % 101 - 50) as i8).collect());
        Egt { rows: 4, columns: 4, symmetric: 3, asymmetric: 0, basis_version: 0, modes: vec![(0.5, image(1)), (0.25, image(5)), (1.0, image(2))] }
    }

    /// A map made of the first two of three modes fits best with two, and the third's
    /// share comes out as 0.
    #[test]
    fn the_modes_a_map_holds_are_found() {
        let b = Basis::new(&egt(), 1);
        let (mut a, mut t) = (vec![vec![0.0; 3]; 3], vec![0.0; 3]);
        for w in [[1.0, -2.0, 0.5], [0.3, 1.0, -1.5], [-1.0, 0.2, 2.0]] {
            let map: Vec<f32> = (0..48).map(|i| w[0] as f32 * b.modes[0][i] + w[1] as f32 * b.modes[1][i]).collect();
            let f = fit(&b, &w, &map);
            assert!(f.errors[2] < 1e-4 && f.errors[1] > 0.1 && f.errors[3] > 0.1, "{:?}", f.errors);
            for x in 0..3 {
                t[x] += f.target[x];
                for y in 0..3 {
                    a[x][y] += f.products[x][y];
                }
            }
        }
        let s: Vec<f64> = solve(a, t).into_iter().map(Option::unwrap).collect();
        assert!((s[0] - 1.0).abs() < 1e-4 && (s[1] - 1.0).abs() < 1e-4 && s[2].abs() < 1e-4, "{s:?}");
    }

    #[test]
    fn a_mode_is_averaged_down_to_a_smaller_map() {
        let mut image = vec![0i8; 16];
        image[..2].copy_from_slice(&[8, 4]);
        image[4..6].copy_from_slice(&[4, 8]);
        image[15] = -4;
        let e = shrunk(Egt { modes: vec![(0.5, [image.clone(), image.clone(), image])], symmetric: 1, ..egt() }, 2);
        assert_eq!((e.rows, e.columns, &e.modes[0].1[0]), (2, 2, &vec![6, 0, 0, -1]));
        assert_eq!(shrunk(e.clone(), 3), e);
    }

    #[test]
    fn an_unknown_nothing_determines_is_left_open() {
        assert_eq!(solve(vec![vec![2.0, 0.0], vec![0.0, 0.0]], vec![4.0, 0.0]), vec![Some(2.0), None]);
    }
}
