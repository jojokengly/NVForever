//! [design] Snapshot author files once. Neither validation nor export loads a mod.
//! Mirrors fnvtool's portable ZIP layout and docs/design/code-mods.md §4.3.
use super::Scene;
use fnv_util::words::tr;
use fnv_vfs::anchored::{relative_names, AnchoredDir};
use nvf_codemods::codemod_p2a::fnv_codemod::{self as cm, Manifest};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};
use fnv_vfs::bsa as fnv_bsa;

const GENERATED: &str = "forge-layout.luau";
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_PATHS: usize = 4096;
const MANIFEST: &str = "codemod.toml";
type Files = BTreeMap<String, Vec<u8>>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn leaf(s: &str) -> bool {
    let stem = s
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    !s.is_empty()
        && s.len() <= 150
        && !s.ends_with(['.', ' '])
        && !s
            .chars()
            .any(|c| c.is_control() || "/\\:<>\"|?*".contains(c))
        && !matches!(
            stem.as_str(),
            "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !port
}

fn member(path: &str) -> Result<(), String> {
    if path.len() > 220 || path.split('/').count() > 32 || !path.split('/').all(leaf) {
        return Err(format!("{} {path:?}", tr("Unsafe package path")));
    }
    Ok(())
}

fn read(root: &AnchoredDir, path: &str, limit: usize) -> io::Result<Vec<u8>> {
    let names = relative_names(Path::new(path))?;
    let (name, parents) = names.split_last().unwrap();
    let (f, meta) = root.walk(parents, false)?.open_file(name, true)?;
    cm::read_bounded_handle(f, meta, limit)
}

fn excluded(name: &str, dir: bool, assets: bool) -> bool {
    let s = name.to_ascii_lowercase();
    matches!(s.as_str(), ".git" | "target")
        || (assets
            && (s.starts_with('.')
                || matches!(s.as_str(), "thumbs.db" | "ehthumbs.db" | "desktop.ini")
                || (!dir
                    && s.rsplit_once('.').is_some_and(|(_, ext)| {
                        matches!(ext, "blend" | "blend1" | "psd" | "bak")
                    }))))
}

#[derive(Default)]
struct Snapshot {
    files: Files,
    bytes: usize,
    skipped: usize,
    paths: BTreeMap<String, (String, bool)>,
}
impl Snapshot {
    fn add(&mut self, path: &str, data: Vec<u8>) -> Result<(), String> {
        member(path)?;
        if data.len() > MAX_BYTES - self.bytes {
            return Err(tr("Package exceeds 64 MiB.").into());
        }
        let mut part = path;
        loop {
            let dir = part != path;
            let record = self
                .paths
                .entry(part.to_lowercase())
                .or_insert_with(|| (part.into(), dir));
            if record.0 != part
                || record.1 != dir
                || self.paths.len() > MAX_PATHS
                || self.files.contains_key(path)
            {
                return Err(format!(
                    "{} {path}",
                    tr("Conflicting or excessive package paths.")
                ));
            }
            let Some((parent, _)) = part.rsplit_once('/') else {
                break;
            };
            part = parent;
        }
        self.bytes += data.len();
        self.files.insert(path.into(), data);
        Ok(())
    }
    fn trees(&mut self, root: &AnchoredDir) -> Result<(), String> {
        let mut stack = vec!["ui".to_owned(), "assets".to_owned()];
        let mut budget = MAX_PATHS;
        while let Some(path) = stack.pop() {
            let parts = relative_names(Path::new(&path)).map_err(err)?;
            let dir = match root.walk(&parts, false) {
                Ok(dir) => dir,
                Err(e) if parts.len() == 1 && e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{path}: {e}")),
            };
            let mut names = Vec::new();
            dir.visit_entries(|name, is_dir| {
                budget = budget
                    .checked_sub(1)
                    .ok_or_else(|| io::Error::other(tr("Too many package entries.")))?;
                let name = name
                    .into_string()
                    .map_err(|_| io::Error::other(tr("Expected UTF-8 filenames.")))?;
                names.push((name, is_dir));
                Ok(())
            })
            .map_err(err)?;
            for (name, is_dir) in names {
                if excluded(&name, is_dir, parts[0] == OsStr::new("assets")) {
                    self.skipped += 1;
                    continue;
                }
                let child = format!("{path}/{name}");
                member(&child)?;
                if is_dir {
                    stack.push(child);
                } else if !self.files.contains_key(&child) {
                    let bytes = read(root, &child, MAX_BYTES - self.bytes)
                        .map_err(|e| format!("{child}: {e}"))?;
                    self.add(&child, bytes)?;
                }
            }
        }
        Ok(())
    }
}

// Only the generated direct calls are statically known. Authored code declares
// its own requirements through script-permissions. Never auto-grant capabilities.
// Ignore quoted user data and comments when looking for direct editor calls.
// Literal relative require paths are data, never evaluated during packaging.
fn scan(text: &str) -> (String, Vec<String>) {
    let mut code = text.as_bytes().to_vec();
    let mut deps = Vec::new();
    let mut i = 0;
    while i < code.len() {
        let start = i;
        let comment = code[i..].starts_with(b"--");
        if comment {
            i += 2;
        }
        if code[i..].starts_with(b"[[") {
            i += 2;
            i += code[i..]
                .windows(2)
                .position(|s| s == b"]]")
                .map_or(code.len() - i, |n| n + 2);
        } else if comment {
            i += code[i..]
                .iter()
                .position(|&b| b == b'\n')
                .unwrap_or(code.len() - i);
        } else if matches!(code[i], b'"' | b'\'' | b'\x60') {
            let quote = code[i];
            i += 1;
            while i < code.len() && code[i] != quote {
                i += if code[i] == b'\\' && i + 1 < code.len() {
                    2
                } else {
                    1
                };
            }
            if i < code.len() {
                let value = &text[start + 1..i];
                if value.starts_with('.') {
                    let before = text[..start].trim_end();
                    let before = before.strip_suffix('(').unwrap_or(before).trim_end();
                    if before.strip_suffix("require").is_some_and(|s| {
                        !s.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                    }) {
                        deps.push(value.to_owned());
                    }
                }
                i += 1;
            }
        } else {
            i += 1;
            continue;
        }
        code[start..i].fill(b' ');
    }
    (String::from_utf8(code).unwrap_or_default(), deps)
}

fn dependencies(
    root: &AnchoredDir,
    out: &mut Snapshot,
    scripts: &[String],
    mut remaining: usize,
) -> Result<(), String> {
    let mut pending = scripts.to_vec();
    let mut count = scripts.len();
    while let Some(path) = pending.pop() {
        let text = std::str::from_utf8(&out.files[&path]).map_err(err)?;
        for dep in scan(text).1 {
            let mut parts: Vec<_> = path.split('/').collect();
            parts.pop();
            for part in dep.split('/') {
                match part {
                    "." => (),
                    ".." => {
                        parts.pop().ok_or_else(|| {
                            tr("Script dependency escapes the package.").to_owned()
                        })?;
                    }
                    _ if leaf(part)
                        && !part.starts_with('.')
                        && !part.eq_ignore_ascii_case("target") =>
                    {
                        parts.push(part)
                    }
                    _ => return Err(format!("{} {dep}", tr("Invalid script dependency"))),
                }
            }
            let base = parts.join("/");
            let candidates = if base.ends_with(".lua") || base.ends_with(".luau") {
                vec![base]
            } else {
                vec![
                    format!("{base}.luau"),
                    format!("{base}.lua"),
                    format!("{base}/init.luau"),
                    format!("{base}/init.lua"),
                ]
            };
            let mut found = false;
            for candidate in candidates {
                member(&candidate)?;
                if out.files.contains_key(&candidate) {
                    found = true;
                    break;
                }
                let bytes = match read(root, &candidate, remaining.min(cm::MAX_SCRIPT_BYTES)) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    other => other.map_err(|e| format!("{candidate}: {e}"))?,
                };
                count += 1;
                if count > cm::MAX_SCRIPT_FILES || bytes.contains(&0) {
                    return Err(tr("Invalid or excessive script dependencies.").into());
                }
                std::str::from_utf8(&bytes).map_err(err)?;
                remaining -= bytes.len();
                out.add(&candidate, bytes)?;
                pending.push(candidate);
                found = true;
                break;
            }
            if !found {
                return Err(format!(
                    "{} {path} → {dep}",
                    tr("Missing script dependency")
                ));
            }
        }
    }
    Ok(())
}

