// SPDX-License-Identifier: MIT OR Apache-2.0
//! Loopback-only (`127.0.0.1:17420`) HTTP/JSON/Binary Live Link for external
//! foliage studios and web editors to edit,
//! sculpt, plant, move, rotate, scale, scatter, shade, control camera/lighting,
//! raycast, and inspect foliage live inside the running game.
//!
//! Strictly gated behind NVForever's standard `dev_mode` opt-in (`--codemod-dev` or
//! `NVF_CODEMOD_DEV=1`; normal gameplay opens zero sockets).
//! Uses pure Rust stdlib networking — zero extra Cargo dependencies.

use crate::codemod_foliage::{
    LiveMeshPartInput, LiveMeshQueue, LiveMeshUpdate, PaintedFoliageRef, WorldFoliageRef,
};
use crate::codemod_terrain::{
    extract_surface_triangles_json, TerrainBrushKind, TerrainEditQueue, TerrainEditState,
    TerrainPaintStroke, TerrainSculptStroke,
};
use crate::foliage_live_stream::{LiveStreamConfig, LiveStreamHub};
use crate::foliage_studio::{
    AssetCategoryFilter, BrushMode, DiscoveredAsset, FoliageStudioState,
};
use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::view::ColorGrading;
use nvf_codemods::codemod_foliage::{FoliageBridge, WindZoneEntry};
use nvf_codemods::codemod_p2a::{fnv_codemod, Phase2aBridge};
use fnv_codemod::foliage::{
    AreaBoundsSpec, FloraReplacementSpec, FoliageKind, FoliageTarget, FoliageTuningSpec,
    GrassReplacementSpec, ImpostorMode, ImpostorSettingsSpec, InstanceOverrideSpec,
    PaintedInstanceSpec, ScatterZoneSpec, ShaderEffectSpec, ShaderPreset, SiteProfileSpec,
    TreeReplacementSpec, VariationProfileSpec, WindProfileSpec, WindZoneKind, WindZoneSpec,
    ZoneShapeSpec,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};

pub const LIVE_LINK_MOD_ID: &str = "foliage-live-link";
pub const DEFAULT_LIVE_LINK_PORT: u16 = 17420;
const MAX_UPLOAD_BYTES: usize = 64 * 1024 * 1024;
const GAME_UNITS_PER_METRE: f32 = 70.0;
const SITE_PATCH_GRID: usize = 25;
const MAX_WORLD_OBJECTS: usize = 300;
const MAX_SITE_OBSTACLES: usize = 48;
const MAX_LIVE_MESH_PARTS: usize = 64;
const MAX_LIVE_MESH_VERTS: usize = 500_000;
const MAX_LIVE_MESH_INDICES: usize = 2_000_000;
const MAX_LIVE_TEXTURE_DIM: u32 = 4096;
const HELPER_SPHERE_RADIUS: f32 = 50.0;
const LIVE_LIGHT_SHADOW_NEAR: f32 = 4.0;

pub struct FoliageLiveLinkPlugin {
    pub enabled: bool,
}

impl Plugin for FoliageLiveLinkPlugin {
    fn build(&self, app: &mut App) {
        if !self.enabled {
            return;
        }
        let port = std::env::var("NVF_FOLIAGE_LIVE_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(DEFAULT_LIVE_LINK_PORT);

        let live_root = fnv_install::EngineHome::user()
            .map(|h| h.root.join("foliage-live-link"))
            .unwrap_or_else(|| PathBuf::from("foliage-live-link"));
        let _ = std::fs::create_dir_all(live_root.join("assets").join("live"));

        if let Some(b2a) = app.world().get_resource::<Phase2aBridge>() {
            b2a.register_package_root(LIVE_LINK_MOD_ID, live_root.clone());
        }

        let (tx, rx) = mpsc::channel::<LiveRequest>();
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                info!(
                    "foliage live link: listening on http://127.0.0.1:{port} (root: {})",
                    live_root.display()
                );
                std::thread::Builder::new()
                    .name("foliage-live-link".into())
                    .spawn(move || accept_loop(listener, tx))
                    .ok();
            }
            Err(e) => {
                warn!(
                    "foliage live link: could not bind 127.0.0.1:{port}: {e}"
                );
            }
        }

        app.insert_resource(LiveLinkMailbox {
            rx: Mutex::new(rx),
            live_root,
        })
        .init_resource::<EditorCameraState>()
        .init_resource::<LiveEnvOverrides>()
        .init_resource::<LiveLinkCache>()
        .init_resource::<LiveLightRegistry>()
        .add_systems(
            Update,
            (
                process_live_link_requests,
                drive_editor_camera,
                sync_live_lights,
            )
                .chain()
                .after(crate::fly::fly)
                .after(nvf_play::PlaySet::Physics)
                .before(crate::sky::weather_region),
        )
        .add_systems(
            Update,
            apply_live_env_pre_sky
                .after(crate::codemod_weather::sync_and_fold)
                .before(crate::sky::update_sky),
        )
        .add_systems(
            PostUpdate,
            apply_live_env_post.after(crate::tone_presets::apply_preset),
        );
    }
}

struct LiveRequest {
    method: String,
    path: String,
    query: String,
    body: Vec<u8>,
    reply: mpsc::SyncSender<(u16, &'static str, Vec<u8>)>,
}

#[derive(Resource)]
struct LiveLinkMailbox {
    rx: Mutex<mpsc::Receiver<LiveRequest>>,
    live_root: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorCameraMode {
    #[default]
    Fly,
    Orbit,
    Player,
}

impl EditorCameraMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Fly => "fly",
            Self::Orbit => "orbit",
            Self::Player => "player",
        }
    }
}

/// Live external editor camera pose and pause control.
#[derive(Resource, Clone, Debug)]
pub struct EditorCameraState {
    pub active: bool,
    pub mode: EditorCameraMode,
    /// Game-space position `[gx, gy, gz]`.
    pub position: [f32; 3],
    /// Bevy `FlyCam` yaw in radians (`EulerRot::YXZ`).
    pub yaw: f32,
    /// Bevy `FlyCam` pitch in radians (`EulerRot::YXZ`).
    pub pitch: f32,
    /// Game-space orbit pivot `[gx, gy, gz]`.
    pub orbit_target: [f32; 3],
    pub orbit_distance: f32,
    /// Optional vertical FOV override in degrees.
    pub fov_deg: Option<f32>,
    /// Pause toggle requested by the live editor.
    pub sim_paused: bool,
    initialized: bool,
    was_active: bool,
    saved_pov: Option<nvf_play::control::Pov>,
    saved_fov_rad: Option<f32>,
    saved_clock_running: Option<bool>,
}

impl Default for EditorCameraState {
    fn default() -> Self {
        Self {
            active: false,
            mode: EditorCameraMode::Fly,
            position: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            orbit_target: [0.0; 3],
            orbit_distance: 600.0,
            fov_deg: None,
            sim_paused: false,
            initialized: false,
            was_active: false,
            saved_pov: None,
            saved_fov_rad: None,
            saved_clock_running: None,
        }
    }
}

/// Live lighting and exposure overrides applied cleanly on top of the sky and
/// tonemapping pipeline without mutating plugins or save files.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct LiveEnvOverrides {
    pub pinned_hour: Option<f32>,
    pub sun_azimuth_deg: Option<f32>,
    pub sun_elevation_deg: Option<f32>,
    pub sun_intensity: Option<f32>,
    pub sky_intensity: Option<f32>,
    pub exposure_ev: Option<f32>,
    had_sky_override: bool,
    saved_exposure: Option<f32>,
    pending_shadows: Option<bool>,
}

impl LiveEnvOverrides {
    fn has_sun_or_sky(&self) -> bool {
        self.sun_azimuth_deg.is_some()
            || self.sun_elevation_deg.is_some()
            || self.sun_intensity.is_some()
            || self.sky_intensity.is_some()
    }
}

#[derive(Clone, Copy, Debug)]
struct LiveSlotPose {
    position: [f32; 3],
    yaw_rad: f32,
    pitch_rad: f32,
    roll_rad: f32,
    scale: f32,
    visible: bool,
}

#[derive(Resource, Default)]
struct LiveLinkCache {
    weathers_cached: bool,
    weathers: Vec<(u32, String)>,
    live_slots: HashMap<String, LiveSlotPose>,
}

impl LiveLinkCache {
    fn ensure_weathers(&mut self, world: Option<&crate::world::WorldData>) {
        if self.weathers_cached {
            return;
        }
        let Some(world) = world else {
            return;
        };
        let mut list = Vec::new();
        for &fid in world.lo.index.keys() {
            let Some((pi, rec)) = fnv_world::fields::winner(world.lo, fid) else {
                continue;
            };
            if &rec.header.sig != b"WTHR" {
                continue;
            }
            let edid = fnv_world::fields::Fields::new(rec, pi, world.schema)
                .ok()
                .and_then(|f| f.string(b"EDID"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("0x{fid:08X}"));
            list.push((fid, edid));
        }
        list.sort_by(|a, b| {
            a.1.to_ascii_lowercase()
                .cmp(&b.1.to_ascii_lowercase())
                .then(a.0.cmp(&b.0))
        });
        self.weathers = list;
        self.weathers_cached = true;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiveLightKind {
    #[default]
    Point,
    Spot,
    Directional,
}

impl LiveLightKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::Spot => "spot",
            Self::Directional => "directional",
        }
    }

    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "spot" | "spotlight" => Self::Spot,
            "directional" | "dir" | "sun" => Self::Directional,
            _ => Self::Point,
        }
    }

    fn default_name(self, handle: u64) -> String {
        match self {
            Self::Point => format!("Point Light {handle}"),
            Self::Spot => format!("Spot Light {handle}"),
            Self::Directional => format!("Directional Light {handle}"),
        }
    }
}

/// Live dynamic studio light synced in-place to a Bevy `PointLight`,
/// `SpotLight`, or `DirectionalLight` entity.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveLightSpec {
    pub handle: u64,
    pub name: String,
    pub kind: LiveLightKind,
    /// Game-space position `[gx, gy, gz]`.
    pub position: [f32; 3],
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    /// 0..1 sRGB color.
    pub color: [f32; 3],
    pub intensity: f32,
    pub range: f32,
    pub angle_deg: f32,
    pub penumbra: f32,
    pub shadows: bool,
    pub visible: bool,
}

#[derive(Component, Clone, Copy, Debug)]
struct LiveLightEntity {
    handle: u64,
    kind: LiveLightKind,
}

#[derive(Resource, Default)]
pub struct LiveLightRegistry {
    next_handle: u64,
    lights: BTreeMap<u64, LiveLightSpec>,
    dirty: bool,
}

impl LiveLightRegistry {
    pub fn add(&mut self, mut spec: LiveLightSpec) -> LiveLightSpec {
        self.next_handle = self.next_handle.wrapping_add(1).max(1);
        let handle = self.next_handle;
        spec.handle = handle;
        if spec.name.trim().is_empty() {
            spec.name = spec.kind.default_name(handle);
        }
        self.lights.insert(handle, spec.clone());
        self.dirty = true;
        spec
    }

    pub fn update(
        &mut self,
        handle: u64,
        f: impl FnOnce(&mut LiveLightSpec),
    ) -> Option<LiveLightSpec> {
        let entry = self.lights.get_mut(&handle)?;
        f(entry);
        let cloned = entry.clone();
        self.dirty = true;
        Some(cloned)
    }

    pub fn remove(&mut self, handle: u64) -> bool {
        let removed = self.lights.remove(&handle).is_some();
        if removed {
            self.dirty = true;
        }
        removed
    }

    pub fn iter(&self) -> impl Iterator<Item = &LiveLightSpec> {
        self.lights.values()
    }
}

#[derive(SystemParam)]
struct LiveLinkResources<'w> {
    foliage: Option<Res<'w, FoliageBridge>>,
    bridge2a: Option<Res<'w, Phase2aBridge>>,
    world: Option<Res<'w, crate::world::WorldData>>,
    studio: Option<ResMut<'w, FoliageStudioState>>,
    sky: Option<ResMut<'w, crate::sky::SkyState>>,
    stream_cfg: Option<ResMut<'w, LiveStreamConfig>>,
    stream_hub: Option<Res<'w, LiveStreamHub>>,
    editor_cam: ResMut<'w, EditorCameraState>,
    env_overrides: ResMut<'w, LiveEnvOverrides>,
    cache: ResMut<'w, LiveLinkCache>,
    live_mesh_queue: Option<ResMut<'w, LiveMeshQueue>>,
    player: Option<Res<'w, nvf_play::player::Player>>,
}

#[derive(SystemParam)]
struct LiveLinkExtras<'w> {
    live_lights: ResMut<'w, LiveLightRegistry>,
    terrain_queue: Option<ResMut<'w, TerrainEditQueue>>,
    terrain_state: Option<Res<'w, TerrainEditState>>,
}

#[derive(SystemParam)]
#[allow(clippy::type_complexity)]
struct LiveLinkQueries<'w, 's> {
    cam: Query<
        'w,
        's,
        (&'static GlobalTransform, &'static Projection, &'static Camera, &'static crate::fly::FlyCam),
        crate::fly::WorldCamera,
    >,
    world_foliage: Query<
        'w,
        's,
        (&'static WorldFoliageRef, &'static GlobalTransform, Option<&'static InheritedVisibility>),
        Without<nvf_play::DrawOnly>,
    >,
    painted_foliage: Query<
        'w,
        's,
        (&'static PaintedFoliageRef, &'static GlobalTransform, Option<&'static InheritedVisibility>),
    >,
    static_refs: Query<
        'w,
        's,
        (&'static nvf_play::RefVisual, &'static Aabb, &'static GlobalTransform, Option<&'static InheritedVisibility>),
        (Without<nvf_play::DrawOnly>, Without<WorldFoliageRef>, Without<PaintedFoliageRef>),
    >,
}

fn accept_loop(listener: TcpListener, tx: mpsc::Sender<LiveRequest>) {
    for stream in listener.incoming().flatten() {
        let tx = tx.clone();
        std::thread::spawn(move || handle_connection(stream, tx));
    }
}

fn handle_connection(mut stream: TcpStream, tx: mpsc::Sender<LiveRequest>) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(15)));

    let mut head_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) => return,
            Ok(n) => {
                head_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = head_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if head_buf.len() > 32 * 1024 {
                    send_http(&mut stream, 431, "text/plain", b"Headers too large");
                    return;
                }
            }
            Err(_) => return,
        }
    };

    let head_str = String::from_utf8_lossy(&head_buf[..header_end]);
    let mut lines = head_str.lines();
    let Some(req_line) = lines.next() else {
        return;
    };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let raw_target = parts.next().unwrap_or("/");
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };

    if method == "OPTIONS" {
        send_http(&mut stream, 204, "text/plain", b"");
        return;
    }

    let mut content_len: usize = 0;
    for line in lines {
        if let Some((_, v)) = line
            .split_once(':')
            .filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        {
            content_len = v.trim().parse().unwrap_or(0);
        }
    }
    if content_len > MAX_UPLOAD_BYTES {
        send_http(
            &mut stream,
            413,
            "application/json",
            br#"{"error":"payload too large"}"#,
        );
        return;
    }

    let mut body = head_buf[header_end..].to_vec();
    while body.len() < content_len {
        let want = (content_len - body.len()).min(tmp.len());
        match stream.read(&mut tmp[..want]) {
            Ok(0) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
            Err(_) => return,
        }
    }
    body.truncate(content_len);

    let (rtx, rrx) = mpsc::sync_channel(1);
    if tx
        .send(LiveRequest {
            method,
            path,
            query,
            body,
            reply: rtx,
        })
        .is_err()
    {
        send_http(
            &mut stream,
            503,
            "application/json",
            br#"{"error":"engine shutting down"}"#,
        );
        return;
    }
    match rrx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok((code, ctype, data)) => send_http(&mut stream, code, ctype, &data),
        Err(_) => send_http(
            &mut stream,
            504,
            "application/json",
            br#"{"error":"engine timeout"}"#,
        ),
    }
}

fn send_http(stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, X-Asset-Name, X-Slot-Id\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn json_ok(val: serde_json::Value) -> (u16, &'static str, Vec<u8>) {
    (
        200,
        "application/json",
        serde_json::to_vec(&val).unwrap_or_default(),
    )
}

fn json_err(code: u16, msg: impl Into<String>) -> (u16, &'static str, Vec<u8>) {
    let v = serde_json::json!({ "error": msg.into() });
    (
        code,
        "application/json",
        serde_json::to_vec(&v).unwrap_or_default(),
    )
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

fn parse_u32_id(val: &serde_json::Value) -> Option<u32> {
    if let Some(u) = val.as_u64() {
        return u32::try_from(u).ok();
    }
    let s = val.as_str()?.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        s.parse::<u32>().ok()
    }
}

fn parse_u64_id(val: &serde_json::Value) -> Option<u64> {
    if let Some(u) = val.as_u64() {
        return Some(u);
    }
    let s = val.as_str()?.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        s.parse::<u64>().ok()
    }
}

fn parse_vec3_json(val: &serde_json::Value) -> Option<[f32; 3]> {
    let arr = val.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    let x = arr[0].as_f64()? as f32;
    let y = arr[1].as_f64()? as f32;
    let z = arr[2].as_f64()? as f32;
    if x.is_finite() && y.is_finite() && z.is_finite() {
        Some([x, y, z])
    } else {
        None
    }
}

fn parse_vec2_json(val: &serde_json::Value) -> Option<[f32; 2]> {
    let arr = val.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    let x = arr[0].as_f64()? as f32;
    let y = arr[1].as_f64()? as f32;
    if x.is_finite() && y.is_finite() {
        Some([x, y])
    } else {
        None
    }
}

fn parse_rgb_json(val: &serde_json::Value) -> Option<[f32; 3]> {
    if let Some(arr) = parse_vec3_json(val) {
        return Some([
            arr[0].clamp(0.0, 1.0),
            arr[1].clamp(0.0, 1.0),
            arr[2].clamp(0.0, 1.0),
        ]);
    }
    let s = val.as_str()?.trim();
    let hex = s.strip_prefix('#').unwrap_or(s);
    if !hex.is_ascii() {
        return None;
    }
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        return Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]);
    }
    if hex.len() == 3 {
        let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
        return Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]);
    }
    None
}

fn serialize_live_light(light: &LiveLightSpec) -> serde_json::Value {
    serde_json::json!({
        "handle": light.handle.to_string(),
        "name": light.name,
        "kind": light.kind.as_str(),
        "position": light.position,
        "yaw_deg": light.yaw_deg,
        "pitch_deg": light.pitch_deg,
        "color": light.color,
        "intensity": light.intensity,
        "range": light.range,
        "angle_deg": light.angle_deg,
        "penumbra": light.penumbra,
        "shadows": light.shadows,
        "visible": light.visible,
    })
}

fn serialize_live_light_with_distance(light: &LiveLightSpec, cam_pos_g: Vec3) -> serde_json::Value {
    let dist = Vec3::from_array(light.position).distance(cam_pos_g);
    serde_json::json!({
        "handle": light.handle.to_string(),
        "name": light.name,
        "kind": light.kind.as_str(),
        "position": light.position,
        "yaw_deg": light.yaw_deg,
        "pitch_deg": light.pitch_deg,
        "color": light.color,
        "intensity": light.intensity,
        "range": light.range,
        "angle_deg": light.angle_deg,
        "penumbra": light.penumbra,
        "shadows": light.shadows,
        "visible": light.visible,
        "distance": dist,
    })
}

fn wind_zone_kind_str(kind: WindZoneKind) -> &'static str {
    match kind {
        WindZoneKind::Directional => "directional",
        WindZoneKind::Spherical => "spherical",
    }
}

fn parse_wind_zone_kind(raw: &str) -> WindZoneKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "spherical" | "radial" | "point" | "sphere" => WindZoneKind::Spherical,
        _ => WindZoneKind::Directional,
    }
}

fn serialize_wind_zone(z: &WindZoneEntry) -> serde_json::Value {
    serde_json::json!({
        "handle": z.handle.to_string(),
        "name": z.spec.name,
        "kind": wind_zone_kind_str(z.spec.kind),
        "position": z.spec.position,
        "radius": z.spec.radius,
        "direction_deg": z.spec.direction_deg,
        "strength": z.spec.strength,
        "turbulence": z.spec.turbulence,
        "enabled": z.spec.enabled,
    })
}

fn serialize_wind_zone_with_distance(z: &WindZoneEntry, cam_pos_g: Vec3) -> serde_json::Value {
    let dist = Vec3::from_array(z.spec.position).distance(cam_pos_g);
    serde_json::json!({
        "handle": z.handle.to_string(),
        "name": z.spec.name,
        "kind": wind_zone_kind_str(z.spec.kind),
        "position": z.spec.position,
        "radius": z.spec.radius,
        "direction_deg": z.spec.direction_deg,
        "strength": z.spec.strength,
        "turbulence": z.spec.turbulence,
        "enabled": z.spec.enabled,
        "distance": dist,
    })
}

fn parse_terrain_brush_kind(raw: &str) -> TerrainBrushKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "raise" | "up" | "elevate" => TerrainBrushKind::Raise,
        "lower" | "down" | "dig" => TerrainBrushKind::Lower,
        "smooth" | "blur" => TerrainBrushKind::Smooth,
        "flatten" | "level" => TerrainBrushKind::Flatten,
        "bumps" | "noise" | "roughen" => TerrainBrushKind::Bumps,
        "stamp" => TerrainBrushKind::Stamp,
        "crumble" | "erode" => TerrainBrushKind::Crumble,
        "rain_wear" | "rainwear" | "rain" | "hydraulic" => TerrainBrushKind::RainWear,
        _ => TerrainBrushKind::Raise,
    }
}

