// SPDX-License-Identifier: MIT OR Apache-2.0
//! Lua `mod_scope` module for API 0.2.
//!
//! | Lua                              | WIT operation             | Capability |
//! | -------------------------------- | ------------------------- | ---------- |
//! | `mod_scope.clear_layer(name)`    | `mod-scope.clear-layer`   | none       |
//! | `mod_scope.release_handle(h)`    | `mod-scope.release-handle`| none       |
//! | `mod_scope.handle(token, kind)`  | builds `owned-handle`     | none       |
//! | `mod_scope.token(h)` / `kind(h)` | reads `owned-handle`      | none       |
//!
//! Host errors return `nil, { code = "...", message = "..." }` with the WIT
//! error-code spelling. Wrong Lua argument types raise a Lua error.
use nvforever_codemod::types::{Error as HostError, ErrorCode};
use nvforever_codemod::v02::{mod_scope, HandleKind, OwnedHandle};
use piccolo::{Callback, CallbackReturn, Context, Error, Table, UserData, Value};

/// Opaque handle userdata. Scripts only pass it back to the host.
struct Handle(OwnedHandle);

fn code(code: ErrorCode) -> &'static str {
    match code {
        ErrorCode::NotFound => "not-found",
        ErrorCode::WrongType => "wrong-type",
        ErrorCode::NotLoaded => "not-loaded",
        ErrorCode::InvalidArg => "invalid-arg",
        ErrorCode::Denied => "denied",
        ErrorCode::WrongStage => "wrong-stage",
        ErrorCode::Failed => "failed",
    }
}

fn error_table<'gc>(ctx: Context<'gc>, error: HostError) -> Result<Table<'gc>, Error<'gc>> {
    let table = Table::new(&ctx);
    table.set(ctx, "code", code(error.code))?;
    table.set(ctx, "message", error.message)?;
    Ok(table)
}

fn text<'gc>(value: piccolo::String<'gc>) -> Result<&'gc str, Error<'gc>> {
    std::str::from_utf8(value.as_bytes()).map_err(|e| anyhow::Error::from(e).into())
}

fn handle<'gc>(value: Value<'gc>) -> Result<OwnedHandle, Error<'gc>> {
    match value {
        Value::UserData(data) => data
            .downcast_static::<Handle>()
            .map(|handle| handle.0)
            .map_err(|_| anyhow::anyhow!("expected a mod_scope handle").into()),
        _ => Err(anyhow::anyhow!("expected a mod_scope handle").into()),
    }
}

pub fn install(ctx: Context<'_>) -> Result<(), Error<'_>> {
    let lib = Table::new(&ctx);
    lib.set(
        ctx,
        "clear_layer",
        Callback::from_fn(&ctx, |ctx, _, mut stack| {
            let name: piccolo::String = stack.consume(ctx)?;
            match mod_scope::clear_layer(text(name)?) {
                Ok(changed) => stack.replace(ctx, changed),
                Err(error) => stack.replace(ctx, (Value::Nil, error_table(ctx, error)?)),
            }
            Ok(CallbackReturn::Return)
        }),
    )?;
    lib.set(
        ctx,
        "release_handle",
        Callback::from_fn(&ctx, |ctx, _, mut stack| {
            let value: Value = stack.consume(ctx)?;
            match mod_scope::release_handle(handle(value)?) {
                Ok(()) => stack.replace(ctx, true),
                Err(error) => stack.replace(ctx, (Value::Nil, error_table(ctx, error)?)),
            }
            Ok(CallbackReturn::Return)
        }),
    )?;
    lib.set(
        ctx,
        "handle",
        Callback::from_fn(&ctx, |ctx, _, mut stack| {
            let (token, kind): (i64, piccolo::String) = stack.consume(ctx)?;
            let token = u64::try_from(token)
                .ok()
                .filter(|token| *token != 0)
                .ok_or_else(|| anyhow::anyhow!("handle tokens are positive integers"))?;
            let kind = HandleKind::from_name(text(kind)?)
                .ok_or_else(|| anyhow::anyhow!("unknown handle kind"))?;
            let data = UserData::new_static(&ctx, Handle(OwnedHandle { token, kind }));
            stack.replace(ctx, Value::UserData(data));
            Ok(CallbackReturn::Return)
        }),
    )?;
    lib.set(
        ctx,
        "token",
        Callback::from_fn(&ctx, |ctx, _, mut stack| {
            let value: Value = stack.consume(ctx)?;
            let token = i64::try_from(handle(value)?.token)
                .map_err(|_| anyhow::anyhow!("handle token exceeds the Lua integer range"))?;
            stack.replace(ctx, token);
            Ok(CallbackReturn::Return)
        }),
    )?;
    lib.set(
        ctx,
        "kind",
        Callback::from_fn(&ctx, |ctx, _, mut stack| {
            let value: Value = stack.consume(ctx)?;
            stack.replace(ctx, handle(value)?.kind.name());
            Ok(CallbackReturn::Return)
        }),
    )?;
    ctx.set_global("mod_scope", lib)?;
    Ok(())
}
