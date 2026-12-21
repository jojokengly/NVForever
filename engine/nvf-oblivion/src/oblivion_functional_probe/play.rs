//! Use the installed references named by the local fixture catalog as aim
//! inputs. The crosshair result is read independently by the observer.
use super::*;
use crate::oblivion_hud::{ActivatorPromptIcon, BreathMeterFill, BreathMeterRoot};
use nvf_play::{
    lockpick::{LockpickInput, LockpickScreen, TumblerPhase},
    player::Player,
    script::ScriptState,
    sim::SimState,
};

#[derive(Default)]
pub(super) struct Actions {
    book: Option<(FormId, i32)>,
    page: Option<usize>,
    text: Option<usize>,
    grip: Option<Vec3>,
    moved: f32,
    lock: Option<FormId>,
    pinned: usize,
    set: bool,
    bed: bool,
    pub(super) slept: bool,
    bound: Option<FormId>,
    wheel_drawn: bool,
}

fn aim(world: &mut World, id: FormId) {
    let Some(at) = world
        .get_resource::<SimState>()
        .and_then(|s| s.refs.get(id))
        .map(|r| Vec3::from(r.pos))
    else {
        return;
    };
    if let Some(mut player) = world.get_resource_mut::<Player>() {
        let diff = at - Vec3::from(player.eye());
        player.heading = diff.x.atan2(diff.y);
        player.pitch = diff.z.atan2(diff.truncate().length());
    }
}

// [design] Try several viewpoints around the installed reference. Only the
// normal targeting system can confirm that the resulting ray hit it.
pub(super) fn stage_view(world: &mut World, at: Vec3, height: f32, elapsed: u16) {
    if elapsed.is_multiple_of(6) {
        let angle = f32::from(elapsed / 6) * 2.4;
        let start = at + Vec3::new(angle.sin() * 74., angle.cos() * 74., 0.);
        if let Some(mut phys) = world.get_resource_mut::<nvf_play::phys::PhysState>() {
            phys.place_player(start.into(), 64., 150.);
            let feet = phys.prev_feet;
            if let Some(mut p) = world.get_resource_mut::<Player>() {
                p.feet = feet;
            }
        }
    }
    if let Some(mut p) = world.get_resource_mut::<Player>() {
        let (yaw, pitch) = nvf_play::dialogue_look::aim(p.eye(), (at + Vec3::Z * height).into());
        p.heading = yaw;
        p.pitch = pitch;
    }
}

fn fixture(world: &World, bed: bool) -> Option<FormId> {
    let sim = world.get_resource::<SimState>()?;
    let g = &world.get_resource::<ScriptState>()?.rt.as_ref()?.game;
    let pos = Vec3::from(world.get_resource::<Player>()?.feet);
    g.loaded_cells
        .iter()
        .flat_map(|cell| sim.refs.by_cell.get(cell).into_iter().flatten())
        .filter_map(|&key| {
            let r = sim.refs.get(key)?;
            if !g.present(key) {
                return None;
            }
            let ok = if bed {
                sim.forms.sig(r.base) == Some(*b"FURN")
                    && matches!(
                        nvf_play::activate::classify_oblivion_target(
                            sim,
                            Some(g),
                            key.0,
                            &nvf_play::activate::Action::Activate
                        ),
                        Some(nvf_play::activate::OblivionActivateKind::Bed)
                    )
            } else {
                r.lock.as_ref().is_some_and(|l| l.level < 255)
                    && matches!(sim.forms.sig(r.base),Some(sig) if sig==*b"DOOR" || sig==*b"CONT")
            };
            ok.then(|| (pos.distance_squared(r.pos.into()), key))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, key)| key)
}

