//! Verify crate layering in `engine/Cargo.lock`:
//! - `nvf-minigames` has ZERO dependency path to `nvforever`.
//! - `nvf-play` has ZERO dependency path to `nvf-minigames` (or `nvforever`).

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
fn no_host_and_no_cycle_with_nvf_play() {
    let lock =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock")).unwrap();
    let packages = packages(&lock);
    assert!(
        packages.contains_key("nvf-minigames")
            && packages.contains_key("nvf-play")
            && packages.contains_key("nvforever"),
        "the lock file was not read"
    );

    let under_minigames = reachable(&packages, "nvf-minigames");
    assert!(
        under_minigames.contains("nvf-play")
            && under_minigames.contains("nvf-base")
            && under_minigames.contains("fnv-game")
            && under_minigames.contains("bevy"),
        "nvf-minigames dependencies were not read: {under_minigames:?}"
    );
    assert!(
        !under_minigames.contains("nvforever"),
        "nvf-minigames must not depend on nvforever"
    );

    let under_play = reachable(&packages, "nvf-play");
    assert!(
        under_play.contains("nvf-base")
            && under_play.contains("fnv-game")
            && under_play.contains("bevy"),
        "nvf-play dependencies were not read: {under_play:?}"
    );
    assert!(
        !under_play.contains("nvf-minigames") && !under_play.contains("nvforever"),
        "nvf-play must not depend on nvf-minigames or nvforever"
    );

    // Canary: verify the host sits above both nvf-minigames and nvf-play.
    let under_host = reachable(&packages, "nvforever");
    assert!(
        under_host.contains("nvf-minigames") && under_host.contains("nvf-play"),
        "nvforever must depend on both nvf-minigames and nvf-play"
    );
}
