//! Code-mod API 0.3 Pillar 3 (Phase 3C) domain types, validation, budgets,
//! and host bridge. API 0.3.1 adds bounded post-processing to Render FX.

mod shader;
pub use shader::SandboxedModPostWgsl;

use crate::modifiers::{LayerName, OwnerScope};
use crate::owned_handles::HandleToken;
use crate::phase2a::validate_vec3;
use crate::phase2b1::Rgba;
use crate::ScopeEvent;

/// Hard per-mod and global quotas.
pub const MAX_POST_SHADERS_PER_MOD: usize = 4;
pub const MAX_GLOBAL_POST_SHADERS: usize = 4;
pub const MAX_WGSL_SOURCE_BYTES: usize = 16 * 1024;
pub const MAX_POST_SHADER_PARAMS: usize = 32;

pub const MAX_RENDER_CAMERAS_PER_MOD: usize = 4;
pub const MAX_GLOBAL_RENDER_CAMERAS: usize = 6;
pub const MAX_HUD_RTTS_PER_MOD: usize = 4;
pub const MIN_RTT_DIM: u32 = 64;
pub const MAX_RTT_DIM: u32 = 512;
pub const MIN_RTT_FOV_DEG: f32 = 15.0;
pub const MAX_RTT_FOV_DEG: f32 = 120.0;
pub const MIN_RTT_UPDATE_HZ: f32 = 1.0;
pub const MAX_RTT_UPDATE_HZ: f32 = 60.0;

/// Bounded asynchronous RTT camera JPEG capture limits (`vfx-render-v04::capture-render-camera`).
pub const MIN_CAMERA_CAPTURE_DIM: u32 = 16;
pub const MAX_CAMERA_CAPTURE_WIDTH: u32 = 640;
pub const MAX_CAMERA_CAPTURE_HEIGHT: u32 = 360;
pub const MIN_CAMERA_CAPTURE_JPEG_QUALITY: u8 = 30;
pub const MAX_CAMERA_CAPTURE_JPEG_QUALITY: u8 = 90;
pub const DEFAULT_CAMERA_CAPTURE_JPEG_QUALITY: u8 = 75;
/// Hard cap on encoded JPEG frame bytes (fits cleanly inside `external-bridge`'s 256 KiB WS cap).
pub const MAX_CAMERA_CAPTURE_PAYLOAD_BYTES: usize = 200 * 1024;
pub const MAX_CAMERA_CAPTURES_PER_SEC_PER_MOD: usize = 15;
pub const MAX_CAMERA_CAPTURES_IN_FLIGHT_PER_MOD: usize = 2;

pub const MAX_MATERIAL_LAYERS_PER_MOD: usize = 32;
pub const MAX_RENDER_KEY_BYTES: usize = 64;
pub const MAX_RENDER_LABEL_BYTES: usize = 64;

/// Layer target prefix in `ScopeState` so `clear-material-override-layer`
/// never touches same-named layers in other subsystems.
pub const MATERIAL_LAYER_TARGET_PREFIX: &str = "render_fx.material";

/// Specification for a sandboxed WGSL post-process shader (`register-post-shader`).
#[derive(Clone, Debug, PartialEq)]
pub struct PostShaderSpec {
    pub shader_key: String,
    pub program: std::sync::Arc<SandboxedModPostWgsl>,
    pub priority: i32,
    pub params: Vec<f32>,
}

/// Specification for a secondary Render-to-Texture (RTT) camera (`create-render-camera`).
#[derive(Clone, Debug, PartialEq)]
pub struct RenderCameraSpec {
    pub camera_key: String,
    pub pos: [f32; 3],
    pub rot: [f32; 4],
    pub fov_deg: f32,
    pub width: u32,
    pub height: u32,
    pub update_hz: f32,
}

/// Specification for bounded asynchronous JPEG readback of an owned RTT camera
/// (`vfx-render-v04::capture-render-camera`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraCaptureSpec {
    pub max_width: u32,
    pub max_height: u32,
    pub jpeg_quality: u8,
}

impl Default for CameraCaptureSpec {
    fn default() -> Self {
        Self {
            max_width: MAX_CAMERA_CAPTURE_WIDTH,
            max_height: MAX_CAMERA_CAPTURE_HEIGHT,
            jpeg_quality: DEFAULT_CAMERA_CAPTURE_JPEG_QUALITY,
        }
    }
}

