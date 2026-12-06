//! Route 1 (docs/design/extender-compat.md §5.2): the bytes the GECK writes, with the
//! script extender loaded, for the extender's syntax (`let`, `eval`, loops, extender
//! functions, lambdas), read into the tree NVForever's own compiler makes from the
//! source (route 2). It runs for units that ship no source text: the layout is in
//! docs/spec-notes/ext-bytecode.md, every piece of it [observed] in compiled plugins
//! whose source is known (the private probe plugin) unless that file says otherwise.
//!
//! Only what the vanilla reader cannot read goes through here: a statement or call
//! whose parameters read the vanilla way exactly stays a vanilla [`Stmt::Call`] or
//! [`Token::Call`], as the compiler makes it.

use super::*;
use crate::ir::{FuncId, XAssign, XCall, XExpr, XForEach, XOp, XUnary, FUNCTION_BLOCK};

/// The extender's statement opcodes [observed: probe plugin; ext-bytecode.md §3].
pub(super) mod xop {
    pub const LET: u16 = 0x1539;
    pub const EVAL: u16 = 0x153A;
    pub const WHILE: u16 = 0x153B;
    pub const LOOP: u16 = 0x153C;
    pub const FOREACH: u16 = 0x153D;
    pub const CONTINUE: u16 = 0x153E;
    pub const BREAK: u16 = 0x153F;
    pub const CALL: u16 = 0x1545;
    /// Empty statements around the body of a `Begin _Name` block [observed: probe
    /// ExtCase23, `Begin _GameMode`]; what they change in the original is not known
    /// [hypothesis: nothing a script can see], so they are skipped.
    pub const UNDERSCORE_OPEN: u16 = 0x154D;
    pub const UNDERSCORE_CLOSE: u16 = 0x154E;
}

/// The event code of `Begin Function` in compiled bytes [observed: probe UDFs; ext-
/// bytecode.md §4]; it becomes [`FUNCTION_BLOCK`].
pub(super) const FUNCTION_EVENT: u16 = 0x000D;
/// A vanilla-style parameter that is an expression: `FF FF`, u16 length (counting
/// itself), the expression [observed].
const INLINE: u16 = 0xFFFF;
/// `<-`, last in a `foreach` head [observed].
const FOREACH_OP: u8 = 0x1A;

/// What the context has recorded so far, to undo a reading that failed.
pub(super) struct Mark {
    issues: usize,
    calls: usize,
    raw: (usize, usize, usize),
    lambdas: u32,
}

impl Ctx<'_> {
    pub(super) fn mark(&self) -> Mark {
        let r = &self.report;
        Mark { issues: r.issues.len(), calls: r.calls, raw: (r.raw_args, r.raw_tokens, r.raw_statements), lambdas: self.lambdas }
    }
    pub(super) fn reset(&mut self, m: Mark) {
        let r = &mut self.report;
        r.issues.truncate(m.issues);
        r.calls = m.calls;
        (r.raw_args, r.raw_tokens, r.raw_statements) = m.raw;
        self.lambdas = m.lambdas;
    }
}

/// `f` on a fresh mark: what it recorded is undone when it gives nothing.
fn attempt<T>(c: &mut Ctx<'_>, f: impl FnOnce(&mut Ctx<'_>) -> Option<T>) -> Option<T> {
    let m = c.mark();
    let v = f(c);
    if v.is_none() {
        c.reset(m);
    }
    v
}

fn int(v: i64) -> XExpr {
    XExpr::Num { value: v as f64, text: v.to_string() }
}

fn float(v: f64) -> XExpr {
    let text = if v.fract() == 0.0 && v.abs() < 1e15 { format!("{}", v as i64) } else { format!("{v}") };
    XExpr::Num { value: v, text }
}

