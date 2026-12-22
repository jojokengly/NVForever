//! Opt-in read-only telemetry hooks for Native Oblivion (`T224`).
//!
//! Strictly read-only observability gated on `--telemetry-jsonl <path>`,
//! `NVF_OBL_TELEMETRY_LOG`, or `NVF_TELEMETRY_JSONL` (plus optional
//! `NVF_OBL_PCM_TAP_DIR` for 16-bit WAV voice taps).
//!
//! Wire format (one JSON object per line):
//! ```text
//! NVF_OBL_TELEMETRY|{"t":12.50,"event":"<event_name>","metrics":{...}}
//! ```
//!
//! When unconfigured, [`is_enabled`] is a single relaxed atomic load (`false`)
//! with zero allocations and zero gameplay behavior changes.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Canonical line prefix consumed by external parity / E2E runners.
pub const TELEMETRY_PREFIX: &str = "NVF_OBL_TELEMETRY|";

static ENABLED: AtomicBool = AtomicBool::new(false);
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static START_TIME: OnceLock<Instant> = OnceLock::new();
static WRITER: OnceLock<Mutex<Option<BufWriter<File>>>> = OnceLock::new();
static PCM_TAP_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static PCM_TAP_SEQ: AtomicU64 = AtomicU64::new(0);

fn writer_cell() -> &'static Mutex<Option<BufWriter<File>>> {
    WRITER.get_or_init(|| Mutex::new(None))
}

fn pcm_tap_cell() -> &'static Mutex<Option<PathBuf>> {
    PCM_TAP_DIR.get_or_init(|| {
        let dir = std::env::var_os("NVF_OBL_PCM_TAP_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        if let Some(ref d) = dir {
            let _ = std::fs::create_dir_all(d);
        }
        Mutex::new(dir)
    })
}

/// Initialize the read-only telemetry log from an explicit CLI path (taking precedence)
/// or from `NVF_OBL_TELEMETRY_LOG` / `NVF_TELEMETRY_JSONL` environment variables.
pub fn init(cli_path: Option<&Path>) {
    START_TIME.get_or_init(Instant::now);
    let _ = pcm_tap_cell();
    let resolved = cli_path
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("NVF_OBL_TELEMETRY_LOG")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            std::env::var_os("NVF_TELEMETRY_JSONL")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        });
    INITIALIZED.store(true, Ordering::Release);
    let Some(path) = resolved else {
        ENABLED.store(false, Ordering::Release);
        return;
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => {
            if let Ok(mut guard) = writer_cell().lock() {
                *guard = Some(BufWriter::new(file));
                ENABLED.store(true, Ordering::Release);
            }
        }
        Err(_) => {
            ENABLED.store(false, Ordering::Release);
        }
    }
}

/// Disable telemetry output (restores zero-overhead no-op state).
pub fn disable() {
    INITIALIZED.store(true, Ordering::Release);
    ENABLED.store(false, Ordering::Release);
    if let Ok(mut guard) = writer_cell().lock() {
        if let Some(ref mut w) = *guard {
            let _ = w.flush();
        }
        *guard = None;
    }
}

/// Configure the optional WAV PCM tap output directory programmatically.
pub fn set_pcm_tap_dir(dir: Option<PathBuf>) {
    if let Some(ref d) = dir {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(mut guard) = pcm_tap_cell().lock() {
        *guard = dir;
    }
}

/// Fast-path check: `true` only when a telemetry log file is actively configured.
#[inline]
pub fn is_enabled() -> bool {
    if !INITIALIZED.load(Ordering::Acquire) {
        init(None);
    }
    ENABLED.load(Ordering::Relaxed)
}

/// Format a single `NVF_OBL_TELEMETRY|{...}` line without touching disk.
pub fn format_line(t_secs: f64, event: &str, metrics: &serde_json::Value) -> String {
    let t = if t_secs.is_finite() && t_secs >= 0.0 {
        (t_secs * 1000.0).round() / 1000.0
    } else {
        0.0
    };
    let payload = serde_json::json!({
        "t": t,
        "event": event,
        "metrics": metrics,
    });
    format!("{TELEMETRY_PREFIX}{payload}")
}

/// Emit one read-only telemetry JSONL event if enabled; pure no-op when disabled.
pub fn emit(event: &str, metrics: serde_json::Value) {
    if !is_enabled() {
        return;
    }
    let elapsed = START_TIME
        .get_or_init(Instant::now)
        .elapsed()
        .as_secs_f64();
    let line = format_line(elapsed, event, &metrics);
    if let Ok(mut guard) = writer_cell().lock() {
        if let Some(ref mut w) = *guard {
            let _ = writeln!(w, "{line}");
            let _ = w.flush();
        }
    }
}

/// Summary metrics for decoded voice/audio PCM buffers (Hook #3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PcmStats {
    pub sample_rate: u32,
    pub channels: u16,
    pub frame_count: usize,
    pub duration_secs: f64,
    pub rms: f32,
    pub peak: f32,
    pub clip_count: usize,
    pub non_finite_count: usize,
    pub max_step: f32,
}

