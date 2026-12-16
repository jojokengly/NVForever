--!strict
-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Dynamic Rain & Wetness Overhaul (Code Mods 0.3.1 / Luau)
-- [design] Follow Mojave leaves fair skies alone. Rain drives the engine's
-- global surface water level, while overhead cover only affects the camera
-- and local sound. See ENGINE-EXPANSION-API.md, Weather, decals and lights.

local PLAYER_REF = 0x14
local DEFAULT_MOJAVE_WORLD_ID = 0x000DA726 -- docs/spec-notes/save-files.md, WastelandNV

local LAYER_WEATHER = "rain-overhaul-weather"
local LAYER_POST = "rain-overhaul-post"
local LAYER_WETNESS = "rain-overhaul-wetness"
local LAYER_MUSIC = "rain-overhaul-music"
local LAYER_REVERB = "rain-overhaul-reverb"

local RAIN_WAV = "assets/audio/rain_loop.wav"
local WIND_WAV = "assets/audio/wind_howl.wav"
local THUNDER_WAV = "assets/audio/thunder_crack.wav"
local RAD_THUNDER_WAV = "assets/audio/rad_thunder.wav"
local UI_CLICK_WAV = "assets/audio/ui_switch.wav"

local TICK_DT = 1.0 / 60.0
local TRANSITION_SECS_NORMAL = 4.5
local NATURAL_FADE_IN_SECS = 10.0
local NATURAL_FADE_OUT_SECS = 10.0
local RESUME_NATURAL_FADE_SECS = 3.5

-- Lens coordinates have their origin at the top left. Work in screen heights
-- so a bead stays round at any aspect ratio. Only the trail extends above it.
local RAIN_LENS_WGSL = [[
fn lens_hash(p: vec2f) -> f32 {
    let q = fract(p.xyx * vec3f(0.1031, 0.1030, 0.0973));
    let v = q + dot(q, q.yzx + 33.33);
    return fract((v.x + v.y) * v.z);
}

// Return the local refraction slope, coverage and reflected key light.
fn lens_layer(p: vec2f, time_s: f32, grid: vec2f, speed: f32, radius: f32,
              tail: f32, pixel: f32, load_factor: f32) -> vec4f {
    let lane = floor(p.x * grid.x);
    let seed = lens_hash(vec2f(lane, grid.y));
    let clock = time_s * speed * (0.65 + 0.7 * seed);
    // d(travel)/d(clock) = 1 - 0.94*cos(...), always positive.
    // Advect the entire column, never reset a bead at an on-screen row edge.
    let travel = clock - (0.94 / 13.0) * sin(13.0 * clock + seed * 51.0);
    let row = p.y * grid.y - travel - seed * 31.0;
    let key = vec2f(lane, floor(row));
    let rnd = lens_hash(key + vec2f(7.7, 43.1));
    let size_seed = fract(rnd * 71.83);
    let visibility = smoothstep(0.0, 0.18, load_factor - rnd);
    let r = radius * (0.62 + 0.65 * size_seed);
    let slide = sin(p.y * 26.0 + rnd * 30.0) * 0.034;
    let cx = 0.5 + 0.39 * (fract(rnd * 19.7) - 0.5) + slide;
    let dx = (fract(p.x * grid.x) - cx) / grid.x;
    let dy = (fract(row) - 0.64) / grid.y;
    let q = vec2f(dx, dy / (1.0 + tail * 0.045)) / r;
    let d = length(q);
    let aa = clamp(pixel * 0.65 / r, 0.035, 0.55);
    let bead = 1.0 - smoothstep(1.0 - aa, 1.0 + aa, d);

    // dy < 0 is the wake. A taper and a narrow, broken film join the head.
    let along = max(-dy / r, 0.0);
    let fade = 1.0 - smoothstep(0.0, max(tail, 0.01), along);
    let width_r = 0.10 + 0.19 * fade + 0.035 * sin(p.y * 255.0 + seed * 37.0);
    let film = (1.0 - smoothstep(width_r, width_r + aa, abs(q.x))) *
               smoothstep(0.3, 1.0, along) * fade * (1.0 - bead);
    let rim = smoothstep(0.49, 0.92, d) * bead;
    let glint = 1.0 - smoothstep(0.06, 0.26 + aa, length(q + vec2f(0.39, 0.53)));
    let arc = rim * smoothstep(0.43, 0.91, dot(q, vec2f(-0.6, -0.8)));
    let normal_xy = q * bead * (0.48 + 0.52 * rim) + vec2f(q.x, -0.04) * film;
    return vec4f(normal_xy * r, bead + 0.42 * film,
                 0.60 * glint + 0.26 * arc + 0.025 * film - 0.13 * rim * max(q.y, 0.0)) * visibility;
}

fn mod_post(uv: vec2f, scene: vec4f, u: ModPostUniforms) -> vec4f {
    let scale = vec2f(u.resolution.x / max(u.resolution.y, 1.0), 1.0);
    let xy = (uv - vec2f(0.5)) * scale;
    let strength = u.params[0].x * smoothstep(0.075, 0.195, length(xy));
    if (strength < 0.001) { return scene; }

    let pixel = 1.0 / max(u.resolution.y, 1.0);
    let fill = 0.28 + u.params[0].x * 0.54 + u.params[0].y * 0.05;
    let slant = 0.055;
    let p = vec2f(xy.x - xy.y * slant, xy.y);
    let heavy = lens_layer(p, u.time, vec2f(7.0, 3.2), 0.225, 0.0105, 3.5, pixel, fill);
    let runners = lens_layer(p + vec2f(0.23, 0.41), u.time, vec2f(13.0, 5.3),
                             0.72, 0.0054, 11.0, pixel, fill);
    let mist = lens_layer(xy + vec2f(0.63, 0.17), u.time, vec2f(32.0, 18.0),
                          0.046, 0.00185, 0.0, pixel, fill * 0.82);
    let water = heavy + runners * 0.90 + mist * 0.63;
    let coverage = clamp(water.z, 0.0, 1.0);
    if (coverage < 0.001) { return scene; }
    let inset = vec2f(0.5 * pixel) / scale;
    let offset_uv = clamp(uv - water.xy * 1.85 / scale, inset, vec2f(1.0) - inset);
    let refracted = textureSampleLevel(scene_tex, scene_sampler, offset_uv, 0.0).rgb;
    let light = vec3f(0.83, 0.92, 1.0) * (0.58 + 0.42 * u.params[0].z);
    let result = mix(scene.rgb, refracted, strength * coverage) + light * (water.w * strength);
    return vec4f(max(result, vec3f(0.0)), scene.a);
}
]]

type RgbColor = { r: number, g: number, b: number }

type WeatherPreset = {
    id: string,
    label: string,
    layer_weight: number,
    sky_zenith: RgbColor,
    sky_horizon: RgbColor,
    sky_lower: RgbColor,
    sun_color: RgbColor,
    ambient_color: RgbColor,
    ambient_intensity: number,
    directional_color: RgbColor,
    directional_intensity: number,
    rtgi_tint: RgbColor,
    rtgi_bounce: number,
    fog_start: number,
    fog_end: number,
    fog_density: number,
    fog_color: RgbColor,
    cloud_speed: number,
    cloud_coverage: number,
    cloud_opacity: number,
    cloud_tint: RgbColor,
    wind_speed: number,
    wind_turbulence: number,
    precip_kind: PrecipitationKind,
    precip_density: number,
    precip_speed: number,
    precip_tint: RgbColor,
    vignette: number,
    ca: number,
    saturation: number,
    contrast: number,
    grade_tint: RgbColor,
    lightning_mul: number,
    bolt_color: RgbColor,
    flash_color: RgbColor,
    is_rad_storm: boolean,
    rain_volume: number,
    wind_volume: number,
    reverb_preset: string,
    reverb_wet_scale: number,
    reverb_occlusion: number,
}