/// Completed RTT camera capture frame delivered strictly to the requesting mod
/// generation via `on-render-camera-frame`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderCameraFrameEvent {
    pub owner_mod_id: String,
    pub owner_generation: u64,
    pub request_id: u64,
    pub cam_handle: u64,
    pub width: u32,
    pub height: u32,
    pub jpeg_bytes: Vec<u8>,
    pub error: Option<String>,
}

/// Per-mod sliding 1-second rate limiter for `capture-render-camera`.
#[derive(Default, Debug)]
pub struct CameraCaptureLimiter {
    recent: std::collections::BTreeMap<String, std::collections::VecDeque<std::time::Instant>>,
}

impl CameraCaptureLimiter {
    /// Enforce `MAX_CAMERA_CAPTURES_PER_SEC_PER_MOD` over a sliding 1-second window.
    pub fn check_and_record(
        &mut self,
        mod_id: &str,
        now: std::time::Instant,
    ) -> Result<(), String> {
        let window = std::time::Duration::from_secs(1);
        let q = self.recent.entry(mod_id.to_owned()).or_default();
        while q
            .front()
            .is_some_and(|&ts| now.saturating_duration_since(ts) >= window)
        {
            q.pop_front();
        }
        if q.len() >= MAX_CAMERA_CAPTURES_PER_SEC_PER_MOD {
            return Err(format!(
                "render-camera capture rate limit exceeded (max {MAX_CAMERA_CAPTURES_PER_SEC_PER_MOD}/s per mod)"
            ));
        }
        q.push_back(now);
        Ok(())
    }

    pub fn clear_mod(&mut self, mod_id: &str) {
        self.recent.remove(mod_id);
    }
}

/// Specification for displaying an RTT camera inside a 2D HUD PiP frame (`bind-render-camera-to-hud`).
#[derive(Clone, Debug, PartialEq)]
pub struct HudRttSpec {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub border_color: Option<Rgba>,
    pub border_width: f32,
    pub z_order: i32,
    pub label: Option<String>,
}

/// Target selector for a layered PBR material override (`set-material-override-layer`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MaterialTarget {
    WorldRef(u32),
    MeshHandle(HandleToken),
    Form(u32),
    GlobalWetness,
}

/// Layered PBR material override parameters (`set-material-override-layer`).
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialOverrideSpec {
    pub target: MaterialTarget,
    pub roughness_scale: Option<f32>,
    pub metallic_override: Option<f32>,
    pub wetness: Option<f32>,
    pub snow_amount: Option<f32>,
    pub emissive_color: Option<Rgba>,
    pub emissive_pulse_hz: Option<f32>,
    pub hologram_dissolve: Option<f32>,
}

/// Last completed render frame in game coordinates. No synthetic mount fallback.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodePose {
    pub pos: [f32; 3],
    pub forward: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerView {
    pub camera: NodePose,
    pub fov_deg: f32,
    pub is_aiming: bool,
    pub aim_blend: f32,
    pub weapon_drawn: bool,
    pub weapon_form: Option<u32>,
    pub weapon_editor_id: Option<String>,
    pub crosshair_ref: Option<u32>,
    pub crosshair_dist: Option<f32>,
    pub crosshair_point: Option<[f32; 3]>,
    pub has_scope: bool,
    pub scope_fov_deg: Option<f32>,
    pub sighting_node: Option<NodePose>,
}

/// [design] Camera-local, visual-only offsets share the session layer quota.
pub const VIEWMODEL_TARGET: &str = "input_camera.viewmodel";
pub const MAX_VIEWMODEL_OFFSET: f32 = 128.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewmodelOffset {
    pub offset: [f32; 3],
    pub rotation_deg: [f32; 3],
    pub blend: f32,
}

impl ViewmodelOffset {
    pub fn validate(self) -> Result<Self, String> {
        use crate::phase2a::{validate_range, validate_vec3_max_mag};
        validate_vec3_max_mag(self.offset, MAX_VIEWMODEL_OFFSET, "offset")?;
        for angle in self.rotation_deg {
            validate_range(angle, -180.0, 180.0, "rotation-deg")?;
        }
        validate_range(self.blend, 0.0, 1.0, "blend")?;
        Ok(self)
    }
}