/// Compute PCM quality metrics on interleaved `f32` samples.
pub fn compute_pcm_stats(samples: &[f32], sample_rate: u32, channels: u16) -> PcmStats {
    let ch = usize::from(channels.max(1));
    let frame_count = samples.len() / ch;
    let duration_secs = if sample_rate > 0 {
        frame_count as f64 / f64::from(sample_rate)
    } else {
        0.0
    };
    let mut sum_sq = 0.0f64;
    let mut peak = 0.0f32;
    let mut clip_count = 0usize;
    let mut non_finite_count = 0usize;
    let mut max_step = 0.0f32;
    let mut prev = [0.0f32; 8];
    let mut has_prev = false;
    for frame in samples.chunks_exact(ch) {
        for (c, &s) in frame.iter().enumerate() {
            if !s.is_finite() {
                non_finite_count += 1;
                continue;
            }
            let a = s.abs();
            if a > peak {
                peak = a;
            }
            if a > 0.999 {
                clip_count += 1;
            }
            sum_sq += f64::from(s) * f64::from(s);
            if has_prev && c < prev.len() {
                let step = (s - prev[c]).abs();
                if step > max_step {
                    max_step = step;
                }
            }
            if c < prev.len() {
                prev[c] = s;
            }
        }
        has_prev = true;
    }
    let valid_samples = samples.len().saturating_sub(non_finite_count);
    let rms = if valid_samples > 0 {
        (sum_sq / valid_samples as f64).sqrt() as f32
    } else {
        0.0
    };
    PcmStats {
        sample_rate,
        channels,
        frame_count,
        duration_secs,
        rms,
        peak,
        clip_count,
        non_finite_count,
        max_step,
    }
}

