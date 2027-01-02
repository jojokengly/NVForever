//! `fnvtool script empty-refs`: the calls in quest scripts that stop the script where their
//! reference is empty (fnv.script.empty-refs/1, #10586): a call on a local variable, on a
//! line of its own [observed: docs/spec-notes/scripts.md §4.2,
//! capture p169]. The output names forms and functions and
//! quotes no script text.

use fnv_game::GameData;
use fnv_script::ir::{RefIndex, Token, VarRef, VarSlot};
use fnv_script::unit::RefSlot;
use fnv_script::{Expr, Program, ScriptUnit, Stmt};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// How much the script itself does to have the variable filled when it reaches the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Care {
    /// Nothing seen: the first to look at.
    Bare,
    /// The variable is set earlier in the statement list the call stands in, or in one
    /// around it.
    SetBefore,
    /// A condition around the call reads the variable.
    Tested,
}

impl Care {
    fn key(self) -> &'static str {
        match self {
            Care::Bare => "bare",
            Care::SetBefore => "set_before",
            Care::Tested => "tested",
        }
    }
}

/// One such call: the block's event, the function and the variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmptyCall {
    pub event: u16,
    pub opcode: u16,
    pub variable: u32,
    pub care: Care,
}

struct Walk<'a> {
    unit: &'a ScriptUnit,
    event: u16,
    /// The variables the conditions around the statement read.
    tested: Vec<BTreeSet<u32>>,
    /// The variables set so far in each statement list around it.
    set: Vec<BTreeSet<u32>>,
    out: Vec<EmptyCall>,
}

impl Walk<'_> {
    fn local(&self, r: RefIndex) -> Option<u32> {
        match self.unit.slot(r) {
            Some(RefSlot::Local(i)) => Some(i),
            _ => None,
        }
    }

    fn own_var(v: &VarRef) -> Option<u32> {
        match (&v.on, &v.var) {
            (None, VarSlot::Local { index, .. }) => Some(u32::from(*index)),
            _ => None,
        }
    }

    fn reads(&self, e: &Expr) -> BTreeSet<u32> {
        e.0.iter()
            .filter_map(|t| match t {
                Token::Var { var } => Self::own_var(var),
                Token::Ref { r } => self.local(*r),
                Token::Call { call } => call.on.and_then(|r| self.local(r)),
                _ => None,
            })
            .collect()
    }

    fn body(&mut self, body: &[Stmt]) {
        self.set.push(BTreeSet::new());
        for st in body {
            match st {
                Stmt::Set { target, .. } => {
                    if let (Some(i), Some(set)) = (Self::own_var(target), self.set.last_mut()) {
                        set.insert(i);
                    }
                }
                Stmt::Call { call } => {
                    if let Some(variable) = call.on.and_then(|r| self.local(r)) {
                        let has = |sets: &[BTreeSet<u32>]| sets.iter().any(|s| s.contains(&variable));
                        let care = if has(&self.tested) {
                            Care::Tested
                        } else if has(&self.set) {
                            Care::SetBefore
                        } else {
                            Care::Bare
                        };
                        self.out.push(EmptyCall { event: self.event, opcode: call.opcode, variable, care });
                    }
                }
                Stmt::If { arms, otherwise } => {
                    // A later arm runs with the earlier conditions read, too.
                    let before = self.tested.len();
                    for arm in arms {
                        let reads = self.reads(&arm.cond);
                        self.tested.push(reads);
                        self.body(&arm.body);
                    }
                    if let Some(o) = otherwise {
                        self.body(o);
                    }
                    self.tested.truncate(before);
                }
                Stmt::While { body, .. } | Stmt::ForEach { body, .. } => self.body(body),
                _ => {}
            }
        }
        self.set.pop();
    }
}

