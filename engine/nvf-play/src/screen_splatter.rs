//! Blood on the screen: the splats scripts put there (TriggerScreenSplatter,
//! SetScreenSplatterFade, ClearScreenSplatter; docs/spec-notes/screen-splatter.md).
//!
//! The opening is the only caller in the shipped plugins (`QUST 0x00102037` stages 36–39
//! and 50, cleared at stage 100) [observed: decoded scripts]: Benny's shots leave blood
//! over the player's view. Each call puts `count` splats on the screen
//! (`fnv_game::functions::ui::SplatterTrigger`), each at a random place, with a random
//! size and opacity from the game settings (`fBloodSplatter*`) [observed: the values in
//! FalloutNV.esm; documented: their names], fitted to the original's pictures of the
//! capture job `fx_screen_splatter_look` (screen-splatter.md §5, 2026-10-18):
//!
//! - count: that many splats; 100 darkened the screen about seven times as much as 10, so
//!   `iBloodSplatterMaxCount` does not cap a call [observed]. At most [`MAX_SPLATS`]
//!   here [engineering choice];
//! - size: a square, its side [`SIDE`] (2) times `fBloodSplatterMinSize` to
//!   `fBloodSplatterMaxSize` of the screen's **height**, times the call's size
//!   factor [observed at 4:3; at 16:9 fitted to §5's table, screen-splatter.md §6];
//! - opacity: between `fBloodSplatterMinOpacity` and `fBloodSplatterMaxOpacity`, or with the chance `fBloodSplatterOpacityChance` between
//!   `fBloodSplatterMinOpacity2` and `fBloodSplatterMaxOpacity2`, times the
//!   call's opacity factor with no cap at 1 (§6). A texel's alpha is the shape's alpha
//!   times the opacity, at most 1, so a strong splat's soft edge spreads;
//! - strength: a splat leaves `(1 - alpha)²` of the shown picture's brightness, and of its
//!   red more: the alpha times the colour atlas's red times a tint that grows from the
//!   screen's top left to its bottom right (`screen_splatter/splat.wesl`) [observed against
//!   a bright daytime sky, §6; hypothesis over anything else].
//!   So its red is never brighter than what is behind it;
//! - time: the call's duration (else `fBloodSplatterDuration`); the splat stays as it
//!   is for `fBloodSplatterFadeStart` of it, then fades evenly to nothing at its end
//!   [observed, §6]. Whether SetScreenSplatterFade changes that cannot be seen, since the
//!   call quits the original (§5); its share and switch are used as [hypothesis].
//!
//! The picture is the game's own textures: the shape is the alpha of a cell of
//! `textures\gore\screenbloodalpha01opt.dds`, the colour the same cell of
//! `textures\gore\screenbloodcolor01opt.dds` (both 2×2 atlases of four splats) [observed:
//! Fallout - Textures2.bsa], turned by half a turn [observed: the four shapes fitted to
//! the original's splats, §6]. The splats lie over the
//! world and under every menu and the HUD.
//!
//! **Blood when the player is hurt** (screen-splatter.md §6): each hit that takes Health
//! from the player (`crate::combat::HitFeedback::player_hurt`: a blow, a shot, an
//! explosion; not a fall, not DamageActorValue [observed]; not god mode) adds
//! a tenth of the lost Health plus a random 1 to 3 splats, the fraction dropped, whatever
//! the maximum Health, at the call factors 1 and the setting's duration, while the screen
//! holds fewer than `iBloodSplatterMaxCount` splats; a loss under 5 counts as 5
//! [observed from 0.6 Health lost up]. ClearScreenSplatter
//! leaves them [observed]; the console's ClearScreenBlood takes them too [documented].
//!
//! **No flare**: the original shows no light of its own in a splat at any opacity factor
//! [observed, §6]; what looked like glints is the red above. `fBloodSplatterFlare*` are not
//! used.
//!
//! The splats age with the game's frames while nothing holds the game (the pause menu,
//! a loading screen). `[ScreenSplatter] bScreenSplatterEnabled=1` is the original's INI
//! default [documented: Fallout_default.ini]; there is no switch to turn it off here.
//!
//! Log: `screen splatter: <n> splats on the screen (TriggerScreenSplatter <count>
//! <duration> <size> <opacity>)`, `screen splatter: cleared, <n> splats left`, `screen splatter: the last
//! splat has faded`, `screen splatter: <n> splats on the screen (hurt: <lost> of <max>
//! health)`, `screen splatter: <texture>: <why>` when the textures cannot be read (then
//! nothing is drawn).

