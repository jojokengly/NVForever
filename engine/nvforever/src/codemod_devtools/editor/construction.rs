//! [design] Restore the environment of an open-air room.
use super::*;
use nvf_play::codemod_p2a::fnv_codemod::phase3b;

pub(super) fn open_air(scene: &Scene, owner: &str, key: &str) -> Result<(), String> {
    use nvf_play::codemod_p3b::{EnvironmentKind, EnvironmentSpec};
    use phase3b::Phase3bHost;
    let bridge = scene.builder.as_deref().ok_or("Room bridge unavailable")?;
    let r = bridge
        .snapshot_interiors()
        .1
        .into_iter()
        .find(|r| r.owner.mod_id.as_ref() == owner && r.spec.cell_key == key)
        .ok_or("Room not available")?;
    bridge.set_cell_environment(
        &r.owner,
        r.token,
        EnvironmentSpec {
            kind: EnvironmentKind::Exterior,
            climate: None,
        },
    )?;
    Ok(())
}
