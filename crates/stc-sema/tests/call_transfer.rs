//! D-300/301 call-boundary contracts, including forged but structurally valid HIR.

mod common;

use common::{assert_clean, assert_error};
use stc_hir::{ArgDirection, ExprKindHir, HirCrate};
use stc_sema::codes;

fn emitter(body: &str, target: &str) -> String {
    format!(
        "PROGRAM Main
VAR x : {target}; ok : BOOL; END_VAR
    ok := Emit(TRUE, y => x);
END_PROGRAM
FUNCTION Emit : BOOL
VAR_INPUT b : BOOL; END_VAR
VAR_OUTPUT y : INT; END_VAR
    {body}
    Emit := TRUE;
END_FUNCTION"
    )
}

#[test]
fn output_requires_an_implicit_conversion_in_the_correct_direction() {
    for (source, target) in [
        ("LREAL", "REAL"),
        ("REAL", "DINT"),
        ("WORD", "BYTE"),
        ("LTIME", "TIME"),
    ] {
        let fb = format!(
            "FUNCTION_BLOCK Device VAR_OUTPUT y : {source}; END_VAR END_FUNCTION_BLOCK
            PROGRAM Main VAR d : Device; x : {target}; END_VAR d(y => x); END_PROGRAM"
        );
        assert_error(&fb, codes::CALL_ARITY);
        let reversed = format!(
            "FUNCTION_BLOCK Device VAR_OUTPUT y : {target}; END_VAR END_FUNCTION_BLOCK
            PROGRAM Main VAR d : Device; x : {source}; END_VAR d(y => x); END_PROGRAM"
        );
        assert_clean(&reversed);
    }
}

#[test]
fn converted_function_outputs_require_a_value_on_all_returns() {
    for body in [
        "",
        "IF b THEN y := 1; END_IF;",
        "IF b THEN RETURN; END_IF; y := 2;",
        "WHILE b DO y := 1; END_WHILE;",
        "y := y + 1;",
        "IF y > 0 THEN RETURN; END_IF; y := 1;",
    ] {
        assert_error(&emitter(body, "DINT"), codes::CALL_ARGUMENT);
        assert_clean(&emitter(body, "INT"));
    }
    for body in [
        "y := 1;",
        "IF b THEN y := 1; RETURN; ELSE y := 2; END_IF;",
        "IF b THEN y := 1; END_IF; y := 2;",
        "CASE 1 OF 1: y := 1; ELSE y := 2; END_CASE;",
    ] {
        assert_clean(&emitter(body, "DINT"));
    }
}

#[test]
fn dispatch_requires_definitions_in_all_reachable_implementations() {
    for (receiver, access) in [("I", "iface"), ("Base", "obj")] {
        let program = format!(
            "INTERFACE I
METHOD Send : BOOL VAR_OUTPUT y : INT; END_VAR END_METHOD
END_INTERFACE
CLASS Base IMPLEMENTS I
METHOD PUBLIC Send : BOOL VAR_OUTPUT y : INT; END_VAR y := 1; Send := TRUE; END_METHOD
END_CLASS
CLASS Child EXTENDS Base
METHOD PUBLIC OVERRIDE Send : BOOL VAR_OUTPUT y : INT; END_VAR y := 2; Send := TRUE; END_METHOD
END_CLASS
PROGRAM Main VAR {access} : {receiver}; x : DINT; ok : BOOL; END_VAR
 ok := {access}.Send(y => x);
END_PROGRAM"
        );
        assert_clean(&program);
        assert_error(&program.replace("y := 2;", ""), codes::CALL_ARGUMENT);
    }
}

