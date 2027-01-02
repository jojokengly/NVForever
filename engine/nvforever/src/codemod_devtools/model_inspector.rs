//! F8 Model Inspector & Point Editor (`Code Mods 0.5`).
//!
//! Reads live scene models through `nvf_codemods::codemod_p3c::Phase3cBridge::scene()`
//! (`fnv_codemod::phase5::Scene`), supports cursor/tap ray picking against
//! world-space `Model::raycast`, converts picked poses/normals into the native
//! NIF model-local frame (`Scene::model_point` / `Scene::model_direction`), drives
//! live attachment previews (`Scene::preview`), exports/imports Luau
//! `scene.define(...)` and snake_case JSON snippets, and integrates with Forge Studio.

use super::{CodemodDevToolsState, DevToolsTab};
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use bevy_egui::egui;
use nvf_codemods::codemod_p2a::fnv_codemod::phase5::{self, Attachment, Model, Node, Scene};
use nvf_codemods::codemod_p3c::Phase3cBridge;
use nvf_play::space::{to_bevy, to_game};
use nvf_play::PlayerCamera;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const DEFAULT_INSPECT_REF: u32 = 0x14;
const DEFAULT_SOCKET_NAME: &str = "optic";
const MAX_RAYCAST_DIST: f32 = 2048.0;
const STEP_PRESETS: [f32; 6] = [0.01, 0.05, 0.1, 0.5, 1.0, 5.0];
const RADIUS_PRESETS: [f32; 4] = [0.5, 1.0, 2.0, 4.0];
const SOCKET_PRESETS: [&str; 5] = ["optic", "sight", "muzzle", "laser", "grip"];

/// Snake-case 3D vector matching `schemas/codemod/wit-v05/world.wit` (`record vector`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vec3Data {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3Data {
    pub fn from_array(v: [f32; 3]) -> Self {
        Self {
            x: v[0],
            y: v[1],
            z: v[2],
        }
    }

    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

/// Exportable/importable `0.5` model socket definition (`scene.define(asset, socket)`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SocketDefinition {
    pub asset: String,
    pub name: String,
    pub pos: Vec3Data,
    pub forward: Vec3Data,
    pub up: Vec3Data,
    pub radius: f32,
}

impl SocketDefinition {
    /// Constructs a socket definition after validating the normalized asset key,
    /// socket name, and numeric bounds via [`phase5::Attachment::validate`].
    pub fn new(asset: &str, name: &str, attachment: Attachment) -> Result<Self, String> {
        let normalized_asset = normalize_relative_asset(asset);
        let (_, normalized_name) = phase5::key(&normalized_asset, name)?;
        attachment.validate()?;
        Ok(Self {
            asset: normalized_asset,
            name: normalized_name,
            pos: Vec3Data::from_array(attachment.pos),
            forward: Vec3Data::from_array(attachment.forward),
            up: Vec3Data::from_array(attachment.up),
            radius: attachment.radius,
        })
    }

    /// Validates this socket definition against `phase5` rules and returns the
    /// corresponding [`Attachment`].
    pub fn to_attachment(&self) -> Result<Attachment, String> {
        let _ = phase5::key(&self.asset, &self.name)?;
        let att = Attachment {
            pos: self.pos.to_array(),
            forward: self.forward.to_array(),
            up: self.up.to_array(),
            radius: self.radius,
        };
        att.validate()?;
        Ok(att)
    }

    /// Returns the normalized `(asset, name)` key tuple for deduplication.
    pub fn normalized_key(&self) -> Result<(String, String), String> {
        phase5::key(&self.asset, &self.name)
    }

    /// Formats a clipboard-ready Luau `scene.define(...)` call.
    pub fn to_luau(&self) -> String {
        format!(
            "scene.define({},{{name={},pos={{x={},y={},z={}}},forward={{x={},y={},z={}}},up={{x={},y={},z={}}},radius={}}})",
            luau_literal(&self.asset),
            luau_literal(&self.name),
            fmt_f32(self.pos.x),
            fmt_f32(self.pos.y),
            fmt_f32(self.pos.z),
            fmt_f32(self.forward.x),
            fmt_f32(self.forward.y),
            fmt_f32(self.forward.z),
            fmt_f32(self.up.x),
            fmt_f32(self.up.y),
            fmt_f32(self.up.z),
            fmt_f32(self.radius),
        )
    }

    /// Formats an asserted Luau statement suitable for generated Forge scripts.
    pub fn to_luau_statement(&self) -> String {
        format!("assert({})", self.to_luau())
    }

    /// Formats snake_case JSON matching the `socket` schema.
    pub fn to_json_pretty(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }
}

/// Captured details for the most recent `Model::raycast` hit in the viewport.
#[derive(Clone, Debug, PartialEq)]
pub struct RaycastHitInfo {
    pub node_entity: u64,
    pub node_name: String,
    pub distance: f32,
    pub world_pos: [f32; 3],
    pub world_normal: [f32; 3],
    pub local_pos: [f32; 3],
    pub local_normal: [f32; 3],
}

/// Request queued from the Model Inspector UI to send or apply a socket in Forge Studio.
#[derive(Clone, Debug)]
pub struct ForgeSocketSync {
    pub socket: SocketDefinition,
    pub apply_live: bool,
}

/// Persistent F8 state for the `0.5` Model Inspector & Point Editor tab.
#[derive(Debug)]
pub struct ModelInspectorState {
    pub inspecting_active: bool,
    pub selected_ref: u32,
    pub ref_input: String,
    pub auto_refresh: bool,
    pub cached_revision: u64,
    pub cached_model: Option<Arc<Model>>,
    pub watched_refs: Vec<u32>,
    pub defined_sockets: Vec<(String, Attachment)>,
    pub node_filter: String,
    pub selected_node: Option<u64>,
    pub socket_name: String,
    pub attachment: Attachment,
    pub live_preview: bool,
    pub preview_dirty: bool,
    pub preview_active: bool,
    pub nudge_step: f32,
    pub normal_offset: f32,
    pub ray_pick_enabled: bool,
    pub snap_on_pick: bool,
    pub align_up_to_normal: bool,
    pub pointer_over_ui: bool,
    pub show_node_axes: bool,
    pub show_socket_gizmo: bool,
    pub last_hit: Option<RaycastHitInfo>,
    pub import_buffer: String,
    pub status: String,
    pub pending_ref_select: Option<u32>,
    pub pending_clear_preview: bool,
    pub pending_forge_sync: Option<ForgeSocketSync>,
}

