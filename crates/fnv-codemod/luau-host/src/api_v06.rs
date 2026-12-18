//! Code Mods 0.6 modular equipment. Opaque IDs always stay strings.
use crate::api_v03::parse_vec3;
use mlua::{Lua, MultiValue, Result, Table, Value};
use nvforever_codemod::v06::equipment as api;

fn mount(t: Table) -> Result<api::Mount> {
    let vec = |key| -> Result<api::Vector> {
        let v = parse_vec3(&t.get::<Value>(key)?, key)?;
        Ok(api::Vector {
            x: v.x,
            y: v.y,
            z: v.z,
        })
    };
    Ok(api::Mount {
        pos: vec("pos")?,
        forward: vec("forward")?,
        up: vec("up")?,
        radius: t.get::<Option<f32>>("radius")?.unwrap_or(0.1),
    })
}

fn reply(lua: &Lua, result: std::result::Result<Option<String>, String>) -> Result<MultiValue> {
    match result {
        Ok(value) => Ok(MultiValue::from_iter([match value {
            Some(s) => Value::String(lua.create_string(s)?),
            None => Value::Boolean(true),
        }])),
        Err(message) => {
            let err = lua.create_table()?;
            err.set("code", "equipment")?;
            err.set("message", message)?;
            Ok(MultiValue::from_iter([Value::Nil, Value::Table(err)]))
        }
    }
}
pub fn install(lua: &Lua) -> Result<()> {
    let equipment = lua.create_table()?;
    equipment.set(
        "identity",
        lua.create_function(|lua, weapon: u32| reply(lua, api::identity(weapon).map(Some)))?,
    )?;
    equipment.set(
        "clear",
        lua.create_function(|lua, ()| reply(lua, api::clear().map(|_| None)))?,
    )?;
    equipment.set(
        "set",
        lua.create_function(|lua, t: Table| {
            let cfg = api::Loadout {
                weapon: t.get("weapon")?,
                instance: t.get("instance")?,
                mods: t.get::<Option<u32>>("mods")?.unwrap_or_default(),
                damage: t.get::<Option<f32>>("damage")?.unwrap_or(1.),
                recoil: t.get::<Option<f32>>("recoil")?.unwrap_or(1.),
                spread: t.get::<Option<f32>>("spread")?.unwrap_or(1.),
                sight_fov: t.get::<Option<f32>>("sight_fov")?.unwrap_or(25.),
                open_sight: t.get::<Option<bool>>("open_sight")?.unwrap_or(false),
                optic: t.get::<Option<Table>>("optic")?.map(mount).transpose()?,
                grip: t.get::<Option<Table>>("grip")?.map(mount).transpose()?,
            };
            reply(lua, api::set(&cfg).map(|_| None))
        })?,
    )?;
    lua.globals()
        .get::<Table>("nvf")?
        .set("equipment", equipment.clone())?;
    lua.globals().set("equipment", equipment)
}