/// The calls of `program` on a variable of its own, on a line of their own, in order.
pub fn calls(unit: &ScriptUnit, program: &Program) -> Vec<EmptyCall> {
    let mut w = Walk { unit, event: 0, tested: Vec::new(), set: Vec::new(), out: Vec::new() };
    for b in &program.blocks {
        w.event = b.event;
        w.body(&b.body);
    }
    w.out
}

/// The report over the load order's quest scripts, those with a bare call first.
pub fn report(data: &GameData) -> Value {
    let mut by_script: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for q in data.quests.values() {
        if let Some(s) = q.script {
            by_script.entry(s).or_default().push(q);
        }
    }
    let mut totals = BTreeMap::from([("bare", 0u64), ("set_before", 0), ("tested", 0)]);
    let mut rows: Vec<(Care, Value)> = Vec::new();
    for (form, quests) in &by_script {
        let Some(c) = data.script(*form) else { continue };
        let found = calls(&c.unit, &c.program);
        let Some(least) = found.iter().map(|c| c.care).min() else { continue };
        let calls: Vec<Value> = found
            .iter()
            .map(|f| {
                *totals.entry(f.care.key()).or_default() += 1;
                let name = data.table.get(f.opcode).map_or_else(|| format!("0x{:04X}", f.opcode), |t| t.name.clone());
                json!({"function": name, "variable": f.variable, "event": f.event, "care": f.care.key()})
            })
            .collect();
        let quests: Vec<Value> = quests.iter().map(|q| json!({"form": format!("0x{:08X}", q.form.0), "edid": q.edid, "start_enabled": q.start_enabled()})).collect();
        rows.push((least, json!({"script": format!("0x{:08X}", form.0), "plugin": c.unit.plugin, "care": least.key(), "quests": quests, "calls": calls})));
    }
    rows.sort_by_key(|r| r.0);
    let scripts_bare = rows.iter().filter(|r| r.0 == Care::Bare).count();
    json!({
        "schema": "fnv.script.empty-refs/1",
        "load_order": data.load_order,
        "summary": {"quest_scripts": by_script.len(), "with_such_a_call": rows.len(), "with_a_bare_call": scripts_bare, "calls": totals},
        "scripts": rows.into_iter().map(|r| r.1).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_script::ir::{Arm, Block, Call, VarLetter};
    use fnv_script::{ScriptKind, UnitOwner};

    #[test]
    fn a_call_is_bare_unless_the_script_set_or_tested_its_variable() {
        // Slots 1 and 2: the variables 7 and 8; slot 3 a form.
        let unit = ScriptUnit {
            plugin: "A.esp".into(),
            owner: UnitOwner::Script { form: 0x0100_0800 },
            kind: ScriptKind::Quest,
            header: Default::default(),
            variables: vec![],
            refs: vec![RefSlot::Local(7), RefSlot::Local(8), RefSlot::Form(0x14)],
            has_scda: true,
            bytes: vec![],
            source: None,
        };
        let call = |slot| Stmt::Call { call: Call { on: Some(RefIndex(slot)), opcode: 0x1021, has_params: false, args: vec![] } };
        let var = |index| VarRef { on: None, var: VarSlot::Local { index, letter: VarLetter::Float } };
        let set = |index| Stmt::Set { target: var(index), expr: Expr(vec![Token::Ref { r: RefIndex(3) }]) };
        let test = |index, body| Stmt::If { arms: vec![Arm { cond: Expr(vec![Token::Var { var: var(index) }]), body }], otherwise: Some(vec![call(2)]) };
        let body = vec![call(1), call(3), test(7, vec![call(1)]), set(8), test(7, vec![set(7), call(2)]), call(1)];
        let program = Program { blocks: vec![Block { event: 0, params: None, body }], ..Default::default() };
        let got: Vec<(u32, &str)> = calls(&unit, &program).iter().map(|c| (c.variable, c.care.key())).collect();
        assert_eq!(got, [(7, "bare"), (7, "tested"), (8, "bare"), (8, "set_before"), (8, "set_before"), (7, "bare")]);
    }
}