local PRESETS: { [string]: WeatherPreset } = {
    mojave_sun = {
        id = "mojave_sun",
        label = "Mojave Sun",
        layer_weight = 0.55,
        sky_zenith = { r = 0.22, g = 0.45, b = 0.80 },
        sky_horizon = { r = 0.70, g = 0.78, b = 0.86 },
        sky_lower = { r = 0.60, g = 0.64, b = 0.68 },
        sun_color = { r = 1.00, g = 0.94, b = 0.80 },
        ambient_color = { r = 0.48, g = 0.52, b = 0.58 },
        ambient_intensity = 1.05,
        directional_color = { r = 1.00, g = 0.92, b = 0.78 },
        directional_intensity = 1.15,
        rtgi_tint = { r = 1.04, g = 1.00, b = 0.94 },
        rtgi_bounce = 1.05,
        fog_start = 1800.0,
        fog_end = 15000.0,
        fog_density = 0.10,
        fog_color = { r = 0.74, g = 0.78, b = 0.82 },
        cloud_speed = 0.45,
        cloud_coverage = 0.22,
        cloud_opacity = 0.32,
        cloud_tint = { r = 0.98, g = 0.96, b = 0.92 },
        wind_speed = 35.0,
        wind_turbulence = 0.15,
        precip_kind = "none",
        precip_density = 0.0,
        precip_speed = 0.2,
        precip_tint = { r = 1.0, g = 1.0, b = 1.0 },
        vignette = 0.05,
        ca = 0.0,
        saturation = 1.06,
        contrast = 1.03,
        grade_tint = { r = 1.02, g = 0.99, b = 0.94 },
        lightning_mul = 0.0,
        bolt_color = { r = 1.8, g = 2.6, b = 4.2 },
        flash_color = { r = 0.75, g = 0.88, b = 1.0 },
        is_rad_storm = false,
        rain_volume = 0.0,
        wind_volume = 0.08,
        reverb_preset = "none",
        reverb_wet_scale = 0.0,
        reverb_occlusion = 0.0,
    },
    gathering_storm = {
        id = "gathering_storm",
        label = "Gathering Storm",
        layer_weight = 0.92,
        sky_zenith = { r = 0.17, g = 0.23, b = 0.34 },
        sky_horizon = { r = 0.38, g = 0.44, b = 0.52 },
        sky_lower = { r = 0.30, g = 0.34, b = 0.40 },
        sun_color = { r = 0.68, g = 0.74, b = 0.82 },
        ambient_color = { r = 0.30, g = 0.34, b = 0.42 },
        ambient_intensity = 0.82,
        directional_color = { r = 0.66, g = 0.74, b = 0.84 },
        directional_intensity = 0.58,
        rtgi_tint = { r = 0.84, g = 0.92, b = 1.04 },
        rtgi_bounce = 0.90,
        fog_start = 420.0,
        fog_end = 5600.0,
        fog_density = 0.42,
        fog_color = { r = 0.36, g = 0.42, b = 0.50 },
        cloud_speed = 1.45,
        cloud_coverage = 0.76,
        cloud_opacity = 0.82,
        cloud_tint = { r = 0.46, g = 0.52, b = 0.60 },
        wind_speed = 110.0,
        wind_turbulence = 0.55,
        precip_kind = "rain",
        precip_density = 0.42,
        precip_speed = 1.25,
        precip_tint = { r = 0.78, g = 0.86, b = 0.98 },
        vignette = 0.16,
        ca = 0.02,
        saturation = 0.90,
        contrast = 1.08,
        grade_tint = { r = 0.88, g = 0.93, b = 1.00 },
        lightning_mul = 0.42,
        bolt_color = { r = 2.2, g = 3.2, b = 5.4 },
        flash_color = { r = 0.68, g = 0.84, b = 1.0 },
        is_rad_storm = false,
        rain_volume = 0.34,
        wind_volume = 0.28,
        reverb_preset = "mountains",
        reverb_wet_scale = 0.52,
        reverb_occlusion = 0.08,
    },
    downpour = {
        id = "downpour",
        label = "Torrential Downpour",
        layer_weight = 1.0,
        sky_zenith = { r = 0.09, g = 0.13, b = 0.21 },
        sky_horizon = { r = 0.22, g = 0.28, b = 0.37 },
        sky_lower = { r = 0.18, g = 0.22, b = 0.29 },
        sun_color = { r = 0.48, g = 0.58, b = 0.72 },
        ambient_color = { r = 0.22, g = 0.28, b = 0.38 },
        ambient_intensity = 0.76,
        directional_color = { r = 0.52, g = 0.64, b = 0.80 },
        directional_intensity = 0.42,
        rtgi_tint = { r = 0.74, g = 0.88, b = 1.08 },
        rtgi_bounce = 0.88,
        fog_start = 180.0,
        fog_end = 2600.0,
        fog_density = 0.68,
        fog_color = { r = 0.24, g = 0.30, b = 0.39 },
        cloud_speed = 2.35,
        cloud_coverage = 0.96,
        cloud_opacity = 0.95,
        cloud_tint = { r = 0.28, g = 0.34, b = 0.44 },
        wind_speed = 185.0,
        wind_turbulence = 0.92,
        precip_kind = "rain",
        precip_density = 1.45,
        precip_speed = 1.90,
        precip_tint = { r = 0.72, g = 0.84, b = 0.98 },
        vignette = 0.24,
        ca = 0.045,
        saturation = 0.82,
        contrast = 1.15,
        grade_tint = { r = 0.82, g = 0.90, b = 1.00 },
        lightning_mul = 1.0,
        bolt_color = { r = 3.2, g = 4.6, b = 7.5 },
        flash_color = { r = 0.72, g = 0.88, b = 1.0 },
        is_rad_storm = false,
        rain_volume = 0.68,
        wind_volume = 0.42,
        reverb_preset = "canyon",
        reverb_wet_scale = 0.95,
        reverb_occlusion = 0.16,
    },
    rad_storm = {
        id = "rad_storm",
        label = "Glowing Rad-Storm",
        layer_weight = 1.0,
        sky_zenith = { r = 0.11, g = 0.29, b = 0.15 },
        sky_horizon = { r = 0.32, g = 0.58, b = 0.24 },
        sky_lower = { r = 0.24, g = 0.42, b = 0.18 },
        sun_color = { r = 0.68, g = 0.96, b = 0.46 },
        ambient_color = { r = 0.24, g = 0.44, b = 0.22 },
        ambient_intensity = 0.88,
        directional_color = { r = 0.62, g = 0.92, b = 0.44 },
        directional_intensity = 0.60,
        rtgi_tint = { r = 0.68, g = 1.16, b = 0.58 },
        rtgi_bounce = 0.96,
        fog_start = 160.0,
        fog_end = 2300.0,
        fog_density = 0.74,
        fog_color = { r = 0.26, g = 0.48, b = 0.22 },
        cloud_speed = 2.05,
        cloud_coverage = 0.92,
        cloud_opacity = 0.90,
        cloud_tint = { r = 0.34, g = 0.58, b = 0.26 },
        wind_speed = 160.0,
        wind_turbulence = 0.85,
        precip_kind = "rad-storm",
        precip_density = 1.20,
        precip_speed = 1.60,
        precip_tint = { r = 0.48, g = 0.98, b = 0.42 },
        vignette = 0.28,
        ca = 0.085,
        saturation = 1.10,
        contrast = 1.14,
        grade_tint = { r = 0.78, g = 1.02, b = 0.74 },
        lightning_mul = 1.15,
        bolt_color = { r = 0.85, g = 6.5, b = 1.9 },
        flash_color = { r = 0.32, g = 0.92, b = 0.42 },
        is_rad_storm = true,
        rain_volume = 0.48,
        wind_volume = 0.48,
        reverb_preset = "hangar",
        reverb_wet_scale = 0.85,
        reverb_occlusion = 0.20,
    },
    dust_squall = {
        id = "dust_squall",
        label = "Dust Squall",
        layer_weight = 1.0,
        sky_zenith = { r = 0.54, g = 0.35, b = 0.18 },
        sky_horizon = { r = 0.82, g = 0.54, b = 0.27 },
        sky_lower = { r = 0.66, g = 0.42, b = 0.21 },
        sun_color = { r = 1.00, g = 0.70, b = 0.38 },
        ambient_color = { r = 0.42, g = 0.29, b = 0.18 },
        ambient_intensity = 0.86,
        directional_color = { r = 0.96, g = 0.66, b = 0.36 },
        directional_intensity = 0.74,
        rtgi_tint = { r = 1.08, g = 0.82, b = 0.56 },
        rtgi_bounce = 0.92,
        fog_start = 150.0,
        fog_end = 1850.0,
        fog_density = 0.80,
        fog_color = { r = 0.74, g = 0.48, b = 0.25 },
        cloud_speed = 2.60,
        cloud_coverage = 0.86,
        cloud_opacity = 0.90,
        cloud_tint = { r = 0.76, g = 0.50, b = 0.28 },
        wind_speed = 225.0,
        wind_turbulence = 1.15,
        precip_kind = "sandstorm",
        precip_density = 1.15,
        precip_speed = 1.75,
        precip_tint = { r = 0.88, g = 0.62, b = 0.34 },
        vignette = 0.30,
        ca = 0.05,
        saturation = 0.88,
        contrast = 1.08,
        grade_tint = { r = 1.00, g = 0.82, b = 0.58 },
        lightning_mul = 0.28,
        bolt_color = { r = 4.6, g = 2.8, b = 1.4 },
        flash_color = { r = 1.0, g = 0.68, b = 0.36 },
        is_rad_storm = false,
        rain_volume = 0.0,
        wind_volume = 0.64,
        reverb_preset = "city",
        reverb_wet_scale = 0.40,
        reverb_occlusion = 0.26,
    },
}

local CYCLE_ORDER = { "mojave_sun", "gathering_storm", "downpour", "rad_storm", "dust_squall" }

-- Config state
local cfg_mode = "natural"
local cfg_auto_cycle = false
local cfg_stage_duration = 45.0
local cfg_storm_cooldown_hours = 6.0
local cfg_wet_accum_rate = 0.12
local cfg_wet_dry_rate = 0.045
local cfg_lens_raindrops = true
local cfg_ground_puddles = true
local cfg_lightning_freq = 0.55
local cfg_storm_audio = true
local cfg_spatial_reverb = true
local cfg_panel_hotkey = "F10"
local cfg_start_demo_on_load = false

-- Worldspace & player spatial state
local mojave_world_id = DEFAULT_MOJAVE_WORLD_ID
local current_worldspace = 0
local has_valid_pose = false
local player_pos: Vec3 = { x = 0.0, y = 0.0, z = 0.0 }
local player_swimming = false

-- Vanilla weather telemetry (from `weather-tick`)
local last_weather_quantum: number? = nil
local current_game_hour = 12.0
local vanilla_fade = 1.0
local game_minutes_accum = 0.0
local storm_cooldown_hours = 0.0

-- Engine mode: "natural" | "manual" | "cycle" | "demo"
local engine_mode = "natural"
local natural_stage = "idle" -- "idle" | "gathering" | "peak" | "clearing" | "fading_out"
local natural_storm_kind = "downpour" -- "downpour" | "dust_squall" | "rad_storm"
local natural_stage_elapsed = 0.0
local natural_peak_duration = 42.0
local mod_weather_weight = 0.0

-- Blended preset state
local from_preset = PRESETS.gathering_storm
local target_preset_id = "gathering_storm"
local transition_progress = 1.0
local transition_duration = TRANSITION_SECS_NORMAL
local cycle_stage_elapsed = 0.0
local tick_count = 0

-- Wetness & debounced shelter state
local current_wetness = 0.0
local soak_override: number? = nil
local last_applied_wetness = -1.0
local wetness_layer_active = false
local is_sheltered = false
local shelter_candidate = false
local shelter_streak = 0

