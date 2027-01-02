//! Check `engine/Cargo.lock` dependency boundaries:
//! 1. `nvf-play-photo` has ZERO dependency path to `nvforever` (normal or dev).
//! 2. `nvf-play` has ZERO dependency path to `nvf-play-photo` (normal or dev).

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
fn no_host_and_no_reverse_play_dep() {
    let lock =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock")).unwrap();
    let packages = packages(&lock);
    assert!(
        packages.contains_key("nvf-play-photo")
            && packages.contains_key("nvf-play")
            && packages.contains_key("nvforever"),
        "expected workspace members in engine/Cargo.lock"
    );

    let under_photo = reachable(&packages, "nvf-play-photo");
    assert!(
        under_photo.contains("nvf-play") && under_photo.contains("bevy"),
        "nvf-play-photo dependencies were not read: {under_photo:?}"
    );
    assert!(
        !under_photo.contains("nvforever"),
        "nvf-play-photo must not depend on nvforever: {under_photo:?}"
    );

    let under_play = reachable(&packages, "nvf-play");
    assert!(
        under_play.contains("nvf-base") && under_play.contains("bevy"),
        "nvf-play dependencies were not read: {under_play:?}"
    );
    assert!(
        !under_play.contains("nvf-play-photo"),
        "nvf-play must not depend on nvf-play-photo: {under_play:?}"
    );
    assert!(
        !under_play.contains("nvforever"),
        "nvf-play must not depend on nvforever: {under_play:?}"
    );
}
