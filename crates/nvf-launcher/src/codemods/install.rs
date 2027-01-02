use super::{needs, *};
use fnv_install::home_lock::{lock_home, HomeLock};
pub(crate) use fnv_install::home_lock::checked_metadata as metadata;
use fnv_install::{guard_write, ini_get, ini_pairs, ini_set, plugins, EngineHome, GameInstall};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const REGISTRY: &str = "codemod_sources.toml";
const RECEIPT: &str = ".nvforever-source.json";
/// The installed package's SHA-256, in its own file: a launcher from before it refuses a
/// receipt with a field it doesn't know.
const RECEIPT_HASH: &str = ".nvforever-source.sha256";
const BROWSER: &str = fnv_install::home_lock::LOCK_DIR;
/// Which sources are switched off, in the browser's own folder: `codemod_sources.toml` has
/// `deny_unknown_fields`, so a launcher from before must find that file as it always was [design].
const OFF: &str = "sources-off.json";
/// Each source's last catalog, one file per source, under `BROWSER` [design].
const CATALOGS: &str = "catalogs";
/// Each source's last `codemods-extras.json`, one file per source, under `BROWSER` [design].
const EXTRAS_DIR: &str = "extras";
/// Content-addressed picture cache (`<sha256>.img`), under `BROWSER` [design].
const PICTURES_DIR: &str = "pictures";
const MAX_PICTURE_CACHE_FILES: usize = 256;
const MAX_PICTURE_CACHE_BYTES: u64 = 64 * 1024 * 1024;
/// The most a saved catalog's file may hold: the index (at most `MAX_METADATA`) and its date, the
/// index written as a JSON string. Valid JSON at most doubles when escaped (`"`, `\` and line
/// breaks become two bytes; anything else stays as it is, a raw control character being invalid),
/// so a largest index fits with room to spare [design].
const MAX_SAVED: u64 = 4 * MAX_METADATA;
const MANIFEST: u64 = 64 * 1024;
/// Where the game keeps which code mods are on and the permissions accepted for each
/// (docs/design/code-mods.md §5); NVForever.ini only has the switch for all of them.
const SWITCHES: &str = "codemods.ini";
const MAX_SWITCHES: u64 = 256 * 1024;
// M1's component reader applies this to the extracted Wasm file.
const MAX_COMPONENT: u64 = 32 * 1024 * 1024;
// The game's script package rules (`fnv_codemod::MAX_SCRIPT_*`).
const MAX_SCRIPT_FILES: usize = 32;
const MAX_SCRIPT_BYTES: u64 = 128 * 1024;
const MAX_TOTAL_SCRIPT_BYTES: u64 = 512 * 1024;
const MAX_ZIP_RATIO: u64 = 100;
const MIN_RATIO_FLOOR: u64 = 4 * 1024;
const LEGACY_MAX_EXPANDED: u64 = 64 * 1024 * 1024;
const LEGACY_MAX_FILES: usize = 1024;
const MAX_LARGE_FILES: usize = 100_000;
const SPACE_HEADROOM: u64 = 64 * 1024 * 1024;
pub(super) const LARGE_CONFIRM_BYTES: u64 = 256 * 1024 * 1024;
const KEEP_PREF: &str = "keep-downloads.json";
const KEPT_DOWNLOADS: &str = "downloads";
const KEPT_CODEMODS: &str = "codemods";
const PART_TMP: &str = "part-tmp";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InstallPhase {
    Checking,
    Downloading,
    Verifying,
    Unpacking,
}

impl InstallPhase {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Checking => "Checking",
            Self::Downloading => "Downloading",
            Self::Verifying => "Verifying",
            Self::Unpacking => "Unpacking",
        }
    }
}

pub(super) struct InstallProgress {
    part_index: AtomicUsize,
    part_count: AtomicUsize,
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    phase: Mutex<InstallPhase>,
}

impl InstallProgress {
    pub(super) fn new(part_count: usize) -> Self {
        Self {
            part_index: AtomicUsize::new(1),
            part_count: AtomicUsize::new(part_count.max(1)),
            bytes_done: AtomicU64::new(0),
            bytes_total: AtomicU64::new(0),
            phase: Mutex::new(InstallPhase::Checking),
        }
    }

    fn set_stage(&self, part_index: usize, phase: InstallPhase, total: u64) {
        self.set_stage_with_done(part_index, phase, 0, total);
    }

    fn set_stage_with_done(&self, part_index: usize, phase: InstallPhase, done: u64, total: u64) {
        self.part_index.store(part_index, Ordering::Relaxed);
        self.bytes_done.store(done, Ordering::Relaxed);
        self.bytes_total.store(total, Ordering::Relaxed);
        if let Ok(mut guard) = self.phase.lock() {
            *guard = phase;
        }
    }

    fn add_bytes(&self, n: u64) {
        self.bytes_done.fetch_add(n, Ordering::Relaxed);
    }

    pub(super) fn snapshot(&self) -> (InstallPhase, usize, usize, u64, u64) {
        let phase = self
            .phase
            .lock()
            .map(|g| *g)
            .unwrap_or(InstallPhase::Checking);
        (
            phase,
            self.part_index.load(Ordering::Relaxed),
            self.part_count.load(Ordering::Relaxed),
            self.bytes_done.load(Ordering::Relaxed),
            self.bytes_total.load(Ordering::Relaxed),
        )
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct KeepPref {
    keep_downloads: bool,
}

pub(super) fn keep_downloads(home: &EngineHome) -> bool {
    let path = home.root.join(BROWSER).join(KEEP_PREF);
    read_local(&path, 1024)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice::<KeepPref>(&bytes).ok())
        .is_some_and(|pref| pref.keep_downloads)
}

pub(super) fn set_keep_downloads(home: &EngineHome, keep: bool) -> Result<(), String> {
    let dir = home.root.join(BROWSER);
    make_dir(&dir).map_err(string)?;
    let path = dir.join(KEEP_PREF);
    let body = serde_json::to_vec(&KeepPref {
        keep_downloads: keep,
    })
    .map_err(string)?;
    write_atomic(&path, &body).map_err(string)
}

pub(super) fn kept_part_path(home: &EngineHome, id: &str, version: &str, filename: &str) -> PathBuf {
    home.root
        .join(KEPT_DOWNLOADS)
        .join(KEPT_CODEMODS)
        .join(id)
        .join(version.replace('+', "_"))
        .join(filename)
}

fn existing_ancestor(path: &Path) -> &Path {
    let mut cur = path;
    while !cur.exists() {
        let Some(parent) = cur.parent() else {
            return Path::new(".");
        };
        if parent.as_os_str().is_empty() {
            return Path::new(".");
        }
        cur = parent;
    }
    cur
}

#[cfg(unix)]
pub(super) fn available_space(path: &Path) -> io::Result<u64> {
    let dir = existing_ancestor(path);
    let stat = rustix::fs::statvfs(dir).map_err(io::Error::from)?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn available_space(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let dir = existing_ancestor(path);
    let mut wide: Vec<u16> = dir.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free_bytes: u64 = 0;
    // SAFETY: `wide` is a valid null-terminated UTF-16 path string and `free_bytes` points to
    // initialized writable memory for the duration of the call. Null optional outputs are allowed
    // by GetDiskFreeSpaceExW.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(free_bytes)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn available_space(_path: &Path) -> io::Result<u64> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Free-space check is not supported on this platform.",
    ))
}

pub(super) fn required_free_space(
    home: &EngineHome,
    repo: &Repo,
    id: &str,
    release: &Release,
    keep_downloads: bool,
) -> u64 {
    let download = release.total_download_bytes();
    let expanded = release.expanded_bytes.unwrap_or(download);
    if keep_downloads {
        let already_kept: u64 = release
            .all_parts(repo)
            .into_iter()
            .filter_map(|part| {
                let p = kept_part_path(home, id, &release.info.version, &part.filename);
                metadata(&p)
                    .ok()
                    .flatten()
                    .filter(|m| m.is_file() && m.len() == part.size_bytes)
                    .map(|m| m.len())
            })
            .fold(0u64, u64::saturating_add);
        let remaining_download = download.saturating_sub(already_kept);
        remaining_download
            .saturating_add(expanded)
            .saturating_add(SPACE_HEADROOM)
    } else {
        download
            .max(expanded)
            .saturating_add(release.largest_part_bytes())
            .saturating_add(SPACE_HEADROOM)
    }
}

pub(super) fn needs_large_confirm(release: &Release) -> bool {
    let download = release.total_download_bytes();
    let expanded = release.expanded_bytes.unwrap_or(download);
    download > LARGE_CONFIRM_BYTES || expanded > LARGE_CONFIRM_BYTES
}

pub(super) fn check_free_space_with(
    needed: u64,
    avail: io::Result<u64>,
    require_space_check: bool,
) -> Result<(u64, Option<u64>), String> {
    match avail {
        Ok(avail) if avail < needed => Err(format!(
            "Needs {} free, only {} available.",
            format_bytes(needed),
            format_bytes(avail)
        )),
        Ok(avail) => Ok((needed, Some(avail))),
        Err(e) if require_space_check => {
            Err(format!("Could not check available disk space: {e}"))
        }
        Err(_) => Ok((needed, None)),
    }
}

