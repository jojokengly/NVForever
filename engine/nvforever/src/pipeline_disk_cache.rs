//! What compiling the pipelines costs, kept on disk so that a launch after the first does
//! not pay it again: the shaders as composed, and the driver's pipeline cache.
//!
//! **Where the time goes** [observed 2026-11-19, Novac 22:00 start with DLSS,
//! `NVF_PLAY_TEST_PIPELINE_LOG` timing lines, about 200 pipelines]: on the first launch of a
//! build the driver compiles each pipeline, about 0.6-0.8 s for the material ones (20 s in
//! all); on the next, NVIDIA's own disk cache answers in about 1 ms. What is left then is
//! composing the Wesl shaders (bevy_shader's `wesl::compile`, 15-90 ms a module, 2.7 s in
//! all, one at a time under the shader cache's lock) while the pool's threads wait for that
//! lock; making the module from the WGSL is about 2 ms. Composing on several threads at once
//! was tried and is slower: each composition took 3 to 9 times as long [observed: 4 and 12
//! threads; the composer's identifiers share reference counts, wesl 0.6 `BUILTIN_IDENTS`].
//!
//! On a driver cache without them (`NVF_PLAY_TEST_SPIRV_SALT`, vendor/README.md) the driver's
//! compiles queued behind the async compute pool's 4 threads; the vendored bevy_render now
//! compiles pipelines on a pool of their own.
//!
//! **What it gives** [observed 2026-11-19, the Novac 22:00 start with DLSS, then 12 s of
//! walking and turning (`NVF_PLAY_TEST_MOVE`, `NVF_PLAY_TEST_LOOK`); the screen's wait for
//! pipelines, then the pipelines asked after it and their time asked to ready, all together]:
//!
//! | NVIDIA's cache | as main | first launch | second launch |
//! |---|---|---|---|
//! | warm | 3.80 s; 45, 6.3 s | 4.05 s; 43, 6.4 s | 2.33 s; 43, 1.2 s |
//! | cold | 6.11 s; 45, 21.7 s | 5.25 s; 43, 17.7 s | 2.25 s; 43, 1.1 s |
//!
//! ("as main": `NVF_PIPELINE_CACHE=0 NVF_PIPELINE_PREWARM=0 NVF_PIPELINE_THREADS=0`.)
//!
//! **Composed shaders** (`<cache>\pipelines\composed-shaders.bin`): the vendored bevy_shader
//! keeps each composition with the sources it read (`bevy::shader::nvf_composed`) and uses
//! it again while those sources are the same, so a launch after the first composes only what
//! changed. The composed and driver cache files are read and verified on the I/O pool
//! during plugin readiness. The first pipeline still waits for startup to install both.
//!
//! **The driver's pipeline cache** (`<cache>\pipelines\<key>.bin`): Bevy creates every
//! pipeline without one [documented: bevy_render 0.20.1 `pipeline_cache.rs`, `cache:
//! None`]. wgpu can create them with one (`Features::PIPELINE_CACHE`, a `VkPipelineCache` on
//! Vulkan) and hand its contents out (`PipelineCache::get_data`), with a header that checks
//! the adapter, the driver and the length when it is read back, so a cache from another GPU
//! or another driver is not used [documented: wgpu-core 30 `pipeline_cache.rs`
//! `validate_pipeline_cache`; `fallback: true` makes an empty cache instead]. wgpu does not
//! check the body (its header's hash space is a constant; protecting the body is left to
//! the app), so the file ends with a trailer of its own, [`TRAILER_MAGIC`] and the body's
//! hash, checked before the body reaches the driver: a damaged body is not used. Past
//! [`MAX_DRIVER_BYTES`] the file is removed, and the next run starts a new cache, since a
//! `VkPipelineCache` keeps all it was loaded with and would never fit again. The composed
//! shaders' file carries the same trailer: a damaged composition would fail its pipeline for
//! the run, so a file whose body does not match is not used at all. (The pipeline list has
//! none: a damaged line is skipped, and a damaged recipe only fails its own build, inside an
//! error scope.) The key is wgpu's for the adapter (`util::pipeline_cache_key`); another
//! GPU's file not written for [`STALE_DAYS`] days is removed. On NVIDIA it
//! adds little to the driver's own disk cache, which already answers; it is for drivers and
//! settings without one (NVIDIA's shader cache can be switched off or fill up).
//!
//! **The pipeline list** (`<cache>\pipelines\pipeline-list.bin`): every render and compute
//! pipeline earlier runs asked for, as its descriptor with its shaders named by path; the
//! vendored bevy_render builds them on a pool of its own from the start of the run, and hands
//! one to the game when it asks for the same descriptor (`bevy::render::render_resource::
//! PipelineManifest`, vendored `nvf_manifest.rs`). A pipeline no run asked for in 30 runs is
//! dropped; the file is cut at 512 MB. It is read on the I/O pool, so the start does not wait
//! for it.
//!
//! **Making shader modules** (naga) no longer holds the shader cache's lock; composing them,
//! the larger cost, still does (above: on several threads at once it is slower) (vendored
//! bevy_shader `ModuleStep`, bevy_render `nvf_modules`): a Novac start's 245 modules took
//! 751 ms one at a time while the compile threads waited 3.9 s in all for the lock
//! [observed 2026-11-19, `pipeline timing:` lines]. This needs wgpu's error scopes per
//! thread (its `std` feature, vendored bevy_render's Cargo.toml).
//!
//! **On Metal** (macOS): pipelines compile on the compile pool, as elsewhere, since #5899 gates
//! GPU preprocessing on its whole pipeline chain (before it, that faulted the GPU);
//! `NVF_ASYNC_PIPELINES=0` goes back to the render thread. There is no list pool, so the render
//! thread builds the list: under a start's or a travel's screen (vendored bevy_render
//! `nvf_build_list_inline`, one at a time in what is left of the screen's 50 ms a frame after
//! the game's own pipelines, `nvf_set_loading_screen`), and the screen waits for it like for
//! its own pipelines (`pipeline_gate::count`, within `PIPELINE_CAP_SECS`), for at most 3 s of
//! the render thread's time a screen (`NVF_LIST_SCREEN_BUDGET`); and while the player idles in
//! a menu ([`list_idle`]). The rest waits for later screens. The list outlives a build change
//! ([`keeps_list_across_builds`]).
//!
//! Metal has no pipeline cache wgpu can hand out (`the device has none`). macOS keeps a
//! compiled-shader cache of its own, but one the player's other programs may share and that
//! does not last, so the vendored wgpu-hal also keeps the compiled libraries and GPU archives in
//! folders of this cache (its `metal/nvf_shader_folder.rs`), and a set beside the program
//! (libraries, list, compositions) serves a first launch where a release ships one.
//!
//! **Which home:** the cache folder of the home this run uses (`EngineHome::cache`). An
//! unattended run without its own `NVFOREVER_HOME` reads and writes none, as it reads no
//! INI (`nvf_play::settings::SettingsFile::for_run`). `NVF_PIPELINE_CACHE=0` turns all three
//! off for comparing; `NVF_PIPELINE_CACHE=composed` and `=driver` keep only that one (and the
//! list); `NVF_PIPELINE_MANIFEST=0` turns the list alone off.
//!
//! **Log lines** (each loading screen's end, then each save): `pipeline list: N listed; by
//! the screen's end R built from it, S of the A pipelines asked taken from it ...`, and
//! `pipeline list: saved N (B bytes) ...; P pipelines asked after the screen came down, Q of
//! them taken from the list`.
//!
//! **Another build's or a crashed warm-up's cache is emptied** before anything is read
//! (#5480): three players' RX 6000-series cards crashed in AMD's driver on a pipeline list
//! pool thread every time v0.9.0's main menu loaded, and starting with the folder deleted
//! fixed it [observed: #5456, a player's report]. Which file was at fault is not known
//! [hypothesis: an entry an earlier build wrote]. `build.txt` holds the build that wrote the
//! folder (NVForever's version, and its commit when the build carries one): a missing or
//! different stamp empties the folder, so the first start after an update compiles anew. And
//! `warming` is written while the list is being built from (removed once its pool has built
//! everything, or the first loading screen came down when there is no list, or at a normal
//! exit): left there, the run before ended in that window, and the folder is emptied too, so
//! a bad cache costs a player one crash, not every start. It holds its run's process id: the
//! mark of the run that hands over to this one (a save loaded during play) is no crash while
//! that run was not seen to end ([`drop_old_runs_mark`]), and a run removes only its own
//! ([`remove_own_mark`]). Where no run's end can be waited for (macOS, Linux), a crash of the
//! old run during the hand-over thus goes unnoticed, and costs one more. A file that cannot be
//! removed then (another instance holding it) is read as it is that run, and the folder is left unstamped,
//! so the next start empties it again; the file's trailer shows its body is whole, not which
//! build wrote it (#7549). ([`prepare_dir`].)
//!
//! **When they are saved:** once every pipeline asked for has been ready for
//! [`QUIET_SECS`], at most every [`MIN_GAP_SECS`], when more were asked for since the last
//! save (`pipeline_gate::PipelineGate`),
//! so a loading screen's and a new place's compiles are kept soon after they finish and a
//! quiet game writes nothing. On AppExit we share SAVE_LIMIT across joining any worker and flushing dirty
//! caches without waiting for quiet or a minimum interval. A dedicated worker normally serializes and writes each cache to a
//! temporary file of this
//! process's own (its PID and a count in the name, so two instances on one home never write
//! the same one) that is renamed over the old one, so a crash mid-write leaves the previous
//! one; the temporary file such a crash leaves is removed by a later run once it is
//! [`STALE_TEMP_SECS`] old. A driver cache whose contents did not change is not written
//! again, and one past the cap is not even copied out again that run.

use crate::pipeline_gate::PipelineGate;
use bevy::prelude::*;
use bevy::render::render_resource::{PipelineCache, PipelineManifest};
use bevy::render::renderer::RenderDevice;
use bevy::render::RenderApp;
use bevy::shader::nvf_composed::ComposedStore;
use bevy::tasks::{futures::check_ready, IoTaskPool, Task};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// How long every pipeline must have been ready before a save.
pub const QUIET_SECS: f64 = 2.0;
/// The least time between two saves.
pub const MIN_GAP_SECS: f64 = 10.0;
/// Minimum interval between mid-session rewrites of the ~96 MiB composed-shaders file
/// unless at least [`COMPOSED_NEW_BATCH`] new shaders were composed [design: prevents
/// rewriting the whole cache every 10 s on mere cache-hit touches].
const COMPOSED_MIN_GAP_SECS: f64 = 60.0;
/// New shader compositions that justify flushing `composed-shaders.bin` sooner than
/// [`COMPOSED_MIN_GAP_SECS`] [design].
const COMPOSED_NEW_BATCH: u32 = 16;
/// A driver cache bigger than this is neither written nor read: it keeps every pipeline it
/// was ever given (each new build's or driver's shaders add to it [observed: 7.8 MB for one
/// set, 23 MB after three]), so past this its file is removed and the next run starts a
/// new one.
const MAX_DRIVER_BYTES: usize = 128 << 20;
/// The driver cache file's trailer: this, then the body's hash (`source_hash`, 8 bytes
/// little-endian).
const TRAILER_MAGIC: &[u8; 8] = b"NVFPCH01";
const TRAILER_LEN: usize = TRAILER_MAGIC.len() + 8;
/// Pipelines made through the driver cache outside Bevy's pipeline cache (the bounce light's
/// kernels, `rtgi_volume/entry/device.rs`, `rtgi_window/render.rs`): counted with Bevy's asked
/// pipelines, so that a save comes after them too ([`outside_pipelines_made`]).
static OUTSIDE: AtomicU32 = AtomicU32::new(0);

/// A pipeline was made through the driver cache outside Bevy's pipeline cache: the next quiet
/// moment saves the cache with it, as for a pipeline Bevy was asked for.
pub(crate) fn outside_pipelines_made() {
    OUTSIDE.fetch_add(1, Relaxed);
}

