//! Live engine bridge for Code Mods 0.2 Phase 2A (`weather-sky`, `vfx-render`,
//! `audio-3d`), owning the shared [`Phase2aBridge`] queues, safe confined
//! package asset loading, and the `audio-3d` sound + music-layer runtime.

use nvf_play::audio_decide::{
    self, AudioDecision, AudioPipeline, DecideCtx, SoundEntityId, SoundInfo,
};
use nvf_play::audio_out::{self, SoundCategory, SoundSpeed, StopControl, StopReason};
use nvf_play::music::{fade_step, LayeredMusic, Music, MusicSettings};
use nvf_play::sfx::{Pan, PcmSound, Sfx, SfxSet, SfxSettings, SoundAt};
use nvf_play::sim::SimState;
use nvf_play::PlayerCamera;
use nvf_assets::GameData;
use bevy::audio::{
    AudioPlayer, AudioSink, AudioSinkPlayback, GlobalVolume, PlaybackMode, PlaybackSettings, Volume,
};
use bevy::prelude::*;
pub use fnv_codemod;
use fnv_codemod::modifiers::{LayerName, OwnerScope};
use fnv_codemod::owned_handles::{HandleKind, HandleToken};
use fnv_codemod::phase2a::{
    game_asset_path, validate_asset_path, validate_package_asset_path, validate_vfs_sound_path,
    InitialAudioDecision, MusicLayerSpec, Phase2aAction, Phase2aCommand, Phase2aHost, SoundSource,
    WeatherStateSnapshot, MAX_STOP_FADE_MS,
};
use fnv_codemod::{read_bounded_handle, ScopeEvent};
use fnv_sim::FormId;
use fnv_vfs::anchored::AnchoredDir;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, Weak};

/// Maximum bytes read from a single confined mod asset (audio/texture/mesh).
pub const MAX_MOD_ASSET_BYTES: usize = 16 * 1024 * 1024;
/// Maximum simultaneous code-mod sound handles across all mods (raised to 128 in API 0.3.1).
pub const MAX_CODEMOD_SOUNDS: usize = 128;
/// Maximum candidate files collected from a VFS sound bank folder.
const MAX_VFS_FOLDER_CANDIDATES: usize = 64;
/// Maximum distinct folder cursors tracked for sound bank cycling.
const MAX_VFS_FOLDER_CURSORS: usize = 256;
/// Per-folder cycling cursors keyed by normalized resolved VFS folder prefix.
static VFS_FOLDER_CURSORS: OnceLock<Mutex<BTreeMap<String, usize>>> = OnceLock::new();

fn next_folder_pick(folder_prefix: &str, candidate_count: usize) -> usize {
    let map = VFS_FOLDER_CURSORS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut cursors = map.lock().unwrap_or_else(PoisonError::into_inner);
    if !cursors.contains_key(folder_prefix) && cursors.len() >= MAX_VFS_FOLDER_CURSORS {
        cursors.clear();
    }
    let entry = cursors.entry(folder_prefix.to_owned()).or_insert(0);
    let idx = *entry % candidate_count;
    *entry = entry.wrapping_add(1);
    idx
}

#[derive(Default)]
struct BridgeQueues {
    weather_actions: Vec<Phase2aAction>,
    vfx_actions: Vec<Phase2aAction>,
    audio_actions: Vec<Phase2aAction>,
    finished_handles: Vec<(OwnerScope, HandleToken)>,
    live_sounds: BTreeSet<(OwnerScope, HandleToken)>,
}

/// Shared lock-free-snapshot + queued-command bridge connecting `fnv_codemod::Host`
/// to `nvf-play` (`audio-3d`) and `nvforever` (`weather-sky`, `vfx-render`).
#[derive(Resource, Clone, Default)]
pub struct Phase2aBridge {
    queues: Arc<Mutex<BridgeQueues>>,
    weather: Arc<RwLock<WeatherStateSnapshot>>,
    package_roots: Arc<RwLock<BTreeMap<String, PathBuf>>>,
    /// The mounted game VFS for `game:/...` reads (#8192), set when the play
    /// session starts; `None` until then (a `game:/` read fails cleanly).
    game_vfs: Arc<RwLock<Option<Arc<fnv_vfs::Vfs>>>>,
    /// Mods whose manifest api is 0.4.1+, the only ones `game:/` reads serve.
    game_capable: Arc<RwLock<BTreeSet<String>>>,
}

impl Phase2aBridge {
    /// Register a loaded mod's canonical root directory for confined `assets/...` reads.
    pub fn register_package_root(&self, mod_id: impl Into<String>, root: PathBuf) {
        self.package_roots
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(mod_id.into(), root);
    }

    /// Snapshot of all registered `(mod_id, package_root)` entries for live asset browsers.
    pub fn package_roots(&self) -> Vec<(String, PathBuf)> {
        self.package_roots
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Mount the game VFS `game:/...` reads come from (#8192).
    pub fn set_game_vfs(&self, vfs: Arc<fnv_vfs::Vfs>) {
        *self.game_vfs.write().unwrap_or_else(PoisonError::into_inner) = Some(vfs);
    }

    /// Forget every `game:/` capability, before a (re-)registration (#8192).
    pub fn clear_game_capable(&self) {
        self.game_capable
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// Mark `mod_id` (api 0.4.1+) as allowed to read `game:/...` files (#8192).
    pub fn register_game_capable(&self, mod_id: impl Into<String>) {
        self.game_capable
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(mod_id.into());
    }

    /// Whether `mod_id` may read `game:/...` files on this bridge.
    pub fn is_game_capable(&self, mod_id: &str) -> bool {
        self.game_capable
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(mod_id)
    }

    /// Read a `game:/...` file from the mounted game VFS, bounded to
    /// `max_bytes`. A file the player's data lacks (no DLC) is a clean error.
    fn read_game_asset(&self, rest: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
        let vfs = self
            .game_vfs
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| "no game data mounted for a game:/ path".to_string())?;
        let bytes = vfs
            .read_at_most(rest, max_bytes, max_bytes)
            .ok_or_else(|| format!("game file {rest:?} not found (missing game data or DLC?)"))?
            .map_err(|e| format!("could not read game file {rest:?}: {e}"))?;
        if bytes.len() > max_bytes {
            return Err(format!("game file {rest:?} exceeds {max_bytes} bytes"));
        }
        Ok(bytes)
    }

    /// Read an asset: `assets/...` confined to `mod_id`'s package, or
    /// `game:/...` from the player's game data for an api 0.4.1+ mod (#8192).
    pub fn read_mod_asset(
        &self,
        mod_id: &str,
        relative_path: &str,
        allowed_extensions: &[&str],
        max_bytes: usize,
    ) -> Result<Vec<u8>, String> {
        validate_asset_path(relative_path, allowed_extensions, false, "asset")?;
        if let Some(rest) = game_asset_path(relative_path) {
            if !self.is_game_capable(mod_id) {
                return Err(format!(
                    "code mod {mod_id:?} uses game:/ paths, which need api = \"0.4.1\""
                ));
            }
            return self.read_game_asset(rest, max_bytes);
        }
        self.read_package_asset(mod_id, relative_path, allowed_extensions, max_bytes)
    }

    /// Read a package-confined asset (`assets/...` only) from `mod_id`'s
    /// registered package root. Bone-prop meshes use this (#7980, #8192).
    pub fn read_package_asset(
        &self,
        mod_id: &str,
        relative_path: &str,
        allowed_extensions: &[&str],
        max_bytes: usize,
    ) -> Result<Vec<u8>, String> {
        validate_package_asset_path(relative_path, allowed_extensions, false, "asset")?;
        let root = self
            .package_roots
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(mod_id)
            .cloned()
            .ok_or_else(|| format!("code mod {mod_id:?} has no registered package root"))?;
        let anchor = AnchoredDir::open(&root)
            .map_err(|e| format!("could not anchor mod folder for {mod_id}: {e}"))?;
        let (file, meta) = anchor
            .open_relative_file(Path::new(relative_path))
            .map_err(|e| format!("could not open {relative_path:?} in {mod_id}: {e}"))?;
        read_bounded_handle(file, meta, max_bytes)
            .map_err(|e| format!("could not read {relative_path:?} in {mod_id}: {e}"))
    }

    /// Update the live effective weather snapshot published by `nvforever::codemod_weather`.
    pub fn publish_weather_state(&self, snapshot: WeatherStateSnapshot) {
        *self
            .weather
            .write()
            .unwrap_or_else(PoisonError::into_inner) = snapshot;
    }

    /// Report a transient handle (finished one-shot sound or expired decal) back
    /// to the host so [`OwnedHandleRegistry`] releases it and recycles the quota.
    pub fn report_finished_handle(&self, owner: OwnerScope, token: HandleToken) {
        let mut q = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        q.live_sounds.remove(&(owner.clone(), token));
        q.finished_handles.push((owner, token));
    }

    pub fn mark_sound_live(&self, owner: OwnerScope, token: HandleToken) {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .live_sounds
            .insert((owner, token));
    }

    pub fn mark_sound_stopped(&self, owner: &OwnerScope, token: HandleToken) {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .live_sounds
            .remove(&(owner.clone(), token));
    }

    pub fn retire_owner_live_sounds(&self, owner: &OwnerScope) {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .live_sounds
            .retain(|(o, _)| o != owner);
    }

    pub fn drain_weather(&self) -> Vec<Phase2aAction> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .weather_actions,
        )
    }

    pub fn drain_vfx(&self) -> Vec<Phase2aAction> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .vfx_actions,
        )
    }

    pub fn drain_audio(&self) -> Vec<Phase2aAction> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .audio_actions,
        )
    }
}

