//! JIP PP LN's functions (#1019, #10505): runtime node lists (AttachFormModel,
//! CopyRuntimeNodes, ClearRuntimeNodes, HasRuntimeNode, GetRuntimeNodes), active effects
//! as arrays, weapon wear per shot (plus COND form), control codes, ClampToGround,
//! RefreshInventoryWeight, position sync helpers, and NIF/scope update commands
//! [documented: GECK wiki; observed: `tools/capture/jip-probes/jipppln.steps.json` and
//! `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`; see
//! `docs/spec-notes/ext-jippp.md`].

use crate::traits::*;
use fnv_game::game::{Game, RunCtx};
use fnv_script::vm::{ArrayKind, XKey, XVal};
use fnv_sim::FormId;
// This module's state in `Game` is defined in `fnv_game::ext_state` (#9648).
pub use fnv_game::ext_state::nvse_jippp::{JipppState, RuntimeNode};
pub(crate) use fnv_game::ext_state::nvse_jippp::added_name;

fn form(args: &[XVal], k: usize) -> Option<FormId> {
    match args.get(k)? {
        XVal::Ref(0) => None,
        XVal::Ref(r) => Some(FormId(*r)),
        XVal::Num(x) if *x >= 1.0 && x.fract() == 0.0 => Some(FormId(*x as u32)),
        _ => None,
    }
}

fn num(args: &[XVal], k: usize, dflt: f64) -> f64 {
    match args.get(k) {
        Some(XVal::Num(x)) => *x,
        _ => dflt,
    }
}

