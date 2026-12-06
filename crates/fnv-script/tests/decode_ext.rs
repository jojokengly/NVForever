//! Route 1 (#5922): compiled extender bytes with no source text, built by hand (no game or
//! mod data), read by `decode_ext` into the tree the compiler makes from the source. The
//! layout is docs/spec-notes/ext-bytecode.md.

use fnv_script::ir::*;
use fnv_script::table::FunctionTable;
use fnv_script::unit::{VarDecl, VarType};
use fnv_script::{decode, decode_ext, Decoded};

fn table() -> FunctionTable {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    FunctionTable::load(&p).expect("functions.json loads")
}

// The original's opcodes [observed: schemas/script/command_opcodes.json].
const LET: u16 = 0x1539;
const EVAL: u16 = 0x153A;
const WHILE: u16 = 0x153B;
const LOOP: u16 = 0x153C;
const FOREACH: u16 = 0x153D;
const CONTINUE: u16 = 0x153E;
const BREAK: u16 = 0x153F;
const PRINT: u16 = 0x1541;
const CALL: u16 = 0x1545;
const SET_FUNCTION_VALUE: u16 = 0x1546;
const AR_LIST: u16 = 0x1567;
const GET_FORM_FROM_MOD: u16 = 0x2266;
const LABEL: u16 = 0x149E;
const GOTO: u16 = 0x149F;
const SET_AV: u16 = 0x100F;
const GET_DEAD: u16 = 0x102E;
const GAME_MODE: u16 = 0x0000;

fn le16(v: u16) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

/// opcode u16, length u16, body.
fn st(op: u16, body: &[u8]) -> Vec<u8> {
    [le16(op), le16(body.len() as u16), body.to_vec()].concat()
}

/// A Begin with its event and parameter bytes, the body, End.
fn block(event: u16, params: &[u8], body: &[Vec<u8>]) -> Vec<u8> {
    let inner: Vec<u8> = body.concat();
    let end = st(0x11, &[]);
    let len = (inner.len() + end.len()) as u32;
    [st(0x10, &[le16(event), len.to_le_bytes().to_vec(), params.to_vec()].concat()), inner, end].concat()
}

fn script(blocks: &[Vec<u8>]) -> Vec<u8> {
    [st(0x1D, &[]), blocks.concat()].concat()
}

// Expression tokens.
fn v(ty: u8, index: u16) -> Vec<u8> {
    [vec![b'V', ty], le16(0), le16(index)].concat()
}
fn b(n: u8) -> Vec<u8> {
    vec![b'B', n]
}
fn z(x: f64) -> Vec<u8> {
    [vec![b'Z'], x.to_le_bytes().to_vec()].concat()
}
fn r(i: u16) -> Vec<u8> {
    [vec![b'R'], le16(i)].concat()
}
fn s(text: &str) -> Vec<u8> {
    [vec![b'S'], le16(text.len() as u16), text.as_bytes().to_vec()].concat()
}
/// `X`: calling reference, opcode, u16 length counting itself, arguments.
fn x(on: u16, op: u16, blob: &[u8]) -> Vec<u8> {
    [vec![b'X'], le16(on), le16(op), le16(blob.len() as u16 + 2), blob.to_vec()].concat()
}
/// `F`: u32 length and a whole compiled script.
fn f(script: &[u8]) -> Vec<u8> {
    [vec![b'F'], (script.len() as u32).to_le_bytes().to_vec(), script.to_vec()].concat()
}

/// Expression-style arguments: u8 count, each u16 length counting itself + expression.
fn args(list: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![list.len() as u8];
    for a in list {
        out.extend(le16(a.len() as u16 + 2));
        out.extend(a);
    }
    out
}

const ASSIGN: u8 = 0x00;
const ADD_ASSIGN: u8 = 0x1C;
const LT: u8 = 0x07;
const ADD: u8 = 0x0E;
const MUL: u8 = 0x10;
const NOT: u8 = 0x15;
const FROM: u8 = 0x1A;

fn decode_one(bytes: &[u8]) -> (Block, Decoded) {
    let d = decode_ext(bytes, &table());
    assert_eq!(d.report.raw_total(), 0, "{:?}", d.report);
    (d.program.blocks[0].clone(), d)
}

