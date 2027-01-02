//! Code Mods 0.6. Always resolve the worn unit against the game on the
//! gameplay thread. A guest-supplied form ID alone never selects a copy.
use super::{gameplay, ownership, Data, ErrorCode, Game, Host};
use crate::phase5::{Attachment, Command, IdentifiedEquipment, Loadout};
use fnv_sim::FormId;

wasmtime::component::bindgen!({
    path: "../../schemas/codemod/wit-v06",
    world: "equipment-host",
    imports: {default: async},
});
use nvforever::api::equipment as api;

fn vector(v: api::Vector) -> [f32; 3] {
    [v.x, v.y, v.z]
}
fn mount(p: api::Mount) -> Attachment {
    Attachment {
        pos: vector(p.pos),
        forward: vector(p.forward),
        up: vector(p.up),
        radius: p.radius,
    }
}
fn decode(p: api::Loadout) -> Result<Loadout, String> {
    if p.instance.len() != 32 || !p.instance.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid equipment identity".into());
    }
    let parts = Loadout {
        weapon: p.weapon,
        mods: u8::try_from(p.mods).map_err(|_| "invalid native mods")?,
        instance: u128::from_str_radix(&p.instance, 16)
            .map_err(|_| "invalid equipment identity")?
            .to_be_bytes(),
        damage: p.damage,
        recoil: p.recoil,
        spread: p.spread,
        optic: p.optic.map(mount),
        open_sight: p.open_sight,
        grip: p.grip.map(mount),
        sight_fov: p.sight_fov,
    };
    parts.validate()?;
    Ok(parts)
}
impl Data {
    fn allow_equipment(&self) -> Result<(), String> {
        if self.api < crate::ApiVersion::V06 || self.motion {
            return Err("equipment requires 0.6 gameplay".into());
        }
        self.v031_stage("equipment", "game.write", true)
            .map_err(|e| e.message)?;
        self.permit("game.read").map_err(|e| e.message)?;
        self.permit("anim.play").map_err(|e| e.message)?;
        if self.scope.state().scene().is_none() {
            return Err("equipment provider unavailable".into());
        }
        Ok(())
    }
    fn equip(&mut self, parts: Option<Loadout>) -> Result<(), String> {
        let owner = self.scope.owner.clone();
        self.scope
            .state()
            .record_scene(&owner, Command::Equip(parts))
    }
}
impl api::Host for Data {
    async fn identity(&mut self, weapon: u32) -> Result<String, String> {
        self.allow_equipment()?;
        let (id, newly_tagged) = self
            .game("game.write", move |g| {
                let w = FormId(weapon);
                let invalid =
                    || gameplay::error(ErrorCode::InvalidArg, "expected a single equipped weapon");
                if g.data.sig(w).as_ref() != Some(b"WEAP") {
                    return Err(invalid());
                }
                let inv = g
                    .world
                    .inspect_inventory(FormId::PLAYER_REF)
                    .map_err(|_| invalid())?;
                if let Some(id) = inv.equipment_id(w) {
                    return Ok((id, None));
                }
                if !inv.is_equipped(w) {
                    return Err(invalid());
                }
                let (mods, condition) = inv
                    .groups()
                    .find(|(item, extra, _)| *item == w && extra.equipped)
                    .map(|(_, extra, _)| (extra.mods, extra.condition_or_whole()))
                    .ok_or_else(invalid)?;
                let mut id = [0u8; 16];
                getrandom::fill(&mut id)
                    .map_err(|_| gameplay::error(ErrorCode::Failed, "identity unavailable"))?;
                if id == [0; 16] {
                    return Err(invalid());
                }
                let assigned = g
                    .world
                    .inventory_mut(FormId::PLAYER_REF)
                    .map_err(|_| invalid())?
                    .identify_equipped(w, id)
                    .ok_or_else(invalid)?;
                Ok((
                    assigned,
                    Some(IdentifiedEquipment {
                        item: weapon,
                        mods,
                        condition,
                        equipment_id: assigned,
                    }),
                ))
            })
            .await
            .map_err(|e| e.message)?;
        if let Some(event) = newly_tagged {
            if let Some(scene) = self.scope.state().scene() {
                scene.record_identified_equipment(event);
            }
        }
        Ok(format!("{:032x}", u128::from_be_bytes(id)))
    }
    async fn set(&mut self, parts: api::Loadout) -> Result<(), String> {
        self.allow_equipment()?;
        let v = decode(parts)?;
        self.game("game.read", move |g| {
            if g.data.sig(FormId(v.weapon)).as_ref() != Some(b"WEAP")
                || !g
                    .world
                    .inspect_inventory(FormId::PLAYER_REF)
                    .is_ok_and(|i| v.matches(i))
            {
                return Err(gameplay::error(
                    ErrorCode::InvalidArg,
                    "weapon or native attachments changed",
                ));
            }
            Ok(())
        })
        .await
        .map_err(|e| e.message)?;
        self.equip(Some(v))
    }
    async fn clear(&mut self) -> Result<(), String> {
        self.allow_equipment()?;
        self.equip(None)
    }
}
impl Host {
    pub(super) fn refresh_equipment(&self, game: &Game<'_>) {
        let scene = ownership::lock(&self.scope).scene();
        if let Some(scene) = scene {
            scene.refresh_equipment(|| game.world.inspect_inventory(FormId::PLAYER_REF).ok());
        }
    }
}
