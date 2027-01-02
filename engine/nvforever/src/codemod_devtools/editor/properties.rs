//! [design] Explicit edits only. Runtime handles, renderer state and dynamic
//! references are session-local. Replay only records placed plugin references.
use super::*;
use fnv_util::words::tr;
use nvf_assets::nif_material::NifMaterial;
use nvf_codemods::codemod_p2a::fnv_codemod::phase2c::{
    validate_ai_order, AiOrderSpec, MoveSpeed, MAX_PATROL_WAYPOINTS,
};
use serde::{Deserialize, Serialize};

#[derive(bevy::ecs::system::SystemParam)]
pub(super) struct Inspector<'w, 's> {
    points: Query<'w, 's, (&'static RefVisual, &'static mut PointLight)>,
    spots: Query<'w, 's, (&'static RefVisual, &'static mut SpotLight)>,
    meshes: Query<'w, 's, (Entity, &'static mut MeshMaterial3d<NifMaterial>)>,
    materials: Option<ResMut<'w, Assets<NifMaterial>>>,
}

#[derive(Clone, Serialize, Deserialize)]
enum Edit {
    Stock(u32, u16),
    Equip(u32, bool),
    Aggression(u8),
    Patrol(Vec<[f32; 3]>),
}
impl Edit {
    fn replaces(&self, prev: &Self) -> bool {
        match (self, prev) {
            (Self::Stock(a, _), Self::Stock(b, _)) | (Self::Equip(a, _), Self::Equip(b, _)) => {
                a == b
            }
            (Self::Aggression(_), Self::Aggression(_)) | (Self::Patrol(_), Self::Patrol(_)) => true,
            _ => false,
        }
    }
    fn order(points: &[[f32; 3]]) -> AiOrderSpec {
        AiOrderSpec::Patrol {
            waypoints: points.to_vec(),
            loop_route: true,
            speed: MoveSpeed::Walk,
            wait_secs: 1.,
        }
    }
    // The live host can resolve a runtime alias. Never serialize that alias
    // into a layout, where it could identify another actor on the next load.
    fn patrol_command(actor: u32, points: &[[f32; 3]]) -> Result<String, String> {
        if actor == FormId::PLAYER_REF.0 || points.len() < 2 {
            return Err(tr("Invalid property value").into());
        }
        validate_ai_order(actor, &Self::order(points))?;
        let list = points
            .iter()
            .map(|[x, y, z]| format!("{{x={x},y={y},z={z}}}"))
            .collect::<Vec<_>>()
            .join(",");
        Ok(format!(
            "assert(ai_patrols.order_patrol(0x{actor:08X}, {{{list}}}, true, \"walk\", 1))"
        ))
    }
    fn line(&self, id: u32) -> Result<String, String> {
        let bad = tr("Invalid property value");
        if id == 0 || id == FormId::PLAYER_REF.0 || id >= 0xff000000 {
            return Err(bad.into());
        }
        let r = format!("0x{id:08X}");
        Ok(match self {
            Self::Stock(item, n) if (1..0xff000000).contains(item) && *n <= 999 => {
                let item = format!("0x{item:08X}");
                format!(
                    "do local d = {n} - inventory.count({r}, {item})\n\
          if d > 0 then inventory.add({r}, {item}, d, true)\n\
          elseif d < 0 then inventory.remove({r}, {item}, -d, true) end end"
                )
            }
            Self::Equip(item, on) if (1..0xff000000).contains(item) => format!(
                "actors.{}({r}, 0x{item:08X}, true)",
                if *on { "equip" } else { "unequip" }
            ),
            Self::Aggression(n) if *n <= 3 => format!("actors.set_av({r}, \"Aggression\", {n})"),
            Self::Patrol(points) => Self::patrol_command(id, points)?,
            _ => return Err(bad.into()),
        })
    }
}

enum Action {
    Lock(bool),
    Record(Edit),
    Faction(u32, i8),
    Collision(bool),
    Tint,
    Light,
    Waypoint,
    Seat,
    Speed,
    Forces,
}
#[derive(Default)]
struct Draft {
    lockable: bool,
    level: u8,
    target: Option<Target>,
    actor: bool,
    container: bool,
    light: bool,
    stable: bool,
    item: String,
    faction: String,
    rank: i8,
    stock: u16,
    aggression: u8,
    points: Vec<[f32; 3]>,
    rgb: [u8; 3],
    pending: Option<Action>,
    forces: (f32, f32, bool),
    seat: usize,
    seats: usize,
    offset: [f32; 3],
    speed: Option<f32>,
    refresh: bool,
}
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Tool {
    edits: Vec<(String, u32, Edit)>,
    #[serde(skip)]
    draft: Draft,
}

fn form(text: &str) -> u32 {
    u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).unwrap_or_default()
}