-- Camera-lens raindrop post-shader state
local lens_shader_handle: RenderFxOwnedHandle? = nil
local lens_intensity = 0.0
local last_sent_lens_intensity = -1.0
local lens_shader_enabled = false

-- Smooth manual changes and enable/disable transitions through the same layer.
local surface_level = 0.0

-- Active layer/audio/reverb bookkeeping
local weather_layer_active = false
local active_music_source = ""
local active_wind_handle: OwnedHandle? = nil
local last_reverb_key = ""
local last_reverb_pos: Vec3? = nil

-- Lightning & thunder state
local lightning_cooldown = 2.7
local active_flash_light: OwnedHandle? = nil
local active_thunder_sound: OwnedHandle? = nil
local flash_spec: LightSpec? = nil
local flash_age = 1.0
local flash_gain = 0.0
local last_lens_flash = 0.0
local elapsed_secs = 0.0
local pose_timer = 0.0
local fade_start_weight = 0.0
local demo_start_wetness = 0.0
local demo_start_weight = 0.0

type BoltSeg = { a: Vec3, b: Vec3, width: number, bolt_col: RgbColor }
local active_bolt: { BoltSeg } = {}

type PendingThunder = {
    delay: number,
    pos: Vec3,
    is_rad: boolean,
    volume: number,
    shock: number,
}
local pending_thunders: { PendingThunder } = {}

-- Demo sequence state (20-second automated showcase)
local demo_elapsed = 0.0
local demo_stage = 0

-- UI panels & handles
local hud_panel: any = nil
local ctrl_panel: any = nil
local ctrl_panel_open = false
local hud_visible = false
local last_hud_text = ""
local last_ctrl_status = ""
local last_slider_pct = -1

-- Script command IDs & hotkey handle
local fn_panel = 0
local fn_preset = 0
local fn_lightning = 0
local fn_demo = 0
local hotkey_handle: OwnedHandle? = nil

local function clamp(x: number, lo: number, hi: number): number
    if x < lo then
        return lo
    elseif x > hi then
        return hi
    end
    return x
end

local function lerp(a: number, b: number, t: number): number
    return a + (b - a) * t
end

local function smoothstep(t: number): number
    local c = clamp(t, 0.0, 1.0)
    return c * c * (3.0 - 2.0 * c)
end

local function lerp_rgb(a: RgbColor, b: RgbColor, t: number): RgbColor
    return {
        r = lerp(a.r, b.r, t),
        g = lerp(a.g, b.g, t),
        b = lerp(a.b, b.b, t),
    }
end

local function resolve_preset_name(raw: string?): string?
    if raw == nil then
        return nil
    end
    local s = string.lower((raw :: string):gsub("[%s%-]+", "_"))
    if s == "natural" or s == "follow" or s == "follow_mojave" or s == "vanilla" or s == "auto" then
        return "natural"
    elseif s == "sun" or s == "clear" or s == "mojave_sun" then
        return "mojave_sun"
    elseif s == "storm" or s == "gathering" or s == "gathering_storm" then
        return "gathering_storm"
    elseif s == "downpour" or s == "rain" or s == "torrential_downpour" or s == "heavy_rain" then
        return "downpour"
    elseif s == "rad" or s == "radstorm" or s == "rad_storm" or s == "glowing_rad_storm" then
        return "rad_storm"
    elseif s == "dust" or s == "sandstorm" or s == "dust_squall" or s == "squall" then
        return "dust_squall"
    end
    return nil
end

local function read_config()
    local m = config.get_text("mode")
    if m ~= nil then
        local lm = string.lower(m)
        if lm == "cycle" then
            cfg_mode = "cycle"
        else
            cfg_mode = "natural"
        end
    end
    local ac = config.get_bool("auto_cycle")
    if ac ~= nil then
        cfg_auto_cycle = ac
    end
    if cfg_auto_cycle then
        cfg_mode = "cycle"
    end
    local sd = config.get_float("stage_duration_secs")
    if sd ~= nil then
        cfg_stage_duration = clamp(sd, 10.0, 300.0)
    end
    local sc = config.get_float("storm_cooldown_hours")
    if sc ~= nil then
        cfg_storm_cooldown_hours = clamp(sc, 1.0, 48.0)
    end
    local wa = config.get_float("wetness_accumulate_rate")
    if wa ~= nil then
        cfg_wet_accum_rate = clamp(wa, 0.02, 1.0)
    end
    local wd = config.get_float("wetness_dry_rate")
    if wd ~= nil then
        cfg_wet_dry_rate = clamp(wd, 0.01, 1.0)
    end
    local lr = config.get_bool("lens_raindrops")
    if lr ~= nil then
        cfg_lens_raindrops = lr
    end
    local gp = config.get_bool("ground_puddles")
    if gp ~= nil then
        cfg_ground_puddles = gp
    end
    local lf = config.get_float("lightning_frequency")
    if lf ~= nil then
        cfg_lightning_freq = clamp(lf, 0.0, 1.0)
    end
    local sa = config.get_bool("storm_audio")
    if sa ~= nil then
        cfg_storm_audio = sa
    end
    local sr = config.get_bool("spatial_reverb")
    if sr ~= nil then
        cfg_spatial_reverb = sr
    end
    local sp = config.get_bool("show_panel_on_start")
    if sp ~= nil then
        hud_visible = sp
    end
    local hk = config.get_text("panel_hotkey")
    if hk ~= nil and #hk > 0 then
        cfg_panel_hotkey = hk
    end
    local dl = config.get_bool("start_demo_on_load")
    if dl ~= nil then
        cfg_start_demo_on_load = dl
    end
end

local function is_in_mojave_exterior(): boolean
    return current_worldspace == mojave_world_id
end

local function play_ui_click()
    if cfg_storm_audio then
        audio.play_sound_2d(UI_CLICK_WAV, 0.35, 1.0)
    end
end

local function release_flash_handles()
    if active_flash_light ~= nil then
        mod_scope.release_handle(active_flash_light)
        active_flash_light = nil
    end
    table.clear(active_bolt)
    flash_spec = nil
    flash_age = 1.0
    flash_gain = 0.0
end

local function stop_wind_loop()
    if active_wind_handle ~= nil then
        audio.stop_sound(active_wind_handle)
        active_wind_handle = nil
    end
end

local function update_lens_shader(target_intensity: number, wetness: number, dt: number)
    if lens_shader_handle == nil then
        return
    end
    if not cfg_lens_raindrops then
        target_intensity = 0.0
    end
    local rate = if target_intensity > lens_intensity then 1.4 else 0.45
    if lens_intensity < target_intensity then
        lens_intensity = math.min(target_intensity, lens_intensity + rate * dt)
    elseif lens_intensity > target_intensity then
        lens_intensity = math.max(target_intensity, lens_intensity - rate * dt)
    end

    local should_enable = lens_intensity > 0.005
    local flash_boost = flash_gain
    if not should_enable then
        if lens_shader_enabled then
            render_fx.update_post_shader_uniforms(lens_shader_handle, { 0.0, 0.0, 0.0 }, false)
            lens_shader_enabled = false
            last_sent_lens_intensity = 0.0
        end
        return
    end

    if not lens_shader_enabled or flash_boost ~= last_lens_flash or lens_intensity ~= last_sent_lens_intensity or tick_count % 12 == 0 then
        last_lens_flash = flash_boost
        render_fx.update_post_shader_uniforms(
            lens_shader_handle,
            { clamp(lens_intensity, 0.0, 1.0), clamp(wetness, 0.0, 1.0), flash_boost },
            true
        )
        lens_shader_enabled = true
        last_sent_lens_intensity = lens_intensity
    end
end

local function clear_weather_and_audio_layers()
    if weather_layer_active then
        weather.clear_layer(LAYER_WEATHER)
        vfx.clear_post_process_layer(LAYER_POST)
        weather_layer_active = false
    end
    if active_music_source ~= "" then
        audio.clear_music_layer(LAYER_MUSIC)
        active_music_source = ""
    end
    stop_wind_loop()
    if last_reverb_key ~= "" then
        world_sim.clear_reverb_zone(LAYER_REVERB)
        last_reverb_key = ""
        last_reverb_pos = nil
    end
    if active_thunder_sound ~= nil then
        audio.stop_sound(active_thunder_sound)
        active_thunder_sound = nil
    end
    table.clear(pending_thunders)
    release_flash_handles()
end

local function clear_all_atmosphere()
    clear_weather_and_audio_layers()
    lens_intensity = 0.0
    update_lens_shader(0.0, 0.0, TICK_DT)
    if wetness_layer_active then
        render_fx.clear_material_override_layer(LAYER_WETNESS)
    end
    surface_level = 0.0
    wetness_layer_active = false
    last_applied_wetness = -1.0
end

local function effective_wetness(): number
    if soak_override ~= nil then
        return clamp(soak_override :: number, 0.0, 1.0)
    end
    return clamp(current_wetness, 0.0, 1.0)
end

local function apply_global_wetness(dt: number)
    -- The engine handles the basin contours, reflections and rain normals.
    -- Never quantize this level into stages, even when a toggle changes.
    local target = if cfg_ground_puddles then effective_wetness() else 0.0
    surface_level += clamp(target - surface_level, -dt, dt)
    local w = surface_level
    if w == 0.0 then
        if wetness_layer_active and render_fx.clear_material_override_layer(LAYER_WETNESS) then
            wetness_layer_active = false
            last_applied_wetness = 0.0
        end
        return
    end
    if w == last_applied_wetness then
        return
    end
    local ok, err = render_fx.set_material_override_layer(LAYER_WETNESS, {
        target = { kind = "global-wetness" },
        wetness = w,
    })
    if ok then
        wetness_layer_active = true
        last_applied_wetness = w
    elseif err ~= nil and tick_count % 120 == 1 then
        log.warn("dynamic-rain-wetness: global-wetness failed (" .. err.code .. "): " .. err.message)
    end
