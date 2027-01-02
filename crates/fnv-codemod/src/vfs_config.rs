// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scoped reader for files under `Data/config/` and plugin files/INIs under
//! `NVSE/Plugins/` through NVForever's layered VFS (`vfs-config@0.4.0`).

use fnv_vfs::{normalize, Vfs};
use std::io::{ErrorKind, Read as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Maximum UTF-8 file size returned by `vfs-config.read-text` / `read-plugin-ini`
/// and accepted by `vfs-config.write-plugin-ini` (1 MiB).
pub const MAX_CONFIG_FILE_BYTES: usize = 1024 * 1024;

/// Maximum number of entries returned by `vfs-config.list-files`.
pub const MAX_CONFIG_LIST_ENTRIES: usize = 1024;

const CONFIG_ROOT: &str = "config";
const PLUGINS_ROOT: &str = "nvse/plugins";

/// Host capability backing `nvforever:api/vfs-config@0.4.0`.
pub trait VfsConfigHost: Send + Sync {
    /// Read a UTF-8 text file relative to `Data/config/`.
    fn read_config_text(&self, rel_path: &str) -> Result<String, String>;

    /// List forward-slash file paths relative to `Data/config/` under `rel_dir`.
    fn list_config_files(&self, rel_dir: &str, recursive: bool) -> Result<Vec<String>, String>;

    /// Check whether a single filename exists under `NVSE/Plugins/` (user overlay or VFS).
    fn plugin_file_exists(&self, filename: &str) -> Result<bool, String>;

    /// Read a single `.ini` filename under `NVSE/Plugins/` (user overlay first, then VFS).
    fn read_plugin_ini(&self, filename: &str) -> Result<String, String>;

    /// Write a single `.ini` filename under user `NVSE/Plugins/` via confined MCM policy.
    fn write_plugin_ini(&self, filename: &str, contents: &str) -> Result<(), String>;
}

/// Validate and normalize a path relative to `Data/config/`.
///
/// Rejects null bytes, control characters (`< 0x20` or `0x7f`), drive prefixes /
/// colons (`:`), leading separators, empty interior segments, `.` and `..`
/// segments, and (when `allow_empty` is `false`) empty paths or trailing slashes.
/// Returns a forward-slash relative path (or `""` when `allow_empty` is `true`
/// and `raw` is empty).
pub fn normalize_config_rel_path(raw: &str, allow_empty: bool) -> Result<String, String> {
    for c in raw.chars() {
        if c == '\0' {
            return Err("config path must not contain null bytes".into());
        }
        if (c as u32) < 0x20 || c == '\x7f' {
            return Err("config path must not contain control characters".into());
        }
    }
    if raw.contains(':') {
        return Err("config path must not contain a drive prefix or colon".into());
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err("config path must be relative to Data/config/".into());
    }
    let replaced = raw.replace('\\', "/");
    if replaced.is_empty() {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err("config path must not be empty".into())
        };
    }
    let trimmed = if allow_empty {
        replaced.trim_end_matches('/')
    } else {
        replaced.as_str()
    };
    if trimmed.is_empty() {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err("config path must not be empty".into())
        };
    }
    for segment in trimmed.split('/') {
        if segment.is_empty() {
            return Err("config path must not contain empty segments".into());
        }
        if segment == "." || segment == ".." {
            return Err("config path must not contain '.' or '..' segments".into());
        }
    }
    Ok(trimmed.to_owned())
}

fn validate_plugin_filename(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("plugin filename must not be empty".into());
    }
    for c in raw.chars() {
        if c == '\0' || (c as u32) < 0x20 || c == '\x7f' {
            return Err("plugin filename must not contain control characters".into());
        }
        if matches!(c, '/' | '\\' | ':') {
            return Err(
                "plugin filename must be a single filename without separators or colons".into(),
            );
        }
    }
    if raw == "." || raw == ".." || raw.contains("..") {
        return Err("plugin filename must not contain '.' or '..' traversal".into());
    }
    Ok(raw.to_owned())
}

fn validate_plugin_ini_filename(raw: &str) -> Result<String, String> {
    let name = validate_plugin_filename(raw)?;
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".ini") else {
        return Err("plugin INI filename must end with .ini".into());
    };
    if stem.is_empty() {
        return Err("plugin INI filename must have a non-empty stem".into());
    }
    Ok(name)
}