fn num(n: f64) -> XExpr {
    XExpr::Num { value: n, text: if n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{n}") } }
}
fn local(index: u16, letter: VarLetter) -> XExpr {
    XExpr::Var { var: VarRef { on: None, var: VarSlot::Local { index, letter } }, form: false }
}
fn int_var(index: u16) -> XExpr {
    local(index, VarLetter::Short)
}
fn assign(op: XAssign, t: XExpr, val: XExpr) -> XExpr {
    XExpr::Assign { op, target: Box::new(t), value: Box::new(val) }
}
fn named(name: &str, args: Vec<XExpr>) -> XExpr {
    XExpr::Call { call: XCall { on: None, func: FuncId::Name(name.into()), args } }
}

#[test]
fn let_and_eval_statements_read_as_the_compiler_holds_them() {
    let bytes = script(&[block(
        GAME_MODE,
        &[],
        &[
            st(LET, &args(&[[v(1, 1), b(5), vec![ASSIGN]].concat()])),
            st(LET, &args(&[[v(0, 2), z(0.5), vec![ADD_ASSIGN]].concat()])),
            st(EVAL, &args(&[[v(1, 1), b(2), vec![MUL]].concat()])),
        ],
    )]);
    let (blk, _) = decode_one(&bytes);
    assert_eq!(
        blk.body,
        vec![
            Stmt::Let { expr: assign(XAssign::Set, int_var(1), num(5.0)) },
            Stmt::Let { expr: assign(XAssign::Add, local(2, VarLetter::Float), num(0.5)) },
            Stmt::Eval { expr: XExpr::Binary { op: XOp::Mul, l: Box::new(int_var(1)), r: Box::new(num(2.0)) } },
        ]
    );
    // The vanilla reading leaves them to the source compiler.
    let plain = decode(&bytes, &table());
    assert!(matches!(plain.program.blocks[0].body[0], Stmt::Call { .. }));
}

#[test]
fn loops_nest_with_break_and_continue() {
    let cond = args(&[[v(1, 1), b(5), vec![LT]].concat()]);
    let head = args(&[[v(3, 2), v(3, 3), vec![FROM]].concat()]);
    let bytes = script(&[block(
        GAME_MODE,
        &[],
        &[
            st(WHILE, &[0u32.to_le_bytes().to_vec(), cond].concat()),
            st(LET, &args(&[[v(1, 1), b(1), vec![ADD_ASSIGN]].concat()])),
            st(CONTINUE, &[]),
            st(LOOP, &[]),
            st(FOREACH, &[0u32.to_le_bytes().to_vec(), head].concat()),
            st(BREAK, &[]),
            st(LOOP, &[]),
        ],
    )]);
    let (blk, _) = decode_one(&bytes);
    let arr = |i| local(i, VarLetter::Float);
    assert_eq!(
        blk.body,
        vec![
            Stmt::While {
                cond: XExpr::Binary { op: XOp::Lt, l: Box::new(int_var(1)), r: Box::new(num(5.0)) },
                body: vec![Stmt::Let { expr: assign(XAssign::Add, int_var(1), num(1.0)) }, Stmt::Continue],
            },
            Stmt::ForEach { head: XForEach { var: arr(2), source: arr(3) }, body: vec![Stmt::Break] },
        ]
    );
}

#[test]
fn begin_function_becomes_the_function_block_with_its_parameters() {
    // `Begin Function {iA, fB}`: 01, count, (u16 index, u8 type)…, 00.
    let params = [vec![1, 2], le16(1), vec![1], le16(2), vec![0], vec![0]].concat();
    let bytes = script(&[block(0x000D, &params, &[st(LET, &args(&[[v(1, 1), b(1), vec![ASSIGN]].concat()]))])]);
    let (blk, _) = decode_one(&bytes);
    assert_eq!(blk.event, FUNCTION_BLOCK);
    let p = |index, letter| Arg::Var(VarRef { on: None, var: VarSlot::Local { index, letter } });
    assert_eq!(blk.params, Some(vec![p(1, VarLetter::Short), p(2, VarLetter::Float)]));
    // `{ }`.
    let (blk, _) = decode_one(&script(&[block(0x000D, &[1, 0, 0], &[])]));
    assert_eq!((blk.event, blk.params), (FUNCTION_BLOCK, Some(vec![])));
}

#[test]
fn extender_calls_read_either_argument_style_and_by_catalogue_name() {
    let t = table();
    let list = t.ext_name(AR_LIST).expect("Ar_List is named").to_string();
    let gffm = t.ext_name(GET_FORM_FROM_MOD).expect("GetFormFromMod is named").to_string();
    // Expression-style: `let aL := Ar_List 1 2`.
    let ar = x(0, AR_LIST, &args(&[b(1), b(2)]));
    // Vanilla-style: u16 count, two strings: `GetFormFromMod "Radical.esp" "000834"`.
    let gf = x(0, GET_FORM_FROM_MOD, &[le16(2), le16(11), b"Radical.esp".to_vec(), le16(6), b"000834".to_vec()].concat());
    let bytes = script(&[block(
        GAME_MODE,
        &[],
        &[st(LET, &args(&[[v(3, 1), ar, vec![ASSIGN]].concat()])), st(LET, &args(&[[v(4, 2), gf, vec![ASSIGN]].concat()]))],
    )]);
    let (blk, d) = decode_one(&bytes);
    // The record lists `aL` as a float; the bytes say array.
    let mut vars = vec![VarDecl { index: 1, name: "aL".into(), ty: VarType::FloatOrRef }, VarDecl { index: 2, name: "rF".into(), ty: VarType::FloatOrRef }];
    d.report.type_variables(&mut vars);
    assert_eq!((&vars[0].ty, &vars[1].ty), (&VarType::Other("array_var".into()), &VarType::FloatOrRef));
    let rf = XExpr::Var { var: VarRef { on: None, var: VarSlot::Local { index: 2, letter: VarLetter::Float } }, form: true };
    assert_eq!(
        blk.body,
        vec![
            Stmt::Let { expr: assign(XAssign::Set, local(1, VarLetter::Float), named(&list, vec![num(1.0), num(2.0)])) },
            Stmt::Let {
                expr: assign(
                    XAssign::Set,
                    rf,
                    named(&gffm, vec![XExpr::Str { s: "Radical.esp".into() }, XExpr::Str { s: "000834".into() }]),
                ),
            },
        ]
    );
}

#[test]
fn a_vanilla_call_with_an_inline_expression_runs_as_an_extended_call() {
    // `SetAV Health (iA + 1)`: the actor value as vanilla, then FF FF + length + expression.
    let inline = [v(1, 1), b(1), vec![ADD]].concat();
    let body = [le16(2), le16(0x10), le16(0xFFFF), le16(inline.len() as u16 + 2), inline].concat();
    let plain = [le16(2), le16(0x10), vec![b'n'], 3i32.to_le_bytes().to_vec()].concat();
    let bytes = script(&[block(GAME_MODE, &[], &[st(SET_AV, &body), st(SET_AV, &plain)])]);
    let (blk, _) = decode_one(&bytes);
    let sum = XExpr::Binary { op: XOp::Add, l: Box::new(int_var(1)), r: Box::new(num(1.0)) };
    assert_eq!(
        blk.body[0],
        Stmt::Eval { expr: XExpr::Call { call: XCall { on: None, func: FuncId::Opcode(SET_AV), args: vec![XExpr::Enum { code: 0x10 }, sum] } } }
    );
    // Parameters the vanilla way stay a vanilla call.
    assert!(matches!(&blk.body[1], Stmt::Call { call } if call.opcode == SET_AV));
}

#[test]
fn call_print_and_label_read_as_the_compiler_holds_them() {
    let call_name = table().ext_name(CALL).expect("Call is named").to_string();
    let print_name = table().ext_name(PRINT).expect("Print is named").to_string();
    // `call(udf, 1, 2)`: 01, callee, u8 count, arguments.
    let call = [vec![1], le16(r(1).len() as u16 + 2), r(1), args(&[b(1), b(2)])].concat();
    let bytes = script(&[block(
        GAME_MODE,
        &[],
        &[
            st(CALL, &call),
            st(PRINT, &args(&[[s("hi"), vec![0x1B]].concat()])),
            st(LABEL, &[le16(1), vec![b'n'], 1i32.to_le_bytes().to_vec()].concat()),
        ],
    )]);
    let (blk, _) = decode_one(&bytes);
    assert_eq!(
        blk.body,
        vec![
            Stmt::Eval { expr: named(&call_name, vec![XExpr::Ref { r: RefIndex(1) }, num(1.0), num(2.0)]) },
            Stmt::Eval { expr: named(&print_name, vec![XExpr::Unary { op: XUnary::Stringize, e: Box::new(XExpr::Str { s: "hi".into() }) }]) },
            Stmt::Label { n: 1 },
        ]
    );
}

#[test]
fn a_lambda_reads_as_the_compilers_lambda() {
    // `let rF := {iX} => iX * 2`: SetFunctionValue alone is the lambda's value.
    let sfv = st(SET_FUNCTION_VALUE, &args(&[[v(1, 3), b(2), vec![MUL]].concat()]));
    let inner = script(&[block(0x000D, &[vec![1, 1], le16(3), vec![1, 0]].concat(), &[sfv])]);
    // `let rG := begin function {} let iA += 1 end`.
    let body = st(LET, &args(&[[v(1, 1), b(1), vec![ADD_ASSIGN]].concat()]));
    let inner2 = script(&[block(0x000D, &[1, 0, 0], &[body])]);
    let bytes = script(&[block(
        GAME_MODE,
        &[],
        &[st(LET, &args(&[[v(4, 2), f(&inner), vec![ASSIGN]].concat()])), st(LET, &args(&[[v(4, 4), f(&inner2), vec![ASSIGN]].concat()]))],
    )]);
    let (blk, _) = decode_one(&bytes);
    let rf = |i| XExpr::Var { var: VarRef { on: None, var: VarSlot::Local { index: i, letter: VarLetter::Float } }, form: true };
    let x3 = VarRef { on: None, var: VarSlot::Local { index: 3, letter: VarLetter::Short } };
    let value = XExpr::Binary { op: XOp::Mul, l: Box::new(int_var(3)), r: Box::new(num(2.0)) };
    assert_eq!(
        blk.body,
        vec![
            Stmt::Let { expr: assign(XAssign::Set, rf(2), XExpr::Lambda { params: vec![x3], body: vec![], value: Some(Box::new(value)), index: 0 }) },
            Stmt::Let {
                expr: assign(
                    XAssign::Set,
                    rf(4),
                    XExpr::Lambda { params: vec![], body: vec![Stmt::Let { expr: assign(XAssign::Add, int_var(1), num(1.0)) }], value: None, index: 1 },
                ),
            },
        ]
    );
}

#[test]
fn if_eval_puts_the_extended_expression_in_the_vanilla_condition() {
    // `if eval !(player.GetDead)`: a vanilla If whose condition is one ` X` token of
    // `eval`, its argument expression-style.
    let inner = args(&[[x(1, GET_DEAD, &le16(0)), vec![NOT]].concat()]);
    let cond = [vec![b' ', b'X'], le16(EVAL), le16(inner.len() as u16), inner].concat();
    let if_ = st(0x16, &[le16(1), le16(cond.len() as u16), cond].concat());
    let bytes = script(&[block(GAME_MODE, &[], &[if_, st(0x1E, &[]), st(0x19, &[])])]);
    let (blk, _) = decode_one(&bytes);
    let Stmt::If { arms, .. } = &blk.body[0] else { panic!("{:?}", blk.body) };
    let dead = XExpr::Call { call: XCall { on: Some(Box::new(XExpr::Ref { r: RefIndex(1) })), func: FuncId::Opcode(GET_DEAD), args: vec![] } };
    assert_eq!(arms[0].cond, Expr(vec![Token::X { e: XExpr::Unary { op: XUnary::Not, e: Box::new(dead) } }]));
}

#[test]
fn an_opcode_nothing_names_is_still_read_and_reported() {
    let bytes = script(&[block(GAME_MODE, &[], &[st(0x7F10, &[le16(1), vec![b'n'], 21i32.to_le_bytes().to_vec()].concat())])]);
    let d = decode_ext(&bytes, &table());
    assert_eq!(d.report.raw_total(), 0);
    assert_eq!(
        d.program.blocks[0].body,
        vec![Stmt::Eval { expr: XExpr::Call { call: XCall { on: None, func: FuncId::Opcode(0x7F10), args: vec![num(21.0)] } } }]
    );
    assert!(d.report.issues.iter().any(|i| i.kind == "unknown_opcode" && i.detail == "0x7F10"));
}

#[test]
fn goto_with_variable_target_decodes_to_goto_expr() {
    // Matches FlashlightNVSE `V86flMainScript` SCDA:
    //   `goTo iStackPointer` -> opcode 0x149F, body `01 00 73 49 00`
    //   `goTo 1`             -> opcode 0x149F, body `01 00 6e 01 00 00 00`
    let bytes = script(&[block(
        GAME_MODE,
        &[],
        &[
            st(LABEL, &[le16(1), vec![b'n'], 1i32.to_le_bytes().to_vec()].concat()),
            st(GOTO, &[le16(1), vec![b's'], le16(0x0049)].concat()),
            st(GOTO, &[le16(1), vec![b'n'], 1i32.to_le_bytes().to_vec()].concat()),
        ],
    )]);
    let (blk, _) = decode_one(&bytes);
    assert_eq!(
        blk.body,
        vec![
            Stmt::Label { n: 1 },
            Stmt::GoToExpr { expr: int_var(0x0049) },
            Stmt::GoTo { n: 1 },
        ]
    );
}