fn sanitize_filename(raw: &str) -> Result<String, String> {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect();
    if clean.is_empty() || clean.starts_with('.') || clean.contains("..") {
        return Err(format!("invalid filename `{raw}`"));
    }
    let lower = clean.to_ascii_lowercase();
    if !(lower.ends_with(".glb") || lower.ends_with(".png")) {
        return Err("only .glb and .png assets are accepted".into());
    }
    Ok(clean)
}

fn parse_preset(name: &str) -> ShaderPreset {
    match name.trim().to_ascii_lowercase().as_str() {
        "standard" => ShaderPreset::Standard,
        "anime" => ShaderPreset::Anime,
        "sakura" => ShaderPreset::Sakura,
        "woodcut" => ShaderPreset::Woodcut,
        "aurora" => ShaderPreset::Aurora,
        "ember" => ShaderPreset::Ember,
        "copper" => ShaderPreset::Copper,
        "porcelain" => ShaderPreset::Porcelain,
        "gale" => ShaderPreset::Gale,
        _ => ShaderPreset::Realism,
    }
}

fn parse_shader_json(v: &serde_json::Value) -> ShaderEffectSpec {
    let preset = v
        .get("preset")
        .and_then(|s| s.as_str())
        .map(parse_preset)
        .unwrap_or(ShaderPreset::Realism);
    let mut s = preset.defaults();
    if let Some(x) = v.get("saturation").and_then(|x| x.as_f64()) {
        s.saturation = x as f32;
    }
    if let Some(x) = v.get("contrast").and_then(|x| x.as_f64()) {
        s.contrast = x as f32;
    }
    if let Some(x) = v.get("brightness").and_then(|x| x.as_f64()) {
        s.brightness = x as f32;
    }
    if let Some(x) = v.get("subsurface_backlight").and_then(|x| x.as_f64()) {
        s.subsurface_backlight = x as f32;
    }
    if let Some(x) = v.get("rim_light").and_then(|x| x.as_f64()) {
        s.rim_light = x as f32;
    }
    if let Some(x) = v.get("canopy_ao").and_then(|x| x.as_f64()) {
        s.canopy_ao = x as f32;
    }
    if let Some(x) = v.get("bark_moss").and_then(|x| x.as_f64()) {
        s.bark_moss = x as f32;
    }
    if let Some(x) = v.get("snow_cover").and_then(|x| x.as_f64()) {
        s.snow_cover = x as f32;
    }
    if let Some(x) = v.get("frost_amount").and_then(|x| x.as_f64()) {
        s.frost_amount = x as f32;
    }
    if let Some(x) = v.get("wetness").and_then(|x| x.as_f64()) {
        s.wetness = x as f32;
    }
    if let Some(x) = v.get("roughness_bias").and_then(|x| x.as_f64()) {
        s.roughness_bias = x as f32;
    }
    if let Some(x) = v.get("cel_bands").and_then(|x| x.as_f64()) {
        s.cel_bands = x as f32;
    }
    if let Some(b) = v.get("unlit").and_then(|x| x.as_bool()) {
        s.unlit = b;
    }
    if let Some(em) = v.get("emissive").and_then(parse_vec3_json) {
        s.emissive = em;
    }
    s
}

fn parse_area_bounds_json(
    v: &serde_json::Value,
    default_center_xy: [f32; 2],
) -> Option<AreaBoundsSpec> {
    if let Some(region) = v
        .get("area_region")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(AreaBoundsSpec::Region {
            name: region.to_string(),
        });
    }
    if let Some(radius) = v
        .get("area_radius")
        .and_then(|x| x.as_f64())
        .map(|x| x as f32)
        .filter(|r| r.is_finite() && *r > 0.0)
    {
        let center = v
            .get("area_center")
            .and_then(parse_vec2_json)
            .unwrap_or(default_center_xy);
        return Some(AreaBoundsSpec::Circle {
            center_x: center[0],
            center_y: center[1],
            radius,
        });
    }
    None
}

fn serialize_area_bounds(area: Option<&AreaBoundsSpec>) -> serde_json::Value {
    match area {
        None => serde_json::Value::Null,
        Some(AreaBoundsSpec::Circle {
            center_x,
            center_y,
            radius,
        }) => serde_json::json!({
            "type": "circle",
            "center": [center_x, center_y],
            "radius": radius,
        }),
        Some(AreaBoundsSpec::Region { name }) => serde_json::json!({
            "type": "region",
            "name": name,
        }),
    }
}

fn foliage_kind_str(kind: FoliageKind) -> &'static str {
    match kind {
        FoliageKind::Tree => "tree",
        FoliageKind::Grass => "grass",
        FoliageKind::Flora => "flora",
        FoliageKind::StaticFoliage => "static_foliage",
    }
}

fn serialize_instance_override(ov: &InstanceOverrideSpec) -> serde_json::Value {
    serde_json::json!({
        "worldspace_id": ov.worldspace_id,
        "ref_id": ov.ref_id,
        "ref_hex": format!("0x{:08X}", ov.ref_id),
        "hidden": ov.hidden,
        "position_override": ov.position_override,
        "rotation_override_deg": ov.rotation_override.map(|r| [
            r[0].to_degrees(),
            r[1].to_degrees(),
            r[2].to_degrees(),
        ]),
        "scale_override": ov.scale_override,
        "replacement_asset": ov.replacement.as_ref().and_then(|r| r.variants.first().cloned()),
        "replacement_mod_id": ov.replacement_mod_id,
    })
}

fn build_tree_replacement_spec(
    v: &serde_json::Value,
    asset: String,
    area: Option<AreaBoundsSpec>,
    default_scale: f32,
) -> TreeReplacementSpec {
    let scale = v
        .get("scale")
        .and_then(|x| x.as_f64())
        .map(|x| x as f32)
        .unwrap_or(default_scale);
    let wind_sway = v.get("wind_sway").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32;
    let shader = v.get("shader").map(parse_shader_json);
    let priority = v.get("priority").and_then(|x| x.as_i64()).unwrap_or(50) as i32;
    let lod1: Vec<String> = v
        .get("lod1_asset")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    let lod2: Vec<String> = v
        .get("lod2_asset")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    let billboard = v
        .get("billboard_texture")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let impostor_grid = v
        .get("impostor_grid")
        .and_then(|x| x.as_u64())
        .unwrap_or(4) as u32;
    let impostor = billboard.as_ref().map(|_| ImpostorSettingsSpec {
        mode: if impostor_grid > 1 {
            ImpostorMode::Ring
        } else {
            ImpostorMode::Billboard
        },
        grid: impostor_grid.clamp(1, 16),
        ..Default::default()
    });
    TreeReplacementSpec {
        variants: vec![asset],
        lod1_variants: lod1,
        lod1_distance: v
            .get("lod1_distance")
            .and_then(|x| x.as_f64())
            .unwrap_or(3400.0) as f32,
        lod2_variants: lod2,
        lod2_distance: v
            .get("lod2_distance")
            .and_then(|x| x.as_f64())
            .unwrap_or(6800.0) as f32,
        scale,
        z_offset: v
            .get("z_offset")
            .and_then(|x| x.as_f64())
            .unwrap_or(-4.0) as f32,
        fit_to_vanilla_height: v
            .get("fit_to_vanilla_height")
            .and_then(|b| b.as_bool())
            .unwrap_or(true),
        wind_sway,
        wind: Some(WindProfileSpec {
            sway: wind_sway,
            rock_speed: v.get("rock_speed").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
            rustle_speed: v
                .get("rustle_speed")
                .and_then(|x| x.as_f64())
                .unwrap_or(1.0) as f32,
            gust_strength: v
                .get("gust_strength")
                .and_then(|x| x.as_f64())
                .unwrap_or(0.45) as f32,
            bend_stiffness: v
                .get("bend_stiffness")
                .and_then(|x| x.as_f64())
                .unwrap_or(1.0) as f32,
        }),
        variation: Some(VariationProfileSpec {
            scale_min: v.get("scale_min").and_then(|x| x.as_f64()).unwrap_or(0.9) as f32,
            scale_max: v.get("scale_max").and_then(|x| x.as_f64()).unwrap_or(1.12) as f32,
            tilt_max_deg: v
                .get("tilt_max_deg")
                .and_then(|x| x.as_f64())
                .unwrap_or(2.5) as f32,
            random_yaw: false,
            hue_jitter: 0.0,
            value_jitter: 0.0,
        }),
        shader,
        site: Some(SiteProfileSpec {
            root_depth_sink: v.get("root_sink").and_then(|x| x.as_f64()).unwrap_or(6.0) as f32,
            slope_align: v.get("slope_align").and_then(|x| x.as_f64()).unwrap_or(0.1) as f32,
            collider_radius_scale: 0.0,
        }),
        alpha_cutoff: 0.42,
        billboard_texture: billboard,
        billboard_size: None,
        impostor,
        area,
        priority,
    }
}

fn sample_surface_cached(
    world: &crate::world::WorldData,
    terrain_state: Option<&TerrainEditState>,
    cache: &mut HashMap<(i32, i32), Option<fnv_world::land_surface::Surface>>,
    x: f32,
    y: f32,
) -> Option<(f32, Vec3)> {
    let cell_size = fnv_world::CELL_SIZE;
    let gx = (x / cell_size).floor() as i32;
    let gy = (y / cell_size).floor() as i32;
    let lx = x - gx as f32 * cell_size;
    let ly = y - gy as f32 * cell_size;
    let surface = cache
        .entry((gx, gy))
        .or_insert_with(|| world.land_surface((gx, gy)));
    let s = surface.as_ref()?;
    let h = s.height_at(lx, ly)? + terrain_state.map_or(0.0, |ts| ts.height_delta_at(x, y));
    let n = s
        .normal_at(lx, ly)
        .map(Vec3::from_array)
        .unwrap_or(Vec3::Z)
        .normalize_or(Vec3::Z);
    Some((h, n))
}

fn ground_z_at(
    world: Option<&crate::world::WorldData>,
    terrain_state: Option<&TerrainEditState>,
    x: f32,
    y: f32,
    fallback_z: f32,
) -> (f32, Vec3) {
    let Some(world) = world else {
        return (fallback_z, Vec3::Z);
    };
    let cell_size = fnv_world::CELL_SIZE;
    let gx = (x / cell_size).floor() as i32;
    let gy = (y / cell_size).floor() as i32;
    let lx = x - gx as f32 * cell_size;
    let ly = y - gy as f32 * cell_size;
    let delta = terrain_state.map_or(0.0, |ts| ts.height_delta_at(x, y));
    world
        .land_surface((gx, gy))
        .map(|s| {
            (
                s.height_at(lx, ly).map(|h| h + delta).unwrap_or(fallback_z),
                s.normal_at(lx, ly)
                    .map(Vec3::from_array)
                    .unwrap_or(Vec3::Z)
                    .normalize_or(Vec3::Z),
            )
        })
        .unwrap_or((fallback_z, Vec3::Z))
}

fn camera_ahead_game_pos(
    cam_tf: Option<&GlobalTransform>,
    foliage: Option<&FoliageBridge>,
    world: Option<&crate::world::WorldData>,
    terrain_state: Option<&TerrainEditState>,
    distance_ahead: f32,
    height_offset: f32,
    snap_to_terrain: bool,
) -> [f32; 3] {
    let live_pos = cam_tf
        .map(|tf| {
            let p = tf.translation();
            [p.x, -p.z, p.y]
        })
        .or_else(|| foliage.map(|f| f.climate_state().player_pos))
        .unwrap_or([0.0; 3]);
    let fwd = cam_tf
        .map(|tf| {
            let f = *tf.forward();
            Vec3::new(f.x, -f.z, 0.0).normalize_or(Vec3::Y)
        })
        .unwrap_or(Vec3::Y);
    let px = live_pos[0] + fwd.x * distance_ahead;
    let py = live_pos[1] + fwd.y * distance_ahead;
    let pz = if snap_to_terrain {
        let (gz, _) = ground_z_at(world, terrain_state, px, py, live_pos[2]);
        gz + height_offset
    } else {
        live_pos[2] + height_offset
    };
    [px, py, pz]
}

/// Computes a game-space ray `(origin, unit_dir)` from normalized screen UV
/// `(u, v)` (`0..1` left-to-right, top-to-bottom).
fn screen_uv_to_game_ray(
    u: f32,
    v: f32,
    cam_tf: &GlobalTransform,
    proj: &Projection,
    camera: &Camera,
) -> (Vec3, Vec3) {
    if let Some(size) = camera
        .logical_viewport_size()
        .filter(|s| s.x > 0.0 && s.y > 0.0)
    {
        let px = Vec2::new(u * size.x, v * size.y);
        if let Ok(ray) = camera.viewport_to_world(cam_tf, px) {
            let origin_b = ray.origin;
            let dir_b = *ray.direction;
            let origin_g = Vec3::new(origin_b.x, -origin_b.z, origin_b.y);
            let dir_g = Vec3::new(dir_b.x, -dir_b.z, dir_b.y).normalize_or(Vec3::Y);
            return (origin_g, dir_g);
        }
    }
    let ndc_x = 2.0 * u - 1.0;
    let ndc_y = 1.0 - 2.0 * v;
    let dir_view = match proj {
        Projection::Perspective(p) => {
            let tan_half_y = (p.fov * 0.5).tan();
            let aspect = if p.aspect_ratio.is_finite() && p.aspect_ratio > 0.0 {
                p.aspect_ratio
            } else {
                16.0 / 9.0
            };
            Vec3::new(ndc_x * tan_half_y * aspect, ndc_y * tan_half_y, -1.0)
                .normalize_or(Vec3::NEG_Z)
        }
        _ => Vec3::NEG_Z,
    };
    let origin_b = cam_tf.translation();
    let dir_b = (cam_tf.rotation() * dir_view).normalize_or(Vec3::NEG_Z);
    let origin_g = Vec3::new(origin_b.x, -origin_b.z, origin_b.y);
    let dir_g = Vec3::new(dir_b.x, -dir_b.z, dir_b.y).normalize_or(Vec3::Y);
    (origin_g, dir_g)
}

/// Tests a game-space ray against a tree/flora proxy composed of a vertical
/// trunk cylinder plus an upper canopy sphere.
fn ray_hit_foliage_proxy(
    origin: Vec3,
    dir: Vec3,
    base: Vec3,
    radius: f32,
    height: f32,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let mut best: Option<(f32, Vec3)> = None;

    // 1) Vertical trunk cylinder covering `[base.z - 15, base.z + height]`.
    let r_cyl = (radius * 0.5).clamp(24.0, 260.0);
    let z_min = base.z - 15.0;
    let z_max = base.z + height.max(40.0);
    let ox = origin.x - base.x;
    let oy = origin.y - base.y;
    let a = dir.x * dir.x + dir.y * dir.y;
    if a > 1e-8 {
        let b = ox * dir.x + oy * dir.y;
        let c = ox * ox + oy * oy - r_cyl * r_cyl;
        let disc = b * b - a * c;
        if disc >= 0.0 {
            let sq = disc.sqrt();
            for t in [(-b - sq) / a, (-b + sq) / a] {
                if t > 1.0 && t < max_t {
                    let hz = origin.z + dir.z * t;
                    if hz >= z_min && hz <= z_max {
                        let hx = ox + dir.x * t;
                        let hy = oy + dir.y * t;
                        let n = Vec3::new(hx, hy, 0.0).normalize_or(Vec3::X);
                        if best.is_none_or(|(bt, _)| t < bt) {
                            best = Some((t, n));
                        }
                        break;
                    }
                }
            }
        }
    }

    // 2) Upper canopy sphere centered around 65% of tree height.
    let canopy_r = radius.clamp(40.0, 900.0);
    let center = Vec3::new(base.x, base.y, base.z + height.max(40.0) * 0.65);
    let oc = origin - center;
    let b = oc.dot(dir);
    let c = oc.length_squared() - canopy_r * canopy_r;
    let disc = b * b - c;
    if disc >= 0.0 {
        let sq = disc.sqrt();
        for t in [-b - sq, -b + sq] {
            if t > 1.0 && t < max_t {
                let hit = origin + dir * t;
                let n = (hit - center).normalize_or(Vec3::Z);
                if best.is_none_or(|(bt, _)| t < bt) {
                    best = Some((t, n));
                }
                break;
            }
        }
    }

    best
}

/// Tests a game-space ray against a helper sphere (e.g. light or wind gizmo).
fn ray_hit_sphere(
    origin: Vec3,
    dir: Vec3,
    center: Vec3,
    radius: f32,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let oc = origin - center;
    let b = oc.dot(dir);
    let c = oc.length_squared() - radius * radius;
    let disc = b * b - c;
    if disc < 0.0 {
        return None;
    }
    let sq = disc.sqrt();
    for t in [-b - sq, -b + sq] {
        if t > 1.0 && t < max_t {
            let hit = origin + dir * t;
            let n = (hit - center).normalize_or(Vec3::Z);
            return Some((t, n));
        }
    }
    None
}

