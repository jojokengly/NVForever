//! Diagnostic survey for #8838: visible triangle shapes whose NiMaterialProperty stores
//! alpha 0 and which have no NiAlphaProperty, by whether anything can change that alpha (a
//! controller on the material, or the file holds sequences) and by shader property type.
//!
//! cargo run --release -p fnv-nif --example zero_alpha_survey -- <schema dir> <archive.bsa or folder>...

use fnv_nif::scene::{scene_objects, Decoded};
use fnv_nif::{NifFile, Schema, Value};
use std::collections::HashMap;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let schema = Schema::load_dir(std::path::Path::new(&a[1])).unwrap();
    for arc in &a[2..] {
        let mut found: Vec<(String, Option<fnv_bsa::FileRecord>)> = Vec::new();
        let mut bsa = None;
        if std::path::Path::new(arc).is_dir() {
            let mut dirs = vec![std::path::PathBuf::from(arc)];
            while let Some(d) = dirs.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        dirs.push(p);
                    } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("nif")) {
                        found.push((p.to_string_lossy().into_owned(), None));
                    }
                }
            }
        } else {
            let archive = fnv_bsa::Archive::open(arc).unwrap();
            found.extend(archive.entries().map(|e| (e.path(), Some(e.record.clone()))).filter(|(p, _)| p.ends_with(".nif")));
            bsa = Some(archive);
        }
        let (mut files, mut shapes) = (0, 0);
        for (path, rec) in found {
            let data = match (&mut bsa, &rec) {
                (Some(archive), Some(rec)) => archive.extract(rec).ok(),
                _ => std::fs::read(&path).ok(),
            };
            let Some(data) = data else { continue };
            let Ok(file) = NifFile::parse(&data, Some(&schema)) else { continue };
            files += 1;
            let dec = Decoded::new(&file, &data, &schema);
            let objects = scene_objects(&file, &dec);
            let by_block: HashMap<usize, _> = objects.iter().map(|o| (o.block, o)).collect();
            let sequences = file.blocks.iter().filter(|b| b.type_name == "NiControllerSequence").count();
            for o in objects.iter().filter(|o| !o.is_node) {
                shapes += 1;
                let Some(s) = dec.blocks[o.block].as_ref().ok() else { continue };
                let (mut alpha, mut controlled, mut has_alpha, mut shader, mut picture) = (None, false, false, "none".to_string(), String::new());
                for &r in s.refs("properties").unwrap_or_default() {
                    let (Some(b), Some(p)) = (file.blocks.get(r as usize), dec.get(r)) else { continue };
                    match b.type_name.as_str() {
                        "NiMaterialProperty" => {
                            alpha = p.float("alpha");
                            controlled = p.block_ref("controller").is_some_and(|c| c >= 0);
                        }
                        "NiAlphaProperty" => has_alpha = true,
                        t if t.contains("Shader") || t.ends_with("ShaderProperty") => {
                            shader = t.to_string();
                            picture = p.text("file_name").map(str::to_string).unwrap_or_default();
                            if let Some(set) = p.block_ref("texture_set").and_then(|i| dec.get(i)) {
                                picture = match set.list("textures").and_then(|t| t.first()) {
                                    Some(Value::Str { text: Some(t), .. }) => t.clone(),
                                    _ => String::new(),
                                };
                            }
                        }
                        _ => {}
                    }
                }
                if alpha.is_none_or(|a| a > 0.0) || has_alpha {
                    continue;
                }
                let mut hidden = false;
                let mut cur = Some(o.block);
                for _ in 0..512 {
                    let Some(b) = cur else { break };
                    hidden |= dec.blocks[b].as_ref().ok().and_then(|s| s.int("flags")).unwrap_or(0) & 1 != 0;
                    cur = by_block.get(&b).and_then(|x| x.parent);
                }
                println!("{path}\t{}\t{shader}\tcontroller {controlled}\tsequences {sequences}\thidden {hidden}\t{picture}", s.text("name").unwrap_or("?"));
            }
        }
        eprintln!("{arc}: {files} files, {shapes} shapes");
    }
}