/// The composed shaders' file in the cache folder.
const COMPOSED_FILE: &str = "composed-shaders.bin";
/// The pipeline list's file in the cache folder.
const LIST_FILE: &str = "pipeline-list.bin";
/// The build that wrote the cache folder ([`prepare_dir`]).
const STAMP_FILE: &str = "build.txt";
/// There while the list is being built from ([`prepare_dir`]).
const WARMING_FILE: &str = "warming";

/// This build, as the cache folder's stamp says it: NVForever's build (the version, a
/// nightly's id with it: docs/design/nightly-channel.md §3), and its commit when the build
/// carries one. The executable also embeds the Git ref resolved by build.rs.
fn this_build() -> String {
    build_stamp(nvf_build::commit(), crate::BUILT_FROM.get().copied().flatten())
}

fn build_stamp(explicit: Option<&str>, embedded: Option<&str>) -> String {
    match explicit.or(embedded) {
        Some(commit) => format!("{} {commit}", nvf_build::describe()),
        None => nvf_build::describe().to_string(),
    }
}

/// What [`prepare_dir`] found in the cache folder.
#[derive(Debug, PartialEq, Eq)]
enum Found {
    /// Written by this build (or nothing in it yet): kept.
    Kept,
    /// Written by another build (its stamp), or by one before the stamp (`None`): emptied.
    OtherBuild(Option<String>),
    /// The run before ended while the list was being built from: emptied.
    Warming,
}

/// Before anything in `dir` is read: empty it when another build wrote it or the run before
/// ended during its warm-up (module notes), then stamp it with `build` and mark the warm-up
/// begun. With `keep_list` the pipeline list stays across a build change (not across a crashed
/// warm-up: [`keeps_list_across_builds`]). Errors are left: a file that cannot go (another
/// instance holding it) is read as before, and the folder is then not stamped, so the next
/// start empties it again.
fn prepare_dir(dir: &Path, build: &str, keep_list: bool) -> (Found, usize, usize) {
    prepare_dir_with(dir, build, keep_list, |path| std::fs::remove_file(path))
}

/// Whether the pipeline list outlives a build change: on macOS, unless `NVF_PIPELINE_KEEP_LIST=0`
/// (`setting`) [design, 2026-12-17]. The wipe on a build change is for #5480, a crash in AMD's
/// driver on a cache an earlier build left; on Metal wgpu has no driver cache (`the device has
/// none`), and the list is only recipes (shader paths, defs, layouts, states), which the new
/// build compiles from its own shaders. An entry the update made stale fails inside its error
/// scope, or is never asked for again, and leaves the file within 30 runs (vendored
/// `nvf_manifest.rs` `KEEP_RUNS`) (built ahead for at most `REBUILD_RUNS` of them). The composed shaders still go (each
/// keeps its sources and is checked against them, but the wipe is what the #5480 fix
/// promises), and a leftover `warming` mark still empties everything, the list too.
/// Without it each update made every pipeline cold again during play [observed: the first
/// v0.10.0 session, about 660 pipelines asked, 466 not in the list].
fn keeps_list_across_builds(macos: bool, setting: Option<&str>) -> bool {
    macos && setting.map(str::trim) != Some("0")
}

/// The process id in the warm-up's mark, if there is one.
fn mark_owner(mark: &Path) -> Option<u32> {
    std::fs::read_to_string(mark).ok()?.trim().parse().ok()
}

/// Before [`prepare_dir`]: take away the mark of the run that hands over to this one, if it was
/// not seen to end (`handoff::before_gpu` cannot wait for it on macOS and Linux, and gives up
/// on one that hangs on Windows): it may still be building, and its mark would be taken for a
/// crash. A run seen to end is not given here, as a normal end removes the mark. Only that very
/// run's: whether some process with the mark's id lives says nothing, as ids are used again.
/// Returns whether it was there.
fn drop_old_runs_mark(dir: &Path, old_run: Option<u32>) -> bool {
    let mark = dir.join(WARMING_FILE);
    old_run.is_some() && mark_owner(&mark) == old_run && std::fs::remove_file(&mark).is_ok()
}

/// Remove the warm-up's mark if it is the run's with this process id: an old run that ends after
/// the new one has written its own leaves that one there.
fn remove_own_mark(mark: &Path, pid: u32) {
    if mark_owner(mark) == Some(pid) {
        let _ = std::fs::remove_file(mark);
    }
}

/// [`prepare_dir`] with the removal given, so a test can make one fail. Returns what was
/// found, the files removed and the files that could not be removed.
fn prepare_dir_with(dir: &Path, build: &str, keep_list: bool, remove: impl Fn(&Path) -> std::io::Result<()>) -> (Found, usize, usize) {
    let stamp = std::fs::read_to_string(dir.join(STAMP_FILE)).ok().map(|s| s.trim().to_string());
    let others = || std::fs::read_dir(dir).map(|r| r.flatten().any(|e| e.file_name() != STAMP_FILE && e.path().is_file())).unwrap_or(false);
    let found = if dir.join(WARMING_FILE).is_file() {
        Found::Warming
    } else if stamp.as_deref() == Some(build) {
        Found::Kept
    } else if stamp.is_some() || others() {
        Found::OtherBuild(stamp)
    } else {
        Found::Kept
    };
    let (mut removed, mut left) = (0, 0);
    if found != Found::Kept {
        let keep_list = keep_list && matches!(found, Found::OtherBuild(_));
        if let Ok(read) = std::fs::read_dir(dir) {
            for entry in read.flatten() {
                let path = entry.path();
                if !path.is_file() || (keep_list && entry.file_name() == LIST_FILE) {
                    continue;
                }
                let ours = entry.file_name() == WARMING_FILE || entry.file_name() == STAMP_FILE;
                match remove(&path) {
                    Ok(()) if !ours => removed += 1,
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) if !ours => left += 1,
                    Err(_) => {}
                }
            }
        }
    }
    let _ = std::fs::create_dir_all(dir);
    // Stamped only once nothing of the old cache is left: a file that could not go keeps the
    // folder unstamped (its old stamp was removed with the rest), so the next start finds it
    // another build's and tries again, also after this run's warm-up ended (#7549).
    if left == 0 {
        let _ = std::fs::write(dir.join(STAMP_FILE), build);
    }
    let _ = std::fs::write(dir.join(WARMING_FILE), std::process::id().to_string());
    (found, removed, left)
}

/// Remove this player's Metal GPU archives (`gpu-*.bin` in the vendored wgpu-hal's shader folder):
/// after a run that ended while pipelines were being built ([`Found::Warming`]) the same ones
/// would be opened again. Their names' hash finds a damaged file, not a whole one the driver
/// cannot take. The libraries stay: GPU-independent code, no driver's output. Returns how many.
#[cfg(any(target_os = "macos", test))]
fn drop_gpu_archives(dir: &Path) -> usize {
    let Ok(read) = std::fs::read_dir(dir) else { return 0 };
    read.flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("gpu-") && n.ends_with(".bin")))
        .filter(|e| match std::fs::remove_file(e.path()) {
            Ok(()) => true,
            Err(err) => {
                warn!("pipeline cache: {} not removed: {err}", e.path().display());
                false
            }
        })
        .count()
}

/// Take the pipeline list and the composed shaders shipped beside the program's Metal libraries
/// (macOS) where the player's cache has none: with the libraries alone a first launch has every
/// shader but does not know which to make under its first screen. Only a set made by this very
/// build (its own [`STAMP_FILE`]) is taken. Returns the files taken; one that cannot be copied
/// is left out, and the start goes on as without it.
#[cfg(any(target_os = "macos", test))]
fn take_shipped(dir: &Path, shipped: &Path, build: &str, kept: Kept) -> Vec<&'static str> {
    if std::fs::read_to_string(shipped.join(STAMP_FILE)).ok().is_none_or(|s| s.trim() != build) {
        return Vec::new();
    }
    [(LIST_FILE, kept.list), (COMPOSED_FILE, kept.composed)]
        .into_iter()
        .filter(|(file, wanted)| *wanted && !dir.join(file).exists() && shipped.join(file).is_file())
        .filter(|(file, _)| {
            // Renamed once whole, so a cut-off copy is never read as the player's own file.
            let part = dir.join(format!("{file}.shipped-{}", std::process::id()));
            let copied = std::fs::copy(shipped.join(file), &part).and_then(|_| std::fs::rename(&part, dir.join(file)));
            if let Err(e) = &copied {
                warn!("pipeline cache: the shipped {file} was not taken: {e}");
                let _ = std::fs::remove_file(&part);
            }
            copied.is_ok()
        })
        .map(|(file, _)| file)
        .collect()
}

/// What this run keeps, and what was saved of it.
#[derive(Resource, Default)]
struct DiskCache {
    unattended: bool,
    driver: Option<(wgpu::PipelineCache, PathBuf)>,
    composed: Option<(Arc<ComposedStore>, PathBuf)>,
    list: Option<(Arc<PipelineManifest>, PathBuf)>,
    /// The list's counts when the last loading screen came down (`None`: none yet, or one up).
    at_screen_end: Option<bevy::render::render_resource::ManifestStats>,
    screen_up: bool,
    saved_asked: u32,
    last_save: Option<Instant>,
    last_composed_save: Option<Instant>,
    quiet_since: Option<Instant>,
    writer: Arc<SaveSlot>,
    /// The hash of the driver cache's contents last written.
    driver_saved: Arc<AtomicU64>,
    /// The warm-up's mark ([`prepare_dir`]) until [`end_warming`] removes it.
    warming: Option<PathBuf>,
    /// A loading screen has come down this run.
    screen_done: bool,
    /// macOS: the player idles in a menu ([`list_idle`]) since then, with the list's counts then.
    idle_since: Option<IdleSpan>,
    /// The last frame with input from the player ([`list_idle`]).
    last_input: Option<Instant>,
}

/// One stretch of idling in a menu ([`list_idle`]).
#[derive(Clone, Copy)]
struct IdleSpan {
    menu: IdleMenu,
    began: Instant,
    replayed: u32,
    failed: u32,
    idle_ms: f64,
}

/// What this run keeps (`NVF_PIPELINE_CACHE`, `NVF_PIPELINE_MANIFEST`, module notes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kept {
    composed: bool,
    driver: bool,
    list: bool,
}

impl Kept {
    fn parse(cache: Option<&str>, manifest: Option<&str>) -> Kept {
        let list = cache != Some("0") && manifest != Some("0");
        match cache {
            Some("0") => Kept { composed: false, driver: false, list },
            Some("composed") => Kept { composed: true, driver: false, list },
            Some("driver") => Kept { composed: false, driver: true, list },
            _ => Kept { composed: true, driver: true, list },
        }
    }

    fn none(self) -> bool {
        !(self.composed || self.driver || self.list)
    }
}

/// File preparation before the first pipeline request.
#[derive(Resource)]
struct StartupCache {
    kept: Kept,
    dir: PathBuf,
    reads: Mutex<StartupReads>,
}

#[derive(Default)]
enum StartupReads {
    #[default]
    WaitingForAdapter,
    Reading(Task<LoadedCaches>),
    Ready(LoadedCaches),
}

struct DriverFile {
    data: Option<Vec<u8>>,
    path: PathBuf,
}

struct LoadedCaches {
    composed: Option<(Arc<ComposedStore>, PathBuf)>,
    driver: Option<DriverFile>,
}

fn start_cache_reads(dir: PathBuf, composed: bool, driver_key: Option<String>) -> Task<LoadedCaches> {
    IoTaskPool::get().spawn(async move {
        let composed = composed.then(|| read_composed(dir.join(COMPOSED_FILE)));
        let driver = driver_key.map(|key| read_driver(dir.join(format!("{key}.bin"))));
        LoadedCaches { composed, driver }
    })
}

#[derive(Default)]
pub struct PipelineDiskCachePlugin {
    /// The process id of the run that hands over to this one (`--handoff`), unless it was seen
    /// to end (`handoff::old_run_ended`).
    pub old_run: Option<u32>,
}