use crate::sim::SimState;
use crate::PlaySet;
use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, BlendComponent, BlendFactor, BlendOperation, BlendState, Extent3d, RenderPipelineDescriptor, TextureDimension, TextureFormat};
use bevy::shader::ShaderRef;
use bevy::ui_render::prelude::{MaterialNode, UiMaterial, UiMaterialKey};
use bevy::window::PrimaryWindow;
use fnv_game::functions::ui::SplatterTrigger;
use nvf_assets::GameData;
use rand_chacha::ChaCha8Rng;
use rand_core::{RngCore, SeedableRng};

/// The splat shapes (alpha) and colours [observed: Fallout - Textures2.bsa].
pub const ALPHA_ATLAS: &str = "textures\\gore\\screenbloodalpha01opt.dds";
pub const COLOR_ATLAS: &str = "textures\\gore\\screenbloodcolor01opt.dds";
/// The most splats on the screen; beyond it a new splat takes the oldest's place
/// [engineering choice: one picture per splat].
pub const MAX_SPLATS: usize = 1000;
/// Cells per side of the atlases (2×2) [observed: four splats in each].
const ATLAS_SIDE: usize = 2;
/// A splat's side in the size settings' unit, as shares of the screen's height: the
/// original's 53 splats measured 0.250 to 0.369 of it, twice the settings' range
/// [observed, screen-splatter.md §6].
const SIDE: f32 = 2.0;
/// A hit's splats: one for each `HURT_STEP` Health lost and a random number in
/// `HURT_CHANCE` more, the fraction of the sum dropped; a loss under `HURT_LEAST`
/// counts as that much [observed from 0.6 Health lost up, screen-splatter.md §6; 5 is
/// fitted, 6 fits as well].
const HURT_STEP: f32 = 10.0;
const HURT_LEAST: f32 = 5.0;
const HURT_CHANCE: [f32; 2] = [1.0, 3.0];
/// How much of the colour atlas's red a splat with alpha 1 leaves of the red under it, for
/// each screen width and height its middle lies from the top left: fitted to 65 splats that
/// stood alone (screen-splatter.md §6) [observed; why it grows that way is not known].
const TINT: f32 = 0.58;
const SHADER: &str = "embedded://nvf_play/screen_splatter/splat.wesl";

/// The game settings that shape the splats. The load order gives them; the defaults, for one
/// it lacks, are what the original's splats measured (screen-splatter.md §6): their sides
/// and opacities at the least and the most, 20 s, 8 s of it unfaded, 25 on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplatterSettings {
    pub min_size: f32,
    pub max_size: f32,
    pub min_opacity: f32,
    pub max_opacity: f32,
    pub min_opacity2: f32,
    pub max_opacity2: f32,
    pub opacity_chance: f32,
    pub duration: f32,
    /// `fBloodSplatterFadeStart`: the share of its time a splat stays as it is.
    pub fade_start: f32,
    /// `iBloodSplatterMaxCount`: the most splats a hurt adds up to (hurt splats).
    pub max_count: f32,
}

impl Default for SplatterSettings {
    fn default() -> Self {
        SplatterSettings { min_size: 0.125, max_size: 0.1845, min_opacity: 0.33, max_opacity: 0.96, min_opacity2: 0.33, max_opacity2: 0.96, opacity_chance: 0.0, duration: 20.0, fade_start: 0.4, max_count: 25.0 }
    }
}

impl SplatterSettings {
    /// From the load order's game settings; a missing one keeps its default.
    pub fn from_settings(get: impl Fn(&str) -> Option<f32>) -> SplatterSettings {
        let d = SplatterSettings::default();
        let f = |name: &str, v: f32| get(name).filter(|x| x.is_finite()).unwrap_or(v);
        SplatterSettings {
            min_size: f("fBloodSplatterMinSize", d.min_size),
            max_size: f("fBloodSplatterMaxSize", d.max_size),
            min_opacity: f("fBloodSplatterMinOpacity", d.min_opacity),
            max_opacity: f("fBloodSplatterMaxOpacity", d.max_opacity),
            min_opacity2: f("fBloodSplatterMinOpacity2", d.min_opacity2),
            max_opacity2: f("fBloodSplatterMaxOpacity2", d.max_opacity2),
            opacity_chance: f("fBloodSplatterOpacityChance", d.opacity_chance),
            duration: f("fBloodSplatterDuration", d.duration),
            fade_start: f("fBloodSplatterFadeStart", d.fade_start),
            max_count: f("iBloodSplatterMaxCount", d.max_count),
        }
    }
}