/// `V` type: 0 float, 1 int, 2 string, 3 array, 4 ref [observed: the probe's
/// declarations, ExtProbeExpr01's `float fF` for 0]; the letter the compiler gives each
/// (Short for int only).
fn var(ty: u8, on: u16, index: u16) -> Option<XExpr> {
    if ty > 4 {
        return None;
    }
    let letter = if ty == 1 { VarLetter::Short } else { VarLetter::Float };
    let on = (on != 0).then_some(RefIndex(on));
    Some(XExpr::Var { var: VarRef { on, var: VarSlot::Local { index, letter } }, form: ty == 4 })
}

/// Remember a string or array type of the script's own variable ([`Report::var_types`]).
fn note_type(c: &mut Ctx<'_>, ty: u8, on: u16, index: u16) {
    if on == 0 && matches!(ty, 2 | 3) {
        c.report.var_types.entry(index).or_insert(ty);
    }
}

fn unary(t: u8) -> Option<XUnary> {
    Some(match t {
        0x14 => XUnary::Neg,
        0x15 => XUnary::Not,
        0x1B => XUnary::Stringize,
        0x21 => XUnary::Numericize,
        0x22 => XUnary::Unbox,
        0x25 => XUnary::Box,
        _ => return None,
    })
}

fn assign(t: u8) -> Option<XAssign> {
    Some(match t {
        0x00 => XAssign::Set,
        0x1C => XAssign::Add,
        0x1D => XAssign::Mul,
        0x1E => XAssign::Div,
        0x20 => XAssign::Sub,
        _ => return None,
    })
}

/// Binary operators. 0x05, 0x08 and 0x09 were not met in a plugin with source:
/// [hypothesis: `!=`, `>=`, `<=`, the order of the wiki's NVSE Expressions table, which
/// the observed 0x04 `==`, 0x06 `>`, 0x07 `<` follow].
fn binary(t: u8) -> Option<XOp> {
    Some(match t {
        0x01 => XOp::Or,
        0x02 => XOp::And,
        0x03 => XOp::Slice,
        0x04 => XOp::Eq,
        0x05 => XOp::Ne,
        0x06 => XOp::Gt,
        0x07 => XOp::Lt,
        0x08 => XOp::Ge,
        0x09 => XOp::Le,
        0x0A => XOp::BitOr,
        0x0B => XOp::BitAnd,
        0x0C => XOp::Shl,
        0x0D => XOp::Shr,
        0x0E => XOp::Add,
        0x0F => XOp::Sub,
        0x10 => XOp::Mul,
        0x11 => XOp::Div,
        0x12 => XOp::Mod,
        0x13 => XOp::Pow,
        0x18 => XOp::Subscript,
        _ => return None,
    })
}

/// A postfix expression's operand stack once every token is read.
fn stack(c: &mut Ctx<'_>, bytes: &[u8]) -> Option<Vec<XExpr>> {
    let mut r = Rd::new(bytes);
    let mut st: Vec<XExpr> = Vec::new();
    while r.left() > 0 {
        let t = r.u8()?;
        let e = match t {
            b'V' => {
                let ty = r.u8()?;
                let on = r.u16()?;
                let index = r.u16()?;
                note_type(c, ty, on, index);
                var(ty, on, index)?
            }
            b'G' => XExpr::Var { var: VarRef { on: None, var: VarSlot::Global { global: RefIndex(r.u16()?) } }, form: false },
            b'B' => int(r.u8()?.into()),
            // I and L: two and four bytes [observed: radical!'s expressions read
            // through exactly with these widths]; signed [hypothesis].
            b'I' => int((r.u16()? as i16).into()),
            b'L' => int(r.i32()?.into()),
            b'Z' => float(r.f64()?),
            b'R' => XExpr::Ref { r: RefIndex(r.u16()?) },
            b'S' => {
                let n = r.u16()? as usize;
                XExpr::Str { s: fnv_util::text::decode(r.take(n)?) }
            }
            b'X' => {
                let on = r.u16()?;
                let opcode = r.u16()?;
                let n = r.u16()? as usize;
                let blob = r.take(n.checked_sub(2)?)?;
                let on = (on != 0).then(|| Box::new(XExpr::Ref { r: RefIndex(on) }));
                call(c, on, opcode, blob)?
            }
            b'F' => {
                let n = r.u32()? as usize;
                lambda(c, r.take(n)?)?
            }
            _ => {
                if let Some(op) = unary(t) {
                    let e = st.pop()?;
                    st.push(XExpr::Unary { op, e: Box::new(e) });
                } else if let Some(op) = binary(t) {
                    let (rr, l) = (st.pop()?, st.pop()?);
                    st.push(XExpr::Binary { op, l: Box::new(l), r: Box::new(rr) });
                } else {
                    let op = assign(t)?;
                    let (value, target) = (st.pop()?, st.pop()?);
                    st.push(XExpr::Assign { op, target: Box::new(target), value: Box::new(value) });
                }
                continue;
            }
        };
        st.push(e);
    }
    Some(st)
}