end

local function blend_density(a: WeatherPreset, b: WeatherPreset, t: number): number
    if a.precip_kind == b.precip_kind then return lerp(a.precip_density, b.precip_density, t) end
    return if t < 0.5 then a.precip_density * (1.0 - 2.0 * t) else b.precip_density * (2.0 * t - 1.0)
end

local function start_preset_transition(next_id: string, duration_secs: number)
    if PRESETS[next_id] == nil then
        return
    end
    if next_id == target_preset_id then return end
    local dest = PRESETS[target_preset_id]
    if transition_progress < 1.0 then
        -- A second panel click can interrupt a fade. Start from the actual
        -- blended frame instead of jumping to the first click's destination.
        local t = smoothstep(transition_progress)
        local snapshot: any = table.clone(if t < 0.5 then from_preset else dest)
        for key, value in pairs(dest :: any) do
            local old = (from_preset :: any)[key]
            if type(value) == "number" then
                snapshot[key] = lerp(old, value, t)
            elseif type(value) == "table" then
                snapshot[key] = lerp_rgb(old, value, t)
            end
        end
        snapshot.precip_density = blend_density(from_preset, dest, t)
        from_preset = snapshot
    else
        from_preset = dest
    end
    target_preset_id = next_id
    transition_progress = 0.0
    transition_duration = math.max(0.25, duration_secs)
end

local function resume_natural_mojave(immediate_if_idle: boolean)
    engine_mode = "natural"
    cfg_auto_cycle = false
    soak_override = nil
    game_minutes_accum = 0.0
    if not weather_layer_active or mod_weather_weight <= 0.01 then
        natural_stage = "idle"
        mod_weather_weight = 0.0
        clear_weather_and_audio_layers()
        if not immediate_if_idle then
            log.info("dynamic-rain-wetness: resumed Follow Mojave (vanilla weather active)")
        end
    else
        natural_stage = "fading_out"
        fade_start_weight = mod_weather_weight
        natural_stage_elapsed = 0.0
        log.info("dynamic-rain-wetness: easing smoothly back to Follow Mojave (vanilla sky)")
    end
end

-- Query at the moment of a strike, including while the player stands still.
local function player_eye(): (Vec3?, Vec3?)
    local view = input_camera.player_view()
    if view ~= nil then
        return view.eye, view.forward
    end
    local feet = actors.get_position(PLAYER_REF)
    if feet == nil then
        return nil, nil
    end
    return { x = feet.x, y = feet.y, z = feet.z + 64.0 }, nil
end

local function sample_shelter()
    local eye = player_eye()
    has_valid_pose = eye ~= nil
    if eye == nil then
        shelter_streak = 0
        return
    end
    player_pos = eye
    local hit, err = spatial.raycast(eye, { x = eye.x, y = eye.y, z = eye.z + 900.0 })
    if err ~= nil then
        return
    end
    local sample = hit ~= nil
    if sample ~= shelter_candidate then
        shelter_candidate = sample
        shelter_streak = 0
    end
    shelter_streak += 1
    if shelter_streak >= 2 then
        is_sheltered = sample
    end
end

-- Build the channel once. Reuse the same points for both return strokes.
local function make_bolt(base: Vec3, fx: number, fy: number, preset: WeatherPreset)
    local prev = { x = base.x + fy * 130.0, y = base.y - fx * 130.0, z = base.z + 1550.0 }
    local bend = 130.0
    for i = 1, 12 do
        local t = i / 12.0
        bend = (bend * 0.64 + (random.next_f32() - 0.5) * 230.0) * (1.0 - t * t)
        local depth = (random.next_f32() - 0.5) * 140.0 * (1.0 - t)
        local node = {
            x = base.x + fy * bend + fx * depth,
            y = base.y - fx * bend + fy * depth,
            z = base.z + (1.0 - t) * 1550.0,
        }
        table.insert(active_bolt, { a = prev, b = node, width = 8.0 - t * 3.0, bolt_col = preset.bolt_color })
        if i == 3 or i == 6 or i == 9 then
            local branch = node
            local side = if i == 6 then -1 else 1
            for j = 1, 3 do
                local off = side * (34.0 + random.next_f32() * 95.0)
                local tip = {
                    x = branch.x + fy * off,
                    y = branch.y - fx * off,
                    z = branch.z - 28.0 - random.next_f32() * 80.0,
                }
                table.insert(active_bolt, { a = branch, b = tip, width = 4.0 - j, bolt_col = preset.bolt_color })
                branch = tip
            end
        end
        prev = node
    end
end

local function pulse_active_bolt(dt: number)
    if not flash_spec then return end
    if flash_age >= 0.32 then
        release_flash_handles()
        return
    end
    -- Quick discharge, a weaker return stroke, then a brief afterglow.
    flash_gain = math.exp(-flash_age * 24.0)
    if flash_age >= 0.095 then
        flash_gain += 0.62 * math.exp(-(flash_age - 0.095) * 20.0)
    end
    if active_flash_light ~= nil then
        flash_spec.intensity = 14500.0 * flash_gain
        vfx.update_dynamic_light(active_flash_light, flash_spec)
    end
    flash_age += dt
    if flash_gain < 0.065 then return end
    for _, seg in ipairs(active_bolt) do
        vfx.draw_beam({
            start = seg.a, ["end"] = seg.b, width = seg.width,
            color = seg.bolt_col, alpha = math.sqrt(flash_gain), segments = 1, emissive = true,
        })
    end
end

local function trigger_lightning_strike(manual: boolean): boolean
    local st = weather.get_state()
    if st == nil or st.is_interior or st.is_underwater or player_swimming then return false end
    local eye, forward = player_eye()
    if eye == nil then return false end

    local heading = if forward ~= nil and forward.x^2 + forward.y^2 > 0.001
        then math.atan2(forward.x, forward.y)
        else math.rad(actors.get_heading(PLAYER_REF) or 0.0)
    local angle = heading + (random.next_f32() - 0.5) * 0.85
    local fx, fy = math.sin(angle), math.cos(angle)
    local distance = 1100.0 + 750.0 * random.next_f32()
    local x, y = eye.x + fx * distance, eye.y + fy * distance
    local ground = spatial.raycast({ x = x, y = y, z = eye.z + 750.0 }, { x = x, y = y, z = eye.z - 1400.0 })
    local strike = if ground then ground.point else { x = x, y = y, z = spatial.sample_terrain_height(x, y) or eye.z - 64.0 }
    local preset = if weather_layer_active then PRESETS[target_preset_id] else PRESETS.downpour
    local strength = if manual then 0.62 else 0.50 * mod_weather_weight
    weather.trigger_lightning(strike, strength, preset.flash_color)
    release_flash_handles()
    make_bolt(strike, fx, fy, preset)
    flash_age = 0.0
    flash_gain = 1.0
    flash_spec = {
        kind = "point",
        position = { x = eye.x + fx * 340.0, y = eye.y + fy * 340.0, z = eye.z + 740.0 },
        color = preset.flash_color,
        intensity = 14500.0,
        radius = 3550.0,
        cast_shadows = true,
    }
    local light, err = vfx.spawn_dynamic_light(flash_spec)
    active_flash_light = light
    if err then log.warn("dynamic-rain-wetness: flash light: " .. err.message) end
    local range = math.sqrt(distance^2 + (strike.z - eye.z)^2)
    if #pending_thunders >= 4 then table.remove(pending_thunders, 1) end
    table.insert(pending_thunders, {
        delay = clamp(range / 4200.0, 0.22, 0.8),
        pos = strike,
        is_rad = preset.is_rad_storm,
        volume = if manual then 0.98 else 0.87,
        shock = 0.11 * clamp(1300.0 / range, 0.45, 1.0),
    })
    return true
end

local function update_pending_thunders(dt: number)
    for i = #pending_thunders, 1, -1 do
        local item = pending_thunders[i]
        item.delay -= dt
        if item.delay <= 0 then
            table.remove(pending_thunders, i)
            local damping = if is_sheltered then 0.55 else 1.0
            input_camera.add_camera_trauma(item.shock * damping, 0.19)
            if cfg_storm_audio then
                if active_thunder_sound ~= nil then audio.stop_sound(active_thunder_sound) end
                local wav = if item.is_rad then RAD_THUNDER_WAV else THUNDER_WAV
                local pitch = 0.87 + random.next_f32() * 0.14
                active_thunder_sound = audio.play_sound_3d(wav, item.pos, item.volume * damping, pitch, 950.0, 7000.0)
            end
        end
    end
end

