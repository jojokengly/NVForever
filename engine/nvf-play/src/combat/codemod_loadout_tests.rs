use super::*;
use crate::PlayerCamera;
use crate::aim_zoom::{AimZoom, LENS_MAIN_SHARE, Scope, ZOOM_SECONDS, zoom};
use crate::codemod_hooks::{CodemodFxHooks, EquipmentLoadoutView, OwnerScopeKey, RenderFxHooks};
use bevy::ecs::system::RunSystemOnce;
use fnv_esm::raw::{Subrecord, write_subrecords};
use fnv_game::game::RunCtx;
use fnv_script::vm::XVal;
use fnv_sim::{SimConfig, World};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const GUN_A: FormId = FormId(0xa40);
const GUN_B: FormId = FormId(0xa41);
const PROJECTILE: FormId = FormId(0xa43);
const AMMO: FormId = FormId(0xa48);
const ACTOR: FormId = FormId(0xa44);
const SHOOTER: FormId = FormId(0xa45);
const TARGET: FormId = FormId(0xa46);
const CELL: FormId = FormId(0xa47);

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Subrecord {
    Subrecord { sig: *sig, data, extended: false }
}

fn z(text: &str) -> Vec<u8> {
    [text.as_bytes(), &[0]].concat()
}

fn record(sig: &[u8; 4], id: FormId, subs: &[Subrecord]) -> Vec<u8> {
    let body = write_subrecords(subs);
    [
        &sig[..],
        &(body.len() as u32).to_le_bytes(),
        &0u32.to_le_bytes(),
        &id.0.to_le_bytes(),
        &[0; 4],
        &15u16.to_le_bytes(),
        &[0; 2],
        &body,
    ]
    .concat()
}

fn group(label: [u8; 4], kind: i32, body: &[u8]) -> Vec<u8> {
    [
        &b"GRUP"[..],
        &((24 + body.len()) as u32).to_le_bytes(),
        &label,
        &kind.to_le_bytes(),
        &[0; 8],
        body,
    ]
    .concat()
}

fn weapon(id: FormId, name: &str, sight_fov: f32) -> Vec<u8> {
    let mut dn = vec![0; 204];
    dn[..4].copy_from_slice(&3u32.to_le_bytes());
    dn[4..8].copy_from_slice(&1f32.to_le_bytes());
    dn[8..12].copy_from_slice(&1f32.to_le_bytes());
    dn[28..32].copy_from_slice(&sight_fov.to_le_bytes());
    dn[36..40].copy_from_slice(&PROJECTILE.0.to_le_bytes());
    dn[42] = 1;
    let cr = [0u16.to_le_bytes().to_vec(), vec![0; 2], 0f32.to_le_bytes().to_vec(), vec![0; 8]].concat();
    let data = [
        0i32.to_le_bytes().to_vec(),
        100i32.to_le_bytes().to_vec(),
        1f32.to_le_bytes().to_vec(),
        20i16.to_le_bytes().to_vec(),
        vec![10],
    ]
    .concat();
    record(
        b"WEAP",
        id,
        &[
            sub(b"EDID", z(name)),
            sub(b"DNAM", dn),
            sub(b"DATA", data),
            sub(b"CRDT", cr),
            sub(b"NAM0", AMMO.0.to_le_bytes().to_vec()),
        ],
    )
}

fn placed(id: FormId, y: f32) -> Vec<u8> {
    let pose = [0f32, y, 0.0, 0.0, 0.0, 0.0].into_iter().flat_map(f32::to_le_bytes).collect();
    record(b"ACHR", id, &[sub(b"NAME", ACTOR.0.to_le_bytes().to_vec()), sub(b"DATA", pose)])
}