impl Phase2aHost for Phase2aBridge {
    fn weather_state(&self) -> WeatherStateSnapshot {
        *self
            .weather
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn apply_action(&self, action: Phase2aAction) {
        let mut q = self.queues.lock().unwrap_or_else(PoisonError::into_inner);
        match action {
            Phase2aAction::Command(command) => match command {
                Phase2aCommand::SetWeatherLayer { .. }
                | Phase2aCommand::ClearWeatherLayer { .. }
                | Phase2aCommand::TriggerLightning { .. } => {
                    q.weather_actions.push(Phase2aAction::Command(command));
                }

                Phase2aCommand::DrawBeam { .. }
                | Phase2aCommand::SetRope { .. }
                | Phase2aCommand::SpawnLight { .. }
                | Phase2aCommand::UpdateLight { .. }
                | Phase2aCommand::SpawnParticleEmitter { .. }
                | Phase2aCommand::UpdateParticleEmitter { .. }
                | Phase2aCommand::BurstParticles { .. }
                | Phase2aCommand::UpdateDecal { .. }
                | Phase2aCommand::SpawnDecal { .. }
                | Phase2aCommand::SetPostProcessLayer { .. }
                | Phase2aCommand::ClearPostProcessLayer { .. }
                | Phase2aCommand::SpawnMeshInstance { .. }
                | Phase2aCommand::UpdateMeshInstance { .. } => {
                    q.vfx_actions.push(Phase2aAction::Command(command));
                }

                Phase2aCommand::PlaySound2d { .. }
                | Phase2aCommand::PlaySound3d { .. }
                | Phase2aCommand::AttachSoundToRef { .. }
                | Phase2aCommand::UpdateSound { .. }
                | Phase2aCommand::SetMusicLayer { .. }
                | Phase2aCommand::ClearMusicLayer { .. }
                | Phase2aCommand::StopSound { .. }
                | Phase2aCommand::StopSoundFade { .. } => {
                    q.audio_actions.push(Phase2aAction::Command(command));
                }
            },
            Phase2aAction::Scope(event) => {
                q.weather_actions.push(Phase2aAction::Scope(event.clone()));
                q.vfx_actions.push(Phase2aAction::Scope(event.clone()));
                q.audio_actions.push(Phase2aAction::Scope(event));
            }
        }
    }

    fn is_sound_playing(&self, owner: &OwnerScope, token: HandleToken) -> bool {
        self.queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .live_sounds
            .contains(&(owner.clone(), token))
    }

    fn drain_finished_handles(&self) -> Vec<(OwnerScope, HandleToken)> {
        std::mem::take(
            &mut self
                .queues
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .finished_handles,
        )
    }
}

// ---------------------------------------------------------------------------
// Audio-3D & Music-Layer Runtime (`nvf-play`)
// ---------------------------------------------------------------------------

#[derive(Component)]
struct CodemodSoundTag;

#[derive(Component, Clone, Copy, Default)]
struct CodemodSoundHold {
    /// True for 3D / world-placed sounds (held by pause menu, film, loading, or menu).
    spatial: bool,
    /// True when a 2D sound started while `PlayState::Menu` was active (so mod
    /// terminal/UI audio keeps playing during `Menu`, while still pausing for
    /// pause menu, film with `muteAudio 1`, or loading).
    started_in_menu: bool,
}

fn should_hold_sound(world_held: bool, in_menu: bool, hold: CodemodSoundHold) -> bool {
    if world_held {
        true
    } else if in_menu {
        hold.spatial || !hold.started_in_menu
    } else {
        false
    }
}

#[derive(Component)]
struct CodemodMusicTag;

struct LiveSound {
    entity: Entity,
    controls: Pan,
    is_spatial: bool,
    pos: Option<[f32; 3]>,
    target_ref: Option<u32>,
    volume: f32,
    pitch: f32,
    min_dist: f32,
    max_dist: f32,
    dirty: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct MusicLayerEntry {
    load_ordinal: u32,
    spec: MusicLayerSpec,
}

struct LiveMusicTrack {
    key: (OwnerScope, LayerName),
    entity: Entity,
    levels: Arc<[AtomicU32; 3]>,
    level: f32,
    target: f32,
    fade_secs: f32,
    volume: f32,
}
enum VoiceDriver {
    Preparing(bevy::tasks::Task<Result<VoiceTrack, String>>),
    Playing(VoiceTrack),
}
struct VoiceTrack {
    lip: Option<fnv_voice::Lip>,
    envelope: Vec<f32>,
    channels: Vec<usize>,
    values: Vec<(String, f32)>,
    seconds: f64,
    fade: f64,
}
impl VoiceTrack {
    fn prepare(
        bridge: &Phase2aBridge,
        owner: &OwnerScope,
        pcm: &PcmSound,
        spec: fnv_codemod::phase3b::FacialVoice,
    ) -> Result<Self, String> {
        let mut lip = None;
        if let Some(path) = spec.lip.as_deref() {
            match bridge.read_mod_asset(&owner.mod_id, path, &[".lip"], 2 << 20) {
                Ok(bytes) => {
                    if bytes.len() < 12
                        || u32::from_le_bytes(bytes[4..8].try_into().unwrap()) > 4 << 20
                    {
                        return Err("invalid or oversized LIP".into());
                    }
                    lip = Some(
                        fnv_voice::Lip::parse(&bytes).map_err(|e| format!("invalid LIP: {e:?}"))?,
                    );
                }
                Err(e) if spec.jaw.is_none() => return Err(e),
                Err(_) => {}
            }
        }
        let mut values = Vec::new();
        let mut channels = Vec::new();
        let mut envelope = Vec::new();
        if lip.is_some() && !spec.channels.is_empty() {
            for (name, target) in spec.channels {
                channels.push(fnv_voice::lip::channel(&name).ok_or("unknown phoneme")?);
                values.push((target, 0.));
            }
        } else if let Some(jaw) = spec.jaw {
            lip = None;
            envelope = pcm.pcm_envelope_30hz();
            values.push((jaw, 0.));
        } else {
            return Err("missing voice channels".into());
        }
        Ok(Self {
            lip,
            envelope,
            channels,
            values,
            seconds: pcm.seconds(),
            fade: f64::from(spec.fade_ms) / 1000.,
        })
    }
    fn sample(&mut self, t: f64) -> &[(String, f32)] {
        let gain = if self.fade > 0. {
            (t.min(self.seconds - t) / self.fade).clamp(0., 1.) as f32
        } else {
            1.
        };
        if let Some(lip) = &self.lip {
            let frame = lip.sample(t);
            for ((_, v), i) in self.values.iter_mut().zip(&self.channels) {
                *v = frame.as_ref().map_or(0., |a| a[*i]) * gain;
            }
        } else {
            self.values[0].1 = self
                .envelope
                .get((t * 30.) as usize)
                .copied()
                .unwrap_or_default()
                * gain;
        }
        &self.values
    }
}


#[derive(Resource, Default)]
pub struct CodemodAudioState {
    voices: BTreeMap<(OwnerScope, HandleToken), VoiceDriver>,
    sounds: BTreeMap<(OwnerScope, HandleToken), LiveSound>,
    fading_stops: Vec<(Entity, f32)>,
    cached_pcm: HashMap<(String, String), Handle<PcmSound>>,
    /// Backing `Vfs` weak reference guarding `vfs_folder_cache` against reloads.
    vfs_folder_cache_owner: Option<Weak<fnv_vfs::Vfs>>,
    /// Cached VFS sound folder listings keyed by normalized folder prefix.
    vfs_folder_cache: HashMap<String, Vec<String>>,
    music_layers: BTreeMap<(OwnerScope, LayerName), MusicLayerEntry>,
    active_music: Option<LiveMusicTrack>,
    leaving_music: Vec<LiveMusicTrack>,
    pub sounds_started: u32,
    pub sounds_stopped: u32,
    pub music_switches: u32,
}

impl CodemodAudioState {
    /// Drop only package handles. The empty owner denotes shared game audio.
    pub fn evict_mod_audio(&mut self, id: &str) {
        if !id.is_empty() {
            self.cached_pcm.retain(|(owner, _), _| owner != id);
        }
    }

    /// Deterministic winning music layer: highest `priority`, then lowest
    /// `(load_ordinal, mod_id, layer_name, owner)`.
    fn winning_music_layer(&self) -> Option<((OwnerScope, LayerName), &MusicLayerEntry)> {
        self.music_layers
            .iter()
            .max_by(|((a_owner, a_name), a), ((b_owner, b_name), b)| {
                a.spec.priority.cmp(&b.spec.priority).then_with(|| {
                    (b.load_ordinal, &b_owner.mod_id, b_name, b_owner).cmp(&(
                        a.load_ordinal,
                        &a_owner.mod_id,
                        a_name,
                        a_owner,
                    ))
                })
            })
            .map(|(k, v)| (k.clone(), v))
    }

    pub fn has_active_music_layer(&self) -> bool {
        !self.music_layers.is_empty()
    }
}

/// Linear distance attenuation between `min_dist` and `max_dist`.
pub fn spatial_gain(distance: f32, min_dist: f32, max_dist: f32) -> f32 {
    if !distance.is_finite() {
        return 0.0;
    }
    let min_d = min_dist.max(0.0);
    let max_d = max_dist.max(min_d);
    if distance <= min_d {
        return 1.0;
    }
    if max_d <= min_d {
        return (min_d / distance.max(1.0)).clamp(0.0, 1.0);
    }
    if distance >= max_d {
        return 0.0;
    }
    (1.0 - (distance - min_d) / (max_d - min_d)).clamp(0.0, 1.0)
}

pub fn decode_asset_bytes(path: &str, bytes: Vec<u8>) -> Result<PcmSound, String> {
    if path.to_ascii_lowercase().ends_with(".wav") {
        PcmSound::from_wav(&bytes)
    } else {
        PcmSound::from_encoded(bytes)
    }
}

fn is_audio_vfs_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() >= 4
        && (bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".wav")
            || bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".ogg"))
}

fn swap_wav_ogg_ext(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() < 4 {
        return None;
    }
    let tail = &bytes[bytes.len() - 4..];
    if tail.eq_ignore_ascii_case(b".wav") {
        let stem = &path[..path.len() - 4];
        Some(format!("{stem}.ogg"))
    } else if tail.eq_ignore_ascii_case(b".ogg") {
        let stem = &path[..path.len() - 4];
        Some(format!("{stem}.wav"))
    } else {
        None
    }
}

fn resolve_vfs_sound_key(vfs: &fnv_vfs::Vfs, raw_path: &str) -> Result<String, String> {
    resolve_vfs_sound_key_cached(vfs, raw_path, None)
}

fn resolve_vfs_sound_key_cached(
    vfs: &fnv_vfs::Vfs,
    raw_path: &str,
    mut folder_cache: Option<&mut HashMap<String, Vec<String>>>,
) -> Result<String, String> {
    let norm = validate_vfs_sound_path(raw_path)?;
    if norm.ends_with('\\') {
        let mut prefixes = Vec::with_capacity(2);
        prefixes.push(norm.clone());
        if !norm.starts_with("sound\\") {
            prefixes.push(format!("sound\\{norm}"));
        }
        for prefix in &prefixes {
            if let Some(cached) = folder_cache.as_deref().and_then(|c| c.get(prefix)) {
                if !cached.is_empty() {
                    let idx = next_folder_pick(prefix, cached.len());
                    return Ok(cached[idx].clone());
                }
                continue;
            }
            // Vfs::paths takes an Fn and clones every match. Keep only the first
            // 64 keys in slash order here and return false to avoid a second list.
            let bank = std::cell::RefCell::new(BTreeMap::new());
            vfs.paths(|key| {
                if key.starts_with(prefix) && is_audio_vfs_key(key) {
                    let mut best = bank.borrow_mut();
                    best.insert(key.replace('\\', "/"), key.to_owned());
                    if best.len() > MAX_VFS_FOLDER_CANDIDATES {
                        best.pop_last();
                    }
                }
                false
            });
            let candidates: Vec<String> = bank.into_inner().into_values().collect();
            let picked = (!candidates.is_empty()).then(|| {
                let idx = next_folder_pick(prefix, candidates.len());
                candidates[idx].clone()
            });
            if let Some(cache) = folder_cache.as_deref_mut() {
                if !cache.contains_key(prefix) && cache.len() >= MAX_VFS_FOLDER_CURSORS {
                    cache.clear();
                }
                cache.insert(prefix.clone(), candidates);
            }
            if let Some(key) = picked {
                return Ok(key);
            }
        }
        return Err(format!(
            "VFS sound folder {norm:?} contains no .wav or .ogg files"
        ));
    }
    let primary = fnv_vfs::normalize(&norm);
    if vfs.exists(&primary) {
        return Ok(primary);
    }
    if !norm.starts_with("sound\\") {
        let fallback = fnv_vfs::normalize(&format!("sound\\{norm}"));
        if vfs.exists(&fallback) {
            return Ok(fallback);
        }
    }
    // Generic .wav <-> .ogg fallback: FNV INIs and sound references often write .wav
    // when the shipped asset in VFS/BSA/loose folders is .ogg (and vice versa).
    if let Some(alt_ext) = swap_wav_ogg_ext(&norm) {
        let alt_primary = fnv_vfs::normalize(&alt_ext);
        if vfs.exists(&alt_primary) {
            return Ok(alt_primary);
        }
        if !alt_ext.starts_with("sound\\") {
            let alt_fallback = fnv_vfs::normalize(&format!("sound\\{alt_ext}"));
            if vfs.exists(&alt_fallback) {
                return Ok(alt_fallback);
            }
        }
    }
    Err(format!("VFS sound {primary:?} missing from game archives"))
}

fn read_vfs_sound_at_most(vfs: &fnv_vfs::Vfs, vfs_key: &str) -> Result<Vec<u8>, String> {
    let bytes = vfs
        .read_at_most(vfs_key, MAX_MOD_ASSET_BYTES, MAX_MOD_ASSET_BYTES)
        .ok_or_else(|| format!("VFS sound {vfs_key:?} missing from game archives"))?
        .map_err(|e| format!("VFS sound {vfs_key:?}: {e}"))?;
    if bytes.len() > MAX_MOD_ASSET_BYTES {
        return Err(format!(
            "VFS sound {vfs_key:?} exceeds maximum size ({MAX_MOD_ASSET_BYTES} bytes)"
        ));
    }
    Ok(bytes)
}