/// Slab intersection test between a game-space ray and a game-space axis-aligned box.
fn ray_hit_aabb(
    origin: Vec3,
    dir: Vec3,
    min: Vec3,
    max: Vec3,
    max_t: f32,
) -> Option<(f32, Vec3)> {
    let mut tmin = 1.0f32;
    let mut tmax = max_t;
    let mut hit_n = Vec3::Z;

    for axis in 0..3 {
        let o = origin[axis];
        let d = dir[axis];
        let bmin = min[axis];
        let bmax = max[axis];
        if d.abs() < 1e-7 {
            if o < bmin || o > bmax {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t0 = (bmin - o) * inv;
            let mut t1 = (bmax - o) * inv;
            let mut n = Vec3::ZERO;
            if t0 <= t1 {
                n[axis] = -1.0;
            } else {
                std::mem::swap(&mut t0, &mut t1);
                n[axis] = 1.0;
            }
            if t0 > tmin {
                tmin = t0;
                hit_n = n;
            }
            tmax = tmax.min(t1);
            if tmin > tmax {
                return None;
            }
        }
    }
    if tmin > 1.0 && tmin < max_t {
        Some((tmin, hit_n))
    } else {
        None
    }
}

/// Raymarches exterior smoothed terrain with cached cell surfaces and binary
/// search refinement on crossing.
fn raymarch_terrain(
    world: &crate::world::WorldData,
    terrain_state: Option<&TerrainEditState>,
    origin: Vec3,
    dir: Vec3,
    max_dist: f32,
) -> Option<(f32, Vec3, Vec3)> {
    let mut cache: HashMap<(i32, i32), Option<fnv_world::land_surface::Surface>> = HashMap::new();
    let max_t = max_dist.clamp(20.0, 24_000.0);
    let mut t = 12.0f32;
    let mut prev_t = t;
    let mut prev_above = sample_surface_cached(
        world,
        terrain_state,
        &mut cache,
        origin.x + dir.x * t,
        origin.y + dir.y * t,
    )
    .map(|(h, _)| origin.z + dir.z * t >= h)
    .unwrap_or(true);

    while t < max_t {
        let step = if t < 6000.0 { 45.0 } else { 110.0 };
        t = (t + step).min(max_t);
        let p = origin + dir * t;
        if let Some((h, _)) = sample_surface_cached(world, terrain_state, &mut cache, p.x, p.y) {
            let above = p.z >= h;
            if !above && prev_above {
                let mut lo = prev_t;
                let mut hi = t;
                for _ in 0..6 {
                    let mid = 0.5 * (lo + hi);
                    let mp = origin + dir * mid;
                    if let Some((mh, _)) =
                        sample_surface_cached(world, terrain_state, &mut cache, mp.x, mp.y)
                    {
                        if mp.z >= mh {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    } else {
                        lo = mid;
                    }
                }
                let hit_t = 0.5 * (lo + hi);
                let hp = origin + dir * hit_t;
                let (hz, nrm) = sample_surface_cached(world, terrain_state, &mut cache, hp.x, hp.y)
                    .unwrap_or((h, Vec3::Z));
                return Some((hit_t, Vec3::new(hp.x, hp.y, hz), nrm));
            }
            prev_above = above;
            prev_t = t;
        }
    }
    None
}

type HttpErrorReply = (u16, &'static str, Vec<u8>);

fn resolve_terrain_stroke_xy(
    v: &serde_json::Value,
    cam_item: Option<(&GlobalTransform, &Projection, &Camera, &crate::fly::FlyCam)>,
    world: Option<&crate::world::WorldData>,
    terrain_state: Option<&TerrainEditState>,
) -> Result<Option<[f32; 2]>, HttpErrorReply> {
    if let Some(c) = v.get("center_xy").and_then(parse_vec2_json) {
        return Ok(Some(c));
    }
    if let Some(p) = v.get("position").and_then(parse_vec3_json) {
        return Ok(Some([p[0], p[1]]));
    }
    if let Some(p) = v.get("position").and_then(parse_vec2_json) {
        return Ok(Some(p));
    }
    if let (Some(u), Some(vv)) = (
        v.get("u")
            .and_then(|x| x.as_f64())
            .filter(|x| x.is_finite())
            .map(|x| x as f32),
        v.get("v")
            .and_then(|x| x.as_f64())
            .filter(|x| x.is_finite())
            .map(|x| x as f32),
    ) {
        let Some((tf, proj, camera, _)) = cam_item else {
            return Err(json_err(503, "WorldCamera unavailable"));
        };
        let Some(world) = world else {
            return Err(json_err(503, "WorldData unavailable"));
        };
        let (origin, dir) =
            screen_uv_to_game_ray(u.clamp(0.0, 1.0), vv.clamp(0.0, 1.0), tf, proj, camera);
        return Ok(
            raymarch_terrain(world, terrain_state, origin, dir, 24_000.0)
                .map(|(_, hit_pos, _)| [hit_pos.x, hit_pos.y]),
        );
    }
    if let (Some((tf, proj, camera, _)), Some(world)) = (cam_item, world) {
        let (origin, dir) = screen_uv_to_game_ray(0.5, 0.5, tf, proj, camera);
        return Ok(
            raymarch_terrain(world, terrain_state, origin, dir, 24_000.0)
                .map(|(_, hit_pos, _)| [hit_pos.x, hit_pos.y]),
        );
    }
    Err(json_err(400, "missing `position`, `center_xy`, or `u`/`v`"))
}

struct BinReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "binary packet offset overflow".to_string())?;
        if end > self.buf.len() {
            return Err(format!(
                "truncated binary packet: needed {n} bytes at offset {}, only {} available",
                self.pos,
                self.buf.len().saturating_sub(self.pos)
            ));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u32_le(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f32_le_slice<const K: usize>(&mut self, count: usize) -> Result<Vec<[f32; K]>, String> {
        let byte_len = count
            .checked_mul(K)
            .and_then(|v| v.checked_mul(4))
            .ok_or_else(|| "vertex attribute size overflow".to_string())?;
        let raw = self.take(byte_len)?;
        let mut out = Vec::with_capacity(count);
        for item in raw.chunks_exact(K * 4) {
            let mut arr = [0.0f32; K];
            for (dst, ch) in arr.iter_mut().zip(item.as_chunks::<4>().0) {
                *dst = f32::from_le_bytes(*ch);
            }
            out.push(arr);
        }
        Ok(out)
    }

    fn read_u8x4_vec(&mut self, count: usize) -> Result<Vec<[u8; 4]>, String> {
        let byte_len = count
            .checked_mul(4)
            .ok_or_else(|| "wind attribute size overflow".to_string())?;
        let raw = self.take(byte_len)?;
        Ok(raw.as_chunks::<4>().0.to_vec())
    }

    fn read_u32_vec(&mut self, count: usize) -> Result<Vec<u32>, String> {
        let byte_len = count
            .checked_mul(4)
            .ok_or_else(|| "index buffer size overflow".to_string())?;
        let raw = self.take(byte_len)?;
        let mut out = Vec::with_capacity(count);
        for ch in raw.as_chunks::<4>().0 {
            out.push(u32::from_le_bytes(*ch));
        }
        Ok(out)
    }

    fn read_rgba_texture(&mut self, w: u32, h: u32) -> Result<Option<(u32, u32, Vec<u8>)>, String> {
        if w == 0 || h == 0 {
            return Ok(None);
        }
        if w > MAX_LIVE_TEXTURE_DIM || h > MAX_LIVE_TEXTURE_DIM {
            return Err(format!("texture dimension {w}x{h} exceeds max {MAX_LIVE_TEXTURE_DIM}"));
        }
        let byte_len = (w as usize)
            .checked_mul(h as usize)
            .and_then(|v| v.checked_mul(4))
            .ok_or_else(|| "texture byte length overflow".to_string())?;
        let raw = self.take(byte_len)?;
        Ok(Some((w, h, raw.to_vec())))
    }
}

fn parse_live_mesh_packet(
    body: &[u8],
) -> Result<(serde_json::Value, Vec<LiveMeshPartInput>), String> {
    let mut r = BinReader::new(body);
    let meta_len = r.read_u32_le()? as usize;
    if meta_len == 0 || meta_len > 2 * 1024 * 1024 {
        return Err(format!("invalid live-mesh metadata length {meta_len}"));
    }
    let meta_bytes = r.take(meta_len)?;
    let meta: serde_json::Value =
        serde_json::from_slice(meta_bytes).map_err(|e| format!("invalid metadata JSON: {e}"))?;
    let parts_json = meta
        .get("parts")
        .and_then(|p| p.as_array())
        .ok_or_else(|| "missing `parts` array in live-mesh metadata".to_string())?;
    if parts_json.len() > MAX_LIVE_MESH_PARTS {
        return Err(format!("too many live-mesh parts (max {MAX_LIVE_MESH_PARTS})"));
    }

    let mut parts = Vec::with_capacity(parts_json.len());
    for pj in parts_json {
        let name = pj
            .get("name")
            .and_then(|s| s.as_str())
            .unwrap_or("part")
            .to_string();
        let is_leaf = pj.get("is_leaf").and_then(|b| b.as_bool()).unwrap_or(false);
        let verts = pj.get("verts").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
        let index_count = pj.get("indices").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
        if verts > MAX_LIVE_MESH_VERTS {
            return Err(format!("part `{name}` exceeds max vertex count ({MAX_LIVE_MESH_VERTS})"));
        }
        if index_count > MAX_LIVE_MESH_INDICES {
            return Err(format!("part `{name}` exceeds max index count ({MAX_LIVE_MESH_INDICES})"));
        }
        let has_wind = pj.get("has_wind").and_then(|b| b.as_bool()).unwrap_or(false);
        let albedo_hash = pj.get("albedo_hash").and_then(parse_u64_id).unwrap_or(0);
        let albedo_w = pj.get("albedo_w").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let albedo_h = pj.get("albedo_h").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let normal_hash = pj.get("normal_hash").and_then(parse_u64_id).unwrap_or(0);
        let normal_w = pj.get("normal_w").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let normal_h = pj.get("normal_h").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let roughness = pj
            .get("roughness")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.9) as f32;
        let alpha_cutoff = pj
            .get("alpha_cutoff")
            .and_then(|x| x.as_f64())
            .unwrap_or(0.42) as f32;

        let positions = r.read_f32_le_slice::<3>(verts)?;
        let normals = r.read_f32_le_slice::<3>(verts)?;
        let uvs = r.read_f32_le_slice::<2>(verts)?;
        let colors = r.read_f32_le_slice::<4>(verts)?;
        let wind = if has_wind {
            r.read_u8x4_vec(verts)?
        } else {
            Vec::new()
        };
        let indices = r.read_u32_vec(index_count)?;
        let albedo_rgba = r.read_rgba_texture(albedo_w, albedo_h)?;
        let normal_rgba = r.read_rgba_texture(normal_w, normal_h)?;

        parts.push(LiveMeshPartInput {
            name,
            is_leaf,
            positions,
            normals,
            uvs,
            colors,
            wind,
            indices,
            albedo_hash,
            albedo_rgba,
            normal_hash,
            normal_rgba,
            roughness,
            alpha_cutoff,
        });
    }
    Ok((meta, parts))
}

fn build_environment_json(
    sky: Option<&crate::sky::SkyState>,
    env: &LiveEnvOverrides,
    weathers: &[(u32, String)],
) -> serde_json::Value {
    let weathers_json: Vec<_> = weathers
        .iter()
        .map(|(id, edid)| {
            serde_json::json!({
                "id": id,
                "hex": format!("0x{id:08X}"),
                "edid": edid,
            })
        })
        .collect();
    let Some(sky) = sky else {
        return serde_json::json!({
            "available": false,
            "hour": 12.0,
            "clock_running": false,
            "weather_id": 0,
            "weather_edid": "",
            "shadows": false,
            "fog_override": null,
            "sun_override": null,
            "sun_azimuth_deg": env.sun_azimuth_deg.unwrap_or(180.0),
            "sun_elevation_deg": env.sun_elevation_deg.unwrap_or(45.0),
            "sun_intensity": env.sun_intensity.unwrap_or(1.0),
            "sky_intensity": env.sky_intensity.unwrap_or(1.0),
            "exposure_ev": env.exposure_ev,
            "weathers": weathers_json,
        });
    };
    let eff_az = env.sun_azimuth_deg.unwrap_or_else(|| sky.sun_heading());
    let eff_el = env.sun_elevation_deg.unwrap_or_else(|| sky.sun_elevation());
    let eff_sun_int = env.sun_intensity.unwrap_or(1.0);
    let eff_sky_int = env.sky_intensity.unwrap_or(1.0);
    let sun_override = if env.has_sun_or_sky() {
        serde_json::json!({
            "azimuth_deg": env.sun_azimuth_deg,
            "elevation_deg": env.sun_elevation_deg,
            "sun_intensity": env.sun_intensity,
            "sky_intensity": env.sky_intensity,
        })
    } else {
        serde_json::Value::Null
    };
    let fog_override = if let Some((near, far)) = sky.fog_override {
        serde_json::json!({ "near": near, "far": far })
    } else {
        serde_json::Value::Null
    };
    serde_json::json!({
        "available": true,
        "hour": env.pinned_hour.unwrap_or(sky.hour),
        "clock_running": env.pinned_hour.is_none() && sky.clock_running && !sky.is_previewing_hour(),
        "weather_id": sky.weather.form_id,
        "weather_edid": sky.weather.edid.clone().unwrap_or_default(),
        "shadows": sky.shadows,
        "fog_override": fog_override,
        "sun_override": sun_override,
        "sun_azimuth_deg": eff_az,
        "sun_elevation_deg": eff_el,
        "sun_intensity": eff_sun_int,
        "sky_intensity": eff_sky_int,
        "exposure_ev": env.exposure_ev,
        "weathers": weathers_json,
    })
}

fn process_live_link_requests(
    mailbox: Res<LiveLinkMailbox>,
    mut res: LiveLinkResources,
    mut extras: LiveLinkExtras,
    queries: LiveLinkQueries,
) {
    let Ok(rx) = mailbox.rx.lock() else {
        return;
    };
    let mut batch = Vec::new();
    while let Ok(req) = rx.try_recv() {
        batch.push(req);
        if batch.len() >= 16 {
            break;
        }
    }
    drop(rx);

    for req in batch {
        let resp = dispatch_request(&req, &mailbox.live_root, &mut res, &mut extras, &queries);
        let _ = req.reply.send(resp);
    }
}

fn dispatch_request(
    req: &LiveRequest,
    live_root: &Path,
    res: &mut LiveLinkResources,
    extras: &mut LiveLinkExtras,
    queries: &LiveLinkQueries,
) -> (u16, &'static str, Vec<u8>) {
    let cam_item = queries.cam.iter().next();
    let cam_tf = cam_item.map(|(tf, _, _, _)| tf);

    // Stream config, camera, environment, raycast, and site-patch work even if
    // FoliageBridge has not initialized yet, while foliage routes require it.
    match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/api/stream-config") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let Some(cfg) = res.stream_cfg.as_deref_mut() else {
                return json_err(503, "FoliageLiveStreamPlugin unavailable");
            };
            if let Some(en) = v.get("enabled").and_then(|b| b.as_bool()) {
                cfg.enabled = en;
            }
            if let Some(w) = v.get("width").and_then(|x| x.as_u64()) {
                cfg.target_width = if w == 0 {
                    0
                } else {
                    (w as u32).clamp(320, 3840)
                };
            }
            if let Some(h) = v.get("height").and_then(|x| x.as_u64()) {
                cfg.target_height = if h == 0 {
                    0
                } else {
                    (h as u32).clamp(180, 3840)
                };
            }
            if let Some(fps) = v.get("fps").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                cfg.target_fps = (fps as f32).clamp(1.0, 60.0);
            }
            let clients = res
                .stream_hub
                .as_deref()
                .map(|h| h.client_count())
                .unwrap_or(0);
            let port = res
                .stream_hub
                .as_deref()
                .map(|h| h.port())
                .unwrap_or(crate::foliage_live_stream::DEFAULT_LIVE_STREAM_PORT);
            return json_ok(serde_json::json!({
                "ok": true,
                "enabled": cfg.enabled,
                "width": cfg.target_width,
                "height": cfg.target_height,
                "fps": cfg.clamped_fps(),
                "clients": clients,
                "port": port,
            }));
        }

        ("POST", "/api/camera") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let ed = &mut *res.editor_cam;

            // Seed from live camera on first activation or if uninitialized.
            let activating = v.get("active").and_then(|b| b.as_bool()) == Some(true) && !ed.active;
            if let Some((tf, _, _, fly)) = cam_item.filter(|_| !ed.initialized || activating) {
                let p = tf.translation();
                ed.position = [p.x, -p.z, p.y];
                ed.yaw = fly.yaw;
                ed.pitch = fly.pitch;
                let f_b = *tf.forward();
                let f_g = Vec3::new(f_b.x, -f_b.z, f_b.y).normalize_or(Vec3::Y);
                ed.orbit_target = [
                    ed.position[0] + f_g.x * ed.orbit_distance,
                    ed.position[1] + f_g.y * ed.orbit_distance,
                    ed.position[2] + f_g.z * ed.orbit_distance,
                ];
                ed.initialized = true;
            }

            if let Some(mode_s) = v.get("mode").and_then(|s| s.as_str()) {
                match mode_s.trim().to_ascii_lowercase().as_str() {
                    "fly" => {
                        ed.mode = EditorCameraMode::Fly;
                        if v.get("active").is_none() {
                            ed.active = true;
                        }
                    }
                    "orbit" => {
                        ed.mode = EditorCameraMode::Orbit;
                        if v.get("active").is_none() {
                            ed.active = true;
                        }
                    }
                    "player" => {
                        ed.mode = EditorCameraMode::Player;
                        ed.active = false;
                    }
                    _ => {}
                }
            }
            if let Some(active) = v.get("active").and_then(|b| b.as_bool()) {
                ed.active = active;
                if !active {
                    ed.mode = EditorCameraMode::Player;
                } else if ed.mode == EditorCameraMode::Player {
                    ed.mode = EditorCameraMode::Fly;
                }
            }

            if v.get("teleport_to_player").and_then(|b| b.as_bool()) == Some(true) {
                if let Some(pl) = res.player.as_deref() {
                    let eye_z = pl.feet[2] + if pl.eye_height > 0.0 { pl.eye_height } else { 112.0 };
                    ed.position = [pl.feet[0], pl.feet[1], eye_z + 40.0];
                    ed.yaw = -pl.heading;
                    ed.pitch = pl.pitch.clamp(-1.55, 1.55);
                } else if let Some(fol) = res.foliage.as_deref() {
                    let c = fol.climate_state();
                    ed.position = [c.player_pos[0], c.player_pos[1], c.player_pos[2] + 140.0];
                }
                let rot = Quat::from_euler(EulerRot::YXZ, ed.yaw, ed.pitch, 0.0);
                let f_b = rot * Vec3::NEG_Z;
                let f_g = Vec3::new(f_b.x, -f_b.z, f_b.y).normalize_or(Vec3::Y);
                ed.orbit_target = [
                    ed.position[0] + f_g.x * ed.orbit_distance,
                    ed.position[1] + f_g.y * ed.orbit_distance,
                    ed.position[2] + f_g.z * ed.orbit_distance,
                ];
                ed.initialized = true;
            }

            let explicit_pos = v.get("position").and_then(parse_vec3_json);
            let explicit_target = v.get("orbit_target").and_then(parse_vec3_json);

            if let Some(pos) = explicit_pos {
                ed.position = pos;
                ed.initialized = true;
            }
            if let Some(yaw_deg) = v
                .get("yaw_deg")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
            {
                ed.yaw = (yaw_deg as f32).to_radians();
            }
            if let Some(pitch_deg) = v
                .get("pitch_deg")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
            {
                ed.pitch = (pitch_deg as f32).to_radians().clamp(-1.55, 1.55);
            }
            if let Some(dyaw_deg) = v
                .get("dyaw_deg")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
            {
                ed.yaw += (dyaw_deg as f32).to_radians();
            }
            if let Some(dpitch_deg) = v
                .get("dpitch_deg")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
            {
                ed.pitch = (ed.pitch + (dpitch_deg as f32).to_radians()).clamp(-1.55, 1.55);
            }
            if let Some(delta) = v.get("delta_local").and_then(parse_vec3_json) {
                let rot = Quat::from_euler(EulerRot::YXZ, ed.yaw, ed.pitch, 0.0);
                let right_b = rot * Vec3::X;
                let fwd_b = rot * Vec3::NEG_Z;
                let delta_b = right_b * delta[0] + fwd_b * delta[1] + Vec3::Y * delta[2];
                let delta_g = [delta_b.x, -delta_b.z, delta_b.y];
                ed.position[0] += delta_g[0];
                ed.position[1] += delta_g[1];
                ed.position[2] += delta_g[2];
                if ed.mode == EditorCameraMode::Orbit {
                    ed.orbit_target[0] += delta_g[0];
                    ed.orbit_target[1] += delta_g[1];
                    ed.orbit_target[2] += delta_g[2];
                }
            }
            if let Some(target) = explicit_target {
                ed.orbit_target = target;
            }
            if let Some(dist) = v
                .get("orbit_distance")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
            {
                ed.orbit_distance = (dist as f32).clamp(25.0, 25_000.0);
            }

            if ed.mode == EditorCameraMode::Orbit {
                let rot = Quat::from_euler(EulerRot::YXZ, ed.yaw, ed.pitch, 0.0);
                let f_b = rot * Vec3::NEG_Z;
                let f_g = Vec3::new(f_b.x, -f_b.z, f_b.y).normalize_or(Vec3::Y);
                if explicit_pos.is_some() && explicit_target.is_none() {
                    ed.orbit_target = [
                        ed.position[0] + f_g.x * ed.orbit_distance,
                        ed.position[1] + f_g.y * ed.orbit_distance,
                        ed.position[2] + f_g.z * ed.orbit_distance,
                    ];
                } else {
                    ed.position = [
                        ed.orbit_target[0] - f_g.x * ed.orbit_distance,
                        ed.orbit_target[1] - f_g.y * ed.orbit_distance,
                        ed.orbit_target[2] - f_g.z * ed.orbit_distance,
                    ];
                }
            }

            if let Some(fov_val) = v.get("fov_deg") {
                if fov_val.is_null() {
                    ed.fov_deg = None;
                } else if let Some(f) = fov_val.as_f64().filter(|x| x.is_finite()) {
                    ed.fov_deg = Some((f as f32).clamp(20.0, 120.0));
                }
            }

            if let Some(paused) = v
                .get("sim_paused")
                .and_then(|b| b.as_bool())
                .filter(|&p| p != ed.sim_paused)
            {
                ed.sim_paused = paused;
                if let Some(sky) = res.sky.as_deref_mut() {
                    if paused {
                        if ed.saved_clock_running.is_none() {
                            ed.saved_clock_running = Some(sky.clock_running);
                        }
                        sky.clock_running = false;
                    } else if let Some(prev) = ed.saved_clock_running.take() {
                        sky.clock_running = prev;
                    }
                }
            }

            return json_ok(serde_json::json!({
                "ok": true,
                "active": ed.active,
                "mode": ed.mode.as_str(),
                "position": ed.position,
                "yaw_deg": ed.yaw.to_degrees(),
                "pitch_deg": ed.pitch.to_degrees(),
                "orbit_target": ed.orbit_target,
                "orbit_distance": ed.orbit_distance,
                "fov_deg": ed.fov_deg,
                "sim_paused": ed.sim_paused,
            }));
        }

        ("GET", "/api/environment") => {
            res.cache.ensure_weathers(res.world.as_deref());
            return json_ok(build_environment_json(
                res.sky.as_deref(),
                &res.env_overrides,
                &res.cache.weathers,
            ));
        }

        ("POST", "/api/environment") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            res.cache.ensure_weathers(res.world.as_deref());

            if v.get("clear_overrides").and_then(|b| b.as_bool()) == Some(true) {
                res.env_overrides.pinned_hour = None;
                res.env_overrides.sun_azimuth_deg = None;
                res.env_overrides.sun_elevation_deg = None;
                res.env_overrides.sun_intensity = None;
                res.env_overrides.sky_intensity = None;
                res.env_overrides.exposure_ev = None;
                if let Some(sky) = res.sky.as_deref_mut() {
                    sky.fog_override = None;
                    sky.clock_running = true;
                    sky.release_script_weather();
                    sky.refresh();
                }
            }
            if v.get("clear_sun_override").and_then(|b| b.as_bool()) == Some(true) {
                res.env_overrides.sun_azimuth_deg = None;
                res.env_overrides.sun_elevation_deg = None;
                res.env_overrides.sun_intensity = None;
                res.env_overrides.sky_intensity = None;
            }

            if let Some(sky) = res.sky.as_deref_mut() {
                if v.get("clear_hour_override").and_then(|b| b.as_bool()) == Some(true) {
                    res.env_overrides.pinned_hour = None;
                    sky.clock_running = true;
                }
                let pause_req = v
                    .get("pause_clock")
                    .and_then(|b| b.as_bool())
                    .or_else(|| v.get("clock_running").and_then(|b| b.as_bool()).map(|r| !r));
                if let Some(h) = v.get("hour").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    let hour = (h as f32).rem_euclid(24.0);
                    sky.set_hour(hour, true);
                    if res.env_overrides.pinned_hour.is_some()
                        || pause_req == Some(true)
                        || !sky.clock_running
                    {
                        res.env_overrides.pinned_hour = Some(hour);
                    }
                }
                if let Some(pause) = pause_req {
                    if pause {
                        sky.clock_running = false;
                        let target = res.env_overrides.pinned_hour.unwrap_or(sky.hour);
                        res.env_overrides.pinned_hour = Some(target);
                        sky.set_hour(target, true);
                    } else {
                        res.env_overrides.pinned_hour = None;
                        sky.clock_running = true;
                    }
                }
                if v.get("clear_weather").and_then(|b| b.as_bool()) == Some(true) {
                    sky.release_script_weather();
                } else {
                    let req_wid = v.get("weather_id").and_then(parse_u32_id).or_else(|| {
                        let name = v.get("weather_edid").and_then(|s| s.as_str())?.trim();
                        if name.is_empty() {
                            return None;
                        }
                        if let Some(hex) = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
                            return u32::from_str_radix(hex, 16).ok();
                        }
                        res.cache
                            .weathers
                            .iter()
                            .find(|(_, edid)| edid.eq_ignore_ascii_case(name))
                            .map(|(id, _)| *id)
                    });
                    if let (Some(fid), Some(world)) = (req_wid, res.world.as_deref()) {
                        if let Some(w) = fnv_world::sky::weather(world.lo, world.schema, fid) {
                            let adapter_ids =
                                fnv_world::imagespace::weather_adapters(world.lo, world.schema, &w);
                            let adapters = adapter_ids.map(|id| {
                                id.and_then(|id| {
                                    fnv_world::imagespace::adapter(world.lo, world.schema, id)
                                })
                            });
                            let instant =
                                v.get("instant").and_then(|b| b.as_bool()).unwrap_or(true);
                            sky.script_weather(w, adapters, instant, true);
                        } else {
                            return json_err(404, format!("weather record 0x{fid:08X} not found"));
                        }
                    }
                }
                if let Some(on) = v.get("shadows").and_then(|b| b.as_bool()) {
                    sky.shadows = on;
                    res.env_overrides.pending_shadows = Some(on);
                }
                if v.get("clear_fog_override").and_then(|b| b.as_bool()) == Some(true) {
                    sky.fog_override = None;
                    sky.refresh();
                } else {
                    let fog_near = v.get("fog_near").and_then(|x| x.as_f64()).map(|x| x as f32);
                    let fog_far = v.get("fog_far").and_then(|x| x.as_f64()).map(|x| x as f32);
                    if fog_near.is_some() || fog_far.is_some() {
                        let (cur_near, cur_far) = crate::fog::weather_curve(sky)
                            .map_or((500.0, 20_000.0), |c| (c.near, c.far));
                        let near = fog_near.unwrap_or(cur_near).clamp(0.0, 500_000.0);
                        let far = fog_far.unwrap_or(cur_far).clamp(near + 10.0, 1_000_000.0);
                        sky.fog_override = Some((near, far));
                        sky.refresh();
                    }
                }
            }

            if let Some(val) = v.get("sun_azimuth_deg") {
                if val.is_null() {
                    res.env_overrides.sun_azimuth_deg = None;
                } else if let Some(x) = val.as_f64().filter(|x| x.is_finite()) {
                    res.env_overrides.sun_azimuth_deg = Some((x as f32).rem_euclid(360.0));
                }
            }
            if let Some(val) = v.get("sun_elevation_deg") {
                if val.is_null() {
                    res.env_overrides.sun_elevation_deg = None;
                } else if let Some(x) = val.as_f64().filter(|x| x.is_finite()) {
                    res.env_overrides.sun_elevation_deg = Some((x as f32).clamp(-85.0, 89.5));
                }
            }
            if let Some(val) = v.get("sun_intensity") {
                if val.is_null() {
                    res.env_overrides.sun_intensity = None;
                } else if let Some(x) = val.as_f64().filter(|x| x.is_finite()) {
                    res.env_overrides.sun_intensity = Some((x as f32).clamp(0.0, 8.0));
                }
            }
            if let Some(val) = v.get("sky_intensity") {
                if val.is_null() {
                    res.env_overrides.sky_intensity = None;
                } else if let Some(x) = val.as_f64().filter(|x| x.is_finite()) {
                    res.env_overrides.sky_intensity = Some((x as f32).clamp(0.0, 8.0));
                }
            }
            if let Some(val) = v.get("exposure_ev") {
                if val.is_null() {
                    res.env_overrides.exposure_ev = None;
                } else if let Some(x) = val.as_f64().filter(|x| x.is_finite()) {
                    res.env_overrides.exposure_ev = Some((x as f32).clamp(-4.0, 4.0));
                }
            }

            return json_ok(serde_json::json!({
                "ok": true,
                "environment": build_environment_json(
                    res.sky.as_deref(),
                    &res.env_overrides,
                    &res.cache.weathers,
                ),
            }));
        }

        ("POST", "/api/light") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let kind = v
                .get("kind")
                .and_then(|s| s.as_str())
                .map(LiveLightKind::parse)
                .unwrap_or(LiveLightKind::Point);
            let name = v
                .get("name")
                .and_then(|s| s.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let height_offset = v
                .get("height_offset")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32)
                .unwrap_or(220.0);
            let position = if let Some(mut p) = v.get("position").and_then(parse_vec3_json) {
                if v.get("snap_to_terrain").and_then(|b| b.as_bool()) == Some(true) {
                    let (gz, _) = ground_z_at(
                        res.world.as_deref(),
                        extras.terrain_state.as_deref(),
                        p[0],
                        p[1],
                        p[2],
                    );
                    p[2] = gz + height_offset;
                }
                p
            } else {
                let dist = v
                    .get("distance_ahead")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                    .map(|x| x as f32)
                    .unwrap_or(380.0);
                let snap = v
                    .get("snap_to_terrain")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(true);
                camera_ahead_game_pos(
                    cam_tf,
                    res.foliage.as_deref(),
                    res.world.as_deref(),
                    extras.terrain_state.as_deref(),
                    dist,
                    height_offset,
                    snap,
                )
            };
            let default_pitch = match kind {
                LiveLightKind::Point => 0.0,
                LiveLightKind::Spot | LiveLightKind::Directional => -45.0,
            };
            let default_intensity = match kind {
                LiveLightKind::Directional => 1.5,
                LiveLightKind::Point | LiveLightKind::Spot => 2.0,
            };
            let yaw_deg = v
                .get("yaw_deg")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32)
                .unwrap_or(0.0);
            let pitch_deg = v
                .get("pitch_deg")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(-89.9, 89.9))
                .unwrap_or(default_pitch);
            let color = v
                .get("color")
                .and_then(parse_rgb_json)
                .unwrap_or([1.0, 0.95, 0.86]);
            let intensity = v
                .get("intensity")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.0, 100.0))
                .unwrap_or(default_intensity);
            let range = v
                .get("range")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(10.0, 50_000.0))
                .unwrap_or(1200.0);
            let angle_deg = v
                .get("angle_deg")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(4.0, 170.0))
                .unwrap_or(50.0);
            let penumbra = v
                .get("penumbra")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.0, 1.0))
                .unwrap_or(0.25);
            let shadows = v.get("shadows").and_then(|b| b.as_bool()).unwrap_or(true);
            let visible = v.get("visible").and_then(|b| b.as_bool()).unwrap_or(true);

            let created = extras.live_lights.add(LiveLightSpec {
                handle: 0,
                name,
                kind,
                position,
                yaw_deg,
                pitch_deg,
                color,
                intensity,
                range,
                angle_deg,
                penumbra,
                shadows,
                visible,
            });
            return json_ok(serde_json::json!({
                "ok": true,
                "light": serialize_live_light(&created),
            }));
        }

        ("POST", "/api/light-move") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let handle = v.get("handle").and_then(parse_u64_id).unwrap_or(0);
            if handle == 0 {
                return json_err(400, "missing handle");
            }
            let world_ref = res.world.as_deref();
            let terrain_ref = extras.terrain_state.as_deref();
            let snap = v
                .get("snap_to_terrain")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            let height_offset = v
                .get("height_offset")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32)
                .unwrap_or(220.0);

            let updated = extras.live_lights.update(handle, |spec| {
                if let Some(p) = v.get("position").and_then(parse_vec3_json) {
                    spec.position = p;
                }
                if let Some(x) = v.get("x").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[0] = x as f32;
                }
                if let Some(y) = v.get("y").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[1] = y as f32;
                }
                if let Some(z) = v.get("z").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[2] = z as f32;
                }
                if let Some(dx) = v.get("dx").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[0] += dx as f32;
                }
                if let Some(dy) = v.get("dy").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[1] += dy as f32;
                }
                if let Some(dz) = v.get("dz").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[2] += dz as f32;
                }
                if snap {
                    let (gz, _) = ground_z_at(
                        world_ref,
                        terrain_ref,
                        spec.position[0],
                        spec.position[1],
                        spec.position[2],
                    );
                    spec.position[2] = gz + height_offset;
                }
                if let Some(k) = v.get("kind").and_then(|s| s.as_str()) {
                    spec.kind = LiveLightKind::parse(k);
                }
                if let Some(yaw) = v
                    .get("yaw_deg")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.yaw_deg = yaw as f32;
                }
                if let Some(pitch) = v
                    .get("pitch_deg")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.pitch_deg = (pitch as f32).clamp(-89.9, 89.9);
                }
                if let Some(col) = v.get("color").and_then(parse_rgb_json) {
                    spec.color = col;
                }
                if let Some(i) = v
                    .get("intensity")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.intensity = (i as f32).clamp(0.0, 100.0);
                }
                if let Some(r) = v
                    .get("range")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.range = (r as f32).clamp(10.0, 50_000.0);
                }
                if let Some(a) = v
                    .get("angle_deg")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.angle_deg = (a as f32).clamp(4.0, 170.0);
                }
                if let Some(p) = v
                    .get("penumbra")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.penumbra = (p as f32).clamp(0.0, 1.0);
                }
                if let Some(sh) = v.get("shadows").and_then(|b| b.as_bool()) {
                    spec.shadows = sh;
                }
                if let Some(vis) = v.get("visible").and_then(|b| b.as_bool()) {
                    spec.visible = vis;
                }
                if let Some(name) = v.get("name").and_then(|s| s.as_str()).map(str::trim) {
                    if !name.is_empty() {
                        spec.name = name.to_string();
                    }
                }
            });
            return match updated {
                Some(light) => json_ok(serde_json::json!({
                    "ok": true,
                    "light": serialize_live_light(&light),
                })),
                None => json_err(404, "light handle not found"),
            };
        }

        ("POST", "/api/light-delete") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let handle = v.get("handle").and_then(parse_u64_id).unwrap_or(0);
            if handle == 0 {
                return json_err(400, "missing handle");
            }
            let removed = extras.live_lights.remove(handle);
            return json_ok(serde_json::json!({
                "ok": removed,
                "handle": handle.to_string(),
            }));
        }

        ("POST", "/api/terrain-sculpt") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let center_xy = match resolve_terrain_stroke_xy(
                &v,
                cam_item,
                res.world.as_deref(),
                extras.terrain_state.as_deref(),
            ) {
                Ok(Some(xy)) => xy,
                Ok(None) => return json_ok(serde_json::json!({ "ok": false, "hit": false })),
                Err(resp) => return resp,
            };
            let Some(queue) = extras.terrain_queue.as_deref_mut() else {
                return json_err(503, "CodemodTerrainPlugin unavailable");
            };
            let kind = v
                .get("kind")
                .and_then(|s| s.as_str())
                .map(parse_terrain_brush_kind)
                .unwrap_or(TerrainBrushKind::Raise);
            let radius = v
                .get("radius")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(16.0, 8192.0))
                .unwrap_or(560.0);
            let strength = v
                .get("strength")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.01, 2.0))
                .unwrap_or(0.5);
            let soft_edge = v
                .get("soft_edge")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.0, 1.0))
                .unwrap_or(0.6);
            let target_z = v
                .get("target_z")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32);
            let seed = v
                .get("seed")
                .and_then(|x| x.as_u64())
                .map(|x| x as u32)
                .unwrap_or(1337);

            queue.sculpts.push(TerrainSculptStroke {
                kind,
                center_xy,
                radius,
                strength,
                soft_edge,
                target_z,
                seed,
            });
            return json_ok(serde_json::json!({
                "ok": true,
                "hit": true,
                "center_xy": center_xy,
                "queued_sculpts": queue.sculpts.len(),
            }));
        }

        ("POST", "/api/terrain-paint") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let center_xy = match resolve_terrain_stroke_xy(
                &v,
                cam_item,
                res.world.as_deref(),
                extras.terrain_state.as_deref(),
            ) {
                Ok(Some(xy)) => xy,
                Ok(None) => return json_ok(serde_json::json!({ "ok": false, "hit": false })),
                Err(resp) => return resp,
            };
            let Some(queue) = extras.terrain_queue.as_deref_mut() else {
                return json_err(503, "CodemodTerrainPlugin unavailable");
            };
            let radius = v
                .get("radius")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(16.0, 8192.0))
                .unwrap_or(320.0);
            let strength = v
                .get("strength")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.01, 1.0))
                .unwrap_or(0.5);
            let soft_edge = v
                .get("soft_edge")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.0, 1.0))
                .unwrap_or(0.6);
            let tint_rgb = v
                .get("tint_rgb")
                .and_then(parse_rgb_json)
                .or_else(|| v.get("color").and_then(parse_rgb_json));
            let layer_slot = v
                .get("layer_slot")
                .and_then(|x| x.as_u64())
                .and_then(|x| u8::try_from(x).ok());
            if tint_rgb.is_none() && layer_slot.is_none() {
                return json_err(400, "missing `tint_rgb`, `color`, or `layer_slot`");
            }
            let layer_weight = v
                .get("layer_weight")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.0, 1.0))
                .unwrap_or(1.0);

            queue.paints.push(TerrainPaintStroke {
                center_xy,
                radius,
                strength,
                soft_edge,
                tint_rgb,
                layer_slot,
                layer_weight,
            });
            return json_ok(serde_json::json!({
                "ok": true,
                "hit": true,
                "center_xy": center_xy,
                "queued_paints": queue.paints.len(),
            }));
        }

        ("POST", "/api/terrain-undo") => {
            let v = serde_json::from_slice::<serde_json::Value>(&req.body)
                .unwrap_or(serde_json::Value::Null);
            let Some(queue) = extras.terrain_queue.as_deref_mut() else {
                return json_err(503, "CodemodTerrainPlugin unavailable");
            };
            let count = v
                .get("count")
                .and_then(|x| x.as_u64())
                .map(|x| (x as u32).clamp(1, 256))
                .unwrap_or(1);
            queue.undo_count = queue.undo_count.saturating_add(count);
            return json_ok(serde_json::json!({
                "ok": true,
                "undo_count": queue.undo_count,
            }));
        }

        ("POST", "/api/terrain-reset") => {
            let Some(queue) = extras.terrain_queue.as_deref_mut() else {
                return json_err(503, "CodemodTerrainPlugin unavailable");
            };
            queue.reset_all = true;
            return json_ok(serde_json::json!({
                "ok": true,
                "reset_all": true,
            }));
        }

        ("GET", "/api/terrain-delta") => {
            let Some(state) = extras.terrain_state.as_deref() else {
                return json_err(503, "TerrainEditState unavailable");
            };
            return json_ok(state.export_delta_json());
        }

        ("POST", "/api/raycast") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let Some((tf, proj, camera, _)) = cam_item else {
                return json_err(503, "WorldCamera unavailable");
            };
            let u = v.get("u").and_then(|x| x.as_f64()).unwrap_or(0.5) as f32;
            let vv = v.get("v").and_then(|x| x.as_f64()).unwrap_or(0.5) as f32;
            if !u.is_finite() || !vv.is_finite() {
                return json_err(400, "non-finite screen UV");
            }
            let include_painted = v
                .get("include_painted")
                .and_then(|b| b.as_bool())
                .unwrap_or(true);
            let include_world_foliage = v
                .get("include_world_foliage")
                .and_then(|b| b.as_bool())
                .unwrap_or(true);
            let include_statics = v
                .get("include_statics")
                .and_then(|b| b.as_bool())
                .unwrap_or(include_world_foliage);
            let include_helpers = v
                .get("include_helpers")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);

            let (origin, dir) = screen_uv_to_game_ray(u.clamp(0.0, 1.0), vv.clamp(0.0, 1.0), tf, proj, camera);
            let mut best_t = 24_000.0f32;
            let mut best_json: Option<serde_json::Value> = None;

            if include_helpers {
                for light in extras.live_lights.iter() {
                    let center = Vec3::from_array(light.position);
                    if let Some((t, nrm)) =
                        ray_hit_sphere(origin, dir, center, HELPER_SPHERE_RADIUS, best_t)
                    {
                        best_t = t;
                        let hit_pos = origin + dir * t;
                        best_json = Some(serde_json::json!({
                            "hit": true,
                            "kind": "light",
                            "light_kind": light.kind.as_str(),
                            "name": light.name,
                            "handle": light.handle.to_string(),
                            "position": [hit_pos.x, hit_pos.y, hit_pos.z],
                            "origin_pos": light.position,
                            "normal": [nrm.x, nrm.y, nrm.z],
                            "distance": t,
                        }));
                    }
                }
                if let Some(fol) = res.foliage.as_deref() {
                    for wz in fol.wind_zones() {
                        let center = Vec3::from_array(wz.spec.position);
                        if let Some((t, nrm)) =
                            ray_hit_sphere(origin, dir, center, HELPER_SPHERE_RADIUS, best_t)
                        {
                            best_t = t;
                            let hit_pos = origin + dir * t;
                            best_json = Some(serde_json::json!({
                                "hit": true,
                                "kind": "wind_zone",
                                "wind_kind": wind_zone_kind_str(wz.spec.kind),
                                "name": wz.spec.name,
                                "handle": wz.handle.to_string(),
                                "position": [hit_pos.x, hit_pos.y, hit_pos.z],
                                "origin_pos": wz.spec.position,
                                "normal": [nrm.x, nrm.y, nrm.z],
                                "distance": t,
                            }));
                        }
                    }
                }
            }

            if include_painted {
                let painted_map: HashMap<u64, (f32, bool)> = res
                    .foliage
                    .as_deref()
                    .map(|f| {
                        f.painted_instances()
                            .into_iter()
                            .map(|p| (p.handle, (p.spec.scale, p.spec.visible)))
                            .collect()
                    })
                    .unwrap_or_default();
                for (pref, gtf, vis) in queries.painted_foliage.iter() {
                    if vis.is_some_and(|vis| !vis.get()) {
                        continue;
                    }
                    let (scale, spec_visible) = painted_map
                        .get(&pref.handle)
                        .copied()
                        .unwrap_or((1.0, true));
                    if !spec_visible {
                        continue;
                    }
                    let base_g = crate::world::bevy_to_game(gtf.translation());
                    let r = pref.approx_radius.max(35.0);
                    let h = pref.approx_height.max(80.0);
                    if let Some((t, nrm)) = ray_hit_foliage_proxy(origin, dir, base_g, r, h, best_t) {
                        best_t = t;
                        let hit_pos = origin + dir * t;
                        best_json = Some(serde_json::json!({
                            "hit": true,
                            "kind": "painted",
                            "position": [hit_pos.x, hit_pos.y, hit_pos.z],
                            "normal": [nrm.x, nrm.y, nrm.z],
                            "distance": t,
                            "handle": pref.handle.to_string(),
                            "mod_id": pref.mod_id,
                            "asset_path": pref.asset_path,
                            "origin_pos": [base_g.x, base_g.y, base_g.z],
                            "scale": scale,
                        }));
                    }
                }
            }

            if include_world_foliage {
                let fol = res.foliage.as_deref();
                for (wref, gtf, vis) in queries.world_foliage.iter() {
                    if vis.is_some_and(|vis| !vis.get()) {
                        continue;
                    }
                    let ov = fol.and_then(|f| f.instance_override(wref.worldspace_id, wref.ref_id));
                    if ov.as_ref().is_some_and(|o| o.hidden) {
                        continue;
                    }
                    let base_g = crate::world::bevy_to_game(gtf.translation());
                    let eff_scale = ov
                        .as_ref()
                        .and_then(|o| o.scale_override)
                        .unwrap_or(wref.origin_scale)
                        .max(0.05);
                    let scale_ratio = eff_scale / wref.origin_scale.max(0.05);
                    let r = (wref.approx_radius * scale_ratio).clamp(25.0, 1200.0);
                    let h = (wref.approx_height * scale_ratio).clamp(45.0, 4000.0);
                    if let Some((t, nrm)) = ray_hit_foliage_proxy(origin, dir, base_g, r, h, best_t) {
                        best_t = t;
                        let hit_pos = origin + dir * t;
                        let hit_kind = match wref.kind {
                            FoliageKind::Tree => "world_tree",
                            FoliageKind::StaticFoliage => "world_static",
                            _ => "world_flora",
                        };
                        best_json = Some(serde_json::json!({
                            "hit": true,
                            "kind": hit_kind,
                            "position": [hit_pos.x, hit_pos.y, hit_pos.z],
                            "normal": [nrm.x, nrm.y, nrm.z],
                            "distance": t,
                            "worldspace_id": wref.worldspace_id,
                            "ref_id": wref.ref_id,
                            "ref_hex": format!("0x{:08X}", wref.ref_id),
                            "base_id": wref.base_id,
                            "editor_id": wref.editor_id,
                            "origin_pos": [wref.origin_pos.x, wref.origin_pos.y, wref.origin_pos.z],
                            "scale": eff_scale,
                        }));
                    }
                }
            }

            if include_statics {
              if let Some(world) = res.world.as_deref() {
                let fol = res.foliage.as_deref();
                // Merge per-RefVisual multi-shape AABBs into game-space bounds for accurate picking
                // of STAT/ACTI/MSTT bushes, cacti, dead trees, and harvestable plants across all games.
                let mut ref_boxes: HashMap<u32, (Vec3, Vec3)> = HashMap::new();
                for (rv, aabb, gtf, vis) in queries.static_refs.iter() {
                    if vis.is_some_and(|v| !v.get()) {
                        continue;
                    }
                    let aff = gtf.affine();
                    let center_b = Vec3::from(aff.transform_point3a(aabb.center));
                    let half_local = Vec3::from(aabb.half_extents);
                    let c0 = Vec3::from(aff.matrix3.x_axis).abs();
                    let c1 = Vec3::from(aff.matrix3.y_axis).abs();
                    let c2 = Vec3::from(aff.matrix3.z_axis).abs();
                    let half_b = c0 * half_local.x + c1 * half_local.y + c2 * half_local.z;
                    // Quick distance reject from ray origin before converting to game space.
                    let center_g = crate::world::bevy_to_game(center_b);
                    if center_g.distance_squared(origin) > best_t * best_t + 4_000_000.0 {
                        continue;
                    }
                    let half_g = Vec3::new(half_b.x, half_b.z, half_b.y);
                    let mn = center_g - half_g;
                    let mx = center_g + half_g;
                    ref_boxes
                        .entry(rv.0)
                        .and_modify(|(cur_min, cur_max)| {
                            *cur_min = cur_min.min(mn);
                            *cur_max = cur_max.max(mx);
                        })
                        .or_insert((mn, mx));
                }

                for (ref_id, (mn, mx)) in ref_boxes {
                    let ext = (mx - mn).abs();
                    let max_side = ext.max_element();
                    if !(8.0..=2600.0).contains(&max_side) {
                        continue;
                    }
                    let Some((t, nrm)) = ray_hit_aabb(origin, dir, mn, mx, best_t) else {
                        continue;
                    };
                    if fol
                        .and_then(|f| f.instance_override(world.world, ref_id))
                        .is_some_and(|o| o.hidden)
                    {
                        continue;
                    }
                    let Some(place) = world.index.placement(world.lo, world.schema, ref_id) else {
                        continue;
                    };
                    let Some(base_id) = place.base else {
                        continue;
                    };
                    let Some(base) = fnv_world::placed::base_object(world.lo, world.schema, base_id)
                    else {
                        continue;
                    };
                    if !crate::codemod_foliage::is_static_foliage_sig(&base.sig) {
                        continue;
                    }
                    best_t = t;
                    let hit_pos = origin + dir * t;
                    let sig_str = std::str::from_utf8(&base.sig).unwrap_or("STAT");
                    best_json = Some(serde_json::json!({
                        "hit": true,
                        "kind": "world_static",
                        "sig": sig_str,
                        "position": [hit_pos.x, hit_pos.y, hit_pos.z],
                        "normal": [nrm.x, nrm.y, nrm.z],
                        "distance": t,
                        "worldspace_id": world.world,
                        "ref_id": ref_id,
                        "ref_hex": format!("0x{ref_id:08X}"),
                        "base_id": base_id,
                        "editor_id": base.edid.unwrap_or_default(),
                        "model_path": base.model.unwrap_or_default(),
                        "origin_pos": place.position,
                        "scale": place.scale,
                    }));
                }
              }
            }

            if let Some((t, hit_pos, nrm)) = res
                .world
                .as_deref()
                .and_then(|world| {
                    raymarch_terrain(
                        world,
                        extras.terrain_state.as_deref(),
                        origin,
                        dir,
                        best_t,
                    )
                })
                .filter(|(t, _, _)| *t < best_t)
            {
                best_json = Some(serde_json::json!({
                    "hit": true,
                    "kind": "terrain",
                    "position": [hit_pos.x, hit_pos.y, hit_pos.z],
                    "normal": [nrm.x, nrm.y, nrm.z],
                    "distance": t,
                }));
            }

            return json_ok(best_json.unwrap_or_else(|| serde_json::json!({ "hit": false })));
        }

        ("GET", "/api/site-patch") => {
            let Some(world) = res.world.as_deref() else {
                return json_err(503, "WorldData unavailable");
            };
            let fallback_xy = cam_tf
                .map(|tf| {
                    let p = tf.translation();
                    (p.x, -p.z)
                })
                .or_else(|| {
                    res.foliage
                        .as_deref()
                        .map(|f| {
                            let p = f.climate_state().player_pos;
                            (p[0], p[1])
                        })
                })
                .unwrap_or((0.0, 0.0));
            let cx = query_param(&req.query, "x")
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(fallback_xy.0);
            let cy = query_param(&req.query, "y")
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(fallback_xy.1);
            let radius = query_param(&req.query, "radius")
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|v| v.is_finite())
                .unwrap_or(700.0)
                .clamp(70.0, 4200.0);
            let include_tris = matches!(
                query_param(&req.query, "include_tris"),
                Some("1" | "true" | "yes")
            );

            let terrain_ref = extras.terrain_state.as_deref();
            let mut surf_cache: HashMap<(i32, i32), Option<fnv_world::land_surface::Surface>> =
                HashMap::new();
            let (ground_z, center_n_game) =
                sample_surface_cached(world, terrain_ref, &mut surf_cache, cx, cy)
                    .unwrap_or((0.0, Vec3::Z));

            let radius_m = radius / GAME_UNITS_PER_METRE;
            let span_steps = (SITE_PATCH_GRID - 1) as f32;
            let cell_step_m = (2.0 * radius_m) / span_steps;
            let mut heights = Vec::with_capacity(SITE_PATCH_GRID * SITE_PATCH_GRID);
            for iz in 0..SITE_PATCH_GRID {
                let tz_m = -radius_m + (iz as f32) * cell_step_m;
                // Three.js +Z corresponds to game -Y.
                let wy = cy - tz_m * GAME_UNITS_PER_METRE;
                for ix in 0..SITE_PATCH_GRID {
                    let tx_m = -radius_m + (ix as f32) * cell_step_m;
                    let wx = cx + tx_m * GAME_UNITS_PER_METRE;
                    let hz = sample_surface_cached(world, terrain_ref, &mut surf_cache, wx, wy)
                        .map(|(h, _)| h)
                        .unwrap_or(ground_z);
                    heights.push((hz - ground_z) / GAME_UNITS_PER_METRE);
                }
            }

            // Collect nearby static rock/structure bounding boxes in Three.js metres
            // relative to `(cx, ground_z, -cy)`.
            let origin_b = Vec3::new(cx, ground_z, -cy);
            let search_r_m = radius_m + 5.0;
            let mut merged_boxes: HashMap<u32, (Vec3, Vec3)> = HashMap::new();
            for (rv, aabb, gtf, vis) in queries.static_refs.iter() {
                if vis.is_some_and(|v| !v.get()) {
                    continue;
                }
                let aff = gtf.affine();
                let center_b = Vec3::from(aff.transform_point3a(aabb.center));
                let half_local = Vec3::from(aabb.half_extents);
                let c0 = Vec3::from(aff.matrix3.x_axis).abs();
                let c1 = Vec3::from(aff.matrix3.y_axis).abs();
                let c2 = Vec3::from(aff.matrix3.z_axis).abs();
                let half_b = c0 * half_local.x + c1 * half_local.y + c2 * half_local.z;
                let min_m = (center_b - half_b - origin_b) / GAME_UNITS_PER_METRE;
                let max_m = (center_b + half_b - origin_b) / GAME_UNITS_PER_METRE;
                if max_m.x < -search_r_m
                    || min_m.x > search_r_m
                    || max_m.z < -search_r_m
                    || min_m.z > search_r_m
                    || max_m.y < -15.0
                    || min_m.y > 25.0
                {
                    continue;
                }
                merged_boxes
                    .entry(rv.0)
                    .and_modify(|(mn, mx)| {
                        *mn = mn.min(min_m);
                        *mx = mx.max(max_m);
                    })
                    .or_insert((min_m, max_m));
            }

            let mut obstacles_raw: Vec<(f32, serde_json::Value)> = Vec::new();
            for (ref_id, (min_m, max_m)) in merged_boxes {
                let ext = max_m - min_m;
                let max_side = ext.max_element();
                if max_side < 0.25 || max_side > 60.0 {
                    continue;
                }
                let Some(place) = fnv_world::placed::placement(world.lo, world.schema, ref_id)
                else {
                    continue;
                };
                let Some(base_id) = place.base else {
                    continue;
                };
                let Some(base) = fnv_world::placed::base_object(world.lo, world.schema, base_id)
                else {
                    continue;
                };
                if !matches!(&base.sig, b"STAT" | b"SCOL" | b"MSTT" | b"ACTI") {
                    continue;
                }
                let ctr = (min_m + max_m) * 0.5;
                let half = (max_m - min_m) * 0.5;
                let dist2 = ctr.x * ctr.x + ctr.z * ctr.z;
                let sig_str = std::str::from_utf8(&base.sig).unwrap_or("STAT");
                obstacles_raw.push((
                    dist2,
                    serde_json::json!({
                        "ref_id": ref_id,
                        "ref_hex": format!("0x{ref_id:08X}"),
                        "edid": base.edid.unwrap_or_default(),
                        "sig": sig_str,
                        "min": [min_m.x, min_m.y, min_m.z],
                        "max": [max_m.x, max_m.y, max_m.z],
                        "center": [ctr.x, ctr.y, ctr.z],
                        "half_extents": [half.x, half.y, half.z],
                    }),
                ));
            }
            obstacles_raw.sort_by(|a, b| a.0.total_cmp(&b.0));
            let obstacles: Vec<_> = obstacles_raw
                .into_iter()
                .take(MAX_SITE_OBSTACLES)
                .map(|(_, v)| v)
                .collect();

            let mut payload = serde_json::json!({
                "ok": true,
                "origin_game": [cx, cy, ground_z],
                "units_per_metre": GAME_UNITS_PER_METRE,
                "radius_game": radius,
                "radius_m": radius_m,
                "grid_size": SITE_PATCH_GRID,
                "cell_step_m": cell_step_m,
                "center_normal": [center_n_game.x, center_n_game.z, -center_n_game.y],
                "heights": heights,
                "obstacles": obstacles,
            });
            if include_tris {
                let tris = extract_surface_triangles_json(
                    world,
                    Vec3::new(cx, cy, ground_z),
                    radius,
                    384,
                );
                payload["surface_triangles"] = serde_json::Value::Array(tris);
            }
            return json_ok(payload);
        }

        _ => {}
    }

    let Some(foliage) = res.foliage.as_deref() else {
        return json_err(503, "FoliageBridge unavailable (launch in --play mode)");
    };

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/status") => {
            res.cache.ensure_weathers(res.world.as_deref());
            let climate = foliage.climate_state();
            let (n_tree, n_lod, n_grass, n_flora, n_zones, n_painted) = foliage.stats();
            let (trees, grass, flora) = foliage.catalog_snapshot();
            let painted: Vec<_> = foliage
                .painted_instances()
                .into_iter()
                .map(|p| {
                    serde_json::json!({
                        "handle": p.handle.to_string(),
                        "mod_id": p.mod_id,
                        "asset_path": p.spec.asset_path,
                        "position": p.spec.position,
                        "yaw_deg": p.spec.yaw_rad.to_degrees(),
                        "pitch_deg": p.spec.pitch_rad.to_degrees(),
                        "roll_deg": p.spec.roll_rad.to_degrees(),
                        "scale": p.spec.scale,
                        "base_height": p.spec.base_height,
                        "visible": p.spec.visible,
                        "group_id": p.spec.group_id,
                        "label": p.spec.label,
                    })
                })
                .collect();
            let lights: Vec<_> = extras.live_lights.iter().map(serialize_live_light).collect();
            let wind_zones: Vec<_> = foliage
                .wind_zones()
                .iter()
                .map(serialize_wind_zone)
                .collect();
            let terrain_strokes = extras
                .terrain_state
                .as_deref()
                .map_or(0, |ts| ts.stroke_count());
            let zones: Vec<_> = foliage
                .scatter_zones()
                .into_iter()
                .map(|z| {
                    serde_json::json!({
                        "handle": z.handle.to_string(),
                        "name": z.spec.name,
                        "exclude": z.spec.exclude,
                        "density_per_cell": z.spec.density_per_cell,
                        "min_spacing": z.spec.min_spacing,
                        "seed": z.spec.seed,
                    })
                })
                .collect();
            let instance_overrides: Vec<_> = foliage
                .instance_overrides()
                .iter()
                .map(serialize_instance_override)
                .collect();
            let rules: Vec<_> = foliage
                .studio_rules_snapshot()
                .into_iter()
                .map(|r| {
                    serde_json::json!({
                        "handle": r.handle.to_string(),
                        "kind": foliage_kind_str(r.kind),
                        "target_desc": r.target_desc,
                        "asset_path": r.asset_path,
                        "area": serialize_area_bounds(r.area.as_ref()),
                        "priority": r.priority,
                    })
                })
                .collect();
            let cam_fwd = cam_tf
                .map(|tf| {
                    let f = *tf.forward();
                    [f.x, -f.z, f.y]
                })
                .unwrap_or([0.0, 1.0, 0.0]);
            let ray_hit = res.studio.as_deref().and_then(|s| s.ray_hit).map(|(p, n)| {
                serde_json::json!({"pos": [p.x, p.y, p.z], "normal": [n.x, n.y, n.z]})
            });
            let tuning = foliage.tuning();
            let stream_config = {
                let clients = res
                    .stream_hub
                    .as_deref()
                    .map(|h| h.client_count())
                    .unwrap_or(0);
                let port = res
                    .stream_hub
                    .as_deref()
                    .map(|h| h.port())
                    .unwrap_or(crate::foliage_live_stream::DEFAULT_LIVE_STREAM_PORT);
                let last_frame_id = res
                    .stream_hub
                    .as_deref()
                    .map(|h| h.last_frame_id())
                    .unwrap_or(0);
                let cfg = res
                    .stream_cfg
                    .as_deref()
                    .cloned()
                    .unwrap_or_default();
                serde_json::json!({
                    "enabled": cfg.enabled,
                    "width": cfg.target_width,
                    "height": cfg.target_height,
                    "fps": cfg.clamped_fps(),
                    "clients": clients,
                    "port": port,
                    "last_frame_id": last_frame_id,
                })
            };
            let ed = &res.editor_cam;
            let environment = build_environment_json(
                res.sky.as_deref(),
                &res.env_overrides,
                &res.cache.weathers,
            );
            let primary_master = res
                .world
                .as_deref()
                .and_then(|w| w.lo.plugins.first())
                .map(|p| p.name.clone())
                .unwrap_or_default();
            let header_format = "fallout";
            json_ok(serde_json::json!({
                "connected": true,
                "live_mod_id": LIVE_LINK_MOD_ID,
                "game": {
                    "format": header_format,
                    "primary_master": primary_master,
                    "worldspace": climate.worldspace_name,
                },
                "editor_camera_active": ed.active,
                "sim_paused": ed.sim_paused,
                "camera": {
                    "active": ed.active,
                    "mode": ed.mode.as_str(),
                    "position": ed.position,
                    "yaw_deg": ed.yaw.to_degrees(),
                    "pitch_deg": ed.pitch.to_degrees(),
                    "orbit_target": ed.orbit_target,
                    "orbit_distance": ed.orbit_distance,
                    "fov_deg": ed.fov_deg,
                },
                "stream_config": stream_config,
                "environment": environment,
                "climate": {
                    "worldspace": climate.worldspace_name,
                    "worldspace_id": climate.worldspace_id,
                    "region": climate.region_name,
                    "weather": climate.weather_name,
                    "wind_speed": climate.wind_speed,
                    "is_raining": climate.is_raining,
                    "is_snowing": climate.is_snowing,
                    "player_pos": climate.player_pos,
                    "camera_forward": cam_fwd,
                    "game_hour": climate.game_hour,
                    "day_of_year": climate.day_of_year,
                },
                "ray_hit": ray_hit,
                "counts": {
                    "trees": n_tree,
                    "lod": n_lod,
                    "grass": n_grass,
                    "flora": n_flora,
                    "zones": n_zones,
                    "painted": n_painted,
                    "instance_overrides": instance_overrides.len(),
                    "rules": rules.len(),
                    "lights": lights.len(),
                    "wind_zones": wind_zones.len(),
                    "terrain_strokes": terrain_strokes,
                },
                "tuning": {
                    "wind_strength_mult": tuning.wind_strength_mult,
                    "wind_speed_mult": tuning.wind_speed_mult,
                    "gust_mult": tuning.gust_mult,
                    "lod_distance_mult": tuning.lod_distance_mult,
                    "grass_height_mult": tuning.grass_height_mult,
                    "snow_override": tuning.snow_override,
                    "frost_override": tuning.frost_override,
                    "wetness_override": tuning.wetness_override,
                    "autumn_shift": tuning.autumn_shift,
                },
                "catalog": {
                    "trees": trees.iter().map(|r| serde_json::json!({"id": r.form_id, "edid": r.editor_id, "model": r.model_path})).collect::<Vec<_>>(),
                    "grass": grass.iter().map(|r| serde_json::json!({"id": r.form_id, "edid": r.editor_id})).collect::<Vec<_>>(),
                    "flora": flora.iter().map(|r| serde_json::json!({"id": r.form_id, "edid": r.editor_id})).collect::<Vec<_>>(),
                },
                "painted": painted,
                "zones": zones,
                "instance_overrides": instance_overrides,
                "rules": rules,
                "lights": lights,
                "wind_zones": wind_zones,
                "terrain_strokes": terrain_strokes,
            }))
        }

        ("GET", "/api/world-objects") => {
            let cam_pos_g = cam_tf
                .map(|tf| crate::world::bevy_to_game(tf.translation()))
                .unwrap_or_else(|| Vec3::from_array(foliage.climate_state().player_pos));

            let mut world_entries: Vec<(f32, serde_json::Value)> = Vec::new();
            for (wref, gtf, _vis) in queries.world_foliage.iter() {
                let live_pos = crate::world::bevy_to_game(gtf.translation());
                let dist = live_pos.distance(cam_pos_g);
                let ov = foliage.instance_override(wref.worldspace_id, wref.ref_id);
                let hidden = ov.as_ref().is_some_and(|o| o.hidden);
                let eff_scale = ov
                    .as_ref()
                    .and_then(|o| o.scale_override)
                    .unwrap_or(wref.origin_scale);
                let eff_pos = ov
                    .as_ref()
                    .and_then(|o| o.position_override)
                    .unwrap_or([live_pos.x, live_pos.y, live_pos.z]);
                world_entries.push((
                    dist,
                    serde_json::json!({
                        "worldspace_id": wref.worldspace_id,
                        "ref_id": wref.ref_id,
                        "ref_hex": format!("0x{:08X}", wref.ref_id),
                        "base_id": wref.base_id,
                        "editor_id": wref.editor_id,
                        "kind": foliage_kind_str(wref.kind),
                        "origin_pos": [wref.origin_pos.x, wref.origin_pos.y, wref.origin_pos.z],
                        "origin_rot": [wref.origin_rot.x, wref.origin_rot.y, wref.origin_rot.z],
                        "origin_scale": wref.origin_scale,
                        "position": eff_pos,
                        "scale": eff_scale,
                        "hidden": hidden,
                        "overridden": ov.is_some(),
                        "approx_radius": wref.approx_radius,
                        "approx_height": wref.approx_height,
                        "distance": dist,
                    }),
                ));
            }
            world_entries.sort_by(|a, b| a.0.total_cmp(&b.0));
            let world_foliage: Vec<_> = world_entries
                .into_iter()
                .take(MAX_WORLD_OBJECTS)
                .map(|(_, v)| v)
                .collect();

            let painted_live: HashMap<u64, ([f32; 3], f32, f32)> = queries
                .painted_foliage
                .iter()
                .map(|(p, gtf, _)| {
                    let g = crate::world::bevy_to_game(gtf.translation());
                    (p.handle, ([g.x, g.y, g.z], p.approx_radius, p.approx_height))
                })
                .collect();
            let painted: Vec<_> = foliage
                .painted_instances()
                .into_iter()
                .map(|p| {
                    let live = painted_live.get(&p.handle).copied();
                    let pos = live.map(|l| l.0).unwrap_or(p.spec.position);
                    let dist = Vec3::from_array(pos).distance(cam_pos_g);
                    serde_json::json!({
                        "handle": p.handle.to_string(),
                        "mod_id": p.mod_id,
                        "asset_path": p.spec.asset_path,
                        "position": pos,
                        "yaw_deg": p.spec.yaw_rad.to_degrees(),
                        "pitch_deg": p.spec.pitch_rad.to_degrees(),
                        "roll_deg": p.spec.roll_rad.to_degrees(),
                        "scale": p.spec.scale,
                        "base_height": p.spec.base_height,
                        "visible": p.spec.visible,
                        "group_id": p.spec.group_id,
                        "label": p.spec.label,
                        "approx_radius": live.map(|l| l.1).unwrap_or(140.0),
                        "approx_height": live.map(|l| l.2).unwrap_or(p.spec.base_height),
                        "distance": dist,
                    })
                })
                .collect();

            let lights: Vec<_> = extras
                .live_lights
                .iter()
                .map(|l| serialize_live_light_with_distance(l, cam_pos_g))
                .collect();
            let wind_zones: Vec<_> = foliage
                .wind_zones()
                .iter()
                .map(|z| serialize_wind_zone_with_distance(z, cam_pos_g))
                .collect();
            let terrain_strokes = extras
                .terrain_state
                .as_deref()
                .map_or(0, |ts| ts.stroke_count());

            let instance_overrides: Vec<_> = foliage
                .instance_overrides()
                .iter()
                .map(serialize_instance_override)
                .collect();
            let rules: Vec<_> = foliage
                .studio_rules_snapshot()
                .into_iter()
                .map(|r| {
                    serde_json::json!({
                        "handle": r.handle.to_string(),
                        "kind": foliage_kind_str(r.kind),
                        "target_desc": r.target_desc,
                        "asset_path": r.asset_path,
                        "area": serialize_area_bounds(r.area.as_ref()),
                        "priority": r.priority,
                    })
                })
                .collect();
            let zones: Vec<_> = foliage
                .scatter_zones()
                .into_iter()
                .map(|z| {
                    serde_json::json!({
                        "handle": z.handle.to_string(),
                        "name": z.spec.name,
                        "exclude": z.spec.exclude,
                        "density_per_cell": z.spec.density_per_cell,
                        "min_spacing": z.spec.min_spacing,
                        "seed": z.spec.seed,
                    })
                })
                .collect();

            // Nearest placed STAT/ACTI/MSTT props around camera (for static shrubs, cacti,
            // harvestables, and placed props) without hardcoded name filters.
            let mut static_entries: Vec<(f32, serde_json::Value)> = Vec::new();
            if let Some(world) = res.world.as_deref() {
                let mut seen_refs: HashSet<u32> = HashSet::new();
                for (rv, _aabb, gtf, vis) in queries.static_refs.iter() {
                    if vis.is_some_and(|v| !v.get()) || !seen_refs.insert(rv.0) {
                        continue;
                    }
                    let pos = crate::world::bevy_to_game(gtf.translation());
                    let dist = pos.distance(cam_pos_g);
                    if dist > 6000.0 {
                        continue;
                    }
                    let Some(place) = world.index.placement(world.lo, world.schema, rv.0) else {
                        continue;
                    };
                    let Some(base_id) = place.base else {
                        continue;
                    };
                    let Some(base) = fnv_world::placed::base_object(world.lo, world.schema, base_id)
                    else {
                        continue;
                    };
                    if !crate::codemod_foliage::is_static_foliage_sig(&base.sig) {
                        continue;
                    }
                    let sig_str = std::str::from_utf8(&base.sig).unwrap_or("STAT");
                    let ov = foliage.instance_override(world.world, rv.0);
                    static_entries.push((
                        dist,
                        serde_json::json!({
                            "worldspace_id": world.world,
                            "ref_id": rv.0,
                            "ref_hex": format!("0x{:08X}", rv.0),
                            "base_id": base_id,
                            "editor_id": base.edid.unwrap_or_default(),
                            "model_path": base.model.unwrap_or_default(),
                            "kind": "world_static",
                            "sig": sig_str,
                            "origin_pos": place.position,
                            "position": ov.as_ref().and_then(|o| o.position_override).unwrap_or(place.position),
                            "scale": ov.as_ref().and_then(|o| o.scale_override).unwrap_or(place.scale),
                            "hidden": ov.as_ref().is_some_and(|o| o.hidden),
                            "overridden": ov.is_some(),
                            "distance": dist,
                        }),
                    ));
                }
                static_entries.sort_by(|a, b| a.0.total_cmp(&b.0));
                static_entries.truncate(150);
            }
            let world_statics: Vec<_> = static_entries.into_iter().map(|(_, v)| v).collect();

            json_ok(serde_json::json!({
                "ok": true,
                "camera_pos": [cam_pos_g.x, cam_pos_g.y, cam_pos_g.z],
                "world_foliage": world_foliage,
                "world_statics": world_statics,
                "painted": painted,
                "instance_overrides": instance_overrides,
                "rules": rules,
                "zones": zones,
                "lights": lights,
                "wind_zones": wind_zones,
                "terrain_strokes": terrain_strokes,
            }))
        }

        ("GET", "/api/catalog") => {
            let Some(world) = res.world.as_deref() else {
                return json_err(503, "WorldData unavailable");
            };
            let q = query_param(&req.query, "q")
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let sig_filter = query_param(&req.query, "sig")
                .map(|s| s.trim().to_ascii_uppercase())
                .unwrap_or_else(|| "TREE,GRAS,FLOR,ACTI,STAT".to_string());
            let want_sigs: Vec<&str> = sig_filter
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            let limit = query_param(&req.query, "limit")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(150)
                .clamp(1, 500);

            let mut items: Vec<serde_json::Value> = Vec::with_capacity(limit.min(128));
            let mut total_matched = 0usize;
            for &fid in world.lo.index.keys() {
                let Some((_, rec)) = fnv_world::fields::winner(world.lo, fid) else {
                    continue;
                };
                let Ok(sig_s) = std::str::from_utf8(&rec.header.sig) else {
                    continue;
                };
                if !want_sigs.iter().any(|w| w.eq_ignore_ascii_case(sig_s)) {
                    continue;
                }
                let (edid, model) = if &rec.header.sig == b"GRAS" {
                    let Some(g) = fnv_world::grass::load_grass(world.lo, world.schema, fid) else {
                        continue;
                    };
                    (g.edid.unwrap_or_default(), g.model.unwrap_or_default())
                } else {
                    let Some(b) = fnv_world::placed::base_object(world.lo, world.schema, fid) else {
                        continue;
                    };
                    (b.edid.unwrap_or_default(), b.model.unwrap_or_default())
                };
                if edid.is_empty() && model.is_empty() {
                    continue;
                }
                if !q.is_empty()
                    && !edid.to_ascii_lowercase().contains(&q)
                    && !model.to_ascii_lowercase().contains(&q)
                {
                    continue;
                }
                total_matched += 1;
                if items.len() < limit {
                    items.push(serde_json::json!({
                        "id": fid,
                        "form_hex": format!("0x{fid:08X}"),
                        "sig": sig_s,
                        "edid": edid,
                        "model": model,
                    }));
                }
            }
            json_ok(serde_json::json!({
                "ok": true,
                "total": total_matched,
                "items": items,
            }))
        }

        ("POST", "/api/instance-override") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let Some(ref_id) = v.get("ref_id").and_then(parse_u32_id).filter(|&id| id != 0) else {
                return json_err(400, "missing or invalid `ref_id`");
            };
            let matched = queries
                .world_foliage
                .iter()
                .find(|(w, _, _)| w.ref_id == ref_id)
                .map(|(w, _, _)| w);
            let worldspace_id = v
                .get("worldspace_id")
                .and_then(parse_u32_id)
                .or_else(|| matched.map(|w| w.worldspace_id))
                .or_else(|| res.world.as_deref().map(|w| w.world))
                .unwrap_or_else(|| foliage.climate_state().worldspace_id);

            if v.get("clear").and_then(|b| b.as_bool()) == Some(true) {
                let mut cleared = foliage.studio_clear_instance_override(worldspace_id, ref_id);
                if !cleared && worldspace_id != 0 {
                    cleared = foliage.studio_clear_instance_override(0, ref_id);
                }
                return json_ok(serde_json::json!({
                    "ok": true,
                    "cleared": cleared,
                    "worldspace_id": worldspace_id,
                    "ref_id": ref_id,
                }));
            }

            let mut spec = foliage
                .instance_override(worldspace_id, ref_id)
                .unwrap_or_else(|| InstanceOverrideSpec {
                    worldspace_id,
                    ref_id,
                    ..Default::default()
                });
            spec.worldspace_id = worldspace_id;
            spec.ref_id = ref_id;

            if let Some(hidden) = v.get("hidden").and_then(|b| b.as_bool()) {
                spec.hidden = hidden;
            }

            let placement_fallback = if matched.is_none() {
                res.world
                    .as_deref()
                    .and_then(|w| w.index.placement(w.lo, w.schema, ref_id))
            } else {
                None
            };

            let mut pos = spec
                .position_override
                .or_else(|| matched.map(|w| w.origin_pos.to_array()))
                .or_else(|| placement_fallback.as_ref().map(|p| p.position))
                .unwrap_or([0.0; 3]);
            let mut pos_changed = false;
            if let Some(p) = v.get("position").and_then(parse_vec3_json) {
                pos = p;
                pos_changed = true;
            }
            if let Some(dx) = v.get("dx").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                pos[0] += dx as f32;
                pos_changed = true;
            }
            if let Some(dy) = v.get("dy").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                pos[1] += dy as f32;
                pos_changed = true;
            }
            if let Some(dz) = v.get("dz").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                pos[2] += dz as f32;
                pos_changed = true;
            }
            if v.get("snap_to_terrain").and_then(|b| b.as_bool()) == Some(true) {
                let root_sink = v.get("root_sink").and_then(|x| x.as_f64()).unwrap_or(6.0) as f32;
                let (gz, _) = ground_z_at(
                    res.world.as_deref(),
                    extras.terrain_state.as_deref(),
                    pos[0],
                    pos[1],
                    pos[2],
                );
                pos[2] = gz - root_sink;
                pos_changed = true;
            }
            if pos_changed {
                spec.position_override = Some(pos);
            }

            let has_rot = v.get("yaw_deg").is_some()
                || v.get("pitch_deg").is_some()
                || v.get("roll_deg").is_some();
            if has_rot {
                // `origin_rot` and `rotation_override` both store `[yaw_rad, pitch_rad, roll_rad]`.
                let mut rot = spec
                    .rotation_override
                    .or_else(|| matched.map(|w| w.origin_rot.to_array()))
                    .unwrap_or([0.0; 3]);
                if let Some(y) = v.get("yaw_deg").and_then(|x| x.as_f64()).filter(|x| x.is_finite())
                {
                    rot[0] = (y as f32).to_radians();
                }
                if let Some(p) =
                    v.get("pitch_deg").and_then(|x| x.as_f64()).filter(|x| x.is_finite())
                {
                    rot[1] = (p as f32).to_radians();
                }
                if let Some(r) =
                    v.get("roll_deg").and_then(|x| x.as_f64()).filter(|x| x.is_finite())
                {
                    rot[2] = (r as f32).to_radians();
                }
                spec.rotation_override = Some(rot);
            }

            if let Some(s) = v.get("scale").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                spec.scale_override = Some((s as f32).clamp(0.05, 25.0));
            }

            if let Some(ap_val) = v.get("asset_path") {
                if ap_val.is_null() {
                    spec.replacement = None;
                    spec.replacement_mod_id = None;
                } else if let Some(ap) = ap_val.as_str().filter(|s| !s.trim().is_empty()) {
                    let mod_id = v
                        .get("mod_id")
                        .and_then(|s| s.as_str())
                        .unwrap_or(LIVE_LINK_MOD_ID)
                        .to_string();
                    let tree_spec = build_tree_replacement_spec(&v, ap.to_string(), None, 1.0);
                    spec.replacement = Some(tree_spec);
                    spec.replacement_mod_id = Some(mod_id);
                }
            }

            let existed_before = foliage.instance_override(worldspace_id, ref_id).is_some();
            foliage.studio_set_instance_override(spec.clone());
            // When first overriding an untouched vanilla STAT/ACTI/MSTT prop (not yet
            // wrapped in WorldFoliageRef), bump epoch once so world.rs respawns it as a
            // live WorldFoliageRef; all subsequent gizmo drags run in-place at 60 Hz!
            if matched.is_none() && !existed_before {
                foliage.bump_epoch();
            }
            json_ok(serde_json::json!({
                "ok": true,
                "override": serialize_instance_override(&spec),
            }))
        }

        ("POST", "/api/upload-asset") => {
            let raw_name = query_param(&req.query, "name").unwrap_or("live_tree.glb");
            let fname = match sanitize_filename(raw_name) {
                Ok(n) => n,
                Err(e) => return json_err(400, e),
            };
            if req.body.is_empty() {
                return json_err(400, "empty asset body");
            }
            let rel = format!("assets/live/{fname}");
            let full = live_root.join("assets").join("live").join(&fname);
            if let Some(parent) = full.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(e) = std::fs::write(&full, &req.body) {
                return json_err(500, format!("write failed: {e}"));
            }
            if let Some(b2a) = res.bridge2a.as_deref() {
                b2a.register_package_root(LIVE_LINK_MOD_ID, live_root.to_path_buf());
            }
            json_ok(serde_json::json!({
                "ok": true,
                "mod_id": LIVE_LINK_MOD_ID,
                "asset_path": rel,
                "bytes": req.body.len(),
            }))
        }

        ("POST", "/api/replace") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let mod_id = v
                .get("mod_id")
                .and_then(|s| s.as_str())
                .unwrap_or(LIVE_LINK_MOD_ID)
                .to_string();
            let kind = v.get("kind").and_then(|s| s.as_str()).unwrap_or("tree");
            let target_mode = v
                .get("target_mode")
                .and_then(|s| s.as_str())
                .unwrap_or("editor_id");
            let target_val = v.get("target").and_then(|s| s.as_str()).unwrap_or("");
            let target = match target_mode {
                "all" => FoliageTarget::All,
                "prefix" => FoliageTarget::EditorIdPrefix(target_val.to_string()),
                "path" => FoliageTarget::ModelPathContains(target_val.to_string()),
                "form_id" => FoliageTarget::FormId(
                    v.get("target")
                        .and_then(parse_u32_id)
                        .unwrap_or(0),
                ),
                _ => FoliageTarget::EditorId(target_val.to_string()),
            };
            let scale = v.get("scale").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32;
            let wind_sway = v.get("wind_sway").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32;
            let shader = v.get("shader").map(parse_shader_json);
            let priority = v.get("priority").and_then(|x| x.as_i64()).unwrap_or(50) as i32;
            let default_center_xy = cam_tf
                .map(|tf| {
                    let p = tf.translation();
                    [p.x, -p.z]
                })
                .unwrap_or_else(|| {
                    let p = foliage.climate_state().player_pos;
                    [p[0], p[1]]
                });
            let area = parse_area_bounds_json(&v, default_center_xy);

            let handle = match kind {
                "grass" => {
                    let mesh_asset = v
                        .get("asset_path")
                        .and_then(|s| s.as_str())
                        .unwrap_or("assets/live/live_tree.glb")
                        .to_string();
                    foliage.studio_replace_grass(
                        mod_id,
                        target,
                        GrassReplacementSpec {
                            mesh_asset,
                            scale,
                            z_offset: -1.0,
                            fit_to_vanilla_height: v
                                .get("fit_to_vanilla_height")
                                .and_then(|b| b.as_bool())
                                .unwrap_or(true),
                            sway_scale: wind_sway,
                            alpha_cutoff: 0.42,
                            density_mult: v
                                .get("density_mult")
                                .and_then(|x| x.as_f64())
                                .unwrap_or(1.0) as f32,
                            area: area.clone(),
                            priority,
                        },
                    )
                }
                "flora" | "static_foliage" | "static" | "acti" | "stat" | "mstt" => {
                    let asset = v
                        .get("asset_path")
                        .and_then(|s| s.as_str())
                        .unwrap_or("assets/live/live_tree.glb")
                        .to_string();
                    foliage.studio_replace_flora(
                        mod_id,
                        target,
                        FloraReplacementSpec {
                            variants: vec![asset],
                            scale,
                            z_offset: -1.0,
                            fit_to_vanilla_height: true,
                            wind_sway,
                            wind: Some(WindProfileSpec {
                                sway: wind_sway,
                                ..Default::default()
                            }),
                            variation: None,
                            shader,
                            site: Some(SiteProfileSpec {
                                root_depth_sink: 2.0,
                                slope_align: 0.5,
                                collider_radius_scale: 0.0,
                            }),
                            alpha_cutoff: 0.42,
                            area: area.clone(),
                            priority,
                        },
                    )
                }
                _ => {
                    let asset = v
                        .get("asset_path")
                        .and_then(|s| s.as_str())
                        .unwrap_or("assets/live/live_tree.glb")
                        .to_string();
                    foliage.studio_replace_tree(
                        mod_id,
                        target,
                        build_tree_replacement_spec(&v, asset, area.clone(), 1.0),
                    )
                }
            };
            json_ok(serde_json::json!({
                "ok": true,
                "handle": handle.to_string(),
                "area": serialize_area_bounds(area.as_ref()),
            }))
        }

        ("POST", "/api/remove-rule") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let handle = v.get("handle").and_then(parse_u64_id).unwrap_or(0);
            if handle == 0 {
                return json_err(400, "missing handle");
            }
            let removed = foliage.studio_remove_rule(handle);
            json_ok(serde_json::json!({
                "ok": removed,
                "handle": handle.to_string(),
            }))
        }

        ("POST", "/api/live-mesh") => {
            let Some(queue) = res.live_mesh_queue.as_deref_mut() else {
                return json_err(503, "LiveMeshQueue unavailable");
            };
            let (meta, parts) = match parse_live_mesh_packet(&req.body) {
                Ok(parsed) => parsed,
                Err(e) => return json_err(400, e),
            };
            let slot_id = meta
                .get("slot_id")
                .and_then(|s| s.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("active_sculpt")
                .to_string();

            let climate = foliage.climate_state();
            let existing_pose = res.cache.live_slots.get(&slot_id).copied();
            let snap = meta
                .get("snap_to_terrain")
                .and_then(|b| b.as_bool())
                .unwrap_or(true);
            let root_sink = meta
                .get("root_sink")
                .and_then(|x| x.as_f64())
                .unwrap_or(4.0) as f32;

            let position = if let Some(p) = meta.get("position").and_then(parse_vec3_json) {
                if snap {
                    let (gz, _) = ground_z_at(
                        res.world.as_deref(),
                        extras.terrain_state.as_deref(),
                        p[0],
                        p[1],
                        p[2],
                    );
                    [p[0], p[1], gz - root_sink]
                } else {
                    p
                }
            } else if let Some(prev) = existing_pose.filter(|_| meta.get("distance_ahead").is_none())
            {
                prev.position
            } else {
                let dist = meta
                    .get("distance_ahead")
                    .and_then(|x| x.as_f64())
                    .unwrap_or(380.0) as f32;
                let live_pos = cam_tf
                    .map(|tf| {
                        let p = tf.translation();
                        [p.x, -p.z, p.y]
                    })
                    .unwrap_or(climate.player_pos);
                let fwd = cam_tf
                    .map(|tf| {
                        let f = *tf.forward();
                        Vec3::new(f.x, -f.z, 0.0).normalize_or(Vec3::Y)
                    })
                    .unwrap_or(Vec3::Y);
                let px = live_pos[0] + fwd.x * dist;
                let py = live_pos[1] + fwd.y * dist;
                let pz = if snap {
                    let (gz, _) = ground_z_at(
                        res.world.as_deref(),
                        extras.terrain_state.as_deref(),
                        px,
                        py,
                        live_pos[2],
                    );
                    gz - root_sink
                } else {
                    live_pos[2]
                };
                [px, py, pz]
            };

            let yaw_rad = meta
                .get("yaw_deg")
                .and_then(|x| x.as_f64())
                .map(|x| (x as f32).to_radians())
                .or_else(|| existing_pose.map(|p| p.yaw_rad))
                .unwrap_or(0.0);
            let pitch_rad = meta
                .get("pitch_deg")
                .and_then(|x| x.as_f64())
                .map(|x| (x as f32).to_radians())
                .or_else(|| existing_pose.map(|p| p.pitch_rad))
                .unwrap_or(0.0);
            let roll_rad = meta
                .get("roll_deg")
                .and_then(|x| x.as_f64())
                .map(|x| (x as f32).to_radians())
                .or_else(|| existing_pose.map(|p| p.roll_rad))
                .unwrap_or(0.0);
            let scale = meta
                .get("scale")
                .and_then(|x| x.as_f64())
                .map(|x| (x as f32).clamp(0.05, 25.0))
                .or_else(|| existing_pose.map(|p| p.scale))
                .unwrap_or(1.0);
            let target_height_game = meta
                .get("target_height_game")
                .and_then(|x| x.as_f64())
                .map(|x| {
                    let h = x as f32;
                    if !h.is_finite() || h <= 0.0 {
                        0.0
                    } else {
                        h.clamp(16.0, 12_000.0)
                    }
                })
                .unwrap_or(640.0);
            let visible = meta
                .get("visible")
                .and_then(|b| b.as_bool())
                .or_else(|| existing_pose.map(|p| p.visible))
                .unwrap_or(true);
            let parts_count = parts.len();

            res.cache.live_slots.insert(
                slot_id.clone(),
                LiveSlotPose {
                    position,
                    yaw_rad,
                    pitch_rad,
                    roll_rad,
                    scale,
                    visible,
                },
            );
            queue.pending.push(LiveMeshUpdate {
                slot_id: slot_id.clone(),
                position,
                yaw_rad,
                pitch_rad,
                roll_rad,
                scale,
                target_height_game,
                visible,
                parts,
            });
            json_ok(serde_json::json!({
                "ok": true,
                "slot_id": slot_id,
                "position": position,
                "parts": parts_count,
            }))
        }

        ("POST", "/api/live-mesh-transform") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let Some(queue) = res.live_mesh_queue.as_deref_mut() else {
                return json_err(503, "LiveMeshQueue unavailable");
            };
            let slot_id = v
                .get("slot_id")
                .and_then(|s| s.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("active_sculpt")
                .to_string();

            if v.get("remove").and_then(|b| b.as_bool()) == Some(true) {
                res.cache.live_slots.remove(&slot_id);
                queue.remove_slots.push(slot_id.clone());
                return json_ok(serde_json::json!({
                    "ok": true,
                    "slot_id": slot_id,
                    "removed": true,
                }));
            }

            let root_sink = v.get("root_sink").and_then(|x| x.as_f64()).unwrap_or(4.0) as f32;
            let snap_opt = v.get("snap_to_terrain").and_then(|b| b.as_bool());
            let mut pose = res.cache.live_slots.get(&slot_id).copied().unwrap_or_else(|| {
                let live_pos = cam_tf
                    .map(|tf| {
                        let p = tf.translation();
                        [p.x, -p.z, p.y]
                    })
                    .unwrap_or_else(|| foliage.climate_state().player_pos);
                let fwd = cam_tf
                    .map(|tf| {
                        let f = *tf.forward();
                        Vec3::new(f.x, -f.z, 0.0).normalize_or(Vec3::Y)
                    })
                    .unwrap_or(Vec3::Y);
                let px = live_pos[0] + fwd.x * 380.0;
                let py = live_pos[1] + fwd.y * 380.0;
                let (gz, _) = ground_z_at(
                    res.world.as_deref(),
                    extras.terrain_state.as_deref(),
                    px,
                    py,
                    live_pos[2],
                );
                LiveSlotPose {
                    position: [px, py, gz - root_sink],
                    yaw_rad: 0.0,
                    pitch_rad: 0.0,
                    roll_rad: 0.0,
                    scale: 1.0,
                    visible: true,
                }
            });

            if let (Some(u), Some(vv)) = (
                v.get("u")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                    .map(|x| x as f32),
                v.get("v")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                    .map(|x| x as f32),
            ) {
                if let (Some((tf, proj, camera, _)), Some(world)) = (cam_item, res.world.as_deref())
                {
                    let (origin, dir) = screen_uv_to_game_ray(
                        u.clamp(0.0, 1.0),
                        vv.clamp(0.0, 1.0),
                        tf,
                        proj,
                        camera,
                    );
                    if let Some((_, hit_pos, _)) = raymarch_terrain(
                        world,
                        extras.terrain_state.as_deref(),
                        origin,
                        dir,
                        24_000.0,
                    ) {
                        pose.position = [hit_pos.x, hit_pos.y, hit_pos.z - root_sink];
                    }
                }
            } else if let Some(p) = v.get("position").and_then(parse_vec3_json) {
                pose.position = p;
                if snap_opt == Some(true) {
                    let (gz, _) = ground_z_at(
                        res.world.as_deref(),
                        extras.terrain_state.as_deref(),
                        p[0],
                        p[1],
                        p[2],
                    );
                    pose.position[2] = gz - root_sink;
                }
            } else if let Some(dist) = v
                .get("distance_ahead")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
            {
                let live_pos = cam_tf
                    .map(|tf| {
                        let p = tf.translation();
                        [p.x, -p.z, p.y]
                    })
                    .unwrap_or_else(|| foliage.climate_state().player_pos);
                let fwd = cam_tf
                    .map(|tf| {
                        let f = *tf.forward();
                        Vec3::new(f.x, -f.z, 0.0).normalize_or(Vec3::Y)
                    })
                    .unwrap_or(Vec3::Y);
                let px = live_pos[0] + fwd.x * (dist as f32);
                let py = live_pos[1] + fwd.y * (dist as f32);
                let pz = if snap_opt.unwrap_or(true) {
                    let (gz, _) = ground_z_at(
                        res.world.as_deref(),
                        extras.terrain_state.as_deref(),
                        px,
                        py,
                        live_pos[2],
                    );
                    gz - root_sink
                } else {
                    live_pos[2]
                };
                pose.position = [px, py, pz];
            } else if snap_opt == Some(true) {
                let (gz, _) = ground_z_at(
                    res.world.as_deref(),
                    extras.terrain_state.as_deref(),
                    pose.position[0],
                    pose.position[1],
                    pose.position[2],
                );
                pose.position[2] = gz - root_sink;
            }

            if let Some(y) = v.get("yaw_deg").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                pose.yaw_rad = (y as f32).to_radians();
            }
            if let Some(p) = v.get("pitch_deg").and_then(|x| x.as_f64()).filter(|x| x.is_finite())
            {
                pose.pitch_rad = (p as f32).to_radians();
            }
            if let Some(r) = v.get("roll_deg").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                pose.roll_rad = (r as f32).to_radians();
            }
            if let Some(s) = v.get("scale").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                pose.scale = (s as f32).clamp(0.05, 25.0);
            }
            if let Some(vis) = v.get("visible").and_then(|b| b.as_bool()) {
                pose.visible = vis;
            }

            res.cache.live_slots.insert(slot_id.clone(), pose);
            queue.transform_only.push((
                slot_id.clone(),
                pose.position,
                pose.yaw_rad,
                pose.pitch_rad,
                pose.roll_rad,
                pose.scale,
                pose.visible,
            ));

            json_ok(serde_json::json!({
                "ok": true,
                "slot_id": slot_id,
                "position": pose.position,
                "yaw_deg": pose.yaw_rad.to_degrees(),
                "pitch_deg": pose.pitch_rad.to_degrees(),
                "roll_deg": pose.roll_rad.to_degrees(),
                "scale": pose.scale,
                "visible": pose.visible,
            }))
        }

        ("POST", "/api/paint") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let mod_id = v
                .get("mod_id")
                .and_then(|s| s.as_str())
                .unwrap_or(LIVE_LINK_MOD_ID)
                .to_string();
            let asset_path = v
                .get("asset_path")
                .and_then(|s| s.as_str())
                .unwrap_or("assets/live/live_tree.glb")
                .to_string();
            let climate = foliage.climate_state();
            let live_pos = cam_tf
                .map(|tf| {
                    let p = tf.translation();
                    [p.x, -p.z, p.y]
                })
                .unwrap_or(climate.player_pos);
            let fwd = cam_tf
                .map(|tf| {
                    let f = *tf.forward();
                    Vec3::new(f.x, -f.z, 0.0).normalize_or_zero()
                })
                .unwrap_or(Vec3::Y);
            let dist = v.get("distance_ahead").and_then(|x| x.as_f64()).unwrap_or(420.0) as f32;
            let (px, py, fallback_z) = if let Some(p) = v.get("position").and_then(parse_vec3_json) {
                (p[0], p[1], p[2])
            } else {
                (
                    live_pos[0] + fwd.x * dist,
                    live_pos[1] + fwd.y * dist,
                    live_pos[2],
                )
            };
            let snap = v
                .get("snap_to_terrain")
                .and_then(|b| b.as_bool())
                .unwrap_or(true);
            let root_sink = v.get("root_sink").and_then(|x| x.as_f64()).unwrap_or(6.0) as f32;
            let (pz, _nrm) = if snap {
                ground_z_at(
                    res.world.as_deref(),
                    extras.terrain_state.as_deref(),
                    px,
                    py,
                    fallback_z,
                )
            } else {
                (fallback_z, Vec3::Z)
            };
            let visible = v.get("visible").and_then(|b| b.as_bool()).unwrap_or(true);
            let group_id = v
                .get("group_id")
                .and_then(|s| s.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            let label = v
                .get("label")
                .and_then(|s| s.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from);
            let handle = foliage.studio_paint_instance(
                mod_id,
                PaintedInstanceSpec {
                    asset_path,
                    lod1_asset: v
                        .get("lod1_asset")
                        .and_then(|s| s.as_str())
                        .map(String::from),
                    lod2_asset: v
                        .get("lod2_asset")
                        .and_then(|s| s.as_str())
                        .map(String::from),
                    kind: FoliageKind::Tree,
                    worldspace: None,
                    position: [px, py, pz - root_sink],
                    yaw_rad: (v.get("yaw_deg").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32)
                        .to_radians(),
                    pitch_rad: (v.get("pitch_deg").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32)
                        .to_radians(),
                    roll_rad: (v.get("roll_deg").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32)
                        .to_radians(),
                    scale: v.get("scale").and_then(|x| x.as_f64()).unwrap_or(1.0) as f32,
                    base_height: v
                        .get("base_height")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(650.0) as f32,
                    wind: Some(WindProfileSpec::default()),
                    shader: v.get("shader").map(parse_shader_json),
                    alpha_cutoff: 0.42,
                    visible,
                    group_id: group_id.clone(),
                    label: label.clone(),
                },
            );
            json_ok(serde_json::json!({
                "ok": true,
                "handle": handle.to_string(),
                "position": [px, py, pz - root_sink],
                "visible": visible,
                "group_id": group_id,
                "label": label,
            }))
        }

        ("POST", "/api/move") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let handle = v.get("handle").and_then(parse_u64_id).unwrap_or(0);
            if handle == 0 {
                return json_err(400, "missing handle");
            }
            let snap = v
                .get("snap_to_terrain")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            let root_sink = v.get("root_sink").and_then(|x| x.as_f64()).unwrap_or(6.0) as f32;
            let world_ref = res.world.as_deref();
            let terrain_ref = extras.terrain_state.as_deref();
            let updated = foliage.studio_update_painted(handle, |spec| {
                if let Some(p) = v.get("position").and_then(parse_vec3_json) {
                    spec.position = p;
                }
                if let Some(x) = v.get("x").and_then(|x| x.as_f64()) {
                    spec.position[0] = x as f32;
                }
                if let Some(y) = v.get("y").and_then(|x| x.as_f64()) {
                    spec.position[1] = y as f32;
                }
                if let Some(z) = v.get("z").and_then(|x| x.as_f64()) {
                    spec.position[2] = z as f32;
                }
                if let Some(dx) = v.get("dx").and_then(|x| x.as_f64()) {
                    spec.position[0] += dx as f32;
                }
                if let Some(dy) = v.get("dy").and_then(|x| x.as_f64()) {
                    spec.position[1] += dy as f32;
                }
                if let Some(dz) = v.get("dz").and_then(|x| x.as_f64()) {
                    spec.position[2] += dz as f32;
                }
                if snap {
                    let (gz, _) = ground_z_at(
                        world_ref,
                        terrain_ref,
                        spec.position[0],
                        spec.position[1],
                        spec.position[2],
                    );
                    spec.position[2] = gz - root_sink;
                }
                if let Some(yaw) = v.get("yaw_deg").and_then(|x| x.as_f64()) {
                    spec.yaw_rad = (yaw as f32).to_radians();
                }
                if let Some(p) = v.get("pitch_deg").and_then(|x| x.as_f64()) {
                    spec.pitch_rad = (p as f32).to_radians();
                }
                if let Some(r) = v.get("roll_deg").and_then(|x| x.as_f64()) {
                    spec.roll_rad = (r as f32).to_radians();
                }
                if let Some(s) = v.get("scale").and_then(|x| x.as_f64()) {
                    spec.scale = (s as f32).clamp(0.05, 25.0);
                }
                if let Some(h) = v.get("base_height").and_then(|x| x.as_f64()) {
                    spec.base_height = (h as f32).clamp(16.0, 12000.0);
                }
                if let Some(ap) = v.get("asset_path").and_then(|s| s.as_str()) {
                    spec.asset_path = ap.to_string();
                }
                if let Some(l1) = v.get("lod1_asset").and_then(|s| s.as_str()) {
                    spec.lod1_asset = Some(l1.to_string());
                }
                if let Some(l2) = v.get("lod2_asset").and_then(|s| s.as_str()) {
                    spec.lod2_asset = Some(l2.to_string());
                }
                if let Some(vis) = v.get("visible").and_then(|b| b.as_bool()) {
                    spec.visible = vis;
                }
                if let Some(g) = v.get("group_id") {
                    if g.is_null() {
                        spec.group_id = None;
                    } else if let Some(s) = g.as_str() {
                        let trimmed = s.trim();
                        spec.group_id = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_string())
                        };
                    }
                }
                if let Some(l) = v.get("label") {
                    if l.is_null() {
                        spec.label = None;
                    } else if let Some(s) = l.as_str() {
                        let trimmed = s.trim();
                        spec.label = if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed.to_string())
                        };
                    }
                }
            });
            match updated {
                Some(entry) => json_ok(serde_json::json!({
                    "ok": true,
                    "handle": entry.handle.to_string(),
                    "position": entry.spec.position,
                    "yaw_deg": entry.spec.yaw_rad.to_degrees(),
                    "pitch_deg": entry.spec.pitch_rad.to_degrees(),
                    "roll_deg": entry.spec.roll_rad.to_degrees(),
                    "scale": entry.spec.scale,
                    "visible": entry.spec.visible,
                    "group_id": entry.spec.group_id,
                    "label": entry.spec.label,
                })),
                None => json_err(404, "painted handle not found"),
            }
        }

        ("POST", "/api/duplicate") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let handle = v.get("handle").and_then(parse_u64_id).unwrap_or(0);
            if handle == 0 {
                return json_err(400, "missing handle");
            }
            let has_offset =
                v.get("dx").is_some() || v.get("dy").is_some() || v.get("dz").is_some();
            let dx = v
                .get("dx")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32)
                .unwrap_or(if has_offset { 0.0 } else { 120.0 });
            let dy = v
                .get("dy")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32)
                .unwrap_or(0.0);
            let dz = v
                .get("dz")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32)
                .unwrap_or(0.0);
            let Some(mut entry) = foliage.studio_duplicate_painted(handle, [dx, dy, dz]) else {
                return json_err(404, "painted handle not found");
            };
            let snap = v
                .get("snap_to_terrain")
                .and_then(|b| b.as_bool())
                .unwrap_or(v.get("dz").is_none());
            if snap {
                let root_sink = v.get("root_sink").and_then(|x| x.as_f64()).unwrap_or(6.0) as f32;
                let (gz, _) = ground_z_at(
                    res.world.as_deref(),
                    extras.terrain_state.as_deref(),
                    entry.spec.position[0],
                    entry.spec.position[1],
                    entry.spec.position[2],
                );
                let snapped_z = gz - root_sink;
                if let Some(updated) = foliage.studio_update_painted(entry.handle, |spec| {
                    spec.position[2] = snapped_z;
                }) {
                    entry = updated;
                }
            }
            json_ok(serde_json::json!({
                "ok": true,
                "handle": entry.handle.to_string(),
                "mod_id": entry.mod_id,
                "asset_path": entry.spec.asset_path,
                "position": entry.spec.position,
                "yaw_deg": entry.spec.yaw_rad.to_degrees(),
                "pitch_deg": entry.spec.pitch_rad.to_degrees(),
                "roll_deg": entry.spec.roll_rad.to_degrees(),
                "scale": entry.spec.scale,
                "base_height": entry.spec.base_height,
                "visible": entry.spec.visible,
                "group_id": entry.spec.group_id,
                "label": entry.spec.label,
            }))
        }

        ("POST", "/api/delete") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let handle = v.get("handle").and_then(parse_u64_id).unwrap_or(0);
            let removed = foliage.studio_remove_painted(handle)
                || foliage.studio_remove_scatter_zone(handle)
                || foliage.studio_remove_rule(handle)
                || foliage.studio_remove_wind_zone(handle);
            json_ok(serde_json::json!({ "ok": removed }))
        }

        ("POST", "/api/wind-zone") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let name = v
                .get("name")
                .and_then(|s| s.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Wind Zone")
                .to_string();
            let kind = v
                .get("kind")
                .and_then(|s| s.as_str())
                .map(parse_wind_zone_kind)
                .unwrap_or(WindZoneKind::Directional);
            let height_offset = v
                .get("height_offset")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32)
                .unwrap_or(140.0);
            let position = if let Some(mut p) = v.get("position").and_then(parse_vec3_json) {
                if v.get("snap_to_terrain").and_then(|b| b.as_bool()) == Some(true) {
                    let (gz, _) = ground_z_at(
                        res.world.as_deref(),
                        extras.terrain_state.as_deref(),
                        p[0],
                        p[1],
                        p[2],
                    );
                    p[2] = gz + height_offset;
                }
                p
            } else {
                let dist = v
                    .get("distance_ahead")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                    .map(|x| x as f32)
                    .unwrap_or(380.0);
                let snap = v
                    .get("snap_to_terrain")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(true);
                camera_ahead_game_pos(
                    cam_tf,
                    Some(foliage),
                    res.world.as_deref(),
                    extras.terrain_state.as_deref(),
                    dist,
                    height_offset,
                    snap,
                )
            };
            let radius = v
                .get("radius")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(50.0, 25_000.0))
                .unwrap_or(1400.0);
            let direction_deg = v
                .get("direction_deg")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).rem_euclid(360.0))
                .unwrap_or(0.0);
            let strength = v
                .get("strength")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.0, 10.0))
                .unwrap_or(1.5);
            let turbulence = v
                .get("turbulence")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| (x as f32).clamp(0.0, 5.0))
                .unwrap_or(0.5);
            let enabled = v.get("enabled").and_then(|b| b.as_bool()).unwrap_or(true);

            let spec = WindZoneSpec {
                name,
                kind,
                position,
                radius,
                direction_deg,
                strength,
                turbulence,
                enabled,
            };
            let handle = foliage.studio_add_wind_zone(spec.clone());
            json_ok(serde_json::json!({
                "ok": true,
                "handle": handle.to_string(),
                "wind_zone": serialize_wind_zone(&WindZoneEntry { handle, spec }),
            }))
        }

        ("POST", "/api/wind-zone-move") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let handle = v.get("handle").and_then(parse_u64_id).unwrap_or(0);
            if handle == 0 {
                return json_err(400, "missing handle");
            }
            let world_ref = res.world.as_deref();
            let terrain_ref = extras.terrain_state.as_deref();
            let snap = v
                .get("snap_to_terrain")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            let height_offset = v
                .get("height_offset")
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .map(|x| x as f32)
                .unwrap_or(140.0);
            let mut snapshot: Option<WindZoneSpec> = None;
            let updated = foliage.studio_update_wind_zone(handle, |spec| {
                if let Some(p) = v.get("position").and_then(parse_vec3_json) {
                    spec.position = p;
                }
                if let Some(x) = v.get("x").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[0] = x as f32;
                }
                if let Some(y) = v.get("y").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[1] = y as f32;
                }
                if let Some(z) = v.get("z").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[2] = z as f32;
                }
                if let Some(dx) = v.get("dx").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[0] += dx as f32;
                }
                if let Some(dy) = v.get("dy").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[1] += dy as f32;
                }
                if let Some(dz) = v.get("dz").and_then(|x| x.as_f64()).filter(|x| x.is_finite()) {
                    spec.position[2] += dz as f32;
                }
                if snap {
                    let (gz, _) = ground_z_at(
                        world_ref,
                        terrain_ref,
                        spec.position[0],
                        spec.position[1],
                        spec.position[2],
                    );
                    spec.position[2] = gz + height_offset;
                }
                if let Some(k) = v.get("kind").and_then(|s| s.as_str()) {
                    spec.kind = parse_wind_zone_kind(k);
                }
                if let Some(r) = v
                    .get("radius")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.radius = (r as f32).clamp(50.0, 25_000.0);
                }
                if let Some(d) = v
                    .get("direction_deg")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.direction_deg = (d as f32).rem_euclid(360.0);
                }
                if let Some(s) = v
                    .get("strength")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.strength = (s as f32).clamp(0.0, 10.0);
                }
                if let Some(t) = v
                    .get("turbulence")
                    .and_then(|x| x.as_f64())
                    .filter(|x| x.is_finite())
                {
                    spec.turbulence = (t as f32).clamp(0.0, 5.0);
                }
                if let Some(en) = v.get("enabled").and_then(|b| b.as_bool()) {
                    spec.enabled = en;
                }
                if let Some(name) = v.get("name").and_then(|s| s.as_str()).map(str::trim) {
                    if !name.is_empty() {
                        spec.name = name.to_string();
                    }
                }
                snapshot = Some(spec.clone());
            });
            if updated {
                let wz = snapshot.map(|spec| serialize_wind_zone(&WindZoneEntry { handle, spec }));
                json_ok(serde_json::json!({
                    "ok": true,
                    "handle": handle.to_string(),
                    "wind_zone": wz,
                }))
            } else {
                json_err(404, "wind zone handle not found")
            }
        }

        ("POST", "/api/wind-zone-delete") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let handle = v.get("handle").and_then(parse_u64_id).unwrap_or(0);
            if handle == 0 {
                return json_err(400, "missing handle");
            }
            let removed = foliage.studio_remove_wind_zone(handle);
            json_ok(serde_json::json!({
                "ok": removed,
                "handle": handle.to_string(),
            }))
        }

        ("POST", "/api/scatter-zone") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let climate = foliage.climate_state();
            let mod_id = v
                .get("mod_id")
                .and_then(|s| s.as_str())
                .unwrap_or(LIVE_LINK_MOD_ID)
                .to_string();
            let asset = v
                .get("asset_path")
                .and_then(|s| s.as_str())
                .unwrap_or("assets/live/live_tree.glb")
                .to_string();
            let exclude = v.get("exclude").and_then(|b| b.as_bool()).unwrap_or(false);
            let radius = v.get("radius").and_then(|x| x.as_f64()).unwrap_or(2800.0) as f32;
            let center = v.get("center").and_then(parse_vec2_json).unwrap_or_else(|| {
                cam_tf
                    .map(|tf| {
                        let p = tf.translation();
                        [p.x, -p.z]
                    })
                    .unwrap_or([climate.player_pos[0], climate.player_pos[1]])
            });
            let handle = foliage.studio_add_scatter_zone(
                mod_id,
                ScatterZoneSpec {
                    name: v
                        .get("name")
                        .and_then(|s| s.as_str())
                        .unwrap_or("Live Link Grove")
                        .to_string(),
                    kind: FoliageKind::Tree,
                    worldspace: None,
                    shape: ZoneShapeSpec::Circle {
                        cx: center[0],
                        cy: center[1],
                        radius,
                    },
                    exclude,
                    elevation_min: v
                        .get("elevation_min")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(-8000.0) as f32,
                    elevation_max: v
                        .get("elevation_max")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(24000.0) as f32,
                    slope_min_deg: 0.0,
                    slope_max_deg: v
                        .get("slope_max_deg")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(40.0) as f32,
                    density_per_cell: v
                        .get("density_per_cell")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(18) as u32,
                    min_spacing: v
                        .get("min_spacing")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(260.0) as f32,
                    seed: v.get("seed").and_then(|x| x.as_u64()).unwrap_or(1337) as u32,
                    variants: if exclude { vec![] } else { vec![asset] },
                    lod1_variants: v
                        .get("lod1_asset")
                        .and_then(|s| s.as_str())
                        .map(|s| vec![s.to_string()])
                        .unwrap_or_default(),
                    lod1_distance: 3400.0,
                    lod2_variants: v
                        .get("lod2_asset")
                        .and_then(|s| s.as_str())
                        .map(|s| vec![s.to_string()])
                        .unwrap_or_default(),
                    lod2_distance: 6800.0,
                    base_height: v
                        .get("base_height")
                        .and_then(|x| x.as_f64())
                        .unwrap_or(650.0) as f32,
                    scale: 1.0,
                    z_offset: -4.0,
                    wind: Some(WindProfileSpec::default()),
                    variation: Some(VariationProfileSpec {
                        scale_min: 0.85,
                        scale_max: 1.2,
                        tilt_max_deg: 3.5,
                        random_yaw: true,
                        hue_jitter: 0.0,
                        value_jitter: 0.0,
                    }),
                    shader: v.get("shader").map(parse_shader_json),
                    site: Some(SiteProfileSpec {
                        root_depth_sink: 6.0,
                        slope_align: 0.12,
                        collider_radius_scale: 0.0,
                    }),
                    alpha_cutoff: 0.42,
                    priority: 20,
                },
            );
            json_ok(serde_json::json!({ "ok": true, "handle": handle.to_string() }))
        }

        ("POST", "/api/tuning") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let mut t: FoliageTuningSpec = foliage.tuning();
            if let Some(x) = v.get("wind_strength_mult").and_then(|x| x.as_f64()) {
                t.wind_strength_mult = x as f32;
            }
            if let Some(x) = v.get("wind_speed_mult").and_then(|x| x.as_f64()) {
                t.wind_speed_mult = x as f32;
            }
            if let Some(x) = v.get("gust_mult").and_then(|x| x.as_f64()) {
                t.gust_mult = x as f32;
            }
            if let Some(x) = v.get("lod_distance_mult").and_then(|x| x.as_f64()) {
                t.lod_distance_mult = x as f32;
            }
            if let Some(x) = v.get("grass_height_mult").and_then(|x| x.as_f64()) {
                t.grass_height_mult = x as f32;
            }
            if let Some(x) = v.get("snow_override").and_then(|x| x.as_f64()) {
                t.snow_override = x as f32;
            }
            if let Some(x) = v.get("frost_override").and_then(|x| x.as_f64()) {
                t.frost_override = x as f32;
            }
            if let Some(x) = v.get("wetness_override").and_then(|x| x.as_f64()) {
                t.wetness_override = x as f32;
            }
            if let Some(x) = v.get("autumn_shift").and_then(|x| x.as_f64()) {
                t.autumn_shift = x as f32;
            }
            if let Some(sh) = v.get("shader_override") {
                if sh.is_null() {
                    t.shader_override = None;
                } else {
                    t.shader_override = Some(parse_shader_json(sh));
                }
            }
            foliage.set_tuning(t.clone());
            if let Some(s) = res.studio.as_deref_mut() {
                s.tuning = t;
            }
            json_ok(serde_json::json!({ "ok": true }))
        }

        ("POST", "/api/brush-select") => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&req.body) else {
                return json_err(400, "invalid JSON");
            };
            let Some(s) = res.studio.as_deref_mut() else {
                return json_err(503, "FoliageStudioState unavailable");
            };
            let asset_path = v
                .get("asset_path")
                .and_then(|x| x.as_str())
                .unwrap_or("assets/live/live_tree.glb")
                .to_string();
            let label = v
                .get("label")
                .and_then(|x| x.as_str())
                .unwrap_or("Live Link Sculpt")
                .to_string();
            let height = v
                .get("base_height")
                .and_then(|x| x.as_f64())
                .unwrap_or(650.0) as f32;
            let entry = DiscoveredAsset {
                mod_id: LIVE_LINK_MOD_ID.into(),
                label,
                category: AssetCategoryFilter::Trees,
                kind: FoliageKind::Tree,
                asset_path,
                lod1_path: v
                    .get("lod1_asset")
                    .and_then(|x| x.as_str())
                    .map(String::from),
                lod2_path: v
                    .get("lod2_asset")
                    .and_then(|x| x.as_str())
                    .map(String::from),
                default_height: height,
            };
            s.assets.insert(0, entry);
            s.selected_idx = Some(0);
            s.base_height = height;
            s.brush_mode = BrushMode::PaintSingle;
            s.status_banner = Some("Loaded live sculpt into active [B] Brush!".into());
            json_ok(serde_json::json!({ "ok": true, "brush": "PaintSingle" }))
        }

        _ => json_err(404, "unknown live link route"),
    }
}

