--!strict
-- SPDX-License-Identifier: MIT OR Apache-2.0
-- Mojave Atmospherics 0.3 — Flagship Volumetric Weather & Atmospherics Showcase
-- 100% Zero-ESP Code Mods 0.3 (Luau + Naga-validated WGSL post-shader + RTGI + PBR + Spatial Audio)

local PLAYER_REF = 0x14
local LAYER_WEATHER = "mojave-atmo-weather"
local LAYER_POST = "mojave-atmo-post"
local LAYER_MUSIC = "mojave-atmo-audio"
local LAYER_PBR = "mojave-atmo-surface"
local SHADER_KEY = "mojave_volumetric_atmo"

local AUDIO_THUNDER = "assets/audio/thunder_roll.wav"
local AUDIO_RAIN = "assets/audio/rain_loop.wav"
local AUDIO_HABOOB = "assets/audio/haboob_wind.wav"
local AUDIO_RAD_THUNDER = "assets/audio/rad_thunder.wav"
local AUDIO_ASH = "assets/audio/ash_wind.wav"
local AUDIO_AURORA = "assets/audio/aurora_shimmer.wav"

-- ============================================================================
-- Naga-Validated Sandboxed WGSL Volumetric Weather & Atmospherics Shader
-- Budget: 7 functions (<=8), ~180 static stmts (<=512), ~390 DAG stmts (<=1024), ~6.8 KiB (<=16 KiB)
-- ============================================================================
local VOLUMETRIC_ATMO_WGSL = [[
fn vnoise(p: vec2<f32>) -> f32 {
 let i=floor(p);let f=fract(p);let u=f*f*f*(f*(f*6.0-15.0)+10.0);
 let h=fract(sin((i.x*127.0+i.y*311.0)+vec4<f32>(0.0,127.0,311.0,438.0))*43758.5453);
 return mix(mix(h.x,h.y,u.x),mix(h.z,h.w,u.x),u.y);
}
fn fbm(p: vec2<f32>) -> f32 {
 let m=mat2x2<f32>(0.8,-0.6,0.6,0.8);
 let q=m*p*2.04+vec2<f32>(17.3,9.2);
 return vnoise(p)*0.52+vnoise(q)*0.30+(1.0-abs(2.0*vnoise(m*q*2.02+vec2<f32>(31.7,13.5))-1.0))*0.18;
}
fn sky_mask_at(uv: vec2<f32>, sc: vec3<f32>, rz: f32, u: ModPostUniforms) -> f32 {
 let px=1.25/max(u.resolution,vec2<f32>(1.0));
 let cL=textureSample(scene_tex,scene_sampler,uv-vec2<f32>(px.x,0.0)).rgb;
 let cR=textureSample(scene_tex,scene_sampler,uv+vec2<f32>(px.x,0.0)).rgb;
 let cU=textureSample(scene_tex,scene_sampler,uv-vec2<f32>(0.0,px.y)).rgb;
 let cD=textureSample(scene_tex,scene_sampler,uv+vec2<f32>(0.0,px.y)).rgb;
 let g=length(cR-cL)+length(cD-cU);
 let w=vec3<f32>(0.299,0.587,0.114);
 let lum=dot(sc,w);
 let m=u.params[2].w;let mx=max(sc.r,max(sc.g,sc.b));
 let is_aur=smoothstep(4.5,4.9,m);
 let sm=mix(1.0-smoothstep(0.055,0.16,g),1.0-smoothstep(0.012,0.036,g),is_aur);
 let tone=mix(mix(mix(mix(
  smoothstep(0.54,0.68,lum),
  smoothstep(0.28,0.40,lum)*smoothstep(-0.01,0.035,sc.b-sc.r*0.88),
  smoothstep(0.5,0.9,m)*(1.0-smoothstep(1.5,1.9,m))),
  smoothstep(0.28,0.42,lum),
  clamp(smoothstep(1.5,1.9,m)*(1.0-smoothstep(2.5,2.9,m))+smoothstep(3.5,3.9,m)*(1.0-smoothstep(4.5,4.9,m)),0.0,1.0)),
  smoothstep(0.22,0.36,lum)*smoothstep(-0.01,0.04,sc.g-sc.r*0.90),
  smoothstep(2.5,2.9,m)*(1.0-smoothstep(3.5,3.9,m))),
  smoothstep(0.03,0.07,sc.b-sc.g)*smoothstep(0.045,0.095,sc.b-sc.r)*(1.0-smoothstep(0.32,0.46,mx))*smoothstep(0.135,0.20,rz),
  is_aur);
 return clamp(smoothstep(0.018,0.068,rz)*sm*tone,0.0,1.0);
}
fn cslab(p: vec2<f32>, sxy: vec2<f32>, th: f32, dm: f32, lit: vec3<f32>, drk: vec3<f32>, slv: f32, fl: vec3<f32>, lava: vec3<f32>, hm: f32) -> vec4<f32> {
 let d=clamp((fbm(p)-th)*3.35*dm,0.0,1.0);
 let ds=clamp((fbm(p+sxy)-th)*3.2,0.0,1.0);
 let br=exp(-ds*(2.9-hm*1.05));
 let edge=(1.0-d*0.65)*smoothstep(0.04,0.36,d);
 let c=mix(drk*(0.76+hm*0.30),lit*(0.86+hm*0.22),clamp(br*(0.30+0.70*(1.0-exp(-d*2.5)))+hm*0.24,0.0,1.0))
  +lit*slv*edge*(0.42+hm*0.62)+fl*(0.28+1.35*d)*(1.0-hm*0.25)+lava*(0.55+1.05*d)*(1.0-hm)*(1.0-br*0.35);
 return vec4<f32>(c,clamp(d*(0.86-hm*0.24),0.0,0.95));
}
fn eval_clouds(ray: vec3<f32>, sdir: vec3<f32>, fdir: vec3<f32>, u: ModPostUniforms) -> vec4<f32> {
 let rz=max(ray.z,0.008);let pr=ray.xy/(rz+0.135)*1.22;
 let dr=vec2<f32>(u.time*u.params[6].w*0.042,-u.time*u.params[6].w*0.018);
 let sxy=normalize(sdir.xy+vec2<f32>(0.0001,0.0))*0.28;
 let cth=max(dot(ray,sdir),0.0);
 let slv=(pow(cth,6.0)*0.55+pow(cth,26.0)*0.88)*max(u.params[7].w,0.25);
 let m=u.params[2].w;let fc=max(dot(ray,fdir),0.0);
 let fl=mix(vec3<f32>(0.55,0.72,1.05),vec3<f32>(0.18,0.98,0.38),smoothstep(2.5,2.9,m)*(1.0-smoothstep(3.5,3.9,m)))*(pow(fc,9.0)*0.88+pow(fc,2.6)*0.26)*u.params[7].z;
 let lava=vec3<f32>(1.15,0.28,0.05)*smoothstep(3.5,3.9,m)*(1.0-smoothstep(4.5,4.9,m));
 let th=clamp(0.68-u.params[3].w*0.36,0.22,0.68);
 let l1=cslab(pr+dr,sxy,th,u.params[5].w,u.params[5].xyz,u.params[6].xyz,slv,fl,lava,0.0);
 let l2=cslab(pr*1.52+dr*1.18+vec2<f32>(2.1,-1.3),sxy*1.15,th+0.03,u.params[5].w,u.params[5].xyz,u.params[6].xyz,slv,fl,lava,0.52);
 let l3=cslab(pr*2.32+dr*1.45+vec2<f32>(-3.4,2.6),sxy*1.35,th+0.08,u.params[5].w*0.88,u.params[5].xyz,u.params[6].xyz,slv,fl,lava,1.0);
 let t1=1.0-l1.a;let t2=t1*(1.0-l2.a);let ta=clamp(1.0-t2*(1.0-l3.a),0.0,0.96);
 return vec4<f32>((l1.rgb*l1.a+l2.rgb*l2.a*t1+l3.rgb*l3.a*t2)/max(ta,0.001),ta*smoothstep(0.024,0.20,rz));
}
fn eval_aurora(ray: vec3<f32>, u: ModPostUniforms) -> vec3<f32> {
 let rz=max(ray.z,0.01);let pr=ray.xy/(rz+0.16);let t=u.time*0.14;
 let w=fbm(pr*0.65+vec2<f32>(t*0.30,-t*0.14));
 let q1=pr*1.12+vec2<f32>(t*0.36,-t*0.16);let q2=pr*1.48+vec2<f32>(t*0.28+0.35,-t*0.12+0.18);let q3=pr*1.90+vec2<f32>(t*0.20+0.70,-t*0.09+0.36);
 let cur=vec3<f32>(0.08,1.02,0.48)*pow(max(0.0,1.0-abs(sin(q1.x*1.55+w*4.5+q1.y*0.80))),4.2)*(0.60+0.40*sin(q1.x*22.0+w*10.0+u.time*0.9))*0.98
  +vec3<f32>(0.06,0.80,0.98)*pow(max(0.0,1.0-abs(sin(q2.x*1.55+w*4.5+q2.y*0.80))),3.6)*(0.64+0.36*sin(q2.x*19.0+w*9.0+u.time*0.75))*0.82
  +vec3<f32>(0.56,0.18,1.02)*pow(max(0.0,1.0-abs(sin(q3.x*1.55+w*4.4+q3.y*0.80))),3.2)*0.68;
 let sp1=floor(pr*150.0);let sh1=fract(sin(sp1.x*127.0+sp1.y*311.0)*43758.5453);
 let sp2=floor(pr*85.0+vec2<f32>(13.0,29.0));let sh2=fract(sin(sp2.x*269.0+sp2.y*183.0)*43758.5453);
 let stars=vec3<f32>(0.90,0.96,1.0)*(smoothstep(0.986,0.999,sh1)*smoothstep(0.40,0.05,length(fract(pr*150.0)-vec2<f32>(0.5)))*(0.68+0.32*sin(u.time*2.6+sh1*62.8))*1.0
  +smoothstep(0.989,0.9995,sh2)*smoothstep(0.36,0.04,length(fract(pr*85.0+vec2<f32>(13.0,29.0))-vec2<f32>(0.5)))*(0.72+0.28*sin(u.time*1.9+sh2*41.0))*1.25);
 return cur*smoothstep(0.05,0.22,rz)*(1.0-smoothstep(0.76,0.96,rz)*0.25)+stars*smoothstep(0.04,0.16,rz);
}
fn mod_post(uv: vec2<f32>, scene: vec4<f32>, u: ModPostUniforms) -> vec4<f32> {
 let asp=max(u.params[1].w,0.5);let tf=max(u.params[0].w,0.25);let m=u.params[2].w;
 let ndc=vec2<f32>(uv.x*2.0-1.0,1.0-uv.y*2.0);
 let ray=normalize(u.params[0].xyz+u.params[1].xyz*(ndc.x*tf*asp)+u.params[2].xyz*(ndc.y*tf));
 let sdir=normalize(u.params[3].xyz+vec3<f32>(0.0,0.0,0.0001));
 let fdir=normalize(vec3<f32>(sin(u.params[7].x)*cos(u.params[7].y),cos(u.params[7].x)*cos(u.params[7].y),sin(u.params[7].y)));
 let sm=sky_mask_at(uv,scene.rgb,ray.z,u);
 let is_gld=1.0-smoothstep(0.1,0.5,m);let is_sup=smoothstep(0.5,0.9,m)*(1.0-smoothstep(1.5,1.9,m));
 let is_hab=smoothstep(1.5,1.9,m)*(1.0-smoothstep(2.5,2.9,m));let is_rad=smoothstep(2.5,2.9,m)*(1.0-smoothstep(3.5,3.9,m));
 let is_ash=smoothstep(3.5,3.9,m)*(1.0-smoothstep(4.5,4.9,m));let is_aur=smoothstep(4.5,4.9,m);
 let g_grad=mix(vec3<f32>(0.90,0.56,0.28),vec3<f32>(0.10,0.25,0.56),smoothstep(0.04,0.44,ray.z));
 let a_grad=mix(vec3<f32>(0.03,0.08,0.18),vec3<f32>(0.012,0.025,0.085),smoothstep(0.04,0.42,ray.z));
 let sky0=mix(mix(scene.rgb,g_grad,sm*is_gld*0.92),a_grad,sm*is_aur*0.94);
 let cld=eval_clouds(ray,sdir,fdir,u);let cw=sm*cld.a*(1.0-is_aur*0.80);let scos=max(dot(ray,sdir),0.0);
 let jit=fract(sin(dot(floor(uv*u.resolution),vec2<f32>(12.0,78.0)))*43758.5453);
 let suv=u.params[4].xy;let gd=(suv-uv)*0.052;let lw=vec3<f32>(0.3,0.59,0.11);let c0=vec2<f32>(0.01);let c1=vec2<f32>(0.99);
 let sh=smoothstep(0.40,0.72,dot(textureSample(scene_tex,scene_sampler,clamp(uv+gd*(1.0+jit),c0,c1)).rgb,lw))*0.32
  +smoothstep(0.40,0.72,dot(textureSample(scene_tex,scene_sampler,clamp(uv+gd*(2.0+jit),c0,c1)).rgb,lw))*0.27
  +smoothstep(0.40,0.72,dot(textureSample(scene_tex,scene_sampler,clamp(uv+gd*(3.0+jit),c0,c1)).rgb,lw))*0.23
  +smoothstep(0.40,0.72,dot(textureSample(scene_tex,scene_sampler,clamp(uv+gd*(4.0+jit),c0,c1)).rgb,lw))*0.18;
 let gr=u.params[5].xyz*(pow(scos,5.0)*0.44+pow(scos,18.0)*0.42)*sh*u.params[4].w*u.params[4].z*0.24*(1.0-cw*0.58)*(0.25+0.75*sm);
 let ep=vec2<f32>(uv.x*42.0-u.time*0.95,uv.y*24.0-u.time*0.55);let ecell=floor(ep);
 let eh=fract(sin(ecell.x*127.0+ecell.y*311.0)*43758.5453);
 let emb=smoothstep(0.955,0.998,eh)*smoothstep(0.28,0.04,length(fract(ep)-vec2<f32>(0.5)))*is_ash;
 let comp=mix(sky0,cld.rgb,cw)
  +u.params[5].xyz*(pow(scos,110.0)*0.65+pow(scos,16.0)*0.12)*u.params[4].z*(1.0-is_aur)*sm*(1.0-cld.a*0.72)
  +eval_aurora(ray,u)*sm*is_aur*(1.0-cw*0.65)
  +gr
  +vec3<f32>(0.52,0.66,0.84)*pow(vnoise(vec2<f32>(uv.x*170.0+uv.y*32.0,uv.y*14.0-u.time*12.0)),8.0)*is_sup*0.18
  +vec3<f32>(0.08,0.34,0.14)*(0.05+u.params[7].z*0.18)*is_rad*(0.28+0.72*sm)
  +vec3<f32>(1.35,0.48,0.10)*emb*1.15
  +vec3<f32>(0.012,0.06,0.055)*is_aur*(1.0-sm*0.5);
 let hab=mix(comp,mix(vec3<f32>(0.68,0.38,0.16),vec3<f32>(0.96,0.62,0.28),pow(scos,3.0)),smoothstep(0.85,0.12,uv.y)*(0.14+0.16*vnoise(vec2<f32>(uv.x*4.5-u.time*0.42,uv.y*3.0+sin(uv.x*3.0)*0.25)))*is_hab*(0.38+0.62*sm));
 let de=uv-vec2<f32>(0.5);let vig=hab*(1.0-0.11*clamp(dot(de,de)*2.0,0.0,1.0));
 return vec4<f32>(clamp(vig,vec3<f32>(0.0),vec3<f32>(1.0)),scene.a);
}
]]

