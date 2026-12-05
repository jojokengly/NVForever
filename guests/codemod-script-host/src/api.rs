// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::payload;
use nvforever_codemod::{
    actors, config, events, globals, hooks, inventory, log, quests, random, script, storage, types,
    ui,
};
use piccolo::{Callback, CallbackReturn, Context, Error, FromValue, IntoValue, Table, Value};

fn host<'gc, T>(result: Result<T, types::Error>) -> Result<T, Error<'gc>> {
    result.map_err(|e| anyhow::anyhow!("{:?}: {}", e.code, e.message).into())
}

fn text<'gc>(value: piccolo::String<'gc>) -> Result<&'gc str, Error<'gc>> {
    std::str::from_utf8(value.as_bytes()).map_err(|e| anyhow::Error::from(e).into())
}

macro_rules! bind {
    ($ctx:ident, $table:expr, $name:literal, || $body:expr) => {
        bind!(@bind $ctx, $table, $name, [], $body);
    };
    ($ctx:ident, $table:expr, $name:literal, |$($var:ident: $ty:ty),*| $body:expr) => {
        bind!(@bind $ctx, $table, $name, [$($var: $ty),*], $body);
    };
    (@bind $ctx:ident, $table:expr, $name:literal, [$($var:ident: $ty:ty),*], $body:expr) => {
        $table.set($ctx, $name, Callback::from_fn(&$ctx, |$ctx, _, mut stack| {
            let ($($var,)*) : ($($ty,)*) = stack.consume($ctx)?;
            let result = $body?;
            stack.replace($ctx, result);
            Ok(CallbackReturn::Return)
        }))?;
    };
}

macro_rules! namespace {
    ($ctx:ident, $name:literal, $table:ident, $body:block) => {
        let $table = Table::new(&$ctx);
        $body
        $ctx.set_global($name, $table)?;
    };
}