/// Committed Phase 3C command emitted by a guest call transaction.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase3cCommand {
    RegisterPostShader {
        token: HandleToken,
        spec: PostShaderSpec,
    },
    UpdatePostShaderUniforms {
        token: HandleToken,
        params: Vec<f32>,
        enabled: bool,
    },
    RemovePostShader {
        token: HandleToken,
    },
    CreateRenderCamera {
        token: HandleToken,
        spec: RenderCameraSpec,
    },
    UpdateRenderCamera {
        token: HandleToken,
        pos: [f32; 3],
        rot: [f32; 4],
        fov_deg: f32,
        enabled: bool,
    },
    BindRenderCameraToHud {
        hud_token: HandleToken,
        cam_token: HandleToken,
        rect: HudRttSpec,
    },
    CameraShader { camera: HandleToken, shader: HandleToken },
    CapturePipboy(bool),
    HudHidden { element: &'static str, hidden: bool },
    PipboyCamera(Option<HandleToken>),
    ViewmodelOffset {
        layer: LayerName,
        spec: Option<ViewmodelOffset>,
    },
    SuppressVanillaScope(bool),
    BindRenderCameraToMesh {
        cam_token: HandleToken,
        mesh_token: HandleToken,
        part_name: Option<String>,
    },
    DestroyRenderCamera {
        token: HandleToken,
    },
    CaptureRenderCamera {
        request_id: u64,
        cam_token: HandleToken,
        spec: CameraCaptureSpec,
    },
    SetMaterialOverrideLayer {
        layer: LayerName,
        spec: MaterialOverrideSpec,
    },
    ClearMaterialOverrideLayer {
        layer: LayerName,
    },
}

/// Action delivered to [`Phase3cHost`] in exact chronological order.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase3cAction {
    Command {
        owner: OwnerScope,
        command: Phase3cCommand,
    },
    Scope(ScopeEvent),
}

/// Independent per-registration ceilings [design, #7469]. No guest setter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderLimit {
    Trips,
    Textures,
    Statements,
    Expressions,
}

