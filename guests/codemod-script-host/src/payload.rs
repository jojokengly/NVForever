// SPDX-License-Identifier: MIT OR Apache-2.0
use nvforever_codemod::{events, script::CallCtx, Hook, HookInput, Value};
use piccolo::{Context, Error, FromValue, IntoValue, Table, Value as LuaValue};

macro_rules! names {
    ($kind:ty, $name_fn:ident, $parse_fn:ident, {$($variant:ident => $name:literal),+ $(,)?}) => {
        fn $name_fn(kind: $kind) -> &'static str {
            match kind { $(<$kind>::$variant => $name,)+ }
        }

        pub fn $parse_fn<'gc>(name: &str) -> Result<$kind, Error<'gc>> {
            match name {
                $($name => Ok(<$kind>::$variant),)+
                _ => Err(anyhow::anyhow!("unknown {} {name:?}", stringify!($kind)).into()),
            }
        }
    };
}

names!(events::Kind, event_name, event_kind, {
    GameLoaded => "game-loaded", NewGame => "new-game", BeforeSave => "before-save",
    CellAttached => "cell-attached", CellDetached => "cell-detached", Load3d => "load-3d",
    Unload3d => "unload-3d", Equip => "equip", Unequip => "unequip", ItemAdded => "item-added",
    ItemRemoved => "item-removed", Hit => "hit", Death => "death", Activate => "activate",
    CombatStart => "combat-start", CombatEnd => "combat-end", QuestStage => "quest-stage",
    MenuOpen => "menu-open", MenuClose => "menu-close", MessageBoxAnswer => "message-box-answer",
    Tick => "tick",
});

names!(Hook, hook_name, hook_kind, {
    Damage => "damage", HitChance => "hit-chance", BarterPrice => "barter-price",
    XpReward => "xp-reward", LootRoll => "loot-roll", FallDamage => "fall-damage",
});

pub fn filter<'gc>(
    name: &str,
    subject: Option<u32>,
    form: Option<u32>,
) -> Result<events::Filter, Error<'gc>> {
    Ok(events::Filter {
        kind: event_kind(name)?,
        subject,
        form,
    })
}

pub fn lua_value(ctx: Context<'_>, value: Value) -> Result<LuaValue<'_>, Error<'_>> {
    Ok(match value {
        Value::None => LuaValue::Nil,
        Value::Int(value) => value.into_value(ctx),
        Value::Number(value) => value.into_value(ctx),
        Value::Form(value) => {
            let table = Table::new(&ctx);
            table.set(ctx, "form", value)?;
            table.into()
        }
        Value::Text(value) => value.into_value(ctx),
    })
}

pub fn script_value<'gc>(ctx: Context<'gc>, value: LuaValue<'gc>) -> Result<Value, Error<'gc>> {
    Ok(match value {
        LuaValue::Nil => Value::None,
        LuaValue::Integer(n) => {
            i32::try_from(n).map_or_else(|_| Value::Number(n as f64), Value::Int)
        }
        LuaValue::Number(n) if n.is_finite() => Value::Number(n),
        LuaValue::String(s) => Value::Text(
            std::str::from_utf8(s.as_bytes())
                .map_err(anyhow::Error::from)?
                .into(),
        ),
        LuaValue::Table(t) => Value::Form(u32::from_value(ctx, t.get(ctx, "form"))?),
        _ => {
            return Err(anyhow::anyhow!(
                "expected nil, a finite number, UTF-8 string or {{form = id}}"
            )
            .into())
        }
    })
}

pub fn call(
    ctx: Context<'_>,
    id: u32,
    args: Vec<Value>,
    call_ctx: CallCtx,
) -> Result<Vec<LuaValue<'_>>, Error<'_>> {
    let values = Table::new(&ctx);
    values.set(ctx, "n", args.len() as i64)?;
    for (index, arg) in args.into_iter().enumerate() {
        values.set(ctx, index as i64 + 1, lua_value(ctx, arg)?)?;
    }
    let info = Table::new(&ctx);
    info.set(ctx, "calling_ref", call_ctx.calling_ref)?;
    info.set(ctx, "self_ref", call_ctx.self_ref)?;
    info.set(ctx, "unit", call_ctx.unit)?;
    Ok(vec![id.into_value(ctx), values.into(), info.into()])
}

