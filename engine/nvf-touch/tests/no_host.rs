//! The executable owns platform integration. Touch must build without reaching into it.
use std::path::Path;

#[test]
fn touch_has_no_host_dependency() {
    let manifest = include_str!("../Cargo.toml");
    for line in manifest.lines() {
        let declaration = line.split('#').next().unwrap();
        assert!(!declaration.contains("nvforever"), "host dependency: {line}");
    }
}

#[test]
fn touch_does_not_include_host_sources() {
    fn check(dir: &Path) {
        for entry in dir.read_dir().unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                check(&path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                assert!(!source.contains("nvforever/src"), "{}", path.display());
            }
        }
    }
    check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
}