fn grants(m: &Manifest, source: &str) -> Result<(), String> {
    let api = m.api_version().map_err(err)?;
    let raw = source;
    let source = scan(source).0;
    let mut missing: BTreeSet<&str> = m
        .script_permissions
        .difference(&m.permissions)
        .map(String::as_str)
        .collect();
    for (module, token) in [
        ("events", "events"),
        ("camera.set_time_scale_layer", "physics.write"),
        ("input_camera.set_time_scale_layer", "physics.write"),
        ("mod_interop", "interop.call"),
        ("actors", "game.write"),
        ("inventory", "game.write"),
        ("inventory.count", "game.read"),
        ("content", "content.define"),
        ("world_builder", "world.build"),
        ("vehicles", "vehicles.control"),
        ("weather", "weather.write"),
        ("surface_weather", "weather.write"),
        ("surface_weather", "interop.call"),
        ("physics", "physics.write"),
        ("vfx", "vfx.draw"),
        ("audio", "audio.play"),
        ("audio_live", "audio.control"),
        ("hud_overlay", "ui.overlay"),
        ("ui_menus", "ui.menus"),
        ("anim", "anim.play"),
        ("ai", "ai.control"),
        ("ai_patrols", "ai.control"),
        ("combat", "combat.write"),
        ("world_sim", "world.sim"),
        ("input", "input.bind"),
        ("spatial", "game.read"),
        ("assets", "assets.preload"),
        ("dialogue", "dialogue.write"),
        ("scene", "game.read"),
    ] {
        let suffix = if module.contains('.') { "(" } else { "." };
        let pattern = format!("{module}{suffix}");
        let called = source.match_indices(pattern.as_str()).any(|(i, _)| {
            i == 0
                || !(source.as_bytes()[i - 1].is_ascii_alphanumeric()
                    || source.as_bytes()[i - 1] == b'_')
        });
        if !called {
            continue;
        }
        // A grant valid in an earlier API does not imply a newer method exists.
        cm::capabilities::validate_permission(api, token).map_err(err)?;
        if !m.permissions.contains(token) {
            missing.insert(token);
        }
    }
    // These bindings extend earlier modules in luau-host/src/api_v031.rs.
    if api < cm::ApiVersion::V031 {
        for method in [
            "world_builder.set_cell_environment",
            "world_builder.register_interactable",
            "world_builder.unregister_interactable",
            "world_builder.request_travel",
            "world_builder.travel_status",
            "world_builder.cancel_travel",
            "world_builder.release_travel",
            "camera.set_time_scale_layer",
            "input_camera.set_time_scale_layer",
        ] {
            if source.contains(&format!("{method}(")) {
                return Err(format!("{method} · API {} < 0.3.1", m.api));
            }
        }
    }
    if api < cm::ApiVersion::V05 {
        for method in [
            "scene.bind", "scene.unbind", "scene.bound",
            "scene.model",
            "scene.nodes",
            "scene.node",
            "scene.find",
            "scene.define",
            "scene.undefine",
            "scene.raycast",
            "scene.unwatch",
        ] {
            if source.contains(&format!("{method}(")) {
                return Err(format!("{method} · API {} < 0.5", m.api));
            }
        }
    }
    if source.contains("jobs.") && api < cm::ApiVersion::V05 {
        return Err(format!("jobs · API {} < 0.5", m.api));
    }
    for method in ["equipment.identity", "equipment.set", "equipment.clear"] {
        let called = source.match_indices(method).any(|(i, _)| {
            let before_ok = i == 0
                || !(source.as_bytes()[i - 1].is_ascii_alphanumeric()
                    || source.as_bytes()[i - 1] == b'_');
            before_ok && source[i + method.len()..].trim_start().starts_with('(')
        });
        if !called {
            continue;
        }
        if api < cm::ApiVersion::V06 {
            return Err(format!("{method} · API {} < 0.6", m.api));
        }
        for token in ["game.read", "game.write", "anim.play"] {
            cm::capabilities::validate_permission(api, token).map_err(err)?;
            if !m.permissions.contains(token) {
                missing.insert(token);
            }
        }
    }
    if source.contains("jobs.spawn(") && !m.permissions.contains("events") && !source.contains("auto_subscribe_tick") {
        missing.insert("events");
    }
    for op in ["scene.bind(", "scene.unbind(", "scene.bound("] {
        for (idx,_) in source.match_indices(op) {
            let arg=raw[idx+op.len()..].trim_start();
            let token=if arg.starts_with("\"prop\"") || arg.starts_with("'prop'") {
                "vfx.draw"
            } else if arg.starts_with(['\'','"']) || !m.permissions.contains("vfx.draw") {
                "render.rtt"
            } else {continue};
            if !m.permissions.contains(token){missing.insert(token);}
        }
    }
    if source.contains("scene.define(") || source.contains("scene.undefine(") {
        cm::capabilities::validate_permission(api, "anim.play").map_err(err)?;
        if !m.permissions.contains("anim.play") {
            missing.insert("anim.play");
        }
    }
    for (at, _) in source.match_indices("mod_interop.call_mod(") {
        let args = raw[at + "mod_interop.call_mod(".len()..].trim_start();
        for (op, token) in [
            ("pose", "game.write"),
            ("cell", "world.build"),
            ("world", "game.read"),
        ] {
            if args.starts_with(&format!("\":live-layout\", \"{op}\""))
                && !m.permissions.contains(token)
            {
                missing.insert(token);
            }
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "{} {}",
            tr("Missing manifest permissions"),
            missing.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct ScriptList {
    scripts: toml::Spanned<Vec<String>>,
}

fn snapshot(folder: &Path, owner: &str, source: &str) -> Result<Snapshot, String> {
    let root = AnchoredDir::open(folder).map_err(err)?;
    let bytes = read(&root, MANIFEST, cm::MAX_MANIFEST_BYTES).map_err(err)?;
    let mut text = String::from_utf8(bytes).map_err(err)?;
    let mut m = Manifest::parse(&text).map_err(err)?;
    if m.id != owner
        || !leaf(owner)
        || !m.runtime.is_script()
        || !matches!(
            m.api.as_str(),
            "0.1" | "0.2" | "0.3" | "0.3.1" | "0.4" | "0.4.1" | "0.5" | "0.6"
        )
    {
        return Err(tr("Choose the matching Luau package on API 0.1 through 0.6.").into());
    }
    if source.trim().is_empty() || source.len() > cm::MAX_SCRIPT_BYTES || source.contains('\0') {
        return Err(tr("Expected a nonempty Forge script of at most 128 KiB.").into());
    }
    grants(&m, source)?;
    let mut out = Snapshot::default();
    let mut remaining = cm::MAX_TOTAL_SCRIPT_BYTES - source.len();
    // Replace only our own generated chunks. A user may already have a script
    // with the default name, so preserve it and choose a free numbered sibling.
    for path in &std::mem::take(&mut m.scripts) {
        member(path)?;
        let bytes = read(&root, path, cm::MAX_SCRIPT_BYTES).map_err(|e| format!("{path}: {e}"))?;
        let script = std::str::from_utf8(&bytes).map_err(|e| format!("{path}: {e}"))?;
        if script.contains('\0') {
            return Err(format!("{} {path}", tr("Invalid script text")));
        }
        let lower = path.to_ascii_lowercase();
        let reserved = lower == GENERATED
            || lower
                .strip_prefix("forge-layout-")
                .and_then(|name| name.strip_suffix(".luau"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if reserved && script.lines().next() == Some("-- Generated by the live world editor") {
            continue;
        }
        remaining = remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| tr("Cannot append the Forge script to this manifest.").to_owned())?;
        m.scripts.push(path.clone());
        out.add(path, bytes)?;
    }
    // Change only the scripts array, preserving unrelated tables and metadata.
    let span = toml::from_str::<ScriptList>(&text)
        .map_err(err)?
        .scripts
        .span();
    let generated = std::iter::once(GENERATED.to_owned())
        .chain((1..=cm::MAX_SCRIPT_FILES).map(|i| format!("forge-layout-{i}.luau")))
        .find(|name| !out.paths.contains_key(name))
        .ok_or_else(|| tr("Cannot append the Forge script to this manifest.").to_owned())?;
    m.scripts.push(generated.clone());
    text.replace_range(span, &serde_json::to_string(&m.scripts).map_err(err)?);
    if text.len() > cm::MAX_MANIFEST_BYTES
        || Manifest::parse(&text).map_err(err)?.scripts != m.scripts
    {
        return Err(tr("Cannot append the Forge script to this manifest.").into());
    }
    out.add(MANIFEST, text.into_bytes())?;
    out.add(&generated, source.as_bytes().to_vec())?;
    dependencies(&root, &mut out, &m.scripts, remaining)?;
    match read(&root, "config.toml", cm::MAX_MANIFEST_BYTES) {
        Ok(bytes) => out.add("config.toml", bytes)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(err(e)),
    }
    out.trees(&root)?;
    Ok(out)
}

// [design] Same official archive list and size/digest policy as
// crates/fnvtool/src/codemod_cmd/game_files.rs (#8191).
fn check_game(data: &Path, files: &Files) -> Result<usize, String> {
    let mut by_size: BTreeMap<u64, Vec<(&str, [u8; 32])>> = BTreeMap::new();
    for (name, bytes) in files {
        if !bytes.is_empty() {
            by_size
                .entry(bytes.len() as u64)
                .or_default()
                .push((name, fnv_util::sha256::digest(bytes)));
        }
    }
    let mut matches = BTreeSet::new();
    let mut count = 0;
    for name in fnv_vfs::DEFAULT_ARCHIVE_LIST.iter().copied().chain([
        "Update.bsa",
        "DeadMoney - Main.bsa",
        "DeadMoney - Sounds.bsa",
        "HonestHearts - Main.bsa",
        "HonestHearts - Sounds.bsa",
        "OldWorldBlues - Main.bsa",
        "OldWorldBlues - Sounds.bsa",
        "LonesomeRoad - Main.bsa",
        "LonesomeRoad - Sounds.bsa",
        "GunRunnersArsenal - Main.bsa",
        "GunRunnersArsenal - Sounds.bsa",
        "ClassicPack - Main.bsa",
        "MercenaryPack - Main.bsa",
        "TribalPack - Main.bsa",
        "CaravanPack - Main.bsa",
    ]) {
        let Some(path) = fnv_install::child_ci(data, name) else {
            continue;
        };
        let archive = fnv_bsa::Archive::open(&path).map_err(err)?;
        archive.check_tables().map_err(err)?;
        let handle = archive.file();
        let mut raw = fs::File::open(path).map_err(err)?;
        count += 1;
        for entry in archive.entries() {
            let r = entry.record;
            let compressed = archive.is_compressed(r);
            let embedded = archive.embeds_names();
            let stored = u64::from(r.stored_size());
            if !compressed
                && by_size
                    .range(stored.saturating_sub(if embedded { 256 } else { 0 })..=stored)
                    .next()
                    .is_none()
            {
                continue;
            }
            let mut size = stored;
            if embedded || compressed {
                raw.seek(SeekFrom::Start(r.offset.into())).map_err(err)?;
                if embedded {
                    let mut len = [0];
                    raw.read_exact(&mut len).map_err(err)?;
                    let skip = u64::from(len[0]);
                    size = size
                        .checked_sub(skip + 1)
                        .ok_or_else(|| tr("Invalid archive record.").to_owned())?;
                    if compressed {
                        raw.seek(SeekFrom::Current(skip as i64)).map_err(err)?;
                    }
                }
                if compressed {
                    if size < 4 {
                        return Err(tr("Invalid archive record.").into());
                    }
                    let mut n = [0; 4];
                    raw.read_exact(&mut n).map_err(err)?;
                    size = u64::from(u32::from_le_bytes(n));
                }
            }
            if let Some(candidates) = by_size.get(&size) {
                let block = handle
                    .read_stored_at(&archive.header, archive.file_len(), r)
                    .map_err(err)?;
                if block.contents_len() != Some(size as usize) {
                    return Err(tr("Archive changed during validation.").into());
                }
                let hash = fnv_util::sha256::digest(&block.decode().map_err(err)?);
                for (path, own) in candidates {
                    if *own == hash {
                        matches.insert(*path);
                    }
                }
            }
        }
    }
    if !matches.is_empty() {
        return Err(format!(
            "{} {}",
            tr("Replace these copies of game files before exporting."),
            matches.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(count)
}

fn required(
    files: &Files,
    assets: &[String],
    mounted: impl Fn(&str) -> bool,
) -> Result<(), String> {
    for asset in assets {
        let path = asset.replace('\\', "/");
        member(&path)?;
        let lower = path.to_ascii_lowercase();
        let valid = if lower.starts_with("meshes/") && lower.ends_with(".nif") {
            cm::phase2c::validate_optional_model_path(Some(&path)).is_ok() && mounted(&path)
        } else {
            path.starts_with("assets/") && files.get(&path).is_some_and(|b| !b.is_empty())
        };
        if !valid {
            return Err(format!(
                "{} {asset}",
                tr("Missing or invalid required asset")
            ));
        }
    }
    Ok(())
}

// All-ones counts, sizes and offsets signal ZIP64, which this writer does not emit.
fn zip_count(count: usize) -> io::Result<u16> {
    if count >= usize::from(u16::MAX) {
        return Err(io::Error::other("ZIP64 entry count"));
    }
    Ok(count as u16)
}

fn zip_size(value: u64) -> io::Result<u32> {
    if value >= u64::from(u32::MAX) {
        return Err(io::Error::other("ZIP64 size or offset"));
    }
    Ok(value as u32)
}

// [design] Forge stages at most 64 MiB and 4096 paths. Write single-disk,
// stored ZIP32 entries with UTF-8 names and a fixed 1980-01-01 timestamp.
fn write_zip<W: Write + Seek>(mut out: W, owner: &str, files: &Files) -> io::Result<()> {
    let mut directory = Vec::new();
    let count = zip_count(files.len())?;
    for (name, data) in files {
        let path = format!("NVForever/CodeMods/{owner}/{name}");
        let len = u16::try_from(path.len()).map_err(io::Error::other)?;
        let size = zip_size(data.len() as u64)?;
        let offset = zip_size(out.stream_position()?)?;
        let mut crc = flate2::Crc::new();
        crc.update(data);

        // Shared fields from version needed through extra field length.
        let mut fields = Vec::with_capacity(26);
        for word in [20u16, 0x0800, 0, 0, 0x21] {
            fields.extend(word.to_le_bytes());
        }
        for value in [crc.sum(), size, size] {
            fields.extend(value.to_le_bytes());
        }
        fields.extend(len.to_le_bytes());
        fields.extend(0u16.to_le_bytes());
        out.write_all(b"PK\x03\x04")?;
        out.write_all(&fields)?;
        out.write_all(path.as_bytes())?;
        out.write_all(data)?;

        directory.extend_from_slice(b"PK\x01\x02\x14\x03");
        directory.extend(fields);
        directory.extend([0; 6]); // No comment, disk number or internal attributes.
        directory.extend((0o100644u32 << 16).to_le_bytes());
        directory.extend(offset.to_le_bytes());
        directory.extend_from_slice(path.as_bytes());
    }
    let start = zip_size(out.stream_position()?)?;
    let size = zip_size(directory.len() as u64)?;
    out.write_all(&directory)?;
    out.write_all(b"PK\x05\x06\0\0\0\0")?;
    out.write_all(&count.to_le_bytes())?;
    out.write_all(&count.to_le_bytes())?;
    out.write_all(&size.to_le_bytes())?;
    out.write_all(&start.to_le_bytes())?;
    out.write_all(&[0, 0])
}

fn publish(
    home: &Path,
    folder: &Path,
    owner: &str,
    project: &str,
    files: &Files,
) -> Result<String, String> {
    let exports = home.join("Forge").join("Exports");
    fnv_install::guard_write(&exports, None).map_err(err)?;
    let home_dir = AnchoredDir::open(home).map_err(err)?;
    let original = AnchoredDir::open(folder)
        .map_err(err)?
        .identity()
        .map_err(err)?;
    // Compare directory identities before creating any descendant, including
    // on Windows with different case spellings of the same source folder.
    for path in exports.ancestors() {
        match AnchoredDir::open(path) {
            Ok(dir) if dir.identity().map_err(err)? == original => {
                return Err(tr("Choose a package outside the export destination.").into());
            }
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(err(e)),
        }
    }
    let parent = home_dir
        .walk(&[OsStr::new("Forge"), OsStr::new("Exports")], true)
        .map_err(err)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(err)?
        .as_nanos();
    let ticket = format!("{project}-{stamp}");
    let destination = exports.join(&ticket);
    // Exclusive reservation, no reuse or deletion of earlier exports.
    fs::create_dir(&destination).map_err(err)?;
    let batch = parent.walk(&[OsStr::new(&ticket)], false).map_err(err)?;
    let stage = batch.walk(&[OsStr::new(owner)], true).map_err(err)?;
    for (name, data) in files {
        let parts = relative_names(Path::new(name)).map_err(err)?;
        let (file, parents) = parts.split_last().unwrap();
        stage
            .walk(parents, true)
            .map_err(err)?
            .publish(file, |f| f.write_all(data))
            .map_err(err)?;
    }
    let zip_name = format!("{owner}.zip");
    batch
        .publish(OsStr::new(&zip_name), |f| write_zip(f, owner, files))
        .map_err(err)?;
    Ok(format!("Forge/Exports/{ticket}/{zip_name}"))
}

pub(super) type Build = std::thread::JoinHandle<Result<String, String>>;

pub(super) fn build(
    scene: &Scene,
    owner: &str,
    project: &str,
    source: &str,
    assets: &[String],
    zip: bool,
) -> Result<Build, String> {
    if !leaf(project) || project.len() > 96 || project.trim().is_empty() {
        return Err(tr("Choose a safe project name of at most 96 bytes.").into());
    }
    let script = scene
        .script
        .as_deref()
        .ok_or_else(|| tr("Script runtime unavailable").to_owned())?;
    let (_, folder) = nvf_codemods::codemods::watched_mod_dirs(script)
        .into_iter()
        .find(|(id, _)| id == owner)
        .ok_or_else(|| tr("Select a watched Luau package.").to_owned())?;
    let vfs = scene.data.as_ref().map(|data| data.vfs.clone());
    let (name, title, code, paths) = (
        owner.to_owned(),
        project.to_owned(),
        source.to_owned(),
        assets.to_vec(),
    );
    std::thread::Builder::new()
        .name("Forge package".into())
        .spawn(move || {
            let (owner, project, source, assets) = (
                name.as_str(),
                title.as_str(),
                code.as_str(),
                paths.as_slice(),
            );
            let snap = snapshot(&folder, owner, source)?;
            let data = vfs.as_deref();
            required(&snap.files, assets, |path| {
                data.is_some_and(|d| d.exists(path))
            })?;
            let count = data
                .map(|d| check_game(d.data_dir(), &snap.files))
                .transpose()?
                .unwrap_or_default();
            let mut status = format!(
                "{} {} · {} {} · {} {}",
                tr("Files checked"),
                snap.files.len(),
                tr("Excluded"),
                snap.skipped,
                tr("Official archives checked"),
                count
            );
            if count == 0 {
                status.push_str(tr(" · Game files not checked."));
            }
            if zip {
                let home = fnv_install::EngineHome::default_root()
                    .ok_or_else(|| tr("Engine home unavailable.").to_owned())?;
                let result = publish(&home, &folder, owner, project, &snap.files)?;
                status = format!("{result} · {status}");
            }
            Ok(status)
        })
        .map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    const META: &str = r#"id = "demo"
name = "Demo"
version = "0.1.0"
api = "0.3.1"
runtime = "luau"
scripts = [
    "scripts/main.luau", # keep script order
    "second.lua",
]
authors = ["Example"]
license = "MIT"
description = "Editor fixture"
permissions = ["weather.write"]
function-prefix = "Demo_"
[load]
after = []
"#;
    #[test]
    fn zip32_rejects_reserved_counts_sizes_and_offsets() {
        let count = usize::from(u16::MAX);
        assert_eq!(zip_count(count - 1).unwrap(), u16::MAX - 1);
        assert!(zip_count(count).is_err());
        assert!(zip_count(count + 1).is_err());
        let limit = u64::from(u32::MAX);
        assert_eq!(zip_size(limit - 1).unwrap(), u32::MAX - 1);
        assert!(zip_size(limit).is_err());
        assert!(zip_size(limit + 1).is_err());
        let mut out = io::Cursor::new(Vec::new());
        out.set_position(limit);
        assert!(write_zip(out, "demo", &Files::new()).is_err());
    }

    fn fixture() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let p = t.path();
        fs::create_dir(p.join("scripts")).unwrap();
        fs::create_dir(p.join("assets")).unwrap();
        fs::write(p.join(MANIFEST), META).unwrap();
        fs::write(
            p.join("scripts/main.luau"),
            "local helper = require('./helper')",
        )
        .unwrap();
        fs::write(p.join("scripts/helper.luau"), "return {}").unwrap();
        fs::write(p.join("second.lua"), "error('must not execute')").unwrap();
        fs::write(p.join("assets/a.glb"), [1, 2]).unwrap();
        fs::write(p.join("assets/model.blend"), [3]).unwrap();
        t
    }

    #[test]
    fn export_preserves_author_and_appends_replay() {
        let t = fixture();
        let source = "function on_init() end";
        let s = snapshot(t.path(), "demo", source).unwrap();
        assert!(s.files.contains_key("scripts/helper.luau"));
        assert!(!s.files.contains_key("assets/model.blend"));
        assert_eq!(s.skipped, 1);
        let m = Manifest::parse(std::str::from_utf8(&s.files[MANIFEST]).unwrap()).unwrap();
        assert_eq!(m.scripts, ["scripts/main.luau", "second.lua", GENERATED]);
        assert_eq!(fs::read_to_string(t.path().join(MANIFEST)).unwrap(), META);
        assert!(!t.path().join(GENERATED).exists());
        let home = tempfile::tempdir().unwrap();
        let path = publish(home.path(), t.path(), "demo", "world", &s.files).unwrap();
        let path = home.path().join(path);
        let archive = fs::read(&path).unwrap();
        let word = |i| u16::from_le_bytes(archive[i..i + 2].try_into().unwrap()) as usize;
        let dword = |i| u32::from_le_bytes(archive[i..i + 4].try_into().unwrap()) as usize;
        let end = archive.len() - 22;
        assert_eq!(&archive[end..end + 4], b"PK\x05\x06");
        assert_eq!(word(end + 10), s.files.len());
        let mut entry = dword(end + 16);
        assert_eq!(entry + dword(end + 12), end);
        for (name, bytes) in &s.files {
            let key = format!("NVForever/CodeMods/demo/{name}");
            assert_eq!(&archive[entry..entry + 4], b"PK\x01\x02");
            assert_eq!(word(entry + 28), key.len());
            assert_eq!(&archive[entry + 46..entry + 46 + key.len()], key.as_bytes());
            let local = dword(entry + 42);
            assert_eq!(&archive[local..local + 4], b"PK\x03\x04");
            assert_eq!(&archive[local + 4..local + 30], &archive[entry + 6..entry + 32]);
            assert_eq!(&archive[local + 30..local + 30 + key.len()], key.as_bytes());
            let data = local + 30 + key.len();
            assert_eq!(&archive[data..data + dword(local + 18)], bytes);
            entry += 46 + key.len();
            assert_eq!(
                &fs::read(path.parent().unwrap().join("demo").join(name)).unwrap(),
                bytes
            );
        }
        assert_eq!(entry, end);
        assert!(publish(t.path(), t.path(), "demo", "world", &s.files).is_err());
        assert!(!t.path().join("Forge").exists());
    }

    #[test]
    fn rejects_missing_grants_dependencies_and_oversize() {
        let t = fixture();
        let test = |src: &str| snapshot(t.path(), "demo", src);
        assert!(snapshot(t.path(), "other", "return").is_err());
        assert!(test("surface_weather.set_layer('a', {})")
            .err()
            .unwrap()
            .contains("interop.call"));
        assert!(
            test("local label = 'physics.set_time_scale()' -- vehicles.spawn_vehicle()").is_ok()
        );
        assert!(test(&"x".repeat(cm::MAX_SCRIPT_BYTES + 1)).is_err());
        fs::remove_file(t.path().join("scripts/helper.luau")).unwrap();
        assert!(test("return").is_err());
        fs::write(
            t.path().join("scripts/main.luau"),
            "require('../../outside')",
        )
        .unwrap();
        assert!(test("return").is_err());
    }
    #[test]
    fn checks_assets_names_and_collisions() {
        let t = fixture();
        let s = snapshot(t.path(), "demo", "return").unwrap();
        assert!(required(
            &s.files,
            &["assets/a.glb".into(), "meshes\\a.nif".into()],
            |p| p == "meshes/a.nif"
        )
        .is_ok());
        for path in [
            "assets/a.bak",
            "assets/../a.glb",
            "meshes/a.nif",
            "C:/a.glb",
            "assets/CON.glb",
        ] {
            assert!(
                required(&s.files, &[path.into()], |_| false).is_err(),
                "{path}"
            );
        }
        let mut s = Snapshot::default();
        s.add("assets/A/x", vec![1]).unwrap();
        assert!(s.add("assets/a/y", vec![]).is_err());
        assert!(s.add("assets/A", vec![]).is_err());
    }
    #[test]
    fn rejects_linked_members() {
        let t = fixture();
        fs::hard_link(t.path().join("second.lua"), t.path().join("assets/link")).unwrap();
        assert!(snapshot(t.path(), "demo", "return").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_scripts() {
        let t = fixture();
        let p = t.path().join("second.lua");
        fs::remove_file(&p).unwrap();
        std::os::unix::fs::symlink(t.path().join(MANIFEST), p).unwrap();
        assert!(snapshot(t.path(), "demo", "return").is_err());
    }
    #[test]
    fn blocks_renamed_game_files() {
        use fnv_bsa::{encode_block, flags, write_archive, WriteFile, WriteFolder};
        let t = tempfile::tempdir().unwrap();
        let folder = WriteFolder {
            name: b"meshes".to_vec(),
            files: vec![WriteFile {
                name: b"x.nif".to_vec(),
                size_flag_bits: 0,
                data: encode_block(b"fixture", true, Some(br"meshes\x.nif")),
            }],
        };
        write_archive(
            &mut fs::File::create(t.path().join("Update.bsa")).unwrap(),
            flags::DIR_NAMES
                | flags::FILE_NAMES
                | flags::EMBED_FILE_NAMES
                | flags::COMPRESSED_DEFAULT,
            0,
            0,
            &[folder],
        )
        .unwrap();
        let mut files = Files::from([("assets/renamed.bin".into(), b"another".to_vec())]);
        assert_eq!(check_game(t.path(), &files).unwrap(), 1);
        files.insert("assets/renamed.bin".into(), b"fixture".to_vec());
        assert!(check_game(t.path(), &files)
            .unwrap_err()
            .contains("assets/renamed.bin"));
    }

    #[test]
    fn generated_calls_enforce_api_floors() {
        let mut m = Manifest::parse(META).unwrap();
        for (old, minimum, code, permissions) in [
            (
                "0.1",
                "0.2",
                "physics.set_gravity_scale({}, 20, 1)",
                &["physics.write"][..],
            ),
            (
                "0.2",
                "0.3",
                "world_builder.define_interior_cell({})",
                &["world.build"],
            ),
            (
                "0.2",
                "0.3",
                r#"mod_interop.call_mod(":live-layout", "pose", "[]")"#,
                &["interop.call", "game.write"],
            ),
            (
                "0.2",
                "0.3",
                r#"mod_interop.call_mod(":live-layout", "cell", "room")"#,
                &["interop.call", "world.build"],
            ),
            (
                "0.2",
                "0.3",
                "surface_weather.set_layer('rain', {})",
                &["weather.write", "interop.call"],
            ),
            (
                "0.3",
                "0.3.1",
                "world_builder.set_cell_environment(room, {})",
                &["world.build"],
            ),
        ] {
            // Exercise command version validation independently of manifest parsing.
            m.permissions = permissions.iter().map(|s| s.to_string()).collect();
            m.api = old.into();
            assert!(grants(&m, code).unwrap_err().contains(minimum), "{code}");
            m.api = minimum.into();
            grants(&m, code).unwrap();
        }
    }

    #[test]
    fn reexport_replaces_only_exact_generated_header() {
        let t = fixture();
        let p = t.path();
        let original = "-- Generated by the live world editor (custom)\nreturn";
        let old = "-- Generated by the live world editor\r\nlocal old = true";
        let new = "-- Generated by the live world editor\nlocal new = true";
        let sibling = "forge-layout-1.luau";
        let meta = META.replace(
            "scripts = [",
            r#"scripts = ["forge-layout-1.luau", "forge-layout.luau","#,
        );
        fs::write(p.join(MANIFEST), &meta).unwrap();
        fs::write(p.join(GENERATED), original).unwrap();
        fs::write(p.join(sibling), old).unwrap();
        let snap = snapshot(p, "demo", new).unwrap();
        let m = Manifest::parse(std::str::from_utf8(&snap.files[MANIFEST]).unwrap()).unwrap();
        assert_eq!(
            m.scripts,
            [GENERATED, "scripts/main.luau", "second.lua", sibling]
        );
        assert_eq!(snap.files[GENERATED], original.as_bytes());
        assert_eq!(snap.files[sibling], new.as_bytes());
        assert_eq!(fs::read_to_string(p.join(sibling)).unwrap(), old);
        assert_eq!(fs::read_to_string(p.join(MANIFEST)).unwrap(), meta);

        fs::write(
            p.join(MANIFEST),
            META.replace("scripts = [", r#"scripts = ["forge-layout.luau","#),
        )
        .unwrap();
        fs::write(p.join(GENERATED), old).unwrap();
        let snap = snapshot(p, "demo", new).unwrap();
        let m = Manifest::parse(std::str::from_utf8(&snap.files[MANIFEST]).unwrap()).unwrap();
        assert_eq!(m.scripts, ["scripts/main.luau", "second.lua", GENERATED]);
        assert_eq!(snap.files[GENERATED], new.as_bytes());
    }

    #[test]
    fn deferred_vehicle_requires_world_read_permission() {
        let mut m = Manifest::parse(META).unwrap();
        m.permissions = ["events", "interop.call", "vehicles.control"]
            .into_iter()
            .map(String::from)
            .collect();
        let code = r#"local current = mod_interop.call_mod(":live-layout", "world", "")"#;
        assert!(grants(&m, code).unwrap_err().contains("game.read"));
        m.permissions.insert("game.read".into());
        grants(&m, code).unwrap();
    }

    #[test]
    fn checks_generated_callback_grants() {
        let m = Manifest::parse(META).unwrap();
        let e = grants(
            &m,
            r#"events.subscribe("tick")
        assert(mod_interop.call_mod(":live-layout", "pose", "[]"))"#,
        )
        .unwrap_err();
        for token in ["events", "interop.call", "game.write"] {
            assert!(e.contains(token), "{token}");
        }
    }

    #[test]
    fn scene_define_requires_v05_game_read_and_anim_play() {
        let mut m = Manifest::parse(META).unwrap();
        let code = r#"assert(scene.define("weapons/rifle.nif", {name="optic",pos={x=0,y=1,z=2},forward={x=0,y=1,z=0},up={x=0,y=0,z=1},radius=1}))"#;
        assert!(grants(&m, code).unwrap_err().contains("0.5"));
        m.api = "0.5".into();
        let e = grants(&m, code).unwrap_err();
        assert!(e.contains("game.read") && e.contains("anim.play"), "{e}");
        m.permissions.insert("game.read".into());
        m.permissions.insert("anim.play".into());
        grants(&m, code).unwrap();
    }

    #[test]
    fn equipment_requires_v06_and_game_read_write_and_anim_play() {
        let mut m = Manifest::parse(META).unwrap();
        for code in [
            r#"local id = equipment.identity(0x14)"#,
            r#"local id = equipment.identity (0x14)"#,
            r#"assert(equipment.set({ weapon = 0x14, instance = "0123456789abcdef0123456789abcdef", mods = 0, damage = 1, recoil = 1, spread = 1, sight_fov = 60 }))"#,
            r#"assert(equipment.set ({ weapon = 0x14, instance = "0123456789abcdef0123456789abcdef", mods = 0, damage = 1, recoil = 1, spread = 1, sight_fov = 60 }))"#,
            r#"assert(equipment.clear())"#,
            r#"assert(equipment.clear ())"#,
            "assert(equipment.clear\t\n())",
            r#"assert(nvf.equipment.clear ())"#,
        ] {
            assert!(grants(&m, code).unwrap_err().contains("0.6"), "{code}");
        }
        for benign in [
            r#"assert(equipment.clear_all ())"#,
            r#"assert(my_equipment.clear ())"#,
        ] {
            grants(&m, benign).unwrap();
        }

        m.api = "0.6".into();
        for code in [
            r#"local id = equipment.identity(0x14)"#,
            r#"local id = equipment.identity (0x14)"#,
            r#"assert(equipment.set({ weapon = 0x14, instance = "0123456789abcdef0123456789abcdef", mods = 0, damage = 1, recoil = 1, spread = 1, sight_fov = 60 }))"#,
            r#"assert(equipment.set ({ weapon = 0x14, instance = "0123456789abcdef0123456789abcdef", mods = 0, damage = 1, recoil = 1, spread = 1, sight_fov = 60 }))"#,
            r#"assert(equipment.clear())"#,
            r#"assert(equipment.clear ())"#,
            "assert(equipment.clear\t\n())",
            r#"assert(nvf.equipment.clear ())"#,
        ] {
            let err = grants(&m, code).unwrap_err();
            assert!(
                err.contains("game.read") && err.contains("game.write") && err.contains("anim.play"),
                "{code}: {err}"
            );
        }

        m.permissions.insert("game.read".into());
        m.permissions.insert("game.write".into());
        let missing_anim = grants(&m, r#"assert(equipment.clear ())"#).unwrap_err();
        assert!(missing_anim.contains("anim.play"), "{missing_anim}");

        m.permissions.insert("anim.play".into());
        for code in [
            r#"local id = equipment.identity(0x14)"#,
            r#"local id = equipment.identity (0x14)"#,
            r#"assert(equipment.set({ weapon = 0x14, instance = "0123456789abcdef0123456789abcdef", mods = 0, damage = 1, recoil = 1, spread = 1, sight_fov = 60 }))"#,
            r#"assert(equipment.set ({ weapon = 0x14, instance = "0123456789abcdef0123456789abcdef", mods = 0, damage = 1, recoil = 1, spread = 1, sight_fov = 60 }))"#,
            r#"assert(equipment.clear())"#,
            r#"assert(equipment.clear ())"#,
            "assert(equipment.clear\t\n())",
            r#"assert(nvf.equipment.clear ())"#,
        ] {
            grants(&m, code).unwrap();
        }
    }

    #[test]
    fn accepts_api_04_and_041_author_packages() {
        for api in ["0.4", "0.4.1"] {
            let t = fixture();
            let meta = META.replace("api = \"0.3.1\"", &format!("api = \"{api}\""));
            fs::write(t.path().join(MANIFEST), meta).unwrap();
            let snap = snapshot(t.path(), "demo", "function on_init() end").unwrap();
            let parsed =
                Manifest::parse(std::str::from_utf8(&snap.files[MANIFEST]).unwrap()).unwrap();
            assert_eq!(parsed.api, api);
            assert!(snap.files.contains_key(GENERATED));
        }
    }
}

#[cfg(test)]
mod roundtrip {
    use super::*;
    use crate::codemod_devtools::editor::{
        project::{Object, Project, Room},
        Asset, Phase2cBridge, Pose,
    };
    use std::{sync::Arc, time::Duration};
    #[test]
    fn generated_layout_runs_in_script_host_after_owner_initializes() {
        let mut project = Project::default();
        let owner = "forge-studio";
        let room = Room {
            owner: owner.into(),
            name: "Studio".into(),
            key: "snapshot".into(),
            width: 512.,
            shell: None,
            outside: true,
        };
        let area = room.id();
        project.rooms.insert(area.clone(), room);
        project.next = 1;
        project.areas.entry(area).or_default().objects.insert(
            1,
            Object {
                asset: Asset::Mod(13, owner.into(), "studio-block".into()),
                pose: Pose::at([22., 11., 6.]),
                reference: None,
            },
        );
        let (source, assets) = project.source(owner).unwrap();
        assert!(assets.is_empty());
        let folder =
            Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().join("examples/codemods/forge-studio");
        let output = snapshot(&folder, owner, &source).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let zip = publish(dir.path(), &folder, owner, "snapshot", &output.files).unwrap();
        let root = dir.path().join(zip);
        let pkg = cm::Package::open(&root.parent().unwrap().join(owner)).unwrap();
        let mut script = nvf_play::script::fixtures::over_plugins(&[]);
        let game = &mut script.rt.as_mut().unwrap().game;
        let mut host = cm::Host::new(None, 123, Duration::ZERO).unwrap();
        let builder = nvf_codemods::codemod_p3b::Phase3bBridge::new();
        let content = Phase2cBridge::default();
        host.set_dev_mode(true);
        host.set_phase3b_host(Arc::new(builder.clone())).unwrap();
        host.set_phase2c_host(Arc::new(content.clone())).unwrap();
        host.load_package_in_game(&pkg, dir.path(), None, game)
            .unwrap();
        assert_eq!(builder.snapshot_interiors().1.len(), 1);
        assert_eq!(
            content.editor_forms().len(),
            1,
            "existing owner on_init must still run"
        );
        for _ in 0..3 {
            let reply = host
                .eval_layout(owner, "on_event('tick', {})", game)
                .unwrap();
            assert!(reply.ok, "{}", reply.output);
        }
        let visuals = content.runtime_visuals_snapshot();
        assert_eq!(visuals.len(), 1);
        assert_eq!(visuals.values().next().unwrap().position, [22., 11., 6.]);
        let result = host
            .eval_layout(
                owner,
                "assert(mod_interop.call_mod(':live-layout','pose','[20,88,[1,2,3],[0,0,0],1]'))",
                game,
            )
            .unwrap();
        assert!(!result.ok, "the player must be protected");
    }
}