impl ShaderLimit {
    pub fn choices(self) -> [usize; 5] {
        match self {
            Self::Trips | Self::Textures => [16, 32, 64, 128, 256],
            Self::Statements => [256, 512, 1024, 2048, 4096],
            Self::Expressions => [512, 1024, 2048, 4096, 8192],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderBudget([u8; 4]);

impl Default for ShaderBudget {
    fn default() -> Self { Self([2; 4]) }
}

impl ShaderBudget {
    pub fn value(self, limit: ShaderLimit) -> usize {
        limit.choices()[self.0[limit as usize] as usize]
    }

    pub fn set(&mut self, limit: ShaderLimit, value: usize) -> bool {
        let Some(index) = limit.choices().iter().position(|&n| n == value) else { return false };
        self.0[limit as usize] = index as u8;
        true
    }
}

/// Host bridge for Phase 3C (`render-fx`).
pub trait Phase3cHost: Send + Sync {
    fn player_view(&self) -> Option<PlayerView> { None }
    fn shader_budget(&self) -> ShaderBudget { ShaderBudget::default() }

    fn apply_actions(&self, actions: &[Phase3cAction]);

    /// Return the committed handle token if `mod_id` has an active post-shader with `shader_key`.
    fn post_shader_token(&self, _mod_id: &str, _shader_key: &str) -> Option<HandleToken> {
        None
    }

    /// Return the committed handle token if `mod_id` has an active RTT camera with `camera_key`.
    fn render_camera_token(&self, _mod_id: &str, _camera_key: &str) -> Option<HandleToken> {
        None
    }

    /// Number of currently active material override layers owned by `mod_id`.
    fn material_layer_count(&self, _mod_id: &str) -> usize {
        0
    }

    /// Whether `mod_id` currently owns a material override layer named `layer`.
    fn has_material_layer(&self, _mod_id: &str, _layer: &str) -> bool {
        false
    }

    /// Drain handles reported as failed/finished by the engine (e.g., Naga validation failure).
    fn drain_finished_handles(&self) -> Vec<(OwnerScope, HandleToken)> {
        Vec::new()
    }

    /// Number of currently in-flight RTT camera capture requests owned by `owner`.
    fn in_flight_camera_captures(&self, _owner: &OwnerScope) -> usize {
        0
    }
}

pub fn validate_render_key(label: &str, key: &str) -> Result<String, String> {
    if key.is_empty() || key.len() > MAX_RENDER_KEY_BYTES {
        return Err(format!(
            "{label} must be 1..={MAX_RENDER_KEY_BYTES} ASCII bytes"
        ));
    }
    if !key
        .bytes()
        .all(|b| b.is_ascii_graphic() && b != b'/' && b != b'\\')
    {
        return Err(format!(
            "{label} must contain printable non-whitespace ASCII without slashes"
        ));
    }
    Ok(key.to_owned())
}

pub fn validate_quat(label: &str, q: [f32; 4]) -> Result<[f32; 4], String> {
    if !q.iter().all(|v| v.is_finite()) {
        return Err(format!("{label} must contain finite components"));
    }
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len_sq < 1e-8 {
        return Err(format!("{label} cannot be a zero-length quaternion"));
    }
    let inv = 1.0 / len_sq.sqrt();
    Ok([q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv])
}

pub fn validate_rgba(label: &str, c: Rgba) -> Result<Rgba, String> {
    if !c.r.is_finite() || !c.g.is_finite() || !c.b.is_finite() || !c.a.is_finite() {
        return Err(format!("{label} components must be finite"));
    }
    Ok(Rgba {
        r: c.r.clamp(0.0, 1.0),
        g: c.g.clamp(0.0, 1.0),
        b: c.b.clamp(0.0, 1.0),
        a: c.a.clamp(0.0, 1.0),
    })
}

pub fn validate_params(params: &[f32]) -> Result<Vec<f32>, String> {
    if params.len() > MAX_POST_SHADER_PARAMS {
        return Err(format!(
            "params length {} exceeds maximum {MAX_POST_SHADER_PARAMS}",
            params.len()
        ));
    }
    for (idx, &v) in params.iter().enumerate() {
        if !v.is_finite() {
            return Err(format!("params[{idx}] must be finite"));
        }
    }
    Ok(params.to_vec())
}

pub(crate) fn compile_post_shader(
    shader_key: String,
    source: &str,
    priority: i32,
    params: &[f32],
    budget: ShaderBudget,
) -> Result<PostShaderSpec, String> {
    let params = validate_params(params)?;
    let program = shader::validate_and_sandbox_mod_post_wgsl(source, budget)?;
    Ok(PostShaderSpec {
        shader_key,
        program: std::sync::Arc::new(program),
        priority,
        params,
    })
}

pub fn validate_render_camera_spec(spec: &RenderCameraSpec) -> Result<RenderCameraSpec, String> {
    let camera_key = validate_render_key("camera-key", &spec.camera_key)?;
    validate_vec3(spec.pos, "pos")?;
    let rot = validate_quat("rot", spec.rot)?;
    if !spec.fov_deg.is_finite()
        || !(MIN_RTT_FOV_DEG..=MAX_RTT_FOV_DEG).contains(&spec.fov_deg)
    {
        return Err(format!(
            "fov-deg must be in {MIN_RTT_FOV_DEG}..={MAX_RTT_FOV_DEG}"
        ));
    }
    if !(MIN_RTT_DIM..=MAX_RTT_DIM).contains(&spec.width) {
        return Err(format!("width must be in {MIN_RTT_DIM}..={MAX_RTT_DIM}"));
    }
    if !(MIN_RTT_DIM..=MAX_RTT_DIM).contains(&spec.height) {
        return Err(format!("height must be in {MIN_RTT_DIM}..={MAX_RTT_DIM}"));
    }
    if !spec.update_hz.is_finite()
        || !(MIN_RTT_UPDATE_HZ..=MAX_RTT_UPDATE_HZ).contains(&spec.update_hz)
    {
        return Err(format!(
            "update-hz must be in {MIN_RTT_UPDATE_HZ}..={MAX_RTT_UPDATE_HZ}"
        ));
    }
    Ok(RenderCameraSpec {
        camera_key,
        pos: spec.pos,
        rot,
        fov_deg: spec.fov_deg,
        width: spec.width,
        height: spec.height,
        update_hz: spec.update_hz,
    })
}

pub fn validate_hud_rtt_spec(spec: &HudRttSpec) -> Result<HudRttSpec, String> {
    for (name, v) in [("x", spec.x), ("y", spec.y), ("w", spec.w), ("h", spec.h)] {
        if !v.is_finite() {
            return Err(format!("hud-rtt {name} must be finite"));
        }
    }
    if !(0.0..=1.0).contains(&spec.x) || !(0.0..=1.0).contains(&spec.y) {
        return Err("hud-rtt x and y must be in 0.0..=1.0".into());
    }
    if spec.w <= 0.0 || spec.w > 1.0 || spec.h <= 0.0 || spec.h > 1.0 {
        return Err("hud-rtt w and h must be in (0.0, 1.0]".into());
    }
    if !spec.border_width.is_finite() || spec.border_width < 0.0 || spec.border_width > 16.0 {
        return Err("hud-rtt border-width must be in 0.0..=16.0".into());
    }
    let border_color = match spec.border_color {
        Some(c) => Some(validate_rgba("border-color", c)?),
        None => None,
    };
    let label = match &spec.label {
        Some(s) => {
            if s.len() > MAX_RENDER_LABEL_BYTES {
                return Err(format!(
                    "hud-rtt label exceeds {MAX_RENDER_LABEL_BYTES} bytes"
                ));
            }
            if s.bytes().any(|b| b < 0x20 || b == 0x7F) {
                return Err("hud-rtt label cannot contain control characters".into());
            }
            Some(s.clone())
        }
        None => None,
    };
    Ok(HudRttSpec {
        x: spec.x,
        y: spec.y,
        w: spec.w,
        h: spec.h,
        border_color,
        border_width: spec.border_width,
        z_order: spec.z_order,
        label,
    })
}

pub fn validate_part_name(part_name: &Option<String>) -> Result<Option<String>, String> {
    match part_name {
        None => Ok(None),
        Some(s) => {
            if s.is_empty() || s.len() > MAX_RENDER_KEY_BYTES {
                return Err(format!(
                    "part-name must be 1..={MAX_RENDER_KEY_BYTES} bytes"
                ));
            }
            if s.bytes().any(|b| b < 0x20 || b == 0x7F) {
                return Err("part-name cannot contain control characters".into());
            }
            Ok(Some(s.clone()))
        }
    }
}

pub fn validate_material_override_spec(
    spec: &MaterialOverrideSpec,
) -> Result<MaterialOverrideSpec, String> {
    match spec.target {
        MaterialTarget::WorldRef(0) => {
            return Err("material target world-ref cannot be 0".into());
        }
        MaterialTarget::Form(0) => {
            return Err("material target form cannot be 0".into());
        }
        MaterialTarget::WorldRef(_)
        | MaterialTarget::MeshHandle(_)
        | MaterialTarget::Form(_)
        | MaterialTarget::GlobalWetness => {}
    }
    let roughness_scale = match spec.roughness_scale {
        Some(v) => {
            if !v.is_finite() || !(0.0..=4.0).contains(&v) {
                return Err("roughness-scale must be finite in 0.0..=4.0".into());
            }
            Some(v)
        }
        None => None,
    };
    let metallic_override = match spec.metallic_override {
        Some(v) => {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err("metallic-override must be finite in 0.0..=1.0".into());
            }
            Some(v)
        }
        None => None,
    };
    let wetness = match spec.wetness {
        Some(v) => {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err("wetness must be finite in 0.0..=1.0".into());
            }
            Some(v)
        }
        None => None,
    };
    let snow_amount = match spec.snow_amount {
        Some(v) => {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err("snow-amount must be finite in 0.0..=1.0".into());
            }
            Some(v)
        }
        None => None,
    };
    let emissive_color = match spec.emissive_color {
        Some(c) => {
            if !c.r.is_finite() || !c.g.is_finite() || !c.b.is_finite() || !c.a.is_finite() {
                return Err("emissive-color components must be finite".into());
            }
            Some(Rgba {
                r: c.r.clamp(0.0, 20.0),
                g: c.g.clamp(0.0, 20.0),
                b: c.b.clamp(0.0, 20.0),
                a: c.a.clamp(0.0, 1.0),
            })
        }
        None => None,
    };
    let emissive_pulse_hz = match spec.emissive_pulse_hz {
        Some(v) => {
            if !v.is_finite() || !(0.0..=30.0).contains(&v) {
                return Err("emissive-pulse-hz must be finite in 0.0..=30.0".into());
            }
            Some(v)
        }
        None => None,
    };
    let hologram_dissolve = match spec.hologram_dissolve {
        Some(v) => {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err("hologram-dissolve must be finite in 0.0..=1.0".into());
            }
            Some(v)
        }
        None => None,
    };
    Ok(MaterialOverrideSpec {
        target: spec.target,
        roughness_scale,
        metallic_override,
        wetness,
        snow_amount,
        emissive_color,
        emissive_pulse_hz,
        hologram_dissolve,
    })
}

