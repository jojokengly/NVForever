//! The script extender's own byte forms inside compiled plugin scripts (`SCDA` that the
//! GECK wrote with xNVSE loaded) → NVForever's extended statements and [`XExpr`] trees.
//! The layout is docs/spec-notes/ext-bytecode.md; this reads only what that note
//! records, and every byte it does not explain fails the piece it is in with a reason,
//! so the unit runs from its source (when it has one) or logs the statement it skips.
//!
//! What is read, with the note's evidence:
//! - statements `let` 0x1539, `while` 0x153B, `loop` 0x153C, `foreach` 0x153D,
//!   `continue` 0x153E, `break` 0x153F [observed: §1], and the compiler-override pair
//!   0x154D/0x154E, which mark a `Begin _Block` and do nothing when run [observed: §1,
//!   case 23];
//! - an argument block of an NVSE-aware function or statement: a count byte, then per
//!   argument a u16 length that counts itself and the argument's postfix expression
//!   [observed: §1 "The u16 after `01` counts the bytes that follow including itself";
//!   hypothesis: `01` is the argument count, so a block of N arguments repeats the
//!   length + expression N times];
//! - the postfix tokens `V` `B` `R` `S` `X` `F` and the one-byte operators of §3
//!   [observed]; an operator byte the note does not list is an error, never a guess;
//! - `Begin Function {…}` (event 0x000D) with its parameter bytes `01`, count, then per
//!   parameter u16 variable index + type byte, then trailing locals [observed: §4];
//! - a lambda (`F`): u32 length, then a whole script holding one Function block [observed:
//!   §4]; its variables are the enclosing script's, as NVForever's lambdas are
//!   [hypothesis: the embedded script carries no variable list of its own].
//!
//! (#9384 adds `fnvtool ext lineup` to check these readings against source text.)

use super::{one_param, params_from, Ctx, Piece, Rd};
use crate::ir::*;
use crate::unit::VarType;
use std::collections::HashSet;

/// The extender's statement opcodes this module reads (ext-bytecode.md §1).
pub mod op {
    pub const LET: u16 = 0x1539;
    pub const EVAL: u16 = 0x153A;
    pub const WHILE: u16 = 0x153B;
    pub const LOOP: u16 = 0x153C;
    pub const FOREACH: u16 = 0x153D;
    pub const CONTINUE: u16 = 0x153E;
    pub const BREAK: u16 = 0x153F;
    /// Emitted after `Begin _GameMode` / before its `End` [observed: case 23].
    pub const OVERRIDE_BEGIN: u16 = 0x154D;
    pub const OVERRIDE_END: u16 = 0x154E;
    /// `Begin Function {…}` [observed: cases 15, 17, 18, 19].
    pub const FUNCTION_EVENT: u16 = 0x000D;
}

/// Why a piece could not be read: where (byte offset in the piece) and what.
#[derive(Debug, Clone, PartialEq)]
pub struct XErr {
    pub at: usize,
    pub why: String,
}

fn err<T>(at: usize, why: impl Into<String>) -> Result<T, XErr> {
    Err(XErr { at, why: why.into() })
}

/// What an operator byte does [observed: ext-bytecode.md §3, the case after each].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum XOperator {
    Assign(XAssign),
    Binary(XOp),
    Unary(XUnary),
    /// `<-`, only as the last token of a `foreach` head.
    Arrow,
}

/// The operator a byte stands for, when ext-bytecode.md §3 records it.
pub fn operator(b: u8) -> Option<XOperator> {
    use XOperator::*;
    Some(match b {
        0x00 => Assign(XAssign::Set),   // case 01
        0x01 => Binary(XOp::Or),        // case 21
        0x02 => Binary(XOp::And),       // case 21
        0x06 => Binary(XOp::Gt),        // case 08
        0x07 => Binary(XOp::Lt),        // case 07
        0x0E => Binary(XOp::Add),       // cases 15, 20
        0x15 => Unary(XUnary::Not),     // case 06
        0x18 => Binary(XOp::Subscript), // cases 10, 13
        0x1A => Arrow,                  // cases 10, 11
        0x1B => Unary(XUnary::Stringize), // case 07
        0x1C => Assign(XAssign::Add),   // cases 04, 05
        0x1D => Assign(XAssign::Mul),   // case 04
        0x1E => Assign(XAssign::Div),   // case 04
        0x20 => Assign(XAssign::Sub),   // cases 04, 05
        _ => return None,
    })
}