impl Actions {
    pub(super) fn unlocked(&self, world: &World) -> bool {
        self.lock
            .and_then(|k| {
                world
                    .get_resource::<SimState>()?
                    .world
                    .peek(k)?
                    .lock
                    .as_ref()
            })
            .is_some_and(|l| !l.locked)
    }
    pub(super) fn tick(&mut self, world: &mut World, id: &str, tick: u16) {
        if id.starts_with("hotkey") && tick == 4 {
            use crate::oblivion_menu::hotkey_wheel::{
                HotkeyEntry, HotkeySlotButton, HotkeyWheelState,
            };
            let slot = world.get_resource::<HotkeyWheelState>().and_then(|w| {
                if let Some(HotkeyEntry::Spell { id, .. }) = w.selected_entry() {
                    self.bound = Some(*id);
                }
                w.open.then_some(w.selected_slot)
            });
            self.wheel_drawn = world
                .query::<(&HotkeySlotButton, &ComputedNode, &InheritedVisibility)>()
                .iter(world)
                .any(|(b, n, v)| Some(b.0) == slot && v.get() && n.size().min_element() > 0.);
            world.write_message(nvf_play::menu::MenuInput(
                nvf_play::menu::model::Command::Close,
            ));
            if let Some(mut menu) =
                world.get_resource_mut::<crate::oblivion_menu::OblivionMenuState>()
            {
                menu.active_spell = None;
            }
        }
        if matches!(id, "book" | "scroll") {
            if tick == 1 {
                self.book = interactions::live(world, |g| {
                    // Installed reader fixtures shared with live_submenus.
                    let book = FormId(if id == "book" { 0x243ec } else { 0xaa084 });
                    let player = FormId::PLAYER_REF;
                    let before = g.world.item_count(player, book).ok()?;
                    let reference = if id == "book" {
                        let p = g.world.peek(player)?;
                        Some(g.world.place(book, p.cell, p.pos, [0.; 3], 1).ok()?)
                    } else {
                        None
                    };
                    g.show_book_menu(book, reference, reference.is_some())
                        .then_some((book, before))
                })
                .flatten();
            }
            if let Some(open) = world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .and_then(|r| r.game.open_book.as_ref())
                .filter(|o| Some(o.book) == self.book.map(|b| b.0))
            {
                self.text = Some(
                    nvf_play::book_menu::parse_book_text(&open.text)
                        .chars()
                        .count(),
                );
                if let Some(view) = world
                    .get_resource::<nvf_play::book_menu::BookView>()
                    .filter(|v| v.active_serial == Some(open.serial))
                {
                    self.page = Some(view.page);
                }
            }
            if self.text.is_some() {
                let key = if tick < 10 {
                    KeyCode::ArrowRight
                } else if id == "book" {
                    KeyCode::KeyE
                } else {
                    KeyCode::Escape
                };
                let mut keys = world.resource_mut::<ButtonInput<KeyCode>>();
                match tick {
                    5 | 10 => keys.press(key),
                    6 | 11 => keys.release(key),
                    _ => {}
                }
            }
        }
        if id == "grab" {
            if tick == 16
                && world
                    .get_resource::<nvf_play::grab::GrabState>()
                    .and_then(|g| g.candidate.as_ref())
                    .is_some_and(|c| matches!(c.on, fnv_phys::GripOn::Ref(0x1fc19)))
            {
                world
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .press(KeyCode::KeyZ);
            }
            if tick == 31 {
                world
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .release(KeyCode::KeyZ);
            }
            if world
                .get_resource::<nvf_play::grab::GrabState>()
                .and_then(|g| g.held.as_ref())
                .is_some_and(|h| matches!(h.on, fnv_phys::GripOn::Ref(0x1fc19)))
            {
                if let Some(at) = world
                    .get_resource::<nvf_play::phys::PhysState>()
                    .and_then(|s| {
                        s.world
                            .ref_bodies(0x1fc19)
                            .first()
                            .map(|b| Vec3::from(b.translation))
                    })
                {
                    self.moved = self.moved.max(self.grip.get_or_insert(at).distance(at));
                }
                world.resource_mut::<Player>().heading += 0.02;
            }
        }
        if (6..=30).contains(&tick) && (id != "grab" || tick < 16) {
            let target = match id {
                "aim_BOOK" => Some(0xa6a28),
                "aim_MISC" | "grab" => Some(0x1fc19),
                "aim_CONT" | "sack" => Some(0x159824),
                "aim_DOOR" => Some(0x1fc44),
                "aim_NPC_" => Some(0x1fc43),
                "aim_FLOR" => Some(0xc796c),
                _ => None,
            };
            if let Some(k) = target {
                let focused = world
                    .get_resource::<nvf_play::activate::Target>()
                    .and_then(|t| t.0.as_ref())
                    .is_some_and(|t| t.form_id == k && t.prompted());
                if let Some(at) = world
                    .get_resource::<SimState>()
                    .filter(|_| !focused)
                    .and_then(|s| {
                        let r = s.refs.get(FormId(k))?;
                        Some(Vec3::from(s.world.peek(FormId(k)).map_or(r.pos, |v| v.pos)))
                    })
                {
                    let height = match id {
                        "aim_NPC_" => 54.,
                        "aim_DOOR" => 48.,
                        "aim_CONT" | "sack" => 12.,
                        _ => 3.,
                    };
                    stage_view(world, at, height, tick - 6);
                }
            }
        }
        if id == "sack" && tick == 31 {
            if let Some(key) = world
                .get_resource::<nvf_play::activate::Target>()
                .and_then(|t| t.0.as_ref())
                .map(|t| t.form_id)
                .filter(|k| *k == 0x159824)
            {
                world.resource_mut::<nvf_play::activate::ActivateNext>().0 = Some(key);
            }
        }
        if id == "sleep" && tick == 1 {
            if let Some(key) = fixture(world, true) {
                aim(world, key);
                world.resource_mut::<nvf_play::activate::ActivateNext>().0 = Some(key.0);
            }
        }
        if id == "sleep"
            && !self.bed
            && world
                .get_resource::<nvf_play::wait::WaitMenu>()
                .and_then(|m| m.0.as_ref())
                .is_some_and(|m| m.sleep)
        {
            self.bed = true;
            world.write_message(nvf_play::wait::WaitInput(
                nvf_play::wait::model::Command::Accept,
            ));
        }
        if id != "lock" {
            return;
        }
        if tick == 1 {
            self.lock = fixture(world, false);
            if let Some(key) = self.lock {
                world.write_message(nvf_play::lockpick::OpenLockpick { reference: key.0 });
            }
        }
        let Some(s) = world
            .get_resource::<LockpickScreen>()
            .and_then(|l| l.0.as_ref())
            .filter(|s| Some(s.reference) == self.lock && !s.practice)
        else {
            return;
        };
        let Some(t) = &s.oblivion else { return };
        self.pinned = self
            .pinned
            .max(t.session.tumblers_set.iter().filter(|p| **p).count());
        let Some(i) = t
            .session
            .tumblers_set
            .iter()
            .take(t.active_count())
            .position(|p| !*p)
        else {
            return;
        };
        if matches!(
            t.pins[i].phase,
            TumblerPhase::Resting | TumblerPhase::Dwelling
        ) {
            for cmd in crate::oblivion_lockpick_input::reduce_pin_press(t, i, false) {
                self.set |= matches!(cmd, LockpickInput::OblivionSet);
                world.write_message(cmd);
            }
        }
    }
    pub(super) fn report(&self, world: &mut World, id: &str, out: &mut Map<String, Value>) {
        if id.starts_with("hotkey") {
            let selected = world
                .get_resource::<crate::oblivion_menu::OblivionMenuState>()
                .and_then(|m| m.active_spell);
            out.insert(
                "matched".into(),
                json!(self.bound.is_some() && self.bound == selected),
            );
            out.insert("wheel_drawn".into(), json!(self.wheel_drawn));
        }
        if let Some((book, before)) = self.book {
            if id == "book" {
                if let Some(page) = self.page {
                    out.insert("page_delta".into(), json!(page));
                }
                if let Some(Some(n)) =
                    interactions::live(world, |g| g.world.item_count(FormId::PLAYER_REF, book).ok())
                {
                    out.insert("taken".into(), json!(n > before));
                }
            } else if let Some(chars) = self.text {
                out.insert("text_chars".into(), json!(chars));
                if let Some(closed) = interactions::live(world, |g| g.open_book.is_none()) {
                    out.insert("closed".into(), json!(closed));
                }
            }
        }
        if self.grip.is_some() {
            out.insert("held".into(), json!(true));
            out.insert("distance".into(), json!(self.moved));
            out.insert(
                "released".into(),
                json!(world
                    .get_resource::<nvf_play::grab::GrabState>()
                    .is_some_and(|g| g.held.is_none())),
            );
        }
        if id == "lock" && self.lock.is_some() {
            out.insert("unlocked".into(), json!(self.unlocked(world)));
            out.insert("pinned".into(), json!(self.pinned));
            if self.set {
                out.insert("click".into(), json!("set"));
                out.insert("practice".into(), json!(false));
            }
        }
        if id == "sleep" {
            out.insert("bed".into(), json!(self.bed));
            out.insert("slept".into(), json!(self.slept));
            if world
                .get_resource::<nvf_play::levelup::LevelUpMenu>()
                .is_some_and(|m| m.open.is_some())
            {
                out.insert("screen".into(), json!("levelup"));
            }
        }
        if id.starts_with("aim_") {
            let mut q = world.query_filtered::<(
                &ImageNode,
                &UiGlobalTransform,
                &ComputedNode,
                &InheritedVisibility,
            ), With<ActivatorPromptIcon>>();
            if let Some((image, t, n, _)) = q
                .iter(world)
                .find(|(_, _, n, v)| v.get() && n.size().min_element() > 0.)
            {
                let loaded = world
                    .get_resource::<Assets<Image>>()
                    .is_some_and(|i| i.contains(image.image.id()));
                out.insert("icon_loaded".into(), json!(loaded));
                let (center, size) = (t.translation, n.size());
                if let Some(w) = world
                    .query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
                    .iter(world)
                    .next()
                {
                    let view = w.physical_size().as_vec2();
                    out.insert(
                        "centered".into(),
                        json!(
                            (center.x - view.x * 0.5).abs() <= size.x * 0.5
                                && (center - size * 0.5).min_element() >= 0.
                                && (center + size * 0.5).cmple(view).all()
                        ),
                    );
                }
            }
        }
        if id == "breath" {
            let root = rect::<BreathMeterRoot>(world);
            let fill = rect::<BreathMeterFill>(world);
            out.insert("meter_visible".into(), json!(root.is_some()));
            if let Some((a, b)) = root.zip(fill) {
                out.insert("aligned".into(), json!(a.contains(b.center())));
            }
        }
    }
}
fn rect<T: Component>(world: &mut World) -> Option<Rect> {
    world
        .query_filtered::<(&UiGlobalTransform, &ComputedNode, &InheritedVisibility), With<T>>()
        .iter(world)
        .find(|(_, n, v)| v.get() && n.size().min_element() > 0.)
        .map(|(t, n, _)| Rect::from_center_size(t.translation, n.size()))
}
pub(super) fn rested(
    mut events: MessageReader<nvf_play::wait::RestEnded>,
    r: Option<ResMut<ProbeRunner>>,
) {
    let sleep = events.read().any(|e| e.sleep && e.hours > 0);
    if let Some(mut r) =
        r.filter(|r| r.stage == StepStage::Drive && r.request.steps[r.cursor].id == "sleep")
    {
        r.play.slept |= sleep;
    }
}

