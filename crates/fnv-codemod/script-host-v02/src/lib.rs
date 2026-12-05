// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bundled Lua script host for `api = "0.2"` script mods.
//!
//! The 0.1 Lua bindings and payload adapters are compiled from the frozen
//! `guests/codemod-script-host` sources unchanged; this crate adds the 0.2
//! modules and a thin lifecycle shim for the `rust-sdk-v02` world.
use piccolo::{Closure, Context, Error, Executor, Function, Lua, StashedFunction};
use std::cell::RefCell;

#[path = "../../../../guests/codemod-script-host/src/api.rs"]
mod api;
mod api_v02;
#[path = "../../../../guests/codemod-script-host/src/payload.rs"]
mod payload;

#[allow(
    clippy::too_many_arguments,
    reason = "the canonical ABI flattens WIT records"
)]
mod bindings {
    wit_bindgen::generate!({
        path: "../../nvforever-codemod/wit-v02",
        inline: r#"
        package nvforever:script-host-v02;

        world sandbox {
            include nvforever:api/rust-sdk-v02@0.2.0;
            export prepare-scripts: func(files: list<tuple<string, list<u8>>>) -> result<_, string>;
        }
    "#,
        world: "sandbox",
        with: {
            "nvforever:api/types@0.1.0": nvforever_codemod::types,
            "nvforever:api/log@0.1.0": nvforever_codemod::log,
            "nvforever:api/game-time@0.1.0": nvforever_codemod::game_time,
            "nvforever:api/random@0.1.0": nvforever_codemod::random,
            "nvforever:api/codemod@0.1.0": nvforever_codemod::codemod,
            "nvforever:api/forms@0.1.0": nvforever_codemod::forms,
            "nvforever:api/refs@0.1.0": nvforever_codemod::refs,
            "nvforever:api/actors@0.1.0": nvforever_codemod::actors,
            "nvforever:api/inventory@0.1.0": nvforever_codemod::inventory,
            "nvforever:api/quests@0.1.0": nvforever_codemod::quests,
            "nvforever:api/globals@0.1.0": nvforever_codemod::globals,
            "nvforever:api/script@0.1.0": nvforever_codemod::script,
            "nvforever:api/storage@0.1.0": nvforever_codemod::storage,
            "nvforever:api/events@0.1.0": nvforever_codemod::events,
            "nvforever:api/hooks@0.1.0": nvforever_codemod::hooks,
            "nvforever:api/config@0.1.0": nvforever_codemod::config,
            "nvforever:api/ui@0.1.0": nvforever_codemod::ui,
            "nvforever:api/visual-bones@0.1.0": nvforever_codemod::visual_bones,
            "nvforever:api/nif-data@0.1.0": nvforever_codemod::nif_data,
            "nvforever:api/world-query@0.1.0": nvforever_codemod::world_query,
            "nvforever:api/modifier-types@0.2.0": nvforever_codemod::v02::modifier_types,
            "nvforever:api/mod-scope@0.2.0": nvforever_codemod::v02::mod_scope,
        },
    });
}

use bindings::{CallCtx, Event, Guest, Hook, Value};

struct ScriptHost {
    lua: Lua,
    chunks: Vec<(String, StashedFunction)>,
}

thread_local! {
    static HOST: RefCell<Option<ScriptHost>> = const { RefCell::new(None) };
}

impl ScriptHost {
    fn prepare(files: Vec<(String, Vec<u8>)>) -> Result<Self, String> {
        let mut lua = Lua::empty();
        lua.try_enter(api::install).map_err(|e| e.to_string())?;
        lua.try_enter(api_v02::install).map_err(|e| e.to_string())?;
        let mut chunks = Vec::with_capacity(files.len());
        for (name, bytes) in files {
            let function = lua
                .try_enter(|ctx| {
                    let closure = Closure::load(ctx, Some(&name), &bytes[..])?;
                    Ok(ctx.stash(Function::from(closure)))
                })
                .map_err(|e| format!("{name}: {e}"))?;
            chunks.push((name, function));
        }
        Ok(Self { lua, chunks })
    }

