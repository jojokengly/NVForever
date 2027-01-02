//! Which systems are running now, and on which thread, for the stall watch (stall_watch.rs,
//! #9544). A player's game hung for good under a loading screen; the log's last line was only
//! that of the last system that logged, and the stage or render set a thread is in
//! (bevy_render `nvf_waits.rs`) holds hundreds of systems.
//!
//! [`install`] puts every system of the schedules it is given in a [`Marked`], which notes on
//! a [`Slot`] of its own that the system runs, or that its commands are being applied (spawns,
//! component hooks and observers run there, not in the system), with the thread and how deep
//! it is: an exclusive system that runs a schedule has that schedule's systems a step deeper.
//! [`running`] names the deepest one of each thread.
//!
//! - **What is not marked**: a system's run conditions and what Bevy itself does between two
//!   systems; systems added after [`install`]. While a condition hangs, its thread shows the
//!   system it runs under, or none.
//! - **When it is done** [design]: in the run after one whose log says that no frame came for a
//!   while ([`wanted`]). A hang at the same place names its system the second time; every other
//!   run has Bevy's systems as they are, at no cost, and the stall's line says that nothing was
//!   marked ([`unmarked`]).
//! - **What it costs**: about 3 % of a frame in the Tops at 20:00, 0.36 ms (12.78 against 12.42)
//!   [observed: measured, remote test machine (GTX 1050, i7-7700HQ, 640x360), 2026-12-29].
//!   Nearly all of it is the wrapping: with the marks themselves written only while the game
//!   started or loaded it was still 0.32 ms (11.34 against 11.02, the same machine) [observed].
//!   Each run and each applying of commands goes through two more boxes [hypothesis: the
//!   memory they are read from]. So the systems are wrapped or not, and a wrapped one always
//!   marks itself. No clock and no lock; names are made once, at the start, and nobody reads
//!   the marks until no frame has come for a second.
//! - The names are paths of functions in this program and Bevy's: nothing of the player's.
//! - `NVF_SYSTEM_MARKS=1` marks in every run, to hunt a stall; `=0` in none.

use bevy::ecs::change_detection::{CheckChangeTicks, Tick};
use bevy::ecs::schedule::{InternedSystemSet, Schedules, SystemWithAccess};
use bevy::ecs::system::{RunSystemError, ScheduleSystem, System, SystemAccess, SystemIn, SystemStateFlags};
use bevy::ecs::world::unsafe_world_cell::UnsafeWorldCell;
use bevy::ecs::world::DeferredWorld;
use bevy::prelude::*;
use bevy::utils::prelude::DebugName;
use std::any::TypeId;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};

/// The last run's log says that no frame came for a while (crash.rs, before the app is built).
static STALLED_BEFORE: AtomicBool = AtomicBool::new(false);
/// [`install`] wrapped systems.
static MARKED: AtomicBool = AtomicBool::new(false);

/// The last run stalled.
pub fn stalled_before() {
    STALLED_BEFORE.store(true, Relaxed);
}

/// Whether this run's systems are to be marked.
pub fn wanted() -> bool {
    wanted_by(std::env::var("NVF_SYSTEM_MARKS").ok().as_deref(), STALLED_BEFORE.load(Relaxed))
}

fn wanted_by(value: Option<&str>, stalled_before: bool) -> bool {
    match value.map(str::trim) {
        Some("0") => false,
        Some("1") => true,
        _ => stalled_before,
    }
}

/// Said in place of the systems when none is marked.
pub fn unmarked() -> Option<&'static str> {
    (!MARKED.load(Relaxed)).then_some("not marked (they are in the run after a stall, or with NVF_SYSTEM_MARKS=1)")
}

/// Set in a slot while the system's commands are applied.
const APPLYING: u32 = 1 << 8;
/// A slot's thread (its place in [`THREADS`]) from this bit on; the depth below [`APPLYING`],
/// from 1 (0: the system does not run).
const THREAD_SHIFT: u32 = 9;

/// A marked system: its name for the log, and whether it runs.
struct Slot {
    schedule: String,
    name: String,
    now: AtomicU32,
}

static SLOTS: Mutex<Vec<Arc<Slot>>> = Mutex::new(Vec::new());
/// The threads that ran a marked system, by name.
static THREADS: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local! {
    static THREAD: u32 = {
        let mut threads = THREADS.lock().unwrap_or_else(PoisonError::into_inner);
        let name = std::thread::current().name().unwrap_or("a thread").to_string();
        threads.push(match name.as_str() {
            "main" => "main thread".to_string(),
            "Render thread" => "render thread".to_string(),
            _ => name,
        });
        threads.len() as u32 - 1
    };
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// A system inside until dropped, by a panic too.
struct Inside<'a>(&'a Slot);