/// One whole expression.
fn expr(c: &mut Ctx<'_>, bytes: &[u8]) -> Option<XExpr> {
    let mut st = stack(c, bytes)?;
    if st.len() == 1 {
        st.pop()
    } else {
        None
    }
}

/// Expression-style arguments: count u8, then each as u16 length (counting itself) and
/// the expression.
fn expr_args(c: &mut Ctx<'_>, blob: &[u8]) -> Option<Vec<XExpr>> {
    let mut r = Rd::new(blob);
    let n = r.u8()?;
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let len = r.u16()? as usize;
        let e = r.take(len.checked_sub(2)?)?;
        out.push(expr(c, e)?);
    }
    (r.left() == 0).then_some(out)
}

/// The one expression of `let`, `eval`, `while`, `Print`…
fn one_arg(c: &mut Ctx<'_>, blob: &[u8]) -> Option<XExpr> {
    let mut a = expr_args(c, blob)?;
    if a.len() == 1 {
        a.pop()
    } else {
        None
    }
}

fn arg_expr(a: Arg) -> Option<XExpr> {
    Some(match a {
        Arg::Int(v) | Arg::Int32(v) => int(v.into()),
        Arg::Float(v) => float(v),
        Arg::Var(var) => XExpr::Var { var, form: false },
        Arg::Ref(r) => XExpr::Ref { r },
        Arg::String(s) => XExpr::Str { s },
        Arg::Enum(code) => XExpr::Enum { code },
        Arg::Axis(c) => XExpr::Axis { c },
        Arg::FormatVars(_) | Arg::Raw(_) => return None,
    })
}

/// How parameter `k` of the function is likely stored: the vanilla table's encoding, or
/// the catalogue's kind for an extender function.
fn preferred(c: &Ctx<'_>, func: &FuncId, k: usize) -> ParamEnc {
    match func {
        FuncId::Opcode(op) => c.table.param_enc(*op, k),
        FuncId::Name(n) => match c.table.unnumbered.get(&n.to_ascii_lowercase()).and_then(|u| u.params.get(k)).map(|p| p.kind.as_str()) {
            Some("string") => ParamEnc::String,
            Some("axis") => ParamEnc::Axis,
            Some("actor_value") => ParamEnc::Enum(String::new()),
            _ => ParamEnc::Value,
        },
    }
}