impl Default for ModelInspectorState {
    fn default() -> Self {
        Self {
            inspecting_active: false,
            selected_ref: DEFAULT_INSPECT_REF,
            ref_input: format!("{DEFAULT_INSPECT_REF:X}"),
            auto_refresh: true,
            cached_revision: 0,
            cached_model: None,
            watched_refs: Vec::new(),
            defined_sockets: Vec::new(),
            node_filter: String::new(),
            selected_node: None,
            socket_name: DEFAULT_SOCKET_NAME.to_string(),
            attachment: default_attachment(),
            live_preview: true,
            preview_dirty: false,
            preview_active: false,
            nudge_step: 0.1,
            normal_offset: 0.0,
            ray_pick_enabled: true,
            snap_on_pick: true,
            align_up_to_normal: true,
            pointer_over_ui: false,
            show_node_axes: true,
            show_socket_gizmo: true,
            last_hit: None,
            import_buffer: String::new(),
            status: "Inspecting held item reference 0x14 when open.".to_string(),
            pending_ref_select: None,
            pending_clear_preview: false,
            pending_forge_sync: None,
        }
    }
}

fn default_attachment() -> Attachment {
    Attachment {
        pos: [0.0, 0.0, 0.0],
        forward: [1.0, 0.0, 0.0],
        up: [0.0, 1.0, 0.0],
        radius: 1.0,
    }
}

fn fmt_f32(v: f32) -> String {
    let clean = if v.abs() < 0.00005 { 0.0 } else { v };
    format!("{clean:.4}")
}