fn load_sound_bytes(
    bridge: &Phase2aBridge,
    owner: &OwnerScope,
    source: &SoundSource,
    sfx: Option<&mut Sfx>,
    game_data: Option<&GameData>,
) -> Result<(String, Vec<u8>), String> {
    match source {
        SoundSource::Asset(path) => {
            let bytes =
                bridge.read_mod_asset(&owner.mod_id, path, &[".ogg", ".wav"], MAX_MOD_ASSET_BYTES)?;
            Ok((path.clone(), bytes))
        }
        SoundSource::Form(form_id) => {
            let (Some(sfx), Some(game_data)) = (sfx, game_data) else {
                return Err("SOUN playback requires Sfx and GameData".into());
            };
            let resolved = nvf_play::sfx::resolve(sfx, &game_data.vfs, FormId(*form_id))
                .ok_or_else(|| format!("SOUN {form_id:#010X} has no playable file"))?;
            let bytes = game_data
                .vfs
                .read(&resolved.path)
                .ok_or_else(|| format!("SOUN file {:?} missing from VFS", resolved.path))?
                .map_err(|e| format!("SOUN file {:?}: {e}", resolved.path))?;
            Ok((resolved.path, bytes))
        }
        SoundSource::VfsPath(raw_path) => {
            let Some(game_data) = game_data else {
                return Err("VFS sound playback requires GameData".into());
            };
            let vfs_key = resolve_vfs_sound_key(&game_data.vfs, raw_path)?;
            let bytes = read_vfs_sound_at_most(&game_data.vfs, &vfs_key)?;
            Ok((vfs_key, bytes))
        }
    }
}

fn load_pcm_handle_from_vfs(
    state: &mut CodemodAudioState,
    vfs: &fnv_vfs::Vfs,
    raw_path: &str,
    pcm_assets: &mut Assets<PcmSound>,
) -> Result<(Handle<PcmSound>, String), String> {
    // Resolve folder banks and Data\/sound\ prefixes to a concrete file path
    // BEFORE checking cached_pcm so folder picks cycle naturally.
    let vfs_key = resolve_vfs_sound_key_cached(vfs, raw_path, Some(&mut state.vfs_folder_cache))?;
    let cache_key = (String::new(), format!("vfs:{vfs_key}"));
    if let Some(handle) = state.cached_pcm.get(&cache_key) {
        return Ok((handle.clone(), vfs_key));
    }
    let bytes = read_vfs_sound_at_most(vfs, &vfs_key)?;
    let pcm = decode_asset_bytes(&vfs_key, bytes)?;
    let handle = pcm_assets.add(pcm);
    state.cached_pcm.insert(cache_key, handle.clone());
    Ok((handle, vfs_key))
}

fn load_pcm_handle(
    state: &mut CodemodAudioState,
    bridge: &Phase2aBridge,
    owner: &OwnerScope,
    source: &SoundSource,
    sfx: Option<&mut Sfx>,
    game_data: Option<&GameData>,
    pcm_assets: &mut Assets<PcmSound>,
) -> Result<(Handle<PcmSound>, String), String> {
    if let SoundSource::VfsPath(raw) = source {
        let Some(game_data) = game_data else {
            return Err("VFS sound playback requires GameData".into());
        };
        let same_vfs = state.vfs_folder_cache_owner.as_ref().is_some_and(|w| {
            w.strong_count() > 0 && std::ptr::eq(w.as_ptr(), Arc::as_ptr(&game_data.vfs))
        });
        if !same_vfs {
            state.vfs_folder_cache.clear();
            state.vfs_folder_cache_owner = Some(Arc::downgrade(&game_data.vfs));
        }
        return load_pcm_handle_from_vfs(state, &game_data.vfs, raw, pcm_assets);
    }
    let (cache_key, display_path) = match source {
        SoundSource::Asset(path) => ((owner.mod_id.to_string(), path.clone()), path.clone()),
        SoundSource::Form(id) => ((String::new(), format!("form:{id:08X}")), format!("form:{id:08X}")),
        SoundSource::VfsPath(_) => unreachable!(),
    };
    if let Some(handle) = state.cached_pcm.get(&cache_key) {
        return Ok((handle.clone(), display_path));
    }
    let (path, bytes) = load_sound_bytes(bridge, owner, source, sfx, game_data)?;
    let pcm = decode_asset_bytes(&path, bytes)?;
    let handle = pcm_assets.add(pcm);
    state.cached_pcm.insert(cache_key, handle.clone());
    Ok((handle, path))
}

fn to_audio_decision(init: Option<InitialAudioDecision>) -> Option<AudioDecision> {
    let init = init?;
    Some(AudioDecision {
        send: init.send,
        preset: None,
        no_reverb: init.no_reverb,
        level_db: init.level_db,
        lift: None,
        muffle: init.muffle,
        lowpass_hz: init.lowpass_hz,
    })
}

fn source_form_id(source: &SoundSource) -> Option<FormId> {
    match source {
        SoundSource::Form(id) => Some(FormId(*id)),
        SoundSource::Asset(_) | SoundSource::VfsPath(_) => None,
    }
}

fn stop_live_sound(
    commands: &mut Commands,
    bridge: &Phase2aBridge,
    state: &mut CodemodAudioState,
    key: &(OwnerScope, HandleToken),
) {
    if let Some(live) = state.sounds.remove(key) {
        bridge.mark_sound_stopped(&key.0, key.1);
        audio_out::stop_sound(commands, live.entity, StopReason::Script);
        state.sounds_stopped += 1;
    }
}

fn ref_position(sim: Option<&SimState>, target: u32) -> Option<[f32; 3]> {
    let sim = sim?;
    let id = FormId(target);
    sim.world
        .peek(id)
        .map(|r| r.pos)
        .or_else(|| sim.world.placed.get(id).map(|r| r.pos))
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
#[derive(bevy::ecs::system::SystemParam)]
struct AudioVolumeParams<'w> {
    sfx_settings: Option<Res<'w, SfxSettings>>,
    music_settings: Option<Res<'w, MusicSettings>>,
    global_vol: Option<Res<'w, GlobalVolume>>,
    sound_speed: Option<Res<'w, SoundSpeed>>,
    paused: Option<Res<'w, nvf_play::pause::Paused>>,
    play_state: Option<Res<'w, State<nvf_play::PlayState>>>,
    intro: Option<Res<'w, nvf_play::intro::Intro>>,
}

type CodemodSoundQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut PlaybackSettings,
        Option<&'static mut AudioSink>,
        Option<&'static StopControl>,
        Option<&'static mut SoundAt>,
        Option<&'static SoundEntityId>,
        Has<nvf_play::audio_out::Retiring>,
        Option<&'static CodemodSoundHold>,
    ),
    With<CodemodSoundTag>,
>;