impl Plugin for PipelineDiskCachePlugin {
    fn build(&self, app: &mut App) {
        let kept = Kept::parse(
            std::env::var("NVF_PIPELINE_CACHE").ok().as_deref(),
            std::env::var("NVF_PIPELINE_MANIFEST").ok().as_deref(),
        );
        if !kept.list {
            info!("pipeline list: off (NVF_PIPELINE_CACHE=0 or NVF_PIPELINE_MANIFEST=0)");
        }
        if kept.none() {
            info!("pipeline cache: off (NVF_PIPELINE_CACHE=0)");
            return;
        }
        let Some(dir) = cache_dir() else { return };
        let build = this_build();
        let keep_list = keeps_list_across_builds(cfg!(target_os = "macos"), std::env::var("NVF_PIPELINE_KEEP_LIST").ok().as_deref());
        if drop_old_runs_mark(&dir, self.old_run) {
            info!("pipeline cache: kept; the run that hands over was still building pipelines from it");
        }
        let prepared = prepare_dir(&dir, &build, keep_list);
        match &prepared {
            (Found::Kept, ..) => {}
            (Found::OtherBuild(old), n, _) => {
                let list = if keep_list && dir.join(LIST_FILE).is_file() { "; the pipeline list kept (macOS: recipes only, no driver cache)" } else { "" };
                info!("pipeline cache: cleared ({n} files), written by {}; this is {build}{list}", old.as_deref().unwrap_or("an earlier build"))
            }
            (Found::Warming, n, _) => warn!(
                "pipeline cache: cleared ({n} files): the run before ended while pipelines were being built from it (a crash in the graphics driver?, #5480)"
            ),
        }
        if let (_, _, left @ 1..) = prepared {
            warn!("pipeline cache: {left} files could not be removed (another instance holding them?): read as they are, cleared again next start");
        }
        // macOS: the vendored wgpu-hal keeps compiled Metal shaders in folders of the game's own
        // (`metal/nvf_shader_folder.rs`). This player's is a subfolder here: [`prepare_dir`] removes
        // files only, and each is named by its source, so an update reuses every shader it did not
        // change. A set shipped beside the program needs no compiler on the player's Mac.
        #[cfg(target_os = "macos")]
        if kept.driver {
            if std::env::var_os("NVF_METAL_SHADERS").is_none() {
                std::env::set_var("NVF_METAL_SHADERS", dir.join("metal-shaders"));
            }
            let shipped = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("metal-shaders")));
            if let Some(shipped) = shipped.filter(|_| std::env::var_os("NVF_METAL_SHADERS_SHIPPED").is_none()) {
                std::env::set_var("NVF_METAL_SHADERS_SHIPPED", shipped);
            }
            // A crash while building from the cache is not answered with the same files again.
            if prepared.0 == Found::Warming {
                if let Some(own) = std::env::var_os("NVF_METAL_SHADERS").map(PathBuf::from) {
                    warn!("pipeline cache: {} GPU archives of this player's removed too", drop_gpu_archives(&own));
                }
            } else {
                if let Some(shipped) = std::env::var_os("NVF_METAL_SHADERS_SHIPPED").map(PathBuf::from) {
                    let taken = take_shipped(&dir, &shipped, &build, kept);
                    if !taken.is_empty() {
                        info!("pipeline cache: {} taken from the set shipped with the game", taken.join(", "));
                    }
                }
            }
        }
        if app.get_sub_app(RenderApp).is_some() {
            app.insert_resource(StartupCache { kept, dir, reads: Mutex::default() });
        }
    }

    fn ready(&self, app: &App) -> bool {
        let Some(startup) = app.world().get_resource::<StartupCache>() else { return true };
        let mut reads = startup.reads.lock().expect("startup pipeline cache");
        if matches!(*reads, StartupReads::WaitingForAdapter) {
            let driver_key = if startup.kept.driver {
                let Some(key) = bevy::render::startup_pipeline_cache_key(app) else { return false };
                key
            } else {
                None
            };
            *reads = StartupReads::Reading(start_cache_reads(startup.dir.clone(), startup.kept.composed, driver_key));
        }
        if let StartupReads::Reading(task) = &mut *reads {
            let Some(loaded) = check_ready(task) else { return false };
            *reads = StartupReads::Ready(loaded);
        }
        true
    }

    /// Install the file contents before the first pipeline is queued.
    fn finish(&self, app: &mut App) {
        let Some(StartupCache { kept, dir, reads }) = app.world_mut().remove_resource::<StartupCache>() else { return };
        let StartupReads::Ready(LoadedCaches { composed, driver }) = reads.into_inner().expect("startup pipeline cache") else {
            return;
        };
        let stale_dir = dir.clone();
        IoTaskPool::get()
            .spawn(async move {
                for stale in stale_temp_files(&stale_dir, std::process::id(), std::time::SystemTime::now()) {
                    match std::fs::remove_file(&stale) {
                        Ok(()) => info!("pipeline cache: removed {}, left by a save that did not finish", stale.display()),
                        Err(e) => warn!("pipeline cache: {} not removed: {e}", stale.display()),
                    }
                }
            })
            .detach();
        let Some(render) = app.get_sub_app_mut(RenderApp) else { return };
        let world = render.world_mut();
        let driver = driver.and_then(|file| driver_cache(world, &dir, file));
        // Recipes with ray queries (the RT effects' aid, rt_shadows.rs) are held at load and built
        // ahead only once the device admitted the RT effects (`PipelineManifest::admit_ray_queries`,
        // rt_shadows/render.rs); else kept in the file, never replayed.
        let list = kept.list.then(|| {
            let file = dir.join(LIST_FILE);
            let list = Arc::new(PipelineManifest::new());
            let (reading, path) = (list.clone(), file.clone());
            IoTaskPool::get()
                .spawn(async move {
                    let began = Instant::now();
                    match std::fs::read(&path) {
                        Ok(bytes) => {
                            let n = reading.load(&bytes);
                            info!(
                                "pipeline list: {n} pipelines from earlier runs ({} bytes) read in {:.0} ms from {}",
                                bytes.len(),
                                began.elapsed().as_secs_f64() * 1000.0,
                                path.display()
                            );
                            if reading.held_back() > 0 {
                                info!("pipeline list: {} of them trace rays and are held back until the RT effects are admitted on this device; kept in the list", reading.held_back());
                            }
                        }
                        Err(_) => {
                            reading.load(&[]);
                            info!("pipeline list: none yet at {}", path.display());
                        }
                    }
                })
                .detach();
            (list, file)
        });
        if let Some(mut pipelines) = world.get_resource_mut::<PipelineCache>() {
            pipelines.set_composed_store(composed.as_ref().map(|(s, _)| s.clone()));
            pipelines.set_wgpu_pipeline_cache(driver.as_ref().map(|(c, _)| c.clone()));
            pipelines.set_pipeline_manifest(list.as_ref().map(|(l, _)| l.clone()));
        }
        app.insert_resource(DiskCache {
            unattended: unattended_run(),
            driver,
            composed,
            list,
            warming: Some(dir.join(WARMING_FILE)),
            ..default()
        })
        // Last runs after Update, where Bevy's ExitSystems can emit AppExit. The .after()
        // constraint only applies within Last and adds no ordering across schedules.
        .add_systems(Last, (note_screen_end, list_idle, save_when_quiet, end_warming).chain().after(bevy::window::ExitSystems));
    }
}

/// The warm-up is over: the list's pool has built everything it read (or, without a list,
/// the first loading screen came down), or the run ends normally. Its mark goes.
fn end_warming(mut exit: MessageReader<AppExit>, mut disk: ResMut<DiskCache>) {
    let exiting = exit.read().count() > 0;
    if disk.warming.is_none() {
        return;
    }
    let built = match &disk.list {
        Some((list, _)) => list.loaded() && list.queued() == 0,
        None => disk.screen_done,
    };
    if built || exiting {
        if let Some(mark) = disk.warming.take() {
            remove_own_mark(&mark, std::process::id());
        }
    }
}

/// A menu that holds the game, where the pipeline list may be built ([`list_idle`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdleMenu {
    Main,
    Pause,
    /// The Pip-Boy (not the live glance, which is play) and the other tile menus: barter,
    /// containers, the screen menus. Not a conversation: the actor's lines and face go on.
    Tile,
}

impl IdleMenu {
    fn name(self) -> &'static str {
        match self {
            IdleMenu::Main => "the main menu",
            IdleMenu::Pause => "the pause menu",
            IdleMenu::Tile => "a menu (Pip-Boy, barter, container)",
        }
    }
}

/// Where the pipeline list is built at idle (`NVF_LIST_IDLE`): `0` nowhere, `main` the main
/// menu, `pause` (the default) it and the pause menu, `menus` the tile menus too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum IdleWhere {
    Nowhere,
    Main,
    Pause,
    Menus,
}

impl IdleWhere {
    fn parse(setting: Option<&str>) -> IdleWhere {
        match setting.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("0" | "off") => IdleWhere::Nowhere,
            Some("main") => IdleWhere::Main,
            Some("menus" | "all") => IdleWhere::Menus,
            _ => IdleWhere::Pause,
        }
    }

    /// The idle menu up now, if this setting builds there; never under a loading screen.
    fn menu(self, screen_up: bool, main_menu: bool, paused: bool, state: Option<nvf_play::PlayState>) -> Option<IdleMenu> {
        if screen_up {
            return None;
        }
        let menu = if main_menu {
            IdleMenu::Main
        } else if paused {
            IdleMenu::Pause
        } else if state == Some(nvf_play::PlayState::Menu) {
            IdleMenu::Tile
        } else {
            return None;
        };
        let allowed = match menu {
            IdleMenu::Main => IdleWhere::Main,
            IdleMenu::Pause => IdleWhere::Pause,
            IdleMenu::Tile => IdleWhere::Menus,
        };
        (self >= allowed).then_some(menu)
    }
}

static IDLE_WHERE: std::sync::LazyLock<IdleWhere> = std::sync::LazyLock::new(|| IdleWhere::parse(std::env::var("NVF_LIST_IDLE").ok().as_deref()));

/// How long the player must have left the keys, mouse and pads alone before the list is built at
/// idle [observed 2026-12-17, bench `C-keepidle`/`P-pause`/`T-pipboy`: with a cold Metal cache
/// one listed pipeline takes 300-600 ms (once 2.9 s) and cannot be split, so a menu building
/// the list drew a frame of about 0.6 s every second; built only once input has stopped, the
/// player meets at most the one in flight when they reach for the menu again].
const IDLE_QUIET_SECS: f64 = 1.0;

/// Whether the list may be built now at idle: in an idle menu, and no input for
/// [`IDLE_QUIET_SECS`] (`since_input`: seconds since the last; `None`, none this run).
fn idle_build_allowed(menu: Option<IdleMenu>, since_input: Option<f64>) -> bool {
    menu.is_some() && since_input.is_none_or(|s| s >= IDLE_QUIET_SECS)
}

/// What the player can touch: keys, mouse buttons, the mouse and its wheel, pads ([`list_idle`]).
#[derive(bevy::ecs::system::SystemParam)]
struct PlayerInput<'w, 's> {
    keys: Option<Res<'w, ButtonInput<KeyCode>>>,
    buttons: Option<Res<'w, ButtonInput<MouseButton>>>,
    motion: Option<Res<'w, bevy::input::mouse::AccumulatedMouseMotion>>,
    scroll: Option<Res<'w, bevy::input::mouse::AccumulatedMouseScroll>>,
    pads: Query<'w, 's, &'static Gamepad>,
}

impl PlayerInput<'_, '_> {
    /// The player touched any of it this frame.
    fn touched(&self) -> bool {
        self.keys.as_ref().is_some_and(|k| k.get_pressed().next().is_some() || k.get_just_released().next().is_some())
            || self.buttons.as_ref().is_some_and(|b| b.get_pressed().next().is_some() || b.get_just_released().next().is_some())
            || self.motion.as_ref().is_some_and(|m| m.delta != Vec2::ZERO)
            || self.scroll.as_ref().is_some_and(|s| s.delta != Vec2::ZERO)
            || self.pads.iter().any(|p| p.get_pressed().next().is_some() || p.left_stick().length() > 0.25 || p.right_stick().length() > 0.25)
    }
}