/// Applies the live external editor camera pose cleanly after `fly` and
/// `PlaySet::Physics`, cooperating with `nvf_play::free_cam::FreeCam` so the
/// player camera never snaps back while active and restores cleanly on exit.
fn drive_editor_camera(
    mut editor: ResMut<EditorCameraState>,
    mut free_cam: Option<ResMut<nvf_play::free_cam::FreeCam>>,
    mut player_control: Option<ResMut<nvf_play::control::PlayerControl>>,
    mut cam: Query<(&mut Transform, &mut crate::fly::FlyCam, &mut Projection), crate::fly::WorldCamera>,
) {
    let Ok((mut tf, mut fly, mut proj)) = cam.single_mut() else {
        return;
    };

    if editor.active {
        let pos_b = Vec3::new(editor.position[0], editor.position[2], -editor.position[1]);
        let rot = Quat::from_euler(EulerRot::YXZ, editor.yaw, editor.pitch, 0.0);
        tf.translation = pos_b;
        tf.rotation = rot;
        fly.yaw = editor.yaw;
        fly.pitch = editor.pitch;

        if let Some(ctrl) = player_control.as_deref_mut().filter(|_| !editor.was_active) {
            editor.saved_pov = Some(ctrl.pov);
            ctrl.pov = nvf_play::control::Pov::Third;
        }
        if let Some(fc) = free_cam.as_deref_mut() {
            fc.on = true;
            fc.scripted = true;
            fc.mode = if editor.sim_paused { 1 } else { 0 };
            fc.pos = pos_b;
            fc.yaw = editor.yaw;
            fc.pitch = editor.pitch;
        }
        editor.was_active = true;
    } else if editor.was_active {
        if let Some(fc) = free_cam.as_deref_mut() {
            fc.on = false;
            fc.active = false;
            fc.scripted = false;
            fc.mode = 0;
        }
        if let (Some(ctrl), Some(prev_pov)) = (player_control.as_deref_mut(), editor.saved_pov.take())
        {
            ctrl.pov = prev_pov;
        }
        editor.was_active = false;
    }

    if let Projection::Perspective(ref mut p) = *proj {
        if let Some(fov_deg) = editor.fov_deg {
            if editor.saved_fov_rad.is_none() {
                editor.saved_fov_rad = Some(p.fov);
            }
            p.fov = fov_deg.to_radians();
        } else if let Some(orig) = editor.saved_fov_rad.take() {
            p.fov = orig;
        }
    }
}