-- ============================================================================
-- 6 Iconic Mojave Volumetric Weather Presets
-- ============================================================================
type WeatherPreset = {
    id: string,
    title: string,
    subtitle: string,
    mode_index: number,
    accent: { r: number, g: number, b: number },
    sun_dir: { x: number, y: number, z: number },
    cloud_coverage: number,
    cloud_density_mult: number,
    cloud_lit: { r: number, g: number, b: number },
    cloud_dark: { r: number, g: number, b: number },
    cloud_wind_speed: number,
    godray_strength: number,
    sky_zenith: { r: number, g: number, b: number },
    sky_horizon: { r: number, g: number, b: number },
    sky_lower: { r: number, g: number, b: number },
    sun_color: { r: number, g: number, b: number },
    ambient_color: { r: number, g: number, b: number },
    ambient_intensity: number,
    directional_color: { r: number, g: number, b: number },
    directional_intensity: number,
    rtgi_tint: { r: number, g: number, b: number },
    rtgi_bounce_multiplier: number,
    fog_start: number,
    fog_end: number,
    fog_density: number,
    fog_color: { r: number, g: number, b: number },
    wind_vector: { x: number, y: number, z: number },
    wind_turbulence: number,
    precipitation: { kind: PrecipitationKind, density: number, speed: number, tint: { r: number, g: number, b: number } }?,
    post_vignette: number,
    post_saturation: number,
    post_contrast: number,
    post_tint: { r: number, g: number, b: number },
    pbr_wetness: number?,
    pbr_snow: number?,
    pbr_roughness_scale: number?,
    audio_loop: string?,
    audio_volume: number,
    has_lightning: boolean,
    lightning_rad: boolean,
    lightning_color: { r: number, g: number, b: number },
    bolt_core: { r: number, g: number, b: number },
    bolt_halo: { r: number, g: number, b: number },
    scatter_label: string,
}