/// macOS: while the player idles in a menu that holds the game (`NVF_LIST_IDLE`) and has left
/// the input alone for [`IDLE_QUIET_SECS`], the render thread builds the pipeline list in what
/// is left of the frame (vendored bevy_render `nvf_set_list_idle`, `nvf_build_list_inline`,
/// `NVF_LIST_IDLE_MS` a frame), so an update's cold pipelines are made at the main menu or a
/// pause before play asks for them, not mid-walk. Logs
/// each stay in such a menu that built any: `pipeline list: built N at idle in <menu> (M ms of
/// the render thread, S s there), F failed, L left` (also as the run ends there: a Continue
/// hands over to a new run).
#[allow(clippy::too_many_arguments)]
fn list_idle(
    mut exit: MessageReader<AppExit>,
    loading: Option<Res<nvf_play::loading::Loading>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    paused: Option<Res<nvf_play::pause::Paused>>,
    state: Option<Res<State<nvf_play::PlayState>>>,
    input: PlayerInput,
    mut disk: ResMut<DiskCache>,
) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let exiting = exit.read().next().is_some();
    let Some(list) = disk.list.as_ref().map(|(l, _)| l.clone()) else { return };
    let now = Instant::now();
    if input.touched() {
        disk.last_input = Some(now);
    }
    let screen_up = loading.is_some_and(|l| l.starting() || l.travelling());
    let menu = if exiting || !list.loaded() || list.queued() == 0 {
        None
    } else {
        IDLE_WHERE.menu(screen_up, main_menu.is_some_and(|m| m.open), paused.is_some_and(|p| p.0), state.map(|s| *s.get()))
    };
    let since_input = disk.last_input.map(|t| now.duration_since(t).as_secs_f64());
    bevy::render::render_resource::nvf_set_list_idle(idle_build_allowed(menu, since_input));
    let stats = list.stats();
    let span_menu = disk.idle_since.map(|s| s.menu);
    if span_menu == menu {
        return;
    }
    if let Some(span) = disk.idle_since.take() {
        let built = stats.replayed.saturating_sub(span.replayed);
        let failed = stats.failed.saturating_sub(span.failed);
        if built + failed > 0 {
            info!(
                "pipeline list: built {built} at idle in {} ({:.0} ms of the render thread, {:.1} s there), {failed} failed, {} left",
                span.menu.name(),
                list.idle_ms() - span.idle_ms,
                now.duration_since(span.began).as_secs_f64(),
                list.queued()
            );
        }
    }
    if let Some(menu) = menu {
        disk.idle_since = Some(IdleSpan { menu, began: now, replayed: stats.replayed, failed: stats.failed, idle_ms: list.idle_ms() });
    }
}

/// When a start's or a travel's loading screen comes down: how much of the list was ready.
fn note_screen_end(loading: Option<Res<nvf_play::loading::Loading>>, mut disk: ResMut<DiskCache>) {
    let up = loading.is_some_and(|l| l.starting() || l.travelling());
    let was_up = std::mem::replace(&mut disk.screen_up, up);
    disk.screen_done |= was_up && !up;
    let Some((list, _)) = &disk.list else { return };
    if up || !was_up {
        return;
    }
    let s = list.stats();
    info!(
        "pipeline list: {} listed; by the screen's end {} built from it, {} of the {} pipelines asked taken from it ({} built by their own task, {} not in it), {} failed, {} left to build{}",
        s.listed,
        s.replayed,
        s.served,
        s.asked,
        s.claimed,
        s.fresh,
        s.failed,
        list.queued(),
        if cfg!(target_os = "macos") { format!("; {:.0} ms building it on the render thread so far ({:.0} ms of it at idle in menus)", list.inline_ms(), list.idle_ms()) } else { String::new() }
    );
    disk.at_screen_end = Some(s);
}

fn read_composed(file: PathBuf) -> (Arc<ComposedStore>, PathBuf) {
    let began = Instant::now();
    let bytes = std::fs::read(&file).unwrap_or_default();
    let body = match trailed_body(&bytes) {
        Ok(body) => body,
        Err(why) if !bytes.is_empty() => {
            info!("composed shaders: {} bytes at {}, {why}: starting anew", bytes.len(), file.display());
            &[][..]
        }
        Err(_) => &[][..],
    };
    let store = Arc::new(ComposedStore::from_bytes(body));
    info!("composed shaders: {} kept at {} (read in {:.0} ms)", store.len(), file.display(), began.elapsed().as_secs_f64() * 1000.0);
    (store, file)
}

fn read_driver(path: PathBuf) -> DriverFile {
    let began = Instant::now();
    let data = std::fs::read(&path).ok().and_then(|bytes| match driver_body(&bytes) {
        Ok(body) => Some(body.to_vec()),
        Err(why) => {
            info!("pipeline cache: {} bytes at {}, {why}: starting a new one", bytes.len(), path.display());
            None
        }
    });
    match &data {
        Some(data) => info!("pipeline cache: read {} bytes from {} in {:.0} ms", data.len(), path.display(), began.elapsed().as_secs_f64() * 1000.0),
        None => info!("pipeline cache: none yet at {}", path.display()),
    }
    DriverFile { data, path }
}

/// Install the driver's pipeline cache from the verified worker result.
fn driver_cache(world: &World, dir: &Path, DriverFile { data, path: file }: DriverFile) -> Option<(wgpu::PipelineCache, PathBuf)> {
    let device = world.get_resource::<RenderDevice>()?;
    // SAFETY: the body is what `get_data` gave on an earlier run, byte for byte: its hash
    // in the file's trailer matched (`driver_body`). wgpu then checks its header (adapter,
    // driver, cache UUID, length) and falls back to an empty cache when any does not match
    // [documented: wgpu-core 30 `validate_pipeline_cache`].
    let cache = unsafe {
        device.wgpu_device().create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
            label: Some("nvforever pipeline cache"),
            data: data.as_deref(),
            fallback: true,
        })
    };
    let (dir, keep) = (dir.to_path_buf(), file.clone());
    IoTaskPool::get()
        .spawn(async move {
            for stale in stale_driver_files(&dir, &keep, std::time::SystemTime::now()) {
                match std::fs::remove_file(&stale) {
                    Ok(()) => info!("pipeline cache: removed {}, another GPU's, unused for {STALE_DAYS} days", stale.display()),
                    Err(e) => warn!("pipeline cache: {} not removed: {e}", stale.display()),
                }
            }
        })
        .detach();
    Some((cache, file))
}

/// A temporary file of another process not written for this long is left by a save that
/// did not finish (a crash or a kill mid-write, `write_replacing`) and is removed.
const STALE_TEMP_SECS: u64 = 10 * 60;

/// The temporary files of [`write_replacing`] in `dir` (`<name>.bin.<pid>-<n>.tmp`) that
/// are not this process's (`pid`) and were not written for [`STALE_TEMP_SECS`].
fn stale_temp_files(dir: &Path, pid: u32, now: std::time::SystemTime) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    let ours = format!(".{pid}-");
    read.flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".tmp") && n.contains(".bin.") && !n.contains(&ours))
        })
        .filter(|p| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age.as_secs() >= STALE_TEMP_SECS)
        })
        .collect()
}

/// Another GPU's driver cache not written for this many days is removed (a machine that
/// switches between two GPUs keeps both).
const STALE_DAYS: u64 = 30;

/// The driver cache files in `dir` other than `keep` (wgpu's key: `wgpu_pipeline_cache_*`)
/// not written for [`STALE_DAYS`].
fn stale_driver_files(dir: &Path, keep: &Path, now: std::time::SystemTime) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else { return Vec::new() };
    read.flatten()
        .map(|e| e.path())
        .filter(|p| p.as_path() != keep)
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("wgpu_pipeline_cache_") && n.ends_with(".bin"))
        })
        .filter(|p| {
            std::fs::metadata(p)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .is_some_and(|age| age.as_secs() >= STALE_DAYS * 86_400)
        })
        .collect()
}

/// The body of a driver cache file whose trailer matches it (module notes), or why not.
fn driver_body(file: &[u8]) -> Result<&[u8], &'static str> {
    let body = trailed_body(file)?;
    if body.len() > MAX_DRIVER_BYTES {
        return Err("more than the cap");
    }
    Ok(body)
}

/// The body of a file written with its trailer ([`driver_file`]: the driver cache and the
/// composed shaders), when the trailer matches it, or why not.
fn trailed_body(file: &[u8]) -> Result<&[u8], &'static str> {
    let Some(at) = file.len().checked_sub(TRAILER_LEN) else { return Err("too short for its trailer") };
    let (body, trailer) = file.split_at(at);
    if &trailer[..TRAILER_MAGIC.len()] != TRAILER_MAGIC {
        return Err("no trailer (written by an older build, or damaged)");
    }
    let hash = u64::from_le_bytes(trailer[TRAILER_MAGIC.len()..].try_into().unwrap());
    if bevy::shader::nvf_composed::source_hash(body) != hash {
        return Err("its body does not match its hash (damaged, or hashed by another build)");
    }
    Ok(body)
}

/// A driver cache file (or the composed shaders'): the body, then its trailer.
fn driver_file(body: &[u8], hash: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + TRAILER_LEN);
    out.extend_from_slice(body);
    out.extend_from_slice(TRAILER_MAGIC);
    out.extend_from_slice(&hash.to_le_bytes());
    out
}

/// `<cache>\pipelines` of this run's home, or `None` when this run keeps nothing (module notes).
fn cache_dir() -> Option<PathBuf> {
    if !keeps() {
        info!("pipeline cache: off, an unattended run without its own home");
        return None;
    }
    Some(fnv_install::EngineHome::user()?.cache().join("pipelines"))
}

fn unattended_run() -> bool {
    std::env::vars_os().any(|(k, _)| k.to_str().is_some_and(nvf_play::drives_run))
}

fn keeps() -> bool {
    keeps_cache(unattended_run(), std::env::var_os(fnv_install::HOME_ENV).is_some_and(|h| !h.is_empty()))
}

/// This run's cache folder, under the same rule as the pipelines' (an unattended run without its own
/// home keeps none): for the bounce light's rooms that lost the device (rtgi_volume/entry/lost.rs).
pub(crate) fn cache_root() -> Option<PathBuf> {
    keeps().then(fnv_install::EngineHome::user).flatten().map(|h| h.cache())
}

/// An unattended run keeps a cache only in a home of its own, as its INI (module notes).
fn keeps_cache(unattended: bool, own_home: bool) -> bool {
    !unattended || own_home
}

/// Whether to save now: more pipelines asked for than at the last save, none busy for
/// [`QUIET_SECS`], and [`MIN_GAP_SECS`] since the last save.
fn due(asked: u32, saved_asked: u32, quiet_for: Option<f64>, since_save: Option<f64>) -> bool {
    asked > saved_asked && quiet_for.is_some_and(|q| q >= QUIET_SECS) && since_save.is_none_or(|s| s >= MIN_GAP_SECS)
}

/// Whether `composed-shaders.bin` is due to be rewritten during a quiet save window:
/// the first save runs as soon as `changed` is set; later hit-only touches wait for
/// [`COMPOSED_MIN_GAP_SECS`] unless at least [`COMPOSED_NEW_BATCH`] new compositions
/// arrived [design].
fn composed_save_due(changed: bool, pending_new: u32, since_composed: Option<f64>) -> bool {
    changed && (since_composed.is_none_or(|s| s >= COMPOSED_MIN_GAP_SECS) || pending_new >= COMPOSED_NEW_BATCH)
}

