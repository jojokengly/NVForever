//! Where the eyepiece of a first-person weapon model's scope is, for the code mods that draw
//! a scope themselves (`viewmodel:ScopeLens`, docs/design/code-mods-render-extensions.md) and
//! Code Mods 0.5 optic discovery (`docs/codemods/optic-detection.md`): the gun is lined up by
//! it and the mod's display goes on it. The engine draws no lens of its own.
//!
//! - **The table** [observed: `fnvtool nif decode` of each model in `Fallout -
//!   Meshes.bsa`, 2026-10-26]: per model file, the middle of the scope's rear end in the
//!   weapon model's frame (the root's own transform left out, as the shapes are placed;
//!   +X down the barrel, +Y up, +Z to the side), and the radius of the tube there. Measured
//!   on the shape named in the comment: its vertices nearest the eye, the radius half
//!   their sideways (Z) spread, the middle that far below their top (mounts hang below).
//! - The sniper rifles' `##ScopeLens:0` is the glass itself (two domed caps): the disc
//!   goes just behind the rear dome. The others are open tubes: the disc goes just inside
//!   the rear rim, so the rim frames it [design].
//! - On a model not in the table the mod's own mesh is the display, unless Code Mods 0.5 is
//!   active, in which case [`resolve_eyepiece`] consults custom `"optic"` definitions,
//!   calibrated stock/DLC poses, and dynamic NIF geometry discovery ([`geometry`]).

pub mod geometry;

use bevy::math::{Mat3, Quat, Vec3};
use bevy::prelude::{info, Commands, Component, Entity, Name, Transform, Visibility};
use std::collections::HashMap;

/// A scope's eyepiece in the weapon model's frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eyepiece {
    /// Where the lens disc goes.
    pub centre: Vec3,
    /// The disc's radius (a little inside the tube's).
    pub radius: f32,
    /// Extra measured anchors are available to custom optics without
    /// changing which models use the vanilla/0.4.1 table.
    pub custom_only: bool,
    /// Optic forward axis in the weapon model's frame (`+X` for standard scopes).
    pub forward: Vec3,
    /// Optic up axis in the weapon model's frame (`+Y` for standard scopes).
    pub up: Vec3,
}

impl Eyepiece {
    /// Orientation of the [`LensMount`] entity under the weapon holder: `+Z` faces the
    /// viewer (`-forward`), `+Y` is `up`, and `+X` is right (`forward × up`).
    pub fn mount_rotation(&self) -> Quat {
        let fwd = self.forward.normalize_or(Vec3::X);
        let mut right = fwd.cross(self.up);
        if right.length_squared() < 1e-6 {
            right = fwd.any_orthonormal_vector();
        } else {
            right = right.normalize();
        }
        let up = right.cross(fwd).normalize_or(Vec3::Y);
        Quat::from_mat3(&Mat3::from_cols(right, up, -fwd))
    }
}

/// The entity at a first-person weapon's eyepiece that a code mod's scope display is
/// put on (`codemod_render_fx.rs` `sync_scope_surface`): its +Z faces the eye, +Y is up; `radius` is the disc's.
#[derive(Component, Debug, Clone, Copy)]
pub struct LensMount {
    pub radius: f32,
}

/// How far behind the eyepiece the eye is put while looking through it (model units)
/// [design: the scope body about half the screen's height at the default field of view].
pub const EYE_RELIEF: f32 = 14.0;

/// The disc's share of the tube's measured radius [design].
const INSIDE: f32 = 0.95;

/// Bounded per-path cache capacity for dynamically discovered optics [design].
const MAX_OPTIC_CACHE_ENTRIES: usize = 128;

