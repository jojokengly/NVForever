//! Code Mods 0.5 preserves the v04 lifecycle and adds gameplay scene imports.
//! Select feature v05 and declare api = "0.5" in codemod.toml.
pub use crate::v04::*;
mod scene_bindings {
    wit_bindgen::generate!({
        path: "wit-v05",
        world: "scene-host",
        generate_all,
    });
}
pub use scene_bindings::nvforever::api::{jobs, scene};
