//! The references whose shapes take an outside source's colour only once a script switches them
//! on (docs/spec-notes/world.md §8): placed references that start disabled, name an emittance
//! source (REFR XEMI) and have a model with a visible shape with External Emittance
//! (BSShaderFlags bit 29), by the kind of source and of shape. It is the most the way
//! `script_draw.rs` hands on the colour can reach: whether a script ever enables one, and with a
//! fade, is not read. LIGH references are left out: they are no shapes.
//!
//! cargo run --release -p fnv-world --example dormant_emittance_survey -- <Data dir> <esm schema dir> <nif schema dir> [plugin...]
//!     Without plugins: the base game and its DLC.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_nif::scene::{scene_objects, Decoded};
use fnv_nif::NifFile;
use fnv_world::index::WorldIndex;
use fnv_world::lighting::{emittance, Emittance};
use fnv_world::placed::{base_object, placement};
use std::collections::{BTreeMap};
use std::path::Path;

const MASTERS: [&str; 10] = [
    "FalloutNV.esm", "DeadMoney.esm", "HonestHearts.esm", "OldWorldBlues.esm", "LonesomeRoad.esm",
    "GunRunnersArsenal.esm", "ClassicPack.esm", "MercenaryPack.esm", "TribalPack.esm", "CaravanPack.esm",
];

const KINDS: [&str; 4] = ["unlit", "lit", "keyed by a clip", "lit without light of its own"];

/// Visible shapes with External Emittance, by [`KINDS`].
fn driven(bytes: &[u8], schema: &fnv_nif::Schema) -> Option<[u32; 4]> {
    let file = NifFile::parse(bytes, Some(schema)).ok()?;
    let dec = Decoded::new(&file, bytes, schema);
    let kind_of = |i: i32| Some(file.blocks.get(usize::try_from(i).ok()?)?.type_name.clone());
    let mut out = [0; 4];
    for o in scene_objects(&file, &dec).iter().filter(|o| !o.is_node) {
        let Some(shape) = dec.blocks[o.block].as_ref().ok() else { continue };
        if shape.int("flags").unwrap_or(0) & 1 != 0 {
            continue;
        }
        let (mut shader, mut keyed, mut emits) = (None, false, false);
        for &r in shape.refs("properties").unwrap_or_default() {
            let Some(property) = dec.get(r) else { continue };
            let material = kind_of(r).as_deref() == Some("NiMaterialProperty");
            let black = property.floats("emissive_color").is_some_and(|e| e.iter().all(|&c| c <= 0.0));
            if material {
                emits |= !black;
            } else if dec.is_a(r as usize, "BSShaderProperty") {
                let flags = property.int("shader_flags").unwrap_or(0);
                let lit = kind_of(r).as_deref() != Some("BSShaderNoLightingProperty");
                shader = (flags & (1 << 29) != 0).then_some(lit);
                // The glow map: slot 2, but not of a face or hair shape.
                let set = property.block_ref("texture_set").and_then(|t| dec.get(t));
                emits |= flags & (1 << 10 | 1 << 18) == 0
                    && set.and_then(|t| t.list("textures")).and_then(|t| t.get(2)).is_some_and(|t| matches!(t, fnv_nif::Value::Str { text: Some(t), .. } if !t.is_empty()));
            } else {
                continue;
            }
            let mut next = property.block_ref("controller");
            for _ in 0..64 {
                let Some(c) = next.filter(|&c| c >= 0) else { break };
                let Some(block) = dec.get(c) else { break };
                keyed |= match kind_of(c).as_deref() {
                    Some("BSMaterialEmittanceMultController") => true,
                    Some("NiMaterialColorController") => {
                        block.int("target_color") == Some(3) && !(black && fnv_nif::anim::emissive_held_black(&dec, c, kind_of))
                    }
                    _ => false,
                };
                next = block.block_ref("next_controller");
            }
        }
        match shader {
            Some(_) if keyed => out[2] += 1,
            Some(true) if !emits => out[3] += 1,
            Some(lit) => out[usize::from(lit)] += 1,
            None => {}
        }
    }
    Some(out)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = Path::new(&a[1]);
    let schema = Schema::load_dir(Path::new(&a[2])).unwrap();
    let nif_schema = fnv_nif::Schema::load_dir(Path::new(&a[3])).unwrap();
    let names: Vec<&str> = if a.len() > 4 { a[4..].iter().map(String::as_str).collect() } else { MASTERS.to_vec() };
    let plugins: Vec<Plugin> = names.iter().map(|m| Plugin::open(data.join(m)).unwrap()).collect();
    let lo = LoadOrder::new(&plugins).unwrap();
    let index = WorldIndex::build(&lo, &schema);
    let vfs = fnv_vfs::Vfs::open_default(data).unwrap();

    // References by model: [a light as the source, a region].
    let mut models: BTreeMap<String, [u32; 2]> = BTreeMap::new();
    for c in index.cells.values() {
        for &rf in &c.refs {
            let Some(p) = placement(&lo, &schema, rf).filter(|p| !p.deleted() && p.initially_disabled()) else { continue };
            let (Some(b), Some(source)) = (p.base, p.emittance) else { continue };
            let Some(source) = emittance(&lo, &schema, source) else { continue };
            let Some(base) = base_object(&lo, &schema, b).filter(|o| &o.sig != b"LIGH") else { continue };
            let Some(path) = base.model_path() else { continue };
            models.entry(path.to_ascii_lowercase()).or_default()[usize::from(matches!(source, Emittance::Weather(_)))] += 1;
        }
    }
    let mut total = [(0u32, [0u32; 2]); 4];
    let (mut lines, mut unread) = (Vec::new(), 0);
    for (path, n) in &models {
        let Some(shapes) = vfs.read(path).and_then(Result::ok).and_then(|b| driven(&b, &nif_schema)) else {
            unread += 1;
            continue;
        };
        for (kind, _) in shapes.iter().enumerate().filter(|(_, &count)| count > 0) {
            total[kind].0 += 1;
            (0..2).for_each(|i| total[kind].1[i] += n[i]);
            lines.push((kind, n[0] + n[1], format!("{}: {path}: {} name a light, {} a region", KINDS[kind], n[0], n[1])));
        }
    }
    for (kind, (count, n)) in total.iter().enumerate() {
        println!("{}: {count} models, {} references that start disabled: {} name a light, {} a region", KINDS[kind], n[0] + n[1], n[0], n[1]);
    }
    println!("models not read: {unread}");
    lines.sort_by_key(|l| (l.0, std::cmp::Reverse(l.1)));
    for (.., l) in lines {
        println!("{l}");
    }
}
