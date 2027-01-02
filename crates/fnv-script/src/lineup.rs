//! Line a unit's compiled bytes up with its source (`fnvtool ext lineup`): the tree the
//! decoder reads from the plugin's bytes against the tree NVForever's compiler makes of
//! the same unit's source. Where they agree, the decoder's reading of those bytes holds
//! for that unit; where they differ or the bytes hold something unread, the report says
//! where, so docs/spec-notes/ext-bytecode.md can record the form [observed] from a
//! contributor's local plugin load order.

use crate::ir::Program;
use crate::table::FunctionTable;
use serde_json::Value;

/// The first place two programs differ: a JSON path and both values there.
#[derive(Debug, Clone, PartialEq)]
pub struct Diff {
    pub path: String,
    pub bytes: Value,
    pub source: Value,
}

impl Diff {
    /// The path without indices (`blocks.body.expr.value.op`), to group differences.
    pub fn kind(&self) -> String {
        self.path.split('.').filter(|p| p.parse::<usize>().is_err()).collect::<Vec<_>>().join(".")
    }
}

/// Compare after leaving out what the two writers may spell differently and that does
/// not change what runs: a number's text, the `form` mark of a variable (the record's
/// list cannot tell `ref` from `float`), a lambda's number, and a function named by
/// opcode or by name (both become the catalogue's name, lower case).
pub fn compare(bytes: &Program, source: &Program, table: &FunctionTable) -> Option<Diff> {
    let mut a = serde_json::to_value(bytes).unwrap_or_default();
    let mut b = serde_json::to_value(source).unwrap_or_default();
    normalize(&mut a, table);
    normalize(&mut b, table);
    first_diff(&a, &b, String::new())
}

fn normalize(v: &mut Value, table: &FunctionTable) {
    match v {
        Value::Object(m) => {
            if m.get("x").and_then(Value::as_str) == Some("num") {
                m.remove("text");
            }
            if m.get("x").and_then(Value::as_str) == Some("lambda") {
                m.remove("index");
            }
            m.remove("form");
            if let (Some(by), Some(id)) = (m.get("by").and_then(Value::as_str), m.get("id")) {
                let name = match (by, id) {
                    ("opcode", Value::Number(n)) => {
                        let op = n.as_u64().unwrap_or_default() as u16;
                        table.get(op).map(|f| f.name.clone()).or_else(|| table.ext_name(op).map(str::to_string)).unwrap_or_else(|| format!("#{op:04x}"))
                    }
                    (_, Value::String(s)) => table.unnumbered.get(&s.to_ascii_lowercase()).map(|u| u.name.clone()).unwrap_or_else(|| s.clone()),
                    _ => String::new(),
                };
                m.clear();
                m.insert("name".into(), Value::String(name.to_ascii_lowercase()));
                return;
            }
            for (_, x) in m.iter_mut() {
                normalize(x, table);
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| normalize(x, table)),
        _ => {}
    }
}

fn first_diff(a: &Value, b: &Value, path: String) -> Option<Diff> {
    let here = || Some(Diff { path: path.clone(), bytes: a.clone(), source: b.clone() });
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut keys: Vec<&String> = x.keys().chain(y.keys()).collect();
            keys.sort();
            keys.dedup();
            for k in keys {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                match (x.get(k), y.get(k)) {
                    (Some(u), Some(w)) => {
                        if let Some(d) = first_diff(u, w, p) {
                            return Some(d);
                        }
                    }
                    (u, w) => {
                        return Some(Diff { path: p, bytes: u.cloned().unwrap_or(Value::Null), source: w.cloned().unwrap_or(Value::Null) });
                    }
                }
            }
            None
        }
        (Value::Array(x), Value::Array(y)) => {
            for (i, (u, w)) in x.iter().zip(y).enumerate() {
                if let Some(d) = first_diff(u, w, format!("{path}.{i}")) {
                    return Some(d);
                }
            }
            (x.len() != y.len()).then(|| Diff { path: format!("{path}.len"), bytes: x.len().into(), source: y.len().into() })
        }
        (Value::Number(x), Value::Number(y)) if x.as_f64() == y.as_f64() => None,
        _ if a == b => None,
        _ => here(),
    }
}

/// The unread operator or token bytes an issue names (`… byte 0xNN …`).
pub fn unread_byte(detail: &str) -> Option<u8> {
    let at = detail.find("operator byte 0x")? + "operator byte 0x".len();
    u8::from_str_radix(detail.get(at..at + 2)?, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_byte_is_found_in_the_reason() {
        assert_eq!(unread_byte("statement 0x1539: unknown token or operator byte 0x0F at byte 9 (next: 0f00)"), Some(0x0F));
        assert_eq!(unread_byte("empty expression"), None);
    }

    #[test]
    fn spelling_differences_are_ignored_and_real_ones_found() {
        use crate::ir::*;
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
        let t = FunctionTable::load(&p).expect("functions.json loads");
        let var = VarRef { on: None, var: VarSlot::Local { index: 1, letter: VarLetter::Short } };
        let prog = |n: &str, form: bool, op: XOp| Program {
            script_name: true,
            blocks: vec![Block {
                event: 0,
                params: None,
                body: vec![Stmt::Let {
                    expr: XExpr::Assign {
                        op: XAssign::Set,
                        classic: false,
                        target: Box::new(XExpr::Var { var, form }),
                        value: Box::new(XExpr::Binary { op, l: Box::new(XExpr::Num { value: 2.0, text: n.into() }), r: Box::new(XExpr::Num { value: 1.0, text: "1".into() }) }),
                    },
                }],
            }],
            top: vec![],
        };
        assert_eq!(compare(&prog("2", false, XOp::Add), &prog("2.0", true, XOp::Add), &t), None);
        let d = compare(&prog("2", false, XOp::Add), &prog("2", false, XOp::Sub), &t).expect("a difference");
        assert_eq!(d.kind(), "blocks.body.expr.value.op");
    }
}
