use super::*;
use crate::codemods::needs::switched_on;
use std::io::Cursor;
use zip::write::SimpleFileOptions;

struct Home(EngineHome);

impl Home {
    fn new() -> Self {
        let home = EngineHome::new(
            std::env::temp_dir().join(format!("nvf-codemods-test-{}", uuid::Uuid::new_v4())),
        );
        fs::create_dir(&home.root).unwrap();
        Self(home)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0.root);
    }
}

impl Home {
    fn switches(&self) -> PathBuf {
        self.0.root.join(SWITCHES)
    }

    fn switch(&self, id: &str) -> Option<String> {
        ini_get(&fs::read_to_string(self.switches()).unwrap(), "CodeMods", id)
    }
}

fn fixture_toml(version: &str) -> String {
    format!(
        r#"id = "test-mod"
name = "Test Mod"
api = "0.1"
version = "{version}"
component = "mod.wasm"
function-prefix = "Test_"
description = "Fixture"
license = "MIT"
authors = ["Test Author"]
permissions = ["visual.bones"]
[load]
requires = [{{id = "missing-mod", version = ">=1.0"}}]
after = ["not-required"]
plugins = ["Required.esp"]
"#
    )
}

#[test]
fn settings_discovery_needs_a_package_manifest() {
    let home = Home::new();
    let root = home.0.root.join("codemods");
    assert!(!contains_package_manifest(&root));
    let package = root.join("test-mod");
    fs::create_dir_all(&package).unwrap();
    assert!(!contains_package_manifest(&root));
    fs::write(package.join("codemod.toml"), fixture_toml("1.0")).unwrap();
    assert!(contains_package_manifest(&root));
}

const WASM: &[u8] = b"\0asm\x0d\0\x01\0";

fn zip(write: impl FnOnce(&mut zip::ZipWriter<Cursor<Vec<u8>>>)) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    write(&mut archive);
    archive.finish().unwrap().into_inner()
}

fn fixture_zip(toml: &str) -> Vec<u8> {
    zip_with_component(toml, "mod.wasm", SimpleFileOptions::default(), |archive| {
        archive.write_all(WASM).unwrap();
    })
}

fn zip_with_component(
    toml: &str,
    name: &str,
    options: SimpleFileOptions,
    write_component: impl FnOnce(&mut zip::ZipWriter<Cursor<Vec<u8>>>),
) -> Vec<u8> {
    zip(|archive| {
        archive
            .start_file("codemod.toml", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(toml.as_bytes()).unwrap();
        archive.start_file(name, options).unwrap();
        write_component(archive);
    })
}

fn fixture_release(repo: &Repo, toml: &str, bytes: &[u8]) -> (Release, String) {
    let manifest: Manifest = fnv_util::parse_toml(toml).unwrap();
    let sha256 = format!("{:x}", Sha256::digest(bytes));
    let tag = format!("v{}", manifest.info.version);
    let asset = "test-mod.zip";
    let download_url = repo.asset(&tag, asset);
    let sums = format!("{sha256}  {asset}\n");
    let requires = manifest.requires();
    (
        Release {
            info: manifest.info,
            requires,
            after: manifest.load.after,
            plugins: manifest.load.plugins,
            tier: Tier::Visual,
            tag,
            download_url,
            sha256,
            size_bytes: bytes.len() as u64,
            expanded_bytes: None,
            parts: Vec::new(),
            changelog: "Fixture release".into(),
        },
        sums,
    )
}

#[test]
fn registry_persists_repositories_and_trust_is_bound_to_the_stock_name() {
    let home = Home::new();
    let stock = sources(&home.0).unwrap().pop().unwrap();
    assert_eq!(stock.0, OFFICIAL);
    assert_eq!(stock.trust(), SourceTrust::OfficialVerified);
    assert!(stock.verified());
    assert!(remove_repo(&home.0, &stock).is_err());
    assert!(add_repo(&home.0, Repo(OFFICIAL.to_ascii_lowercase())).is_err());

    let third_party = Repo::try_from("Other/Catalog".to_string()).unwrap();
    assert_eq!(third_party.trust(), SourceTrust::ThirdParty);
    assert!(!third_party.verified());
    add_repo(&home.0, third_party.clone()).unwrap();
    assert_eq!(sources(&home.0).unwrap(), [stock, third_party.clone()]);
    assert!(add_repo(&home.0, Repo("other/catalog".into())).is_err());
    remove_repo(&home.0, &third_party).unwrap();
    assert_eq!(sources(&home.0).unwrap().len(), 1);
}

#[test]
fn install_update_pin_rollback_uninstall_only_touches_home_packages() {
    let home = Home::new();
    let game = home.0.root.join("fake-original").join("Data");
    let manual = game.join("NVForever/CodeMods/test-mod");
    fs::create_dir_all(&manual).unwrap();
    fs::write(manual.join("codemod.toml"), fixture_toml("0.9.0")).unwrap();
    fs::create_dir(home.0.saves()).unwrap();
    let save = home.0.saves().join("fixture.nvsave");
    fs::write(&save, b"code-mod storage").unwrap();
    fs::write(
        home.0.config_file(),
        "[Other]\r\nKeep=1\r\n[CodeMods]\r\nEnabled=1\r\n",
    )
    .unwrap();
    let settings = fs::read(home.0.config_file()).unwrap();
    let on = "[other-mod]\nspeed=2\n[CodeMods]\nother-mod=1\ntest-mod=1\n[CodeModPermissions]\ntest-mod=visual.bones\n";
    fs::write(home.switches(), on).unwrap();

    let repo = Repo("Community/CodeMods".into());
    let id = "test-mod";
    let target = home.0.root.join("codemods").join(id);
    let make = |version| {
        let toml = fixture_toml(version);
        let bytes = fixture_zip(&toml);
        let (release, sums) = fixture_release(&repo, &toml, &bytes);
        (release, sums, bytes)
    };
    let (old, old_sums, old_bytes) = make("1.0.0");
    let (new, new_sums, new_bytes) = make("2.0.0");
    let apply = |release, previous, pin, sums: &str, bytes: &[u8]| {
        install_bytes(
            &home.0,
            &repo,
            id,
            release,
            previous,
            pin,
            &[],
            sums.as_bytes(),
            bytes,
        )
    };

    apply(&old, None, false, &old_sums, &old_bytes).unwrap();
    assert_eq!(home.switch(id).as_deref(), Some("0"));
    assert_eq!(home.switch("other-mod").as_deref(), Some("1"));
    let ini = fs::read_to_string(home.switches()).unwrap();
    assert_eq!(ini_get(&ini, "other-mod", "speed").as_deref(), Some("2"));
    let one = receipt(&target).unwrap().unwrap();
    assert_eq!(one.version, "1.0.0");
    fs::write(home.switches(), on).unwrap();
    // What needs it goes off in the same write.
    install_bytes(
        &home.0,
        &repo,
        id,
        &new,
        Some(&one),
        false,
        &["other-mod".to_string()],
        new_sums.as_bytes(),
        &new_bytes,
    )
    .unwrap();
    assert_eq!(home.switch(id).as_deref(), Some("0"));
    assert_eq!(home.switch("other-mod").as_deref(), Some("0"));
    let two = receipt(&target).unwrap().unwrap();
    assert_eq!(two.version, "2.0.0");
    assert!(apply(&old, Some(&one), true, &old_sums, &old_bytes).is_err());

    set_pin(&home.0, id, &two, true).unwrap();
    let two_pinned = receipt(&target).unwrap().unwrap();
    assert!(two_pinned.pinned);
    assert!(apply(&new, Some(&two_pinned), false, &new_sums, &new_bytes).is_err());
    apply(&old, Some(&two_pinned), true, &old_sums, &old_bytes).unwrap();
    let old_pinned = receipt(&target).unwrap().unwrap();
    assert_eq!(old_pinned.version, "1.0.0");
    assert!(old_pinned.pinned);
    set_pin(&home.0, id, &old_pinned, false).unwrap();

    fs::write(home.switches(), on).unwrap();
    uninstall(&home.0, id, &one).unwrap();
    assert!(!target.exists());
    assert_eq!(home.switch(id).as_deref(), Some("0"));
    assert_eq!(fs::read(home.0.config_file()).unwrap(), settings);
    assert_eq!(fs::read(&save).unwrap(), b"code-mod storage");
    assert_eq!(
        fs::read_to_string(manual.join("codemod.toml")).unwrap(),
        fixture_toml("0.9.0")
    );
}

#[test]
fn refuses_checksum_size_manifest_and_api_mismatches_before_installing() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0");
    let bytes = fixture_zip(&toml);
    let (release, sums) = fixture_release(&repo, &toml, &bytes);
    let apply = |release: &Release, sums: &str, bytes: &[u8]| {
        install_bytes(
            &home.0,
            &repo,
            "test-mod",
            release,
            None,
            false,
            &[],
            sums.as_bytes(),
            bytes,
        )
    };
    let mut tampered_bytes = bytes.clone();
    tampered_bytes[0] ^= 1;
    assert!(apply(&release, &sums, &tampered_bytes)
        .unwrap_err()
        .contains("SHA-256"));
    assert!(apply(&release, &sums, b"wrong length")
        .unwrap_err()
        .contains("size"));
    let wrong_sums = format!("{}  test-mod.zip\n", "a".repeat(64));
    assert!(apply(&release, &wrong_sums, &bytes)
        .unwrap_err()
        .contains("does not agree"));
    let mut wrong = release.clone();
    wrong.info.api = "0.99".into();
    assert!(apply(&wrong, &sums, &bytes)
        .unwrap_err()
        .contains("code-mod API 0.99"));
    wrong.info.api = release.info.api.clone();
    wrong.info.permissions.insert("time.travel".into());
    assert!(apply(&wrong, &sums, &bytes)
        .unwrap_err()
        .contains("time.travel"));
    wrong.info.permissions.clear();
    assert!(apply(&wrong, &sums, &bytes)
        .unwrap_err()
        .contains("manifest does not match"));
    assert!(!home.switches().exists());
    assert!(!home.0.root.join("codemods/test-mod").exists());

    let unknown = toml.replace("[load]", "unexpected = true\n[load]");
    assert!(fnv_util::parse_toml::<Manifest>(&unknown).is_err());
}

