use fnv_script::ir::{RefIndex, VarRef};
use fnv_script::vm::{ArgValue, Host, RunOpts, Value, Vm, VmError, XVal};
use fnv_script::FunctionTable;

#[derive(Default)]
struct HostState {
    refs: Vec<u32>,
    loaded: bool,
    value: Value,
    calls: Vec<(String, Option<Value>, Vec<XVal>)>,
    skipped: Vec<VmError>,
}

impl Host for HostState {
    fn get_var(&mut self, _: &VarRef) -> Result<Value, String> {
        Ok(self.value)
    }

    fn set_var(&mut self, _: &VarRef, value: Value) -> Result<(), String> {
        self.value = value;
        Ok(())
    }

    fn ref_value(&mut self, reference: RefIndex) -> Result<Value, String> {
        self.refs.get(usize::from(reference.0) - 1).copied().map(Value::Ref).ok_or_else(|| "missing reference".into())
    }

    fn call(&mut self, _: u16, _: Option<Value>, _: &[ArgValue]) -> Result<Value, String> {
        panic!("the classic extender call must use its named handler")
    }

    fn skipped(&mut self, what: &VmError) {
        self.skipped.push(what.clone());
    }

    fn game_loaded(&mut self, restarted: bool) -> bool {
        assert!(!restarted);
        !std::mem::replace(&mut self.loaded, true)
    }

    fn ext_call(&mut self, name: &str, on: Option<Value>, args: &[XVal]) -> Option<Result<XVal, String>> {
        self.calls.push((name.to_owned(), on, args.to_vec()));
        Some(Ok(if name == "editoridtoformid" { XVal::Ref(0x1234) } else { XVal::Num(1.0) }))
    }
}

fn table() -> FunctionTable {
    FunctionTable::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json")).unwrap()
}

fn run(table: &FunctionTable, host: &mut HostState, bytes: &[u8]) -> Result<(), VmError> {
    run_with(table, host, bytes, true)
}

fn run_with(table: &FunctionTable, host: &mut HostState, bytes: &[u8], strict: bool) -> Result<(), VmError> {
    let decoded = fnv_script::decode(bytes, table);
    let mut vm = Vm::new(table, host, RunOpts { strict, ..RunOpts::default() });
    vm.run(&decoded.program.top).map(|_| ())
}

#[test]
fn classic_extender_values_reach_the_existing_load_and_editor_id_handlers() {
    let table = table();
    let mut host = HostState::default();
    // Two Set statements containing classic GetGameLoaded and EditorIDToFormID expressions.
    let loaded = b"\x15\0\x0b\0s\x01\0\x06\0 X\xac\x14\0\0";
    run(&table, &mut host, loaded).unwrap();
    assert_eq!(host.value, Value::Num(1.0));
    run(&table, &mut host, loaded).unwrap();
    assert_eq!(host.value, Value::Num(0.0));

    let editor_id = b"\x15\0\x18\0f\x01\0\x13\0 X\x28\x31\x0d\0\x01\0\x09\0TestLight";
    run(&table, &mut host, editor_id).unwrap();
    assert_eq!(host.value, Value::Ref(0x1234));
    assert_eq!(host.calls, [("editoridtoformid".into(), None, vec![XVal::Str("TestLight".into())])]);
}

#[test]
fn classic_extender_parameters_and_receivers_keep_the_vm_admission_rules() {
    let table = table();
    let mut host = HostState::default();
    let malformed = b"\x28\x31\x05\0\x01\0\x09\0A";
    assert!(matches!(run(&table, &mut host, malformed), Err(VmError::Raw("parameter"))));

    let on = b"\x1c\0\x01\0\x28\x31\x0d\0\x01\0\x09\0TestLight";
    assert!(matches!(run(&table, &mut host, on), Err(VmError::Host(_))));
    host.refs.push(0);
    run(&table, &mut host, on).unwrap();
    assert!(host.calls.is_empty());

    host.refs[0] = 0x14;
    run(&table, &mut host, on).unwrap();
    assert_eq!(host.calls, [("editoridtoformid".into(), Some(Value::Ref(0x14)), vec![XVal::Str("TestLight".into())])]);
}

#[test]
fn classic_extender_rejects_missing_required_operands_and_allows_optional_trailing_ones() {
    let table = table();
    let mut host = HostState { refs: vec![0x14, 0x20], ..HostState::default() };

    // MoveToCell (0x2758) requires 4 operands (cell, x, y, z); only the destination is present.
    let missing_coords = b"\x1c\0\x01\0\x58\x27\x05\0\x01\0r\x02\0";
    assert!(matches!(run_with(&table, &mut host, missing_coords, true), Err(VmError::Raw("parameter"))));
    assert!(host.calls.is_empty());

    run_with(&table, &mut host, missing_coords, false).unwrap();
    assert!(host.calls.is_empty());
    assert_eq!(host.skipped, [VmError::Raw("parameter")]);

    // Valid MoveToCell with all 4 required operands dispatches normally.
    let valid_move = b"\x1c\0\x01\0\x58\x27\x14\0\x04\0r\x02\0n\x01\0\0\0n\x02\0\0\0n\x03\0\0\0";
    run_with(&table, &mut host, valid_move, true).unwrap();
    assert_eq!(
        host.calls,
        [(
            "movetocell".into(),
            Some(Value::Ref(0x14)),
            vec![XVal::Ref(0x20), XVal::Num(1.0), XVal::Num(2.0), XVal::Num(3.0)],
        )]
    );

    // FileExists (0x2201) requires 1 operand (filePath); isFolder is optional.
    host.calls.clear();
    host.skipped.clear();
    let file_exists_missing = b"\x01\x22\0\0";
    assert!(matches!(run_with(&table, &mut host, file_exists_missing, true), Err(VmError::Raw("parameter"))));
    run_with(&table, &mut host, file_exists_missing, false).unwrap();
    assert!(host.calls.is_empty());
    assert_eq!(host.skipped, [VmError::Raw("parameter")]);

    let file_exists_optional_omitted = b"\x01\x22\x0c\0\x01\0\x08\0test.ini";
    run_with(&table, &mut host, file_exists_optional_omitted, true).unwrap();
    assert_eq!(host.calls, [("fileexists".into(), None, vec![XVal::Str("test.ini".into())])]);
}