/// One splat on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Splat {
    /// Its centre, as shares of the screen's width and height from the top left.
    pub center: Vec2,
    /// Its side, as a share of the screen's height.
    pub size: f32,
    /// Its opacity; above 1 its soft edge spreads.
    pub opacity: f32,
    pub duration: f32,
    pub age: f32,
    /// Its atlas cell (0..4).
    pub cell: usize,
    /// A hit's, not a script's: ClearScreenSplatter leaves it.
    pub hurt: bool,
}

impl Splat {
    /// Its opacity now: full until the fade starts (`fade`: the share of its time, or
    /// none), then down to 0 at its end.
    pub fn alpha(&self, fade: Option<f32>) -> f32 {
        if self.age >= self.duration {
            return 0.0;
        }
        let Some(start) = fade.map(|s| s.clamp(0.0, 1.0) * self.duration) else { return self.opacity };
        if self.age <= start {
            return self.opacity;
        }
        self.opacity * (1.0 - (self.age - start) / (self.duration - start).max(1e-6))
    }
}

/// A uniform number in [0, 1).
fn unit(rng: &mut ChaCha8Rng) -> f32 {
    (rng.next_u32() >> 8) as f32 / (1u32 << 24) as f32
}

/// The splats one call puts on the screen.
pub fn splats_for(t: &SplatterTrigger, s: &SplatterSettings, rng: &mut ChaCha8Rng) -> Vec<Splat> {
    let duration = t.duration.unwrap_or(s.duration).max(0.0);
    let n = (t.count as usize).min(MAX_SPLATS);
    (0..n)
        .map(|_| {
            let lerp = |a: f32, b: f32, x: f32| a + (b - a) * x;
            let center = Vec2::new(unit(rng), unit(rng));
            let size = lerp(s.min_size, s.max_size, unit(rng)) * SIDE * t.size;
            let second = unit(rng) < s.opacity_chance;
            let base = if second { lerp(s.min_opacity2, s.max_opacity2, unit(rng)) } else { lerp(s.min_opacity, s.max_opacity, unit(rng)) };
            let cell = (rng.next_u32() as usize) % (ATLAS_SIDE * ATLAS_SIDE);
            Splat { center, size, opacity: (base * t.opacity).max(0.0), duration, age: 0.0, cell, hurt: false }
        })
        .collect()
}

/// The splats a hit that took `lost` Health from the player adds, with `on` splats already
/// on the screen: `lost / 10` plus a random 1 to 3, the fraction dropped, while the screen
/// holds fewer than `iBloodSplatterMaxCount`; factors 1, the setting's duration [observed,
/// screen-splatter.md §6]. A loss under 5 counts as 5.
pub fn hurt_splats(lost: f32, on: usize, s: &SplatterSettings, rng: &mut ChaCha8Rng) -> Vec<Splat> {
    let cap = s.max_count.clamp(0.0, MAX_SPLATS as f32) as usize;
    if lost.is_nan() || lost <= 0.0 || on >= cap {
        return Vec::new();
    }
    let [least, most] = HURT_CHANCE;
    let n = ((lost.max(HURT_LEAST) / HURT_STEP + least + (most - least) * unit(rng)) as usize).min(cap - on);
    let mut new = splats_for(&SplatterTrigger { count: n as u32, duration: None, size: 1.0, opacity: 1.0 }, s, rng);
    new.iter_mut().for_each(|p| p.hurt = true);
    new
}

/// Take the scripts' splats off the screen, or `all`.
fn clear(on: &mut Vec<Splat>, all: bool) {
    on.retain(|p| p.hurt && !all);
}

/// Add new splats; beyond `max` the oldest go.
pub fn add_splats(on: &mut Vec<Splat>, new: Vec<Splat>, max: usize) {
    on.extend(new);
    if on.len() > max {
        on.drain(..on.len() - max);
    }
}

/// The four splat pictures: each atlas cell's colour with the shape's alpha (RGBA8).
pub fn compose(alpha: &[u8], color: &[u8], side: usize) -> Vec<Vec<u8>> {
    let cell = side / ATLAS_SIDE;
    (0..ATLAS_SIDE * ATLAS_SIDE)
        .map(|c| {
            let (cx, cy) = ((c % ATLAS_SIDE) * cell, (c / ATLAS_SIDE) * cell);
            let mut px = Vec::with_capacity(cell * cell * 4);
            for y in 0..cell {
                for x in 0..cell {
                    let i = ((cy + y) * side + cx + x) * 4;
                    px.extend_from_slice(&[color[i], color[i + 1], color[i + 2], alpha[i + 3]]);
                }
            }
            px
        })
        .collect()
}

