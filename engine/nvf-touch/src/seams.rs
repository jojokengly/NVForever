//! Shared ECS types. Both sides read the same live visibility and screen claim.
use bevy::prelude::*;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScreenShown;

/// Sampled by the host before touch input, including when the rig disappears.
#[derive(Resource, Default, PartialEq)]
pub struct ArmState {
    pub root: Option<Entity>,
    pub clip_missing: bool,
}

#[cfg(target_os = "android")]
#[derive(Resource, Clone, Copy)]
pub struct Activity(pub fn(&str, Option<&str>) -> Result<String, String>);

/// Viewport-space pixel obstacle rectangles published by visible touch controls so the
/// overlay evaluates its full panel footprint against all HUD buttons [#7982].
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct TouchHudObstacles {
    pub window_size: Vec2,
    pub rects: Vec<Rect>,
}

/// Render visibility of a player mesh under the script's slot mask. The ordinary
/// visibility remains writable by the NIF mirror and the Pip-Boy lights while masked.
#[derive(Component)]
pub struct BipedShape {
    slots: u32,
    pub unmasked: Option<Visibility>,
}

impl BipedShape {
    pub fn new(slots: u32) -> Self {
        Self { slots, unmasked: None }
    }

    pub fn slots(&self) -> u32 {
        self.slots
    }

    pub fn hidden(&self, mask: u32) -> bool {
        self.slots & mask != 0
    }

    pub fn unmasked_visibility(&self) -> Option<Visibility> {
        self.unmasked
    }

    /// Save a visibility write while the slot mask owns the rendered component.
    /// The caller writes Visibility directly when this returns false.
    pub fn remember_visibility(&mut self, want: Visibility) -> bool {
        if let Some(unmasked) = &mut self.unmasked {
            *unmasked = want;
            true
        } else {
            false
        }
    }
}

/// The full slot mask sampled before input and used for the rest of the frame.
#[derive(Resource, Default, PartialEq, Eq)]
pub struct FrameBipedMask(pub u32);