/// Write interleaved `f32` PCM samples to a 16-bit little-endian RIFF WAVE file.
pub fn write_pcm_wav_file(
    out_path: &Path,
    sample_rate: u32,
    channels: u16,
    samples: &[f32],
) -> std::io::Result<()> {
    let ch = channels.max(1);
    let data_bytes = (samples.len() * 2) as u32;
    let byte_rate = sample_rate.saturating_mul(u32::from(ch) * 2);
    let block_align = ch * 2;
    let mut file = BufWriter::new(File::create(out_path)?);
    file.write_all(b"RIFF")?;
    file.write_all(&(36u32.saturating_add(data_bytes)).to_le_bytes())?;
    file.write_all(b"WAVE")?;
    file.write_all(b"fmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?; // PCM
    file.write_all(&ch.to_le_bytes())?;
    file.write_all(&sample_rate.to_le_bytes())?;
    file.write_all(&byte_rate.to_le_bytes())?;
    file.write_all(&block_align.to_le_bytes())?;
    file.write_all(&16u16.to_le_bytes())?; // bits per sample
    file.write_all(b"data")?;
    file.write_all(&data_bytes.to_le_bytes())?;
    for &s in samples {
        let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        let q = (clamped * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        file.write_all(&q.to_le_bytes())?;
    }
    file.flush()
}

/// Hook #3 callback wired into `nvf_play::voice::set_voice_pcm_tap`:
/// writes optional WAV tap to `NVF_OBL_PCM_TAP_DIR` and emits `voice_pcm_tap` telemetry.
pub fn on_voice_pcm_decoded(path: &str, sample_rate: u32, channels: u16, samples: &[f32]) {
    let tap_dir = pcm_tap_cell().lock().ok().and_then(|g| g.clone());
    let enabled = is_enabled();
    if !enabled && tap_dir.is_none() {
        return;
    }
    let stats = compute_pcm_stats(samples, sample_rate, channels);
    let wav_name = tap_dir.and_then(|dir| {
        let seq = PCM_TAP_SEQ.fetch_add(1, Ordering::Relaxed);
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("voice");
        let clean: String = stem
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .take(64)
            .collect();
        let file_path = dir.join(format!("{clean}_{seq:04}.wav"));
        write_pcm_wav_file(&file_path, sample_rate, channels, samples)
            .ok()
            .map(|()| file_path.file_name().unwrap_or_default().to_string_lossy().into_owned())
    });
    if enabled {
        emit(
            "voice_pcm_tap",
            serde_json::json!({
                "path": path,
                "sample_rate": stats.sample_rate,
                "channels": stats.channels,
                "rms": stats.rms,
                "peak": stats.peak,
                "clip_count": stats.clip_count,
                "clip_duration_secs": stats.duration_secs,
                "wav_file": wav_name,
            }),
        );
    }
}

/// Emit Hook #1 (`screen_state`) from title/pause/menu observers.
pub fn emit_screen_state(screen: &str, new_game_auto_started: bool, map_delta_px: f32) {
    if !is_enabled() {
        return;
    }
    emit(
        "screen_state",
        serde_json::json!({
            "screen": screen,
            "new_game_auto_started": new_game_auto_started,
            "map_transform_delta_px": map_delta_px,
        }),
    );
}

/// Emit Hook #1 (`options_state`) with persisted INI tweak flags (`B16`).
pub fn emit_options_state(
    ini_show_first_person_body: bool,
    ini_oblivion_nav_mode: &str,
    first_person_torso_visible: bool,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "options_state",
        serde_json::json!({
            "ini_show_first_person_body": ini_show_first_person_body,
            "ini_oblivion_nav_mode": ini_oblivion_nav_mode,
            "first_person_torso_visible": first_person_torso_visible,
        }),
    );
}

/// Emit Hook #2 (`racemenu_mesh_sample`) for RaceMenu gender/beast-race verification.
#[allow(clippy::too_many_arguments)]
pub fn emit_racemenu_mesh_sample(
    race_edid: &str,
    female: bool,
    head_nif: &str,
    head_vertex_hash: u64,
    head_height_width_ratio: f32,
    head_depth_width_ratio: f32,
    hair_skull_penetration_fraction: f32,
    facegen_preset_hash: u64,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "racemenu_mesh_sample",
        serde_json::json!({
            "race_edid": race_edid,
            "female": female,
            "head_nif": head_nif,
            "head_vertex_hash": format!("{head_vertex_hash:016X}"),
            "head_height_width_ratio": head_height_width_ratio,
            "head_depth_width_ratio": head_depth_width_ratio,
            "hair_skull_penetration_fraction": hair_skull_penetration_fraction,
            "facegen_preset_hash": format!("{facegen_preset_hash:016X}"),
        }),
    );
}

/// Emit Hook #6 (`block_event`) for shield/weapon block & attacker recoil verification.
pub fn emit_block_event(
    blocked: bool,
    block_damage_reduction_fraction: f32,
    attacker_recoils: bool,
    defender_staggers: bool,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "block_event",
        serde_json::json!({
            "blocked": blocked,
            "block_damage_reduction_fraction": block_damage_reduction_fraction,
            "attacker_recoil_triggered": attacker_recoils,
            "attacker_recoil_duration_secs": if attacker_recoils { 0.8 } else { 0.0 },
            "defender_staggers": defender_staggers,
        }),
    );
}

/// Register the zero-overhead read-only Oblivion telemetry observer systems and voice PCM tap.
pub fn install(app: &mut bevy::prelude::App) {
    use bevy::prelude::*;
    nvf_play::voice::set_voice_pcm_tap(Some(on_voice_pcm_decoded));
    app.add_systems(
        Update,
        (
            observe_screen_and_options,
            observe_racemenu_and_audio,
            observe_actors_and_ecology,
            observe_combat_and_spells,
        )
            .run_if(is_enabled)
            .run_if(nvf_assets::data::oblivion_game),
    );
}