fn save_when_quiet(mut exit: MessageReader<AppExit>, gate: Option<Res<PipelineGate>>, mut disk: ResMut<DiskCache>) {
    let exiting = exit.read().count() > 0;
    let now = Instant::now();
    let asked = gate.as_ref().map_or(0, |g| g.asked()).saturating_add(OUTSIDE.load(Relaxed));
    if !exiting {
        if gate.is_none_or(|g| g.busy() > 0) {
            disk.quiet_since = None;
            return;
        }
        let quiet_since = *disk.quiet_since.get_or_insert(now);
        let since_save = disk.last_save.map(|t| now.duration_since(t).as_secs_f64());
        if !due(asked, disk.saved_asked, Some(now.duration_since(quiet_since).as_secs_f64()), since_save) {
            return;
        }
    }
    // Finish the older snapshot before checking dirty flags or replacing its files.
    if !exiting && disk.writer.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().is_some_and(|t| !t.is_finished()) {
        return;
    }
    // Never start a second write over a timed-out snapshot.
    if !wait_for(&disk.writer, SAVE_LIMIT) {
        return;
    }
    if exiting && disk.unattended {
        return;
    }
    let driver_dirty = asked > disk.saved_asked;
    // Once over the cap (`save_driver`) nothing more is written this run: the contents are
    // not copied out only to be thrown away.
    let driver = disk.driver.clone().filter(|_| driver_dirty && disk.driver_saved.load(Relaxed) != OVER_CAP);
    let since_composed = disk.last_composed_save.map(|t| now.duration_since(t).as_secs_f64());
    let composed = disk.composed.clone().filter(|(store, _)| {
        composed_save_due(store.changed(), store.pending_new(), if exiting { None } else { since_composed })
    });
    let list = disk.list.clone().filter(|(list, _)| list.loaded() && list.changed());
    let at_screen_end = disk.at_screen_end;
    if driver.is_none() && composed.is_none() && list.is_none() {
        return;
    }
    let saving_composed = composed.is_some();
    let driver_saved = disk.driver_saved.clone();
    let save = move || {
        // `get_data` is a driver call: not while the device is being switched (the gate
        // bevy_render's compile tasks hold for the same reason).
        let data = driver.and_then(|(cache, file)| {
            let _gate = bevy::render::render_resource::RENDER_DEVICE_API_GATE
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _inside = nvf_play::waits::PIPELINE_CACHE_DATA.enter();
            cache.get_data().map(|d| (d, file))
        });
        if let Some((data, file)) = data {
            save_driver(&data, &file, &driver_saved, asked);
        }
        if let Some((store, file)) = composed {
            let began = Instant::now();
            let body = store.to_bytes();
            let bytes = driver_file(&body, bevy::shader::nvf_composed::source_hash(&body));
            match write_replacing(&file, &bytes) {
                Ok(()) => info!(
                    "composed shaders: saved {} ({} bytes; {} used again and {} composed this run) in {:.0} ms to {}",
                    store.len(),
                    bytes.len(),
                    store.hits.load(Relaxed),
                    store.misses.load(Relaxed),
                    began.elapsed().as_secs_f64() * 1000.0,
                    file.display()
                ),
                Err(e) => warn!("composed shaders: not saved to {}: {e}", file.display()),
            }
        }
        if let Some((list, file)) = list {
            save_list(&list, &file, at_screen_end);
        }
    };
    let writer = match std::thread::Builder::new().name("nvf-pipeline-cache-save".into()).spawn(save) {
        Ok(writer) => writer,
        Err(e) => {
            warn!("pipeline cache: could not start save thread: {e}");
            return;
        }
    };
    *disk.writer.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(writer);
    *SAVE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(disk.writer.clone());
    if exiting {
        // Share the exit budget with the preceding snapshot.
        wait_for(&disk.writer, SAVE_LIMIT.saturating_sub(now.elapsed()));
    }
    disk.saved_asked = asked;
    disk.last_save = Some(now);
    if saving_composed {
        disk.last_composed_save = Some(now);
    }
}

type SaveSlot = Mutex<Option<std::thread::JoinHandle<()>>>;

/// Keep the active writer reachable after the app drops its resources.
static SAVE: Mutex<Option<Arc<SaveSlot>>> = Mutex::new(None);