impl Tool {
    pub(super) fn validate(&self) -> Result<(), String> {
        if self.edits.len() > 256 {
            return Err(tr("Property replay limit reached").into());
        }
        for (_, id, edit) in &self.edits {
            edit.line(*id)?;
        }
        Ok(())
    }

    pub(super) fn source(&self, owner: &str) -> Result<String, String> {
        // Set final quantities before equipping, even after a quantity was revised.
        let mut rows: Vec<_> = self.edits.iter().filter(|(o, _, _)| o == owner).collect();
        rows.sort_by_key(|(_, _, edit)| !matches!(edit, Edit::Stock(..)));
        rows.into_iter()
            .map(|(_, id, e)| e.line(*id))
            .collect::<Result<Vec<_>, _>>()
            .map(|v| v.join("\n"))
    }
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, selected: Option<&Selection>, owner: &str) {
        let d = &mut self.draft;
        let Some(s) = selected.filter(|s| Some(s.target) == d.target) else {
            return;
        };
        ui.heading(tr("Properties"));
        if let Target::Vehicle(_) = s.target {
            ui.small(tr("Session only"));
            ui.horizontal(|ui| {
                ui.label(tr("Engine (N)"));
                ui.add(
                    egui::DragValue::new(&mut d.forces.0)
                        .speed(100.)
                        .range(0.0..=1000000.),
                );
            });
            if d.forces.2 {
                ui.horizontal(|ui| {
                    ui.label(tr("Brakes (N)"));
                    ui.add(
                        egui::DragValue::new(&mut d.forces.1)
                            .speed(100.)
                            .range(0.0..=1000000.),
                    );
                });
            }
            if ui.button(tr("Apply forces")).clicked() {
                d.pending = Some(Action::Forces)
            }
            if d.seats > 0 {
                ui.horizontal(|ui| {
                    ui.label(tr("Seat index"));
                    d.refresh |= ui
                        .add(egui::DragValue::new(&mut d.seat).range(0..=d.seats - 1))
                        .changed();
                });
                ui.label(tr("Seat offset (X, Y, Z)"));
                ui.horizontal(|ui| {
                    for x in &mut d.offset {
                        ui.add(egui::DragValue::new(x).range(-4096.0..=4096.0));
                    }
                });
                if ui
                    .add_enabled(!d.refresh, egui::Button::new(tr("Update empty seat")))
                    .clicked()
                {
                    d.pending = Some(Action::Seat)
                }
            }
            if let Some(speed) = &mut d.speed {
                ui.add(egui::Slider::new(speed, 1.0..=400.0).text(tr("AI speed (km/h)")));
                if ui.button(tr("Restart route at speed")).clicked() {
                    d.pending = Some(Action::Speed)
                }
            }
            if d.seats == 0 && d.speed.is_none() {
                ui.label(tr("No seats or active AI route"));
            }
            return;
        }
        if d.actor || d.container {
            ui.small(if d.stable && !owner.is_empty() {
                tr("Inventory and AI edits replay on load")
            } else {
                tr("Session only")
            });
            ui.label(tr("Item FormID (hex)"));
            ui.text_edit_singleline(&mut d.item);
            let item = form(&d.item);
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::DragValue::new(&mut d.stock).range(0..=999));
                if ui.button(tr("Set quantity")).clicked() {
                    d.pending = Some(Action::Record(Edit::Stock(item, d.stock)))
                }
                if d.actor {
                    for (name, on) in [(tr("Equip"), true), (tr("Unequip"), false)] {
                        if ui.button(name).clicked() {
                            d.pending = Some(Action::Record(Edit::Equip(item, on)))
                        }
                    }
                }
            });
        }
        if d.actor {
            ui.add(egui::Slider::new(&mut d.aggression, 0..=3).text(tr("Aggression")));
            if ui.button(tr("Set aggression")).clicked() {
                d.pending = Some(Action::Record(Edit::Aggression(d.aggression)))
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        d.points.len() < MAX_PATROL_WAYPOINTS,
                        egui::Button::new(tr("Add patrol point at cursor")),
                    )
                    .clicked()
                {
                    d.pending = Some(Action::Waypoint)
                }
                ui.label(d.points.len().to_string());
                if ui.button(tr("Undo point")).clicked() {
                    d.points.pop();
                }
                if ui
                    .add_enabled(
                        d.points.len() >= 2 && !owner.is_empty(),
                        egui::Button::new(tr("Start looping patrol")),
                    )
                    .clicked()
                {
                    d.pending = Some(Action::Record(Edit::Patrol(d.points.clone())))
                }
            });
            ui.label(tr("Faction FormID (hex, live only)"));
            ui.text_edit_singleline(&mut d.faction);
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut d.rank).range(-1..=127));
                if ui.button(tr("Set rank (-1 leaves)")).clicked() {
                    d.pending = Some(Action::Faction(form(&d.faction), d.rank))
                }
            });
        }
        ui.small(tr("Live only"));
        if d.lockable {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Lock level"));
                ui.add(egui::DragValue::new(&mut d.level).range(0..=100));
                if ui.button(tr("Lock")).clicked() {
                    d.pending = Some(Action::Lock(true))
                }
                if ui.button(tr("Unlock")).clicked() {
                    d.pending = Some(Action::Lock(false))
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.color_edit_button_srgb(&mut d.rgb);
            if d.light && ui.button(tr("Set light color")).clicked() {
                d.pending = Some(Action::Light)
            }
            if ui.button(tr("Tint NIF material")).clicked() {
                d.pending = Some(Action::Tint)
            }
        });
        if !d.actor {
            ui.horizontal_wrapped(|ui| {
                for (label, on) in [
                    (tr("Enable collision"), true),
                    (tr("Disable collision"), false),
                ] {
                    if ui.button(label).clicked() {
                        d.pending = Some(Action::Collision(on))
                    }
                }
            });
        }
    }

    pub(super) fn tick(
        &mut self,
        scene: &mut Scene,
        at: Pose,
        selected: Option<&Selection>,
        owner: &str,
        gizmos: &mut Gizmos,
    ) -> Result<Option<String>, String> {
        let d = &mut self.draft;
        let target = selected.map(|s| s.target);
        let changed = d.target != target;
        if changed {
            *d = Draft {
                target,
                rgb: [255; 3],
                stock: 1,
                ..default()
            }
        }
        let Some(target) = target else {
            return Ok(None);
        };
        let unavailable = tr("Selected object is unavailable");
        let applied = tr("Live property updated");
        let id = match target {
            Target::Vehicle(token) => {
                let bridge = scene.vehicles.as_deref().ok_or(unavailable)?;
                if changed || d.refresh {
                    d.forces = bridge.editor_forces(token).ok_or(unavailable)?;
                    let (n, pos, speed) = bridge
                        .editor_seat_settings(token, d.seat)
                        .ok_or(unavailable)?;
                    d.seats = n;
                    d.offset = pos.unwrap_or_default();
                    d.speed = speed;
                    d.refresh = false;
                }
                let Some(action) = d.pending.take() else {
                    return Ok(None);
                };
                let ok = match action {
                    Action::Forces => bridge.editor_set_forces(
                        scene.physics.as_deref_mut().ok_or(unavailable)?,
                        token,
                        d.forces.0,
                        d.forces.1,
                    ),
                    Action::Seat => bridge.editor_set_seat(token, d.seat, d.offset),
                    Action::Speed => d
                        .speed
                        .is_some_and(|v| bridge.editor_set_drive_speed(token, v)),
                    _ => false,
                };
                d.refresh = true;
                return if ok {
                    Ok(Some(applied.into()))
                } else {
                    Err(tr("Vehicle edit rejected. Check occupancy, route and values.").into())
                };
            }
            Target::Ref(id) => id,
        };
        let sim = scene.sim.as_deref().ok_or(unavailable)?;
        let r = FormId(id);
        if changed {
            let (base, _) = reference(sim, id).ok_or(unavailable)?;
            let sig = sim.forms.sig(FormId(base));
            d.lockable = matches!(sig.as_ref(), Some(b"DOOR" | b"CONT"));
            d.actor = sim.is_actor(id);
            d.container = sig == Some(*b"CONT");
            d.light = sig == Some(*b"LIGH");
            d.stable = sim.refs.get(r).is_some() && !r.is_dynamic();
        }
        for pair in d.points.windows(2) {
            gizmos.line(
                to_bevy(pair[0]),
                to_bevy(pair[1]),
                Color::srgb(0.2, 1., 0.7),
            );
        }
        let Some(action) = d.pending.take() else {
            return Ok(None);
        };
        reference(sim, id).ok_or(unavailable)?;
        let color = Color::srgb_u8(d.rgb[0], d.rgb[1], d.rgb[2]);
        match action {
            Action::Waypoint if d.actor && at.valid() && d.points.len() < MAX_PATROL_WAYPOINTS => {
                d.points.push(at.pos);
                return Ok(None);
            }
            Action::Lock(lock) if d.lockable => {
                let world = &mut scene.sim.as_deref_mut().ok_or(unavailable)?.world;
                if lock {
                    world.lock(r, Some(d.level))
                } else {
                    world.unlock(r)
                }
                .map_err(|e| e.to_string())?;
            }
            Action::Collision(on) if !d.actor => {
                if scene
                    .physics
                    .as_deref_mut()
                    .ok_or(unavailable)?
                    .world
                    .set_script_collision(id, on)
                    == 0
                {
                    return Err(tr("No collider changed").into());
                }
            }
            Action::Light if d.light => {
                let mut found = false;
                for (v, mut light) in &mut scene.inspector.points {
                    if v.0 == id {
                        light.color = color;
                        found = true;
                    }
                }
                for (v, mut light) in &mut scene.inspector.spots {
                    if v.0 == id {
                        light.color = color;
                        found = true;
                    }
                }
                if !found {
                    return Err(tr("No loaded light source").into());
                }
            }
            Action::Tint => {
                let ids: Vec<_> = scene
                    .inspector
                    .meshes
                    .iter()
                    .filter_map(|(e, _)| (scene.target(e) == Some(target)).then_some(e))
                    .collect();
                let assets = scene
                    .inspector
                    .materials
                    .as_deref_mut()
                    .ok_or(unavailable)?;
                let mut found = false;
                for e in ids {
                    let Ok((_, mut handle)) = scene.inspector.meshes.get_mut(e) else {
                        continue;
                    };
                    if let Some(mut mat) = assets.get(&handle.0).cloned() {
                        mat.base.base_color = color.with_alpha(mat.base.base_color.alpha());
                        handle.0 = assets.add(mat);
                        found = true;
                    }
                }
                if !found {
                    return Err(tr("No loaded NIF material").into());
                }
            }
            Action::Record(edit) => {
                let replay = d.stable && !owner.is_empty();
                let previous = self
                    .edits
                    .iter()
                    .position(|(o, r, prev)| o == owner && *r == id && edit.replaces(prev));
                if replay {
                    edit.line(id)?;
                    if previous.is_none() && self.edits.len() >= 256 {
                        return Err(tr("Property replay limit reached").into());
                    }
                }
                match &edit {
                    Edit::Patrol(points) if d.actor => {
                        let actor = scene
                            .content
                            .as_deref()
                            .ok_or(unavailable)?
                            .resolve_bridge_ref(id);
                        let source = Edit::patrol_command(actor, points)?;
                        // eval_layout checks ai.control and mints the owner's AI handle.
                        author::eval(scene, owner, &source)?;
                    }
                    Edit::Aggression(n) if d.actor && *n <= 3 => call(
                        scene,
                        r,
                        0x100F,
                        ArgValue::Enum(fnv_game::actor_values::AGGRESSION),
                        i32::from(*n),
                    )?,
                    Edit::Stock(item, n) if d.actor || d.container => {
                        let item = FormId(*item);
                        if !sim
                            .forms
                            .get(item)
                            .is_some_and(|f| matches!(&f.data, fnv_sim::forms::BaseData::Item(_)))
                        {
                            return Err(tr("Choose an inventory item").into());
                        }
                        let world = &mut scene.sim.as_deref_mut().ok_or(unavailable)?.world;
                        let count = world.item_count(r, item).map_err(|e| e.to_string())?;
                        let diff = i32::from(*n).checked_sub(count).ok_or(unavailable)?;
                        if diff > 0 {
                            world.add_item(r, item, diff).map_err(|e| e.to_string())?;
                        } else if diff < 0 {
                            world
                                .remove_item(r, item, -diff)
                                .map_err(|e| e.to_string())?;
                        }
                        if world.item_count(r, item).map_err(|e| e.to_string())? != i32::from(*n) {
                            return Err(tr("Quantity could not be fully applied").into());
                        }
                    }
                    Edit::Equip(item, on) if d.actor => {
                        if !matches!(
                            sim.forms.sig(FormId(*item)).as_ref(),
                            Some(b"WEAP" | b"ARMO")
                        ) {
                            return Err(tr("Choose a weapon or armor").into());
                        }
                        call(
                            scene,
                            r,
                            if *on { 0x10EE } else { 0x10EF },
                            ArgValue::Value(Value::Ref(*item)),
                            0,
                        )?;
                        let inv = scene
                            .sim
                            .as_deref()
                            .ok_or(unavailable)?
                            .world
                            .inspect_inventory(r)
                            .map_err(|e| e.to_string())?;
                        if inv.is_equipped(FormId(*item)) != *on {
                            return Err(tr("Equipment change refused").into());
                        }
                    }
                    _ => return Err(unavailable.into()),
                }
                if replay {
                    if let Some(index) = previous {
                        self.edits.remove(index);
                    }
                    self.edits.push((owner.to_owned(), id, edit))
                }
            }
            Action::Faction(f, rank) if d.actor => {
                if sim.forms.sig(FormId(f)) != Some(*b"FACT") {
                    return Err(tr("Choose a faction FormID").into());
                }
                call(
                    scene,
                    r,
                    0x117F,
                    ArgValue::Value(Value::Ref(f)),
                    i32::from(rank),
                )?;
            }
            _ => return Err(unavailable.into()),
        }
        Ok(Some(applied.into()))
    }
}