local PRESETS: { WeatherPreset } = {
    {
        id = "golden_cumulus",
        title = "GOLDEN HOUR CUMULUS",
        subtitle = "Towering Mojave Cumulus & Crepuscular Rays",
        mode_index = 0.0,
        accent = { r = 1.00, g = 0.74, b = 0.28 },
        sun_dir = { x = 0.66, y = 0.68, z = 0.30 },
        cloud_coverage = 0.62,
        cloud_density_mult = 1.25,
        cloud_lit = { r = 0.96, g = 0.78, b = 0.52 },
        cloud_dark = { r = 0.20, g = 0.23, b = 0.36 },
        cloud_wind_speed = 0.85,
        godray_strength = 1.15,
        sky_zenith = { r = 0.16, g = 0.38, b = 0.74 },
        sky_horizon = { r = 0.92, g = 0.62, b = 0.34 },
        sky_lower = { r = 0.72, g = 0.48, b = 0.28 },
        sun_color = { r = 1.00, g = 0.78, b = 0.42 },
        ambient_color = { r = 0.44, g = 0.34, b = 0.26 },
        ambient_intensity = 0.95,
        directional_color = { r = 1.00, g = 0.74, b = 0.40 },
        directional_intensity = 1.25,
        rtgi_tint = { r = 1.15, g = 0.88, b = 0.58 },
        rtgi_bounce_multiplier = 1.28,
        fog_start = 1600.0,
        fog_end = 16500.0,
        fog_density = 0.45,
        fog_color = { r = 0.84, g = 0.58, b = 0.36 },
        wind_vector = { x = 36.0, y = 12.0, z = 0.0 },
        wind_turbulence = 0.22,
        precipitation = nil,
        post_vignette = 0.12,
        post_saturation = 1.08,
        post_contrast = 1.05,
        post_tint = { r = 1.03, g = 0.96, b = 0.88 },
        pbr_wetness = nil,
        pbr_snow = nil,
        pbr_roughness_scale = nil,
        audio_loop = nil,
        audio_volume = 0.0,
        has_lightning = false,
        lightning_rad = false,
        lightning_color = { r = 0.8, g = 0.9, b = 1.0 },
        bolt_core = { r = 1.0, g = 1.0, b = 1.0 },
        bolt_halo = { r = 0.5, g = 0.7, b = 1.0 },
        scatter_label = "HG Silver Lining",
    },
    {
        id = "monsoon_supercell",
        title = "MONSOON SUPERCELL",
        subtitle = "Cumulonimbus Storm Wall & Forked Lightning",
        mode_index = 1.0,
        accent = { r = 0.52, g = 0.82, b = 1.00 },
        sun_dir = { x = 0.48, y = 0.80, z = 0.36 },
        cloud_coverage = 0.86,
        cloud_density_mult = 1.44,
        cloud_lit = { r = 0.44, g = 0.52, b = 0.64 },
        cloud_dark = { r = 0.06, g = 0.08, b = 0.13 },
        cloud_wind_speed = 2.20,
        godray_strength = 0.22,
        sky_zenith = { r = 0.22, g = 0.27, b = 0.36 },
        sky_horizon = { r = 0.36, g = 0.42, b = 0.50 },
        sky_lower = { r = 0.28, g = 0.32, b = 0.39 },
        sun_color = { r = 0.58, g = 0.66, b = 0.82 },
        ambient_color = { r = 0.24, g = 0.29, b = 0.38 },
        ambient_intensity = 0.78,
        directional_color = { r = 0.52, g = 0.62, b = 0.82 },
        directional_intensity = 0.48,
        rtgi_tint = { r = 0.70, g = 0.84, b = 1.12 },
        rtgi_bounce_multiplier = 0.96,
        fog_start = 520.0,
        fog_end = 7800.0,
        fog_density = 0.68,
        fog_color = { r = 0.30, g = 0.36, b = 0.45 },
        wind_vector = { x = 145.0, y = -55.0, z = 0.0 },
        wind_turbulence = 0.72,
        precipitation = {
            kind = "rain",
            density = 1.45,
            speed = 1.55,
            tint = { r = 0.78, g = 0.86, b = 0.98 },
        },
        post_vignette = 0.22,
        post_saturation = 0.88,
        post_contrast = 1.08,
        post_tint = { r = 0.88, g = 0.94, b = 1.05 },
        pbr_wetness = 0.55,
        pbr_snow = nil,
        pbr_roughness_scale = 0.58,
        audio_loop = AUDIO_RAIN,
        audio_volume = 0.58,
        has_lightning = true,
        lightning_rad = false,
        lightning_color = { r = 0.65, g = 0.82, b = 1.00 },
        bolt_core = { r = 4.2, g = 6.4, b = 9.8 },
        bolt_halo = { r = 0.38, g = 0.80, b = 3.8 },
        scatter_label = "Storm Flash + Wet PBR",
    },
    {
        id = "mojave_haboob",
        title = "MOJAVE HABOOB",
        subtitle = "Burnt-Ochre Sandstorm & Mie Amber Shafts",
        mode_index = 2.0,
        accent = { r = 0.98, g = 0.58, b = 0.24 },
        sun_dir = { x = 0.58, y = 0.75, z = 0.30 },
        cloud_coverage = 0.82,
        cloud_density_mult = 1.40,
        cloud_lit = { r = 0.94, g = 0.56, b = 0.25 },
        cloud_dark = { r = 0.24, g = 0.11, b = 0.05 },
        cloud_wind_speed = 2.85,
        godray_strength = 1.35,
        sky_zenith = { r = 0.54, g = 0.33, b = 0.17 },
        sky_horizon = { r = 0.86, g = 0.54, b = 0.26 },
        sky_lower = { r = 0.70, g = 0.43, b = 0.20 },
        sun_color = { r = 1.00, g = 0.68, b = 0.32 },
        ambient_color = { r = 0.48, g = 0.31, b = 0.16 },
        ambient_intensity = 0.92,
        directional_color = { r = 0.98, g = 0.64, b = 0.30 },
        directional_intensity = 0.88,
        rtgi_tint = { r = 1.18, g = 0.80, b = 0.44 },
        rtgi_bounce_multiplier = 1.18,
        fog_start = 240.0,
        fog_end = 3600.0,
        fog_density = 0.82,
        fog_color = { r = 0.78, g = 0.49, b = 0.24 },
        wind_vector = { x = 210.0, y = -65.0, z = 0.0 },
        wind_turbulence = 0.88,
        precipitation = {
            kind = "sandstorm",
            density = 1.25,
            speed = 1.75,
            tint = { r = 0.88, g = 0.60, b = 0.30 },
        },
        post_vignette = 0.24,
        post_saturation = 0.98,
        post_contrast = 1.07,
        post_tint = { r = 1.04, g = 0.88, b = 0.68 },
        pbr_wetness = nil,
        pbr_snow = nil,
        pbr_roughness_scale = nil,
        audio_loop = AUDIO_HABOOB,
        audio_volume = 0.62,
        has_lightning = false,
        lightning_rad = false,
        lightning_color = { r = 1.0, g = 0.72, b = 0.35 },
        bolt_core = { r = 1.0, g = 0.8, b = 0.4 },
        bolt_halo = { r = 0.9, g = 0.5, b = 0.2 },
        scatter_label = "Mie Dust Shafts",
    },
    {
        id = "rad_storm",
        title = "GLOWING SEA RAD-STORM",
        subtitle = "Cherenkov Emerald Cloud Glow & Plasma Arcs",
        mode_index = 3.0,
        accent = { r = 0.26, g = 0.98, b = 0.46 },
        sun_dir = { x = 0.44, y = 0.82, z = 0.36 },
        cloud_coverage = 0.84,
        cloud_density_mult = 1.42,
        cloud_lit = { r = 0.24, g = 0.74, b = 0.38 },
        cloud_dark = { r = 0.04, g = 0.11, b = 0.10 },
        cloud_wind_speed = 1.95,
        godray_strength = 0.78,
        sky_zenith = { r = 0.14, g = 0.30, b = 0.26 },
        sky_horizon = { r = 0.28, g = 0.56, b = 0.38 },
        sky_lower = { r = 0.20, g = 0.40, b = 0.28 },
        sun_color = { r = 0.44, g = 0.96, b = 0.52 },
        ambient_color = { r = 0.18, g = 0.38, b = 0.25 },
        ambient_intensity = 0.88,
        directional_color = { r = 0.42, g = 0.92, b = 0.48 },
        directional_intensity = 0.68,
        rtgi_tint = { r = 0.52, g = 1.32, b = 0.66 },
        rtgi_bounce_multiplier = 1.38,
        fog_start = 380.0,
        fog_end = 5600.0,
        fog_density = 0.74,
        fog_color = { r = 0.22, g = 0.44, b = 0.29 },
        wind_vector = { x = 130.0, y = 45.0, z = 0.0 },
        wind_turbulence = 0.68,
        precipitation = {
            kind = "rad-storm",
            density = 1.15,
            speed = 1.25,
            tint = { r = 0.38, g = 0.98, b = 0.48 },
        },
        post_vignette = 0.22,
        post_saturation = 1.06,
        post_contrast = 1.08,
        post_tint = { r = 0.84, g = 1.04, b = 0.86 },
        pbr_wetness = 0.35,
        pbr_snow = nil,
        pbr_roughness_scale = 0.72,
        audio_loop = AUDIO_RAIN,
        audio_volume = 0.42,
        has_lightning = true,
        lightning_rad = true,
        lightning_color = { r = 0.24, g = 0.98, b = 0.44 },
        bolt_core = { r = 1.2, g = 7.8, b = 2.4 },
        bolt_halo = { r = 0.14, g = 3.4, b = 0.52 },
        scatter_label = "Cherenkov + Emerald RTGI",
    },
    {
        id = "nuclear_ashfall",
        title = "NUCLEAR ASHFALL",
        subtitle = "Pyroclastic Ember Undersides & Volcanic Dusk",
        mode_index = 4.0,
        accent = { r = 1.00, g = 0.42, b = 0.16 },
        sun_dir = { x = 0.55, y = 0.79, z = 0.26 },
        cloud_coverage = 0.84,
        cloud_density_mult = 1.42,
        cloud_lit = { r = 0.82, g = 0.30, b = 0.12 },
        cloud_dark = { r = 0.08, g = 0.04, b = 0.06 },
        cloud_wind_speed = 1.45,
        godray_strength = 0.95,
        sky_zenith = { r = 0.28, g = 0.15, b = 0.16 },
        sky_horizon = { r = 0.72, g = 0.30, b = 0.16 },
        sky_lower = { r = 0.52, g = 0.22, b = 0.14 },
        sun_color = { r = 1.00, g = 0.48, b = 0.18 },
        ambient_color = { r = 0.36, g = 0.19, b = 0.14 },
        ambient_intensity = 0.85,
        directional_color = { r = 0.96, g = 0.44, b = 0.18 },
        directional_intensity = 0.82,
        rtgi_tint = { r = 1.28, g = 0.60, b = 0.36 },
        rtgi_bounce_multiplier = 1.25,
        fog_start = 420.0,
        fog_end = 6200.0,
        fog_density = 0.70,
        fog_color = { r = 0.54, g = 0.24, b = 0.16 },
        wind_vector = { x = 95.0, y = -35.0, z = 0.0 },
        wind_turbulence = 0.52,
        precipitation = {
            kind = "ash",
            density = 1.35,
            speed = 0.95,
            tint = { r = 0.92, g = 0.54, b = 0.34 },
        },
        post_vignette = 0.24,
        post_saturation = 1.04,
        post_contrast = 1.10,
        post_tint = { r = 1.05, g = 0.86, b = 0.76 },
        pbr_wetness = nil,
        pbr_snow = nil,
        pbr_roughness_scale = nil,
        audio_loop = AUDIO_ASH,
        audio_volume = 0.55,
        has_lightning = false,
        lightning_rad = false,
        lightning_color = { r = 1.0, g = 0.45, b = 0.15 },
        bolt_core = { r = 1.0, g = 0.5, b = 0.2 },
        bolt_halo = { r = 0.8, g = 0.3, b = 0.1 },
        scatter_label = "Molten Undersides",
    },
    {
        id = "aurora_snow",
        title = "SIERRA AURORA & SNOW",
        subtitle = "Bioluminescent Aurora Curtains & Starlight",
        mode_index = 5.0,
        accent = { r = 0.24, g = 0.96, b = 0.82 },
        sun_dir = { x = 0.42, y = 0.76, z = -0.22 },
        cloud_coverage = 0.26,
        cloud_density_mult = 0.82,
        cloud_lit = { r = 0.22, g = 0.56, b = 0.62 },
        cloud_dark = { r = 0.05, g = 0.10, b = 0.18 },
        cloud_wind_speed = 0.55,
        godray_strength = 0.20,
        sky_zenith = { r = 0.02, g = 0.05, b = 0.20 },
        sky_horizon = { r = 0.05, g = 0.11, b = 0.28 },
        sky_lower = { r = 0.03, g = 0.08, b = 0.20 },
        sun_color = { r = 0.42, g = 0.88, b = 0.92 },
        ambient_color = { r = 0.12, g = 0.22, b = 0.30 },
        ambient_intensity = 0.72,
        directional_color = { r = 0.34, g = 0.74, b = 0.86 },
        directional_intensity = 0.45,
        rtgi_tint = { r = 0.48, g = 1.18, b = 1.14 },
        rtgi_bounce_multiplier = 1.32,
        fog_start = 850.0,
        fog_end = 11500.0,
        fog_density = 0.48,
        fog_color = { r = 0.09, g = 0.18, b = 0.28 },
        wind_vector = { x = 28.0, y = 18.0, z = 0.0 },
        wind_turbulence = 0.26,
        precipitation = {
            kind = "snow",
            density = 1.30,
            speed = 0.85,
            tint = { r = 0.86, g = 0.96, b = 1.00 },
        },
        post_vignette = 0.18,
        post_saturation = 1.06,
        post_contrast = 1.06,
        post_tint = { r = 0.84, g = 0.98, b = 1.06 },
        pbr_wetness = nil,
        pbr_snow = 0.22,
        pbr_roughness_scale = 1.05,
        audio_loop = AUDIO_AURORA,
        audio_volume = 0.48,
        has_lightning = false,
        lightning_rad = false,
        lightning_color = { r = 0.2, g = 0.95, b = 0.8 },
        bolt_core = { r = 0.4, g = 1.0, b = 0.9 },
        bolt_halo = { r = 0.2, g = 0.8, b = 0.7 },
        scatter_label = "3D Aurora + Frost PBR",
    },
}