#[test]
fn refuses_ambiguous_ini_cross_source_and_unmanaged_directory() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0");
    let bytes = fixture_zip(&toml);
    let (release, sums) = fixture_release(&repo, &toml, &bytes);
    let id = "test-mod";
    let install = || {
        install_bytes(
            &home.0,
            &repo,
            id,
            &release,
            None,
            false,
            &[],
            sums.as_bytes(),
            &bytes,
        )
    };
    fs::write(
        home.switches(),
        "[CodeMods]\nTest-Mod=1\n[CODEMODS]\ntest-mod=1\n",
    )
    .unwrap();
    assert!(install().unwrap_err().contains("duplicate"));
    fs::write(home.switches(), "").unwrap();

    let target = home.0.root.join("codemods").join(id);
    fs::create_dir_all(&target).unwrap();
    assert!(install().unwrap_err().contains("outside the browser"));
    store_receipt(
        &target,
        &Receipt {
            repo: Repo("Other/Repo".into()),
            version: "1.0.0".into(),
            pinned: false,
            sha256: None,
        },
    )
    .unwrap();
    assert!(install().unwrap_err().contains("different source"));
    assert!(fs::read_to_string(home.switches()).unwrap().is_empty());
}

#[test]
fn detects_missing_inactive_or_wrong_version_requirements_and_plugins() {
    let home = Home::new();
    let toml = fixture_toml("1.0.0");
    let repo = Repo("Community/CodeMods".into());
    let (release, _) = fixture_release(&repo, &toml, &fixture_zip(&toml));
    fs::write(home.0.plugins_file(), "Required.esp\n*Other.esp\n").unwrap();
    let read = || Local::read(&home.0, active_plugins(&home.0, None).unwrap(), None).unwrap();
    let warnings = read().warnings(&release);
    // The rule `>=1.0` in words (#8692).
    assert!(warnings
        .iter()
        .any(|w| w == "Required code mod missing or incompatible: missing-mod (1.0 or later)"));
    assert!(warnings.iter().any(|w| w.contains("Required.esp")));
    let dependency = home.0.root.join("codemods/missing-mod");
    fs::create_dir_all(&dependency).unwrap();
    let write = |version| {
        fs::write(
            dependency.join("codemod.toml"),
            fixture_toml(version).replace("test-mod", "missing-mod"),
        )
        .unwrap()
    };
    write("0.5.0");
    assert!(read().warnings(&release)[0].contains("incompatible"));
    write("1.5.0");
    assert!(read().warnings(&release)[0].contains("disabled"));
    fs::write(home.0.plugins_file(), "*required.ESP\n").unwrap();
    // NVForever.ini does not turn a mod on, nor does a switch without its permissions accepted.
    fs::write(home.0.config_file(), "[CodeMods]\nmissing-mod=1\n").unwrap();
    assert!(read().warnings(&release)[0].contains("disabled"));
    for accepted in ["", "[CodeModPermissions]\nmissing-mod=ui\n"] {
        fs::write(home.switches(), format!("[CodeMods]\nmissing-mod=1\n{accepted}")).unwrap();
        assert!(read().warnings(&release)[0].contains("disabled"));
    }
    let accepted = "[CodeModPermissions]\nmissing-mod=visual.bones\n";
    fs::write(home.switches(), format!("\u{feff}[CodeMods]\nmissing-mod=0\nmissing-mod=1\n{accepted}")).unwrap();
    assert!(read().warnings(&release).is_empty());
}

#[test]
fn a_mod_put_there_by_hand_counts_even_when_the_launcher_cannot_install_it() {
    let home = Home::new();
    let toml = fixture_toml("1.0.0");
    let repo = Repo("Community/CodeMods".into());
    let (release, _) = fixture_release(&repo, &toml, &fixture_zip(&toml));
    let folder = home.0.root.join("codemods/missing-mod");
    fs::create_dir_all(&folder).unwrap();
    // A script mod (no component, a runtime and scripts), with a field this build doesn't know.
    fs::write(
        folder.join("codemod.toml"),
        "id = \"missing-mod\"\nname = \"Scripts\"\nversion = \"1.5.0\"\napi = \"0.3.1\"\n\
         runtime = \"luau\"\nscripts = [\"main.luau\"]\npermissions = [\"visual.bones\"]\n\
         script-permissions = [\"visual.bones\"]\nfuture-field = 1\n",
    )
    .unwrap();
    assert!(read_manifest(&folder).is_err());
    let read = || Local::read(&home.0, active_plugins(&home.0, None).unwrap(), None).unwrap();
    assert!(read().warnings(&release)[0].contains("disabled"));
    fs::write(
        home.switches(),
        "[CodeMods]\nmissing-mod=1\n[CodeModPermissions]\nmissing-mod=visual.bones\n",
    )
    .unwrap();
    assert!(read().warnings(&release).iter().all(|w| !w.contains("missing-mod")));
    // An API this build doesn't know isn't one the game of this build runs, so it doesn't count.
    fs::write(folder.join("codemod.toml"), fs::read_to_string(folder.join("codemod.toml")).unwrap().replace("0.3.1", "9.9")).unwrap();
    assert!(read().warnings(&release)[0].contains("missing"));
}

#[test]
fn a_mod_is_on_only_with_its_present_permissions_accepted() {
    let set = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<BTreeSet<_>>();
    // As the game writes them (nvf-play's codemods/preferences.rs), nothing to accept included.
    let ini = "[CodeMods]\nplain=1\nasks=1\noff=0\n[CodeModPermissions]\nplain=\nasks=events, game.read\noff=\n";
    assert!(switched_on(ini, "plain", &set(&[])));
    assert!(switched_on(ini, "asks", &set(&["game.read", "events"])));
    assert!(!switched_on(ini, "asks", &set(&["events"])));
    assert!(!switched_on(ini, "asks", &set(&["events", "game.read", "ui"])));
    assert!(!switched_on(ini, "off", &set(&[])));
    assert!(!switched_on(ini, "absent", &set(&[])));
    assert!(!switched_on("[CodeMods]\nplain=1\n", "plain", &set(&[])));
}