local function update_audio_and_reverb(
    preset_a: WeatherPreset,
    preset_b: WeatherPreset,
    blend: number,
    layer_w: number
)
    local shelter_mul = if is_sheltered then 0.42 else 1.0
    local rain_vol = lerp(preset_a.rain_volume, preset_b.rain_volume, blend) * layer_w * shelter_mul
    local wind_vol = lerp(preset_a.wind_volume, preset_b.wind_volume, blend) * layer_w * (if is_sheltered then 0.50 else 1.0)

    if not cfg_storm_audio or layer_w <= 0.02 then
        if active_music_source ~= "" then
            audio.clear_music_layer(LAYER_MUSIC)
            active_music_source = ""
        end
        stop_wind_loop()
    else
        local desired_music = ""
        local desired_vol = 0.0
        if rain_vol >= 0.06 then
            desired_music = RAIN_WAV
            desired_vol = clamp(rain_vol, 0.06, 0.85)
        elseif wind_vol >= 0.14 then
            desired_music = WIND_WAV
            desired_vol = clamp(wind_vol, 0.08, 0.75)
        end

        if desired_music == "" then
            if active_music_source ~= "" then
                audio.clear_music_layer(LAYER_MUSIC)
                active_music_source = ""
            end
        elseif desired_music ~= active_music_source or (tick_count % 30 == 0) then
            local ok = audio.set_music_layer({
                name = LAYER_MUSIC,
                source = desired_music,
                priority = 5,
                fade_secs = 1.8,
                loop_audio = true,
                volume = desired_vol,
            })
            if ok then
                active_music_source = desired_music
            end
        end

        if desired_music == RAIN_WAV and wind_vol >= 0.10 then
            local gust_pitch = 0.94 + 0.12 * math.sin(elapsed_secs * 1.5)
            local v = clamp(wind_vol * 0.65, 0.04, 0.65)
            if active_wind_handle == nil then
                local h = audio.attach_sound_to_ref(WIND_WAV, PLAYER_REF, v, gust_pitch, 200.0, 2200.0, true)
                if h ~= nil then
                    active_wind_handle = h
                end
            elseif tick_count % 12 == 0 then
                audio.update_sound(active_wind_handle, v, gust_pitch, nil)
            end
        else
            stop_wind_loop()
        end
    end

    if not cfg_spatial_reverb or not has_valid_pose or layer_w <= 0.05 or preset_b.reverb_preset == "none" then
        if last_reverb_key ~= "" then
            world_sim.clear_reverb_zone(LAYER_REVERB)
            last_reverb_key = ""
            last_reverb_pos = nil
        end
        return
    end

    local rev_key = preset_b.reverb_preset .. (if is_sheltered then "_shelter" else "_open") .. "_" .. tostring(current_worldspace)
    local moved_far = false
    if last_reverb_pos ~= nil then
        local dx = player_pos.x - (last_reverb_pos :: Vec3).x
        local dy = player_pos.y - (last_reverb_pos :: Vec3).y
        local dz = player_pos.z - (last_reverb_pos :: Vec3).z
        if (dx * dx + dy * dy + dz * dz) > (600.0 * 600.0) then
            moved_far = true
        end
    end

    if rev_key ~= last_reverb_key or moved_far or (tick_count % 45 == 0) then
        local occl = clamp(preset_b.reverb_occlusion + (if is_sheltered then 0.24 else 0.0), 0.0, 1.0)
        local wet_scale = clamp(preset_b.reverb_wet_scale * layer_w * (if is_sheltered then 1.15 else 1.0), 0.0, 2.0)
        local wid: number? = if current_worldspace > 0 then current_worldspace else nil
        local ok = world_sim.set_reverb_zone(LAYER_REVERB, {
            world_id = wid,
            center = { x = player_pos.x, y = player_pos.y, z = player_pos.z },
            half_extents = { x = 4000.0, y = 4000.0, z = 2000.0 },
            shape = "sphere",
            preset = preset_b.reverb_preset :: any,
            wet_scale = wet_scale,
            occlusion_boost = occl,
            priority = 12,
            fade_distance = 512.0,
        })
        if ok then
            last_reverb_key = rev_key
            last_reverb_pos = { x = player_pos.x, y = player_pos.y, z = player_pos.z }
        end
    end
end

-- The engine weights sky colors, but selects precipitation as a complete
-- record. Scale density explicitly so ripples and the lens share one fade.
local function precipitation(a: WeatherPreset, b: WeatherPreset, t: number): (PrecipitationKind, number)
    local kind = if t < 0.5 then a.precip_kind else b.precip_kind
    return kind, blend_density(a, b, t) * mod_weather_weight
end

local function rain_exposure(a: WeatherPreset, b: WeatherPreset, t: number, st: WeatherState): number
    -- effective_precipitation includes our own layer, even at near-zero density.
    if weather_layer_active then
        local kind, density = precipitation(a, b, t)
        return if kind == "rain" or kind == "rad-storm" then clamp(density, 0.0, 1.0) else 0.0
    end
    return if st.effective_precipitation == "rain" or st.effective_precipitation == "rad-storm" then 1.0 else 0.0
end

local function apply_blended_atmosphere()
    if mod_weather_weight <= 0.005 then
        clear_weather_and_audio_layers()
        return
    end

    local a = from_preset
    local b = PRESETS[target_preset_id] or PRESETS.gathering_storm
    local t = smoothstep(transition_progress)

    local weight = clamp(lerp(a.layer_weight, b.layer_weight, t) * mod_weather_weight, 0.0, 1.0)
    local gust = 1.0 + 0.30 * math.sin(elapsed_secs * 2.7) + 0.15 * math.cos(elapsed_secs * 5.7)
    local wind_spd = lerp(a.wind_speed, b.wind_speed, t) * gust
    local wind_angle = 0.42 + 0.18 * math.sin(elapsed_secs * 0.72)
    local wx = math.cos(wind_angle) * wind_spd
    local wy = math.sin(wind_angle) * wind_spd

    local precip_kind, precip_density = precipitation(a, b, t)

    local fog_start = math.max(10.0, lerp(a.fog_start, b.fog_start, t))
    local fog_end = math.max(fog_start + 100.0, lerp(a.fog_end, b.fog_end, t))

    local ok, err = weather.set_layer(
        { name = LAYER_WEATHER, priority = 12, weight = weight, mode = "override" },
        {
            sky_zenith = lerp_rgb(a.sky_zenith, b.sky_zenith, t),
            sky_horizon = lerp_rgb(a.sky_horizon, b.sky_horizon, t),
            sky_lower = lerp_rgb(a.sky_lower, b.sky_lower, t),
            sun_color = lerp_rgb(a.sun_color, b.sun_color, t),
            ambient_color = lerp_rgb(a.ambient_color, b.ambient_color, t),
            ambient_intensity = lerp(a.ambient_intensity, b.ambient_intensity, t),
            directional_color = lerp_rgb(a.directional_color, b.directional_color, t),
            directional_intensity = lerp(a.directional_intensity, b.directional_intensity, t),
            rtgi_tint = lerp_rgb(a.rtgi_tint, b.rtgi_tint, t),
            rtgi_bounce_multiplier = lerp(a.rtgi_bounce, b.rtgi_bounce, t),
            fog_start = fog_start,
            fog_end = fog_end,
            fog_density = clamp(lerp(a.fog_density, b.fog_density, t), 0.0, 1.0),
            fog_color = lerp_rgb(a.fog_color, b.fog_color, t),
            cloud_speed = lerp(a.cloud_speed, b.cloud_speed, t),
            cloud_coverage = clamp(lerp(a.cloud_coverage, b.cloud_coverage, t), 0.0, 1.0),
            cloud_opacity = clamp(lerp(a.cloud_opacity, b.cloud_opacity, t), 0.0, 1.0),
            cloud_tint = lerp_rgb(a.cloud_tint, b.cloud_tint, t),
            wind_vector = { x = wx, y = wy, z = 0.0 },
            wind_turbulence = clamp(lerp(a.wind_turbulence, b.wind_turbulence, t), 0.0, 10.0),
            precipitation = {
                kind = precip_kind,
                density = clamp(precip_density, 0.0, 10.0),
                speed = clamp(lerp(a.precip_speed, b.precip_speed, t), 0.0, 10.0),
                tint = lerp_rgb(a.precip_tint, b.precip_tint, t),
            },
        }
    )
    if not ok and err ~= nil then
        log.warn("dynamic-rain-wetness: weather.set_layer failed (" .. err.code .. "): " .. err.message)
        return
    end

    vfx.set_post_process_layer(
        { name = LAYER_POST, priority = 12, weight = weight, mode = "override" },
        {
            vignette_intensity = clamp(lerp(a.vignette, b.vignette, t), 0.0, 1.0),
            chromatic_aberration = clamp(lerp(a.ca, b.ca, t), 0.0, 1.0),
            saturation = clamp(lerp(a.saturation, b.saturation, t), 0.0, 4.0),
            contrast = clamp(lerp(a.contrast, b.contrast, t), 0.0, 4.0),
            grade_tint = lerp_rgb(a.grade_tint, b.grade_tint, t),
        }
    )

    weather_layer_active = true
    update_audio_and_reverb(a, b, t, mod_weather_weight)
end

local function make_bar(pct: number): string
    local filled = math.floor(clamp(pct, 0.0, 100.0) / 10.0 + 0.5)
    local empty = 10 - filled
    return "[" .. string.rep("#", filled) .. string.rep("-", empty) .. "]"
end

local panel_options = {
    { id = "toggle_lens_drops", label = "Lens drops", value = function() return cfg_lens_raindrops end },
    { id = "toggle_puddles", label = "PBR puddles", value = function() return cfg_ground_puddles end },
    { id = "toggle_auto_cycle", label = "Cycle", value = function() return engine_mode == "cycle" end },
    { id = "toggle_reverb", label = "Reverb", value = function() return cfg_spatial_reverb end },
    { id = "toggle_audio", label = "Storm audio", value = function() return cfg_storm_audio end },
    { id = "toggle_hud", label = "Mini HUD", value = function() return hud_visible end },
}