/// Validate and clamp a `CameraCaptureSpec`.
/// - `max_width` / `max_height`: `0` selects the hard ceiling (`640` / `360`); values in
///   `1..MIN_CAMERA_CAPTURE_DIM` are rejected; values above the ceiling are clamped down.
/// - `jpeg_quality`: `0` selects `DEFAULT_CAMERA_CAPTURE_JPEG_QUALITY` (`75`); non-zero
///   values outside `30..=90` are rejected.
pub fn validate_camera_capture_spec(spec: &CameraCaptureSpec) -> Result<CameraCaptureSpec, String> {
    let max_width = if spec.max_width == 0 {
        MAX_CAMERA_CAPTURE_WIDTH
    } else if spec.max_width < MIN_CAMERA_CAPTURE_DIM {
        return Err(format!(
            "max-width must be 0 or in {MIN_CAMERA_CAPTURE_DIM}..={MAX_CAMERA_CAPTURE_WIDTH}"
        ));
    } else {
        spec.max_width.min(MAX_CAMERA_CAPTURE_WIDTH)
    };
    let max_height = if spec.max_height == 0 {
        MAX_CAMERA_CAPTURE_HEIGHT
    } else if spec.max_height < MIN_CAMERA_CAPTURE_DIM {
        return Err(format!(
            "max-height must be 0 or in {MIN_CAMERA_CAPTURE_DIM}..={MAX_CAMERA_CAPTURE_HEIGHT}"
        ));
    } else {
        spec.max_height.min(MAX_CAMERA_CAPTURE_HEIGHT)
    };
    let jpeg_quality = if spec.jpeg_quality == 0 {
        DEFAULT_CAMERA_CAPTURE_JPEG_QUALITY
    } else if !(MIN_CAMERA_CAPTURE_JPEG_QUALITY..=MAX_CAMERA_CAPTURE_JPEG_QUALITY)
        .contains(&spec.jpeg_quality)
    {
        return Err(format!(
            "jpeg-quality must be 0 or in {MIN_CAMERA_CAPTURE_JPEG_QUALITY}..={MAX_CAMERA_CAPTURE_JPEG_QUALITY}"
        ));
    } else {
        spec.jpeg_quality
    };
    Ok(CameraCaptureSpec {
        max_width,
        max_height,
        jpeg_quality,
    })
}

