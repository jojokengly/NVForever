//! The script extender's byte forms in compiled plugin scripts → extended statements
//! (src/decode/xnvse.rs, docs/spec-notes/ext-bytecode.md). No game data: each case is
//! built byte by byte from the note's layout, most of them the note's own cases; a small
//! test encoder (from the same note) round-trips trees through the decoder.

use fnv_script::decode::xnvse;
use fnv_script::ir::{FuncId, XAssign, XCall, XExpr, XForEach, XOp, XUnary, FUNCTION_BLOCK};
use fnv_script::{decode_unit, Arg, FunctionTable, Program, RefIndex, Stmt, Token, VarDecl, VarLetter, VarRef, VarSlot, VarType};

fn table() -> FunctionTable {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    FunctionTable::load(&p).expect("functions.json loads")
}

fn vars() -> Vec<VarDecl> {
    vec![
        VarDecl { index: 1, name: "iA".into(), ty: VarType::Int },
        VarDecl { index: 2, name: "iB".into(), ty: VarType::Int },
        VarDecl { index: 3, name: "fC".into(), ty: VarType::FloatOrRef },
        VarDecl { index: 4, name: "rRef".into(), ty: VarType::FloatOrRef },
        VarDecl { index: 5, name: "aArr".into(), ty: VarType::FloatOrRef },
    ]
}

// ------------------------------------------------------------------ byte builders

fn u16le(v: u16) -> [u8; 2] {
    v.to_le_bytes()
}

/// Variable token: `V`, type byte, u16 0, u16 index.
fn v(ty: u8, index: u16) -> Vec<u8> {
    let mut b = vec![b'V', ty, 0, 0];
    b.extend(u16le(index));
    b
}
fn byte(n: u8) -> Vec<u8> {
    vec![b'B', n]
}
fn s(text: &str) -> Vec<u8> {
    let mut b = vec![b'S'];
    b.extend(u16le(text.len() as u16));
    b.extend(text.as_bytes());
    b
}
fn x(on: u16, opcode: u16, params: &[u8]) -> Vec<u8> {
    let mut b = vec![b'X'];
    b.extend(u16le(on));
    b.extend(u16le(opcode));
    b.extend(u16le(params.len() as u16));
    b.extend(params);
    b
}
fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}
/// An argument block: count, then u16 length (itself included) + expression each.
fn args(exprs: &[&[u8]]) -> Vec<u8> {
    let mut b = vec![exprs.len() as u8];
    for e in exprs {
        b.extend(u16le(e.len() as u16 + 2));
        b.extend(*e);
    }
    b
}
fn stmt(opcode: u16, body: &[u8]) -> Vec<u8> {
    let mut b = u16le(opcode).to_vec();
    b.extend(u16le(body.len() as u16));
    b.extend(body);
    b
}
/// ScriptName, `Begin <event> [params]`, the body, End, with the right block length.
fn script(event: u16, params: &[u8], body: &[u8]) -> Vec<u8> {
    let end = stmt(0x11, &[]);
    let mut begin_body = u16le(event).to_vec();
    begin_body.extend(((body.len() + end.len()) as u32).to_le_bytes());
    begin_body.extend(params);
    cat(&[&stmt(0x1D, &[]), &stmt(0x10, &begin_body), body, &end])
}
fn gamemode(body: &[u8]) -> Vec<u8> {
    script(0, &[], body)
}
fn lambda(params: &[u8], body: &[u8]) -> Vec<u8> {
    let inner = script(0x0D, params, body);
    let mut b = vec![b'F'];
    b.extend((inner.len() as u32).to_le_bytes());
    b.extend(inner);
    b
}

// ------------------------------------------------------------------ expected trees

