use super::*;

#[test]
fn script_host_check_list_and_package() {
    const EXAMPLE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/codemods/hello-script"
    );
    let folder = Path::new(EXAMPLE);
    let checked = run(Cmd::Check {
        folder: folder.into(),
    })
    .unwrap();
    assert_eq!(checked["runtime"], "script-host");
    assert_eq!(checked["scripts"], json!(["main.lua"]));
    assert!(checked["exports"]
        .as_array()
        .unwrap()
        .contains(&json!("on-event")));

    let temp = tempfile::tempdir().unwrap();
    let listed = run(Cmd::List {
        home: HomeArg {
            home: Some(temp.path().into()),
        },
        data_dir: None,
        codemod: Some(folder.into()),
        no_codemods: false,
    })
    .unwrap();
    assert_eq!(listed["runtimes"]["hello-script"], "script-host");
    assert_eq!(listed["load_order"], json!(["hello-script"]));

    let zip = temp.path().join("hello-script.zip");
    run(Cmd::Package {
        folder: folder.into(),
        out: Some(zip.clone()),
    })
    .unwrap();
    let archive = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    assert_eq!(
        archive
            .file_names()
            .map(|s| s.unwrap().into_owned())
            .collect::<Vec<_>>(),
        [
            "NVForever/CodeMods/hello-script/codemod.toml",
            "NVForever/CodeMods/hello-script/main.lua",
        ]
    );
}