#[test]
fn writable_aliases_require_compatible_storage_and_write_access() {
    let call = "TYPE Small : INT (0..10); END_TYPE FUNCTION Emit : BOOL VAR_IN_OUT v : INT; END_VAR v := 1; Emit := TRUE; END_FUNCTION
        PROGRAM Main VAR x : INT; ok : BOOL; END_VAR ok := Emit(x); END_PROGRAM";
    assert_clean(call);
    for ty in ["DINT", "UINT", "Small"] {
        assert_error(
            &call.replace("x : INT", &format!("x : {ty}")),
            codes::CALL_ARITY,
        );
    }
    let array = call
        .replace("v : INT", "v : ARRAY[*] OF INT")
        .replace("v := 1;", "v[1] := 1;")
        .replace("x : INT", "x : ARRAY[1..2] OF INT");
    assert_clean(&array);
    assert_error(
        &array.replace("1..2] OF INT", "1..2] OF DINT"),
        codes::CALL_ARITY,
    );
    let bits = "FUNCTION Emit : BOOL VAR_IN_OUT v : BOOL; END_VAR Emit := TRUE; END_FUNCTION
        PROGRAM Main VAR ok : BOOL; END_VAR ok := Emit(%QX0.0); END_PROGRAM";
    assert_error(bits, codes::CALL_ARGUMENT);
    assert_error(&bits.replace("%QX", "%IX"), codes::IO_INPUT_WRITE);
    assert_error(
        &bits
            .replace("VAR_IN_OUT", "VAR_OUTPUT")
            .replace("Emit(%QX", "Emit(v => %IX"),
        codes::IO_INPUT_WRITE,
    );
}

#[test]
fn converted_outputs_cannot_overlap_another_writable_argument() {
    let code = "FUNCTION Emit : BOOL VAR_OUTPUT y : INT; z : DINT; END_VAR
      y := 1; z := 2; Emit := TRUE; END_FUNCTION
    PROGRAM Main VAR x : DINT; arr : ARRAY[0..1] OF DINT; ok : BOOL; END_VAR
      ok := Emit(y => x, z => x);
    END_PROGRAM";
    assert_error(code, codes::CALL_ARGUMENT);
    assert_clean(&code.replace("y : INT", "y : DINT"));
    assert_error(&code.replace("=> x", "=> arr[0]"), codes::CALL_ARGUMENT);
    assert_clean(&code.replace("y => x, z => x", "y => arr[0], z => arr[1]"));
    assert_error(
        &code
            .replace("z : DINT; END_VAR", "END_VAR VAR_IN_OUT z : DINT; END_VAR")
            .replace("z =>", "z :="),
        codes::CALL_ARGUMENT,
    );
    let image = code
        .replace("x : DINT;", "x AT %MD0 : DINT; pad AT %MW1 : INT;")
        .replace("z : DINT", "z : INT")
        .replace("z => x", "z => pad");
    assert_error(&image, codes::CALL_ARGUMENT);
}

#[test]
fn malformed_call_bindings_fail_release_invariants() {
    fn corrupt(change: impl FnOnce(&mut HirCrate, usize)) {
        let mut hir = assert_clean(&emitter("y := 2;", "DINT")).hir;
        let i = hir
            .exprs
            .iter()
            .position(|expr| matches!(&expr.kind,ExprKindHir::Call{args,..} if args.len()==2))
            .unwrap();
        change(&mut hir, i);
        hir.check_invariants().unwrap();
        assert!(hir.check_codegen_invariants().is_err());
    }
    for mode in 0..6 {
        corrupt(|hir, i| {
            let ExprKindHir::Call { args, .. } = &mut hir.exprs[i].kind else {
                unreachable!()
            };
            match mode {
                0 => args[1].direction = ArgDirection::Input,
                1 => args[1].target = args[0].value,
                2 => args[1].negated = true,
                3 => {
                    args.remove(0);
                }
                4 => args.push(args[1].clone()),
                _ => args[0].value = args[1].target,
            }
        });
    }
}

#[test]
fn output_overloads_prefer_exact_and_discard_explicit_only() {
    let code = "FUNCTION Emit : BOOL VAR_OUTPUT y : INT; END_VAR y := 1; Emit := TRUE; END_FUNCTION
    FUNCTION Emit : BOOL VAR_OUTPUT y : DINT; END_VAR y := 2; Emit := TRUE; END_FUNCTION
    PROGRAM Main VAR ok : BOOL; x : DINT; END_VAR ok := Emit(y => x); END_PROGRAM";
    for program in [code.to_owned(), code.replace("y : INT;", "y : REAL;")] {
        let hir = assert_clean(&program).hir;
        let transfer = hir
            .exprs
            .iter()
            .find_map(|e| match &e.kind {
                ExprKindHir::Call { args, .. } => hir.output_transfer(&args[0]),
                _ => None,
            })
            .unwrap();
        assert!(transfer.direct);
        assert_eq!(transfer.src, hir.types.int(true, 32));
    }
}