local function refresh_ui(force: boolean)
    if not ctrl_panel_open and not hud_visible then return end
    local preset = PRESETS[target_preset_id] or PRESETS.gathering_storm
    local pools = if not cfg_ground_puddles then "OFF" elseif surface_level > 0.25 then "POOLING"
        elseif surface_level > 0.0 then "DAMP" else "DRY"
    local wet_pct = math.floor(effective_wetness() * 100.0 + 0.5)
    local wet_mode = if soak_override ~= nil then "MANUAL" elseif engine_mode == "demo" then "DEMO" else "AUTO"
    local shelter_tag = if not has_valid_pose then "NO-POSE" elseif is_sheltered then "SHELTERED" else "EXPOSED"
    local world_tag = if is_in_mojave_exterior() then "MOJAVE" else "OTHER-WORLD"

    local state_label = "Follow Mojave (Vanilla)"
    if engine_mode == "demo" then
        state_label = if demo_stage >= 4 then "Clearing / Evaporation" else preset.label
    elseif engine_mode == "manual" or engine_mode == "cycle" then
        state_label = preset.label
    elseif not is_in_mojave_exterior() then
        state_label = "Follow Vanilla (Non-Mojave)"
    elseif natural_stage ~= "idle" then
        state_label = "Natural " .. preset.label .. " (" .. natural_stage .. ")"
    end

    local rev_tag = "VANILLA"
    if cfg_spatial_reverb and weather_layer_active and mod_weather_weight > 0.05 and preset.reverb_preset ~= "none" then
        rev_tag = string.upper(preset.reverb_preset)
    end

    local timer_str = ""
    if engine_mode == "demo" then
        timer_str = string.format("DEMO %.1fs/20s", clamp(demo_elapsed, 0.0, 20.0))
    elseif engine_mode == "cycle" then
        local rem = math.max(0.0, cfg_stage_duration - cycle_stage_elapsed)
        timer_str = string.format("CYCLE %.0fs", rem)
    elseif engine_mode == "manual" then
        timer_str = "MANUAL"
    elseif natural_stage == "idle" then
        if not is_in_mojave_exterior() then
            timer_str = world_tag
        elseif storm_cooldown_hours > 0.05 then
            timer_str = string.format("CD %.1fh", storm_cooldown_hours)
        else
            timer_str = string.format("ROLL %dm/60m", math.floor(game_minutes_accum))
        end
    else
        timer_str = string.format("W %.0f%%", mod_weather_weight * 100.0)
    end

    if hud_panel ~= nil and hud_visible and not ctrl_panel_open then
        local hud_txt = string.format(
            "STATE: %s  |  %s\nWETNESS: %s %d%% (%s)  |  PUDDLES: %s\nACOUSTICS: %s [%s]  |  [%s] Controls",
            string.upper(state_label),
            timer_str,
            make_bar(wet_pct),
            wet_pct,
            wet_mode,
            pools,
            rev_tag,
            shelter_tag,
            cfg_panel_hotkey
        )
        if force or hud_txt ~= last_hud_text then
            last_hud_text = hud_txt
            ui_menus.set_widget_value(hud_panel, "hud_status", { kind = "text", value = hud_txt })
        end
    end

    if ctrl_panel ~= nil and ctrl_panel_open then
        if force then
            for _, option in ipairs(panel_options) do
                local caption = option.label .. (if option.value() then "  [ON]" else "  [OFF]")
                ui_menus.set_widget_value(ctrl_panel, option.id, { kind = "text", value = caption })
            end
        end
        local ctrl_txt = string.format(
            "%s  |  %s  |  %04d\n%s %d%% %s  |  %s  |  %s",
            state_label, timer_str, math.floor(current_game_hour) * 100 + math.floor(current_game_hour % 1 * 60),
            make_bar(wet_pct), wet_pct, wet_mode, pools, shelter_tag
        )
        if force or ctrl_txt ~= last_ctrl_status then
            last_ctrl_status = ctrl_txt
            ui_menus.set_widget_value(ctrl_panel, "ctrl_status", { kind = "text", value = ctrl_txt })
        end
        if force or (soak_override == nil and wet_pct ~= last_slider_pct) then
            last_slider_pct = wet_pct
            ui_menus.set_widget_value(ctrl_panel, "wetness_slider", { kind = "slider", value = wet_pct })
        end
    end
end

local function set_control_panel_open(open: boolean)
    ctrl_panel_open = open
    if ctrl_panel ~= nil then
        ui_menus.set_panel_visible(ctrl_panel, open)
    end
    if hud_panel ~= nil then
        ui_menus.set_panel_visible(hud_panel, hud_visible and not open)
    end
    refresh_ui(true)
end

local function build_ui_panels()
    -- Native New Vegas Pip-Boy Amber & Gunmetal Charcoal styling
    -- All buttons set `accent = true` so `codemod_ui_menus` paints warm amber instead of slate-blue.
    local nv_bg = { r = 0.06, g = 0.05, b = 0.03, a = 0.93 }
    local nv_border = { r = 0.98, g = 0.68, b = 0.16, a = 0.96 }
    local nv_accent = { r = 1.00, g = 0.72, b = 0.18, a = 1.0 }
    local nv_text = { r = 1.00, g = 0.84, b = 0.42, a = 1.0 }
    local nv_hdr = { r = 0.98, g = 0.66, b = 0.16, a = 1.0 }

    local hp, herr = ui_menus.create_panel({
        panel_key = "rain_hud_strip",
        title = "MOJAVE WEATHER & PBR WETNESS",
        x = 0.67,
        y = 0.03,
        w = 0.31,
        h = 0.145,
        modal = false,
        layout = "flex-column",
        bg_color = nv_bg,
        border_color = nv_border,
        accent_color = nv_accent,
        visible = hud_visible and not ctrl_panel_open,
    })
    if hp ~= nil then
        hud_panel = hp
        ui_menus.upsert_widget(hud_panel, {
            widget_id = "hud_status",
            kind = "label",
            order = 1,
            text = "Initializing Mojave atmospheric telemetry...",
            font_size = 13.0,
            color = nv_text,
            align = "left",
        })
    elseif herr ~= nil then
        log.warn("dynamic-rain-wetness: hud create_panel failed: " .. herr.message)
    end

    local cp, cerr = ui_menus.create_panel({
        panel_key = "rain_control_panel",
        title = "DYNAMIC RAIN & WETNESS OVERHAUL",
        x = 0.60,
        y = 0.04,
        w = 0.38,
        h = 0.84,
        modal = true,
        layout = "grid",
        grid_columns = 2,
        bg_color = nv_bg,
        border_color = nv_border,
        accent_color = nv_accent,
        visible = ctrl_panel_open,
    })
    if cp == nil then
        if cerr ~= nil then
            log.warn("dynamic-rain-wetness: ctrl create_panel failed: " .. cerr.message)
        end
        return
    end
    ctrl_panel = cp

    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "ctrl_status",
        kind = "label",
        order = 1,
        grid_span = 2,
        text = "Loading weather telemetry...",
        font_size = 13.0,
        color = nv_text,
        align = "left",
    })

    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_natural",
        kind = "button",
        order = 4,
        grid_span = 2,
        label = "Follow Mojave",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "lbl_presets",
        kind = "label",
        order = 5,
        grid_span = 2,
        text = "MANUAL WEATHER OVERRIDES",
        font_size = 12.0,
        color = nv_hdr,
        align = "left",
    })

    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_sun",
        kind = "button",
        order = 10,
        grid_span = 1,
        label = "Mojave Sun",
        enabled = true,
        accent = true,
    })
    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_storm",
        kind = "button",
        order = 11,
        grid_span = 1,
        label = "Gathering Storm",
        enabled = true,
        accent = true,
    })
    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_downpour",
        kind = "button",
        order = 12,
        grid_span = 1,
        label = "Torrential Downpour",
        enabled = true,
        accent = true,
    })
    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_rad",
        kind = "button",
        order = 13,
        grid_span = 1,
        label = "Glowing Rad-Storm",
        enabled = true,
        accent = true,
    })
    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_dust",
        kind = "button",
        order = 14,
        grid_span = 2,
        label = "Dust Squall",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "lbl_actions",
        kind = "label",
        order = 20,
        grid_span = 2,
        text = "STORM VFX & PBR WETNESS CONTROLS",
        font_size = 12.0,
        color = nv_hdr,
        align = "left",
    })

    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_lightning",
        kind = "button",
        order = 21,
        grid_span = 1,
        label = "Lightning Now",
        enabled = true,
        accent = true,
    })
    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_demo",
        kind = "button",
        order = 22,
        grid_span = 1,
        label = "Demo Sequence (20s)",
        enabled = true,
        accent = true,
    })
    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_soak_toggle",
        kind = "button",
        order = 23,
        grid_span = 1,
        label = "Soak / Dry Toggle",
        enabled = true,
        accent = true,
    })
    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "btn_wet_auto",
        kind = "button",
        order = 24,
        grid_span = 1,
        label = "Auto Wetness",
        enabled = true,
        accent = true,
    })

    ui_menus.upsert_widget(ctrl_panel, {
        widget_id = "wetness_slider",
        kind = "slider",
        order = 30,
        grid_span = 2,
        label = "Global PBR Wetness (%)",
        min = 0,
        max = 100,
        step = 2,
        value = math.floor(effective_wetness() * 100.0 + 0.5),
    })

    -- Native checkboxes have a fixed slate background. Use accented actions
    -- with explicit ON/OFF text for the same controls.
    for i, option in ipairs(panel_options) do
        ui_menus.upsert_widget(ctrl_panel, {
            widget_id = option.id, label = option.label,
            kind = "button", order = 32 + i, grid_span = 1,
            enabled = true, accent = true,
        })
    end

    refresh_ui(true)
end

local function start_demo_sequence()
    engine_mode = "demo"
    cfg_auto_cycle = false
    natural_stage = "idle"
    demo_elapsed = 0.0
    demo_stage = 0
    demo_start_wetness = surface_level
    demo_start_weight = mod_weather_weight
    soak_override = nil
    cycle_stage_elapsed = 0.0
    if demo_start_weight <= 0.005 then
        -- Do not blend in a dormant preset on the first frame.
        from_preset, target_preset_id, transition_progress = PRESETS.mojave_sun, "mojave_sun", 1.0
    else
        start_preset_transition("mojave_sun", 1.35)
    end
    refresh_ui(true)
    log.info("dynamic-rain-wetness: 20s demo - sun, gathering storm, downpour, clearing")
end

