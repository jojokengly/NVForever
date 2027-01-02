//! #2272: the weapon type and grip scripts set reach the actor records' weapons. Synthetic
//! records only; no game data.
use super::*;
use fnv_actor::records::Weapon;
use fnv_esm::raw::{write_subrecords, Subrecord};
use fnv_game::game::RunCtx;
use fnv_script::vm::XVal;

const GUN: FormId = FormId(0x910);
const PISTOL: &str = "Pistol - Ballistic (1 Hand)";
const RIFLE: &str = "Rifle - Ballistic (2 Hand)";

fn record(sig: &[u8; 4], flags: u32, id: u32, subs: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let subs: Vec<Subrecord> = subs.iter().map(|(sig, data)| Subrecord { sig: **sig, data: data.clone(), extended: false }).collect();
    let body = write_subrecords(&subs);
    [&sig[..], &(body.len() as u32).to_le_bytes(), &flags.to_le_bytes(), &id.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &body].concat()
}

/// A game with one pistol, `AnimGun`, of HandGrip3.
fn state() -> ScriptState {
    let mut dnam = vec![0; 204];
    dnam[0] = 3;
    dnam[13] = 232;
    let gun = record(b"WEAP", 0, GUN.0, &[(b"EDID", b"AnimGun\0".to_vec()), (b"DNAM", dnam)]);
    let group = [&b"GRUP"[..], &((24 + gun.len()) as u32).to_le_bytes(), b"WEAP", &0i32.to_le_bytes(), &[0; 8], &gun].concat();
    let header = record(b"TES4", 1, 0, &[(b"HEDR", [1.34f32.to_le_bytes(), 0u32.to_le_bytes(), 0x1000u32.to_le_bytes()].concat())]);
    let plugins = Box::leak(vec![fnv_esm::Plugin::parse(&[header, group].concat(), "WeaponAnims.esm".into()).unwrap()].into_boxed_slice());
    ScriptState::over_plugins(plugins)
}

fn run(state: &mut ScriptState, body: &str) {
    let game = &mut state.rt.as_mut().unwrap().game;
    game.run_query(&format!("Begin Function {{}}\n{body}\nEnd\n"), RunCtx::default()).unwrap_or_else(|e| panic!("{body}: {e}"));
}

fn forms() -> ActorForms {
    let mut f = ActorForms::default();
    f.weapons.insert(GUN, Weapon { anim_type: Some(PISTOL.into()), grip: Some(3), ..crate::weapon_models::tests::pistol() });
    f
}

fn sync(last: &mut WeaponAnimSync, state: &ScriptState, forms: &mut ActorForms) -> BTreeMap<FormId, bool> {
    last.accept(&state.rt.as_ref().unwrap().game, forms)
}

fn of(forms: &ActorForms, id: FormId) -> (Option<&str>, Option<u8>) {
    let w = &forms.weapons[&id];
    (w.anim_type.as_deref(), w.grip)
}

#[test]
fn a_scripts_type_and_grip_are_held_and_go_with_the_session() {
    let (mut s, mut f, mut last) = (state(), forms(), WeaponAnimSync::default());
    assert!(sync(&mut last, &s, &mut f).is_empty(), "no script change, nothing to do");
    run(&mut s, "SetWeaponHandGrip 0 AnimGun");
    assert_eq!(sync(&mut last, &s, &mut f), BTreeMap::from([(GUN, false)]), "the grip alone");
    assert_eq!(of(&f, GUN), (Some(PISTOL), None), "grip 0 is the default");
    run(&mut s, "SetWeaponType 5 AnimGun\nSetWeaponHandGrip 2 AnimGun");
    assert_eq!(sync(&mut last, &s, &mut f), BTreeMap::from([(GUN, true)]));
    assert_eq!(of(&f, GUN), (Some(RIFLE), Some(2)));
    assert!(sync(&mut last, &s, &mut f).is_empty(), "the same again");
    run(&mut s, "SetWeaponType 99 AnimGun");
    sync(&mut last, &s, &mut f);
    assert_eq!(of(&f, GUN), (Some(PISTOL), Some(2)), "no such type: the record's");

    assert_eq!(sync(&mut last, &state(), &mut f), BTreeMap::from([(GUN, false)]));
    assert_eq!(of(&f, GUN), (Some(PISTOL), Some(3)), "a new session has the record's");
}

#[test]
fn a_copy_is_held_as_its_original_and_has_its_own_changes() {
    let (mut s, mut f, mut last) = (state(), forms(), WeaponAnimSync::default());
    run(&mut s, "SetWeaponHandGrip 1 AnimGun");
    let game = &mut s.rt.as_mut().unwrap().game;
    let Some(Ok(XVal::Ref(copy))) = fnv_extender::nvse::call(game, &RunCtx::default(), "tempcloneform", None, &[XVal::Ref(GUN.0)]) else { panic!("no copy") };
    fnv_extender::nvse::call(game, &RunCtx::default(), "setweapontype", None, &[XVal::Num(5.0), XVal::Ref(copy)]).unwrap().unwrap();
    let copy = FormId(copy);
    assert_eq!(sync(&mut last, &s, &mut f), BTreeMap::from([(GUN, false), (copy, true)]));
    assert_eq!((of(&f, GUN), of(&f, copy)), ((Some(PISTOL), Some(1)), (Some(RIFLE), Some(1))));
    assert_eq!(f.weapons[&copy].model, f.weapons[&GUN].model, "drawn as its original");
    assert!(sync(&mut last, &s, &mut f).is_empty());

    sync(&mut last, &state(), &mut f);
    assert!(!f.weapons.contains_key(&copy), "the copy ends with its session");
}