fn plugin() -> fnv_esm::Plugin {
    let header = record(b"TES4", FormId(0), &[sub(b"HEDR", [1.34f32.to_le_bytes(), 0u32.to_le_bytes(), 0xb00u32.to_le_bytes()].concat())]);
    let npc = |id, name| {
        record(b"NPC_", id, &[sub(b"EDID", z(name)), sub(b"DATA", [1000i32.to_le_bytes().to_vec(), vec![5; 7]].concat())])
    };
    let npcs = [npc(FormId::PLAYER_BASE, "Player"), npc(ACTOR, "LoadoutActor")].concat();
    let weapons = [
        weapon(GUN_A, "LoadoutGunA", 55.0),
        weapon(GUN_B, "LoadoutGunB", 45.0),
    ]
    .concat();
    let mut pd = vec![0; 84];
    pd[2..4].copy_from_slice(&1u16.to_le_bytes());
    pd[8..12].copy_from_slice(&1000f32.to_le_bytes());
    pd[12..16].copy_from_slice(&5000f32.to_le_bytes());
    let proj = record(b"PROJ", PROJECTILE, &[sub(b"EDID", z("LoadoutProjectile")), sub(b"DATA", pd)]);
    let ammo = record(
        b"AMMO",
        AMMO,
        &[
            sub(b"EDID", z("LoadoutAmmo")),
            sub(
                b"DAT2",
                [1u32.to_le_bytes().to_vec(), PROJECTILE.0.to_le_bytes().to_vec(), 0f32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec(), 1f32.to_le_bytes().to_vec()].concat(),
            ),
        ],
    );
    let cell = record(b"CELL", CELL, &[sub(b"EDID", z("LoadoutCell")), sub(b"DATA", vec![1])]);
    let refs = [placed(SHOOTER, -100.0), placed(TARGET, 80.0)].concat();
    let children = group(CELL.0.to_le_bytes(), 6, &group(CELL.0.to_le_bytes(), 9, &refs));
    let cells = group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, children].concat()));
    fnv_esm::Plugin::parse(
        &[
            header,
            group(*b"NPC_", 0, &npcs),
            group(*b"WEAP", 0, &weapons),
            group(*b"AMMO", 0, &ammo),
            group(*b"PROJ", 0, &proj),
            group(*b"CELL", 0, &cells),
        ]
        .concat(),
        "CodemodLoadout.esm".into(),
    )
    .unwrap()
}

#[derive(Clone, Copy, Debug)]
struct TestEntry {
    weapon: u32,
    mods: u8,
    instance: [u8; 16],
    view: EquipmentLoadoutView,
}

#[derive(Default)]
struct TestFxState {
    entries: BTreeMap<String, TestEntry>,
    suppress_vanilla_scope: bool,
}

#[derive(Clone, Default)]
struct TestFxBridge(Arc<Mutex<TestFxState>>);

impl TestFxBridge {
    fn new() -> Self {
        Self::default()
    }
    fn hooks(&self) -> CodemodFxHooks {
        CodemodFxHooks(Arc::new(self.clone()))
    }
    fn set(&self, owner: &str, weapon: FormId, view: EquipmentLoadoutView) {
        let mut s = self.0.lock().unwrap();
        s.entries.retain(|_, old| (old.weapon, old.mods, old.instance) == (weapon.0, 0, [1; 16]));
        s.entries.insert(owner.to_owned(), TestEntry { weapon: weapon.0, mods: 0, instance: [1; 16], view });
    }
    fn clear(&self, owner: &str) {
        self.0.lock().unwrap().entries.remove(owner);
    }
    fn set_suppress_vanilla_scope(&self, on: bool) {
        self.0.lock().unwrap().suppress_vanilla_scope = on;
    }
}

impl RenderFxHooks for TestFxBridge {
    fn suppress_vanilla_scope(&self) -> bool {
        self.0.lock().unwrap().suppress_vanilla_scope
    }
    fn hud_hidden(&self, _part: &str) -> bool {
        false
    }
    fn captured_owner(&self, _app_open: bool) -> Option<OwnerScopeKey> {
        None
    }
    fn equipment_loadout(&self, weapon: u32, mods: u8) -> Option<EquipmentLoadoutView> {
        let s = self.0.lock().unwrap();
        let mut it = s.entries.values().filter(|e| e.weapon == weapon && e.mods == mods);
        let first = *it.next()?;
        let mut out = first.view;
        for e in it {
            if e.instance != first.instance {
                continue;
            }
            out.damage = (out.damage * e.view.damage).min(10.0);
            out.recoil = (out.recoil * e.view.recoil).min(10.0);
            out.spread = (out.spread * e.view.spread).min(10.0);
            if e.view.custom_optic {
                out.custom_optic = true;
                out.open_sight = e.view.open_sight;
                out.sight_fov = e.view.sight_fov;
            }
        }
        Some(out)
    }
    fn refresh_equipment(&self, inv: Option<&fnv_sim::inventory::Inventory>) {
        let mut s = self.0.lock().unwrap();
        s.entries.retain(|_, e| {
            inv.is_some_and(|i| {
                let item = FormId(e.weapon);
                i.equipment_id(item) == Some(e.instance) && i.equipped_mods(item) == e.mods
            })
        });
    }
}