#[test]
fn installs_a_compiled_mod_with_the_games_other_manifest_fields() {
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0")
        .replace("component = ", "runtime = \"wasm\"\ncomponent = ")
        .replace(
            "[load]",
            "[limits]\nmotion-workers = 4\n[dependencies]\nhard-dep = \"^1.0\"\nsoft-dep = {version = \"1\", optional = true}\n[load]",
        );
    let bytes = fixture_zip(&toml);
    let (release, sums) = fixture_release(&repo, &toml, &bytes);
    let ids: Vec<_> = release.requires.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["missing-mod", "hard-dep"]);
    let home = Home::new();
    let apply = |release: &Release| {
        install_bytes(
            &home.0,
            &repo,
            "test-mod",
            release,
            None,
            false,
            &[],
            sums.as_bytes(),
            &bytes,
        )
    };
    // A catalog that leaves a dependency out does not match the package.
    let mut short = release.clone();
    short.requires.pop();
    assert!(apply(&short).unwrap_err().contains("manifest does not match"));
    apply(&release).unwrap();

    let script = toml.replace("runtime = \"wasm\"", "runtime = \"luau\"");
    fs::write(home.0.root.join("codemods/test-mod/codemod.toml"), script).unwrap();
    assert!(read_manifest(&home.0.root.join("codemods/test-mod")).is_ok(), "a script manifest reads");
}

#[test]
fn installs_a_script_mod_from_a_source() {
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0")
        .replace("component = \"mod.wasm\"\n", "")
        .replace(
            "[load]",
            "runtime = \"luau\"\nscripts = [\"main.luau\"]\nscript-permissions = [\"visual.bones\"]\n[load]",
        );
    let bytes = zip_with_component(&toml, "main.luau", SimpleFileOptions::default(), |archive| {
        archive.write_all(b"print('hello')\n").unwrap();
    });
    let (release, sums) = fixture_release(&repo, &toml, &bytes);
    let home = Home::new();
    install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &bytes,
    )
    .unwrap();
    let installed = home.0.root.join("codemods/test-mod");
    assert_eq!(
        fs::read_to_string(installed.join("main.luau")).unwrap(),
        "print('hello')\n"
    );
    assert!(receipt(&installed).unwrap().is_some(), "the receipt is stored");

    // A declared script missing from the archive is refused.
    let missing = zip(|archive| {
        archive
            .start_file("codemod.toml", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(toml.as_bytes()).unwrap();
    });
    let (release, sums) = fixture_release(&repo, &toml, &missing);
    let home = Home::new();
    assert!(install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &missing,
    )
    .is_err());
}

/// The template leaves `runtime` out of compiled entries, and a package may spell it out.
#[test]
fn an_absent_runtime_and_wasm_are_the_same() {
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0").replace("component = ", "runtime = \"wasm\"\ncomponent = ");
    let bytes = fixture_zip(&toml);
    let (mut release, sums) = fixture_release(&repo, &toml, &bytes);
    release.info.runtime = None;
    let home = Home::new();
    install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &bytes,
    )
    .unwrap();
}

#[test]
fn script_files_are_held_to_the_games_sizes_and_encoding() {
    let repo = Repo("Community/CodeMods".into());
    let install = |files: &[(String, Vec<u8>)]| {
        let names = files
            .iter()
            .map(|(name, _)| format!("{name:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        let toml = fixture_toml("1.0.0")
            .replace("component = \"mod.wasm\"\n", "")
            .replace("[load]", &format!("runtime = \"luau\"\nscripts = [{names}]\n[load]"));
        let bytes = zip(|archive| {
            archive
                .start_file("codemod.toml", SimpleFileOptions::default())
                .unwrap();
            archive.write_all(toml.as_bytes()).unwrap();
            for (name, data) in files {
                archive
                    .start_file(
                        name.as_str(),
                        SimpleFileOptions::default()
                            .compression_method(zip::CompressionMethod::Stored),
                    )
                    .unwrap();
                archive.write_all(data).unwrap();
            }
        });
        let (release, sums) = fixture_release(&repo, &toml, &bytes);
        let home = Home::new();
        install_bytes(
            &home.0,
            &repo,
            "test-mod",
            &release,
            None,
            false,
            &[],
            sums.as_bytes(),
            &bytes,
        )
    };
    let script = |i: usize, size: usize| (format!("s{i}.lua"), vec![b' '; size]);
    let full: Vec<_> = (0..4).map(|i| script(i, 128 * 1024)).collect();
    install(&full).unwrap();

    let error = install(&[script(0, 128 * 1024 + 1)]).unwrap_err();
    assert!(error.contains("s0.lua exceeds 131072 bytes"), "{error}");

    let mut over = full.clone();
    over.push(script(4, 1));
    let error = install(&over).unwrap_err();
    assert!(error.contains("together exceed 524288 bytes"), "{error}");

    let error = install(&[("bad.lua".to_string(), vec![0xff, 0xfe])]).unwrap_err();
    assert!(error.contains("bad.lua is not valid UTF-8"), "{error}");
}

#[test]
fn zip_rejects_unsafe_paths_links_case_aliases_and_special_files() {
    for name in [
        "../escaped",
        "/absolute",
        "C:/absolute",
        "ui/../../escaped",
        "ui\\escape",
        "CON.txt",
        "bad. ",
        ".nvforever-source.json",
        ".nvforever-source.sha256",
    ] {
        let home = Home::new();
        let bytes = zip(|archive| {
            archive
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            archive.write_all(b"refuse").unwrap();
        });
        assert!(
            unpack(&bytes, &home.0.root).unwrap_err().contains("Unsafe"),
            "accepted {name:?}"
        );
        assert_eq!(fs::read_dir(&home.0.root).unwrap().count(), 0);
    }
    let home = Home::new();
    let symlink = zip(|archive| {
        archive
            .add_symlink("manifest-link", "../outside", SimpleFileOptions::default())
            .unwrap()
    });
    assert!(unpack(&symlink, &home.0.root)
        .unwrap_err()
        .contains("Unsafe"));
    let aliases = zip(|archive| {
        archive
            .start_file("Ui/a.xml", SimpleFileOptions::default())
            .unwrap();
        archive
            .start_file("ui/b.xml", SimpleFileOptions::default())
            .unwrap();
    });
    assert!(unpack(&aliases, &home.0.root)
        .unwrap_err()
        .contains("conflicting paths"));
}

fn write_temp_zip(bytes: &[u8]) -> (Home, File) {
    let tmp = Home::new();
    let path = tmp.0.root.join("test.zip");
    fs::write(&path, bytes).unwrap();
    let file = File::open(&path).unwrap();
    (tmp, file)
}

fn check_central_directory(bytes: &[u8]) -> Result<(u64, usize), String> {
    let (_tmp, mut file) = write_temp_zip(bytes);
    check_central_directory_file(&mut file, MAX_LARGE_FILES)
}

fn unpack_with_expanded(
    bytes: &[u8],
    stage: &Path,
    expected_expanded: Option<u64>,
) -> Result<(), String> {
    let (_tmp, mut file) = write_temp_zip(bytes);
    let mut names = BTreeMap::new();
    let mut total = 0u64;
    let cancel = AtomicBool::new(false);
    let progress = InstallProgress::new(1);
    unpack_part(
        &mut file,
        bytes.len() as u64,
        stage,
        &mut names,
        &mut total,
        expected_expanded,
        &cancel,
        &progress,
    )
}

fn unpack(bytes: &[u8], stage: &Path) -> Result<(), String> {
    unpack_with_expanded(bytes, stage, None)
}

#[test]
fn zip_allows_many_files_and_rejects_ratio_bomb_above_floor() {
    let home = Home::new();
    let many = zip(|archive| {
        for i in 0..1030 {
            archive
                .start_file(format!("file-{i}"), SimpleFileOptions::default())
                .unwrap();
        }
    });
    // Legacy release without `expanded_bytes` still enforces the 1,024-file cap.
    assert!(unpack(&many, &home.0.root).unwrap_err().contains("file count"));
    // Release declaring `expanded_bytes` allows >1,024 files up to MAX_LARGE_FILES.
    let (_tmp, mut file) = write_temp_zip(&many);
    let mut names = BTreeMap::new();
    let mut total = 0u64;
    let cancel = AtomicBool::new(false);
    let progress = InstallProgress::new(1);
    unpack_part(
        &mut file,
        many.len() as u64,
        &home.0.root,
        &mut names,
        &mut total,
        Some(64 * 1024 * 1024),
        &cancel,
        &progress,
    )
    .unwrap();
    assert!(home.0.root.join("file-1029").is_file());

    // Declared uncompressed size > 4 KiB with > 100x ratio must be rejected before writing.
    let bomb_stage = Home::new();
    let mut oversized = zip(|archive| {
        archive
            .start_file("bomb", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"small").unwrap();
    });
    let offset = oversized
        .windows(4)
        .position(|b| b == b"PK\x01\x02")
        .unwrap()
        + 24;
    oversized[offset..offset + 4].copy_from_slice(&(100_000u32).to_le_bytes());
    assert!(unpack_with_expanded(&oversized, &bomb_stage.0.root, Some(100_000))
        .unwrap_err()
        .contains("compression ratio"));
    assert_eq!(fs::read_dir(&bomb_stage.0.root).unwrap().count(), 0);
}

#[test]
fn interrupted_directory_swap_restores_the_previous_install_on_open() {
    let home = Home::new();
    let root = home.0.root.join("codemods");
    let state = home.0.root.join(BROWSER);
    let stage = state.join("staging");
    let previous = state.join("previous-test-mod");
    fs::create_dir(&root).unwrap();
    fs::create_dir_all(&stage).unwrap();
    fs::create_dir_all(&previous).unwrap();
    fs::write(previous.join("codemod.toml"), fixture_toml("1.0.0")).unwrap();
    fs::write(stage.join("codemod.toml"), fixture_toml("2.0.0")).unwrap();
    recover_pending(&home.0).unwrap();
    assert_eq!(
        read_manifest(&root.join("test-mod")).unwrap().info.version,
        "1.0.0"
    );
    assert!(!previous.exists());
    assert!(!stage.exists());
}

#[test]
fn settings_save_racing_an_update_or_rollback_keeps_the_new_version_disabled() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let id = "test-mod";
    let target = home.0.root.join("codemods").join(id);
    let package = |version| {
        let toml = fixture_toml(version);
        let bytes = fixture_zip(&toml);
        let (release, sums) = fixture_release(&repo, &toml, &bytes);
        (release, sums, bytes)
    };
    let v1 = package("1.0.0");
    let v2 = package("2.0.0");
    let apply =
        |(release, sums, bytes): &(Release, String, Vec<u8>), previous: Option<&Receipt>, pin| {
            install_bytes(
                &home.0,
                &repo,
                id,
                release,
                previous,
                pin,
                &[],
                sums.as_bytes(),
                bytes,
            )
        };
    apply(&v1, None, false).unwrap();
    for (next, pin) in [(&v2, false), (&v1, true)] {
        let ini = fs::read_to_string(home.switches()).unwrap();
        fs::write(home.switches(), ini_set(&ini, "CodeMods", id, "1")).unwrap();
        let old = receipt(&target).unwrap().unwrap();
        let attempt = || apply(next, Some(&old), pin);

        crate::launch::write_ini(&home.0, true, |current| {
            // Settings and installs take the same lock, so neither writes over the other.
            let concurrent = std::thread::scope(|scope| scope.spawn(attempt).join().unwrap());
            assert!(concurrent.unwrap_err().contains("busy"));
            ini_set(&current, "Launcher", "News", "0")
        })
        .unwrap();
        attempt().unwrap();
        let new = receipt(&target).unwrap().unwrap();
        assert_eq!(new.version, next.0.info.version);
        assert_eq!(home.switch(id).as_deref(), Some("0"));
    }
}

#[test]
fn install_refuses_a_data_package_and_preserves_the_enabled_entry() {
    let home = Home::new();
    let game = home.0.root.join("original-install");
    let manual = game.join("Data/NVForever/CodeMods/test-mod");
    fs::create_dir_all(&manual).unwrap();
    fs::write(game.join("Data/FalloutNV.esm"), [1]).unwrap();
    let old_manifest = fixture_toml("1.0.0");
    fs::write(manual.join("codemod.toml"), &old_manifest).unwrap();
    fs::write(manual.join("mod.wasm"), WASM).unwrap();
    let ini = format!(
        "[Game]\r\nPath={}\r\n[CodeMods]\r\ntest-mod=1\r\n",
        game.display()
    );
    fs::write(home.0.config_file(), &ini).unwrap();

    let local = Local::read(&home.0, BTreeSet::new(), Some(&game.join("Data"))).unwrap();
    assert_eq!(local.installed.get("test-mod"), Some(&None));

    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("2.0.0");
    let bytes = fixture_zip(&toml);
    let (release, sums) = fixture_release(&repo, &toml, &bytes);
    let error = install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &bytes,
    )
    .unwrap_err();
    assert!(error.contains("already exists under Data/NVForever/CodeMods"));
    assert_eq!(fs::read_to_string(home.0.config_file()).unwrap(), ini);
    assert_eq!(
        fs::read_to_string(manual.join("codemod.toml")).unwrap(),
        old_manifest
    );
    assert_eq!(fs::read(manual.join("mod.wasm")).unwrap(), WASM);
    assert!(!home.0.root.join("codemods").exists());
}