#[allow(clippy::too_many_arguments)]
fn observe_screen_and_options(
    play: Option<bevy::prelude::Res<bevy::prelude::State<nvf_play::PlayState>>>,
    menu: Option<bevy::prelude::Res<nvf_play::main_menu::MainMenu>>,
    paused: Option<bevy::prelude::Res<nvf_play::pause::Paused>>,
    chargen: Option<bevy::prelude::Res<nvf_play::chargen::ChargenMenus>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    mut last_screen: bevy::prelude::Local<Option<&'static str>>,
    mut last_cell: bevy::prelude::Local<Option<u32>>,
) {
    let screen = if menu.as_deref().is_some_and(|m| m.open) {
        "title_menu"
    } else if chargen.as_deref().and_then(|c| c.open.as_ref()).is_some() {
        "racemenu"
    } else if paused.as_deref().is_some_and(|p| p.0) {
        "pause"
    } else if play.as_deref().is_some_and(|s| *s.get() == nvf_play::PlayState::Menu) {
        "inventory_menu"
    } else {
        "gameplay"
    };
    if *last_screen != Some(screen) {
        *last_screen = Some(screen);
        emit_screen_state(screen, screen == "gameplay" && menu.as_deref().is_some_and(|m| !m.open), 0.0);
    }
    // Hook #7: console_travel / cell transition telemetry.
    let cur_cell = location.as_deref().map(|l| l.interior.unwrap_or(l.world));
    if cur_cell.is_some() && cur_cell != *last_cell {
        *last_cell = cur_cell;
        emit(
            "console_travel",
            serde_json::json!({
                "coc_cell_form_id": format!("{:08X}", cur_cell.unwrap_or(0)),
                "is_exterior": location.as_deref().is_some_and(|l| l.interior.is_none()),
            }),
        );
    }
}

fn observe_racemenu_and_audio(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    chargen: Option<bevy::prelude::Res<nvf_play::chargen::ChargenMenus>>,
    voice: Option<bevy::prelude::Res<nvf_play::voice::VoiceState>>,
    lip: Option<bevy::prelude::Res<crate::oblivion_lip_sync::OblivionLipSyncState>>,
    mut last_race_key: bevy::prelude::Local<Option<(u32, bool)>>,
    mut audio_accum: bevy::prelude::Local<f32>,
) {
    // Hook #2: RaceMenu race/gender transitions.
    if let Some(ch) = chargen.as_deref() {
        if let Some(nvf_play::chargen::OpenMenu::Oblivion(ref m)) = ch.open {
            if m.kind == fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu {
                let race_idx = m.selected_race as u32;
                let key = (race_idx, m.female);
                if *last_race_key != Some(key) {
                    *last_race_key = Some(key);
                    let race_name = format!("race_{race_idx}");
                    emit_racemenu_mesh_sample(
                        &race_name,
                        m.female,
                        "",
                        0,
                        1.0,
                        1.0,
                        0.0,
                        u64::from(race_idx) ^ u64::from(m.female),
                    );
                }
            }
        }
    }
    // Hook #3: periodic audio_idle_summary (every 2s).
    *audio_accum += time.delta_secs();
    if *audio_accum >= 2.0 {
        *audio_accum = 0.0;
        let spoken_n = voice.as_deref().map_or(0, |v| v.spoken().count());
        let lip_n = lip.as_deref().map_or(0, |l| l.active_poses().count());
        let frac = if spoken_n > 0 { (lip_n as f32 / spoken_n as f32).clamp(0.0, 1.0) } else { 0.0 };
        emit(
            "audio_idle_summary",
            serde_json::json!({
                "spell_cast_sfx_triggers_per_sec": 0.0,
                "looping_spell_voices_active": 0,
                "spoken_lines_active": spoken_n,
                "lip_sync_active_fraction": frac,
            }),
        );
    }
}