-- ============================================================================
-- Runtime Configuration & Lightweight State (Zero Per-Tick Table Churn!)
-- ============================================================================
local cfg_preset = "golden_cumulus"
local cfg_auto_cycle = false
local cfg_cycle_interval = 28.0
local cfg_cycle_key = "KeyG"
local cfg_hud_key = "KeyH"
local cfg_show_hud = true
local cfg_enable_audio = true
local cfg_enable_pbr = true
local cfg_cloud_detail = 1.0
local cfg_godray_intensity = 1.0
local cfg_lightning_showcase = false

local active_idx = 1
local shader_handle: RenderFxOwnedHandle? = nil
local input_cycle_handle: OwnedHandle? = nil
local input_hud_handle: OwnedHandle? = nil
local tick_count = 0
local cycle_ticks = 0
local weather_applied_idx = 0
local audio_applied_path: string? = nil
local pbr_applied_key: string? = nil
local was_interior = false

-- Cached player pose & calibrated camera projection
local cached_px = -67780.0
local cached_py = 2480.0
local cached_pz = 8380.0
local cached_yaw = 30.0
local cached_pit = 13.0
local pitch_sign = 1.0
local tan_half_fov = 0.5756
local calibrated_cam = false
local cached_sun_uv_x = 0.65
local cached_sun_uv_y = 0.25
local cached_sun_vis = 0.9