pub fn install(ctx: Context<'_>) -> Result<(), Error<'_>> {
    // Start with no libraries. Give scripts only explicitly selected globals and APIs.
    let env = ctx.globals();
    bind!(
        ctx,
        env,
        "assert",
        |value: Value, message: Option<piccolo::String>| {
            if value.to_bool() {
                Ok(value)
            } else {
                Err(Error::from(message.map_or_else(
                    || "assertion failed".into_value(ctx),
                    Value::String,
                )))
            }
        }
    );
    bind!(ctx, env, "error", |message: piccolo::String| Err::<(), _>(
        Error::from(Value::String(message))
    ));
    bind!(ctx, env, "tostring", |value: Value| {
        Ok::<_, Error>(match value {
            Value::Nil => "nil".into_value(ctx),
            Value::Boolean(false) => "false".into_value(ctx),
            Value::Boolean(true) => "true".into_value(ctx),
            Value::Integer(n) => n.to_string().into_value(ctx),
            Value::Number(n) => n.to_string().into_value(ctx),
            Value::String(s) => Value::String(s),
            _ => value.type_name().into_value(ctx),
        })
    });
    bind!(ctx, env, "tonumber", |value: Value| {
        Ok::<_, Error>(
            value
                .to_integer()
                .map(Value::Integer)
                .or_else(|| value.to_number().map(Value::Number)),
        )
    });
    bind!(ctx, env, "type", |value: Value| Ok::<_, Error>(
        value.type_name()
    ));

    namespace!(ctx, "math", lib, {
        bind!(ctx, lib, "abs", |v: f64| Ok::<_, Error>(v.abs()));
        bind!(ctx, lib, "ceil", |v: f64| Ok::<_, Error>(v.ceil()));
        bind!(ctx, lib, "floor", |v: f64| Ok::<_, Error>(v.floor()));
        bind!(ctx, lib, "sqrt", |v: f64| Ok::<_, Error>(v.sqrt()));
    });
    namespace!(ctx, "log", lib, {
        bind!(ctx, lib, "info", |msg: piccolo::String| {
            log::write(log::Level::Info, text(msg)?);
            Ok::<_, Error>(())
        });
        bind!(ctx, lib, "warn", |msg: piccolo::String| {
            log::write(log::Level::Warn, text(msg)?);
            Ok::<_, Error>(())
        });
    });
    namespace!(ctx, "random", lib, {
        bind!(ctx, lib, "next_u32", || Ok::<_, Error>(random::next_u32()));
        bind!(ctx, lib, "next_f32", || Ok::<_, Error>(random::next_f32()));
    });
    namespace!(ctx, "storage", lib, {
        bind!(ctx, lib, "get", |key: piccolo::String| {
            Ok::<_, Error>(
                storage::get(text(key)?).map(|bytes| piccolo::String::from_slice(&ctx, &bytes)),
            )
        });
        bind!(
            ctx,
            lib,
            "set",
            |key: piccolo::String, value: piccolo::String| {
                host(storage::set(text(key)?, value.as_bytes()))
            }
        );
        bind!(ctx, lib, "remove", |key: piccolo::String| host(
            storage::remove(text(key)?)
        ));
    });
    namespace!(ctx, "config", lib, {
        bind!(ctx, lib, "get_int", |key: piccolo::String| Ok::<_, Error>(
            config::get_int(text(key)?)
        ));
        bind!(
            ctx,
            lib,
            "get_float",
            |key: piccolo::String| Ok::<_, Error>(config::get_float(text(key)?))
        );
        bind!(ctx, lib, "get_bool", |key: piccolo::String| Ok::<_, Error>(
            config::get_bool(text(key)?)
        ));
        bind!(ctx, lib, "get_text", |key: piccolo::String| Ok::<_, Error>(
            config::get_text(text(key)?)
        ));
    });
    namespace!(ctx, "script", lib, {
        bind!(
            ctx,
            lib,
            "register_function",
            |name: piccolo::String, params: Table, returns: piccolo::String| {
                host(script::register(
                    text(name)?,
                    &parameters(ctx, params)?,
                    param_type(text(returns)?)?,
                ))
            }
        );
    });
    namespace!(ctx, "events", lib, {
        bind!(
            ctx,
            lib,
            "subscribe",
            |kind: piccolo::String, subject: Option<u32>, form: Option<u32>| {
                host(events::subscribe(payload::filter(
                    text(kind)?,
                    subject,
                    form,
                )?))
            }
        );
        bind!(
            ctx,
            lib,
            "unsubscribe",
            |kind: piccolo::String, subject: Option<u32>, form: Option<u32>| {
                host(events::unsubscribe(payload::filter(
                    text(kind)?,
                    subject,
                    form,
                )?))
            }
        );
    });
    namespace!(ctx, "hooks", lib, {
        bind!(ctx, lib, "register", |kind: piccolo::String| host(
            hooks::register(payload::hook_kind(text(kind)?)?)
        ));
    });
    namespace!(ctx, "ui", lib, {
        bind!(ctx, lib, "show_message", |message: piccolo::String| host(
            ui::show_message(text(message)?)
        ));
    });
    install_game(ctx)
}

fn install_game(ctx: Context<'_>) -> Result<(), Error<'_>> {
    namespace!(ctx, "globals", lib, {
        bind!(ctx, lib, "get", |id: u32| host(globals::get(id)));
        bind!(ctx, lib, "set", |id: u32, value: f32| host(globals::set(
            id, value
        )));
    });
    namespace!(ctx, "quests", lib, {
        bind!(ctx, lib, "stage", |id: u32| host(quests::stage(id)));
        bind!(ctx, lib, "is_stage_done", |id: u32, stage: u16| Ok::<
            _,
            Error,
        >(
            quests::is_stage_done(id, stage)
        ));
        bind!(ctx, lib, "is_running", |id: u32| Ok::<_, Error>(
            quests::is_running(id)
        ));
        bind!(ctx, lib, "variable", |id: u32, name: piccolo::String| {
            payload::lua_value(ctx, host(quests::variable(id, text(name)?))?)
        });
        bind!(ctx, lib, "set_stage", |id: u32, stage: u16| host(
            quests::set_stage(id, stage)
        ));
        bind!(
            ctx,
            lib,
            "set_variable",
            |id: u32, name: piccolo::String, value: Value| {
                host(quests::set_variable(
                    id,
                    text(name)?,
                    &payload::script_value(ctx, value)?,
                ))
            }
        );
        bind!(ctx, lib, "start", |id: u32| host(quests::start(id)));
        bind!(ctx, lib, "stop", |id: u32| host(quests::stop(id)));
    });
    namespace!(ctx, "actors", lib, {
        bind!(ctx, lib, "get_av", |id: u32, av: piccolo::String| host(
            actors::get_av(id, text(av)?)
        ));
        bind!(
            ctx,
            lib,
            "get_base_av",
            |id: u32, av: piccolo::String| host(actors::get_base_av(id, text(av)?))
        );
        bind!(ctx, lib, "is_dead", |id: u32| Ok::<_, Error>(
            actors::is_dead(id)
        ));
        bind!(ctx, lib, "level", |id: u32| host(actors::level(id)));
        bind!(ctx, lib, "race", |id: u32| host(actors::race(id)));
        bind!(ctx, lib, "is_female", |id: u32| host(actors::is_female(id)));
        bind!(ctx, lib, "faction_rank", |id: u32, faction: u32| Ok::<
            _,
            Error,
        >(
            actors::faction_rank(id, faction)
        ));
        bind!(ctx, lib, "equipped", |id: u32| Ok::<_, Error>(
            actors::equipped(id)
        ));
        bind!(ctx, lib, "in_combat", |id: u32| Ok::<_, Error>(
            actors::in_combat(id)
        ));
        bind!(ctx, lib, "combat_target", |id: u32| Ok::<_, Error>(
            actors::combat_target(id)
        ));
        bind!(
            ctx,
            lib,
            "set_av",
            |id: u32, av: piccolo::String, value: f64| host(actors::set_av(id, text(av)?, value))
        );
        bind!(
            ctx,
            lib,
            "mod_av",
            |id: u32, av: piccolo::String, delta: f64| host(actors::mod_av(id, text(av)?, delta))
        );
        bind!(
            ctx,
            lib,
            "damage_av",
            |id: u32, av: piccolo::String, value: f64| host(actors::damage_av(
                id,
                text(av)?,
                value
            ))
        );
        bind!(
            ctx,
            lib,
            "restore_av",
            |id: u32, av: piccolo::String, value: f64| host(actors::restore_av(
                id,
                text(av)?,
                value
            ))
        );
        bind!(
            ctx,
            lib,
            "equip",
            |id: u32, item: u32, silent: Option<bool>| host(actors::equip(
                id,
                item,
                silent.unwrap_or(false)
            ))
        );
        bind!(
            ctx,
            lib,
            "unequip",
            |id: u32, item: u32, silent: Option<bool>| host(actors::unequip(
                id,
                item,
                silent.unwrap_or(false)
            ))
        );
        bind!(ctx, lib, "kill", |id: u32, killer: Option<u32>| host(
            actors::kill(id, killer)
        ));
        bind!(ctx, lib, "start_combat", |id: u32, target: u32| host(
            actors::start_combat(id, target)
        ));
    });
    namespace!(ctx, "inventory", lib, {
        bind!(ctx, lib, "count", |holder: u32, item: u32| Ok::<_, Error>(
            inventory::count(holder, item)
        ));
        bind!(ctx, lib, "items", |holder: u32| {
            let items = inventory::items(holder)
                .into_iter()
                .map(|stack| {
                    let entry = Table::new(&ctx);
                    entry.set(ctx, "item", stack.item)?;
                    entry.set(ctx, "count", stack.count)?;
                    Ok::<_, Error>(entry)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok::<_, Error>(items)
        });
        bind!(
            ctx,
            lib,
            "add",
            |holder: u32, item: u32, count: i32, silent: Option<bool>| {
                host(inventory::add(holder, item, count, silent.unwrap_or(false)))
            }
        );
        bind!(
            ctx,
            lib,
            "remove",
            |holder: u32, item: u32, count: i32, silent: Option<bool>| {
                host(inventory::remove(
                    holder,
                    item,
                    count,
                    silent.unwrap_or(false),
                ))
            }
        );
    });
    namespace!(ctx, "forms", lib, {
        bind!(
            ctx,
            lib,
            "resolve",
            |plugin: piccolo::String, local_id: u32| host(nvforever_codemod::forms::resolve(
                text(plugin)?,
                local_id
            ))
        );
        bind!(ctx, lib, "by_editor_id", |name: piccolo::String| Ok::<
            _,
            Error,
        >(
            nvforever_codemod::forms::by_editor_id(text(name)?)
        ));
        bind!(ctx, lib, "value", |id: u32| payload::lua_value(
            ctx,
            types::Value::Form(id)
        ));
    });
    Ok(())
}

fn param_type<'gc>(name: &str) -> Result<script::ParamType, Error<'gc>> {
    use script::ParamType::*;
    Ok(match name {
        "int" => Int,
        "number" => Number,
        "form" => Form,
        "ref" => Ref,
        "text" => Text,
        "actor-value" => ActorValue,
        "any" => Any,
        _ => return Err(anyhow::anyhow!("unknown parameter type {name:?}").into()),
    })
}

fn parameters<'gc>(
    ctx: Context<'gc>,
    params: Table<'gc>,
) -> Result<Vec<script::Param>, Error<'gc>> {
    // The game registry also validates the signature and its prefix.
    if params.length() > 16 {
        return Err(anyhow::anyhow!("too many function parameters").into());
    }
    (1..=params.length())
        .map(|index| {
            let param = Table::from_value(ctx, params.get(ctx, index))?;
            let name = piccolo::String::from_value(ctx, param.get(ctx, "name"))?;
            let kind = piccolo::String::from_value(ctx, param.get(ctx, "kind"))?;
            let optional = Option::<bool>::from_value(ctx, param.get(ctx, "optional"))?;
            Ok(script::Param {
                name: text(name)?.to_owned(),
                kind: param_type(text(kind)?)?,
                optional: optional.unwrap_or(false),
            })
        })
        .collect()
}
