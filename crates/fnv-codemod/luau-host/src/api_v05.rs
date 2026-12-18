//! Code Mods 0.5. Avoid precision loss by preserving opaque scene IDs as
//! strings. Owned camera and prop handles still use their original userdata.
use crate::api_v02::{handle, multi_ok_unit};
use crate::api_v03::{extract_render_fx_handle, parse_vec3};
use mlua::{Error, Lua, MultiValue, Result, Table, Value};
use nvforever_codemod::v05::scene as api;

fn id(n: u64) -> String {
    format!("{n:016x}")
}
fn parse(s: &str) -> Result<u64> {
    if s.len() != 16 {
        return Err(Error::runtime("expected scene identifier"));
    }
    u64::from_str_radix(s, 16).map_err(Error::external)
}
fn vector(lua: &Lua, v: api::Vector) -> Result<Table> {
    let t = lua.create_table()?;
    t.set("x", v.x)?;
    t.set("y", v.y)?;
    t.set("z", v.z)?;
    Ok(t)
}
fn xyz(v: Value) -> Result<api::Vector> {
    let v = parse_vec3(&v, "vector")?;
    Ok(api::Vector {
        x: v.x,
        y: v.y,
        z: v.z,
    })
}
fn pose(lua: &Lua, p: api::Pose) -> Result<Table> {
    let t = lua.create_table()?;
    for (key, v) in [
        ("pos", p.pos),
        ("right", p.right),
        ("up", p.up),
        ("forward", p.forward),
    ] {
        t.set(key, vector(lua, v)?)?;
    }
    Ok(t)
}
fn model(lua: &Lua, m: api::ModelInfo) -> Result<Table> {
    let t = lua.create_table()?;
    t.set("id", id(m.id))?;
    t.set("reference", m.reference)?;
    t.set("frame", m.frame as f64)?;
    t.set("form", m.form)?;
    t.set("asset", m.asset)?;
    t.set("editor_id", m.editor_id)?;
    t.set("scoped", m.scoped)?;
    t.set("drawn", m.drawn)?;
    t.set("aiming", m.aiming)?;
    t.set("optic", m.optic.map(id))?;
    t.set("sight", m.sight.map(id))?;
    t.set("radius", m.radius)?;
    t.set("mods", m.mods)?;
    Ok(t)
}
fn node(lua: &Lua, n: api::NodeInfo) -> Result<Table> {
    let t = lua.create_table()?;
    t.set("id", id(n.id))?;
    t.set("parent", n.parent.map(id))?;
    t.set("name", n.name)?;
    t.set("mesh", n.mesh)?;
    t.set("local", pose(lua, n.local)?)?;
    t.set("world", pose(lua, n.world)?)?;
    t.set("camera", pose(lua, n.camera)?)?;
    if let Some(b) = n.extent {
        let e = lua.create_table()?;
        e.set("min", vector(lua, b.min)?)?;
        e.set("max", vector(lua, b.max)?)?;
        t.set("extent", e)?;
    }
    Ok(t)
}
fn fail(lua: &Lua, msg: String) -> Result<MultiValue> {
    let e = lua.create_table()?;
    e.set("message", msg)?;
    e.set("code", "scene")?;
    Ok(MultiValue::from_iter([Value::Nil, Value::Table(e)]))
}
fn data(lua: &Lua, r: std::result::Result<Option<Table>, String>) -> Result<MultiValue> {
    match r {
        Ok(t) => Ok(MultiValue::from_iter([t
            .map(Value::Table)
            .unwrap_or(Value::Nil)])),
        Err(e) => fail(lua, e),
    }
}
fn unit(lua: &Lua, r: std::result::Result<(), String>) -> Result<MultiValue> {
    match r {
        Ok(()) => multi_ok_unit(),
        Err(e) => fail(lua, e),
    }
}
fn binding(k: &str, v: &Value) -> Result<(api::BindingKind, u64)> {
    use api::BindingKind::*;
    if k == "prop" {
        return Ok((Prop, handle(v)?.token));
    }
    let kind = match k {
        "optic" => Optic,
        "surface" => Surface,
        "camera" => Camera,
        _ => return Err(Error::runtime("expected prop, camera, optic or surface")),
    };
    Ok((kind, extract_render_fx_handle(v)?.token))
}