-- Reusable 32-float uniform buffer to prevent per-tick Luau GC pressure
local shader_params: { number } = {}
for i = 1, 32 do
    shader_params[i] = 0.0
end

-- Active lightning state
local lightning_cooldown = 40
local flash_ticks_left = 0
local flash_max_ticks = 30
local flash_az_rad = 0.55
local flash_el_rad = 0.28
local active_flash_light: OwnedHandle? = nil
local active_thunder_sound: OwnedHandle? = nil
local active_bolt_handles: { OwnedHandle } = {}
type BoltSeg = {
    a: { x: number, y: number, z: number },
    b: { x: number, y: number, z: number },
    width: number,
}
local active_bolt: { BoltSeg } = {}

-- Compact HUD pill handles
local hud_bg: OwnedHandle? = nil
local hud_accent_bar: OwnedHandle? = nil
local hud_title: OwnedHandle? = nil
local hud_sub: OwnedHandle? = nil
local hud_meta: OwnedHandle? = nil
local hud_hint: OwnedHandle? = nil
local hud_created = false

-- ============================================================================
-- Helpers
-- ============================================================================
local function vec3_norm(x: number, y: number, z: number): (number, number, number)
    local l = math.sqrt(x * x + y * y + z * z)
    if l < 1e-6 then
        return 0.0, 1.0, 0.0
    end
    return x / l, y / l, z / l
end

local function find_preset_index(name: string): number
    local lower = string.lower(name)
    for i, p in ipairs(PRESETS) do
        if p.id == lower or tostring(i) == lower then
            return i
        end
    end
    return 1
end

local function read_config()
    local p = config.get_text("preset")
    if p ~= nil and #p > 0 then
        cfg_preset = string.lower(p)
    end
    local ac = config.get_bool("auto_cycle")
    if ac ~= nil then
        cfg_auto_cycle = ac
    end
    if cfg_preset == "cycle" then
        cfg_auto_cycle = true
    else
        active_idx = find_preset_index(cfg_preset)
    end
    local ci = config.get_float("cycle_interval_secs")
    if ci ~= nil then
        cfg_cycle_interval = math.clamp(ci, 6.0, 300.0)
    end
    local ck = config.get_text("cycle_key")
    if ck ~= nil and #ck > 0 then
        cfg_cycle_key = ck
    end
    local hk = config.get_text("toggle_hud_key")
    if hk ~= nil and #hk > 0 then
        cfg_hud_key = hk
    end
    local sh = config.get_bool("show_hud")
    if sh ~= nil then
        cfg_show_hud = sh
    end
    local ea = config.get_bool("enable_audio")
    if ea ~= nil then
        cfg_enable_audio = ea
    end
    local ep = config.get_bool("enable_pbr_surface")
    if ep ~= nil then
        cfg_enable_pbr = ep
    end
    local cd = config.get_float("cloud_detail")
    if cd ~= nil then
        cfg_cloud_detail = math.clamp(cd, 0.25, 1.5)
    end
    local gi = config.get_float("godray_intensity")
    if gi ~= nil then
        cfg_godray_intensity = math.clamp(gi, 0.0, 1.5)
    end
    local ls = config.get_bool("lightning_showcase")
    if ls ~= nil then
        cfg_lightning_showcase = ls
    end
end

local function refresh_player_angles()
    local ok_yaw, yaw = pcall(script.call, "GetAngle", PLAYER_REF, { "Z" })
    local ok_pit, pit = pcall(script.call, "GetAngle", PLAYER_REF, { "X" })
    if ok_yaw and type(yaw) == "number" then cached_yaw = yaw end
    if ok_pit and type(pit) == "number" then cached_pit = pit end
end

local function refresh_player_pos()
    local ok_x, px = pcall(script.call, "GetPos", PLAYER_REF, { "X" })
    local ok_y, py = pcall(script.call, "GetPos", PLAYER_REF, { "Y" })
    local ok_z, pz = pcall(script.call, "GetPos", PLAYER_REF, { "Z" })
    if ok_x and type(px) == "number" then cached_px = px end
    if ok_y and type(py) == "number" then cached_py = py end
    if ok_z and type(pz) == "number" then cached_pz = pz end
end

local function compute_camera_basis(yaw_deg: number, pit_deg: number, p_sign: number): (
    number, number, number,
    number, number, number,
    number, number, number
)
    local yr = math.rad(yaw_deg)
    local pr = math.rad(pit_deg * p_sign)
    local cp = math.cos(pr)
    local sp = math.sin(pr)
    local sy = math.sin(yr)
    local cy = math.cos(yr)
    local fx, fy, fz = sy * cp, cy * cp, sp
    local rx, ry, rz = cy, -sy, 0.0
    local ux, uy, uz = -sy * sp, -cy * sp, cp
    return fx, fy, fz, rx, ry, rz, ux, uy, uz
end

local function calibrate_camera_projection()
    refresh_player_pos()
    refresh_player_angles()
    local eye_z = cached_pz + 115.0
    local d = 40000.0
    local fx1, fy1, fz1, _, _, _, ux1, uy1, uz1 = compute_camera_basis(cached_yaw, cached_pit, 1.0)
    local fx2, fy2, fz2, _, _, _, ux2, uy2, uz2 = compute_camera_basis(cached_yaw, cached_pit, -1.0)
    local s1 = hud_overlay.world_to_screen({ x = cached_px + fx1 * d, y = cached_py + fy1 * d, z = eye_z + fz1 * d })
    local s2 = hud_overlay.world_to_screen({ x = cached_px + fx2 * d, y = cached_py + fy2 * d, z = eye_z + fz2 * d })
    if s1 ~= nil and s2 ~= nil then
        local e1 = (s1.x - 0.5) * (s1.x - 0.5) + (s1.y - 0.5) * (s1.y - 0.5)
        local e2 = (s2.x - 0.5) * (s2.x - 0.5) + (s2.y - 0.5) * (s2.y - 0.5)
        local cfx, cfy, cfz, cux, cuy, cuz
        if e2 < e1 then
            pitch_sign = -1.0
            cfx, cfy, cfz, cux, cuy, cuz = fx2, fy2, fz2, ux2, uy2, uz2
        else
            pitch_sign = 1.0
            cfx, cfy, cfz, cux, cuy, cuz = fx1, fy1, fz1, ux1, uy1, uz1
        end
        local ang = math.rad(12.0)
        local tx = cfx * math.cos(ang) + cux * math.sin(ang)
        local ty = cfy * math.cos(ang) + cuy * math.sin(ang)
        local tz = cfz * math.cos(ang) + cuz * math.sin(ang)
        local su = hud_overlay.world_to_screen({ x = cached_px + tx * d, y = cached_py + ty * d, z = eye_z + tz * d })
        if su ~= nil and su.on_screen and su.y < 0.48 then
            local ndc_y = (0.5 - su.y) * 2.0
            if ndc_y > 0.05 then
                tan_half_fov = math.clamp(math.tan(ang) / ndc_y, 0.30, 1.25)
                calibrated_cam = true
                log.info(string.format(
                    "mojave-atmospherics: calibrated camera (yaw=%.1f pit=%.1f sign=%.0f tan_half_fov=%.4f)",
                    cached_yaw, cached_pit, pitch_sign, tan_half_fov
                ))
            end
        end
    end