/// Model file name (lower case, no folder) → rear end (x, y, z) and tube radius.
const TABLE: &[(&str, [f32; 3], f32)] = &[
    // `##ScopeLens:0`: rear dome tip x −1.40, rim radius 1.37.
    ("sniperrifle.nif", [-1.45, 11.84, 0.0], 1.37),
    ("sniperrifleunique.nif", [-1.45, 11.84, 0.0], 1.37),
    ("sniperriflesuppressor.nif", [-1.45, 11.84, 0.0], 1.37),
    // `Lens:0` (glass caps): rear x 2.29, radius 0.87.
    ("trailcarbinescope.nif", [2.24, 8.95, 0.0], 0.87),
    // `HuntingRifleScope*:0` tube: rear rim x 0.87, radius 1.42.
    ("huntingriflescope.nif", [0.97, 10.07, 0.0], 1.42),
    ("huntingriflescopeextmag.nif", [0.97, 10.07, 0.0], 1.42),
    ("huntingriflescopecustaction.nif", [0.97, 10.06, 0.0], 1.42),
    ("huntingrifleallmods.nif", [0.97, 10.06, 0.0], 1.42),
    // `VarmintScope:0` tube: eyepiece x −1.5 to 0 (a knob sticks out behind it), z ±1.63,
    // y 8.51–11.77.
    ("varmintriflescp.nif", [-1.3, 10.14, 0.0], 1.55),
    ("varmintriflescpext.nif", [-1.3, 10.14, 0.0], 1.55),
    ("varmintriflescpsil.nif", [-1.3, 10.14, 0.0], 1.55),
    ("varmintriflescopedsilencedext.nif", [-1.3, 10.14, 0.0], 1.55),
    ("varmintrifleunique.nif", [-1.3, 10.14, 0.0], 1.55),
    // `Scope:0` (tube and mount): rear x −3.56, radius 1.20.
    ("9mmscp.nif", [-3.46, 8.99, 0.0], 1.2),
    ("9mmextclipscp.nif", [-3.46, 8.99, 0.0], 1.2),
    // `Scope:0`: rear x 0.5–1.5, y 13.34–16.56, z −3.0–2.7 (a wide bell) [observed;
    // the least sure of the table].
    ("laserriflescope.nif", [0.6, 14.95, -0.14], 1.5),
    ("laserriflescopebeamsplitter.nif", [0.6, 14.95, -0.14], 1.5),
    // Rear rings in the merged `AntiMaterialRifle:0` and `GaussRifle:0` shapes, after their
    // local transforms [observed: fnvtool nif decode, Fallout - Meshes.bsa, 2handrifle,
    // 2026-12-15]. The disc sits just ahead of the glass toward the viewer [design].
    ("antimaterialrifle.nif", [-0.14, 10.344, 0.0], 1.08),
    ("gaussrifle.nif", [2.84, 13.439, -0.386], 1.37),
    ("1stpersongaussrifleunique.nif", [2.84, 13.439, -0.386], 1.37),
];

