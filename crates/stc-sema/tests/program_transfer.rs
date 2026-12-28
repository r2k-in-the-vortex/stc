//! D-300. Configured PROGRAM transfers are assignments in opposite directions.
mod common;

use common::{assert_clean, assert_error};
use stc_hir::{BindingHir, CastKind, DefKind, ExprKindHir, HirCrate, PlaceHir};
use stc_sema::codes;

const PROGRAM: &str = "
VAR_GLOBAL Seed : INT; Sink : DINT; END_VAR
PROGRAM Main
VAR_INPUT V : DINT; END_VAR
VAR_OUTPUT Y : INT; END_VAR
    Y := Seed;
END_PROGRAM
CONFIGURATION C
RESOURCE R ON Cpu
    PROGRAM inst : Main (V := Seed, Y => Sink);
END_RESOURCE
END_CONFIGURATION";

fn bindings(hir: &mut HirCrate) -> &mut [BindingHir] {
    hir.defs
        .iter_mut()
        .find_map(|def| match &mut def.kind {
            DefKind::Configuration { config } => {
                Some(config.resources[0].programs[0].bindings.as_mut_slice())
            }
            _ => None,
        })
        .unwrap()
}

#[test]
fn both_connections_convert_the_read_side_only() {
    let mut hir = assert_clean(PROGRAM).hir;
    let [input, output] = bindings(&mut hir) else {
        panic!()
    };
    assert!(!input.output && output.output);
    for binding in [input.clone(), output.clone()] {
        let ExprKindHir::Cast {
            operand,
            to,
            kind: CastKind::Implicit,
        } = hir.expr(binding.value()).kind
        else {
            panic!()
        };
        assert_eq!(hir.expr(operand).ty, hir.types.int(true, 16));
        assert_eq!(to, hir.types.int(true, 32));
        let place = hir.expr(binding.destination());
        assert_eq!(place.ty, to);
        assert!(matches!(place.kind, ExprKindHir::Place(_)));
    }
}

#[test]
fn implicit_bindings_reject_explicit_only_and_forbidden_conversions() {
    for (src, dst, code) in [
        ("REAL", "INT", codes::CONV_EXPLICIT),
        ("WORD", "BYTE", codes::CONV_EXPLICIT),
        ("LREAL", "REAL", codes::CONV_EXPLICIT),
        ("STRING", "DINT", codes::TYPE_MISMATCH),
    ] {
        let program = PROGRAM
            .replace(": INT;", &format!(": {src};"))
            .replace(": DINT;", &format!(": {dst};"));
        assert_error(&program.replace(", Y => Sink", ""), code);
        assert_error(&program.replace("V := Seed, ", ""), code);
    }
}

#[test]
fn program_inputs_reject_out_of_range_constants() {
    let program = PROGRAM.replace("V : DINT", "V : INT");
    assert_clean(&program.replace("V := Seed", "V := 32767"));
    assert_error(
        &program.replace("V := Seed", "V := 32768"),
        codes::CONST_FAILURE,
    );
    let constrained = PROGRAM.replace("V : DINT", "V : Small").replace(
        "PROGRAM Main",
        "TYPE Small : DINT (0..10); END_TYPE PROGRAM Main",
    );
    for constant in ["11", "5 + 6"] {
        assert_error(
            &constrained.replace("V := Seed", &format!("V := {constant}")),
            codes::CONST_FAILURE,
        );
    }
    assert_clean(&constrained.replace("V := Seed", "V := 4 + 6"));
}

#[test]
fn nested_program_fields_and_direct_addresses_keep_their_storage_type() {
    let source = "
    PROGRAM Main
    VAR_INPUT V : ARRAY[0..1] OF WORD; END_VAR
    VAR_OUTPUT Y : ARRAY[0..1] OF BYTE; END_VAR
    END_PROGRAM
    CONFIGURATION C RESOURCE R ON Cpu
    PROGRAM inst : Main (V[0] := %IB4, Y[1] => %QW3);
    END_RESOURCE END_CONFIGURATION";
    let mut hir = assert_clean(source).hir;
    let [input, output] = bindings(&mut hir) else {
        panic!()
    };
    let (value, destination) = (input.value(), output.destination());
    let ExprKindHir::Cast { operand, .. } = hir.expr(value).kind else {
        panic!()
    };
    assert_eq!(hir.expr(operand).ty, hir.types.bit_string(8));
    assert_eq!(hir.expr(destination).ty, hir.types.bit_string(16));
    assert_error(
        &source.replace("V[0] := %IB4", "V[0] => %QW3"),
        codes::CONFIG_ERROR,
    );
}

#[test]
fn configured_writes_require_a_writable_destination() {
    assert_error(&PROGRAM.replace("Y => Sink", "Y => 1"), codes::TYPE_ASSIGN);
    assert_error(
        &PROGRAM.replace("Sink : DINT", "Sink AT %ID0 : DINT"),
        codes::IO_INPUT_WRITE,
    );
    assert_error(
        &PROGRAM.replace("Y => Sink", "Y => %IW0"),
        codes::IO_INPUT_WRITE,
    );
    assert_error(
        &PROGRAM.replace("V : DINT", "V AT %ID0 : DINT"),
        codes::IO_INPUT_WRITE,
    );
    assert_error(
        &PROGRAM.replace("V := Seed", "V => Seed"),
        codes::CONFIG_ERROR,
    );
    assert_error(
        &PROGRAM.replace("Y => Sink", "Y := Sink"),
        codes::CONFIG_ERROR,
    );
}

#[test]
fn malformed_program_connections_fail_release_validation() {
    for index in 0..=1 {
        for fault in ["missing", "direction", "destination", "explicit"] {
            let mut hir = assert_clean(PROGRAM).hir;
            let binding = bindings(&mut hir)[index].clone();
            let value = binding.value();
            let ExprKindHir::Cast { operand, .. } = hir.expr(value).kind else {
                panic!()
            };
            match fault {
                "missing" if binding.output => bindings(&mut hir)[index].target = operand,
                "missing" => bindings(&mut hir)[index].source = operand,
                "direction" => bindings(&mut hir)[index].output = !binding.output,
                "destination" => {
                    let destination = binding.destination();
                    hir.exprs[destination.index()].kind =
                        ExprKindHir::Place(PlaceHir::Deref(operand));
                }
                "explicit" if binding.output => {
                    let ExprKindHir::Cast { kind, .. } = &mut hir.exprs[value.index()].kind else {
                        panic!()
                    };
                    *kind = CastKind::Explicit;
                }
                "explicit" => continue,
                _ => unreachable!(),
            }
            hir.check_invariants().unwrap();
            assert!(hir.check_codegen_invariants().is_err(), "{index} {fault}");
        }
    }
}

#[test]
fn program_connections_require_declared_ports() {
    // Same widths isolate the declaration rule from conversion diagnostics.
    let source = PROGRAM.replace(": INT;", ": DINT;");
    assert_clean(&source);
    for kind in ["VAR", "VAR_IN_OUT"] {
        for port in ["VAR_INPUT", "VAR_OUTPUT"] {
            assert_error(&source.replace(port, kind), codes::CONFIG_ERROR);
        }
    }
    for (binding, invalid) in [("V := Seed", "Sink := Seed"), ("Y => Sink", "Seed => Sink")] {
        assert_error(&source.replace(binding, invalid), codes::CONFIG_ERROR);
    }
    let nested = source
        .replace("VAR_INPUT V : DINT;", "VAR V : ARRAY[0..1] OF DINT;")
        .replace("V := Seed", "V[0] := Seed");
    assert_error(&nested, codes::CONFIG_ERROR);
}
