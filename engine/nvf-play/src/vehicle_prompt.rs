//! Label the nearest available seat or trunk. The mod handles the key press.

use bevy::prelude::*;
use fnv_util::words::{tr, trf};

use crate::activate::{Target, Targeted, outcome::Action, pick::Source};
use crate::codemod_hooks::{
    CodemodVehicleHooks, SeatRoleView as SeatRole, VehicleSeatSnapshotView as VehicleSeatSnapshot,
    VehicleUsePromptView as VehicleUsePrompt,
};
use crate::furniture::PlayerSeat;
use crate::player::Player;

/// How close to a vehicle's chassis box (game units) the player must stand to use it.
const USE_RANGE: f32 = 150.0;
/// How far behind the chassis box the trunk point sits (game units, 0.25 m).
const TRUNK_BEHIND: f32 = 17.5;

/// What E does to a vehicle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VehicleUse {
    Driver,
    Passenger,
    BackSeat,
    Trunk,
}

impl VehicleUse {
    fn verb(self) -> &'static str {
        match self {
            VehicleUse::Driver => tr("Drive"),
            VehicleUse::Passenger => tr("Passenger Seat"),
            VehicleUse::BackSeat => tr("Back Seat"),
            VehicleUse::Trunk => tr("Open Trunk"),
        }
    }
}