#[test]
fn installing_leaves_the_games_settings_file_alone() {
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0");
    let bytes = fixture_zip(&toml);
    let (release, sums) = fixture_release(&repo, &toml, &bytes);
    // With no NVForever.ini, none is made by an install (the launcher makes it at its start).
    for initial in [None, Some("[Game]\nFirstStart=1\n")] {
        let home = Home::new();
        if let Some(ini) = initial {
            fs::write(home.0.config_file(), ini).unwrap();
        }
        install_bytes(
            &home.0,
            &repo,
            "test-mod",
            &release,
            None,
            false,
            &[],
            sums.as_bytes(),
            &bytes,
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(home.0.config_file()).ok().as_deref(),
            initial
        );
        assert_eq!(home.switch("test-mod").as_deref(), Some("0"));
    }
}

#[test]
fn rejects_raw_duplicate_zip_names_before_extraction() {
    let home = Home::new();
    let mut bytes = zip(|writer| {
        for name in ["entry-a", "entry-b"] {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(name.as_bytes()).unwrap();
        }
    });
    // The two name records are the local and central headers. Leave the contents alone.
    let mut renamed = 0;
    for offset in 0..bytes.len() - 7 {
        if &bytes[offset..offset + 7] == b"entry-b"
            && offset >= 30
            && (&bytes[offset - 30..offset - 26] == b"PK\x03\x04"
                || offset >= 46 && &bytes[offset - 46..offset - 42] == b"PK\x01\x02")
        {
            bytes[offset + 6] = b'a';
            renamed += 1;
        }
    }
    assert_eq!(renamed, 2);
    assert!(check_central_directory(&bytes)
        .unwrap_err()
        .contains("duplicate names"));
    assert!(unpack(&bytes, &home.0.root)
        .unwrap_err()
        .contains("duplicate names"));
    assert_eq!(fs::read_dir(&home.0.root).unwrap().count(), 0);
}

#[test]
fn rejects_a_zip_that_understates_its_raw_entry_count() {
    let home = Home::new();
    let mut bytes = zip(|writer| {
        for i in 0..10 {
            writer
                .start_file(format!("entry-{i}"), SimpleFileOptions::default())
                .unwrap();
        }
    });
    let end = bytes.len() - 22;
    assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
    bytes[end + 8..end + 12].copy_from_slice(&[1, 0, 1, 0]);
    let error = check_central_directory(&bytes).unwrap_err();
    assert!(error.contains("file count"), "{error}");
    let error = unpack(&bytes, &home.0.root).unwrap_err();
    assert!(error.contains("file count"), "{error}");
    assert_eq!(fs::read_dir(&home.0.root).unwrap().count(), 0);
}

#[test]
fn validates_a_zip64_footer_and_checks_declared_count_before_indexing() {
    let home = Home::new();
    let mut bytes = fixture_zip(&fixture_toml("1.0.0"));
    let record_offset = bytes.len() - 22;
    let mut classic_footer = bytes.split_off(record_offset);
    let directory_size = u32::from_le_bytes(zip_field(&classic_footer, 12));
    let directory_start = u32::from_le_bytes(zip_field(&classic_footer, 16));
    classic_footer[8..20].fill(0xff);

    bytes.extend(b"PK\x06\x06");
    bytes.extend(44u64.to_le_bytes()); // ZIP64 footer payload, excluding signature and size.
    bytes.extend([45, 0, 45, 0]); // Versions made by and needed to extract.
    bytes.extend([0; 8]); // Single-disk archive.
    bytes.extend(2u64.to_le_bytes()); // Entries on this disk.
    bytes.extend(2u64.to_le_bytes()); // Total entries.
    bytes.extend(u64::from(directory_size).to_le_bytes());
    bytes.extend(u64::from(directory_start).to_le_bytes());
    bytes.extend(b"PK\x06\x07");
    bytes.extend(0u32.to_le_bytes()); // Disk with the ZIP64 footer.
    bytes.extend((record_offset as u64).to_le_bytes());
    bytes.extend(1u32.to_le_bytes()); // Total disks.
    bytes.extend(classic_footer);

    assert_eq!(
        check_central_directory(&bytes).unwrap(),
        (u64::from(directory_start), 2)
    );
    unpack(&bytes, &home.0.root).unwrap();
    assert_eq!(fs::read(home.0.root.join("mod.wasm")).unwrap(), WASM);

    let mismatched = 99u64.to_le_bytes();
    for offset in [24, 32] {
        bytes[record_offset + offset..record_offset + offset + 8].copy_from_slice(&mismatched);
    }
    assert!(check_central_directory(&bytes)
        .unwrap_err()
        .contains("file count"));
}