local function step_demo_sequence(dt: number)
    demo_elapsed += dt
    local s = demo_elapsed
    mod_weather_weight = lerp(demo_start_weight, 1.0, smoothstep(s / 1.35)) * (1.0 - smoothstep((s - 17.0) / 3.0))

    -- [design] Compress the water cycle for the showcase. Fill only after the
    -- first drops land, then hold a mirror finish briefly as the sun returns.
    local start = demo_start_wetness * (1.0 - smoothstep(s / 2.6))
    local fill = smoothstep((s - 3.25) / 4.75)
    local dry = smoothstep((s - 14.0) / 6.0)
    current_wetness = (start + fill) * (1.0 - dry)

    if s >= 20.0 then
        resume_natural_mojave(true)
        log.info("dynamic-rain-wetness: demo finished - Follow Mojave")
    elseif s >= 14.0 and demo_stage < 5 then
        demo_stage = 5
        start_preset_transition("mojave_sun", 2.8)
    elseif s >= 12.0 and demo_stage < 4 then
        demo_stage = 4
        start_preset_transition("gathering_storm", 2.0)
    elseif s >= 10.4 and demo_stage < 3 then
        demo_stage = 3
        trigger_lightning_strike(true)
    elseif s >= 7.4 and demo_stage < 2 then
        demo_stage = 2
        trigger_lightning_strike(true)
    elseif s >= 4.5 and demo_stage < 1 then
        demo_stage = 1
        start_preset_transition("downpour", 2.1)
    elseif s >= 2.0 and demo_stage == 0 and target_preset_id ~= "gathering_storm" then
        start_preset_transition("gathering_storm", 2.5)
    end
end

local function select_preset_manual(id: string)
    if id == "natural" then
        resume_natural_mojave(false)
        refresh_ui(true)
        return
    end
    engine_mode = if cfg_auto_cycle then "cycle" else "manual"
    natural_stage = "idle"
    if mod_weather_weight == 0.0 then
        from_preset, target_preset_id, transition_progress = PRESETS[id], id, 1.0
    end
    cycle_stage_elapsed = 0.0
    start_preset_transition(id, TRANSITION_SECS_NORMAL)
    refresh_ui(true)
    log.info("dynamic-rain-wetness: preset -> " .. PRESETS[id].label)
end

local function toggle_soak_dry()
    local cur = effective_wetness()
    if cur >= 0.5 then
        soak_override = 0.0
        current_wetness = 0.0
    else
        soak_override = 1.0
        current_wetness = 1.0
    end
    refresh_ui(true)
end