/// Vanilla-style parameters `k..count` from `r`, each a vanilla parameter or an inline
/// expression, using every byte (as [`params_from`], with the same memo).
#[allow(clippy::too_many_arguments)]
fn vanilla_from(
    c: &mut Ctx<'_>,
    r: &mut Rd<'_>,
    func: &FuncId,
    k: usize,
    count: usize,
    out: &mut Vec<XExpr>,
    failed: &mut HashSet<(usize, usize)>,
) -> bool {
    if failed.contains(&(r.i, k)) {
        return false;
    }
    let at = r.i;
    if k == count {
        let trailer = match func {
            FuncId::Opcode(op) => c.table.trailer(*op),
            FuncId::Name(_) => &[],
        };
        let mut items = Vec::new();
        if trailer_items(r, trailer, &mut items) && r.left() == 0 {
            // A trailer's values (format variables, a count) follow the arguments.
            for a in items {
                match a {
                    Arg::FormatVars(vs) => out.extend(vs.into_iter().filter_map(arg_expr)),
                    a => out.extend(arg_expr(a)),
                }
            }
            return true;
        }
        r.i = at;
        failed.insert((at, k));
        return false;
    }
    // An inline expression.
    if r.b.get(r.i..r.i + 2) == Some(&INLINE.to_le_bytes()[..]) {
        let m = c.mark();
        let save = out.len();
        let got = (|| {
            r.u16()?;
            let len = r.u16()? as usize;
            let e = r.take(len.checked_sub(2)?)?;
            expr(c, e)
        })();
        if let Some(e) = got {
            out.push(e);
            if vanilla_from(c, r, func, k + 1, count, out, failed) {
                return true;
            }
        }
        out.truncate(save);
        c.reset(m);
        r.i = at;
    }
    let pref = preferred(c, func, k);
    let mut encs = vec![pref.clone()];
    for e in [ParamEnc::Value, ParamEnc::String] {
        if !encs.contains(&e) {
            encs.push(e);
        }
    }
    for enc in encs {
        let refvars: &[bool] = if enc == ParamEnc::Value && r.peek() == Some(b'r') && matches!(r.peek_at(3), Some(b's' | b'f')) { &[true, false] } else { &[false] };
        for &refvar in refvars {
            r.i = at;
            let save = out.len();
            if let Some(e) = one_param(r, &enc, refvar).and_then(arg_expr) {
                out.push(e);
                if vanilla_from(c, r, func, k + 1, count, out, failed) {
                    return true;
                }
            }
            out.truncate(save);
        }
    }
    r.i = at;
    failed.insert((at, k));
    false
}

/// Vanilla-style arguments: u16 count, then the parameters.
fn vanilla_args(c: &mut Ctx<'_>, blob: &[u8], func: &FuncId) -> Option<Vec<XExpr>> {
    let mut r = Rd::new(blob);
    let n = r.u16()? as usize;
    let mut out = Vec::with_capacity(n);
    vanilla_from(c, &mut r, func, 0, n, &mut out, &mut HashSet::new()).then_some(out)
}

/// Whether a vanilla function's parameters read the vanilla way, every byte used.
fn vanilla_exact(c: &Ctx<'_>, blob: &[u8], opcode: u16) -> bool {
    if blob.is_empty() {
        return true;
    }
    let mut r = Rd::new(blob);
    let Some(n) = r.u16() else { return false };
    params_from(&mut r, c.table, Some(opcode), 0, n as usize, &mut Vec::new(), &mut HashSet::new())
}

/// The function an opcode names, and whether its arguments are expressions.
fn function(c: &mut Ctx<'_>, opcode: u16) -> (FuncId, bool) {
    if c.table.get(opcode).is_some() {
        return (FuncId::Opcode(opcode), false);
    }
    match c.table.ext_name(opcode) {
        Some(n) => {
            let aware = c.table.unnumbered.get(&n.to_ascii_lowercase()).is_some_and(|u| u.aware);
            (FuncId::Name(n.to_string()), aware)
        }
        None => {
            c.issue("unknown_opcode", format!("0x{opcode:04X}"));
            (FuncId::Opcode(opcode), false)
        }
    }
}

