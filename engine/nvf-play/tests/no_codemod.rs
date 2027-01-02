//! `nvf-play` stays off `fnv-codemod` and `wasmtime` (#9334): all Wasmtime/Luau Code Mod
//! bridges sit above `nvf-play` in `nvf-codemods`, so `nvf-play` compiles in parallel with
//! `fnv-codemod` and `wasmtime`. Read from the engine workspace's lock file.

use std::collections::{BTreeMap, BTreeSet};

fn packages(lock: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut name = String::new();
    let mut in_deps = false;
    for line in lock.lines() {
        let line = line.trim();
        if line == "[[package]]" {
            in_deps = false;
        } else if let Some(n) = line.strip_prefix("name = \"") {
            name = n.trim_end_matches('"').to_owned();
            out.entry(name.clone()).or_default();
        } else if line == "dependencies = [" {
            in_deps = true;
        } else if line == "]" {
            in_deps = false;
        } else if in_deps {
            let dep = line
                .trim_matches(|c| c == '"' || c == ',')
                .split(' ')
                .next()
                .unwrap_or_default();
            out.entry(name.clone()).or_default().push(dep.to_owned());
        }
    }
    out
}

fn reachable(packages: &BTreeMap<String, Vec<String>>, from: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![from.to_owned()];
    while let Some(p) = todo.pop() {
        for dep in packages.get(&p).into_iter().flatten() {
            if seen.insert(dep.clone()) {
                todo.push(dep.clone());
            }
        }
    }
    seen
}

#[test]
fn nothing_under_nvf_play_is_codemod_or_wasmtime() {
    let lock =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock")).unwrap();
    let packages = packages(&lock);
    assert!(
        packages.contains_key("nvf-play") && packages.contains_key("nvf-codemods"),
        "the lock file was not read"
    );
    let under = reachable(&packages, "nvf-play");
    assert!(
        under.contains("nvf-base") && under.contains("fnv-game") && under.contains("bevy"),
        "the dependencies were not read: {under:?}"
    );
    let forbidden: Vec<&String> = under
        .iter()
        .filter(|n| {
            matches!(
                n.as_str(),
                "nvf-codemods" | "nvforever" | "fnv-codemod" | "fnv-codemod-wit"
            ) || n.starts_with("wasmtime")
        })
        .collect();
    assert!(
        forbidden.is_empty(),
        "nvf-play depends on forbidden codemod/wasmtime crates: {forbidden:?}"
    );
    // Canary: verify the reader sees `fnv-codemod` and `wasmtime` under `nvf-codemods`.
    let codemods = reachable(&packages, "nvf-codemods");
    assert!(
        codemods.contains("fnv-codemod") && codemods.contains("nvf-play"),
        "nvf-codemods must sit above both nvf-play and fnv-codemod"
    );
}