/// The operand tags of §3.
const T_VAR: u8 = b'V';
const T_BYTE: u8 = b'B';
const T_REF: u8 = b'R';
const T_STR: u8 = b'S';
const T_CALL: u8 = b'X';
const T_LAMBDA: u8 = b'F';

/// A parsed expression: a value, or a `foreach` head (`var <- source`).
enum Parsed {
    Expr(XExpr),
    Arrow(XExpr, XExpr),
}

impl Ctx<'_> {
    fn letter(&self, index: u16) -> VarLetter {
        match self.vars.iter().find(|v| v.index == u32::from(index)).map(|v| &v.ty) {
            Some(VarType::Int) => VarLetter::Short,
            _ => VarLetter::Float,
        }
    }

    /// The function an opcode names, as the compiler names it: by opcode when the
    /// function table has it, else by the catalogue's name for the extender's number.
    fn func_id(&self, opcode: u16) -> FuncId {
        match (self.table.get(opcode), self.table.ext_name(opcode)) {
            (None, Some(name)) => FuncId::Name(name.to_string()),
            _ => FuncId::Opcode(opcode),
        }
    }
}

/// One postfix expression that must use `b` exactly.
fn expression(c: &mut Ctx<'_>, b: &[u8], base: usize, arrow_ok: bool) -> Result<Parsed, XErr> {
    if c.depth >= crate::MAX_NESTING {
        return err(base, format!("expression nested past MAX_NESTING ({})", crate::MAX_NESTING));
    }
    type Item = (XExpr, usize);
    let mut r = Rd::new(b);
    let mut stack: Vec<Item> = Vec::new();
    let pop2 = |stack: &mut Vec<Item>, at: usize, what: &str| -> Result<(Item, Item), XErr> {
        let rhs = stack.pop();
        let lhs = stack.pop();
        match (lhs, rhs) {
            (Some(l), Some(r)) => Ok((l, r)),
            _ => err(at, format!("{what} with fewer than two operands")),
        }
    };
    let base_depth = c.depth;
    let push_node = |stack: &mut Vec<(XExpr, usize)>, at: usize, expr: XExpr, depth: usize| -> Result<(), XErr> {
        if base_depth + depth > crate::MAX_NESTING {
            return err(at, format!("expression nested past MAX_NESTING ({})", crate::MAX_NESTING));
        }
        stack.push((expr, depth));
        Ok(())
    };
    while r.left() > 0 {
        let at = base + r.i;
        let t = r.u8().unwrap_or_default();
        let short = |r: &Rd<'_>| XErr { at: base + r.i, why: format!("token 0x{t:02X} cut short") };
        match t {
            T_VAR => {
                let ty = r.u8().ok_or_else(|| short(&r))?;
                let on = r.u16().ok_or_else(|| short(&r))?;
                let index = r.u16().ok_or_else(|| short(&r))?;
                if on != 0 {
                    // The note saw this word as 0 only; what else it can hold is unknown.
                    return err(at, format!("variable token with 0x{on:04X} in its second field (only 0 is recorded)"));
                }
                if !(1..=4).contains(&ty) {
                    return err(at, format!("variable token of type {ty} (1-4 are recorded)"));
                }
                let var = VarRef { on: None, var: VarSlot::Local { index, letter: c.letter(index) } };
                push_node(&mut stack, at, XExpr::Var { var, form: ty == 4 }, 1)?;
            }
            T_BYTE => {
                let v = r.u8().ok_or_else(|| short(&r))?;
                push_node(&mut stack, at, XExpr::Num { value: f64::from(v), text: v.to_string() }, 1)?;
            }
            T_REF => {
                let idx = r.u16().ok_or_else(|| short(&r))?;
                push_node(&mut stack, at, XExpr::Ref { r: RefIndex(idx) }, 1)?;
            }
            T_STR => {
                let n = r.u16().ok_or_else(|| short(&r))?;
                let s = r.take(n as usize).ok_or_else(|| short(&r))?;
                push_node(&mut stack, at, XExpr::Str { s: fnv_util::text::decode(s) }, 1)?;
            }
            T_CALL => {
                let on = r.u16().ok_or_else(|| short(&r))?;
                let opcode = r.u16().ok_or_else(|| short(&r))?;
                let n = r.u16().ok_or_else(|| short(&r))?;
                let start = base + r.i;
                let blob = r.take(n as usize).ok_or_else(|| short(&r))?;
                let on = (on != 0).then(|| Box::new(XExpr::Ref { r: RefIndex(on) }));
                let saved = c.depth;
                c.depth += 1;
                let previous = std::mem::replace(&mut c.peak, c.depth);
                let call = inner_call(c, on, opcode, blob, start);
                let height = c.peak - saved;
                c.peak = previous.max(c.peak);
                c.depth = saved;
                push_node(&mut stack, at, call?, height)?;
            }
            T_LAMBDA => {
                let n = r.u32().ok_or_else(|| short(&r))?;
                let start = base + r.i;
                let sub = r.take(n as usize).ok_or_else(|| short(&r))?;
                let saved = c.depth;
                c.depth += 1;
                let previous = std::mem::replace(&mut c.peak, c.depth);
                let lam = lambda(c, sub, start);
                let height = c.peak - saved;
                c.peak = previous.max(c.peak);
                c.depth = saved;
                push_node(&mut stack, at, lam?, height)?;
            }
            _ => match operator(t) {
                Some(XOperator::Assign(op)) => {
                    let ((target, td), (value, vd)) = pop2(&mut stack, at, "assignment")?;
                    push_node(&mut stack, at, XExpr::Assign { op, target: Box::new(target), value: Box::new(value), classic: false }, td.max(vd) + 1)?;
                }
                Some(XOperator::Binary(op)) => {
                    let ((l, ld), (rr, rd)) = pop2(&mut stack, at, "operator")?;
                    push_node(&mut stack, at, XExpr::Binary { op, l: Box::new(l), r: Box::new(rr) }, ld.max(rd) + 1)?;
                }
                Some(XOperator::Unary(op)) => {
                    let Some((e, ed)) = stack.pop() else { return err(at, "unary operator with no operand") };
                    push_node(&mut stack, at, XExpr::Unary { op, e: Box::new(e) }, ed + 1)?;
                }
                Some(XOperator::Arrow) => {
                    if !arrow_ok || r.left() > 0 {
                        return err(at, "`<-` outside the end of a foreach head");
                    }
                    let ((var, _), (source, _)) = pop2(&mut stack, at, "`<-`")?;
                    if !stack.is_empty() {
                        return err(at, format!("{} operand(s) left over", stack.len()));
                    }
                    return Ok(Parsed::Arrow(var, source));
                }
                None => return err(at, format!("unknown token or operator byte 0x{t:02X}")),
            },
        }
    }
    match (stack.pop(), stack.is_empty()) {
        (Some((e, height)), true) => {
            c.peak = c.peak.max(base_depth + height);
            Ok(Parsed::Expr(e))
        }
        (None, _) => err(base, "empty expression"),
        (Some(_), false) => err(base + b.len(), format!("{} operand(s) left over", stack.len() + 1)),
    }
}