fn decode_utf8_text(bytes: Vec<u8>, display_path: &str) -> Result<String, String> {
    let text = String::from_utf8(bytes)
        .map_err(|e| format!("config file {display_path:?} is not valid UTF-8: {e}"))?;
    if let Some(stripped) = text.strip_prefix('\u{feff}') {
        Ok(stripped.to_owned())
    } else {
        Ok(text)
    }
}

fn format_rel_forward(rel: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_str()?),
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Find the owning loose layer's subdirectory root for `physical`, searching
/// from highest precedence to lowest.
fn find_layer_subdir_root(vfs: &Vfs, physical: &Path, root_parts: &[&str]) -> Option<PathBuf> {
    for layer_root in vfs.loose_roots().iter().rev() {
        let Ok(rel) = physical.strip_prefix(layer_root) else {
            continue;
        };
        let mut cursor = layer_root.to_path_buf();
        let mut comps = rel.components();
        let mut matched = true;
        for expected in root_parts {
            let Some(Component::Normal(actual)) = comps.next() else {
                matched = false;
                break;
            };
            if !actual.to_string_lossy().eq_ignore_ascii_case(expected) {
                matched = false;
                break;
            }
            cursor.push(actual);
        }
        if matched {
            return Some(cursor);
        }
    }
    None
}

/// Verify that a loose file under a VFS layer resolves inside that layer's
/// expected root subdirectory (blocking symlink escapes).
fn verify_loose_confined_under(
    vfs: &Vfs,
    physical: &Path,
    display_path: &str,
    root_parts: &[&str],
) -> Result<PathBuf, String> {
    let root = find_layer_subdir_root(vfs, physical, root_parts)
        .ok_or_else(|| format!("denied: config file {display_path:?} is outside layer root"))?;
    let rel_from_root = physical
        .strip_prefix(&root)
        .map_err(|_| format!("denied: config file {display_path:?} is outside layer root"))?
        .to_path_buf();
    let canon_root = std::fs::canonicalize(&root)
        .map_err(|e| format!("denied: could not resolve root for {display_path:?}: {e}"))?;
    let canon_file = std::fs::canonicalize(physical)
        .map_err(|e| format!("denied: could not resolve config file {display_path:?}: {e}"))?;
    if !canon_file.starts_with(&canon_root) {
        return Err(format!(
            "denied: config file {display_path:?} escapes layer directory"
        ));
    }
    Ok(rel_from_root)
}

fn verify_loose_confined(vfs: &Vfs, physical: &Path, display_path: &str) -> Result<PathBuf, String> {
    verify_loose_confined_under(vfs, physical, display_path, &[CONFIG_ROOT])
}

fn find_home_plugin_entry(
    plugins_dir: &Path,
    filename: &str,
) -> Result<Option<(PathBuf, String)>, String> {
    if !plugins_dir.exists() {
        return Ok(None);
    }
    let canon_dir = std::fs::canonicalize(plugins_dir)
        .map_err(|e| format!("denied: could not resolve plugin dir: {e}"))?;
    let exact = plugins_dir.join(filename);
    if exact.symlink_metadata().is_ok() {
        let canon_file = std::fs::canonicalize(&exact)
            .map_err(|e| format!("denied: could not resolve plugin file {filename:?}: {e}"))?;
        if !canon_file.starts_with(&canon_dir) {
            return Err(format!(
                "denied: plugin file {filename:?} escapes NVSE/Plugins directory"
            ));
        }
        if std::fs::metadata(&canon_file).is_ok_and(|m| m.is_file()) {
            let disk_name = std::fs::read_dir(plugins_dir)
                .ok()
                .and_then(|entries| {
                    let mut ci_match = None;
                    for entry in entries.flatten() {
                        if !std::fs::metadata(entry.path()).is_ok_and(|m| m.is_file()) {
                            continue;
                        }
                        let name = entry.file_name();
                        let Some(s) = name.to_str() else {
                            continue;
                        };
                        if s == filename {
                            return Some(s.to_owned());
                        }
                        if ci_match.is_none() && s.eq_ignore_ascii_case(filename) {
                            ci_match = Some(s.to_owned());
                        }
                    }
                    ci_match
                })
                .unwrap_or_else(|| filename.to_owned());
            return Ok(Some((canon_file, disk_name)));
        }
    }
    let Ok(entries) = std::fs::read_dir(plugins_dir) else {
        return Ok(None);
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().eq_ignore_ascii_case(filename) {
            let path = entry.path();
            let canon_file = std::fs::canonicalize(&path)
                .map_err(|e| format!("denied: could not resolve plugin file {filename:?}: {e}"))?;
            if !canon_file.starts_with(&canon_dir) {
                return Err(format!(
                    "denied: plugin file {filename:?} escapes NVSE/Plugins directory"
                ));
            }
            if !std::fs::metadata(&canon_file).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let Some(disk_name) = name.to_str() else {
                continue;
            };
            return Ok(Some((canon_file, disk_name.to_owned())));
        }
    }
    Ok(None)
}