local function advance_auto_cycle()
    local idx = 1
    for i, id in ipairs(CYCLE_ORDER) do
        if id == target_preset_id then
            idx = i
            break
        end
    end
    local next_idx = (idx % #CYCLE_ORDER) + 1
    cycle_stage_elapsed = 0.0
    start_preset_transition(CYCLE_ORDER[next_idx], TRANSITION_SECS_NORMAL)
end

local function start_natural_storm(kind: string)
    natural_storm_kind = kind
    natural_stage = "gathering"
    natural_stage_elapsed = 0.0
    natural_peak_duration = 35.0 + random.next_f32() * 25.0
    mod_weather_weight = 0.0
    local initial_target = if kind == "downpour" then "gathering_storm" else kind
    from_preset = PRESETS[initial_target]
    target_preset_id = initial_target
    transition_progress = 1.0
    log.info("dynamic-rain-wetness: natural Mojave weather roll triggered -> " .. PRESETS[kind].label)
end

local function step_natural_storm(dt: number)
    if natural_stage == "idle" then
        return
    end
    natural_stage_elapsed += dt
    if natural_stage == "gathering" then
        local p = clamp(natural_stage_elapsed / NATURAL_FADE_IN_SECS, 0.0, 1.0)
        mod_weather_weight = smoothstep(p)
        if p >= 1.0 then
            natural_stage = "peak"
            natural_stage_elapsed = 0.0
            if natural_storm_kind == "downpour" then
                start_preset_transition("downpour", 6.0)
            end
        end
    elseif natural_stage == "peak" then
        mod_weather_weight = 1.0
        if natural_stage_elapsed >= natural_peak_duration then
            natural_stage = "clearing"
            natural_stage_elapsed = 0.0
            if natural_storm_kind == "downpour" then
                start_preset_transition("gathering_storm", 6.0)
            end
        end
    elseif natural_stage == "clearing" then
        local p = clamp(natural_stage_elapsed / NATURAL_FADE_OUT_SECS, 0.0, 1.0)
        mod_weather_weight = 1.0 - smoothstep(p)
        if p >= 1.0 then
            mod_weather_weight = 0.0
            natural_stage = "idle"
            storm_cooldown_hours = cfg_storm_cooldown_hours
            clear_weather_and_audio_layers()
            log.info(string.format(
                "dynamic-rain-wetness: natural storm cleared to vanilla Mojave (cooldown %.1f game hours)",
                cfg_storm_cooldown_hours
            ))
        end
    elseif natural_stage == "fading_out" then
        local p = clamp(natural_stage_elapsed / RESUME_NATURAL_FADE_SECS, 0.0, 1.0)
        mod_weather_weight = fade_start_weight * (1.0 - smoothstep(p))
        if p >= 1.0 then
            mod_weather_weight = 0.0
            natural_stage = "idle"
            clear_weather_and_audio_layers()
            log.info("dynamic-rain-wetness: resumed Follow Mojave (vanilla sky active)")
        end
    end
end

local function handle_weather_tick(data: any)
    if type(data) ~= "table" then
        return
    end
    if type(data.worldspace) == "number" then
        current_worldspace = data.worldspace
    end
    if type(data.game_hour) == "number" then
        current_game_hour = data.game_hour
    end
    if type(data.fade) == "number" then
        vanilla_fade = data.fade
    end

    local step = data.quantized_step
    if type(step) ~= "number" then
        return
    end

    local delta_mins = 0.0
    if last_weather_quantum ~= nil and step >= (last_weather_quantum :: number) then
        delta_mins = step - (last_weather_quantum :: number)
    end
    last_weather_quantum = step

    if delta_mins <= 0.0 then
        return
    end

    local st = weather.get_state()
    if st == nil or st.is_interior or st.is_underwater or player_swimming then
        return
    end

    -- Gate natural Mojave weather rolls strictly to Mojave exterior worldspace (`WastelandNV`)
    if not is_in_mojave_exterior() then
        if engine_mode == "natural" and natural_stage ~= "idle" and natural_stage ~= "fading_out" then
            resume_natural_mojave(false)
        end
        return
    end

    if storm_cooldown_hours > 0.0 then
        local spent = math.min(storm_cooldown_hours * 60.0, delta_mins)
        storm_cooldown_hours = math.max(0.0, storm_cooldown_hours - spent / 60.0)
        delta_mins -= spent
    end
    if engine_mode ~= "natural" or natural_stage ~= "idle" or delta_mins <= 0.0 then return end

    game_minutes_accum += delta_mins
    if game_minutes_accum < 60.0 then
        return
    end
    game_minutes_accum = game_minutes_accum % 60.0

    if vanilla_fade < 0.85 or st.effective_precipitation ~= "none" then
        return
    end

    local w_rain = 3.0
    local w_dust = 2.0
    local w_rad = 1.0

    local is_cloudy = st.effective_cloud_coverage >= 0.45
    local is_dusk_dawn = (current_game_hour >= 17.0 and current_game_hour <= 20.5)
        or (current_game_hour >= 4.5 and current_game_hour <= 7.0)
    local is_daytime = (current_game_hour >= 10.0 and current_game_hour <= 17.0)
    local wind_mag = math.abs(st.effective_wind.x) + math.abs(st.effective_wind.y)

    if is_cloudy or is_dusk_dawn then
        w_rain += 3.0
    elseif is_daytime and st.effective_cloud_coverage < 0.40 and wind_mag > 60.0 then
        w_dust += 3.0
    end

    local roll = random.next_f32() * 100.0
    if roll < w_rad then
        start_natural_storm("rad_storm")
    elseif roll < (w_rad + w_dust) then
        start_natural_storm("dust_squall")
    elseif roll < (w_rad + w_dust + w_rain) then
        start_natural_storm("downpour")
    end
end

function on_init()
    read_config()
    local resolved_mojave = forms.by_editor_id("WastelandNV")
    if resolved_mojave ~= nil and resolved_mojave > 0 then
        mojave_world_id = resolved_mojave
    end

    engine_mode = if cfg_mode == "cycle" then "cycle" else "natural"
    natural_stage = "idle"
    mod_weather_weight = 0.0
    from_preset = PRESETS.gathering_storm
    target_preset_id = "gathering_storm"
    transition_progress = 1.0
    current_wetness = 0.0

    local sh, sh_err = render_fx.register_post_shader({
        shader_key = "rain_lens",
        priority = 12,
        wgsl_source = RAIN_LENS_WGSL,
        params = { 0.0, 0.0, 0.0 },
    })
    if sh ~= nil then
        lens_shader_handle = sh
        render_fx.update_post_shader_uniforms(sh, { 0.0, 0.0, 0.0 }, false)
    elseif sh_err ~= nil then
        log.warn("dynamic-rain-wetness: register_post_shader failed: " .. sh_err.message)
    end

    local hk_h, hk_err = input.register_action("rain_overhaul_panel", cfg_panel_hotkey)
    if hk_h ~= nil then
        hotkey_handle = hk_h
    elseif hk_err ~= nil then
        log.warn("dynamic-rain-wetness: register_action failed for " .. cfg_panel_hotkey .. ": " .. hk_err.message)
    end

    events.subscribe("game-loaded")
    events.subscribe("tick")
    events_v02.subscribe("input-action")
    events_v02.subscribe("movement-tick")
    events_v02.subscribe("weather-tick")
    events_v03.subscribe("ui-menu")

    fn_panel = script.register_function("RainOverhaul_Panel", {}, "text")
    fn_preset = script.register_function("RainOverhaul_Preset", {
        { name = "preset", kind = "text", optional = true },
    }, "text")
    fn_lightning = script.register_function("RainOverhaul_Lightning", {}, "text")
    fn_demo = script.register_function("RainOverhaul_Demo", {}, "text")

    build_ui_panels()
    log.info(string.format(
        "Dynamic Rain & Wetness Overhaul 0.3.1 initialized (mode=%s, mojave_world=0x%X, hotkey=%s, lens_raindrops=%s, ground_puddles=%s, show_panel_on_start=%s)",
        engine_mode,
        mojave_world_id,
        cfg_panel_hotkey,
        tostring(cfg_lens_raindrops),
        tostring(cfg_ground_puddles),
        tostring(hud_visible)
    ))
end

function on_call(id: number, args: { any }, _ctx: any)
    if id == fn_panel then
        set_control_panel_open(not ctrl_panel_open)
        return if ctrl_panel_open then "panel-open" else "panel-closed"
    elseif id == fn_preset then
        local raw = if type(args) == "table" and type(args[1]) == "string" then args[1] else nil
        local resolved = resolve_preset_name(raw)
        if resolved == nil then
            return "valid presets: natural, mojave_sun, gathering_storm, downpour, rad_storm, dust_squall"
        end
        select_preset_manual(resolved)
        return resolved
    elseif id == fn_lightning then
        local fired = trigger_lightning_strike(true)
        return if fired then "lightning" else "skipped"
    elseif id == fn_demo then
        start_demo_sequence()
        return "demo-started"
    end
    return nil
end

function on_event_v02(kind: EventKindV02, data: any)
    if kind == "movement-tick" and type(data) == "table" then
        if data.actor == PLAYER_REF then player_swimming = data.swimming == true end
    elseif kind == "weather-tick" then
        handle_weather_tick(data)
    elseif kind == "input-action" and type(data) == "table" then
        if data.name == "rain_overhaul_panel" and data.pressed then
            play_ui_click()
            set_control_panel_open(not ctrl_panel_open)
        end
    end
end

function on_event_v03(ev: any)
    if type(ev) ~= "table" or ev.kind ~= "ui-menu" then
        return
    end
    if ev.panel_key ~= "rain_control_panel" then
        return
    end

    if ev.event_kind == "panel-closed" then
        ctrl_panel_open = false
        if hud_panel ~= nil then
            ui_menus.set_panel_visible(hud_panel, hud_visible)
        end
        refresh_ui(true)
        return
    end

    if ev.event_kind == "clicked" then
        play_ui_click()
        for _, option in ipairs(panel_options) do
            if ev.widget_id == option.id then
                local checked = not option.value()
                if option.id == "toggle_lens_drops" then
                    cfg_lens_raindrops = checked
                elseif option.id == "toggle_puddles" then
                    cfg_ground_puddles = checked
                elseif option.id == "toggle_auto_cycle" then
                    cfg_auto_cycle = checked
                    if checked then
                        engine_mode = "cycle"
                        cycle_stage_elapsed = 0.0
                    else
                        resume_natural_mojave(false)
                    end
                elseif option.id == "toggle_reverb" then
                    cfg_spatial_reverb = checked
                    if not checked and last_reverb_key ~= "" then
                        world_sim.clear_reverb_zone(LAYER_REVERB)
                        last_reverb_key, last_reverb_pos = "", nil
                    end
                elseif option.id == "toggle_audio" then
                    cfg_storm_audio = checked
                elseif option.id == "toggle_hud" then
                    hud_visible = checked
                end
                refresh_ui(true)
                return
            end
        end
        if ev.widget_id == "btn_natural" then
            resume_natural_mojave(false)
            refresh_ui(true)
        elseif ev.widget_id == "btn_sun" then
            select_preset_manual("mojave_sun")
        elseif ev.widget_id == "btn_storm" then
            select_preset_manual("gathering_storm")
        elseif ev.widget_id == "btn_downpour" then
            select_preset_manual("downpour")
        elseif ev.widget_id == "btn_rad" then
            select_preset_manual("rad_storm")
        elseif ev.widget_id == "btn_dust" then
            select_preset_manual("dust_squall")
        elseif ev.widget_id == "btn_lightning" then
            trigger_lightning_strike(true)
        elseif ev.widget_id == "btn_demo" then
            start_demo_sequence()
            set_control_panel_open(false)
        elseif ev.widget_id == "btn_soak_toggle" then
            toggle_soak_dry()
        elseif ev.widget_id == "btn_wet_auto" then
            soak_override = nil
            refresh_ui(true)
        end
    elseif ev.event_kind == "slider-changed" and ev.widget_id == "wetness_slider" then
        local v = clamp((ev.float_value or 0.0) / 100.0, 0.0, 1.0)
        soak_override = v
        current_wetness = v
        refresh_ui(true)
    end
end

function on_event(kind: EventKind, data: any)
    if kind == "game-loaded" then
        clear_all_atmosphere()
        last_weather_quantum = nil
        current_worldspace, game_minutes_accum, storm_cooldown_hours = 0, 0.0, 0.0
        pose_timer, shelter_streak = 0.0, 0
        is_sheltered, shelter_candidate, player_swimming, has_valid_pose = false, false, false, false
        current_wetness, soak_override = 0.0, nil
        natural_stage, mod_weather_weight = "idle", 0.0
        from_preset, target_preset_id, transition_progress = PRESETS.gathering_storm, "gathering_storm", 1.0
        cycle_stage_elapsed, lightning_cooldown = 0.0, 2.7
        engine_mode = cfg_mode
        if cfg_start_demo_on_load then start_demo_sequence() end
        refresh_ui(true)
        return
    end

    if kind ~= "tick" then
        return
    end

    local dt = if type(data) == "table" and type(data.dt) == "number" then clamp(data.dt, 0.0, 0.25) else TICK_DT
    if dt == 0 then return end
    tick_count += 1

    elapsed_secs += dt
    local st = weather.get_state()
    local was_overriding = weather_layer_active
    if st == nil or st.is_interior or st.is_underwater or player_swimming then
        clear_weather_and_audio_layers()
        update_lens_shader(0.0, surface_level, dt)
        pose_timer, shelter_streak = 0.0, 0
        has_valid_pose = false
        if tick_count % 20 == 0 then refresh_ui(false) end
        return
    end

    pose_timer -= dt
    if pose_timer <= 0.0 then
        sample_shelter()
        pose_timer = 0.15
    end
    update_pending_thunders(dt)
    if engine_mode == "cycle" or engine_mode == "manual" then
        mod_weather_weight = math.min(1.0, mod_weather_weight + dt / TRANSITION_SECS_NORMAL)
    end

    if engine_mode == "demo" then
        step_demo_sequence(dt)
    elseif engine_mode == "cycle" then
        cycle_stage_elapsed += dt
        if cycle_stage_elapsed >= cfg_stage_duration and transition_progress >= 0.99 then
            advance_auto_cycle()
        end
    elseif engine_mode == "natural" then
        step_natural_storm(dt)
    end

    if transition_progress < 1.0 then
        transition_progress = math.min(1.0, transition_progress + dt / transition_duration)
    end

    local a = from_preset
    local b = PRESETS[target_preset_id] or PRESETS.gathering_storm
    local t = smoothstep(transition_progress)

    if mod_weather_weight > 0.005 then
        if not weather_layer_active or transition_progress < 1.0 or natural_stage ~= "idle"
            or mod_weather_weight < 1.0 or engine_mode == "demo" or tick_count % 8 == 0 then
            apply_blended_atmosphere()
        end
    elseif weather_layer_active then
        clear_weather_and_audio_layers()
    end

    -- The snapshot was taken before this tick's layer removal.
    local exposure = if was_overriding and not weather_layer_active then 0.0 else rain_exposure(a, b, t, st)
    -- The road outside still gets rain when the player stands under an awning.
    if soak_override == nil and engine_mode ~= "demo" then
        local daylight = smoothstep((current_game_hour - 5.0) / 2.0) * (1.0 - smoothstep((current_game_hour - 17.0) / 2.0))
        local heat = if weather_layer_active and target_preset_id == "dust_squall" then 1.45 else 1.0
        local dry_rate = cfg_wet_dry_rate * lerp(0.55, 1.35, daylight) * heat
        local net = cfg_wet_accum_rate * exposure - dry_rate * (1.0 - exposure)^2
        current_wetness = clamp(current_wetness + net * dt, 0.0, 1.0)
    end
    apply_global_wetness(dt)
    pulse_active_bolt(dt)
    local target_lens = if is_sheltered or not has_valid_pose then 0.0 else exposure
    update_lens_shader(target_lens, surface_level, dt)

    if engine_mode ~= "demo" and weather_layer_active and mod_weather_weight > 0.30 and cfg_lightning_freq > 0.01 then
        local l_mul = lerp(a.lightning_mul, b.lightning_mul, t) * mod_weather_weight
        if l_mul > 0.08 then
            lightning_cooldown -= dt
            if lightning_cooldown <= 0 then
                trigger_lightning_strike(false)
                local freq_scale = clamp(cfg_lightning_freq * l_mul, 0.1, 1.5)
                lightning_cooldown = 3.7 / freq_scale + random.next_f32() * 2.3
            end
        end
    end

    if tick_count % 15 == 0 then
        refresh_ui(false)
    end
end

function on_config_changed(_key: string)
    read_config()
    if hotkey_handle ~= nil then
        mod_scope.release_handle(hotkey_handle)
        hotkey_handle = nil
    end
    local hk_h = input.register_action("rain_overhaul_panel", cfg_panel_hotkey)
    if hk_h ~= nil then
        hotkey_handle = hk_h
    end
    if not cfg_spatial_reverb and last_reverb_key ~= "" then
        world_sim.clear_reverb_zone(LAYER_REVERB)
        last_reverb_key = ""
        last_reverb_pos = nil
    end
    if cfg_mode == "cycle" then
        engine_mode = "cycle"
    elseif engine_mode == "cycle" then
        resume_natural_mojave(false)
    end
    refresh_ui(true)
    log.info("Dynamic Rain & Wetness Overhaul configuration updated")
end

function on_shutdown()
    clear_all_atmosphere()
    if lens_shader_handle ~= nil then
        render_fx.remove_post_shader(lens_shader_handle)
        lens_shader_handle = nil
    end
end
