use super::*;
use crate::outfits::tests::{appearance_world, game, OTHER};
use fnv_actor::resolve::{slot, Appearance, BipedModels};
use fnv_game::game::Game;
use fnv_script::vm::XVal;
use fnv_sim::{FormStore, RefTable, SimConfig, World};

const PIPBOY: FormId = FormId(0x00015038);
const ADDON: FormId = FormId(4);

fn fixture() -> (ActorWorld, Game<'static>) {
    let mut world = appearance_world();
    let mut pipboy = world.actors.armors.remove(&FormId(1)).unwrap();
    pipboy.slots = slot::PIPBOY;
    pipboy.worn = [Some("devices/wrist.nif".into()), None];
    world.actors.armors.insert(PIPBOY, pipboy);
    let game = game(World::new(
        Box::leak(Box::new(FormStore::default())),
        Box::leak(Box::new(RefTable::default())),
        SimConfig::default(),
    ));
    (world, game)
}

fn set_path(game: &mut Game<'_>, armor: FormId, sex: u8, path: &str) {
    fnv_extender::nvse::call(
        game,
        &Default::default(),
        "setbipedmodelpathalt",
        None,
        &[XVal::Ref(armor.0), XVal::Num(f64::from(sex)), XVal::Str(path.into())],
    )
    .unwrap()
    .unwrap();
}

fn key(world: &ActorWorld, game: &Game<'_>) -> BipedModels {
    equipped_biped_models(&world.actors, &[PIPBOY], game)
}

fn resolve(world: &ActorWorld, female: bool, models: &BipedModels) -> Appearance {
    world.changes.lock().unwrap().entry(FormId::PLAYER_REF.0).or_default().female = Some(female);
    world.resolve_as_with_biped_models(OTHER.0, FormId::PLAYER_REF.0, Some(&[PIPBOY]), None, models).unwrap()
}

fn model(appearance: &Appearance, id: FormId) -> &str {
    &appearance.parts.iter().find(|p| p.form == id && p.role == "armor").unwrap().model
}

#[test]
fn equipped_list_tracks_replacement_edits_and_omitted_list_clear() {
    let (mut world, mut game) = fixture();
    let list = FormId(71);
    let replacement = FormId(72);
    let mut piece = world.actors.armors[&ADDON].clone();
    piece.slots = slot::LEFT_HAND;
    world.actors.armors.insert(replacement, piece);
    game.data.upsert_runtime_form_meta(PIPBOY, *b"ARMO", None, None, None);
    game.data.upsert_runtime_form_meta(list, *b"FLST", None, None, None);
    game.form_lists.insert(list, vec![replacement]);
    set_path(&mut game, replacement, 0, "devices/glove.nif");
    let call = |game: &mut Game<'_>, name: &str, args: &[XVal]| {
        fnv_extender::nvse::call(game, &Default::default(), name, None, args).unwrap().unwrap();
    };
    assert!(key(&world, &game).is_empty());
    call(&mut game, "setbipedmodellist", &[XVal::Ref(PIPBOY.0), XVal::Ref(list.0)]);
    let changed = key(&world, &game);
    assert_eq!(changed.addons[&PIPBOY], [replacement]);
    let a = resolve(&world, false, &changed);
    assert_eq!(model(&a, replacement), r"meshes\devices\glove.nif");
    assert!(!a.parts.iter().any(|p| p.form == ADDON));

    call(&mut game, "listaddform", &[XVal::Ref(list.0), XVal::Ref(ADDON.0)]);
    let edited = key(&world, &game);
    assert_eq!(edited.addons[&PIPBOY], [replacement, ADDON]);
    assert_eq!(model(&resolve(&world, false, &edited), ADDON), r"meshes\pack.nif");

    // Explicit zero is ignored. Only an omitted argument stores the null reference.
    call(&mut game, "setbipedmodellist", &[XVal::Ref(PIPBOY.0), XVal::Num(0.0)]);
    assert_eq!(key(&world, &game), edited);
    call(&mut game, "setbipedmodellist", &[XVal::Ref(PIPBOY.0)]);
    let cleared = key(&world, &game);
    assert!(cleared.addons[&PIPBOY].is_empty());
    assert!(cleared.models.is_empty());
    let a = resolve(&world, false, &cleared);
    assert!(!a.parts.iter().any(|p| p.form == ADDON || p.form == replacement));

    // Numeric session fields are also accepted by the renderer.
    let field = (PIPBOY, "BIPL/".to_owned());
    game.field_overrides.insert(field.clone(), XVal::Num(f64::from(list.0)));
    assert_eq!(key(&world, &game), edited);
    game.field_overrides.insert(field.clone(), XVal::Num(0.0));
    assert_eq!(key(&world, &game), cleared);
    game.field_overrides.insert(field, XVal::Num(f64::NAN));
    assert!(key(&world, &game).is_empty());
}