fn live_light_transform(spec: &LiveLightSpec) -> Transform {
    let pos_b = crate::world::game_to_bevy().transform_point(Vec3::from_array(spec.position));
    let rot = nvf_play::space::look_rotation(
        spec.yaw_deg.to_radians(),
        spec.pitch_deg.clamp(-89.9, 89.9).to_radians(),
    );
    Transform {
        translation: pos_b,
        rotation: rot,
        scale: Vec3::ONE,
    }
}

fn live_light_color(rgb: [f32; 3]) -> Color {
    let c = [
        rgb[0].clamp(0.0, 1.0),
        rgb[1].clamp(0.0, 1.0),
        rgb[2].clamp(0.0, 1.0),
    ];
    if nvf_assets::authored::physical_pbr() {
        Color::srgb(c[0], c[1], c[2])
    } else {
        crate::lights::display_color(c)
    }
}

fn build_point_light(spec: &LiveLightSpec) -> PointLight {
    PointLight {
        color: live_light_color(spec.color),
        intensity: crate::lights::lumens(spec.intensity.max(0.0), crate::sky::light_unit()),
        range: spec.range.clamp(10.0, 50_000.0),
        shadow_maps_enabled: spec.shadows,
        shadow_map_near_z: LIVE_LIGHT_SHADOW_NEAR,
        shadow_depth_bias: PointLight::DEFAULT_SHADOW_DEPTH_BIAS * GAME_UNITS_PER_METRE,
        ..default()
    }
}