pub(super) fn check_free_space(
    home: &EngineHome,
    repo: &Repo,
    id: &str,
    release: &Release,
    keep_downloads: bool,
) -> Result<(u64, Option<u64>), String> {
    let needed = required_free_space(home, repo, id, release, keep_downloads);
    check_free_space_with(
        needed,
        available_space(&home.root),
        needs_large_confirm(release),
    )
}

fn verify_local_file(
    path: &Path,
    expected_size: u64,
    expected_sha256: &str,
    cancel: &AtomicBool,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<Option<File>, String> {
    let meta = match metadata(path) {
        Ok(Some(m)) if m.is_file() => m,
        Ok(_) => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    if meta.len() != expected_size {
        return Ok(None);
    }
    let mut file = File::open(path).map_err(string)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    let mut total: u64 = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED_ERR.into());
        }
        let n = file.read(&mut buf).map_err(string)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > expected_size {
            return Ok(None);
        }
        hasher.update(&buf[..n]);
        on_bytes(n as u64);
    }
    if total != expected_size || format!("{:x}", hasher.finalize()) != expected_sha256 {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(0)).map_err(string)?;
    Ok(Some(file))
}

fn move_file(from: &Path, to: &Path, game: Option<&GameInstall>) -> io::Result<()> {
    guard_write(to, game).map_err(io::Error::other)?;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    // Refuse replacing a symlink/reparse point or directory at the destination.
    if let Some(existing) = metadata(to)? {
        if !existing.is_file() {
            return Err(io::Error::other("Expected a regular file at cache destination."));
        }
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            let parent = to.parent().unwrap_or_else(|| Path::new("."));
            let name = to.file_name().and_then(|n| n.to_str()).unwrap_or("part");
            let tmp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
            let copy_res = (|| -> io::Result<()> {
                let mut src = File::open(from)?;
                let mut dst = File::create_new(&tmp)?;
                io::copy(&mut src, &mut dst)?;
                dst.sync_all()?;
                drop(dst);
                fs::rename(&tmp, to)?;
                Ok(())
            })();
            if copy_res.is_err() {
                let _ = fs::remove_file(&tmp);
            } else {
                let _ = fs::remove_file(from);
            }
            copy_res
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    #[serde(default)]
    github: Vec<Repo>,
}

pub(super) fn sources(home: &EngineHome) -> Result<Vec<Repo>, String> {
    let mut repos = vec![Repo(OFFICIAL.to_string())];
    if let Some(bytes) = read_local(&home.root.join(REGISTRY), MAX_METADATA).map_err(string)? {
        let registry: Registry =
            fnv_util::parse_toml(std::str::from_utf8(&bytes).map_err(string)?)?;
        if registry.github.len() > 31 {
            return Err("The browser supports up to 32 sources.".into());
        }
        for repo in registry.github {
            if !repos.iter().any(|r| r.matches(&repo)) {
                repos.push(repo);
            }
        }
    }
    Ok(repos)
}

pub(super) fn add_repo(home: &EngineHome, repo: Repo) -> Result<(), String> {
    edit_sources(home, |repos| {
        if repos.iter().any(|r| r.matches(&repo)) {
            return Err("This GitHub repository is already a source.".into());
        }
        repos.push(repo);
        Ok(())
    })
}

pub(super) fn remove_repo(home: &EngineHome, repo: &Repo) -> Result<(), String> {
    // One lock for the registry and the off-list, so a busy lock cannot leave one done.
    let guard = lock(home)?;
    edit_sources_locked(home, &guard, |repos| {
        if repo.verified() {
            return Err("The stock source is part of NVForever.".into());
        }
        repos.retain(|r| !r.matches(repo));
        Ok(())
    })?;
    // What was kept for it is of no use now; a leftover is harmless, so a failure is not one.
    let _ = fs::remove_file(saved_path(home, repo));
    let _ = fs::remove_file(extras_path(home, repo));
    if sources_off(home).is_ok_and(|off| off.iter().any(|r| r.matches(repo))) {
        let _ = write_off(home, &guard, &[], |off| off.retain(|r| !r.matches(repo)));
    }
    Ok(())
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Off {
    #[serde(default)]
    off: Vec<Repo>,
}

/// The sources switched off (the official one may be among them).
pub(super) fn sources_off(home: &EngineHome) -> Result<Vec<Repo>, String> {
    let path = home.root.join(BROWSER).join(OFF);
    match read_local(&path, MAX_METADATA).map_err(string)? {
        None => Ok(Vec::new()),
        Some(bytes) => Ok(serde_json::from_slice::<Off>(&bytes)
            .map_err(|e| format!("Could not read which sources are off: {e}"))?
            .off),
    }
}

/// Rewrite the off-list. A file that cannot be parsed is replaced, starting from `known` (what
/// the page believes is off) instead of failing on every press; a file that cannot be read still fails.
fn write_off(
    home: &EngineHome,
    _lock: &HomeLock,
    known: &[Repo],
    edit: impl FnOnce(&mut Vec<Repo>),
) -> Result<(), String> {
    let path = home.root.join(BROWSER).join(OFF);
    let mut off = match read_local(&path, MAX_METADATA).map_err(string)? {
        None => Vec::new(),
        Some(bytes) => serde_json::from_slice::<Off>(&bytes).map_or_else(|_| known.to_vec(), |o| o.off),
    };
    edit(&mut off);
    let body = serde_json::to_vec(&Off { off }).map_err(string)?;
    make_dir(&home.root.join(BROWSER)).map_err(string)?;
    write_atomic(&home.root.join(BROWSER).join(OFF), &body).map_err(string)
}

/// Switch a source on or off: one locked, atomic write that changes nothing when it fails.
pub(super) fn set_source_on(
    home: &EngineHome,
    known: &[Repo],
    repo: &Repo,
    on: bool,
) -> Result<(), String> {
    let guard = lock(home)?;
    write_off(home, &guard, known, |off| {
        off.retain(|r| !r.matches(repo));
        if !on {
            off.push(repo.clone());
        }
    })
    .map_err(|e| format!("Could not save the switch, so nothing changed: {e}"))
}

/// A source's catalog as last fetched.
pub(super) struct Saved {
    pub(super) date: String,
    pub(super) index: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SavedFile {
    date: String,
    index: String,
}

fn saved_path(home: &EngineHome, repo: &Repo) -> PathBuf {
    // Repository names hold only letters, digits and `._-`, so `~` cannot be part of one.
    let name = repo.0.to_ascii_lowercase().replace('/', "~");
    home.root.join(BROWSER).join(CATALOGS).join(format!("{name}.json"))
}

fn extras_path(home: &EngineHome, repo: &Repo) -> PathBuf {
    let name = repo.0.to_ascii_lowercase().replace('/', "~");
    home.root.join(BROWSER).join(EXTRAS_DIR).join(format!("{name}.json"))
}

pub(super) fn save_extras(home: &EngineHome, repo: &Repo, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_METADATA {
        return Err("Code-mod extras exceed their size limit.".into());
    }
    make_dir(&home.root.join(BROWSER)).map_err(string)?;
    make_dir(&home.root.join(BROWSER).join(EXTRAS_DIR)).map_err(string)?;
    write_atomic(&extras_path(home, repo), bytes).map_err(string)
}

pub(super) fn read_saved_extras(home: &EngineHome, repo: &Repo) -> Option<Vec<u8>> {
    read_local(&extras_path(home, repo), MAX_METADATA).ok().flatten()
}

pub(super) fn remove_extras(home: &EngineHome, repo: &Repo) {
    let _ = fs::remove_file(extras_path(home, repo));
}

fn picture_path(home: &EngineHome, sha256: &str) -> Option<PathBuf> {
    if !valid_hash(sha256) {
        return None;
    }
    Some(
        home.root
            .join(BROWSER)
            .join(PICTURES_DIR)
            .join(format!("{sha256}.img")),
    )
}

/// Reads a cached picture from `.codemod-browser/pictures/<sha256>.img` and verifies its exact
/// byte length and SHA-256; removes corrupt or mismatched files on sight [design].
pub(super) fn read_cached_picture(
    home: &EngineHome,
    sha256: &str,
    size_bytes: u64,
) -> Option<Vec<u8>> {
    let path = picture_path(home, sha256)?;
    match read_local(&path, MAX_PICTURE) {
        Ok(Some(bytes)) => {
            if bytes.len() as u64 == size_bytes && sha256_hex(&bytes) == sha256 {
                Some(bytes)
            } else {
                let _ = fs::remove_file(&path);
                None
            }
        }
        Ok(None) => None,
        Err(_) => {
            let _ = fs::remove_file(&path);
            None
        }
    }
}

/// Writes verified picture bytes to `.codemod-browser/pictures/<sha256>.img` and enforces the
/// file-count and total-byte budget. All disk errors are non-fatal [design].
pub(super) fn write_cached_picture(home: &EngineHome, sha256: &str, bytes: &[u8]) {
    let Some(path) = picture_path(home, sha256) else {
        return;
    };
    if !(1..=MAX_PICTURE).contains(&(bytes.len() as u64)) {
        return;
    }
    if read_cached_picture(home, sha256, bytes.len() as u64).is_some() {
        return;
    }
    let browser = home.root.join(BROWSER);
    let dir = browser.join(PICTURES_DIR);
    if make_dir(&browser).is_err() || make_dir(&dir).is_err() {
        return;
    }
    if write_atomic(&path, bytes).is_err() {
        return;
    }
    prune_picture_cache(&dir, MAX_PICTURE_CACHE_FILES, MAX_PICTURE_CACHE_BYTES);
}

fn prune_picture_cache(dir: &Path, max_files: usize, max_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".img") else {
            continue;
        };
        if !valid_hash(stem) {
            continue;
        }
        let Ok(Some(meta)) = metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
        total_bytes = total_bytes.saturating_add(len);
        files.push((path, len, modified));
    }
    if files.len() <= max_files && total_bytes <= max_bytes {
        return;
    }
    files.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
    let mut remaining = files.len();
    for (path, len, _) in files {
        if remaining <= max_files && total_bytes <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            remaining -= 1;
            total_bytes = total_bytes.saturating_sub(len);
        }
    }
}

