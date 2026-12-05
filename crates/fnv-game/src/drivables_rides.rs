//! Session-backed NPC ride requests and host transition hooks.

use std::collections::BTreeMap;

use fnv_script::vm::{Value, XVal};
use fnv_sim::FormId;

use crate::functions::{Args, Ctx};
use crate::Game;

const PLAYER: FormId = FormId::PLAYER_REF;

#[derive(Debug, Clone, Copy)]
pub struct RideVehicle {
    pub seats: u8,
    pub ready: bool,
}

#[derive(Debug)]
pub enum RideGoal {
    Route(Vec<RoutePoint>),
    Wander,
    Destination(FormId),
    Chase(FormId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RideEnd {
    Arrived = 0,
    Aborted = 1,
    Stopped = 2,
    DriverLost = 3,
    Wrecked = 4,
    Handover = 5,
    WorldReset = 6,
    Robbed = 7,
}

#[derive(Debug, Clone)]
pub struct RoutePoint {
    pub position: [f32; 3],
    pub mark: Option<(String, f64)>,
}

#[derive(Debug)]
pub struct Ride {
    pub driver: FormId,
    pub goal: RideGoal,
    pub pending: bool,
    pub speed: Option<f64>,
    pub aggression: f64,
    pub player_seat: Option<u8>,
    next_point: usize,
    wait: Option<f64>,
}

impl Ride {
    fn state(&self) -> u8 {
        if self.pending {
            return 1;
        }
        match self.goal {
            RideGoal::Route(_) => 2,
            RideGoal::Wander => 3,
            RideGoal::Destination(_) => 4,
            RideGoal::Chase(_) => 5,
        }
    }
}

#[derive(Debug, Default)]
pub struct DrivablesRides {
    /// Phase 1 registered vehicle references and Phase 3 availability snapshots.
    pub vehicles: BTreeMap<FormId, RideVehicle>,
    pub rides: BTreeMap<FormId, Ride>,
    /// Occupied one-based seats published by the Phase 2/3 occupancy owner.
    pub occupied_seats: BTreeMap<FormId, Vec<u8>>,
    pub routes: BTreeMap<String, Vec<RoutePoint>>,
    /// The motion policy requested by DrvStopRide, for the host to consume.
    pub stopped_motion: BTreeMap<FormId, bool>,
    recording: Option<(String, Vec<RoutePoint>)>,
}

fn route_key(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_')))
    .then(|| name.to_ascii_lowercase())
}

impl DrivablesRides {
    /// Discard requests that refer to dynamic references absent in the loaded world.
    pub(crate) fn for_world(mut self, world: &fnv_sim::World<'_>) -> Self {
        let exists = |id: FormId| !id.is_dynamic() || world.peek(id).is_some_and(|r| !r.deleted());
        self.vehicles.retain(|&vehicle, _| exists(vehicle));
        self.occupied_seats.retain(|&vehicle, _| exists(vehicle));
        self.stopped_motion.retain(|&vehicle, _| exists(vehicle));
        self.rides.retain(|&vehicle, ride| {
            exists(vehicle)
                && exists(ride.driver)
                && match ride.goal {
                    RideGoal::Destination(target) | RideGoal::Chase(target) => exists(target),
                    RideGoal::Route(_) | RideGoal::Wander => true,
                }
        });
        self
    }

    /// Record a sample from the host's current mounted transform.
    pub fn sample_route(&mut self, position: [f32; 3]) -> bool {
        let Some((_, points)) = self.recording.as_mut() else {
            return false;
        };
        if !position.iter().all(|v| v.is_finite()) {
            return false;
        }
        points.push(RoutePoint {
            position,
            mark: None,
        });
        true
    }

    fn player_ride(&self) -> Option<FormId> {
        self.rides
            .iter()
            .find_map(|(&id, ride)| ride.player_seat.map(|_| id))
    }
}

impl Game<'_> {
    /// Accept a ride from scripts or Phase 5B traffic. The host owns movement.
    pub fn start_drivable_ride(&mut self, vehicle: FormId, driver: FormId, goal: RideGoal) -> bool {
        let state = &self.drivables_rides;
        let Some(&spec) = state.vehicles.get(&vehicle) else {
            return false;
        };
        if vehicle == driver
            || driver == PLAYER
            || !self.present(vehicle)
            || !self.present(driver)
            || self.is_dead(driver)
            || self.def_following(driver, |_| false).is_none()
            || state
                .rides
                .iter()
                .any(|(&id, ride)| id != vehicle && ride.driver == driver)
        {
            return false;
        }

        let state = &mut self.drivables_rides;
        if let Some(ride) = state.rides.get_mut(&vehicle) {
            if ride.driver != driver {
                return false;
            }
            ride.goal = goal;
            ride.next_point = 0;
            ride.wait = None;
        } else {
            state.rides.insert(
                vehicle,
                Ride {
                    driver,
                    goal,
                    pending: !spec.ready,
                    speed: None,
                    aggression: 1.0,
                    player_seat: None,
                    next_point: 0,
                    wait: None,
                },
            );
        }
        state.stopped_motion.remove(&vehicle);
        true
    }

    /// Publish that a pending vehicle is ready, then notify a queued passenger.
    pub fn activate_drivable_ride(&mut self, vehicle: FormId) -> bool {
        let state = &mut self.drivables_rides;
        let Some(ride) = state.rides.get_mut(&vehicle) else {
            return false;
        };
        if !std::mem::take(&mut ride.pending) {
            return false;
        }
        if let Some(spec) = state.vehicles.get_mut(&vehicle) {
            spec.ready = true;
        }
        if let Some(seat) = ride.player_seat {
            if state
                .occupied_seats
                .get(&vehicle)
                .is_some_and(|seats| seats.contains(&seat))
            {
                ride.player_seat = None;
            } else {
                self.passenger_event("Drv:OnPassengerEnter", vehicle);
            }
        }
        true
    }

    fn seat_drivable_player(&mut self, vehicle: FormId, seat: u8) -> bool {
        let state = &mut self.drivables_rides;
        if let Some(existing) = state.player_ride() {
            return existing == vehicle
                && (seat == 0 || state.rides[&existing].player_seat == Some(seat));
        }
        let (Some(spec), Some(ride)) =
            (state.vehicles.get(&vehicle), state.rides.get_mut(&vehicle))
        else {
            return false;
        };
        let occupied = |seat| {
            state
                .occupied_seats
                .get(&vehicle)
                .is_some_and(|seats| seats.contains(&seat))
        };
        let selected = if seat == 0 {
            (1..=spec.seats).find(|&seat| !occupied(seat))
        } else {
            (seat <= spec.seats && !occupied(seat)).then_some(seat)
        };
        let Some(seat) = selected else { return false };
        ride.player_seat = Some(seat);
        if !ride.pending {
            self.passenger_event("Drv:OnPassengerEnter", vehicle);
        }
        true
    }

    /// Cancel a pending seat or leave an occupied one.
    pub fn leave_drivable_passenger_seat(&mut self, vehicle: FormId) -> bool {
        let Some(ride) = self.drivables_rides.rides.get_mut(&vehicle) else {
            return false;
        };
        if ride.player_seat.take().is_none() {
            return false;
        }
        if !ride.pending {
            self.passenger_event("Drv:OnPassengerExit", vehicle);
        }
        true
    }

    fn passenger_event(&mut self, event: &str, vehicle: FormId) {
        self.dispatch_event(
            event,
            vec![XVal::Ref(vehicle.0), XVal::Ref(PLAYER.0)],
            Some(vehicle),
        );
    }

    /// Report a world transition from the seat/physics host after it has occurred.
    pub fn finish_drivable_ride(
        &mut self,
        vehicle: FormId,
        reason: RideEnd,
        retain_motion: bool,
    ) -> bool {
        let state = &mut self.drivables_rides;
        let Some(ride) = state.rides.remove(&vehicle) else {
            return false;
        };
        if reason == RideEnd::Stopped {
            state.stopped_motion.insert(vehicle, retain_motion);
        }
        let args = vec![XVal::Ref(vehicle.0), XVal::Ref(ride.driver.0)];
        if !ride.pending && ride.player_seat.is_some() {
            if reason == RideEnd::Arrived {
                self.dispatch_event("Drv:OnRideArrive", args.clone(), Some(vehicle));
            }
            self.passenger_event("Drv:OnPassengerExit", vehicle);
        }
        let mut end = args;
        end.push(XVal::Num(f64::from(reason as u8)));
        self.dispatch_event("Drv:OnRideEnd", end, Some(vehicle));
        true
    }

    /// Advance the route cursor and emit a mark once after entering its wait state.
    pub fn reach_drivable_waypoint(&mut self, vehicle: FormId, index: usize) -> bool {
        let Some(ride) = self.drivables_rides.rides.get_mut(&vehicle) else {
            return false;
        };
        let RideGoal::Route(points) = &ride.goal else {
            return false;
        };
        if ride.pending || ride.wait.is_some() || index != ride.next_point {
            return false;
        }
        let Some(point) = points.get(index) else {
            return false;
        };
        ride.next_point += 1;
        if let Some((name, wait)) = &point.mark {
            ride.wait = (*wait != 0.0).then_some(*wait);
            let args = vec![
                XVal::Ref(vehicle.0),
                XVal::Ref(ride.driver.0),
                XVal::Str(name.clone()),
                XVal::Num(if *wait == 0.0 { 0.0 } else { 1.0 }),
            ];
            self.dispatch_event("Drv:OnRideWaypoint", args, Some(vehicle));
        }
        true
    }

    /// Advance a timed mark; an indefinite wait requires DrvContinueRide.
    pub fn tick_drivable_waypoint_wait(&mut self, vehicle: FormId, seconds: f64) {
        if !seconds.is_finite() || seconds <= 0.0 {
            return;
        }
        if let Some(ride) = self.drivables_rides.rides.get_mut(&vehicle) {
            if let Some(wait) = ride.wait.filter(|wait| *wait > 0.0) {
                ride.wait = (wait > seconds).then_some(wait - seconds);
            }
        }
    }

    fn record_drivable_route(&mut self, args: &Args) -> usize {
        if args.is_empty() {
            let Some((name, points)) = self.drivables_rides.recording.take() else {
                return 0;
            };
            let count = points.len();
            self.drivables_rides.routes.insert(name, points);
            return count;
        }
        let Some(name) = args.peek_str(0).and_then(route_key) else {
            return 0;
        };
        if self.drivables_rides.recording.is_some() {
            return 0;
        }
        self.drivables_rides.recording = Some((name, Vec::new()));
        1
    }

    fn mark_drivable_route(&mut self, args: &Args) -> bool {
        let Some(name) = args.peek_str(0).filter(|name| !name.trim().is_empty()) else {
            return false;
        };
        let wait = args.num_or(1, 0.0);
        let Ok(player) = self.world.get(PLAYER) else {
            return false;
        };
        if !wait.is_finite() || !self.drivables_rides.sample_route(player.pos) {
            return false;
        }
        if let Some(point) = self
            .drivables_rides
            .recording
            .as_mut()
            .and_then(|(_, points)| points.last_mut())
        {
            point.mark = Some((name.to_owned(), wait));
        }
        true
    }
}

fn target(args: &Args, index: usize, fallback: Option<FormId>) -> Option<FormId> {
    if args.len() > index {
        args.opt_form(index)
    } else {
        fallback
    }
}

fn unsigned(args: &Args, index: usize, max: u8) -> Option<u8> {
    if args.len() <= index {
        return Some(0);
    }
    let n = args.num(index).ok()?;
    (n.fract() == 0.0 && (0.0..=f64::from(max)).contains(&n)).then_some(n as u8)
}

pub(crate) fn call(game: &mut Game, ctx: &Ctx, args: &Args) -> Result<Value, String> {
    let caller = ctx.on.or(ctx.self_ref);
    let value = match ctx.opcode {
        0x42D8..=0x42DA => {
            let Some((vehicle, driver)) = args.opt_form(0).zip(args.opt_form(1)) else {
                return Ok(Value::ZERO);
            };
            let goal = match ctx.opcode {
                0x42D8 if args.len() == 2 => Some(RideGoal::Wander),
                0x42D8 => args
                    .peek_str(2)
                    .and_then(route_key)
                    .and_then(|key| game.drivables_rides.routes.get(&key))
                    .filter(|points| !points.is_empty())
                    .cloned()
                    .map(RideGoal::Route),
                0x42D9 => args
                    .opt_form(2)
                    .filter(|&id| game.world.placed.get(id).is_some() && game.present(id))
                    .map(RideGoal::Destination),
                0x42DA => args
                    .opt_form(2)
                    .filter(|&id| {
                        id != vehicle
                            && game.present(id)
                            && (id == PLAYER
                                || game.drivables_rides.vehicles.contains_key(&id)
                                || game.def_following(id, |_| false).is_some())
                    })
                    .map(RideGoal::Chase),
                _ => unreachable!(),
            };
            Value::bool(goal.is_some_and(|goal| game.start_drivable_ride(vehicle, driver, goal)))
        }
        0x42DB => Value::bool(
            target(args, 0, caller)
                .zip(unsigned(args, 1, 1))
                .is_some_and(|(vehicle, motion)| {
                    game.finish_drivable_ride(vehicle, RideEnd::Stopped, motion == 1)
                }),
        ),
        0x42DC..=0x42DE => {
            let ride = args
                .opt_form(0)
                .and_then(|id| game.drivables_rides.rides.get(&id));
            match ctx.opcode {
                0x42DC => Value::Num(ride.map_or(0.0, |ride| f64::from(ride.state()))),
                0x42DD => Value::Ref(ride.map_or(0, |ride| ride.driver.0)),
                _ => Value::Ref(
                    ride.and_then(|ride| match ride.goal {
                        RideGoal::Chase(target) => Some(target.0),
                        _ => None,
                    })
                    .unwrap_or(0),
                ),
            }
        }
        0x42DF | 0x42E0 => {
            let ride = args
                .opt_form(0)
                .and_then(|id| game.drivables_rides.rides.get_mut(&id))
                .filter(|ride| !ride.pending);
            let n = args
                .num(1)
                .ok()
                .filter(|value| value.is_finite() && *value >= 0.0);
            Value::bool(ride.zip(n).is_some_and(|(ride, n)| {
                if ctx.opcode == 0x42DF {
                    ride.speed = Some(n);
                } else {
                    ride.aggression = n;
                }
                true
            }))
        }
        0x40EC => Value::bool(
            target(args, 1, caller)
                .zip(unsigned(args, 0, u8::MAX))
                .is_some_and(|(vehicle, seat)| game.seat_drivable_player(vehicle, seat)),
        ),
        0x40ED => Value::Num(game.record_drivable_route(args) as f64),
        0x40EE => Value::bool(game.mark_drivable_route(args)),
        0x40EF => {
            let fallback = caller
                .filter(|id| game.drivables_rides.rides.contains_key(id))
                .or_else(|| game.drivables_rides.player_ride());
            Value::bool(
                target(args, 0, fallback)
                    .and_then(|id| game.drivables_rides.rides.get_mut(&id))
                    .is_some_and(|ride| ride.wait.take().is_some()),
            )
        }
        _ => unreachable!(),
    };
    Ok(value)
}