fn read_bounded_disk_file(path: &Path, display_path: &str) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("could not read config file {display_path:?}: {e}"))?;
    let mut buf = Vec::new();
    let limit = (MAX_CONFIG_FILE_BYTES as u64).saturating_add(1);
    file.take(limit)
        .read_to_end(&mut buf)
        .map_err(|e| format!("could not read config file {display_path:?}: {e}"))?;
    if buf.len() > MAX_CONFIG_FILE_BYTES {
        return Err(format!(
            "config file {display_path:?} exceeds {MAX_CONFIG_FILE_BYTES} bytes"
        ));
    }
    Ok(buf)
}

/// [`VfsConfigHost`] backed by NVForever's mounted layered [`Vfs`] and optional
/// user-home `NVSE/Plugins/` INI policy.
///
/// Honors active mod layers, loose-over-archive precedence, and base
/// `Data/config/`. Rejects symlink escapes outside each layer's root directory,
/// files larger than [`MAX_CONFIG_FILE_BYTES`], and invalid UTF-8.
#[derive(Clone)]
pub struct LayeredVfsConfigHost {
    vfs: Arc<Vfs>,
    config_dir: Option<PathBuf>,
    allow_home_writes: bool,
    game_root: Option<PathBuf>,
}

impl LayeredVfsConfigHost {
    pub fn new(vfs: Arc<Vfs>) -> Self {
        Self {
            vfs,
            config_dir: None,
            allow_home_writes: false,
            game_root: None,
        }
    }

    pub fn with_plugin_ini_policy(
        mut self,
        config_dir: Option<PathBuf>,
        allow_home_writes: bool,
        game_root: Option<PathBuf>,
    ) -> Self {
        self.config_dir = config_dir;
        self.allow_home_writes = allow_home_writes;
        self.game_root = game_root;
        self
    }

    fn home_plugins_dir(&self) -> Option<PathBuf> {
        let config_dir = self.config_dir.as_deref()?;
        let parent = config_dir.parent()?;
        Some(parent.join("NVSE").join("Plugins"))
    }
}

impl VfsConfigHost for LayeredVfsConfigHost {
    fn read_config_text(&self, rel_path: &str) -> Result<String, String> {
        let normalized = normalize_config_rel_path(rel_path, false)?;
        let vfs_path = format!("{CONFIG_ROOT}/{normalized}");
        let source = self
            .vfs
            .source_of(&vfs_path)
            .ok_or_else(|| format!("not found: {normalized}"))?;
        if source == "loose" {
            let physical = self
                .vfs
                .loose_path(&vfs_path)
                .ok_or_else(|| format!("not found: {normalized}"))?;
            verify_loose_confined(&self.vfs, &physical, &normalized)?;
        }
        let bytes = self
            .vfs
            .read_at_most(&vfs_path, MAX_CONFIG_FILE_BYTES, MAX_CONFIG_FILE_BYTES)
            .ok_or_else(|| format!("not found: {normalized}"))?
            .map_err(|e| {
                if e.kind() == ErrorKind::FileTooLarge {
                    format!("config file {normalized:?} exceeds {MAX_CONFIG_FILE_BYTES} bytes: {e}")
                } else if e.kind() == ErrorKind::NotFound {
                    format!("not found: {normalized}")
                } else {
                    format!("could not read config file {normalized:?}: {e}")
                }
            })?;
        decode_utf8_text(bytes, &normalized)
    }