/// Compute aspect-preserving output dimensions for a captured RTT texture.
/// Never upscales above `(src_w, src_h)` and always fits within
/// `(spec.max_width.min(640), spec.max_height.min(360))`.
pub fn resolve_camera_capture_dims(
    src_w: u32,
    src_h: u32,
    spec: &CameraCaptureSpec,
) -> Option<(u32, u32)> {
    if src_w == 0 || src_h == 0 {
        return None;
    }
    let cap_w = if spec.max_width == 0 {
        MAX_CAMERA_CAPTURE_WIDTH
    } else {
        spec.max_width.min(MAX_CAMERA_CAPTURE_WIDTH)
    }
    .max(1);
    let cap_h = if spec.max_height == 0 {
        MAX_CAMERA_CAPTURE_HEIGHT
    } else {
        spec.max_height.min(MAX_CAMERA_CAPTURE_HEIGHT)
    }
    .max(1);
    if src_w <= cap_w && src_h <= cap_h {
        return Some((src_w, src_h));
    }
    let scale = (f64::from(cap_w) / f64::from(src_w)).min(f64::from(cap_h) / f64::from(src_h));
    let dst_w = ((f64::from(src_w) * scale).round() as u32).clamp(1, cap_w);
    let dst_h = ((f64::from(src_h) * scale).round() as u32).clamp(1, cap_h);
    Some((dst_w, dst_h))
}