#[test]
fn replacing_a_package_requires_m1_component_syntax_and_portable_plugin_names() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let base = fixture_toml("1.0.0")
        .replace("mod.wasm", "wasm//./mod.WASM")
        .replace("Required.esp", "Required.ESM");
    let bytes = zip_with_component(
        &base,
        "wasm/mod.WASM",
        SimpleFileOptions::default(),
        |writer| {
            writer.write_all(WASM).unwrap();
        },
    );
    let (release, sums) = fixture_release(&repo, &base, &bytes);
    install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &bytes,
    )
    .unwrap();
    let target = home.0.root.join("codemods/test-mod");
    assert_eq!(fs::read(target.join("wasm/mod.WASM")).unwrap(), WASM);
    let old = receipt(&target).unwrap().unwrap();
    let ini = "[CodeMods]\ntest-mod=1\n";
    fs::write(home.switches(), ini).unwrap();

    for (name, value) in [
        ("component", "../mod.wasm"),
        ("component", "/mod.wasm"),
        ("component", "C:/mod.wasm"),
        ("component", "wasm/../mod.wasm"),
        ("component", "./mod.wasm"),
        ("component", ".wasm"),
        ("component", "wasm/mod.dll"),
        ("component", "wasm/CON.wasm"),
        ("plugins", "../Required.esp"),
        ("plugins", "Data/Required.esp"),
        ("plugins", "C:/Required.esp"),
        ("plugins", "Required.dll"),
    ] {
        let manifest = if name == "component" {
            base.replace("wasm//./mod.WASM", value)
        } else {
            base.replace("Required.ESM", value)
        };
        let bad_zip = fixture_zip(&manifest);
        let (bad, bad_sums) = fixture_release(&repo, &manifest, &bad_zip);
        let error = install_bytes(
            &home.0,
            &repo,
            "test-mod",
            &bad,
            Some(&old),
            false,
            &[],
            bad_sums.as_bytes(),
            &bad_zip,
        )
        .unwrap_err();
        assert!(
            error.contains("Invalid release metadata"),
            "{name} {value}: {error}"
        );
    }
    assert_eq!(receipt(&target).unwrap(), Some(old));
    assert_eq!(fs::read_to_string(home.switches()).unwrap(), ini);
}

#[test]
fn oversized_component_cannot_replace_the_installed_version() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let base = fixture_toml("1.0.0");
    let bytes = fixture_zip(&base);
    let (release, sums) = fixture_release(&repo, &base, &bytes);
    install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &bytes,
    )
    .unwrap();
    let target = home.0.root.join("codemods/test-mod");
    let old = receipt(&target).unwrap().unwrap();
    let ini = "[CodeMods]\ntest-mod=1\n";
    fs::write(home.switches(), ini).unwrap();

    let update = fixture_toml("2.0.0");
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let bytes = zip_with_component(&update, "mod.wasm", options, |archive| {
        for _ in 0..MAX_COMPONENT / 65536 {
            archive.write_all(&[0; 65536]).unwrap();
        }
        archive.write_all(&[0]).unwrap();
    });
    let (mut release, sums) = fixture_release(&repo, &update, &bytes);
    release.expanded_bytes = Some(MAX_COMPONENT + 1 + update.len() as u64);
    let error = install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        Some(&old),
        false,
        &[],
        sums.as_bytes(),
        &bytes,
    )
    .unwrap_err();
    assert!(error.contains("Wasm component exceeds 33554432 bytes"));
    assert_eq!(receipt(&target).unwrap(), Some(old));
    assert_eq!(fs::read(target.join("mod.wasm")).unwrap(), WASM);
    assert_eq!(fs::read_to_string(home.switches()).unwrap(), ini);
}

/// #10911: the launcher's lock is the one the game takes: while either has it the other does
/// not write, and an INI edit of the launcher's says why.
#[test]
fn the_launcher_and_the_game_share_one_lock() {
    use std::time::Duration;
    let home = Home::new();
    let launcher = lock(&home.0).unwrap();
    assert!(lock_home(&home.0.root, Duration::ZERO).is_err());
    drop(launcher);
    let game = lock_home(&home.0.root, Duration::ZERO).unwrap();
    let busy = crate::launch::write_ini(&home.0, false, |_| "[Game]\nPath=x\n".into()).unwrap_err();
    assert!(busy.contains("busy"), "unexpected error: {busy}");
    assert!(!home.0.config_file().exists());
    drop(game);
    crate::launch::write_ini(&home.0, false, |_| "[Game]\nPath=x\n".into()).unwrap();
}

#[test]
fn an_install_records_the_package_hash_and_refuses_other_files_under_the_same_version() {
    /// The receipt as the launcher read it before it recorded hashes.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct OldReceipt {
        #[allow(dead_code)]
        repo: Repo,
        version: String,
        #[allow(dead_code)]
        pinned: bool,
    }
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0");
    let bytes = fixture_zip(&toml);
    let (release, sums) = fixture_release(&repo, &toml, &bytes);
    install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &bytes,
    )
    .unwrap();
    let target = home.0.root.join("codemods/test-mod");
    let old: OldReceipt =
        serde_json::from_slice(&fs::read(target.join(".nvforever-source.json")).unwrap()).unwrap();
    assert_eq!(old.version, "1.0.0");
    let one = receipt(&target).unwrap().unwrap();
    assert_eq!(one.sha256.as_deref(), Some(release.sha256.as_str()));
    set_pin(&home.0, "test-mod", &one, true).unwrap();
    set_pin(
        &home.0,
        "test-mod",
        &receipt(&target).unwrap().unwrap(),
        false,
    )
    .unwrap();
    assert_eq!(receipt(&target).unwrap().unwrap(), one);

    let other = zip_with_component(&toml, "mod.wasm", SimpleFileOptions::default(), |a| {
        a.write_all(b"other bytes").unwrap()
    });
    let (changed, sums) = fixture_release(&repo, &toml, &other);
    let error = install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &changed,
        Some(&one),
        false,
        &[],
        sums.as_bytes(),
        &other,
    )
    .unwrap_err();
    assert!(error.contains("without a new version"), "{error}");
    assert_eq!(receipt(&target).unwrap().unwrap(), one);
}

// ---- Managing sources (#8188) ----

fn third(repo: &str) -> Repo {
    Repo::try_from(repo.to_string()).unwrap()
}

#[test]
fn switching_a_source_off_keeps_the_registry_readable_by_an_older_launcher() {
    let home = Home::new();
    let other = third("Other/Catalog");
    add_repo(&home.0, other.clone()).unwrap();
    let registry = fs::read(home.0.root.join(REGISTRY)).unwrap();
    assert!(sources_off(&home.0).unwrap().is_empty());

    // The official source can be switched off; case does not matter.
    set_source_on(&home.0, &[], &third("other/catalog"), false).unwrap();
    set_source_on(&home.0, &[], &Repo(OFFICIAL.to_ascii_lowercase()), false).unwrap();
    let off = sources_off(&home.0).unwrap();
    assert!(off.iter().any(|r| r.matches(&other)) && off.iter().any(Repo::verified));
    // The file an older launcher reads is byte for byte what it was, and it still parses.
    assert_eq!(fs::read(home.0.root.join(REGISTRY)).unwrap(), registry);
    assert_eq!(sources(&home.0).unwrap().len(), 2);

    set_source_on(&home.0, &[], &other, true).unwrap();
    assert_eq!(sources_off(&home.0).unwrap().len(), 1);
    // Switching it on twice is no error and no duplicate.
    set_source_on(&home.0, &[], &other, true).unwrap();
    assert_eq!(sources_off(&home.0).unwrap().len(), 1);
}