/// Removes stale `.codemod-*.tmp` files older than 10 minutes from `.codemod-browser/pictures`
/// without creating the directory when it does not exist [design].
pub(super) fn sweep_stale_picture_tmps(home: &EngineHome) {
    let dir = home.root.join(BROWSER).join(PICTURES_DIR);
    if !directory_exists(&dir).unwrap_or(false) {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let cutoff = std::time::Duration::from_secs(600);
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with(".codemod-") || !name.ends_with(".tmp") {
            continue;
        }
        let Ok(Some(meta)) = metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > cutoff)
        {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Keep `index`, a catalog this fetch read, with the day it was read; replaces the earlier copy whole.
pub(super) fn save_catalog(
    home: &EngineHome,
    repo: &Repo,
    index: &[u8],
    date: &str,
) -> Result<(), String> {
    let file = SavedFile {
        date: date.to_owned(),
        index: String::from_utf8(index.to_vec()).map_err(string)?,
    };
    let body = serde_json::to_vec(&file).map_err(string)?;
    if body.len() as u64 > MAX_SAVED {
        return Err("The catalog is too big to keep.".into());
    }
    make_dir(&home.root.join(BROWSER)).map_err(string)?;
    make_dir(&home.root.join(BROWSER).join(CATALOGS)).map_err(string)?;
    write_atomic(&saved_path(home, repo), &body).map_err(string)
}

/// The kept catalog, if any; a copy that cannot be read is an error, not a copy.
pub(super) fn read_saved(home: &EngineHome, repo: &Repo) -> Result<Option<Saved>, String> {
    let Some(bytes) = read_local(&saved_path(home, repo), MAX_SAVED).map_err(string)? else {
        return Ok(None);
    };
    let file: SavedFile = serde_json::from_slice(&bytes)
        .map_err(|e| format!("The saved catalog of {} is unreadable: {e}", repo.0))?;
    Ok(Some(Saved {
        date: file.date,
        index: file.index.into_bytes(),
    }))
}

/// The UTC day of a Unix time, as `YYYY-MM-DD`.
pub(super) fn civil_date(seconds: u64) -> String {
    // Days since 1970-01-01 to a calendar date (the proleptic Gregorian one).
    let days = (seconds / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

pub(super) fn today() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    civil_date(seconds)
}

fn edit_sources(
    home: &EngineHome,
    edit: impl FnOnce(&mut Vec<Repo>) -> Result<(), String>,
) -> Result<(), String> {
    let guard = lock(home)?;
    edit_sources_locked(home, &guard, edit)
}

/// `edit_sources` for a caller that holds the lock.
fn edit_sources_locked(
    home: &EngineHome,
    _lock: &HomeLock,
    edit: impl FnOnce(&mut Vec<Repo>) -> Result<(), String>,
) -> Result<(), String> {
    let mut repos = sources(home)?;
    edit(&mut repos)?;
    if repos.len() > 32 {
        return Err("The browser supports up to 32 sources.".into());
    }
    let github = repos
        .into_iter()
        .filter(|r| !r.verified())
        .map(String::from)
        .collect::<Vec<_>>();
    // A JSON array of these ASCII repository tokens is also a TOML array of strings.
    let body = format!(
        "github = {}\n",
        serde_json::to_string(&github).map_err(string)?
    );
    if body.len() as u64 > MAX_METADATA {
        return Err("Source registry exceeds its size limit.".into());
    }
    write_atomic(&home.root.join(REGISTRY), body.as_bytes()).map_err(string)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub(super) repo: Repo,
    pub(super) version: String,
    pub(super) pinned: bool,
    /// None for an install from before the hash was recorded: nothing is compared.
    #[serde(skip)]
    pub(super) sha256: Option<String>,
}

impl Receipt {
    /// Whether `release` has the installed version's number but other files.
    pub(super) fn changed(&self, release: &Release) -> bool {
        version::compare(&release.info.version, &self.version).is_some_and(|o| o.is_eq())
            && self
                .sha256
                .as_ref()
                .is_some_and(|h| *h != release.canonical_hash())
    }
}

/// Where an installed package lies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Origin {
    /// In the home's `codemods/`, put there by the browser.
    Browser,
    /// In the home's `codemods/`, copied in by hand.
    ByHand,
    /// In `Data/NVForever/CodeMods`.
    Data,
    /// In an enabled mod of the Mods page.
    Mod(String),
}

/// An installed package, as its own manifest describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Package {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) authors: Vec<String>,
    pub(super) description: String,
    pub(super) permissions: BTreeSet<String>,
    pub(super) required: Vec<Requirement>,
    pub(super) optional: Vec<Requirement>,
    pub(super) after: Vec<String>,
    pub(super) origin: Origin,
    /// Why the game cannot take this package.
    pub(super) broken: Option<String>,
}

pub(super) struct Local {
    pub(super) installed: BTreeMap<String, Option<Receipt>>,
    /// Each installed mod as the game finds it: a later layer's copy over `Data`'s, the
    /// home's over both.
    pub(super) packages: BTreeMap<String, Package>,
    plugins: BTreeSet<String>,
    /// `codemods.ini` as text.
    pub(super) switches: String,
    /// NVForever.ini's switch for all code mods.
    pub(super) all_on: bool,
}

impl Local {
    pub(super) fn read(
        home: &EngineHome,
        active_plugins: BTreeSet<String>,
        data: Option<&Path>,
    ) -> Result<Self, String> {
        let mut local = Self {
            installed: BTreeMap::new(),
            packages: BTreeMap::new(),
            plugins: active_plugins,
            switches: switches(home).map_err(string)?,
            // As the rest of the launcher reads it: a file that cannot be read is empty.
            all_on: needs::all_on(&ini_text(home).unwrap_or_default()),
        };
        if let Some(folder) = data.and_then(data_codemods) {
            local.scan_layer(&folder, &Origin::Data)?;
        }
        // Under Mod Organizer 2 as well: this launcher's Play passes these to the game.
        let mods = home.mods();
        for layer in plugins::mod_content_layers(&mods) {
            let folder = match layer.parent() {
                Some(parent) if parent != mods => parent,
                _ => layer.as_path(),
            };
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            if let Some(codemods) = data_codemods(&layer) {
                local.scan_layer(&codemods, &Origin::Mod(name.into_owned()))?;
            }
        }
        local.scan_home(&home.root.join("codemods"))?;
        Ok(local)
    }

    /// The home's copy over a layer's: a copy the game cannot take leaves an earlier readable
    /// one in use. Between layers the later file replaces the earlier, readable or not.
    fn add(&mut self, id: String, package: Package) {
        if package.broken.is_some() && self.package(&id).is_some() {
            return;
        }
        self.packages.insert(id, package);
    }

    /// A `NVForever/CodeMods` folder of `Data` or of a mod: what has a `codemod.toml`. The
    /// game's file index folds names to lower case.
    fn scan_layer(&mut self, root: &Path, origin: &Origin) -> Result<(), String> {
        let Ok(entries) = fs::read_dir(root) else {
            return Ok(());
        };
        for entry in entries {
            let path = entry.map_err(string)?.path();
            let Some(manifest) = fnv_install::child_ci(&path, "codemod.toml") else {
                continue;
            };
            let id = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            let mut bytes = Vec::new();
            let text = File::open(manifest)
                .and_then(|file| file.take(MANIFEST + 1).read_to_end(&mut bytes))
                .map_err(string);
            let present = text.and_then(|size| {
                if size as u64 > MANIFEST {
                    return Err("codemod.toml is too large.".into());
                }
                parse_present(&bytes)
            });
            let package = package(&id, present, origin.clone());
            self.installed.insert(id.clone(), None);
            self.packages.insert(id, package);
        }
        Ok(())
    }

    /// The home's `codemods/`: every folder is a package to the game.
    fn scan_home(&mut self, root: &Path) -> Result<(), String> {
        if !directory_exists(root).map_err(string)? {
            return Ok(());
        }
        for entry in fs::read_dir(root).map_err(string)? {
            let entry = entry.map_err(string)?;
            let id = entry.file_name().to_string_lossy().into_owned();
            if id.starts_with('.') || !entry.file_type().map_err(string)?.is_dir() {
                continue;
            }
            let path = entry.path();
            let receipt = receipt(&path).unwrap_or(None);
            let origin = if receipt.is_some() {
                Origin::Browser
            } else {
                Origin::ByHand
            };
            let package = package(&id, read_present(&path), origin);
            self.installed.insert(id.clone(), receipt);
            self.add(id, package);
        }
        Ok(())
    }

    pub(super) fn warnings(&self, release: &Release) -> Vec<String> {
        let mut warnings = Vec::new();
        for r in &release.requires {
            let found = self
                .package(&r.id)
                .and_then(|p| version::Version::parse(&p.version));
            let matches = found
                .zip(version::Requirement::parse(&r.version))
                .is_some_and(|(version, requirement)| requirement.matches(version));
            if !matches {
                warnings.push(format!(
                    "Required code mod missing or incompatible: {}",
                    version::needed_mod(&r.id, &r.version)
                ));
            } else if !self.is_on(&r.id) {
                warnings.push(format!("Required code mod is disabled: {}", r.id));
            }
        }
        for name in &release.plugins {
            if !self.plugins.contains(&name.to_ascii_lowercase()) {
                warnings.push(format!(
                    "Plugin is missing from the active load order: {name}"
                ));
            }
        }
        warnings
    }
}

pub(super) fn game_install(ini: &str) -> Option<GameInstall> {
    std::env::var_os("NVFOREVER_DATA")
        .map(PathBuf::from)
        .or_else(fnv_install::mo2::game_dir)
        .and_then(|path| GameInstall::open(path).ok())
        .or_else(|| crate::launch::game_from_ini(ini))
}

pub(crate) fn has_package_manifests(home: Option<&EngineHome>, ini: &str) -> bool {
    let data = game_install(ini).and_then(|game| data_codemods(&game.data));
    let home = home.map(|home| home.root.join("codemods"));
    [data, home].iter().flatten().any(|root| contains_package_manifest(root))
}

fn contains_package_manifest(root: &Path) -> bool {
    fs::read_dir(root).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && valid_id(&entry.file_name().to_string_lossy())
                && entry.path().join("codemod.toml").is_file()
        })
    })
}

