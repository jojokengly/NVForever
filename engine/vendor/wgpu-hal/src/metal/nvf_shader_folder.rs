//! NVForever (macOS): compiled shaders kept in the game's own folders.
//!
//! Making a pipeline on Metal has two slow parts: compiling the generated MSL into a library
//! (about 70% of a cold create), and compiling that library's functions for this GPU (the
//! rest). macOS caches both, but a program that is not an app of its own shares one cache with
//! every other such program, and that cache recycles its files, so the game's are lost between
//! sessions. After an idea and a first version by AustinGoodnight
//! (github.com/AustinGoodnight/NVForever, 0beb24a40).
//!
//! - **Libraries** (`<source hash>-<file hash>.metallib`): looked up by the MSL source and language version, first
//!   in `NVF_METAL_SHADERS_SHIPPED` (read only: a set delivered beside the game, so a player
//!   needs no compiler), then in `NVF_METAL_SHADERS` (this player's own). They hold Apple's
//!   GPU-independent code, so one set should serve every Mac [hypothesis: only an M5 Pro
//!   tried]. One in neither is compiled from source
//!   as before and, when Apple's offline compiler is installed, also made on a worker thread
//!   for the next launch. Metal has no public way to save a library compiled at run time.
//! - **Archives** (`gpu-<key>-<run>-<n>-<file hash>.bin`): the GPU code of the pipelines this player made,
//!   in `NVF_METAL_SHADERS`, for one GPU and macOS version. New pipelines are added on the
//!   worker, never on the thread that asked. Code archived from a library compiled at run time
//!   is not found for the same library made offline [observed 2026-12-30: 0 of 26], so once the
//!   offline one exists the worker archives the pipeline with that one's functions.
//!
//! A file's name carries a hash of its contents, checked before Metal gets it: a damaged archive
//! does not fail, it hangs the driver [observed 2026-12-30, macOS 27.3.1, M5 Pro: 5,000 bytes
//! overwritten in one, and the next pipeline create did not return in 3 minutes].
//!
//! What the folder no longer needs goes as it is opened ([`unneeded`]): archives for another
//! macOS version or GPU, the libraries used longest ago past [`MAX_LIBRARY_BYTES`], and what a
//! run that ended midway left. After a run that ended while pipelines were being built
//! nvforever removes the archives before this opens them (`pipeline_disk_cache.rs`).
//!
//! Nothing here can fail a pipeline: every miss or error falls back to the usual path.