/// A call: its arguments are stored expression-style or vanilla-style (with inline
/// expressions), by function [observed: `Ar_List` the one, `GetFormFromMod` the other];
/// the style the catalogue suggests is tried first and the reading must use every byte.
fn call(c: &mut Ctx<'_>, on: Option<Box<XExpr>>, opcode: u16, blob: &[u8]) -> Option<XExpr> {
    c.report.calls += 1;
    if opcode == xop::CALL {
        return udf_call(c, on, blob);
    }
    let (func, aware) = function(c, opcode);
    let args = if blob.is_empty() {
        Vec::new()
    } else {
        let first = attempt(c, |c| if aware { expr_args(c, blob) } else { vanilla_args(c, blob, &func) });
        match first {
            Some(a) => a,
            None => attempt(c, |c| if aware { vanilla_args(c, blob, &func) } else { expr_args(c, blob) })?,
        }
    };
    if let FuncId::Name(ref name) = func {
        if c.table.classic_extender(opcode).is_some() && args.len() < c.table.classic_required_args(name) {
            return None;
        }
    }
    Some(XExpr::Call { call: XCall { on, func, args } })
}

/// `Call`: `01`, u16 length and the function's expression, then u8 count and the
/// arguments expression-style [observed: probe ExtUdf*, `call(udf 1 2)`].
fn udf_call(c: &mut Ctx<'_>, on: Option<Box<XExpr>>, blob: &[u8]) -> Option<XExpr> {
    let mut r = Rd::new(blob);
    if r.u8()? != 1 {
        return None;
    }
    let n = r.u16()? as usize;
    let callee = expr(c, r.take(n.checked_sub(2)?)?)?;
    let mut args = vec![callee];
    if r.left() > 0 {
        let k = r.u8()?;
        for _ in 0..k {
            let len = r.u16()? as usize;
            let e = r.take(len.checked_sub(2)?)?;
            args.push(expr(c, e)?);
        }
    }
    if r.left() != 0 {
        return None;
    }
    let name = c.table.ext_name(xop::CALL).unwrap_or("Call").to_string();
    Some(XExpr::Call { call: XCall { on, func: FuncId::Name(name), args } })
}

/// A lambda: u32 length, then a whole compiled script (ScriptName, `Begin Function`,
/// body, End) [observed: probe ExtCase/ExtUdf lambdas]. `{params} => expr` compiles to a
/// body of one SetFunctionValue, which reads back as `value`, the way the compiler holds
/// it. Numbered after the lambdas inside it, as the compiler numbers them.
fn lambda(c: &mut Ctx<'_>, bytes: &[u8]) -> Option<XExpr> {
    let stmt = c.stmt;
    let (prog, _) = program(c, bytes);
    c.stmt = stmt;
    let [block] = <[Block; 1]>::try_from(prog.blocks).ok()?;
    if block.event != FUNCTION_BLOCK || !prog.top.is_empty() {
        return None;
    }
    let params = block.params.unwrap_or_default().into_iter().map(|a| if let Arg::Var(v) = a { Some(v) } else { None }).collect::<Option<Vec<_>>>()?;
    let mut body = block.body;
    let mut value = None;
    if let [Stmt::Eval { expr: XExpr::Call { call: XCall { on: None, func: FuncId::Name(n), args } } }] = body.as_mut_slice() {
        if n.eq_ignore_ascii_case("SetFunctionValue") && args.len() == 1 {
            value = args.pop().map(Box::new);
            body.clear();
        }
    }
    let index = c.lambdas;
    c.lambdas += 1;
    Some(XExpr::Lambda { params, body, value, index })
}

/// `Begin Function`'s parameters: `01`, u8 count, each u16 variable index and u8 type,
/// then `00` [observed: probe UDFs, `{ }` is `01 00 00`].
pub(super) fn function_params(c: &mut Ctx<'_>, blob: &[u8]) -> Option<Vec<Arg>> {
    let mut r = Rd::new(blob);
    if r.u8()? != 1 {
        return None;
    }
    let n = r.u8()?;
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let index = r.u16()?;
        let ty = r.u8()?;
        note_type(c, ty, 0, index);
        let Some(XExpr::Var { var, .. }) = var(ty, 0, index) else { return None };
        out.push(Arg::Var(var));
    }
    (r.u8()? == 0 && r.left() == 0).then_some(out)
}