#[test]
fn removing_a_source_forgets_its_switch_and_saved_catalog() {
    let home = Home::new();
    let other = third("Other/Catalog");
    add_repo(&home.0, other.clone()).unwrap();
    set_source_on(&home.0, &[], &other, false).unwrap();
    save_catalog(&home.0, &other, b"{}", "2026-12-01").unwrap();
    remove_repo(&home.0, &other).unwrap();
    assert!(sources_off(&home.0).unwrap().is_empty());
    assert!(read_saved(&home.0, &other).unwrap().is_none());
}

#[test]
fn an_old_format_registry_still_reads_and_no_key_is_added_to_it() {
    let home = Home::new();
    fs::write(home.0.root.join(REGISTRY), "github = [\"Old/Source\"]\n").unwrap();
    assert_eq!(sources(&home.0).unwrap().len(), 2);
    set_source_on(&home.0, &[], &third("Old/Source"), false).unwrap();
    add_repo(&home.0, third("New/Source")).unwrap();
    let text = fs::read_to_string(home.0.root.join(REGISTRY)).unwrap();
    assert_eq!(text.trim().lines().count(), 1);
    assert!(text.starts_with("github = "));
}

#[test]
fn a_failed_write_leaves_the_switches_as_they_were() {
    let home = Home::new();
    let other = third("Other/Catalog");
    add_repo(&home.0, other.clone()).unwrap();
    set_source_on(&home.0, &[], &other, false).unwrap();
    // A folder where the file belongs makes the write fail.
    let file = home.0.root.join(BROWSER).join(OFF);
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(set_source_on(&home.0, &[], &other, true).is_err());
    assert!(sources_off(&home.0).is_err());
}

#[test]
fn a_saved_catalog_keeps_its_date_and_a_bad_copy_is_no_copy() {
    let home = Home::new();
    let other = third("Other/Catalog");
    assert!(read_saved(&home.0, &other).unwrap().is_none());
    save_catalog(&home.0, &other, b"{\"a\":1}", "2026-12-01").unwrap();
    let saved = read_saved(&home.0, &third("other/catalog")).unwrap().unwrap();
    assert_eq!((saved.date.as_str(), saved.index.as_slice()), ("2026-12-01", &b"{\"a\":1}"[..]));
    // Replaced whole by a later fetch.
    save_catalog(&home.0, &other, b"{}", "2026-12-02").unwrap();
    assert_eq!(read_saved(&home.0, &other).unwrap().unwrap().date, "2026-12-02");

    let path = saved_path(&home.0, &other);
    fs::write(&path, "not json").unwrap();
    assert!(read_saved(&home.0, &other).is_err());
    fs::write(&path, vec![b' '; MAX_SAVED as usize + 1]).unwrap();
    assert!(read_saved(&home.0, &other).is_err());
}

#[test]
fn the_date_is_a_utc_day() {
    assert_eq!(civil_date(0), "1970-01-01");
    assert_eq!(civil_date(1_797_465_600), "2026-12-17");
    assert_eq!(civil_date(1_709_164_800 + 86_399), "2024-02-29");
}

#[test]
fn a_press_rewrites_an_unreadable_off_list_from_what_the_page_knows() {
    let home = Home::new();
    let (a, b) = (third("Aa/One"), third("Bb/Two"));
    add_repo(&home.0, a.clone()).unwrap();
    add_repo(&home.0, b.clone()).unwrap();
    set_source_on(&home.0, &[], &a, false).unwrap();
    fs::write(home.0.root.join(BROWSER).join(OFF), "not json").unwrap();
    assert!(sources_off(&home.0).is_err());
    // The page knew `a` was off; switching `b` off keeps both and the file reads again.
    set_source_on(&home.0, std::slice::from_ref(&a), &b, false).unwrap();
    let off = sources_off(&home.0).unwrap();
    assert!(off.iter().any(|r| r.matches(&a)) && off.iter().any(|r| r.matches(&b)), "{off:?}");
}

#[test]
fn removing_a_source_takes_the_lock_once_and_a_busy_lock_changes_nothing() {
    let home = Home::new();
    let other = third("Other/Catalog");
    add_repo(&home.0, other.clone()).unwrap();
    set_source_on(&home.0, &[], &other, false).unwrap();
    let held = lock(&home.0).unwrap();
    assert!(remove_repo(&home.0, &other).is_err());
    drop(held);
    assert!(sources(&home.0).unwrap().iter().any(|r| r.matches(&other)), "still a source");
    assert!(sources_off(&home.0).unwrap().iter().any(|r| r.matches(&other)), "still off");
    let _ = take_lock_calls();
    remove_repo(&home.0, &other).unwrap();
    assert_eq!(take_lock_calls(), 1, "registry and off-list share one lock");
    assert!(!sources(&home.0).unwrap().iter().any(|r| r.matches(&other)));
    assert!(sources_off(&home.0).unwrap().is_empty());
}

#[test]
fn a_largest_index_fits_the_saved_catalog_cap_when_escaped() {
    let home = Home::new();
    let other = third("Other/Catalog");
    // Valid JSON of the largest size whose bytes all double when escaped.
    let mut index = vec![b'\n'; MAX_METADATA as usize];
    index[0] = b'[';
    *index.last_mut().unwrap() = b']';
    save_catalog(&home.0, &other, &index, "2026-12-01").unwrap();
    assert_eq!(read_saved(&home.0, &other).unwrap().unwrap().index, index);
    let mut quotes = format!("\"{}\"", "\\\"".repeat((MAX_METADATA as usize - 2) / 2)).into_bytes();
    quotes.truncate(MAX_METADATA as usize);
    save_catalog(&home.0, &other, &quotes, "2026-12-01").unwrap();
}

#[test]
fn saved_extras_roundtrip_remove_and_cleanup_with_repo() {
    let home = Home::new();
    let other = third("Other/Catalog");
    add_repo(&home.0, other.clone()).unwrap();
    assert!(read_saved_extras(&home.0, &other).is_none());
    let body = br#"{"schema_version":1,"repo":"Other/Catalog","mods":{}}"#;
    save_extras(&home.0, &other, body).unwrap();
    assert_eq!(
        read_saved_extras(&home.0, &third("other/catalog")).as_deref(),
        Some(body.as_slice())
    );
    remove_extras(&home.0, &other);
    assert!(read_saved_extras(&home.0, &other).is_none());

    save_extras(&home.0, &other, body).unwrap();
    remove_repo(&home.0, &other).unwrap();
    assert!(read_saved_extras(&home.0, &other).is_none());
}

#[test]
fn picture_cache_verifies_self_heals_prunes_and_sweeps_tmps() {
    let home = Home::new();
    // Sweep does not create .codemod-browser/pictures when absent.
    sweep_stale_picture_tmps(&home.0);
    assert!(!home.0.root.join(BROWSER).exists());

    let data = b"fake-png-bytes-1234";
    let sha = sha256_hex(data);
    write_cached_picture(&home.0, &sha, data);
    assert_eq!(
        read_cached_picture(&home.0, &sha, data.len() as u64).as_deref(),
        Some(data.as_slice())
    );
    // Wrong size triggers self-heal removal.
    assert!(read_cached_picture(&home.0, &sha, data.len() as u64 + 1).is_none());
    assert!(!picture_path(&home.0, &sha).unwrap().exists());

    // Corrupt bytes trigger self-heal removal.
    write_cached_picture(&home.0, &sha, data);
    let path = picture_path(&home.0, &sha).unwrap();
    fs::write(&path, b"corrupted-bytes-123").unwrap();
    assert!(read_cached_picture(&home.0, &sha, data.len() as u64).is_none());
    assert!(!path.exists());

    // Pruning enforces file-count and total-byte budgets on <64-hex>.img only.
    let dir = home.0.root.join(BROWSER).join(PICTURES_DIR);
    let keep_other = dir.join("not-a-hash.img");
    fs::write(&keep_other, b"ignore me").unwrap();
    let mut hashes = Vec::new();
    for i in 0u8..4 {
        let payload = vec![i; 64];
        let h = sha256_hex(&payload);
        write_cached_picture(&home.0, &h, &payload);
        hashes.push(h);
    }
    prune_picture_cache(&dir, 2, 1024);
    let remaining: usize = hashes
        .iter()
        .filter(|h| picture_path(&home.0, h).unwrap().exists())
        .count();
    assert_eq!(remaining, 2);
    assert!(keep_other.exists());

    // Fresh .tmp is kept by sweep_stale_picture_tmps.
    let fresh_tmp = dir.join(".codemod-fresh.tmp");
    fs::write(&fresh_tmp, b"in progress").unwrap();
    sweep_stale_picture_tmps(&home.0);
    assert!(fresh_tmp.exists());
}

