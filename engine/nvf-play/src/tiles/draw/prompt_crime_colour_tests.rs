//! #9093: with the HUD drawn from its tiles, the activation prompt over something another
//! owns ("Steal") draws in the HUD's alternative colour, as the hand-built prompt's crime
//! colour does [documented: GECK wiki IsCrimeOrEnemy, "the red color of the crosshair or
//! the activation prompt"; reticle.md §6].

use super::{pieces, Select};
use crate::interface;
use fnv_game::ui_hud::{self, Shown, Texts};
use fnv_ui::{MemSource, Ui};

fn plain(_font: f64, s: &str, _wrap: Option<f64>) -> (f64, f64) {
    (s.len() as f64 * 12.0, 24.0)
}

/// [design] The prompt box as the vanilla file shapes it: the key and the verb under
/// `Info/justify_center_hotrect`, with no colour of their own, in a `<rect>` whose `alpha`
/// is the text button prefab's 0 (`text_box.xml`): until #11194 that hid them.
fn prompt_hud() -> (Ui, fnv_ui::TileId) {
    let src = MemSource::default().with(
        "hud.xml",
        r#"<menu name="HUDMainMenu"><alpha>255</alpha>
          <rect name="Info">
            <rect name="justify_center_hotrect"><alpha>0</alpha><string> </string>
              <text name="button_text"><string> </string><visible>1</visible><alpha>255</alpha></text>
              <text name="PCShortcutLabel"><string> </string><visible>1</visible><alpha>255</alpha></text>
            </rect>
          </rect>
        </menu>"#,
    );
    let mut ui = Ui::new();
    let menu = ui.load_menu(&src, "hud.xml").unwrap();
    ui.update();
    (ui, menu)
}

/// The tile path's texts for one prompt, as `HudTiles::texts` builds them.
fn texts(verb: &str, crime: bool) -> Texts {
    Texts {
        radiation_word: String::new(),
        radiation_value: String::new(),
        xp_label: String::new(),
        xp_level_up: String::new(),
        needs: std::array::from_fn(|_| String::new()),
        sneak: None,
        sneak_warning: false,
        prompt_key: Some("E)".into()),
        prompt_verb: Some(verb.into()),
        target_crime: crime,
        frame: ui_hud::Frame {
            prompt: Some(ui_hud::Prompt {
                name: "Coffee Mug".into(),
                weight: "1".into(),
                value: "2".into(),
                empty: false,
                locked: false,
                lock_text: "Locked".into(),
                item: true,
                height: 42.0,
            }),
            ..Default::default()
        },
    }
}

/// #11194: both are among the drawn pieces, though the box they stand in has `alpha` 0.
#[test]
fn the_prompts_key_and_word_draw_over_a_box_of_alpha_0() {
    let (mut ui, menu) = prompt_hud();
    let select = || Select::Whole { kept: &[], strip: None };
    ui_hud::write(&mut ui, Shown { root: true, info: true, ..Default::default() }, &texts("Open", false));
    ui.update();
    for t15 in [false, true] {
        let (drawn, _) = pieces(&ui, menu, &plain, select(), t15);
        assert_eq!(super::prompt_words(&ui, &drawn), Some(["E)".to_string(), "Open".to_string()]));
    }
    // With nothing under the crosshair the box is hidden, and they with it.
    let mut none = texts("Open", false);
    (none.prompt_key, none.prompt_verb, none.frame.prompt) = (None, None, None);
    ui_hud::write(&mut ui, Shown { root: true, info: true, ..Default::default() }, &none);
    ui.update();
    assert_eq!(super::prompt_words(&ui, &pieces(&ui, menu, &plain, select(), false).0), None);
}

/// The colours the key and the verb draw in after one write.
fn prompt_colours(ui: &mut Ui, menu: fnv_ui::TileId, verb: &str, crime: bool) -> Vec<[f32; 3]> {
    ui_hud::write(ui, Shown { root: true, info: true, ..Default::default() }, &texts(verb, crime));
    ui.update();
    let (drawn, _) = pieces(ui, menu, &plain, Select::Whole { kept: &[], strip: None }, false);
    ["button_text", "PCShortcutLabel"]
        .iter()
        .map(|name| {
            let tile = ui.find_tile(&format!("HUDMainMenu/Info/justify_center_hotrect/{name}")).expect("the prompt tile");
            let piece = drawn.iter().find(|p| p.tile == tile).expect("the prompt tile draws");
            [piece.colour[0], piece.colour[1], piece.colour[2]]
        })
        .collect()
}

#[test]
fn the_tile_huds_steal_prompt_draws_in_the_alternative_colour() {
    let hud = interface::hud_rgb().map(|c| f32::from(c) / 255.0);
    let alt = crate::reticle::crime_colour().to_srgba();
    let alt = [alt.red, alt.green, alt.blue];
    let (mut ui, menu) = prompt_hud();
    // Each prompt in turn, so a crime prompt's colour does not stay on the one after it.
    for (verb, crime, colour) in [("Take", false, hud), ("Steal", true, alt), ("Take", false, hud)] {
        assert_eq!(prompt_colours(&mut ui, menu, verb, crime), vec![colour; 2], "{verb}");
    }
}