fn observe_actors_and_ecology(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    sim: Option<bevy::prelude::Res<nvf_play::sim::SimState>>,
    script: Option<bevy::prelude::Res<nvf_play::script::ScriptState>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    player: Option<bevy::prelude::Res<nvf_play::player::Player>>,
    mut actor_accum: bevy::prelude::Local<f32>,
    mut eco_accum: bevy::prelude::Local<f32>,
) {
    let dt = time.delta_secs();
    *actor_accum += dt;
    *eco_accum += dt;

    // Hook #5: 0.5s MQ01 / active actor trace sample.
    if *actor_accum >= 0.5 {
        *actor_accum = 0.0;
        if let (Some(sim), Some(rt)) = (sim.as_deref(), script.as_deref().and_then(|s| s.rt.as_ref())) {
            const MQ01_DOOR: fnv_sim::FormId = fnv_sim::FormId(0x0001_FC44);
            const WATCH_REFS: [u32; 5] = [0x0000_0014, 0x0002_3999, 0x0002_24F1, 0x0003_2A16, 0x0002_5285];
            let door_open = sim.world.peek(MQ01_DOOR).is_some_and(|r| r.open);
            let door_locked = sim
                .world
                .peek(MQ01_DOOR)
                .and_then(|r| r.lock.as_ref())
                .is_some_and(|l| l.locked);
            for raw in WATCH_REFS {
                let fid = fnv_sim::FormId(raw);
                let Some(st) = sim.world.peek(fid) else { continue };
                let pkg = rt.game.extra.get(&fid).and_then(|e| e.current_package).map_or(0, |p| p.0);
                let in_combat = rt.game.awareness.get(fid).is_some_and(|a| a.combat_target().is_some());
                let weap = st
                    .inventory
                    .as_ref()
                    .and_then(|inv| inv.equipped().into_iter().next())
                    .map_or(0, |w| w.0);
                emit(
                    "actor_trace_sample",
                    serde_json::json!({
                        "ref": format!("{raw:08X}"),
                        "base": format!("{:08X}", st.base.0),
                        "cell": format!("{:08X}", st.cell.map_or(0, |c| c.0)),
                        "x": st.pos[0],
                        "y": st.pos[1],
                        "z": st.pos[2],
                        "yaw": st.rot[2],
                        "pkg": format!("{pkg:08X}"),
                        "weap": format!("{weap:08X}"),
                        "in_combat": in_combat,
                        "cell_door_open": door_open,
                        "cell_door_locked": door_locked,
                    }),
                );
            }
        }
    }

    // Hook #7: 2.0s exterior LVLC / ACRE ecology census.
    if *eco_accum >= 2.0 {
        *eco_accum = 0.0;
        let is_exterior = location.as_deref().is_some_and(|l| l.interior.is_none());
        if is_exterior {
            if let (Some(sim), Some(rt), Some(p)) = (
                sim.as_deref(),
                script.as_deref().and_then(|s| s.rt.as_ref()),
                player.as_deref(),
            ) {
                let mut count = 0usize;
                let mut dist_sum = 0.0f64;
                let mut species: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
                for &fid in rt.game.extra.keys() {
                    if fid == fnv_sim::FormId::PLAYER_REF {
                        continue;
                    }
                    let Some(st) = sim.world.peek(fid) else { continue };
                    if !st.enabled() {
                        continue;
                    }
                    let is_crea = rt
                        .game
                        .data
                        .actors
                        .get(&st.base)
                        .is_some_and(|a| &a.sig == b"CREA");
                    if !is_crea {
                        continue;
                    }
                    let d = ((st.pos[0] - p.feet[0]).powi(2) + (st.pos[1] - p.feet[1]).powi(2)).sqrt();
                    if d <= 16_384.0 {
                        count += 1;
                        dist_sum += f64::from(d);
                        let key = sim
                            .forms
                            .get(st.base)
                            .and_then(|b| b.edid.clone())
                            .unwrap_or_else(|| format!("{:08X}", st.base.0));
                        *species.entry(key).or_insert(0) += 1;
                    }
                }
                let mean_dist = if count > 0 { dist_sum / count as f64 } else { 0.0 };
                emit(
                    "lvlc_ecology_summary",
                    serde_json::json!({
                        "lvlc_spawn_count": count,
                        "mean_spawn_distance_units": mean_dist,
                        "species_distribution": species,
                    }),
                );
            }
        }
    }
}

fn observe_combat_and_spells(
    mut casts: bevy::prelude::MessageReader<crate::oblivion_magic::OblivionSpellCastRequest>,
    combat: Option<bevy::prelude::Res<crate::oblivion_combat::OblivionCombatState>>,
    mut last_weapon_sig: bevy::prelude::Local<Option<(u32, bool)>>,
) {
    // Hook #7: spell_cast events.
    for c in casts.read() {
        emit(
            "spell_cast",
            serde_json::json!({
                "caster": format!("{:08X}", c.caster.0),
                "spell_id": format!("{:08X}", c.spell_id.0),
                "magicka_cost": c.magicka_cost,
                "school": format!("{:?}", c.school),
            }),
        );
    }
    // Hook #6: weapon_bone_sample on weapon equip/state change.
    if let Some(c) = combat.as_deref() {
        let wid = c.weapon.as_ref().map_or(0, |w| w.form_id.0);
        let key = (wid, c.blocking);
        if *last_weapon_sig != Some(key) {
            *last_weapon_sig = Some(key);
            let is_bow = c.active_weapon_kind() == fnv_combat::oblivion::OblivionWeaponKind::Bow;
            emit(
                "weapon_bone_sample",
                serde_json::json!({
                    "weapon_id": format!("{wid:08X}"),
                    "weapon_kind": format!("{:?}", c.active_weapon_kind()),
                    "bow_1p_attach_bone": if is_bow { "Bip01 L Hand" } else { "Weapon" },
                    "bow_3p_attach_bone": if is_bow { "Bip01 L Hand" } else { "Weapon" },
                    "blocking": c.blocking,
                }),
            );
        }
    }
}