#[test]
fn multipart_install_writes_canonical_hash_and_detects_part_changes() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0");
    let part1 = fixture_zip(&toml);
    let part2_data = b"asset-payload-part2";
    let part2 = zip(|archive| {
        archive
            .start_file("assets/data.bin", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(part2_data).unwrap();
    });
    let part2_name = "test-mod-1.0.0.part2.zip";
    let part2_hash = sha256_hex(&part2);
    let (mut release, mut sums) = fixture_release(&repo, &toml, &part1);
    release.expanded_bytes = Some((toml.len() + WASM.len() + part2_data.len()) as u64);
    release.parts.push(Part {
        filename: part2_name.into(),
        sha256: part2_hash.clone(),
        size_bytes: part2.len() as u64,
    });
    sums.push_str(&format!("{part2_hash}  {part2_name}\n"));

    install_parts_for_test(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &[(release.file(), &part1), (part2_name, &part2)],
    )
    .unwrap();
    let target = home.0.root.join("codemods/test-mod");
    assert_eq!(fs::read(target.join("mod.wasm")).unwrap(), WASM);
    assert_eq!(fs::read(target.join("assets/data.bin")).unwrap(), part2_data);

    let saved = receipt(&target).unwrap().unwrap();
    assert_eq!(saved.sha256.as_deref(), Some(release.canonical_hash().as_str()));
    assert!(!saved.changed(&release));

    // Mutating Part 2 hash changes canonical_hash and triggers changed().
    let mut changed_release = release.clone();
    changed_release.parts[0].sha256 = "f".repeat(64);
    assert!(saved.changed(&changed_release));
}

#[test]
fn multipart_rejects_cross_part_collision_and_expanded_bytes_mismatch() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0");
    let part1 = fixture_zip(&toml);
    let part2_collision = zip(|archive| {
        archive
            .start_file("MOD.WASM", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(WASM).unwrap();
    });
    let part2_name = "test-mod-1.0.0.part2.zip";
    let p2_hash = sha256_hex(&part2_collision);
    let (mut release, mut sums) = fixture_release(&repo, &toml, &part1);
    release.expanded_bytes = Some((toml.len() + 2 * WASM.len()) as u64);
    release.parts.push(Part {
        filename: part2_name.into(),
        sha256: p2_hash.clone(),
        size_bytes: part2_collision.len() as u64,
    });
    sums.push_str(&format!("{p2_hash}  {part2_name}\n"));
    let err = install_parts_for_test(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &[(release.file(), &part1), (part2_name, &part2_collision)],
    )
    .unwrap_err();
    assert!(err.contains("conflicting paths"), "{err}");

    // Mismatched expanded_bytes (both too low and too high) must fail.
    let (mut low_release, low_sums) = fixture_release(&repo, &toml, &part1);
    low_release.expanded_bytes = Some((toml.len() + WASM.len() - 1) as u64);
    let err = install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &low_release,
        None,
        false,
        &[],
        low_sums.as_bytes(),
        &part1,
    )
    .unwrap_err();
    assert!(err.contains("expanded_bytes"), "{err}");

    let (mut high_release, high_sums) = fixture_release(&repo, &toml, &part1);
    high_release.expanded_bytes = Some((toml.len() + WASM.len() + 1) as u64);
    let err = install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &high_release,
        None,
        false,
        &[],
        high_sums.as_bytes(),
        &part1,
    )
    .unwrap_err();
    assert!(err.contains("expanded_bytes"), "{err}");
}