#[test]
fn biped_model_paths_replace_both_sexes_and_follow_first_person_variants() {
    let (mut world, mut game) = fixture();
    // An addon with no authored model must still be able to acquire a worn mesh.
    world.actors.armors.get_mut(&ADDON).unwrap().worn = [None, None];
    set_path(&mut game, ADDON, 0, "devices/pack.nif");
    set_path(&mut game, PIPBOY, 0, "panels/Male.NIF");
    fnv_extender::nvse::call(
        &mut game, &Default::default(), "setbipedmodelpath", None,
        &[XVal::Str(r"Meshes\panels\Female.NIF".into()), XVal::Num(1.0), XVal::Ref(PIPBOY.0)],
    ).unwrap().unwrap();

    let models = key(&world, &game);
    let male = resolve(&world, false, &models);
    let female = resolve(&world, true, &models);
    assert_eq!(model(&male, PIPBOY), r"meshes\panels\male.nif");
    assert_eq!(model(&female, PIPBOY), r"meshes\panels\female.nif");
    assert_eq!(model(&female, ADDON), r"meshes\devices\pack.nif");
    let (first, _) = first_person::appearance(&world.actors, &female, |path| path == r"meshes\panels\female1st.nif");
    assert_eq!(model(&first, PIPBOY), r"meshes\panels\female1st.nif");
    let (first, _) = first_person::appearance(&world.actors, &female, |_| false);
    assert_eq!(model(&first, PIPBOY), r"meshes\panels\female.nif");
}

#[test]
fn biped_model_path_rebuild_key_tracks_effective_worn_paths_and_restores_the_control() {
    let (world, mut game) = fixture();
    let authored = key(&world, &game);
    assert!(authored.is_empty());
    let control = world.resolve_as(OTHER.0, FormId::PLAYER_REF.0, Some(&[PIPBOY]), None).unwrap();
    assert_eq!(model(&control, PIPBOY), r"meshes\devices\wrist.nif");
    assert_eq!(model(&resolve(&world, true, &authored), PIPBOY), r"meshes\devices\wrist.nif");

    set_path(&mut game, PIPBOY, 2, "world/ground.nif");
    set_path(&mut game, FormId(99), 0, "unworn.nif");
    assert_eq!(key(&world, &game), authored);

    set_path(&mut game, PIPBOY, 0, "panels/Male.NIF");
    let changed = key(&world, &game);
    assert_ne!(changed, authored);
    assert_eq!(key(&world, &game), changed);
    set_path(&mut game, PIPBOY, 0, r"Meshes\Panels\male.nif");
    set_path(&mut game, PIPBOY, 1, "");
    assert_eq!(key(&world, &game), changed);
    assert_eq!(model(&resolve(&world, true, &changed), PIPBOY), r"meshes\panels\male.nif");

    set_path(&mut game, PIPBOY, 0, "devices/wrist.nif");
    assert_eq!(key(&world, &game), authored);
    set_path(&mut game, PIPBOY, 0, "");
    let cleared = key(&world, &game);
    assert_eq!(cleared, authored);
    assert_eq!(
        serde_json::to_vec(&resolve(&world, false, &cleared)).unwrap(),
        serde_json::to_vec(&control).unwrap(),
    );
}