#[allow(clippy::too_many_arguments, reason = "Bevy system accessing audio assets, pipeline, and entities")]
fn drive_codemod_audio(
    mut commands: Commands,
    bridge: Res<Phase2aBridge>,
    mut state: ResMut<CodemodAudioState>,
    mut pcm_assets: ResMut<Assets<PcmSound>>,
    mut music_assets: ResMut<Assets<LayeredMusic>>,
    vol: AudioVolumeParams,
    mut sfx: Option<ResMut<Sfx>>,
    mut music: Option<ResMut<Music>>,
    mut audio_pipeline: Option<ResMut<AudioPipeline>>,
    game_data: Option<Res<GameData>>,
    sim: Option<Res<SimState>>,
    cam: Query<&GlobalTransform, With<PlayerCamera>>,
    mut sound_entities: CodemodSoundQuery,
    time: Res<Time<Real>>,
    scene: Option<Res<crate::codemod_p3b::Phase3bBridge>>,
) {
    let actions = bridge.drain_audio();
    let sfx_on = vol.sfx_settings.as_deref().is_none_or(|s| s.play);
    let sfx_vol = vol.sfx_settings.as_deref().map_or(1.0, |s| s.volume.max(0.0));
    let reverb_enabled = vol.sfx_settings.as_deref().is_none_or(|s| s.reverb);
    let global_linear = vol.global_vol.as_deref().map_or(1.0, |g| g.volume.to_linear());
    let slow_speed = vol.sound_speed.as_deref().map_or(1.0, |s| s.0);
    let film_keeps = vol.intro.as_deref().and_then(|i| i.film_keeps_world_sound());
    let paused = vol.paused.as_deref().is_some_and(|p| p.0);
    let play_state = vol.play_state.as_deref().map(|s| *s.get());
    let loading = play_state == Some(nvf_play::PlayState::Loading);
    let in_menu = play_state == Some(nvf_play::PlayState::Menu);
    // Match ambient.rs / radio.rs: pause menu, film (unless PlayBink muteAudio 0), or
    // Loading holds world audio. Dialogue leaves both world and 2D sounds playing.
    let world_held = loading || nvf_play::intro::world_sound_held(paused, film_keeps);
    let listener_game = cam
        .single()
        .ok()
        .map(|t| nvf_play::space::to_game(t.translation()));

    for action in actions {
        match action {
            Phase2aAction::Command(cmd) => match cmd {
                Phase2aCommand::PlaySound2d {
                    owner,
                    token,
                    source,
                    volume,
                    pitch,
                    category,
                    initial_decision,
                } => {
                    if !sfx_on || state.sounds.len() >= MAX_CODEMOD_SOUNDS {
                        bridge.report_finished_handle(owner, token);
                        continue;
                    }
                    match load_pcm_handle(
                        &mut state,
                        &bridge,
                        &owner,
                        &source,
                        sfx.as_deref_mut(),
                        game_data.as_deref(),
                        &mut pcm_assets,
                    ) {
                        Ok((base_handle, path)) => {
                            let sound_id = audio_decide::next_sound_id();
                            let cat = category.unwrap_or_else(|| {
                                audio_decide::classify_sound_category(
                                    None,
                                    &path,
                                    SoundCategory::Effects,
                                )
                                .to_string()
                            });
                            let info = SoundInfo {
                                id: sound_id,
                                form: source_form_id(&source),
                                path,
                                category: cat,
                                source: None,
                                position: None,
                                looping: false,
                                reverb_control: 0,
                                min_distance: 0.0,
                                max_distance: 0.0,
                                distance_gain: 1.0,
                            };
                            let init_dec = to_audio_decision(initial_decision);
                            let params = {
                                let rules = audio_pipeline.as_deref().map(AudioPipeline::category_rules);
                                let room_preset = sfx.as_deref().and_then(|s| s.room_reverb.clone());
                                let room_wet_scale =
                                    sfx.as_deref().map_or(1.0, |s| s.room_reverb_wet_scale);
                                let ctx = DecideCtx {
                                    room_preset,
                                    room_wet_scale,
                                    reverb_enabled,
                                    voice_reverb_enabled: false,
                                    is_voice: false,
                                    is_placed: false,
                                    skip_reverb: true,
                                    occlusion_muffle: 0.0,
                                    category_rules: rules,
                                    initial_decision: init_dec.as_ref(),
                                };
                                audio_decide::decide(&info, &ctx)
                            };
                            let controls = Pan::center();
                            if params.muffle > 0.0 {
                                controls.set_muffle_eased(params.muffle, 0);
                            }
                            if params.level_db != 0.0 {
                                controls.set_gain_db(params.level_db, 0);
                            }
                            if let Some(hz) = params.lowpass_hz {
                                controls.set_lowpass_hz(Some(hz), 0);
                            }
                            let handle = if let Some(base) = pcm_assets.get(&base_handle).cloned() {
                                pcm_assets.add(base.with_controls(
                                    Some(controls.clone()),
                                    params.reverb.clone(),
                                    false,
                                ))
                            } else {
                                base_handle
                            };
                            let hold = CodemodSoundHold {
                                spatial: false,
                                started_in_menu: in_menu,
                            };
                            let entity = commands
                                .spawn((
                                    AudioPlayer(handle),
                                    PlaybackSettings {
                                        mode: PlaybackMode::Despawn,
                                        volume: Volume::Linear((volume * sfx_vol).clamp(0.0, 4.0)),
                                        speed: pitch.clamp(0.1, 4.0),
                                        paused: should_hold_sound(world_held, in_menu, hold),
                                        ..default()
                                    },
                                    SoundCategory::Effects,
                                    SoundEntityId(sound_id),
                                    CodemodSoundTag,
                                    hold,
                                ))
                                .id();
                            if let Some(p) = audio_pipeline.as_deref_mut() {
                                p.register_started(
                                    entity,
                                    info,
                                    controls.clone(),
                                    &params,
                                    false,
                                );
                            }
                            let key = (owner.clone(), token);
                            if let Some(spec) = scene.as_deref().and_then(|b| b.voice(&key)) {
                                let pcm = state
                                    .cached_pcm
                                    .get(&(owner.mod_id.to_string(), spec.audio.clone()))
                                    .and_then(|h| pcm_assets.get(h))
                                    .cloned();
                                if let Some(pcm) = pcm {
                                    let reader = bridge.clone();
                                    let actor = owner.clone();
                                    let task = bevy::tasks::IoTaskPool::get().spawn(async move {
                                        VoiceTrack::prepare(&reader, &actor, &pcm, spec)
                                    });
                                    state.voices.insert(key, VoiceDriver::Preparing(task));
                                }
                            }
                            bridge.mark_sound_live(owner.clone(), token);
                            state.sounds.insert(
                                (owner, token),
                                LiveSound {
                                    entity,
                                    controls,
                                    is_spatial: false,
                                    pos: None,
                                    target_ref: None,
                                    volume,
                                    pitch: pitch.clamp(0.1, 4.0),
                                    min_dist: 0.0,
                                    max_dist: 0.0,
                                    dirty: false,
                                },
                            );
                            state.sounds_started += 1;
                        }
                        Err(err) => {
                            warn!("codemod[{}]: play-sound-2d failed: {err}", owner.mod_id);
                            bridge.report_finished_handle(owner, token);
                        }
                    }
                }
                Phase2aCommand::PlaySound3d {
                    owner,
                    token,
                    source,
                    pos,
                    volume,
                    pitch,
                    min_dist,
                    max_dist,
                    category,
                    initial_decision,
                } => {
                    if !sfx_on || state.sounds.len() >= MAX_CODEMOD_SOUNDS {
                        bridge.report_finished_handle(owner, token);
                        continue;
                    }
                    match load_pcm_handle(
                        &mut state,
                        &bridge,
                        &owner,
                        &source,
                        sfx.as_deref_mut(),
                        game_data.as_deref(),
                        &mut pcm_assets,
                    ) {
                        Ok((base_handle, path)) => {
                            let atten = listener_game.map_or(1.0, |l| {
                                let d = Vec3::from_array(l).distance(Vec3::from_array(pos));
                                spatial_gain(d, min_dist, max_dist)
                            });
                            let sound_id = audio_decide::next_sound_id();
                            let cat = category.unwrap_or_else(|| {
                                audio_decide::classify_sound_category(
                                    None,
                                    &path,
                                    SoundCategory::Effects,
                                )
                                .to_string()
                            });
                            let info = SoundInfo {
                                id: sound_id,
                                form: source_form_id(&source),
                                path,
                                category: cat,
                                source: None,
                                position: Some(pos),
                                looping: false,
                                reverb_control: 0,
                                min_distance: min_dist,
                                max_distance: max_dist,
                                distance_gain: atten,
                            };
                            let init_dec = to_audio_decision(initial_decision);
                            let params = {
                                let rules = audio_pipeline.as_deref().map(AudioPipeline::category_rules);
                                let room_preset = sfx.as_deref().and_then(|s| s.room_reverb.clone());
                                let room_wet_scale =
                                    sfx.as_deref().map_or(1.0, |s| s.room_reverb_wet_scale);
                                let ctx = DecideCtx {
                                    room_preset,
                                    room_wet_scale,
                                    reverb_enabled,
                                    voice_reverb_enabled: false,
                                    is_voice: false,
                                    is_placed: true,
                                    skip_reverb: false,
                                    occlusion_muffle: 0.0,
                                    category_rules: rules,
                                    initial_decision: init_dec.as_ref(),
                                };
                                audio_decide::decide(&info, &ctx)
                            };
                            let controls = Pan::center();
                            if params.muffle > 0.0 {
                                controls.set_muffle_eased(params.muffle, 0);
                            }
                            if params.level_db != 0.0 {
                                controls.set_gain_db(params.level_db, 0);
                            }
                            if let Some(hz) = params.lowpass_hz {
                                controls.set_lowpass_hz(Some(hz), 0);
                            }
                            let handle = if let Some(base) = pcm_assets.get(&base_handle).cloned() {
                                pcm_assets.add(base.with_controls(
                                    Some(controls.clone()),
                                    params.reverb.clone(),
                                    false,
                                ))
                            } else {
                                base_handle
                            };
                            let hold = CodemodSoundHold {
                                spatial: true,
                                started_in_menu: false,
                            };
                            let entity = commands
                                .spawn((
                                    AudioPlayer(handle),
                                    PlaybackSettings {
                                        mode: PlaybackMode::Despawn,
                                        volume: Volume::Linear(
                                            (volume * sfx_vol * atten).clamp(0.0, 4.0),
                                        ),
                                        speed: pitch.clamp(0.1, 4.0),
                                        paused: should_hold_sound(world_held, in_menu, hold),
                                        ..default()
                                    },
                                    SoundCategory::Effects,
                                    SoundEntityId(sound_id),
                                    SoundAt { at: pos, pan: controls.clone() },
                                    CodemodSoundTag,
                                    hold,
                                ))
                                .id();
                            if let Some(p) = audio_pipeline.as_deref_mut() {
                                p.register_started(
                                    entity,
                                    info,
                                    controls.clone(),
                                    &params,
                                    false,
                                );
                            }
                            bridge.mark_sound_live(owner.clone(), token);
                            state.sounds.insert(
                                (owner, token),
                                LiveSound {
                                    entity,
                                    controls,
                                    is_spatial: true,
                                    pos: Some(pos),
                                    target_ref: None,
                                    volume,
                                    pitch: pitch.clamp(0.1, 4.0),
                                    min_dist,
                                    max_dist,
                                    dirty: false,
                                },
                            );
                            state.sounds_started += 1;
                        }
                        Err(err) => {
                            warn!("codemod[{}]: play-sound-3d failed: {err}", owner.mod_id);
                            bridge.report_finished_handle(owner, token);
                        }
                    }
                }
                Phase2aCommand::AttachSoundToRef {
                    owner,
                    token,
                    source,
                    target,
                    volume,
                    pitch,
                    min_dist,
                    max_dist,
                    loop_audio,
                    category,
                    initial_decision,
                } => {
                    if !sfx_on || state.sounds.len() >= MAX_CODEMOD_SOUNDS {
                        bridge.report_finished_handle(owner, token);
                        continue;
                    }
                    let pos = ref_position(sim.as_deref(), target);
                    match load_pcm_handle(
                        &mut state,
                        &bridge,
                        &owner,
                        &source,
                        sfx.as_deref_mut(),
                        game_data.as_deref(),
                        &mut pcm_assets,
                    ) {
                        Ok((base_handle, path)) => {
                            let atten = match (listener_game, pos) {
                                (Some(l), Some(p)) => spatial_gain(
                                    Vec3::from_array(l).distance(Vec3::from_array(p)),
                                    min_dist,
                                    max_dist,
                                ),
                                _ => 1.0,
                            };
                            let sound_id = audio_decide::next_sound_id();
                            let cat = category.unwrap_or_else(|| {
                                audio_decide::classify_sound_category(
                                    None,
                                    &path,
                                    SoundCategory::Effects,
                                )
                                .to_string()
                            });
                            let info = SoundInfo {
                                id: sound_id,
                                form: source_form_id(&source),
                                path,
                                category: cat,
                                source: Some(FormId(target)),
                                position: pos,
                                looping: loop_audio,
                                reverb_control: 0,
                                min_distance: min_dist,
                                max_distance: max_dist,
                                distance_gain: atten,
                            };
                            let init_dec = to_audio_decision(initial_decision);
                            let params = {
                                let rules = audio_pipeline.as_deref().map(AudioPipeline::category_rules);
                                let room_preset = sfx.as_deref().and_then(|s| s.room_reverb.clone());
                                let room_wet_scale =
                                    sfx.as_deref().map_or(1.0, |s| s.room_reverb_wet_scale);
                                let ctx = DecideCtx {
                                    room_preset,
                                    room_wet_scale,
                                    reverb_enabled,
                                    voice_reverb_enabled: false,
                                    is_voice: false,
                                    is_placed: pos.is_some(),
                                    skip_reverb: pos.is_none(),
                                    occlusion_muffle: 0.0,
                                    category_rules: rules,
                                    initial_decision: init_dec.as_ref(),
                                };
                                audio_decide::decide(&info, &ctx)
                            };
                            let controls = Pan::center();
                            if params.muffle > 0.0 {
                                controls.set_muffle_eased(params.muffle, 0);
                            }
                            if params.level_db != 0.0 {
                                controls.set_gain_db(params.level_db, 0);
                            }
                            if let Some(hz) = params.lowpass_hz {
                                controls.set_lowpass_hz(Some(hz), 0);
                            }
                            let handle = if let Some(base) = pcm_assets.get(&base_handle).cloned() {
                                pcm_assets.add(base.with_controls(
                                    Some(controls.clone()),
                                    params.reverb.clone(),
                                    loop_audio,
                                ))
                            } else {
                                base_handle
                            };
                            let hold = CodemodSoundHold {
                                spatial: true,
                                started_in_menu: false,
                            };
                            let mut cmd = commands.spawn((
                                AudioPlayer(handle),
                                PlaybackSettings {
                                    mode: if loop_audio {
                                        PlaybackMode::Loop
                                    } else {
                                        PlaybackMode::Despawn
                                    },
                                    volume: Volume::Linear(
                                        (volume * sfx_vol * atten).clamp(0.0, 4.0),
                                    ),
                                    speed: pitch.clamp(0.1, 4.0),
                                    paused: should_hold_sound(world_held, in_menu, hold),
                                    ..default()
                                },
                                SoundCategory::Effects,
                                SoundEntityId(sound_id),
                                CodemodSoundTag,
                                hold,
                            ));
                            if let Some(p) = pos {
                                cmd.insert(SoundAt { at: p, pan: controls.clone() });
                            }
                            let entity = cmd.id();
                            if let Some(p) = audio_pipeline.as_deref_mut() {
                                p.register_started(
                                    entity,
                                    info,
                                    controls.clone(),
                                    &params,
                                    false,
                                );
                            }
                            bridge.mark_sound_live(owner.clone(), token);
                            state.sounds.insert(
                                (owner, token),
                                LiveSound {
                                    entity,
                                    controls,
                                    is_spatial: true,
                                    pos,
                                    target_ref: Some(target),
                                    volume,
                                    pitch: pitch.clamp(0.1, 4.0),
                                    min_dist,
                                    max_dist,
                                    dirty: false,
                                },
                            );
                            state.sounds_started += 1;
                        }
                        Err(err) => {
                            warn!("codemod[{}]: attach-sound-to-ref failed: {err}", owner.mod_id);
                            bridge.report_finished_handle(owner, token);
                        }
                    }
                }
                Phase2aCommand::UpdateSound {
                    owner,
                    token,
                    volume,
                    pitch,
                    pos,
                } => {
                    if let Some(live) = state.sounds.get_mut(&(owner, token)) {
                        if volume.is_finite() {
                            live.volume = volume.clamp(0.0, 4.0);
                        }
                        if pitch.is_finite() {
                            live.pitch = pitch.clamp(0.1, 4.0);
                        }
                        if live.is_spatial {
                            if let Some(new_pos) = pos {
                                live.pos = Some(new_pos);
                                live.target_ref = None;
                            }
                        }
                        live.dirty = true;
                    }
                }
                Phase2aCommand::StopSound { owner, token } => {
                    stop_live_sound(&mut commands, &bridge, &mut state, &(owner, token));
                }
                Phase2aCommand::StopSoundFade {
                    owner,
                    token,
                    fade_ms,
                } => {
                    let clamped_ms = fade_ms.min(MAX_STOP_FADE_MS);
                    if clamped_ms == 0 {
                        stop_live_sound(&mut commands, &bridge, &mut state, &(owner, token));
                    } else if let Some(live) = state.sounds.remove(&(owner.clone(), token)) {
                        bridge.mark_sound_stopped(&owner, token);
                        live.controls.trigger_fade_stop(clamped_ms);
                        state
                            .fading_stops
                            .push((live.entity, clamped_ms as f32 / 1000.0 + 0.05));
                        state.sounds_stopped += 1;
                    }
                }
                Phase2aCommand::SetMusicLayer {
                    owner,
                    load_ordinal,
                    spec,
                } => {
                    let name = spec.name.clone();
                    state
                        .music_layers
                        .insert((owner, name), MusicLayerEntry { load_ordinal, spec });
                }
                Phase2aCommand::ClearMusicLayer { owner, name } => {
                    state.music_layers.remove(&(owner, name));
                }
                _ => {}
            },
            Phase2aAction::Scope(event) => match event {
                ScopeEvent::LayersCleared { owner, name, .. } => {
                    state.music_layers.remove(&(owner, name));
                }
                ScopeEvent::HandlesReleased { owner, released } => {
                    for (token, res) in released {
                        if res.kind == HandleKind::Sound {
                            stop_live_sound(&mut commands, &bridge, &mut state, &(owner.clone(), token));
                        }
                    }
                }
                ScopeEvent::OwnerRetired { owner, .. } => {
                    let sound_keys: Vec<_> = state
                        .sounds
                        .keys()
                        .filter(|(o, _)| o == &owner)
                        .cloned()
                        .collect();
                    for key in sound_keys {
                        stop_live_sound(&mut commands, &bridge, &mut state, &key);
                    }
                    bridge.retire_owner_live_sounds(&owner);
                    state.music_layers.retain(|(o, _), _| o != &owner);
                    state.evict_mod_audio(&owner.mod_id);
                }
            },
        }
    }

    let state = &mut *state;
    state.voices.retain(|key, _| {
        if state.sounds.contains_key(key) {
            return true;
        }
        if let Some(scene) = scene.as_deref() {
            scene.drive_voice(key, &[]);
        }
        false
    });
    // Update live volume/pitch/spatial attenuation for active AND pending-decode sounds,
    // and reap finished ones.
    let mut finished = Vec::new();
    for (key, live) in &mut state.sounds {
        if let Some(target) = live.target_ref {
            live.pos = ref_position(sim.as_deref(), target);
        }
        let Ok((mut settings, mut sink, control, mut sound_at, sound_entity_id, _retiring, _hold)) =
            sound_entities.get_mut(live.entity)
        else {
            // Entity may still be spawning (commands not yet flushed) or already despawned.
            if commands.get_entity(live.entity).is_err() {
                finished.push(key.clone());
            }
            continue;
        };
        if let Some(ref s) = sink {
            if s.empty() {
                finished.push(key.clone());
                continue;
            }
        }
        if let (Some(driver), Some(scene), Some(sink)) =
            (state.voices.get_mut(key), scene.as_deref(), sink.as_deref())
        {
            if let VoiceDriver::Preparing(task) = driver {
                match bevy::tasks::futures::check_ready(task) {
                    Some(Ok(track)) => *driver = VoiceDriver::Playing(track),
                    Some(Err(e)) => {
                        warn!("voice: {e}");
                        audio_out::stop_sound(&mut commands, live.entity, StopReason::Script);
                        finished.push(key.clone());
                        continue;
                    }
                    None => {}
                }
            }
            if let VoiceDriver::Playing(track) = driver {
                if !scene.drive_voice(key, track.sample(sink.position().as_secs_f64())) {
                    audio_out::stop_sound(&mut commands, live.entity, StopReason::Script);
                    finished.push(key.clone());
                    continue;
                }
            }
        }
        let needs_update = live.dirty || (live.is_spatial && live.pos.is_some());
        if needs_update {
            if live.is_spatial {
                if let Some(pos) = live.pos {
                    if let Some(ref mut sa) = sound_at {
                        if sa.at != pos {
                            sa.at = pos;
                        }
                    } else {
                        commands.entity(live.entity).insert(SoundAt { at: pos, pan: live.controls.clone() });
                    }
                    if let Some(p) = audio_pipeline.as_deref_mut() {
                        if let Some(sid) = sound_entity_id
                            .map(|s| s.0)
                            .or_else(|| p.entity_to_id.get(&live.entity).copied())
                        {
                            p.update_sound_position(sid, pos);
                        }
                    }
                }
            }
            let atten = if live.is_spatial {
                match (live.pos, listener_game) {
                    (Some(pos), Some(l)) => spatial_gain(
                        Vec3::from_array(l).distance(Vec3::from_array(pos)),
                        live.min_dist,
                        live.max_dist,
                    ),
                    _ => 1.0,
                }
            } else {
                1.0
            };
            audio_out::modulate_sound(
                &mut settings,
                sink.as_deref_mut(),
                control,
                SoundCategory::Effects,
                false,
                global_linear,
                slow_speed,
                live.volume * sfx_vol * atten,
                live.pitch,
            );
            live.dirty = false;
        }
    }
    for (owner, token) in finished {
        let key = (owner.clone(), token);
        if state.voices.remove(&key).is_some() {
            if let Some(scene) = scene.as_deref() {
                scene.drive_voice(&key, &[]);
            }
        }
        state.sounds.remove(&(owner.clone(), token));
        bridge.report_finished_handle(owner, token);
    }

    // Hold non-retiring code-mod sound sinks according to NVForever's audio pause rules:
    // pause menu, film (unless muteAudio 0), and Loading hold world/2D sounds; Dialogue leaves
    // them playing; Menu holds world (3D) and pre-menu 2D sounds while allowing 2D sounds
    // started inside the mod's own menu to keep playing.
    for (mut settings, sink, _, _, _, retiring, hold) in &mut sound_entities {
        if retiring {
            continue;
        }
        let entity_held = should_hold_sound(world_held, in_menu, hold.copied().unwrap_or_default());
        if settings.paused != entity_held {
            settings.paused = entity_held;
        }
        if let Some(sink) = sink {
            match (entity_held, sink.is_paused()) {
                (true, false) => sink.pause(),
                (false, true) => sink.play(),
                _ => {}
            }
        }
    }

    // Arbitrate music layers: notify vanilla Music whether a mod layer holds the stage
    // and smoothly fade in/out while honoring MusicSettings and Pip-Boy radio ducking.
    let winner = state.winning_music_layer().map(|(k, v)| (k, v.clone()));
    let has_winner = winner.is_some();
    if let Some(m) = music.as_deref_mut() {
        m.set_codemod_override(has_winner);
    }
    let current_key = state.active_music.as_ref().map(|t| t.key.clone());
    let wanted_key = winner.as_ref().map(|(k, _)| k.clone());
    if current_key != wanted_key {
        if let Some(mut old) = state.active_music.take() {
            old.target = 0.0;
            state.leaving_music.push(old);
        }
        if let Some(((owner, name), entry)) = winner {
            match load_sound_bytes(
                &bridge,
                &owner,
                &entry.spec.source,
                sfx.as_deref_mut(),
                game_data.as_deref(),
            ) {
                Ok((_, bytes)) => {
                    if let Some((layered, levels)) =
                        LayeredMusic::single(Arc::from(bytes), entry.spec.loop_audio)
                    {
                        let handle = music_assets.add(layered);
                        let entity = commands
                            .spawn((
                                AudioPlayer(handle),
                                PlaybackSettings::DESPAWN,
                                SoundCategory::Music,
                                CodemodMusicTag,
                            ))
                            .id();
                        state.active_music = Some(LiveMusicTrack {
                            key: (owner, name),
                            entity,
                            levels,
                            level: 0.0,
                            target: 1.0,
                            fade_secs: entry.spec.fade_secs,
                            volume: entry.spec.volume,
                        });
                        state.music_switches += 1;
                    } else {
                        warn!(
                            "codemod[{}]: music layer {:?} could not be decoded",
                            owner.mod_id,
                            name.as_str()
                        );
                    }
                }
                Err(err) => {
                    warn!(
                        "codemod[{}]: music layer {:?} load failed: {err}",
                        owner.mod_id,
                        name.as_str()
                    );
                }
            }
        }
    }

    let dt = time.delta_secs();
    state.fading_stops.retain_mut(|(entity, remaining)| {
        let entity_held = sound_entities.get(*entity).ok().is_some_and(
            |(_, _, _, _, _, retiring, hold)| {
                !retiring && should_hold_sound(world_held, in_menu, hold.copied().unwrap_or_default())
            },
        );
        if entity_held {
            return true;
        }
        *remaining -= dt;
        if *remaining <= 0.0 {
            audio_out::stop_sound(&mut commands, *entity, StopReason::Script);
            false
        } else {
            true
        }
    });
    let music_vol = vol
        .music_settings
        .as_deref()
        .map_or(1.0, |s| if s.play { s.volume.max(0.0) } else { 0.0 });
    let radio_duck = music.as_deref().map_or(1.0, Music::radio_duck);
    let mix_track = |t: &mut LiveMusicTrack| {
        t.level = fade_step(t.level, t.target, dt, t.fade_secs);
        let gain = (t.level * t.volume * music_vol * radio_duck).clamp(0.0, 4.0);
        t.levels[0].store(gain.to_bits(), Ordering::Relaxed);
    };
    if let Some(t) = state.active_music.as_mut() {
        mix_track(t);
    }
    state.leaving_music.retain_mut(|t| {
        mix_track(t);
        let over = t.level <= 0.0;
        if over {
            commands.entity(t.entity).try_despawn();
        }
        !over
    });
}

