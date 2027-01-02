//! nvf-play-photo — Play-layer photo mode, camera paths, photo lights, photo folder,
//! and VATS / real-time kill cameras, sitting above `nvf-play` so `nvf-play` has zero
//! dependency on this crate and this crate has zero dependency on `nvforever`.

/// A line to stderr that never panics. Shadows `std::eprintln!` in this crate, as in `nvf-play`.
#[allow(unused_macros)]
macro_rules! eprintln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

pub mod camera_path;
pub mod kill_cam;
pub mod photo_folder;
pub mod photo_lights;
pub mod photo_mode;
pub mod photo_path;
pub mod photo_path_tab;

use bevy::prelude::*;

/// Registers Photo Mode and Kill Camera plugins on top of `nvf_play::PlayPlugin`.
pub struct PlayPhotoPlugin;

impl Plugin for PlayPhotoPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((photo_mode::PhotoModePlugin, kill_cam::KillCamPlugin));
    }
}