/// The splats' pictures, one for each atlas cell.
type Pictures = Vec<Handle<Image>>;

/// One splat's look (`screen_splatter/splat.wesl`).
#[derive(Asset, TypePath, AsBindGroup, Clone, Debug)]
pub struct SplatMaterial {
    /// Its opacity now and its red's tint ([`TINT`]).
    #[uniform(0)]
    look: Vec4,
    #[texture(1)]
    #[sampler(2)]
    picture: Handle<Image>,
}

impl UiMaterial for SplatMaterial {
    fn fragment_shader() -> ShaderRef {
        SHADER.into()
    }

    /// The shader gives what each colour keeps of the picture under it, so the blend is
    /// `under * (1 - alpha) + under * colour`: the red is tinted, never lit. On a layer of
    /// the interface alone (frame generation) there is nothing under it: there a splat is
    /// dark without its red, which the frame generation takes from the real frame.
    fn specialize(descriptor: &mut RenderPipelineDescriptor, _key: UiMaterialKey<Self>) {
        let blend = BlendState { color: BlendComponent { src_factor: BlendFactor::Dst, dst_factor: BlendFactor::OneMinusSrcAlpha, operation: BlendOperation::Add }, alpha: BlendComponent::OVER };
        for target in descriptor.fragment.iter_mut().flat_map(|f| &mut f.targets).flatten() {
            target.blend = Some(blend);
        }
    }
}

#[derive(Resource)]
pub struct ScreenSplatter {
    pub splats: Vec<Splat>,
    /// SetScreenSplatterFade's share and switch.
    fade: Option<(f32, bool)>,
    settings: Option<SplatterSettings>,
    /// The `World::settings_generation` `settings` were read at.
    settings_generation: u64,
    /// The splat pictures, once read (`Err`: they cannot be).
    pictures: Option<Result<Pictures, String>>,
    clears_seen: u64,
    blood_clears_seen: u64,
    rng: ChaCha8Rng,
    root: Option<Entity>,
}

impl Default for ScreenSplatter {
    fn default() -> Self {
        ScreenSplatter { splats: Vec::new(), fade: None, settings: None, settings_generation: 0, pictures: None, clears_seen: 0, blood_clears_seen: 0, rng: ChaCha8Rng::seed_from_u64(0x5B1A_77E2), root: None }
    }
}

impl ScreenSplatter {
    /// The splat settings, read again after a game setting changed.
    fn settings_now(&mut self, sim: Option<&SimState>) -> SplatterSettings {
        let generation = sim.map_or(0, |s| s.world.settings_generation());
        if std::mem::replace(&mut self.settings_generation, generation) != generation {
            self.settings = None;
        }
        *self.settings.get_or_insert_with(|| settings_of(sim))
    }
}

/// The share of a splat's time after which it fades, or none: the setting's (`start`)
/// [observed, screen-splatter.md §6] unless SetScreenSplatterFade said otherwise
/// [hypothesis: the call's meaning].
pub fn fade_share(fade: Option<(f32, bool)>, start: f32) -> Option<f32> {
    match fade {
        Some((share, true)) => Some(share),
        Some((_, false)) => None,
        None => Some(start),
    }
}

#[derive(Component)]
struct SplatRoot;
#[derive(Component)]
struct SplatPicture(usize);

pub struct ScreenSplatterPlugin;

impl Plugin for ScreenSplatterPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ScreenSplatter>().add_systems(Update, (take_requests, take_hurts, age).chain().in_set(PlaySet::Ui));
        // Drawn only where assets are served (not in headless tests).
        if app.world().contains_resource::<bevy::asset::io::embedded::EmbeddedAssetRegistry>() {
            bevy::asset::embedded_asset!(app, "screen_splatter/splat.wesl");
            app.add_plugins(bevy::ui_render::UiMaterialPlugin::<SplatMaterial>::default());
            app.add_systems(Update, draw.after(age).in_set(PlaySet::Ui));
        }
    }
}