/// The vehicle's rotation; a degenerate one (zero length) counts as none, as the bridge
/// places the seats (`codemod_p2d`'s `rotate_vec3_by_quat`).
fn rotation(v: &VehicleSeatSnapshot) -> Quat {
    let raw = Quat::from_array(v.rot);
    if raw.length_squared() > 1e-8 {
        raw.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn local_point(v: &VehicleSeatSnapshot, world: Vec3) -> Vec3 {
    rotation(v).inverse() * (world - Vec3::from_array(v.pos))
}

/// Distance from the local player position to the vehicle's chassis box (0 inside it).
/// A half extent's sign does not matter (`clamp` needs min <= max).
fn chassis_distance(v: &VehicleSeatSnapshot, p: Vec3) -> f32 {
    let he = Vec3::from_array(v.half_extents).abs();
    (p - p.clamp(-he, he)).length()
}

/// The use E takes on `v` for a player standing at `player`, and the chassis distance;
/// `None` when it is out of range or has no free seat and no trunk.
fn choose_use(v: &VehicleSeatSnapshot, player: Vec3) -> Option<(VehicleUse, f32)> {
    if v.use_prompt == VehicleUsePrompt::None {
        return None;
    }
    let p = local_point(v, player);
    let d = chassis_distance(v, p);
    if !d.is_finite() || d > USE_RANGE {
        return None;
    }
    let mut best: Option<(VehicleUse, f32)> = None;
    let mut consider = |u: VehicleUse, at: Vec3| {
        let dist = p.distance(at);
        if best.is_none_or(|(_, b)| dist < b) {
            best = Some((u, dist));
        }
    };
    // The first passenger seat in the mod's list is the front one, the others are back
    // seats, whatever other seats (a gunner's) come between them.
    let mut passengers = 0;
    for s in &v.seats {
        let usage = match s.role {
            SeatRole::Driver => VehicleUse::Driver,
            SeatRole::Passenger => {
                passengers += 1;
                if passengers > 1 {
                    VehicleUse::BackSeat
                } else {
                    VehicleUse::Passenger
                }
            }
            SeatRole::Gunner => continue,
        };
        if s.occupant.is_none() {
            consider(usage, Vec3::from_array(s.local_pos));
        }
    }
    if v.has_trunk {
        consider(
            VehicleUse::Trunk,
            Vec3::new(0.0, -(v.half_extents[1].abs() + TRUNK_BEHIND), 0.0),
        );
    }
    best.map(|(u, _)| (u, d))
}

fn prompt_for(v: &VehicleSeatSnapshot, u: VehicleUse, distance: f32) -> Targeted {
    let name = match u {
        VehicleUse::Trunk => trf("{name} Trunk", &[("name", &v.name)]),
        _ => v.name.clone(),
    };
    // Preserve `bound_ref` so `second-action-v04` claims keep matching the aimed reference
    // (`reticle.rs` / `codemod_second_action.rs`), while `Source::Mod` suppresses native
    // activation (`activate.rs`). Unbound synthetic vehicle prompts keep `form_id: 0`.
    Targeted {
        form_id: v.bound_ref.unwrap_or_default(),
        name,
        action: Action::Custom(match &v.use_prompt {
            VehicleUsePrompt::Label(label) => label.clone(),
            _ => u.verb().into(),
        }),
        distance,
        source: Source::Mod,
        crime: false,
        empty: false,
        through: None,
    }
}

/// Shows the vehicle prompt when nothing else is targeted, or takes exclusive
/// activation ownership when the aimed reference is a bound vehicle with an
/// available seat/trunk prompt (preventing a single `E` press from also opening
/// the underlying container).
pub(crate) fn show_vehicle_prompt(
    bridge: Option<Res<CodemodVehicleHooks>>,
    player: Option<Res<Player>>,
    seat: Option<Res<PlayerSeat>>,
    mut target: ResMut<Target>,
) {
    let (Some(bridge), Some(player)) = (bridge, player) else {
        return;
    };
    let feet = Vec3::from_array(player.feet);
    let vehicles = bridge.0.seat_snapshots();
    if let Some(mounted) = vehicles.iter().find(|v| {
        v.seats
            .iter()
            .any(|s| s.occupant == Some(fnv_sim::FormId::PLAYER_REF.0))
    }) {
        // While seated inside a bound vehicle, suppress the underlying container/activate
        // prompt for that vehicle's own reference so the HUD stays clean and `E` stays exit
        // (must run BEFORE the `seat.hold` early return because mounted vehicles hold PlayerSeat).
        if let Some(bound_ref) = mounted.bound_ref {
            if target.0.as_ref().is_some_and(|t| t.form_id == bound_ref) {
                target.0 = None;
            }
        }
        return;
    }
    if seat.is_some_and(|s| s.hold.is_some() || s.on.is_some()) {
        return;
    }
    if let Some(existing) = target.0.as_ref() {
        if existing.form_id != 0 {
            if let Some((v, u, d)) = vehicles
                .iter()
                .find(|v| v.bound_ref == Some(existing.form_id))
                .and_then(|v| choose_use(v, feet).map(|(u, d)| (v, u, d)))
            {
                target.0 = Some(prompt_for(v, u, d));
            }
        }
        return;
    }
    let best = vehicles
        .iter()
        .filter_map(|v| choose_use(v, feet).map(|(u, d)| (v, u, d)))
        .min_by(|a, b| a.2.total_cmp(&b.2));
    if let Some((v, u, d)) = best {
        target.0 = Some(prompt_for(v, u, d));
    }
}

pub(crate) struct VehiclePromptPlugin;

impl Plugin for VehiclePromptPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            show_vehicle_prompt
                .in_set(crate::PlaySet::Activation)
                .after(crate::activate::find_target)
                .before(crate::quick_loot::follow)
                .run_if(in_state(crate::PlayState::Playing)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codemod_hooks::SeatSnapshotView as SeatSnapshot;

    fn car() -> VehicleSeatSnapshot {
        let seat = |role, x, y| SeatSnapshot {
            role,
            local_pos: [x, y, 60.0],
            occupant: None,
        };
        VehicleSeatSnapshot {
            use_prompt: VehicleUsePrompt::Default,
            bound_ref: None,
            name: "Test Car".into(),
            pos: [1000.0, 2000.0, 0.0],
            rot: Quat::IDENTITY.to_array(),
            half_extents: [75.0, 180.0, 30.0],
            has_trunk: true,
            seats: vec![
                seat(SeatRole::Driver, -34.0, 24.0),
                seat(SeatRole::Passenger, 34.0, 24.0),
                seat(SeatRole::Passenger, -30.0, -36.0),
            ],
        }
    }

    #[test]
    fn custom_prompt_can_be_hidden_and_reset() {
        let mut v = car();
        let feet = Vec3::from_array(v.pos);
        let (u, d) = choose_use(&v, feet).unwrap();
        let original = prompt_for(&v, u, d).action;
        v.use_prompt = VehicleUsePrompt::Label("Board".into());
        assert_eq!(prompt_for(&v, u, d).action, Action::Custom("Board".into()));
        v.use_prompt = VehicleUsePrompt::None;
        assert!(choose_use(&v, feet).is_none());
        v.use_prompt = VehicleUsePrompt::Default;
        assert_eq!(prompt_for(&v, u, d).action, original);
    }

    #[test]
    fn prompt_names_the_vehicle_and_nearest_use() {
        let v = car();
        for (x, y, verb, name) in [
            (880., 2024., "Drive", "Test Car"),
            (1120., 2024., "Passenger Seat", "Test Car"),
            (880., 1964., "Back Seat", "Test Car"),
            (1000., 1760., "Open Trunk", "Test Car Trunk"),
        ] {
            let (usage, distance) = choose_use(&v, Vec3::new(x, y, 0.)).unwrap();
            let prompt = prompt_for(&v, usage, distance);
            assert_eq!(prompt.action, Action::Custom(verb.into()));
            assert_eq!(prompt.name, name);
        }
    }

    #[test]
    fn skips_taken_seats_and_missing_trunk() {
        let mut v = car();
        v.has_trunk = false;
        v.seats[0].occupant = Some(fnv_sim::FormId::PLAYER_REF.0);
        let feet = Vec3::new(880., 2024., 0.);
        assert_eq!(choose_use(&v, feet).unwrap().0, VehicleUse::BackSeat);
        v.seats.truncate(1);
        assert!(choose_use(&v, feet).is_none());
    }

    #[test]
    fn rotated_chassis_controls_range_and_trunk_position() {
        let mut v = car();
        v.rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2).to_array();
        let (usage, distance) = choose_use(&v, Vec3::new(1240., 2000., 0.)).unwrap();
        assert_eq!(usage, VehicleUse::Trunk);
        assert!((distance - 60.).abs() < 0.01);
        assert!(choose_use(&v, Vec3::new(1340., 2000., 0.)).is_none());
    }

    /// jojokengly's review of #8889: a zero rotation is no rotation (as the bridge places
    /// the seats), and a negative half extent measures like its positive one.
    #[test]
    fn degenerate_rotation_and_negative_extents_still_prompt() {
        let mut v = car();
        v.rot = [0.0; 4];
        let (usage, _) = choose_use(&v, Vec3::new(880., 2024., 0.)).expect("prompted");
        assert_eq!(usage, VehicleUse::Driver);
        let mut v = car();
        v.half_extents = [-75.0, -180.0, -30.0];
        let (usage, distance) = choose_use(&v, Vec3::new(880., 2024., 0.)).expect("prompted");
        assert_eq!(usage, VehicleUse::Driver);
        assert!((distance - 45.).abs() < 0.01);
        assert_eq!(choose_use(&v, Vec3::new(1000., 1760., 0.)).unwrap().0, VehicleUse::Trunk);
    }

    /// A gunner's seat between the driver's and the first passenger's does not make the
    /// front passenger seat a back seat.
    #[test]
    fn back_seats_count_passenger_seats_only() {
        let mut v = car();
        v.seats.insert(
            1,
            SeatSnapshot { role: SeatRole::Gunner, local_pos: [0.0, -60.0, 90.0], occupant: None },
        );
        assert_eq!(choose_use(&v, Vec3::new(1120., 2024., 0.)).unwrap().0, VehicleUse::Passenger);
        assert_eq!(choose_use(&v, Vec3::new(880., 1964., 0.)).unwrap().0, VehicleUse::BackSeat);
        // A taken front seat still counts: the next passenger seat stays a back seat.
        v.seats[2].occupant = Some(1);
        assert_eq!(choose_use(&v, Vec3::new(880., 1964., 0.)).unwrap().0, VehicleUse::BackSeat);
    }

    /// The prompt is a mod's own: activation must leave it alone (no `FormId(0)` reference).
    #[test]
    fn the_prompt_is_marked_as_the_mods() {
        let v = car();
        let (usage, distance) = choose_use(&v, Vec3::new(880., 2024., 0.)).unwrap();
        assert_eq!(prompt_for(&v, usage, distance).source, Source::Mod);
    }

    /// Each word of the prompt has a line in every shipped language file (`lang/`).
    #[test]
    fn prompt_words_are_translated() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lang");
        let mut files = 0;
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "toml") {
                continue;
            }
            files += 1;
            let id = p.file_stem().unwrap().to_string_lossy().to_string();
            let table = fnv_util::words::Table::parse(&id, &std::fs::read_to_string(&p).unwrap()).unwrap();
            for en in ["Drive", "Passenger Seat", "Back Seat", "Open Trunk", "{name} Trunk"] {
                assert!(table.get(en).is_some_and(|t| !t.is_empty()), "{id}: no line for {en:?}");
            }
        }
        assert!(files > 1, "no language files in {}", dir.display());
    }

    #[test]
    fn bound_vehicle_replaces_underlying_cont_prompt_for_exclusive_activation() {
        struct MockVehicleHooks(Vec<VehicleSeatSnapshot>);
        impl crate::codemod_hooks::VehicleHooks for MockVehicleHooks {
            fn seat_snapshots(&self) -> Vec<VehicleSeatSnapshot> {
                self.0.clone()
            }
            fn export_vehicles_section(
                &self,
                _sim: &crate::sim::SimState,
            ) -> Option<fnv_save::CodemodVehiclesSection> {
                None
            }
        }

        let mut v = car();
        v.bound_ref = Some(0x0012_3456);
        let mut app = App::new();
        app.insert_resource(CodemodVehicleHooks(std::sync::Arc::new(MockVehicleHooks(
            vec![v],
        ))));
        app.insert_resource(Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 0.0,
            feet: [880.0, 2024.0, 0.0],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        app.insert_resource(Target(Some(Targeted {
            form_id: 0x0012_3456,
            name: "Trunk Box".into(),
            action: Action::Open,
            distance: 40.0,
            source: Source::Collision,
            crime: false,
            empty: false,
            through: None,
        })));
        app.add_systems(Update, show_vehicle_prompt);
        app.update();

        let tgt = app.world().resource::<Target>().0.as_ref().unwrap();
        assert_eq!(tgt.source, Source::Mod);
        assert_eq!(tgt.action, Action::Custom("Drive".into()));
        assert_eq!(
            tgt.form_id, 0x0012_3456,
            "bound vehicle prompt must preserve bound_ref for second-action trunk lookup"
        );

        // Second-action lookup matches the preserved form_id while Source::Mod keeps native
        // CONT activation suppressed (R3-H01).
        let claim_target = 0x0012_3456u32;
        assert_eq!(tgt.form_id, claim_target);
        assert_eq!(tgt.source, Source::Mod);

        // Synthetic unbound vehicle prompts continue to use form_id == 0.
        let unbound = car();
        let (u, d) = choose_use(&unbound, Vec3::new(880.0, 2024.0, 0.0)).unwrap();
        let unbound_prompt = prompt_for(&unbound, u, d);
        assert_eq!(unbound_prompt.form_id, 0);
        assert_eq!(unbound_prompt.source, Source::Mod);

        // An unrelated non-bound container prompt is left completely untouched.
        app.insert_resource(Target(Some(Targeted {
            form_id: 0x0099_9999,
            name: "Other Box".into(),
            action: Action::Open,
            distance: 40.0,
            source: Source::Collision,
            crime: false,
            empty: false,
            through: None,
        })));
        app.update();
        let other = app.world().resource::<Target>().0.as_ref().unwrap();
        assert_eq!(other.source, Source::Collision);
        assert_eq!(other.form_id, 0x0099_9999);

        // While seated inside the bound vehicle (with PlayerSeat.hold active), the underlying
        // container prompt for that bound ref must be cleared so `E` exits cleanly without
        // opening the container menu.
        let mut mounted_v = car();
        mounted_v.bound_ref = Some(0x0012_3456);
        mounted_v.seats[0].occupant = Some(fnv_sim::FormId::PLAYER_REF.0);
        app.insert_resource(CodemodVehicleHooks(std::sync::Arc::new(MockVehicleHooks(
            vec![mounted_v],
        ))));
        app.insert_resource(PlayerSeat {
            hold: Some([900.0, 2000.0, 0.0]),
            ..Default::default()
        });
        app.insert_resource(Target(Some(Targeted {
            form_id: 0x0012_3456,
            name: "Test Vehicle".into(),
            action: Action::Open,
            distance: 12.0,
            source: Source::Collision,
            crime: false,
            empty: true,
            through: None,
        })));
        app.update();
        assert!(
            app.world().resource::<Target>().0.is_none(),
            "seated bound vehicle must suppress its own underlying CONT prompt even while PlayerSeat.hold is active"
        );
    }
}