end

-- ============================================================================
-- Cleanup & Compact HUD Pill
-- ============================================================================
local function release_flash_handles()
    if active_flash_light ~= nil then
        mod_scope.release_handle(active_flash_light)
        active_flash_light = nil
    end
    for _, h in ipairs(active_bolt_handles) do
        mod_scope.release_handle(h)
    end
    table.clear(active_bolt_handles)
    table.clear(active_bolt)
    flash_ticks_left = 0
end

local function release_thunder_sound()
    if active_thunder_sound ~= nil then
        audio.stop_sound(active_thunder_sound)
        active_thunder_sound = nil
    end
end

local function destroy_hud()
    if not hud_created then
        return
    end
    if hud_bg ~= nil then mod_scope.release_handle(hud_bg); hud_bg = nil end
    if hud_accent_bar ~= nil then mod_scope.release_handle(hud_accent_bar); hud_accent_bar = nil end
    if hud_title ~= nil then mod_scope.release_handle(hud_title); hud_title = nil end
    if hud_sub ~= nil then mod_scope.release_handle(hud_sub); hud_sub = nil end
    if hud_meta ~= nil then mod_scope.release_handle(hud_meta); hud_meta = nil end
    if hud_hint ~= nil then mod_scope.release_handle(hud_hint); hud_hint = nil end
    hud_created = false
end

local function update_hud(preset: WeatherPreset)
    if not cfg_show_hud then
        destroy_hud()
        return
    end
    local ac = preset.accent
    local bg_spec = {
        x = 0.016,
        y = 0.042,
        w = 0.305,
        h = 0.118,
        fill = { r = 0.03, g = 0.05, b = 0.08, a = 0.86 },
        border_width = 1.5,
        border_color = { r = ac.r, g = ac.g, b = ac.b, a = 0.90 },
        z_order = 12,
    }
    local bar_spec = {
        x = 0.020,
        y = 0.048,
        w = 0.0045,
        h = 0.106,
        fill = { r = ac.r, g = ac.g, b = ac.b, a = 0.98 },
        z_order = 13,
    }
    local title_str = string.format("[%d/6] %s", active_idx, preset.title)
    local wind_mph = math.floor(math.sqrt(preset.wind_vector.x * preset.wind_vector.x + preset.wind_vector.y * preset.wind_vector.y) * 0.22 + 0.5)
    local cov_pct = math.floor(preset.cloud_coverage * 100.0 + 0.5)
    local meta_str = string.format("Clouds %d%% | Wind %d mph | %s", cov_pct, wind_mph, preset.scatter_label)
    local hint_str = string.format("[%s] Next Weather  |  [%s] Toggle HUD", cfg_cycle_key, cfg_hud_key)

    local t_spec = {
        x = 0.030, y = 0.050, text = title_str, font_size = 15.0,
        color = { r = ac.r, g = ac.g, b = ac.b, a = 1.0 },
        align = "left", shadow = false, z_order = 14,
    }
    local s_spec = {
        x = 0.030, y = 0.077, text = preset.subtitle, font_size = 12.0,
        color = { r = 0.94, g = 0.96, b = 0.98, a = 0.98 },
        align = "left", shadow = false, z_order = 14,
    }
    local m_spec = {
        x = 0.030, y = 0.103, text = meta_str, font_size = 11.0,
        color = { r = 0.80, g = 0.86, b = 0.92, a = 0.95 },
        align = "left", shadow = false, z_order = 14,
    }
    local h_spec = {
        x = 0.030, y = 0.129, text = hint_str, font_size = 10.5,
        color = { r = 0.62, g = 0.72, b = 0.80, a = 0.90 },
        align = "left", shadow = false, z_order = 14,
    }

    if not hud_created then
        hud_bg = hud_overlay.draw_rect(bg_spec)
        hud_accent_bar = hud_overlay.draw_rect(bar_spec)
        hud_title = hud_overlay.draw_text(t_spec)
        hud_sub = hud_overlay.draw_text(s_spec)
        hud_meta = hud_overlay.draw_text(m_spec)
        hud_hint = hud_overlay.draw_text(h_spec)
        hud_created = true
    else
        if hud_bg ~= nil then hud_overlay.update_rect(hud_bg, bg_spec) end
        if hud_accent_bar ~= nil then hud_overlay.update_rect(hud_accent_bar, bar_spec) end
        if hud_title ~= nil then hud_overlay.update_text(hud_title, t_spec) end
        if hud_sub ~= nil then hud_overlay.update_text(hud_sub, s_spec) end
        if hud_meta ~= nil then hud_overlay.update_text(hud_meta, m_spec) end
        if hud_hint ~= nil then hud_overlay.update_text(hud_hint, h_spec) end
    end
end

-- ============================================================================
-- Forked 3D Lightning Bolts + World Flash + Internal Cloud Illumination + Audio
-- ============================================================================
local function spawn_jagged_bolt(
    preset: WeatherPreset,
    base_x: number, base_y: number, base_z: number,
    right_x: number, right_y: number, fwd_x: number, fwd_y: number
)
    table.clear(active_bolt)
    local segments = 8
    local top_z = base_z + 1380.0
    local bottom_z = base_z - 40.0
    local prev = {
        x = base_x + right_x * ((random.next_f32() - 0.5) * 140.0),
        y = base_y + right_y * ((random.next_f32() - 0.5) * 140.0),
        z = top_z,
    }
    local branch_nodes: { { x: number, y: number, z: number } } = {}
    for i = 1, segments do
        local t = i / segments
        local z = top_z + (bottom_z - top_z) * t
        local zigzag = if i % 2 == 0 then 1.0 else -1.0
        local jitter = if i == segments then 0.0 else zigzag * (55.0 + random.next_f32() * 75.0)
        local depth_j = if i == segments then 0.0 else (random.next_f32() - 0.5) * 65.0
        local next_pt = {
            x = base_x + right_x * jitter + fwd_x * depth_j,
            y = base_y + right_y * jitter + fwd_y * depth_j,
            z = z,
        }
        table.insert(active_bolt, { a = prev, b = next_pt, width = 15.0 - 7.0 * t })
        if i == 2 or i == 4 or i == 6 then
            table.insert(branch_nodes, next_pt)
        end
        prev = next_pt
    end

    for idx, anchor in ipairs(branch_nodes) do
        local side_dir = if idx % 2 == 1 then 1.0 else -1.0
        local knee = {
            x = anchor.x + right_x * (side_dir * (115.0 + random.next_f32() * 70.0)),
            y = anchor.y + right_y * (side_dir * (115.0 + random.next_f32() * 70.0)),
            z = anchor.z - (135.0 + random.next_f32() * 55.0),
        }
        local tip = {
            x = knee.x + right_x * (side_dir * (95.0 + random.next_f32() * 75.0)),
            y = knee.y + right_y * (side_dir * (95.0 + random.next_f32() * 75.0)),
            z = knee.z - (145.0 + random.next_f32() * 65.0),
        }
        table.insert(active_bolt, { a = anchor, b = knee, width = 8.5 })
        table.insert(active_bolt, { a = knee, b = tip, width = 4.5 })
    end

    for _, seg in ipairs(active_bolt) do
        local halo_h = vfx.set_rope(nil, {
            start = seg.a, ["end"] = seg.b, width = seg.width * 2.8,
            color = preset.bolt_halo, alpha = 0.45, sag = 0.0, segments = 2, emissive = true,
        })
        if halo_h ~= nil then table.insert(active_bolt_handles, halo_h) end
        local core_h = vfx.set_rope(nil, {
            start = seg.a, ["end"] = seg.b, width = seg.width * 0.95,
            color = preset.bolt_core, alpha = 1.0, sag = 0.0, segments = 2, emissive = true,
        })
        if core_h ~= nil then table.insert(active_bolt_handles, core_h) end
    end
end