/// Read and compose the splat pictures.
fn read_pictures(data: &GameData, images: &mut Assets<Image>) -> Result<Pictures, String> {
    let decode = |path: &str| -> Result<(usize, Vec<u8>), String> {
        let bytes = data.read(path).ok_or_else(|| format!("{path}: not in the game's files"))?;
        let bytes = fnv_dds::normalize_dds(&bytes).map_err(|e| format!("{path}: {e}"))?;
        let dds = fnv_dds::Dds::parse(&bytes).map_err(|e| format!("{path}: {e}"))?;
        let (w, h) = (dds.header.width, dds.header.height);
        if w == 0 || w != h || !(w as usize).is_multiple_of(ATLAS_SIDE) {
            return Err(format!("{path}: {w}x{h}, not a square atlas"));
        }
        let rgba = fnv_dds::decode_blocks(dds.format, w, h, dds.levels[0][0]).or_else(|| fnv_dds::to_rgba8(dds.format, dds.levels[0][0])).ok_or_else(|| format!("{path}: its format is not decoded"))?;
        Ok((w as usize, rgba))
    };
    let (side, alpha) = decode(ALPHA_ATLAS)?;
    let (side2, color) = decode(COLOR_ATLAS)?;
    if side != side2 {
        return Err(format!("{COLOR_ATLAS}: {side2} wide, the shapes {side}"));
    }
    let cell = (side / ATLAS_SIDE) as u32;
    let size = Extent3d { width: cell, height: cell, depth_or_array_layers: 1 };
    let usage = RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD;
    Ok(compose(&alpha, &color, side).into_iter().map(|px| images.add(Image::new(size, TextureDimension::D2, px, TextureFormat::Rgba8UnormSrgb, usage))).collect())
}

/// The splats hits on the player add (`HitFeedback::player_hurt`).
fn take_hurts(mut splatter: ResMut<ScreenSplatter>, feedback: Option<ResMut<crate::combat::HitFeedback>>, sim: Option<Res<SimState>>, tweaks: Option<Res<crate::tweaks::TweakSettings>>) {
    use crate::tweaks::wears_power_armor;
    let Some(mut feedback) = feedback else { return };
    if feedback.player_hurt.is_empty() {
        return;
    }
    // The player's tweak: no blood on the screen while the player wears power armour on
    // the body [design: docs/design/tweaks.md].
    if tweaks.as_ref().is_some_and(|t| t.power_armor_no_screen_blood) && sim.as_deref().is_some_and(|s| wears_power_armor(&s.world, fnv_sim::FormId::PLAYER_REF)) {
        feedback.player_hurt.clear();
        return;
    }
    let sp = &mut *splatter;
    let settings = sp.settings_now(sim.as_deref());
    // The player's tweak: hits below this much health put no blood up [design: docs/design/tweaks.md].
    let least = tweaks.as_ref().map_or(0.0, |t| t.min_splatter_damage);
    for (lost, max) in std::mem::take(&mut feedback.player_hurt) {
        if lost < least {
            continue;
        }
        let new = hurt_splats(lost, sp.splats.len(), &settings, &mut sp.rng);
        if new.is_empty() {
            continue;
        }
        add_splats(&mut sp.splats, new, MAX_SPLATS);
        info!("screen splatter: {} splats on the screen (hurt: {lost:.1} of {max:.0} health)", sp.splats.len());
    }
}

/// The splat settings from the game settings as they are now.
fn settings_of(sim: Option<&SimState>) -> SplatterSettings {
    sim.map_or_else(SplatterSettings::default, |s| SplatterSettings::from_settings(|n| s.world.setting_f32(n)))
}

/// The scripts' calls (`UiRequests::splatter`): clear, fade, new splats.
fn take_requests(mut splatter: ResMut<ScreenSplatter>, script: Option<ResMut<crate::script::ScriptState>>, sim: Option<Res<SimState>>) {
    let Some(rt) = script.and_then(|s| s.into_inner().rt.as_mut()) else { return };
    let asked = &mut rt.game.ui.splatter;
    let sp = &mut *splatter;
    if asked.clears != sp.clears_seen {
        sp.clears_seen = asked.clears;
        // The hits' splats go only by ClearScreenBlood.
        let all = std::mem::replace(&mut sp.blood_clears_seen, asked.blood_clears) != asked.blood_clears;
        let before = sp.splats.len();
        clear(&mut sp.splats, all);
        if sp.splats.len() != before {
            info!("screen splatter: cleared, {} splats left", sp.splats.len());
        }
    }
    sp.fade = asked.fade;
    if asked.triggers.is_empty() {
        return;
    }
    let settings = sp.settings_now(sim.as_deref());
    for t in std::mem::take(&mut asked.triggers) {
        let new = splats_for(&t, &settings, &mut sp.rng);
        add_splats(&mut sp.splats, new, MAX_SPLATS);
        info!(
            "screen splatter: {} splats on the screen (TriggerScreenSplatter {} {} {} {})",
            sp.splats.len(),
            t.count,
            t.duration.unwrap_or(settings.duration),
            t.size,
            t.opacity
        );
    }
}