impl Slot {
    fn enter(&self, what: u32) -> Inside<'_> {
        let depth = DEPTH.get() + 1;
        DEPTH.set(depth);
        self.now.store(depth.min(APPLYING - 1) | what | THREAD.with(|t| t << THREAD_SHIFT), Relaxed);
        Inside(self)
    }
}

impl Drop for Inside<'_> {
    fn drop(&mut self) {
        self.0.now.store(0, Relaxed);
        DEPTH.set(DEPTH.get() - 1);
    }
}

/// The deepest marked system of each thread that runs one: `main thread in PostUpdate:
/// <system>`, or `… applying the commands of <system>`.
pub fn running() -> Vec<String> {
    let slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let threads = THREADS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut deepest: Vec<Option<(u32, String)>> = vec![None; threads.len()];
    for slot in slots.iter() {
        let now = slot.now.load(Relaxed);
        let depth = now & (APPLYING - 1);
        let thread = (now >> THREAD_SHIFT) as usize;
        if depth == 0 || thread >= threads.len() || deepest[thread].as_ref().is_some_and(|(d, _)| *d >= depth) {
            continue;
        }
        let what = if now & APPLYING != 0 { "applying the commands of " } else { "" };
        deepest[thread] = Some((depth, format!("{} in {}: {what}{}", threads[thread], slot.schedule, slot.name)));
    }
    deepest.into_iter().flatten().map(|(_, line)| line).collect()
}

/// A system that notes when it runs; everything else is the system's own.
struct Marked {
    system: ScheduleSystem,
    slot: Arc<Slot>,
}

impl System for Marked {
    type In = ();
    type Out = ();

    fn name(&self) -> DebugName {
        self.system.name()
    }

    fn system_type(&self) -> TypeId {
        self.system.system_type()
    }

    fn flags(&self) -> SystemStateFlags {
        self.system.flags()
    }

    unsafe fn run_unsafe(&mut self, input: SystemIn<'_, Self>, world: UnsafeWorldCell) -> Result<(), RunSystemError> {
        let _inside = self.slot.enter(0);
        // SAFETY: the caller keeps `System::run_unsafe`'s rules for the access `initialize`
        // gave, which is the wrapped system's own; this touches nothing of the world.
        unsafe { self.system.run_unsafe(input, world) }
    }

    fn apply_deferred(&mut self, world: &mut World) {
        let _inside = self.slot.enter(APPLYING);
        self.system.apply_deferred(world);
    }

    fn queue_deferred(&mut self, world: DeferredWorld) {
        self.system.queue_deferred(world);
    }

    fn initialize(&mut self, world: &mut World) -> SystemAccess {
        self.system.initialize(world)
    }

    fn check_change_tick(&mut self, check: CheckChangeTicks) {
        self.system.check_change_tick(check);
    }

    fn default_system_sets(&self) -> Vec<InternedSystemSet> {
        self.system.default_system_sets()
    }

    fn get_last_run(&self) -> Tick {
        self.system.get_last_run()
    }

    fn set_last_run(&mut self, last_run: Tick) {
        self.system.set_last_run(last_run);
    }
}