    fn init(&mut self) -> Result<(), String> {
        for (name, chunk) in std::mem::take(&mut self.chunks) {
            let executor = self.lua.enter(|ctx| {
                let function = ctx.fetch(&chunk);
                ctx.stash(Executor::start(ctx, function, ()))
            });
            self.lua
                .execute::<()>(&executor)
                .map_err(|e| format!("{name}: {e}"))?;
        }
        self.callback("on_init", |_| Ok(Vec::new()), |_, _| Ok(()))
    }

    fn callback<R>(
        &mut self,
        name: &'static str,
        args: impl for<'gc> FnOnce(Context<'gc>) -> Result<Vec<piccolo::Value<'gc>>, Error<'gc>>,
        result: impl for<'gc> FnOnce(Context<'gc>, piccolo::Value<'gc>) -> Result<R, Error<'gc>>,
    ) -> Result<R, String> {
        let executor = self
            .lua
            .try_enter(|ctx| match ctx.get_global(name) {
                piccolo::Value::Nil => Ok(None),
                piccolo::Value::Function(function) => {
                    let args = piccolo::Variadic(args(ctx)?);
                    Ok(Some(ctx.stash(Executor::start(ctx, function, args))))
                }
                _ => Err(anyhow::anyhow!("{name} must be a function").into()),
            })
            .map_err(|e| e.to_string())?;
        if let Some(executor) = &executor {
            self.lua.finish(executor);
        }
        self.lua
            .try_enter(|ctx| {
                let value = match executor {
                    Some(executor) => ctx.fetch(&executor).take_result::<piccolo::Value>(ctx)??,
                    None => piccolo::Value::Nil,
                };
                result(ctx, value)
            })
            .map_err(|e| e.to_string())
    }
}

fn with_host<R>(f: impl FnOnce(&mut ScriptHost) -> Result<R, String>) -> Result<R, String> {
    HOST.with_borrow_mut(|host| f(host.as_mut().ok_or("scripts were not prepared")?))
}

fn log_error(result: Result<(), String>) {
    if let Err(error) = result {
        nvforever_codemod::log::write(nvforever_codemod::log::Level::Warn, &error);
    }
}

struct GuestHost;

impl Guest for GuestHost {
    fn prepare_scripts(files: Vec<(String, Vec<u8>)>) -> Result<(), String> {
        let script_host = ScriptHost::prepare(files)?;
        HOST.set(Some(script_host));
        Ok(())
    }

    fn init() -> Result<(), String> {
        with_host(ScriptHost::init)
    }

    fn on_event(event: Event) {
        log_error(with_host(|host| {
            host.callback("on_event", |ctx| payload::event(ctx, event), |_, _| Ok(()))
        }));
    }

    fn call_function(id: u32, args: Vec<Value>, ctx: CallCtx) -> Result<Value, String> {
        with_host(|host| {
            host.callback(
                "on_call",
                |lua| payload::call(lua, id, args, ctx),
                payload::script_value,
            )
        })
    }

    fn on_hook(kind: Hook, input: Vec<u8>) -> Vec<u8> {
        match with_host(|host| {
            host.callback(
                "on_hook",
                |ctx| payload::hook(ctx, kind, &input),
                |_, value| {
                    if value.is_nil() {
                        return Ok(Vec::new());
                    }
                    let number = value
                        .to_number()
                        .ok_or_else(|| anyhow::anyhow!("on_hook expects a number or nil"))?;
                    Ok(nvforever_codemod::HookOutput::with_value(kind, number)
                        .encode_for(kind)
                        .map_or_else(Vec::new, |bytes| bytes.to_vec()))
                },
            )
        }) {
            Ok(bytes) => bytes,
            Err(error) => {
                log_error(Err(error));
                Vec::new()
            }
        }
    }

    fn on_config_changed(key: String) {
        use piccolo::IntoValue;
        log_error(with_host(|host| {
            host.callback(
                "on_config_changed",
                |ctx| Ok(vec![key.into_value(ctx)]),
                |_, _| Ok(()),
            )
        }));
    }

    fn on_visual_tick(_: f32) {}

    fn on_shutdown() {
        HOST.set(None);
    }
}

bindings::export!(GuestHost with_types_in bindings);
