// SPDX-License-Identifier: MIT OR Apache-2.0
//! Scoped read-only reader for files under `Data/config/` through NVForever's
//! layered VFS (`vfs-config@0.4.0`, gated on `game.read`).

use fnv_vfs::{normalize, Vfs};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Maximum UTF-8 file size returned by `vfs-config.read-text` (1 MiB).
pub const MAX_CONFIG_FILE_BYTES: usize = 1024 * 1024;

/// Maximum number of entries returned by `vfs-config.list-files`.
pub const MAX_CONFIG_LIST_ENTRIES: usize = 1024;

const CONFIG_ROOT: &str = "config";

/// Read-only host capability backing `nvforever:api/vfs-config@0.4.0`.
pub trait VfsConfigHost: Send + Sync {
    /// Read a UTF-8 text file relative to `Data/config/`.
    fn read_config_text(&self, rel_path: &str) -> Result<String, String>;

    /// List forward-slash file paths relative to `Data/config/` under `rel_dir`.
    fn list_config_files(&self, rel_dir: &str, recursive: bool) -> Result<Vec<String>, String>;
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

fn decode_utf8_text(bytes: Vec<u8>, rel_path: &str) -> Result<String, String> {
    let text = String::from_utf8(bytes)
        .map_err(|e| format!("config file {rel_path:?} is not valid UTF-8: {e}"))?;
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

/// Find the owning loose layer's `config` directory for `physical`, searching
/// from highest precedence to lowest.
fn find_layer_config_root(vfs: &Vfs, physical: &Path) -> Option<PathBuf> {
    for layer_root in vfs.loose_roots().iter().rev() {
        let Ok(rel) = physical.strip_prefix(layer_root) else {
            continue;
        };
        let Some(Component::Normal(first)) = rel.components().next() else {
            continue;
        };
        if first.to_string_lossy().eq_ignore_ascii_case(CONFIG_ROOT) {
            return Some(layer_root.join(first));
        }
    }
    None
}

/// Verify that a loose file under a VFS layer resolves inside that layer's
/// `config/` directory (blocking symlink escapes outside `config/`).
/// Returns the relative path from that `config/` root preserving winning casing.
fn verify_loose_confined(
    vfs: &Vfs,
    physical: &Path,
    display_path: &str,
) -> Result<PathBuf, String> {
    let config_root = find_layer_config_root(vfs, physical).ok_or_else(|| {
        format!("denied: config file {display_path:?} is outside layer config root")
    })?;
    let rel_from_config = physical
        .strip_prefix(&config_root)
        .map_err(|_| format!("denied: config file {display_path:?} is outside layer config root"))?
        .to_path_buf();
    let canon_config = std::fs::canonicalize(&config_root)
        .map_err(|e| format!("denied: could not resolve config root for {display_path:?}: {e}"))?;
    let canon_file = std::fs::canonicalize(physical)
        .map_err(|e| format!("denied: could not resolve config file {display_path:?}: {e}"))?;
    if !canon_file.starts_with(&canon_config) {
        return Err(format!(
            "denied: config file {display_path:?} escapes layer config directory"
        ));
    }
    Ok(rel_from_config)
}

/// Read-only [`VfsConfigHost`] backed by NVForever's mounted layered [`Vfs`].
///
/// Honors active mod layers, loose-over-archive precedence, and base
/// `Data/config/`. Rejects symlink escapes outside each layer's `config/` root,
/// files larger than [`MAX_CONFIG_FILE_BYTES`], and invalid UTF-8.
#[derive(Clone)]
pub struct LayeredVfsConfigHost {
    vfs: Arc<Vfs>,
}

impl LayeredVfsConfigHost {
    pub fn new(vfs: Arc<Vfs>) -> Self {
        Self { vfs }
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
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.ini");
        fs::write(&secret, "secret=1").unwrap();

        let cfg = base.path().join("config");
        fs::create_dir_all(&cfg).unwrap();
        let link = cfg.join("escape.ini");

        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&secret, &link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&secret, &link).is_ok();

        if !linked {
            // Unprivileged Windows hosts may disallow symlink creation.
            return;
        }

        let reader = LayeredVfsConfigHost::new(Arc::new(Vfs::open(base.path(), &[]).unwrap()));
        let err = reader.read_config_text("escape.ini").unwrap_err();
        assert!(err.contains("escapes") || err.contains("denied"), "{err}");
        assert!(reader.list_config_files("", true).unwrap().is_empty());
    }
}
