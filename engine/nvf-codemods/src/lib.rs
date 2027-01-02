//! Code Mods bridges sitting above `nvf-play` (#9334).
//!
//! `nvf-play` has zero dependency on `fnv-codemod` or `wasmtime`; it exposes dependency-inverted
//! hook seams in `nvf_play::codemod_hooks`. This crate holds the 21 `codemod_*` bridge modules
//! and `CodemodsPlugin`, which wires all bridges and hook implementations on top of `nvf-play`.

pub mod codemod_audio_live;
pub mod codemod_barrier;
pub mod codemod_p2a;
pub mod codemod_p2b;
pub mod codemod_p2b1;
pub mod codemod_p2c;
pub mod codemod_p2c1;
pub mod codemod_p2d;
pub mod codemod_p3_1_assets;
pub mod codemod_p3a;
pub mod codemod_p3b;
pub mod codemod_p3c;
pub mod codemod_p3e;
pub mod codemod_p3f;
pub mod codemod_p3g;
pub mod codemod_p3h;
pub mod codemod_p4a;
pub mod codemod_p4b;
pub mod codemod_p4c_bridge;
pub mod codemod_p4c_procedural;
pub mod codemod_p4c_world;
pub mod codemod_script_shims;
pub mod codemod_soft_body;
pub mod codemods;
pub mod hooks_impl;

#[cfg(all(feature = "test-support", any(test, feature = "test-support")))]
pub mod codemod_save_fixture;

#[cfg(test)]
mod save_codemod_tests;

pub use hooks_impl::{install_launch, CodemodsPlugin};

#[cfg(test)]
mod play_tests;