/// An argument block: count byte, then each argument as u16 length (itself included) +
/// expression. Must use `b` exactly.
fn args_block(c: &mut Ctx<'_>, b: &[u8], base: usize, arrow_ok: bool) -> Result<Vec<Parsed>, XErr> {
    let mut r = Rd::new(b);
    let Some(count) = r.u8() else { return err(base, "empty argument block") };
    let mut out = Vec::with_capacity(count as usize);
    for k in 0..count {
        let at = base + r.i;
        let Some(len) = r.u16() else { return err(at, format!("argument {} has no length", k + 1)) };
        if len < 2 {
            return err(at, format!("argument length {len} shorter than its own field"));
        }
        let start = base + r.i;
        let Some(e) = r.take(len as usize - 2) else { return err(at, format!("argument {} runs past the block", k + 1)) };
        out.push(expression(c, e, start, arrow_ok)?);
    }
    if r.left() > 0 {
        return err(base + r.i, format!("{} byte(s) after {count} argument(s)", r.left()));
    }
    Ok(out)
}

fn plain(p: Vec<Parsed>, base: usize) -> Result<Vec<XExpr>, XErr> {
    p.into_iter()
        .map(|p| match p {
            Parsed::Expr(e) => Ok(e),
            Parsed::Arrow(..) => err(base, "`<-` outside a foreach head"),
        })
        .collect()
}

/// A classic argument as an expression.
fn arg_expr(a: Arg) -> Option<XExpr> {
    Some(match a {
        Arg::Int(v) => XExpr::Num { value: f64::from(v), text: v.to_string() },
        Arg::Float(v) => XExpr::Num { value: v, text: v.to_string() },
        Arg::Ref(r) => XExpr::Ref { r },
        Arg::Var(var) => XExpr::Var { var, form: false },
        Arg::Enum(code) => XExpr::Enum { code },
        Arg::Axis(c) => XExpr::Axis { c },
        Arg::String(s) => XExpr::Str { s },
        Arg::FormatVars(_) | Arg::Int32(_) | Arg::Raw(_) => return None,
    })
}