/// The splats age while nothing holds the game; spent ones go.
fn age(time: Res<Time>, paused: Res<crate::pause::Paused>, loading: Res<crate::loading::Loading>, mut splatter: ResMut<ScreenSplatter>) {
    if splatter.splats.is_empty() || paused.0 || loading.active() {
        return;
    }
    let dt = time.delta_secs();
    for s in &mut splatter.splats {
        s.age += dt;
    }
    splatter.splats.retain(|s| s.age < s.duration);
    if splatter.splats.is_empty() {
        info!("screen splatter: the last splat has faded");
    }
}

/// Draw the splats: one picture each over the screen, under the HUD and menus.
#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    mut splatter: ResMut<ScreenSplatter>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut materials: ResMut<Assets<SplatMaterial>>,
    mut pictures: Query<(&SplatPicture, &mut Node, &MaterialNode<SplatMaterial>)>,
) {
    let sp = &mut *splatter;
    if sp.splats.is_empty() {
        if let Some(root) = sp.root.take() {
            commands.entity(root).despawn();
        }
        return;
    }
    let Some(data) = data else { return };
    let pics = match sp.pictures.get_or_insert_with(|| read_pictures(&data, &mut images)) {
        Ok(p) => p,
        Err(e) => {
            warn!("screen splatter: {e}; nothing is drawn");
            sp.splats.clear();
            return;
        }
    };
    let Ok(w) = windows.single() else { return };
    let (width, height) = (w.width(), w.height());
    let settings = sp.settings.unwrap_or_default();
    let fade = fade_share(sp.fade, settings.fade_start);
    // The pictures follow the splats: rebuilt when their number changed.
    let count = pictures.iter().count();
    if sp.root.is_none() || count != sp.splats.len() {
        if let Some(root) = sp.root.take() {
            commands.entity(root).despawn();
        }
        let laid: Vec<(Node, MaterialNode<SplatMaterial>)> =
            sp.splats.iter().map(|s| (layout(s, width, height), MaterialNode(materials.add(SplatMaterial { look: look(s, fade), picture: pics[s.cell % pics.len()].clone() })))).collect();
        let root = commands
            .spawn((SplatRoot, Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, GlobalZIndex(-1), Pickable::IGNORE))
            .with_children(|r| {
                for (i, (node, material)) in laid.into_iter().enumerate() {
                    r.spawn((SplatPicture(i), material, node, Pickable::IGNORE));
                }
            })
            .id();
        sp.root = Some(root);
    }
    for (pic, mut node, material) in &mut pictures {
        let Some(s) = sp.splats.get(pic.0) else { continue };
        node.set_if_neq(layout(s, width, height));
        // A splat that went made way for the next: its picture can have changed too.
        let (now, picture) = (look(s, fade), &pics[s.cell % pics.len()]);
        if materials.get(&material.0).is_some_and(|m| m.look != now || m.picture != *picture) {
            if let Some(mut m) = materials.get_mut(&material.0) {
                (m.look, m.picture) = (now, picture.clone());
            }
        }
    }
}

/// A splat's place and size on a window of `width` × `height`.
fn layout(s: &Splat, width: f32, height: f32) -> Node {
    let side = s.size * height;
    Node { position_type: PositionType::Absolute, width: Val::Px(side), height: Val::Px(side), left: Val::Px(s.center.x * width - side / 2.0), top: Val::Px(s.center.y * height - side / 2.0), ..default() }
}

