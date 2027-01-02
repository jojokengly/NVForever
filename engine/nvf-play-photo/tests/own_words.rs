//! #6511: Photo Mode's own words in the language chosen; the names the log, the test aids
//! and the settings file know things by stay English always. The language is the process's,
//! so this is the only test here that changes it. No game data.

use fnv_util::words;
use nvf_play_photo::photo_lights::{shown_label, CameraHold, PhotoLights, Row};
use nvf_play_photo::photo_mode::{Setting as PhotoSetting, Tab};
use std::path::Path;

const HOLD: CameraHold = CameraHold { heading: 0.0, pitch: 0.0, dist: 0.0, pan: [0.0; 3], free_at: None };

fn screen() -> Vec<String> {
    let mut out = Vec::new();
    let mut lights = PhotoLights::default();
    out.push(lights.shown(Row::Light));
    lights.add([0.0; 3], HOLD);
    out.extend([Row::Light, Row::On, Row::Kind, Row::Edit].map(|r| lights.shown(r)));
    out.extend([Row::Add, Row::Kind].map(|r| shown_label(r).to_string()));
    out.extend([Tab::Camera, Tab::Save].map(|t| t.label().to_string()));
    out
}

fn kept() -> Vec<String> {
    let mut lights = PhotoLights::default();
    lights.add([0.0; 3], HOLD);
    let mut out: Vec<String> = Row::ALL.iter().flat_map(|&r| [r.key().to_string(), r.label().to_string(), lights.text(r)]).collect();
    out.extend(PhotoSetting::ALL.iter().flat_map(|&s| [s.key().to_string(), s.label().to_string()]));
    out
}

#[test]
fn photo_mode_own_words_show_in_the_language_chosen_and_names_stay() {
    let problems = words::load(&[Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lang")]);
    assert!(problems.is_empty(), "{problems:?}");
    let english = screen();
    let names = kept();
    assert_eq!(english, ["None", "1 of 1", "On", "Spot", "Editing", "Add Light", "Type", "CAMERA", "SAVE"]);

    let shipped: Vec<&str> = words::languages().into_iter().map(|(id, _)| id).filter(|id| *id != words::ENGLISH).collect();
    assert!(shipped.len() >= 8, "{shipped:?}");
    let unlined = ["Type"];
    for id in &shipped {
        assert!(words::set_language(id));
        let now = screen();
        assert_eq!(now.len(), english.len());
        for (was, is) in english.iter().zip(&now) {
            if unlined.contains(&was.as_str()) {
                assert_eq!(was, is, "{id}");
            } else {
                assert!(was != is || words::has_line(was), "{id}: {was:?} is still English");
            }
        }
        assert_eq!(kept(), names, "{id}");
    }

    assert!(words::set_language("de"));
    let german = screen();
    for line in ["1 von 1", "Strahler", "KAMERA"] {
        assert!(german.iter().any(|l| l == line), "{line:?} in {german:?}");
    }
    assert_eq!(kept(), names);
}

/// #6511: Photo Mode's words kept in tables and constants have a line in every shipped
/// language file.
#[test]
fn photo_tables_words_have_a_line_in_every_language() {
    let mut ours: Vec<&str> = Vec::new();
    ours.extend(nvf_play_photo::photo_mode::Setting::ALL.map(|s| s.label()));
    ours.extend(nvf_play_photo::photo_lights::Row::ALL.map(|r| r.label()));
    for on in [false, true] {
        for other in [false, true] {
            ours.extend(nvf_play_photo::photo_mode::help_lines(on, other));
            ours.extend(nvf_play_photo::photo_mode::light_help_lines(on, other));
            ours.extend(nvf_play_photo::photo_folder::folder_help_lines(on, other));
        }
        ours.extend(nvf_play_photo::photo_path_tab::path_help_lines(on));
    }
    for s in nvf_play_photo::photo_mode::Setting::ALL {
        // The numbers among the choices (apertures, picture shapes) are the same everywhere.
        ours.extend(s.choices().unwrap_or_default().iter().copied().filter(|c| !c.contains(|c: char| c.is_ascii_digit())));
    }
    let (tables, problems) = fnv_util::words::read_dirs(&[std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lang")]);
    assert!(problems.is_empty() && tables.len() >= 8, "{problems:?}");
    for t in &tables {
        for w in ours.iter().filter(|w| !w.is_empty()) {
            let line = t.get(w).unwrap_or_else(|| panic!("{}: no line for {w:?}", t.id));
            assert_eq!(w.contains("%s"), line.contains("%s"), "{}: {line:?}", t.id);
        }
    }
}