fn data_codemods(data: &Path) -> Option<PathBuf> {
    fnv_install::child_ci(data, "NVForever")
        .and_then(|folder| fnv_install::child_ci(&folder, "CodeMods"))
}

fn refuse_data_collision(game: Option<&GameInstall>, id: &str) -> Result<(), String> {
    let Some(folder) = game.and_then(|game| data_codemods(&game.data)) else {
        return Ok(());
    };
    for entry in fs::read_dir(folder).map_err(string)? {
        let entry = entry.map_err(string)?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(id))
        {
            return Err(format!(
                "A package with ID {id} already exists under Data/NVForever/CodeMods."
            ));
        }
    }
    Ok(())
}

pub(super) fn active_plugins(
    home: &EngineHome,
    game: Option<&GameInstall>,
) -> Result<BTreeSet<String>, String> {
    let lowercase = |name: String| name.to_ascii_lowercase();
    let mo2 = game
        .map(fnv_install::mo2::sync)
        .transpose()
        .map_err(string)?
        .flatten();
    if let Some((_, sync)) = mo2 {
        return Ok(sync.load.into_iter().map(lowercase).collect());
    }
    let file = home.plugins_file();
    let mut list = match fs::read_to_string(file) {
        Ok(text) => plugins::PluginList::parse(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => plugins::PluginList::default(),
        Err(error) => return Err(string(error)),
    };
    if let Some(game) = game {
        let mods = home.mods();
        let present = plugins::present_plugins(game, &mods).map_err(string)?;
        let layers = plugins::mod_content_layers(&mods);
        let layered = plugins::layered_plugin_files(&layers, Some(&mods));
        let available: Vec<_> = present
            .into_iter()
            .filter(|name| {
                game.data_file(name).is_some() || layered.contains_key(&name.to_ascii_lowercase())
            })
            .collect();
        list.add_new(&available);
        let (load, _, _) = list.load_order(&available);
        return Ok(load.into_iter().map(lowercase).collect());
    }
    Ok(list
        .entries
        .into_iter()
        .filter(|e| e.active)
        .map(|e| lowercase(e.name))
        .collect())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn install(
    home: &EngineHome,
    repo: &Repo,
    id: &str,
    release: &Release,
    previous: Option<&Receipt>,
    pin: bool,
    needing: &[String],
    keep_downloads: bool,
    cancel: &AtomicBool,
    progress: &Arc<InstallProgress>,
    may_change: &dyn Fn() -> Result<(), String>,
) -> Result<(), String> {
    prepare(repo, id, release)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED_ERR.into());
    }
    let sums = fetch(repo, repo.asset(&release.tag, SUMS), SUMS, MAX_METADATA)?;
    // Verify the index and checksum list agree for every part before requesting any package.
    check_sums(repo, release, &sums)?;
    let parts = release.all_parts(repo);
    progress.set_stage(1, InstallPhase::Checking, release.total_download_bytes());
    // Hold a dedicated codemod-install lock across staging/download/unpack so `lock(home)`
    // (used for NVForever.ini / Settings saves and the game itself) is not blocked during
    // multi-GiB downloads.
    let _install_lock = lock_codemod_install(home)?;
    let ini = ini_text(home).map_err(string)?;
    let game = game_install(&ini);
    guard_write(&home.root, game.as_ref()).map_err(string)?;
    refuse_data_collision(game.as_ref(), id)?;
    let state = home.root.join(BROWSER);
    let root = home.root.join("codemods");
    make_dir(&root).map_err(string)?;
    let target = root.join(id);
    let backup = state.join(format!("previous-{id}"));
    let stage = state.join("staging");
    let part_tmp = state.join(PART_TMP);
    // Clean stale staging/temp directories BEFORE checking free space so leftover files from
    // a crashed prior install do not cause false out-of-space failures.
    remove_tree(&stage).map_err(string)?;
    remove_tree(&part_tmp).map_err(string)?;
    check_free_space(home, repo, id, release, keep_downloads)?;
    make_dir(&stage).map_err(string)?;
    make_dir(&part_tmp).map_err(string)?;
    let result = (|| {
        let mut names = BTreeMap::<String, (String, bool, bool)>::new();
        let mut unpacked_total: u64 = 0;
        for (idx, part) in parts.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED_ERR.into());
            }
            may_change()?;
            let part_num = idx + 1;
            let kept = kept_part_path(home, id, &release.info.version, &part.filename);
            progress.set_stage(part_num, InstallPhase::Verifying, part.size_bytes);
            let verified =
                verify_local_file(&kept, part.size_bytes, &part.sha256, cancel, &mut |n| {
                    progress.add_bytes(n);
                })?;
            let (mut file, temp_to_remove) = if let Some(handle) = verified {
                (handle, None)
            } else {
                progress.set_stage(part_num, InstallPhase::Downloading, part.size_bytes);
                let tmp_file = part_tmp.join(&part.filename);
                fetch_to_file(
                    repo,
                    part.url.clone(),
                    &part.filename,
                    part.size_bytes,
                    &part.sha256,
                    &tmp_file,
                    cancel,
                    &mut |n| progress.add_bytes(n),
                )?;
                if keep_downloads {
                    move_file(&tmp_file, &kept, game.as_ref()).map_err(string)?;
                    let handle = File::open(&kept).map_err(string)?;
                    (handle, None)
                } else {
                    let handle = File::open(&tmp_file).map_err(string)?;
                    (handle, Some(tmp_file))
                }
            };
            may_change()?;
            let part_file_len = file.metadata().map_err(string)?.len();
            if let Some(exp) = release.expanded_bytes {
                progress.set_stage_with_done(part_num, InstallPhase::Unpacking, unpacked_total, exp);
            } else {
                progress.set_stage(part_num, InstallPhase::Unpacking, part.size_bytes);
            }
            let unpack_res = unpack_part(
                &mut file,
                part_file_len,
                &stage,
                &mut names,
                &mut unpacked_total,
                release.expanded_bytes,
                cancel,
                progress,
            );
            drop(file);
            if let Some(tmp_path) = temp_to_remove {
                let _ = fs::remove_file(&tmp_path);
            }
            unpack_res?;
        }
        // The swap is the commit point. A stop during the last unpack still leaves
        // the previous installation intact.
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED_ERR.into());
        }
        may_change()?;
        // Acquire the shared home lock only for the brief commit/swap phase.
        let _home_lock = lock(home)?;
        let ini_now = ini_text(home).map_err(string)?;
        let game_now = game_install(&ini_now);
        guard_write(&home.root, game_now.as_ref()).map_err(string)?;
        refuse_data_collision(game_now.as_ref(), id)?;
        recover_swap(&target, &backup)?;
        verify_owner(&target, repo, previous)?;
        if previous.is_some_and(|r| r.pinned) && !pin {
            return Err("Unpin the installed version before updating.".into());
        }
        if previous.is_some_and(|r| r.changed(release)) {
            return Err("The source changed this package without a new version.".into());
        }
        finalize_install(
            home,
            game_now.as_ref(),
            repo,
            id,
            release,
            previous,
            pin,
            needing,
            &stage,
            &target,
            &backup,
            unpacked_total,
        )
    })();
    // After a successful swap the new directory is authoritative. Cleanup can be retried.
    let _ = remove_tree(&stage);
    let _ = remove_tree(&part_tmp);
    if result.is_ok() {
        let _ = remove_tree(&backup);
    }
    result
}