pub fn event(ctx: Context<'_>, event: events::Event) -> Result<Vec<LuaValue<'_>>, Error<'_>> {
    use events::{Event as E, Kind as K};

    let data = Table::new(&ctx);
    let kind = match event {
        E::GameLoaded => K::GameLoaded,
        E::NewGame => K::NewGame,
        E::BeforeSave => K::BeforeSave,
        E::Cell((kind, cell)) => {
            data.set(ctx, "cell", cell)?;
            kind
        }
        E::Load3d(reference) | E::Unload3d(reference) => {
            data.set(ctx, "reference", reference)?;
            if matches!(event, E::Load3d(_)) {
                K::Load3d
            } else {
                K::Unload3d
            }
        }
        E::Equip(ref item) | E::Unequip(ref item) => {
            data.set(ctx, "actor", item.actor)?;
            data.set(ctx, "item", item.item)?;
            if matches!(event, E::Equip(_)) {
                K::Equip
            } else {
                K::Unequip
            }
        }
        E::Item(info) => {
            data.set(ctx, "holder", info.holder)?;
            data.set(ctx, "item", info.item)?;
            data.set(ctx, "count", info.count)?;
            data.set(ctx, "from", info.from)?;
            if info.count < 0 {
                K::ItemRemoved
            } else {
                K::ItemAdded
            }
        }
        E::Hit(info) => {
            data.set(ctx, "target", info.target)?;
            data.set(ctx, "attacker", info.attacker)?;
            data.set(ctx, "weapon", info.weapon)?;
            data.set(ctx, "projectile", info.projectile)?;
            data.set(ctx, "damage", info.damage)?;
            data.set(ctx, "body_part", info.body_part)?;
            data.set(ctx, "critical", info.critical)?;
            data.set(ctx, "sneak", info.sneak)?;
            K::Hit
        }
        E::Death(info) => {
            data.set(ctx, "actor", info.actor)?;
            data.set(ctx, "killer", info.killer)?;
            K::Death
        }
        E::Activate(info) => {
            data.set(ctx, "target", info.target)?;
            data.set(ctx, "by", info.by)?;
            K::Activate
        }
        E::Combat((kind, actor, target)) => {
            data.set(ctx, "actor", actor)?;
            data.set(ctx, "target", target)?;
            kind
        }
        E::QuestStage((quest, stage)) => {
            data.set(ctx, "quest", quest)?;
            data.set(ctx, "stage", stage)?;
            K::QuestStage
        }
        E::Menu((kind, name)) => {
            data.set(ctx, "name", name)?;
            kind
        }
        E::MessageBoxAnswer((id, answer)) => {
            data.set(ctx, "id", id)?;
            data.set(ctx, "answer", answer)?;
            K::MessageBoxAnswer
        }
        E::Tick(dt) => {
            data.set(ctx, "dt", dt)?;
            K::Tick
        }
    };
    Ok(vec![event_name(kind).into_value(ctx), data.into()])
}

pub fn hook<'gc>(
    ctx: Context<'gc>,
    kind: Hook,
    bytes: &[u8],
) -> Result<Vec<LuaValue<'gc>>, Error<'gc>> {
    let input =
        HookInput::decode(kind, bytes).ok_or_else(|| anyhow::anyhow!("invalid hook payload"))?;
    let data = Table::new(&ctx);
    match input {
        HookInput::Damage(input) => {
            data.set(ctx, "base", input.base)?;
            data.set(ctx, "target", input.target.raw())?;
            data.set(ctx, "attacker", input.attacker.map(|id| id.raw()))?;
            data.set(ctx, "weapon", input.weapon.map(|id| id.raw()))?;
        }
        HookInput::HitChance(input) => {
            data.set(ctx, "base", input.base)?;
            data.set(ctx, "target", input.target.raw())?;
            data.set(ctx, "weapon", input.weapon.raw())?;
        }
        HookInput::BarterPrice(input) => {
            data.set(ctx, "base", input.base)?;
            data.set(ctx, "vendor", input.vendor.raw())?;
            data.set(ctx, "item", input.item.raw())?;
            data.set(ctx, "buying", input.buying)?;
        }
        HookInput::XpReward(input) => {
            data.set(ctx, "base", input.base)?;
            data.set(ctx, "source", input.source)?;
        }
        HookInput::LootRoll(input) => {
            data.set(ctx, "base", input.base)?;
            data.set(ctx, "holder", input.holder.raw())?;
            data.set(ctx, "list", input.list.raw())?;
        }
        HookInput::FallDamage(input) => {
            data.set(ctx, "base", input.base)?;
            data.set(ctx, "actor", input.actor.raw())?;
        }
    }
    Ok(vec![hook_name(kind).into_value(ctx), data.into()])
}