type Calibration = (&'static str, [f32; 3], f32, [f32; 3], [f32; 3]);

/// Calibrated stock and DLC optic poses gated to Code Mods 0.5 active sessions
/// (`custom_only: true` so vanilla and 0.4.1 behavior remain unchanged).
/// [observed: `fnvtool nif decode` of `Fallout - Meshes.bsa`, `DeadMoney - Main.bsa`,
/// `LonesomeRoad - Main.bsa`, and `GunRunnersArsenal - Main.bsa`, 2026-12-17].
const CALIBRATED_OPTICS: &[Calibration] = &[
    // Sniper Rifle Carbon Fiber variants (`##ScopeLens:0`, rear dome tip x -1.40, rim 1.37).
    ("sniperriflecarbonfiber.nif", [-1.45, 11.84, 0.0], 1.37, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("sniperriflecarbonfibersuppressor.nif", [-1.45, 11.84, 0.0], 1.37, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // Laser Rifle Shifter Optics + Scope variants (`Box01:0` wide bell).
    ("laserriflescopeshifteroptics.nif", [0.6, 14.95, -0.14], 1.5, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("laserriflescopeshifteropticsbeamsplitter.nif", [0.6, 14.95, -0.14], 1.5, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // Marksman Carbine & All-American (`Marksman:0` merged ACOG: dome x 1.084, inner r 0.73, bell 0.93).
    ("marksman.nif", [1.03, 9.981, 0.001], 0.78, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("marksmanaa.nif", [1.03, 9.981, 0.001], 0.78, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("marksmanext.nif", [1.03, 9.981, 0.001], 0.78, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // Hunting Revolver & GRA variants (`HuntingRevolver:0` / `Regular_Scope`: inner r 1.115, outer 1.389).
    ("huntingrevolver.nif", [0.75, 10.355, -0.018], 1.115, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc05weapnvhuntingrevolvercustommod1.nif", [0.75, 10.355, -0.018], 1.115, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc05weapnvhuntingrevolvercustommod3.nif", [0.75, 10.355, -0.018], 1.115, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc05weapnvhuntingrevolvercustommod13.nif", [0.75, 10.355, -0.018], 1.115, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // .44 Magnum Scoped & Heavy Frame Scoped (`MagnumPistol:0` / `Object01:0` under `Lens2`: dome x -0.734, inner r 1.006).
    ("44magnumrevolver.nif", [-0.78, 9.267, 0.010], 1.01, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("44magnumrevolverheavyframe.nif", [-0.78, 9.267, 0.010], 1.01, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // La Longue Carabine (`LincolnRifle:1` side-mounted scope: rear ring x 4.02..4.24, r 0.94..1.03, z -1.748).
    ("cowboyrepeaterunique.nif", [4.10, 8.110, -1.748], 0.94, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // Dead Money Holorifle (`HuntingShotgun:3` dome x 8.545 inside `HuntingShotgun:0` hood x 8.408, r 0.944).
    ("nvdlc01weapholorifle.nif", [8.48, 11.377, 0.215], 0.88, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // GRA Bozar (`LightMachineGun:0`: rear rim x -4.175, inner bezel x -3.936, r 1.080).
    ("nvdlc05bozarmachinegun.nif", [-4.21, 12.910, -0.001], 1.08, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // GRA Anti-Materiel Rifle mod variants (`AntiMaterialRifle:0`: identical to `antimaterialrifle.nif`).
    ("nvdlc051stpersonweapantimaterialriflemod_1.nif", [-0.14, 10.344, 0.0], 1.08, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc051stpersonweapantimaterialriflemod_2.nif", [-0.14, 10.344, 0.0], 1.08, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc051stpersonweapantimaterialriflemod_12.nif", [-0.14, 10.344, 0.0], 1.08, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc051stpersonweapantimaterialriflemod_3.nif", [-0.14, 10.344, 0.0], 1.08, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc051stpersonweapantimaterialriflemod_13.nif", [-0.14, 10.344, 0.0], 1.08, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc051stpersonweapantimaterialriflemod_23.nif", [-0.14, 10.344, 0.0], 1.08, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("nvdlc051stpersonweapantimaterialriflemod_123.nif", [-0.14, 10.344, 0.0], 1.08, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // GRA Plasma Defender with scope mod (`Scope` shape: rear rim x -3.356, r 1.090).
    ("plasmadefender3.nif", [-3.28, 10.395, -0.027], 1.09, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("plasmadefender13.nif", [-3.28, 10.395, -0.027], 1.09, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("plasmadefender23.nif", [-3.28, 10.395, -0.027], 1.09, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ("plasmadefender123.nif", [-3.28, 10.395, -0.027], 1.09, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    // Lonesome Road Red Glare (`RG_eyeglass` under `##RGScope`: launcher barrel -Y, up +X).
    ("nvdlc04redglare.nif", [-1.580, 1.92, -19.856], 0.72, [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]),
];

/// Model-local custom `"optic"` definition mirrored from `fnv_codemod::phase5::Attachment`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpticAttachment {
    pub pos: [f32; 3],
    pub radius: f32,
    pub forward: [f32; 3],
    pub up: [f32; 3],
}

/// Bounded per-path cache of dynamically discovered model eyepieces.
#[derive(Debug, Default)]
pub struct OpticCache {
    by_path: HashMap<String, Option<Eyepiece>>,
}

impl OpticCache {
    pub fn get(&self, key: &str) -> Option<Option<Eyepiece>> {
        self.by_path.get(key).copied()
    }

    pub fn insert(&mut self, key: String, val: Option<Eyepiece>) {
        if self.by_path.len() >= MAX_OPTIC_CACHE_ENTRIES && !self.by_path.contains_key(&key) {
            self.clear();
        }
        self.by_path.insert(key, val);
    }

    pub fn clear(&mut self) {
        self.by_path.clear();
    }
}

/// Per-frame synchronization state for the first-person weapon's [`LensMount`] so hot
/// enables, `"optic"` revision updates, and mod retirements apply immediately without
/// regenerating geometry or mounts on steady frames [design].
#[derive(Debug, Default)]
pub struct ScopeSyncState {
    holder: Option<Entity>,
    identity: Option<(Option<u32>, u8)>,
    mount: Option<Entity>,
    path: String,
    applied: Option<(bool, u64)>,
    pub cache: OpticCache,
}

impl ScopeSyncState {
    /// Whether the held weapon's [`LensMount`] needs synchronization for `(active, revision)`.
    #[cfg(test)]
    pub fn needs_sync(&self, holder: Option<Entity>, scene_state: (bool, u64)) -> bool {
        self.needs_sync_for(holder, (None, 0), scene_state)
    }

    /// Whether the held weapon's [`LensMount`] needs synchronization for `holder`,
    /// weapon identity `(weapon_form_id, native_mods)`, and `(active, revision)`.
    pub fn needs_sync_for(
        &self,
        holder: Option<Entity>,
        identity: (Option<u32>, u8),
        scene_state: (bool, u64),
    ) -> bool {
        if self.holder != holder || self.identity != Some(identity) {
            return true;
        }
        match (self.applied, scene_state) {
            (None, _) => true,
            (Some((false, _)), (false, _)) => false,
            (Some(prev), next) => prev != next,
        }
    }

    #[cfg(test)]
    pub fn record(&mut self, holder: Option<Entity>, mount: Option<Entity>, path: String, scene_state: (bool, u64)) {
        self.record_for(holder, (None, 0), mount, path, scene_state);
    }

    pub fn record_for(
        &mut self,
        holder: Option<Entity>,
        identity: (Option<u32>, u8),
        mount: Option<Entity>,
        path: String,
        scene_state: (bool, u64),
    ) {
        self.holder = holder;
        self.identity = Some(identity);
        self.mount = mount;
        self.path = path;
        self.applied = Some(scene_state);
    }

    pub fn take_mount(&mut self) -> Option<Entity> {
        self.mount.take()
    }

    pub fn held_path(&self) -> Option<&str> {
        (!self.path.is_empty()).then_some(self.path.as_str())
    }

    pub fn clear_for_despawn(&mut self) {
        self.holder = None;
        self.identity = None;
        self.mount = None;
        self.path.clear();
        self.applied = None;
    }
}

fn file_name_lower(path: &str) -> Option<String> {
    let name = path.rsplit(['\\', '/']).next()?.to_ascii_lowercase();
    (!name.is_empty()).then_some(name)
}

/// The eyepiece of the model at game path `path`, if the vanilla / 0.4.1 table has it.
pub fn eyepiece(path: &str) -> Option<Eyepiece> {
    let name = file_name_lower(path)?;
    let custom = matches!(
        name.as_str(),
        "antimaterialrifle.nif" | "gaussrifle.nif" | "1stpersongaussrifleunique.nif"
    );
    let &(_, centre, radius) = TABLE.iter().find(|(n, _, _)| *n == name)?;
    Some(Eyepiece {
        centre: Vec3::from_array(centre),
        radius: radius * INSIDE,
        custom_only: custom,
        forward: Vec3::X,
        up: Vec3::Y,
    })
}

/// Calibrated stock and DLC optic poses available when Code Mods 0.5 is active.
pub fn calibrated_optic(path: &str) -> Option<Eyepiece> {
    let name = file_name_lower(path)?;
    let (_, centre, radius, forward, up) = CALIBRATED_OPTICS.iter().find(|(n, ..)| *n == name)?;
    Some(Eyepiece {
        centre: Vec3::from_array(*centre),
        radius: *radius * INSIDE,
        custom_only: true,
        forward: Vec3::from_array(*forward).normalize_or(Vec3::X),
        up: Vec3::from_array(*up).normalize_or(Vec3::Y),
    })
}

/// Validate and convert a model-local `"optic"` [`OpticAttachment`] into an [`Eyepiece`].
pub fn eyepiece_from_attachment(att: OpticAttachment, custom_only: bool) -> Option<Eyepiece> {
    let centre = Vec3::from_array(att.pos);
    let raw_fwd = Vec3::from_array(att.forward);
    let raw_up = Vec3::from_array(att.up);
    if !(centre.is_finite()
        && raw_fwd.is_finite()
        && raw_up.is_finite()
        && att.radius.is_finite()
        && att.radius > 1e-4)
    {
        return None;
    }
    let forward = raw_fwd.try_normalize().unwrap_or(Vec3::X);
    let mut right = forward.cross(raw_up);
    if right.length_squared() < 1e-6 {
        right = forward.any_orthonormal_vector();
    } else {
        right = right.normalize();
    }
    let up = right.cross(forward).normalize_or(Vec3::Y);
    Some(Eyepiece {
        centre,
        radius: att.radius,
        custom_only,
        forward,
        up,
    })
}

/// Resolve an eyepiece gated by `active` and optional weapon/mod-specific `loadout_optic`,
/// giving `loadout_optic` priority over stock 0.5 detection while preserving 0.5 behavior
/// when absent.
pub fn resolve_eyepiece_with_loadout(
    path: &str,
    active: bool,
    loadout_optic: Option<OpticAttachment>,
    custom_optic: Option<OpticAttachment>,
    cache: &mut OpticCache,
    discover: impl FnOnce() -> Option<geometry::DiscoveredOptic>,
) -> Option<Eyepiece> {
    let base = eyepiece(path);
    if let Some(att) = loadout_optic {
        let custom_only = !base.is_some_and(|e| !e.custom_only);
        if let Some(e) = eyepiece_from_attachment(att, custom_only) {
            return Some(e);
        }
    }
    if !active {
        return base;
    }
    if let Some(att) = custom_optic {
        let custom_only = !base.is_some_and(|e| !e.custom_only);
        if let Some(e) = eyepiece_from_attachment(att, custom_only) {
            return Some(e);
        }
    }
    if let Some(e) = base {
        return Some(e);
    }
    if let Some(e) = calibrated_optic(path) {
        return Some(e);
    }
    let cache_key = path.to_ascii_lowercase();
    if let Some(cached) = cache.get(&cache_key) {
        return cached;
    }
    let discovered = discover().map(|d| Eyepiece {
        centre: d.centre,
        radius: d.radius * INSIDE,
        custom_only: true,
        forward: d.forward,
        up: d.up,
    });
    cache.insert(cache_key, discovered);
    discovered
}

/// Resolve an eyepiece gated by `active`, consulting a model-local `"optic"` definition,
/// the vanilla/0.4.1 table, the 0.5 calibrated table, and cached dynamic geometry discovery.
#[cfg(test)]
pub fn resolve_eyepiece_with(
    path: &str,
    active: bool,
    custom_optic: Option<OpticAttachment>,
    cache: &mut OpticCache,
    discover: impl FnOnce() -> Option<geometry::DiscoveredOptic>,
) -> Option<Eyepiece> {
    resolve_eyepiece_with_loadout(path, active, None, custom_optic, cache, discover)
}

/// Resolve an eyepiece from a live `fnv_codemod::phase5::Scene` and `GameData` VFS for a
/// specific equipped weapon form and native mod mask.
///
/// Checks `scene.loadout(weapon, mods).optic` with priority over stock 0.5 detection
/// (enabling custom optical mounts on normally bare weapons), while preserving exact
/// vanilla, 0.4.1, and 0.5 behavior whenever no loadout optic is installed.
pub fn resolve_eyepiece_for_weapon(
    path: &str,
    weapon: Option<u32>,
    mods: u8,
    scene: &nvf_codemods::codemod_p2a::fnv_codemod::phase5::Scene,
    data: &nvf_assets::data::GameData,
    cache: &mut OpticCache,
) -> Option<Eyepiece> {
    let loadout_optic = weapon
        .and_then(|w| scene.loadout(w, mods))
        .and_then(|l| l.optic)
        .map(|a| OpticAttachment {
            pos: a.pos,
            radius: a.radius,
            forward: a.forward,
            up: a.up,
        });
    let active = scene.active();
    if loadout_optic.is_none() && !active {
        return eyepiece(path);
    }
    let custom = if active {
        scene.definition(path, "optic").map(|a| OpticAttachment {
            pos: a.pos,
            radius: a.radius,
            forward: a.forward,
            up: a.up,
        })
    } else {
        None
    };
    resolve_eyepiece_with_loadout(path, active, loadout_optic, custom, cache, || {
        geometry::discover_optic_from_data(path, data)
    })
}

/// Spawn a [`LensMount`] entity under the held first-person weapon `holder`.
pub fn spawn_mount(commands: &mut Commands, holder: Entity, path: &str, e: Eyepiece) -> Entity {
    let turn = e.mount_rotation();
    let mount = commands
        .spawn((
            Name::new("Scope lens mount"),
            LensMount { radius: e.radius },
            Transform::from_translation(e.centre).with_rotation(turn),
            Visibility::Inherited,
        ))
        .id();
    commands.entity(holder).add_child(mount);
    info!(
        "scope lens: {path} eyepiece at ({:.2}, {:.2}, {:.2}), radius {:.2}",
        e.centre.x, e.centre.y, e.centre.z, e.radius
    );
    mount
}

/// The point that goes on the eye: behind the eyepiece along the optic's forward axis.
pub fn eye_point(e: &Eyepiece) -> Vec3 {
    e.centre - e.forward.normalize_or(Vec3::X) * EYE_RELIEF
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn found_by_file_name_in_any_case_and_folder() {
        let e = eyepiece("meshes\\Weapons\\2HandRifle\\SniperRifle.NIF").unwrap();
        assert_eq!(e.centre, Vec3::new(-1.45, 11.84, 0.0));
        assert!((e.radius - 1.37 * INSIDE).abs() < 1e-6);
        assert!(eyepiece("meshes/weapons/2handrifle/huntingriflescope.nif").is_some());
        assert!(eyepiece("unknown.nif").is_none());
    }

    #[test]
    fn merged_glass_has_a_mount() {
        for name in ["AntiMaterialRifle.NIF", "gaussrifle.nif", "1stPersonGaussRifleUnique.nif"] {
            let e = eyepiece(name).unwrap();
            assert!(e.radius > 1.0);
            assert!((e.centre - eye_point(&e) - Vec3::X * EYE_RELIEF).length() < 1e-5);
        }
    }

    #[test]
    fn the_eye_is_behind_the_lens_down_the_barrel() {
        let e = eyepiece("varmintriflescp.nif").unwrap();
        let p = eye_point(&e);
        assert!(p.x < e.centre.x);
        assert_eq!((p.y, p.z), (e.centre.y, e.centre.z));
    }

    #[test]
    fn phase5_calibrated_stock_and_dlc_models_are_gated_to_active_0_5() {
        let models = [
            "meshes\\weapons\\2handautomatic\\marksman.nif",
            "meshes\\weapons\\2handautomatic\\marksmanaa.nif",
            "meshes\\weapons\\1handpistol\\huntingrevolver.nif",
            "meshes\\weapons\\1handpistol\\44magnumrevolver.nif",
            "meshes\\weapons\\1handpistol\\44magnumrevolverheavyframe.nif",
            "meshes\\weapons\\2handrifle\\cowboyrepeaterunique.nif",
            "meshes\\nvdlc01\\weapons\\2handrifle\\nvdlc01weapholorifle.nif",
            "meshes\\nvdlc05\\weapons\\2handautomatic\\nvdlc05bozarmachinegun.nif",
            "meshes\\nvdlc05\\weapons\\1handpistol\\plasmadefender3.nif",
            "meshes\\nvdlc04\\weapons\\2handlauncher\\nvdlc04redglare.nif",
        ];
        let mut cache = OpticCache::default();
        for path in models {
            // Vanilla and 0.4.1 keep them unmounted when 0.5 is inactive.
            assert!(eyepiece(path).is_none(), "{path} leaked into vanilla/0.4.1 table");
            assert!(resolve_eyepiece_with(path, false, None, &mut cache, || None).is_none());

            // Active 0.5 resolves calibrated mount with custom_only = true.
            let e = resolve_eyepiece_with(path, true, None, &mut cache, || None)
                .unwrap_or_else(|| panic!("{path} missing 0.5 calibrated optic"));
            assert!(e.custom_only);
            assert!(e.radius > 0.5);
            assert!(e.mount_rotation().is_normalized());
        }
    }

    #[test]
    fn custom_optic_definition_overrides_and_caches_unknowns_without_regen() {
        let mut cache = OpticCache::default();
        let att = OpticAttachment {
            pos: [2.0, 11.0, -0.5],
            radius: 1.25,
            forward: [0.0, 0.0, 1.0],
            up: [0.0, 1.0, 0.0],
        };
        // Custom definition overrides even a calibrated/table model.
        let sniper = resolve_eyepiece_with(
            "meshes\\weapons\\2handrifle\\sniperrifle.nif",
            true,
            Some(att),
            &mut cache,
            || panic!("must not run dynamic discovery when custom attachment exists"),
        )
        .unwrap();
        assert_eq!(sniper.centre, Vec3::new(2.0, 11.0, -0.5));
        assert_eq!(sniper.radius, 1.25);
        assert!(!sniper.custom_only);
        assert!((sniper.forward - Vec3::Z).length() < 1e-5);

        // Unknown model caches dynamic discovery so subsequent resolves never re-scan.
        let mut calls = 0usize;
        let path = "meshes\\mods\\custom_rifle.nif";
        let first = resolve_eyepiece_with(path, true, None, &mut cache, || {
            calls += 1;
            Some(geometry::DiscoveredOptic {
                centre: Vec3::new(1.5, 10.2, 0.0),
                radius: 1.0,
                forward: Vec3::X,
                up: Vec3::Y,
                confidence: 0.95,
                source: geometry::OpticSource::CircularTube,
            })
        })
        .unwrap();
        let second = resolve_eyepiece_with(path, true, None, &mut cache, || {
            calls += 1;
            None
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(first, second);
        assert!((first.radius - 1.0 * INSIDE).abs() < 1e-6);
    }

    #[test]
    fn scope_sync_state_tracks_hot_enable_revision_and_retire() {
        let holder = Entity::from_bits(7);
        let mut sync = ScopeSyncState::default();
        assert!(sync.needs_sync(Some(holder), (false, 0)));
        sync.record(Some(holder), None, "a.nif".into(), (false, 0));
        // Steady inactive frame does no work even if revision ticks while inactive.
        assert!(!sync.needs_sync(Some(holder), (false, 0)));
        assert!(!sync.needs_sync(Some(holder), (false, 5)));
        // Hot enable triggers sync; steady active frame does not.
        assert!(sync.needs_sync(Some(holder), (true, 5)));
        sync.record(Some(holder), Some(Entity::from_bits(9)), "a.nif".into(), (true, 5));
        assert!(!sync.needs_sync(Some(holder), (true, 5)));
        // Definition revision bump triggers reload.
        assert!(sync.needs_sync(Some(holder), (true, 6)));
        // Retire triggers release.
        assert!(sync.needs_sync(Some(holder), (false, 6)));
    }

    #[test]
    fn loadout_optic_resolves_bare_weapon_and_overrides_stock_05_detection() {
        let mut cache = OpticCache::default();
        let loadout_att = OpticAttachment {
            pos: [5.5, 11.2, 0.0],
            radius: 0.95,
            forward: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
        };
        let def_att = OpticAttachment {
            pos: [1.0, 9.0, 0.0],
            radius: 1.2,
            forward: [1.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
        };

        // Bare weapon (e.g. Service Rifle) has no stock or 0.5 optic without loadout.
        let bare = "meshes\\weapons\\2handautomatic\\servicerifle.nif";
        assert!(resolve_eyepiece_with_loadout(bare, false, None, None, &mut cache, || None).is_none());
        assert!(resolve_eyepiece_with_loadout(bare, true, None, None, &mut cache, || None).is_none());

        // Loadout optic mounts onto bare weapon with custom_only = true even if 0.5 active == false,
        // without invoking dynamic discovery.
        let bare_mounted = resolve_eyepiece_with_loadout(
            bare,
            false,
            Some(loadout_att),
            None,
            &mut cache,
            || panic!("loadout optic must not trigger dynamic discovery"),
        )
        .unwrap();
        assert_eq!(bare_mounted.centre, Vec3::new(5.5, 11.2, 0.0));
        assert_eq!(bare_mounted.radius, 0.95);
        assert!(bare_mounted.custom_only);

        // Loadout optic takes priority over 0.5 definition, calibrated table, and TABLE,
        // while preserving TABLE's custom_only = false flag when overriding a TABLE rifle.
        let marksman = "meshes\\weapons\\2handautomatic\\marksman.nif";
        let over_calibrated = resolve_eyepiece_with_loadout(
            marksman,
            true,
            Some(loadout_att),
            Some(def_att),
            &mut cache,
            || None,
        )
        .unwrap();
        assert_eq!(over_calibrated.centre, Vec3::new(5.5, 11.2, 0.0));
        assert!(over_calibrated.custom_only);

        let sniper = "meshes\\weapons\\2handrifle\\sniperrifle.nif";
        let over_table = resolve_eyepiece_with_loadout(
            sniper,
            true,
            Some(loadout_att),
            Some(def_att),
            &mut cache,
            || None,
        )
        .unwrap();
        assert_eq!(over_table.centre, Vec3::new(5.5, 11.2, 0.0));
        assert!(!over_table.custom_only);

        // Removing loadout optic restores 0.5 calibrated / definition behavior.
        let restored = resolve_eyepiece_with_loadout(marksman, true, None, None, &mut cache, || None).unwrap();
        assert!((restored.centre - Vec3::new(1.03, 9.981, 0.001)).length() < 1e-5);
        assert!(restored.custom_only);
    }

    #[test]
    fn scope_sync_state_detects_identity_mods_and_loadout_unload() {
        let holder = Entity::from_bits(11);
        let mut sync = ScopeSyncState::default();
        assert!(sync.needs_sync_for(Some(holder), (Some(0x100), 0), (false, 0)));
        sync.record_for(Some(holder), (Some(0x100), 0), None, "bare.nif".into(), (false, 0));
        assert!(!sync.needs_sync_for(Some(holder), (Some(0x100), 0), (false, 0)));

        // Weapon FormId change or native mod mask change forces sync even on same holder/path.
        assert!(sync.needs_sync_for(Some(holder), (Some(0x200), 0), (false, 0)));
        assert!(sync.needs_sync_for(Some(holder), (Some(0x100), 1), (false, 0)));

        // Installing loadout bumps state to active + new revision -> syncs; steady frame skips.
        assert!(sync.needs_sync_for(Some(holder), (Some(0x100), 0), (true, 1)));
        sync.record_for(
            Some(holder),
            (Some(0x100), 0),
            Some(Entity::from_bits(22)),
            "bare.nif".into(),
            (true, 1),
        );
        assert!(!sync.needs_sync_for(Some(holder), (Some(0x100), 0), (true, 1)));

        // Unload / removal reverts active to false with revision bump -> triggers sync.
        assert!(sync.needs_sync_for(Some(holder), (Some(0x100), 0), (false, 2)));
        sync.clear_for_despawn();
        assert!(sync.needs_sync_for(Some(holder), (Some(0x100), 0), (false, 2)));
    }
}