fn build_spot_light(spec: &LiveLightSpec) -> SpotLight {
    let outer = (spec.angle_deg * 0.5).clamp(1.0, 85.0).to_radians();
    let inner = (outer * (1.0 - spec.penumbra.clamp(0.0, 0.99))).clamp(0.0, outer);
    SpotLight {
        color: live_light_color(spec.color),
        intensity: crate::lights::lumens(spec.intensity.max(0.0), crate::sky::light_unit()),
        range: spec.range.clamp(10.0, 50_000.0),
        outer_angle: outer,
        inner_angle: inner,
        shadow_maps_enabled: spec.shadows,
        shadow_map_near_z: LIVE_LIGHT_SHADOW_NEAR,
        shadow_depth_bias: SpotLight::DEFAULT_SHADOW_DEPTH_BIAS * GAME_UNITS_PER_METRE,
        ..default()
    }
}

fn build_directional_light(spec: &LiveLightSpec) -> DirectionalLight {
    DirectionalLight {
        color: live_light_color(spec.color),
        illuminance: std::f32::consts::PI * crate::sky::light_unit() * spec.intensity.max(0.0),
        shadow_maps_enabled: spec.shadows,
        shadow_depth_bias: crate::sky::SUN_DEPTH_BIAS,
        ..default()
    }
}