pub fn install(lua: &Lua) -> Result<()> {
    let s = lua.create_table()?;
    s.set(
        "model",
        lua.create_function(|lua, r: Option<u32>| match api::model(r.unwrap_or(0x14)) {
            Ok(m) => data(lua, Ok(m.map(|m| model(lua, m)).transpose()?)),
            Err(e) => fail(lua, e),
        })?,
    )?;
    s.set(
        "unwatch",
        lua.create_function(|lua, r: u32| unit(lua, api::unwatch(r)))?,
    )?;
    s.set(
        "node",
        lua.create_function(|lua, (m, n): (String, String)| {
            match api::node(parse(&m)?, parse(&n)?) {
                Ok(n) => data(lua, Ok(Some(node(lua, n)?))),
                Err(e) => fail(lua, e),
            }
        })?,
    )?;
    s.set(
        "find",
        lua.create_function(|lua, (m, name): (String, String)| {
            match api::find(parse(&m)?, &name) {
                Ok(n) => data(lua, Ok(n.map(|v| node(lua, v)).transpose()?)),
                Err(e) => fail(lua, e),
            }
        })?,
    )?;
    s.set(
        "nodes",
        lua.create_function(
            |lua, (m, start, count): (String, Option<u32>, Option<u32>)| match api::nodes(
                parse(&m)?,
                start.unwrap_or(0),
                count.unwrap_or(64),
            ) {
                Ok(rows) => {
                    let seq = lua.create_table()?;
                    for (i, n) in rows.into_iter().enumerate() {
                        seq.raw_set(i + 1, node(lua, n)?)?
                    }
                    data(lua, Ok(Some(seq)))
                }
                Err(e) => fail(lua, e),
            },
        )?,
    )?;
    s.set(
        "raycast",
        lua.create_function(
            |lua, (m, o, d, max): (String, Value, Value, f32)| match api::raycast(
                parse(&m)?,
                xyz(o)?,
                xyz(d)?,
                max,
            ) {
                Ok(Some(h)) => {
                    let t = lua.create_table()?;
                    t.set("node", id(h.node))?;
                    t.set("point", vector(lua, h.point)?)?;
                    t.set("normal", vector(lua, h.normal)?)?;
                    t.set("distance", h.distance)?;
                    data(lua, Ok(Some(t)))
                }
                Ok(None) => data(lua, Ok(None)),
                Err(e) => fail(lua, e),
            },
        )?,
    )?;
    s.set(
        "define",
        lua.create_function(|lua, (asset, t): (String, Table)| {
            unit(
                lua,
                api::define(
                    &asset,
                    &api::Socket {
                        name: t.get("name")?,
                        pos: xyz(t.get("pos")?)?,
                        forward: xyz(t.get("forward")?)?,
                        up: xyz(t.get("up")?)?,
                        radius: t.get("radius")?,
                    },
                ),
            )
        })?,
    )?;
    s.set(
        "undefine",
        lua.create_function(|lua, (a, n): (String, String)| unit(lua, api::undefine(&a, &n)))?,
    )?;
    type Args = (String, Value, String, String, Option<Value>, Option<i32>);
    s.set(
        "bind",
        lua.create_function(|lua, (k, h, m, n, o, p): Args| {
            let (kind, handle) = binding(&k, &h)?;
            let offset = o.map(xyz).transpose()?.unwrap_or(api::Vector {
                x: 0.,
                y: 0.,
                z: 0.,
            });
            unit(
                lua,
                api::bind(api::Constraint {
                    kind,
                    handle,
                    model: parse(&m)?,
                    node: parse(&n)?,
                    offset,
                    priority: p.unwrap_or(0),
                }),
            )
        })?,
    )?;
    s.set(
        "unbind",
        lua.create_function(|lua, (k, h): (String, Value)| {
            let (k, h) = binding(&k, &h)?;
            unit(lua, api::unbind(k, h))
        })?,
    )?;
    s.set(
        "bound",
        lua.create_function(|lua, (k, h): (String, Value)| {
            let (k, h) = binding(&k, &h)?;
            match api::bound(k, h) {
                Ok(v) => Ok(MultiValue::from_iter([Value::Boolean(v)])),
                Err(e) => fail(lua, e),
            }
        })?,
    )?;
    lua.globals().get::<Table>("nvf")?.set("scene", s.clone())?;
    lua.globals().set("scene", s)
}