local function pulse_active_bolt(preset: WeatherPreset)
    if #active_bolt == 0 or flash_ticks_left <= 0 then
        return
    end
    local pulse = math.clamp(flash_ticks_left / flash_max_ticks, 0.35, 1.0)
    local hot_col = if preset.lightning_rad
        then { r = 4.2 * pulse, g = 9.5 * pulse, b = 5.2 * pulse }
        else { r = 7.5 * pulse, g = 8.6 * pulse, b = 10.0 * pulse }
    for _, seg in ipairs(active_bolt) do
        vfx.draw_beam({
            start = seg.a, ["end"] = seg.b, width = seg.width * 0.45 * pulse,
            color = hot_col, alpha = 1.0, sag = 0.0, segments = 2, emissive = true,
        })
    end
end

local function trigger_storm_strike(preset: WeatherPreset)
    local rad = math.rad(cached_yaw)
    local fwd_x, fwd_y = math.sin(rad), math.cos(rad)
    local right_x, right_y = math.cos(rad), -math.sin(rad)

    local dist = 1520.0 + random.next_f32() * 280.0
    local lateral = if cfg_lightning_showcase then 280.0 else (random.next_f32() - 0.5) * 480.0
    local strike_x = cached_px + fwd_x * dist + right_x * lateral
    local strike_y = cached_py + fwd_y * dist + right_y * lateral
    local strike_z = cached_pz + 180.0
    local strike_pos = { x = strike_x, y = strike_y, z = strike_z }

    local dx = strike_x - cached_px
    local dy = strike_y - cached_py
    local dz = (strike_z + 760.0) - (cached_pz + 115.0)
    local horiz = math.max(math.sqrt(dx * dx + dy * dy), 1.0)
    flash_az_rad = math.atan2(dx, dy)
    flash_el_rad = math.atan2(dz, horiz)

    weather.trigger_lightning(strike_pos, 0.16, preset.lightning_color)
    release_flash_handles()
    spawn_jagged_bolt(preset, strike_x, strike_y, strike_z, right_x, right_y, fwd_x, fwd_y)

    local light_h = vfx.spawn_dynamic_light({
        kind = "point",
        position = { x = strike_x, y = strike_y, z = strike_z + 360.0 },
        color = preset.lightning_color,
        intensity = 240.0,
        radius = 2800.0,
        casts_shadows = false,
        flicker_amplitude = 0.22,
        flicker_hz = 22.0,
    })
    if light_h ~= nil then active_flash_light = light_h end
    flash_ticks_left = if cfg_lightning_showcase then 44 else flash_max_ticks
    pulse_active_bolt(preset)

    if cfg_enable_audio then
        release_thunder_sound()
        local wav = if preset.lightning_rad then AUDIO_RAD_THUNDER else AUDIO_THUNDER
        local snd_h = audio.play_sound_3d(wav, strike_pos, 0.95, 0.94 + random.next_f32() * 0.14, 450.0, 5200.0)
        if snd_h ~= nil then active_thunder_sound = snd_h end
    end

    log.info(string.format(
        "mojave-atmospherics: %s lightning strike triggered (az=%.2f el=%.2f segs=%d)",
        preset.id, flash_az_rad, flash_el_rad, #active_bolt
    ))
end

local function emit_ambient_particles(preset: WeatherPreset)
    local rad = math.rad(cached_yaw)
    local fx, fy = math.sin(rad), math.cos(rad)
    local rx, ry = math.cos(rad), -math.sin(rad)
    local off_f = 320.0 + random.next_f32() * 480.0
    local off_r = (random.next_f32() - 0.5) * 650.0
    local pos = { x = cached_px + fx * off_f + rx * off_r, y = cached_py + fy * off_f + ry * off_r, z = cached_pz + 90.0 + random.next_f32() * 220.0 }

    if preset.id == "mojave_haboob" then
        vfx.burst_particles({
            position = pos,
            velocity = { x = preset.wind_vector.x * 0.65, y = preset.wind_vector.y * 0.65, z = 14.0 },
            spread_angle = 0.65, rate = 0.0, lifetime = 2.4, size_start = 48.0, size_end = 130.0,
            color_start = { r = 0.84, g = 0.54, b = 0.25 }, color_end = { r = 0.68, g = 0.42, b = 0.19 },
            alpha = 0.18, gravity = -2.0, burst_count = 6,
        })
    elseif preset.id == "nuclear_ashfall" then
        vfx.burst_particles({
            position = pos, velocity = { x = 42.0, y = -18.0, z = 24.0 },
            spread_angle = 1.15, rate = 0.0, lifetime = 2.8, size_start = 4.5, size_end = 1.5,
            color_start = { r = 1.0, g = 0.45, b = 0.10 }, color_end = { r = 0.95, g = 0.22, b = 0.04 },
            alpha = 0.85, gravity = -6.0, additive = true, burst_count = 10,
        })
    elseif preset.id == "rad_storm" then
        vfx.burst_particles({
            position = pos, velocity = { x = 32.0, y = 14.0, z = 18.0 },
            spread_angle = 1.25, rate = 0.0, lifetime = 2.6, size_start = 5.0, size_end = 1.8,
            color_start = { r = 0.28, g = 1.0, b = 0.42 }, color_end = { r = 0.10, g = 0.85, b = 0.35 },
            alpha = 0.72, gravity = -3.0, additive = true, burst_count = 8,
        })
    end
end

-- ============================================================================
-- Apply Weather Preset Layers & Lightweight Per-Tick Uniform Push
-- ============================================================================
local function clear_all_outdoors()
    weather.clear_layer(LAYER_WEATHER)
    vfx.clear_post_process_layer(LAYER_POST)
    if audio_applied_path ~= nil then
        audio.clear_music_layer(LAYER_MUSIC)
        audio_applied_path = nil
    end
    if pbr_applied_key ~= nil then
        render_fx.clear_material_override_layer(LAYER_PBR)
        pbr_applied_key = nil
    end
    if shader_handle ~= nil then
        render_fx.update_post_shader_uniforms(shader_handle, shader_params, false)
    end
    release_flash_handles()
    release_thunder_sound()
    weather_applied_idx = 0
end

local function apply_preset_layers(preset: WeatherPreset, phase: number, refresh_hud: boolean)
    local gust = 1.0 + 0.16 * math.sin(phase * 0.05)
    local sun_x, sun_y, sun_z = vec3_norm(preset.sun_dir.x, preset.sun_dir.y, preset.sun_dir.z)

    weather.set_layer(
        { name = LAYER_WEATHER, priority = 20, weight = 1.0, mode = "override" },
        {
            sky_zenith = preset.sky_zenith,
            sky_horizon = preset.sky_horizon,
            sky_lower = preset.sky_lower,
            sun_color = preset.sun_color,
            sun_direction = { x = sun_x, y = sun_y, z = sun_z },
            ambient_color = preset.ambient_color,
            ambient_intensity = preset.ambient_intensity,
            directional_color = preset.directional_color,
            directional_intensity = preset.directional_intensity,
            rtgi_tint = preset.rtgi_tint,
            rtgi_bounce_multiplier = preset.rtgi_bounce_multiplier,
            fog_start = preset.fog_start,
            fog_end = preset.fog_end,
            fog_density = preset.fog_density,
            fog_color = preset.fog_color,
            cloud_speed = preset.cloud_wind_speed,
            cloud_coverage = 0.0,
            cloud_opacity = 0.0,
            cloud_tint = preset.cloud_lit,
            wind_vector = { x = preset.wind_vector.x * gust, y = preset.wind_vector.y * gust, z = preset.wind_vector.z },
            wind_turbulence = preset.wind_turbulence,
            precipitation = preset.precipitation or { kind = "none", density = 0.0, speed = 1.0 },
        }
    )

    if refresh_hud then
        vfx.set_post_process_layer(
            { name = LAYER_POST, priority = 15, weight = 1.0, mode = "override" },
            {
                vignette_intensity = preset.post_vignette,
                saturation = preset.post_saturation,
                contrast = preset.post_contrast,
                grade_tint = preset.post_tint,
            }
        )

        local want_pbr = if cfg_enable_pbr and (preset.pbr_wetness ~= nil or preset.pbr_snow ~= nil) then preset.id else nil
        if want_pbr ~= pbr_applied_key then
            if want_pbr ~= nil then
                local p_ok = render_fx.set_material_override_layer(LAYER_PBR, {
                    target = { kind = "global-wetness" },
                    roughness_scale = preset.pbr_roughness_scale,
                    wetness = preset.pbr_wetness,
                    snow_amount = preset.pbr_snow,
                })
                if p_ok then pbr_applied_key = want_pbr end
            elseif pbr_applied_key ~= nil then
                render_fx.clear_material_override_layer(LAYER_PBR)
                pbr_applied_key = nil
            end
        end

        local want_audio = if cfg_enable_audio then preset.audio_loop else nil
        if want_audio ~= audio_applied_path then
            if want_audio ~= nil then
                local m_ok = audio.set_music_layer({
                    name = LAYER_MUSIC, source = want_audio, priority = 8,
                    fade_secs = 1.8, loop_audio = true, volume = preset.audio_volume,
                })
                if m_ok then audio_applied_path = want_audio end
            elseif audio_applied_path ~= nil then
                audio.clear_music_layer(LAYER_MUSIC)
                audio_applied_path = nil
            end
        end

        update_hud(preset)
    end
