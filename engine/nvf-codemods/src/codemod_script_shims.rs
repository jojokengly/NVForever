//! Engine-side bridge for generic CodeMod API 0.4 script-extender DLL stem shims.
//!
//! Zero mod-specific identifiers live here: any CodeMod declaring a DLL shim
//! registers and retires it through [`EngineScriptShimsHost`].

use fnv_codemod::modifiers::OwnerScope;
use fnv_codemod::script_shims::{normalize_dll_shim_name, ScriptShimsHost};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

/// Reference-counted engine adapter implementing [`ScriptShimsHost`].
///
/// Tracks normalized lowercase DLL stems per [`OwnerScope`] so a shim remains
/// registered in [`fnv_extender::nvse_plugins`] as long as at least one active
/// owner holds it, and is unregistered immediately when its last owner retires.
#[derive(Clone, Default)]
pub struct EngineScriptShimsHost {
    owners: Arc<Mutex<BTreeMap<OwnerScope, BTreeSet<String>>>>,
}

impl EngineScriptShimsHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop all tracked owner registrations and clear runtime DLL shims.
    pub fn clear_all(&self) {
        let mut guard = self.owners.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();
        fnv_extender::nvse_plugins::clear_dll_shims();
    }
}

impl ScriptShimsHost for EngineScriptShimsHost {
    fn register_dll_shim(&self, owner: &OwnerScope, name: &str) -> Result<(), String> {
        let norm = normalize_dll_shim_name(name)?;
        let mut guard = self.owners.lock().unwrap_or_else(|e| e.into_inner());
        guard.entry(owner.clone()).or_default().insert(norm.clone());
        fnv_extender::nvse_plugins::register_dll_shim(&norm);
        Ok(())
    }

    fn retire_owner(&self, owner: &OwnerScope) {
        let mut guard = self.owners.lock().unwrap_or_else(|e| e.into_inner());
        let Some(removed) = guard.remove(owner) else {
            return;
        };
        for name in removed {
            let still_held = guard.values().any(|shims| shims.contains(&name));
            if !still_held {
                fnv_extender::nvse_plugins::unregister_dll_shim(&name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_codemod::modifiers::{InstanceGeneration, SessionEpoch, TierKind};
    use fnv_extender::nvse_plugins::is_dll_shim_registered;

    static SHIM_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn owner(mod_id: &str, generation: u64) -> OwnerScope {
        OwnerScope::new(
            SessionEpoch::FIRST,
            mod_id,
            InstanceGeneration(generation),
            TierKind::Gameplay,
        )
    }

    #[test]
    fn script_shims_reference_count_across_multiple_owners() {
        let _lock = SHIM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let host = EngineScriptShimsHost::new();
        host.clear_all();

        let owner_a = owner("mod.alpha", 1);
        let owner_b = owner("mod.beta", 1);
        let owner_c = owner("mod.alpha", 2);

        host.register_dll_shim(&owner_a, "SamplePlugin.DLL").unwrap();
        assert!(is_dll_shim_registered("sampleplugin"));
        assert!(is_dll_shim_registered("SAMPLEPLUGIN"));

        // Second owner registers the same shim under a different case.
        host.register_dll_shim(&owner_b, "SAMPLEPLUGIN").unwrap();
        host.register_dll_shim(&owner_b, "ExtraShim").unwrap();
        assert!(is_dll_shim_registered("extrashim"));

        // Retiring owner A keeps the shared shim alive for owner B.
        host.retire_owner(&owner_a);
        assert!(is_dll_shim_registered("sampleplugin"));
        assert!(is_dll_shim_registered("extrashim"));

        // Hot-reload style overlapping generation C keeps the shared shim alive after B retires.
        host.register_dll_shim(&owner_c, "sampleplugin").unwrap();
        host.retire_owner(&owner_b);
        assert!(is_dll_shim_registered("sampleplugin"));
        assert!(!is_dll_shim_registered("extrashim"));

        // Retiring the final owner removes the shared shim.
        host.retire_owner(&owner_c);
        assert!(!is_dll_shim_registered("sampleplugin"));

        // Retiring an unknown owner is a safe no-op.
        host.retire_owner(&owner("mod.absent", 99));

        host.clear_all();
    }

    #[test]
    fn script_shims_reject_invalid_names_and_clear_all_resets_registry() {
        let _lock = SHIM_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let host = EngineScriptShimsHost::new();
        host.clear_all();

        let owner_a = owner("mod.alpha", 1);
        assert!(host.register_dll_shim(&owner_a, "").is_err());
        assert!(host.register_dll_shim(&owner_a, "bad/name").is_err());
        assert!(host.register_dll_shim(&owner_a, "bad.name.dll").is_err());
        assert!(host.register_dll_shim(&owner_a, "a.txt").is_err());

        host.register_dll_shim(&owner_a, "ValidShim").unwrap();
        assert!(is_dll_shim_registered("validshim"));

        host.clear_all();
        assert!(!is_dll_shim_registered("validshim"));
    }
}