#[cfg(test)]
mod camera_capture_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn validate_camera_capture_spec_bounds_and_clamping() {
        // Zeros default to hard ceilings and default quality 75.
        let def = validate_camera_capture_spec(&CameraCaptureSpec {
            max_width: 0,
            max_height: 0,
            jpeg_quality: 0,
        })
        .unwrap();
        assert_eq!(def.max_width, MAX_CAMERA_CAPTURE_WIDTH);
        assert_eq!(def.max_height, MAX_CAMERA_CAPTURE_HEIGHT);
        assert_eq!(def.jpeg_quality, DEFAULT_CAMERA_CAPTURE_JPEG_QUALITY);

        // Oversized dimensions clamp cleanly to 640x360.
        let clamped = validate_camera_capture_spec(&CameraCaptureSpec {
            max_width: 3840,
            max_height: 2160,
            jpeg_quality: 80,
        })
        .unwrap();
        assert_eq!(clamped.max_width, 640);
        assert_eq!(clamped.max_height, 360);
        assert_eq!(clamped.jpeg_quality, 80);

        // Below-minimum non-zero dimensions are rejected.
        assert!(validate_camera_capture_spec(&CameraCaptureSpec {
            max_width: 8,
            max_height: 128,
            jpeg_quality: 75,
        })
        .is_err());
        assert!(validate_camera_capture_spec(&CameraCaptureSpec {
            max_width: 128,
            max_height: 15,
            jpeg_quality: 75,
        })
        .is_err());

        // Quality outside 30..=90 (when non-zero) is rejected.
        assert!(validate_camera_capture_spec(&CameraCaptureSpec {
            max_width: 320,
            max_height: 180,
            jpeg_quality: 29,
        })
        .is_err());
        assert!(validate_camera_capture_spec(&CameraCaptureSpec {
            max_width: 320,
            max_height: 180,
            jpeg_quality: 91,
        })
        .is_err());
        assert!(validate_camera_capture_spec(&CameraCaptureSpec {
            max_width: 320,
            max_height: 180,
            jpeg_quality: 30,
        })
        .is_ok());
        assert!(validate_camera_capture_spec(&CameraCaptureSpec {
            max_width: 320,
            max_height: 180,
            jpeg_quality: 90,
        })
        .is_ok());
    }

    #[test]
    fn resolve_camera_capture_dims_preserves_aspect_and_never_upscales() {
        let spec = CameraCaptureSpec {
            max_width: 640,
            max_height: 360,
            jpeg_quality: 75,
        };
        assert_eq!(resolve_camera_capture_dims(0, 256, &spec), None);
        // Never upscales a 256x256 RTT camera.
        assert_eq!(resolve_camera_capture_dims(256, 256, &spec), Some((256, 256)));
        // 512x512 RTT camera fits within 640x360 -> 360x360.
        assert_eq!(resolve_camera_capture_dims(512, 512, &spec), Some((360, 360)));
        // 512x256 with tight 320x240 cap -> 320x160.
        let tight = CameraCaptureSpec {
            max_width: 320,
            max_height: 240,
            jpeg_quality: 75,
        };
        assert_eq!(resolve_camera_capture_dims(512, 256, &tight), Some((320, 160)));
    }

    #[test]
    fn camera_capture_limiter_enforces_per_mod_sliding_window() {
        let mut limiter = CameraCaptureLimiter::default();
        let t0 = Instant::now();
        for i in 0..MAX_CAMERA_CAPTURES_PER_SEC_PER_MOD {
            assert!(
                limiter
                    .check_and_record("mod-a", t0 + Duration::from_millis(i as u64 * 10))
                    .is_ok(),
                "request {i} should succeed"
            );
        }
        // 16th capture within 1s is rejected for mod-a, but mod-b has its own quota.
        assert!(limiter
            .check_and_record("mod-a", t0 + Duration::from_millis(500))
            .is_err());
        assert!(limiter
            .check_and_record("mod-b", t0 + Duration::from_millis(500))
            .is_ok());
        // After 1s has elapsed since the oldest entry, mod-a can capture again.
        assert!(limiter
            .check_and_record("mod-a", t0 + Duration::from_millis(1005))
            .is_ok());
    }
}