fn prepare(repo: &Repo, id: &str, release: &Release) -> Result<(), String> {
    check_install_id(id)?;
    release.validate(repo)?;
    release.unsupported().map_or(Ok(()), Err)
}

fn check_sums(repo: &Repo, release: &Release, sums: &[u8]) -> Result<(), String> {
    let table = parse_sums(sums)?;
    for part in release.all_parts(repo) {
        if table.get(part.filename.as_str()).copied() != Some(part.sha256.as_str()) {
            return Err("SHA256SUMS.txt does not agree with the catalog for this package.".into());
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn install_bytes(
    home: &EngineHome,
    repo: &Repo,
    id: &str,
    release: &Release,
    previous: Option<&Receipt>,
    pin: bool,
    needing: &[String],
    sums: &[u8],
    bytes: &[u8],
) -> Result<(), String> {
    install_parts_for_test(
        home,
        repo,
        id,
        release,
        previous,
        pin,
        needing,
        sums,
        &[(release.file(), bytes)],
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn install_parts_for_test(
    home: &EngineHome,
    repo: &Repo,
    id: &str,
    release: &Release,
    previous: Option<&Receipt>,
    pin: bool,
    needing: &[String],
    sums: &[u8],
    part_bytes: &[(&str, &[u8])],
) -> Result<(), String> {
    prepare(repo, id, release)?;
    check_sums(repo, release, sums)?;
    let parts = release.all_parts(repo);
    if parts.len() != part_bytes.len() {
        return Err("Downloaded archive part count does not match the catalog.".into());
    }
    for (spec, (name, bytes)) in parts.iter().zip(part_bytes.iter()) {
        if *name != spec.filename
            || bytes.len() as u64 != spec.size_bytes
            || format!("{:x}", Sha256::digest(bytes)) != spec.sha256
        {
            return Err("Downloaded archive does not match its declared size and SHA-256.".into());
        }
    }
    let _lock = lock(home)?;
    let ini = ini_text(home).map_err(string)?;
    let game = game_install(&ini);
    guard_write(&home.root, game.as_ref()).map_err(string)?;
    refuse_data_collision(game.as_ref(), id)?;
    let state = home.root.join(BROWSER);
    let root = home.root.join("codemods");
    make_dir(&root).map_err(string)?;
    let target = root.join(id);
    let backup = state.join(format!("previous-{id}"));
    recover_swap(&target, &backup)?;
    verify_owner(&target, repo, previous)?;
    if previous.is_some_and(|r| r.pinned) && !pin {
        return Err("Unpin the installed version before updating.".into());
    }
    if previous.is_some_and(|r| r.changed(release)) {
        return Err("The source changed this package without a new version.".into());
    }

    let stage = state.join("staging");
    let part_tmp = state.join(PART_TMP);
    remove_tree(&stage).map_err(string)?;
    remove_tree(&part_tmp).map_err(string)?;
    make_dir(&stage).map_err(string)?;
    make_dir(&part_tmp).map_err(string)?;
    let cancel = AtomicBool::new(false);
    let progress = InstallProgress::new(parts.len());
    let result = (|| {
        let mut names = BTreeMap::<String, (String, bool, bool)>::new();
        let mut unpacked_total: u64 = 0;
        for (idx, (spec, (_, bytes))) in parts.iter().zip(part_bytes.iter()).enumerate() {
            let tmp = part_tmp.join(&spec.filename);
            fs::write(&tmp, bytes).map_err(string)?;
            let mut file = File::open(&tmp).map_err(string)?;
            let part_file_len = file.metadata().map_err(string)?.len();
            progress.set_stage(idx + 1, InstallPhase::Unpacking, spec.size_bytes);
            let res = unpack_part(
                &mut file,
                part_file_len,
                &stage,
                &mut names,
                &mut unpacked_total,
                release.expanded_bytes,
                &cancel,
                &progress,
            );
            drop(file);
            let _ = fs::remove_file(&tmp);
            res?;
        }
        finalize_install(
            home,
            game.as_ref(),
            repo,
            id,
            release,
            previous,
            pin,
            needing,
            &stage,
            &target,
            &backup,
            unpacked_total,
        )
    })();
    let _ = remove_tree(&stage);
    let _ = remove_tree(&part_tmp);
    if result.is_ok() {
        let _ = remove_tree(&backup);
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn finalize_install(
    home: &EngineHome,
    game: Option<&GameInstall>,
    repo: &Repo,
    id: &str,
    release: &Release,
    previous: Option<&Receipt>,
    pin: bool,
    needing: &[String],
    stage: &Path,
    target: &Path,
    backup: &Path,
    unpacked_total: u64,
) -> Result<(), String> {
    if let Some(expected) = release.expanded_bytes {
        if unpacked_total != expected {
            return Err(
                "Extracted archive size does not match the declared expanded_bytes.".into(),
            );
        }
    }
    let manifest = read_manifest(stage)?;
    if manifest.id != id
        || manifest.info.compared() != release.info.compared()
        || manifest.requires() != release.requires
        || manifest.load.after != release.after
        || manifest.load.plugins != release.plugins
    {
        return Err("The archive manifest does not match the reviewed catalog metadata.".into());
    }
    // The catalog already passed kind_valid and the manifest must equal it, so this is the
    // package's own files against the game's limits (component size, or script sizes).
    match manifest.info.runtime.as_deref() {
        None | Some("wasm") => {
            let component = manifest
                .info
                .component
                .as_deref()
                .and_then(component_path)
                .ok_or("Component must be a relative .wasm path inside the mod folder.")?;
            let component = metadata(&stage.join(component))
                .map_err(string)?
                .filter(fs::Metadata::is_file)
                .ok_or("Archive is missing its declared Wasm component.")?;
            if component.len() > MAX_COMPONENT {
                return Err(format!("Wasm component exceeds {MAX_COMPONENT} bytes."));
            }
        }
        Some("luau") | Some("script-host") => {
            if manifest.info.scripts.len() > MAX_SCRIPT_FILES {
                return Err(format!(
                    "Script code mods list at most {MAX_SCRIPT_FILES} script files."
                ));
            }
            let mut total: u64 = 0;
            for script in &manifest.info.scripts {
                let path = safe_script_path(script)
                    .then(|| Path::new(script))
                    .ok_or("Scripts must be relative .lua or .luau paths inside the mod folder.")?;
                let file = metadata(&stage.join(path))
                    .map_err(string)?
                    .filter(fs::Metadata::is_file)
                    .ok_or("Archive is missing a declared script file.")?;
                if file.len() > MAX_SCRIPT_BYTES {
                    return Err(format!(
                        "Script file {script} exceeds {MAX_SCRIPT_BYTES} bytes."
                    ));
                }
                total += file.len();
                if total > MAX_TOTAL_SCRIPT_BYTES {
                    return Err(format!(
                        "Script files together exceed {MAX_TOTAL_SCRIPT_BYTES} bytes."
                    ));
                }
                // The game reads scripts as text.
                if std::str::from_utf8(&fs::read(stage.join(path)).map_err(string)?).is_err() {
                    return Err(format!("Script file {script} is not valid UTF-8."));
                }
            }
        }
        Some(other) => {
            return Err(format!("Unsupported code-mod runtime {other:?}."));
        }
    }
    store_receipt(
        stage,
        &Receipt {
            repo: repo.clone(),
            version: manifest.info.version,
            pinned: pin,
            sha256: Some(release.canonical_hash()),
        },
    )?;
    // A manual package can appear while the archive is being unpacked.
    refuse_data_collision(game, id)?;
    // Disable before exposing any new bytes, including updates and rollback.
    let off: Vec<&str> = needing.iter().map(String::as_str).chain([id]).collect();
    disable_all(home, &off)?;
    if previous.is_some() {
        fs::rename(target, backup).map_err(string)?;
    }
    if let Err(error) = fs::rename(stage, target) {
        if previous.is_some() {
            fs::rename(backup, target).map_err(|restore| {
                format!(
                    "Install failed: {error}. Previous version could not be restored: {restore}."
                )
            })?;
        }
        return Err(string(error));
    }
    Ok(())
}

pub(super) fn set_pin(
    home: &EngineHome,
    id: &str,
    expected: &Receipt,
    pinned: bool,
) -> Result<(), String> {
    let _lock = lock(home)?;
    let target = checked_target(home, id)?;
    verify_owner(&target, &expected.repo, Some(expected))?;
    store_receipt(
        &target,
        &Receipt {
            pinned,
            ..expected.clone()
        },
    )
}

pub(super) fn uninstall(home: &EngineHome, id: &str, expected: &Receipt) -> Result<(), String> {
    let _lock = lock(home)?;
    let target = checked_target(home, id)?;
    verify_owner(&target, &expected.repo, Some(expected))?;
    let removed = home.root.join(BROWSER).join(format!("removed-{id}"));
    remove_tree(&removed).map_err(string)?;
    disable(home, id)?;
    fs::rename(&target, &removed).map_err(string)?;
    // The install directory is gone even if a file handle delays trash cleanup.
    let _ = remove_tree(&removed);
    Ok(())
}

fn checked_target(home: &EngineHome, id: &str) -> Result<PathBuf, String> {
    check_install_id(id)?;
    let root = home.root.join("codemods");
    if !directory_exists(&root).map_err(string)? {
        return Err("Code-mod folder is missing.".into());
    }
    let path = root.join(id);
    recover_swap(
        &path,
        &home.root.join(BROWSER).join(format!("previous-{id}")),
    )?;
    Ok(path)
}

fn check_install_id(id: &str) -> Result<(), String> {
    if !valid_id(id) || !safe_leaf(id) || matches!(id, "enabled" | "visualbudgetms") {
        return Err("Code-mod ID is invalid or reserved by the launcher.".into());
    }
    Ok(())
}

pub(super) fn recover_pending(home: &EngineHome) -> Result<(), String> {
    let state = home.root.join(BROWSER);
    if !directory_exists(&state).map_err(string)? {
        return Ok(());
    }
    // Preserve lock order `install.lock` -> `home.lock` and skip cleanup when another launcher
    // instance holds `install.lock` for an active download or unpack.
    let Some(_install_lock) = try_lock_codemod_install(home)? else {
        return Ok(());
    };
    let _lock = lock(home)?;
    remove_tree(&state.join("staging")).map_err(string)?;
    remove_tree(&state.join(PART_TMP)).map_err(string)?;
    let root = home.root.join("codemods");
    if !directory_exists(&root).map_err(string)? {
        return Ok(());
    }
    for path in fs::read_dir(&state).map_err(string)? {
        let path = path.map_err(string)?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if let Some(id) = name
            .strip_prefix("previous-")
            .filter(|id| check_install_id(id).is_ok())
        {
            recover_swap(&root.join(id), &path)?;
        } else if name
            .strip_prefix("removed-")
            .is_some_and(|id| check_install_id(id).is_ok())
        {
            let _ = remove_tree(&path);
        }
    }
    Ok(())
}

fn recover_swap(target: &Path, backup: &Path) -> Result<(), String> {
    if directory_exists(backup).map_err(string)? {
        if directory_exists(target).map_err(string)? {
            remove_tree(backup).map_err(string)?;
        } else {
            fs::rename(backup, target).map_err(string)?;
        }
    }
    Ok(())
}

fn verify_owner(target: &Path, repo: &Repo, expected: Option<&Receipt>) -> Result<(), String> {
    if directory_exists(target).map_err(string)? {
        let existing = receipt(target)?.ok_or("This code mod is managed outside the browser.")?;
        if !existing.repo.matches(repo) {
            return Err("This code mod belongs to a different source.".into());
        }
        if Some(&existing) != expected {
            return Err("The installed version changed. Refresh the browser and try again.".into());
        }
    } else if expected.is_some() {
        return Err("The installed version changed. Refresh the browser and try again.".into());
    }
    Ok(())
}

/// What the launcher needs of a mod already in a folder, however it got there (installed by
/// hand, by a mod manager, a script mod). It takes a manifest with fields this build doesn't
/// know, which only an install refuses.
#[derive(Deserialize)]
struct Present {
    id: String,
    name: Option<String>,
    version: String,
    api: String,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    permissions: BTreeSet<String>,
    #[serde(default)]
    load: Load,
    #[serde(default)]
    dependencies: BTreeMap<String, Dependency>,
}

fn parse_present(bytes: &[u8]) -> Result<Present, String> {
    fnv_util::parse_toml(std::str::from_utf8(bytes).map_err(string)?)
}

fn read_present(folder: &Path) -> Result<Present, String> {
    let bytes = read_local(&folder.join("codemod.toml"), MANIFEST)
        .map_err(string)?
        .ok_or("Missing codemod.toml.")?;
    parse_present(&bytes)
}

/// The package of the folder named `id`, with why the game would refuse its manifest.
fn package(id: &str, present: Result<Present, String>, origin: Origin) -> Package {
    let broken = |why: String| Package {
        name: id.to_owned(),
        version: String::new(),
        authors: Vec::new(),
        description: String::new(),
        permissions: BTreeSet::new(),
        required: Vec::new(),
        optional: Vec::new(),
        after: Vec::new(),
        origin: origin.clone(),
        broken: Some(why),
    };
    let present = match present {
        Ok(present) => present,
        Err(error) => return broken(error),
    };
    let unknown = present
        .permissions
        .iter()
        .find(|p| !PERMISSIONS.iter().any(|(known, _)| known == p));
    if !valid_id(&present.id) || present.id != id {
        return broken("The manifest's ID does not match its folder.".into());
    }
    if !APIS.contains(&present.api.as_str()) {
        return broken(format!("Needs code-mod API {}, which this build lacks.", present.api));
    }
    if version::Version::parse(&present.version).is_none() {
        return broken(format!("{:?} is not a version number.", present.version));
    }
    if let Some(permission) = unknown {
        return broken(format!("Unknown permission: {permission}"));
    }
    let mut required = present.load.requires;
    let mut optional = Vec::new();
    for (id, spec) in present.dependencies {
        let (version, is_optional) = match spec {
            Dependency::Version(version) => (version, false),
            Dependency::Detailed { version, optional } => (version, optional),
        };
        let list = if is_optional { &mut optional } else { &mut required };
        list.push(Requirement { id, version });
    }
    Package {
        name: present.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| id.to_owned()),
        version: present.version,
        authors: present.authors,
        description: present.description,
        permissions: present.permissions,
        required,
        optional,
        after: present.load.after,
        origin,
        broken: None,
    }
}

fn read_manifest(folder: &Path) -> Result<Manifest, String> {
    let bytes = read_local(&folder.join("codemod.toml"), MANIFEST)
        .map_err(string)?
        .ok_or("Missing codemod.toml.")?;
    let manifest: Manifest = fnv_util::parse_toml(std::str::from_utf8(&bytes).map_err(string)?)?;
    if manifest.info.runtime.as_deref() == Some("js") {
        return Err("Script code mods are Luau-only; runtime = \"js\" is unsupported.".into());
    }
    Ok(manifest)
}

fn receipt(folder: &Path) -> Result<Option<Receipt>, String> {
    let receipt: Option<Receipt> = read_local(&folder.join(RECEIPT), MAX_METADATA)
        .map_err(string)?
        .map(|b| serde_json::from_slice(&b).map_err(string))
        .transpose()?;
    Ok(receipt.map(|mut receipt| {
        // A hash that can't be read checks nothing; it never takes the mod from the browser.
        receipt.sha256 = read_local(&folder.join(RECEIPT_HASH), 128)
            .ok()
            .flatten()
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|hash| valid_hash(hash));
        receipt
    }))
}

fn store_receipt(folder: &Path, receipt: &Receipt) -> Result<(), String> {
    let bytes = serde_json::to_vec(receipt).map_err(string)?;
    write_atomic(&folder.join(RECEIPT), &bytes).map_err(string)?;
    if let Some(hash) = &receipt.sha256 {
        write_atomic(&folder.join(RECEIPT_HASH), hash.as_bytes()).map_err(string)?;
    }
    Ok(())
}

/// NVForever.ini as the rest of the launcher reads it (`launch::write_ini`): through a link,
/// of any size.
pub(super) fn ini_text(home: &EngineHome) -> io::Result<String> {
    match fs::read_to_string(home.config_file()) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        text => text,
    }
}

fn switches(home: &EngineHome) -> io::Result<String> {
    let bytes = read_local(&home.root.join(SWITCHES), MAX_SWITCHES)?.unwrap_or_default();
    let text = String::from_utf8(bytes).map_err(io::Error::other)?;
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

/// `codemods.ini` as text; empty when there is none.
pub(super) fn switches_text(home: &EngineHome) -> Result<String, String> {
    switches(home).map_err(string)
}

/// Rewrite `codemods.ini`, under the home's lock.
pub(super) fn edit_switches(
    home: &EngineHome,
    edit: impl FnOnce(&str) -> String,
) -> Result<(), String> {
    let _lock = lock(home)?;
    let ini = switches(home).map_err(string)?;
    let text = edit(&ini);
    if text.len() as u64 > MAX_SWITCHES {
        return Err("Code-mod settings are too large.".into());
    }
    if text != ini {
        write_atomic(&home.root.join(SWITCHES), text.as_bytes()).map_err(string)?;
    }
    Ok(())
}

/// Store `codemods.ini`, under the caller's lock.
pub(super) fn write_switches(home: &EngineHome, old: &str, text: &str) -> Result<(), String> {
    if text.len() as u64 > MAX_SWITCHES {
        return Err("Code-mod settings are too large.".into());
    }
    guard_write(&home.root, None).map_err(string)?;
    if text != old {
        write_atomic(&home.root.join(SWITCHES), text.as_bytes()).map_err(string)?;
    }
    Ok(())
}

pub(super) fn restore_switches(home: &EngineHome, old: &str) -> Result<(), String> {
    write_atomic(&home.root.join(SWITCHES), old.as_bytes()).map_err(string)
}

pub(super) fn write_ini_text(home: &EngineHome, text: &str) -> Result<(), String> {
    let path = home.config_file();
    guard_write(&path, None).map_err(string)?;
    fnv_install::write_whole(&path, text.as_bytes()).map_err(string)
}

pub(super) fn disable(home: &EngineHome, id: &str) -> Result<(), String> {
    disable_all(home, &[id])
}

/// Switch `ids` off in one write.
pub(super) fn disable_all(home: &EngineHome, ids: &[&str]) -> Result<(), String> {
    let ini = switches(home).map_err(string)?;
    let mut disabled = ini.clone();
    for id in ids {
        disabled = ini_set(&disabled, "CodeMods", id, "0");
        // ini_set replaces the first occurrence. Refuse ambiguous hand-edited settings.
        if ini_pairs(&disabled, "CodeMods")
            .iter()
            .any(|(key, value)| key.eq_ignore_ascii_case(id) && value != "0")
            || ini_get(&disabled, "CodeMods", id).as_deref() != Some("0")
        {
            return Err(
                "Resolve duplicate code-mod settings in codemods.ini before installing.".into(),
            );
        }
    }
    if disabled != ini {
        write_atomic(&home.root.join(SWITCHES), disabled.as_bytes()).map_err(string)?;
    }
    Ok(())
}

#[cfg(test)]
std::thread_local! {
    static LOCK_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn take_lock_calls() -> usize {
    LOCK_CALLS.with(|calls| calls.replace(0))
}

/// How long the launcher waits for the game to write its settings (`nvf_play::ini_file`).
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// Dedicated lock for concurrent Code Mod staging/downloads so `lock(home)` (`NVForever.ini`)
/// remains free for launcher Settings saves and game writes during multi-GiB transfers.
struct InstallLock(File);

impl Drop for InstallLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn open_codemod_install_lock(home: &EngineHome) -> Result<File, String> {
    guard_write(&home.root, None).map_err(string)?;
    let dir = home.root.join(BROWSER);
    make_dir(&dir).map_err(string)?;
    let path = dir.join("install.lock");
    if metadata(&path).map_err(string)?.is_some_and(|m| !m.is_file()) {
        return Err("Expected a regular file for the Code Mod install lock.".into());
    }
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(string)
}

fn try_lock_codemod_install(home: &EngineHome) -> Result<Option<InstallLock>, String> {
    let file = open_codemod_install_lock(home)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(InstallLock(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => {
            Err(format!("Could not lock the Code Mod installer: {e}"))
        }
    }
}

fn lock_codemod_install(home: &EngineHome) -> Result<InstallLock, String> {
    let file = open_codemod_install_lock(home)?;
    let start = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(InstallLock(file)),
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("Could not lock the Code Mod installer: {e}"))
            }
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() >= LOCK_WAIT => {
                return Err("Another Code Mod install is already running. Try again when it finishes.".into())
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
}

/// The home's lock, which the game takes too while it writes its settings (#10911).
pub(crate) fn lock(home: &EngineHome) -> Result<HomeLock, String> {
    #[cfg(test)]
    LOCK_CALLS.with(|calls| calls.set(calls.get() + 1));
    lock_home(&home.root, LOCK_WAIT).map_err(|e| {
        format!("NVForever settings or the Code Mods browser are busy. Try again: {e}")
    })
}

fn string(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn directory_exists(path: &Path) -> io::Result<bool> {
    match metadata(path)? {
        Some(data) if data.is_dir() => Ok(true),
        None => Ok(false),
        _ => Err(io::Error::other("Expected a directory.")),
    }
}

fn regular_file(path: &Path) -> io::Result<bool> {
    match metadata(path)? {
        Some(data) if data.is_file() => Ok(true),
        None => Ok(false),
        _ => Err(io::Error::other("Expected a regular file.")),
    }
}

fn make_dir(path: &Path) -> io::Result<()> {
    guard_write(path, None).map_err(io::Error::other)?;
    if !directory_exists(path)? {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(error)
                if error.kind() == io::ErrorKind::AlreadyExists && directory_exists(path)? => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn remove_tree(path: &Path) -> io::Result<()> {
    if directory_exists(path)? {
        guard_write(path, None).map_err(io::Error::other)?;
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

fn read_local(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    if !regular_file(path)? {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other(
            "Code-mod metadata exceeds its size limit.",
        ));
    }
    Ok(Some(bytes))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    guard_write(path, None).map_err(io::Error::other)?;
    regular_file(path)?;
    let tmp = path.with_file_name(format!(".codemod-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = File::create_new(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(super) fn safe_leaf(s: &str) -> bool {
    let device = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    let serial_port = device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.len() <= 150
        && !s.ends_with(['.', ' '])
        && !s
            .chars()
            .any(|c| c.is_control() || "/\\:<>\"|?*".contains(c))
        && !matches!(
            device.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !serial_port
}

pub(super) fn safe_relative(s: &str) -> bool {
    s.len() <= 220 && s.split('/').all(safe_leaf)
}

/// The game's script path rule (`fnv_codemod::Manifest::parse`): a relative `.lua`/`.luau`
/// path with forward slashes, no `.`/`..`/`target`/`.git` segments or trailing space or dot.
pub(super) fn safe_script_path(value: &str) -> bool {
    value.len() <= 220
        && !value.contains([':', '\\'])
        // `extension` is the game's test: a dot-file such as `.lua` has none.
        && Path::new(value)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lua") || e.eq_ignore_ascii_case("luau"))
        && value.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && !part.eq_ignore_ascii_case("target")
                && !part.eq_ignore_ascii_case(".git")
                && !part.ends_with([' ', '.'])
                && !part
                    .chars()
                    .any(|c| c.is_control() || "<>\"|?*".contains(c))
        })
}

pub(super) fn component_path(value: &str) -> Option<&Path> {
    let path = Path::new(value);
    // Match M1's relative component rule and keep each archive name portable.
    if value.len() > 220
        || value.contains([':', '\\'])
        || !value.to_ascii_lowercase().ends_with(".wasm")
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wasm"))
        || !path.components().all(
            |part| matches!(part, Component::Normal(name) if name.to_str().is_some_and(safe_leaf)),
        )
    {
        return None;
    }
    Some(path)
}

/// Read a field from a ZIP record whose minimum length has already been checked.
fn zip_field<const N: usize>(record: &[u8], offset: usize) -> [u8; N] {
    record[offset..offset + N]
        .try_into()
        .expect("field fits the checked ZIP record")
}

fn zip64_directory_file(
    file: &mut File,
    footer_start: u64,
) -> Result<(u64, u64, u64, u64), String> {
    const LOCATOR_BYTES: u64 = 20;
    const FOOTER_BYTES: u64 = 56;
    let locator_start = footer_start
        .checked_sub(LOCATOR_BYTES)
        .ok_or("Missing ZIP64 locator.")?;
    file.seek(SeekFrom::Start(locator_start))
        .map_err(string)?;
    let mut locator = [0u8; 20];
    file.read_exact(&mut locator).map_err(string)?;
    if !locator.starts_with(b"PK\x06\x07")
        || u32::from_le_bytes(zip_field(&locator, 4)) != 0
        || u32::from_le_bytes(zip_field(&locator, 16)) != 1
    {
        return Err("Invalid or multi-disk ZIP64 locator.".into());
    }
    let offset = u64::from_le_bytes(zip_field(&locator, 8));
    let record_len = locator_start
        .checked_sub(offset)
        .filter(|len| *len >= FOOTER_BYTES && *len <= 1024 * 1024)
        .ok_or("Invalid ZIP64 directory footer.")?;
    file.seek(SeekFrom::Start(offset)).map_err(string)?;
    let mut record = vec![0u8; record_len as usize];
    file.read_exact(&mut record).map_err(string)?;
    if !record.starts_with(b"PK\x06\x06") {
        return Err("Invalid ZIP64 directory footer.".into());
    }
    let entries = u64::from_le_bytes(zip_field(&record, 32));
    // The stored length omits the signature and length field.
    if u64::from_le_bytes(zip_field(&record, 4)) != (record.len() - 12) as u64
        || record[16..24] != [0; 8]
        || u64::from_le_bytes(zip_field(&record, 24)) != entries
    {
        return Err("Invalid or multi-disk ZIP64 directory footer.".into());
    }
    let size = u64::from_le_bytes(zip_field(&record, 40));
    let start = u64::from_le_bytes(zip_field(&record, 48));
    Ok((offset, start, size, entries))
}

fn check_central_directory_file(file: &mut File, max_entries: usize) -> Result<(u64, usize), String> {
    const FOOTER_BYTES: usize = 22;
    const HEADER_BYTES: usize = 46;
    let file_len = file.metadata().map_err(string)?.len();
    let tail_start = file_len.saturating_sub((FOOTER_BYTES + usize::from(u16::MAX)) as u64);
    let tail_len = (file_len - tail_start) as usize;
    file.seek(SeekFrom::Start(tail_start)).map_err(string)?;
    let mut tail_buf = vec![0u8; tail_len];
    file.read_exact(&mut tail_buf).map_err(string)?;

    // Use the last footer signature in the comment window, as the archive reader does.
    // Require its comment to reach EOF and its central directory to abut the footer,
    // so the reader opens the same directory that this check admits.
    let rel_footer = tail_buf
        .windows(4)
        .rposition(|window| window == b"PK\x05\x06")
        .ok_or("Missing ZIP directory footer.")?;
    let footer_start = tail_start + rel_footer as u64;
    let footer = &tail_buf[rel_footer..];
    if footer.len() < FOOTER_BYTES
        || usize::from(u16::from_le_bytes(zip_field(footer, 20))) != footer.len() - FOOTER_BYTES
        || footer[4..8] != [0; 4]
    {
        return Err("Invalid or multi-disk ZIP directory footer.".into());
    }
    let count32 = u16::from_le_bytes(zip_field(footer, 10));
    let disk_count = u16::from_le_bytes(zip_field(footer, 8));
    let start32 = u32::from_le_bytes(zip_field(footer, 16));
    let size32 = u32::from_le_bytes(zip_field(footer, 12));
    let (end, start, size, declared) =
        if count32 == u16::MAX || start32 == u32::MAX || size32 == u32::MAX {
            let (end, start, size, entries) = zip64_directory_file(file, footer_start)?;
            if [
                (u64::from(count32), u64::from(u16::MAX), entries),
                (u64::from(disk_count), u64::from(u16::MAX), entries),
                (u64::from(start32), u64::from(u32::MAX), start),
                (u64::from(size32), u64::from(u32::MAX), size),
            ]
            .iter()
            .any(|(legacy, sentinel, actual)| legacy != sentinel && legacy != actual)
            {
                return Err("ZIP and ZIP64 directory footers disagree.".into());
            }
            (end, start, size, entries)
        } else {
            if disk_count != count32 {
                return Err("Multi-disk ZIP archives are not supported.".into());
            }
            (
                footer_start,
                u64::from(start32),
                u64::from(size32),
                u64::from(count32),
            )
        };

    if declared == 0 || declared > max_entries as u64 {
        return Err("Archive file count is outside the allowed range.".into());
    }
    if start.checked_add(size) != Some(end) {
        return Err("Invalid ZIP directory offset or size.".into());
    }
    file.seek(SeekFrom::Start(start)).map_err(string)?;
    let mut reader = BufReader::new(file.take(size));
    let mut consumed: u64 = 0;
    let mut names = BTreeSet::<Vec<u8>>::new();
    let mut header = [0u8; HEADER_BYTES];
    while consumed < size {
        if size - consumed < HEADER_BYTES as u64 {
            return Err("Invalid ZIP central-directory header.".into());
        }
        reader.read_exact(&mut header).map_err(string)?;
        if !header.starts_with(b"PK\x01\x02") {
            return Err("Invalid ZIP central-directory header.".into());
        }
        let len = |i| u64::from(u16::from_le_bytes(zip_field(&header, i)));
        let name_len = len(28);
        let skip_len = len(30) + len(32);
        let entry_len = HEADER_BYTES as u64 + name_len + skip_len;
        if size - consumed < entry_len {
            return Err("Truncated ZIP directory entry.".into());
        }
        let mut name = vec![0u8; name_len as usize];
        reader.read_exact(&mut name).map_err(string)?;
        if !names.insert(name) {
            return Err("Archive contains duplicate names in its central directory.".into());
        }
        if skip_len > 0 {
            io::copy(&mut reader.by_ref().take(skip_len), &mut io::sink()).map_err(string)?;
        }
        consumed += entry_len;
    }
    if names.len() as u64 != declared {
        return Err("Archive file count does not match its central directory.".into());
    }
    Ok((start, names.len()))
}

fn check_zip_ratio(uncompressed: u64, compressed: u64) -> Result<(), String> {
    if uncompressed > MIN_RATIO_FLOOR
        && u128::from(uncompressed) > u128::from(compressed).saturating_mul(u128::from(MAX_ZIP_RATIO))
    {
        return Err("Archive entry exceeds the maximum compression ratio.".into());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn unpack_part(
    file: &mut File,
    part_file_len: u64,
    stage: &Path,
    names: &mut BTreeMap<String, (String, bool, bool)>,
    unpacked_total: &mut u64,
    expected_expanded: Option<u64>,
    cancel: &AtomicBool,
    progress: &InstallProgress,
) -> Result<(), String> {
    let max_files = if expected_expanded.is_some() {
        MAX_LARGE_FILES
    } else {
        LEGACY_MAX_FILES
    };
    let remaining_entries = max_files.saturating_sub(names.len());
    if remaining_entries == 0 {
        return Err("Archive file count is outside the allowed range.".into());
    }
    // Duplicate names and excessive entry counts must fail before ZipArchive allocates its index.
    let (directory_start, count) = check_central_directory_file(file, remaining_entries)?;
    file.seek(SeekFrom::Start(0)).map_err(string)?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).map_err(string)?;
    if zip.central_directory_start() != directory_start || zip.len() != count {
        return Err("The ZIP index does not match its central directory.".into());
    }
    let mut part_compressed_sum: u64 = 0;
    let mut part_unpacked: u64 = 0;
    let mut part_entries: u64 = 0;
    let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
    for i in 0..zip.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED_ERR.into());
        }
        let mut entry = zip.by_index(i).map_err(string)?;
        let raw = std::str::from_utf8(entry.name_raw()).map_err(string)?;
        let is_dir = entry.is_dir();
        let name = if is_dir {
            raw.strip_suffix('/').unwrap_or(raw)
        } else {
            raw
        };
        let regular_type = matches!(
            entry.unix_mode().map(|m| m & 0o170000),
            None | Some(0 | 0o100000 | 0o040000)
        );
        if !safe_relative(name)
            || name.split('/').next().is_some_and(|s| {
                s.eq_ignore_ascii_case(RECEIPT) || s.eq_ignore_ascii_case(RECEIPT_HASH)
            })
            || entry.enclosed_name().is_none()
            || entry.is_symlink()
            || !regular_type
        {
            return Err(format!(
                "Unsafe path or entry type in the code-mod ZIP: {name:?}."
            ));
        }
        let mut pending = name;
        let mut is_directory = is_dir;
        let mut explicit = true;
        loop {
            let record = names
                .entry(pending.to_lowercase())
                .or_insert_with(|| (pending.to_owned(), is_directory, false));
            if record.0 != pending || record.1 != is_directory || (explicit && record.2) {
                return Err("Archive contains duplicate or conflicting paths.".into());
            }
            record.2 |= explicit;
            let Some((parent, _)) = pending.rsplit_once('/') else {
                break;
            };
            pending = parent;
            is_directory = true;
            explicit = false;
        }
        if names.len() > max_files {
            return Err("Archive file count is outside the allowed range.".into());
        }
        let out = stage.join(name);
        if is_dir {
            fs::create_dir_all(out).map_err(string)?;
            continue;
        }
        let size = entry.size();
        let compressed = entry.compressed_size();
        // Bound spoofable ZIP header `compressed_size` against the real on-disk archive length.
        part_compressed_sum = part_compressed_sum
            .checked_add(compressed)
            .ok_or("Archive compressed size overflowed.")?;
        if compressed > part_file_len || part_compressed_sum > part_file_len {
            return Err("Archive entry compressed size exceeds the archive size.".into());
        }
        // Only apply compression-ratio guards when `expanded_bytes` is declared; legacy releases
        // stay bounded by LEGACY_MAX_EXPANDED (64 MiB) and LEGACY_MAX_FILES (1,024) so already
        // published deflated packages with highly compressible files still install.
        if expected_expanded.is_some() {
            check_zip_ratio(size, compressed)?;
        }
        let cap = expected_expanded.unwrap_or(LEGACY_MAX_EXPANDED);
        if size > cap.saturating_sub(*unpacked_total) {
            let msg = if expected_expanded.is_some() {
                "Extracted archive size exceeds the declared expanded_bytes."
            } else {
                "Extracted archive size exceeds the 64 MiB limit for releases without expanded_bytes."
            };
            return Err(msg.into());
        }
        part_entries = part_entries.saturating_add(1);
        part_unpacked = part_unpacked
            .checked_add(size)
            .ok_or("Extracted archive size overflowed.")?;
        if expected_expanded.is_some() {
            let part_budget = part_file_len
                .saturating_mul(MAX_ZIP_RATIO)
                .saturating_add(part_entries.saturating_mul(MIN_RATIO_FLOOR));
            if part_unpacked > part_budget {
                return Err("Archive exceeds the maximum compression ratio.".into());
            }
        }
        fs::create_dir_all(out.parent().ok_or("Invalid archive path.")?).map_err(string)?;
        let mut dst = File::create_new(out).map_err(string)?;
        let mut written: u64 = 0;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED_ERR.into());
            }
            let n = entry.read(&mut buf).map_err(string)?;
            if n == 0 {
                break;
            }
            written = written
                .checked_add(n as u64)
                .ok_or("An archive entry overflowed its size counter.")?;
            if written > size {
                return Err("An archive entry did not match its declared size.".into());
            }
            dst.write_all(&buf[..n]).map_err(string)?;
            progress.add_bytes(n as u64);
        }
        if written != size {
            return Err("An archive entry did not match its declared size.".into());
        }
        *unpacked_total = unpacked_total
            .checked_add(written)
            .ok_or("Extracted archive size overflowed.")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
