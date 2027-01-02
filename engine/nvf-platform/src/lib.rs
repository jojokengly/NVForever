#![recursion_limit = "256"]

//! Host platform integration, settings registration, quality presets & adaptive governor,
//! memory budgets, crash/native-crash handling, Android runtime modules, DLSS download UI,
//! process handoff and live visual preset editor.
//!
//! Strictly independent of `nvforever` (`tests/no_host.rs` enforces zero path to `nvforever`
//! in `engine/Cargo.lock`).

/// Console lines written before the log plugin is up, redacted like every logged line.
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($t:tt)*) => {
        $crate::crash::eprint_line(format_args!($($t)*))
    };
}

pub mod seams;

#[cfg(target_os = "android")]
pub mod android;
#[cfg(any(target_os = "android", test, feature = "test-support"))]
pub mod android_controller;
#[cfg(any(target_os = "android", test))]
pub mod android_loading;
#[cfg(any(target_os = "android", test))]
pub mod android_render_admission;
#[cfg(any(target_os = "android", test))]
pub mod android_render_diagnostics;
pub mod crash;
pub mod dlss_download;
pub mod handoff;
pub mod log_queue;
pub mod memory_budget;
pub mod mobile_performance_policy;
pub mod native_crash;
#[cfg(target_os = "linux")]
pub mod native_crash_unix;
pub mod preset_editor;
pub mod quality;
pub mod quality_governor;
pub mod quality_probe;
pub mod settings;
pub mod tone_presets;
pub mod upscaler;