use alloc::{
    borrow::ToOwned as _,
    format,
    string::{String, ToString as _},
    vec::Vec,
};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    process::Command,
    sync::{mpsc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

use objc2::{
    rc::{autoreleasepool, Retained},
    runtime::ProtocolObject,
};
use objc2_foundation::{NSArray, NSProcessInfo, NSString, NSURL};
use objc2_metal::{
    MTLBinaryArchive, MTLBinaryArchiveDescriptor, MTLComputePipelineDescriptor, MTLDevice,
    MTLFunction, MTLLanguageVersion, MTLLibrary, MTLRenderPipelineDescriptor,
};

type Archive = Retained<ProtocolObject<dyn MTLBinaryArchive>>;
type Device = Retained<ProtocolObject<dyn MTLDevice>>;

/// The most archive files opened; the smallest beyond it are removed (a first launch's holds
/// hundreds of pipelines, one written later in play a few).
const MAX_ARCHIVES: usize = 48;
/// This player's own libraries are kept up to this size, the ones used last [design: a full
/// set is about 20 MB (364 libraries, 2026-12-30), so some six updates that change every
/// shader fit]. By size and not by age, so that a player who was away for months keeps theirs.
const MAX_LIBRARY_BYTES: u64 = 128 << 20;
/// A library's file is dated at its use, at most this often: the date is its last use.
const DATE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// An unfinished file not written for this long is left by a run that ended; a younger one
/// may be another running game's.
const UNFINISHED_AFTER: Duration = Duration::from_secs(10 * 60);
/// The worker starts once no shader was asked for this long, so it does not compete with a
/// loading screen's compiles for the processor and Apple's compiler service [observed
/// 2026-12-30, a cold start: 42 s with it working at once, 30 s without].
const QUIET: Duration = Duration::from_secs(3);
/// It does not wait longer than this for a quiet moment.
const LONGEST_WAIT: Duration = Duration::from_secs(90);
/// While there is work left an archive is written this often, so a short session keeps what
/// it made.
const SAVE_EVERY: Duration = Duration::from_secs(30);
/// With no work left, fewer new pipelines than this wait for [`FEW_WAIT`], so play does not
/// write a file for each one or two it meets.
const FEW: u32 = 20;
const FEW_WAIT: Duration = Duration::from_secs(120);

/// A Metal object moved to, or read from, another thread. Metal devices and archives opened
/// for lookups may be used from any thread; a descriptor is handed over after its last change.
struct Shared<T>(T);
// SAFETY: see the type's comment: no value is changed by two threads.
unsafe impl<T> Send for Shared<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Shared<T> {}

enum Made {
    Render(Retained<MTLRenderPipelineDescriptor>),
    Compute(Retained<MTLComputePipelineDescriptor>),
}

enum Job {
    Library { key: String, std: String, min_os: &'static str, source: String },
    Pipeline(Shared<Made>),
}

struct Folder {
    /// The libraries found at the start, by source hash.
    shipped: HashMap<String, PathBuf>,
    own: HashMap<String, PathBuf>,
    jobs: Option<Mutex<mpsc::Sender<Job>>>,
    queued: Mutex<HashSet<String>>,
    /// The device the archives are for, and the archives earlier runs wrote.
    device_id: u64,
    archives: Option<Shared<Retained<NSArray<ProtocolObject<dyn MTLBinaryArchive>>>>>,
    counts: Counts,
}

#[derive(Default)]
struct Counts {
    shipped: AtomicU32,
    own: AtomicU32,
    source: AtomicU32,
    archive_hits: AtomicU32,
    archive_misses: AtomicU32,
}

fn hash(parts: &[&str]) -> String {
    let fnv = |seed: u64| {
        parts
            .iter()
            .flat_map(|p| p.bytes().chain(core::iter::once(b'\n')))
            .fold(seed, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
    };
    format!("{:016x}{:016x}", fnv(0xcbf2_9ce4_8422_2325), fnv(0x6c62_272e_07bb_0142))
}

/// A file's contents as in its name. Eight bytes at a time: archives reach tens of megabytes.
fn file_hash(bytes: &[u8]) -> String {
    let mut h = 0xcbf2_9ce4_8422_2325_u64 ^ bytes.len() as u64;
    let mut chunks = bytes.chunks_exact(8);
    for c in &mut chunks {
        let word = u64::from_le_bytes(c.try_into().unwrap());
        h = (h ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    }
    for &b in chunks.remainder() {
        h = (h ^ u64::from(b)).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    }
    format!("{:016x}", h ^ (h >> 32))
}

/// Whether a file still is what was written: the hash ending its name is its contents'.
fn whole(path: &Path) -> bool {
    let named = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.rsplit_once('-'));
    let whole = named.is_some_and(|(_, h)| std::fs::read(path).is_ok_and(|b| file_hash(&b) == h));
    if !whole {
        log::warn!(target: "nvf_metal_shaders", "metal shaders: {} is damaged, not used", path.display());
    }
    whole
}

/// Give a finished file its name, with its contents' hash: `<stem>-<hash>.<extension>`.
fn name_whole(part: &Path, stem: &str, extension: &str) -> std::io::Result<PathBuf> {
    let path = part.with_file_name(format!("{stem}-{}.{extension}", file_hash(&std::fs::read(part)?)));
    std::fs::rename(part, &path)?;
    Ok(path)
}

/// The libraries in a folder by their source's hash.
fn libraries(dir: &Path) -> HashMap<String, PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else { return HashMap::new() };
    read.flatten()
        .filter_map(|e| {
            let path = e.path();
            let (key, _) = path.file_name()?.to_str()?.strip_suffix(".metallib")?.split_once('-')?;
            Some((key.to_owned(), path.clone()))
        })
        .collect()
}

/// The offline compiler's `-std` for a language version, and the first macOS that has it.
fn std_flag(version: MTLLanguageVersion) -> Option<(String, &'static str)> {
    let (major, minor) = (version.0 >> 16, version.0 & 0xffff);
    let min_os = match (major, minor) {
        (3, 0) => "13.0",
        (3, 1) => "14.0",
        (3, 2) => "15.0",
        (4, 0) => "26.0",
        _ => return None,
    };
    Some((format!("metal{major}.{minor}"), min_os))
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn folder(device: &ProtocolObject<dyn MTLDevice>) -> Option<&'static Folder> {
    static FOLDER: OnceLock<Option<Folder>> = OnceLock::new();
    FOLDER.get_or_init(|| open(device)).as_ref()
}

fn open(device: &ProtocolObject<dyn MTLDevice>) -> Option<Folder> {
    let shipped = env_dir("NVF_METAL_SHADERS_SHIPPED").filter(|d| d.is_dir());
    let own = env_dir("NVF_METAL_SHADERS").filter(|d| std::fs::create_dir_all(d).is_ok());
    if shipped.is_none() && own.is_none() {
        return None;
    }
    let archive_key = &hash(&[
        &NSProcessInfo::processInfo().operatingSystemVersionString().to_string(),
        &device.name().to_string(),
    ])[..16];
    let mut archives = None;
    let mut jobs = None;
    let mut opened = 0;
    if let Some(dir) = &own {
        clean(dir, &format!("gpu-{archive_key}-"));
        let found = open_archives(device, dir, archive_key);
        opened = found.len();
        if !found.is_empty() {
            let refs: Vec<_> = found.iter().map(|a| &**a).collect();
            archives = Some(Shared(NSArray::from_slice(&refs)));
        }
        let (send, receive) = mpsc::channel();
        let dir = dir.clone();
        let prefix = format!("gpu-{archive_key}-");
        let device: Shared<Device> = Shared(device.retain_device());
        let started = std::thread::Builder::new()
            .name("nvf-metal-shaders".into())
            .spawn(move || work(receive, &dir, &prefix, device))
            .is_ok();
        jobs = started.then(|| Mutex::new(send));
    }
    let shipped = shipped.as_deref().map(libraries).unwrap_or_default();
    let own = own.as_deref().map(libraries).unwrap_or_default();
    log::info!(
        target: "nvf_metal_shaders",
        "metal shaders: {} shipped with the game, {} of this player's own, {opened} archive(s) opened",
        shipped.len(),
        own.len()
    );
    Some(Folder {
        shipped,
        own,
        jobs,
        queued: Mutex::default(),
        device_id: device.registryID(),
        archives,
        counts: Counts::default(),
    })
}

trait RetainDevice {
    fn retain_device(&self) -> Device;
}
impl RetainDevice for ProtocolObject<dyn MTLDevice> {
    fn retain_device(&self) -> Device {
        objc2::Message::retain(self)
    }
}

/// A file of the folder: its name, size and date.
type Entry = (String, u64, SystemTime);

/// Whether a name is one this module gives a library: `<32 hex>-<16 hex>.metallib`.
fn is_library(name: &str) -> bool {
    let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    name.strip_suffix(".metallib")
        .and_then(|s| s.split_once('-'))
        .is_some_and(|(key, file)| hex(key, 32) && hex(file, 16))
}

/// The files the folder no longer needs (module notes); `prefix` begins this GPU's and macOS
/// version's archives. Files with names not from here are left alone.
fn unneeded(files: Vec<Entry>, prefix: &str, now: SystemTime) -> Vec<String> {
    let (mut libraries, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|(f, ..)| is_library(f));
    libraries.sort_by(|a, b| b.2.cmp(&a.2));
    let mut kept = 0;
    let over = libraries.into_iter().filter(|(_, size, _)| {
        kept += size;
        kept > MAX_LIBRARY_BYTES
    });
    let others = others.into_iter().filter(|(f, _, date)| {
        let archive = f.starts_with("gpu-");
        let unfinished = (archive && f.ends_with(".part"))
            || f.ends_with(".tmp.metal")
            || f.ends_with(".tmp.metallib-part");
        (archive && f.ends_with(".bin") && !f.starts_with(prefix))
            || (unfinished && now.duration_since(*date).is_ok_and(|age| age >= UNFINISHED_AFTER))
    });
    over.chain(others).map(|(f, ..)| f).collect()
}

fn clean(dir: &Path, prefix: &str) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let files = read
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((e.file_name().into_string().ok()?, m.len(), m.modified().ok()?))
        })
        .collect();
    let removed = unneeded(files, prefix, SystemTime::now())
        .into_iter()
        .filter(|f| std::fs::remove_file(dir.join(f)).is_ok())
        .count();
    if removed > 0 {
        log::info!(target: "nvf_metal_shaders", "metal shaders: {removed} files no longer needed removed");
    }
}