/// Synchronizes `LiveLightRegistry` entries to Bevy `PointLight`, `SpotLight`,
/// and `DirectionalLight` entities in-place with zero flicker.
#[allow(clippy::type_complexity)]
fn sync_live_lights(
    mut commands: Commands,
    mut registry: ResMut<LiveLightRegistry>,
    sky: Option<Res<crate::sky::SkyState>>,
    shadow_map: Option<Res<bevy::light::DirectionalLightShadowMap>>,
    mut drawn: Query<(
        Entity,
        &LiveLightEntity,
        &mut Transform,
        &mut Visibility,
        Option<&mut PointLight>,
        Option<&mut SpotLight>,
        Option<&mut DirectionalLight>,
    )>,
) {
    if !registry.dirty {
        return;
    }
    registry.dirty = false;

    let mut seen: HashSet<u64> = HashSet::with_capacity(registry.lights.len());
    for (entity, meta, mut tf, mut vis, pl, sl, dl) in &mut drawn {
        let Some(spec) = registry.lights.get(&meta.handle) else {
            commands.entity(entity).despawn();
            continue;
        };
        if spec.kind != meta.kind {
            commands.entity(entity).despawn();
            continue;
        }
        seen.insert(meta.handle);

        let want_tf = live_light_transform(spec);
        if *tf != want_tf {
            *tf = want_tf;
        }
        let want_vis = if spec.visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        vis.set_if_neq(want_vis);

        if let Some(mut p) = pl {
            let want = build_point_light(spec);
            if p.color != want.color
                || p.intensity != want.intensity
                || p.range != want.range
                || p.shadow_maps_enabled != want.shadow_maps_enabled
            {
                *p = want;
            }
        }
        if let Some(mut s) = sl {
            let want = build_spot_light(spec);
            if s.color != want.color
                || s.intensity != want.intensity
                || s.range != want.range
                || s.outer_angle != want.outer_angle
                || s.inner_angle != want.inner_angle
                || s.shadow_maps_enabled != want.shadow_maps_enabled
            {
                *s = want;
            }
        }
        if let Some(mut d) = dl {
            let want = build_directional_light(spec);
            if d.color != want.color
                || d.illuminance != want.illuminance
                || d.shadow_maps_enabled != want.shadow_maps_enabled
            {
                *d = want;
            }
        }
    }

    let side = crate::sky::map_side(shadow_map.as_deref());
    let (shadow_dist, shadow_reach, shadow_layout) = sky
        .as_deref()
        .map(|s| (s.shadow_distance.max(2000.0), s.shadow_reach, s.shadow_layout))
        .unwrap_or((
            crate::sky::DEFAULT_SHADOW_DISTANCE,
            1.0,
            crate::sky::CascadeLayout::Performance,
        ));

    for spec in registry.lights.values() {
        if seen.contains(&spec.handle) {
            continue;
        }
        let tf = live_light_transform(spec);
        let vis = if spec.visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        let layers =
            RenderLayers::from_layers(&[0, crate::sky::SHADOW_LAYER, crate::sky::BODY_LAYER]);
        let mut e = commands.spawn((
            Name::new(format!("LiveLight: {}", spec.name)),
            LiveLightEntity {
                handle: spec.handle,
                kind: spec.kind,
            },
            tf,
            vis,
            layers,
            crate::place_layers::SlotAware,
        ));
        match spec.kind {
            LiveLightKind::Point => {
                e.insert(build_point_light(spec));
            }
            LiveLightKind::Spot => {
                e.insert(build_spot_light(spec));
            }
            LiveLightKind::Directional => {
                e.insert((
                    build_directional_light(spec),
                    crate::sky::shadow_cascades(shadow_dist, shadow_reach, shadow_layout, side),
                ));
            }
        }
    }
}