/// A statement of the extender, or a call the vanilla reader cannot read; `None` leaves
/// the statement to it.
pub(super) fn statement(c: &mut Ctx<'_>, f: &Flat<'_>) -> Option<Piece> {
    attempt(c, |c| {
        let body = f.body;
        let empty = body.is_empty();
        Some(match f.opcode {
            xop::LET | xop::EVAL if f.on.is_none() => {
                let e = one_arg(c, body)?;
                Piece::Stmt(if matches!(e, XExpr::Assign { .. }) { Stmt::Let { expr: e } } else { Stmt::Eval { expr: e } })
            }
            // u32 (where the loop ends [hypothesis]), then the condition.
            xop::WHILE if f.on.is_none() => Piece::While(one_arg(c, body.get(4..)?)?),
            xop::FOREACH if f.on.is_none() => {
                let mut r = Rd::new(body.get(4..)?);
                if r.u8()? != 1 {
                    return None;
                }
                let len = r.u16()? as usize;
                let e = r.take(len.checked_sub(2)?)?;
                if r.left() != 0 {
                    return None;
                }
                let (&last, head) = e.split_last()?;
                if last != FOREACH_OP {
                    return None;
                }
                let mut st = stack(c, head)?;
                if st.len() != 2 {
                    return None;
                }
                let source = st.pop()?;
                let var = st.pop()?;
                Piece::ForEach(XForEach { var, source })
            }
            xop::LOOP if empty && f.on.is_none() => Piece::Loop,
            xop::BREAK if empty && f.on.is_none() => Piece::Stmt(Stmt::Break),
            xop::CONTINUE if empty && f.on.is_none() => Piece::Stmt(Stmt::Continue),
            xop::UNDERSCORE_OPEN | xop::UNDERSCORE_CLOSE if empty && f.on.is_none() => Piece::Skip,
            op => {
                if c.table.get(op).is_some() && vanilla_exact(c, body, op) {
                    return None;
                }
                let on = f.on.map(|r| Box::new(XExpr::Ref { r }));
                let e = call(c, on, op, body)?;
                // `Label n` / `GoTo n` / `GoTo <expr>`, as the compiler holds them.
                if let XExpr::Call { call: XCall { on: None, func: FuncId::Name(n), args } } = e {
                    if n.eq_ignore_ascii_case("Label") {
                        if args.is_empty() {
                            return Some(Piece::Stmt(Stmt::Label { n: 0 }));
                        }
                        if let [XExpr::Num { value, .. }] = args.as_slice() {
                            return Some(Piece::Stmt(Stmt::Label { n: *value as i32 }));
                        }
                    } else if n.eq_ignore_ascii_case("GoTo") {
                        if args.is_empty() {
                            return Some(Piece::Stmt(Stmt::GoTo { n: 0 }));
                        }
                        if args.len() == 1 {
                            let target = args.into_iter().next().unwrap();
                            return Some(Piece::Stmt(match target {
                                XExpr::Num { value, .. } => Stmt::GoTo { n: value as i32 },
                                expr => Stmt::GoToExpr { expr },
                            }));
                        }
                    }
                    return Some(Piece::Stmt(Stmt::Eval {
                        expr: XExpr::Call { call: XCall { on: None, func: FuncId::Name(n), args } },
                    }));
                }
                Piece::Stmt(Stmt::Eval { expr: e })
            }
        })
    })
}

/// An `X` token of a vanilla expression (an `if` or `set`): `eval`'s expression, or a
/// call the vanilla reader cannot read; `None` leaves it to the vanilla reader.
pub(super) fn token(c: &mut Ctx<'_>, on: Option<RefIndex>, opcode: u16, blob: &[u8]) -> Option<Token> {
    attempt(c, |c| {
        if opcode == xop::EVAL && on.is_none() {
            return Some(Token::X { e: one_arg(c, blob)? });
        }
        if c.table.get(opcode).is_some() && vanilla_exact(c, blob, opcode) {
            return None;
        }
        let on = on.map(|r| Box::new(XExpr::Ref { r }));
        Some(Token::X { e: call(c, on, opcode, blob)? })
    })
}