/// Date a library's file now, unless it was within [`DATE_EVERY`]: [`unneeded`] goes by it.
fn date(path: &Path) {
    let Ok(file) = std::fs::File::open(path) else { return };
    let dated = file.metadata().and_then(|m| m.modified());
    if dated.is_ok_and(|d| d.elapsed().is_ok_and(|age| age >= DATE_EVERY)) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// `gpu-<key>-<run>-<n>-<hash>.bin` as its run (start time, zero-padded) and `n`.
fn archive_name(name: &str, prefix: &str) -> Option<(String, u32)> {
    let (run, n) = name.strip_prefix(prefix)?.strip_suffix(".bin")?.rsplit_once('-')?.0.rsplit_once('-')?;
    Some((run.to_owned(), n.parse().ok()?))
}

/// Of the archive files in a folder, with their sizes: those to open, newest first, and the
/// smallest beyond the cap.
fn keep_archives(files: impl IntoIterator<Item = (String, u64)>, prefix: &str) -> (Vec<String>, Vec<String>) {
    let mut all: Vec<_> = files
        .into_iter()
        .filter_map(|(f, size)| archive_name(&f, prefix).map(|k| (size, k, f)))
        .collect();
    all.sort_by(|a, b| b.cmp(a));
    let drop = all.split_off(all.len().min(MAX_ARCHIVES));
    all.sort_by(|a, b| b.1.cmp(&a.1));
    let names = |v: Vec<(u64, (String, u32), String)>| v.into_iter().map(|(.., f)| f).collect();
    (names(all), names(drop))
}

fn open_archives(device: &ProtocolObject<dyn MTLDevice>, dir: &Path, key: &str) -> Vec<Archive> {
    let files = std::fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .filter_map(|e| Some((e.file_name().into_string().ok()?, e.metadata().ok()?.len())))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let (keep, old) = keep_archives(files, &format!("gpu-{key}-"));
    for file in old {
        let _ = std::fs::remove_file(dir.join(file));
    }
    keep.into_iter()
        .filter_map(|file| {
            let path = dir.join(file);
            if !whole(&path) {
                let _ = std::fs::remove_file(&path);
                return None;
            }
            let descriptor = MTLBinaryArchiveDescriptor::new();
            descriptor.setUrl(Some(&*NSURL::from_file_path(&path)?));
            device
                .newBinaryArchiveWithDescriptor_error(&descriptor)
                .inspect_err(|e| {
                    log::warn!(target: "nvf_metal_shaders", "metal shaders: {} not opened, removed ({e:?})", path.display());
                    let _ = std::fs::remove_file(&path);
                })
                .ok()
        })
        .collect()
}

/// A kept library for this source, or `None`: compile it, then tell [`compiled`].
pub(super) fn find(
    device: &ProtocolObject<dyn MTLDevice>,
    source: &str,
    version: MTLLanguageVersion,
) -> Option<Retained<ProtocolObject<dyn MTLLibrary>>> {
    let folder = folder(device)?;
    let (std, _) = std_flag(version)?;
    let key = hash(&[&std, source]);
    for (dir, count, ours) in [
        (&folder.shipped, &folder.counts.shipped, false),
        (&folder.own, &folder.counts.own, true),
    ] {
        let Some(path) = dir.get(&key).filter(|p| p.is_file()) else { continue };
        if !whole(path) {
            if ours {
                let _ = std::fs::remove_file(path);
            }
            continue;
        }
        let Some(url) = NSURL::from_file_path(path) else { continue };
        match device.newLibraryWithURL_error(&url) {
            Ok(library) => {
                count.fetch_add(1, Relaxed);
                if ours {
                    date(path);
                }
                return Some(library);
            }
            Err(e) => {
                log::warn!(target: "nvf_metal_shaders", "metal shaders: {} not loaded ({e:?})", path.display());
                if ours {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }
    None
}

/// A library was compiled from source: have the offline compiler make it for the next launch.
/// The library's label then names its source, for [`mark`].
pub(super) fn compiled(
    device: &ProtocolObject<dyn MTLDevice>,
    library: &ProtocolObject<dyn MTLLibrary>,
    source: &str,
    version: MTLLanguageVersion,
) {
    let Some(folder) = folder(device) else { return };
    folder.counts.source.fetch_add(1, Relaxed);
    let Some((std, min_os)) = std_flag(version) else { return };
    let key = hash(&[&std, source]);
    library.setLabel(Some(&NSString::from_str(&key)));
    if folder.queued.lock().is_ok_and(|mut q| q.insert(key.clone())) {
        send(folder, Job::Library { key, std, min_os, source: source.to_owned() });
    }
}

/// A function of a library compiled at run time carries that library's name, so the worker can
/// take the same function from the library made offline.
pub(super) fn mark(library: &ProtocolObject<dyn MTLLibrary>, function: &ProtocolObject<dyn MTLFunction>) {
    if let Some(key) = library.label() {
        function.setLabel(Some(&key));
    }
}

/// The libraries the worker made this run, by source hash.
type MadeLibraries = HashMap<String, Retained<ProtocolObject<dyn MTLLibrary>>>;

/// The function to archive instead of `function`: the same one from a library made offline.
fn offline(
    function: Option<Retained<ProtocolObject<dyn MTLFunction>>>,
    made: &MadeLibraries,
) -> Option<Retained<ProtocolObject<dyn MTLFunction>>> {
    let function = function?;
    made.get(&function.label()?.to_string())?.newFunctionWithName(&function.name())
}

fn use_offline(pipeline: &Made, made: &MadeLibraries) {
    match pipeline {
        Made::Render(d) => {
            if let Some(f) = offline(d.vertexFunction(), made) {
                d.setVertexFunction(Some(&f));
            }
            if let Some(f) = offline(d.fragmentFunction(), made) {
                d.setFragmentFunction(Some(&f));
            }
        }
        Made::Compute(d) => {
            if let Some(f) = offline(d.computeFunction(), made) {
                d.setComputeFunction(Some(&f));
            }
        }
    }
}

fn send(folder: &Folder, job: Job) {
    if let Some(Ok(jobs)) = folder.jobs.as_ref().map(Mutex::lock) {
        let _ = jobs.send(job);
    }
}

/// Make a pipeline with its GPU code from an earlier run's archive when one has it. `attach`
/// sets the archives on the descriptor, `make` makes it (`true`: only from an archive), and
/// `made` hands the descriptor over for this run's archive when it was not in one.
fn through_archives<P, E>(
    device: &ProtocolObject<dyn MTLDevice>,
    attach: impl Fn(Option<&NSArray<ProtocolObject<dyn MTLBinaryArchive>>>),
    make: impl Fn(bool) -> Result<P, E>,
    made: impl FnOnce() -> Made,
) -> Result<P, E> {
    let Some(folder) = folder(device).filter(|f| f.device_id == device.registryID()) else {
        return make(false);
    };
    if let Some(archives) = &folder.archives {
        attach(Some(&archives.0));
        let found = make(true);
        attach(None);
        if found.is_ok() {
            folder.counts.archive_hits.fetch_add(1, Relaxed);
            return found;
        }
    }
    let built = make(false)?;
    folder.counts.archive_misses.fetch_add(1, Relaxed);
    send(folder, Job::Pipeline(Shared(made())));
    Ok(built)
}

pub(super) fn render<P, E>(
    device: &ProtocolObject<dyn MTLDevice>,
    descriptor: &Retained<MTLRenderPipelineDescriptor>,
    make: impl Fn(bool) -> Result<P, E>,
) -> Result<P, E> {
    let made = || Made::Render(descriptor.clone());
    through_archives(device, |a| descriptor.setBinaryArchives(a), make, made)
}

pub(super) fn compute<P, E>(
    device: &ProtocolObject<dyn MTLDevice>,
    descriptor: &Retained<MTLComputePipelineDescriptor>,
    make: impl Fn(bool) -> Result<P, E>,
) -> Result<P, E> {
    let made = || Made::Compute(descriptor.clone());
    through_archives(device, |a| descriptor.setBinaryArchives(a), make, made)
}

fn work(jobs: mpsc::Receiver<Job>, dir: &Path, prefix: &str, device: Shared<Device>) {
    let device = device.0;
    let run = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let run = format!("{run:016}{:010}", std::process::id());
    // One archive for each save: one written out and then added to is not written out whole
    // again [observed 2026-12-30, macOS 27.3.1: "expecting 'fragment' stage in pipeline no. '222'",
    // then a file with the 2 new pipelines only].
    let new_archive = || {
        device
            .newBinaryArchiveWithDescriptor_error(&MTLBinaryArchiveDescriptor::new())
            .inspect_err(|e| log::warn!(target: "nvf_metal_shaders", "metal shaders: no archive made ({e:?})"))
            .ok()
    };
    let mut archive = new_archive();
    let (mut unsaved, mut saves, mut libraries) = (0_u32, 0_u32, 0_u32);
    let mut compiler = None;
    let mut made_libraries = MadeLibraries::new();
    let mut waiting: VecDeque<Job> = VecDeque::new();
    let mut open = true;
    // When the last job came, when the oldest waiting one did, and the last save.
    let (mut came, mut since, mut saved) = (Instant::now(), Instant::now(), Instant::now());
    while open || !waiting.is_empty() {
        if waiting.is_empty() && unsaved == 0 && libraries == 0 {
            match jobs.recv() {
                Ok(job) => waiting.push_back(job),
                Err(_) => return,
            }
            (came, since) = (Instant::now(), Instant::now());
        }
        loop {
            match jobs.try_recv() {
                Ok(job) => {
                    waiting.push_back(job);
                    came = Instant::now();
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    open = false;
                    break;
                }
            }
        }
        if !waiting.is_empty() && open && came.elapsed() < QUIET && since.elapsed() < LONGEST_WAIT {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let job = waiting.pop_front();
        let due = if job.is_some() {
            saved.elapsed() > SAVE_EVERY
        } else {
            !open || unsaved >= FEW || saved.elapsed() > FEW_WAIT
        };
        if due {
            if let Some(full) = archive.as_ref().filter(|_| unsaved > 0) {
                save(full, dir, &format!("{prefix}{run}-{saves}"), unsaved);
                saves += 1;
                unsaved = 0;
                archive = new_archive();
            }
            saved = Instant::now();
        }
        match job {
            Some(Job::Pipeline(Shared(made))) => {
                let Some(archive) = &archive else { continue };
                // Its libraries were queued before it, so they are made by now.
                autoreleasepool(|_| use_offline(&made, &made_libraries));
                let added = autoreleasepool(|_| match &made {
                    Made::Render(d) => archive.addRenderPipelineFunctionsWithDescriptor_error(d),
                    Made::Compute(d) => archive.addComputePipelineFunctionsWithDescriptor_error(d),
                });
                match added {
                    Ok(()) => unsaved += 1,
                    Err(e) => log::warn!(target: "nvf_metal_shaders", "metal shaders: a pipeline not archived ({e:?})"),
                }
            }
            Some(Job::Library { key, std, min_os, source }) => {
                if !*compiler.get_or_insert_with(has_compiler) {
                    continue;
                }
                if let Some(path) = compile(dir, &key, &std, min_os, &source) {
                    libraries += 1;
                    let library = NSURL::from_file_path(&path)
                        .and_then(|url| device.newLibraryWithURL_error(&url).ok());
                    made_libraries.extend(library.map(|l| (key, l)));
                }
            }
            None => {
                if libraries > 0 {
                    log::info!(target: "nvf_metal_shaders", "metal shaders: {libraries} libraries kept for the next launch");
                    libraries = 0;
                }
                if due {
                    report();
                } else {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }
}

/// An archive to a file of its own.
fn save(archive: &Archive, dir: &Path, stem: &str, added: u32) {
    let began = Instant::now();
    // The final name only once whole, so a crash midway leaves nothing a launch would open.
    let part = dir.join(format!("{stem}.part"));
    let Some(url) = NSURL::from_file_path(&part) else { return };
    let saved = autoreleasepool(|_| archive.serializeToURL_error(&url).map_err(|e| format!("{e:?}")))
        .and_then(|()| name_whole(&part, stem, "bin").map_err(|e| format!("{e}")));
    match saved {
        Ok(path) => log::info!(
            target: "nvf_metal_shaders",
            "metal shaders: archive saved, {added} more pipelines, {} bytes in {:.0} ms",
            std::fs::metadata(path).map_or(0, |m| m.len()),
            began.elapsed().as_secs_f64() * 1000.0
        ),
        Err(e) => log::warn!(target: "nvf_metal_shaders", "metal shaders: archive not saved ({e})"),
    }
}

fn report() {
    // `folder` was opened before the worker got its first job.
    let Some(device) = objc2_metal::MTLCreateSystemDefaultDevice() else { return };
    let Some(folder) = folder(&device) else { return };
    let c = &folder.counts;
    log::info!(
        target: "nvf_metal_shaders",
        "metal shaders: this run so far: libraries {} shipped, {} own, {} compiled from source; pipelines {} from an archive, {} built",
        c.shipped.load(Relaxed),
        c.own.load(Relaxed),
        c.source.load(Relaxed),
        c.archive_hits.load(Relaxed),
        c.archive_misses.load(Relaxed)
    );
}

/// Whether Apple's offline compiler runs: `xcrun -f metal` finds a stub without the toolchain
/// [observed 2026-12-30, Xcode 27.3], so ask it for its version.
///
/// On a Mac without Apple's developer tools `xcrun` is a stub that opens macOS's "install the
/// command line developer tools" window over the game [observed 2026-12-31, macOS 27.3.1,
/// MacBook Neo], so it runs only once `xcode-select -p`, which opens nothing, names a
/// developer folder that is there.
fn has_compiler() -> bool {
    let found = developer_folder(Command::new("/usr/bin/xcode-select").arg("-p"))
        && Command::new("xcrun")
            .args(["-sdk", "macosx", "metal", "--version"])
            .output()
            .is_ok_and(|o| o.status.success());
    if !found {
        log::info!(target: "nvf_metal_shaders", "metal shaders: no offline Metal compiler; new libraries are left to macOS's cache");
    }
    found
}

/// Whether `ask` succeeds and prints a folder that is there.
fn developer_folder(ask: &mut Command) -> bool {
    ask.output().is_ok_and(|o| {
        let path = String::from_utf8_lossy(&o.stdout);
        o.status.success() && !path.trim().is_empty() && Path::new(path.trim()).is_dir()
    })
}

fn compile(dir: &Path, key: &str, std: &str, min_os: &str, source: &str) -> Option<PathBuf> {
    // The process's own names: two games may run on one folder (split screen).
    let pid = std::process::id();
    let text = dir.join(format!("{key}.{pid}.tmp.metal"));
    let made = dir.join(format!("{key}.{pid}.tmp.metallib-part"));
    let compiled = std::fs::write(&text, source).is_ok()
        && Command::new("nice")
            .args(["-n", "10", "xcrun", "-sdk", "macosx", "metal"])
            .arg(format!("-std={std}"))
            .arg(format!("-mmacosx-version-min={min_os}"))
            // As `load_shader_library`'s compile options.
            .args(["-fpreserve-invariance", "-w", "-o"])
            .arg(&made)
            .arg(&text)
            .output()
            .is_ok_and(|o| {
                if !o.status.success() {
                    let text = String::from_utf8_lossy(&o.stderr);
                    let first: Vec<_> = text.lines().take(3).collect();
                    log::warn!(target: "nvf_metal_shaders", "metal shaders: the offline compiler failed: {}", first.join(" | "));
                }
                o.status.success()
            });
    let done = compiled.then(|| name_whole(&made, key, "metallib").ok()).flatten();
    let _ = std::fs::remove_file(&text);
    let _ = std::fs::remove_file(&made);
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_is_named_by_its_source_and_language() {
        let a = hash(&["metal3.2", "x"]);
        assert_eq!(a, hash(&["metal3.2", "x"]));
        assert_ne!(a, hash(&["metal3.1", "x"]));
        assert_ne!(a, hash(&["metal3.2", "y"]));
        assert_ne!(hash(&["ab", "c"]), hash(&["a", "bc"]));
        assert_eq!(a.len(), 32);
    }

    #[test]
    fn a_damaged_or_cut_file_is_not_whole() {
        let dir = std::env::temp_dir().join(format!("nvf-shader-folder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let part = dir.join("x.part");
        let bytes: Vec<u8> = (0..1003_u32).map(|i| (i * 7) as u8).collect();
        std::fs::write(&part, &bytes).unwrap();
        let path = name_whole(&part, "key", "metallib").unwrap();
        assert!(whole(&path) && libraries(&dir)["key"] == path);
        for bad in [&bytes[..1002], &[&bytes[..500], &[1], &bytes[501..]].concat()[..], &[]] {
            std::fs::write(&path, bad).unwrap();
            assert!(!whole(&path));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_mac_without_developer_tools_is_not_asked_for_the_compiler() {
        let sh = |script: &str| developer_folder(Command::new("/bin/sh").args(["-c", script]));
        assert!(sh("echo /usr/bin"));
        // No tools: `xcode-select -p` fails. A folder since removed: it still names it.
        assert!(!sh("echo 'error: unable to get active developer directory' >&2; exit 2"));
        assert!(!sh("echo /nonexistent/Developer"));
        assert!(!sh("true"));
    }

    #[test]
    fn what_the_folder_no_longer_needs_goes() {
        let now = SystemTime::now();
        let ago = |secs: u64| now - Duration::from_secs(secs);
        let library = |n: u32| format!("{n:032x}-{n:016x}.metallib");
        let day = 24 * 60 * 60;
        let files = vec![
            // Archives: this key's stays whatever its age, another's goes.
            ("gpu-now-0001-0-0123.bin".into(), 9, ago(90 * day)),
            ("gpu-old-0002-0-0123.bin".into(), 9, ago(60)),
            // Unfinished files: another game may still write the young ones.
            ("gpu-now-0003-0.part".into(), 9, ago(60)),
            ("gpu-now-0002-0.part".into(), 9, ago(day)),
            ("k.7.tmp.metal".into(), 9, ago(60)),
            ("k.8.tmp.metal".into(), 9, ago(day)),
            ("k.tmp.metallib-part".into(), 9, ago(day)),
            // Libraries: a small set stays however old.
            (library(1), 9, ago(400 * day)),
            // Not this module's names.
            ("notes.txt".into(), 9, ago(400 * day)),
            ("mine.metallib".into(), u64::MAX / 2, ago(400 * day)),
        ];
        let mut gone = unneeded(files, "gpu-now-", now);
        gone.sort();
        assert_eq!(
            gone,
            ["gpu-now-0002-0.part", "gpu-old-0002-0-0123.bin", "k.8.tmp.metal", "k.tmp.metallib-part"]
        );
        // Past the size limit the ones used longest ago go.
        let third = MAX_LIBRARY_BYTES / 3;
        let files = (1..=5).map(|n| (library(n), third, ago(u64::from(n) * day))).collect();
        assert_eq!(unneeded(files, "gpu-now-", now), [library(4), library(5)]);
    }

    #[test]
    fn a_used_library_is_dated_once_a_day() {
        let path = std::env::temp_dir().join(format!("nvf-shader-date-{}", std::process::id()));
        std::fs::write(&path, b"x").unwrap();
        let dated = || std::fs::metadata(&path).unwrap().modified().unwrap();
        let set = |d| std::fs::File::open(&path).unwrap().set_modified(d).unwrap();
        let hour_ago = SystemTime::now() - Duration::from_secs(60 * 60);
        set(hour_ago);
        let before = dated();
        date(&path);
        assert_eq!(dated(), before);
        set(hour_ago - DATE_EVERY);
        date(&path);
        assert!(dated() > before);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn archives_open_newest_first_and_the_smallest_go() {
        let f = |run: u32, n: u32| format!("gpu-k-{run:04}-{n}-0123.bin");
        let (keep, drop) = keep_archives(
            [(f(1, 9), 5), (f(1, 10), 5), (f(2, 0), 1), ("gpu-other-0003-0-0123.bin".into(), 9), ("a.metallib".into(), 9)],
            "gpu-k-",
        );
        assert_eq!(keep, [f(2, 0), f(1, 10), f(1, 9)]);
        assert!(drop.is_empty());
        // The first, large one stays however many small ones follow.
        let (keep, drop) =
            keep_archives((0..50).map(|r| (f(r, 0), if r == 0 { 900 } else { 100 + u64::from(r) })), "gpu-k-");
        assert_eq!((keep.len(), drop), (MAX_ARCHIVES, vec![f(2, 0), f(1, 0)]));
        assert_eq!(keep.last(), Some(&f(0, 0)));
    }
}