/// The shader's numbers for a splat now.
fn look(s: &Splat, fade: Option<f32>) -> Vec4 {
    Vec4::new(s.alpha(fade), TINT * (s.center.x + s.center.y), 0.0, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::render::render_resource::FragmentState;

    fn trigger(count: u32, duration: Option<f32>, size: f32, opacity: f32) -> SplatterTrigger {
        SplatterTrigger { count, duration, size, opacity }
    }

    #[test]
    fn a_call_puts_its_count_on_the_screen_within_the_settings_ranges() {
        let s = SplatterSettings::default();
        let mut rng = ChaCha8Rng::seed_from_u64(1);
        let splats = splats_for(&trigger(12, Some(25.0), 2.0, 1.0), &s, &mut rng);
        assert_eq!(splats.len(), 12);
        for p in &splats {
            assert!(p.size >= s.min_size * SIDE * 2.0 && p.size <= s.max_size * SIDE * 2.0, "{p:?}");
            assert!(p.opacity >= s.min_opacity2 && p.opacity <= s.max_opacity, "{p:?}");
            assert!((0.0..1.0).contains(&p.center.x) && (0.0..1.0).contains(&p.center.y));
            assert_eq!(p.duration, 25.0);
            assert!(p.cell < 4);
        }
        // The opacity factor with no cap at 1 (the original's factor 2 darkened more than
        // 1); no duration: the setting's.
        let strong = splats_for(&trigger(50, None, 1.0, 2.0), &s, &mut rng);
        assert!(strong.iter().all(|p| p.opacity >= 0.6 && p.opacity <= 2.0 && p.duration == 20.0));
        assert!(strong.iter().any(|p| p.opacity > 1.0));
    }

    #[test]
    fn a_call_is_not_capped_at_the_max_count_setting() {
        let s = SplatterSettings::default();
        let mut rng = ChaCha8Rng::seed_from_u64(2);
        let mut on = Vec::new();
        // The original's 100 darkened about seven times as much as 10.
        add_splats(&mut on, splats_for(&trigger(100, Some(20.0), 2.0, 2.0), &s, &mut rng), MAX_SPLATS);
        assert_eq!(on.len(), 100);
        add_splats(&mut on, splats_for(&trigger(u32::MAX, Some(21.0), 1.0, 1.0), &s, &mut rng), MAX_SPLATS);
        assert_eq!(on.len(), MAX_SPLATS);
        assert!(on.iter().all(|p| p.duration == 21.0), "beyond the engine's bound the newest stay");
    }

    #[test]
    fn a_hurt_adds_splats_by_the_health_lost_up_to_the_max_count() {
        let s = SplatterSettings::default();
        let mut rng = ChaCha8Rng::seed_from_u64(3);
        // The fewest and the most splats a hit can leave (screen-splatter.md §6), and their mean.
        for (lost, least, most, mean) in [(0.1, 1, 3, 2.0), (4.5, 1, 3, 2.0), (6.0, 1, 3, 2.1), (22.0, 3, 5, 3.7), (30.0, 4, 5, 4.5), (45.0, 5, 7, 6.0), (60.0, 7, 8, 7.5), (200.0, 21, 22, 21.5), (250.0, 25, 25, 25.0), (5000.0, 25, 25, 25.0)] {
            let n: Vec<usize> = (0..2000).map(|_| hurt_splats(lost, 0, &s, &mut rng).len()).collect();
            assert_eq!((n.iter().min(), n.iter().max()), (Some(&least), Some(&most)), "{lost} Health lost");
            let seen = n.iter().sum::<usize>() as f32 / n.len() as f32;
            assert!((seen - mean).abs() < 0.08, "{lost} Health lost: {seen}");
        }
        assert!(hurt_splats(30.0, 0, &s, &mut rng).iter().all(|p| p.duration == s.duration && p.size <= s.max_size * SIDE && p.opacity <= s.max_opacity));
        assert_eq!(hurt_splats(125.0, 15, &s, &mut rng).len(), 10, "up to iBloodSplatterMaxCount on the screen");
        assert!(hurt_splats(125.0, 25, &s, &mut rng).is_empty());
        assert!(hurt_splats(0.0, 0, &s, &mut rng).is_empty() && hurt_splats(f32::NAN, 0, &s, &mut rng).is_empty());
    }

    #[test]
    fn clearing_the_splatter_leaves_the_hurt_blood() {
        let s = SplatterSettings::default();
        let mut rng = ChaCha8Rng::seed_from_u64(5);
        let mut on = splats_for(&trigger(10, None, 1.0, 1.0), &s, &mut rng);
        add_splats(&mut on, hurt_splats(60.0, 0, &s, &mut rng), MAX_SPLATS);
        let hurt = on.len() - 10;
        clear(&mut on, false);
        assert!(hurt >= 7 && on.len() == hurt && on.iter().all(|p| p.hurt), "ClearScreenSplatter");
        clear(&mut on, true);
        assert!(on.is_empty(), "ClearScreenBlood");
    }

    #[test]
    fn the_red_grows_to_the_bottom_right_with_the_opacity_apart() {
        let at = |x: f32, y: f32| look(&Splat { center: Vec2::new(x, y), size: 0.3, opacity: 1.6, duration: 20.0, age: 0.0, cell: 0, hurt: false }, Some(0.4));
        assert_eq!(at(0.0, 0.0), Vec4::new(1.6, 0.0, 0.0, 0.0));
        assert!((at(0.5, 0.5).y - 0.58).abs() < 1e-6 && (at(0.9, 0.8).y - at(0.8, 0.9).y).abs() < 1e-6);
    }

    #[test]
    fn a_splat_tints_the_picture_under_it_and_adds_no_light() {
        let mut d = RenderPipelineDescriptor { fragment: Some(FragmentState { targets: vec![Some(TextureFormat::Bgra8UnormSrgb.into())], ..default() }), ..default() };
        SplatMaterial::specialize(&mut d, UiMaterialKey { target_format: TextureFormat::Bgra8UnormSrgb, bind_group_data: () });
        let blend = d.fragment.unwrap().targets[0].as_ref().unwrap().blend.unwrap();
        assert_eq!((blend.color.src_factor, blend.color.dst_factor), (BlendFactor::Dst, BlendFactor::OneMinusSrcAlpha));
    }

    #[test]
    fn splats_stay_for_the_settings_share_of_their_time_then_fade() {
        let mut p = Splat { center: Vec2::splat(0.5), size: 0.2, opacity: 0.8, duration: 20.0, age: 0.0, cell: 0, hurt: false };
        let default = fade_share(None, SplatterSettings::default().fade_start);
        for (age, alpha) in [(0.0, 0.8), (8.0, 0.8), (14.0, 0.4), (17.0, 0.2), (20.0, 0.0)] {
            p.age = age;
            assert!((p.alpha(default) - alpha).abs() < 1e-6, "at {age} s");
        }
        p.age = 10.0;
        assert_eq!(p.alpha(fade_share(Some((0.5, true)), 0.4)), 0.8, "SetScreenSplatterFade's share");
        p.age = 15.0;
        assert!((p.alpha(fade_share(Some((0.5, true)), 0.4)) - 0.4).abs() < 1e-6);
        assert_eq!(p.alpha(fade_share(Some((0.5, false)), 0.4)), 0.8, "fade off: full to the end");
        p.age = 20.0;
        assert_eq!(p.alpha(None), 0.0);
    }

    #[test]
    fn a_splat_is_a_square_of_the_screens_height() {
        let p = Splat { center: Vec2::new(0.5, 0.25), size: 0.3, opacity: 0.8, duration: 20.0, age: 0.0, cell: 0, hurt: false };
        let n = layout(&p, 1600.0, 900.0);
        assert_eq!((n.width, n.height, n.left, n.top), (Val::Px(270.0), Val::Px(270.0), Val::Px(665.0), Val::Px(90.0)));
        assert_eq!(layout(&p, 1200.0, 900.0).width, n.width, "a wider screen has no larger splats");
    }

    #[test]
    fn settings_come_from_the_game_settings() {
        let s = SplatterSettings::from_settings(|n| match n {
            "fBloodSplatterDuration" => Some(5.0),
            "fBloodSplatterMinSize" => Some(f32::NAN),
            _ => None,
        });
        assert_eq!(s.duration, 5.0);
        assert_eq!(s.min_size, SplatterSettings::default().min_size, "a setting that is not a number keeps the default");
    }

    #[test]
    fn each_picture_is_a_cell_colour_with_the_shape_alpha() {
        // A 4×4 atlas: 2×2 cells of 2×2 texels; colour red = the cell index, alpha = 10 + cell.
        let side = 4;
        let mut alpha = vec![0u8; side * side * 4];
        let mut color = vec![0u8; side * side * 4];
        for y in 0..side {
            for x in 0..side {
                let c = (y / 2) * 2 + x / 2;
                let i = (y * side + x) * 4;
                color[i] = c as u8;
                color[i + 3] = 255;
                alpha[i] = 99;
                alpha[i + 3] = 10 + c as u8;
            }
        }
        let cells = compose(&alpha, &color, side);
        assert_eq!(cells.len(), 4);
        for (c, px) in cells.iter().enumerate() {
            assert_eq!(px.len(), 16);
            assert!(px.chunks(4).all(|t| t[0] == c as u8 && t[3] == 10 + c as u8));
        }
    }
}