/// A classic parameter block read exactly (u16 count + parameters), as expressions.
fn classic_args(c: &Ctx<'_>, opcode: u16, b: &[u8]) -> Option<Vec<XExpr>> {
    if b.is_empty() {
        return Some(Vec::new());
    }
    let mut r = Rd::new(b);
    let count = r.u16()?;
    let mut out = Vec::new();
    if !params_from(&mut r, c.table, Some(opcode), 0, count as usize, &mut out, &mut HashSet::new()) {
        return None;
    }
    out.into_iter().map(arg_expr).collect()
}

/// A classic parameter block in which a parameter can be an inline expression: `FF FF`,
/// u16 length, the expression [observed: ext-bytecode.md §5, case 20; hypothesis: the
/// length counts itself, as an argument block's does]. Must use `b` exactly.
fn mixed_args(c: &mut Ctx<'_>, opcode: u16, b: &[u8], base: usize) -> Result<Vec<XExpr>, XErr> {
    let mut r = Rd::new(b);
    let Some(count) = r.u16() else { return err(base, "parameter block too short for a count") };
    let mut out = Vec::with_capacity(count as usize);
    let mut inline = false;
    for k in 0..count as usize {
        if r.peek() == Some(0xFF) && r.peek_at(1) == Some(0xFF) {
            r.i += 2;
            let at = base + r.i;
            let Some(len) = r.u16() else { return err(at, "inline expression has no length") };
            if len < 2 {
                return err(at, format!("inline expression length {len} shorter than its own field"));
            }
            let start = base + r.i;
            let Some(e) = r.take(len as usize - 2) else { return err(at, "inline expression runs past the block") };
            out.extend(plain(vec![expression(c, e, start, false)?], start)?);
            inline = true;
            continue;
        }
        let enc = c.table.classic_param_enc(opcode, k);
        match one_param(&mut r, &enc, false).and_then(arg_expr) {
            Some(e) => out.push(e),
            None => return err(base + r.i, format!("parameter {} is neither a classic value nor an inline expression", k + 1)),
        }
    }
    if r.left() > 0 {
        return err(base + r.i, format!("{} byte(s) after {count} parameter(s)", r.left()));
    }
    if !inline {
        return err(base, "no inline expression");
    }
    Ok(out)
}

/// The arguments of a call whose parameters are an argument block, or a classic block
/// with inline expressions. The table's functions try the classic forms first, the
/// extender's the argument block first; each reading must use the bytes exactly.
fn call_args(c: &mut Ctx<'_>, opcode: u16, b: &[u8], base: usize) -> Result<Vec<XExpr>, XErr> {
    if b.is_empty() {
        return Ok(Vec::new());
    }
    let classic_first = c.table.get(opcode).is_some();
    if classic_first {
        if let Some(a) = classic_args(c, opcode, b) {
            return Ok(a);
        }
        if let Ok(a) = mixed_args(c, opcode, b, base) {
            return Ok(a);
        }
    }
    match args_block(c, b, base, false).and_then(|p| plain(p, base)) {
        Ok(a) => Ok(a),
        Err(e) if classic_first => Err(e),
        Err(e) => {
            if let Some(a) = classic_args(c, opcode, b) {
                return Ok(a);
            }
            mixed_args(c, opcode, b, base).map_err(|_| e)
        }
    }
}

/// A call token inside an extender expression.
fn inner_call(c: &mut Ctx<'_>, on: Option<Box<XExpr>>, opcode: u16, blob: &[u8], base: usize) -> Result<XExpr, XErr> {
    let args = call_args(c, opcode, blob, base)?;
    Ok(XExpr::Call { call: XCall { on, func: c.func_id(opcode), args, cache: Default::default() } })
}

/// A lambda: a whole script with one Function block, its variables the enclosing
/// script's.
fn lambda(c: &mut Ctx<'_>, sub: &[u8], base: usize) -> Result<XExpr, XErr> {
    let index = c.lambdas;
    c.lambdas += 1;
    let d = super::decode_in(sub, c);
    let mut blocks = d.program.blocks;
    if blocks.len() != 1 || !d.program.top.is_empty() {
        return err(base, format!("lambda holds {} block(s) and {} loose statement(s)", blocks.len(), d.program.top.len()));
    }
    let block = blocks.remove(0);
    if block.event != FUNCTION_BLOCK {
        return err(base, format!("lambda's block has event 0x{:04X}, not a Function block", block.event));
    }
    let params = block
        .params
        .unwrap_or_default()
        .into_iter()
        .map(|a| match a {
            Arg::Var(v) => Ok(v),
            _ => err(base, "lambda parameter is not a variable"),
        })
        .collect::<Result<Vec<_>, _>>()?;
    // What the body could not read stays in the body as raw pieces (they log when they
    // run) and in the unit's count, so a unit with source still runs from it.
    c.report.raw_args += d.report.raw_args;
    c.report.raw_tokens += d.report.raw_tokens;
    c.report.raw_statements += d.report.raw_statements;
    c.report.nvse += d.report.nvse;
    let stmt = c.stmt;
    for mut i in d.report.issues {
        i.detail = format!("in lambda {index}: {} (statement {})", i.detail, i.statement);
        i.statement = stmt;
        c.report.issues.push(i);
    }
    Ok(XExpr::Lambda { params, body: block.body, value: None, index })
}

