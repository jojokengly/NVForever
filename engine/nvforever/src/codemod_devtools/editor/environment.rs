//! [design] Owner-scoped live environment. See docs/codemods/surface-weather.md.
//! Luau 0.3/0.3.1 permissions and script-permissions: weather.write for sky,
//! plus interop.call for surfaces, physics.write for simulation speed.
//! Reserve forge.sky and forge.speed for this editor in the active package.
use super::*;
use fnv_util::words::tr;
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Tool {
    owners: BTreeMap<String, Layout>,
    #[serde(skip)]
    draft: Draft,
}
#[derive(Default, Clone, Serialize, Deserialize)]
struct Layout {
    zones: BTreeMap<String, Zone>,
    sky: Option<Sky>,
    speed: Option<f32>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Zone {
    center: [f32; 3],
    radius: f32,
    velocity: [f32; 2],
    wind: [f32; 2],
    rain: f32,
    wetness: f32,
    pooling: f32,
    drainage: f32,
    snow: f32,
    dust: f32,
    flood: bool,
    material: String,
    mask: [[u8; 8]; 8],
}
impl Default for Zone {
    fn default() -> Self {
        Self {
            center: [0.; 3],
            radius: 1024.,
            velocity: [0.; 2],
            wind: [0.; 2],
            rain: 0.8,
            wetness: 0.2,
            pooling: 0.5,
            drainage: 0.1,
            snow: 0.,
            dust: 0.,
            flood: false,
            material: String::new(),
            mask: [[15; 8]; 8],
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Sky {
    hour: f32,
    ambient: f32,
    light: f32,
    tint: [f32; 3],
    near: f32,
    far: f32,
    density: f32,
    fog: [f32; 3],
    weight: f32,
}
impl Default for Sky {
    fn default() -> Self {
        Self {
            hour: 12.,
            ambient: 0.6,
            light: 1.,
            tint: [1., 0.95, 0.85],
            near: 400.,
            far: 6000.,
            density: 0.4,
            fog: [0.6, 0.7, 0.8],
            weight: 1.,
        }
    }
}
#[derive(Default, Clone)]
struct Draft {
    owner: String,
    name: String,
    zone: Zone,
    sky: Sky,
    speed: f32,
    brush: u8,
    guides: bool,
    pending: Option<Action>,
}
#[derive(Clone, Copy)]
enum Action {
    Place,
    Update,
    Remove,
    Sky,
    ClearSky,
    Speed,
    ClearSpeed,
    Reset,
    Replay,
}

fn valid_key(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}
fn checked(call: String) -> String {
    format!("do local ok,e={call}; assert(ok~=nil and not e,e and e.message) end\n")
}
impl Zone {
    fn code(&self, name: &str) -> Result<String, String> {
        let [x, y, _] = self.center;
        let [vx, vy] = self.velocity;
        let [wx, wy] = self.wind;
        if !valid_key(name)
            || (!self.material.is_empty() && !valid_key(&self.material))
            || !Pose::at(self.center).valid()
            || !(self.radius > 0. && self.radius <= 1_000_000.)
            || ![vx, vy, wx, wy].iter().all(|v| v.abs() <= 10_000.)
            || ![
                self.rain,
                self.wetness,
                self.pooling,
                self.drainage,
                self.snow,
                self.dust,
            ]
            .iter()
            .all(|v| (0.0..=1.0).contains(v))
            || self.mask.iter().flatten().any(|v| *v > 15)
        {
            return Err(tr("Check zone values and use 1–64 letters, digits, dots, underscores or hyphens for the name.").into());
        }
        let mask: String = self
            .mask
            .iter()
            .flatten()
            .map(|&v| char::from(b"0123456789abcdef"[v as usize]))
            .collect();
        let material = if self.material.is_empty() {
            String::new()
        } else {
            format!(",material={}", author::literal(&self.material))
        };
        Ok(checked(format!(
            "surface_weather.set_layer({},{{center={{x={x},y={y}}},radius={},velocity={{x={vx},y={vy}}},wind={{x={wx},y={wy}}},rain={},wetness={},pooling={},drainage={},snow={},dust={},flood={},mask={}{material}}})",
            author::literal(name),
            self.radius,
            self.rain,
            self.wetness,
            self.pooling,
            self.drainage,
            self.snow,
            self.dust,
            self.flood,
            author::literal(&mask)
        )))
    }
    fn guide(&self, g: &mut Gizmos, center: [f32; 3], color: Color) {
        let [x, y, z] = center;
        let point = |a: f32| to_bevy([x + self.radius * a.cos(), y + self.radius * a.sin(), z]);
        let step = std::f32::consts::TAU / 48.;
        for i in 0..48 {
            g.line(point(step * i as f32), point(step * (i + 1) as f32), color);
        }
        let [vx, vy] = self.velocity;
        if vx != 0. || vy != 0. {
            g.arrow(to_bevy(center), to_bevy([x + vx, y + vy, z]), color);
        }
    }
}
impl Sky {
    fn code(&self) -> Result<String, String> {
        if !(0.0..=24.).contains(&self.hour)
            || !(0.0..=100_000.).contains(&self.near)
            || !(self.near < self.far && self.far <= 100_000.)
            || !self
                .tint
                .iter()
                .chain(&self.fog)
                .chain([&self.ambient, &self.light, &self.density, &self.weight])
                .all(|v| (0.0..=1.).contains(v))
        {
            return Err(tr("Check light levels and set fog end beyond fog start.").into());
        }
        // [design] East at six, overhead at noon. No game clock mutation.
        let (z, x) = ((self.hour - 6.) * std::f32::consts::TAU / 24.).sin_cos();
        let [r, g, b] = self.tint;
        let [fr, fg, fb] = self.fog;
        Ok(checked(format!(
            "weather.set_layer({{name=\"forge.sky\",priority=10,mode=\"override\",weight={}}},{{sun_direction={{x={x},y=0,z={z}}},sun_color={{r={r},g={g},b={b}}},directional_color={{r={r},g={g},b={b}}},ambient_intensity={},directional_intensity={},fog_start={},fog_end={},fog_density={},fog_color={{r={fr},g={fg},b={fb}}}}})",
            self.weight, self.ambient, self.light, self.near, self.far, self.density
        )))
    }
}
fn speed_code(speed: f32) -> Result<String, String> {
    if !(0.05..=4.).contains(&speed) {
        return Err(tr("Invalid time scale").into());
    }
    Ok(checked(format!(
        "physics.set_time_scale({{name=\"forge.speed\",mode=\"override\",priority=10,weight=1}},{speed},{speed})"
    )))
}
impl Layout {
    fn replay(&self) -> Result<String, String> {
        if self.zones.len() > 16 {
            return Err(tr("Maximum of 16 weather zones per mod").into());
        }
        let mut code = String::new();
        for (name, z) in &self.zones {
            code += &z.code(name)?;
        }
        if let Some(s) = &self.sky {
            code += &s.code()?;
        }
        if let Some(v) = self.speed {
            code += &speed_code(v)?;
        }
        Ok(code)
    }
    fn change(&mut self, d: &Draft, a: Action, at: Pose) -> Result<String, String> {
        let mut code = String::new();
        if matches!(a, Action::Replay) {
            return self.replay();
        }
        if matches!(a, Action::Place | Action::Update) {
            let mut z = d.zone.clone();
            if matches!(a, Action::Place) {
                z.center = at.pos;
            }
            if self.zones.len() >= 16 && !self.zones.contains_key(&d.name) {
                return Err(tr("Maximum of 16 weather zones per mod").into());
            }
            code = z.code(&d.name)?;
            self.zones.insert(d.name.clone(), z);
        }
        if matches!(a, Action::Remove | Action::Reset) {
            self.zones.retain(|name, _| {
                if matches!(a, Action::Remove) && name != &d.name {
                    return true;
                }
                code += &checked(format!(
                    "surface_weather.clear_layer({})",
                    author::literal(name)
                ));
                false
            });
        }
        if matches!(a, Action::Sky) {
            code = d.sky.code()?;
            self.sky = Some(d.sky.clone());
        }
        if matches!(a, Action::Speed) {
            code = speed_code(d.speed)?;
            self.speed = Some(d.speed);
        }
        if matches!(a, Action::ClearSky | Action::Reset) && self.sky.take().is_some() {
            code += &checked("weather.clear_layer(\"forge.sky\")".into());
        }
        if matches!(a, Action::ClearSpeed | Action::Reset) && self.speed.take().is_some() {
            code += &checked("mod_scope.clear_layer(\"forge.speed\")".into());
        }
        Ok(code)
    }
}

impl Tool {
    pub(super) fn source(&self, owner: &str) -> Result<String, String> {
        self.owners
            .get(owner)
            .map_or_else(|| Ok(String::new()), Layout::replay)
    }
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, selected: Option<&Selection>, owner: &str) {
        if owner.is_empty() {
            ui.label(tr("Select an active Luau mod."));
            return;
        }
        let saved = self.owners.get(owner);
        let d = &mut self.draft;
        if d.owner != owner {
            *d = Draft {
                owner: owner.into(),
                name: "rain".into(),
                sky: saved.and_then(|s| s.sky.clone()).unwrap_or_default(),
                speed: saved.and_then(|s| s.speed).unwrap_or(1.),
                guides: true,
                ..Default::default()
            };
            if let Some((name, zone)) = saved.and_then(|s| s.zones.first_key_value()) {
                d.name = name.clone();
                d.zone = zone.clone();
            }
        }
        ui.label(owner);
        ui.small(tr(
            "Luau 0.3 / 0.3.1 · Surface zones need weather.write and interop.call.",
        ));
        ui.checkbox(
            &mut d.guides,
            tr("Show placement and initial zone boundaries"),
        );
        ui.horizontal_wrapped(|ui| {
            if let Some(layout) = saved {
                for (name, z) in &layout.zones {
                    if ui.selectable_label(d.name == *name, name).clicked() {
                        d.zone = z.clone();
                        d.name = name.clone();
                    }
                }
            }
        });
        ui.label(tr("Zone name · reuse to replace"));
        ui.text_edit_singleline(&mut d.name);
        let z = &mut d.zone;
        ui.add(
            egui::Slider::new(&mut z.radius, 1.0..=1_000_000.)
                .logarithmic(true)
                .text(tr("Radius")),
        );
        for (label, value) in [
            (tr("Rain"), &mut z.rain),
            (tr("Wetness"), &mut z.wetness),
            (tr("Pooling"), &mut z.pooling),
            (tr("Drainage"), &mut z.drainage),
            (tr("Snow"), &mut z.snow),
            (tr("Dust"), &mut z.dust),
        ] {
            ui.add(egui::Slider::new(value, 0.0..=1.).text(label));
        }
        ui.checkbox(&mut z.flood, tr("Cosmetic flooding in saturated areas"));
        ui.collapsing(tr("Motion and ground material"), |ui| {
            for (label, v) in [(tr("Velocity"), &mut z.velocity), (tr("Wind"), &mut z.wind)] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(label);
                    for (axis, value) in ["X ", "Y "].into_iter().zip(v) {
                        ui.add(
                            egui::DragValue::new(value)
                                .prefix(axis)
                                .range(-10000.0..=10000.),
                        );
                    }
                });
            }
            ui.label(tr("Ground family · blank for all"));
            ui.text_edit_singleline(&mut z.material);
        });
        ui.collapsing(tr("Paint mask"), |ui| {
            ui.small(tr("North at top. Paint from blocked (0) to open (15)."));
            ui.add(egui::Slider::new(&mut d.brush, 0..=15).text(tr("Brush")));
            ui.horizontal(|ui| {
                if ui.button(tr("Fill")).clicked() {
                    z.mask = [[d.brush; 8]; 8];
                }
                if ui.button(tr("Clear mask")).clicked() {
                    z.mask = [[15; 8]; 8];
                }
            });
            let side = (ui.available_width() / 8.).min(24.);
            let (rect, response) =
                ui.allocate_exact_size(egui::Vec2::splat(side * 8.), egui::Sense::click_and_drag());
            for (row, line) in z.mask.iter_mut().rev().enumerate() {
                for (col, value) in line.iter_mut().enumerate() {
                    let cell = egui::Rect::from_min_size(
                        rect.min + egui::vec2(col as f32, row as f32) * side,
                        egui::Vec2::splat(side),
                    );
                    if (response.clicked() || response.is_pointer_button_down_on())
                        && response
                            .interact_pointer_pos()
                            .is_some_and(|p| cell.contains(p))
                    {
                        *value = d.brush;
                    }
                    ui.painter().rect_filled(
                        cell.shrink(1.),
                        1.,
                        egui::Color32::from_gray(24 + (*value).min(15) * 15),
                    );
                }
            }
        });
        let exists = saved.is_some_and(|s| s.zones.contains_key(&d.name));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Place at cursor")).clicked() {
                d.pending = Some(Action::Place);
            }
            if let Some(s) = selected.filter(|_| ui.button(tr("Place at selection")).clicked()) {
                z.center = s.pose.pos;
                d.pending = Some(Action::Update);
            }
            if ui
                .add_enabled(exists, egui::Button::new(tr("Update in place")))
                .clicked()
            {
                if let Some(old) = saved.and_then(|s| s.zones.get(&d.name)) {
                    z.center = old.center;
                }
                d.pending = Some(Action::Update);
            }
            if ui
                .add_enabled(exists, egui::Button::new(tr("Remove zone")))
                .clicked()
            {
                d.pending = Some(Action::Remove);
            }
            if ui.button(tr("New zone")).clicked() {
                *z = Zone::default();
                d.name.clear();
            }
        });
        ui.collapsing(tr("Lighting and fog"), |ui| {
            ui.small(tr(
                "Requires weather.write. Solar hour changes sun direction only.",
            ));
            let s = &mut d.sky;
            ui.add(egui::Slider::new(&mut s.hour, 0.0..=24.).text(tr("Solar hour")));
            for (label, v) in [
                (tr("Ambient"), &mut s.ambient),
                (tr("Sunlight"), &mut s.light),
                (tr("Fog density"), &mut s.density),
                (tr("Blend"), &mut s.weight),
            ] {
                ui.add(egui::Slider::new(v, 0.0..=1.).text(label));
            }
            for (label, v) in [
                (tr("Sun color"), &mut s.tint),
                (tr("Fog color"), &mut s.fog),
            ] {
                ui.horizontal(|ui| {
                    ui.label(label);
                    ui.color_edit_button_rgb(v);
                });
            }
            for (label, v) in [(tr("Fog start"), &mut s.near), (tr("Fog end"), &mut s.far)] {
                ui.add(
                    egui::Slider::new(v, 0.0..=100000.)
                        .logarithmic(true)
                        .text(label),
                );
            }
            if ui.button(tr("Apply lighting and fog")).clicked() {
                d.pending = Some(Action::Sky);
            }
            if ui
                .add_enabled(
                    saved.is_some_and(|s| s.sky.is_some()),
                    egui::Button::new(tr("Clear lighting and fog")),
                )
                .clicked()
            {
                d.pending = Some(Action::ClearSky);
            }
        });
        ui.collapsing(tr("Simulation speed"), |ui| {
            ui.small(tr(
                "Requires physics.write. Scales world and player together.",
            ));
            ui.add(egui::Slider::new(&mut d.speed, 0.05..=4.).text(tr("Time scale")));
            if ui.button(tr("Apply speed")).clicked() {
                d.pending = Some(Action::Speed);
            }
            if ui
                .add_enabled(
                    saved.is_some_and(|s| s.speed.is_some()),
                    egui::Button::new(tr("Clear speed")),
                )
                .clicked()
            {
                d.pending = Some(Action::ClearSpeed);
            }
        });
        if saved.is_some() {
            if ui.button(tr("Replay environment")).clicked() {
                d.pending = Some(Action::Replay);
            }
            if ui.button(tr("Reset all editor weather and time")).clicked() {
                d.pending = Some(Action::Reset);
            }
        }
    }
    pub(super) fn tick(
        &mut self,
        scene: &mut Scene,
        at: Pose,
        _selected: Option<&Selection>,
        owner: &str,
        gizmos: &mut Gizmos,
    ) -> Result<Option<String>, String> {
        let d = &mut self.draft;
        if owner.is_empty() || owner != d.owner {
            d.pending = None;
            return Ok(None);
        }
        if d.guides {
            if let Some(layout) = self.owners.get(owner) {
                for z in layout.zones.values() {
                    z.guide(gizmos, z.center, Color::srgb(0.2, 0.7, 1.));
                }
            }
            d.zone.guide(gizmos, at.pos, Color::srgb(1., 0.8, 0.2));
        }
        let Some(action) = d.pending.take() else {
            return Ok(None);
        };
        let mut next = self.owners.get(owner).cloned().unwrap_or_default();
        let code = next.change(d, action, at)?;
        if code.is_empty() {
            return Ok(None);
        }
        author::eval(scene, owner, &code)?;
        if next.zones.is_empty() && next.sky.is_none() && next.speed.is_none() {
            self.owners.remove(owner);
        } else {
            self.owners.insert(owner.into(), next);
        }
        match action {
            Action::Reset => *d = Draft::default(),
            Action::ClearSpeed => d.speed = 1.,
            Action::ClearSky => d.sky = Sky::default(),
            Action::Place => d.zone.center = at.pos,
            _ => {}
        }
        Ok(Some(tr("Environment updated").into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zone_mask_and_owner_replay() {
        let mut t = Tool::default();
        let mut d = Draft {
            name: "front".into(),
            ..Default::default()
        };
        d.zone.mask[0][0] = 0;
        d.zone.flood = true;
        d.zone.velocity = [4., -5.];
        let layout = t.owners.entry("demo".into()).or_default();
        let code = layout
            .change(&d, Action::Place, Pose::at([12., 34., 56.]))
            .unwrap();
        assert!(code.contains("center={x=12,y=34}") && code.contains("velocity={x=4,y=-5}"));
        assert!(
            code.contains("flood=true") && code.contains(&format!("mask=\"0{}\"", "f".repeat(63)))
        );
        t.draft = d;
        let restored: Tool = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert!(restored.draft.name.is_empty());
        assert_eq!(restored.source("demo").unwrap(), code);
        assert!(restored.source("other").unwrap().is_empty());
    }
    #[test]
    fn rejects_invalid_zones_and_limits_new_layers() {
        let mut d = Draft::default();
        let mut l = Layout::default();
        let at = Pose::at([0.; 3]);
        for i in 0..16 {
            d.name = i.to_string();
            l.change(&d, Action::Place, at).unwrap();
        }
        assert!(l.change(&d, Action::Place, at).is_ok());
        d.name = "overflow".into();
        assert!(l.change(&d, Action::Place, at).is_err());
        assert!(l.replay().unwrap().len() < 16384);
        assert!(d.zone.code("x\");error()").is_err());
        d.zone.mask[2][1] = 16;
        assert!(d.zone.code("x").is_err());
        d.zone.mask[2][1] = 0;
        d.zone.rain = f32::NAN;
        assert!(d.zone.code("x").is_err());
    }
    #[test]
    fn reset_clears_authored_contributions_only() {
        let d = Draft {
            name: "front".into(),
            speed: 0.5,
            ..Default::default()
        };
        let mut l = Layout::default();
        let at = Pose::at([0.; 3]);
        for a in [Action::Sky, Action::Speed, Action::Place] {
            l.change(&d, a, at).unwrap();
        }
        let code = l.replay().unwrap();
        assert!(
            code.contains("sun_direction=")
                && code.contains("fog_end=6000")
                && code.contains(",0.5,0.5)")
        );
        let clear = l.change(&d, Action::Reset, at).unwrap();
        assert!(clear.contains("weather.clear_layer(\"forge.sky\")"));
        assert!(clear.contains("mod_scope.clear_layer(\"forge.speed\")"));
        assert!(clear.contains("surface_weather.clear_layer(\"front\")"));
        assert!(l.replay().unwrap().is_empty());
    }
}