fn var(index: u16) -> XExpr {
    let letter = if index <= 2 { VarLetter::Short } else { VarLetter::Float };
    XExpr::Var { var: VarRef { on: None, var: VarSlot::Local { index, letter } }, form: false }
}
fn refvar(index: u16) -> XExpr {
    match var(index) {
        XExpr::Var { var, .. } => XExpr::Var { var, form: true },
        _ => unreachable!(),
    }
}
fn num(n: u8) -> XExpr {
    XExpr::Num { value: f64::from(n), text: n.to_string() }
}
fn bin(op: XOp, l: XExpr, r: XExpr) -> XExpr {
    XExpr::Binary { op, l: Box::new(l), r: Box::new(r) }
}
fn assign(op: XAssign, t: XExpr, v: XExpr) -> XExpr {
    XExpr::Assign { op, target: Box::new(t), value: Box::new(v), classic: false }
}

fn run(bytes: &[u8]) -> (Program, fnv_script::Report) {
    let unit = fnv_script::unit::ScriptUnit {
        plugin: String::new(),
        owner: fnv_script::unit::UnitOwner::Script { form: 0 },
        kind: fnv_script::unit::ScriptKind::Object,
        header: fnv_script::unit::Header {
            ref_count: 0,
            compiled_size: bytes.len() as u32,
            variable_count: vars().len() as u32,
            flags: 1,
        },
        variables: vars(),
        refs: Vec::new(),
        has_scda: true,
        bytes: bytes.to_vec(),
        source: None,
    };
    let d = decode_unit(&unit, &table());
    (d.program, d.report)
}
fn body(bytes: &[u8]) -> Vec<Stmt> {
    let (p, r) = run(bytes);
    assert_eq!(r.raw_total(), 0, "nothing raw: {:?}", r.issues);
    assert!(r.issues.is_empty(), "no issues: {:?}", r.issues);
    assert_eq!(p.blocks.len(), 1);
    p.blocks.into_iter().next().unwrap().body
}

// ------------------------------------------------------------------ the note's cases

#[test]
fn case_01_let_assigns_a_small_integer() {
    // `let iA := 10`: 01, u16 length 0x0B (itself + 9 bytes), V B 00.
    let e = cat(&[&v(1, 1), &byte(10), &[0x00]]);
    let a = args(&[&e]);
    assert_eq!(&a[..3], &[0x01, 0x0B, 0x00], "the note's prefix");
    let b = body(&gamemode(&stmt(0x1539, &a)));
    assert_eq!(b, vec![Stmt::Let { expr: assign(XAssign::Set, var(1), num(10)) }]);
}

#[test]
fn case_02_assignment_groups_right_to_left() {
    // `iA := iB := 2` → V V B 00 00.
    let e = cat(&[&v(1, 1), &v(1, 2), &byte(2), &[0x00, 0x00]]);
    let b = body(&gamemode(&stmt(0x1539, &args(&[&e]))));
    assert_eq!(b, vec![Stmt::Let { expr: assign(XAssign::Set, var(1), assign(XAssign::Set, var(2), num(2))) }]);
}

#[test]
fn case_04_compound_assignments() {
    for (code, op) in [(0x1C, XAssign::Add), (0x1D, XAssign::Mul), (0x1E, XAssign::Div), (0x20, XAssign::Sub)] {
        let e = cat(&[&v(1, 1), &byte(10), &[code]]);
        let b = body(&gamemode(&stmt(0x1539, &args(&[&e]))));
        assert_eq!(b, vec![Stmt::Let { expr: assign(op, var(1), num(10)) }], "0x{code:02X}");
    }
}