fn describe(e: &XErr, bytes: &[u8]) -> String {
    let from = e.at.min(bytes.len());
    let to = (from + 12).min(bytes.len());
    format!("{} at byte {} (next: {})", e.why, e.at, fnv_util::sha256::to_hex(&bytes[from..to]))
}

/// The extender's own statements; `None` for any other opcode.
pub(super) fn statement(c: &mut Ctx<'_>, opcode: u16, body: &[u8]) -> Option<Result<Piece, String>> {
    let empty = |p: Piece| Some(if body.is_empty() { Ok(p) } else { Err(format!("{} byte(s) in an empty statement", body.len())) });
    let r = match opcode {
        op::LOOP => return empty(Piece::Loop),
        op::CONTINUE => return empty(Piece::Stmt(Stmt::Continue)),
        op::BREAK => return empty(Piece::Stmt(Stmt::Break)),
        op::OVERRIDE_BEGIN | op::OVERRIDE_END => return empty(Piece::Nop),
        op::LET => args_block(c, body, 0, false).and_then(|p| plain(p, 0)).and_then(|mut a| match (a.len(), a.pop()) {
            (1, Some(e @ XExpr::Assign { .. })) => Ok(Piece::Stmt(Stmt::Let { expr: e })),
            (n, _) => err(0, format!("let with {n} argument(s), not one assignment")),
        }),
        op::WHILE | op::FOREACH => {
            // u32: a jump size [hypothesis, §1]; the loop is rebuilt from `loop` instead.
            if body.len() < 4 {
                return Some(Err("loop head shorter than its jump".into()));
            }
            args_block(c, &body[4..], 4, opcode == op::FOREACH).and_then(|mut a| match (opcode, a.len(), a.pop()) {
                (op::WHILE, 1, Some(Parsed::Expr(e))) => Ok(Piece::While(e)),
                (op::FOREACH, 1, Some(Parsed::Arrow(var, source))) => Ok(Piece::ForEach(XForEach { var, source })),
                (_, n, _) => err(4, format!("loop head with {n} argument(s) of the wrong form")),
            })
        }
        _ => return None,
    };
    if r.is_ok() {
        c.report.nvse += 1;
    }
    Some(r.map_err(|e| describe(&e, body)))
}

/// A function call statement whose classic reading failed, read as an NVSE-aware call
/// (argument block or inline expressions): an [`Stmt::Eval`] of the call.
pub(super) fn call_statement(c: &mut Ctx<'_>, on: Option<RefIndex>, opcode: u16, body: &[u8]) -> Result<Stmt, String> {
    let on = on.map(|r| Box::new(XExpr::Ref { r }));
    let e = inner_call(c, on, opcode, body, 0).map_err(|e| describe(&e, body))?;
    c.report.nvse += 1;
    Ok(Stmt::Eval { expr: e })
}

/// A call token of a classic expression whose classic reading failed: `eval <expr>`
/// (0x153A) is the expression itself [observed: §1 `if eval`], any other call an
/// extended call.
pub(super) fn call_token(c: &mut Ctx<'_>, on: Option<RefIndex>, opcode: u16, blob: &[u8]) -> Result<Token, String> {
    if opcode == op::EVAL && on.is_none() {
        let mut a = args_block(c, blob, 0, false).and_then(|p| plain(p, 0)).map_err(|e| describe(&e, blob))?;
        if a.len() != 1 {
            return Err(format!("eval with {} arguments", a.len()));
        }
        c.report.nvse += 1;
        return Ok(Token::X { e: a.remove(0) });
    }
    let on = on.map(|r| Box::new(XExpr::Ref { r }));
    let e = inner_call(c, on, opcode, blob, 0).map_err(|e| describe(&e, blob))?;
    c.report.nvse += 1;
    Ok(Token::X { e })
}