use fnv_script::vm::{ArgValue, Value};
fn call(scene: &mut Scene, r: FormId, opcode: u16, first: ArgValue, n: i32) -> Result<(), String> {
    use fnv_game::functions::{lookup, Args, Ctx, Kind};
    let err = tr("Script runtime unavailable");
    let Some(Kind::Impl(run)) = lookup(opcode) else {
        return Err(err.into());
    };
    let ctx = Ctx {
        unit: TOOL.into(),
        opcode,
        on: Some(r),
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    };
    let rt = scene
        .script
        .as_deref_mut()
        .and_then(|s| s.rt.as_mut())
        .ok_or(err)?;
    with_world(rt, scene.sim.as_deref_mut().ok_or(err)?, |rt| {
        run(
            &mut rt.game,
            &ctx,
            &Args(&[first, ArgValue::Value(Value::Num(f64::from(n)))]),
        )
        .map(|_| ())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_is_owner_scoped_and_skips_drafts() {
        let mut tool = Tool::default();
        tool.draft.pending = Some(Action::Record(Edit::Aggression(3)));
        assert_eq!(tool.source("a").unwrap(), "");
        tool.edits
            .push(("a".into(), 0xabc, Edit::Equip(0x123, true)));
        tool.edits.push(("a".into(), 0xabc, Edit::Stock(0x123, 4)));
        assert_eq!(tool.source("b").unwrap(), "");
        assert!(tool
            .source("a")
            .unwrap()
            .starts_with("do local d = 4 - inventory.count(0x00000ABC, 0x00000123)"));
    }
    #[test]
    fn property_updates_preserve_other_items_and_effects() {
        assert!(Edit::Stock(1, 2).replaces(&Edit::Stock(1, 4)));
        assert!(!Edit::Stock(1, 2).replaces(&Edit::Stock(2, 4)));
        assert!(!Edit::Equip(1, true).replaces(&Edit::Stock(1, 4)));
    }
    #[test]
    fn patrol_uses_loaded_owner_and_installed_luau_bindings() {
        use nvf_codemods::codemod_p2a::fnv_codemod::{Host, Package};
        use std::{sync::Arc, time::Duration};
        let owner = "forge-studio";
        let package = Package::open(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent().unwrap().parent().unwrap().join("examples/codemods/forge-studio"),
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut script = nvf_play::script::fixtures::over_plugins(&[]);
        let game = &mut script.rt.as_mut().unwrap().game;
        let mut host = Host::new(None, 123, Duration::ZERO).unwrap();
        let content = Phase2cBridge::default();
        host.set_phase2c_host(Arc::new(content.clone())).unwrap();
        host.set_dev_mode(true);
        host.load_package_in_game(&package, dir.path(), None, game)
            .unwrap();
        let points = vec![[1., 2., 3.], [4., 5., 6.]];
        let command = Edit::Patrol(points.clone()).line(42).unwrap();
        assert!(host.eval_layout("missing-owner", &command, game).is_err());
        assert!(content.drain_ai_updates().0.is_empty());
        let result = host.eval_layout(owner, &command, game).unwrap();
        assert!(result.ok, "{}", result.output);
        let (orders, _) = content.drain_ai_updates();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].0, 42);
        assert_eq!(orders[0].2, Edit::order(&points));

        // No plugins are installed. Reaching the actor type check proves the
        // bundled Luau adapter accepted the arguments and called gameplay.
        for edit in [
            Edit::Equip(123, true),
            Edit::Equip(123, false),
            Edit::Aggression(2),
        ] {
            let result = host
                .eval_layout(owner, &edit.line(42).unwrap(), game)
                .unwrap();
            assert!(
                !result.ok && result.output.contains("reference is not an actor"),
                "{}",
                result.output
            );
        }
        let result = host
            .eval_layout(owner, &Edit::Stock(123, 0).line(42).unwrap(), game)
            .unwrap();
        assert!(result.ok, "{}", result.output);
        host.shutdown_in_game(game);
        assert!(content.drain_ai_updates().1.contains(&42));
    }

    #[test]
    fn stock_replay_passes_positive_counts_and_silent_flag() {
        let line = Edit::Stock(123, 4).line(42).unwrap();
        assert!(line.contains("inventory.add(0x0000002A, 0x0000007B, d, true)"));
        assert!(line.contains("inventory.remove(0x0000002A, 0x0000007B, -d, true)"));
    }

    #[test]
    fn replay_rejects_invalid_targets_and_routes() {
        assert!(Edit::Aggression(1).line(FormId::PLAYER_REF.0).is_err());
        assert!(Edit::Aggression(1).line(0xff000123).is_err());
        assert!(Edit::Patrol(vec![[0.; 3], [f32::NAN; 3]]).line(42).is_err());
        assert!(Edit::Patrol(vec![[0.; 3]; MAX_PATROL_WAYPOINTS + 1])
            .line(42)
            .is_err());
        assert!(Edit::Patrol(vec![[0.; 3], [1.; 3]])
            .line(42)
            .unwrap()
            .contains("ai_patrols.order_patrol"));
    }
}