fn text(args: &[XVal], k: usize) -> String {
    match args.get(k) {
        Some(XVal::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

/// What this module adds to `Game`.
pub trait NvseJipppGame {
    fn take_clamp_requests(&mut self) -> Vec<FormId>;
}

impl NvseJipppGame for Game<'_> {
    /// The engine takes the references ClampToGround asked to drop to the floor.
    fn take_clamp_requests(&mut self) -> Vec<FormId> {
        std::mem::take(&mut self.jippp.clamp)
    }
}

/// An InsertNode or AttachModel call into the form's runtime node list: modes 1 and 3
/// add, 0 and 2 remove [documented: AttachFormModel's addOrRemove table, which the pages
/// of the three share]. Called from `fnv_game::nif_blocks`.
pub(crate) fn record(g: &mut Game, f: FormId, attached: bool, spec: &str, mode: f64) {
    if spec.is_empty() {
        return;
    }
    let list = g.jippp.nodes.entry(f).or_default();
    let add = mode as i64 & 1 == 1;
    list.retain(|n| !(n.attached == attached && n.spec == spec));
    if add {
        list.push(RuntimeNode { attached, spec: spec.to_string(), plugin: g.other.plugin.clone() });
    }
}

/// An active effect's Form filter class [documented: GetActiveEffectsInfo's Effect
/// Filter Types]: 1 object effects (ENCH), 2 actor effects (SPEL), 3 ingestibles (ALCH).
fn effect_class(g: &Game, source: FormId) -> i64 {
    match g.data.sigs.get(&source).map(|s| &s[..]) {
        Some(b"ENCH") => 1,
        Some(b"SPEL") => 2,
        Some(b"ALCH") => 3,
        _ => 0,
    }
}

/// Health points a weapon loses for one shot with that ammunition: the record's Damage
/// to Weapon Mult when its override flag is set, else fDamageToWeaponValue, then the
/// ammunition's Weapon Condition Mod effects in order [documented:
/// GetCalculatedWeaponDegradation, "If a weapon has a 'damage to weapon' override, this
/// will also be factored"; the rule is fnv_combat::condition::weapon_wear's,
/// docs/spec-notes/combat-rules.md §17].
fn weapon_degradation(g: &Game, weapon: FormId, ammo: Option<FormId>) -> f64 {
    let n = |f: FormId, sub: &str, path: &str| match crate::nvse::record_value(g, f, sub, path) {
        Some(XVal::Num(x)) => Some(x),
        _ => None,
    };
    let flags2 = n(weapon, "DNAM", "flags2").unwrap_or(0.0) as u64;
    let mut v = if flags2 & (1 << 7) != 0 {
        n(weapon, "DNAM", "override_damage_to_weapon_mult").unwrap_or(0.0)
    } else {
        g.world.setting_f32("fDamageToWeaponValue").map_or(0.0, f64::from)
    };
    // AddAmmoEffect's, RemoveAmmoEffect's, and live AMEF trait changes first
    // (`crate::nvse_jip7`), type 4 = Weapon Condition Mod.
    if let Some(a) = ammo {
        v = g.apply_ammo_effects_value(a, 4, v);
    }
    crate::nvse::record_float(v.max(0.0))
}

/// An extender call made by a script of `plugin` (lower case, e.g. "mymod.esp"): the
/// runtime node lists keep and clear entries by the calling plugin, which a query or the
/// console does not have. For tests and for callers that know their plugin.
pub fn call_as(g: &mut Game, plugin: &str, name: &str, subject: Option<FormId>, args: &[XVal]) -> Option<Result<XVal, String>> {
    g.other.plugin = plugin.to_ascii_lowercase();
    let r = crate::nvse::call(g, &RunCtx::default(), &name.to_ascii_lowercase(), subject, args);
    g.other.plugin.clear();
    r
}

/// Split a runtime node `spec` into `(target, what)`. For `AttachModel` entries without
/// `|`, target is empty and `what` is the trimmed model path.
fn split_runtime_spec(spec: &str, attached: bool) -> Option<(&str, &str)> {
    match spec.split_once('|') {
        Some((t, w)) if !w.trim().is_empty() => Some((t.trim(), w.trim())),
        None if attached && !spec.trim().is_empty() => Some(("", spec.trim())),
        _ => None,
    }
}

/// Apply one inserted `RuntimeNode` entry to live drawn models / equipped-weapon replay
/// (`mode`: `0`/`2` remove, `1`/`3` insert). Attached-model entries stay list-only here
/// so `AttachFormModel` / `CopyRuntimeNodes` / `ClearRuntimeNodes` never enroll the
/// unrelated per-reference `nif_attachments` producer (`nif_attachments/tests.rs`).
fn apply_runtime_node(g: &mut Game, target_form: FormId, node: &RuntimeNode, mode: u8) {
    if node.attached {
        return;
    }
    let Some((target, what)) = split_runtime_spec(&node.spec, false) else { return };
    if (mode & 1) == 1 {
        g.replay_runtime_insert(target_form, target, what);
    } else {
        g.remove_runtime_insert(target_form, what);
    }
}

/// The functions of this file; `None` for any other name.
pub(crate) fn call(g: &mut Game, ctx: &RunCtx, name: &str, subject: Option<FormId>, args: &[XVal]) -> Option<Result<XVal, String>> {
    let zero = XVal::Num(0.0);
    let v = match name {
        // `target toAttach mode "node|suffix"`: the form's model (with its own runtime
        // nodes) under the target's node, its root without one; modes 1 and 3 attach, 0
        // and 2 remove, 3 at once on a drawn reference via legacy `SceneEdit::Attach`
        // without enrolling the per-reference `nif_attachments` producer [documented:
        // AttachFormModel]. 1 on success: the form has a model (attaching or removing)
        // [observed: jipppln].
        "attachformmodel" => {
            let (Some(target), Some(src)) = (form(args, 0), form(args, 1)) else { return Some(Ok(zero)) };
            let mode = num(args, 2, 0.0) as i64;
            let mode_u8 = mode.clamp(0, 3) as u8;
            let spec = text(args, 3);
            let (node, suffix) = match spec.split_once('|') {
                Some((n, s)) => (n.to_string(), s.trim_matches('*').chars().take(15).collect::<String>()),
                None => (spec.clone(), String::new()),
            };
            let Some(model) = fnv_game::nif_blocks::model_of(g, src) else { return Some(Ok(zero)) };
            let model_with_suffix = if suffix.is_empty() { model.clone() } else { format!("*{suffix}*{model}") };
            // Canonical runtime-node entry includes `*suffix*` so two suffix variants on
            // the same target do not collide and replay/copy/clear preserve suffix identity.
            let entry = format!("{node}|{model_with_suffix}");
            let list = g.jippp.nodes.entry(target).or_default();
            list.retain(|n| !(n.attached && n.spec == entry));
            // A remove succeeds for a form with a model whether or not the entry was
            // there [observed: jipppln, a second remove gives 1 again].
            if mode & 1 == 0 {
                return Some(Ok(XVal::Num(1.0)));
            }
            let plugin = g.other.plugin.clone();
            list.push(RuntimeNode { attached: true, spec: entry, plugin: plugin.clone() });
            let extra: Vec<RuntimeNode> = g.jippp.nodes.get(&src).cloned().unwrap_or_default();
            let mut added_extra = Vec::new();
            {
                let list = g.jippp.nodes.entry(target).or_default();
                for mut n in extra {
                    if !suffix.is_empty() {
                        if n.attached {
                            if let Some((t, w)) = split_runtime_spec(&n.spec, true) {
                                // Compose inner + outer suffix cleanly so `attach_spec`
                                // never sees nested `*Outer**Inner*path` prefixes [design].
                                let (inner, path) = match w.strip_prefix('*').and_then(|rest| rest.split_once('*')) {
                                    Some((i, p)) => (i, p),
                                    None => ("", w),
                                };
                                let combined: String = format!("{inner}{suffix}").chars().take(15).collect();
                                n.spec = format!("{t}|*{combined}*{path}");
                            }
                        } else {
                            n.spec = format!("{}*{suffix}*", n.spec);
                        }
                    }
                    n.plugin.clone_from(&plugin);
                    if !list.contains(&n) {
                        added_extra.push(n.clone());
                        list.push(n);
                    }
                }
            }
            if mode == 3 && fnv_game::functions::base_of(g, target).is_some() {
                let at = (!node.is_empty()).then_some(node.as_str());
                g.attach_model_now(target, at, &model_with_suffix);
            }
            for n in &added_extra {
                apply_runtime_node(g, target, n, mode_u8);
            }
            XVal::Num(1.0)
        }
        // `to from [mode]`: 0 replaces the target's list with a copy of the source's, 1
        // appends it; 1 on success [documented: CopyRuntimeNodes; hypothesis: success is
        // both forms being valid, an empty source too]. Replays copied entries onto drawn
        // targets and equipped weapons (and detaches replaced entries on mode 0).
        "copyruntimenodes" => {
            let (Some(to), Some(from)) = (form(args, 0), form(args, 1)) else { return Some(Ok(zero)) };
            // A script of no plugin (the console, a runtime-compiled script) copies
            // nothing: 0 [observed: jipppln, from the probe's own runtime-compiled script;
            // hypothesis: the reason, as ClearRuntimeNodes's].
            if g.other.plugin.is_empty() {
                return Some(Ok(zero));
            }
            if !g.data.sigs.contains_key(&to) && fnv_game::functions::base_of(g, to).is_none() {
                return Some(Ok(zero));
            }
            let src = g.jippp.nodes.get(&from).cloned().unwrap_or_default();
            let replace = num(args, 2, 0.0) as i64 != 1;
            let removed: Vec<RuntimeNode> = if replace {
                let list = g.jippp.nodes.entry(to).or_default();
                std::mem::take(list)
            } else {
                Vec::new()
            };
            g.jippp.nodes.entry(to).or_default().extend(src.iter().cloned());
            for old in &removed {
                apply_runtime_node(g, to, old, 2);
            }
            for copied in &src {
                apply_runtime_node(g, to, copied, 1);
            }
            XVal::Num(1.0)
        }
        // `object`: the calling plugin's entries dropped, other plugins' kept; the number
        // dropped [documented: ClearRuntimeNodes, "if ClearRuntimeNodes … > 0"]. On a
        // drawn reference or equipped weapon, inserted nodes go at once while
        // attached-model entries drop from the list without enrolling the per-reference
        // `nif_attachments` producer (see docs/spec-notes/ext-jippp.md §1).
        "clearruntimenodes" => {
            let Some(f) = form(args, 0) else { return Some(Ok(zero)) };
            let plugin = g.other.plugin.clone();
            // A script of no plugin owns no entries: 0, nothing cleared [observed:
            // jipppln, after the probe's own InsertNode; hypothesis: the entries count as
            // no mod's].
            if plugin.is_empty() {
                return Some(Ok(zero));
            }
            let list = g.jippp.nodes.entry(f).or_default();
            let gone: Vec<RuntimeNode> = list.iter().filter(|n| n.plugin == plugin).cloned().collect();
            list.retain(|n| n.plugin != plugin);
            for n in &gone {
                apply_runtime_node(g, f, n, 2);
            }
            XVal::Num(gone.len() as f64)
        }
        // `object query [mode]`: 2 an AttachModel entry, 1 an InsertNode entry, of exactly
        // that spec (case-sensitive); explicit 0 matches an inserted node's exact name
        // (the RHS after `|`, stripping optional `^`, case-sensitive, not substrings or
        // AttachModel); omitting `mode` or passing other values returns 0 [documented:
        // HasRuntimeNode; observed: 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54,
        // `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_01_has_and_get_runtime_nodes`), reconciling 2026-11-01 `jipppln`
        // where omitted-mode queries also returned 0].
        "hasruntimenode" => {
            let Some(f) = form(args, 0) else { return Some(Ok(zero)) };
            let q = text(args, 1);
            let Some(mode) = args.get(2).and_then(|v| match v {
                XVal::Num(x) => Some(*x as i64),
                _ => None,
            }) else {
                return Some(Ok(zero));
            };
            let list = g.jippp.nodes.get(&f).map(Vec::as_slice).unwrap_or(&[]);
            let found = match mode {
                2 => list.iter().any(|n| n.attached && n.spec == q),
                1 => list.iter().any(|n| !n.attached && n.spec == q),
                0 => !q.is_empty() && list.iter().any(|n| !n.attached && added_name(&n.spec) == Some(q.as_str())),
                _ => false,
            };
            XVal::Num(f64::from(u8::from(found)))
        }
        // `[filter] [temp]`: each active effect on the calling actor as a string map
        // [documented: GetActiveEffectsInfo's entries and filters]. Flags read 0 and a
        // permanent effect's TimeLeft and Duration 0 (see docs/spec-notes/ext-jippp.md §2).
        "getactiveeffectsinfo" => {
            let a = subject.unwrap_or(FormId::PLAYER_REF);
            let (class, by_form) = match args.first() {
                Some(XVal::Ref(r)) if *r != 0 => (0, Some(FormId(*r))),
                Some(XVal::Num(x)) if *x > 3.0 => (0, Some(FormId(*x as u32))),
                Some(XVal::Num(x)) => (*x as i64, None),
                _ => (0, None),
            };
            let temp = num(args, 1, 2.0) as i64;
            let rows: Vec<fnv_game::game::ActiveEffect> = g
                .effects
                .iter()
                .filter(|e| e.target == a)
                .filter(|e| class == 0 || effect_class(g, e.source) == class)
                .filter(|e| by_form.is_none_or(|f| e.effect == f || e.source == f))
                .filter(|e| {
                    let permanent = e.permanent || e.worn.is_some();
                    match temp {
                        0 => permanent,
                        1 => !permanent,
                        _ => true,
                    }
                })
                .cloned()
                .collect();
            let mut out = Vec::new();
            for (i, e) in rows.iter().enumerate() {
                let permanent = e.permanent || e.worn.is_some();
                let (left, dur) = if permanent { (0.0, 0.0) } else { ((e.duration - e.elapsed).max(0.0), e.duration) };
                let m = vec![
                    (XKey::Str("Form".into()), XVal::Ref(e.source.0)),
                    (XKey::Str("BaseEffect".into()), XVal::Ref(e.effect.0)),
                    (XKey::Str("Caster".into()), XVal::Ref(e.caster.map_or(0, |c| c.0))),
                    (XKey::Str("MetaData".into()), XVal::Num(f64::from(e.id))),
                    (XKey::Str("Magnitude".into()), XVal::Num(f64::from(e.magnitude))),
                    (XKey::Str("TimeLeft".into()), XVal::Num(left)),
                    (XKey::Str("Duration".into()), XVal::Num(dur)),
                    (XKey::Str("Flags".into()), XVal::Num(f64::from(e.flags))),
                ];
                out.push((XKey::Num(i as f64), XVal::Array(g.ext.new_array(ArrayKind::StringMap, m))));
            }
            // No effect to list gives no array [observed: jipppln, ar_Size −1].
            if out.is_empty() {
                return Some(Ok(XVal::Array(0)));
            }
            XVal::Array(g.ext.new_array(ArrayKind::List, out))
        }
        // `array`: GetActiveEffectsInfo's maps written back by MetaData: Magnitude,
        // TimeLeft (at most the duration) and Duration [documented: SetActiveEffectsInfo;
        // the read-only entries are not read]. A per-second change scales with the
        // magnitude (see docs/spec-notes/ext-jippp.md §2; follow-up).
        "setactiveeffectsinfo" => {
            let a = subject.unwrap_or(FormId::PLAYER_REF);
            let Some(XVal::Array(id)) = args.first() else { return Some(Ok(zero)) };
            let rows: Vec<XVal> = g.ext.array(*id).map(|ar| ar.entries.iter().map(|(_, v)| v.clone()).collect()).unwrap_or_default();
            for row in rows {
                let XVal::Array(rid) = row else { continue };
                let Some(m) = g.ext.array(rid) else { continue };
                let get = |k: &str| match m.get(&XKey::Str(k.into())) {
                    Some(XVal::Num(x)) => Some(*x),
                    _ => None,
                };
                let (Some(meta), mag, left, dur, fl) = (get("MetaData"), get("Magnitude"), get("TimeLeft"), get("Duration"), get("Flags")) else { continue };
                let Some(e) = g.effects.iter_mut().find(|e| e.target == a && f64::from(e.id) == meta) else { continue };
                if let Some(mag) = mag {
                    let new = mag.round().max(0.0) as u32;
                    if let Some(c) = e.change.as_mut().filter(|c| c.kind == fnv_game::aid::ChangeKind::PerSecond) {
                        if e.magnitude > 0 {
                            c.amount *= f64::from(new) / f64::from(e.magnitude);
                        }
                    }
                    e.magnitude = new;
                }
                if !e.permanent && !e.teardown_reserved() {
                    if let Some(d) = dur {
                        e.duration = d.max(0.0);
                    }
                    if let Some(l) = left {
                        e.elapsed = e.duration - l.clamp(0.0, e.duration);
                    }
                }
                if let Some(fl) = fl {
                    e.flags = fl.round().clamp(0.0, f64::from(u32::MAX)) as u32;
                }
            }
            zero
        }
        // `[weapon] [ammo]` on an actor: explicit WEAP (non-WEAP falls back to equipped
        // weapon, else 0); explicit null ammo (`0`) returns 0, valid AMMO (including
        // `TempCloneForm` clones) uses that ammo, and non-zero non-AMMO or omitted ammo
        // uses ammo in use (when weapon omitted) / weapon NAM0 default [documented:
        // GetCalculatedWeaponDegradation; observed: 2026-12-28 FNV 1.4.0.525 + JIP PP LN
        // 57.54, `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_04_sync_position_alt_and_degradation_cond`)].
        "getcalculatedweapondegradation" => {
            let a = subject.unwrap_or(FormId::PLAYER_REF);
            let weapon = form(args, 0)
                .map(|w| fnv_game::functions::base_of(g, w).unwrap_or(w))
                .filter(|w| g.data.sigs.get(&g.unclone(*w)).is_some_and(|s| s == b"WEAP"))
                .or_else(|| fnv_game::functions::items::equipped_weapon(g, a));
            let Some(w) = weapon else { return Some(Ok(zero)) };
            let ammo = if let Some(arg1) = args.get(1) {
                if matches!(arg1, XVal::Ref(0)) || matches!(arg1, XVal::Num(x) if *x == 0.0) {
                    return Some(Ok(zero));
                }
                form(args, 1)
                    .map(|am| fnv_game::functions::base_of(g, am).unwrap_or(am))
                    .filter(|am| g.data.sigs.get(&g.unclone(*am)).is_some_and(|s| s == b"AMMO"))
                    .or_else(|| match crate::nvse::record_value(g, w, "NAM0", "") {
                        Some(XVal::Ref(r)) if r != 0 => Some(FormId(r)),
                        _ => None,
                    })
            } else {
                args.is_empty().then(|| g.ammo_in_use(a)).flatten().or_else(|| match crate::nvse::record_value(g, w, "NAM0", "") {
                    Some(XVal::Ref(r)) if r != 0 => Some(FormId(r)),
                    _ => None,
                })
            };
            XVal::Num(weapon_degradation(g, w, ammo))
        }
        // `control type`: 0 its key, 1 its mouse button (as GetControl gives it, 256 + n)
        // [documented: GetControlCodeByID's Control Types; hypothesis: the mouse code's
        // form]; 2 and 3 (controller, joystick) unbound, NVForever binds no pad to the
        // controls [decision].
        "getcontrolcodebyid" => {
            let ty = num(args, 1, 0.0) as i64;
            if !(0..=1).contains(&ty) {
                return Some(Ok(XVal::Num(fnv_game::script_input::UNBOUND)));
            }
            let r = crate::nvse::call(g, ctx, "getcontrol", subject, &[args.first().cloned().unwrap_or(XVal::Num(-1.0)), XVal::Num(ty as f64)]);
            // A control with no key reads 255 [observed: jipppln, Attack's key]; no mouse
            // button stays −1 [observed].
            if ty == 0 {
                if let Some(Ok(XVal::Num(x))) = r {
                    if x < 0.0 {
                        return Some(Ok(XVal::Num(255.0)));
                    }
                }
            }
            return r;
        }
        // The engine drops the reference to the floor beneath it [documented:
        // ClampToGround]: the game knows no ground, so the call waits for the engine
        // (`Game::take_clamp_requests`, taken by nvf-play `script::apply_clamps`).
        "clamptoground" => {
            // A base form as the calling object stops the script [observed: jipppln
            // clamp.base, "script call failed"]: worded as the VM's NoReference, which
            // stops non-strict runs too. A weapon is its own base (`base_of`), so the
            // base must differ from the form.
            let Some(r) = subject.filter(|&r| fnv_game::functions::base_of(g, r).is_some_and(|b| b != r)) else {
                return Some(Err(fnv_script::vm::VmError::NoReference(name.to_string()).to_string()));
            };
            crate::nvse_vheyes::queue_once(&mut g.jippp.clamp, r);
            zero
        }
        // [decision: NVForever reckons the carried weight afresh at each read
        // (`World::carried_weight`), so there is nothing to refresh].
        "refreshinventoryweight" => zero,
        // `form`: StringMap of runtime node entries (`"\\<target><what>"` -> `3` for
        // InsertNode, `2` for AttachModel), or `ar_Null` when none [observed: 2026-12-28
        // FNV 1.4.0.525 + JIP PP LN 57.54,
        // `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_01_has_and_get_runtime_nodes`)].
        "getruntimenodes" => {
            let Some(f) = form(args, 0) else { return Some(Ok(XVal::Array(0))) };
            let Some(list) = g.jippp.nodes.get(&f).filter(|l| !l.is_empty()) else {
                return Some(Ok(XVal::Array(0)));
            };
            let mut entries = Vec::with_capacity(list.len());
            for n in list {
                let key = match split_runtime_spec(&n.spec, n.attached) {
                    Some((target, what)) => format!("\\{target}{what}"),
                    None => format!("\\{}", n.spec),
                };
                let kind = if n.attached { 2.0 } else { 3.0 };
                entries.push((XKey::Str(key), XVal::Num(kind)));
            }
            XVal::Array(g.ext.new_array(ArrayKind::StringMap, entries))
        }
        // `child.SynchronizePositionAlt [mode] [targetRef] [nodeName] [extra]`:
        // 0 args or `mode == 0` detaches and returns 1 if `child` was synced else 0;
        // non-zero `mode` with missing/null target returns 0 without detaching;
        // with a valid target, `mode == 4` snaps immediately to `target`'s root position
        // (preserving angle), modes `2`/`3`/`4` were observed moving a displaced child to
        // `nodeName` on the next tick (falling back to `target`'s root when omitted,
        // unresolved `"NoSuchNodeXYZ"`, or an array, preserving angle), and modes
        // `1`/`5`/`6`/`7`/`8` kept sync/position/angle when set on a child already at the
        // head with a stationary player (returning 1; `arg4` `0/1/10/50` showed `0.0` diff)
        // [observed: 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54,
        // `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_04_sync_position_alt_and_degradation_cond` &
        // `jippp_05_sync_modes_rotation_and_arg4`); hypothesis: same-tick snap and active
        // movement for modes `1`/`5`/`6`/`7`/`8`, any per-mode differences on
        // unloaded/cross-cell refs, and any non-zero arg4 semantics remain unobserved].
        "synchronizepositionalt" | "syncposalt" => {
            let Some(r) = subject else { return Some(Ok(zero)) };
            if args.is_empty() || num(args, 0, 0.0) as i64 == 0 {
                let was_synced = g.other.jip13.syncs.remove(&r).is_some();
                return Some(Ok(XVal::Num(f64::from(u8::from(was_synced)))));
            }
            let Some(target) = form(args, 1) else {
                return Some(Ok(zero));
            };
            let sync = fnv_game::ext_state::nvse_jip13::Sync {
                target,
                node: text(args, 2),
                rotation: false,
                z: 0.0,
                fallback_root: true,
            };
            g.other.jip13.syncs.insert(r, sync);
            g.snap_sync_root(r, target);
            XVal::Num(1.0)
        }
        // `child.ModSynchronizedPosition x y z [mode]`: detaches `child` from active sync
        // (`IsSynchronized -> 0`); for omitted/0/2 `mode` (`!= 1`), immediately moves
        // `child` to `target_node_world_pos + (x, y, z)` in world axes (replacing any
        // prior offset and preserving rotation); for `mode == 1`, detaches with zero
        // immediate position or rotation change; returns 0 [observed: 2026-12-28 FNV
        // 1.4.0.525 + JIP PP LN 57.54,
        // `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_04_sync_position_alt_and_degradation_cond`)].
        "modsynchronizedposition" | "modsyncedpos" => {
            let Some(r) = subject else { return Some(Ok(zero)) };
            let Some(sync) = g.other.jip13.syncs.remove(&r) else { return Some(Ok(zero)) };
            let mode = num(args, 3, 0.0) as i64;
            if mode != 1 {
                let offset = [num(args, 0, 0.0) as f32, num(args, 1, 0.0) as f32, num(args, 2, 0.0) as f32];
                g.reposition_synced_world(r, &sync, offset);
            }
            zero
        }
        // `ref.IsSynchronized`: 1 while `ref` is synced to a target, else 0 [observed:
        // 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54,
        // `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_04_sync_position_alt_and_degradation_cond`)].
        "issynchronized" | "issynced" => {
            let synced = subject.is_some_and(|r| g.other.jip13.syncs.contains_key(&r));
            XVal::Num(f64::from(u8::from(synced)))
        }
        // `GetSynchronizedChildren`: 0-arg numeric-returning command (arguments and
        // `array_var`/`string_var` assignment fail to compile in xNVSE); returned 0 on
        // parent, child, and bare calls across all observed classic `SynchronizePosition`
        // and `SynchronizePositionAlt` setups [observed: 2026-12-28 FNV 1.4.0.525 +
        // JIP PP LN 57.54, `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_04_sync_position_alt_and_degradation_cond` &
        // `jippp_06_compile_arity_matrix`)].
        "getsynchronizedchildren" | "getsyncedchildren" => zero,
        // `ref.UpdateNifBlock blockName [pcModel] [flags]`: partial — checks `blockName`
        // (including sparse paths and `pcModel`) on the caller's published tree and replays
        // pending runtime nodes, returning 0; full NIF block mesh reload is not yet wired
        // [observed: 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54,
        // `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_03_sparse_nif_paths_and_translation_modes` &
        // `jippp_06_compile_arity_matrix`); hypothesis: `pcModel` follows JIP's 1=3rd/2=1st
        // convention and `flags` semantics remain unobserved].
        "updatenifblock" | "reloadnifblock" => {
            let block = text(args, 0);
            let pc_model = num(args, 1, 0.0) as i64;
            if let Some(r) = subject {
                if g.has_scene_block(r, &block, pc_model) {
                    g.insert_runtime_nodes();
                }
            }
            zero
        }
        // `UpdatePlayerScopeModel`: partial — 0 args; replays pending runtime nodes on
        // player models, returning 0; dedicated scope-overlay model reload is not yet wired
        // [observed: 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54,
        // `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_03_sparse_nif_paths_and_translation_modes`)].
        "updateplayerscopemodel" | "updatepcscope" => {
            g.insert_runtime_nodes();
            zero
        }
        // `actor.GetCalculatedWeaponDegradationCOND`: 0-arg condition-callable form of
        // `GetCalculatedWeaponDegradation` for the actor's equipped weapon and current
        // ammo [observed: 2026-12-28 FNV 1.4.0.525 + JIP PP LN 57.54,
        // `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`
        // (`jippp_04_sync_position_alt_and_degradation_cond`)].
        "getcalculatedweapondegradationcond" => {
            return call(g, ctx, "getcalculatedweapondegradation", subject, &[]);
        }
        _ => return None,
    };
    Some(Ok(v))
}
