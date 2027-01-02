use std::fs;
use std::path::Path;

/// Emit directory-level `cargo:rerun-if-changed` directives for every WIT schema root
/// passed to `wasmtime::component::bindgen!`. The proc-macro only records files that
/// existed during the previous compile, so watching the directories ensures adding or
/// removing a `.wit` file invalidates both Cargo and CI workspace-library caches.
const WIT_DIRS: &[&str] = &[
    "../../schemas/codemod/wit",
    "../../schemas/codemod/wit-v02",
    "../../schemas/codemod/wit-v03",
    "../../schemas/codemod/wit-v031",
    "../../schemas/codemod/wit-v04",
];

fn watch_dir_recursive(dir: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(path);
        }
    }
    subdirs.sort();
    for subdir in subdirs {
        watch_dir_recursive(&subdir);
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for rel in WIT_DIRS {
        watch_dir_recursive(Path::new(rel));
    }
}
