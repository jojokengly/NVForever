//! Check normal and development dependencies, including transitive paths.
#[test]
fn no_host() {
    let output = std::process::Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "tree",
            "--locked",
            "--offline",
            "-p",
            "nvf-platform",
            "--prefix",
            "none",
        ])
        .output()
        .expect("run cargo tree");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let tree = String::from_utf8(output.stdout).unwrap();
    assert!(tree.starts_with("nvf-platform "));
    assert!(
        !tree.lines().any(|line| line.starts_with("nvforever ")),
        "{tree}"
    );
}