pub struct CodemodPhase2aPlugin;

impl Plugin for CodemodPhase2aPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Phase2aBridge>()
            .init_resource::<CodemodAudioState>()
            .add_systems(
                Update,
                drive_codemod_audio
                    .after(nvf_play::PlaySet::Scripts)
                    .before(SfxSet)
                    .run_if(crate::codemods::host_active_or_standalone),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
    use fnv_codemod::owned_handles::OwnedResource;
    use fnv_codemod::RetireReason;

    #[test]
    fn dev_reload_preserves_other_packages_and_shared_audio() {
        let mut audio = CodemodAudioState::default();
        for owner in ["a", "ab", ""] {
            audio.cached_pcm.insert((owner.into(), "same.ogg".into()), Handle::default());
        }
        audio.evict_mod_audio("a");
        audio.evict_mod_audio("");
        assert_eq!(audio.cached_pcm.len(), 2);
        assert!(audio.cached_pcm.keys().all(|(owner, _)| owner != "a"));
    }

    #[test]
    fn voice_envelope_tracks_the_audio_cursor_and_releases_at_eof() {
        let mut samples = vec![0.; 100];
        samples.extend([0.5; 100]);
        let pcm = PcmSound::from_samples(samples, 1, 3000);
        let o = OwnerScope::new(
            SessionEpoch(1),
            "speech",
            InstanceGeneration(1),
            TierKind::Gameplay,
        );
        let mut track = VoiceTrack::prepare(
            &Phase2aBridge::default(),
            &o,
            &pcm,
            fnv_codemod::phase3b::FacialVoice {
                audio: "a.wav".into(),
                lip: None,
                jaw: Some("jaw".into()),
                channels: vec![],
                fade_ms: 0,
            },
        )
        .unwrap();
        assert_eq!(track.sample(0.)[0].1, 0.);
        assert_eq!(track.sample(0.04)[0].1, 1.);
        assert_eq!(track.sample(0.04)[0].1, 1.);
        assert_eq!(track.sample(0.08)[0].1, 0.);
    }
    fn owner(id: &str, gen: u64) -> OwnerScope {
        OwnerScope::new(
            SessionEpoch::FIRST,
            id,
            InstanceGeneration(gen),
            TierKind::Gameplay,
        )
    }

    #[test]
    fn spatial_gain_clamps_cleanly() {
        assert_eq!(spatial_gain(0.0, 50.0, 500.0), 1.0);
        assert_eq!(spatial_gain(50.0, 50.0, 500.0), 1.0);
        assert!((spatial_gain(275.0, 50.0, 500.0) - 0.5).abs() < 1e-5);
        assert_eq!(spatial_gain(500.0, 50.0, 500.0), 0.0);
        assert_eq!(spatial_gain(900.0, 50.0, 500.0), 0.0);
        assert_eq!(spatial_gain(f32::NAN, 50.0, 500.0), 0.0);
    }

    #[test]
    fn bridge_reads_game_assets_for_capable_mods_only() {
        // #8192: game:/ reads come from the mounted game VFS (loose Data here),
        // never the mod package; a missing file (no DLC) errors cleanly.
        let game = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(game.path().join("sound/fx")).unwrap();
        std::fs::write(game.path().join("sound/fx/ping.wav"), b"RIFFgame").unwrap();
        let pkg = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pkg.path().join("assets/audio")).unwrap();
        std::fs::write(pkg.path().join("assets/audio/ping.wav"), b"RIFFpkg").unwrap();

        let bridge = Phase2aBridge::default();
        bridge.register_package_root("demo", pkg.path().to_path_buf());
        bridge.set_game_vfs(Arc::new(fnv_vfs::Vfs::open(game.path(), &[]).unwrap()));

        // Not capable yet: refused even though the game file exists.
        assert!(bridge
            .read_mod_asset("demo", "game:/sound/fx/ping.wav", &[".wav"], 1024)
            .is_err());
        bridge.register_game_capable("demo");
        assert!(bridge.is_game_capable("demo"));
        let bytes = bridge
            .read_mod_asset("demo", "game:/sound/fx/ping.wav", &[".wav"], 1024)
            .unwrap();
        assert_eq!(bytes, b"RIFFgame");
        // Missing game file and wrong extension: clean errors, no panic.
        assert!(bridge
            .read_mod_asset("demo", "game:/sound/fx/absent.wav", &[".wav"], 1024)
            .is_err());
        assert!(bridge
            .read_mod_asset("demo", "game:/sound/fx/ping.wav", &[".ogg"], 1024)
            .is_err());
        assert!(bridge
            .read_mod_asset("demo", "game:/../secret.wav", &[".wav"], 1024)
            .is_err());
        assert!(bridge
            .read_mod_asset("demo", "game:/above/../../secret.wav", &[".wav"], 1024)
            .is_err());
        // The package reader stays package-only (bone props, #7980).
        assert!(bridge
            .read_package_asset("demo", "game:/sound/fx/ping.wav", &[".wav"], 1024)
            .is_err());
        assert_eq!(
            bridge
                .read_package_asset("demo", "assets/audio/ping.wav", &[".wav"], 1024)
                .unwrap(),
            b"RIFFpkg"
        );
        // Package reads still work through the unified reader.
        assert_eq!(
            bridge
                .read_mod_asset("demo", "assets/audio/ping.wav", &[".wav"], 1024)
                .unwrap(),
            b"RIFFpkg"
        );
    }

    #[test]
    fn bridge_confines_assets_and_routes_commands_by_domain() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("assets/audio")).unwrap();
        std::fs::write(dir.path().join("assets/audio/ping.wav"), b"RIFFdata").unwrap();
        let bridge = Phase2aBridge::default();
        bridge.register_package_root("demo", dir.path().to_path_buf());

        let bytes = bridge
            .read_mod_asset("demo", "assets/audio/ping.wav", &[".wav"], 1024)
            .unwrap();
        assert_eq!(bytes, b"RIFFdata");
        assert!(bridge
            .read_mod_asset("demo", "assets/../secret.wav", &[".wav"], 1024)
            .is_err());
        assert!(bridge
            .read_mod_asset("demo", "assets/audio/ping.wav", &[".ogg"], 1024)
            .is_err());

        let m = owner("demo", 1);
        bridge.apply_action(Phase2aAction::Command(Phase2aCommand::ClearWeatherLayer {
            owner: m.clone(),
            name: LayerName::new("w").unwrap(),
        }));
        bridge.apply_action(Phase2aAction::Command(Phase2aCommand::ClearPostProcessLayer {
            owner: m.clone(),
            name: LayerName::new("p").unwrap(),
        }));
        bridge.apply_action(Phase2aAction::Command(Phase2aCommand::ClearMusicLayer {
            owner: m.clone(),
            name: LayerName::new("m").unwrap(),
        }));
        bridge.apply_action(Phase2aAction::Scope(ScopeEvent::OwnerRetired {
            owner: m.clone(),
            reason: RetireReason::Unload,
            targets: vec![],
            released: vec![(
                HandleToken::new(1).unwrap(),
                OwnedResource::new(HandleKind::Sound, 0),
            )],
        }));

        let wa = bridge.drain_weather();
        let va = bridge.drain_vfx();
        let aa = bridge.drain_audio();
        assert_eq!((wa.len(), va.len(), aa.len()), (2, 2, 2));
        assert!(matches!(wa[0], Phase2aAction::Command(_)));
        assert!(matches!(wa[1], Phase2aAction::Scope(_)));

        // Finished handle queue drains back to the host cleanly.
        let tok = HandleToken::new(7).unwrap();
        bridge.report_finished_handle(m.clone(), tok);
        assert_eq!(bridge.drain_finished_handles(), vec![(m, tok)]);
        assert!(bridge.drain_finished_handles().is_empty());
    }

    #[test]
    fn music_layer_arbitration_picks_highest_priority_and_clears_back_to_vanilla() {
        let mut state = CodemodAudioState::default();
        let a = owner("mod-a", 1);
        let b = owner("mod-b", 1);
        let low = LayerName::new("ambient").unwrap();
        let high = LayerName::new("storm").unwrap();
        state.music_layers.insert(
            (a.clone(), low.clone()),
            MusicLayerEntry {
                load_ordinal: 0,
                spec: MusicLayerSpec {
                    name: low.clone(),
                    source: SoundSource::Asset("assets/audio/a.wav".into()),
                    priority: 5,
                    fade_secs: 1.0,
                    loop_audio: true,
                    volume: 0.7,
                },
            },
        );
        state.music_layers.insert(
            (b.clone(), high.clone()),
            MusicLayerEntry {
                load_ordinal: 1,
                spec: MusicLayerSpec {
                    name: high.clone(),
                    source: SoundSource::Asset("assets/audio/b.wav".into()),
                    priority: 20,
                    fade_secs: 1.5,
                    loop_audio: true,
                    volume: 0.9,
                },
            },
        );
        assert_eq!(
            state.winning_music_layer().unwrap().0,
            (b.clone(), high.clone())
        );
        assert!(state.has_active_music_layer());
        state.music_layers.remove(&(b, high));
        assert_eq!(state.winning_music_layer().unwrap().0, (a.clone(), low.clone()));
        state.music_layers.remove(&(a, low));
        assert!(!state.has_active_music_layer());
        assert!(state.winning_music_layer().is_none());
    }

    #[test]
    fn update_sound_modulates_pending_playback_settings_and_position() {
        let mut app = App::new();
        app.init_resource::<Phase2aBridge>()
            .init_resource::<CodemodAudioState>()
            .init_resource::<Assets<PcmSound>>()
            .init_resource::<Assets<LayeredMusic>>()
            .init_resource::<Time<Real>>()
            .add_systems(Update, drive_codemod_audio);

        let entity = app
            .world_mut()
            .spawn((
                PlaybackSettings {
                    mode: PlaybackMode::Loop,
                    volume: Volume::Linear(0.5),
                    speed: 1.0,
                    ..default()
                },
                SoundCategory::Effects,
                CodemodSoundTag,
            ))
            .id();

        let m = owner("vehicle", 1);
        let tok = HandleToken::new(42).unwrap();
        app.world_mut().resource_mut::<CodemodAudioState>().sounds.insert(
            (m.clone(), tok),
            LiveSound {
                entity,
                controls: Pan::center(),
                is_spatial: true,
                pos: Some([0.0, 0.0, 0.0]),
                target_ref: Some(0x14),
                volume: 0.5,
                pitch: 1.0,
                min_dist: 50.0,
                max_dist: 500.0,
                dirty: false,
            },
        );
        app.world()
            .resource::<Phase2aBridge>()
            .apply_action(Phase2aAction::Command(Phase2aCommand::UpdateSound {
                owner: m.clone(),
                token: tok,
                volume: 1.25,
                pitch: 1.8,
                pos: Some([10.0, 20.0, 30.0]),
            }));

        app.update();

        let ps = app.world().get::<PlaybackSettings>(entity).unwrap();
        assert!((ps.volume.to_linear() - 1.25).abs() < 1e-5);
        assert!((ps.speed - 1.8).abs() < 1e-5);
        let live = &app.world().resource::<CodemodAudioState>().sounds[&(m, tok)];
        assert_eq!(live.pos, Some([10.0, 20.0, 30.0]));
        assert_eq!(live.target_ref, None);
        assert!(!live.dirty);
    }

    #[test]
    fn update_sound_with_pos_on_2d_sound_does_not_mute() {
        let mut app = App::new();
        app.init_resource::<Phase2aBridge>()
            .init_resource::<CodemodAudioState>()
            .init_resource::<Assets<PcmSound>>()
            .init_resource::<Assets<LayeredMusic>>()
            .init_resource::<Time<Real>>()
            .add_systems(Update, drive_codemod_audio);

        // Spawn a camera listener far from the supplied pos.
        app.world_mut()
            .spawn((PlayerCamera, GlobalTransform::from_translation(Vec3::ZERO)));
        let entity = app
            .world_mut()
            .spawn((
                PlaybackSettings {
                    mode: PlaybackMode::Loop,
                    volume: Volume::Linear(0.8),
                    speed: 1.0,
                    ..default()
                },
                SoundCategory::Effects,
                CodemodSoundTag,
            ))
            .id();

        let m = owner("ui-sfx", 1);
        let tok = HandleToken::new(99).unwrap();
        app.world_mut().resource_mut::<CodemodAudioState>().sounds.insert(
            (m.clone(), tok),
            LiveSound {
                entity,
                controls: Pan::center(),
                is_spatial: false,
                pos: None,
                target_ref: None,
                volume: 0.8,
                pitch: 1.0,
                min_dist: 0.0,
                max_dist: 0.0,
                dirty: false,
            },
        );
        app.world()
            .resource::<Phase2aBridge>()
            .apply_action(Phase2aAction::Command(Phase2aCommand::UpdateSound {
                owner: m.clone(),
                token: tok,
                volume: 1.25,
                pitch: 1.4,
                pos: Some([5000.0, 5000.0, 5000.0]),
            }));

        app.update();

        let ps = app.world().get::<PlaybackSettings>(entity).unwrap();
        assert!(
            (ps.volume.to_linear() - 1.25).abs() < 1e-5,
            "2D sound must not be attenuated/muted, got {}",
            ps.volume.to_linear()
        );
        assert!((ps.speed - 1.4).abs() < 1e-5);
        assert_eq!(
            app.world().resource::<CodemodAudioState>().sounds[&(m, tok)].pos,
            None
        );
    }

    #[test]
    fn stop_sound_fade_followed_by_handles_released_preserves_fading_stop() {
        let mut app = App::new();
        app.init_resource::<Phase2aBridge>()
            .init_resource::<CodemodAudioState>()
            .init_resource::<Assets<PcmSound>>()
            .init_resource::<Assets<LayeredMusic>>()
            .init_resource::<Time<Real>>()
            .add_systems(Update, drive_codemod_audio);

        let entity = app
            .world_mut()
            .spawn((
                PlaybackSettings::DESPAWN,
                SoundCategory::Effects,
                CodemodSoundTag,
            ))
            .id();
        let m = owner("fader", 1);
        let tok = HandleToken::new(11).unwrap();
        let controls = Pan::center();
        app.world_mut().resource_mut::<CodemodAudioState>().sounds.insert(
            (m.clone(), tok),
            LiveSound {
                entity,
                controls: controls.clone(),
                is_spatial: false,
                pos: None,
                target_ref: None,
                volume: 1.0,
                pitch: 1.0,
                min_dist: 0.0,
                max_dist: 0.0,
                dirty: false,
            },
        );
        let bridge = app.world().resource::<Phase2aBridge>();
        bridge.apply_action(Phase2aAction::Command(Phase2aCommand::StopSoundFade {
            owner: m.clone(),
            token: tok,
            fade_ms: 450,
        }));
        bridge.apply_action(Phase2aAction::Scope(ScopeEvent::HandlesReleased {
            owner: m,
            released: vec![(tok, OwnedResource::new(HandleKind::Sound, 0))],
        }));

        app.update();

        assert_eq!(controls.fade_stop_ms(), 450);
        let state = app.world().resource::<CodemodAudioState>();
        assert!(state.sounds.is_empty());
        assert_eq!(state.fading_stops.len(), 1);
        assert_eq!(state.fading_stops[0].0, entity);
        assert!(app.world().get_entity(entity).is_ok());
    }

    #[test]
    fn moving_attached_ref_and_update_sound_sync_sound_at_and_pipeline_position() {
        use nvf_play::sim::test_world::{item_base, placed, sim};

        let mut app = App::new();
        app.init_resource::<Phase2aBridge>()
            .init_resource::<CodemodAudioState>()
            .init_resource::<AudioPipeline>()
            .init_resource::<Assets<PcmSound>>()
            .init_resource::<Assets<LayeredMusic>>()
            .init_resource::<Time<Real>>()
            .add_systems(Update, drive_codemod_audio);

        let m = owner("mover", 1);
        let attached = HandleToken::new(77).unwrap();
        let commanded = HandleToken::new(78).unwrap();
        let path = "assets/audio/move.wav";
        let pcm = app.world_mut().resource_mut::<Assets<PcmSound>>()
            .add(PcmSound::from_samples(vec![0.0; 16], 1, 8000));
        app.world_mut().resource_mut::<CodemodAudioState>().cached_pcm
            .insert((m.mod_id.to_string(), path.into()), pcm);
        for (token, target) in [(attached, 0x55), (commanded, 0x56)] {
            app.world().resource::<Phase2aBridge>().apply_action(Phase2aAction::Command(
                Phase2aCommand::AttachSoundToRef {
                    owner: m.clone(), token, source: SoundSource::Asset(path.into()), target,
                    volume: 1.0, pitch: 1.0, min_dist: 50.0, max_dist: 500.0, loop_audio: true,
                    category: None, initial_decision: None,
                },
            ));
        }
        app.update();
        let state = app.world().resource::<CodemodAudioState>();
        let entity = state.sounds[&(m.clone(), attached)].entity;
        let other = state.sounds[&(m.clone(), commanded)].entity;
        let controls = state.sounds[&(m.clone(), attached)].controls.clone();
        let sid = app.world().get::<SoundEntityId>(entity).unwrap().0;
        assert!(app.world().get::<SoundAt>(entity).is_none());
        assert!(app.world().get::<SoundAt>(other).is_none());
        app.insert_resource(sim(vec![item_base(0x66)], vec![placed(0x55, 0x66)]));
        for pos in [[10.0, 20.0, 30.0], [40.0, 50.0, 60.0]] {
            app.world_mut().resource_mut::<SimState>().world.get(FormId(0x55)).unwrap().pos = pos;
            app.update();
            let at = app.world().get::<SoundAt>(entity).unwrap();
            assert_eq!(at.at, pos);
            at.pan.set_muffle(0.375);
            assert_eq!(controls.muffle(), 0.375);
            assert_eq!(app.world().resource::<AudioPipeline>().active[&sid].info.position, Some(pos));
        }
        // The first explicit position must also install the existing control handle.
        app.world()
            .resource::<Phase2aBridge>()
            .apply_action(Phase2aAction::Command(Phase2aCommand::UpdateSound {
                owner: m,
                token: commanded,
                volume: 1.0,
                pitch: 1.0,
                pos: Some([120.0, 240.0, 36.0]),
            }));

        app.update();

        let sa = app.world().get::<SoundAt>(other).unwrap();
        assert_eq!(sa.at, [120.0, 240.0, 36.0]);
        let sid = app.world().get::<SoundEntityId>(other).unwrap().0;
        let pipe_pos = app.world().resource::<AudioPipeline>().active[&sid].info.position;
        assert_eq!(pipe_pos, Some([120.0, 240.0, 36.0]));
    }

    fn tiny_wav_bytes(sample: i16) -> Vec<u8> {
        let samples = [sample; 8];
        let data_len = (samples.len() * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_len as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&8000u32.to_le_bytes());
        out.extend_from_slice(&16000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    #[test]
    fn vfs_sound_folder_bank_cycles_and_caches_concrete_files() {
        let game = tempfile::tempdir().unwrap();
        let bank = game.path().join("sound/fx/bank");
        let nested = bank.join("sub");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(bank.join("a.wav"), tiny_wav_bytes(100)).unwrap();
        std::fs::write(bank.join("b.wav"), tiny_wav_bytes(200)).unwrap();
        std::fs::write(nested.join("c.wav"), tiny_wav_bytes(300)).unwrap();
        std::fs::write(bank.join("ignore.txt"), b"not audio").unwrap();

        let vfs = fnv_vfs::Vfs::open(game.path(), &[]).unwrap();
        let mut state = CodemodAudioState::default();
        let mut pcm_assets = Assets::<PcmSound>::default();

        let mut seen = BTreeSet::new();
        for _ in 0..6 {
            let (_, path) =
                load_pcm_handle_from_vfs(&mut state, &vfs, "Data\\fx\\bank\\", &mut pcm_assets)
                    .unwrap();
            assert!(!path.ends_with('\\'), "must resolve to concrete file, got {path:?}");
            seen.insert(path);
        }
        assert_eq!(
            seen,
            BTreeSet::from([
                "sound\\fx\\bank\\a.wav".to_string(),
                "sound\\fx\\bank\\b.wav".to_string(),
                "sound\\fx\\bank\\sub\\c.wav".to_string(),
            ])
        );
        assert_eq!(state.cached_pcm.len(), 3);
        assert_eq!(
            state
                .vfs_folder_cache
                .get("sound\\fx\\bank\\")
                .map(Vec::len),
            Some(3)
        );
        assert!(!state.cached_pcm.contains_key(&(String::new(), "vfs:sound\\fx\\bank\\".into())));
        assert!(!state.cached_pcm.contains_key(&(String::new(), "vfs:fx\\bank\\".into())));

        // Empty or missing folder fails cleanly.
        let empty = game.path().join("sound/fx/empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(resolve_vfs_sound_key(&vfs, "sound\\fx\\empty\\").is_err());
        assert!(resolve_vfs_sound_key(&vfs, "sound\\fx\\missing\\").is_err());
    }

    #[test]
    fn vfs_sound_file_strips_data_prefix_and_falls_back_to_sound_dir() {
        let game = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(game.path().join("sound/fx")).unwrap();
        std::fs::write(game.path().join("sound/fx/ping.wav"), tiny_wav_bytes(50)).unwrap();

        let vfs = fnv_vfs::Vfs::open(game.path(), &[]).unwrap();
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "Data\\Sound\\FX\\ping.WAV").unwrap(),
            "sound\\fx\\ping.wav"
        );
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "fx/ping.wav").unwrap(),
            "sound\\fx\\ping.wav"
        );
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "Data/fx/ping.wav").unwrap(),
            "sound\\fx\\ping.wav"
        );
        assert!(resolve_vfs_sound_key(&vfs, "Data\\fx\\missing.wav").is_err());
    }

    #[test]
    fn vfs_sound_folder_cursors_cycle_independently_when_interleaved() {
        let game = tempfile::tempdir().unwrap();
        let bank_a = game.path().join("sound/fx/interleave_a");
        let bank_b = game.path().join("sound/fx/interleave_b");
        std::fs::create_dir_all(&bank_a).unwrap();
        std::fs::create_dir_all(&bank_b).unwrap();
        for name in ["1.wav", "2.wav"] {
            std::fs::write(bank_a.join(name), tiny_wav_bytes(10)).unwrap();
            std::fs::write(bank_b.join(name), tiny_wav_bytes(20)).unwrap();
        }
        let vfs = fnv_vfs::Vfs::open(game.path(), &[]).unwrap();

        let a1 = resolve_vfs_sound_key(&vfs, "sound\\fx\\interleave_a\\").unwrap();
        let b1 = resolve_vfs_sound_key(&vfs, "sound\\fx\\interleave_b\\").unwrap();
        let a2 = resolve_vfs_sound_key(&vfs, "Data/fx/interleave_a/").unwrap();
        let b2 = resolve_vfs_sound_key(&vfs, "Data/fx/interleave_b/").unwrap();

        assert_ne!(a1, a2, "bank_a must alternate independently across interleaved calls");
        assert_ne!(b1, b2, "bank_b must alternate independently across interleaved calls");
        assert_eq!(
            BTreeSet::from([a1, a2]),
            BTreeSet::from([
                "sound\\fx\\interleave_a\\1.wav".to_string(),
                "sound\\fx\\interleave_a\\2.wav".to_string(),
            ])
        );
        assert_eq!(
            BTreeSet::from([b1, b2]),
            BTreeSet::from([
                "sound\\fx\\interleave_b\\1.wav".to_string(),
                "sound\\fx\\interleave_b\\2.wav".to_string(),
            ])
        );
    }

    #[test]
    fn vfs_sound_wav_falls_back_to_ogg_and_vice_versa() {
        let game = tempfile::tempdir().unwrap();
        let fx_dir = game.path().join("sound/fx");
        std::fs::create_dir_all(&fx_dir).unwrap();
        std::fs::write(fx_dir.join("only_ogg.ogg"), b"OggSsynthetic").unwrap();
        std::fs::write(fx_dir.join("only_wav.wav"), tiny_wav_bytes(42)).unwrap();
        std::fs::write(fx_dir.join("both.wav"), tiny_wav_bytes(7)).unwrap();
        std::fs::write(fx_dir.join("both.ogg"), b"OggSboth").unwrap();

        let vfs = fnv_vfs::Vfs::open(game.path(), &[]).unwrap();

        // .wav request resolves .ogg (both direct and via sound\ fallback / Data\ prefix).
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "sound\\fx\\only_ogg.wav").unwrap(),
            "sound\\fx\\only_ogg.ogg"
        );
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "Data/fx/only_ogg.WAV").unwrap(),
            "sound\\fx\\only_ogg.ogg"
        );

        // .ogg request resolves .wav symmetrically.
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "sound\\fx\\only_wav.ogg").unwrap(),
            "sound\\fx\\only_wav.wav"
        );
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "fx/only_wav.OGG").unwrap(),
            "sound\\fx\\only_wav.wav"
        );

        // Exact extension wins when both exist.
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "sound\\fx\\both.wav").unwrap(),
            "sound\\fx\\both.wav"
        );
        assert_eq!(
            resolve_vfs_sound_key(&vfs, "sound\\fx\\both.ogg").unwrap(),
            "sound\\fx\\both.ogg"
        );

        // Missing asset (neither .wav nor .ogg) and traversal paths still fail cleanly.
        assert!(resolve_vfs_sound_key(&vfs, "sound\\fx\\absent.wav").is_err());
        assert!(resolve_vfs_sound_key(&vfs, "sound\\fx\\absent.ogg").is_err());
        assert!(resolve_vfs_sound_key(&vfs, "..\\escape.wav").is_err());
    }

    #[test]
    fn codemod_sounds_pause_when_paused_or_in_menu_and_resume_when_playing() {
        use nvf_play::audio_out::AddAudioSource;

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), audio_out::AudioOutPlugin))
            .add_audio_source::<PcmSound>()
            .init_resource::<Phase2aBridge>()
            .init_resource::<CodemodAudioState>()
            .init_resource::<Assets<LayeredMusic>>()
            .insert_resource(nvf_play::pause::Paused(false))
            .insert_resource(State::new(nvf_play::PlayState::Playing))
            .add_systems(Update, drive_codemod_audio);

        let m = owner("pause-test", 1);
        let tok_playing = HandleToken::new(1).unwrap();
        let tok_while_paused = HandleToken::new(2).unwrap();
        let tok_retiring = HandleToken::new(3).unwrap();
        let path = "assets/audio/silence.wav";
        // A minute: the sounds play by the real clock, and a busy machine takes over a second here.
        let pcm = app
            .world_mut()
            .resource_mut::<Assets<PcmSound>>()
            .add(PcmSound::from_samples(vec![0.0; 60 * 8000], 1, 8000));
        app.world_mut()
            .resource_mut::<CodemodAudioState>()
            .cached_pcm
            .insert((m.mod_id.to_string(), path.into()), pcm);

        for token in [tok_playing, tok_retiring] {
            app.world().resource::<Phase2aBridge>().apply_action(Phase2aAction::Command(
                Phase2aCommand::PlaySound2d {
                    owner: m.clone(),
                    token,
                    source: SoundSource::Asset(path.into()),
                    volume: 1.0,
                    pitch: 1.0,
                    category: None,
                    initial_decision: None,
                },
            ));
        }
        // Frame 1 spawns both entities in Update and attaches AudioSinks in PostUpdate.
        app.update();

        let (live_entity, retiring_entity) = {
            let st = app.world().resource::<CodemodAudioState>();
            (
                st.sounds[&(m.clone(), tok_playing)].entity,
                st.sounds[&(m.clone(), tok_retiring)].entity,
            )
        };
        let fader_entity = app
            .world_mut()
            .spawn((PlaybackSettings::DESPAWN, SoundCategory::Effects, CodemodSoundTag))
            .id();
        app.world_mut()
            .resource_mut::<CodemodAudioState>()
            .fading_stops
            .push((fader_entity, 0.5));
        app.world_mut()
            .entity_mut(retiring_entity)
            .insert(audio_out::Retiring);

        assert!(
            !app.world().get::<AudioSink>(live_entity).unwrap().is_paused(),
            "sound must start playing while unpaused and Playing"
        );

        // Pause menu via Paused(true): pauses live sink, spawns new sound paused,
        // skips Retiring sink, and freezes fading_stops countdown.
        app.insert_resource(nvf_play::pause::Paused(true));
        app.world().resource::<Phase2aBridge>().apply_action(Phase2aAction::Command(
            Phase2aCommand::PlaySound2d {
                owner: m.clone(),
                token: tok_while_paused,
                source: SoundSource::Asset(path.into()),
                volume: 1.0,
                pitch: 1.0,
                category: None,
                initial_decision: None,
            },
        ));
        std::thread::sleep(std::time::Duration::from_millis(15));
        app.update();

        let spawned_paused_entity = app.world().resource::<CodemodAudioState>().sounds
            [&(m.clone(), tok_while_paused)]
            .entity;
        assert!(app.world().get::<AudioSink>(live_entity).unwrap().is_paused());
        assert!(
            app.world()
                .get::<PlaybackSettings>(spawned_paused_entity)
                .unwrap()
                .paused,
            "sound spawned while held must set PlaybackSettings::paused = true"
        );
        assert!(
            app.world()
                .get::<AudioSink>(spawned_paused_entity)
                .unwrap()
                .is_paused(),
            "sink created while held must start paused"
        );
        assert!(
            !app.world()
                .get::<AudioSink>(retiring_entity)
                .unwrap()
                .is_paused(),
            "Retiring sink must be skipped so its declick fade plays out"
        );
        assert_eq!(
            app.world().resource::<CodemodAudioState>().fading_stops[0].1,
            0.5,
            "fading_stops timer must not tick while paused"
        );

        // Resume via Paused(false) + PlayState::Playing.
        app.insert_resource(nvf_play::pause::Paused(false));
        std::thread::sleep(std::time::Duration::from_millis(15));
        app.update();

        assert!(!app.world().get::<AudioSink>(live_entity).unwrap().is_paused());
        assert!(
            !app.world()
                .get::<AudioSink>(spawned_paused_entity)
                .unwrap()
                .is_paused()
        );
        let after_resume = app.world().resource::<CodemodAudioState>().fading_stops[0].1;
        assert!(
            after_resume < 0.5,
            "fading_stops timer must advance once unpaused (got {after_resume})"
        );

        // Dialogue does NOT silence world (3D) or 2D sounds.
        let tok_world = HandleToken::new(4).unwrap();
        let tok_stop_held = HandleToken::new(6).unwrap();
        app.world().resource::<Phase2aBridge>().apply_action(Phase2aAction::Command(
            Phase2aCommand::PlaySound3d {
                owner: m.clone(),
                token: tok_world,
                source: SoundSource::Asset(path.into()),
                pos: [0.0, 0.0, 0.0],
                volume: 1.0,
                pitch: 1.0,
                min_dist: 100.0,
                max_dist: 1000.0,
                category: None,
                initial_decision: None,
            },
        ));
        app.world().resource::<Phase2aBridge>().apply_action(Phase2aAction::Command(
            Phase2aCommand::PlaySound2d {
                owner: m.clone(),
                token: tok_stop_held,
                source: SoundSource::Asset(path.into()),
                volume: 1.0,
                pitch: 1.0,
                category: None,
                initial_decision: None,
            },
        ));
        app.insert_resource(State::new(nvf_play::PlayState::Dialogue));
        std::thread::sleep(std::time::Duration::from_millis(15));
        app.update();

        let world_entity = app.world().resource::<CodemodAudioState>().sounds
            [&(m.clone(), tok_world)]
            .entity;
        let stop_held_entity = app.world().resource::<CodemodAudioState>().sounds
            [&(m.clone(), tok_stop_held)]
            .entity;
        assert!(!app.world().get::<AudioSink>(live_entity).unwrap().is_paused());
        assert!(!app.world().get::<AudioSink>(world_entity).unwrap().is_paused());
        assert!(!app.world().get::<AudioSink>(stop_held_entity).unwrap().is_paused());
        let after_dialogue = app.world().resource::<CodemodAudioState>().fading_stops[0].1;
        assert!(
            after_dialogue < after_resume,
            "fading_stops timer must keep advancing in Dialogue"
        );

        // Pause menu holds world (3D) and 2D sounds, and stopping an actually-held sound
        // resumes it for its declick fade while the rest stay paused.
        app.insert_resource(nvf_play::pause::Paused(true));
        app.update();
        assert!(app.world().get::<AudioSink>(world_entity).unwrap().is_paused());
        assert!(app.world().get::<AudioSink>(live_entity).unwrap().is_paused());
        assert!(app.world().get::<AudioSink>(stop_held_entity).unwrap().is_paused());
        assert!(
            !app.world()
                .get::<AudioSink>(retiring_entity)
                .unwrap()
                .is_paused(),
            "already-retiring sink must stay unpaused so its declick fade plays out"
        );
        let before_stops = app.world().resource::<audio_out::SoundStops>().clone();
        app.world().resource::<Phase2aBridge>().apply_action(Phase2aAction::Command(
            Phase2aCommand::StopSound {
                owner: m.clone(),
                token: tok_stop_held,
            },
        ));
        app.update();
        app.update();
        let after_stops = app.world().resource::<audio_out::SoundStops>().clone();
        assert_eq!(
            after_stops.declicked[StopReason::Script as usize],
            before_stops.declicked[StopReason::Script as usize] + 1,
            "stopping a held sound must enter the declick retire path"
        );
        if app.world().get_entity(stop_held_entity).is_ok() {
            assert!(
                app.world()
                    .get::<nvf_play::audio_out::Retiring>(stop_held_entity)
                    .is_some(),
                "stopping a held sound must mark it Retiring for declick fade"
            );
            assert!(
                !app.world().get::<AudioSink>(stop_held_entity).unwrap().is_paused(),
                "stopping a held sound must resume it for its declick fade while paused"
            );
        } else {
            assert!(
                after_stops.completed > before_stops.completed,
                "a stopped held sound despawned while paused must have completed its declick fade"
            );
        }
        assert!(app.world().get::<AudioSink>(world_entity).unwrap().is_paused());
        assert!(app.world().get::<AudioSink>(live_entity).unwrap().is_paused());

        app.insert_resource(nvf_play::pause::Paused(false));
        app.update();
        assert!(!app.world().get::<AudioSink>(world_entity).unwrap().is_paused());
        assert!(!app.world().get::<AudioSink>(live_entity).unwrap().is_paused());

        // Capture timer immediately before entering Menu (after the final unpaused update).
        let before_menu = app.world().resource::<CodemodAudioState>().fading_stops[0].1;

        // In PlayState::Menu (e.g., mod terminal), world (3D) sounds and pre-menu 2D sounds
        // are held, while a 2D sound started inside Menu is NOT held.
        let tok_menu_2d = HandleToken::new(5).unwrap();
        app.insert_resource(State::new(nvf_play::PlayState::Menu));
        app.world().resource::<Phase2aBridge>().apply_action(Phase2aAction::Command(
            Phase2aCommand::PlaySound2d {
                owner: m.clone(),
                token: tok_menu_2d,
                source: SoundSource::Asset(path.into()),
                volume: 1.0,
                pitch: 1.0,
                category: None,
                initial_decision: None,
            },
        ));
        std::thread::sleep(std::time::Duration::from_millis(15));
        app.update();

        let menu_2d_entity = app.world().resource::<CodemodAudioState>().sounds
            [&(m.clone(), tok_menu_2d)]
            .entity;
        assert!(app.world().get::<AudioSink>(world_entity).unwrap().is_paused());
        assert!(app.world().get::<AudioSink>(live_entity).unwrap().is_paused());
        assert!(
            !app.world()
                .get::<AudioSink>(menu_2d_entity)
                .unwrap()
                .is_paused(),
            "2D sound started in a mod's own Menu must keep playing"
        );
        assert_eq!(
            app.world().resource::<CodemodAudioState>().fading_stops[0].1,
            before_menu,
            "fading_stops timer for a held pre-menu sound must freeze during PlayState::Menu"
        );

        // Returning to PlayState::Playing resumes world and pre-menu audio cleanly.
        app.insert_resource(State::new(nvf_play::PlayState::Playing));
        app.update();

        assert!(!app.world().get::<AudioSink>(world_entity).unwrap().is_paused());
        assert!(!app.world().get::<AudioSink>(live_entity).unwrap().is_paused());
        assert!(
            !app.world()
                .get::<AudioSink>(spawned_paused_entity)
                .unwrap()
                .is_paused()
        );
        assert!(
            !app.world()
                .get::<AudioSink>(menu_2d_entity)
                .unwrap()
                .is_paused()
        );
    }
}