fn luau_literal(input: &str) -> String {
    use std::fmt::Write;
    let mut out = String::from("\"");
    for c in input.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0'..='\x1f' | '\x7f' => {
                let _ = write!(out, "\\{:03}", c as u32);
            }
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Normalizes a NIF path into a clean relative asset path (`\` -> `/`, strips leading `./`, `/`, `meshes/`).
pub fn normalize_relative_asset(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./").or_else(|| s.strip_prefix('/')) {
        s = rest.to_string();
    }
    let lower = s.to_ascii_lowercase();
    if lower.starts_with("meshes/") {
        s = s["meshes/".len()..].to_string();
    }
    s
}

/// Parses a hexadecimal (`0x14` or `14` when prefixed/hex-only) or decimal reference ID.
pub fn parse_reference_id(raw: &str) -> Result<u32, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a reference ID (e.g. 0x14 or 00012345).".into());
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return u32::from_str_radix(hex, 16)
            .map_err(|_| format!("Invalid hexadecimal reference '{trimmed}'"));
    }
    u32::from_str_radix(trimmed, 16)
        .or_else(|_| trimmed.parse::<u32>())
        .map_err(|_| format!("Invalid reference ID '{trimmed}'"))
}

/// Computes unit `right = normalize(forward x up)` with safe degenerate fallback.
pub fn compute_right(forward: [f32; 3], up: [f32; 3]) -> [f32; 3] {
    let f = Vec3::from_array(forward);
    let u = Vec3::from_array(up);
    let r = f.cross(u);
    if r.length_squared() > 1e-8 && r.is_finite() {
        r.normalize().to_array()
    } else {
        [1.0, 0.0, 0.0]
    }
}

/// Orthonormalizes `(forward, up)` into perpendicular unit axes.
pub fn orthonormalize_frame(forward: [f32; 3], up: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let mut f = Vec3::from_array(forward);
    if !f.is_finite() || f.length_squared() <= 1e-8 {
        f = Vec3::X;
    } else {
        f = f.normalize();
    }
    let mut u = Vec3::from_array(up);
    if !u.is_finite() {
        u = Vec3::Y;
    }
    let mut u_ortho = u - f * u.dot(f);
    if u_ortho.length_squared() <= 1e-6 {
        let fallback = if f.dot(Vec3::Z).abs() < 0.9 {
            Vec3::Z
        } else {
            Vec3::X
        };
        u_ortho = fallback - f * fallback.dot(f);
    }
    u_ortho = u_ortho.normalize();
    (f.to_array(), u_ortho.to_array())
}

/// Rotates `(forward, up)` around local `axis` (`0 = pitch/right`, `1 = roll/forward`, `2 = yaw/up`).
pub fn rotate_frame(
    forward: [f32; 3],
    up: [f32; 3],
    local_axis: usize,
    angle_deg: f32,
) -> ([f32; 3], [f32; 3]) {
    let (fnorm, unorm) = orthonormalize_frame(forward, up);
    let f = Vec3::from_array(fnorm);
    let u = Vec3::from_array(unorm);
    let r = Vec3::from_array(compute_right(fnorm, unorm));
    let axis = match local_axis {
        0 => r,
        1 => f,
        _ => u,
    };
    let q = Quat::from_axis_angle(axis, angle_deg.to_radians());
    orthonormalize_frame((q * f).to_array(), (q * u).to_array())
}

/// Affine mapper reconstructed from `Scene::model_point` samples for drawing local attachment axes in world space.
#[derive(Clone, Copy, Debug)]
struct LocalToWorldFrame {
    world_anchor: Vec3,
    local_anchor: Vec3,
    local_to_world_mat: Mat3,
}

impl LocalToWorldFrame {
    fn from_sampler(anchor: [f32; 3], mut sample_point: impl FnMut([f32; 3]) -> Option<[f32; 3]>) -> Option<Self> {
        let step = 10.0_f32;
        let lp0 = Vec3::from_array(sample_point(anchor)?);
        let lpx = Vec3::from_array(sample_point([anchor[0] + step, anchor[1], anchor[2]])?);
        let lpy = Vec3::from_array(sample_point([anchor[0], anchor[1] + step, anchor[2]])?);
        let lpz = Vec3::from_array(sample_point([anchor[0], anchor[1], anchor[2] + step])?);
        let world_to_local = Mat3::from_cols(
            (lpx - lp0) / step,
            (lpy - lp0) / step,
            (lpz - lp0) / step,
        );
        if world_to_local.determinant().abs() <= 1e-8 || !world_to_local.is_finite() {
            return None;
        }
        Some(Self {
            world_anchor: Vec3::from_array(anchor),
            local_anchor: lp0,
            local_to_world_mat: world_to_local.inverse(),
        })
    }

    fn map_point(&self, local: [f32; 3]) -> [f32; 3] {
        let delta = Vec3::from_array(local) - self.local_anchor;
        (self.world_anchor + self.local_to_world_mat * delta).to_array()
    }

    fn map_direction(&self, local_dir: [f32; 3]) -> [f32; 3] {
        let v = self.local_to_world_mat * Vec3::from_array(local_dir);
        if v.length_squared() > 1e-8 {
            v.normalize().to_array()
        } else {
            [0.0, 1.0, 0.0]
        }
    }
}

/// Converts a world-space raycast hit `(entity, dist, world_pos, world_normal)` into
/// model-local attachment coordinates using `model_point` and `model_direction`.
fn apply_raycast_hit(
    state: &mut ModelInspectorState,
    model: &Model,
    hit: (u64, f32, [f32; 3], [f32; 3]),
    to_local_point: impl FnOnce([f32; 3]) -> Option<[f32; 3]>,
    to_local_dir: impl FnOnce([f32; 3]) -> Option<[f32; 3]>,
) -> Result<(), String> {
    let (node_entity, distance, world_pos, world_normal) = hit;
    let node_name = model
        .node(node_entity)
        .map_or_else(|| format!("node#{node_entity}"), |n| n.name.clone());
    let local_pos = to_local_point(world_pos)
        .ok_or_else(|| "Model local point transform unavailable for this reference.".to_string())?;
    let local_normal = to_local_dir(world_normal)
        .map(|n| {
            let v = Vec3::from_array(n);
            if v.length_squared() > 1e-8 {
                v.normalize().to_array()
            } else {
                [0.0, 0.0, 1.0]
            }
        })
        .unwrap_or([0.0, 0.0, 1.0]);

    state.selected_node = Some(node_entity);
    if state.snap_on_pick {
        let offset = state.normal_offset;
        state.attachment.pos = [
            local_pos[0] + local_normal[0] * offset,
            local_pos[1] + local_normal[1] * offset,
            local_pos[2] + local_normal[2] * offset,
        ];
        if state.align_up_to_normal {
            let (f, u) = orthonormalize_frame(state.attachment.forward, local_normal);
            state.attachment.forward = f;
            state.attachment.up = u;
        }
        state.preview_dirty = true;
    }
    state.last_hit = Some(RaycastHitInfo {
        node_entity,
        node_name: node_name.clone(),
        distance,
        world_pos,
        world_normal,
        local_pos,
        local_normal,
    });
    state.status = format!("Picked {node_name} at dist {distance:.2}.");
    Ok(())
}

/// Synchronizes `Scene::set_inspecting(on)` strictly with inspector visibility.
fn sync_inspecting_state(
    state: &mut ModelInspectorState,
    inspecting_now: bool,
    mut set_inspecting: impl FnMut(bool),
    mut inspect_ref: impl FnMut(u32),
) {
    if inspecting_now != state.inspecting_active {
        set_inspecting(inspecting_now);
        state.inspecting_active = inspecting_now;
        if inspecting_now {
            inspect_ref(state.selected_ref);
            state.cached_revision = 0;
        } else {
            state.preview_active = false;
            state.preview_dirty = false;
            state.pointer_over_ui = false;
        }
    }
}

/// Parses clipboard JSON or Luau `scene.define(...)` snippets into validated [`SocketDefinition`]s.
pub fn parse_socket_import(input: &str) -> Result<Vec<SocketDefinition>, String> {
    parse_socket_import_with_default_asset(input, None)
}

/// Parses clipboard JSON, Luau `scene.define(...)`, or a bare socket Luau table (when
/// `default_asset` is provided) into validated [`SocketDefinition`]s.
pub fn parse_socket_import_with_default_asset(
    input: &str,
    default_asset: Option<&str>,
) -> Result<Vec<SocketDefinition>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Paste a Luau scene.define(...) call or JSON socket definition.".into());
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(list) = parse_json_sockets(trimmed) {
            if !list.is_empty() {
                return Ok(list);
            }
        }
    }
    let stripped = strip_luau_line_comments(trimmed);
    if let Some(list) = parse_luau_define_calls(&stripped)? {
        return Ok(list);
    }
    if let Some(asset) = default_asset {
        if stripped.trim_start().starts_with('{') {
            if let Some((tbl, _)) = extract_braced_block(stripped.trim_start()) {
                let single = parse_luau_socket_table(asset, tbl)?;
                return Ok(vec![single]);
            }
        }
    }
    if let Ok(list) = parse_json_sockets(trimmed) {
        if !list.is_empty() {
            return Ok(list);
        }
    }
    Err("Could not parse clipboard as JSON or Luau scene.define(asset, {name=..., pos=..., forward=..., up=..., radius=...}).".into())
}

#[derive(Deserialize)]
struct SocketOnly {
    name: String,
    pos: Vec3Input,
    forward: Vec3Input,
    up: Vec3Input,
    radius: f32,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Vec3Input {
    Obj(Vec3Data),
    Arr([f32; 3]),
}

impl Vec3Input {
    fn into_vec3(self) -> Vec3Data {
        match self {
            Self::Obj(v) => v,
            Self::Arr([x, y, z]) => Vec3Data { x, y, z },
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum JsonSocketEntry {
    Flat {
        asset: String,
        name: String,
        pos: Vec3Input,
        forward: Vec3Input,
        up: Vec3Input,
        radius: f32,
    },
    Wrapped {
        asset: String,
        socket: SocketOnly,
    },
}

impl JsonSocketEntry {
    fn into_definition(self) -> Result<SocketDefinition, String> {
        let (asset, name, pos, forward, up, radius) = match self {
            Self::Flat {
                asset,
                name,
                pos,
                forward,
                up,
                radius,
            } => (
                asset,
                name,
                pos.into_vec3(),
                forward.into_vec3(),
                up.into_vec3(),
                radius,
            ),
            Self::Wrapped { asset, socket } => (
                asset,
                socket.name,
                socket.pos.into_vec3(),
                socket.forward.into_vec3(),
                socket.up.into_vec3(),
                socket.radius,
            ),
        };
        SocketDefinition::new(
            &asset,
            &name,
            Attachment {
                pos: pos.to_array(),
                forward: forward.to_array(),
                up: up.to_array(),
                radius,
            },
        )
    }
}

fn parse_json_sockets(input: &str) -> Result<Vec<SocketDefinition>, String> {
    if input.trim_start().starts_with('[') {
        let entries: Vec<JsonSocketEntry> =
            serde_json::from_str(input).map_err(|e| e.to_string())?;
        return entries
            .into_iter()
            .map(JsonSocketEntry::into_definition)
            .collect();
    }
    let single: JsonSocketEntry = serde_json::from_str(input).map_err(|e| e.to_string())?;
    Ok(vec![single.into_definition()?])
}

fn strip_luau_line_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for line in input.lines() {
        let mut in_quote: Option<char> = None;
        let mut escaped = false;
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        let mut cut = line.len();
        for idx in 0..chars.len() {
            let (byte_idx, c) = chars[idx];
            if let Some(q) = in_quote {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    in_quote = None;
                }
            } else if c == '"' || c == '\'' {
                in_quote = Some(c);
            } else if c == '-' && chars.get(idx + 1).is_some_and(|&(_, next)| next == '-') {
                cut = byte_idx;
                break;
            }
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    out
}

fn parse_luau_define_calls(input: &str) -> Result<Option<Vec<SocketDefinition>>, String> {
    let mut results = Vec::new();
    let mut search_from = 0;
    while let Some(rel) = input[search_from..].find("scene.define") {
        let call_start = search_from + rel;
        let after_ident = &input[call_start + "scene.define".len()..];
        let trimmed = after_ident.trim_start();
        if !trimmed.starts_with('(') {
            search_from = call_start + "scene.define".len();
            continue;
        }
        let mut rest = trimmed[1..].trim_start();
        let (asset, after_asset) = parse_luau_string(rest)
            .ok_or_else(|| "Expected quoted asset path as first argument to scene.define(...).".to_string())?;
        rest = after_asset.trim_start();
        rest = rest
            .strip_prefix(',')
            .ok_or_else(|| "Expected ',' after asset path in scene.define(...).".to_string())?
            .trim_start();
        let (table_src, after_table) = extract_braced_block(rest)
            .ok_or_else(|| "Expected '{...}' socket table as second argument to scene.define(...).".to_string())?;
        results.push(parse_luau_socket_table(&asset, table_src)?);
        let consumed = after_table.as_ptr() as usize - input.as_ptr() as usize;
        search_from = consumed;
    }
    if results.is_empty() {
        Ok(None)
    } else {
        Ok(Some(results))
    }
}

fn parse_luau_string(input: &str) -> Option<(String, &str)> {
    let mut chars = input.char_indices();
    let (_, quote) = chars.next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for (idx, c) in chars {
        if escaped {
            match c {
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                '\'' => out.push('\''),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            return Some((out, &input[idx + c.len_utf8()..]));
        } else {
            out.push(c);
        }
    }
    None
}

fn extract_braced_block(input: &str) -> Option<(&str, &str)> {
    if !input.starts_with('{') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for (idx, c) in input.char_indices() {
        if let Some(q) = in_quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                in_quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => in_quote = Some(c),
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let end = idx + 1;
                    return Some((&input[1..idx], &input[end..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_luau_socket_table(asset: &str, body: &str) -> Result<SocketDefinition, String> {
    let mut name: Option<String> = None;
    let mut pos: Option<Vec3Data> = None;
    let mut forward: Option<Vec3Data> = None;
    let mut up: Option<Vec3Data> = None;
    let mut radius: Option<f32> = None;

    for (key, val) in split_top_level_fields(body) {
        match key {
            "name" => {
                let (parsed, rest) = parse_luau_string(val)
                    .ok_or_else(|| format!("Invalid socket name literal: {val}"))?;
                if !rest.trim().is_empty() {
                    return Err(format!("Unexpected trailing tokens in name: {val}"));
                }
                name = Some(parsed);
            }
            "pos" => pos = Some(parse_luau_vec3(val)?),
            "forward" => forward = Some(parse_luau_vec3(val)?),
            "up" => up = Some(parse_luau_vec3(val)?),
            "radius" => {
                radius = Some(
                    val.trim()
                        .parse::<f32>()
                        .map_err(|_| format!("Invalid radius number '{val}'"))?,
                );
            }
            _ => {}
        }
    }

    let name = name.ok_or("Socket table missing 'name'.")?;
    let pos = pos.ok_or("Socket table missing 'pos'.")?;
    let forward = forward.ok_or("Socket table missing 'forward'.")?;
    let up = up.ok_or("Socket table missing 'up'.")?;
    let radius = radius.unwrap_or(1.0);
    SocketDefinition::new(
        asset,
        &name,
        Attachment {
            pos: pos.to_array(),
            forward: forward.to_array(),
            up: up.to_array(),
            radius,
        },
    )
}

fn parse_luau_vec3(val: &str) -> Result<Vec3Data, String> {
    let (inner, rest) = extract_braced_block(val.trim())
        .ok_or_else(|| format!("Expected '{{x=..., y=..., z=...}}' vector, got '{val}'"))?;
    if !rest.trim().is_empty() {
        return Err(format!("Unexpected tokens after vector '{val}'"));
    }
    let mut x = None;
    let mut y = None;
    let mut z = None;
    for (k, v) in split_top_level_fields(inner) {
        let num = v
            .trim()
            .parse::<f32>()
            .map_err(|_| format!("Invalid vector component '{k}={v}'"))?;
        match k {
            "x" => x = Some(num),
            "y" => y = Some(num),
            "z" => z = Some(num),
            _ => return Err(format!("Unknown vector field '{k}'")),
        }
    }
    Ok(Vec3Data {
        x: x.ok_or("Vector missing 'x'")?,
        y: y.ok_or("Vector missing 'y'")?,
        z: z.ok_or("Vector missing 'z'")?,
    })
}

fn split_top_level_fields(body: &str) -> Vec<(&str, &str)> {
    let mut entries = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for (idx, c) in body.char_indices() {
        if let Some(q) = in_quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                in_quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => in_quote = Some(c),
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' | ';' if depth == 0 => {
                if let Some(pair) = split_kv(&body[start..idx]) {
                    entries.push(pair);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start < body.len() {
        if let Some(pair) = split_kv(&body[start..]) {
            entries.push(pair);
        }
    }
    entries
}

fn split_kv(chunk: &str) -> Option<(&str, &str)> {
    let trimmed = chunk.trim();
    if trimmed.is_empty() {
        return None;
    }
    let eq = trimmed.find('=')?;
    let key = trimmed[..eq].trim();
    let val = trimmed[eq + 1..].trim();
    (!key.is_empty()).then_some((key, val))
}

fn refresh_snapshot(state: &mut ModelInspectorState, scene: &Scene) {
    state.cached_revision = scene.revision();
    state.watched_refs = scene.requests().into_iter().collect();
    state.cached_model = scene.model(state.selected_ref);
    if let Some(model) = &state.cached_model {
        state.defined_sockets = scene.definitions(&model.asset);
        if state
            .selected_node
            .is_none_or(|id| model.node(id).is_none())
        {
            state.selected_node = model
                .optic
                .or(model.sight)
                .or(Some(model.root));
        }
    } else {
        state.defined_sockets.clear();
        state.selected_node = None;
    }
}

/// Bevy `Update` system managing `Scene::set_inspecting`, model refresh, live previews, and cursor/tap ray picking.
#[allow(clippy::too_many_arguments)]
pub(super) fn sync_model_inspector_system(
    mut state: ResMut<CodemodDevToolsState>,
    phase3c: Option<Res<Phase3cBridge>>,
    mouse: Res<ButtonInput<MouseButton>>,
    touches: Res<Touches>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<PlayerCamera>>,
) {
    let Some(p3c) = phase3c.as_deref() else {
        state.model_inspector.inspecting_active = false;
        return;
    };
    let scene = p3c.scene();
    let inspecting_now = state.open && state.tab == DevToolsTab::ModelInspector;
    let mi = &mut state.model_inspector;

    sync_inspecting_state(
        mi,
        inspecting_now,
        |on| scene.set_inspecting(on),
        |r| scene.inspect_reference(r),
    );
    if !inspecting_now {
        return;
    }

    if let Some(new_ref) = mi.pending_ref_select.take() {
        mi.selected_ref = new_ref;
        mi.ref_input = format!("{new_ref:X}");
        mi.selected_node = None;
        mi.last_hit = None;
        scene.inspect_reference(new_ref);
        refresh_snapshot(mi, scene);
        if let Some(model) = &mi.cached_model {
            if let Some(existing) = scene.definition(&model.asset, &mi.socket_name) {
                mi.attachment = existing;
            }
            mi.status = format!("Inspecting 0x{new_ref:08X} ({}).", model.asset);
        } else {
            mi.status = format!("Requested inspection snapshot for ref 0x{new_ref:08X}.");
        }
    } else if mi.auto_refresh && (mi.cached_revision != scene.revision() || mi.cached_model.is_none()) {
        refresh_snapshot(mi, scene);
    }

    if mi.ray_pick_enabled && !mi.pointer_over_ui {
        let pick_pos = if mouse.just_pressed(MouseButton::Left) {
            windows
                .single()
                .ok()
                .filter(|w| w.focused)
                .and_then(Window::cursor_position)
        } else {
            touches.iter_just_pressed().next().map(|t| t.position())
        };
        if let (Some(cursor), Some(model)) = (pick_pos, mi.cached_model.clone()) {
            if let Ok((camera, cam_gt)) = cameras.single() {
                if let Ok(ray) = camera.viewport_to_world(cam_gt, cursor) {
                    let origin = to_game(ray.origin);
                    let dir_v = Vec3::from_array(to_game(*ray.direction)).normalize_or_zero();
                    if dir_v.length_squared() > 0.5 {
                        match model.raycast(origin, dir_v.to_array(), MAX_RAYCAST_DIST) {
                            Ok(Some(hit)) => {
                                let reference=mi.selected_ref;
                                if let Err(err) = apply_raycast_hit(
                                    mi,
                                    &model,
                                    hit,
                                    |w| scene.model_point(reference, w),
                                    |w| scene.model_direction(reference, w),
                                ) {
                                    mi.status = err;
                                }
                            }
                            Ok(None) => {
                                mi.status = format!(
                                    "Ray pick missed model '{}' ({} tris).",
                                    model.asset,
                                    model.triangle_count()
                                );
                            }
                            Err(err) => {
                                mi.status = format!("Raycast unavailable: {err}");
                            }
                        }
                    }
                }
            }
        }
    }

    if std::mem::take(&mut mi.pending_clear_preview) {
        if let Some(model) = &mi.cached_model {
            match scene.preview(&model.asset, &mi.socket_name, None) {
                Ok(()) => {
                    mi.preview_active = false;
                    mi.preview_dirty = false;
                    mi.status = format!("Cleared live preview for '{}/{}'.", model.asset, mi.socket_name);
                }
                Err(err) => mi.status = format!("Clear preview failed: {err}"),
            }
        }
    }

    if mi.preview_dirty && mi.live_preview {
        mi.preview_dirty = false;
        if let Some(model) = &mi.cached_model {
            match mi
                .attachment
                .validate()
                .and_then(|()| scene.preview(&model.asset, &mi.socket_name, Some(mi.attachment)))
            {
                Ok(()) => {
                    mi.preview_active = true;
                }
                Err(err) => {
                    mi.status = format!("Live preview rejected: {err}");
                }
            }
        }
    }
}

/// Bevy `Update` gizmo renderer for the selected NIF node, last raycast hit, and live attachment frame.
pub(super) fn draw_model_inspector_gizmos_system(
    state: Res<CodemodDevToolsState>,
    phase3c: Option<Res<Phase3cBridge>>,
    mut gizmos: Gizmos,
) {
    if !state.open || state.tab != DevToolsTab::ModelInspector {
        return;
    }
    let mi = &state.model_inspector;
    let Some(model) = &mi.cached_model else {
        return;
    };

    if mi.show_node_axes {
        if let Some(node) = mi.selected_node.and_then(|id| model.node(id)) {
            draw_world_node_gizmo(&mut gizmos, model, node);
        }
    }

    if let Some(hit) = &mi.last_hit {
        let p = to_bevy(hit.world_pos);
        let n = to_bevy(hit.world_normal).normalize_or_zero();
        let magenta = Color::srgb(0.98, 0.28, 0.88);
        gizmos.sphere(Isometry3d::from_translation(p), 0.35, magenta);
        gizmos.line(p, p + n * 4.5, magenta);
    }

    if mi.show_socket_gizmo {
        if let Some(p3c) = phase3c.as_deref() {
            let scene = p3c.scene();
            let anchor = model
                .node(model.root)
                .map_or([0.0, 0.0, 0.0], |n| n.world.pos);
            if let Some(mapper) =
                LocalToWorldFrame::from_sampler(anchor, |w| scene.model_point(mi.selected_ref, w))
            {
                let world_pos = mapper.map_point(mi.attachment.pos);
                let world_fwd = mapper.map_direction(mi.attachment.forward);
                let world_up = mapper.map_direction(mi.attachment.up);
                let local_right = compute_right(mi.attachment.forward, mi.attachment.up);
                let world_right = mapper.map_direction(local_right);

                let center = to_bevy(world_pos);
                let r = mi.attachment.radius.clamp(0.05, 50.0);
                let axis_len = (r * 3.0).clamp(2.5, 16.0);
                gizmos.sphere(
                    Isometry3d::from_translation(center),
                    r,
                    Color::srgb(1.0, 0.84, 0.18),
                );
                gizmos.line(
                    center,
                    center + to_bevy(world_fwd) * axis_len,
                    Color::srgb(1.0, 0.32, 0.20),
                );
                gizmos.line(
                    center,
                    center + to_bevy(world_up) * axis_len,
                    Color::srgb(0.24, 0.62, 1.0),
                );
                gizmos.line(
                    center,
                    center + to_bevy(world_right) * axis_len,
                    Color::srgb(0.24, 0.94, 0.42),
                );
            }
        }
    }
}

fn draw_world_node_gizmo(gizmos: &mut Gizmos, model: &Model, node: &Node) {
    let origin = to_bevy(node.world.pos);
    let axis_len = (model.radius * 0.25).clamp(2.0, 12.0);
    gizmos.sphere(
        Isometry3d::from_translation(origin),
        0.25,
        Color::srgb(0.95, 0.95, 0.95),
    );
    gizmos.line(
        origin,
        origin + to_bevy(node.world.forward).normalize_or_zero() * axis_len,
        Color::srgb(0.18, 0.92, 0.96),
    );
    gizmos.line(
        origin,
        origin + to_bevy(node.world.right).normalize_or_zero() * axis_len,
        Color::srgb(0.98, 0.35, 0.35),
    );
    gizmos.line(
        origin,
        origin + to_bevy(node.world.up).normalize_or_zero() * axis_len,
        Color::srgb(0.40, 0.72, 1.0),
    );
    if let Some([bmin, bmax]) = node.bounds {
        let a = to_bevy(bmin);
        let b = to_bevy(bmax);
        let center = (a + b) * 0.5;
        let scale = (b - a).abs().max(Vec3::splat(0.1));
        gizmos.cube(
            Transform::from_translation(center).with_scale(scale),
            Color::srgba(0.95, 0.85, 0.25, 0.8),
        );
    }
}

/// Renders the `Model Inspector` F8 DevTools tab.
pub(super) fn draw_model_inspector_tab(
    ui: &mut egui::Ui,
    state: &mut CodemodDevToolsState,
    phase3c: Option<&Phase3cBridge>,
) {
    let mi = &mut state.model_inspector;
    let Some(scene) = phase3c.map(Phase3cBridge::scene) else {
        ui.label("Scene inspection bridge (Phase3cBridge) unavailable.");
        return;
    };

    // Reference bar
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(mi.selected_ref == DEFAULT_INSPECT_REF, "Held Weapon (0x14)")
            .clicked()
        {
            mi.pending_ref_select = Some(DEFAULT_INSPECT_REF);
        }
        ui.label("Ref:");
        let resp = ui.add(
            egui::TextEdit::singleline(&mut mi.ref_input)
                .desired_width(92.0)
                .hint_text("0x14"),
        );
        let submitted =
            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.button("Inspect Ref").clicked() || submitted {
            match parse_reference_id(&mi.ref_input) {
                Ok(r) => mi.pending_ref_select = Some(r),
                Err(e) => mi.status = e,
            }
        }
        if !mi.watched_refs.is_empty() {
            egui::ComboBox::from_id_salt("mi_watched_refs")
                .selected_text(format!("Watched ({})", mi.watched_refs.len()))
                .show_ui(ui, |ui| {
                    for r in mi.watched_refs.clone() {
                        if ui
                            .selectable_label(mi.selected_ref == r, format!("0x{r:08X}"))
                            .clicked()
                        {
                            mi.pending_ref_select = Some(r);
                        }
                    }
                });
        }
        if ui.button("Refresh").clicked() {
            scene.inspect_reference(mi.selected_ref);
            refresh_snapshot(mi, scene);
        }
        ui.checkbox(&mut mi.auto_refresh, "Auto");
    });

    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut mi.ray_pick_enabled, "Tap/Cursor Ray Pick");
        ui.checkbox(&mut mi.snap_on_pick, "Snap Pos on Pick");
        ui.checkbox(&mut mi.align_up_to_normal, "Align Up to Normal");
        ui.checkbox(&mut mi.show_node_axes, "Node Axes");
        ui.checkbox(&mut mi.show_socket_gizmo, "Socket Gizmo");
    });

    ui.label(&mi.status);
    ui.separator();

    let Some(model) = mi.cached_model.clone() else {
        ui.label(format!(
            "No scene snapshot yet for ref 0x{:08X} (revision {}). Equip a weapon or choose a valid reference.",
            mi.selected_ref, mi.cached_revision
        ));
        return;
    };

    let rel_asset = normalize_relative_asset(&model.asset);
    ui.horizontal_wrapped(|ui| {
        ui.strong(&rel_asset);
        ui.separator();
        ui.label(format!(
            "id={} · ref=0x{:08X} · form=0x{:08X} · nodes={} · tris={} · drawn={} scoped={} aiming={}",
            model.editor_id,
            model.reference,
            model.form,
            model.nodes.len(),
            model.triangle_count(),
            model.drawn,
            model.scoped,
            model.aiming
        ));
    });
    ui.separator();

    ui.columns(2, |cols| {
        draw_hierarchy_column(&mut cols[0], mi, scene, &model);
        draw_point_editor_column(&mut cols[1], mi, scene, &model, &rel_asset);
    });
}

fn draw_hierarchy_column(
    ui: &mut egui::Ui,
    mi: &mut ModelInspectorState,
    scene: &Scene,
    model: &Model,
) {
    ui.heading("Scene Nodes & Pick");
    ui.horizontal(|ui| {
        ui.label("Filter:");
        ui.add(
            egui::TextEdit::singleline(&mut mi.node_filter)
                .desired_width(140.0)
                .hint_text("node name"),
        );
        if let Some(optic) = model.optic {
            if ui.small_button("Optic Node").clicked() {
                mi.selected_node = Some(optic);
            }
        }
        if let Some(sight) = model.sight {
            if ui.small_button("Sight Node").clicked() {
                mi.selected_node = Some(sight);
            }
        }
    });

    let needle = mi.node_filter.trim().to_ascii_lowercase();
    egui::ScrollArea::vertical()
        .id_salt("mi_node_tree")
        .max_height(155.0)
        .show(ui, |ui| {
            for node in &model.nodes {
                if !needle.is_empty() && !node.name.to_ascii_lowercase().contains(&needle) {
                    continue;
                }
                let tag = if Some(node.entity) == model.optic {
                    " [optic]"
                } else if Some(node.entity) == model.sight {
                    " [sight]"
                } else if node.mesh {
                    " [mesh]"
                } else {
                    ""
                };
                let label = format!("{}{tag} (#{:X})", node.name, node.entity);
                if ui
                    .selectable_label(mi.selected_node == Some(node.entity), label)
                    .clicked()
                {
                    mi.selected_node = Some(node.entity);
                }
            }
        });

    if let Some(node) = mi.selected_node.and_then(|id| model.node(id)) {
        ui.separator();
        ui.monospace(format!(
            "World pos:   [{:.3}, {:.3}, {:.3}]",
            node.world.pos[0], node.world.pos[1], node.world.pos[2]
        ));
        ui.monospace(format!(
            "Node local:  [{:.3}, {:.3}, {:.3}]",
            node.local.pos[0], node.local.pos[1], node.local.pos[2]
        ));
        if ui.button("Snap Attachment to Selected Node (NIF Local)").clicked() {
            let local_pos = scene
                .model_point(mi.selected_ref, node.world.pos)
                .unwrap_or(node.local.pos);
            let local_fwd = scene
                .model_direction(mi.selected_ref, node.world.forward)
                .unwrap_or(node.local.forward);
            let local_up = scene
                .model_direction(mi.selected_ref, node.world.up)
                .unwrap_or(node.local.up);
            let (f, u) = orthonormalize_frame(local_fwd, local_up);
            mi.attachment.pos = local_pos;
            mi.attachment.forward = f;
            mi.attachment.up = u;
            mi.preview_dirty = true;
            mi.status = format!("Snapped '{}' to node '{}'.", mi.socket_name, node.name);
        }
    }

    if let Some(hit) = &mi.last_hit {
        ui.separator();
        ui.strong(format!("Last Hit: {} (dist {:.2})", hit.node_name, hit.distance));
        ui.monospace(format!(
            "World hit: [{:.3}, {:.3}, {:.3}]",
            hit.world_pos[0], hit.world_pos[1], hit.world_pos[2]
        ));
        ui.monospace(format!(
            "NIF local: [{:.3}, {:.3}, {:.3}]",
            hit.local_pos[0], hit.local_pos[1], hit.local_pos[2]
        ));
        ui.monospace(format!(
            "Normal:    [{:.3}, {:.3}, {:.3}]",
            hit.local_normal[0], hit.local_normal[1], hit.local_normal[2]
        ));
    }

    if !mi.defined_sockets.is_empty() {
        ui.separator();
        ui.label("Defined Sockets on Asset:");
        for (name, att) in mi.defined_sockets.clone() {
            if ui
                .small_button(format!(
                    "Load '{name}' ({:.2}, {:.2}, {:.2})",
                    att.pos[0], att.pos[1], att.pos[2]
                ))
                .clicked()
            {
                mi.socket_name = name;
                mi.attachment = att;
                mi.preview_dirty = true;
            }
        }
    }
}

fn draw_point_editor_column(
    ui: &mut egui::Ui,
    mi: &mut ModelInspectorState,
    scene: &Scene,
    model: &Model,
    rel_asset: &str,
) {
    ui.heading("Point Editor (NIF Local)");

    ui.horizontal_wrapped(|ui| {
        ui.label("Socket:");
        if ui
            .add(egui::TextEdit::singleline(&mut mi.socket_name).desired_width(96.0))
            .changed()
        {
            mi.preview_dirty = true;
        }
        for preset in SOCKET_PRESETS {
            if ui.small_button(preset).clicked() {
                mi.socket_name = preset.to_string();
                if let Some(saved) = scene.definition(&model.asset, preset) {
                    mi.attachment = saved;
                }
                mi.preview_dirty = true;
            }
        }
    });

    ui.horizontal_wrapped(|ui| {
        if ui.checkbox(&mut mi.live_preview, "Live Preview").changed() && mi.live_preview {
            mi.preview_dirty = true;
        }
        if ui.button("Clear Preview").clicked() {
            mi.pending_clear_preview = true;
        }
        if ui.button("Revert Saved").clicked() {
            if let Some(saved) = scene.definition(&model.asset, &mi.socket_name) {
                mi.attachment = saved;
                mi.preview_dirty = true;
                mi.status = format!("Reverted '{}' to active definition.", mi.socket_name);
            } else {
                mi.status = format!("No active definition for '{}/{}'.", rel_asset, mi.socket_name);
            }
        }
    });

    ui.horizontal_wrapped(|ui| {
        ui.label("Step:");
        for s in STEP_PRESETS {
            ui.selectable_value(&mut mi.nudge_step, s, format!("{s}"));
        }
    });

    let mut changed = false;
    egui::Grid::new("mi_pos_grid")
        .num_columns(5)
        .show(ui, |ui| {
            for (axis, label) in [(0usize, "Pos X"), (1, "Pos Y"), (2, "Pos Z")] {
                ui.label(label);
                if ui.small_button("-").clicked() {
                    mi.attachment.pos[axis] -= mi.nudge_step;
                    changed = true;
                }
                if ui
                    .add(egui::DragValue::new(&mut mi.attachment.pos[axis]).speed(mi.nudge_step * 0.25))
                    .changed()
                {
                    changed = true;
                }
                if ui.small_button("+").clicked() {
                    mi.attachment.pos[axis] += mi.nudge_step;
                    changed = true;
                }
                ui.end_row();
            }
        });

    ui.horizontal_wrapped(|ui| {
        ui.label("Forward:");
        for value in &mut mi.attachment.forward {
            if ui
                .add(
                    egui::DragValue::new(value)
                        .speed(0.01)
                        .range(-1.0..=1.0),
                )
                .changed()
            {
                changed = true;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Up:     ");
        for value in &mut mi.attachment.up {
            if ui
                .add(
                    egui::DragValue::new(value)
                        .speed(0.01)
                        .range(-1.0..=1.0),
                )
                .changed()
            {
                changed = true;
            }
        }
    });
    let right = compute_right(mi.attachment.forward, mi.attachment.up);
    ui.monospace(format!(
        "Right:   [{:.3}, {:.3}, {:.3}]",
        right[0], right[1], right[2]
    ));

    ui.horizontal_wrapped(|ui| {
        if ui.small_button("Orthonormalize").clicked() {
            let (f, u) = orthonormalize_frame(mi.attachment.forward, mi.attachment.up);
            mi.attachment.forward = f;
            mi.attachment.up = u;
            changed = true;
        }
        for (label, axis, deg) in [
            ("Yaw-", 2usize, -1.0_f32),
            ("Yaw+", 2, 1.0),
            ("Pitch-", 0, -1.0),
            ("Pitch+", 0, 1.0),
            ("Roll-", 1, -1.0),
            ("Roll+", 1, 1.0),
        ] {
            if ui.small_button(label).clicked() {
                let (f, u) = rotate_frame(mi.attachment.forward, mi.attachment.up, axis, deg);
                mi.attachment.forward = f;
                mi.attachment.up = u;
                changed = true;
            }
        }
    });

    ui.horizontal_wrapped(|ui| {
        ui.label("Radius:");
        if ui
            .add(
                egui::DragValue::new(&mut mi.attachment.radius)
                    .speed(0.05)
                    .range(0.001..=1000.0),
            )
            .changed()
        {
            changed = true;
        }
        for r in RADIUS_PRESETS {
            if ui.small_button(format!("{r}")).clicked() {
                mi.attachment.radius = r;
                changed = true;
            }
        }
    });

    if changed {
        mi.preview_dirty = true;
    }

    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui.button("Copy Luau").clicked() {
            match SocketDefinition::new(rel_asset, &mi.socket_name, mi.attachment) {
                Ok(def) => {
                    ui.ctx().copy_text(def.to_luau());
                    mi.status = format!("Copied Luau scene.define for '{}/{}'.", def.asset, def.name);
                }
                Err(e) => mi.status = e,
            }
        }
        if ui.button("Copy JSON").clicked() {
            match SocketDefinition::new(rel_asset, &mi.socket_name, mi.attachment)
                .and_then(|d| d.to_json_pretty())
            {
                Ok(json) => {
                    ui.ctx().copy_text(json);
                    mi.status = format!("Copied JSON for '{}/{}'.", rel_asset, mi.socket_name);
                }
                Err(e) => mi.status = e,
            }
        }
        if ui.button("Send to Forge Studio").clicked() {
            match SocketDefinition::new(rel_asset, &mi.socket_name, mi.attachment) {
                Ok(socket) => {
                    mi.pending_forge_sync = Some(ForgeSocketSync {
                        socket,
                        apply_live: true,
                    });
                }
                Err(e) => mi.status = e,
            }
        }
    });

    ui.collapsing("Import Clipboard (Luau or JSON)", |ui| {
        ui.add(
            egui::TextEdit::multiline(&mut mi.import_buffer)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("Paste scene.define(\"path.nif\",{name=\"optic\",...}) or JSON"),
        );
        if ui.button("Apply Imported Point").clicked() {
            match parse_socket_import_with_default_asset(&mi.import_buffer, Some(rel_asset)) {
                Ok(list) if !list.is_empty() => {
                    let first = &list[0];
                    if let Ok(att) = first.to_attachment() {
                        mi.socket_name = first.name.clone();
                        mi.attachment = att;
                        mi.preview_dirty = true;
                        mi.status = format!("Imported '{}' ({} entries parsed).", first.name, list.len());
                    }
                }
                Ok(_) => mi.status = "No socket definitions found.".into(),
                Err(e) => mi.status = e,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_model() -> Model {
        Model {
            root: 1,
            frame: 10,
            reference: 0x14,
            form: 0x000E377A,
            asset: "meshes\\weapons\\2handrifle\\MarksmanCarbine.nif".into(),
            editor_id: "WeapNVMarksmanCarbine".into(),
            scoped: false,
            drawn: true,
            aiming: false,
            mods: 0,
            optic: Some(2),
            sight: Some(3),
            radius: 12.0,
            nodes: vec![
                Node {
                    entity: 1,
                    parent: None,
                    name: "MarksmanCarbine".into(),
                    mesh: false,
                    local: Default::default(),
                    world: Default::default(),
                    camera: Default::default(),
                    bounds: None,
                },
                Node {
                    entity: 2,
                    parent: Some(1),
                    name: "##SightNode".into(),
                    mesh: true,
                    local: Default::default(),
                    world: Default::default(),
                    camera: Default::default(),
                    bounds: None,
                },
            ],
            geometry: Vec::new(),
            inverse: Default::default(),
        }
    }

    #[test]
    fn socket_exports_and_roundtrips_luau_and_json() {
        let att = Attachment {
            pos: [0.125, 14.5, 3.25],
            forward: [0.0, 1.0, 0.0],
            up: [0.0, 0.0, 1.0],
            radius: 1.5,
        };
        let def = SocketDefinition::new("meshes\\weapons\\Rifle.nif", "Optic", att).unwrap();
        assert_eq!(def.asset, "weapons/Rifle.nif");
        assert_eq!(def.name, "optic");

        let luau = def.to_luau();
        assert!(luau.starts_with(r#"scene.define("weapons/Rifle.nif",{name="optic",pos={x=0.1250"#));
        let from_luau = parse_socket_import(&luau).unwrap();
        assert_eq!(from_luau.len(), 1);
        assert_eq!(from_luau[0].name, "optic");
        assert!((from_luau[0].pos.y - 14.5).abs() < 1e-4);
        assert!((from_luau[0].radius - 1.5).abs() < 1e-4);

        let json = def.to_json_pretty().unwrap();
        assert!(json.contains("\"forward\""));
        let from_json = parse_socket_import(&json).unwrap();
        assert_eq!(from_json, vec![def]);
    }

    #[test]
    fn parser_accepts_multiple_luau_calls_comments_and_wit_json() {
        let multi = r#"
            -- Sight rail socket
            scene.define("weapons/1handpistol/10mm.nif", {
                name = "optic",
                pos = { x = -0.25, y = 4.5, z = 2.125 },
                forward = { x = 0, y = 1, z = 0 },
                up = { x = 0, y = 0, z = 1 },
                radius = 0.75,
            })
            scene.define('weapons/1handpistol/10mm.nif', { name = 'muzzle', pos = {x=0,y=12,z=1.5}, forward={x=0,y=1,z=0}, up={x=0,y=0,z=1}, radius=0.5 })
        "#;
        let parsed = parse_socket_import(multi).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "optic");
        assert_eq!(parsed[1].name, "muzzle");

        let wit_shape = r#"[
            {"asset":"weapons/test.nif","socket":{"name":"laser","pos":{"x":1,"y":2,"z":3},"forward":{"x":0,"y":1,"z":0},"up":{"x":0,"y":0,"z":1},"radius":1.2}}
        ]"#;
        let wit_parsed = parse_socket_import(wit_shape).unwrap();
        assert_eq!(wit_parsed.len(), 1);
        assert_eq!(wit_parsed[0].name, "laser");
        assert_eq!(wit_parsed[0].pos.z, 3.0);
    }

    #[test]
    fn orthonormalize_and_rotate_preserve_valid_attachment() {
        let (f, u) = orthonormalize_frame([1.0, 2.0, 0.5], [1.0, 2.0, 0.5]);
        let att = Attachment {
            pos: [0.0, 0.0, 0.0],
            forward: f,
            up: u,
            radius: 1.0,
        };
        att.validate().unwrap();
        assert!(Vec3::from_array(f).dot(Vec3::from_array(u)).abs() < 1e-5);

        let (rf, ru) = rotate_frame([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], 2, 90.0);
        assert!((rf[0] + 1.0).abs() < 1e-4);
        assert!(Vec3::from_array(rf).dot(Vec3::from_array(ru)).abs() < 1e-5);
    }

    #[test]
    fn local_to_world_frame_inverts_affine_model_point_sampler() {
        // World -> Local: scale by 0.5, rotate 90 deg around Z, translate.
        let world_to_local = |w: [f32; 3]| -> Option<[f32; 3]> {
            Some([
                -0.5 * (w[1] - 20.0) + 1.0,
                0.5 * (w[0] - 10.0) + 2.0,
                0.5 * (w[2] - 30.0) + 3.0,
            ])
        };
        let mapper = LocalToWorldFrame::from_sampler([12.0, 18.0, 28.0], world_to_local).unwrap();
        let test_world = [16.0, 24.0, 36.0];
        let local = world_to_local(test_world).unwrap();
        let recovered = mapper.map_point(local);
        for i in 0..3 {
            assert!((recovered[i] - test_world[i]).abs() < 1e-4, "axis {i}");
        }
    }

    #[test]
    fn raycast_hit_converts_to_local_and_selects_node() {
        let mut st = ModelInspectorState::default();
        st.attachment.forward = [0.0, 1.0, 0.0];
        let model = sample_model();
        apply_raycast_hit(
            &mut st,
            &model,
            (2, 18.5, [100.0, 200.0, 50.0], [0.0, 0.0, 1.0]),
            |_| Some([1.5, 6.25, 2.75]),
            |_| Some([0.0, 0.0, 2.0]),
        )
        .unwrap();
        assert_eq!(st.selected_node, Some(2));
        assert_eq!(st.attachment.pos, [1.5, 6.25, 2.75]);
        assert!((st.attachment.up[2] - 1.0).abs() < 1e-5);
        assert!(st.preview_dirty);
        assert_eq!(st.last_hit.as_ref().unwrap().node_name, "##SightNode");
    }

    #[test]
    fn inspecting_lifecycle_toggles_only_when_tab_and_window_open() {
        let mut st = ModelInspectorState::default();
        let mut calls = Vec::new();
        let mut refs = Vec::new();

        sync_inspecting_state(&mut st, false, |v| calls.push(v), |r| refs.push(r));
        assert!(calls.is_empty());

        sync_inspecting_state(&mut st, true, |v| calls.push(v), |r| refs.push(r));
        assert_eq!(calls, vec![true]);
        assert_eq!(refs, vec![0x14]);

        st.preview_active = true;
        st.preview_dirty = true;
        sync_inspecting_state(&mut st, false, |v| calls.push(v), |r| refs.push(r));
        assert_eq!(calls, vec![true, false]);
        assert!(!st.preview_active);
        assert!(!st.preview_dirty);
    }

    #[test]
    fn rejects_invalid_clipboard_and_traversal() {
        assert!(parse_socket_import("").is_err());
        assert!(parse_socket_import(r#"scene.define("../bad.nif",{name="optic",pos={x=0,y=0,z=0},forward={x=0,y=1,z=0},up={x=0,y=0,z=1},radius=1})"#).is_err());
    }
}