end

local function push_shader_uniforms(preset: WeatherPreset, update_sun_proj: boolean)
    if shader_handle == nil then
        return
    end
    local fx, fy, fz, rx, ry, rz, ux, uy, uz = compute_camera_basis(cached_yaw, cached_pit, pitch_sign)
    local sx, sy, sz = vec3_norm(preset.sun_dir.x, preset.sun_dir.y, preset.sun_dir.z)

    if update_sun_proj then
        local sun_dot = fx * sx + fy * sy + fz * sz
        if sun_dot > 0.05 then
            local sp = hud_overlay.world_to_screen({
                x = cached_px + sx * 45000.0,
                y = cached_py + sy * 45000.0,
                z = cached_pz + 115.0 + sz * 45000.0,
            })
            if sp ~= nil then
                cached_sun_uv_x = sp.x
                cached_sun_uv_y = sp.y
                cached_sun_vis = math.clamp((sun_dot - 0.05) / 0.45, 0.0, 1.0)
            end
        else
            cached_sun_vis = 0.0
        end
    end

    local flash_strength = if flash_ticks_left > 0 then math.clamp((flash_ticks_left / flash_max_ticks) * 1.15, 0.0, 1.15) else 0.0

    shader_params[1] = fx; shader_params[2] = fy; shader_params[3] = fz; shader_params[4] = tan_half_fov
    shader_params[5] = rx; shader_params[6] = ry; shader_params[7] = rz; shader_params[8] = 1.777778
    shader_params[9] = ux; shader_params[10] = uy; shader_params[11] = uz; shader_params[12] = preset.mode_index
    shader_params[13] = sx; shader_params[14] = sy; shader_params[15] = sz; shader_params[16] = preset.cloud_coverage
    shader_params[17] = cached_sun_uv_x; shader_params[18] = cached_sun_uv_y; shader_params[19] = cached_sun_vis; shader_params[20] = preset.godray_strength * cfg_godray_intensity
    shader_params[21] = preset.cloud_lit.r; shader_params[22] = preset.cloud_lit.g; shader_params[23] = preset.cloud_lit.b; shader_params[24] = preset.cloud_density_mult
    shader_params[25] = preset.cloud_dark.r; shader_params[26] = preset.cloud_dark.g; shader_params[27] = preset.cloud_dark.b; shader_params[28] = preset.cloud_wind_speed
    shader_params[29] = flash_az_rad; shader_params[30] = flash_el_rad; shader_params[31] = flash_strength; shader_params[32] = cfg_cloud_detail

    render_fx.update_post_shader_uniforms(shader_handle, shader_params, true)
end

local function switch_to_preset(new_idx: number, announce: boolean)
    active_idx = ((new_idx - 1) % #PRESETS) + 1
    local preset = PRESETS[active_idx]
    release_flash_handles()
    cycle_ticks = 0
    lightning_cooldown = if cfg_lightning_showcase then 20 else 65
    weather_applied_idx = active_idx
    apply_preset_layers(preset, tick_count, true)
    push_shader_uniforms(preset, true)
    if announce then
        ui.show_message(string.format("Mojave Atmospherics [%d/6]: %s", active_idx, preset.title))
    end
    log.info(string.format("mojave-atmospherics: activated preset [%d/6] %s", active_idx, preset.id))
end

-- ============================================================================
-- Lifecycle Entry Points
-- ============================================================================
function on_init()
    read_config()
    events.subscribe("game-loaded")
    events.subscribe("tick")

    local s_h, s_err = render_fx.register_post_shader({
        shader_key = SHADER_KEY,
        wgsl_source = VOLUMETRIC_ATMO_WGSL,
        priority = 20,
        params = { 0.5, 0.86, 0.15, 0.5756, 0.86, -0.5, 0.0, 1.7778, -0.07, -0.13, 0.99, 0.0 },
    })
    if s_h ~= nil then
        shader_handle = s_h
        log.info("mojave-atmospherics: registered Naga-validated WGSL volumetric atmospherics shader")
    else
        log.error("mojave-atmospherics: WGSL shader registration failed: " .. tostring(s_err and s_err.message))
    end

    input_cycle_handle = input.register_action("mojave_atmo.cycle", cfg_cycle_key)
    input_hud_handle = input.register_action("mojave_atmo.toggle_hud", cfg_hud_key)

    log.info(string.format(
        "Mojave Atmospherics 0.3 initialized (preset=%s, auto_cycle=%s, hud=%s, pbr=%s, audio=%s)",
        PRESETS[active_idx].id,
        tostring(cfg_auto_cycle),
        tostring(cfg_show_hud),
        tostring(cfg_enable_pbr),
        tostring(cfg_enable_audio)
    ))
end

function on_event(kind: EventKind, _data: any)
    if kind == "game-loaded" then
        local st = weather.get_state()
        if st ~= nil and not st.is_interior then
            switch_to_preset(active_idx, false)
        end
    elseif kind == "tick" then
        tick_count += 1
        local st = weather.get_state()
        if st == nil or st.is_interior then
            if not was_interior then
                clear_all_outdoors()
                destroy_hud()
                was_interior = true
            end
            return
        end
        if was_interior then
            was_interior = false
            weather_applied_idx = 0
        end

        if not calibrated_cam and tick_count == 3 then
            calibrate_camera_projection()
            return
        end

        if input.just_pressed("mojave_atmo.cycle") then
            switch_to_preset(active_idx + 1, true)
            return
        end
        if input.just_pressed("mojave_atmo.toggle_hud") then
            cfg_show_hud = not cfg_show_hud
            update_hud(PRESETS[active_idx])
            return
        end

        if cfg_auto_cycle then
            cycle_ticks += 1
            if cycle_ticks >= math.floor(cfg_cycle_interval * 20.0) then
                switch_to_preset(active_idx + 1, false)
                return
            end
        end

        local preset = PRESETS[active_idx]
        if weather_applied_idx ~= active_idx then
            switch_to_preset(active_idx, false)
            return
        end

        -- Staggered low-fuel periodic updates (zero collisions across ticks!)
        if tick_count % 2 == 0 then
            refresh_player_angles()
        end
        if tick_count % 17 == 1 then
            refresh_player_pos()
        elseif tick_count % 45 == 3 then
            apply_preset_layers(preset, tick_count, false)
        elseif tick_count % 23 == 7 then
            emit_ambient_particles(preset)
        end

        if flash_ticks_left > 0 then
            pulse_active_bolt(preset)
            flash_ticks_left -= 1
            if flash_ticks_left == 0 then
                release_flash_handles()
            end
        elseif preset.has_lightning then
            lightning_cooldown -= 1
            if lightning_cooldown <= 0 then
                trigger_storm_strike(preset)
                lightning_cooldown = if cfg_lightning_showcase then 6 else (85 + math.floor(random.next_f32() * 75.0))
            end
        end

        push_shader_uniforms(preset, (tick_count % 4 == 0))
    end
end

function on_config_changed(_key: string)
    read_config()
    local st = weather.get_state()
    if st ~= nil and not st.is_interior then
        switch_to_preset(active_idx, false)
    end
end

function on_shutdown()
    log.info("Mojave Atmospherics 0.3 shutting down; host will cleanly retire shader, weather, PBR & audio layers")
end
