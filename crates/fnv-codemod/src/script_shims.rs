// SPDX-License-Identifier: MIT OR Apache-2.0
//! Generic host contract for registering script-extender DLL stem shims
//! (`nvforever:api/script-shims@0.4.0`, gated by `script.functions`).

use crate::modifiers::OwnerScope;

/// Validate and normalize a script-extender DLL shim name.
///
/// Trims surrounding whitespace, strips an optional case-insensitive `.dll`
/// suffix, converts to ASCII lowercase, and requires `1..=64` characters in
/// `[a-z0-9_-]`.
pub fn normalize_dll_shim_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stem = lower.strip_suffix(".dll").unwrap_or(&lower);
    if stem.is_empty() || stem.len() > 64 {
        return Err("DLL shim name must be 1..=64 characters long".into());
    }
    if !stem
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err("DLL shim name must contain only ASCII letters, digits, '_' or '-'".into());
    }
    Ok(stem.to_owned())
}

/// Host capability backing `nvforever:api/script-shims@0.4.0`.
pub trait ScriptShimsHost: Send + Sync {
    fn register_dll_shim(&self, owner: &OwnerScope, name: &str) -> Result<(), String>;
    fn retire_owner(&self, owner: &OwnerScope);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_dll_shim_name_accepts_and_rejects_expected_inputs() {
        assert_eq!(
            normalize_dll_shim_name("  My_Plugin-01.DLL ").unwrap(),
            "my_plugin-01"
        );
        assert_eq!(normalize_dll_shim_name("alpha").unwrap(), "alpha");
        let max = "a".repeat(64);
        assert_eq!(normalize_dll_shim_name(&max).unwrap(), max);

        for bad in [
            "",
            "   ",
            ".dll",
            "a.txt",
            "a/b",
            "a\\b",
            "has space",
            "bad.name.dll",
            &"a".repeat(65),
        ] {
            assert!(
                normalize_dll_shim_name(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }
}
