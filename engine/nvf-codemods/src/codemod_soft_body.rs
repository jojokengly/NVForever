//! Engine-side bridge for generic CodeMod API 0.4 soft-body physics profiles.
//!
//! Zero mod-specific identifiers live here: any soft-body CodeMod may publish a
//! [`fnv_codemod::soft_body::SoftBodyProfile`] through [`SoftBodyBridgeResource`].

use bevy::prelude::Resource;
use fnv_codemod::soft_body::{SharedSoftBodyBridge, SoftBodySnapshot, SoftBodyStats};
use std::sync::Arc;

/// Shared Bevy resource exposing the active CodeMod host's [`SharedSoftBodyBridge`].
#[derive(Resource, Clone, Default)]
pub struct SoftBodyBridgeResource(pub Arc<SharedSoftBodyBridge>);

impl SoftBodyBridgeResource {
    pub fn new() -> Self {
        Self(Arc::new(SharedSoftBodyBridge::new()))
    }

    pub fn revision(&self) -> u64 {
        self.0.revision()
    }

    pub fn snapshot(&self) -> SoftBodySnapshot {
        self.0.snapshot()
    }

    pub fn publish_stats(&self, stats: SoftBodyStats) {
        self.0.publish_stats(stats);
    }

    pub fn clear_all(&self) {
        self.0.clear_all();
    }
}