fn base_loadout() -> EquipmentLoadoutView {
    EquipmentLoadoutView {
        damage: 1.0,
        recoil: 1.0,
        spread: 1.0,
        custom_optic: false,
        open_sight: false,
        sight_fov: 55.0,
    }
}

fn query(a: &mut App, body: &str) -> XVal {
    a.world_mut().resource_scope(|world, mut script: Mut<ScriptState>| {
        let mut sim = world.resource_mut::<SimState>();
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            rt.game.run_query(&format!("Begin Function {{}}\n{body}\nEnd"), RunCtx::default()).unwrap()
        })
    })
}

fn combat_app(bridge: Option<&TestFxBridge>) -> App {
    let plugins = Box::leak(vec![plugin()].into_boxed_slice());
    let script = ScriptState::over_plugins(plugins);
    let game = &script.rt.as_ref().unwrap().game;
    let (forms, refs) = (game.world.forms, game.world.placed);
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fnv")).unwrap(),
    ));
    let mut a = App::new();
    if let Some(b) = bridge {
        a.insert_resource(b.hooks());
    }
    a.insert_resource(script)
        .insert_resource(SimState { forms, refs, world: World::new(forms, refs, SimConfig::default()) })
        .insert_resource(PlayWorld(crate::PlayData {
            lo,
            schema,
            index: Box::leak(Box::default()),
            world: 0,
            interior: None,
            eye: [0.0; 3],
            heading_deg: 0.0,
            pitch_deg: 0.0,
            auto_walk: 0.0,
            start_at_cell_spot: false,
            packages: false,
        }))
        .insert_resource(Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 64.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        })
        .init_resource::<PlayerControl>()
        .init_resource::<MoveIntent>()
        .init_resource::<PlayerLimbs>()
        .init_resource::<Time>()
        .init_resource::<PhysState>()
        .init_resource::<CombatStats>()
        .init_resource::<HitFeedback>()
        .init_resource::<ActorParts>()
        .init_resource::<WeaponAnim>()
        .init_resource::<ShotVisuals>()
        .init_resource::<crate::dismember::Dismemberment>()
        .init_resource::<held_grenade_probe::Probe>()
        .add_message::<ActorFire>()
        .add_message::<ActorStrike>()
        .add_message::<ShotFired>()
        .add_message::<PlaySound>()
        .add_message::<ScaledSound>()
        .add_message::<ActorHit>()
        .add_message::<ActorPush>()
        .add_message::<ImpactFx>()
        .add_message::<WeaponBroken>()
        .add_message::<Knockback>()
        .add_message::<ExplosionFx>()
        .add_message::<crate::world_sounds::ImpactPicked>()
        .add_message::<crate::RefChanged>()
        .add_message::<CasingFx>()
        .add_message::<LoopSound>()
        .add_message::<ForcedHitReaction>()
        .add_systems(Startup, init_combat)
        .add_systems(Update, (sync_codemod_scene, equip_sync, fire, actor_attacks, fly).chain());
    a.update();
    a.world_mut().resource_scope(|world, mut script: Mut<ScriptState>| {
        let mut sim = world.resource_mut::<SimState>();
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            rt.game.world.get(FormId::PLAYER_REF).unwrap().cell = Some(CELL);
            rt.game.player_entered(Some(CELL));
        });
    });
    query(&mut a, "Player.SetPos X 0\nPlayer.SetPos Y 0\nPlayer.SetPos Z 0\nref target\nlet target := StringToRef \"00000A46\"\ntarget.SetAV Health 1000");
    {
        let mut phys = a.world_mut().resource_mut::<PhysState>();
        phys.world.set_actor_volume(TARGET.0, crate::hitvol::volume_for([-15.0, 65.0, 0.0], [15.0, 95.0, 100.0], false));
        phys.world.update_queries();
    }
    a
}