/// Applies live sun/sky lighting overrides and shadow toggles right after
/// `codemod_weather::sync_and_fold` and right before `sky::update_sky`.
#[allow(clippy::type_complexity)]
fn apply_live_env_pre_sky(
    mut commands: Commands,
    mut env: ResMut<LiveEnvOverrides>,
    mut sky: Option<ResMut<crate::sky::SkyState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut suns: Query<(Entity, &mut DirectionalLight), With<crate::sky::Sun>>,
    shadow_map: Option<Res<bevy::light::DirectionalLightShadowMap>>,
    mut last_sky: Local<Option<(Option<[f32; 3]>, Option<f32>, Option<f32>)>>,
) {
    let Some(sky) = sky.as_deref_mut() else {
        return;
    };

    if let Some(pinned) = env.pinned_hour {
        sky.clock_running = false;
        if (sky.hour - pinned).abs() > 1e-4 || (sky.sun_light_hour() - pinned).abs() > 1e-4 {
            sky.set_hour(pinned, true);
        }
        if let Some(sim) = sim.as_deref_mut() {
            if let Some((id, _)) = sim.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR) {
                if sim
                    .world
                    .global(id)
                    .ok()
                    .is_some_and(|g| (g - pinned).abs() > 1e-4)
                {
                    let _ = sim.world.set_global(id, pinned);
                }
            }
        }
    }

    if let Some(on) = env.pending_shadows.take() {
        sky.shadows = on;
        let eff_on = crate::sky::casts_sun_shadows(on, sky.shadow_distance);
        let side = crate::sky::map_side(shadow_map.as_deref());
        for (entity, mut light) in &mut suns {
            light.shadow_maps_enabled = eff_on;
            if eff_on {
                commands.entity(entity).insert(crate::sky::shadow_cascades(
                    sky.shadow_distance,
                    sky.shadow_reach,
                    sky.shadow_layout,
                    side,
                ));
            }
        }
        sky.refresh();
    }

    if env.has_sun_or_sky() {
        let sun_dir_game = if env.sun_azimuth_deg.is_some() || env.sun_elevation_deg.is_some() {
            let az = env
                .sun_azimuth_deg
                .unwrap_or_else(|| sky.sun_heading())
                .to_radians();
            let el = env
                .sun_elevation_deg
                .unwrap_or_else(|| sky.sun_elevation())
                .clamp(-85.0, 89.5)
                .to_radians();
            let (sin_az, cos_az) = az.sin_cos();
            let (sin_el, cos_el) = el.sin_cos();
            Some([sin_az * cos_el, cos_az * cos_el, sin_el])
        } else {
            None
        };
        let desired = (sun_dir_game, env.sun_intensity, env.sky_intensity);
        let ov = sky
            .codemod_override
            .get_or_insert_with(|| Box::new(crate::codemod_weather::CodemodSkyOverride::default()));
        if let Some(dir) = sun_dir_game {
            ov.sun_direction_game = Some(dir);
        }
        if let Some(si) = env.sun_intensity {
            ov.directional_intensity = Some(si);
        }
        if let Some(ai) = env.sky_intensity {
            ov.ambient_intensity = Some(ai);
        }
        if *last_sky != Some(desired) {
            sky.refresh();
            *last_sky = Some(desired);
        }
        env.had_sky_override = true;
    } else if env.had_sky_override {
        env.had_sky_override = false;
        *last_sky = None;
        sky.refresh();
    }
}

/// Applies live exposure EV overrides right after `tone_presets::apply_preset`
/// and cleanly restores the camera's baseline exposure when cleared.
fn apply_live_env_post(
    mut env: ResMut<LiveEnvOverrides>,
    mut cams: Query<&mut ColorGrading, crate::fly::WorldCamera>,
) {
    if let Some(ev) = env.exposure_ev {
        for mut grading in &mut cams {
            if env.saved_exposure.is_none() {
                env.saved_exposure = Some(grading.global.exposure);
            }
            grading.global.exposure = ev;
        }
    } else if let Some(orig) = env.saved_exposure.take() {
        for mut grading in &mut cams {
            grading.global.exposure = orig;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ids_handles_decimal_and_hex() {
        assert_eq!(parse_u32_id(&serde_json::json!(42)), Some(42));
        assert_eq!(parse_u32_id(&serde_json::json!("0x00022F35")), Some(0x0002_2F35));
        assert_eq!(parse_u64_id(&serde_json::json!("9223372036854775809")), Some(9_223_372_036_854_775_809));
    }

    #[test]
    fn area_bounds_parses_circle_and_region() {
        let c = parse_area_bounds_json(
            &serde_json::json!({"area_radius": 1500.0, "area_center": [100.0, -250.0]}),
            [0.0, 0.0],
        );
        assert_eq!(
            c,
            Some(AreaBoundsSpec::Circle {
                center_x: 100.0,
                center_y: -250.0,
                radius: 1500.0,
            })
        );
        let r = parse_area_bounds_json(
            &serde_json::json!({"area_region": "SampleRegion"}),
            [0.0, 0.0],
        );
        assert_eq!(
            r,
            Some(AreaBoundsSpec::Region {
                name: "SampleRegion".into(),
            })
        );
        assert_eq!(parse_area_bounds_json(&serde_json::json!({}), [0.0, 0.0]), None);
    }

    #[test]
    fn ray_hits_foliage_proxy_trunk_and_canopy() {
        let hit = ray_hit_foliage_proxy(
            Vec3::new(0.0, -500.0, 120.0),
            Vec3::Y,
            Vec3::new(0.0, 0.0, 0.0),
            120.0,
            600.0,
            5000.0,
        );
        assert!(hit.is_some());
        let (t, _) = hit.unwrap();
        assert!(t > 400.0 && t < 500.0);

        let miss = ray_hit_foliage_proxy(
            Vec3::new(1000.0, -500.0, 120.0),
            Vec3::Y,
            Vec3::ZERO,
            120.0,
            600.0,
            5000.0,
        );
        assert!(miss.is_none());
    }

    #[test]
    fn binary_live_mesh_packet_roundtrip_and_truncation_check() {
        let meta = serde_json::json!({
            "slot_id": "active_sculpt",
            "parts": [{
                "name": "bark",
                "is_leaf": false,
                "verts": 3,
                "indices": 3,
                "has_wind": true,
                "albedo_hash": "123456789",
                "albedo_w": 1,
                "albedo_h": 1,
                "normal_hash": "0",
                "normal_w": 0,
                "normal_h": 0,
                "roughness": 0.85,
                "alpha_cutoff": 0.42
            }]
        })
        .to_string();
        let mut buf = Vec::new();
        buf.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        buf.extend_from_slice(meta.as_bytes());
        // 3 positions
        for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for c in p {
                buf.extend_from_slice(&c.to_le_bytes());
            }
        }
        // 3 normals
        for _ in 0..3 {
            for c in [0.0f32, 0.0, 1.0] {
                buf.extend_from_slice(&c.to_le_bytes());
            }
        }
        // 3 uvs
        for _ in 0..3 {
            for c in [0.5f32, 0.5] {
                buf.extend_from_slice(&c.to_le_bytes());
            }
        }
        // 3 colors
        for _ in 0..3 {
            for c in [1.0f32, 1.0, 1.0, 1.0] {
                buf.extend_from_slice(&c.to_le_bytes());
            }
        }
        // 3 wind u8x4
        for _ in 0..3 {
            buf.extend_from_slice(&[10, 20, 30, 40]);
        }
        // 3 indices
        for idx in [0u32, 1, 2] {
            buf.extend_from_slice(&idx.to_le_bytes());
        }
        // 1x1 albedo RGBA
        buf.extend_from_slice(&[200, 150, 100, 255]);

        let (parsed_meta, parts) = parse_live_mesh_packet(&buf).unwrap();
        assert_eq!(parsed_meta["slot_id"], "active_sculpt");
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].positions.len(), 3);
        assert_eq!(parts[0].wind, vec![[10, 20, 30, 40]; 3]);
        assert_eq!(parts[0].indices, vec![0, 1, 2]);
        assert_eq!(parts[0].albedo_hash, 123_456_789);
        assert_eq!(parts[0].albedo_rgba, Some((1, 1, vec![200, 150, 100, 255])));
        assert_eq!(parts[0].normal_rgba, None);

        // Truncated packet must fail cleanly without panicking.
        assert!(parse_live_mesh_packet(&buf[..buf.len() - 2]).is_err());
    }

    #[test]
    fn parse_rgb_json_accepts_arrays_and_hex() {
        assert_eq!(
            parse_rgb_json(&serde_json::json!([1.0, 0.5, 0.0])),
            Some([1.0, 0.5, 0.0])
        );
        let hex6 = parse_rgb_json(&serde_json::json!("#ff8000")).unwrap();
        assert!((hex6[0] - 1.0).abs() < 1e-3);
        assert!((hex6[1] - 128.0 / 255.0).abs() < 1e-3);
        assert!(hex6[2].abs() < 1e-3);
        let hex3 = parse_rgb_json(&serde_json::json!("#0f0")).unwrap();
        assert!(hex3[0].abs() < 1e-3 && (hex3[1] - 1.0).abs() < 1e-3 && hex3[2].abs() < 1e-3);
        assert_eq!(parse_rgb_json(&serde_json::json!("not-a-color")), None);
    }

    #[test]
    fn ray_hit_sphere_and_live_light_registry_work() {
        let hit = ray_hit_sphere(
            Vec3::new(0.0, -300.0, 0.0),
            Vec3::Y,
            Vec3::ZERO,
            HELPER_SPHERE_RADIUS,
            5000.0,
        );
        assert!(hit.is_some());
        let (t, _) = hit.unwrap();
        assert!((t - 250.0).abs() < 1e-3);

        let mut reg = LiveLightRegistry::default();
        let added = reg.add(LiveLightSpec {
            handle: 0,
            name: String::new(),
            kind: LiveLightKind::Spot,
            position: [10.0, 20.0, 30.0],
            yaw_deg: 90.0,
            pitch_deg: -45.0,
            color: [1.0, 0.9, 0.8],
            intensity: 2.0,
            range: 900.0,
            angle_deg: 60.0,
            penumbra: 0.25,
            shadows: true,
            visible: true,
        });
        assert_eq!(added.handle, 1);
        assert_eq!(added.name, "Spot Light 1");
        let tf = live_light_transform(&added);
        assert!((tf.translation - Vec3::new(10.0, 30.0, -20.0)).length() < 1e-3);
        assert!(reg.update(1, |s| s.visible = false).is_some());
        assert!(reg.remove(1));
        assert!(!reg.remove(1));
    }
}