/// Mark every system of `world`'s schedules, before any of them has run (a schedule that has
/// is left as it is). How many were marked.
pub fn install(world: &mut World) -> usize {
    let Some(mut schedules) = world.get_resource_mut::<Schedules>() else { return 0 };
    let mut slots = SLOTS.lock().unwrap_or_else(PoisonError::into_inner);
    let before = slots.len();
    for (_, schedule) in schedules.iter_mut() {
        let label = format!("{:?}", schedule.label());
        let systems = &mut schedule.graph_mut().systems;
        if systems.is_initialized() {
            continue;
        }
        let keys: Vec<_> = systems.iter().map(|(key, ..)| key).collect();
        for key in keys {
            let Some(node) = systems.get_mut(key) else { continue };
            let slot = Arc::new(Slot { schedule: label.clone(), name: node.name().to_string(), now: AtomicU32::new(0) });
            // Out of its node for the moment it takes to put it in the new one.
            let old = std::mem::replace(node, SystemWithAccess::new(Box::new(IntoSystem::into_system(|| {}))));
            *node = SystemWithAccess::new(Box::new(Marked { system: Box::new(old), slot: slot.clone() }));
            slots.push(slot);
        }
    }
    MARKED.store(true, Relaxed);
    slots.len() - before
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::schedule::{ScheduleLabel, SingleThreadedExecutor};

    #[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
    struct Outer;
    #[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
    struct Inner;
    #[derive(Resource, Default)]
    struct Seen(Vec<String>);
    #[derive(Component)]
    struct Spawned;

    /// This thread's line only: other tests run marked systems beside this one.
    fn here() -> Vec<String> {
        let me = std::thread::current().name().unwrap().to_string();
        running().into_iter().filter(|l| l.starts_with(&format!("{me} in "))).collect()
    }

    fn looks(mut seen: ResMut<Seen>, mut commands: Commands) {
        seen.0.extend(here());
        commands.queue(|world: &mut World| {
            let line = here();
            world.resource_mut::<Seen>().0.extend(line);
            world.spawn(Spawned);
        });
    }

    fn runs_inner(world: &mut World) {
        world.run_schedule(Inner);
        let line = here();
        world.resource_mut::<Seen>().0.extend(line);
    }

    #[derive(Resource, Default)]
    struct Order(Vec<&'static str>);

    /// Both schedules on one thread, as the game's (main.rs `SingleThreadedSchedulesPlugin`).
    fn world_with_schedules() -> World {
        let mut world = World::new();
        let mut schedules = Schedules::default();
        for mut schedule in [Schedule::new(Outer), Schedule::new(Inner)] {
            schedule.set_executor(SingleThreadedExecutor::new());
            schedules.insert(schedule);
        }
        world.insert_resource(schedules);
        world.init_resource::<Seen>();
        world.init_resource::<Order>();
        world
    }

    #[test]
    fn the_deepest_system_of_a_thread_is_named_and_whether_its_commands_are_applied() {
        let mut world = world_with_schedules();
        let mut schedules = world.resource_mut::<Schedules>();
        schedules.add_systems(Outer, runs_inner);
        schedules.add_systems(Inner, looks);
        assert_eq!(install(&mut world), 2);
        world.run_schedule(Outer);
        let me = std::thread::current().name().unwrap().to_string();
        let path = "nvforever::system_marks::tests";
        let seen = &world.resource::<Seen>().0;
        assert_eq!(
            *seen,
            [
                format!("{me} in Inner: {path}::looks"),
                format!("{me} in Inner: applying the commands of {path}::looks"),
                format!("{me} in Outer: {path}::runs_inner"),
            ],
            "the system, its commands, and the one around them again once they ended"
        );
        assert!(here().is_empty(), "nothing runs any more");
        assert_eq!(world.query::<&Spawned>().iter(&world).count(), 1, "the commands were applied");
    }

    #[test]
    fn systems_are_marked_in_the_run_after_a_stall_unless_told() {
        assert_eq!([false, true].map(|stalled| wanted_by(None, stalled)), [false, true]);
        assert_eq!([false, true].map(|stalled| wanted_by(Some(""), stalled)), [false, true]);
        assert_eq!([false, true].map(|stalled| wanted_by(Some("1"), stalled)), [true, true]);
        assert_eq!([false, true].map(|stalled| wanted_by(Some(" 0 "), stalled)), [false, false]);
    }

    #[test]
    fn a_marked_schedule_keeps_its_order_conditions_and_change_detection() {
        #[derive(Resource, Default)]
        struct Value(u32);
        fn first(mut o: ResMut<Order>, mut commands: Commands) {
            o.0.push("first");
            commands.spawn(Spawned);
        }
        // Sees what `first` spawned: the commands applied between them (`ApplyDeferred`).
        fn second(mut o: ResMut<Order>, spawned: Query<(), Added<Spawned>>) {
            o.0.push(if spawned.is_empty() { "second, nothing new" } else { "second" });
        }
        fn never(mut o: ResMut<Order>) {
            o.0.push("never");
        }
        fn changed(mut o: ResMut<Order>, v: Res<Value>) {
            o.0.push(if v.is_changed() { "changed" } else { "same" });
        }
        let mut world = world_with_schedules();
        world.init_resource::<Value>();
        world.resource_mut::<Schedules>().add_systems(Outer, (first, second, never.run_if(|| false), changed).chain());
        assert_eq!(install(&mut world), 4);
        world.run_schedule(Outer);
        world.run_schedule(Outer);
        world.resource_mut::<Value>().0 += 1;
        world.run_schedule(Outer);
        assert_eq!(world.resource::<Order>().0, ["first", "second", "changed", "first", "second", "same", "first", "second", "changed"]);
        assert_eq!(install(&mut world), 0, "a schedule that has run is left as it is");
    }

    #[test]
    fn a_panic_ends_the_mark() {
        let mut world = world_with_schedules();
        world.resource_mut::<Schedules>().add_systems(Outer, || panic!("on purpose"));
        install(&mut world);
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| world.run_schedule(Outer)));
        assert!(run.is_err());
        assert!(here().is_empty());
        assert_eq!(DEPTH.get(), 0);
    }
}