pub(super) fn hotkeys(
    r: Option<Res<ProbeRunner>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut last: Local<Option<KeyCode>>,
) {
    let Some(r) = r else {
        if let Some(k) = last.take() {
            keys.release(k);
        }
        return;
    };
    let current_id = r
        .request
        .steps
        .get(r.cursor)
        .map(|s| s.id.as_str())
        .unwrap_or("");
    // Keep the field Hotkey Wheel visibly open through Observe/AwaitScreenshot so
    // `hotkey1..8.png` capture the open brass wheel (`oblivion_menu` keeps
    // `wheel.open = keys.any_pressed(DIGITS)` while outside Inventory).
    let hold_wheel = current_id.starts_with("hotkey")
        && ((r.stage == StepStage::Drive && r.ticks >= 8)
            || matches!(r.stage, StepStage::Observe | StepStage::AwaitScreenshot));
    if !hold_wheel {
        if let Some(k) = last.take() {
            keys.release(k);
        }
    }
    if r.stage != StepStage::Drive || !matches!(r.ticks, 0 | 8) {
        return;
    }
    let Some(slot) = current_id
        .strip_prefix("hotkey")
        .and_then(|s| s.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
    else {
        return;
    };
    if let Some(&k) = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
    ]
    .get(slot)
    {
        keys.press(k);
        *last = Some(k);
    }
}