#[test]
fn zip_ratio_check_allows_small_entries_under_floor_and_rejects_large_bombs() {
    let home = Home::new();
    // 4 KiB exactly of zeros compresses hugely (>100x) but is within the 4 KiB floor.
    let small_ok = zip(|archive| {
        archive
            .start_file(
                "tiny.txt",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        archive.write_all(&vec![0u8; 4096]).unwrap();
    });
    unpack(&small_ok, &home.0.root).unwrap();
    assert_eq!(fs::read(home.0.root.join("tiny.txt")).unwrap().len(), 4096);

    // 1 MiB of zeros compresses > 100x and exceeds the 4 KiB floor -> rejected when
    // `expanded_bytes` is declared.
    let bomb = zip(|archive| {
        archive
            .start_file(
                "bomb.bin",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        archive.write_all(&vec![0u8; 1024 * 1024]).unwrap();
    });
    let err = unpack_with_expanded(&bomb, &Home::new().0.root, Some(1024 * 1024)).unwrap_err();
    assert!(err.contains("compression ratio"), "{err}");
    // Legacy packages without `expanded_bytes` keep the 64 MiB / 1,024-file bounds instead.
    let legacy_ok = Home::new();
    unpack(&bomb, &legacy_ok.0.root).unwrap();
    assert_eq!(
        fs::read(legacy_ok.0.root.join("bomb.bin")).unwrap().len(),
        1024 * 1024
    );
}

#[test]
fn free_space_formula_and_available_space_smoke_test() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0");
    let part1 = fixture_zip(&toml);
    let (mut release, _) = fixture_release(&repo, &toml, &part1);
    release.size_bytes = 100 * 1024 * 1024;
    release.expanded_bytes = Some(200 * 1024 * 1024);
    release.parts.push(Part {
        filename: "test-mod-1.0.0.part2.zip".into(),
        sha256: "a".repeat(64),
        size_bytes: 50 * 1024 * 1024,
    });
    // keep_downloads = false: max(150, 200) + 100 + 64 = 364 MiB
    let off_need = required_free_space(&home.0, &repo, "test-mod", &release, false);
    assert_eq!(off_need, 364 * 1024 * 1024);
    // keep_downloads = true: 150 + 200 + 64 = 414 MiB
    let on_need = required_free_space(&home.0, &repo, "test-mod", &release, true);
    assert_eq!(on_need, 414 * 1024 * 1024);

    // available_space returns a real non-zero value on this host.
    let avail = available_space(&home.0.root).unwrap();
    assert!(avail > 0);
}

#[test]
fn keep_downloads_preference_and_local_reuse_verification() {
    let home = Home::new();
    assert!(!keep_downloads(&home.0));
    set_keep_downloads(&home.0, true).unwrap();
    assert!(keep_downloads(&home.0));
    set_keep_downloads(&home.0, false).unwrap();
    assert!(!keep_downloads(&home.0));

    let payload = b"verified-part-content";
    let expected_hash = sha256_hex(payload);
    let kept = kept_part_path(&home.0, "test-mod", "1.0.0+build1", "test-mod-1.0.0_build1.zip");
    assert!(kept.starts_with(home.0.root.join("downloads/codemods/test-mod/1.0.0_build1")));
    fs::create_dir_all(kept.parent().unwrap()).unwrap();
    fs::write(&kept, payload).unwrap();

    let cancel = AtomicBool::new(false);
    let mut counted = 0u64;
    assert!(verify_local_file(&kept, payload.len() as u64, &expected_hash, &cancel, &mut |n| {
        counted += n;
    })
    .unwrap()
    .is_some());
    assert_eq!(counted, payload.len() as u64);

    // Corrupted local file returns Ok(None) so installer falls back to downloading.
    fs::write(&kept, b"corrupted-part-conten").unwrap();
    assert!(verify_local_file(&kept, payload.len() as u64, &expected_hash, &cancel, &mut |_| {})
        .unwrap()
        .is_none());
}

#[test]
fn cancel_flag_aborts_unpack_and_leaves_no_partial_install() {
    let home = Home::new();
    let bytes = fixture_zip(&fixture_toml("1.0.0"));
    let (_tmp, mut file) = write_temp_zip(&bytes);
    let mut names = BTreeMap::new();
    let mut total = 0u64;
    let cancel = AtomicBool::new(true);
    let progress = InstallProgress::new(1);
    let err = unpack_part(
        &mut file,
        bytes.len() as u64,
        &home.0.root,
        &mut names,
        &mut total,
        None,
        &cancel,
        &progress,
    )
    .unwrap_err();
    assert_eq!(err, CANCELLED_ERR);
    assert_eq!(fs::read_dir(&home.0.root).unwrap().count(), 0);
}

#[cfg(feature = "dev-source")]
#[test]
fn dev_source_keep_downloads_saves_and_reuses_and_off_cleans_temp() {
    let _env = DEV_SOURCE_ENV.lock().unwrap_or_else(|e| e.into_inner());
    let home = Home::new();
    let src_dir = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let repo_dir = src_dir.0.root.join("Community/CodeMods");
    fs::create_dir_all(&repo_dir).unwrap();
    let toml = fixture_toml("1.0.0");
    let part1 = fixture_zip(&toml);
    let (release, sums) = fixture_release(&repo, &toml, &part1);
    fs::write(repo_dir.join(SUMS), sums.as_bytes()).unwrap();
    fs::write(repo_dir.join(release.file()), &part1).unwrap();

    // Note: mutate env only in this single test scope via restoration.
    let prev_env = std::env::var_os("NVF_LAUNCHER_CODEMODS_DIR");
    std::env::set_var("NVF_LAUNCHER_CODEMODS_DIR", &src_dir.0.root);

    let cancel = AtomicBool::new(false);
    let progress = Arc::new(InstallProgress::new(1));
    let res = install(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        true,
        &cancel,
        &progress,
        &|| Ok(()),
    );
    assert!(res.is_ok(), "{res:?}");
    let kept = kept_part_path(&home.0, "test-mod", "1.0.0", release.file());
    assert!(kept.is_file());
    assert!(!home.0.root.join(BROWSER).join(PART_TMP).exists());

    // Delete source zip and reinstall: must succeed by reusing the kept local part!
    fs::remove_file(repo_dir.join(release.file())).unwrap();
    fs::remove_dir_all(home.0.root.join("codemods/test-mod")).unwrap();
    let res2 = install(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        false,
        &cancel,
        &progress,
        &|| Ok(()),
    );
    assert!(res2.is_ok(), "{res2:?}");
    assert!(!home.0.root.join(BROWSER).join(PART_TMP).exists());

    match prev_env {
        Some(v) => std::env::set_var("NVF_LAUNCHER_CODEMODS_DIR", v),
        None => std::env::remove_var("NVF_LAUNCHER_CODEMODS_DIR"),
    }
}

#[test]
#[ignore = "writes and unpacks a 1 GiB temporary zip; run manually for streaming timing"]
fn streaming_unpack_1gib_end_to_end_timing() {
    use std::time::Instant;
    let total_size: u64 = 1024 * 1024 * 1024;
    let chunk = vec![0xA5u8; 1024 * 1024];
    let tmp = Home::new();
    let zip_path = tmp.0.root.join("one-gib.zip");
    let start_build = Instant::now();
    {
        let out = File::create(&zip_path).unwrap();
        let mut writer = zip::ZipWriter::new(out);
        writer
            .start_file(
                "assets/one-gib.bin",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        for _ in 0..(total_size / chunk.len() as u64) {
            writer.write_all(&chunk).unwrap();
        }
        writer.finish().unwrap();
    }
    let build_ms = start_build.elapsed().as_millis();

    let stage = Home::new();
    let mut file = File::open(&zip_path).unwrap();
    let mut names = BTreeMap::new();
    let mut unpacked_total = 0u64;
    let cancel = AtomicBool::new(false);
    let progress = InstallProgress::new(1);
    let start_unpack = Instant::now();
    unpack_part(
        &mut file,
        total_size,
        &stage.0.root,
        &mut names,
        &mut unpacked_total,
        Some(total_size),
        &cancel,
        &progress,
    )
    .unwrap();
    let unpack_ms = start_unpack.elapsed().as_millis();
    assert_eq!(unpacked_total, total_size);
    eprintln!("1 GiB timing: build={build_ms} ms, stream_unpack={unpack_ms} ms");
}

#[test]
fn central_directory_rejects_declared_count_above_limit() {
    let bytes = zip(|archive| {
        for i in 0..5 {
            archive
                .start_file(format!("f-{i}"), SimpleFileOptions::default())
                .unwrap();
        }
    });
    let (_tmp, mut file) = write_temp_zip(&bytes);
    let err = check_central_directory_file(&mut file, 4).unwrap_err();
    assert!(err.contains("file count"), "{err}");
    assert_eq!(check_central_directory_file(&mut file, 5).unwrap().1, 5);
}

#[test]
fn unpack_rejects_spoofed_compressed_size_exceeding_file_length() {
    let home = Home::new();
    let mut bytes = zip(|archive| {
        archive
            .start_file("a.txt", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"hello").unwrap();
    });
    // Rewrite compressed_size in the local file header and central directory to exceed bytes.len().
    let bogus = (bytes.len() as u32 + 10_000).to_le_bytes();
    if let Some(pos) = bytes.windows(4).position(|w| w == b"PK\x03\x04") {
        bytes[pos + 18..pos + 22].copy_from_slice(&bogus);
    }
    if let Some(pos) = bytes.windows(4).position(|w| w == b"PK\x01\x02") {
        bytes[pos + 20..pos + 24].copy_from_slice(&bogus);
    }
    let err = unpack(&bytes, &home.0.root).unwrap_err();
    assert!(!err.is_empty(), "spoofed compressed_size must be rejected");
}

#[cfg(unix)]
#[test]
fn move_file_refuses_symlink_destination() {
    let home = Home::new();
    let src = home.0.root.join("src.zip");
    let target = home.0.root.join("target.zip");
    let link = home.0.root.join("link.zip");
    fs::write(&src, b"new").unwrap();
    fs::write(&target, b"old").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(move_file(&src, &link, None).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"old");
}

#[test]
fn legacy_deflated_highly_compressible_package_installs_without_expanded_bytes() {
    let home = Home::new();
    let repo = Repo("Community/CodeMods".into());
    let toml = fixture_toml("1.0.0");
    let zeros = vec![0u8; 1024 * 1024];
    let bytes = zip(|archive| {
        archive
            .start_file("codemod.toml", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(toml.as_bytes()).unwrap();
        archive
            .start_file("mod.wasm", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(WASM).unwrap();
        archive
            .start_file(
                "assets/blank.dds",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        archive.write_all(&zeros).unwrap();
    });
    let (release, sums) = fixture_release(&repo, &toml, &bytes);
    assert_eq!(release.expanded_bytes, None);
    install_bytes(
        &home.0,
        &repo,
        "test-mod",
        &release,
        None,
        false,
        &[],
        sums.as_bytes(),
        &bytes,
    )
    .unwrap();
    assert_eq!(
        fs::read(home.0.root.join("codemods/test-mod/assets/blank.dds")).unwrap(),
        zeros
    );

    // Legacy packages exceeding 64 MiB expanded are still refused.
    let too_big = zip(|archive| {
        archive
            .start_file(
                "huge.bin",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .unwrap();
        let chunk = vec![0u8; 1024 * 1024];
        for _ in 0..65 {
            archive.write_all(&chunk).unwrap();
        }
    });
    let err = unpack(&too_big, &Home::new().0.root).unwrap_err();
    assert!(err.contains("64 MiB limit"), "{err}");
}

#[test]
fn recover_pending_skips_cleanup_while_install_lock_is_held() {
    let home = Home::new();
    let state = home.0.root.join(BROWSER);
    let stage = state.join("staging");
    let part_tmp = state.join(PART_TMP);
    fs::create_dir_all(&stage).unwrap();
    fs::create_dir_all(&part_tmp).unwrap();
    fs::write(stage.join("partial"), b"in-progress").unwrap();
    fs::write(part_tmp.join("p1.zip"), b"downloading").unwrap();

    let guard = lock_codemod_install(&home.0).unwrap();
    recover_pending(&home.0).unwrap();
    assert!(stage.join("partial").is_file());
    assert!(part_tmp.join("p1.zip").is_file());

    drop(guard);
    recover_pending(&home.0).unwrap();
    assert!(!stage.exists());
    assert!(!part_tmp.exists());
}

#[test]
fn unreadable_free_space_only_blocks_packages_over_confirm_threshold() {
    let err_small = check_free_space_with(
        1024,
        Err(io::Error::new(io::ErrorKind::Unsupported, "nope")),
        false,
    );
    assert_eq!(err_small.unwrap(), (1024, None));

    let err_large = check_free_space_with(
        LARGE_CONFIRM_BYTES + 1,
        Err(io::Error::new(io::ErrorKind::Unsupported, "nope")),
        true,
    );
    assert!(err_large
        .unwrap_err()
        .contains("Could not check available disk space"));

    assert!(check_free_space_with(1024, Ok(512), false)
        .unwrap_err()
        .contains("Needs"));
    assert!(check_free_space_with(LARGE_CONFIRM_BYTES + 1, Ok(512), true)
        .unwrap_err()
        .contains("Needs"));
}