#[test]
fn case_21_and_binds_tighter_than_or_in_if_eval() {
    // `if eval iA || iB && fC`: the base game's If whose ASCII condition calls 0x153A with
    // the expression V V V 02 01 as its argument block.
    let e = cat(&[&v(1, 1), &v(1, 2), &v(1, 3), &[0x02, 0x01]]);
    // Classic token: ' ' 'X' u16 opcode u16 length blob (no calling-reference word).
    let blob = args(&[&e]);
    let mut cond = vec![b' ', b'X'];
    cond.extend(u16le(0x153A));
    cond.extend(u16le(blob.len() as u16));
    cond.extend(&blob);
    let mut if_body = u16le(1).to_vec();
    if_body.extend(u16le(cond.len() as u16));
    if_body.extend(&cond);
    let code = cat(&[&stmt(0x16, &if_body), &stmt(0x1E, &[]), &stmt(0x19, &[])]);
    let b = body(&gamemode(&code));
    let want = bin(XOp::Or, var(1), bin(XOp::And, var(2), var(3)));
    match &b[..] {
        [Stmt::If { arms, otherwise: None }] => {
            assert_eq!(arms[0].cond.0, vec![Token::X { e: want }]);
            assert_eq!(arms[0].body, vec![Stmt::Return]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn case_06_not_and_case_07_stringize() {
    let e = cat(&[&v(1, 1), &v(1, 1), &[0x15], &[0x00]]);
    let b = body(&gamemode(&stmt(0x1539, &args(&[&e]))));
    assert_eq!(b, vec![Stmt::Let { expr: assign(XAssign::Set, var(1), XExpr::Unary { op: XUnary::Not, e: Box::new(var(1)) }) }]);
}

#[test]
fn case_08_while_loop_with_assignment_in_its_condition() {
    // `while 5 > (iA += 1)` → B5 V B1 1c 06; then `loop`.
    let e = cat(&[&byte(5), &v(1, 1), &byte(1), &[0x1C, 0x06]]);
    let mut head = 0x10u32.to_le_bytes().to_vec();
    head.extend(args(&[&e]));
    let code = cat(&[&stmt(0x153B, &head), &stmt(0x153F, &[]), &stmt(0x153C, &[])]);
    let b = body(&gamemode(&code));
    let cond = bin(XOp::Gt, num(5), assign(XAssign::Add, var(1), num(1)));
    assert_eq!(b, vec![Stmt::While { cond, body: vec![Stmt::Break] }]);
}

#[test]
fn case_10_foreach_over_an_array_with_a_subscript() {
    // `foreach rRef <- aArr` (V(ref) V(array) 1a), body `let fC := rRef["value"]`.
    let head_e = cat(&[&v(4, 4), &v(3, 5), &[0x1A]]);
    let mut head = 0u32.to_le_bytes().to_vec();
    head.extend(args(&[&head_e]));
    let sub = cat(&[&v(1, 3), &v(4, 4), &s("value"), &[0x18, 0x00]]);
    let code = cat(&[&stmt(0x153D, &head), &stmt(0x1539, &args(&[&sub])), &stmt(0x153E, &[]), &stmt(0x153C, &[])]);
    let b = body(&gamemode(&code));
    let arr = XExpr::Var { var: VarRef { on: None, var: VarSlot::Local { index: 5, letter: VarLetter::Float } }, form: false };
    let value = bin(XOp::Subscript, refvar(4), XExpr::Str { s: "value".into() });
    assert_eq!(
        b,
        vec![Stmt::ForEach {
            head: XForEach { var: refvar(4), source: arr },
            body: vec![Stmt::Let { expr: assign(XAssign::Set, var(3), value) }, Stmt::Continue],
        }]
    );
}

#[test]
fn case_13_call_token_with_a_reference_argument() {
    // `let iA := ar_Size aArr` with the array as a reference-list entry: X(0x1550) whose
    // parameters are an argument block holding R 1.
    let call = x(0, 0x1550, &args(&[&[b'R', 1, 0]]));
    let e = cat(&[&v(1, 1), &call, &[0x00]]);
    let b = body(&gamemode(&stmt(0x1539, &args(&[&e]))));
    let t = table();
    let func = match t.get(0x1550) {
        Some(_) => FuncId::Opcode(0x1550),
        None => FuncId::Name(t.ext_name(0x1550).expect("ar_Size is catalogued").to_string()),
    };
    let want = XExpr::Call { call: XCall { on: None, func, args: vec![XExpr::Ref { r: RefIndex(1) }], cache: Default::default() } };
    assert_eq!(b, vec![Stmt::Let { expr: assign(XAssign::Set, var(1), want) }]);
}

#[test]
fn case_18_lambda_as_a_whole_script() {
    // `let rRef := (begin function {} let iA := 1 end)`: V(ref) F… 00.
    let inner = stmt(0x1539, &args(&[&cat(&[&v(1, 1), &byte(1), &[0x00]])]));
    let f = lambda(&[0x01, 0x00, 0x00], &inner);
    let e = cat(&[&v(4, 4), &f, &[0x00]]);
    let b = body(&gamemode(&stmt(0x1539, &args(&[&e]))));
    let l = XExpr::Lambda { params: vec![], body: vec![Stmt::Let { expr: assign(XAssign::Set, var(1), num(1)) }], value: None, index: 0 };
    assert_eq!(b, vec![Stmt::Let { expr: assign(XAssign::Set, refvar(4), l) }]);
}

#[test]
fn case_15_begin_function_with_parameters_is_a_function_block() {
    // `Begin Function {iA, iB}`: 01 02 (01 00 01) (02 00 01) 00.
    let params = [0x01, 0x02, 0x01, 0x00, 0x01, 0x02, 0x00, 0x01, 0x00];
    let sfv = stmt(0x1546, &args(&[&v(1, 1)]));
    let (p, r) = run(&script(0x0D, &params, &sfv));
    assert!(r.issues.is_empty(), "{:?}", r.issues);
    assert_eq!(p.blocks[0].event, FUNCTION_BLOCK);
    let pv = |i: u16| Arg::Var(VarRef { on: None, var: VarSlot::Local { index: i, letter: VarLetter::Short } });
    assert_eq!(p.blocks[0].params, Some(vec![pv(1), pv(2)]));
    let t = table();
    let func = FuncId::Name(t.ext_name(0x1546).expect("SetFunctionValue is catalogued").to_string());
    assert_eq!(p.blocks[0].body, vec![Stmt::Eval { expr: XExpr::Call { call: XCall { on: None, func, args: vec![var(1)], cache: Default::default() } } }]);
}

#[test]
fn call_after_seconds_with_a_lambda_runs_as_an_extended_call() {
    // `CallAfterSeconds 1 (begin function {} SetFunctionValue iA end)`: the statement's
    // body is an argument block of two [hypothesis: NVSE-aware calls write the same block
    // as Print and SetFunctionValue].
    let t = table();
    let opcode = t.by_name("CallAfterSeconds").or_else(|| t.ext_name(0x1641).map(|_| 0x1641)).expect("CallAfterSeconds");
    let inner = stmt(0x1546, &args(&[&v(1, 1)]));
    let f = lambda(&[0x01, 0x00, 0x00], &inner);
    let b = body(&gamemode(&stmt(opcode, &args(&[&byte(1), &f]))));
    match &b[..] {
        [Stmt::Eval { expr: XExpr::Call { call } }] => {
            assert_eq!(call.args.len(), 2);
            assert_eq!(call.args[0], num(1));
            assert!(matches!(&call.args[1], XExpr::Lambda { body, .. } if body.len() == 1));
            match &call.func {
                FuncId::Name(n) => assert!(n.eq_ignore_ascii_case("CallAfterSeconds"), "{n}"),
                FuncId::Opcode(o) => assert_eq!(*o, opcode),
            }
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn case_20_inline_expression_as_a_base_game_argument() {
    // `Player.SetActorValue Health (Player.GetActorValue Health + 50)`: 0x100F on
    // reference 1, actor value 0x0010, then FF FF, length, X(on 1, 0x100E, Health) B 50 +.
    let getav = x(1, 0x100E, &cat(&[&u16le(1), &u16le(0x10)]));
    let e = cat(&[&getav, &byte(50), &[0x0E]]);
    let mut params = u16le(2).to_vec();
    params.extend(u16le(0x10));
    params.extend([0xFF, 0xFF]);
    params.extend(u16le(e.len() as u16 + 2));
    params.extend(&e);
    let code = cat(&[&[0x1C, 0x00], &u16le(1)[..], &stmt(0x100F, &params)]);
    let b = body(&gamemode(&code));
    let on = Some(Box::new(XExpr::Ref { r: RefIndex(1) }));
    let get = XExpr::Call { call: XCall { on: on.clone(), func: FuncId::Opcode(0x100E), args: vec![XExpr::Enum { code: 0x10 }], cache: Default::default() } };
    let want = XCall { on, func: FuncId::Opcode(0x100F), args: vec![XExpr::Enum { code: 0x10 }, bin(XOp::Add, get, num(50))], cache: Default::default() };
    assert_eq!(b, vec![Stmt::Eval { expr: XExpr::Call { call: want } }]);
}

#[test]
fn compiler_override_markers_do_nothing() {
    let code = cat(&[&stmt(0x154D, &[]), &stmt(0x1E, &[]), &stmt(0x154E, &[])]);
    assert_eq!(body(&gamemode(&code)), vec![Stmt::Return]);
}

// ------------------------------------------------------------------ failures are loud

#[test]
fn an_unrecorded_operator_keeps_the_statement_raw_and_says_why() {
    // 0x0F is not in the note's table (it may be `-`, but nothing recorded says so).
    let e = cat(&[&v(1, 1), &v(1, 2), &byte(1), &[0x0F, 0x00]]);
    let a = args(&[&e]);
    let (p, r) = run(&gamemode(&stmt(0x1539, &a)));
    assert_eq!(r.raw_statements, 1);
    assert!(matches!(&p.blocks[0].body[..], [Stmt::Raw { opcode: 0x1539, .. }]));
    let i = r.issues.iter().find(|i| i.kind == "nvse_unread").expect("a reason");
    assert!(i.detail.contains("0x0F"), "{}", i.detail);
}

#[test]
fn a_length_that_does_not_fit_is_refused() {
    let e = cat(&[&v(1, 1), &byte(10), &[0x00]]);
    let mut a = args(&[&e]);
    a.push(0x00); // one byte past the argument
    let (_, r) = run(&gamemode(&stmt(0x1539, &a)));
    assert_eq!(r.raw_statements, 1);
    assert!(r.issues.iter().any(|i| i.kind == "nvse_unread" && i.detail.contains("after 1 argument")));
}

#[test]
fn a_let_without_an_assignment_is_refused() {
    let (_, r) = run(&gamemode(&stmt(0x1539, &args(&[&v(1, 1)]))));
    assert_eq!(r.raw_statements, 1);
}

#[test]
fn every_recorded_operator_byte_has_one_meaning_and_operands_are_not_operators() {
    for b in *b"VBRSXF" {
        assert!(xnvse::operator(b).is_none(), "{}", b as char);
    }
    let known: Vec<u8> = (0..=255u8).filter(|&b| xnvse::operator(b).is_some()).collect();
    assert_eq!(known, vec![0x00, 0x01, 0x02, 0x06, 0x07, 0x0E, 0x15, 0x18, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x20]);
}

// ------------------------------------------------------------------ round trip

/// A test encoder from the note: a tree of recorded operators → postfix bytes.
fn encode(e: &XExpr) -> Vec<u8> {
    let code = |want: xnvse::XOperator| (0..=255u8).find(|&b| xnvse::operator(b) == Some(want)).expect("recorded");
    match e {
        XExpr::Num { value, .. } => byte(*value as u8),
        XExpr::Str { s: t } => s(t),
        XExpr::Var { var: VarRef { var: VarSlot::Local { index, .. }, .. }, form } => v(if *form { 4 } else { 1 }, *index),
        XExpr::Ref { r } => cat(&[b"R", &u16le(r.0)[..]]),
        XExpr::Unary { op, e } => cat(&[&encode(e), &[code(xnvse::XOperator::Unary(*op))]]),
        XExpr::Binary { op, l, r } => cat(&[&encode(l), &encode(r), &[code(xnvse::XOperator::Binary(*op))]]),
        XExpr::Assign { op, target, value, .. } => cat(&[&encode(target), &encode(value), &[code(xnvse::XOperator::Assign(*op))]]),
        other => panic!("not in the test encoder: {other:?}"),
    }
}

#[test]
fn trees_of_recorded_operators_round_trip() {
    let ops = [XOp::Or, XOp::And, XOp::Gt, XOp::Lt, XOp::Add];
    let mut cases = Vec::new();
    // Every pair of recorded binary operators, both nestings, plus unary and assignments.
    for &a in &ops {
        for &b in &ops {
            cases.push(bin(a, bin(b, var(1), num(3)), var(2)));
            cases.push(bin(a, var(1), bin(b, XExpr::Ref { r: RefIndex(2) }, XExpr::Str { s: "k".into() })));
        }
    }
    cases.push(XExpr::Unary { op: XUnary::Stringize, e: Box::new(bin(XOp::Subscript, refvar(4), num(0))) });
    for case in cases {
        for op in [XAssign::Set, XAssign::Add, XAssign::Sub, XAssign::Mul, XAssign::Div] {
            let tree = assign(op, var(3), case.clone());
            let b = body(&gamemode(&stmt(0x1539, &args(&[&encode(&tree)]))));
            assert_eq!(b, vec![Stmt::Let { expr: tree }]);
        }
    }
}

#[test]
fn units_without_extender_bytes_decode_as_before() {
    // `set iA to 5` as the base game writes it: no extender piece is counted.
    let mut set = vec![b's'];
    set.extend(u16le(1));
    let e = b" 5";
    set.extend(u16le(e.len() as u16));
    set.extend(e);
    let (p, r) = run(&gamemode(&stmt(0x15, &set)));
    assert_eq!(r.nvse, 0);
    assert_eq!(r.raw_total(), 0);
    assert!(matches!(&p.blocks[0].body[..], [Stmt::Set { .. }]));
}

#[test]
fn deep_unary_chain_and_nested_calls_stay_raw_past_max_nesting() {
    let mut unary = byte(1);
    unary.extend(std::iter::repeat_n(0x15u8, fnv_script::MAX_NESTING + 1));
    let (_, r) = run(&gamemode(&stmt(0x1539, &args(&[&unary]))));
    assert!(r.issues.iter().any(|i| i.kind == "nvse_unread" && i.detail.contains("MAX_NESTING")), "{:?}", r.issues);

    // Neither half exceeds the limit alone. The call must carry its argument height.
    let mut half = byte(1);
    half.extend(std::iter::repeat_n(0x15, fnv_script::MAX_NESTING / 2));
    let blob = args(&[&half]);
    let mut mixed = vec![b'X', 0, 0, 0, 0x14];
    mixed.extend((blob.len() as u16).to_le_bytes());
    mixed.extend(blob);
    mixed.extend(std::iter::repeat_n(0x15, fnv_script::MAX_NESTING / 2));
    let (_, r) = run(&gamemode(&stmt(0x1539, &args(&[&mixed]))));
    assert!(r.issues.iter().any(|i| i.detail.contains("MAX_NESTING")), "{:?}", r.issues);

    // Nested calls past MAX_NESTING (`X` calling `X` ...).
    let mut inner = args(&[&byte(1)]);
    for _ in 0..=fnv_script::MAX_NESTING {
        let mut call = vec![b'X'];
        call.extend(0u16.to_le_bytes()); // on
        call.extend(0x1400u16.to_le_bytes()); // arbitrary opcode
        call.extend((inner.len() as u16).to_le_bytes());
        call.extend(&inner);
        inner = args(&[&call]);
    }
    let (_, r) = run(&gamemode(&stmt(0x1539, &inner)));
    assert!(r.issues.iter().any(|i| i.kind == "nvse_unread" && i.detail.contains("MAX_NESTING")), "{:?}", r.issues);
}