/// The longest the exit waits for a save under way [our choice: the driver cache's contents
/// are capped at `MAX_DRIVER_BYTES`; a save that has not ended by then is lost, which costs
/// only the next run's compiles, as every file is written through `write_replacing`].
pub const SAVE_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Wait, at most [`SAVE_LIMIT`], for a save thread still running at exit (#8480): it makes
/// a driver call (`get_data`) and writes the cache files, so it is waited for before the
/// device-polling thread and Streamline stop and the process ends (`main` after `App::run`,
/// handoff.rs `end_now`). Nothing when no save ran. Running out is logged
/// (exit_wait.rs); the files are then left as they were (`write_replacing` renames a
/// finished temporary file only, so no half-written cache is kept).
pub fn wait_for_save() {
    let slot = SAVE.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
    if let Some(slot) = slot {
        wait_for(&slot, SAVE_LIMIT);
    }
}

fn wait_for(save: &SaveSlot, limit: std::time::Duration) -> bool {
    let mut slot = save.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    slot.take().is_none_or(|t| crate::exit_wait::join_within(t, limit, "the pipeline cache save thread"))
}


/// `DiskCache::driver_saved` once the driver cache passed [`MAX_DRIVER_BYTES`] this run.
const OVER_CAP: u64 = u64::MAX;

/// Write the driver cache's contents unless they are what was written last. Past
/// [`MAX_DRIVER_BYTES`] the file is removed instead, so the next run starts a new cache
/// (this one holds everything it was loaded with, so it would never fit again).
fn save_driver(data: &[u8], file: &Path, saved: &AtomicU64, asked: u32) {
    if data.len() > MAX_DRIVER_BYTES {
        if saved.swap(OVER_CAP, Relaxed) != OVER_CAP {
            match std::fs::remove_file(file) {
                Ok(()) => info!("pipeline cache: {} bytes, more than {MAX_DRIVER_BYTES}: {} removed, the next run starts a new one", data.len(), file.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => warn!("pipeline cache: {} bytes, more than {MAX_DRIVER_BYTES}; {} not removed: {e}", data.len(), file.display()),
            }
        }
        return;
    }
    let hash = bevy::shader::nvf_composed::source_hash(data);
    if saved.load(Relaxed) == hash {
        return;
    }
    let began = Instant::now();
    match write_replacing(file, &driver_file(data, hash)) {
        Ok(()) => {
            saved.store(hash, Relaxed);
            info!("pipeline cache: saved {} bytes ({asked} pipelines asked) in {:.0} ms to {}", data.len(), began.elapsed().as_secs_f64() * 1000.0, file.display());
        }
        Err(e) => warn!("pipeline cache: not saved to {}: {e}", file.display()),
    }
}

/// Write the pipeline list, with what was asked since the last loading screen came down.
fn save_list(
    list: &PipelineManifest,
    file: &Path,
    at_screen_end: Option<bevy::render::render_resource::ManifestStats>,
) {
    let began = Instant::now();
    let bytes = list.to_bytes();
    let pipelines = bytes.iter().filter(|b| **b == b'\n').count().saturating_sub(3);
    let now = list.stats();
    let after = at_screen_end.map_or(String::new(), |s| {
        format!(
            "; {} pipelines asked after the screen came down, {} of them taken from the list",
            now.asked.saturating_sub(s.asked),
            now.served.saturating_sub(s.served)
        )
    });
    match write_replacing(file, &bytes) {
        Ok(()) => info!(
            "pipeline list: saved {pipelines} ({} bytes) in {:.0} ms to {}{after}",
            bytes.len(),
            began.elapsed().as_secs_f64() * 1000.0,
            file.display()
        ),
        Err(e) => warn!("pipeline list: not saved to {}: {e}", file.display()),
    }
}

/// Write `data` to a temporary file beside `file`, then rename it over `file`. The temporary
/// name carries this process's id and a count, so two instances (or two saves) on one home
/// never write the same temporary file.
fn write_replacing(file: &Path, data: &[u8]) -> std::io::Result<()> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let _inside = nvf_play::waits::PIPELINE_CACHE_FILE.enter();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension(format!("bin.{}-{}.tmp", std::process::id(), COUNT.fetch_add(1, Relaxed)));
    let written = std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    /// #8480: the exit waits for a save still running, and no longer than its limit.
    #[test]
    fn a_shipped_list_is_taken_once_and_only_from_this_build() {
        let root = std::env::temp_dir().join(format!("nvf-shipped-list-{}", std::process::id()));
        let (dir, shipped) = (root.join("cache"), root.join("shipped"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&shipped).unwrap();
        std::fs::write(shipped.join(LIST_FILE), "list").unwrap();
        std::fs::write(shipped.join(COMPOSED_FILE), "composed").unwrap();
        let all = Kept { composed: true, driver: true, list: true };
        assert!(take_shipped(&dir, &shipped, "1", all).is_empty(), "no stamp");
        std::fs::write(shipped.join(STAMP_FILE), "2\n").unwrap();
        assert!(take_shipped(&dir, &shipped, "1", all).is_empty(), "another build's");
        // The player's own file is never replaced.
        std::fs::write(dir.join(LIST_FILE), "own").unwrap();
        assert_eq!(take_shipped(&dir, &shipped, "2", all), [COMPOSED_FILE]);
        assert_eq!(std::fs::read_to_string(dir.join(LIST_FILE)).unwrap(), "own");
        std::fs::remove_file(dir.join(LIST_FILE)).unwrap();
        assert!(take_shipped(&dir, &shipped, "2", Kept { list: false, ..all }).is_empty());
        assert_eq!(take_shipped(&dir, &shipped, "2", all), [LIST_FILE]);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "no part left");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_exit_waits_for_a_running_save_within_a_limit() {
        use std::sync::{mpsc, Mutex};
        use std::time::Duration;
        let none = Mutex::new(None);
        assert!(super::wait_for(&none, Duration::ZERO), "no save ran: nothing to wait for");

        let ending = Mutex::new(Some(std::thread::spawn(|| std::thread::sleep(Duration::from_millis(5)))));
        assert!(super::wait_for(&ending, Duration::from_secs(10)));
        assert!(ending.lock().unwrap().is_none(), "waited for once");

        let (release, held) = mpsc::channel::<()>();
        let stuck = Mutex::new(Some(std::thread::spawn(move || {
            let _ = held.recv();
        })));
        let began = Instant::now();
        assert!(!super::wait_for(&stuck, Duration::from_millis(30)));
        assert!(began.elapsed() < Duration::from_secs(5), "{:?}", began.elapsed());
        drop(release);
    }

    fn wait_for_startup_reads(app: &App) {
        let give_up = Instant::now() + std::time::Duration::from_secs(5);
        while !PipelineDiskCachePlugin::default().ready(app) {
            assert!(Instant::now() < give_up, "startup cache worker timed out");
            std::thread::yield_now();
        }
    }

    #[test]
    fn startup_cache_worker_checks_the_driver_trailer() {
        use bevy::tasks::{block_on, TaskPool};
        IoTaskPool::get_or_init(TaskPool::new);
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-startup-read-test-{}", std::process::id()));
        let body = b"verified driver bytes";
        let trailer = driver_file(body, bevy::shader::nvf_composed::source_hash(body));
        write_replacing(&dir.join("gpu.bin"), &trailer).unwrap();
        let caches = block_on(start_cache_reads(dir.clone(), true, Some("gpu".into())));
        assert_eq!(caches.driver.unwrap().data.as_deref(), Some(b"verified driver bytes".as_slice()));
        assert!(caches.composed.unwrap().0.is_empty());

        write_replacing(&dir.join("gpu.bin"), b"truncated").unwrap();
        let caches = block_on(start_cache_reads(dir.clone(), false, Some("gpu".into())));
        assert!(caches.driver.unwrap().data.is_none());
        assert!(caches.composed.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn startup_plugin_installs_cache_hits_and_corrupt_fallback_before_pipeline_requests() {
        use bevy::render::render_resource::ComputePipelineDescriptor;
        use bevy::tasks::{block_on, TaskPool};

        IoTaskPool::get_or_init(TaskPool::new);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: default(),
            display: None,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions { enable: true, ..default() },
                ..default()
            },
        });
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
        let (device, _) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let device = RenderDevice::from(device);
        let dir = std::env::temp_dir().join(format!("nvf-cache-plugin-test-{}", std::process::id()));
        let store = ComposedStore::default();
        store.put("fixture".into(), "@compute @workgroup_size(1) fn main() {}".into(), default());
        let body = store.to_bytes();

        for corrupt in [false, true] {
            let mut bytes = driver_file(&body, bevy::shader::nvf_composed::source_hash(&body));
            if corrupt {
                bytes[0] ^= 1;
            }
            write_replacing(&dir.join(COMPOSED_FILE), &bytes).unwrap();
            let mut app = App::new();
            let mut render = bevy::app::SubApp::new();
            render.insert_resource(PipelineCache::new(device.clone(), true));
            app.insert_sub_app(RenderApp, render);
            app.insert_resource(StartupCache {
                kept: Kept { composed: true, driver: false, list: false },
                dir: dir.clone(),
                reads: Mutex::default(),
            });

            wait_for_startup_reads(&app);
            PipelineDiskCachePlugin::default().finish(&mut app);
            assert!(!app.world().contains_resource::<StartupCache>());
            let composed = &app.world().resource::<DiskCache>().composed.as_ref().unwrap().0;
            assert_eq!(composed.len(), usize::from(!corrupt));
            assert_eq!(Arc::strong_count(composed), 2, "the render pipeline cache retained the startup store");

            let render = app.sub_app_mut(RenderApp);
            let cache = render.world().resource::<PipelineCache>();
            let pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor::default());
            assert!(matches!(cache.get_compute_pipeline_state(pipeline), bevy::render::render_resource::CachedPipelineState::Queued));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn startup_plugin_installs_driver_cache_and_corrupt_fallback_before_pipeline_requests() {
        use bevy::render::renderer::RenderAdapterInfo;
        use bevy::render::render_resource::{CachedPipelineState, ComputePipelineDescriptor};
        use bevy::tasks::{block_on, TaskPool};

        IoTaskPool::get_or_init(TaskPool::new);
        let check_vulkan = std::env::var_os("NVF_TEST_VULKAN_PIPELINE_CACHE").is_some();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: if check_vulkan { wgpu::Backends::VULKAN } else { wgpu::Backends::NOOP },
            flags: wgpu::InstanceFlags::default(),
            memory_budget_thresholds: default(),
            display: None,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions { enable: !check_vulkan, ..default() },
                ..default()
            },
        });
        let adapter = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).unwrap();
        let (device, _) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: wgpu::Features::PIPELINE_CACHE,
            ..default()
        })).unwrap();
        let mut info = adapter.get_info();
        let body = if check_vulkan {
            assert_eq!(info.backend, wgpu::Backend::Vulkan);
            // SAFETY: A new cache requests no input bytes.
            let seed = unsafe { device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
                label: None, data: None, fallback: false,
            }) };
            seed.get_data().expect("Vulkan supplies the cache bytes to reload")
        } else {
            // Exercise the Vulkan key on headless CI. The noop backend creates the
            // cache handle; the worker verifies the synthetic bytes.
            info.backend = wgpu::Backend::Vulkan;
            info.vendor = 123;
            info.device = 456;
            b"driver cache fixture".to_vec()
        };
        let key = wgpu::util::pipeline_cache_key(&info).unwrap();
        let adapter_info = RenderAdapterInfo::new(info);
        let device = RenderDevice::from(device);
        let dir = std::env::temp_dir().join(format!("nvf-driver-cache-plugin-test-{}", std::process::id()));
        let file = dir.join(format!("{key}.bin"));

        for corrupt in [false, true] {
            let mut bytes = driver_file(&body, bevy::shader::nvf_composed::source_hash(&body));
            if corrupt {
                bytes[0] ^= 1;
            }
            write_replacing(&file, &bytes).unwrap();
            let mut app = App::new();
            app.insert_resource(device.clone()).insert_resource(adapter_info.clone());
            let mut render = bevy::app::SubApp::new();
            render.insert_resource(device.clone());
            render.insert_resource(PipelineCache::new(device.clone(), true));
            app.insert_sub_app(RenderApp, render);
            app.insert_resource(StartupCache {
                kept: Kept { composed: false, driver: true, list: false },
                dir: dir.clone(),
                reads: Mutex::default(),
            });

            wait_for_startup_reads(&app);
            {
                let startup = app.world().resource::<StartupCache>();
                let reads = startup.reads.lock().unwrap();
                let StartupReads::Ready(LoadedCaches { driver: Some(driver), .. }) = &*reads else {
                    panic!("startup worker must read the adapter's cache file");
                };
                assert_eq!(driver.path, file);
                assert_eq!(driver.data.as_deref(), (!corrupt).then_some(body.as_slice()));
            }
            let validation = device.wgpu_device().push_error_scope(wgpu::ErrorFilter::Validation);
            PipelineDiskCachePlugin::default().finish(&mut app);
            assert!(block_on(validation.pop()).is_none(), "pipeline cache creation must validate");
            assert!(!app.world().contains_resource::<StartupCache>());
            let disk = app.world().resource::<DiskCache>();
            let (installed, installed_file) = disk.driver.as_ref().expect("driver cache installed");
            assert_eq!(installed_file, &file);
            if check_vulkan {
                assert!(installed.get_data().is_some(), "Vulkan cache remains readable");
            }

            let render = app.sub_app(RenderApp);
            let cache = render.world().resource::<PipelineCache>();
            assert_eq!(cache.wgpu_pipeline_cache(), Some(installed));
            let pipeline = cache.queue_compute_pipeline(ComputePipelineDescriptor::default());
            assert!(matches!(cache.get_compute_pipeline_state(pipeline), CachedPipelineState::Queued));

            // A real compute request dirties the manifest even with the noop backend.
            let list = Arc::new(PipelineManifest::new());
            let mut cache = PipelineCache::new(device.clone(), true);
            cache.set_pipeline_manifest(Some(list.clone()));
            let descriptor = ComputePipelineDescriptor::default();
            cache.set_shader(descriptor.shader.id(), Shader::from_wgsl("@compute @workgroup_size(1) fn main() {}", "exit.wgsl"));
            let _ = cache.queue_compute_pipeline(descriptor);
            cache.process_queue();
            assert!(list.changed());
            // Simulate an exit while the startup reader still owns the previous file.
            assert!(!list.loaded());
            let path = dir.join(LIST_FILE);
            std::fs::write(&path, b"previous manifest").unwrap();
            app.world_mut().resource_mut::<DiskCache>().list = Some((list.clone(), path.clone()));
            app.world_mut().write_message(AppExit::Success);
            app.world_mut().write_message(AppExit::Success);
            app.world_mut().run_schedule(Last);
            assert_eq!(std::fs::read(&path).unwrap(), b"previous manifest");
            assert!(list.changed());

            list.load(&[]);
            app.world_mut().run_schedule(Last);
            assert_eq!(std::fs::read(&path).unwrap(), b"previous manifest", "both exits were consumed");
            outside_pipelines_made();
            app.world_mut().write_message(AppExit::Success);
            app.world_mut().run_schedule(Last);
            assert_eq!(PipelineManifest::new().load(&std::fs::read(dir.join(LIST_FILE)).unwrap()), 1);
            std::fs::remove_file(dir.join(LIST_FILE)).unwrap();
            if check_vulkan {
                assert!(read_driver(file.clone()).data.is_some());
            }
        }
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    use super::*;

    #[test]
    fn an_unattended_run_keeps_one_only_in_its_own_home() {
        assert!(keeps_cache(false, false), "the player's own runs keep one");
        assert!(keeps_cache(false, true));
        assert!(keeps_cache(true, true), "a test run with its own NVFOREVER_HOME");
        assert!(!keeps_cache(true, false), "a smoke run in no home of its own: none, as its INI");
    }

    #[test]
    fn the_switches_keep_all_some_or_none() {
        let k = |composed, driver, list| Kept { composed, driver, list };
        assert_eq!(Kept::parse(None, None), k(true, true, true));
        assert_eq!(Kept::parse(Some("0"), None), k(false, false, false));
        assert!(Kept::parse(Some("0"), None).none(), "NVF_PIPELINE_CACHE=0: all off");
        assert_eq!(Kept::parse(Some("composed"), None), k(true, false, true));
        assert_eq!(Kept::parse(Some("driver"), None), k(false, true, true));
        assert_eq!(Kept::parse(None, Some("0")), k(true, true, false), "the list alone off");
        assert_eq!(Kept::parse(Some("driver"), Some("0")), k(false, true, false));
    }

    #[test]
    fn a_saved_list_is_read_back_by_the_next_run() {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-list-test-{}", std::process::id()));
        let file = dir.join(LIST_FILE);
        let list = PipelineManifest::new();
        list.load(&[]);
        save_list(&list, &file, None);
        let next = PipelineManifest::new();
        assert_eq!(next.load(&std::fs::read(&file).unwrap()), 0, "nothing asked: an empty list");
        assert!(next.loaded());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn local_commit_changes_invalidate_even_same_version_recipes() {
        let dir = scratch("local-stamp");
        let old = build_stamp(None, Some("1234567"));
        let new = build_stamp(None, Some("abcdef0"));
        assert_eq!(build_stamp(Some("1234567"), Some("abcdef0")), old);
        assert_eq!(build_stamp(None, None), nvf_build::describe());
        left_by(&dir, &old);
        assert_eq!(prepare_dir(&dir, &new, false), (Found::OtherBuild(Some(old)), 3, 0));
        assert_eq!(std::fs::read_to_string(dir.join(STAMP_FILE)).unwrap(), new);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn exit_waits_for_the_writer_and_saves_even_a_single_new_composition() {
        let dir = scratch("exit");
        let file = dir.join(COMPOSED_FILE);
        let store = Arc::new(ComposedStore::from_bytes(&[]));
        let list = Arc::new(PipelineManifest::new());
        list.load(&[]);
        let mut app = App::new();
        app.init_resource::<PipelineGate>().insert_resource(DiskCache {
            composed: Some((store.clone(), file.clone())),
            list: Some((list, dir.join(LIST_FILE))),
            last_save: Some(Instant::now()),
            last_composed_save: Some(Instant::now()),
            writer: Arc::new(Mutex::new(Some(std::thread::spawn(move || {
                store.put("k".into(), "fn main() {}".into(), vec![("m".into(), Some(1))]);
            })))),
            ..default()
        }).add_systems(Last, save_when_quiet);
        app.update();
        assert!(!file.exists());
        app.world_mut().write_message(AppExit::Success);
        app.update();
        assert_eq!(read_composed(file.clone()).0.len(), 1);
        assert!(!dir.join(LIST_FILE).exists());
        std::fs::remove_file(&file).unwrap();
        app.world_mut().write_message(AppExit::Success);
        app.update();
        assert!(!file.exists());
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn unattended_exit_leaves_dirty_compositions_alone() {
        let dir = scratch("unattended");
        let store = Arc::new(ComposedStore::default());
        store.put("fixture".into(), "fn main() {}".into(), default());
        let mut app = App::new();
        app.insert_resource(DiskCache {
            unattended: true,
            composed: Some((store.clone(), dir.join(COMPOSED_FILE))),
            ..default()
        }).add_systems(Last, save_when_quiet);
        app.world_mut().write_message(AppExit::Success);
        app.update();
        assert!(store.changed());
        assert!(!dir.exists());
    }

    #[test]
    fn saves_after_new_pipelines_once_quiet_and_not_too_often() {
        assert!(due(10, 0, Some(QUIET_SECS), None), "the first save, once quiet");
        assert!(!due(10, 0, Some(QUIET_SECS - 0.1), None), "not while pipelines just finished");
        assert!(!due(10, 0, None, None), "not while any is busy");
        assert!(!due(10, 10, Some(60.0), Some(60.0)), "nothing new asked for");
        assert!(!due(11, 10, Some(60.0), Some(MIN_GAP_SECS - 1.0)), "too soon after the last");
        assert!(due(11, 10, Some(QUIET_SECS), Some(MIN_GAP_SECS)));
    }

    #[test]
    fn the_mark_of_the_run_that_hands_over_is_no_crash_and_a_run_removes_only_its_own() {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-cache-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (mark, me) = (dir.join(WARMING_FILE), std::process::id());
        let old = me + 1;
        // No mark yet.
        assert!(!drop_old_runs_mark(&dir, Some(old)));
        prepare_dir(&dir, "0.10.2", false);
        std::fs::write(dir.join(LIST_FILE), b"list").unwrap();
        // The old run is still building while it hands over: the cache stays.
        std::fs::write(&mark, old.to_string()).unwrap();
        assert!(drop_old_runs_mark(&dir, Some(old)));
        assert_eq!(prepare_dir(&dir, "0.10.2", false), (Found::Kept, 0, 0));
        assert!(dir.join(LIST_FILE).is_file());
        // The old run ends after this one wrote its mark: it stays until this one removes it.
        remove_own_mark(&mark, old);
        assert_eq!(mark_owner(&mark), Some(me));
        remove_own_mark(&mark, me);
        assert!(!mark.exists());
        // Another run's mark, no hand-over, or a mark without an id: a crash, as before.
        for (text, old_run) in [((old + 1).to_string(), Some(old)), (old.to_string(), None), (String::new(), None), (String::new(), Some(old))] {
            std::fs::write(dir.join(LIST_FILE), b"list").unwrap();
            std::fs::write(&mark, &text).unwrap();
            assert!(!drop_old_runs_mark(&dir, old_run), "{text:?} {old_run:?}");
            assert_eq!(prepare_dir(&dir, "0.10.2", false), (Found::Warming, 1, 0), "{text:?} {old_run:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn another_builds_or_a_crashed_warm_ups_cache_is_emptied_before_it_is_read() {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-cache-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let names = |d: &Path| {
            let mut n: Vec<String> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            n.sort();
            n
        };
        // A new install: nothing to clear; stamped, warm-up marked.
        assert_eq!(prepare_dir(&dir, "0.9.1", false), (Found::Kept, 0, 0));
        assert_eq!(names(&dir), ["build.txt", "warming"]);
        // The run's caches, then its warm-up ends (end_warming).
        std::fs::write(dir.join(LIST_FILE), b"list").unwrap();
        std::fs::write(dir.join("key.bin"), b"driver").unwrap();
        std::fs::remove_file(dir.join(WARMING_FILE)).unwrap();
        // The same build: kept.
        assert_eq!(prepare_dir(&dir, "0.9.1", false), (Found::Kept, 0, 0));
        assert!(dir.join(LIST_FILE).is_file() && dir.join("key.bin").is_file());
        // That run crashed during its warm-up: emptied, whatever the build.
        assert_eq!(prepare_dir(&dir, "0.9.1", false), (Found::Warming, 2, 0));
        assert_eq!(names(&dir), ["build.txt", "warming"]);
        // Another build's cache: emptied, and stamped with this one.
        std::fs::write(dir.join(LIST_FILE), b"list").unwrap();
        std::fs::remove_file(dir.join(WARMING_FILE)).unwrap();
        assert_eq!(prepare_dir(&dir, "0.9.2 abc123", false), (Found::OtherBuild(Some("0.9.1".into())), 1, 0));
        assert_eq!(std::fs::read_to_string(dir.join(STAMP_FILE)).unwrap(), "0.9.2 abc123");
        // A cache from before the stamp (v0.9.0 and earlier): emptied.
        std::fs::remove_file(dir.join(WARMING_FILE)).unwrap();
        std::fs::remove_file(dir.join(STAMP_FILE)).unwrap();
        std::fs::write(dir.join(COMPOSED_FILE), b"composed").unwrap();
        assert_eq!(prepare_dir(&dir, "0.9.2 abc123", false), (Found::OtherBuild(None), 1, 0));
        assert!(!dir.join(COMPOSED_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_list_is_built_at_idle_only_in_the_menus_asked_for() {
        use nvf_play::PlayState::{Dialogue, Loading, Menu, Playing};
        let d = IdleWhere::parse(None);
        assert_eq!(d, IdleWhere::Pause, "the default: main and pause menus");
        assert_eq!(d.menu(false, true, false, Some(Playing)), Some(IdleMenu::Main));
        assert_eq!(d.menu(false, false, true, Some(Playing)), Some(IdleMenu::Pause));
        assert_eq!(d.menu(false, false, false, Some(Menu)), None, "the Pip-Boy only with `menus`");
        assert_eq!(d.menu(false, false, false, Some(Playing)), None, "play");
        assert_eq!(d.menu(false, false, false, Some(Dialogue)), None, "a conversation goes on");
        assert_eq!(d.menu(true, true, false, Some(Loading)), None, "a screen has its own budget");
        let m = IdleWhere::parse(Some("menus"));
        assert_eq!(m.menu(false, false, false, Some(Menu)), Some(IdleMenu::Tile));
        assert_eq!(m.menu(false, false, false, Some(Dialogue)), None);
        let main = IdleWhere::parse(Some("main"));
        assert_eq!(main.menu(false, true, false, None), Some(IdleMenu::Main));
        assert_eq!(main.menu(false, false, true, None), None);
        let off = IdleWhere::parse(Some(" OFF "));
        assert_eq!(off.menu(false, true, false, None), None);
        assert_eq!(IdleWhere::parse(Some("0")), IdleWhere::Nowhere);
        assert_eq!(IdleWhere::parse(Some("what")), IdleWhere::Pause, "not known: the default");
    }

    #[test]
    fn the_list_is_built_at_idle_only_once_input_has_stopped() {
        assert!(idle_build_allowed(Some(IdleMenu::Main), None), "no input yet this run");
        assert!(!idle_build_allowed(Some(IdleMenu::Main), Some(0.0)), "input this frame");
        assert!(!idle_build_allowed(Some(IdleMenu::Pause), Some(IDLE_QUIET_SECS - 0.01)));
        assert!(idle_build_allowed(Some(IdleMenu::Pause), Some(IDLE_QUIET_SECS)));
        assert!(!idle_build_allowed(None, Some(60.0)), "not in an idle menu");
    }

    #[test]
    fn the_list_outlives_a_build_change_on_macos_only() {
        assert!(keeps_list_across_builds(true, None));
        assert!(keeps_list_across_builds(true, Some("1")));
        assert!(!keeps_list_across_builds(true, Some("0")), "the A/B switch");
        assert!(!keeps_list_across_builds(true, Some(" 0 ")));
        assert!(!keeps_list_across_builds(false, None), "elsewhere the #5480 wipe stays whole");
    }

    /// The list stays across a build change with `keep_list` (macOS): the compositions and any
    /// driver cache go, the folder is stamped with the new build; a crashed warm-up still
    /// empties everything, the list too; and the same build keeps all, as before.
    #[test]
    fn with_keep_list_an_update_keeps_the_list_and_drops_the_rest() {
        let dir = scratch("keep-list");
        left_by(&dir, "0.10.0");
        let (found, removed, left) = prepare_dir(&dir, "0.10.1", true);
        assert_eq!((found, removed, left), (Found::OtherBuild(Some("0.10.0".into())), 2, 0), "the compositions and the driver cache");
        assert_eq!(std::fs::read_to_string(dir.join(LIST_FILE)).unwrap(), "list by 0.10.0");
        assert!(!dir.join(COMPOSED_FILE).exists() && !dir.join("wgpu_pipeline_cache_vulkan_1_2.bin").exists());
        assert_eq!(std::fs::read_to_string(dir.join(STAMP_FILE)).unwrap(), "0.10.1", "stamped: nothing was left that should go");
        // Its warm-up ends; the same build's next start keeps all.
        std::fs::write(dir.join(COMPOSED_FILE), "composed by 0.10.1").unwrap();
        warm_up_ends(&dir);
        assert_eq!(prepare_dir(&dir, "0.10.1", true), (Found::Kept, 0, 0));
        assert!(dir.join(LIST_FILE).is_file() && dir.join(COMPOSED_FILE).is_file());
        // That run crashed during its warm-up: everything goes, the kept list too.
        assert_eq!(prepare_dir(&dir, "0.10.1", true), (Found::Warming, 2, 0));
        assert!(!dir.join(LIST_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();

        // A crashed warm-up across a build change: the warm-up wins, the list goes.
        let dir = scratch("keep-list-warming");
        left_by(&dir, "0.10.0");
        std::fs::write(dir.join(WARMING_FILE), "1").unwrap();
        assert_eq!(prepare_dir(&dir, "0.10.1", true), (Found::Warming, 3, 0));
        assert!(!dir.join(LIST_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();

        // A folder from before the stamp: the list is kept there too (the list's own header
        // drops entries of other crate versions, `nvf_manifest.rs` `producer`).
        let dir = scratch("keep-list-unstamped");
        left_by(&dir, "x");
        std::fs::remove_file(dir.join(STAMP_FILE)).unwrap();
        assert_eq!(prepare_dir(&dir, "0.10.1", true), (Found::OtherBuild(None), 2, 0));
        assert!(dir.join(LIST_FILE).is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A disposable cache folder for the two-startup tests (#7549), emptied first.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// A folder as build `build` leaves it after a run whose warm-up ended: stamped, its three
    /// caches written, no warm-up mark.
    fn left_by(dir: &Path, build: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(STAMP_FILE), build).unwrap();
        std::fs::write(dir.join(COMPOSED_FILE), format!("composed by {build}")).unwrap();
        std::fs::write(dir.join(LIST_FILE), format!("list by {build}")).unwrap();
        std::fs::write(dir.join("wgpu_pipeline_cache_vulkan_1_2.bin"), format!("driver by {build}")).unwrap();
    }

    #[test]
    fn a_crashed_warm_ups_gpu_archives_go_and_the_libraries_stay() {
        let dir = scratch("gpu-archives");
        assert_eq!(drop_gpu_archives(&dir), 0, "no folder yet");
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["gpu-k-0001-0-0123.bin", "gpu-other-0001-0-0123.bin", "00ff-0123.metallib"] {
            std::fs::write(dir.join(f), f).unwrap();
        }
        assert_eq!(drop_gpu_archives(&dir), 2);
        assert!(dir.join("00ff-0123.metallib").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The run's warm-up ends (`end_warming`).
    fn warm_up_ends(dir: &Path) {
        std::fs::remove_file(dir.join(WARMING_FILE)).unwrap();
    }

    /// BUG-0252 (#7549): an update's cleanup that could not remove one file (another instance
    /// holding it) leaves it to be read that run, but must try again at the next start of the
    /// same build, also after the warm-up ended normally. Controls: every file removed (the
    /// next start keeps the folder), and the warm-up mark left (the next start empties it).
    #[test]
    fn a_cleanup_that_could_not_remove_a_file_is_tried_again_next_start() {
        let stuck_name = std::ffi::OsString::from(COMPOSED_FILE);
        let stuck = |p: &Path| {
            if p.file_name() == Some(stuck_name.as_os_str()) {
                Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
            } else {
                std::fs::remove_file(p)
            }
        };

        // The failed deletion: 0.9.1's folder, first start of 0.9.2.
        let dir = scratch("retry");
        left_by(&dir, "0.9.1");
        let first = prepare_dir_with(&dir, "0.9.2", false, stuck);
        assert_eq!(first, (Found::OtherBuild(Some("0.9.1".into())), 2, 1), "the list and the driver cache go; the compositions stay");
        // What this start reads: 0.9.1's compositions (their trailer would pass: it proves the
        // body, not the build), no list and no driver cache.
        assert_eq!(std::fs::read_to_string(dir.join(COMPOSED_FILE)).unwrap(), "composed by 0.9.1");
        assert!(!dir.join(LIST_FILE).exists() && !dir.join("wgpu_pipeline_cache_vulkan_1_2.bin").exists());
        // The run writes its list and driver cache, not the compositions (a hit-only run,
        // the lock still held), and its warm-up ends.
        std::fs::write(dir.join(LIST_FILE), "list by 0.9.2").unwrap();
        warm_up_ends(&dir);
        // Second start of 0.9.2, the lock released: the cleanup is tried again.
        let second = prepare_dir(&dir, "0.9.2", false);
        assert_ne!(second.0, Found::Kept, "the file the first start could not remove is not kept");
        assert_eq!(second.2, 0);
        assert!(!dir.join(COMPOSED_FILE).exists(), "0.9.1's compositions are gone");
        assert_eq!(std::fs::read_to_string(dir.join(STAMP_FILE)).unwrap(), "0.9.2", "stamped once the folder is clean");
        // Third start: clean and stamped, so kept.
        std::fs::write(dir.join(COMPOSED_FILE), "composed by 0.9.2").unwrap();
        warm_up_ends(&dir);
        assert_eq!(prepare_dir(&dir, "0.9.2", false), (Found::Kept, 0, 0));
        assert!(dir.join(COMPOSED_FILE).is_file());
        std::fs::remove_dir_all(&dir).unwrap();

        // Control: every file removed. The second start keeps what the first run wrote.
        let dir = scratch("retry-ok");
        left_by(&dir, "0.9.1");
        assert_eq!(prepare_dir(&dir, "0.9.2", false), (Found::OtherBuild(Some("0.9.1".into())), 3, 0));
        std::fs::write(dir.join(LIST_FILE), "list by 0.9.2").unwrap();
        warm_up_ends(&dir);
        assert_eq!(prepare_dir(&dir, "0.9.2", false), (Found::Kept, 0, 0));
        assert_eq!(std::fs::read_to_string(dir.join(LIST_FILE)).unwrap(), "list by 0.9.2");
        std::fs::remove_dir_all(&dir).unwrap();

        // Control: the warm-up mark left (the run ended during it). The second start empties
        // the folder whatever the first could remove.
        let dir = scratch("retry-warming");
        left_by(&dir, "0.9.1");
        assert_eq!(prepare_dir_with(&dir, "0.9.2", false, stuck).2, 1);
        std::fs::write(dir.join(LIST_FILE), "list by 0.9.2").unwrap();
        let second = prepare_dir(&dir, "0.9.2", false);
        assert_eq!(second, (Found::Warming, 2, 0), "the stuck compositions and the run's list");
        assert!(!dir.join(COMPOSED_FILE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// BUG-0291 (#7549), an open question, recorded not decided: a cache hit only bumps its
    /// composition's recency (`ComposedStore::get`, `used`), and nothing saves on that alone.
    /// A hit at 20 s after the run's first save is still unsaved at 70 s unless another
    /// pipeline is asked for. No flush requirement for recency is established [design: an
    /// entry is dropped only after `UNUSED_RUNS` runs without use, so a lost bump costs at
    /// most a recomposition], so this test keeps today's rule; change it with the rule.
    #[test]
    fn a_hit_only_recency_bump_waits_for_another_asked_pipeline() {
        let first = ComposedStore::from_bytes(&[]);
        first.put("k".into(), "fn main() {}".into(), vec![("m".into(), Some(1))]);
        let next = ComposedStore::from_bytes(&first.to_bytes());
        // The run's first save at 5 s (10 pipelines asked) wrote the compositions.
        let _ = next.to_bytes();
        assert!(!next.changed());
        // 20 s: a hit, no new pipeline asked.
        assert!(next.get("k", |p| (p == "m").then_some(1)).is_some());
        assert!(next.changed() && next.pending_new() == 0, "dirty: a recency bump, not a new composition");
        // 70 s, nothing more asked: no save is due, the bump stays unsaved.
        let (saved_asked, quiet_for, since_save) = (10, Some(65.0), Some(65.0));
        assert!(!due(10, saved_asked, quiet_for, since_save));
        assert!(next.changed(), "still dirty at 70 s");
        // 70 s with another pipeline asked: the save runs and takes the compositions along.
        assert!(due(11, saved_asked, quiet_for, since_save));
        assert!(composed_save_due(next.changed(), next.pending_new(), Some(65.0)));
        // 25 s with another asked: a save, but the compositions wait for their own gap.
        assert!(due(11, saved_asked, Some(QUIET_SECS), Some(20.0)));
        assert!(!composed_save_due(next.changed(), next.pending_new(), Some(20.0)));
    }

    /// PERF-0190 (#7549): an unchanged driver cache is fetched (`get_data`, done by the
    /// caller) and hashed, then not written. Within a run the second save writes nothing; the
    /// first save of the next run writes the same contents again, as the hash of what was
    /// written lives only in the run (`DiskCache::driver_saved`). Recorded, not judged:
    /// whether `get_data` gives back the very bytes it was loaded with is not known
    /// [hypothesis], so this keeps today's behaviour until a cache-capable backend measures it.
    #[test]
    fn an_unchanged_driver_save_fetches_but_writes_only_once_a_run() {
        let dir = scratch("fetched-written");
        let file = dir.join("wgpu_pipeline_cache_vulkan_1_2.bin");
        let data = vec![7u8; 4096];
        // A write leaves the trailed file; a skipped one leaves the sentinel put in its place.
        let written = |f: &Path| {
            let w = std::fs::read(f).unwrap() != b"sentinel";
            std::fs::write(f, b"sentinel").unwrap();
            w
        };
        let run_one = AtomicU64::new(0);
        save_driver(&data, &file, &run_one, 10);
        assert!(written(&file), "run one, first save: 4096 bytes fetched, written");
        save_driver(&data, &file, &run_one, 11);
        assert!(!written(&file), "run one, unchanged: 4096 bytes fetched and hashed, none written");
        let run_two = AtomicU64::new(0);
        save_driver(&data, &file, &run_two, 10);
        assert!(written(&file), "run two, first save: the same contents written again");
        save_driver(&data, &file, &run_two, 11);
        assert!(!written(&file));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_save_replaces_the_file_whole() {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-cache-test-{}", std::process::id()));
        let file = dir.join("pipelines").join("key.bin");
        write_replacing(&file, b"first").unwrap();
        write_replacing(&file, b"second").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"second");
        let left: Vec<_> = std::fs::read_dir(file.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["key.bin"], "no temporary file left");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_driver_cache_is_read_back_only_when_its_body_matches_its_hash() {
        let body = b"vk pipeline cache body".as_slice();
        let file = driver_file(body, bevy::shader::nvf_composed::source_hash(body));
        assert_eq!(driver_body(&file), Ok(body));
        let mut damaged = file.clone();
        damaged[3] ^= 1;
        assert!(driver_body(&damaged).is_err(), "a body damaged at the same length is not used");
        assert!(driver_body(body).is_err(), "a file without the trailer (an older build's) is not used");
        assert!(driver_body(b"short").is_err());
    }

    #[test]
    fn a_driver_cache_past_the_cap_is_removed_so_the_next_run_starts_a_new_one() {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-cache-cap-{}", std::process::id()));
        let file = dir.join("key.bin");
        let saved = AtomicU64::new(0);
        save_driver(b"data", &file, &saved, 1);
        assert!(file.exists());
        save_driver(&vec![0; MAX_DRIVER_BYTES + 1], &file, &saved, 2);
        assert!(!file.exists(), "over the cap: removed, not left to be read and grow again");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unchanged_driver_cache_is_not_written_again() {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-cache-same-{}", std::process::id()));
        let file = dir.join("key.bin");
        let saved = AtomicU64::new(0);
        save_driver(b"data", &file, &saved, 1);
        std::fs::remove_file(&file).unwrap();
        save_driver(b"data", &file, &saved, 2);
        assert!(!file.exists(), "the same contents are not written again");
        save_driver(b"more", &file, &saved, 3);
        assert_eq!(driver_body(&std::fs::read(&file).unwrap()), Ok(b"more".as_slice()), "written with its trailer");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_damaged_composed_file_gives_an_empty_store() {
        let store = ComposedStore::from_bytes(&[]);
        store.put("k".into(), "fn main() {}".into(), vec![("m".into(), Some(1))]);
        let body = store.to_bytes();
        let file = driver_file(&body, bevy::shader::nvf_composed::source_hash(&body));
        assert_eq!(ComposedStore::from_bytes(trailed_body(&file).unwrap()).len(), 1);
        let mut damaged = file.clone();
        let at = damaged.len() - TRAILER_LEN - 3; // inside the body, its length unchanged
        damaged[at] ^= 0x20;
        assert!(trailed_body(&damaged).is_err(), "a composition damaged at the same length is not used");
        assert!(trailed_body(&body).is_err(), "an older build's file without the trailer is not used");
    }

    #[test]
    fn only_old_temporary_files_of_other_processes_are_removed() {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-cache-tmp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ours = dir.join("key.bin.1-0.tmp");
        let other = dir.join("key.bin.2-5.tmp");
        let foreign = dir.join("notes.tmp");
        for f in [&ours, &other, &foreign, &dir.join("key.bin")] {
            std::fs::write(f, b"x").unwrap();
        }
        let now = std::time::SystemTime::now();
        assert!(stale_temp_files(&dir, 1, now).is_empty(), "written just now: a save may be under way");
        let later = now + std::time::Duration::from_secs(STALE_TEMP_SECS + 60);
        assert_eq!(stale_temp_files(&dir, 1, later), [other], "not this process's own, nor files not ours");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_other_gpus_driver_caches_unused_for_long_are_removed() {
        let dir = std::env::temp_dir().join(format!("nvf-pipeline-cache-stale-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ours = dir.join("wgpu_pipeline_cache_vulkan_1_2.bin");
        let other = dir.join("wgpu_pipeline_cache_vulkan_3_4.bin");
        for f in [&ours, &other, &dir.join(LIST_FILE), &dir.join(COMPOSED_FILE)] {
            std::fs::write(f, b"x").unwrap();
        }
        let now = std::time::SystemTime::now();
        assert!(stale_driver_files(&dir, &ours, now).is_empty(), "written just now: kept");
        let later = now + std::time::Duration::from_secs(STALE_DAYS * 86_400 + 60);
        assert_eq!(stale_driver_files(&dir, &ours, later), [other], "not ours, nor the list or the compositions");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_composed_files_wesl_is_the_one_in_cargo_lock() {
        // The composed shaders' file names the wesl it was composed with, so that another
        // wesl's compositions are not used; bevy_shader writes the version by hand.
        let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock")).unwrap();
        let version = lock
            .split("[[package]]")
            .find(|p| p.lines().any(|l| l == "name = \"wesl\""))
            .and_then(|p| p.lines().find_map(|l| l.strip_prefix("version = \"")))
            .and_then(|v| v.strip_suffix('"'))
            .expect("wesl in Cargo.lock");
        assert_eq!(bevy::shader::nvf_composed::WESL_VERSION, version);
    }

    #[test]
    fn composed_store_pending_new_distinguishes_puts_from_hit_touches_and_throttles_rewrites() {
        let store = ComposedStore::from_bytes(&[]);
        assert_eq!(store.pending_new(), 0);
        store.put("k1".into(), "fn main() {}".into(), vec![("m".into(), Some(1))]);
        assert_eq!(store.pending_new(), 1);
        assert!(store.changed());

        let bytes = store.to_bytes();
        assert_eq!(store.pending_new(), 0);
        assert!(!store.changed());

        // Reload in the next run: a cache hit bumps `used` and sets `changed`, but not `pending_new`.
        let next = ComposedStore::from_bytes(&bytes);
        let got = next.get("k1", |p| (p == "m").then_some(1));
        assert_eq!(got.map(|(w, _)| w).as_deref(), Some("fn main() {}"));
        assert!(next.changed());
        assert_eq!(next.pending_new(), 0);

        // First save in a run proceeds; subsequent hit-only saves wait for COMPOSED_MIN_GAP_SECS
        // unless COMPOSED_NEW_BATCH new compositions arrive.
        assert!(!composed_save_due(false, COMPOSED_NEW_BATCH, Some(COMPOSED_MIN_GAP_SECS)));
        assert!(composed_save_due(true, 0, None));
        assert!(!composed_save_due(true, 0, Some(10.0)));
        assert!(!composed_save_due(true, COMPOSED_NEW_BATCH - 1, Some(10.0)));
        assert!(composed_save_due(true, 0, Some(COMPOSED_MIN_GAP_SECS)));
        assert!(composed_save_due(true, COMPOSED_NEW_BATCH, Some(10.0)));
    }
}
