//! Equipment imports alongside the existing scene and gameplay interfaces.
pub use crate::v05::*;
mod equipment_bindings {
    wit_bindgen::generate!({
        path: "wit-v06",
        world: "equipment-host",
        generate_all,
    });
}
pub use equipment_bindings::nvforever::api::equipment;