fn target_health(a: &mut App) -> f64 {
    let XVal::Num(h) = query(a, "ref target\nlet target := StringToRef \"00000A46\"\nSetFunctionValue (target.GetAV Health)") else {
        panic!("numeric health");
    };
    h
}

fn equip_player(a: &mut App, weapon: FormId, mods: u8) {
    {
        let mut sim = a.world_mut().resource_mut::<SimState>();
        if sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_none_or(|i| i.count(AMMO) < 10) {
            sim.world.add_item(FormId::PLAYER_REF, AMMO, 50).unwrap();
        }
        if sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_none_or(|i| i.count(weapon) == 0) {
            sim.world.add_item(FormId::PLAYER_REF, weapon, 1).unwrap();
        }
        sim.world.equip(FormId::PLAYER_REF, weapon).unwrap();
        sim.world.inventory_mut(FormId::PLAYER_REF).unwrap().identify_equipped(weapon, [1;16]);
        if mods != 0 {
            sim.world.inventory_mut(FormId::PLAYER_REF).unwrap().map_equipped(weapon, |e| fnv_sim::inventory::Extra { mods, ..e });
        }
    }
    a.world_mut().run_system_once(equip_sync).unwrap();
}

fn step(a: &mut App) -> Vec<ActorHit> {
    a.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs_f64(1.0 / 60.0));
    a.update();
    a.world_mut().resource_mut::<Messages<ActorHit>>().drain().collect()
}

#[test]
fn combat_syncs_scene_from_phase3c_bridge_and_clears_on_retire() {
    let bridge = TestFxBridge::new();
    let a = combat_app(Some(&bridge));
    assert!(a.world().resource::<Combat>().scene.is_some());
    assert!(bridge.equipment_loadout(GUN_A.0, 0).is_none());

    bridge.set("sync-test", GUN_A, EquipmentLoadoutView { damage: 2.0, ..base_loadout() });
    assert_eq!(bridge.equipment_loadout(GUN_A.0, 0).unwrap().damage, 2.0);
    bridge.clear("sync-test");
    assert!(bridge.equipment_loadout(GUN_A.0, 0).is_none());

    // Late-inserted CodemodFxHooks also syncs onto Combat via sync_codemod_scene.
    let mut b = combat_app(None);
    assert!(b.world().resource::<Combat>().scene.is_none());
    b.insert_resource(TestFxBridge::new().hooks());
    step(&mut b);
    assert!(b.world().resource::<Combat>().scene.is_some());
}