    fn list_config_files(&self, rel_dir: &str, recursive: bool) -> Result<Vec<String>, String> {
        let normalized_dir = normalize_config_rel_path(rel_dir, true)?;
        let vfs_folder = if normalized_dir.is_empty() {
            CONFIG_ROOT.to_owned()
        } else {
            format!("{CONFIG_ROOT}/{normalized_dir}")
        };
        let mut dir_prefix = normalize(&vfs_folder);
        if !dir_prefix.ends_with('\\') {
            dir_prefix.push('\\');
        }
        let config_prefix = format!("{CONFIG_ROOT}\\");

        // Retain only the lexicographically smallest MAX_CONFIG_LIST_ENTRIES unique
        // paths in O(limit) memory; Vfs::index deduplicates case-insensitively and
        // compares `\` as `/` so ordering matches forward-slash display paths.
        let files =
            self.vfs
                .collect_smallest_paths_slash(&vfs_folder, MAX_CONFIG_LIST_ENTRIES, |key| {
                    let after_dir = key.strip_prefix(&dir_prefix)?;
                    if after_dir.is_empty() || (!recursive && after_dir.contains('\\')) {
                        return None;
                    }
                    let rel_lower_bs = key.strip_prefix(&config_prefix)?;
                    let rel_lower = rel_lower_bs.replace('\\', "/");
                    if let Some(physical) = self.vfs.loose_path(key) {
                        let rel_from_config =
                            verify_loose_confined(&self.vfs, &physical, &rel_lower).ok()?;
                        Some(format_rel_forward(&rel_from_config).unwrap_or(rel_lower))
                    } else {
                        Some(rel_lower)
                    }
                });
        Ok(files)
    }

    fn plugin_file_exists(&self, filename: &str) -> Result<bool, String> {
        let name = validate_plugin_filename(filename)?;
        if let Some(dir) = self.home_plugins_dir() {
            if find_home_plugin_entry(&dir, &name)?.is_some() {
                return Ok(true);
            }
        }
        let vfs_path = format!("{PLUGINS_ROOT}/{name}");
        Ok(self.vfs.source_of(&vfs_path).is_some())
    }

    fn read_plugin_ini(&self, filename: &str) -> Result<String, String> {
        let name = validate_plugin_ini_filename(filename)?;
        let display = format!("NVSE/Plugins/{name}");
        if let Some(dir) = self.home_plugins_dir() {
            if let Some((path, _)) = find_home_plugin_entry(&dir, &name)? {
                let bytes = read_bounded_disk_file(&path, &display)?;
                return decode_utf8_text(bytes, &display);
            }
        }
        let vfs_path = format!("{PLUGINS_ROOT}/{name}");
        let source = self
            .vfs
            .source_of(&vfs_path)
            .ok_or_else(|| format!("not found: {display}"))?;
        if source == "loose" {
            let physical = self
                .vfs
                .loose_path(&vfs_path)
                .ok_or_else(|| format!("not found: {display}"))?;
            verify_loose_confined_under(&self.vfs, &physical, &display, &["nvse", "plugins"])?;
        }
        let bytes = self
            .vfs
            .read_at_most(&vfs_path, MAX_CONFIG_FILE_BYTES, MAX_CONFIG_FILE_BYTES)
            .ok_or_else(|| format!("not found: {display}"))?
            .map_err(|e| {
                if e.kind() == ErrorKind::FileTooLarge {
                    format!("config file {display:?} exceeds {MAX_CONFIG_FILE_BYTES} bytes: {e}")
                } else if e.kind() == ErrorKind::NotFound {
                    format!("not found: {display}")
                } else {
                    format!("could not read config file {display:?}: {e}")
                }
            })?;
        decode_utf8_text(bytes, &display)
    }

