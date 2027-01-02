//! Touch controls and shared posed-device pointer projection.
pub mod seams;
pub mod projection;
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
mod touch;
pub use touch::{TouchControlsPlugin, TouchInputSystems, TouchVisual, pipboy_model};
#[cfg(feature = "test-support")]
pub use touch::overlay_test_support;