#[test]
fn codemod_loadout_scales_live_player_shot_damage_without_npc_or_weapon_leakage() {
    let bridge = TestFxBridge::new();
    let mut a = combat_app(Some(&bridge));
    a.world_mut().resource_mut::<Combat>().no_spread = true;
    a.world_mut().resource_mut::<WeaponAnim>().ready = true;
    equip_player(&mut a, GUN_A, 0);

    // Baseline player shot (no loadout): 20 damage.
    let h0 = target_health(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = true;
    step(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = false;
    for _ in 0..10 {
        step(&mut a);
    }
    let baseline_loss = h0 - target_health(&mut a);
    assert!(baseline_loss > 0.0);

    // Apply 1.5x player damage loadout on GUN_A (mods=0). Global form stays 20.
    bridge.set("loadout-a", GUN_A, EquipmentLoadoutView { damage: 1.5, ..base_loadout() });
    assert_eq!(a.world().resource::<Combat>().forms.weapons[&GUN_A].base_damage, 20);

    // Fire GUN_A while 1.5x loadout is active, then swap mid-flight to GUN_B (0.5x loadout).
    let h1 = target_health(&mut a);
    if let Some(cy) = a.world_mut().resource_mut::<Combat>().cycle.as_mut() {
        cy.phase = Phase::Ready;
    }
    a.world_mut().resource_mut::<PlayerControl>().trigger = true;
    step(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = false;
    assert_eq!(a.world().resource::<Combat>().in_flight(), 1);
    bridge.set("loadout-b", GUN_B, EquipmentLoadoutView { damage: 0.5, ..base_loadout() });
    equip_player(&mut a, GUN_B, 0);
    for _ in 0..10 {
        step(&mut a);
    }
    let gun_a_loss = h1 - target_health(&mut a);
    assert!((gun_a_loss - baseline_loss * 1.5).abs() < 1e-3, "expected 1.5x ({}) got {gun_a_loss}", baseline_loss * 1.5);

    // Fire GUN_B (0.5x): must not inherit GUN_A's 1.5x.
    let h2 = target_health(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = true;
    step(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = false;
    for _ in 0..10 {
        step(&mut a);
    }
    let gun_b_loss = h2 - target_health(&mut a);
    assert!((gun_b_loss - baseline_loss * 0.5).abs() < 1e-3, "expected 0.5x ({}) got {gun_b_loss}", baseline_loss * 0.5);

    // NPC firing GUN_A must ignore player's 1.5x loadout (no NPC leakage).
    let h3 = target_health(&mut a);
    a.world_mut().write_message(ActorFire {
        shooter: SHOOTER,
        weapon: GUN_A,
        origin: [0.0, 0.0, 64.0],
        aim: [0.0, 1.0, 0.0],
        cone: 0.0,
        muzzle: None,
        harmless: false,
        sure: None,
    });
    for _ in 0..10 {
        step(&mut a);
    }
    let npc_loss = h3 - target_health(&mut a);
    assert!((npc_loss - baseline_loss).abs() < 1e-3, "NPC must deal baseline {baseline_loss}, got {npc_loss}");

    // Retiring mod_b immediately restores GUN_B to baseline 1.0x player shot damage.
    bridge.clear("loadout-b");
    let h4 = target_health(&mut a);
    if let Some(cy) = a.world_mut().resource_mut::<Combat>().cycle.as_mut() {
        cy.phase = Phase::Ready;
    }
    a.world_mut().resource_mut::<PlayerControl>().trigger = true;
    step(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = false;
    for _ in 0..10 {
        step(&mut a);
    }
    let restored_loss = h4 - target_health(&mut a);
    assert!((restored_loss - baseline_loss).abs() < 1e-3, "expected restored {baseline_loss}, got {restored_loss}");
}

#[test]
fn codemod_loadout_scales_player_spread_and_recoil_and_resets_when_cleared() {
    let bridge = TestFxBridge::new();
    let mut a = combat_app(Some(&bridge));
    // Camera Recoil is off by default on main; enable it without soft-recoil
    // easing so each shot applies its full view kick on the shot frame.
    a.init_resource::<crate::inertia::MovementInertia>();
    {
        let mut inertia = a.world_mut().resource_mut::<crate::inertia::MovementInertia>();
        inertia.camera_recoil = true;
        inertia.recoil = false;
    }
    a.world_mut().resource_mut::<WeaponAnim>().ready = true;
    equip_player(&mut a, GUN_A, 0);

    // Step once with trigger off to populate baseline crosshair_cone / player_spread / vats_cone.
    step(&mut a);
    let base_cone = a.world().resource::<Combat>().crosshair_cone.unwrap();
    let base_spread = a.world().resource::<Combat>().player_spread.unwrap();
    let base_vats = a.world().resource::<Combat>().vats_cone.unwrap();
    assert!(base_cone > 0.0 && base_spread > 0.0);

    // Baseline recoil on 1st shot.
    a.world_mut().resource_mut::<PlayerControl>().trigger = true;
    step(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = false;
    let base_pitch = a.world().resource::<Player>().pitch;
    let base_climb = a.world().resource::<Combat>().kick.climb_deg;
    assert!(base_pitch > 0.0 && base_climb > 0.0);

    // Reset player kick & cooldown, apply 0.25x spread and 0.5x recoil on GUN_A (mods=0).
    {
        let w = a.world_mut();
        w.resource_mut::<Player>().pitch = 0.0;
        w.resource_mut::<Player>().heading = 0.0;
        let mut c = w.resource_mut::<Combat>();
        c.kick = Kick::default();
        c.kick_rng = SplitMix(5);
        c.kick_left = [0.0; 2];
        c.kick_back_goal = [0.0; 2];
        c.kick_back = [crate::ease::Spring::default(); 2];
        if let Some(cy) = c.cycle.as_mut() {
            cy.phase = Phase::Ready;
        }
    }
    bridge.set("spread-recoil", GUN_A, EquipmentLoadoutView { spread: 0.25, recoil: 0.5, ..base_loadout() });
    step(&mut a);
    let scaled_cone = a.world().resource::<Combat>().crosshair_cone.unwrap();
    let scaled_spread = a.world().resource::<Combat>().player_spread.unwrap();
    let scaled_vats = a.world().resource::<Combat>().vats_cone.unwrap();
    assert!((scaled_cone - base_cone * 0.25).abs() < 1e-4);
    assert!((scaled_spread - base_spread * 0.25).abs() < 1e-4);
    assert!((scaled_vats - base_vats * 0.25).abs() < 1e-4);

    a.world_mut().resource_mut::<PlayerControl>().trigger = true;
    step(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = false;
    let scaled_pitch = a.world().resource::<Player>().pitch;
    let scaled_climb = a.world().resource::<Combat>().kick.climb_deg;
    assert!((scaled_pitch - base_pitch * 0.5).abs() < 1e-5, "{scaled_pitch} vs {}", base_pitch * 0.5);
    assert!((scaled_climb - base_climb * 0.5).abs() < 1e-4, "{scaled_climb} vs {}", base_climb * 0.5);

    // Zero recoil produces zero view kick; clearing restores 1.0x spread/recoil.
    bridge.set("spread-recoil", GUN_A, EquipmentLoadoutView { spread: 0.0, recoil: 0.0, ..base_loadout() });
    {
        let w = a.world_mut();
        w.resource_mut::<Player>().pitch = 0.0;
        w.resource_mut::<Player>().heading = 0.0;
        let mut c = w.resource_mut::<Combat>();
        c.kick = Kick::default();
        c.kick_rng = SplitMix(5);
        c.kick_left = [0.0; 2];
        c.kick_back_goal = [0.0; 2];
        c.kick_back = [crate::ease::Spring::default(); 2];
        if let Some(cy) = c.cycle.as_mut() {
            cy.phase = Phase::Ready;
        }
    }
    // Step once with trigger released so the semi-auto cycle clears `held` before firing.
    step(&mut a);
    {
        let c = a.world().resource::<Combat>();
        assert_eq!(c.cycle.as_ref().map(|cy| cy.phase), Some(Phase::Ready));
        assert_eq!(c.kick.climb_deg, 0.0);
        assert_eq!(c.kick.bloom, 0.0);
        assert_eq!(c.kick.burst, 0);
    }
    a.world_mut().resource_mut::<PlayerControl>().trigger = true;
    step(&mut a);
    a.world_mut().resource_mut::<PlayerControl>().trigger = false;
    assert_eq!(a.world().resource::<Player>().pitch, 0.0);
    assert_eq!(a.world().resource::<Player>().heading, 0.0);
    let zero_recoil = a.world().resource::<Combat>();
    assert_eq!(zero_recoil.kick.burst, 1);
    assert!(zero_recoil.kick.bloom > 0.0);
    assert_eq!(zero_recoil.kick.climb_deg, 0.0);
    assert_eq!(zero_recoil.kick.climb_yaw_deg, 0.0);
    assert_eq!(zero_recoil.kick_left, [0.0; 2]);
    assert_eq!(zero_recoil.kick_back_goal, [0.0; 2]);
    assert_eq!(zero_recoil.kick_back, [crate::ease::Spring::default(); 2]);
    assert_eq!(zero_recoil.crosshair_cone, Some(0.0));

    bridge.clear("spread-recoil");
    step(&mut a);
    // The attachment multiplier clears immediately. The last shot still
    // contributes bloom to the crosshair until the weapon settles.
    let restored = a.world().resource::<Combat>();
    assert!((restored.player_spread.unwrap() - base_spread).abs() < 1e-4);
    assert!((restored.vats_cone.unwrap() - base_vats).abs() < 1e-4);
    assert!(restored.crosshair_cone.unwrap() > base_cone);
    for _ in 0..180 {
        if a.world().resource::<Combat>().kick.settled() {
            break;
        }
        step(&mut a);
    }
    assert!(a.world().resource::<Combat>().kick.settled());
    assert!((a.world().resource::<Combat>().crosshair_cone.unwrap() - base_cone).abs() < 1e-4);
}

#[test]
fn custom_optic_enables_ads_and_dual_scope_scoped_without_fake_overlay_and_grip_preserves_vanilla_fov() {
    let bridge = TestFxBridge::new();
    let mut combat = Combat::for_test_sighted_gun(GUN_A, 55.0);
    combat.forms.weapons.insert(GUN_B, WeaponStats { sight_fov: 45.0, ..Default::default() });
    combat.scene = Some(bridge.hooks());
    assert!(!combat.player_weapon_scoped(None));
    assert_eq!(combat.sight_fov_with(None), Some((GUN_A, 55.0)));

    // Grip-only loadout (custom_optic: false, valid sight_fov = 20.0) must preserve vanilla Sight FOV (55.0) and unscoped state.
    bridge.set("optic-test", GUN_A, EquipmentLoadoutView { sight_fov: 20.0, ..base_loadout() });
    assert!(!combat.player_weapon_scoped(None));
    assert_eq!(combat.sight_fov_with(None), Some((GUN_A, 55.0)));

    // An open-window sight changes the aim point and FOV without activating the dual-render scope.
    bridge.set(
        "optic-test",
        GUN_A,
        EquipmentLoadoutView { custom_optic: true, open_sight: true, sight_fov: 52.0, ..base_loadout() },
    );
    assert!(!combat.player_weapon_scoped(None));
    assert_eq!(combat.sight_fov_with(None), Some((GUN_A, 52.0)));

    // Attach custom optic on normally unscoped GUN_A (no Has Scope, no scope_nif).
    bridge.set(
        "optic-test",
        GUN_A,
        EquipmentLoadoutView { custom_optic: true, sight_fov: 22.0, ..base_loadout() },
    );
    assert!(combat.player_weapon_scoped(None), "Dual-render scope consumers must see custom optic weapon as scoped");
    assert_eq!(combat.sight_fov_with(None), Some((GUN_A, 22.0)));

    // Swapping to GUN_B must not leak GUN_A's optic or Sight FOV.
    combat.weapon = Some(GUN_B);
    combat.equipped = Some(Some(GUN_B));
    assert!(!combat.player_weapon_scoped(None));
    assert_eq!(combat.sight_fov_with(None), Some((GUN_B, 45.0)));

    // Switch back to GUN_A and verify AimZoom ADS + no fake Scope 2D overlay + no suppression leakage.
    combat.weapon = Some(GUN_A);
    combat.equipped = Some(Some(GUN_A));
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
        .insert_state(PlayState::Playing)
        .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(ZOOM_SECONDS)))
        .init_resource::<AimZoom>()
        .init_resource::<Scope>()
        .insert_resource(bridge.hooks())
        .insert_resource(combat)
        .insert_resource(WeaponAnim { ready: true, ..default() })
        .insert_resource(PlayerControl { weapon_out: true, aiming: true, ..default() })
        .add_systems(Update, zoom);
    app.world_mut().spawn((PlayerCamera, Projection::Perspective(PerspectiveProjection { fov: crate::free_cam::vertical_fov(75.0), ..default() })));

    app.update();
    app.update();
    let z = app.world().resource::<AimZoom>();
    assert!(z.aimed);
    assert_eq!(z.sight, Some(crate::free_cam::vertical_fov(22.0)));
    assert_eq!(z.blend, 1.0);
    assert!((z.main_share_for_test() - 1.0).abs() < 1e-6);
    let scope = app.world().resource::<Scope>();
    assert!(!scope.on, "custom optic on unscoped weapon must not raise a fake 2D Scope overlay");
    assert_eq!(scope.model, None);

    // When the dual-render scope suppresses vanilla scope, AimZoom uses LENS_MAIN_SHARE for the main camera.
    bridge.set_suppress_vanilla_scope(true);
    app.update();
    assert!((app.world().resource::<AimZoom>().main_share_for_test() - LENS_MAIN_SHARE).abs() < 1e-6);

    // Retiring custom optic on GUN_A restores unscoped 1.0 main zoom even if the dual-render scope suppression flag lingers.
    bridge.clear("optic-test");
    app.update();
    assert!(!app.world().resource::<Combat>().player_weapon_scoped(None));
    assert_eq!(app.world().resource::<Combat>().sight_fov_with(None), Some((GUN_A, 55.0)));
    assert!((app.world().resource::<AimZoom>().main_share_for_test() - 1.0).abs() < 1e-6);
}