    fn write_plugin_ini(&self, filename: &str, contents: &str) -> Result<(), String> {
        let name = validate_plugin_ini_filename(filename)?;
        if contents.len() > MAX_CONFIG_FILE_BYTES {
            return Err(format!(
                "plugin INI {name:?} exceeds {MAX_CONFIG_FILE_BYTES} bytes"
            ));
        }
        if !self.allow_home_writes {
            return Err("denied: plugin INI writes are disabled".into());
        }
        let config_dir = self
            .config_dir
            .as_deref()
            .ok_or_else(|| "denied: plugin INI config directory is not configured".to_owned())?;
        let target_name = if let Some(dir) = self.home_plugins_dir() {
            if let Some((_, existing_name)) = find_home_plugin_entry(&dir, &name)? {
                validate_plugin_ini_filename(&existing_name)?
            } else {
                name.clone()
            }
        } else {
            name.clone()
        };
        let rel = format!("../NVSE/Plugins/{target_name}");
        fnv_game::mcm_json::write_confined_ini_bytes(
            config_dir,
            &rel,
            contents.as_bytes(),
            self.game_root.as_deref(),
        )
        .map(|_| ())
        .map_err(|e| {
            if e.kind() == ErrorKind::PermissionDenied {
                format!("denied: {e}")
            } else {
                format!("could not write plugin INI {name:?}: {e}")
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn normalize_accepts_valid_relative_paths() {
        assert_eq!(
            normalize_config_rel_path("Example.ini", false).unwrap(),
            "Example.ini"
        );
        assert_eq!(
            normalize_config_rel_path("Pack/addons/sub1/settings.ini", false).unwrap(),
            "Pack/addons/sub1/settings.ini"
        );
        assert_eq!(
            normalize_config_rel_path("Pack\\addons\\sub1\\settings.ini", false).unwrap(),
            "Pack/addons/sub1/settings.ini"
        );
        assert_eq!(normalize_config_rel_path("", true).unwrap(), "");
        assert_eq!(normalize_config_rel_path("Pack/", true).unwrap(), "Pack");
        assert_eq!(
            normalize_config_rel_path("Pack\\sub\\", true).unwrap(),
            "Pack/sub"
        );
    }

    #[test]
    fn normalize_rejects_traversal_absolute_drive_null_and_control() {
        for bad in [
            "",
            "/",
            "\\",
            "/etc/passwd",
            "\\windows\\win.ini",
            "C:\\foo.ini",
            "C:foo.ini",
            "foo.ini:stream",
            "..",
            "../secret.ini",
            "a/../b.ini",
            "a/..",
            ".",
            "./a.ini",
            "a/./b.ini",
            "a//b.ini",
            "a/",
            "foo\0bar.ini",
            "foo\nbar.ini",
            "foo\rbar.ini",
            "foo\x01bar.ini",
            "foo\x1fbar.ini",
            "foo\x7fbar.ini",
        ] {
            assert!(
                normalize_config_rel_path(bad, false).is_err(),
                "expected read path {bad:?} to be rejected"
            );
        }
        for bad_dir in [
            "/", "\\", "/etc", "C:\\dir", "..", "a/../b", "a/..", ".", "a//b", "a\0b", "a\tb",
        ] {
            assert!(
                normalize_config_rel_path(bad_dir, true).is_err(),
                "expected dir path {bad_dir:?} to be rejected"
            );
        }
    }

    #[test]
    fn plugin_filename_validation_rejects_traversal_and_bad_ini_names() {
        for bad in [
            "",
            ".",
            "..",
            "sub/a.ini",
            "sub\\a.ini",
            "a..b.ini",
            "C:a.ini",
            "a.ini:stream",
            "bad\0.ini",
            "bad\n.ini",
        ] {
            assert!(
                validate_plugin_filename(bad).is_err(),
                "expected plugin filename {bad:?} to be rejected"
            );
        }
        for bad_ini in ["plugin.dll", "plugin.txt", ".ini", "noext", "a/b.ini"] {
            assert!(
                validate_plugin_ini_filename(bad_ini).is_err(),
                "expected plugin INI filename {bad_ini:?} to be rejected"
            );
        }
        assert_eq!(validate_plugin_ini_filename("Example.INI").unwrap(), "Example.INI");
        assert_eq!(validate_plugin_filename("Example.dll").unwrap(), "Example.dll");
    }

    #[test]
    fn layered_host_respects_override_priority_and_casing() {
        let base = tempfile::tempdir().unwrap();
        let low = tempfile::tempdir().unwrap();
        let high = tempfile::tempdir().unwrap();

        fs::create_dir_all(base.path().join("config/Pack")).unwrap();
        fs::write(base.path().join("config/base.ini"), "from=base").unwrap();
        fs::write(base.path().join("config/Pack/shared.ini"), "from=base").unwrap();
        fs::write(base.path().join("config/Pack/OnlyBase.ini"), "from=base").unwrap();

        fs::create_dir_all(low.path().join("config/Pack/sub")).unwrap();
        fs::write(low.path().join("config/Pack/shared.ini"), "from=low").unwrap();
        fs::write(low.path().join("config/Pack/sub/deep.ini"), "from=low").unwrap();

        fs::create_dir_all(high.path().join("config/Pack")).unwrap();
        fs::write(
            high.path().join("config/Pack/Shared.INI"),
            "\u{feff}from=high",
        )
        .unwrap();

        let mut vfs = Vfs::open(base.path(), &[]).unwrap();
        vfs.add_loose_root(low.path());
        vfs.add_loose_root(high.path());
        let reader = LayeredVfsConfigHost::new(Arc::new(vfs));

        // Highest layer wins and UTF-8 BOM is stripped.
        assert_eq!(
            reader.read_config_text("pack/shared.ini").unwrap(),
            "from=high"
        );
        assert_eq!(reader.read_config_text("base.ini").unwrap(), "from=base");
        assert_eq!(
            reader.read_config_text("Pack/sub/deep.ini").unwrap(),
            "from=low"
        );
        assert!(reader
            .read_config_text("missing.ini")
            .unwrap_err()
            .starts_with("not found"));

        // Non-recursive root lists only direct files under Data/config/.
        assert_eq!(
            reader.list_config_files("", false).unwrap(),
            vec!["base.ini"]
        );

        // Non-recursive subdir deduplicates case-insensitively keeping winning casing.
        assert_eq!(
            reader.list_config_files("pack", false).unwrap(),
            vec!["Pack/OnlyBase.ini", "Pack/Shared.INI"]
        );

        // Recursive lists sorted forward-slash paths across all layers.
        assert_eq!(
            reader.list_config_files("", true).unwrap(),
            vec![
                "base.ini",
                "Pack/OnlyBase.ini",
                "Pack/Shared.INI",
                "Pack/sub/deep.ini",
            ]
        );
    }

    #[test]
    fn plugin_ini_home_overrides_vfs_and_respects_write_policy() {
        let base = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let vfs_plugins = base.path().join("NVSE/Plugins");
        fs::create_dir_all(&vfs_plugins).unwrap();
        fs::write(vfs_plugins.join("Sample.ini"), "source=vfs\n").unwrap();
        fs::write(vfs_plugins.join("Present.dll"), b"").unwrap();

        let config_dir = home.path().join("mods/Config");
        let home_plugins = home.path().join("mods/NVSE/Plugins");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&home_plugins).unwrap();

        let vfs = Arc::new(Vfs::open(base.path(), &[]).unwrap());
        let ro_host = LayeredVfsConfigHost::new(Arc::clone(&vfs)).with_plugin_ini_policy(
            Some(config_dir.clone()),
            false,
            None,
        );
        assert!(ro_host.plugin_file_exists("Present.dll").unwrap());
        assert!(!ro_host.plugin_file_exists("Absent.dll").unwrap());
        assert_eq!(ro_host.read_plugin_ini("sample.ini").unwrap(), "source=vfs\n");
        assert!(ro_host
            .write_plugin_ini("Sample.ini", "source=home\n")
            .unwrap_err()
            .contains("denied"));

        let rw_host = LayeredVfsConfigHost::new(Arc::clone(&vfs)).with_plugin_ini_policy(
            Some(config_dir),
            true,
            None,
        );
        rw_host
            .write_plugin_ini("Sample.ini", "\u{feff}source=home\n")
            .unwrap();
        assert_eq!(rw_host.read_plugin_ini("Sample.ini").unwrap(), "source=home\n");
        assert!(!rw_host.plugin_file_exists("HomeOnly.ini").unwrap());
        rw_host.write_plugin_ini("HomeOnly.ini", "k=1\n").unwrap();
        assert!(rw_host.plugin_file_exists("HomeOnly.ini").unwrap());

        // Writing inside game_root/Data is refused by confined writer.
        let game_root = tempfile::tempdir().unwrap();
        let game_cfg = game_root.path().join("Data/Config");
        fs::create_dir_all(&game_cfg).unwrap();
        let bad_host = LayeredVfsConfigHost::new(vfs).with_plugin_ini_policy(
            Some(game_cfg),
            true,
            Some(game_root.path().to_path_buf()),
        );
        assert!(bad_host
            .write_plugin_ini("Blocked.ini", "k=1\n")
            .is_err());
    }

    #[test]
    fn plugin_file_exists_ignores_directories_in_home_plugins() {
        let base = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let config_dir = home.path().join("mods/Config");
        let home_plugins = home.path().join("mods/NVSE/Plugins");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(home_plugins.join("Sample.ini")).unwrap();

        let vfs = Arc::new(Vfs::open(base.path(), &[]).unwrap());
        let host = LayeredVfsConfigHost::new(vfs).with_plugin_ini_policy(
            Some(config_dir),
            false,
            None,
        );
        assert!(!host.plugin_file_exists("Sample.ini").unwrap());
        assert!(!host.plugin_file_exists("sample.ini").unwrap());
        assert!(host
            .read_plugin_ini("Sample.ini")
            .unwrap_err()
            .starts_with("not found"));
    }

    #[test]
    fn write_plugin_ini_updates_existing_mixed_case_file_in_place() {
        let base = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let config_dir = home.path().join("mods/Config");
        let home_plugins = home.path().join("mods/NVSE/Plugins");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&home_plugins).unwrap();
        fs::write(home_plugins.join("Sample.ini"), "source=initial\n").unwrap();

        let vfs = Arc::new(Vfs::open(base.path(), &[]).unwrap());
        let rw_host = LayeredVfsConfigHost::new(vfs).with_plugin_ini_policy(
            Some(config_dir),
            true,
            None,
        );
        rw_host
            .write_plugin_ini("sample.ini", "source=updated\n")
            .unwrap();

        let entries: Vec<String> = fs::read_dir(&home_plugins)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["Sample.ini".to_owned()]);
        assert_eq!(
            rw_host.read_plugin_ini("Sample.ini").unwrap(),
            "source=updated\n"
        );
        assert_eq!(
            rw_host.read_plugin_ini("sample.ini").unwrap(),
            "source=updated\n"
        );
    }

    #[test]
    fn layered_host_enforces_size_limit_and_utf8() {
        let base = tempfile::tempdir().unwrap();
        let cfg = base.path().join("config");
        fs::create_dir_all(&cfg).unwrap();

        let exact = vec![b'a'; MAX_CONFIG_FILE_BYTES];
        fs::write(cfg.join("exact.ini"), &exact).unwrap();
        let over = vec![b'b'; MAX_CONFIG_FILE_BYTES + 1];
        fs::write(cfg.join("over.ini"), &over).unwrap();
        fs::write(cfg.join("bad_utf8.ini"), [0xff, 0xfe, 0x80]).unwrap();

        let reader = LayeredVfsConfigHost::new(Arc::new(Vfs::open(base.path(), &[]).unwrap()));
        assert_eq!(
            reader.read_config_text("exact.ini").unwrap().len(),
            MAX_CONFIG_FILE_BYTES
        );
        assert!(reader
            .read_config_text("over.ini")
            .unwrap_err()
            .contains("exceeds"));
        assert!(reader
            .read_config_text("bad_utf8.ini")
            .unwrap_err()
            .contains("not valid UTF-8"));
    }

    #[test]
    fn layered_host_caps_list_entries() {
        let base = tempfile::tempdir().unwrap();
        let overlay = tempfile::tempdir().unwrap();
        let cfg = base.path().join("config/many");
        fs::create_dir_all(cfg.join("a")).unwrap();
        fs::create_dir_all(cfg.join("sub")).unwrap();
        fs::write(cfg.join("a/z.ini"), "").unwrap();
        fs::write(cfg.join("a0.ini"), "").unwrap();
        for i in 0..(MAX_CONFIG_LIST_ENTRIES + 25) {
            fs::write(cfg.join(format!("f_{i:04}.ini")), "").unwrap();
        }
        for i in 0..10 {
            fs::write(cfg.join(format!("sub/nested_{i:04}.ini")), "").unwrap();
        }
        fs::write(cfg.join("z_last.ini"), "").unwrap();

        // Override the first numbered entry with different casing to confirm
        // case-insensitive deduplication preserves winning casing under the cap.
        let ov_cfg = overlay.path().join("config/many");
        fs::create_dir_all(&ov_cfg).unwrap();
        fs::write(ov_cfg.join("F_0000.INI"), "override").unwrap();

        let mut vfs = Vfs::open(base.path(), &[]).unwrap();
        vfs.add_loose_root(overlay.path());
        let reader = LayeredVfsConfigHost::new(Arc::new(vfs));

        // Non-recursive: exact first 1,024 direct files (subdirectories excluded).
        let mut expected_flat = Vec::with_capacity(MAX_CONFIG_LIST_ENTRIES);
        expected_flat.push("many/a0.ini".to_owned());
        expected_flat.push("many/F_0000.INI".to_owned());
        for i in 1..(MAX_CONFIG_LIST_ENTRIES - 1) {
            expected_flat.push(format!("many/f_{i:04}.ini"));
        }
        let flat = reader.list_config_files("many", false).unwrap();
        assert_eq!(flat.len(), MAX_CONFIG_LIST_ENTRIES);
        assert_eq!(flat, expected_flat);
        assert_eq!(reader.list_config_files("many", false).unwrap(), flat);

        // Recursive: `many/a/z.ini` sorts before `many/a0.ini` in forward-slash order
        // ('/' 0x2F < '0' 0x30), proving exact bounded forward-slash ordering.
        let mut expected_rec = Vec::with_capacity(MAX_CONFIG_LIST_ENTRIES);
        expected_rec.push("many/a/z.ini".to_owned());
        expected_rec.push("many/a0.ini".to_owned());
        expected_rec.push("many/F_0000.INI".to_owned());
        for i in 1..(MAX_CONFIG_LIST_ENTRIES - 2) {
            expected_rec.push(format!("many/f_{i:04}.ini"));
        }
        let rec = reader.list_config_files("many", true).unwrap();
        assert_eq!(rec.len(), MAX_CONFIG_LIST_ENTRIES);
        assert_eq!(rec, expected_rec);
        assert_eq!(reader.list_config_files("many", true).unwrap(), rec);
    }

    #[test]
    fn layered_host_rejects_symlink_escape() {
        let base = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.ini");
        fs::write(&secret, "secret=1").unwrap();

        let cfg = base.path().join("config");
        fs::create_dir_all(&cfg).unwrap();
        let link = cfg.join("escape.ini");

        let home_cfg = home.path().join("mods/Config");
        let home_plugins = home.path().join("mods/NVSE/Plugins");
        fs::create_dir_all(&home_cfg).unwrap();
        fs::create_dir_all(&home_plugins).unwrap();
        let plugin_link = home_plugins.join("escape.ini");

        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&secret, &link).is_ok()
            && std::os::unix::fs::symlink(&secret, &plugin_link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&secret, &link).is_ok()
            && std::os::windows::fs::symlink_file(&secret, &plugin_link).is_ok();

        if !linked {
            // Unprivileged Windows hosts may disallow symlink creation.
            return;
        }

        let reader = LayeredVfsConfigHost::new(Arc::new(Vfs::open(base.path(), &[]).unwrap()))
            .with_plugin_ini_policy(Some(home_cfg), false, None);
        let err = reader.read_config_text("escape.ini").unwrap_err();
        assert!(err.contains("escapes") || err.contains("denied"), "{err}");
        assert!(reader.list_config_files("", true).unwrap().is_empty());
        let p_err = reader.read_plugin_ini("escape.ini").unwrap_err();
        assert!(p_err.contains("escapes") || p_err.contains("denied"), "{p_err}");
    }
}
